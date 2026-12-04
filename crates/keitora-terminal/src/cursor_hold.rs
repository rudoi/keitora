//! The Windows cursor hold: a line-for-line port of herdr's server-side cursor
//! settle (`CursorPositionSettleState`), now that the client sees every byte.
//!
//! ConPTY repaints by parking the cursor on a repair cell and moving it back,
//! so a byte client sees every intermediate position. The hold reports the last
//! settled caret until a new position has been quiet for [`SETTLE`] (an
//! ordinary small step on the same row) or [`MAX_HOLD`] (a jump: a row change,
//! more than two columns, or a hidden candidate). The model observes the true
//! cursor after every feed and reads the reported one when it builds a
//! snapshot; the clock is passed in, so the timing is tested on a fake one.
//!
//! The model talks to a [`CursorReporter`]: [`PassThrough`] (the true cursor:
//! the default, and every platform but Windows) or [`Held`] (this hold).

use std::sync::Arc;
use std::time::{Duration, Instant};

/// The clock the cursor hold reads (the pane passes its executor's).
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// What the model shows as its cursor. Every call that needs the true cursor
/// gets it lazily, so a reporter that never holds never reads it.
pub trait CursorReporter: Send {
    /// The cursor a snapshot shows, for the true cursor `current`.
    fn shown(&self, current: HeldCursor) -> HeldCursor;
    /// A chunk is about to be fed: what [`CursorReporter::fed`] gets back as
    /// the cursor shown before it.
    fn before_feed(&self, current: &dyn Fn() -> HeldCursor) -> Option<HeldCursor>;
    /// A chunk (`bytes`; empty for a mode change) was fed, with the cursor
    /// shown before it when known.
    fn fed(&mut self, bytes: &[u8], before: Option<HeldCursor>, current: &dyn Fn() -> HeldCursor);
    /// Settle on the true cursor now (a resize, a reset).
    fn settle(&mut self, current: &dyn Fn() -> HeldCursor);
    /// When a held cursor shows without more output; `None` while nothing is held.
    fn deadline(&self) -> Option<Instant>;
}

/// The true cursor, always.
#[derive(Debug, Default, Clone, Copy)]
pub struct PassThrough;

impl CursorReporter for PassThrough {
    fn shown(&self, current: HeldCursor) -> HeldCursor {
        current
    }

    fn before_feed(&self, _current: &dyn Fn() -> HeldCursor) -> Option<HeldCursor> {
        None
    }

    fn fed(
        &mut self,
        _bytes: &[u8],
        _before: Option<HeldCursor>,
        _current: &dyn Fn() -> HeldCursor,
    ) {
    }

    fn settle(&mut self, _current: &dyn Fn() -> HeldCursor) {}

    fn deadline(&self) -> Option<Instant> {
        None
    }
}

/// The hold, reading its clock.
pub struct Held {
    state: CursorHold,
    clock: Clock,
}

impl Held {
    /// A hold settled on `current`, reading `clock`.
    pub fn new(current: HeldCursor, clock: Clock) -> Self {
        let mut state = CursorHold::default();
        state.settle_now(current);
        Self { state, clock }
    }
}

impl CursorReporter for Held {
    fn shown(&self, current: HeldCursor) -> HeldCursor {
        self.state.reported_cursor(current, (self.clock)())
    }

    fn before_feed(&self, current: &dyn Fn() -> HeldCursor) -> Option<HeldCursor> {
        Some(self.shown(current()))
    }

    /// Plain typing echo (printable bytes only, the cursor further along the
    /// row it was shown on) settles at once; anything else is observed.
    fn fed(&mut self, bytes: &[u8], before: Option<HeldCursor>, current: &dyn Fn() -> HeldCursor) {
        let current = current();
        let echo =
            printable_only(bytes) && before.is_some_and(|b| b.y == current.y && current.x > b.x);
        if echo {
            self.state.settle_now(current);
        } else {
            self.state.observe(current, (self.clock)());
        }
    }

    fn settle(&mut self, current: &dyn Fn() -> HeldCursor) {
        self.state.settle_now(current());
    }

    fn deadline(&self) -> Option<Instant> {
        self.state.deadline()
    }
}

/// How long a small same-row caret step waits before it is shown.
pub const SETTLE: Duration = Duration::from_millis(20);
/// How long a jump (or a hidden candidate) waits at most.
pub const MAX_HOLD: Duration = Duration::from_millis(100);

/// The cursor as the hold sees it: its cell on the screen and whether it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldCursor {
    pub x: u16,
    pub y: u16,
    pub visible: bool,
}

/// The settle state: the caret last settled, and the candidate waiting to be.
#[derive(Debug, Default, Clone)]
pub struct CursorHold {
    settled: Option<HeldCursor>,
    candidate: Option<HeldCursor>,
    pending_since: Option<Instant>,
    candidate_since: Option<Instant>,
    /// True when this candidate jumped away from the settled caret (a different
    /// row, or a large same-row column move).
    ///
    /// Those are the shape of a redraw parking the cursor on a temporary cell,
    /// so they are held for the max window before being shown. Ordinary caret
    /// steps are small and same-row, and settle on the normal window.
    candidate_jump: bool,
}

impl CursorHold {
    pub fn observe(&mut self, current: HeldCursor, now: Instant) {
        // A return to the caret's position or row ends the redraw hold, even
        // when typing advanced its column. Otherwise the accumulated typing
        // deadline can settle a later repair cell and anchor redraws there.
        if let (Some(candidate), Some(since)) = (self.candidate, self.candidate_since) {
            let expired = now.duration_since(since) >= self.candidate_hold();
            let restored = self.settled.is_some_and(|settled| {
                settled.visible
                    && current.visible
                    && (candidate.visible || !expired)
                    && (same_position(settled, current)
                        || (candidate.y != settled.y && current.y == settled.y && !expired))
            });
            if restored {
                self.settle(Some(current));
                return;
            }
            // Preserve an eligible caret before a later redraw moves it away.
            if expired {
                self.settle(Some(candidate));
            }
        }
        if !current.visible {
            // A PTY can briefly hide a stationary caret during a redraw.
            // Keep the last visible cell until the existing max hold expires.
            if self
                .candidate
                .is_some_and(|candidate| !candidate.visible && same_position(candidate, current))
            {
                return;
            }
            if self.candidate.is_none()
                && self
                    .settled
                    .is_some_and(|settled| settled.visible && same_position(settled, current))
            {
                self.candidate = Some(current);
                self.pending_since = Some(now);
                self.candidate_since = Some(now);
                return;
            }
            self.settle(Some(current));
            return;
        }
        if self.candidate.is_some_and(|candidate| !candidate.visible) {
            self.settle(self.settled);
        }
        let Some(settled) = self.settled else {
            self.settle(Some(current));
            return;
        };
        if same_position(settled, current) && settled.visible {
            self.settle(Some(current));
            return;
        }

        let Some(candidate) = self.candidate else {
            self.candidate = Some(current);
            self.pending_since = Some(now);
            self.candidate_since = Some(now);
            self.candidate_jump = is_jump(settled, current);
            return;
        };

        let pending_since = self.pending_since.unwrap_or(now);
        if now.duration_since(pending_since) >= MAX_HOLD {
            self.settle(Some(current));
        } else {
            if !same_position(candidate, current) {
                self.candidate_since = Some(now);
                self.candidate_jump = is_jump(settled, current);
            }
            self.candidate = Some(current);
        }
    }

    pub fn reported_cursor(&self, current: HeldCursor, now: Instant) -> HeldCursor {
        let Some(candidate) = self.candidate else {
            return current;
        };
        let candidate_since = self.candidate_since.unwrap_or(now);
        let pending_since = self.pending_since.unwrap_or(now);
        // A jump-shaped candidate is treated as a redraw park until proven
        // otherwise, so it waits for the max window. An ordinary caret step only
        // waits the normal settle window; the max hold bounds either case.
        if now.duration_since(candidate_since) >= self.candidate_hold()
            || now.duration_since(pending_since) >= MAX_HOLD
        {
            return HeldCursor {
                visible: current.visible && candidate.visible,
                ..candidate
            };
        }
        self.settled.map_or(
            HeldCursor {
                visible: false,
                ..candidate
            },
            |settled| HeldCursor {
                visible: settled.visible
                    && (current.visible
                        || (!candidate.visible && same_position(candidate, current))),
                ..settled
            },
        )
    }

    /// When the held candidate is shown without another observation: its own
    /// quiet window or the max hold since the hold began, whichever is first.
    /// `None` while nothing is held.
    pub fn deadline(&self) -> Option<Instant> {
        self.candidate?;
        let quiet = self.candidate_since? + self.candidate_hold();
        let cap = self.pending_since? + MAX_HOLD;
        Some(quiet.min(cap))
    }

    /// Settle on `cursor` now, dropping any candidate (plain typing echo, a
    /// resize, a reset).
    pub fn settle_now(&mut self, cursor: HeldCursor) {
        self.settle(Some(cursor));
    }

    fn candidate_hold(&self) -> Duration {
        if self.candidate_jump || self.candidate.is_some_and(|candidate| !candidate.visible) {
            MAX_HOLD
        } else {
            SETTLE
        }
    }

    fn settle(&mut self, cursor: Option<HeldCursor>) {
        *self = Self {
            settled: cursor,
            ..Self::default()
        };
    }
}

fn same_position(left: HeldCursor, right: HeldCursor) -> bool {
    left.x == right.x && left.y == right.y
}

/// A cursor move that changes row, or jumps more than a couple of columns, is
/// the shape of a redraw parking the cursor rather than an ordinary caret step.
fn is_jump(settled: HeldCursor, current: HeldCursor) -> bool {
    current.y != settled.y || current.x.abs_diff(settled.x) > 2
}

/// Whether a fed chunk is plain printable text: no C0 control (so no ESC, CR or
/// LF) and no DEL. Bytes from 0x80 up are UTF-8 text.
pub fn printable_only(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.iter().all(|&b| b >= 0x20 && b != 0x7f)
}

// The fork's tests, with the same expectations; `now` is a fixed base instant
// and every time is an offset from it, so the clock is a fake one.
#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(x: u16, y: u16, visible: bool) -> HeldCursor {
        HeldCursor { x, y, visible }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn cursor_settle_holds_position_change_until_quiet_window() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        settle.observe(cursor(1, 0, true), now);
        settle.observe(cursor(20, 5, true), now + ms(1));

        let reported = settle.reported_cursor(cursor(20, 5, true), now + ms(2));

        assert_eq!((reported.x, reported.y), (1, 0));
    }

    #[test]
    fn cursor_settle_adopts_position_change_after_quiet_window() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        settle.observe(cursor(1, 0, true), now);
        settle.observe(cursor(2, 0, true), now + ms(1));

        let reported = settle.reported_cursor(cursor(2, 0, true), now + SETTLE + ms(1));

        assert_eq!((reported.x, reported.y), (2, 0));
    }

    #[test]
    fn cursor_settle_keeps_previous_caret_during_next_system_conpty_redraw() {
        let now = Instant::now();
        let caret = cursor(2, 12, true);
        for (next_caret, repair) in [
            (cursor(3, 12, true), cursor(0, 10, true)),
            (cursor(20, 12, true), cursor(0, 10, true)),
            (cursor(2, 13, true), cursor(0, 10, true)),
            (cursor(2, 13, true), cursor(0, 12, true)),
        ] {
            let mut settle = CursorHold::default();
            settle.observe(caret, now);
            settle.observe(next_caret, now + ms(1));

            // Preserve real typing, Home/End, and row moves before the next
            // ConPTY redraw parks briefly at its repair cell.
            settle.observe(repair, now + ms(160));
            assert_eq!(settle.reported_cursor(repair, now + ms(161)), next_caret);
            settle.observe(next_caret, now + ms(170));
            assert_eq!(
                settle.reported_cursor(next_caret, now + ms(171)),
                next_caret
            );
        }
    }

    #[test]
    fn cursor_settle_recovers_from_a_late_restore_during_continuous_redraws() {
        let now = Instant::now();
        let caret = cursor(6, 9, true);
        let park = cursor(0, 7, true);
        for (restored, first_restore) in [
            (caret, 161),
            (cursor(7, 9, true), 71),
            (cursor(30, 9, true), 71),
        ] {
            let mut settle = CursorHold::default();
            settle.observe(caret, now);
            settle.observe(park, now + ms(1));

            // Exact restoration can miss the max hold. A changed column only
            // restores the old row while the new row is still provisional.
            for t in (first_restore..first_restore + 1800).step_by(30) {
                let restored_at = now + ms(t);
                settle.observe(restored, restored_at);
                assert_eq!(
                    settle.reported_cursor(restored, restored_at),
                    restored,
                    "the repair cell must not become the anchor for later redraws"
                );
                settle.observe(park, restored_at + ms(20));
            }
        }
    }

    #[test]
    fn cursor_settle_keeps_typing_deadlines_from_adopting_redraw_positions() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let park = cursor(0, 37, true);
        settle.observe(cursor(3, 39, true), now);
        settle.observe(cursor(4, 39, true), now + ms(1));

        // Fast typing advances the caret while redraws briefly visit another
        // row. A burst's max deadline can fall on one of those repair writes.
        for step in 0..60 {
            let parked_at = now + ms(11 + step * 30);
            settle.observe(park, parked_at);
            assert_eq!(
                settle.reported_cursor(park, parked_at).y,
                39,
                "a fresh repair position must not inherit the typing deadline"
            );
            let caret = cursor(6 + step as u16 * 2, 39, true);
            settle.observe(caret, parked_at + ms(10));
        }
    }

    #[test]
    fn cursor_settle_restarts_quiet_window_when_candidate_moves() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let initial = cursor(1, 0, true);
        let latest = cursor(3, 0, true);
        settle.observe(initial, now);
        settle.observe(cursor(2, 0, true), now + ms(1));
        settle.observe(latest, now + ms(19));
        assert_eq!(settle.reported_cursor(latest, now + ms(22)), initial);
        assert_eq!(settle.reported_cursor(latest, now + ms(39)), latest);
    }

    #[test]
    fn cursor_settle_caps_continuous_position_changes_from_first_pending_time() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        settle.observe(cursor(1, 0, true), now);
        settle.observe(cursor(2, 0, true), now + ms(1));
        for t in (11..=91).step_by(10) {
            settle.observe(cursor(t as u16, 0, true), now + ms(t));
        }
        settle.observe(cursor(3, 0, true), now + MAX_HOLD + ms(1));

        assert!(settle.deadline().is_none());
        assert_eq!(
            settle.reported_cursor(cursor(3, 0, true), now + MAX_HOLD + ms(2)),
            cursor(3, 0, true)
        );
    }

    #[test]
    fn cursor_settle_caps_hold_even_without_another_observation() {
        let now = Instant::now();
        for step in [10, 30] {
            let mut settle = CursorHold::default();
            settle.observe(cursor(0, 0, true), now);
            for t in (1..=91).step_by(step) {
                settle.observe(cursor(t as u16, 1, true), now + ms(t));
            }
            assert_eq!(
                settle.reported_cursor(cursor(91, 1, true), now + ms(101)),
                cursor(91, 1, true)
            );
        }
    }

    #[test]
    fn cursor_settle_repeated_position_does_not_restart_quiet_window() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let next = cursor(2, 0, true);
        settle.observe(cursor(1, 0, true), now);
        settle.observe(next, now + ms(1));
        settle.observe(next, now + ms(19));
        assert_eq!(settle.reported_cursor(next, now + ms(21)), next);
    }

    #[test]
    fn cursor_settle_repeated_jump_position_does_not_starve() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let next = cursor(2, 1, true);
        settle.observe(cursor(2, 0, true), now);
        for t in [1, 31, 61, 91] {
            settle.observe(next, now + ms(t));
        }
        assert_eq!(settle.reported_cursor(next, now + ms(101)), next);
    }

    #[test]
    fn cursor_settle_keeps_render_read_pure() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        settle.observe(cursor(1, 0, true), now);
        settle.observe(cursor(2, 0, true), now + ms(1));

        assert!(settle.deadline().is_some());
        let _ = settle.reported_cursor(cursor(2, 0, true), now + SETTLE + ms(1));

        assert!(settle.deadline().is_some());
    }

    #[test]
    fn cursor_settle_ignores_short_same_position_hides() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        settle.observe(cursor(1, 0, true), now);
        settle.observe(cursor(1, 0, false), now + ms(1));

        assert_eq!(
            settle.reported_cursor(cursor(1, 0, false), now + ms(2)),
            cursor(1, 0, true)
        );
        settle.observe(cursor(1, 0, false), now + ms(50));
        assert_eq!(
            settle.reported_cursor(cursor(1, 0, false), now + ms(90)),
            cursor(1, 0, true)
        );
        assert!(
            !settle
                .reported_cursor(cursor(2, 0, false), now + ms(90))
                .visible
        );
        settle.observe(cursor(1, 0, true), now + ms(91));
        assert_eq!(
            settle.reported_cursor(cursor(1, 0, true), now + ms(92)),
            cursor(1, 0, true)
        );
        assert!(settle.deadline().is_none());
    }

    #[test]
    fn cursor_settle_hides_after_deadline_and_waits_to_reveal() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let visible = cursor(1, 0, true);
        let hidden = cursor(1, 0, false);
        settle.observe(visible, now);
        settle.observe(hidden, now + ms(1));
        assert_eq!(settle.deadline(), Some(now + ms(1) + MAX_HOLD));
        assert_eq!(settle.reported_cursor(hidden, now + ms(100)), visible);
        assert_eq!(settle.reported_cursor(hidden, now + ms(101)), hidden);

        // The pure read above exposes expiry without changing the state.
        settle.observe(visible, now + ms(102));
        assert_eq!(settle.reported_cursor(visible, now + ms(103)), hidden);
        assert_eq!(settle.reported_cursor(visible, now + ms(122)), visible);
    }

    #[test]
    fn cursor_settle_hides_immediately_outside_stationary_caret() {
        let now = Instant::now();
        let visible = cursor(1, 0, true);
        let hidden = cursor(2, 0, false);
        let mut settle = CursorHold::default();
        settle.observe(visible, now);
        settle.observe(hidden, now + ms(1));
        assert_eq!(settle.reported_cursor(hidden, now + ms(2)), hidden);

        for hide_at in [visible, cursor(2, 0, true)] {
            let mut settle = CursorHold::default();
            settle.observe(visible, now);
            settle.observe(cursor(2, 0, true), now + ms(1));
            let hidden = HeldCursor {
                visible: false,
                ..hide_at
            };
            settle.observe(hidden, now + ms(2));
            assert_eq!(settle.reported_cursor(hidden, now + ms(3)), hidden);
        }

        // Once the pending move has expired, its destination is the caret to retain.
        let mut settle = CursorHold::default();
        settle.observe(visible, now);
        settle.observe(cursor(2, 0, true), now + ms(1));
        settle.observe(hidden, now + ms(22));
        assert_eq!(
            settle.reported_cursor(hidden, now + ms(23)),
            cursor(2, 0, true)
        );
    }

    #[test]
    fn cursor_settle_does_not_publish_a_jump_before_the_max_hold() {
        let now = Instant::now();
        let mut settle = CursorHold::default();
        let caret = cursor(2, 26, true);
        let park = cursor(0, 25, true);
        settle.observe(caret, now);

        // A transition redraw parks the cursor on a cell above the composer and
        // restores the caret in a later write, more than one settle window away.
        // The park must not be published in the meantime.
        settle.observe(park, now + ms(1));
        assert_eq!(settle.reported_cursor(park, now + SETTLE + ms(1)), caret);
        assert_eq!(settle.reported_cursor(park, now + ms(70)), caret);

        // An ordinary same-row caret step still settles on the normal window.
        settle.observe(cursor(3, 26, true), now + ms(80));
        settle.observe(cursor(4, 26, true), now + ms(81));
        assert_eq!(
            settle.reported_cursor(cursor(4, 26, true), now + SETTLE + ms(82)),
            cursor(4, 26, true)
        );
    }

    // The deadline is when the held candidate would be shown with no further
    // observation: the quiet window for a step, the max hold for a jump, and
    // never later than the max hold since the hold began.
    #[test]
    fn the_deadline_is_the_quiet_window_or_the_max_hold_whichever_is_first() {
        let now = Instant::now();
        let mut h = CursorHold::default();
        assert_eq!(h.deadline(), None);
        h.observe(cursor(1, 0, true), now);
        assert_eq!(h.deadline(), None, "the first cursor settles at once");
        h.observe(cursor(2, 0, true), now + ms(1));
        assert_eq!(h.deadline(), Some(now + ms(1) + SETTLE));
        // The candidate keeps moving within its window: each move restarts the
        // quiet window (a jump's, once it is far)…
        for t in (11..=91).step_by(10) {
            h.observe(cursor(t as u16, 0, true), now + ms(t));
        }
        // …but the max hold since the hold began caps it.
        assert_eq!(h.deadline(), Some(now + ms(1) + MAX_HOLD));
        let mut j = CursorHold::default();
        j.observe(cursor(1, 0, true), now);
        j.observe(cursor(1, 4, true), now + ms(5));
        assert_eq!(j.deadline(), Some(now + ms(5) + MAX_HOLD), "a row jump");
        assert_eq!(
            j.reported_cursor(cursor(1, 4, true), now + ms(5) + MAX_HOLD),
            cursor(1, 4, true),
            "shown at its deadline"
        );
        j.settle_now(cursor(1, 4, true));
        assert_eq!(j.deadline(), None);
    }

    // The pass-through reporter shows the true cursor and never reads it
    // around a feed; the held one reports through the hold and its clock.
    #[test]
    fn reporters_pass_the_cursor_through_or_hold_it() {
        let mut p = PassThrough;
        let never = || -> HeldCursor { panic!("never read") };
        assert_eq!(p.before_feed(&never), None);
        p.fed(b"x", None, &never);
        p.settle(&never);
        assert_eq!(p.shown(cursor(3, 1, true)), cursor(3, 1, true));
        assert_eq!(p.deadline(), None);

        let now = Instant::now();
        let mut h = Held::new(cursor(1, 0, true), Arc::new(move || now));
        assert_eq!(
            h.before_feed(&|| cursor(1, 0, true)),
            Some(cursor(1, 0, true))
        );
        // Plain echo further along the shown row settles at once.
        h.fed(b"a", Some(cursor(1, 0, true)), &|| cursor(2, 0, true));
        assert_eq!(h.deadline(), None);
        // A jump is held.
        h.fed(b"\x1b[5;1H", Some(cursor(2, 0, true)), &|| {
            cursor(0, 4, true)
        });
        assert_eq!(h.shown(cursor(0, 4, true)), cursor(2, 0, true));
        assert_eq!(h.deadline(), Some(now + MAX_HOLD));
        h.settle(&|| cursor(0, 4, true));
        assert_eq!(h.deadline(), None);
    }

    #[test]
    fn only_controls_and_del_make_a_chunk_unprintable() {
        assert!(printable_only(b"abc ~"));
        assert!(printable_only("héllo".as_bytes()));
        assert!(!printable_only(b""));
        for b in [0x1b_u8, b'\r', b'\n', 0x08, 0x7f, 0x00] {
            assert!(!printable_only(&[b'a', b]), "{b:#x}");
        }
    }
}
