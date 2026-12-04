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
    TrayPopupOwner,
    TrayTooltipExact,
    TrayTooltipPrefix,
    WindowCloseButton,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrayProcessCandidate {
    pub pid: u32,
    pub exe_path: String,
    pub file_description: Option<String>,
    pub product_name: Option<String>,
    pub window_title: Option<String>,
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

pub fn has_running_window_suffix(uia_name: &str) -> bool {
    let trimmed = uia_name.trim();
    !trimmed.is_empty() && strip_running_window_suffix(trimmed) != trimmed
}

pub fn match_cloaked_taskbar_button(
    button: &TaskbarButton,
    cloaked_windows: &[RunningWindow],
    self_pid: u32,
) -> Option<KillTarget> {
    if !has_running_window_suffix(&button.name) {
        return None;
    }
    let target = match_taskbar_button(button, cloaked_windows, self_pid)?;
    if matches!(
        target.match_tier,
        MatchTier::ExactAumid | MatchTier::ExactExePath
    ) {
        Some(target)
    } else {
        None
    }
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

fn is_generic_tray_label(label: &str) -> bool {
    let low = label.trim().to_ascii_lowercase();
    matches!(low.as_str(), "windows" | "microsoft")
}

pub fn tray_tooltip_labels(tooltip: &str) -> Vec<String> {
    let Some(first_line) = tooltip.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return Vec::new();
    };
    let mut labels = vec![first_line.to_string()];

    let separators = [" - ", " – ", " — ", ": ", " ("];
    let earliest = separators
        .iter()
        .filter_map(|sep| first_line.find(sep))
        .min();
    if let Some(idx) = earliest {
        let lead = first_line[..idx].trim();
        if !lead.is_empty() && !labels.iter().any(|existing| existing == lead) {
            labels.push(lead.to_string());
        }
    }
    labels
}

fn candidate_matches_label_exact(c: &TrayProcessCandidate, label: &str) -> bool {
    exe_stem(&c.exe_path).eq_ignore_ascii_case(label)
        || c.file_description
            .as_deref()
            .is_some_and(|d| !d.trim().is_empty() && d.trim().eq_ignore_ascii_case(label))
        || c.product_name
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty() && p.trim().eq_ignore_ascii_case(label))
        || c.window_title
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty() && t.trim().eq_ignore_ascii_case(label))
}

fn candidate_matches_label_prefix(c: &TrayProcessCandidate, label_lower: &str) -> bool {
    let check_field = |field: &str| -> bool {
        let trimmed = field.trim();
        if trimmed.chars().count() < 4 {
            return false;
        }
        let low = trimmed.to_lowercase();
        low.contains(label_lower) || label_lower.contains(&low)
    };
    check_field(exe_stem(&c.exe_path))
        || c.file_description.as_deref().is_some_and(check_field)
        || c.product_name.as_deref().is_some_and(check_field)
}

pub fn match_tray_tooltip(
    tooltip: &str,
    candidates: &[TrayProcessCandidate],
    self_pid: u32,
) -> Option<KillTarget> {
    let labels = tray_tooltip_labels(tooltip);
    if labels.is_empty() {
        return None;
    }

    let usable_labels: Vec<&str> = labels
        .iter()
        .map(String::as_str)
        .filter(|l| l.chars().count() >= 2 && !is_generic_tray_label(l))
        .collect();
    if usable_labels.is_empty() {
        return None;
    }

    // Reject if the tooltip explicitly identifies RustEndTask or any protected process.
    if usable_labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case("rustendtask"))
    {
        return None;
    }
    for c in candidates {
        if is_protected_process(c.pid, &c.exe_path, self_pid)
            && usable_labels
                .iter()
                .any(|l| candidate_matches_label_exact(c, l))
        {
            return None;
        }
    }

    let killable: Vec<&TrayProcessCandidate> = candidates
        .iter()
        .filter(|c| !is_protected_process(c.pid, &c.exe_path, self_pid))
        .collect();
    if killable.is_empty() {
        return None;
    }

    let mut exact_hits: Vec<&TrayProcessCandidate> = Vec::new();
    for c in &killable {
        if usable_labels
            .iter()
            .any(|l| candidate_matches_label_exact(c, l))
        {
            exact_hits.push(*c);
        }
    }

    let (match_tier, matched) = if !exact_hits.is_empty() {
        (MatchTier::TrayTooltipExact, exact_hits)
    } else {
        let long_labels: Vec<String> = usable_labels
            .iter()
            .filter(|l| l.chars().count() >= 4)
            .map(|l| l.to_lowercase())
            .collect();
        if long_labels.is_empty() {
            return None;
        }
        let mut prefix_hits: Vec<&TrayProcessCandidate> = Vec::new();
        for c in &killable {
            if long_labels
                .iter()
                .any(|l| candidate_matches_label_prefix(c, l))
            {
                prefix_hits.push(*c);
            }
        }
        if prefix_hits.is_empty() {
            return None;
        }
        (MatchTier::TrayTooltipPrefix, prefix_hits)
    };

    // Only match when all candidate hits belong to a single exe image.
    let first_exe = exe_filename(&matched[0].exe_path);
    if !matched
        .iter()
        .all(|c| exe_filename(&c.exe_path).eq_ignore_ascii_case(first_exe))
    {
        return None;
    }

    let mut root_pids = Vec::new();
    for c in &matched {
        if !root_pids.contains(&c.pid) {
            root_pids.push(c.pid);
        }
    }

    Some(KillTarget {
        display_name: labels[0].clone(),
        root_pids,
        window_count: matched.len(),
        match_tier,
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

    #[test]
    fn matches_tray_tooltips_and_rejects_protected_or_ambiguous_candidates() {
        let candidates = vec![
            TrayProcessCandidate {
                pid: 1100,
                exe_path: r"C:\Users\demo\AppData\Local\Microsoft\OneDrive\OneDrive.exe".into(),
                file_description: Some("Microsoft OneDrive".into()),
                product_name: Some("Microsoft OneDrive".into()),
                window_title: None,
            },
            TrayProcessCandidate {
                pid: 2200,
                exe_path: r"C:\Program Files\Discord\Discord.exe".into(),
                file_description: Some("Discord".into()),
                product_name: Some("Discord".into()),
                window_title: Some("Discord".into()),
            },
            TrayProcessCandidate {
                pid: 3300,
                exe_path: r"C:\Users\demo\AppData\Local\RustEndTask\bin\ret-host.exe".into(),
                file_description: Some("RustEndTask Host".into()),
                product_name: Some("RustEndTask".into()),
                window_title: Some("RustEndTask Host".into()),
            },
            TrayProcessCandidate {
                pid: 4401,
                exe_path: r"C:\Apps\Alpha\Helper.exe".into(),
                file_description: Some("Common Tool Alpha".into()),
                product_name: Some("Common Tool".into()),
                window_title: None,
            },
            TrayProcessCandidate {
                pid: 4402,
                exe_path: r"C:\Apps\Beta\Other.exe".into(),
                file_description: Some("Common Tool Beta".into()),
                product_name: Some("Common Tool".into()),
                window_title: None,
            },
        ];

        // Multi-line + status suffix tooltip extracts leading label and matches OneDrive.exe exactly.
        let od = match_tray_tooltip("OneDrive - Personal\nUp to date", &candidates, 9999)
            .expect("OneDrive tooltip should match");
        assert_eq!(od.root_pids, vec![1100]);
        assert_eq!(od.match_tier, MatchTier::TrayTooltipExact);
        assert_eq!(od.display_name, "OneDrive - Personal");

        // Tooltip without an exact separator match falls back to prefix matching on a single exe image.
        let od_prefix = match_tray_tooltip("Microsoft OneDrive Sync\nUp to date", &candidates, 9999)
            .expect("OneDrive prefix tooltip should match");
        assert_eq!(od_prefix.root_pids, vec![1100]);
        assert_eq!(od_prefix.match_tier, MatchTier::TrayTooltipPrefix);

        // Exact exe stem / product name match.
        let dc = match_tray_tooltip("Discord - Connected (Voice)", &candidates, 9999)
            .expect("Discord tooltip should match");
        assert_eq!(dc.root_pids, vec![2200]);
        assert_eq!(dc.match_tier, MatchTier::TrayTooltipExact);

        // Protected self icon must never match.
        assert!(match_tray_tooltip(
            "RustEndTask (タスクバー右クリックでタスクを終了)",
            &candidates,
            3300,
        )
        .is_none());

        // Ambiguous exact or prefix matches across distinct exe images must return None.
        assert!(match_tray_tooltip("Common Tool", &candidates, 9999).is_none());
        assert!(match_tray_tooltip("Common", &candidates, 9999).is_none());

        // Generic standalone or tiny tooltips must return None.
        assert!(match_tray_tooltip("Windows", &candidates, 9999).is_none());
        assert!(match_tray_tooltip("Microsoft", &candidates, 9999).is_none());
        assert!(match_tray_tooltip("x", &candidates, 9999).is_none());
    }

    #[test]
    fn matches_shell_cloaked_running_uwp_only_when_button_indicates_running_window() {
        let cloaked = vec![
            win(
                10,
                26488,
                r"C:\Windows\SystemApps\Microsoft.SecHealthUI_8wekyb3d8bbwe\SecHealthUI.exe",
                "Windows セキュリティ",
                Some("Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI"),
                Some("Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI"),
                Some("Windows Security"),
            ),
            win(
                11,
                27000,
                r"C:\Program Files\WindowsApps\Microsoft.WindowsStore\WinStore.App.exe",
                "Microsoft Store",
                Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
                Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App"),
                Some("Microsoft Store"),
            ),
        ];

        let running_sec = TaskbarButton {
            automation_id: "Appid: Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI".into(),
            expanded_appid: Some("Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI".into()),
            name: "Windows セキュリティ - 1 個の実行中ウィンドウ".into(),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        let sec_hit = match_cloaked_taskbar_button(&running_sec, &cloaked, 9999)
            .expect("running cloaked SecHealthUI should match at ExactAumid");
        assert_eq!(sec_hit.root_pids, vec![26488]);
        assert_eq!(sec_hit.match_tier, MatchTier::ExactAumid);

        // Pinned-not-running Store app must return None even if suspended/cloaked UWP process exists.
        let pinned_store = TaskbarButton {
            automation_id: "Appid: Microsoft.WindowsStore_8wekyb3d8bbwe!App".into(),
            expanded_appid: Some("Microsoft.WindowsStore_8wekyb3d8bbwe!App".into()),
            name: "Microsoft Store 固定済み".into(),
            class_name: "Taskbar.TaskListButtonAutomationPeer".into(),
            is_task_button: true,
        };
        assert!(match_cloaked_taskbar_button(&pinned_store, &cloaked, 9999).is_none());
    }
}
