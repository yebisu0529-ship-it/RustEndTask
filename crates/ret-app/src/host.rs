use std::collections::VecDeque;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ret_core::freeze_guard::{
    FreezeDecision, FreezeGuardConfig, FreezeGuardMode, FreezeTracker,
};
use ret_core::i18n::{format_end_task, Language};
use ret_core::overlay_state::{
    compute_close_button_docked_rect, compute_docked_rect, compute_freeze_card_rect,
    compute_tray_docked_rect, OverlayState, Rect,
};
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
    CreateEventW, CreateMutexW, GetCurrentProcessId, OpenEventW, OpenMutexW, ResetEvent, SetEvent,
    WaitForSingleObject, CREATE_NO_WINDOW, DETACHED_PROCESS, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VK_ESCAPE, VK_LBUTTON,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconIndirect, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetWindowLongPtrW, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
    KillTimer, LoadIconW, MsgWaitForMultipleObjects, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, TrackPopupMenu,
    TranslateMessage, GWLP_USERDATA, HICON, ICONINFO, IDI_APPLICATION, MF_CHECKED, MF_GRAYED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MSGFLT_ALLOW, PM_REMOVE, QS_ALLINPUT,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSEXW, WS_OVERLAPPED,
};

use crate::config::{config_mtime, load_config, save_config};
use crate::diag::log_line;
use crate::error::{CliError, CliResult, Context};
use crate::freeze_ui::{FreezeCardAction, FreezeCardWindow};
use crate::hook::{
    unpack_coord, HookGuard, HOOK_PAUSED, OVERLAY_VISIBLE, WM_RET_ANY_BUTTON_DOWN,
    WM_RET_LBUTTON_UP, WM_RET_RIGHT_CLICK_DOWN, WM_RET_RIGHT_CLICK_UP,
};
use crate::i18n_win::detect_windows_ui_language;
use crate::install::{is_startup_enabled, set_startup_enabled};
use crate::killer::kill_pids;
use crate::overlay_ui::OverlayWindow;
use crate::reg::wide_null;
use crate::win_probe::{
    find_click_surface, find_jump_list_popup, is_window_cloaked, is_window_still_frozen,
    monitor_info_for_point, scan_frozen_windows, snapshot_visible_top_level_hwnds,
    spawn_uia_worker, ClickSurface, ProbeKind, ProbeRequest, ProbeResult,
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
const WM_RET_FREEZE_EVENT: u32 = WM_APP + 16;
const WM_RET_FREEZE_ACTION: u32 = WM_APP + 17;
const WM_RET_TRAY: u32 = WM_APP + 20;
const TIMER_WATCH_POPUP: usize = 1;

const IDM_TOGGLE_PAUSE: usize = 1001;
const IDM_TOGGLE_STARTUP: usize = 1002;
const IDM_EXIT: usize = 1003;
const IDM_FREEZE_PROMPT: usize = 1010;
const IDM_FREEZE_AUTOKILL: usize = 1011;
const IDM_FREEZE_OFF: usize = 1012;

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
    pub freeze_guard: FreezeGuardConfig,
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
        freeze_guard: load_config(),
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
    surface: ClickSurface,
    popup_is_menu: bool,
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
    surface: ClickSurface,
    x: i32,
    y: i32,
    tb_hwnd: isize,
    tb_rect: Rect,
    pre_existing_hwnds: Vec<isize>,
    at: Instant,
}

struct HostContext {
    lang: Language,
    started: Instant,
    overlay: OverlayWindow,
    freeze_card: FreezeCardWindow,
    freeze_cfg: Arc<Mutex<FreezeGuardConfig>>,
    freeze_tracker: Arc<Mutex<FreezeTracker>>,
    freeze_events: Arc<Mutex<VecDeque<FreezeDecision>>>,
    state: OverlayState,
    shown_meta: Option<ShownMeta>,
    overlay_press_at: Option<Instant>,
    last_rdown_tb: Option<PreCaptureMeta>,
    latest_req_id: Arc<AtomicU64>,
    probe_tx: mpsc::SyncSender<ProbeRequest>,
    probe_results: Arc<Mutex<VecDeque<ProbeResult>>>,
}

impl HostContext {
    fn dismiss_overlay(&mut self, host_hwnd: HWND, reason: &str) {
        self.shown_meta = None;
        self.overlay_press_at = None;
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

    fn trigger_overlay_click(&mut self, host_hwnd: HWND) {
        let click_info = match &self.state {
            OverlayState::Visible {
                target,
                jump_list_hwnd,
                ..
            } => Some((
                target.root_pids.clone(),
                *jump_list_hwnd,
                self.shown_meta.as_ref().is_some_and(|m| m.popup_is_menu),
            )),
            _ => None,
        };
        self.dismiss_overlay(host_hwnd, "clicked");

        if let Some((pids, jl_hwnd, popup_is_menu)) = click_info {
            log_line(&format!("kill triggered pids={pids:?}"));
            if popup_is_menu {
                if let Some(jl) = jl_hwnd {
                    let jh = HWND(jl as *mut std::ffi::c_void);
                    if unsafe { IsWindow(jh).as_bool() && IsWindowVisible(jh).as_bool() } {
                        send_escape_key();
                    }
                }
            }
            thread::spawn(move || {
                let _ = kill_pids(&pids, true, true);
            });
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

fn show_tray_menu(hwnd: HWND, lang: Language, freeze_cfg: &FreezeGuardConfig) {
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let strings = lang.strings();
    let fstrings = lang.freeze_strings();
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
    let freeze_hdr_w = wide_null(fstrings.tray_freeze_guard);
    let f_prompt_w = wide_null(&format!(
        "{} ({}s)",
        fstrings.tray_freeze_prompt, freeze_cfg.threshold_secs
    ));
    let f_autokill_w = wide_null(&format!(
        "{} ({}s -> {}s)",
        fstrings.tray_freeze_autokill,
        freeze_cfg.threshold_secs,
        freeze_cfg.auto_kill_countdown_secs
    ));
    let f_off_w = wide_null(fstrings.tray_freeze_off);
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
        if let Ok(sub) = CreatePopupMenu() {
            let prompt_flag = if freeze_cfg.mode == FreezeGuardMode::Prompt {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            let autokill_flag = if freeze_cfg.mode == FreezeGuardMode::AutoKill {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            let off_flag = if freeze_cfg.mode == FreezeGuardMode::Off {
                MF_CHECKED
            } else {
                MF_UNCHECKED
            };
            let _ = AppendMenuW(
                sub,
                MF_STRING | prompt_flag,
                IDM_FREEZE_PROMPT,
                PCWSTR(f_prompt_w.as_ptr()),
            );
            let _ = AppendMenuW(
                sub,
                MF_STRING | autokill_flag,
                IDM_FREEZE_AUTOKILL,
                PCWSTR(f_autokill_w.as_ptr()),
            );
            let _ = AppendMenuW(
                sub,
                MF_STRING | off_flag,
                IDM_FREEZE_OFF,
                PCWSTR(f_off_w.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_POPUP,
                sub.0 as usize,
                PCWSTR(freeze_hdr_w.as_ptr()),
            );
        }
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
            let overlay_raw = ctx.overlay.hwnd().0 as isize;
            if let Some((surface, tb_hwnd, tb_rect)) = find_click_surface(x, y, overlay_raw) {
                log_line(&format!(
                    "rdown surface={surface:?} ({x},{y}) hwnd=0x{tb_hwnd:X} rect=({},{},{},{})",
                    tb_rect.left, tb_rect.top, tb_rect.right, tb_rect.bottom
                ));
                let needs_snapshot = matches!(
                    surface,
                    ClickSurface::TrayOverflow | ClickSurface::WindowCloseButton
                );
                let pre_existing_hwnds = if needs_snapshot {
                    ctx.last_rdown_tb
                        .as_ref()
                        .filter(|p| {
                            p.surface == surface
                                && p.at.elapsed() < Duration::from_millis(150)
                                && (p.x - x).abs() <= 20
                                && (p.y - y).abs() <= 20
                        })
                        .map(|p| p.pre_existing_hwnds.clone())
                        .unwrap_or_else(snapshot_visible_top_level_hwnds)
                } else {
                    Vec::new()
                };
                ctx.last_rdown_tb = Some(PreCaptureMeta {
                    surface,
                    x,
                    y,
                    tb_hwnd,
                    tb_rect,
                    pre_existing_hwnds: pre_existing_hwnds.clone(),
                    at: Instant::now(),
                });
                let _ = ctx.probe_tx.try_send(ProbeRequest {
                    kind: ProbeKind::PreCapture,
                    req_id: 0,
                    surface,
                    click_x: x,
                    click_y: y,
                    taskbar_hwnd: tb_hwnd,
                    taskbar_rect: tb_rect,
                    ignore_hwnd: overlay_raw,
                    pre_existing_hwnds,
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

            let pre = ctx.last_rdown_tb.take();
            let rdown_fallback = pre.as_ref().and_then(|p| {
                let near = (p.x - x).abs() <= 80 && (p.y - y).abs() <= 80;
                let fresh = p.at.elapsed() <= Duration::from_millis(2500);
                if near && fresh {
                    Some((p.surface, p.tb_hwnd, p.tb_rect))
                } else {
                    None
                }
            });

            let overlay_raw = ctx.overlay.hwnd().0 as isize;
            if let Some((surface, tb_hwnd, tb_rect)) =
                find_click_surface(x, y, overlay_raw).or(rdown_fallback)
            {
                let needs_snapshot = matches!(
                    surface,
                    ClickSurface::TrayOverflow | ClickSurface::WindowCloseButton
                );
                let pre_existing_hwnds = if needs_snapshot {
                    pre.as_ref()
                        .filter(|p| {
                            p.surface == surface && p.at.elapsed() <= Duration::from_millis(2500)
                        })
                        .map(|p| p.pre_existing_hwnds.clone())
                        .unwrap_or_else(snapshot_visible_top_level_hwnds)
                } else {
                    Vec::new()
                };
                let req_id = ctx.latest_req_id.fetch_add(1, Ordering::AcqRel) + 1;
                ctx.state.on_right_click(req_id, x, y);
                let _ = ctx.probe_tx.try_send(ProbeRequest {
                    kind: ProbeKind::ShowOnRelease,
                    req_id,
                    surface,
                    click_x: x,
                    click_y: y,
                    taskbar_hwnd: tb_hwnd,
                    taskbar_rect: tb_rect,
                    ignore_hwnd: overlay_raw,
                    pre_existing_hwnds,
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
                if overlay_rect.contains(x, y) {
                    ctx.overlay_press_at = Some(Instant::now());
                } else {
                    ctx.dismiss_overlay(hwnd, "button_down_outside");
                }
            }
            LRESULT(0)
        }
        WM_RET_LBUTTON_UP => {
            let x = unpack_coord(wparam.0);
            let y = unpack_coord(lparam.0 as usize);
            let in_overlay = matches!(
                &ctx.state,
                OverlayState::Visible { overlay_rect, .. } if overlay_rect.contains(x, y)
            );
            if in_overlay && ctx.overlay_press_at.is_some() {
                ctx.trigger_overlay_click(hwnd);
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
            let docked = match res.surface {
                ClickSurface::Taskbar => compute_docked_rect(
                    res.click_x,
                    res.click_y,
                    jl_rect,
                    res.taskbar_rect,
                    mon,
                    work,
                    dpi,
                    label_w,
                ),
                ClickSurface::TrayOverflow => compute_tray_docked_rect(
                    res.click_x,
                    jl_rect,
                    res.taskbar_rect,
                    mon,
                    dpi,
                    label_w,
                ),
                ClickSurface::WindowCloseButton => compute_close_button_docked_rect(
                    res.taskbar_rect,
                    jl_rect,
                    mon,
                    dpi,
                    label_w,
                ),
            };

            if ctx
                .state
                .on_resolved(res.req_id, Some((target, docked, res.watch_hwnd)))
            {
                log_line(&format!(
                    "show surface={:?} rect=({},{},{},{}) dpi={dpi} watch={:?} menu={} label={label}",
                    res.surface,
                    docked.left,
                    docked.top,
                    docked.right,
                    docked.bottom,
                    res.watch_hwnd,
                    res.popup_is_menu
                ));
                ctx.shown_meta = Some(ShownMeta {
                    surface: res.surface,
                    popup_is_menu: res.popup_is_menu,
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
                ctx.overlay_press_at = None;
                OVERLAY_VISIBLE.store(true, Ordering::Release);
                ctx.overlay.show_at(docked, &label, dpi);
                let _ = SetTimer(hwnd, TIMER_WATCH_POPUP, 80, None);
            }
            LRESULT(0)
        }
        WM_RET_OVERLAY_CLICK => {
            ctx.trigger_overlay_click(hwnd);
            LRESULT(0)
        }
        WM_RET_FREEZE_EVENT => {
            let mut batch = Vec::new();
            if let Ok(mut q) = ctx.freeze_events.lock() {
                while let Some(ev) = q.pop_front() {
                    batch.push(ev);
                }
            }
            for ev in batch {
                match ev {
                    FreezeDecision::None => {}
                    FreezeDecision::ShowOrUpdate(alert) => {
                        let mode = ctx
                            .freeze_cfg
                            .lock()
                            .map(|c| c.mode)
                            .unwrap_or(FreezeGuardMode::Prompt);
                        if !ctx.freeze_card.is_visible() {
                            log_line(&format!(
                                "freeze_guard show pid={} exe={} mode={:?} frozen={}s cd={:?}",
                                alert.pid,
                                alert.exe_name,
                                mode,
                                alert.frozen_secs,
                                alert.countdown_remaining
                            ));
                        }
                        ctx.lang = detect_windows_ui_language();
                        ctx.freeze_card.set_language(ctx.lang);
                        let (_, work, dpi) = monitor_info_for_point(0, 0);
                        let card_rect = compute_freeze_card_rect(work, dpi);
                        ctx.freeze_card.show_alert(card_rect, &alert, dpi);
                    }
                    FreezeDecision::AutoKillNow(alert) => {
                        ctx.freeze_card.hide();
                        if is_window_still_frozen(alert.hwnd, alert.pid) {
                            log_line(&format!(
                                "freeze_guard auto_kill pid={} exe={} frozen={}s",
                                alert.pid, alert.exe_name, alert.frozen_secs
                            ));
                            if let Ok(mut t) = ctx.freeze_tracker.lock() {
                                t.on_killed(alert.pid);
                            }
                            let pids = vec![alert.pid];
                            thread::spawn(move || {
                                let _ = kill_pids(&pids, true, true);
                            });
                        } else {
                            log_line(&format!(
                                "freeze_guard dismiss reason=recovered_before_kill pid={}",
                                alert.pid
                            ));
                        }
                    }
                    FreezeDecision::Dismiss(reason) => {
                        if ctx.freeze_card.is_visible() {
                            log_line(&format!("freeze_guard dismiss reason={reason}"));
                        }
                        ctx.freeze_card.hide();
                    }
                }
            }
            LRESULT(0)
        }
        WM_RET_FREEZE_ACTION => {
            let Some(action) = FreezeCardAction::from_wparam(wparam.0) else {
                return LRESULT(0);
            };
            let pid = lparam.0 as u32;
            ctx.freeze_card.hide();
            match action {
                FreezeCardAction::EndTask => {
                    if pid > 4 {
                        log_line(&format!("freeze_guard user_kill pid={pid}"));
                        if let Ok(mut t) = ctx.freeze_tracker.lock() {
                            t.on_killed(pid);
                        }
                        thread::spawn(move || {
                            let _ = kill_pids(&[pid], true, true);
                        });
                    }
                }
                FreezeCardAction::WaitOrCancel | FreezeCardAction::Close => {
                    let snooze = ctx
                        .freeze_cfg
                        .lock()
                        .map(|c| c.snooze_secs)
                        .unwrap_or(60);
                    let now_secs = ctx.started.elapsed().as_secs();
                    log_line(&format!(
                        "freeze_guard user_wait pid={pid} snooze={snooze}s"
                    ));
                    if let Ok(mut t) = ctx.freeze_tracker.lock() {
                        t.on_wait(pid, now_secs, snooze);
                    }
                }
                FreezeCardAction::Ignore => {
                    log_line(&format!("freeze_guard user_ignore pid={pid}"));
                    if let Ok(mut t) = ctx.freeze_tracker.lock() {
                        t.on_ignore_session(pid);
                    }
                }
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
                        let press_grace = ctx
                            .overlay_press_at
                            .is_some_and(|t| t.elapsed() < Duration::from_millis(600));
                        let mut pt = POINT::default();
                        let lbtn_down_on_overlay =
                            (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0
                                && GetCursorPos(&mut pt).is_ok()
                                && overlay_rect.contains(pt.x, pt.y);
                        if past_grace && !press_grace && !lbtn_down_on_overlay {
                            let jh = HWND(*jl as *mut std::ffi::c_void);
                            let watching_target_window = ctx.shown_meta.as_ref().is_some_and(|m| {
                                m.surface == ClickSurface::WindowCloseButton && !m.popup_is_menu
                            });
                            if !IsWindow(jh).as_bool()
                                || (!watching_target_window
                                    && (!IsWindowVisible(jh).as_bool() || is_window_cloaked(jh)))
                                || (watching_target_window
                                    && !IsHungAppWindow(jh).as_bool()
                                    && (!IsWindowVisible(jh).as_bool() || is_window_cloaked(jh)))
                            {
                                hide_reason = Some("jl_closed");
                            } else if watching_target_window && IsIconic(jh).as_bool() {
                                hide_reason = Some("target_minimized");
                            }
                        }
                    } else if !esc_down {
                        if let Some(meta) = &ctx.shown_meta {
                            if meta.surface == ClickSurface::Taskbar
                                && meta.shown_at.elapsed() <= Duration::from_millis(500)
                            {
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
                ctx.freeze_card.set_language(ctx.lang);
                let cfg_snap = ctx
                    .freeze_cfg
                    .lock()
                    .map(|c| c.clone())
                    .unwrap_or_else(|_| load_config());
                show_tray_menu(hwnd, ctx.lang, &cfg_snap);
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
                        ctx.freeze_card.hide();
                    }
                }
                IDM_FREEZE_PROMPT | IDM_FREEZE_AUTOKILL | IDM_FREEZE_OFF => {
                    let next_mode = match id {
                        IDM_FREEZE_PROMPT => FreezeGuardMode::Prompt,
                        IDM_FREEZE_AUTOKILL => FreezeGuardMode::AutoKill,
                        _ => FreezeGuardMode::Off,
                    };
                    if let Ok(mut cfg) = ctx.freeze_cfg.lock() {
                        cfg.mode = next_mode;
                        let _ = save_config(&cfg);
                    }
                    if next_mode == FreezeGuardMode::Off {
                        ctx.freeze_card.hide();
                    }
                    log_line(&format!("freeze_guard mode={next_mode:?} via=tray"));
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

    unsafe {
        let _ = ChangeWindowMessageFilterEx(host_hwnd, WM_RET_TRAY, MSGFLT_ALLOW, None);
    }

    let overlay = OverlayWindow::create(host_hwnd, WM_RET_OVERLAY_CLICK, lang)?;
    let freeze_card = FreezeCardWindow::create(host_hwnd, WM_RET_FREEZE_ACTION, lang)?;
    let started = Instant::now();
    let freeze_cfg = Arc::new(Mutex::new(load_config()));
    let freeze_tracker = Arc::new(Mutex::new(FreezeTracker::new()));
    let freeze_events = Arc::new(Mutex::new(VecDeque::new()));
    let latest_req_id = Arc::new(AtomicU64::new(0));
    let probe_results = Arc::new(Mutex::new(VecDeque::new()));

    let results_cb = Arc::clone(&probe_results);
    let hwnd_raw = host_hwnd.0 as isize;
    let (probe_tx, uia_worker) = spawn_uia_worker(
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

    let watchdog_stop = Arc::new(AtomicBool::new(false));
    let stop_w = Arc::clone(&watchdog_stop);
    let cfg_w = Arc::clone(&freeze_cfg);
    let tracker_w = Arc::clone(&freeze_tracker);
    let events_w = Arc::clone(&freeze_events);
    let ignore_hwnds = [overlay.hwnd().0 as isize, freeze_card.hwnd().0 as isize];
    let self_pid = unsafe { GetCurrentProcessId() };
    let freeze_watchdog = thread::Builder::new()
        .name("ret-freeze-watchdog".into())
        .spawn(move || {
            let mut last_mtime = config_mtime();
            'watchdog: loop {
                let tick_start = Instant::now();
                let cur_mtime = config_mtime();
                if cur_mtime != last_mtime {
                    last_mtime = cur_mtime;
                    let fresh = load_config();
                    if let Ok(mut guard) = cfg_w.lock() {
                        *guard = fresh;
                    }
                }

                let paused = HOOK_PAUSED.load(Ordering::Relaxed);
                let cfg = if paused {
                    FreezeGuardConfig {
                        mode: FreezeGuardMode::Off,
                        ..Default::default()
                    }
                } else {
                    cfg_w.lock().map(|c| c.clone()).unwrap_or_default()
                };

                let observations = if cfg.mode == FreezeGuardMode::Off {
                    Vec::new()
                } else {
                    scan_frozen_windows(self_pid, &ignore_hwnds)
                };

                let now_secs = started.elapsed().as_secs();
                let decision = tracker_w
                    .lock()
                    .map(|mut t| t.tick(now_secs, &observations, &cfg))
                    .unwrap_or(FreezeDecision::None);

                if !matches!(decision, FreezeDecision::None) {
                    if let Ok(mut q) = events_w.lock() {
                        q.push_back(decision);
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut std::ffi::c_void),
                            WM_RET_FREEZE_EVENT,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }

                while tick_start.elapsed() < Duration::from_secs(1) {
                    if stop_w.load(Ordering::Acquire) {
                        break 'watchdog;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if stop_w.load(Ordering::Acquire) {
                    break 'watchdog;
                }
            }
        })
        .ok();

    let ctx_ptr = Box::into_raw(Box::new(HostContext {
        lang,
        started,
        overlay,
        freeze_card,
        freeze_cfg,
        freeze_tracker,
        freeze_events,
        state: OverlayState::Hidden,
        shown_meta: None,
        overlay_press_at: None,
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

    let hook_guard = HookGuard::spawn(host_hwnd)?;
    signals.mark_ready()?;
    log_line(&format!(
        "host started pid={} lang={}",
        self_pid,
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

    drop(hook_guard);

    watchdog_stop.store(true, Ordering::Release);
    if let Some(handle) = freeze_watchdog {
        let _ = handle.join();
    }

    unsafe {
        let _ = KillTimer(host_hwnd, TIMER_WATCH_POPUP);
        remove_tray_icon(host_hwnd);
        SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(host_hwnd);
        drop(Box::from_raw(ctx_ptr));
    }
    let _ = uia_worker.join();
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
    match host_state() {
        HostState::Stopped => return Ok(false),
        HostState::RunningOtherIntegrity => {
            return Err(CliError::new(
                "ret-host is running elevated (Administrator); stop or reinstall from an elevated PowerShell",
            ));
        }
        HostState::Running => {}
    }
    let stop_w = wide_null(&scoped_kernel_name(HOST_STOP_EVENT));
    match unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE | windows::Win32::System::Threading::EVENT_MODIFY_STATE,
            false,
            PCWSTR(stop_w.as_ptr()),
        )
    } {
        Ok(h) => {
            let _ = unsafe { SetEvent(h) };
            close(h);
        }
        Err(_) if unsafe { GetLastError() } == ERROR_ACCESS_DENIED => {
            return Err(CliError::new(
                "ret-host is running elevated (Administrator); stop or reinstall from an elevated PowerShell",
            ));
        }
        Err(_) => {}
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
