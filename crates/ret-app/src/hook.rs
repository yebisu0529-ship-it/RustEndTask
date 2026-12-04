use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, MSG, MSLLHOOKSTRUCT,
    WH_MOUSE_LL, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP,
};

use crate::error::{CliError, CliResult};

pub const WM_RET_RIGHT_CLICK_UP: u32 = WM_APP + 10;
pub const WM_RET_ANY_BUTTON_DOWN: u32 = WM_APP + 11;
pub const WM_RET_RIGHT_CLICK_DOWN: u32 = WM_APP + 14;
pub const WM_RET_LBUTTON_UP: u32 = WM_APP + 15;

pub static HOOK_PAUSED: AtomicBool = AtomicBool::new(false);
pub static OVERLAY_VISIBLE: AtomicBool = AtomicBool::new(false);

static HOST_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

#[inline]
pub fn pack_coord(v: i32) -> usize {
    (v as u32) as usize
}

#[inline]
pub fn unpack_coord(v: usize) -> i32 {
    (v as u32) as i32
}

unsafe extern "system" fn low_level_mouse_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 && !HOOK_PAUSED.load(Ordering::Relaxed) {
        let msg = w_param.0 as u32;
        if msg == WM_RBUTTONDOWN {
            let host_raw = HOST_HWND_RAW.load(Ordering::Relaxed);
            if host_raw != 0 {
                let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
                let _ = PostMessageW(
                    HWND(host_raw as *mut std::ffi::c_void),
                    WM_RET_RIGHT_CLICK_DOWN,
                    WPARAM(pack_coord(info.pt.x)),
                    LPARAM(pack_coord(info.pt.y) as isize),
                );
            }
        } else if msg == WM_RBUTTONUP {
            let host_raw = HOST_HWND_RAW.load(Ordering::Relaxed);
            if host_raw != 0 {
                let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
                let _ = PostMessageW(
                    HWND(host_raw as *mut std::ffi::c_void),
                    WM_RET_RIGHT_CLICK_UP,
                    WPARAM(pack_coord(info.pt.x)),
                    LPARAM(pack_coord(info.pt.y) as isize),
                );
            }
        } else if (msg == WM_LBUTTONDOWN || msg == WM_MBUTTONDOWN)
            && OVERLAY_VISIBLE.load(Ordering::Relaxed)
        {
            let host_raw = HOST_HWND_RAW.load(Ordering::Relaxed);
            if host_raw != 0 {
                let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
                let _ = PostMessageW(
                    HWND(host_raw as *mut std::ffi::c_void),
                    WM_RET_ANY_BUTTON_DOWN,
                    WPARAM(pack_coord(info.pt.x)),
                    LPARAM(pack_coord(info.pt.y) as isize),
                );
            }
        } else if msg == WM_LBUTTONUP && OVERLAY_VISIBLE.load(Ordering::Relaxed) {
            let host_raw = HOST_HWND_RAW.load(Ordering::Relaxed);
            if host_raw != 0 {
                let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
                let _ = PostMessageW(
                    HWND(host_raw as *mut std::ffi::c_void),
                    WM_RET_LBUTTON_UP,
                    WPARAM(pack_coord(info.pt.x)),
                    LPARAM(pack_coord(info.pt.y) as isize),
                );
            }
        }
    }
    CallNextHookEx(None, n_code, w_param, l_param)
}

pub struct HookGuard {
    thread: Option<JoinHandle<()>>,
}

impl HookGuard {
    pub fn spawn(host_hwnd: HWND) -> CliResult<Self> {
        HOST_HWND_RAW.store(host_hwnd.0 as isize, Ordering::Release);
        OVERLAY_VISIBLE.store(false, Ordering::Release);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let thread = thread::Builder::new()
            .name("ret-mouse-hook".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                HOOK_THREAD_ID.store(tid, Ordering::Release);

                let hmod = unsafe { GetModuleHandleW(None) }
                    .map(|m| HINSTANCE(m.0))
                    .unwrap_or_default();

                let hook: HHOOK = match unsafe {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), hmod, 0)
                } {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("SetWindowsHookExW failed: {}", e.message())));
                        HOOK_THREAD_ID.store(0, Ordering::Release);
                        return;
                    }
                };

                let _ = ready_tx.send(Ok(()));

                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                unsafe {
                    let _ = UnhookWindowsHookEx(hook);
                }
                HOOK_THREAD_ID.store(0, Ordering::Release);
            })
            .map_err(|e| CliError::new(format!("spawn hook thread failed: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(CliError::new(err))
            }
            Err(e) => {
                let _ = thread.join();
                Err(CliError::new(format!("hook thread failed before ready: {e}")))
            }
        }
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        HOST_HWND_RAW.store(0, Ordering::Release);
        OVERLAY_VISIBLE.store(false, Ordering::Release);
        let tid = HOOK_THREAD_ID.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
