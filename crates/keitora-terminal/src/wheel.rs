//! Where a wheel step goes, decided by the terminal's modes, first match wins
//! (the order alacritty uses):
//!
//! 1. **Mouse reporting** (any of the click, drag or motion modes): one mouse
//!    report per line to the PTY. Button 64 is wheel up, 65 wheel down; Shift
//!    adds 4 and Alt 8 (Ctrl+wheel never reaches here, it is the zoom's). SGR
//!    encoding when the app asked for it (`ESC [ < b ; col ; row M`), else X10
//!    (`ESC [ M` and three bytes, `32 +` button, column, row, 1-based), with the
//!    two coordinates UTF-8 encoded in UTF-8 mouse mode. A coordinate X10 cannot
//!    carry (past column or row 223, 1-based; past 2015 in UTF-8 mode) drops the
//!    report, as alacritty does.
//! 2. **The alternate screen with alternate scroll** (DECSET 1007, on by default):
//!    one arrow key per line, `ESC O A`/`B` in application cursor mode, else
//!    `ESC [ A`/`B`.
//! 3. **Otherwise** the pane scrolls its own history. (On the alternate screen
//!    with neither mode that is a no-op: that screen keeps no history.)

use alacritty_terminal::term::TermMode;

use crate::keys::{encode, KeyInput};

/// A scroll direction (the pane's page keys and wheel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
}

/// The wheel button codes of a mouse report.
const WHEEL_UP: u8 = 64;
const WHEEL_DOWN: u8 = 65;
/// Modifier bits added to a report's button.
const SHIFT_BIT: u8 = 4;
const ALT_BIT: u8 = 8;
/// The first 0-based coordinate X10 cannot carry in one byte, and in UTF-8 mode.
const X10_LIMIT: u16 = 223;
const UTF8_LIMIT: u16 = 2015;

/// The modifiers a wheel report carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WheelMods {
    pub shift: bool,
    pub alt: bool,
}

/// What one wheel step does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WheelRoute {
    /// Bytes for the app in the pane: mouse reports or arrow keys.
    Pty(Vec<u8>),
    /// Scroll the pane's own view by this many lines (positive: into history).
    Local(i32),
    /// Nothing to do (no lines, or every report out of range).
    None,
}

/// Route `lines` wheel lines in `dir` over the 0-based cell `(col, row)`.
pub fn route_wheel(
    mode: TermMode,
    dir: ScrollDirection,
    lines: u32,
    col: u16,
    row: u16,
    mods: WheelMods,
) -> WheelRoute {
    if lines == 0 {
        return WheelRoute::None;
    }
    let n = usize::try_from(lines).unwrap_or(usize::MAX);
    if mode.intersects(TermMode::MOUSE_MODE) {
        let mut button = match dir {
            ScrollDirection::Up => WHEEL_UP,
            ScrollDirection::Down => WHEEL_DOWN,
        };
        if mods.shift {
            button += SHIFT_BIT;
        }
        if mods.alt {
            button += ALT_BIT;
        }
        return match mouse_report(mode, button, col, row) {
            Some(report) => WheelRoute::Pty(report.repeat(n)),
            None => WheelRoute::None,
        };
    }
    if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        let arrow = key_bytes(dir, "up", "down", mode.contains(TermMode::APP_CURSOR));
        return WheelRoute::Pty(arrow.repeat(n));
    }
    let lines = i32::try_from(lines).unwrap_or(i32::MAX);
    WheelRoute::Local(match dir {
        ScrollDirection::Up => lines,
        ScrollDirection::Down => -lines,
    })
}

/// One mouse report for `button` at the 0-based cell `(col, row)` in the
/// encoding `mode` asks for; `None` when X10 cannot carry the cell.
fn mouse_report(mode: TermMode, button: u8, col: u16, row: u16) -> Option<Vec<u8>> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let (c, r) = (u32::from(col) + 1, u32::from(row) + 1);
        return Some(format!("\x1b[<{button};{c};{r}M").into_bytes());
    }
    let utf8 = mode.contains(TermMode::UTF8_MOUSE);
    let limit = if utf8 { UTF8_LIMIT } else { X10_LIMIT };
    if col >= limit || row >= limit {
        return None;
    }
    let mut out = vec![0x1b, b'[', b'M', 32 + button];
    for pos in [col, row] {
        let code = 32 + 1 + u32::from(pos);
        if utf8 && code >= 0x80 {
            let ch = char::from_u32(code)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        } else {
            out.push(u8::try_from(code).ok()?);
        }
    }
    Some(out)
}

/// The keys a page scroll sends to an app on the alternate screen (it has no
/// history to page through): Page Up or Page Down.
pub fn page_key_bytes(dir: ScrollDirection) -> Vec<u8> {
    key_bytes(dir, "pageup", "pagedown", false)
}

/// What the unmodified key `up` or `down` (by `dir`) sends, as the key path
/// encodes it.
fn key_bytes(dir: ScrollDirection, up: &str, down: &str, app_cursor: bool) -> Vec<u8> {
    let key = match dir {
        ScrollDirection::Up => up,
        ScrollDirection::Down => down,
    };
    encode(&KeyInput::new(key), app_cursor).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ScrollDirection::{Down, Up};

    const NONE: WheelMods = WheelMods {
        shift: false,
        alt: false,
    };

    fn primary() -> TermMode {
        TermMode::default()
    }

    fn with(extra: TermMode) -> TermMode {
        TermMode::default() | extra
    }

    // A plain shell's screen scrolls the pane's own history, up positive.
    #[test]
    fn a_plain_screen_scrolls_locally_and_no_lines_do_nothing() {
        assert_eq!(
            route_wheel(primary(), Up, 3, 0, 0, NONE),
            WheelRoute::Local(3)
        );
        assert_eq!(
            route_wheel(primary(), Down, 2, 0, 0, NONE),
            WheelRoute::Local(-2)
        );
        assert_eq!(route_wheel(primary(), Up, 0, 0, 0, NONE), WheelRoute::None);
        // Modifiers do not change a local scroll.
        let both = WheelMods {
            shift: true,
            alt: true,
        };
        assert_eq!(
            route_wheel(primary(), Up, 1, 0, 0, both),
            WheelRoute::Local(1)
        );
    }

    // The alternate screen with alternate scroll turns each line into an arrow
    // key, in the cursor-key mode the app chose.
    #[test]
    fn the_alternate_screen_gets_one_arrow_per_line() {
        let alt = with(TermMode::ALT_SCREEN);
        assert_eq!(
            route_wheel(alt, Up, 2, 5, 5, NONE),
            WheelRoute::Pty(b"\x1b[A\x1b[A".to_vec())
        );
        assert_eq!(
            route_wheel(alt, Down, 1, 5, 5, NONE),
            WheelRoute::Pty(b"\x1b[B".to_vec())
        );
        let app = alt | TermMode::APP_CURSOR;
        assert_eq!(
            route_wheel(app, Up, 1, 0, 0, NONE),
            WheelRoute::Pty(b"\x1bOA".to_vec())
        );
        assert_eq!(
            route_wheel(app, Down, 3, 0, 0, NONE),
            WheelRoute::Pty(b"\x1bOB\x1bOB\x1bOB".to_vec())
        );
        // Without alternate scroll (DECRST 1007) it falls through to a local
        // scroll, which moves nothing on that screen.
        let off = alt - TermMode::ALTERNATE_SCROLL;
        assert_eq!(route_wheel(off, Up, 2, 0, 0, NONE), WheelRoute::Local(2));
        // Alternate scroll alone (the primary screen) is a local scroll.
        assert_eq!(
            route_wheel(primary(), Up, 2, 0, 0, NONE),
            WheelRoute::Local(2)
        );
    }

    // Mouse reporting wins over everything, in SGR when asked, with the
    // modifier bits on the button.
    #[test]
    fn mouse_reporting_sends_sgr_reports_with_modifier_bits() {
        for bit in [
            TermMode::MOUSE_REPORT_CLICK,
            TermMode::MOUSE_DRAG,
            TermMode::MOUSE_MOTION,
        ] {
            let m = with(bit | TermMode::SGR_MOUSE | TermMode::ALT_SCREEN);
            assert_eq!(
                route_wheel(m, Up, 2, 9, 4, NONE),
                WheelRoute::Pty(b"\x1b[<64;10;5M\x1b[<64;10;5M".to_vec()),
                "{bit:?}"
            );
        }
        let m = with(TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE);
        assert_eq!(
            route_wheel(m, Down, 1, 0, 0, NONE),
            WheelRoute::Pty(b"\x1b[<65;1;1M".to_vec())
        );
        let shift = WheelMods {
            shift: true,
            alt: false,
        };
        let alt = WheelMods {
            shift: false,
            alt: true,
        };
        let both = WheelMods {
            shift: true,
            alt: true,
        };
        let one = |mods| route_wheel(m, Up, 1, 0, 0, mods);
        assert_eq!(one(shift), WheelRoute::Pty(b"\x1b[<68;1;1M".to_vec()));
        assert_eq!(one(alt), WheelRoute::Pty(b"\x1b[<72;1;1M".to_vec()));
        assert_eq!(one(both), WheelRoute::Pty(b"\x1b[<76;1;1M".to_vec()));
        // SGR carries any coordinate.
        assert_eq!(
            route_wheel(m, Up, 1, 999, 300, NONE),
            WheelRoute::Pty(b"\x1b[<64;1000;301M".to_vec())
        );
    }

    // Without SGR the report is X10: three bytes offset by 32, the cell
    // 1-based; a cell past 222 (0-based) cannot be carried and is dropped.
    #[test]
    fn x10_reports_are_bytes_and_a_cell_past_its_range_is_dropped() {
        let m = with(TermMode::MOUSE_REPORT_CLICK);
        assert_eq!(
            route_wheel(m, Up, 1, 0, 0, NONE),
            WheelRoute::Pty(vec![0x1b, b'[', b'M', 32 + 64, 33, 33])
        );
        assert_eq!(
            route_wheel(
                m,
                Down,
                2,
                9,
                4,
                WheelMods {
                    shift: true,
                    alt: false
                }
            ),
            WheelRoute::Pty([0x1b, b'[', b'M', 32 + 69, 42, 37].repeat(2))
        );
        assert_eq!(
            route_wheel(m, Up, 1, 222, 222, NONE),
            WheelRoute::Pty(vec![0x1b, b'[', b'M', 32 + 64, 255, 255])
        );
        assert_eq!(route_wheel(m, Up, 1, 223, 0, NONE), WheelRoute::None);
        assert_eq!(route_wheel(m, Up, 1, 0, 223, NONE), WheelRoute::None);
    }

    // UTF-8 mouse mode encodes a coordinate of 95 or more (0-based) as UTF-8,
    // reaches further than X10, and drops what it cannot carry.
    #[test]
    fn utf8_reports_encode_large_cells_and_drop_past_their_range() {
        let m = with(TermMode::MOUSE_REPORT_CLICK | TermMode::UTF8_MOUSE);
        // Small cells are single bytes, as in X10.
        assert_eq!(
            route_wheel(m, Up, 1, 94, 0, NONE),
            WheelRoute::Pty(vec![0x1b, b'[', b'M', 96, 127, 33])
        );
        // Column 95 is code 128: two UTF-8 bytes.
        assert_eq!(
            route_wheel(m, Up, 1, 95, 300, NONE),
            WheelRoute::Pty(
                [
                    &[0x1b, b'[', b'M', 96][..],
                    "\u{80}".as_bytes(),
                    "\u{14d}".as_bytes()
                ]
                .concat()
            )
        );
        // 2014 is the last cell it carries; 2015 drops the report.
        let last = route_wheel(m, Up, 1, 2014, 0, NONE);
        assert_eq!(
            last,
            WheelRoute::Pty([&[0x1b, b'[', b'M', 96][..], "\u{7ff}".as_bytes(), &[33]].concat())
        );
        assert_eq!(route_wheel(m, Up, 1, 2015, 0, NONE), WheelRoute::None);
        assert_eq!(route_wheel(m, Up, 1, 0, 2015, NONE), WheelRoute::None);
        // SGR wins over UTF-8 when both are on.
        let both = m | TermMode::SGR_MOUSE;
        assert_eq!(
            route_wheel(both, Up, 1, 2015, 0, NONE),
            WheelRoute::Pty(b"\x1b[<64;2016;1M".to_vec())
        );
    }

    #[test]
    fn page_keys_for_the_alternate_screen_are_page_up_and_down() {
        assert_eq!(page_key_bytes(Up), b"\x1b[5~");
        assert_eq!(page_key_bytes(Down), b"\x1b[6~");
    }
}
