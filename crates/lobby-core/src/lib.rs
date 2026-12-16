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

/// One clamp correction, in logical px. `inner_size` is what the
/// host must pass to Tauri `set_size` (which sets the inner/client
/// size); `position` is the outer top-left for `set_position`.
/// Either field is `None` when it does not change beyond tolerance,
/// so the host only touches what actually changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClampPlan {
    pub inner_size: Option<(f64, f64)>,
    pub position: Option<(f64, f64)>,
}

/// Plan a work-area clamp correction, or `None` when the outer
/// window already fits within one physical pixel.
///
/// The comparison is on the OUTER rect (caption and borders
/// included), but Tauri `set_size` sets the INNER size. Feeding the
/// clamped outer size to `set_size` can never converge when the
/// outer window is taller than the work area (125% scaling: inner
/// 800 + frame exceeds the ~826 logical work height): every
/// correction re-triggers Resized/Moved and the clamp loops
/// forever, saturating the UI thread (Not Responding ghost window,
/// observed on the LTSC laptop 2026-12-16). The inner target is
/// therefore the clamped outer size minus the measured frame
/// delta (outer - inner), and fields within one physical pixel
/// (`1.0 / scale` logical) are left alone so 125% rounding cannot
/// retrigger the clamp.
pub fn clamp_plan(
    current_outer: Rect,
    inner_width: f64,
    inner_height: f64,
    work: Rect,
    scale: f64,
) -> Option<ClampPlan> {
    let clamped = clamp_to_work_area(current_outer, work);
    let tol = if scale > 0.0 { 1.0 / scale } else { 1.0 };
    let size_changed = (clamped.width - current_outer.width).abs() > tol
        || (clamped.height - current_outer.height).abs() > tol;
    let pos_changed =
        (clamped.x - current_outer.x).abs() > tol || (clamped.y - current_outer.y).abs() > tol;
    if !size_changed && !pos_changed {
        return None;
    }
    let frame_w = (current_outer.width - inner_width).max(0.0);
    let frame_h = (current_outer.height - inner_height).max(0.0);
    Some(ClampPlan {
        inner_size: size_changed.then(|| {
            (
                (clamped.width - frame_w).max(0.0),
                (clamped.height - frame_h).max(0.0),
            )
        }),
        position: pos_changed.then_some((clamped.x, clamped.y)),
    })
}

/// Circuit breaker for clamp corrections. A correct clamp
/// converges in one correction; if corrections keep coming, the
/// geometry math is wrong somewhere and looping would freeze the
/// whole desktop. After `MAX_CORRECTIONS` consecutive corrections
/// the breaker trips and clamping stops for the rest of the
/// session (re-armed only on a real scale-factor change). The
/// window may sit slightly outside the work area, but the UI
/// thread stays free and Lobby can be closed normally. Degraded
/// geometry beats a frozen PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClampBreaker {
    corrections: u32,
    tripped: bool,
}

impl ClampBreaker {
    pub const MAX_CORRECTIONS: u32 = 3;

    pub const fn new() -> Self {
        Self {
            corrections: 0,
            tripped: false,
        }
    }

    /// Ask permission for one correction. Returns false once the
    /// breaker has tripped; the host must then do nothing.
    pub fn allow_correction(&mut self) -> bool {
        if self.tripped {
            return false;
        }
        self.corrections += 1;
        if self.corrections > Self::MAX_CORRECTIONS {
            self.tripped = true;
            return false;
        }
        true
    }

    /// A clamp pass that needed no correction proves convergence;
    /// reset the consecutive counter (a tripped breaker stays
    /// tripped until re-armed by a scale-factor change).
    pub fn note_converged(&mut self) {
        if !self.tripped {
            self.corrections = 0;
        }
    }

    /// Re-arm after a real scale-factor change.
    pub fn rearm(&mut self) {
        self.corrections = 0;
        self.tripped = false;
    }

    pub fn is_tripped(&self) -> bool {
        self.tripped
    }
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
    #[test]
    fn clamp_plan_125_percent_converges_in_one_pass() {
        // Feunix laptop shape: 1920x1080 at 125%, logical work
        // area 1536 x ~825.6. Inner 1264x800, frame delta 16x39,
        // so outer 1280x839 overflows the work height.
        let work = Rect {
            x: 0.0,
            y: 0.0,
            width: 1536.0,
            height: 825.6,
        };
        let outer = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 839.0,
        };
        let plan = clamp_plan(outer, 1264.0, 800.0, work, 1.25)
            .expect("overflowing outer window needs one correction");
        // Inner target is clamped outer minus frame, never the
        // outer size itself (the old looping bug).
        assert_eq!(plan.inner_size, Some((1264.0, 786.6)));
        assert_eq!(plan.position, None);
        // After applying it, outer height is 786.6 + 39 = 825.6:
        // the second pass is a no-op, so no Resized loop.
        let fixed = Rect {
            height: 825.6,
            ..outer
        };
        assert_eq!(clamp_plan(fixed, 1264.0, 786.6, work, 1.25), None);
    }

    #[test]
    fn clamp_plan_tolerates_one_physical_pixel() {
        // Half a logical px over at 125% is inside the 0.8 logical
        // (1 physical px) tolerance: no correction, no retrigger.
        let work = Rect {
            x: 0.0,
            y: 0.0,
            width: 1536.0,
            height: 825.6,
        };
        let outer = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 826.1,
        };
        assert_eq!(clamp_plan(outer, 1264.0, 787.1, work, 1.25), None);
    }

    #[test]
    fn clamp_breaker_stops_non_converging_corrections() {
        // Deliberately non-converging input (the old inner/outer
        // mismatch numbers): corrections stop at the cap and
        // further events are no-ops, so the freeze class is
        // bounded even if the geometry math regresses.
        let mut breaker = ClampBreaker::default();
        let mut allowed = 0;
        for _ in 0..100 {
            if breaker.allow_correction() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, ClampBreaker::MAX_CORRECTIONS);
        assert!(breaker.is_tripped());
        // Converged passes do not resurrect a tripped breaker;
        // only a scale-factor change re-arms it.
        breaker.note_converged();
        assert!(!breaker.allow_correction());
        breaker.rearm();
        assert!(breaker.allow_correction());
        // A converged pass resets the consecutive counter.
        breaker.note_converged();
        for _ in 0..ClampBreaker::MAX_CORRECTIONS {
            assert!(breaker.allow_correction());
        }
    }
}
