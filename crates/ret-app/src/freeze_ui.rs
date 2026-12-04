use std::mem::size_of;

use ret_core::freeze_guard::ActiveFreezeAlert;
use ret_core::i18n::{format_freeze_subtitle, Language};
use ret_core::overlay_state::{scale_px, Rect};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, ExtCreatePen, FillRect,
    FrameRect, InvalidateRect, LineTo, MoveToEx, RoundRect, SelectObject, SetBkMode,
    SetTextColor, UpdateWindow, BS_SOLID, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    FF_DONTCARE, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HFONT, LOGBRUSH, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_ENDCAP_ROUND, PS_GEOMETRIC, PS_JOIN_ROUND, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::overlay_ui::detect_system_dark_mode;
use crate::reg::wide_null;

pub const FREEZE_CARD_WND_CLASS: &str = "RustEndTaskFreezeCard_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum FreezeCardAction {
    EndTask = 1,
    WaitOrCancel = 2,
    Ignore = 3,
    Close = 4,
}

impl FreezeCardAction {
    pub fn from_wparam(val: usize) -> Option<Self> {
        match val {
            1 => Some(Self::EndTask),
            2 => Some(Self::WaitOrCancel),
            3 => Some(Self::Ignore),
            4 => Some(Self::Close),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CardButtonLayout {
    end_task: Rect,
    wait_or_cancel: Rect,
    ignore: Option<Rect>,
    close: Rect,
}

fn compute_button_layout(w: i32, h: i32, dpi: u32, has_countdown: bool) -> CardButtonLayout {
    let close_size = scale_px(24, dpi).min(w.max(1)).min(h.max(1));
    let close_pad_r = scale_px(10, dpi);
    let close_pad_t = scale_px(8, dpi);
    let close_left = (w - close_pad_r - close_size).max(0);
    let close = Rect {
        left: close_left,
        top: close_pad_t,
        right: close_left + close_size,
        bottom: (close_pad_t + close_size).min(h),
    };

    let pad_x = scale_px(16, dpi);
    let bottom_margin = scale_px(14, dpi);
    let btn_h = scale_px(30, dpi);
    let gap = scale_px(8, dpi);
    let bottom = (h - bottom_margin).max(btn_h);
    let top = bottom - btn_h;
    let total_w = (w - pad_x * 2).max(60);

    if has_countdown {
        let avail = (total_w - gap).max(20);
        let w1 = (avail * 52) / 100;
        let end_task = Rect {
            left: pad_x,
            top,
            right: pad_x + w1,
            bottom,
        };
        let x2 = end_task.right + gap;
        let wait_or_cancel = Rect {
            left: x2,
            top,
            right: (pad_x + total_w).max(x2 + 10),
            bottom,
        };
        CardButtonLayout {
            end_task,
            wait_or_cancel,
            ignore: None,
            close,
        }
    } else {
        let avail = (total_w - gap * 2).max(30);
        let w1 = (avail * 42) / 100;
        let w2 = (avail * 30) / 100;
        let end_task = Rect {
            left: pad_x,
            top,
            right: pad_x + w1,
            bottom,
        };
        let x2 = end_task.right + gap;
        let wait_or_cancel = Rect {
            left: x2,
            top,
            right: x2 + w2,
            bottom,
        };
        let x3 = wait_or_cancel.right + gap;
        let ignore = Rect {
            left: x3,
            top,
            right: (pad_x + total_w).max(x3 + 10),
            bottom,
        };
        CardButtonLayout {
            end_task,
            wait_or_cancel,
            ignore: Some(ignore),
            close,
        }
    }
}

fn hit_test_layout(layout: &CardButtonLayout, x: i32, y: i32) -> Option<FreezeCardAction> {
    if layout.end_task.contains(x, y) {
        Some(FreezeCardAction::EndTask)
    } else if layout.wait_or_cancel.contains(x, y) {
        Some(FreezeCardAction::WaitOrCancel)
    } else if layout.ignore.is_some_and(|r| r.contains(x, y)) {
        Some(FreezeCardAction::Ignore)
    } else if layout.close.contains(x, y) {
        Some(FreezeCardAction::Close)
    } else {
        None
    }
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

fn create_card_font(lang: Language, pt_dip: i32, dpi: u32, weight: i32) -> HFONT {
    let height = -scale_px(pt_dip, dpi);
    let face_w = wide_null(font_family_for(lang));
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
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

struct FreezeCardInner {
    host_hwnd: HWND,
    action_msg: u32,
    lang: Language,
    dpi: u32,
    dark_mode: bool,
    hovered: Option<FreezeCardAction>,
    tracking_leave: bool,
    alert: Option<ActiveFreezeAlert>,
}

pub struct FreezeCardWindow {
    hwnd: HWND,
    inner: *mut FreezeCardInner,
}

impl FreezeCardWindow {
    pub fn create(host_hwnd: HWND, action_msg: u32, lang: Language) -> windows_core::Result<Self> {
        let hmodule = unsafe { GetModuleHandleW(None)? };
        let hinst = HINSTANCE(hmodule.0);
        let cls_w = wide_null(FREEZE_CARD_WND_CLASS);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(freeze_card_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: PCWSTR(cls_w.as_ptr()),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) };

        let inner = Box::into_raw(Box::new(FreezeCardInner {
            host_hwnd,
            action_msg,
            lang,
            dpi: 96,
            dark_mode: detect_system_dark_mode(),
            hovered: None,
            tracking_leave: false,
            alert: None,
        }));

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(wide_null("RustEndTask Freeze Guard").as_ptr()),
                WS_POPUP,
                0,
                0,
                368,
                132,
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

    pub fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn show_alert(&self, rect: Rect, alert: &ActiveFreezeAlert, dpi: u32) {
        let dark = detect_system_dark_mode();
        unsafe {
            let st = &mut *self.inner;
            st.dpi = dpi;
            st.dark_mode = dark;
            st.alert = Some(alert.clone());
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
            let _ = InvalidateRect(self.hwnd, None, false);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    pub fn hide(&self) {
        unsafe {
            let st = &mut *self.inner;
            st.hovered = None;
            st.tracking_leave = false;
            st.alert = None;
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for FreezeCardWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

struct PillStyle {
    bg: u32,
    border: u32,
    fg: u32,
    radius: i32,
}

fn draw_pill_button(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: Rect,
    style: PillStyle,
    label: &str,
    font: HFONT,
) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(style.bg));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(style.border));
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            style.radius,
            style.radius,
        );
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(pen);
        let _ = DeleteObject(brush);

        let old_font = SelectObject(hdc, font);
        SetTextColor(hdc, COLORREF(style.fg));
        let mut r = RECT {
            left: rect.left + 4,
            top: rect.top,
            right: rect.right - 4,
            bottom: rect.bottom,
        };
        let mut wtext: Vec<u16> = label.encode_utf16().collect();
        DrawTextW(
            hdc,
            &mut wtext,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(hdc, old_font);
    }
}

fn paint_freeze_card(hwnd: HWND, st: &FreezeCardInner) {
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

    let (bg, border, title_fg, sub_fg, sec_bg, sec_hover, sec_border, sec_fg, close_hover_bg) =
        if st.dark_mode {
            (
                colorref(34, 34, 36),
                colorref(66, 66, 68),
                colorref(246, 246, 246),
                colorref(178, 178, 184),
                colorref(50, 50, 54),
                colorref(66, 66, 72),
                colorref(76, 76, 82),
                colorref(240, 240, 240),
                colorref(58, 58, 62),
            )
        } else {
            (
                colorref(250, 250, 251),
                colorref(212, 212, 216),
                colorref(24, 24, 26),
                colorref(96, 96, 104),
                colorref(236, 236, 240),
                colorref(222, 222, 228),
                colorref(204, 204, 210),
                colorref(28, 28, 30),
                colorref(230, 230, 235),
            )
        };

    let red_accent = colorref(216, 59, 44);
    let red_bg = colorref(196, 43, 28);
    let red_hover = colorref(220, 62, 46);
    let white = colorref(255, 255, 255);

    unsafe {
        let bg_brush = CreateSolidBrush(COLORREF(bg));
        FillRect(mem_dc, &rc, bg_brush);
        let _ = DeleteObject(bg_brush);

        let border_brush = CreateSolidBrush(COLORREF(border));
        FrameRect(mem_dc, &rc, border_brush);
        let _ = DeleteObject(border_brush);

        SetBkMode(mem_dc, TRANSPARENT);
    }

    let strings = st.lang.freeze_strings();
    let has_countdown = st
        .alert
        .as_ref()
        .is_some_and(|a| a.countdown_remaining.is_some());
    let layout = compute_button_layout(w, h, st.dpi, has_countdown);

    // Top row: red status dot + title + top-right close 'x'
    let pad_x = scale_px(16, st.dpi);
    let header_y = scale_px(13, st.dpi);
    let dot_size = scale_px(8, st.dpi).max(6);
    unsafe {
        let dot_brush = CreateSolidBrush(COLORREF(red_accent));
        let dot_pen = CreatePen(PS_SOLID, 1, COLORREF(red_accent));
        let ob = SelectObject(mem_dc, dot_brush);
        let op = SelectObject(mem_dc, dot_pen);
        let dot_top = header_y + scale_px(5, st.dpi);
        let _ = Ellipse(
            mem_dc,
            pad_x,
            dot_top,
            pad_x + dot_size,
            dot_top + dot_size,
        );
        SelectObject(mem_dc, op);
        SelectObject(mem_dc, ob);
        let _ = DeleteObject(dot_pen);
        let _ = DeleteObject(dot_brush);
    }

    let header_font = create_card_font(st.lang, 12, st.dpi, FW_SEMIBOLD.0 as i32);
    let app_font = create_card_font(st.lang, 15, st.dpi, FW_BOLD.0 as i32);
    let sub_font = create_card_font(st.lang, 12, st.dpi, FW_NORMAL.0 as i32);
    let btn_font = create_card_font(st.lang, 13, st.dpi, FW_SEMIBOLD.0 as i32);

    unsafe {
        let old_f = SelectObject(mem_dc, header_font);
        SetTextColor(mem_dc, COLORREF(sub_fg));
        let mut hdr_rc = RECT {
            left: pad_x + dot_size + scale_px(8, st.dpi),
            top: header_y,
            right: layout.close.left - scale_px(6, st.dpi),
            bottom: header_y + scale_px(20, st.dpi),
        };
        let mut title_w: Vec<u16> = strings.title.encode_utf16().collect();
        DrawTextW(
            mem_dc,
            &mut title_w,
            &mut hdr_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(mem_dc, old_f);
    }

    // Top-right close icon ('x')
    unsafe {
        if st.hovered == Some(FreezeCardAction::Close) {
            let hbrush = CreateSolidBrush(COLORREF(close_hover_bg));
            let hpen = CreatePen(PS_SOLID, 1, COLORREF(close_hover_bg));
            let ob = SelectObject(mem_dc, hbrush);
            let op = SelectObject(mem_dc, hpen);
            let r = scale_px(6, st.dpi);
            let _ = RoundRect(
                mem_dc,
                layout.close.left,
                layout.close.top,
                layout.close.right,
                layout.close.bottom,
                r,
                r,
            );
            SelectObject(mem_dc, op);
            SelectObject(mem_dc, ob);
            let _ = DeleteObject(hpen);
            let _ = DeleteObject(hbrush);
        }

        let cx = (layout.close.left + layout.close.right) / 2;
        let cy = (layout.close.top + layout.close.bottom) / 2;
        let half = scale_px(4, st.dpi).max(3);
        let stroke = scale_px(2, st.dpi).max(1) as u32;
        let lb = LOGBRUSH {
            lbStyle: BS_SOLID,
            lbColor: COLORREF(if st.hovered == Some(FreezeCardAction::Close) {
                title_fg
            } else {
                sub_fg
            }),
            lbHatch: 0,
        };
        let pen = ExtCreatePen(
            PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND,
            stroke,
            &lb,
            None,
        );
        let actual_pen = if pen.is_invalid() {
            CreatePen(PS_SOLID, stroke as i32, COLORREF(sub_fg))
        } else {
            pen
        };
        let old_p = SelectObject(mem_dc, actual_pen);
        let _ = MoveToEx(mem_dc, cx - half, cy - half, None);
        let _ = LineTo(mem_dc, cx + half, cy + half);
        let _ = MoveToEx(mem_dc, cx + half, cy - half, None);
        let _ = LineTo(mem_dc, cx - half, cy + half);
        SelectObject(mem_dc, old_p);
        let _ = DeleteObject(actual_pen);
    }

    // Body: App name + subtitle
    if let Some(ref alert) = st.alert {
        let app_top = scale_px(36, st.dpi);
        let sub_top = scale_px(60, st.dpi);
        unsafe {
            let old_f = SelectObject(mem_dc, app_font);
            SetTextColor(mem_dc, COLORREF(title_fg));
            let mut app_rc = RECT {
                left: pad_x,
                top: app_top,
                right: w - pad_x,
                bottom: app_top + scale_px(22, st.dpi),
            };
            let mut app_w: Vec<u16> = alert.display_name.encode_utf16().collect();
            DrawTextW(
                mem_dc,
                &mut app_w,
                &mut app_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );

            SelectObject(mem_dc, sub_font);
            SetTextColor(mem_dc, COLORREF(sub_fg));
            let mut sub_rc = RECT {
                left: pad_x,
                top: sub_top,
                right: w - pad_x,
                bottom: sub_top + scale_px(18, st.dpi),
            };
            let sub_text = format_freeze_subtitle(
                st.lang,
                &alert.exe_name,
                alert.frozen_secs,
                alert.countdown_remaining,
            );
            let mut sub_w: Vec<u16> = sub_text.encode_utf16().collect();
            DrawTextW(
                mem_dc,
                &mut sub_w,
                &mut sub_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(mem_dc, old_f);
        }
    }

    // Action buttons
    let radius = scale_px(6, st.dpi);
    let end_bg = if st.hovered == Some(FreezeCardAction::EndTask) {
        red_hover
    } else {
        red_bg
    };
    draw_pill_button(
        mem_dc,
        layout.end_task,
        PillStyle {
            bg: end_bg,
            border: end_bg,
            fg: white,
            radius,
        },
        strings.end_now,
        btn_font,
    );

    let sec_label = if has_countdown {
        strings.cancel
    } else {
        strings.wait
    };
    draw_pill_button(
        mem_dc,
        layout.wait_or_cancel,
        PillStyle {
            bg: if st.hovered == Some(FreezeCardAction::WaitOrCancel) {
                sec_hover
            } else {
                sec_bg
            },
            border: sec_border,
            fg: sec_fg,
            radius,
        },
        sec_label,
        btn_font,
    );

    if let Some(ignore_rect) = layout.ignore {
        draw_pill_button(
            mem_dc,
            ignore_rect,
            PillStyle {
                bg: if st.hovered == Some(FreezeCardAction::Ignore) {
                    sec_hover
                } else {
                    sec_bg
                },
                border: sec_border,
                fg: sec_fg,
                radius,
            },
            strings.ignore,
            btn_font,
        );
    }

    // Countdown bar along the bottom edge in AutoKill mode
    if let Some(alert) = &st.alert {
        if let (Some(rem), Some(total)) = (alert.countdown_remaining, alert.countdown_total) {
            if total > 0 {
                let bar_h = scale_px(3, st.dpi).max(2);
                let fill_w = (((w as f32) * (rem as f32 / total as f32)).round() as i32).clamp(0, w);
                let bar_rc = RECT {
                    left: 0,
                    top: h - bar_h,
                    right: fill_w,
                    bottom: h,
                };
                unsafe {
                    let bar_brush = CreateSolidBrush(COLORREF(red_accent));
                    FillRect(mem_dc, &bar_rc, bar_brush);
                    let _ = DeleteObject(bar_brush);
                }
            }
        }
    }

    unsafe {
        let _ = DeleteObject(header_font);
        let _ = DeleteObject(app_font);
        let _ = DeleteObject(sub_font);
        let _ = DeleteObject(btn_font);

        let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(mem_bmp);
        let _ = DeleteDC(mem_dc);
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn freeze_card_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FreezeCardInner;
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
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let has_cd = st
                    .alert
                    .as_ref()
                    .is_some_and(|a| a.countdown_remaining.is_some());
                let layout = compute_button_layout(w, h, st.dpi, has_cd);
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                let next_hover = hit_test_layout(&layout, x, y);
                if next_hover != st.hovered {
                    st.hovered = next_hover;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if !ptr.is_null() {
                let st = &mut *ptr;
                st.tracking_leave = false;
                if st.hovered.take().is_some() {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONUP => LRESULT(0),
        WM_LBUTTONUP => {
            if !ptr.is_null() {
                let st = &*ptr;
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let has_cd = st
                    .alert
                    .as_ref()
                    .is_some_and(|a| a.countdown_remaining.is_some());
                let layout = compute_button_layout(w, h, st.dpi, has_cd);
                let x = (lparam.0 & 0xffff) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                if let Some(action) = hit_test_layout(&layout, x, y) {
                    let pid = st.alert.as_ref().map(|a| a.pid).unwrap_or(0);
                    let _ = PostMessageW(
                        st.host_hwnd,
                        st.action_msg,
                        WPARAM(action as usize),
                        LPARAM(pid as isize),
                    );
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if !ptr.is_null() {
                paint_freeze_card(hwnd, &*ptr);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_layout_produces_distinct_non_overlapping_hit_targets() {
        let prompt = compute_button_layout(368, 132, 96, false);
        let ignore = prompt.ignore.expect("prompt mode shows ignore button");
        assert!(prompt.end_task.right < prompt.wait_or_cancel.left);
        assert!(prompt.wait_or_cancel.right < ignore.left);
        assert!(ignore.right <= 368);
        assert_eq!(
            hit_test_layout(
                &prompt,
                (prompt.end_task.left + prompt.end_task.right) / 2,
                (prompt.end_task.top + prompt.end_task.bottom) / 2
            ),
            Some(FreezeCardAction::EndTask)
        );
        assert_eq!(
            hit_test_layout(
                &prompt,
                (prompt.wait_or_cancel.left + prompt.wait_or_cancel.right) / 2,
                (prompt.wait_or_cancel.top + prompt.wait_or_cancel.bottom) / 2
            ),
            Some(FreezeCardAction::WaitOrCancel)
        );
        assert_eq!(
            hit_test_layout(
                &prompt,
                (ignore.left + ignore.right) / 2,
                (ignore.top + ignore.bottom) / 2
            ),
            Some(FreezeCardAction::Ignore)
        );
        assert_eq!(
            hit_test_layout(
                &prompt,
                (prompt.close.left + prompt.close.right) / 2,
                (prompt.close.top + prompt.close.bottom) / 2
            ),
            Some(FreezeCardAction::Close)
        );

        let autokill = compute_button_layout(552, 198, 144, true);
        assert!(autokill.ignore.is_none());
        assert!(autokill.end_task.right < autokill.wait_or_cancel.left);
        assert_eq!(
            hit_test_layout(
                &autokill,
                (autokill.wait_or_cancel.left + autokill.wait_or_cancel.right) / 2,
                (autokill.wait_or_cancel.top + autokill.wait_or_cancel.bottom) / 2
            ),
            Some(FreezeCardAction::WaitOrCancel)
        );
    }
}
