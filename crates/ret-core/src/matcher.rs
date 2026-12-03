use serde::Serialize;

use crate::overlay_state::Rect;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskbarButton {
    pub automation_id: String,
    pub name: String,
    pub expanded_appid: Option<String>,
    pub class_name: String,
    pub is_task_button: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub exe_path: String,
    pub window_title: String,
    pub window_aumid: Option<String>,
    pub process_aumid: Option<String>,
    pub file_description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum MatchTier {
    ExactAumid,
    ExactExePath,
    ExeStemOrAumidToken,
    TitleOrDescriptionExact,
    TitleOrDescriptionContains,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KillTarget {
    pub display_name: String,
    pub root_pids: Vec<u32>,
    pub window_count: usize,
    pub match_tier: MatchTier,
}

pub const PROTECTED_IMAGE_NAMES: &[&str] = &[
    "explorer.exe",
    "dwm.exe",
    "csrss.exe",
    "winlogon.exe",
    "lsass.exe",
    "services.exe",
    "smss.exe",
    "wininit.exe",
    "svchost.exe",
    "sihost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
    "runtimebroker.exe",
    "ctfmon.exe",
    "ret.exe",
    "ret-host.exe",
];

const WINDOW_COUNT_SUFFIX_KEYWORDS: &[&str] = &[
    "running window",
    "ウィンドウ",
    "視窗",
    "窗口",
    "창",
    "fenêtre",
    "fenster",
    "ventana",
    "finestra",
    "janela",
    "окн",
    "okn",
    "venster",
    "fönster",
    "pencere",
    "cửa sổ",
    "jendela",
    "вікн",
    "ablak",
    "fereastr",
    "παράθυρ",
    "חלון",
    "vindu",
    "vindue",
    "ikkuna",
    "विंडो",
    "หน้าต่าง",
    "نافذة",
    "نوافذ",
    "aktiv",
];

pub fn exe_filename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

pub fn exe_stem(path: &str) -> &str {
    let file = exe_filename(path);
    file.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(file)
}

pub fn is_protected_process(pid: u32, image_name: &str, self_pid: u32) -> bool {
    if pid <= 4 || pid == self_pid {
        return true;
    }
    let file = exe_filename(image_name);
    PROTECTED_IMAGE_NAMES
        .iter()
        .any(|protected| file.eq_ignore_ascii_case(protected))
}

pub fn strip_running_window_suffix(uia_name: &str) -> &str {
    let trimmed = uia_name.trim();
    if let Some((head, tail)) = trimmed.rsplit_once(" - ") {
        let tail_trim = tail.trim();
        let has_digit = tail_trim.bytes().any(|b| b.is_ascii_digit());
        if has_digit {
            let tail_lower = tail_trim.to_ascii_lowercase();
            if WINDOW_COUNT_SUFFIX_KEYWORDS
                .iter()
                .any(|kw| tail_lower.contains(kw))
            {
                return head.trim();
            }
        }
    }
    if let Some(inner_no_close) = trimmed.strip_suffix(')') {
        if let Some((head, tail)) = inner_no_close.rsplit_once('(') {
            let tail_trim = tail.trim();
            if tail_trim.bytes().any(|b| b.is_ascii_digit()) {
                let tail_lower = tail_trim.to_ascii_lowercase();
                if WINDOW_COUNT_SUFFIX_KEYWORDS
                    .iter()
                    .any(|kw| tail_lower.contains(kw))
                {
                    return head.trim();
                }
            }
        }
    }
    trimmed
}

pub fn pick_best_hit_rect<T>(x: i32, y: i32, items: &[(Rect, T)], tolerance: i32) -> Option<usize> {
    let mut best: Option<(i64, usize)> = None;
    for (idx, (rect, _)) in items.iter().enumerate() {
        let w = rect.width();
        let h = rect.height();
        if w <= 0 || h <= 0 {
            continue;
        }
        let expanded = Rect {
            left: rect.left - tolerance,
            top: rect.top - tolerance,
            right: rect.right + tolerance,
            bottom: rect.bottom + tolerance,
        };
        if expanded.contains(x, y) {
            let area = (w as i64) * (h as i64);
            if best.is_none_or(|(best_area, _)| area < best_area) {
                best = Some((area, idx));
            }
        }
    }
    best.map(|(_, idx)| idx)
}

fn clean_appid(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = s
        .strip_prefix("Appid:")
        .or_else(|| s.strip_prefix("appid:"))
        .unwrap_or(s)
        .trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn normalize_path(s: &str) -> String {
    s.trim().trim_matches('"').replace('/', "\\")
}

fn looks_like_path(s: &str) -> bool {
    s.contains('\\') || s.contains('/') || s.to_ascii_lowercase().ends_with(".exe")
}

fn aumid_matches_token(aumid: &str, token: &str) -> bool {
    if aumid.eq_ignore_ascii_case(token) {
        return true;
    }
    let prefix = aumid.split('!').next().unwrap_or(aumid);
    let pkg_name = prefix.split('_').next().unwrap_or(prefix);
    pkg_name.eq_ignore_ascii_case(token)
        || prefix.eq_ignore_ascii_case(token)
        || aumid
            .split(['.', '!', '_'])
            .any(|part| !part.is_empty() && part.len() >= 3 && part.eq_ignore_ascii_case(token))
}

pub fn match_taskbar_button(
    button: &TaskbarButton,
    windows: &[RunningWindow],
    self_pid: u32,
) -> Option<KillTarget> {
    if !button.is_task_button {
        return None;
    }

    let killable: Vec<&RunningWindow> = windows
        .iter()
        .filter(|w| !is_protected_process(w.pid, &w.exe_path, self_pid))
        .collect();
    if killable.is_empty() {
        return None;
    }

    let appid = button
        .expanded_appid
        .as_deref()
        .and_then(clean_appid)
        .or_else(|| clean_appid(&button.automation_id));
    let label = strip_running_window_suffix(&button.name);

    let mut tier_hits: Vec<(MatchTier, &RunningWindow)> = Vec::new();

    if let Some(ref aid) = appid {
        if !looks_like_path(aid) {
            for w in &killable {
                let exact = w
                    .window_aumid
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(aid))
                    || w.process_aumid
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(aid));
                if exact {
                    tier_hits.push((MatchTier::ExactAumid, *w));
                }
            }
        } else {
            let norm_aid = normalize_path(aid);
            for w in &killable {
                if normalize_path(&w.exe_path).eq_ignore_ascii_case(&norm_aid) {
                    tier_hits.push((MatchTier::ExactExePath, *w));
                }
            }
        }

        if tier_hits.is_empty() && !aid.contains('!') {
            let token = exe_stem(aid);
            if token.chars().count() >= 2 {
                for w in &killable {
                    let stem_eq = exe_stem(&w.exe_path).eq_ignore_ascii_case(token);
                    let aumid_tok = w
                        .window_aumid
                        .as_deref()
                        .is_some_and(|a| aumid_matches_token(a, token))
                        || w.process_aumid
                            .as_deref()
                            .is_some_and(|a| aumid_matches_token(a, token));
                    if stem_eq || aumid_tok {
                        tier_hits.push((MatchTier::ExeStemOrAumidToken, *w));
                    }
                }
            }
        }
    }

    if tier_hits.is_empty() && !label.is_empty() {
        for w in &killable {
            let exact = (!w.window_title.is_empty() && w.window_title.eq_ignore_ascii_case(label))
                || w.file_description
                    .as_deref()
                    .is_some_and(|d| !d.is_empty() && d.eq_ignore_ascii_case(label));
            if exact {
                tier_hits.push((MatchTier::TitleOrDescriptionExact, *w));
            }
        }
    }

    if tier_hits.is_empty() && label.chars().count() >= 3 {
        let label_lower = label.to_lowercase();
        for w in &killable {
            let title_lower = w.window_title.to_lowercase();
            let desc_match = w.file_description.as_deref().is_some_and(|d| {
                let d_low = d.to_lowercase();
                d.chars().count() >= 3
                    && (label_lower.contains(&d_low) || d_low.contains(&label_lower))
            });
            let title_match = !title_lower.is_empty()
                && (title_lower.contains(&label_lower) || label_lower.contains(&title_lower));
            if title_match || desc_match {
                tier_hits.push((MatchTier::TitleOrDescriptionContains, *w));
            }
        }
    }

    let best_tier = tier_hits.iter().map(|(t, _)| *t).min()?;
    let matched: Vec<&RunningWindow> = tier_hits
        .into_iter()
        .filter(|(t, _)| *t == best_tier)
        .map(|(_, w)| w)
        .collect();

    let mut root_pids = Vec::new();
    for w in &matched {
        if !root_pids.contains(&w.pid) {
            root_pids.push(w.pid);
        }
    }

    let display_name = if !label.is_empty() {
        label.to_string()
    } else if let Some(desc) = matched.first().and_then(|w| w.file_description.as_ref()) {
        desc.clone()
    } else {
        matched
            .first()
            .map(|w| exe_filename(&w.exe_path).to_string())
            .unwrap_or_default()
    };

    Some(KillTarget {
        display_name,
        root_pids,
        window_count: matched.len(),
        match_tier: best_tier,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(
        hwnd: isize,
        pid: u32,
        exe_path: &str,
        title: &str,
        win_aumid: Option<&str>,
        proc_aumid: Option<&str>,
        desc: Option<&str>,
    ) -> RunningWindow {
        RunningWindow {
            hwnd,
            pid,
            exe_path: exe_path.to_string(),
            window_title: title.to_string(),
            window_aumid: win_aumid.map(str::to_string),
            process_aumid: proc_aumid.map(str::to_string),
            file_description: desc.map(str::to_string),
        }
    }

    #[test]
    fn strips_localized_running_window_suffixes_without_mangling_titles() {
        assert_eq!(
            strip_running_window_suffix("無題 - メモ帳 - 1 個の実行中のウィンドウ"),
            "無題 - メモ帳"
        );
        assert_eq!(
            strip_running_window_suffix("Google Chrome - 3 running windows"),
            "Google Chrome"
        );
        assert_eq!(
            strip_running_window_suffix("Visual Studio Code - 2 実行中のウィンドウ"),
            "Visual Studio Code"
        );
        assert_eq!(
            strip_running_window_suffix("Google Chrome - 実行中のウィンドウ: 2"),
            "Google Chrome"
        );
        assert_eq!(
            strip_running_window_suffix("メモ帳 (1 個の実行中のウィンドウ)"),
            "メモ帳"
        );
        assert_eq!(strip_running_window_suffix("Track - 01 Intro"), "Track - 01 Intro");
        assert_eq!(strip_running_window_suffix("Report - 2026"), "Report - 2026");
    }

    #[test]
    fn picks_smallest_containing_rect_within_tolerance() {
        let items = vec![
            (
                Rect {
                    left: 0,
                    top: 1000,
                    right: 1920,
                    bottom: 1080,
                },
                "frame",
            ),
            (
                Rect {
                    left: 500,
                    top: 1032,
                    right: 544,
                    bottom: 1080,
                },
                "button",
            ),
            (
                Rect {
                    left: 550,
                    top: 1032,
                    right: 594,
                    bottom: 1080,
                },
                "other",
            ),
        ];
        assert_eq!(pick_best_hit_rect(520, 1050, &items, 3), Some(1));
        assert_eq!(pick_best_hit_rect(546, 1050, &items, 3), Some(1));
        assert_eq!(pick_best_hit_rect(200, 500, &items, 3), None);
    }

    #[test]
    fn protects_explorer_system_and_self_processes() {
        assert!(is_protected_process(0, "System Idle Process", 9999));
        assert!(is_protected_process(4, "System", 9999));
        assert!(is_protected_process(9999, "custom.exe", 9999));
        assert!(is_protected_process(1200, r"C:\Windows\explorer.exe", 9999));
        assert!(is_protected_process(1400, r"C:\Windows\System32\dwm.exe", 9999));
        assert!(is_protected_process(1500, r"C:\Tools\ret-host.exe", 9999));
        assert!(!is_protected_process(2500, r"C:\Windows\System32\notepad.exe", 9999));
    }

    #[test]
    fn packaged_button_with_no_exact_match_does_not_match_a_shared_publisher_token() {
        let pinned_store = TaskbarButton {
            automation_id: "Appid: Microsoft.WindowsStore_8wekyb3d8bbwe!App".into(),
            expanded_appid: Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App".into()),
            name: "Microsoft Store 固定済み".into(),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let notepad = win(
            1,
            1001,
            r"C:\Program Files\WindowsApps\Notepad\Notepad.exe",
            "メモ帳",
            Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
            Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
            Some("Windows Notepad"),
        );

        assert!(match_taskbar_button(&pinned_store, &[notepad], 9999).is_none());
    }

    #[test]
    fn matches_across_all_five_tiers_and_deduplicates_pids() {
        let windows = vec![
            win(
                1,
                1001,
                r"C:\Program Files\WindowsApps\Notepad\Notepad.exe",
                "notes.txt - Notepad",
                Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
                Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
                Some("Notepad"),
            ),
            win(
                2,
                2001,
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Tab 1 - Google Chrome",
                None,
                None,
                Some("Google Chrome"),
            ),
            win(
                3,
                2001,
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Tab 2 - Google Chrome",
                None,
                None,
                Some("Google Chrome"),
            ),
            win(
                4,
                3001,
                r"C:\Tools\MyApp.exe",
                "My Special Dashboard",
                None,
                None,
                Some("MyApp Utility"),
            ),
            win(
                5,
                4001,
                r"C:\Windows\explorer.exe",
                "Documents",
                None,
                None,
                Some("File Explorer"),
            ),
        ];

        // Tier 1: ExactAumid
        let b1 = TaskbarButton {
            automation_id: "Appid: Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into(),
            name: "notes.txt - Notepad - 1 running window".into(),
            expanded_appid: Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into()),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let t1 = match_taskbar_button(&b1, &windows, 9999).expect("tier 1");
        assert_eq!(t1.match_tier, MatchTier::ExactAumid);
        assert_eq!(t1.root_pids, vec![1001]);

        // Tier 2: ExactExePath with duplicate PIDs across multiple windows
        let b2 = TaskbarButton {
            automation_id: r"Appid: {6D809377-6AF0-444B-8957-A3773F02200E}\Google\Chrome\Application\chrome.exe".into(),
            name: "Google Chrome - 2 個の実行中のウィンドウ".into(),
            expanded_appid: Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".into()),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let t2 = match_taskbar_button(&b2, &windows, 9999).expect("tier 2");
        assert_eq!(t2.match_tier, MatchTier::ExactExePath);
        assert_eq!(t2.root_pids, vec![2001]);
        assert_eq!(t2.window_count, 2);

        // Tier 3: ExeStemOrAumidToken
        let b3 = TaskbarButton {
            automation_id: "Appid: Chrome".into(),
            name: "Google Chrome".into(),
            expanded_appid: None,
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let t3 = match_taskbar_button(&b3, &windows, 9999).expect("tier 3");
        assert_eq!(t3.match_tier, MatchTier::ExeStemOrAumidToken);
        assert_eq!(t3.root_pids, vec![2001]);

        // Tier 4: TitleOrDescriptionExact
        let b4 = TaskbarButton {
            automation_id: String::new(),
            name: "MyApp Utility - 1 running window".into(),
            expanded_appid: None,
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let t4 = match_taskbar_button(&b4, &windows, 9999).expect("tier 4");
        assert_eq!(t4.match_tier, MatchTier::TitleOrDescriptionExact);
        assert_eq!(t4.root_pids, vec![3001]);

        // Tier 5: TitleOrDescriptionContains
        let b5 = TaskbarButton {
            automation_id: String::new(),
            name: "Special Dashboard - 1 running window".into(),
            expanded_appid: None,
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let t5 = match_taskbar_button(&b5, &windows, 9999).expect("tier 5");
        assert_eq!(t5.match_tier, MatchTier::TitleOrDescriptionContains);
        assert_eq!(t5.root_pids, vec![3001]);

        // Pinned-not-running returns None
        let pinned = TaskbarButton {
            automation_id: r"Appid: C:\Tools\NotRunning.exe".into(),
            name: "NotRunning".into(),
            expanded_appid: Some(r"C:\Tools\NotRunning.exe".into()),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        assert!(match_taskbar_button(&pinned, &windows, 9999).is_none());

        // Explorer protected returns None
        let explorer_btn = TaskbarButton {
            automation_id: r"Appid: C:\Windows\explorer.exe".into(),
            name: "Documents".into(),
            expanded_appid: Some(r"C:\Windows\explorer.exe".into()),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        assert!(match_taskbar_button(&explorer_btn, &windows, 9999).is_none());
    }
}
