//! Auto-hide decisions for the menu bar. Pure logic, no Win32, so it can be tested
//! without moving the real mouse.

use crate::dock::hide::{contains, IdleHide, IdleTimer, RevealZone};
use std::time::{Duration, Instant};

/// How long the cursor must be away from the bar before it hides.
pub const DELAY: Duration = Duration::from_millis(500);
/// How long the cursor must dwell on the top edge before a hidden bar reveals.
pub const REVEAL_DELAY: Duration = Duration::from_millis(800);
/// Height of the top-edge strip (in DIPs) that reveals a hidden bar.
pub const REVEAL_DEPTH: f32 = 2.0;
/// Width (in DIPs) left free at each top corner for hot corners.
pub const CORNER: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Show,
    Hide,
}

pub struct BarAutoHide {
    hidden: bool,
    idle: IdleTimer,
    reveal: RevealZone,
    reveal_delay: Duration,
}

impl Default for BarAutoHide {
    fn default() -> Self {
        Self {
            hidden: false,
            idle: IdleTimer::default(),
            reveal: RevealZone::new(false),
            reveal_delay: REVEAL_DELAY,
        }
    }
}

impl BarAutoHide {
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_reveal_delay(&mut self, delay: Duration) {
        self.reveal_delay = delay;
    }

    /// `bar` is the bar's screen rect as (x, y, w, h). `busy` means a menu or popup
    /// that belongs to the bar is open. `dragging` inhibits revealing while a mouse
    /// button is held down (for example dragging a window near the top edge).
    pub fn tick(
        &mut self,
        now: Instant,
        cursor: (i32, i32),
        bar: (i32, i32, i32, i32),
        dpi: f32,
        busy: bool,
        dragging: bool,
    ) -> Action {
        self.tick_with_delay(now, cursor, bar, dpi, busy, dragging, self.reveal_delay)
    }

    /// Same as [`Self::tick`], using an explicit top-edge reveal dwell duration.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_with_delay(
        &mut self,
        now: Instant,
        cursor: (i32, i32),
        bar: (i32, i32, i32, i32),
        dpi: f32,
        busy: bool,
        dragging: bool,
        reveal_delay: Duration,
    ) -> Action {
        let (x, y, w, h) = bar;
        let corner = (CORNER * dpi).round() as i32;
        let depth = (REVEAL_DEPTH * dpi).round().max(1.0) as i32;
        let edge = contains((x + corner, y, x + w - corner, y + depth), cursor);
        if self.hidden {
            if self
                .reveal
                .should_reveal_after(now, edge && !dragging, reveal_delay)
            {
                return self.show();
            }
            return Action::None;
        }
        let over = contains((x, y, x + w, y + h), cursor);
        if self.idle.update(now, DELAY, busy || over, false) == IdleHide::Hide {
            self.hidden = true;
            // Only demand a fresh hover if the cursor is already sitting on the edge.
            self.reveal = RevealZone::new(edge);
            return Action::Hide;
        }
        Action::None
    }

    /// Show right away (cursor reached the notch, fullscreen ended, ...).
    pub fn show(&mut self) -> Action {
        self.idle = IdleTimer::default();
        if !self.hidden {
            return Action::None;
        }
        self.hidden = false;
        Action::Show
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    const BAR: (i32, i32, i32, i32) = (0, 0, 1920, 30);

    fn hidden_bar(start: Instant) -> BarAutoHide {
        let mut b = BarAutoHide::default();
        assert_eq!(b.tick(start, (960, 600), BAR, 1.0, false, false), None);
        assert_eq!(
            b.tick(start + DELAY, (960, 600), BAR, 1.0, false, false),
            Hide
        );
        b
    }

    #[test]
    fn hides_after_delay_once_cursor_leaves() {
        let start = Instant::now();
        let mut b = BarAutoHide::default();
        assert_eq!(b.tick(start, (960, 600), BAR, 1.0, false, false), None);
        let almost = start + DELAY - Duration::from_millis(1);
        assert_eq!(b.tick(almost, (960, 600), BAR, 1.0, false, false), None);
        assert_eq!(
            b.tick(start + DELAY, (960, 600), BAR, 1.0, false, false),
            Hide
        );
        assert!(b.hidden());
    }

    #[test]
    fn stays_while_cursor_on_bar_or_menu_open() {
        let start = Instant::now();
        let mut b = BarAutoHide::default();
        for i in 0..20 {
            let t = start + Duration::from_millis(100 * i);
            assert_eq!(b.tick(t, (300, 10), BAR, 1.0, false, false), None);
        }
        for i in 20..40 {
            let t = start + Duration::from_millis(100 * i);
            assert_eq!(b.tick(t, (300, 600), BAR, 1.0, true, false), None);
        }
        assert!(!b.hidden());
    }

    #[test]
    fn dwelling_on_top_edge_reveals_only_after_reveal_delay() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(1);
        assert_eq!(b.tick(t, (300, 1), BAR, 1.0, false, false), None);
        let almost = t + REVEAL_DELAY - Duration::from_millis(1);
        assert_eq!(b.tick(almost, (300, 1), BAR, 1.0, false, false), None);
        assert!(b.hidden());
        assert_eq!(
            b.tick(t + REVEAL_DELAY, (300, 1), BAR, 1.0, false, false),
            Show
        );
        assert!(!b.hidden());
    }

    #[test]
    fn brief_touch_or_corner_does_not_reveal() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(1);
        assert_eq!(b.tick(t, (300, 0), BAR, 1.0, false, false), None);
        assert_eq!(
            b.tick(
                t + Duration::from_millis(200),
                (300, 0),
                BAR,
                1.0,
                false,
                false
            ),
            None
        );
        assert_eq!(
            b.tick(
                t + Duration::from_millis(220),
                (300, 300),
                BAR,
                1.0,
                false,
                false
            ),
            None
        );
        for ms in [100, 400, 700] {
            let at = t + Duration::from_millis(ms);
            assert_eq!(b.tick(at, (2, 0), BAR, 1.0, false, false), None);
            assert_eq!(b.tick(at, (1918, 0), BAR, 1.0, false, false), None);
        }
        assert!(b.hidden());
    }

    #[test]
    fn dragging_at_top_edge_does_not_reveal() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(1);
        assert_eq!(b.tick(t, (300, 0), BAR, 1.0, false, true), None);
        assert_eq!(
            b.tick(
                t + REVEAL_DELAY + Duration::from_millis(200),
                (300, 0),
                BAR,
                1.0,
                false,
                true
            ),
            None
        );
        assert!(b.hidden());
    }

    #[test]
    fn below_reveal_strip_does_not_reveal() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        for ms in [1000, 1400, 1800] {
            let at = start + Duration::from_millis(ms);
            assert_eq!(b.tick(at, (300, 2), BAR, 1.0, false, false), None);
        }
    }

    #[test]
    fn show_forces_reveal_and_restarts_delay() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(2);
        assert_eq!(b.show(), Show);
        assert_eq!(b.show(), None);
        assert_eq!(b.tick(t, (960, 600), BAR, 1.0, false, false), None);
        assert_eq!(b.tick(t + DELAY, (960, 600), BAR, 1.0, false, false), Hide);
    }

    #[test]
    fn reveal_strip_scales_with_dpi() {
        let start = Instant::now();
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(1);
        assert_eq!(b.tick(t, (300, 2), BAR, 1.5, false, false), None);
        assert_eq!(
            b.tick(t + REVEAL_DELAY, (300, 2), BAR, 1.5, false, false),
            Show
        );
    }

    #[test]
    fn custom_reveal_delay_controls_dwell_threshold() {
        let start = Instant::now();
        let fast = Duration::from_millis(300);
        let mut b = hidden_bar(start);
        let t = start + Duration::from_secs(1);
        assert_eq!(
            b.tick_with_delay(t, (300, 0), BAR, 1.0, false, false, fast),
            None
        );
        assert_eq!(
            b.tick_with_delay(
                t + Duration::from_millis(299),
                (300, 0),
                BAR,
                1.0,
                false,
                false,
                fast
            ),
            None
        );
        assert_eq!(
            b.tick_with_delay(t + fast, (300, 0), BAR, 1.0, false, false, fast),
            Show
        );

        let slow = Duration::from_millis(1500);
        let mut b2 = hidden_bar(start);
        b2.set_reveal_delay(slow);
        assert_eq!(b2.tick(t, (300, 0), BAR, 1.0, false, false), None);
        assert_eq!(
            b2.tick(t + REVEAL_DELAY, (300, 0), BAR, 1.0, false, false),
            None
        );
        assert_eq!(b2.tick(t + slow, (300, 0), BAR, 1.0, false, false), Show);
    }
}
