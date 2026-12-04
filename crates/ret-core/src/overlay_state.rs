use serde::Serialize;

use crate::matcher::KillTarget;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TaskbarEdge {
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayState {
    Hidden,
    Resolving {
        req_id: u64,
        click_x: i32,
        click_y: i32,
    },
    Visible {
        req_id: u64,
        target: KillTarget,
        overlay_rect: Rect,
        jump_list_hwnd: Option<isize>,
        hovered: bool,
    },
}

impl OverlayState {
    pub fn on_right_click(&mut self, next_req_id: u64, click_x: i32, click_y: i32) {
        *self = Self::Resolving {
            req_id: next_req_id,
            click_x,
            click_y,
        };
    }

    pub fn on_resolved(
        &mut self,
        req_id: u64,
        resolved: Option<(KillTarget, Rect, Option<isize>)>,
    ) -> bool {
        let current_id = match self {
            Self::Resolving { req_id: id, .. } => *id,
            _ => return false,
        };
        if current_id != req_id {
            return false;
        }
        match resolved {
            Some((target, overlay_rect, jump_list_hwnd)) => {
                *self = Self::Visible {
                    req_id,
                    target,
                    overlay_rect,
                    jump_list_hwnd,
                    hovered: false,
                };
                true
            }
            None => {
                *self = Self::Hidden;
                false
            }
        }
    }

    pub fn on_hover(&mut self, hovered: bool) -> bool {
        if let Self::Visible {
            hovered: ref mut cur,
            ..
        } = self
        {
            if *cur != hovered {
                *cur = hovered;
                return true;
            }
        }
        false
    }

    pub fn on_dismiss(&mut self) {
        *self = Self::Hidden;
    }

    pub fn is_visible(&self) -> bool {
        matches!(self, Self::Visible { .. })
    }
}

pub fn scale_px(px: i32, dpi: u32) -> i32 {
    let eff_dpi = dpi.max(96) as i64;
    ((px as i64 * eff_dpi + 48) / 96) as i32
}

pub fn detect_taskbar_edge(taskbar_rect: Rect, monitor_rect: Rect) -> TaskbarEdge {
    if taskbar_rect.width() >= taskbar_rect.height() {
        let dist_top = (taskbar_rect.top - monitor_rect.top).abs();
        let dist_bottom = (monitor_rect.bottom - taskbar_rect.bottom).abs();
        if dist_top < dist_bottom {
            TaskbarEdge::Top
        } else {
            TaskbarEdge::Bottom
        }
    } else {
        let dist_left = (taskbar_rect.left - monitor_rect.left).abs();
        let dist_right = (monitor_rect.right - taskbar_rect.right).abs();
        if dist_left < dist_right {
            TaskbarEdge::Left
        } else {
            TaskbarEdge::Right
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_docked_rect(
    click_x: i32,
    click_y: i32,
    jump_list_rect: Option<Rect>,
    taskbar_rect: Rect,
    monitor_rect: Rect,
    _work_area: Rect,
    dpi: u32,
    label_width_px: i32,
) -> Rect {
    let edge = detect_taskbar_edge(taskbar_rect, monitor_rect);
    let height = scale_px(40, dpi);
    let gap = scale_px(6, dpi);
    let min_width = label_width_px.max(scale_px(196, dpi));
    let mon_w = monitor_rect.width().max(min_width);

    if let Some(jr) = jump_list_rect {
        let width = jr.width().max(min_width).min(mon_w);
        let left = jr
            .left
            .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
        let above = jr.top - gap - height;
        let below = jr.bottom + gap;
        let top = match edge {
            TaskbarEdge::Top => {
                if below + height <= monitor_rect.bottom {
                    below
                } else {
                    above
                }
            }
            TaskbarEdge::Bottom | TaskbarEdge::Left | TaskbarEdge::Right => {
                if above >= monitor_rect.top {
                    above
                } else {
                    below
                }
            }
        }
        .clamp(monitor_rect.top, (monitor_rect.bottom - height).max(monitor_rect.top));

        return Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
    }

    let width = min_width.min(mon_w);
    let (raw_left, raw_top) = match edge {
        TaskbarEdge::Bottom => (click_x - width / 2, taskbar_rect.top - gap - height),
        TaskbarEdge::Top => (click_x - width / 2, taskbar_rect.bottom + gap),
        TaskbarEdge::Left => (taskbar_rect.right + gap, click_y - height / 2),
        TaskbarEdge::Right => (taskbar_rect.left - gap - width, click_y - height / 2),
    };

    let left = raw_left.clamp(
        monitor_rect.left,
        (monitor_rect.right - width).max(monitor_rect.left),
    );
    let top = raw_top.clamp(
        monitor_rect.top,
        (monitor_rect.bottom - height).max(monitor_rect.top),
    );

    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub fn compute_close_button_rect(
    visible_frame: Rect,
    caption_button_bounds: Option<Rect>,
    dpi: u32,
    is_rtl: bool,
) -> Rect {
    let default_w = scale_px(46, dpi);
    let default_h = scale_px(38, dpi);

    let (raw_w, raw_h) = match caption_button_bounds {
        Some(cb) if cb.width() >= scale_px(24, dpi) && cb.height() >= scale_px(16, dpi) => (
            default_w.min(cb.width()),
            default_h.max(cb.height()).min(scale_px(48, dpi)),
        ),
        _ => (default_w, default_h),
    };

    let width = raw_w.min(visible_frame.width()).max(1);
    let height = raw_h.min(visible_frame.height()).max(1);
    let top = visible_frame.top;
    let bottom = top + height;

    if is_rtl {
        Rect {
            left: visible_frame.left,
            top,
            right: visible_frame.left + width,
            bottom,
        }
    } else {
        Rect {
            left: visible_frame.right - width,
            top,
            right: visible_frame.right,
            bottom,
        }
    }
}

pub fn compute_close_button_docked_rect(
    close_rect: Rect,
    menu_rect: Option<Rect>,
    monitor_rect: Rect,
    dpi: u32,
    label_width_px: i32,
) -> Rect {
    let height = scale_px(40, dpi);
    let gap = scale_px(6, dpi);
    let min_width = label_width_px.max(scale_px(196, dpi));
    let mon_w = monitor_rect.width().max(min_width);

    if let Some(mr) = menu_rect {
        let above = mr.top - gap - height;
        if above >= monitor_rect.top {
            let width = mr.width().max(min_width).min(mon_w);
            let left = mr
                .left
                .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
            let top = above.clamp(
                monitor_rect.top,
                (monitor_rect.bottom - height).max(monitor_rect.top),
            );
            return Rect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            };
        }

        let side_w = min_width.min(mon_w);
        let beside_left = mr.left - gap - side_w;
        if beside_left >= monitor_rect.left {
            let top = mr.top.clamp(
                monitor_rect.top,
                (monitor_rect.bottom - height).max(monitor_rect.top),
            );
            return Rect {
                left: beside_left,
                top,
                right: beside_left + side_w,
                bottom: top + height,
            };
        }

        let width = mr.width().max(min_width).min(mon_w);
        let left = mr
            .left
            .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
        let top = (mr.bottom + gap).clamp(
            monitor_rect.top,
            (monitor_rect.bottom - height).max(monitor_rect.top),
        );
        return Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
    }

    let width = min_width.min(mon_w);
    let left = (close_rect.right - width)
        .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
    let below = close_rect.bottom + gap;
    let above = close_rect.top - gap - height;
    let top = if below + height <= monitor_rect.bottom {
        below
    } else {
        above
    }
    .clamp(
        monitor_rect.top,
        (monitor_rect.bottom - height).max(monitor_rect.top),
    );

    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub fn compute_tray_docked_rect(
    click_x: i32,
    popup_rect: Option<Rect>,
    overflow_rect: Rect,
    monitor_rect: Rect,
    dpi: u32,
    label_width_px: i32,
) -> Rect {
    let height = scale_px(40, dpi);
    let gap = scale_px(6, dpi);
    let min_width = label_width_px.max(scale_px(196, dpi));
    let mon_w = monitor_rect.width().max(min_width);

    if let Some(pr) = popup_rect {
        let width = pr.width().max(min_width).min(mon_w);
        let left = pr
            .left
            .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
        let above = pr.top - gap - height;
        let below = pr.bottom + gap;
        let top = if above >= monitor_rect.top {
            above
        } else {
            below
        }
        .clamp(monitor_rect.top, (monitor_rect.bottom - height).max(monitor_rect.top));

        return Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
    }

    let width = overflow_rect.width().max(min_width).min(mon_w);
    let left = (click_x - width / 2)
        .clamp(monitor_rect.left, (monitor_rect.right - width).max(monitor_rect.left));
    let above = overflow_rect.top - gap - height;
    let below = overflow_rect.bottom + gap;
    let top = if above >= monitor_rect.top {
        above
    } else {
        below
    }
    .clamp(monitor_rect.top, (monitor_rect.bottom - height).max(monitor_rect.top));

    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

pub fn compute_freeze_card_rect(work_area: Rect, dpi: u32) -> Rect {
    let width = scale_px(368, dpi).min(work_area.width().max(1));
    let height = scale_px(132, dpi).min(work_area.height().max(1));
    let margin = scale_px(16, dpi);
    let left = (work_area.right - margin - width).clamp(
        work_area.left,
        (work_area.right - width).max(work_area.left),
    );
    let top = (work_area.bottom - margin - height).clamp(
        work_area.top,
        (work_area.bottom - height).max(work_area.top),
    );
    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::MatchTier;

    #[test]
    fn overlay_fsm_drops_stale_request_ids() {
        let mut state = OverlayState::Hidden;
        state.on_right_click(1, 500, 1410);
        state.on_right_click(2, 600, 1410);
        let target = KillTarget {
            display_name: "Notepad".into(),
            root_pids: vec![123],
            window_count: 1,
            match_tier: MatchTier::ExactExePath,
        };
        let r = Rect {
            left: 500,
            top: 900,
            right: 720,
            bottom: 940,
        };
        assert!(!state.on_resolved(1, Some((target.clone(), r, None))));
        assert!(matches!(state, OverlayState::Resolving { req_id: 2, .. }));
        assert!(state.on_resolved(2, Some((target, r, Some(42)))));
        assert!(state.is_visible());
        assert!(state.on_hover(true));
        assert!(!state.on_hover(true));
        state.on_dismiss();
        assert!(!state.is_visible());
    }

    #[test]
    fn docks_above_jump_list_and_clamps_on_negative_multi_monitor() {
        let mon = Rect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let tb = Rect {
            left: -1920,
            top: 1032,
            right: 0,
            bottom: 1080,
        };
        let jl = Rect {
            left: -1800,
            top: 620,
            right: -1560,
            bottom: 1020,
        };
        let docked = compute_docked_rect(-1700, 1055, Some(jl), tb, mon, mon, 96, 180);
        assert_eq!(docked.left, -1800);
        assert_eq!(docked.width(), 240);
        assert_eq!(docked.height(), 40);
        assert_eq!(docked.bottom, 620 - 6);
    }

    #[test]
    fn docks_below_when_taskbar_on_top_and_handles_missing_jump_list() {
        let mon = Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let top_tb = Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 48,
        };
        let jl = Rect {
            left: 100,
            top: 52,
            right: 340,
            bottom: 420,
        };
        let docked_jl = compute_docked_rect(180, 24, Some(jl), top_tb, mon, mon, 144, 200);
        assert_eq!(docked_jl.top, 420 + scale_px(6, 144));
        assert_eq!(docked_jl.height(), scale_px(40, 144));

        let right_tb = Rect {
            left: 2500,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let docked_fallback = compute_docked_rect(2530, 700, None, right_tb, mon, mon, 96, 180);
        assert!(docked_fallback.right <= right_tb.left);
        assert!(mon.contains(docked_fallback.left, docked_fallback.top));
    }

    #[test]
    fn docks_above_and_below_tray_popup_and_overflow_fallback() {
        let mon = Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let overflow = Rect {
            left: 2155,
            top: 1038,
            right: 2389,
            bottom: 1392,
        };
        let native_popup = Rect {
            left: 2041,
            top: 1075,
            right: 2192,
            bottom: 1103,
        };
        let docked_popup = compute_tray_docked_rect(2192, Some(native_popup), overflow, mon, 96, 170);
        assert_eq!(docked_popup.left, 2041);
        assert_eq!(docked_popup.bottom, 1075 - 6);
        assert_eq!(docked_popup.height(), 40);
        assert_eq!(docked_popup.width(), 196);

        let fallback = compute_tray_docked_rect(2250, None, overflow, mon, 96, 170);
        assert_eq!(fallback.bottom, 1038 - 6);
        assert_eq!(fallback.width(), overflow.width());

        let high_popup = Rect {
            left: 2000,
            top: 20,
            right: 2220,
            bottom: 140,
        };
        let flipped = compute_tray_docked_rect(2100, Some(high_popup), overflow, mon, 96, 170);
        assert_eq!(flipped.top, 140 + 6);
    }

    #[test]
    fn computes_close_button_rects_and_docks_around_close_or_menu() {
        let mon = Rect {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1552,
        };
        // Maximized Chrome extended frame + caption button group (2421,0,2567,30)
        let chrome_frame = Rect {
            left: 2560,
            top: 0,
            right: 5120,
            bottom: 1552,
        };
        let chrome_caption = Rect {
            left: 2421,
            top: 0,
            right: 2567,
            bottom: 30,
        };
        let chrome_close =
            compute_close_button_rect(chrome_frame, Some(chrome_caption), 96, false);
        assert_eq!(
            chrome_close,
            Rect {
                left: 5074,
                top: 0,
                right: 5120,
                bottom: 38,
            }
        );
        assert!(chrome_close.contains(5100, 16));

        // Windowed WinForms extended frame + caption group
        let wf_frame = Rect {
            left: 87,
            top: 80,
            right: 373,
            bottom: 373,
        };
        let wf_caption = Rect {
            left: 147,
            top: 0,
            right: 293,
            bottom: 30,
        };
        let wf_close = compute_close_button_rect(wf_frame, Some(wf_caption), 96, false);
        assert_eq!(
            wf_close,
            Rect {
                left: 327,
                top: 80,
                right: 373,
                bottom: 118,
            }
        );
        assert!(wf_close.contains(353, 96));
        assert!(!wf_close.contains(373 - 66, 96));

        // RTL window places Close on top-left edge
        let rtl_close = compute_close_button_rect(wf_frame, Some(wf_caption), 96, true);
        assert_eq!(rtl_close.left, 87);
        assert_eq!(rtl_close.right, 87 + 46);

        // No system menu -> docks directly below close button, right-aligned
        let docked_below = compute_close_button_docked_rect(chrome_close, None, mon, 96, 170);
        assert_eq!(docked_below.right, 5120);
        assert_eq!(docked_below.top, 38 + 6);
        assert_eq!(docked_below.height(), 40);

        // System menu near top edge with insufficient space above -> docks to the left of menu
        let top_menu = Rect {
            left: 4900,
            top: 20,
            right: 5100,
            bottom: 220,
        };
        let docked_left =
            compute_close_button_docked_rect(chrome_close, Some(top_menu), mon, 96, 170);
        assert_eq!(docked_left.right, 4900 - 6);
        assert_eq!(docked_left.top, 20);

        // System menu lower on monitor -> docks cleanly above menu
        let low_menu = Rect {
            left: 4900,
            top: 200,
            right: 5100,
            bottom: 400,
        };
        let docked_above =
            compute_close_button_docked_rect(chrome_close, Some(low_menu), mon, 96, 170);
        assert_eq!(docked_above.left, 4900);
        assert_eq!(docked_above.bottom, 200 - 6);

        // Close button near monitor bottom without menu -> flips above close rect
        let bottom_close = Rect {
            left: 5074,
            top: 1500,
            right: 5120,
            bottom: 1538,
        };
        let flipped = compute_close_button_docked_rect(bottom_close, None, mon, 96, 170);
        assert_eq!(flipped.bottom, 1500 - 6);
    }

    #[test]
    fn computes_freeze_card_rect_across_dpi_and_negative_monitors() {
        let primary = Rect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1392,
        };
        let card_96 = compute_freeze_card_rect(primary, 96);
        assert_eq!(card_96.width(), 368);
        assert_eq!(card_96.height(), 132);
        assert_eq!(card_96.right, 2560 - 16);
        assert_eq!(card_96.bottom, 1392 - 16);

        let card_144 = compute_freeze_card_rect(primary, 144);
        assert_eq!(card_144.width(), 552);
        assert_eq!(card_144.height(), 198);
        assert_eq!(card_144.right, 2560 - 24);
        assert_eq!(card_144.bottom, 1392 - 24);

        let neg = Rect {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1392,
        };
        let card_neg = compute_freeze_card_rect(neg, 96);
        assert_eq!(card_neg.right, -16);
        assert_eq!(card_neg.left, -16 - 368);
    }
}
