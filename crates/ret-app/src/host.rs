use std::collections::VecDeque;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ret_core::i18n::{format_end_task, Language};
use ret_core::overlay_state::{compute_docked_rect, OverlayState, Rect};
use serde::Serialize;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE,
    HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::Console::{
    SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT,
    CTRL_SHUTDOWN_EVENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, ResetEvent, SetEvent, WaitForSingleObject,
    CREATE_NO_WINDOW, DETACHED_PROCESS, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_ESCAPE,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetWindowLongPtrW, IsWindow,
    IsWindowVisible, KillTimer, LoadIconW, MsgWaitForMultipleObjects, PeekMessageW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, TrackPopupMenu, TranslateMessage, GWLP_USERDATA, HICON, ICONINFO,
    IDI_APPLICATION, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
    PM_REMOVE, QS_ALLINPUT, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE,
    WM_APP, WM_COMMAND, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_QUERYENDSESSION, WM_QUIT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::diag::log_line;
use crate::error::{CliError, CliResult, Context};
use crate::hook::{
    unpack_coord, HookGuard, HOOK_PAUSED, OVERLAY_VISIBLE, WM_RET_ANY_BUTTON_DOWN,
    WM_RET_RIGHT_CLICK_DOWN, WM_RET_RIGHT_CLICK_UP,
};
use crate::i18n_win::detect_windows_ui_language;
use crate::install::{is_startup_enabled, set_startup_enabled};
use crate::killer::kill_pids;
use crate::overlay_ui::OverlayWindow;
use crate::reg::wide_null;
use crate::win_probe::{
    find_jump_list_popup, is_point_on_taskbar, is_window_cloaked, monitor_info_for_point,
    spawn_uia_worker, ProbeKind, ProbeRequest, ProbeResult,
};

pub const HOST_MUTEX_NAME: &str = r"Local\RustEndTaskHost_v1";
pub const HOST_STOP_EVENT: &str = r"Local\RustEndTask_Stop_v1";
pub const HOST_READY_EVENT: &str = r"Local\RustEndTask_Ready_v1";

fn normalize_root_for_key(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    s.trim_end_matches('\\').to_ascii_lowercase()
}

fn scoped_kernel_name(base: &str) -> String {
    let current = normalize_root_for_key(&ret_core::paths::install_root());
    let default = normalize_root_for_key(&ret_core::paths::default_install_root());
    if current == default {
        base.to_string()
    } else {
        let mut hash: u64 = 0xcbf29ce484222325;
        for b in current.bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        format!("{base}_{hash:016x}")
    }
}

const HOST_WND_CLASS: &str = "RustEndTaskHostWindow_v1";
const WM_RET_PROBE_DONE: u32 = WM_APP + 12;
const WM_RET_OVERLAY_CLICK: u32 = WM_APP + 13;
const WM_RET_TRAY: u32 = WM_APP + 20;
const TIMER_WATCH_POPUP: usize = 1;

const IDM_TOGGLE_PAUSE: usize = 1001;
const IDM_TOGGLE_STARTUP: usize = 1002;
const IDM_EXIT: usize = 1003;

static CTRL_STOP_FLAG: AtomicBool = AtomicBool::new(false);
static CTRL_STOP_EVENT_RAW: AtomicIsize = AtomicIsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostState {
    Stopped,
    Running,
    RunningOtherIntegrity,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatusReport {
    pub state: HostState,
    pub ready: bool,
    pub language_tag: String,
    pub end_task_label: String,
}

fn close(h: HANDLE) {
    unsafe {
        let _ = CloseHandle(h);
    }
}

pub fn host_state() -> HostState {
    let name = scoped_kernel_name(HOST_MUTEX_NAME);
    let wide = wide_null(&name);
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(wide.as_ptr())) } {
        Ok(h) => {
            close(h);
            HostState::Running
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_ACCESS_DENIED {
                HostState::RunningOtherIntegrity
            } else {
                HostState::Stopped
            }
        }
    }
}

pub fn is_host_ready() -> bool {
    let name = scoped_kernel_name(HOST_READY_EVENT);
    let wide = wide_null(&name);
    let Ok(h) = (unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(wide.as_ptr())) })
    else {
        return false;
    };
    let signaled = unsafe { WaitForSingleObject(h, 0) } == WAIT_OBJECT_0;
    close(h);
    signaled
}

pub fn status_report() -> HostStatusReport {
    let state = host_state();
    let ready = state == HostState::Running && is_host_ready();
    let lang = detect_windows_ui_language();
    HostStatusReport {
        state,
        ready,
        language_tag: lang.tag().to_string(),
        end_task_label: lang.strings().end_task.to_string(),
    }
}

struct HostSignal {
    mutex: HANDLE,
    stop: HANDLE,
    ready: HANDLE,
}

impl HostSignal {
    fn claim() -> CliResult<Self> {
        let m_w = wide_null(&scoped_kernel_name(HOST_MUTEX_NAME));
        let mutex = unsafe { CreateMutexW(None, false, PCWSTR(m_w.as_ptr())) }
            .context(|| "CreateMutexW failed".to_string())?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            close(mutex);
            return Err(CliError::new("ret-host is already running"));
        }

        let s_w = wide_null(&scoped_kernel_name(HOST_STOP_EVENT));
        let stop = match unsafe { CreateEventW(None, true, false, PCWSTR(s_w.as_ptr())) } {
            Ok(h) => {
                let _ = unsafe { ResetEvent(h) };
                h
            }
            Err(e) => {
                close(mutex);
                return Err(CliError::new(e.message()));
            }
        };

        let rd_w = wide_null(&scoped_kernel_name(HOST_READY_EVENT));
        let ready = match unsafe { CreateEventW(None, true, false, PCWSTR(rd_w.as_ptr())) } {
            Ok(h) => {
                let _ = unsafe { ResetEvent(h) };
                h
            }
            Err(e) => {
                close(stop);
                close(mutex);
                return Err(CliError::new(e.message()));
            }
        };

        Ok(Self { mutex, stop, ready })
    }

    fn mark_ready(&self) -> CliResult<()> {
        unsafe { SetEvent(self.ready) }.map_err(|e| CliError::new(e.message()))
    }
}

impl Drop for HostSignal {
    fn drop(&mut self) {
        close(self.ready);
        close(self.stop);
        close(self.mutex);
    }
}

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    if matches!(
        ctrl_type,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        CTRL_STOP_FLAG.store(true, Ordering::Release);
        let raw = CTRL_STOP_EVENT_RAW.load(Ordering::Acquire);
        if raw != 0 {
            let _ = SetEvent(HANDLE(raw as *mut std::ffi::c_void));
        }
        return BOOL(1);
    }
    BOOL(0)
}

struct ShownMeta {
    click_x: i32,
    click_y: i32,
    taskbar_rect: Rect,
    mon: Rect,
    work: Rect,
    dpi: u32,
    label: String,
    label_w: i32,
    shown_at: Instant,
}

struct PreCaptureMeta {
    x: i32,
    y: i32,
    tb_hwnd: isize,
    tb_rect: Rect,
    at: Instant,
}

struct HostContext {
    lang: Language,
    overlay: OverlayWindow,
    state: OverlayState,
    shown_meta: Option<ShownMeta>,
    last_rdown_tb: Option<PreCaptureMeta>,
    latest_req_id: Arc<AtomicU64>,
    probe_tx: mpsc::SyncSender<ProbeRequest>,
    probe_results: Arc<Mutex<VecDeque<ProbeResult>>>,
}

impl HostContext {
    fn dismiss_overlay(&mut self, host_hwnd: HWND, reason: &str) {
        self.shown_meta = None;
        if self.state.is_visible() {
            log_line(&format!("dismiss reason={reason}"));
            self.overlay.hide();
            self.state.on_dismiss();
            OVERLAY_VISIBLE.store(false, Ordering::Release);
            unsafe {
                let _ = KillTimer(host_hwnd, TIMER_WATCH_POPUP);
            }
        }
    }
}

fn send_escape_key() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn create_tray_icon() -> Option<(HICON, bool)> {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let dc = unsafe { CreateCompatibleDC(None) };
    let color_bmp = unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) };
    unsafe {
        let _ = DeleteDC(dc);
    }
    let Ok(color_bmp) = color_bmp else {
        return unsafe { LoadIconW(None, IDI_APPLICATION) }
            .ok()
            .map(|h| (h, false));
    };

    if !bits_ptr.is_null() {
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(bits_ptr.cast::<u32>(), (SIZE * SIZE) as usize)
        };
        let center = (SIZE as f32 - 1.0) * 0.5;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let dx = x as f32 - center;
                let dy = y as f32 - center;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = (y * SIZE + x) as usize;
                if dist <= 14.5 {
                    let on_diag1 = (dx - dy).abs() <= 2.1 && dx.abs() <= 7.0 && dy.abs() <= 7.0;
                    let on_diag2 = (dx + dy).abs() <= 2.1 && dx.abs() <= 7.0 && dy.abs() <= 7.0;
                    if on_diag1 || on_diag2 {
                        pixels[idx] = 0xFFFFFFFF;
                    } else if dist >= 13.0 {
                        pixels[idx] = 0xFFE84838;
                    } else {
                        pixels[idx] = 0xFFC42B1C;
                    }
                } else {
                    pixels[idx] = 0x00000000;
                }
            }
        }
    }

    let mask_bmp = unsafe { CreateBitmap(SIZE, SIZE, 1, 1, None) };
    let icon_info = ICONINFO {
        fIcon: BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = unsafe { CreateIconIndirect(&icon_info) };
    unsafe {
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
    }
    match hicon {
        Ok(h) => Some((h, true)),
        Err(_) => unsafe { LoadIconW(None, IDI_APPLICATION) }
            .ok()
            .map(|h| (h, false)),
    }
}

fn show_tray_menu(hwnd: HWND, lang: Language) {
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let strings = lang.strings();
    let paused = HOOK_PAUSED.load(Ordering::Relaxed);
    let status_text = if paused {
        format!("RustEndTask: {}", strings.status_paused)
    } else {
        format!("RustEndTask: {}", strings.status_running)
    };
    let pause_text = if paused {
        strings.tray_resume
    } else {
        strings.tray_pause
    };
    let startup_checked = is_startup_enabled().unwrap_or(false);

    let status_w = wide_null(&status_text);
    let pause_w = wide_null(pause_text);
    let startup_w = wide_null(strings.tray_autostart);
    let exit_w = wide_null(strings.tray_exit);

    unsafe {
        let _ = AppendMenuW(
            menu,
            MF_STRING | MF_GRAYED,
            0,
            PCWSTR(status_w.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            IDM_TOGGLE_PAUSE,
            PCWSTR(pause_w.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING | if startup_checked { MF_CHECKED } else { MF_UNCHECKED },
            IDM_TOGGLE_STARTUP,
            PCWSTR(startup_w.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, PCWSTR(exit_w.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }
}

fn add_tray_icon(hwnd: HWND, hicon: HICON, tooltip: &str) -> bool {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_RET_TRAY,
        hIcon: hicon,
        ..Default::default()
    };
    let tip_w: Vec<u16> = tooltip.encode_utf16().collect();
    let max_len = nid.szTip.len().saturating_sub(1);
    let copy_len = tip_w.len().min(max_len);
    nid.szTip[..copy_len].copy_from_slice(&tip_w[..copy_len]);
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool()
}

fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostContext;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ctx = &mut *ptr;

    match msg {
        WM_RET_RIGHT_CLICK_DOWN => {
            let x = unpack_coord(wparam.0);
            let y = unpack_coord(lparam.0 as usize);
            if let OverlayState::Visible { overlay_rect, .. } = &ctx.state {
                if !overlay_rect.contains(x, y) {
                    ctx.dismiss_overlay(hwnd, "rdown_outside");
                }
            }
            if let Some((tb_hwnd, tb_rect)) = is_point_on_taskbar(x, y) {
                log_line(&format!(
                    "rdown ({x},{y}) tb_hwnd=0x{tb_hwnd:X} tb=({},{},{},{})",
                    tb_rect.left, tb_rect.top, tb_rect.right, tb_rect.bottom
                ));
                ctx.last_rdown_tb = Some(PreCaptureMeta {
                    x,
                    y,
                    tb_hwnd,
                    tb_rect,
                    at: Instant::now(),
                });
                let _ = ctx.probe_tx.try_send(ProbeRequest {
                    kind: ProbeKind::PreCapture,
                    req_id: 0,
                    click_x: x,
                    click_y: y,
                    taskbar_hwnd: tb_hwnd,
                    taskbar_rect: tb_rect,
                    ignore_hwnd: ctx.overlay.hwnd().0 as isize,
                });
            } else {
                ctx.last_rdown_tb = None;
            }
            LRESULT(0)
        }
        WM_RET_RIGHT_CLICK_UP => {
            let x = unpack_coord(wparam.0);
            let y = unpack_coord(lparam.0 as usize);
            ctx.dismiss_overlay(hwnd, "rup_new_click");

            let rdown_fallback = ctx.last_rdown_tb.take().and_then(|pre| {
                let near = (pre.x - x).abs() <= 80 && (pre.y - y).abs() <= 80;
                let fresh = pre.at.elapsed() <= Duration::from_millis(2500);
                if near && fresh {
                    Some((pre.tb_hwnd, pre.tb_rect))
                } else {
                    None
                }
            });

            if let Some((tb_hwnd, tb_rect)) = is_point_on_taskbar(x, y).or(rdown_fallback) {
                let req_id = ctx.latest_req_id.fetch_add(1, Ordering::AcqRel) + 1;
                ctx.state.on_right_click(req_id, x, y);
                let _ = ctx.probe_tx.try_send(ProbeRequest {
                    kind: ProbeKind::ShowOnRelease,
                    req_id,
                    click_x: x,
                    click_y: y,
                    taskbar_hwnd: tb_hwnd,
                    taskbar_rect: tb_rect,
                    ignore_hwnd: ctx.overlay.hwnd().0 as isize,
                });
            } else {
                ctx.latest_req_id.fetch_add(1, Ordering::AcqRel);
                ctx.state.on_dismiss();
            }
            LRESULT(0)
        }
        WM_RET_ANY_BUTTON_DOWN => {
            let x = unpack_coord(wparam.0);
            let y = unpack_coord(lparam.0 as usize);
            if let OverlayState::Visible { overlay_rect, .. } = &ctx.state {
                if !overlay_rect.contains(x, y) {
                    ctx.dismiss_overlay(hwnd, "button_down_outside");
                }
            }
            LRESULT(0)
        }
        WM_RET_PROBE_DONE => {
            let mut result: Option<ProbeResult> = None;
            if let Ok(mut queue) = ctx.probe_results.lock() {
                while let Some(item) = queue.pop_front() {
                    result = Some(item);
                }
            }
            let Some(res) = result else {
                return LRESULT(0);
            };
            if res.req_id != ctx.latest_req_id.load(Ordering::Acquire) {
                return LRESULT(0);
            }
            let Some(target) = res.target else {
                ctx.state.on_resolved(res.req_id, None);
                return LRESULT(0);
            };

            ctx.lang = detect_windows_ui_language();
            ctx.overlay.set_language(ctx.lang);
            let (mon, work, dpi) = monitor_info_for_point(res.click_x, res.click_y);
            let label = format_end_task(ctx.lang.strings(), target.root_pids.len());
            let label_w = ctx.overlay.measure_label_width(&label, dpi);
            let jl_rect = res.jump_list.map(|(_, r)| r);
            let jl_hwnd = res.jump_list.map(|(h, _)| h);
            let docked = compute_docked_rect(
                res.click_x,
                res.click_y,
                jl_rect,
                res.taskbar_rect,
                mon,
                work,
                dpi,
                label_w,
            );

            if ctx.state.on_resolved(res.req_id, Some((target, docked, jl_hwnd))) {
                log_line(&format!(
                    "show rect=({},{},{},{}) dpi={dpi} jl={:?} label={label}",
                    docked.left, docked.top, docked.right, docked.bottom, jl_hwnd
                ));
                ctx.shown_meta = Some(ShownMeta {
                    click_x: res.click_x,
                    click_y: res.click_y,
                    taskbar_rect: res.taskbar_rect,
                    mon,
                    work,
                    dpi,
                    label: label.clone(),
                    label_w,
                    shown_at: Instant::now(),
                });
                OVERLAY_VISIBLE.store(true, Ordering::Release);
                ctx.overlay.show_at(docked, &label, dpi);
                let _ = SetTimer(hwnd, TIMER_WATCH_POPUP, 80, None);
            }
            LRESULT(0)
        }
        WM_RET_OVERLAY_CLICK => {
            let click_info = match &ctx.state {
                OverlayState::Visible {
                    target,
                    jump_list_hwnd,
                    ..
                } => Some((target.root_pids.clone(), *jump_list_hwnd)),
                _ => None,
            };
            ctx.dismiss_overlay(hwnd, "clicked");

            if let Some((pids, jl_hwnd)) = click_info {
                log_line(&format!("kill triggered pids={pids:?}"));
                if let Some(jl) = jl_hwnd {
                    let jh = HWND(jl as *mut std::ffi::c_void);
                    if IsWindow(jh).as_bool() && IsWindowVisible(jh).as_bool() {
                        send_escape_key();
                    }
                }
                thread::spawn(move || {
                    let _ = kill_pids(&pids, true, true);
                });
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_WATCH_POPUP {
                let esc_down = (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0;
                let mut hide_reason: Option<&'static str> = if esc_down {
                    Some("esc_key")
                } else {
                    None
                };
                let mut redock: Option<(isize, Rect)> = None;
                let overlay_raw = ctx.overlay.hwnd().0 as isize;
                if let OverlayState::Visible {
                    jump_list_hwnd,
                    overlay_rect,
                    ..
                } = &mut ctx.state
                {
                    if let Some(jl) = jump_list_hwnd {
                        let past_grace = ctx
                            .shown_meta
                            .as_ref()
                            .is_none_or(|m| m.shown_at.elapsed() >= Duration::from_millis(300));
                        if past_grace {
                            let jh = HWND(*jl as *mut std::ffi::c_void);
                            if !IsWindow(jh).as_bool()
                                || !IsWindowVisible(jh).as_bool()
                                || is_window_cloaked(jh)
                            {
                                hide_reason = Some("jl_closed");
                            }
                        }
                    } else if !esc_down {
                        if let Some(meta) = &ctx.shown_meta {
                            if meta.shown_at.elapsed() <= Duration::from_millis(500) {
                                if let Some((found_jl, jl_rect)) = find_jump_list_popup(
                                    meta.click_x,
                                    meta.click_y,
                                    meta.taskbar_rect,
                                    overlay_raw,
                                ) {
                                    let docked = compute_docked_rect(
                                        meta.click_x,
                                        meta.click_y,
                                        Some(jl_rect),
                                        meta.taskbar_rect,
                                        meta.mon,
                                        meta.work,
                                        meta.dpi,
                                        meta.label_w,
                                    );
                                    *jump_list_hwnd = Some(found_jl);
                                    *overlay_rect = docked;
                                    redock = Some((found_jl, docked));
                                }
                            }
                        }
                    }
                } else {
                    hide_reason = Some("not_visible");
                }
                if let Some(reason) = hide_reason {
                    ctx.dismiss_overlay(hwnd, reason);
                } else if let Some((_, docked)) = redock {
                    if let Some(meta) = &ctx.shown_meta {
                        ctx.overlay.show_at(docked, &meta.label, meta.dpi);
                    }
                }
            }
            LRESULT(0)
        }
        WM_RET_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                ctx.lang = detect_windows_ui_language();
                ctx.overlay.set_language(ctx.lang);
                show_tray_menu(hwnd, ctx.lang);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            match id {
                IDM_TOGGLE_PAUSE => {
                    let prev = HOOK_PAUSED.load(Ordering::Acquire);
                    HOOK_PAUSED.store(!prev, Ordering::Release);
                    if !prev {
                        ctx.dismiss_overlay(hwnd, "paused");
                    }
                }
                IDM_TOGGLE_STARTUP => {
                    let cur = is_startup_enabled().unwrap_or(false);
                    let _ = set_startup_enabled(!cur);
                }
                IDM_EXIT => {
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run() -> CliResult<ExitCode> {
    if host_state() != HostState::Stopped {
        return Ok(ExitCode::SUCCESS);
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let signals = HostSignal::claim()?;
    CTRL_STOP_EVENT_RAW.store(signals.stop.0 as isize, Ordering::Release);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
    }

    let lang = detect_windows_ui_language();
    let hmodule = unsafe { GetModuleHandleW(None) }?;
    let hinst = HINSTANCE(hmodule.0);
    let cls_w = wide_null(HOST_WND_CLASS);

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(host_wnd_proc),
        hInstance: hinst,
        lpszClassName: PCWSTR(cls_w.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };

    let host_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls_w.as_ptr()),
            PCWSTR(wide_null("RustEndTask Host").as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
    }?;

    let overlay = OverlayWindow::create(host_hwnd, WM_RET_OVERLAY_CLICK, lang)?;
    let latest_req_id = Arc::new(AtomicU64::new(0));
    let probe_results = Arc::new(Mutex::new(VecDeque::new()));

    let results_cb = Arc::clone(&probe_results);
    let hwnd_raw = host_hwnd.0 as isize;
    let probe_tx = spawn_uia_worker(
        Arc::clone(&latest_req_id),
        Arc::new(move |res| {
            if let Ok(mut q) = results_cb.lock() {
                q.push_back(res);
            }
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut std::ffi::c_void),
                    WM_RET_PROBE_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }),
    );

    let ctx_ptr = Box::into_raw(Box::new(HostContext {
        lang,
        overlay,
        state: OverlayState::Hidden,
        shown_meta: None,
        last_rdown_tb: None,
        latest_req_id,
        probe_tx,
        probe_results,
    }));
    unsafe {
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, ctx_ptr as isize);
    }

    let tray_icon = create_tray_icon();
    if let Some((icon, _)) = tray_icon {
        let _ = add_tray_icon(host_hwnd, icon, lang.strings().tray_tooltip);
    }

    let _hook = HookGuard::spawn(host_hwnd)?;
    signals.mark_ready()?;
    log_line(&format!(
        "host started pid={} lang={}",
        unsafe { windows::Win32::System::Threading::GetCurrentProcessId() },
        lang.tag()
    ));

    let stop_handles = [signals.stop];
    let mut msg = MSG::default();
    'main_loop: loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                break 'main_loop;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if CTRL_STOP_FLAG.load(Ordering::Acquire) {
            break 'main_loop;
        }
        let wait = unsafe { MsgWaitForMultipleObjects(Some(&stop_handles), false, 5000, QS_ALLINPUT) };
        if wait == WAIT_OBJECT_0 {
            break 'main_loop;
        }
    }

    unsafe {
        let _ = KillTimer(host_hwnd, TIMER_WATCH_POPUP);
        remove_tray_icon(host_hwnd);
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(host_hwnd);
        drop(Box::from_raw(ctx_ptr));
    }
    if let Some((icon, owned)) = tray_icon {
        if owned {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
    CTRL_STOP_EVENT_RAW.store(0, Ordering::Release);
    Ok(ExitCode::SUCCESS)
}

pub fn stop_with_timeout(timeout: Duration) -> CliResult<bool> {
    if host_state() == HostState::Stopped {
        return Ok(false);
    }
    let stop_w = wide_null(&scoped_kernel_name(HOST_STOP_EVENT));
    if let Ok(h) = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE | windows::Win32::System::Threading::EVENT_MODIFY_STATE, false, PCWSTR(stop_w.as_ptr())) } {
        let _ = unsafe { SetEvent(h) };
        close(h);
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if host_state() == HostState::Stopped {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(50));
    }
    if host_state() == HostState::Stopped {
        Ok(true)
    } else {
        Err(CliError::new("timed out waiting for ret-host to stop"))
    }
}

pub fn start_host_exe(host_exe: &Path) -> CliResult<()> {
    if !host_exe.is_file() {
        return Err(CliError::new(format!(
            "ret-host.exe not found at {}",
            host_exe.display()
        )));
    }
    if host_state() != HostState::Stopped {
        return Ok(());
    }
    Command::new(host_exe)
        .creation_flags(CREATE_NO_WINDOW.0 | DETACHED_PROCESS.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context(|| format!("failed to launch {}", host_exe.display()))?;

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if is_host_ready() && host_state() == HostState::Running {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(40));
    }
    Err(CliError::new("ret-host did not signal ready within 5s"))
}

pub fn start_default() -> CliResult<()> {
    let exe = std::env::current_exe()?;
    let sibling = exe.with_file_name("ret-host.exe");
    let host_exe = if sibling.is_file() {
        sibling
    } else {
        ret_core::paths::install_root().join("bin").join("ret-host.exe")
    };
    start_host_exe(&host_exe)
}
