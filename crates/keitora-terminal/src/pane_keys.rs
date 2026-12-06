//! The pane's own keys and wheel steps, ported from the earlier TypeScript pane:
//! Shift+PageUp / Shift+PageDown page through the pane's history, a bare End
//! jumps back to the live tail while the "↓ live" pill shows, and a wheel event
//! is summed into whole lines (where they go is [`keitora_term::wheel`]'s call).

use crate::clipboard_keys::ChordInput;
use keitora_term::term_fit::{accumulate_wheel_lines, WheelDeltaMode};
use keitora_term::wheel::ScrollDirection;

/// Whether only Shift is held (Ctrl, Alt and Meta are not).
fn shift_only(e: &ChordInput) -> bool {
    e.shift && !e.ctrl && !e.alt && !e.meta
}

/// The history page a key-down asks for: Shift+PageUp is up, Shift+PageDown
/// is down, anything else (a bare PageUp, Ctrl+Shift+PageUp) is `None` and
/// goes to the app as usual.
pub fn page_scroll_direction(e: &ChordInput) -> Option<ScrollDirection> {
    if !shift_only(e) {
        return None;
    }
    match e.key.to_ascii_lowercase().as_str() {
        "pageup" => Some(ScrollDirection::Up),
        "pagedown" => Some(ScrollDirection::Down),
        _ => None,
    }
}

/// The lines one page scroll moves: a screen less one row, so a line of
/// context stays (at least one).
pub fn page_scroll_lines(rows: u16) -> u32 {
    u32::from(rows.saturating_sub(1).max(1))
}

/// Whether a key-down is the back-to-live key: a bare End. The pane takes it
/// only while the pill shows; otherwise End goes to the app.
pub fn is_scroll_to_live_key(e: &ChordInput) -> bool {
    e.key.eq_ignore_ascii_case("end") && !e.shift && !e.ctrl && !e.alt && !e.meta
}

/// One wheel event's whole lines. `delta_up` is positive for a scroll up (into
/// history), as GPUI reports it; `carry` holds the sub-line remainder between
/// events (dropped on a reversal, see [`accumulate_wheel_lines`]).
pub fn wheel_scroll(
    delta_up: f64,
    mode: WheelDeltaMode,
    row_px: f64,
    rows: f64,
    carry: &mut f64,
) -> Option<(ScrollDirection, u32)> {
    // termFit reads a DOM `deltaY`, which is positive downward.
    let w = accumulate_wheel_lines(-delta_up, row_px, *carry, mode, rows);
    *carry = w.remainder;
    if w.lines == 0 {
        return None;
    }
    let dir = if w.lines < 0 {
        ScrollDirection::Up
    } else {
        ScrollDirection::Down
    };
    Some((dir, w.lines.unsigned_abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScrollDirection::{Down, Up};

    fn key(name: &str) -> ChordInput {
        ChordInput {
            key: name.into(),
            ..ChordInput::default()
        }
    }

    fn shift(name: &str) -> ChordInput {
        ChordInput {
            shift: true,
            ..key(name)
        }
    }

    #[test]
    fn shift_page_keys_page_through_history() {
        assert_eq!(page_scroll_direction(&shift("pageup")), Some(Up));
        assert_eq!(page_scroll_direction(&shift("pagedown")), Some(Down));
        assert_eq!(page_scroll_direction(&shift("PageUp")), Some(Up));
    }

    #[test]
    fn other_page_keys_go_to_the_app() {
        assert_eq!(page_scroll_direction(&key("pageup")), None);
        assert_eq!(page_scroll_direction(&key("pagedown")), None);
        for e in [
            ChordInput {
                ctrl: true,
                ..shift("pageup")
            },
            ChordInput {
                alt: true,
                ..shift("pagedown")
            },
            ChordInput {
                meta: true,
                ..shift("pageup")
            },
            shift("end"),
            shift("up"),
        ] {
            assert_eq!(page_scroll_direction(&e), None, "{e:?}");
        }
    }

    #[test]
    fn a_page_is_a_screen_less_one_row() {
        assert_eq!(page_scroll_lines(40), 39);
        assert_eq!(page_scroll_lines(2), 1);
        assert_eq!(page_scroll_lines(1), 1);
        assert_eq!(page_scroll_lines(0), 1);
    }

    #[test]
    fn only_a_bare_end_returns_to_live() {
        assert!(is_scroll_to_live_key(&key("end")));
        assert!(is_scroll_to_live_key(&key("End")));
        assert!(!is_scroll_to_live_key(&shift("end")));
        assert!(!is_scroll_to_live_key(&ChordInput {
            ctrl: true,
            ..key("end")
        }));
        assert!(!is_scroll_to_live_key(&ChordInput {
            alt: true,
            ..key("end")
        }));
        assert!(!is_scroll_to_live_key(&ChordInput {
            meta: true,
            ..key("end")
        }));
        assert!(!is_scroll_to_live_key(&key("home")));
    }

    #[test]
    fn the_wheel_scrolls_up_for_a_positive_delta() {
        let mut carry = 0.0;
        assert_eq!(
            wheel_scroll(3.0, WheelDeltaMode::Line, 17.0, 40.0, &mut carry),
            Some((Up, 3))
        );
        assert_eq!(
            wheel_scroll(-2.0, WheelDeltaMode::Line, 17.0, 40.0, &mut carry),
            Some((Down, 2))
        );
        assert_eq!(carry, 0.0);
    }

    #[test]
    fn pixel_deltas_carry_their_remainder_and_reset_on_reversal() {
        let mut carry = 0.0;
        assert_eq!(
            wheel_scroll(10.0, WheelDeltaMode::Pixel, 17.0, 40.0, &mut carry),
            None
        );
        assert!(carry < 0.0, "up carries a negative (DOM) remainder");
        assert_eq!(
            wheel_scroll(10.0, WheelDeltaMode::Pixel, 17.0, 40.0, &mut carry),
            Some((Up, 1))
        );
        // A reversal drops the carry: 10 px down alone is no line yet.
        assert_eq!(
            wheel_scroll(-10.0, WheelDeltaMode::Pixel, 17.0, 40.0, &mut carry),
            None
        );
        assert!(carry > 0.0);
    }

    #[test]
    fn page_mode_scales_by_rows_and_one_event_is_capped() {
        let mut carry = 0.0;
        assert_eq!(
            wheel_scroll(1.0, WheelDeltaMode::Page, 17.0, 30.0, &mut carry),
            Some((Up, 30))
        );
        assert_eq!(
            wheel_scroll(500.0, WheelDeltaMode::Line, 17.0, 30.0, &mut carry),
            Some((Up, 100))
        );
        assert_eq!(
            wheel_scroll(f64::NAN, WheelDeltaMode::Line, 17.0, 30.0, &mut carry),
            None
        );
    }
}
