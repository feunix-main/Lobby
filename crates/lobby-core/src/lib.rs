//! Pure Lobby geometry and lifecycle rules. No Tauri types (ADR-0001).

pub mod conf;
pub mod tier;

pub use tier::{Roster, Tier, Transition};

/// Fixed sidebar width, logical px (DESIGN.md v7.0.1).
pub const SIDEBAR_W: f64 = 272.0;
/// Page B top/bottom cut, logical px. The former 32px info-bar
/// reserve strip inside Page B is split equally: Page B is cut
/// 16px at the top and 16px at the bottom, so the account web
/// keeps its exact size and sits flush inside Page B while the
/// celah to Page A widens equally above and below (Feunix
/// design, 2026-12-16).
pub const PAGE_B_CUT_H: f64 = 16.0;
/// Page A band height above and below Page B, logical px: the
/// former 10px outer breathing plus the 16px Page B cut. The
/// top band holds notifications/warnings, the bottom band calm
/// permanent status; neither ever moves the web.
pub const PAGE_A_BAND_H: f64 = 26.0;
/// Outer breathing on the right of Page B, logical px.
pub const OUTER_BREATHING_W: f64 = 10.0;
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

/// Page B frame rect inside the main area (the window area right
/// of the sidebar), logical px. The celah to Page A is MOAT_W on
/// the left, MOAT_W plus outer breathing on the right, and the
/// Page A band plus MOAT_W at the top and bottom, equal on both.
pub fn page_b_rect(main: Rect) -> Rect {
    Rect {
        x: main.x + MOAT_W,
        y: main.y + PAGE_A_BAND_H + MOAT_W,
        width: (main.width - MOAT_W * 2.0 - OUTER_BREATHING_W).max(0.0),
        height: (main.height - (PAGE_A_BAND_H + MOAT_W) * 2.0).max(0.0),
    }
}

/// Airspace rect for the account child webview inside Page B.
/// `paper_b` is the frame rect in logical px relative to the
/// window. The HWND stays square, inset by HWND_FRAME_INSET on
/// every side, flush with Page B: no reserve strip remains
/// inside Page B, so for the same window the web height equals
/// the pre-cut height and only its center moves.
pub fn airspace_rect(paper_b: Rect) -> Rect {
    let inset = HWND_FRAME_INSET;
    Rect {
        x: paper_b.x + inset,
        y: paper_b.y + inset,
        width: (paper_b.width - inset * 2.0).max(0.0),
        height: (paper_b.height - inset * 2.0).max(0.0),
    }
}

/// Clamp a window rect (logical px) into the monitor work area
/// (logical px). Size shrinks first, then position, so the whole
/// window stays inside the work area. Applied on move, resize and
/// scaling change (150% finding: window must never overflow the
/// logical work area after a DPI change). Host policy (Agy
/// review 2026-12-16): clamp runs only at startup and on a real
/// scale-factor change, never from move/resize events, so the
/// clamp can never fight the user or Windows itself.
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
/// session (re-armed only when the scale factor actually
/// changes, see `observe_scale`). The window may sit slightly
/// outside the work area, but the UI thread stays free and Lobby
/// can be closed normally. Degraded geometry beats a frozen PC.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClampBreaker {
    corrections: u32,
    tripped: bool,
    last_scale: Option<f64>,
}

impl ClampBreaker {
    pub const MAX_CORRECTIONS: u32 = 3;

    pub const fn new() -> Self {
        Self {
            corrections: 0,
            tripped: false,
            last_scale: None,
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
    /// tripped until the scale factor actually changes).
    pub fn note_converged(&mut self) {
        if !self.tripped {
            self.corrections = 0;
        }
    }

    /// Observe the window's current scale factor on every clamp
    /// pass; returns true when this re-armed the breaker. Only a
    /// genuine change from the last observed scale re-arms: a
    /// correction can itself raise ScaleFactorChanged at the
    /// same scale (the 125% freeze class), and re-arming on every
    /// such event reset the counter before it could ever trip,
    /// leaving the loop unbounded. The first observation only
    /// seeds the scale, so a same-scale event storm right after
    /// startup cannot re-arm either.
    pub fn observe_scale(&mut self, scale: f64) -> bool {
        let changed = self
            .last_scale
            .is_some_and(|last| (last - scale).abs() > f64::EPSILON);
        self.last_scale = Some(scale);
        if changed {
            self.corrections = 0;
            self.tripped = false;
        }
        changed
    }

    pub fn is_tripped(&self) -> bool {
        self.tripped
    }
}

/// Why the host is considering a clamp. Move/resize are
/// deliberately absent: clamping from inside a move/resize event
/// is the pattern that froze the LTSC laptop, and Windows already
/// owns interactive geometry (including maximize/snap, whose
/// outer rect legitimately extends past the work area by the
/// invisible resize border).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClampTrigger {
    Startup,
    ScaleChanged,
}

/// Host gate: clamp only for startup/scale triggers and never
/// while maximized or minimized (Windows reports a negative
/// outer position for maximized windows; "correcting" it fights
/// the shell).
pub fn should_clamp(trigger: ClampTrigger, maximized: bool, minimized: bool) -> bool {
    matches!(trigger, ClampTrigger::Startup | ClampTrigger::ScaleChanged)
        && !maximized
        && !minimized
}

/// Coalescing gate for WebView2 bounds commands. Rapid window
/// resizes must not flood the WebView2 controller/GPU with a
/// bounds command per event (Agy review: unthrottled bounds on
/// every resize step likely contributed to the black screen on
/// the Intel N100). Identical rects are dropped outright;
/// changes inside `min_interval_ms` of the last applied command
/// are deferred, only the latest deferred rect applies when due,
/// and at most one trailing-edge timer exists per gate (Gate B
/// item 5: the host must never spawn a thread per resize event).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundsGate {
    last_applied: Option<Rect>,
    last_applied_ms: u64,
    pending: Option<Rect>,
    timer_armed: bool,
}

/// What the host must do after offering a rect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BoundsOffer {
    /// Apply this rect now.
    Apply(Rect),
    /// Rect deferred to the trailing edge. `spawn_timer` is true
    /// only for the first deferral of a burst: exactly one timer
    /// thread per gate, however many events arrive.
    Deferred { spawn_timer: bool },
    /// Identical to the last applied rect: do nothing, and in
    /// particular spawn no timer.
    Dropped,
}

impl BoundsGate {
    pub const MIN_INTERVAL_MS: u64 = 16;

    pub const fn new() -> Self {
        Self {
            last_applied: None,
            last_applied_ms: 0,
            pending: None,
            timer_armed: false,
        }
    }

    /// Offer a rect at `now_ms`.
    pub fn offer(&mut self, rect: Rect, now_ms: u64) -> BoundsOffer {
        if self.last_applied == Some(rect) {
            self.pending = None;
            return BoundsOffer::Dropped;
        }
        if self.last_applied.is_none()
            || now_ms.saturating_sub(self.last_applied_ms) >= Self::MIN_INTERVAL_MS
        {
            self.last_applied = Some(rect);
            self.last_applied_ms = now_ms;
            self.pending = None;
            BoundsOffer::Apply(rect)
        } else {
            self.pending = Some(rect);
            let spawn_timer = !self.timer_armed;
            self.timer_armed = true;
            BoundsOffer::Deferred { spawn_timer }
        }
    }

    /// Trailing edge: after the interval, apply the latest
    /// deferred rect exactly once.
    pub fn poll(&mut self, now_ms: u64) -> Option<Rect> {
        let rect = self.pending?;
        if now_ms.saturating_sub(self.last_applied_ms) < Self::MIN_INTERVAL_MS {
            return None;
        }
        self.pending = None;
        if self.last_applied == Some(rect) {
            return None;
        }
        self.last_applied = Some(rect);
        self.last_applied_ms = now_ms;
        Some(rect)
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Timer thread bookkeeping, called under the same lock as
    /// `offer` after each wake: returns true while a deferred
    /// rect still needs the timer, otherwise disarms it so the
    /// next burst spawns exactly one new timer.
    pub fn timer_should_continue(&mut self) -> bool {
        if self.pending.is_some() {
            true
        } else {
            self.timer_armed = false;
            false
        }
    }
}

impl Default for BoundsGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn airspace_flush_inside_page_b() {
        let r = airspace_rect(Rect {
            x: 277.0,
            y: 31.0,
            width: 988.0,
            height: 738.0,
        });
        assert_eq!(r.x, 282.0);
        assert_eq!(r.y, 36.0);
        assert_eq!(r.width, 978.0);
        assert_eq!(r.height, 728.0);
    }

    #[test]
    fn page_b_cut_equal_top_bottom_web_size_unchanged() {
        // 1280x800 window, sidebar 272: main area 1008x800.
        // Before the cut Page B was y=15 h=770 and the web
        // y=52 h=728 (32px strip inside Page B). After cutting
        // 16px top and bottom the web keeps h=728, recenters
        // 16px up, and the celah above/below Page B is equal.
        let main = Rect {
            x: SIDEBAR_W,
            y: 0.0,
            width: 1008.0,
            height: 800.0,
        };
        let page_b = page_b_rect(main);
        assert_eq!(page_b.y, 31.0);
        assert_eq!(page_b.height, 738.0);
        assert_eq!(800.0 - (page_b.y + page_b.height), page_b.y);
        let web = airspace_rect(page_b);
        assert_eq!(web.height, 728.0);
        assert_eq!(web.y, 52.0 - PAGE_B_CUT_H);
        assert_eq!(web.width, 978.0);
        // Left/right celah unchanged by the cut.
        assert_eq!(page_b.x - SIDEBAR_W, MOAT_W);
        assert_eq!(
            1280.0 - (page_b.x + page_b.width),
            MOAT_W + OUTER_BREATHING_W
        );
    }

    #[test]
    fn page_b_geometry_snaps_at_125_percent() {
        // Feunix laptop scaling: every Page B edge must land
        // within one physical px after edge snapping at 125%.
        let main = Rect {
            x: SIDEBAR_W,
            y: 0.0,
            width: 1264.0,
            height: 825.6,
        };
        let page_b = page_b_rect(main);
        let web = airspace_rect(page_b);
        for v in [page_b.y, page_b.height, web.y, web.height] {
            let snapped = snap_logical(v, 1.25);
            assert!((snapped * 1.25 - v * 1.25).abs() <= 1.0, "{v} -> {snapped}");
        }
        assert_eq!(PAGE_A_BAND_H, 10.0 + PAGE_B_CUT_H);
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
        // only a genuine scale-factor change re-arms it.
        breaker.note_converged();
        assert!(!breaker.allow_correction());
        assert!(!breaker.observe_scale(1.25), "first sighting only seeds");
        assert!(!breaker.allow_correction());
        assert!(breaker.observe_scale(1.0), "real change re-arms");
        assert!(breaker.allow_correction());
        // A converged pass resets the consecutive counter.
        breaker.note_converged();
        for _ in 0..ClampBreaker::MAX_CORRECTIONS {
            assert!(breaker.allow_correction());
        }
    }

    #[test]
    fn clamp_breaker_same_scale_event_storm_never_rearms() {
        // The rearm bug: the host re-armed unconditionally on
        // every ScaleFactorChanged, so a correction that raised
        // another same-scale event reset the counter forever and
        // the breaker never tripped (125% freeze class). Simulate
        // that loop: observe + correct, 100 rounds at 1.25.
        let mut breaker = ClampBreaker::default();
        let mut allowed = 0;
        for _ in 0..100 {
            assert!(!breaker.observe_scale(1.25));
            if breaker.allow_correction() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, ClampBreaker::MAX_CORRECTIONS);
        assert!(breaker.is_tripped());
        // Moving to a genuinely different scale re-arms exactly
        // once; the storm at the new scale is bounded again.
        assert!(breaker.observe_scale(1.5));
        assert!(!breaker.is_tripped());
        let mut allowed = 0;
        for _ in 0..100 {
            assert!(!breaker.observe_scale(1.5));
            if breaker.allow_correction() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, ClampBreaker::MAX_CORRECTIONS);
        assert!(breaker.is_tripped());
    }

    #[test]
    fn clamp_only_startup_and_scale_never_maximized_or_minimized() {
        assert!(should_clamp(ClampTrigger::Startup, false, false));
        assert!(should_clamp(ClampTrigger::ScaleChanged, false, false));
        // Maximized: outer rect extends past work area by the
        // invisible border; minimized: position is meaningless.
        // Clamping either fights Windows.
        assert!(!should_clamp(ClampTrigger::Startup, true, false));
        assert!(!should_clamp(ClampTrigger::ScaleChanged, false, true));
        assert!(!should_clamp(ClampTrigger::ScaleChanged, true, true));
    }

    #[test]
    fn simulated_125_percent_startup_fits_with_margin() {
        // 1920x1080 @125%: logical work 1536x825.6. Initial inner
        // height 740 + frame 39 = 779 outer: 46.6 logical px of
        // margin, so startup clamp is a no-op on Feunix's shape.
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
            height: 779.0,
        };
        assert_eq!(clamp_plan(outer, 1264.0, 740.0, work, 1.25), None);
        // A scale change that shrinks the work area below the
        // window still converges in one correction.
        let small = Rect {
            height: 700.0,
            ..work
        };
        let plan = clamp_plan(outer, 1264.0, 740.0, small, 1.25).expect("one correction");
        assert_eq!(plan.inner_size, Some((1264.0, 661.0)));
    }

    #[test]
    fn bounds_gate_coalesces_rapid_resize() {
        let mut gate = BoundsGate::new();
        let r = |w: f64| Rect {
            x: 0.0,
            y: 0.0,
            width: w,
            height: 600.0,
        };
        assert_eq!(gate.offer(r(800.0), 0), BoundsOffer::Apply(r(800.0)));
        // 50 rapid resize events inside one interval: all deferred,
        // only the latest survives, and exactly one timer spawns
        // for the whole burst (Gate B item 5).
        let mut timers = 0;
        for i in 1..=50u64 {
            match gate.offer(r(800.0 + i as f64), i / 5) {
                BoundsOffer::Deferred { spawn_timer } => {
                    timers += u32::from(spawn_timer);
                }
                other => panic!("expected deferred, got {other:?}"),
            }
        }
        assert_eq!(timers, 1);
        assert!(gate.has_pending());
        assert_eq!(gate.poll(15), None);
        assert_eq!(gate.poll(16), Some(r(850.0)));
        assert_eq!(gate.poll(100), None);
        assert!(!gate.timer_should_continue());
        // Identical rect is dropped, never re-commanded, and
        // spawns no timer however often it is offered.
        for t in 200..300u64 {
            assert_eq!(gate.offer(r(850.0), t), BoundsOffer::Dropped);
        }
        assert!(!gate.has_pending());
        // A later burst arms exactly one new timer.
        assert_eq!(gate.offer(r(900.0), 400), BoundsOffer::Apply(r(900.0)));
        assert_eq!(
            gate.offer(r(901.0), 401),
            BoundsOffer::Deferred { spawn_timer: true }
        );
        assert_eq!(
            gate.offer(r(902.0), 402),
            BoundsOffer::Deferred { spawn_timer: false }
        );
    }
}
