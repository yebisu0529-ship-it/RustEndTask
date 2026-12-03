use std::collections::{HashMap, HashSet, VecDeque};

use serde::Serialize;

use crate::matcher::is_protected_process;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProcessNode {
    pub pid: u32,
    pub parent_pid: u32,
    pub create_time_100ns: u64,
    pub image_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KillPlan {
    pub pids_to_kill: Vec<u32>,
    pub skipped_protected: Vec<u32>,
}

pub fn build_kill_plan(root_pids: &[u32], snapshot: &[ProcessNode], self_pid: u32) -> KillPlan {
    let by_pid: HashMap<u32, &ProcessNode> = snapshot.iter().map(|n| (n.pid, n)).collect();
    let mut children_by_parent: HashMap<u32, Vec<&ProcessNode>> = HashMap::new();
    for node in snapshot {
        if node.pid != node.parent_pid {
            children_by_parent
                .entry(node.parent_pid)
                .or_default()
                .push(node);
        }
    }

    let mut ordered = Vec::new();
    let mut visited = HashSet::new();
    let mut skipped_protected = Vec::new();
    let mut queue = VecDeque::new();

    for &root in root_pids {
        if let Some(node) = by_pid.get(&root) {
            if is_protected_process(node.pid, &node.image_name, self_pid) {
                if !skipped_protected.contains(&node.pid) {
                    skipped_protected.push(node.pid);
                }
                continue;
            }
        } else if is_protected_process(root, "", self_pid) {
            if !skipped_protected.contains(&root) {
                skipped_protected.push(root);
            }
            continue;
        }
        if visited.insert(root) {
            queue.push_back(root);
        }
    }

    while let Some(pid) = queue.pop_front() {
        ordered.push(pid);
        let parent_ctime = by_pid.get(&pid).map(|n| n.create_time_100ns).unwrap_or(0);

        if let Some(kids) = children_by_parent.get(&pid) {
            for kid in kids {
                if is_protected_process(kid.pid, &kid.image_name, self_pid) {
                    if !skipped_protected.contains(&kid.pid) {
                        skipped_protected.push(kid.pid);
                    }
                    continue;
                }
                let time_ok = parent_ctime == 0
                    || kid.create_time_100ns == 0
                    || kid.create_time_100ns >= parent_ctime;
                if time_ok && visited.insert(kid.pid) {
                    queue.push_back(kid.pid);
                }
            }
        }
    }

    // Reverse BFS order so child/leaf workers die before root restarts or respawns children.
    ordered.reverse();

    KillPlan {
        pids_to_kill: ordered,
        skipped_protected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc_node(pid: u32, ppid: u32, ctime: u64, name: &str) -> ProcessNode {
        ProcessNode {
            pid,
            parent_pid: ppid,
            create_time_100ns: ctime,
            image_name: name.to_string(),
        }
    }

    #[test]
    fn traverses_tree_children_first_and_respects_ctime_and_protections() {
        let snap = vec![
            proc_node(100, 10, 5000, "app.exe"),
            proc_node(101, 100, 5100, "worker.exe"),
            proc_node(102, 101, 5200, "helper.exe"),
            proc_node(103, 100, 4000, "reused-pid-unrelated.exe"),
            proc_node(104, 100, 5300, "explorer.exe"),
            proc_node(999, 100, 5400, "ret-host.exe"),
        ];

        let plan = build_kill_plan(&[100], &snap, 8888);
        assert_eq!(plan.pids_to_kill, vec![102, 101, 100]);
        assert!(plan.skipped_protected.contains(&104));
        assert!(plan.skipped_protected.contains(&999));
        assert!(!plan.pids_to_kill.contains(&103));
    }

    #[test]
    fn protects_self_and_protected_root_pid() {
        let snap = vec![
            proc_node(4, 0, 100, "System"),
            proc_node(500, 10, 200, "explorer.exe"),
            proc_node(8888, 10, 300, "custom.exe"),
        ];
        let plan = build_kill_plan(&[4, 500, 8888], &snap, 8888);
        assert!(plan.pids_to_kill.is_empty());
        assert_eq!(plan.skipped_protected, vec![4, 500, 8888]);
    }
}
