//! Pure Lobby geometry and lifecycle rules. No Tauri types (ADR-0001).

pub mod tier;

pub use tier::{Roster, Tier, Transition};

/// Fixed sidebar width, logical px (DESIGN.md v7.0.1).
pub const SIDEBAR_W: f64 = 272.0;
/// Permanent info-bar reserve strip height, logical px.
pub const INFOBAR_H: f64 = 32.0;
/// Moat width around Paper B, logical px.
pub const MOAT_W: f64 = 5.0;
/// Square HWND inset inside the Paper B frame, logical px.
/// Never rounded-clipped (no SetWindowRgn).
pub const HWND_FRAME_INSET: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Airspace rect for the account child webview inside the Paper B frame.
/// `paper_b` is the frame rect in logical px relative to the window.
/// The HWND stays square, inset by HWND_FRAME_INSET on every side,
/// below the permanent info-bar reserve strip.
pub fn airspace_rect(paper_b: Rect) -> Rect {
    let inset = HWND_FRAME_INSET;
    Rect {
        x: paper_b.x + inset,
        y: paper_b.y + INFOBAR_H + inset,
        width: (paper_b.width - inset * 2.0).max(0.0),
        height: (paper_b.height - INFOBAR_H - inset * 2.0).max(0.0),
    }
}

/// Clamp a window rect (logical px) into the monitor work area
/// (logical px). Size shrinks first, then position, so the whole
/// window stays inside the work area. Applied on move, resize and
/// scaling change (150% finding: window must never overflow the
/// logical work area after a DPI change).
pub fn clamp_to_work_area(window: Rect, work: Rect) -> Rect {
    let width = window.width.min(work.width).max(0.0);
    let height = window.height.min(work.height).max(0.0);
    let x = window
        .x
        .clamp(work.x, (work.x + work.width - width).max(work.x));
    let y = window
        .y
        .clamp(work.y, (work.y + work.height - height).max(work.y));
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Edge-snap a logical coordinate to the physical pixel grid at the
/// given scale factor; QA tolerance is +-1 physical px at 125%.
pub fn snap_logical(value: f64, scale: f64) -> f64 {
    if scale <= 0.0 {
        return value;
    }
    (value * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airspace_inset_below_infobar() {
        let r = airspace_rect(Rect {
            x: 272.0,
            y: 0.0,
            width: 1008.0,
            height: 800.0,
        });
        assert_eq!(r.x, 277.0);
        assert_eq!(r.y, 37.0);
        assert_eq!(r.width, 998.0);
        assert_eq!(r.height, 758.0);
    }

    #[test]
    fn clamp_shrinks_and_repositions() {
        let work = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        };
        let r = clamp_to_work_area(
            Rect {
                x: 900.0,
                y: 500.0,
                width: 1280.0,
                height: 800.0,
            },
            work,
        );
        assert_eq!(
            r,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0
            }
        );
        let r = clamp_to_work_area(
            Rect {
                x: -50.0,
                y: 700.0,
                width: 800.0,
                height: 600.0,
            },
            work,
        );
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 120.0);
    }

    #[test]
    fn snap_at_125_percent() {
        // 277 logical at 1.25 = 346.25 physical, snaps to 346/1.25.
        assert!((snap_logical(277.0, 1.25) - 276.8).abs() < 1e-9);
        assert_eq!(snap_logical(272.0, 1.0), 272.0);
    }
}
