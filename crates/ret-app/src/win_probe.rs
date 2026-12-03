use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use ret_core::matcher::{exe_filename, match_taskbar_button, KillTarget, RunningWindow, TaskbarButton};
use ret_core::overlay_state::Rect;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{
    CLSIDFromString, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetAncestor, GetClassNameW, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

use crate::reg::wide_null;

#[derive(Debug, Clone)]
pub struct ProbeRequest {
    pub req_id: u64,
    pub click_x: i32,
    pub click_y: i32,
    pub taskbar_rect: Rect,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub req_id: u64,
    pub click_x: i32,
    pub click_y: i32,
    pub taskbar_rect: Rect,
    pub target: Option<KillTarget>,
    pub jump_list: Option<(isize, Rect)>,
}

fn rect_from_win(r: RECT) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn window_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn query_process_image(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    if ok.is_ok() && len > 0 {
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        None
    }
}

fn query_process_aumid(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    let err = unsafe { GetApplicationUserModelId(handle, &mut len, PWSTR(buf.as_mut_ptr())) };
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    if err.0 == 0 && len > 1 {
        let end = (len as usize).saturating_sub(1).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..end]);
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

fn query_window_aumid(hwnd: HWND) -> Option<String> {
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd) }.ok()?;
    let prop = unsafe { store.GetValue(&PKEY_AppUserModel_ID) }.ok()?;
    let s = prop.to_string();
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn query_file_description_uncached(exe_path: &str) -> Option<String> {
    let path_w = wide_null(exe_path);
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_w.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    if unsafe {
        GetFileVersionInfoW(
            PCWSTR(path_w.as_ptr()),
            0,
            size,
            data.as_mut_ptr().cast(),
        )
    }
    .is_err()
    {
        return None;
    }

    let mut pairs: Vec<(u16, u16)> = Vec::new();
    let trans_sub = wide_null(r"\VarFileInfo\Translation");
    let mut trans_ptr = std::ptr::null_mut();
    let mut trans_len = 0u32;
    if unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(trans_sub.as_ptr()),
            &mut trans_ptr,
            &mut trans_len,
        )
    }
    .as_bool()
        && !trans_ptr.is_null()
        && trans_len >= 4
    {
        let count = (trans_len as usize) / 4;
        let words = unsafe { std::slice::from_raw_parts(trans_ptr.cast::<u16>(), count * 2) };
        for [lang, cp] in words.as_chunks::<2>().0 {
            pairs.push((*lang, *cp));
        }
    }
    pairs.push((0x0409, 0x04B0));
    pairs.push((0x0411, 0x04B0));

    for (lang, cp) in pairs {
        for field in ["FileDescription", "ProductName"] {
            let sub = format!(r"\StringFileInfo\{lang:04X}{cp:04X}\{field}");
            let sub_w = wide_null(&sub);
            let mut val_ptr = std::ptr::null_mut();
            let mut val_len = 0u32;
            let ok = unsafe {
                VerQueryValueW(
                    data.as_ptr().cast(),
                    PCWSTR(sub_w.as_ptr()),
                    &mut val_ptr,
                    &mut val_len,
                )
            };
            if ok.as_bool() && !val_ptr.is_null() && val_len > 1 {
                let slice =
                    unsafe { std::slice::from_raw_parts(val_ptr.cast::<u16>(), val_len as usize) };
                let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

pub fn is_point_on_taskbar(x: i32, y: i32) -> Option<Rect> {
    let hit = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit.is_invalid() {
        return None;
    }
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    let candidate = if root.is_invalid() { hit } else { root };
    let cls = window_class_name(candidate);
    if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
        let mut r = RECT::default();
        if unsafe { GetWindowRect(candidate, &mut r) }.is_ok() {
            let rect = rect_from_win(r);
            if rect.contains(x, y) {
                return Some(rect);
            }
        }
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(candidate, Some(&mut pid));
    }
    let is_explorer = query_process_image(pid)
        .is_some_and(|p| exe_filename(&p).eq_ignore_ascii_case("explorer.exe"));
    if !is_explorer {
        return None;
    }

    struct SearchState {
        x: i32,
        y: i32,
        found: Option<Rect>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut SearchState);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() {
                let rect = rect_from_win(r);
                if rect.contains(st.x, st.y) {
                    st.found = Some(rect);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }
    let mut state = SearchState { x, y, found: None };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&mut state as *mut SearchState).cast::<std::ffi::c_void>() as isize));
    }
    state.found
}

pub fn monitor_info_for_point(x: i32, y: i32) -> (Rect, Rect, u32) {
    let hmon = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mon, work) = if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        (rect_from_win(info.rcMonitor), rect_from_win(info.rcWork))
    } else {
        let fallback = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        (fallback, fallback)
    };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let dpi = if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
    {
        dpi_x.max(96)
    } else {
        96
    };
    (mon, work, dpi)
}

fn unwrap_uwp_child_pid(frame_hwnd: HWND, host_pid: u32) -> Option<u32> {
    struct ChildSearch {
        host_pid: u32,
        real_pid: Option<u32>,
    }
    unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut ChildSearch);
        let mut cpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut cpid));
        if cpid > 4 && cpid != st.host_pid {
            st.real_pid = Some(cpid);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state = ChildSearch {
        host_pid,
        real_pid: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            frame_hwnd,
            Some(child_proc),
            LPARAM((&mut state as *mut ChildSearch).cast::<std::ffi::c_void>() as isize),
        );
    }
    state.real_pid
}

pub fn enumerate_running_windows(desc_cache: &mut HashMap<String, Option<String>>) -> Vec<RunningWindow> {
    struct EnumCtx<'a> {
        windows: Vec<RunningWindow>,
        desc_cache: &'a mut HashMap<String, Option<String>>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
        if GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid())
            && (ex_style & WS_EX_APPWINDOW.0) == 0
        {
            return BOOL(1);
        }

        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid <= 4 {
            return BOOL(1);
        }

        let Some(mut exe_path) = query_process_image(pid) else {
            return BOOL(1);
        };
        if exe_filename(&exe_path).eq_ignore_ascii_case("applicationframehost.exe") {
            if let Some(real_pid) = unwrap_uwp_child_pid(hwnd, pid) {
                if let Some(real_exe) = query_process_image(real_pid) {
                    pid = real_pid;
                    exe_path = real_exe;
                }
            }
        }

        let window_title = window_text(hwnd);
        let window_aumid = query_window_aumid(hwnd);
        let process_aumid = query_process_aumid(pid);

        if window_title.is_empty() && window_aumid.is_none() && process_aumid.is_none() {
            return BOOL(1);
        }

        let key = exe_path.to_ascii_lowercase();
        let file_description = if let Some(cached) = ctx.desc_cache.get(&key) {
            cached.clone()
        } else {
            let queried = query_file_description_uncached(&exe_path);
            ctx.desc_cache.insert(key, queried.clone());
            queried
        };

        ctx.windows.push(RunningWindow {
            hwnd: hwnd.0 as isize,
            pid,
            exe_path,
            window_title,
            window_aumid,
            process_aumid,
            file_description,
        });
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        windows: Vec::new(),
        desc_cache,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut EnumCtx<'_>).cast::<std::ffi::c_void>() as isize),
        );
    }
    ctx.windows
}

pub fn find_jump_list_popup(
    click_x: i32,
    click_y: i32,
    taskbar_rect: Rect,
) -> Option<(isize, Rect)> {
    struct PopupCtx {
        click_x: i32,
        click_y: i32,
        taskbar_rect: Rect,
        best: Option<(i64, isize, Rect)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut PopupCtx);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        let is_popup_cls = matches!(
            cls.as_str(),
            "Xaml_WindowedPopupClass"
                | "Windows.UI.Core.CoreWindow"
                | "DV2ControlHost"
                | "LauncherTipWnd"
                | "#32768"
        );
        if !is_popup_cls {
            return BOOL(1);
        }

        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return BOOL(1);
        }
        let rect = rect_from_win(r);
        if rect == ctx.taskbar_rect {
            return BOOL(1);
        }
        let w = rect.width();
        let h = rect.height();
        if !(100..=720).contains(&w) || !(36..=1200).contains(&h) {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Some(exe) = query_process_image(pid) else {
            return BOOL(1);
        };
        let fname = exe_filename(&exe);
        let is_shell_owner = fname.eq_ignore_ascii_case("explorer.exe")
            || fname.eq_ignore_ascii_case("shellexperiencehost.exe")
            || fname.eq_ignore_ascii_case("startmenuexperiencehost.exe");
        if !is_shell_owner {
            return BOOL(1);
        }

        let cx = (rect.left + rect.right) / 2;
        let cy = (rect.top + rect.bottom) / 2;
        let dx = (cx - ctx.click_x).abs() as i64;
        let edge_dist_x = if ctx.click_x >= rect.left && ctx.click_x <= rect.right {
            0
        } else {
            (ctx.click_x - rect.left)
                .abs()
                .min((ctx.click_x - rect.right).abs()) as i64
        };
        let edge_dist_y = (ctx.click_y - rect.bottom)
            .abs()
            .min((ctx.click_y - rect.top).abs()) as i64;
        if edge_dist_x > 420 || edge_dist_y > 420 {
            return BOOL(1);
        }

        let score = dx + (cy - ctx.click_y).abs() as i64;
        if ctx.best.is_none_or(|(best_score, _, _)| score < best_score) {
            ctx.best = Some((score, hwnd.0 as isize, rect));
        }
        BOOL(1)
    }

    let mut ctx = PopupCtx {
        click_x,
        click_y,
        taskbar_rect,
        best: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut PopupCtx).cast::<std::ffi::c_void>() as isize),
        );
    }
    ctx.best.map(|(_, hwnd, rect)| (hwnd, rect))
}

fn expand_known_folder_appid(raw_aid: &str) -> Option<String> {
    let trimmed = raw_aid
        .trim()
        .strip_prefix("Appid:")
        .or_else(|| raw_aid.trim().strip_prefix("appid:"))
        .unwrap_or(raw_aid.trim())
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        if let Some(close_idx) = trimmed.find('}') {
            let guid_str = &trimmed[..=close_idx];
            let guid_w = wide_null(guid_str);
            if let Ok(guid) = unsafe { CLSIDFromString(PCWSTR(guid_w.as_ptr())) } {
                if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) } {
                    let base = unsafe { pwstr.to_string() }.unwrap_or_default();
                    unsafe { CoTaskMemFree(Some(pwstr.as_ptr().cast())) };
                    if !base.is_empty() {
                        let rest = trimmed[close_idx + 1..].trim_start_matches(['\\', '/']);
                        return Some(if rest.is_empty() {
                            base
                        } else {
                            format!("{}\\{}", base.trim_end_matches(['\\', '/']), rest)
                        });
                    }
                }
            }
        }
    }
    Some(trimmed.to_string())
}

fn is_non_app_taskbar_control(aid: &str, cls: &str) -> bool {
    let check = |s: &str| -> bool {
        let low = s.to_ascii_lowercase();
        low.contains("startbutton")
            || low.contains("searchbutton")
            || low.contains("taskviewbutton")
            || low.contains("widgetsbutton")
            || low.contains("chatbutton")
            || low.contains("systemtray")
            || low.contains("notifyicon")
            || low.contains("clockbutton")
            || low.contains("trayclock")
            || low.contains("showdesktop")
            || low.contains("actioncenter")
            || low.contains("inputindicator")
            || low.contains("chevron")
    };
    check(aid) || check(cls)
}

fn probe_taskbar_button(
    uia: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    x: i32,
    y: i32,
) -> Option<TaskbarButton> {
    let mut cur: IUIAutomationElement = unsafe { uia.ElementFromPoint(POINT { x, y }) }.ok()?;
    let mut fallback: Option<(String, String, String)> = None;

    for _ in 0..7 {
        let aid = unsafe { cur.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let name = unsafe { cur.CurrentName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let cls = unsafe { cur.CurrentClassName() }
            .map(|b| b.to_string())
            .unwrap_or_default();

        if is_non_app_taskbar_control(&aid, &cls) {
            return None;
        }

        let has_appid = aid
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("Appid:"));
        let is_win11_btn = cls.contains("TaskListButton");
        if has_appid || is_win11_btn {
            let expanded_appid = expand_known_folder_appid(&aid);
            return Some(TaskbarButton {
                automation_id: aid,
                name,
                expanded_appid,
                class_name: cls,
                is_task_button: true,
            });
        }

        if fallback.is_none() && (!name.trim().is_empty() || !aid.trim().is_empty()) {
            fallback = Some((aid.clone(), name.clone(), cls.clone()));
        }

        if (cls == "MSTaskListWClass" || aid == "TaskbarFrame") && fallback.is_some() {
            let (faid, fname, fcls) = fallback?;
            let expanded_appid = expand_known_folder_appid(&faid);
            return Some(TaskbarButton {
                automation_id: faid,
                name: fname,
                expanded_appid,
                class_name: fcls,
                is_task_button: true,
            });
        }

        match unsafe { walker.GetParentElement(&cur) } {
            Ok(parent) => cur = parent,
            Err(_) => break,
        }
    }

    None
}

pub fn spawn_uia_worker(
    latest_req_id: Arc<AtomicU64>,
    on_result: Arc<dyn Fn(ProbeResult) + Send + Sync>,
) -> mpsc::SyncSender<ProbeRequest> {
    let (tx, rx) = mpsc::sync_channel::<ProbeRequest>(16);
    let self_pid = unsafe { GetCurrentProcessId() };

    thread::Builder::new()
        .name("ret-uia-worker".into())
        .spawn(move || {
            let coinit = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let should_uninit = coinit.is_ok();

            let uia: Option<IUIAutomation> =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }.ok();
            let walker: Option<IUIAutomationTreeWalker> =
                uia.as_ref().and_then(|u| unsafe { u.ControlViewWalker() }.ok());
            let mut desc_cache: HashMap<String, Option<String>> = HashMap::new();

            while let Ok(mut req) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    req = newer;
                }
                if req.req_id != latest_req_id.load(Ordering::Acquire) {
                    continue;
                }

                let button = match (&uia, &walker) {
                    (Some(u), Some(w)) => probe_taskbar_button(u, w, req.click_x, req.click_y),
                    _ => None,
                };

                let target = button.and_then(|btn| {
                    let windows = enumerate_running_windows(&mut desc_cache);
                    match_taskbar_button(&btn, &windows, self_pid)
                });

                let mut jump_list = None;
                if target.is_some() {
                    let deadline = Instant::now() + Duration::from_millis(220);
                    loop {
                        if req.req_id != latest_req_id.load(Ordering::Acquire) {
                            break;
                        }
                        if let Some(found) =
                            find_jump_list_popup(req.click_x, req.click_y, req.taskbar_rect)
                        {
                            jump_list = Some(found);
                            break;
                        }
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                }

                if req.req_id == latest_req_id.load(Ordering::Acquire) {
                    on_result(ProbeResult {
                        req_id: req.req_id,
                        click_x: req.click_x,
                        click_y: req.click_y,
                        taskbar_rect: req.taskbar_rect,
                        target,
                        jump_list,
                    });
                }
            }

            if should_uninit {
                unsafe { CoUninitialize() };
            }
        })
        .expect("failed to spawn ret-uia-worker thread");

    tx
}
