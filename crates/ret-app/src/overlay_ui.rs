use std::mem::size_of;

use ret_core::i18n::Language;
use ret_core::overlay_state::{scale_px, Rect};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, ExtCreatePen, FillRect,
    FrameRect, GetDC, LineTo, MoveToEx, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    UpdateWindow, BS_SOLID, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CALCRECT, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_SEMIBOLD,
    HFONT, LOGBRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_ENDCAP_ROUND, PS_GEOMETRIC,
    PS_JOIN_ROUND, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    PostMessageW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_USERDATA,
    HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::reg::{read_hkcu_dword, wide_null};

pub const OVERLAY_WND_CLASS: &str = "RustEndTaskOverlay_v1";

pub fn detect_system_dark_mode() -> bool {
    let personalize = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    if let Ok(Some(val)) = read_hkcu_dword(personalize, "SystemUsesLightTheme") {
        return val == 0;
    }
    if let Ok(Some(val)) = read_hkcu_dword(personalize, "AppsUseLightTheme") {
        return val == 0;
    }
    true
}

fn font_family_for(lang: Language) -> &'static str {
    match lang {
        Language::Ja => "Yu Gothic UI",
        Language::ZhHans => "Microsoft YaHei UI",
        Language::ZhHant => "Microsoft JhengHei UI",
        Language::Ko => "Malgun Gothic",
        _ => "Segoe UI",
    }
}

fn create_ui_font(lang: Language, dpi: u32) -> HFONT {
    let height = -scale_px(14, dpi);
    let face_w = wide_null(font_family_for(lang));
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face_w.as_ptr()),
        )
    }
}

struct OverlayInner {
    host_hwnd: HWND,
    click_msg: u32,
    lang: Language,
    label: String,
    dpi: u32,
    dark_mode: bool,
    hovered: bool,
    tracking_leave: bool,
}

pub struct OverlayWindow {
    hwnd: HWND,
    inner: *mut OverlayInner,
}

impl OverlayWindow {
    pub fn create(host_hwnd: HWND, click_msg: u32, lang: Language) -> windows_core::Result<Self> {
        let hmodule = unsafe { GetModuleHandleW(None)? };
        let hinst = HINSTANCE(hmodule.0);
        let cls_w = wide_null(OVERLAY_WND_CLASS);
        let cursor = unsafe { LoadCursorW(None, IDC_HAND)? };

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: PCWSTR(cls_w.as_ptr()),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) };

        let inner = Box::into_raw(Box::new(OverlayInner {
            host_hwnd,
            click_msg,
            lang,
            label: lang.strings().end_task.to_string(),
            dpi: 96,
            dark_mode: detect_system_dark_mode(),
            hovered: false,
            tracking_leave: false,
        }));

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(wide_null("RustEndTask").as_ptr()),
                WS_POPUP,
                0,
                0,
                200,
                40,
                None,
                None,
                hinst,
                None,
            )?
        };

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, inner as isize);
        }
        apply_dwm_chrome(hwnd, unsafe { (*inner).dark_mode });

        Ok(Self { hwnd, inner })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_language(&self, lang: Language) {
        unsafe {
            (*self.inner).lang = lang;
        }
    }

    pub fn measure_label_width(&self, label: &str, dpi: u32) -> i32 {
        let lang = unsafe { (*self.inner).lang };
        let hdc = unsafe { GetDC(self.hwnd) };
        if hdc.is_invalid() {
            return scale_px(210, dpi);
        }
        let font = create_ui_font(lang, dpi);
        let old = unsafe { SelectObject(hdc, font) };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 2000,
            bottom: 100,
        };
        let mut label_w: Vec<u16> = label.encode_utf16().collect();
        unsafe {
            DrawTextW(
                hdc,
                &mut label_w,
                &mut rect,
                DT_CALCRECT | DT_SINGLELINE,
            );
            SelectObject(hdc, old);
            let _ = DeleteObject(font);
            ReleaseDC(self.hwnd, hdc);
        }
        let icon_and_margins = scale_px(14 + 14 + 10 + 18, dpi);
        (rect.right - rect.left) + icon_and_margins
    }

    pub fn show_at(&self, rect: Rect, label: &str, dpi: u32) {
        let dark = detect_system_dark_mode();
        unsafe {
            let st = &mut *self.inner;
            st.label = label.to_string();
            st.dpi = dpi;
            st.hovered = false;
            st.tracking_leave = false;
            st.dark_mode = dark;
        }
        apply_dwm_chrome(self.hwnd, dark);
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, None, false);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let st = &mut *self.inner;
            st.hovered = false;
            st.tracking_leave = false;
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn colorref(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

fn apply_dwm_chrome(hwnd: HWND, dark_mode: bool) {
    let corner = DWMWCP_ROUND.0 as u32;
    let dark: i32 = i32::from(dark_mode);
    let border = if dark_mode {
        colorref(66, 66, 66)
    } else {
        colorref(214, 214, 214)
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&border as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

fn paint_overlay(hwnd: HWND, st: &OverlayInner) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_invalid() {
        return;
    }

    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let mem_dc = unsafe { CreateCompatibleDC(hdc) };
    let mem_bmp = unsafe { CreateCompatibleBitmap(hdc, w, h) };
    let old_bmp = unsafe { SelectObject(mem_dc, mem_bmp) };

    let (bg, border, fg, x_color) = if st.hovered {
        (
            colorref(196, 43, 28),
            colorref(216, 64, 48),
            colorref(255, 255, 255),
            colorref(255, 255, 255),
        )
    } else if st.dark_mode {
        (
            colorref(36, 36, 36),
            colorref(66, 66, 66),
            colorref(245, 245, 245),
            colorref(232, 76, 64),
        )
    } else {
        (
            colorref(249, 249, 249),
            colorref(214, 214, 214),
            colorref(28, 28, 28),
            colorref(196, 43, 28),
        )
    };

    unsafe {
        let bg_brush = CreateSolidBrush(COLORREF(bg));
        FillRect(mem_dc, &rc, bg_brush);
        let _ = DeleteObject(bg_brush);

        let border_brush = CreateSolidBrush(COLORREF(border));
        FrameRect(mem_dc, &rc, border_brush);
        let _ = DeleteObject(border_brush);

        let icon_pad_x = scale_px(14, st.dpi);
        let icon_size = scale_px(10, st.dpi);
        let cx = rc.left + icon_pad_x + icon_size / 2;
        let cy = (rc.top + rc.bottom) / 2;
        let half = (icon_size / 2).max(4);
        let stroke = scale_px(2, st.dpi).max(2) as u32;

        let lb = LOGBRUSH {
            lbStyle: BS_SOLID,
            lbColor: COLORREF(x_color),
            lbHatch: 0,
        };
        let pen = ExtCreatePen(
            PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND,
            stroke,
            &lb,
            None,
        );
        let fallback_pen = if pen.is_invalid() {
            CreatePen(PS_SOLID, stroke as i32, COLORREF(x_color))
        } else {
            pen
        };
        let old_pen = SelectObject(mem_dc, fallback_pen);
        let _ = MoveToEx(mem_dc, cx - half, cy - half, None);
        let _ = LineTo(mem_dc, cx + half, cy + half);
        let _ = MoveToEx(mem_dc, cx + half, cy - half, None);
        let _ = LineTo(mem_dc, cx - half, cy + half);
        SelectObject(mem_dc, old_pen);
        let _ = DeleteObject(fallback_pen);

        let font = create_ui_font(st.lang, st.dpi);
        let old_font = SelectObject(mem_dc, font);
        SetBkMode(mem_dc, TRANSPARENT);
        SetTextColor(mem_dc, COLORREF(fg));

        let mut text_rc = RECT {
            left: cx + half + scale_px(10, st.dpi),
            top: rc.top,
            right: rc.right - scale_px(10, st.dpi),
            bottom: rc.bottom,
        };
        let mut label_w: Vec<u16> = st.label.encode_utf16().collect();
        DrawTextW(
            mem_dc,
            &mut label_w,
            &mut text_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(font);

        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(mem_bmp);
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OverlayInner;
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                if !st.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        st.tracking_leave = true;
                    }
                }
                if !st.hovered {
                    st.hovered = true;
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.tracking_leave = false;
                if st.hovered {
                    st.hovered = false;
                    let _ = windows::Win32::Graphics::Gdi::InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                let st = &*ptr;
                let _ = PostMessageW(st.host_hwnd, st.click_msg, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => LRESULT(0),
        WM_PAINT => {
            if !ptr.is_null() {
                paint_overlay(hwnd, &*ptr);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
