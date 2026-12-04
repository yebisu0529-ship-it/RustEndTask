use std::mem::size_of;
use std::path::PathBuf;

use ret_core::matcher::is_protected_process;
use ret_core::process_tree::{build_kill_plan, ProcessNode};
use serde::Serialize;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, OpenProcess, TerminateProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::error::{CliError, CliResult};
use crate::reg::wide_null;

#[derive(Debug, Clone, Serialize)]
pub struct KillOutcome {
    pub requested: Vec<u32>,
    pub terminated: Vec<u32>,
    pub access_denied: Vec<u32>,
    pub skipped_protected: Vec<u32>,
    pub escalated_via_uac: bool,
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub(crate) fn query_create_time(pid: u32) -> u64 {
    if pid <= 4 {
        return 0;
    }
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return 0;
    };
    let mut create = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok.is_ok() {
        filetime_to_u64(create)
    } else {
        0
    }
}

pub fn snapshot_processes() -> CliResult<Vec<ProcessNode>> {
    let snap: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|e| CliError::new(format!("CreateToolhelp32Snapshot failed: {}", e.message())))?;

    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut nodes = Vec::new();
    let first = unsafe { Process32FirstW(snap, &mut entry) };
    if first.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let image_name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let create_time_100ns = query_create_time(entry.th32ProcessID);
            nodes.push(ProcessNode {
                pid: entry.th32ProcessID,
                parent_pid: entry.th32ParentProcessID,
                create_time_100ns,
                image_name,
            });
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    Ok(nodes)
}

fn resolve_ret_cli_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let sibling = exe.with_file_name("ret.exe");
    if sibling.is_file() {
        return Some(sibling);
    }
    if exe.is_file() {
        return Some(exe);
    }
    None
}

fn spawn_elevated_kill(pids: &[u32], tree: bool) -> bool {
    let Some(ret_exe) = resolve_ret_cli_exe() else {
        return false;
    };
    let mut parts = vec!["kill".to_string(), "--no-uac".to_string(), "--silent".to_string()];
    if tree {
        parts.push("--tree".to_string());
    }
    for pid in pids {
        parts.push("--pid".to_string());
        parts.push(pid.to_string());
    }
    let verb_w = wide_null("runas");
    let file_w = wide_null(&ret_exe.display().to_string());
    let params_w = wide_null(&parts.join(" "));
    let hinst = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            None,
            SW_HIDE,
        )
    };
    (hinst.0 as usize) > 32
}

pub fn kill_pids(root_pids: &[u32], tree: bool, allow_uac: bool) -> CliResult<KillOutcome> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let snapshot = snapshot_processes()?;

    let (pids_to_kill, skipped_protected) = if tree {
        let plan = build_kill_plan(root_pids, &snapshot, self_pid);
        (plan.pids_to_kill, plan.skipped_protected)
    } else {
        let mut to_kill = Vec::new();
        let mut skipped = Vec::new();
        for &pid in root_pids {
            let name = snapshot
                .iter()
                .find(|n| n.pid == pid)
                .map(|n| n.image_name.as_str())
                .unwrap_or("");
            if is_protected_process(pid, name, self_pid) {
                if !skipped.contains(&pid) {
                    skipped.push(pid);
                }
            } else if !to_kill.contains(&pid) {
                to_kill.push(pid);
            }
        }
        (to_kill, skipped)
    };

    let mut terminated = Vec::new();
    let mut access_denied = Vec::new();

    for &pid in &pids_to_kill {
        match unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
            Ok(handle) => {
                let res = unsafe { TerminateProcess(handle, 1) };
                unsafe {
                    let _ = CloseHandle(handle);
                }
                match res {
                    Ok(()) => terminated.push(pid),
                    Err(e) => {
                        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                            access_denied.push(pid);
                        }
                    }
                }
            }
            Err(e) => {
                if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                    access_denied.push(pid);
                }
            }
        }
    }

    let escalated_via_uac = if !access_denied.is_empty() && allow_uac {
        spawn_elevated_kill(&access_denied, tree)
    } else {
        false
    };

    Ok(KillOutcome {
        requested: root_pids.to_vec(),
        terminated,
        access_denied,
        skipped_protected,
        escalated_via_uac,
    })
}
