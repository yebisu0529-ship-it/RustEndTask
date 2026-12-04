use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use ret_core::freeze_guard::FrozenObservation;
use ret_core::matcher::{
    exe_filename, is_protected_process, match_cloaked_taskbar_button, match_taskbar_button,
    match_tray_tooltip, pick_best_hit_rect, KillTarget, MatchTier, RunningWindow, TaskbarButton,
    TrayProcessCandidate,
};
use ret_core::overlay_state::{compute_close_button_rect, detect_taskbar_edge, scale_px, Rect, TaskbarEdge};
use serde::Serialize;
use windows::core::{PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, SetLastError, BOOL, ERROR_ACCESS_DENIED, HWND, LPARAM, POINT, RECT,
    WIN32_ERROR, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS,
};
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
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTreeWalker, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetAncestor, GetClassNameW, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, IsZoomed, SendMessageTimeoutW,
    WindowFromPoint, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HTCLOSE, HTHELP, HTMAXBUTTON,
    HTMINBUTTON, SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_NCHITTEST, WS_CAPTION, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_LAYOUTRTL, WS_EX_TOOLWINDOW, WS_SYSMENU,
};

use crate::diag::log_line;
use crate::killer::snapshot_processes;
use crate::reg::wide_null;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickSurface {
    Taskbar,
    TrayOverflow,
    WindowCloseButton,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    PreCapture,
    ShowOnRelease,
}

#[derive(Debug, Clone)]
pub struct ProbeRequest {
    pub kind: ProbeKind,
    pub req_id: u64,
    pub surface: ClickSurface,
    pub click_x: i32,
    pub click_y: i32,
    pub taskbar_hwnd: isize,
    pub taskbar_rect: Rect,
    pub ignore_hwnd: isize,
    pub pre_existing_hwnds: Vec<isize>,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub req_id: u64,
    pub surface: ClickSurface,
    pub click_x: i32,
    pub click_y: i32,
    pub taskbar_rect: Rect,
    pub target: Option<KillTarget>,
    pub jump_list: Option<(isize, Rect)>,
    pub watch_hwnd: Option<isize>,
    pub popup_is_menu: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskbarButtonProbe {
    pub taskbar_class: String,
    pub automation_id: String,
    pub expanded_appid: Option<String>,
    pub class_name: String,
    pub name: String,
    pub rect: Rect,
    pub matched_target: Option<KillTarget>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskbarProbeReport {
    pub running_window_count: usize,
    pub buttons: Vec<TaskbarButtonProbe>,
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

#[derive(Debug, Clone, Default)]
pub struct VersionInfo {
    pub file_description: Option<String>,
    pub product_name: Option<String>,
}

fn query_version_info_uncached(exe_path: &str) -> VersionInfo {
    let path_w = wide_null(exe_path);
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_w.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return VersionInfo::default();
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
        return VersionInfo::default();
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

    let mut info = VersionInfo::default();
    for (lang, cp) in pairs {
        for (slot, field) in [
            (&mut info.file_description, "FileDescription"),
            (&mut info.product_name, "ProductName"),
        ] {
            if slot.is_some() {
                continue;
            }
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
                    *slot = Some(text);
                }
            }
        }
        if info.file_description.is_some() && info.product_name.is_some() {
            break;
        }
    }
    info
}

fn cached_version_info(
    desc_cache: &mut HashMap<String, VersionInfo>,
    exe_path: &str,
) -> VersionInfo {
    let key = exe_path.to_ascii_lowercase();
    if let Some(cached) = desc_cache.get(&key) {
        return cached.clone();
    }
    let queried = query_version_info_uncached(exe_path);
    desc_cache.insert(key, queried.clone());
    queried
}

pub fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    ok.is_ok() && cloaked != 0
}

fn find_visible_taskbars() -> Vec<(isize, String, Rect)> {
    struct TrayList(Vec<(isize, String, Rect)>);
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut TrayList);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() {
                list.0.push((hwnd.0 as isize, cls, rect_from_win(r)));
            }
        }
        BOOL(1)
    }
    let mut trays = TrayList(Vec::new());
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut trays as *mut TrayList).cast::<std::ffi::c_void>() as isize),
        );
    }
    trays.0
}

pub fn is_point_on_taskbar(x: i32, y: i32) -> Option<(isize, Rect)> {
    let trays = find_visible_taskbars();
    let (tb_hwnd, _, tb_rect) = trays.into_iter().find(|(_, _, r)| r.contains(x, y))?;

    let hit = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit.is_invalid() {
        return Some((tb_hwnd, tb_rect));
    }
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    let candidate = if root.is_invalid() { hit } else { root };
    let cls = window_class_name(candidate);
    if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
        return Some((tb_hwnd, tb_rect));
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(candidate, Some(&mut pid));
    }
    let exe = query_process_image(pid).unwrap_or_default();
    let fname = exe_filename(&exe);
    let is_shell = fname.eq_ignore_ascii_case("explorer.exe")
        || fname.eq_ignore_ascii_case("shellexperiencehost.exe")
        || fname.eq_ignore_ascii_case("startmenuexperiencehost.exe")
        || fname.eq_ignore_ascii_case("ret-host.exe");
    if is_shell {
        Some((tb_hwnd, tb_rect))
    } else {
        log_line(&format!(
            "taskbar check ({x},{y}) obscured by cls={cls} exe={fname}"
        ));
        None
    }
}

fn find_visible_overflow_flyouts() -> Vec<(isize, String, Rect)> {
    struct FlyoutList(Vec<(isize, String, Rect)>);
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut FlyoutList);
        if !IsWindowVisible(hwnd).as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if cls == "TopLevelWindowForOverflowXamlIsland" || cls == "NotifyIconOverflowWindow" {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let is_explorer = query_process_image(pid)
                .is_some_and(|exe| exe_filename(&exe).eq_ignore_ascii_case("explorer.exe"));
            if is_explorer {
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_ok() {
                    let rect = rect_from_win(r);
                    if rect.width() > 0 && rect.height() > 0 {
                        list.0.push((hwnd.0 as isize, cls, rect));
                    }
                }
            }
        }
        BOOL(1)
    }
    let mut flyouts = FlyoutList(Vec::new());
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut flyouts as *mut FlyoutList).cast::<std::ffi::c_void>() as isize),
        );
    }
    flyouts.0
}

fn query_visible_frame(hwnd: HWND, monitor: Rect) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    let mut frame = if ok.is_ok() {
        rect_from_win(r)
    } else {
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return None;
        }
        rect_from_win(r)
    };
    if unsafe { IsZoomed(hwnd) }.as_bool() {
        frame = Rect {
            left: frame.left.max(monitor.left),
            top: frame.top.max(monitor.top),
            right: frame.right.min(monitor.right),
            bottom: frame.bottom.min(monitor.bottom),
        };
    }
    if frame.width() > 0 && frame.height() > 0 {
        Some(frame)
    } else {
        None
    }
}

fn query_caption_button_bounds(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&mut r as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if ok.is_ok() {
        let rect = rect_from_win(r);
        if rect.width() > 0 && rect.height() > 0 {
            return Some(rect);
        }
    }
    None
}

type HungWindowFromGhostWindowFn = unsafe extern "system" fn(HWND) -> HWND;

fn hung_window_from_ghost(ghost_hwnd: HWND) -> Option<HWND> {
    static FN: OnceLock<Option<HungWindowFromGhostWindowFn>> = OnceLock::new();
    let func = FN.get_or_init(|| unsafe {
        let mod_w = wide_null("user32.dll");
        let hmod = GetModuleHandleW(PCWSTR(mod_w.as_ptr())).ok()?;
        let proc = GetProcAddress(hmod, PCSTR(c"HungWindowFromGhostWindow".as_ptr().cast()))?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            HungWindowFromGhostWindowFn,
        >(proc))
    });
    let f = (*func)?;
    let real = unsafe { f(ghost_hwnd) };
    if !real.is_invalid() && unsafe { IsWindow(real).as_bool() } {
        Some(real)
    } else {
        None
    }
}

fn is_shell_or_ret_class(cls: &str) -> bool {
    matches!(
        cls,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "Progman"
            | "WorkerW"
            | "#32768"
            | "Tooltips_class32"
            | "tooltips_class32"
            | "TaskListThumbnailWnd"
            | "SysShadow"
            | "RustEndTaskOverlay_v1"
            | "RustEndTaskFreezeCard_v1"
    )
}

fn resolve_window_pid_exe(hwnd: HWND) -> Option<(u32, String)> {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let mut exe_path = query_process_image(pid)?;
    if exe_filename(&exe_path).eq_ignore_ascii_case("applicationframehost.exe") {
        if let Some(real_pid) = unwrap_uwp_child_pid(hwnd, pid) {
            if let Some(real_exe) = query_process_image(real_pid) {
                pid = real_pid;
                exe_path = real_exe;
            }
        }
    }
    Some((pid, exe_path))
}

fn is_window_frozen(hwnd: HWND) -> bool {
    if unsafe { IsHungAppWindow(hwnd).as_bool() } {
        return true;
    }
    unsafe {
        SetLastError(WIN32_ERROR(0));
    }
    let mut res = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            0,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            200,
            Some(&mut res),
        )
    };
    if sent.0 == 0 {
        let err = unsafe { GetLastError() };
        // Under UIPI, probing an elevated window fails immediately with ERROR_ACCESS_DENIED.
        return err != ERROR_ACCESS_DENIED;
    }
    false
}

fn style_supports_window_close(style: u32) -> bool {
    ((style & (WS_SYSMENU.0 | WS_CAPTION.0)) != 0) && ((style & WS_CHILD.0) == 0)
}

fn hit_test_window_close_surface(
    x: i32,
    y: i32,
    ignore_hwnd: isize,
    self_pid: u32,
) -> Option<(isize, Rect)> {
    let hit = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit.is_invalid() {
        return None;
    }
    let root_anc = unsafe { GetAncestor(hit, GA_ROOT) };
    let root = if root_anc.is_invalid() { hit } else { root_anc };
    if root.is_invalid() || (root.0 as isize) == ignore_hwnd {
        return None;
    }
    if unsafe { !IsWindowVisible(root).as_bool() }
        || is_window_cloaked(root)
        || unsafe { IsIconic(root).as_bool() }
    {
        return None;
    }

    let cls = window_class_name(root);
    if is_shell_or_ret_class(&cls) {
        return None;
    }

    let is_ghost = cls == "Ghost";
    let target_hwnd = if is_ghost {
        hung_window_from_ghost(root)?
    } else {
        root
    };
    if (target_hwnd.0 as isize) == ignore_hwnd || unsafe { IsIconic(target_hwnd).as_bool() } {
        return None;
    }

    let style_hwnd = if is_ghost { target_hwnd } else { root };
    let style = unsafe { GetWindowLongW(style_hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongW(style_hwnd, GWL_EXSTYLE) } as u32;
    if !style_supports_window_close(style) {
        return None;
    }
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
        return None;
    }

    let (monitor, _, mon_dpi) = monitor_info_for_point(x, y);
    let win_dpi = unsafe { GetDpiForWindow(root) };
    let dpi = if win_dpi >= 96 { win_dpi } else { mon_dpi.max(96) };
    let visible_frame = query_visible_frame(root, monitor)?;
    if visible_frame.width() < scale_px(120, dpi) || visible_frame.height() < scale_px(60, dpi) {
        return None;
    }
    if (style & WS_CAPTION.0) == 0 && visible_frame == monitor {
        return None;
    }

    let is_rtl = (ex_style & WS_EX_LAYOUTRTL.0) != 0;
    let close_rect = compute_close_button_rect(
        visible_frame,
        query_caption_button_bounds(root),
        dpi,
        is_rtl,
    );
    if !close_rect.contains(x, y) {
        return None;
    }

    let (pid, exe_path) = resolve_window_pid_exe(target_hwnd)?;
    if is_protected_process(pid, &exe_path, self_pid) {
        return None;
    }

    Some((target_hwnd.0 as isize, close_rect))
}

pub fn scan_frozen_windows(self_pid: u32, ignore_hwnds: &[isize]) -> Vec<FrozenObservation> {
    struct Candidate {
        visible_hwnd: HWND,
        real_hwnd: HWND,
        is_ghost: bool,
    }
    struct EnumCtx<'a> {
        ignore_hwnds: &'a [isize],
        candidates: Vec<Candidate>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx<'_>);
        let raw = hwnd.0 as isize;
        if raw == 0 || ctx.ignore_hwnds.contains(&raw) {
            return BOOL(1);
        }
        if !IsWindowVisible(hwnd).as_bool()
            || is_window_cloaked(hwnd)
            || IsIconic(hwnd).as_bool()
        {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if is_shell_or_ret_class(&cls) {
            return BOOL(1);
        }
        let is_ghost = cls == "Ghost";
        let real_hwnd = if is_ghost {
            let Some(real) = hung_window_from_ghost(hwnd) else {
                return BOOL(1);
            };
            if ctx.ignore_hwnds.contains(&(real.0 as isize)) || IsIconic(real).as_bool() {
                return BOOL(1);
            }
            real
        } else {
            hwnd
        };

        let style = GetWindowLongW(real_hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(real_hwnd, GWL_EXSTYLE) as u32;
        if (style & WS_CHILD.0) != 0 {
            return BOOL(1);
        }
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
        if !is_ghost
            && GetWindow(real_hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid())
            && (ex_style & WS_EX_APPWINDOW.0) == 0
        {
            return BOOL(1);
        }

        let win_dpi = GetDpiForWindow(hwnd).max(96);
        let mut rect_win = RECT::default();
        let frame = {
            let mut ext = RECT::default();
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut ext as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
            {
                rect_from_win(ext)
            } else if GetWindowRect(hwnd, &mut rect_win).is_ok() {
                rect_from_win(rect_win)
            } else {
                return BOOL(1);
            }
        };
        if frame.width() < scale_px(120, win_dpi) || frame.height() < scale_px(60, win_dpi) {
            return BOOL(1);
        }

        ctx.candidates.push(Candidate {
            visible_hwnd: hwnd,
            real_hwnd,
            is_ghost,
        });
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        ignore_hwnds,
        candidates: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut EnumCtx<'_>).cast::<std::ffi::c_void>() as isize),
        );
    }

    let mut seen_pids = HashSet::new();
    let mut out = Vec::new();
    for cand in ctx.candidates {
        let Some((pid, exe_path)) = resolve_window_pid_exe(cand.real_hwnd) else {
            continue;
        };
        if is_protected_process(pid, &exe_path, self_pid) || !seen_pids.insert(pid) {
            continue;
        }
        if !cand.is_ghost && !is_window_frozen(cand.real_hwnd) {
            continue;
        }
        let creation_time = crate::killer::query_create_time(pid);
        if creation_time == 0 {
            continue;
        }
        let exe_name = exe_filename(&exe_path).to_string();
        let title_real = window_text(cand.real_hwnd);
        let title_vis = if title_real.trim().is_empty() && cand.is_ghost {
            window_text(cand.visible_hwnd)
        } else {
            String::new()
        };
        let display_name = if !title_real.trim().is_empty() {
            title_real.trim().to_string()
        } else if !title_vis.trim().is_empty() {
            title_vis.trim().to_string()
        } else {
            let vinfo = query_version_info_uncached(&exe_path);
            vinfo
                .file_description
                .or(vinfo.product_name)
                .unwrap_or_else(|| exe_name.clone())
        };
        out.push(FrozenObservation {
            pid,
            hwnd: cand.real_hwnd.0 as isize,
            exe_name,
            display_name,
            creation_time,
        });
    }
    out
}

pub fn is_window_still_frozen(hwnd_raw: isize, expected_pid: u32) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
    if unsafe { !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() } {
        return false;
    }
    let Some((pid, _)) = resolve_window_pid_exe(hwnd) else {
        return false;
    };
    if pid != expected_pid {
        return false;
    }
    is_window_frozen(hwnd)
}

pub fn find_click_surface(x: i32, y: i32, ignore_hwnd: isize) -> Option<(ClickSurface, isize, Rect)> {
    let flyouts = find_visible_overflow_flyouts();
    if let Some((ov_hwnd, _, ov_rect)) = flyouts.into_iter().find(|(_, _, r)| r.contains(x, y)) {
        let hit = unsafe { WindowFromPoint(POINT { x, y }) };
        if hit.is_invalid() {
            return Some((ClickSurface::TrayOverflow, ov_hwnd, ov_rect));
        }
        let root = unsafe { GetAncestor(hit, GA_ROOT) };
        let candidate = if root.is_invalid() { hit } else { root };
        if candidate.0 as isize == ov_hwnd {
            return Some((ClickSurface::TrayOverflow, ov_hwnd, ov_rect));
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(candidate, Some(&mut pid));
        }
        let exe = query_process_image(pid).unwrap_or_default();
        let fname = exe_filename(&exe);
        let is_shell = fname.eq_ignore_ascii_case("explorer.exe")
            || fname.eq_ignore_ascii_case("shellexperiencehost.exe")
            || fname.eq_ignore_ascii_case("ret-host.exe");
        if is_shell {
            return Some((ClickSurface::TrayOverflow, ov_hwnd, ov_rect));
        }
        let cls = window_class_name(candidate);
        log_line(&format!(
            "overflow check ({x},{y}) obscured by cls={cls} exe={fname}"
        ));
        return None;
    }

    if let Some((h, r)) = is_point_on_taskbar(x, y) {
        return Some((ClickSurface::Taskbar, h, r));
    }

    let self_pid = unsafe { GetCurrentProcessId() };
    hit_test_window_close_surface(x, y, ignore_hwnd, self_pid)
        .map(|(h, r)| (ClickSurface::WindowCloseButton, h, r))
}

pub fn snapshot_visible_top_level_hwnds() -> Vec<isize> {
    struct HwndList(Vec<isize>);
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut HwndList);
        if IsWindowVisible(hwnd).as_bool() && !is_window_cloaked(hwnd) {
            list.0.push(hwnd.0 as isize);
        }
        BOOL(1)
    }
    let mut hwnds = HwndList(Vec::with_capacity(64));
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut hwnds as *mut HwndList).cast::<std::ffi::c_void>() as isize),
        );
    }
    hwnds.0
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

pub fn enumerate_windows_split(
    desc_cache: &mut HashMap<String, VersionInfo>,
) -> (Vec<RunningWindow>, Vec<RunningWindow>) {
    struct EnumCtx<'a> {
        visible: Vec<RunningWindow>,
        shell_cloaked: Vec<RunningWindow>,
        desc_cache: &'a mut HashMap<String, VersionInfo>,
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
        // Keep visible (0) and shell-cloaked (2: DWM_CLOAKED_SHELL) windows so minimized/hidden UWP apps remain killable.
        if cloaked != 0 && cloaked != 2 {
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

        let vinfo = cached_version_info(ctx.desc_cache, &exe_path);
        let file_description = vinfo.file_description.or(vinfo.product_name);

        let entry = RunningWindow {
            hwnd: hwnd.0 as isize,
            pid,
            exe_path,
            window_title,
            window_aumid,
            process_aumid,
            file_description,
        };
        if cloaked == 0 {
            ctx.visible.push(entry);
        } else {
            ctx.shell_cloaked.push(entry);
        }
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        visible: Vec::new(),
        shell_cloaked: Vec::new(),
        desc_cache,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut EnumCtx<'_>).cast::<std::ffi::c_void>() as isize),
        );
    }
    (ctx.visible, ctx.shell_cloaked)
}

pub fn enumerate_running_windows(desc_cache: &mut HashMap<String, VersionInfo>) -> Vec<RunningWindow> {
    enumerate_windows_split(desc_cache).0
}

fn jump_list_probe_points(
    click_x: i32,
    click_y: i32,
    taskbar: Rect,
    monitor: Rect,
    dpi: u32,
) -> [POINT; 2] {
    let edge = detect_taskbar_edge(taskbar, monitor);
    [24, 72].map(|offset| {
        let d = scale_px(offset, dpi);
        let (x, y) = match edge {
            TaskbarEdge::Bottom => (click_x, taskbar.top - d),
            TaskbarEdge::Top => (click_x, taskbar.bottom + d),
            TaskbarEdge::Left => (taskbar.right + d, click_y),
            TaskbarEdge::Right => (taskbar.left - d, click_y),
        };
        POINT { x, y }
    })
}

fn is_known_jump_list_class(class: &str) -> bool {
    matches!(
        class,
        "Xaml_WindowedPopupClass"
            | "Windows.UI.Core.CoreWindow"
            | "DV2ControlHost"
            | "LauncherTipWnd"
            | "#32768"
    )
}

pub fn find_jump_list_popup(
    click_x: i32,
    click_y: i32,
    taskbar_rect: Rect,
    ignore_hwnd: isize,
) -> Option<(isize, Rect)> {
    struct PopupCtx {
        click_x: i32,
        click_y: i32,
        taskbar_rect: Rect,
        ignore_hwnd: isize,
        best: Option<(i64, isize, Rect, String, String)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut PopupCtx);
        if hwnd.0 as isize == ctx.ignore_hwnd {
            return BOOL(1);
        }
        if !IsWindowVisible(hwnd).as_bool() || is_window_cloaked(hwnd) {
            return BOOL(1);
        }
        let cls = window_class_name(hwnd);
        if matches!(
            cls.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Progman"
                | "WorkerW"
                | "CabinetWClass"
                | "TaskListThumbnailWnd"
                | "Shell_InputSwitchTopLevelWindow"
                | "Tooltips_class32"
        ) {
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

        let known_cls = is_known_jump_list_class(&cls);
        let class_penalty = if known_cls { 0 } else { 500 };
        let score = dx + (cy - ctx.click_y).abs() as i64 + class_penalty;
        if ctx.best.as_ref().is_none_or(|(best_score, _, _, _, _)| score < *best_score) {
            ctx.best = Some((
                score,
                hwnd.0 as isize,
                rect,
                cls,
                fname.to_string(),
            ));
        }
        BOOL(1)
    }

    let mut ctx = PopupCtx {
        click_x,
        click_y,
        taskbar_rect,
        ignore_hwnd,
        best: None,
    };
    let (monitor, _, dpi) = monitor_info_for_point(click_x, click_y);
    unsafe {
        let context = LPARAM((&mut ctx as *mut PopupCtx).cast::<std::ffi::c_void>() as isize);
        // Windows 11 shell popups can receive input without appearing in EnumWindows.
        // The farther point stays beyond the fallback overlay when it is already visible.
        for point in jump_list_probe_points(click_x, click_y, taskbar_rect, monitor, dpi) {
            if !monitor.contains(point.x, point.y) {
                continue;
            }
            let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
            if !root.is_invalid() && is_known_jump_list_class(&window_class_name(root)) {
                let _ = enum_proc(root, context);
                if ctx.best.is_some() {
                    break;
                }
            }
        }
        if ctx.best.is_none() {
            let _ = EnumWindows(Some(enum_proc), context);
        }
    }
    ctx.best.map(|(_, hwnd, rect, cls, exe)| {
        log_line(&format!(
            "jl found hwnd=0x{hwnd:X} cls={cls} exe={exe} rect=({},{},{},{})",
            rect.left, rect.top, rect.right, rect.bottom
        ));
        (hwnd, rect)
    })
}

#[derive(Debug, Clone)]
struct TrayPopupInfo {
    hwnd: isize,
    rect: Rect,
    pid: u32,
    exe_path: String,
    class_name: String,
}

fn is_non_menu_tray_class(class: &str) -> bool {
    matches!(
        class,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TopLevelWindowForOverflowXamlIsland"
            | "NotifyIconOverflowWindow"
            | "Progman"
            | "WorkerW"
            | "TaskListThumbnailWnd"
            | "Tooltips_class32"
            | "tooltips_class32"
            | "Shell_InputSwitchTopLevelWindow"
            | "XamlExplorerHostWindow"
            | "ControlCenterWindow"
            | "SysShadow"
    )
}

fn find_tray_context_menu(
    click_x: i32,
    click_y: i32,
    overflow_hwnd: isize,
    overflow_rect: Rect,
    ignore_hwnd: isize,
    pre_existing_hwnds: &[isize],
    self_pid: u32,
) -> (Option<TrayPopupInfo>, bool) {
    struct TrayMenuCtx<'a> {
        click_x: i32,
        click_y: i32,
        overflow_hwnd: isize,
        overflow_rect: Rect,
        ignore_hwnd: isize,
        pre_existing_hwnds: &'a [isize],
        self_pid: u32,
        seen: Vec<isize>,
        saw_protected_menu: bool,
        best: Option<(i64, TrayPopupInfo)>,
    }

    fn inspect_hwnd(ctx: &mut TrayMenuCtx<'_>, hwnd: HWND) {
        let raw = hwnd.0 as isize;
        if raw == 0 || raw == ctx.ignore_hwnd || raw == ctx.overflow_hwnd {
            return;
        }
        if ctx.seen.contains(&raw) {
            return;
        }
        ctx.seen.push(raw);

        if unsafe { !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() }
            || is_window_cloaked(hwnd)
        {
            return;
        }
        let cls = window_class_name(hwnd);
        if is_non_menu_tray_class(&cls) {
            return;
        }

        let mut r = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return;
        }
        let rect = rect_from_win(r);
        if rect == ctx.overflow_rect {
            return;
        }
        let w = rect.width();
        let h = rect.height();
        if !(60..=900).contains(&w) || !(20..=1200).contains(&h) {
            return;
        }

        let edge_dist_x = if ctx.click_x >= rect.left && ctx.click_x <= rect.right {
            0
        } else {
            (ctx.click_x - rect.left)
                .abs()
                .min((ctx.click_x - rect.right).abs()) as i64
        };
        let edge_dist_y = if ctx.click_y >= rect.top && ctx.click_y <= rect.bottom {
            0
        } else {
            (ctx.click_y - rect.top)
                .abs()
                .min((ctx.click_y - rect.bottom).abs()) as i64
        };
        if edge_dist_x > 240 || edge_dist_y > 240 {
            return;
        }

        let is_fresh = !ctx.pre_existing_hwnds.contains(&raw) || cls == "#32768";
        if !is_fresh {
            return;
        }

        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let Some(exe_path) = query_process_image(pid) else {
            return;
        };

        // Never let Explorer's hover tooltip popup steal or cancel a tray click.
        if cls == "Xaml_WindowedPopupClass"
            && exe_filename(&exe_path).eq_ignore_ascii_case("explorer.exe")
        {
            return;
        }

        if is_protected_process(pid, &exe_path, ctx.self_pid) {
            if pid == ctx.self_pid || cls == "#32768" || cls == "DV2ControlHost" {
                ctx.saw_protected_menu = true;
            }
            return;
        }

        let cx = (rect.left + rect.right) / 2;
        let cy = (rect.top + rect.bottom) / 2;
        let class_penalty = if cls == "#32768" { 0 } else { 200 };
        let score = edge_dist_x
            + edge_dist_y
            + (cx - ctx.click_x).abs() as i64
            + (cy - ctx.click_y).abs() as i64
            + class_penalty;

        if ctx.best.as_ref().is_none_or(|(best_score, _)| score < *best_score) {
            ctx.best = Some((
                score,
                TrayPopupInfo {
                    hwnd: raw,
                    rect,
                    pid,
                    exe_path,
                    class_name: cls,
                },
            ));
        }
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut TrayMenuCtx<'_>);
        inspect_hwnd(ctx, hwnd);
        BOOL(1)
    }

    let mut ctx = TrayMenuCtx {
        click_x,
        click_y,
        overflow_hwnd,
        overflow_rect,
        ignore_hwnd,
        pre_existing_hwnds,
        self_pid,
        seen: Vec::with_capacity(64),
        saw_protected_menu: false,
        best: None,
    };

    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut TrayMenuCtx<'_>).cast::<std::ffi::c_void>() as isize),
        );
        for (dx, dy) in [(0, 0), (-16, -16), (-16, 16), (16, -16), (16, 16)] {
            let pt = POINT {
                x: click_x + dx,
                y: click_y + dy,
            };
            let hit = WindowFromPoint(pt);
            if !hit.is_invalid() {
                let root = GetAncestor(hit, GA_ROOT);
                inspect_hwnd(&mut ctx, if root.is_invalid() { hit } else { root });
            }
        }
    }

    (ctx.best.map(|(_, info)| info), ctx.saw_protected_menu)
}

fn collect_tray_overflow_candidates(
    uia: &IUIAutomation,
    overflow_hwnd: isize,
    overflow_rect: Rect,
) -> Vec<(Rect, String)> {
    let mut out = Vec::new();
    let Ok(root) = (unsafe { uia.ElementFromHandle(HWND(overflow_hwnd as *mut std::ffi::c_void)) })
    else {
        return out;
    };
    let Ok(cond) = (unsafe { uia.CreateTrueCondition() }) else {
        return out;
    };
    let Ok(arr) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else {
        return out;
    };
    let len = unsafe { arr.Length() }.unwrap_or(0);
    for i in 0..len {
        let Ok(el) = (unsafe { arr.GetElement(i) }) else {
            continue;
        };
        let aid = unsafe { el.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let ctrl_type = unsafe { el.CurrentControlType() }.unwrap_or_default();
        let cls = unsafe { el.CurrentClassName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let is_tray_btn = ctrl_type == UIA_ButtonControlTypeId
            || cls.contains("NormalButton")
            || cls.contains("NotifyItem")
            || aid.eq_ignore_ascii_case("NotifyItemIcon");
        if !is_tray_btn {
            continue;
        }
        let Ok(r) = (unsafe { el.CurrentBoundingRectangle() }) else {
            continue;
        };
        let rect = rect_from_win(r);
        let w = rect.width();
        let h = rect.height();
        let is_flyout_pane = rect == overflow_rect
            || (w >= overflow_rect.width() && h >= overflow_rect.height());
        if !is_flyout_pane && (16..=400).contains(&w) && (16..=200).contains(&h) {
            let name = unsafe { el.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            out.push((rect, name.trim().to_string()));
        }
    }
    out
}

fn enumerate_tray_process_candidates(
    desc_cache: &mut HashMap<String, VersionInfo>,
    running_windows: &[RunningWindow],
) -> Vec<TrayProcessCandidate> {
    let mut win_titles: HashMap<u32, String> = HashMap::new();
    let mut win_exes: HashMap<u32, String> = HashMap::new();
    for w in running_windows {
        win_exes
            .entry(w.pid)
            .or_insert_with(|| w.exe_path.clone());
        if !w.window_title.trim().is_empty() {
            win_titles
                .entry(w.pid)
                .or_insert_with(|| w.window_title.clone());
        }
    }

    let mut seen_pids = Vec::new();
    let mut out = Vec::new();
    if let Ok(procs) = snapshot_processes() {
        for p in procs {
            if p.pid <= 4 || seen_pids.contains(&p.pid) {
                continue;
            }
            let exe_path = win_exes
                .get(&p.pid)
                .cloned()
                .or_else(|| query_process_image(p.pid));
            let Some(exe_path) = exe_path else {
                continue;
            };
            seen_pids.push(p.pid);
            let vinfo = cached_version_info(desc_cache, &exe_path);
            out.push(TrayProcessCandidate {
                pid: p.pid,
                exe_path,
                file_description: vinfo.file_description,
                product_name: vinfo.product_name,
                window_title: win_titles.remove(&p.pid),
            });
        }
    }
    out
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

fn collect_taskbar_candidates(
    uia: &IUIAutomation,
    taskbar_hwnd: isize,
) -> Vec<(Rect, TaskbarButton)> {
    let mut out = Vec::new();
    let Ok(root) = (unsafe { uia.ElementFromHandle(HWND(taskbar_hwnd as *mut std::ffi::c_void)) })
    else {
        return out;
    };
    let Ok(cond) = (unsafe { uia.CreateTrueCondition() }) else {
        return out;
    };
    let Ok(arr) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else {
        return out;
    };
    let len = unsafe { arr.Length() }.unwrap_or(0);
    for i in 0..len {
        let Ok(el) = (unsafe { arr.GetElement(i) }) else {
            continue;
        };
        let aid = unsafe { el.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let cls = unsafe { el.CurrentClassName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        if is_non_app_taskbar_control(&aid, &cls) {
            continue;
        }
        let Ok(r) = (unsafe { el.CurrentBoundingRectangle() }) else {
            continue;
        };
        let rect = rect_from_win(r);
        let w = rect.width();
        let h = rect.height();
        if !(16..=480).contains(&w) || !(16..=160).contains(&h) {
            continue;
        }
        let name = unsafe { el.CurrentName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let ctrl_type = unsafe { el.CurrentControlType() }.unwrap_or_default();
        let has_appid = aid
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("Appid:"));
        let is_win11_btn = cls.contains("TaskListButton");
        let is_button_like = (ctrl_type == UIA_ButtonControlTypeId
            || ctrl_type == UIA_ListItemControlTypeId
            || ctrl_type == UIA_MenuItemControlTypeId)
            && (!aid.trim().is_empty() || !name.trim().is_empty());

        if has_appid || is_win11_btn || is_button_like {
            let expanded_appid = expand_known_folder_appid(&aid);
            out.push((
                rect,
                TaskbarButton {
                    automation_id: aid,
                    name,
                    expanded_appid,
                    class_name: cls,
                    is_task_button: true,
                },
            ));
        }
    }
    out
}

fn probe_taskbar_button(
    uia: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    taskbar_hwnd: isize,
    x: i32,
    y: i32,
) -> Option<(TaskbarButton, &'static str)> {
    let mut efp_summary = String::from("none");
    if let Ok(mut cur) = unsafe { uia.ElementFromPoint(POINT { x, y }) } {
        let mut fallback: Option<(String, String, String)> = None;
        for depth in 0..10 {
            let aid = unsafe { cur.CurrentAutomationId() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let name = unsafe { cur.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let cls = unsafe { cur.CurrentClassName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            if depth == 0 {
                efp_summary = format!("cls={cls} aid={aid} name={name}");
            }

            if is_non_app_taskbar_control(&aid, &cls) {
                log_line(&format!("uia non_app_control at ({x},{y}) {efp_summary}"));
                return None;
            }

            let has_appid = aid
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("Appid:"));
            let is_win11_btn = cls.contains("TaskListButton");
            if has_appid || is_win11_btn {
                let expanded_appid = expand_known_folder_appid(&aid);
                return Some((
                    TaskbarButton {
                        automation_id: aid,
                        name,
                        expanded_appid,
                        class_name: cls,
                        is_task_button: true,
                    },
                    "walk_up",
                ));
            }

            if fallback.is_none() && (!name.trim().is_empty() || !aid.trim().is_empty()) {
                fallback = Some((aid.clone(), name.clone(), cls.clone()));
            }

            if (cls == "MSTaskListWClass" || aid == "TaskbarFrame") && fallback.is_some() {
                let (faid, fname, fcls) = fallback?;
                let expanded_appid = expand_known_folder_appid(&faid);
                return Some((
                    TaskbarButton {
                        automation_id: faid,
                        name: fname,
                        expanded_appid,
                        class_name: fcls,
                        is_task_button: true,
                    },
                    "walk_up",
                ));
            }

            match unsafe { walker.GetParentElement(&cur) } {
                Ok(parent) => cur = parent,
                Err(_) => break,
            }
        }
    }

    if taskbar_hwnd != 0 {
        let candidates = collect_taskbar_candidates(uia, taskbar_hwnd);
        let count = candidates.len();
        if let Some(idx) = pick_best_hit_rect(x, y, &candidates, 3) {
            let btn = candidates.into_iter().nth(idx)?.1;
            return Some((btn, "descendants"));
        }
        log_line(&format!(
            "uia none at ({x},{y}) efp=[{efp_summary}] descendants_candidates={count}"
        ));
    } else {
        log_line(&format!("uia none at ({x},{y}) efp=[{efp_summary}] no_tb_hwnd"));
    }

    None
}

pub fn probe_all_taskbar_buttons() -> TaskbarProbeReport {
    let coinit = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = coinit.is_ok();
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut desc_cache = HashMap::new();
    let (visible_windows, shell_cloaked) = enumerate_windows_split(&mut desc_cache);
    let mut buttons = Vec::new();

    if let Ok(uia) = unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_ALL) }
    {
        for (tb_hwnd, tb_cls, _) in find_visible_taskbars() {
            for (rect, btn) in collect_taskbar_candidates(&uia, tb_hwnd) {
                let matched_target = match_taskbar_button(&btn, &visible_windows, self_pid)
                    .or_else(|| match_cloaked_taskbar_button(&btn, &shell_cloaked, self_pid));
                buttons.push(TaskbarButtonProbe {
                    taskbar_class: tb_cls.clone(),
                    automation_id: btn.automation_id,
                    expanded_appid: btn.expanded_appid,
                    class_name: btn.class_name,
                    name: btn.name,
                    rect,
                    matched_target,
                });
            }
        }

        let flyouts = find_visible_overflow_flyouts();
        if !flyouts.is_empty() {
            let candidates =
                enumerate_tray_process_candidates(&mut desc_cache, &visible_windows);
            for (ov_hwnd, ov_cls, ov_rect) in flyouts {
                for (rect, icon_name) in
                    collect_tray_overflow_candidates(&uia, ov_hwnd, ov_rect)
                {
                    let matched_target = if icon_name.is_empty() {
                        None
                    } else {
                        match_tray_tooltip(&icon_name, &candidates, self_pid)
                    };
                    buttons.push(TaskbarButtonProbe {
                        taskbar_class: ov_cls.clone(),
                        automation_id: "NotifyItemIcon".into(),
                        expanded_appid: None,
                        class_name: "SystemTray.NormalButton".into(),
                        name: icon_name,
                        rect,
                        matched_target,
                    });
                }
            }
        }
    }

    if should_uninit {
        unsafe { CoUninitialize() };
    }

    TaskbarProbeReport {
        running_window_count: visible_windows.len() + shell_cloaked.len(),
        buttons,
    }
}

struct CachedPreCapture {
    surface: ClickSurface,
    x: i32,
    y: i32,
    captured_at: Instant,
    target: Option<KillTarget>,
    tray_icon_name: Option<String>,
    pre_existing_hwnds: Vec<isize>,
    unresponsive: bool,
}

fn resolve_target_once(
    uia: &Option<IUIAutomation>,
    walker: &Option<IUIAutomationTreeWalker>,
    desc_cache: &mut HashMap<String, VersionInfo>,
    self_pid: u32,
    req: &ProbeRequest,
) -> Option<KillTarget> {
    let (btn, mode) = match (uia, walker) {
        (Some(u), Some(w)) => {
            probe_taskbar_button(u, w, req.taskbar_hwnd, req.click_x, req.click_y)?
        }
        _ => {
            log_line("uia unavailable");
            return None;
        }
    };
    let (visible, shell_cloaked) = enumerate_windows_split(desc_cache);
    let win_count = visible.len() + shell_cloaked.len();
    let (target, via_cloaked) = match match_taskbar_button(&btn, &visible, self_pid) {
        Some(t) => (Some(t), false),
        None => (
            match_cloaked_taskbar_button(&btn, &shell_cloaked, self_pid),
            true,
        ),
    };
    match &target {
        Some(t) => log_line(&format!(
            "match ok mode={mode}{} tier={:?} pids={:?} aid={} name={}",
            if via_cloaked { "+cloaked_uwp" } else { "" },
            t.match_tier,
            t.root_pids,
            btn.automation_id,
            btn.name
        )),
        None => log_line(&format!(
            "match none mode={mode} windows={win_count} aid={} expanded={:?} cls={} name={}",
            btn.automation_id, btn.expanded_appid, btn.class_name, btn.name
        )),
    }
    target
}

fn hit_test_tray_overflow_icon(
    uia: &Option<IUIAutomation>,
    overflow_hwnd: isize,
    overflow_rect: Rect,
    x: i32,
    y: i32,
) -> Option<String> {
    let Some(u) = uia.as_ref() else {
        log_line("uia unavailable for tray overflow");
        return None;
    };
    let candidates = collect_tray_overflow_candidates(u, overflow_hwnd, overflow_rect);
    let count = candidates.len();
    if let Some(idx) = pick_best_hit_rect(x, y, &candidates, 3) {
        let name = candidates.into_iter().nth(idx).map(|(_, n)| n);
        return name;
    }
    log_line(&format!(
        "tray_overflow hit none at ({x},{y}) candidates={count}"
    ));
    None
}

fn verify_window_close_click(hwnd: HWND, x: i32, y: i32) -> Option<bool> {
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        return Some(true);
    }
    let packed = ((((y as i16) as u16) as u32) << 16) | (((x as i16) as u16) as u32);
    let mut res: usize = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM((packed as usize) as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            50,
            Some(&mut res),
        )
    };
    if sent.0 == 0 {
        return Some(true);
    }
    let ht = (res as u32) as i32;
    if ht == HTCLOSE as i32
        || !(ht == HTMAXBUTTON as i32 || ht == HTMINBUTTON as i32 || ht == HTHELP as i32)
    {
        Some(false)
    } else {
        None
    }
}

fn resolve_window_close_target(
    hwnd: HWND,
    desc_cache: &mut HashMap<String, VersionInfo>,
    self_pid: u32,
) -> Option<KillTarget> {
    let visible_or_hung =
        unsafe { IsWindowVisible(hwnd).as_bool() || IsHungAppWindow(hwnd).as_bool() };
    if unsafe { !IsWindow(hwnd).as_bool() }
        || !visible_or_hung
        || unsafe { IsIconic(hwnd).as_bool() }
    {
        return None;
    }
    let (pid, exe_path) = resolve_window_pid_exe(hwnd)?;
    if is_protected_process(pid, &exe_path, self_pid) {
        return None;
    }
    let title = window_text(hwnd);
    let display_name = if !title.trim().is_empty() {
        title.trim().to_string()
    } else {
        let vinfo = cached_version_info(desc_cache, &exe_path);
        vinfo
            .file_description
            .or(vinfo.product_name)
            .unwrap_or_else(|| exe_filename(&exe_path).to_string())
    };
    Some(KillTarget {
        display_name,
        root_pids: vec![pid],
        window_count: 1,
        match_tier: MatchTier::WindowCloseButton,
    })
}

fn find_close_button_system_menu(
    click_x: i32,
    click_y: i32,
    target_hwnd: isize,
    ignore_hwnd: isize,
    pre_existing_hwnds: &[isize],
) -> Option<(isize, Rect)> {
    struct SysMenuCtx<'a> {
        click_x: i32,
        click_y: i32,
        target_hwnd: isize,
        ignore_hwnd: isize,
        pre_existing_hwnds: &'a [isize],
        best: Option<(i64, isize, Rect)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SysMenuCtx<'_>);
        let raw = hwnd.0 as isize;
        if raw == 0 || raw == ctx.ignore_hwnd || raw == ctx.target_hwnd {
            return BOOL(1);
        }
        if !IsWindow(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return BOOL(1);
        }
        if window_class_name(hwnd) != "#32768" {
            return BOOL(1);
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return BOOL(1);
        }
        let rect = rect_from_win(r);
        let w = rect.width();
        let h = rect.height();
        if !(60..=600).contains(&w) || !(20..=800).contains(&h) {
            return BOOL(1);
        }
        let edge_dist_x = if ctx.click_x >= rect.left && ctx.click_x <= rect.right {
            0
        } else {
            (ctx.click_x - rect.left)
                .abs()
                .min((ctx.click_x - rect.right).abs()) as i64
        };
        let edge_dist_y = if ctx.click_y >= rect.top && ctx.click_y <= rect.bottom {
            0
        } else {
            (ctx.click_y - rect.top)
                .abs()
                .min((ctx.click_y - rect.bottom).abs()) as i64
        };
        if edge_dist_x > 200 || edge_dist_y > 200 {
            return BOOL(1);
        }
        let fresh_penalty = if ctx.pre_existing_hwnds.contains(&raw) {
            100
        } else {
            0
        };
        let score = edge_dist_x + edge_dist_y + fresh_penalty;
        if ctx.best.as_ref().is_none_or(|(best_score, _, _)| score < *best_score) {
            ctx.best = Some((score, raw, rect));
        }
        BOOL(1)
    }

    let mut ctx = SysMenuCtx {
        click_x,
        click_y,
        target_hwnd,
        ignore_hwnd,
        pre_existing_hwnds,
        best: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut SysMenuCtx<'_>).cast::<std::ffi::c_void>() as isize),
        );
    }
    ctx.best.map(|(_, h, r)| (h, r))
}

fn coalesce_probe_batch(
    first: ProbeRequest,
    rest: impl IntoIterator<Item = ProbeRequest>,
) -> ProbeRequest {
    let mut pending_show: Option<ProbeRequest> = None;
    let mut pending_pre: Option<ProbeRequest> = None;
    for req in std::iter::once(first).chain(rest) {
        match req.kind {
            ProbeKind::ShowOnRelease => pending_show = Some(req),
            ProbeKind::PreCapture => pending_pre = Some(req),
        }
    }
    pending_show
        .or(pending_pre)
        .expect("coalesce_probe_batch always receives at least one request")
}

pub fn spawn_uia_worker(
    latest_req_id: Arc<AtomicU64>,
    on_result: Arc<dyn Fn(ProbeResult) + Send + Sync>,
) -> (mpsc::SyncSender<ProbeRequest>, thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::sync_channel::<ProbeRequest>(16);
    let self_pid = unsafe { GetCurrentProcessId() };

    let handle = thread::Builder::new()
        .name("ret-uia-worker".into())
        .spawn(move || {
            let coinit = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let should_uninit = coinit.is_ok();

            {
                let uia: Option<IUIAutomation> =
                    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }.ok();
                let walker: Option<IUIAutomationTreeWalker> =
                    uia.as_ref().and_then(|u| unsafe { u.ControlViewWalker() }.ok());
                if uia.is_none() {
                    log_line("CoCreateInstance(CUIAutomation) failed");
                }
                let mut desc_cache: HashMap<String, VersionInfo> = HashMap::new();
                let mut cached: Option<CachedPreCapture> = None;

                while let Ok(first) = rx.recv() {
                    let mut drained = Vec::new();
                    while let Ok(newer) = rx.try_recv() {
                        drained.push(newer);
                    }
                    let req = coalesce_probe_batch(first, drained);

                    match req.kind {
                        ProbeKind::PreCapture => match req.surface {
                            ClickSurface::Taskbar => {
                                let target = resolve_target_once(
                                    &uia,
                                    &walker,
                                    &mut desc_cache,
                                    self_pid,
                                    &req,
                                );
                                cached = Some(CachedPreCapture {
                                    surface: ClickSurface::Taskbar,
                                    x: req.click_x,
                                    y: req.click_y,
                                    captured_at: Instant::now(),
                                    target,
                                    tray_icon_name: None,
                                    pre_existing_hwnds: Vec::new(),
                                    unresponsive: false,
                                });
                            }
                            ClickSurface::TrayOverflow => {
                                let icon_name = hit_test_tray_overflow_icon(
                                    &uia,
                                    req.taskbar_hwnd,
                                    req.taskbar_rect,
                                    req.click_x,
                                    req.click_y,
                                );
                                cached = Some(CachedPreCapture {
                                    surface: ClickSurface::TrayOverflow,
                                    x: req.click_x,
                                    y: req.click_y,
                                    captured_at: Instant::now(),
                                    target: None,
                                    tray_icon_name: icon_name,
                                    pre_existing_hwnds: req.pre_existing_hwnds,
                                    unresponsive: false,
                                });
                            }
                            ClickSurface::WindowCloseButton => {
                                let target_hwnd =
                                    HWND(req.taskbar_hwnd as *mut std::ffi::c_void);
                                let (target, unresponsive) = match verify_window_close_click(
                                    target_hwnd,
                                    req.click_x,
                                    req.click_y,
                                ) {
                                    Some(is_unresponsive) => (
                                        resolve_window_close_target(
                                            target_hwnd,
                                            &mut desc_cache,
                                            self_pid,
                                        ),
                                        is_unresponsive,
                                    ),
                                    None => (None, false),
                                };
                                cached = Some(CachedPreCapture {
                                    surface: ClickSurface::WindowCloseButton,
                                    x: req.click_x,
                                    y: req.click_y,
                                    captured_at: Instant::now(),
                                    target,
                                    tray_icon_name: None,
                                    pre_existing_hwnds: req.pre_existing_hwnds,
                                    unresponsive,
                                });
                            }
                        },
                        ProbeKind::ShowOnRelease => {
                            if req.req_id != latest_req_id.load(Ordering::Acquire) {
                                continue;
                            }

                            match req.surface {
                                ClickSurface::Taskbar => {
                                    let reused = cached.take().and_then(|c| {
                                        let same_surface = c.surface == ClickSurface::Taskbar;
                                        let near = (c.x - req.click_x).abs() <= 80
                                            && (c.y - req.click_y).abs() <= 80;
                                        let fresh =
                                            c.captured_at.elapsed() <= Duration::from_millis(2500);
                                        if same_surface && near && fresh {
                                            Some(c.target)
                                        } else {
                                            None
                                        }
                                    });

                                    let target = match reused {
                                        Some(t) => t,
                                        None => resolve_target_once(
                                            &uia,
                                            &walker,
                                            &mut desc_cache,
                                            self_pid,
                                            &req,
                                        ),
                                    };

                                    let mut jump_list = None;
                                    if target.is_some() {
                                        let deadline = Instant::now() + Duration::from_millis(240);
                                        loop {
                                            if req.req_id != latest_req_id.load(Ordering::Acquire) {
                                                break;
                                            }
                                            if let Some(found) = find_jump_list_popup(
                                                req.click_x,
                                                req.click_y,
                                                req.taskbar_rect,
                                                req.ignore_hwnd,
                                            ) {
                                                jump_list = Some(found);
                                                break;
                                            }
                                            if Instant::now() >= deadline {
                                                break;
                                            }
                                            thread::sleep(Duration::from_millis(20));
                                        }
                                        if jump_list.is_none() {
                                            log_line(
                                                "jl none within 240ms; docking fallback above taskbar",
                                            );
                                        }
                                    }

                                    if req.req_id == latest_req_id.load(Ordering::Acquire) {
                                        on_result(ProbeResult {
                                            req_id: req.req_id,
                                            surface: ClickSurface::Taskbar,
                                            click_x: req.click_x,
                                            click_y: req.click_y,
                                            taskbar_rect: req.taskbar_rect,
                                            target,
                                            jump_list,
                                            watch_hwnd: jump_list.map(|(h, _)| h),
                                            popup_is_menu: jump_list.is_some(),
                                        });
                                    }
                                }
                                ClickSurface::TrayOverflow => {
                                    let reused = cached.take().and_then(|c| {
                                        let same_surface = c.surface == ClickSurface::TrayOverflow;
                                        let near = (c.x - req.click_x).abs() <= 80
                                            && (c.y - req.click_y).abs() <= 80;
                                        let fresh =
                                            c.captured_at.elapsed() <= Duration::from_millis(2500);
                                        if same_surface && near && fresh {
                                            Some((c.tray_icon_name, c.pre_existing_hwnds))
                                        } else {
                                            None
                                        }
                                    });

                                    let (icon_name, pre_hwnds) = match reused {
                                        Some((name_opt, hwnds)) => {
                                            let h = if hwnds.is_empty() {
                                                req.pre_existing_hwnds.clone()
                                            } else {
                                                hwnds
                                            };
                                            (name_opt, h)
                                        }
                                        None => (
                                            hit_test_tray_overflow_icon(
                                                &uia,
                                                req.taskbar_hwnd,
                                                req.taskbar_rect,
                                                req.click_x,
                                                req.click_y,
                                            ),
                                            req.pre_existing_hwnds.clone(),
                                        ),
                                    };

                                    let mut target: Option<KillTarget> = None;
                                    let mut jump_list: Option<(isize, Rect)> = None;
                                    let mut watch_hwnd: Option<isize> = None;
                                    let mut popup_is_menu = false;

                                    // Always poll for a fresh non-protected tray context menu popup,
                                    // even when UIA icon name was empty or omitted.
                                    let mut found_popup: Option<TrayPopupInfo> = None;
                                    let mut saw_protected = false;
                                    let deadline = Instant::now() + Duration::from_millis(360);
                                    loop {
                                        if req.req_id != latest_req_id.load(Ordering::Acquire) {
                                            break;
                                        }
                                        let (popup, prot) = find_tray_context_menu(
                                            req.click_x,
                                            req.click_y,
                                            req.taskbar_hwnd,
                                            req.taskbar_rect,
                                            req.ignore_hwnd,
                                            &pre_hwnds,
                                            self_pid,
                                        );
                                        if let Some(p) = popup {
                                            found_popup = Some(p);
                                            break;
                                        }
                                        if prot {
                                            saw_protected = true;
                                            break;
                                        }
                                        if Instant::now() >= deadline {
                                            break;
                                        }
                                        thread::sleep(Duration::from_millis(20));
                                    }

                                    let trimmed_icon = icon_name
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty());

                                    if let Some(p) = found_popup {
                                        let display_name = trimmed_icon
                                            .map(str::to_string)
                                            .unwrap_or_else(|| {
                                                let vinfo =
                                                    cached_version_info(&mut desc_cache, &p.exe_path);
                                                vinfo
                                                    .file_description
                                                    .or(vinfo.product_name)
                                                    .unwrap_or_else(|| {
                                                        exe_filename(&p.exe_path).to_string()
                                                    })
                                            });
                                        log_line(&format!(
                                            "tray_popup ok pid={} cls={} exe={} label={}",
                                            p.pid,
                                            p.class_name,
                                            exe_filename(&p.exe_path),
                                            display_name
                                        ));
                                        target = Some(KillTarget {
                                            display_name,
                                            root_pids: vec![p.pid],
                                            window_count: 1,
                                            match_tier: MatchTier::TrayPopupOwner,
                                        });
                                        jump_list = Some((p.hwnd, p.rect));
                                        watch_hwnd = Some(p.hwnd);
                                        popup_is_menu = true;
                                    } else if saw_protected {
                                        log_line(&format!(
                                            "tray_popup protected_menu ignored label={}",
                                            trimmed_icon.unwrap_or("")
                                        ));
                                    } else if let Some(icon_label) = trimmed_icon {
                                        let windows = enumerate_running_windows(&mut desc_cache);
                                        let candidates = enumerate_tray_process_candidates(
                                            &mut desc_cache,
                                            &windows,
                                        );
                                        let matched =
                                            match_tray_tooltip(icon_label, &candidates, self_pid);
                                        match &matched {
                                            Some(t) => {
                                                log_line(&format!(
                                                    "tray_tooltip ok tier={:?} pids={:?} label={}",
                                                    t.match_tier, t.root_pids, icon_label
                                                ));
                                                target = Some(t.clone());
                                                watch_hwnd = Some(req.taskbar_hwnd);
                                                popup_is_menu = false;
                                            }
                                            None => {
                                                log_line(&format!(
                                                    "tray_tooltip none label={icon_label}"
                                                ));
                                            }
                                        }
                                    }

                                    if req.req_id == latest_req_id.load(Ordering::Acquire) {
                                        on_result(ProbeResult {
                                            req_id: req.req_id,
                                            surface: ClickSurface::TrayOverflow,
                                            click_x: req.click_x,
                                            click_y: req.click_y,
                                            taskbar_rect: req.taskbar_rect,
                                            target,
                                            jump_list,
                                            watch_hwnd,
                                            popup_is_menu,
                                        });
                                    }
                                }
                                ClickSurface::WindowCloseButton => {
                                    let reused = cached.take().and_then(|c| {
                                        let same_surface = c.surface == ClickSurface::WindowCloseButton;
                                        let near = (c.x - req.click_x).abs() <= 40
                                            && (c.y - req.click_y).abs() <= 40;
                                        let fresh =
                                            c.captured_at.elapsed() <= Duration::from_millis(2500);
                                        if same_surface && near && fresh {
                                            Some((c.target, c.pre_existing_hwnds, c.unresponsive))
                                        } else {
                                            None
                                        }
                                    });

                                    let target_hwnd =
                                        HWND(req.taskbar_hwnd as *mut std::ffi::c_void);
                                    let (target, pre_hwnds, unresponsive) = match reused {
                                        Some((t, hwnds, is_unresponsive)) => {
                                            let h = if hwnds.is_empty() {
                                                req.pre_existing_hwnds.clone()
                                            } else {
                                                hwnds
                                            };
                                            (t, h, is_unresponsive)
                                        }
                                        None => {
                                            let (t, is_unresponsive) = match verify_window_close_click(
                                                target_hwnd,
                                                req.click_x,
                                                req.click_y,
                                            ) {
                                                Some(is_unresponsive) => (
                                                    resolve_window_close_target(
                                                        target_hwnd,
                                                        &mut desc_cache,
                                                        self_pid,
                                                    ),
                                                    is_unresponsive,
                                                ),
                                                None => (None, false),
                                            };
                                            (t, req.pre_existing_hwnds.clone(), is_unresponsive)
                                        }
                                    };

                                    let mut jump_list: Option<(isize, Rect)> = None;
                                    let mut watch_hwnd: Option<isize> = None;
                                    let mut popup_is_menu = false;
                                    let mut close_hung = false;

                                    if target.is_some() {
                                        close_hung = unresponsive
                                            || unsafe { IsHungAppWindow(target_hwnd) }.as_bool();
                                        if !close_hung {
                                            let deadline =
                                                Instant::now() + Duration::from_millis(140);
                                            loop {
                                                if req.req_id != latest_req_id.load(Ordering::Acquire) {
                                                    break;
                                                }
                                                if let Some(found) = find_close_button_system_menu(
                                                    req.click_x,
                                                    req.click_y,
                                                    req.taskbar_hwnd,
                                                    req.ignore_hwnd,
                                                    &pre_hwnds,
                                                ) {
                                                    jump_list = Some(found);
                                                    break;
                                                }
                                                if Instant::now() >= deadline {
                                                    break;
                                                }
                                                thread::sleep(Duration::from_millis(20));
                                            }
                                        }
                                        if let Some((menu_hwnd, _)) = jump_list {
                                            watch_hwnd = Some(menu_hwnd);
                                            popup_is_menu = true;
                                        } else {
                                            watch_hwnd = Some(req.taskbar_hwnd);
                                            popup_is_menu = false;
                                        }
                                    }

                                    if req.req_id == latest_req_id.load(Ordering::Acquire) {
                                        if let Some(ref t) = target {
                                            log_line(&format!(
                                                "close_btn ok pids={:?} hung={close_hung} menu={:?} title={}",
                                                t.root_pids, jump_list, t.display_name
                                            ));
                                        }
                                        on_result(ProbeResult {
                                            req_id: req.req_id,
                                            surface: ClickSurface::WindowCloseButton,
                                            click_x: req.click_x,
                                            click_y: req.click_y,
                                            taskbar_rect: req.taskbar_rect,
                                            target,
                                            jump_list,
                                            watch_hwnd,
                                            popup_is_menu,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if should_uninit {
                unsafe { CoUninitialize() };
            }
        })
        .expect("failed to spawn ret-uia-worker thread");

    (tx, handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_inside_the_monitor_beyond_the_fallback_overlay() {
        let monitor = Rect {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1440,
        };
        let bottom_bar = Rect {
            top: 1392,
            ..monitor
        };
        let [near, far] = jump_list_probe_points(-1159, 1416, bottom_bar, monitor, 96);
        assert_eq!((near.x, near.y), (-1159, 1368));
        assert_eq!((far.x, far.y), (-1159, 1320));

        let top_bar = Rect {
            bottom: 48,
            ..monitor
        };
        let [near, far] = jump_list_probe_points(-1159, 24, top_bar, monitor, 144);
        assert_eq!((near.x, near.y), (-1159, 84));
        assert_eq!((far.x, far.y), (-1159, 156));
    }

    fn make_req(kind: ProbeKind, req_id: u64, click_x: i32) -> ProbeRequest {
        ProbeRequest {
            kind,
            req_id,
            surface: ClickSurface::WindowCloseButton,
            click_x,
            click_y: 96,
            taskbar_hwnd: 1,
            taskbar_rect: Rect {
                left: 377,
                top: 80,
                right: 423,
                bottom: 118,
            },
            ignore_hwnd: 0,
            pre_existing_hwnds: Vec::new(),
        }
    }

    #[test]
    fn coalesce_probe_batch_preserves_show_on_release_over_stray_pre_capture() {
        let picked = coalesce_probe_batch(
            make_req(ProbeKind::ShowOnRelease, 1, 403),
            [make_req(ProbeKind::PreCapture, 0, 403)],
        );
        assert_eq!(picked.kind, ProbeKind::ShowOnRelease);
        assert_eq!(picked.req_id, 1);

        let picked = coalesce_probe_batch(
            make_req(ProbeKind::PreCapture, 0, 403),
            [make_req(ProbeKind::ShowOnRelease, 2, 403)],
        );
        assert_eq!(picked.kind, ProbeKind::ShowOnRelease);
        assert_eq!(picked.req_id, 2);

        let picked = coalesce_probe_batch(
            make_req(ProbeKind::ShowOnRelease, 1, 403),
            [
                make_req(ProbeKind::ShowOnRelease, 3, 403),
                make_req(ProbeKind::PreCapture, 0, 403),
            ],
        );
        assert_eq!(picked.kind, ProbeKind::ShowOnRelease);
        assert_eq!(picked.req_id, 3);

        let picked = coalesce_probe_batch(
            make_req(ProbeKind::PreCapture, 0, 10),
            [make_req(ProbeKind::PreCapture, 0, 20)],
        );
        assert_eq!(picked.kind, ProbeKind::PreCapture);
        assert_eq!(picked.click_x, 20);
    }

    #[test]
    fn style_supports_window_close_accepts_win32_and_electron_custom_titlebars() {
        assert!(style_supports_window_close(0x17CF0000)); // Chrome / Win32 with WS_SYSMENU | WS_CAPTION
        assert!(style_supports_window_close(0x15C70000)); // T3 Code / Electron custom titlebar (WS_CAPTION without WS_SYSMENU)
        assert!(style_supports_window_close(0x14C70000)); // Cursor / Electron non-maximized
        assert!(!style_supports_window_close(0x14020000)); // Floating popup widget without caption/sysmenu
        assert!(!style_supports_window_close(0x94000000)); // Borderless overlay widget
        assert!(!style_supports_window_close(0x40CF0000)); // Child window even with caption/sysmenu
    }
}
