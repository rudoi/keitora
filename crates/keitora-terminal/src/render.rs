//! UI-free helpers the GPUI pane uses: how many cells fit, how a row splits into
//! styled text spans and background spans, and which path a key-down takes.
//! Kept here so they are unit-tested without GPUI.

use crate::keys::{encode, KeyInput};
use crate::model::{CellSnap, CellStyle, Rgb};

/// Columns and rows that fit `width`×`height` pixels with `cell_w`×`line_h`
/// cells; at least 1×1, and 1×1 for degenerate metrics.
pub fn grid_size(width: f32, height: f32, cell_w: f32, line_h: f32) -> (u16, u16) {
    let fit = |space: f32, cell: f32| -> u16 {
        if !cell.is_finite() || cell <= 0.0 || !space.is_finite() || space <= 0.0 {
            return 1;
        }
        let n = (space / cell).floor();
        if n >= f32::from(u16::MAX) {
            u16::MAX
        } else {
            (n as u16).max(1)
        }
    };
    (fit(width, cell_w), fit(height, line_h))
}

/// A stretch of a row's text with one foreground colour and style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSpan {
    /// Length in UTF-8 bytes.
    pub len: usize,
    pub fg: Rgb,
    pub style: CellStyle,
}

/// What a cell contributes to the row's text: one character per cell, so the
/// shaped line stays on the grid. A wide character's spacer becomes a space
/// (the glyph overhangs it); NUL and control characters become spaces.
fn cell_char(cell: &CellSnap) -> char {
    if cell.spacer || cell.ch == '\0' || cell.ch.is_control() {
        ' '
    } else {
        cell.ch
    }
}

/// The row's text and its spans, grouping neighbouring cells with the same
/// foreground and style. Trailing cells that would paint nothing (a blank with
/// no underline or strikeout) are left out.
pub fn row_text_runs(cells: &[CellSnap]) -> (String, Vec<TextSpan>) {
    let end = cells
        .iter()
        .rposition(|c| cell_char(c) != ' ' || c.style.underline || c.style.strikeout)
        .map_or(0, |i| i + 1);
    let mut text = String::with_capacity(end);
    let mut spans: Vec<TextSpan> = Vec::new();
    for cell in &cells[..end] {
        let ch = cell_char(cell);
        let len = ch.len_utf8();
        text.push(ch);
        match spans.last_mut() {
            Some(last) if last.fg == cell.fg && last.style == cell.style => last.len += len,
            _ => spans.push(TextSpan {
                len,
                fg: cell.fg,
                style: cell.style,
            }),
        }
    }
    (text, spans)
}

/// FNV-1a over 64 bits: a fast, dependency-free hasher for cache keys (not
/// for anything adversarial).
#[derive(Debug, Clone, Copy)]
pub struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl std::hash::Hasher for Fnv64 {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// What a row's shaped line depends on, hashed: each cell's character,
/// foreground, style and wide flags (not its background, which is painted
/// apart from the text).
pub fn row_key(cells: &[CellSnap]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = Fnv64::default();
    for c in cells {
        let CellStyle {
            bold,
            italic,
            underline,
            strikeout,
        } = c.style;
        (
            c.ch, c.fg, bold, italic, underline, strikeout, c.wide, c.spacer,
        )
            .hash(&mut h);
    }
    h.finish()
}

/// Two keys folded into one (a row's, and its frame's).
pub fn mix_keys(a: u64, b: u64) -> u64 {
    use std::hash::Hasher;
    let mut h = Fnv64::default();
    h.write_u64(a);
    h.write_u64(b);
    h.finish()
}

/// Background spans that differ from `default`, as `(first column, length,
/// colour)`.
pub fn bg_spans(cells: &[CellSnap], default: Rgb) -> Vec<(usize, usize, Rgb)> {
    let mut out: Vec<(usize, usize, Rgb)> = Vec::new();
    for (col, cell) in cells.iter().enumerate() {
        if cell.bg == default {
            continue;
        }
        match out.last_mut() {
            Some((start, len, bg)) if *bg == cell.bg && *start + *len == col => *len += 1,
            _ => out.push((col, 1, cell.bg)),
        }
    }
    out
}

/// Which path a key-down takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRoute {
    /// Typed text: leave it to the platform's character input (on Windows the
    /// `WM_CHAR` that follows, or the IME), which reaches the input handler.
    /// Sending it from the key-down too would type it twice.
    Text,
    /// Send these bytes now.
    Encoded(Vec<u8>),
    /// Nothing to send (a bare modifier, an unknown chord).
    Unhandled,
}

/// Route a key-down. `prefer_character_input` is the platform's hint that the
/// modifiers are part of the character (AltGr on Windows).
pub fn route_key(k: &KeyInput, prefer_character_input: bool, app_cursor: bool) -> KeyRoute {
    let types_text = k
        .key_char
        .as_deref()
        .is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control));
    if prefer_character_input || (types_text && !k.ctrl && !k.alt) {
        return KeyRoute::Text;
    }
    match encode(k, app_cursor) {
        Some(bytes) => KeyRoute::Encoded(bytes),
        None => KeyRoute::Unhandled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FG: Rgb = Rgb::new(200, 200, 200);
    const BG: Rgb = Rgb::new(10, 10, 10);
    const RED: Rgb = Rgb::new(200, 0, 0);

    fn cell(ch: char) -> CellSnap {
        CellSnap {
            ch,
            fg: FG,
            bg: BG,
            style: CellStyle::default(),
            wide: false,
            spacer: false,
        }
    }

    #[test]
    fn grid_size_floors_and_clamps() {
        assert_eq!(grid_size(800.0, 480.0, 8.0, 20.0), (100, 24));
        assert_eq!(grid_size(807.9, 499.0, 8.0, 20.0), (100, 24));
        assert_eq!(grid_size(3.0, 3.0, 8.0, 20.0), (1, 1));
        assert_eq!(grid_size(-5.0, f32::NAN, 8.0, 20.0), (1, 1));
        assert_eq!(grid_size(800.0, 480.0, 0.0, f32::NAN), (1, 1));
        assert_eq!(grid_size(1e9, 1e9, 1.0, 1.0), (u16::MAX, u16::MAX));
    }

    #[test]
    fn row_runs_group_by_style_and_trim_blank_tail() {
        let mut cells: Vec<CellSnap> = "ab cd   ".chars().map(cell).collect();
        cells[3].fg = RED;
        cells[4].fg = RED;
        let (text, spans) = row_text_runs(&cells);
        assert_eq!(text, "ab cd");
        assert_eq!(
            spans,
            vec![
                TextSpan {
                    len: 3,
                    fg: FG,
                    style: CellStyle::default()
                },
                TextSpan {
                    len: 2,
                    fg: RED,
                    style: CellStyle::default()
                },
            ]
        );
    }

    #[test]
    fn row_runs_keep_an_underlined_blank_and_count_utf8_bytes() {
        let mut cells: Vec<CellSnap> = vec![cell('é'), cell(' '), cell(' ')];
        cells[1].style.underline = true;
        let (text, spans) = row_text_runs(&cells);
        assert_eq!(text, "é ");
        assert_eq!(spans.iter().map(|s| s.len).sum::<usize>(), text.len());
        assert_eq!(spans.len(), 2);
    }

    #[test]
    fn row_runs_give_every_cell_one_char() {
        let mut cells = vec![cell('中'), cell(' '), cell('\0'), cell('x')];
        cells[0].wide = true;
        cells[1].spacer = true;
        let (text, _) = row_text_runs(&cells);
        assert_eq!(text.chars().count(), cells.len());
        assert_eq!(text, "中  x");
        assert_eq!(row_text_runs(&[cell(' '), cell('\0')]).0, "");
    }

    #[test]
    fn row_keys_cover_what_shaping_reads_and_not_the_background() {
        let base: Vec<CellSnap> = "ab".chars().map(cell).collect();
        let key = row_key(&base);
        assert_eq!(key, row_key(&base.clone()));
        let mut bg = base.clone();
        bg[0].bg = RED;
        assert_eq!(row_key(&bg), key, "the background is painted apart");
        let changed = |f: &dyn Fn(&mut CellSnap)| {
            let mut cells = base.clone();
            f(&mut cells[1]);
            row_key(&cells)
        };
        for (i, k) in [
            changed(&|c| c.ch = 'c'),
            changed(&|c| c.fg = RED),
            changed(&|c| c.style.bold = true),
            changed(&|c| c.style.italic = true),
            changed(&|c| c.style.underline = true),
            changed(&|c| c.style.strikeout = true),
            changed(&|c| c.wide = true),
            changed(&|c| c.spacer = true),
        ]
        .iter()
        .enumerate()
        {
            assert_ne!(*k, key, "variant {i}");
        }
        assert_ne!(mix_keys(key, 1), mix_keys(key, 2));
        assert_ne!(mix_keys(1, key), mix_keys(key, 1));
    }

    #[test]
    fn bg_spans_merge_neighbours_only() {
        let mut cells: Vec<CellSnap> = "abcdef".chars().map(cell).collect();
        cells[1].bg = RED;
        cells[2].bg = RED;
        cells[4].bg = RED;
        assert_eq!(bg_spans(&cells, BG), vec![(1, 2, RED), (4, 1, RED)]);
        assert!(bg_spans(&cells[..1], BG).is_empty());
    }

    #[test]
    fn keys_route_text_to_char_input_and_the_rest_to_the_encoder() {
        // Plain and shifted letters, and space, arrive as characters.
        assert_eq!(
            route_key(&KeyInput::char('a'), false, false),
            KeyRoute::Text
        );
        assert_eq!(
            route_key(&KeyInput::char('A'), false, false),
            KeyRoute::Text
        );
        let mut space = KeyInput::new("space");
        space.key_char = Some(" ".into());
        assert_eq!(route_key(&space, false, false), KeyRoute::Text);
        // Ctrl and Alt chords are encoded here.
        assert_eq!(
            route_key(&KeyInput::char('c').ctrl(), false, false),
            KeyRoute::Encoded(vec![0x03])
        );
        assert_eq!(
            route_key(&KeyInput::char('x').alt(), false, false),
            KeyRoute::Encoded(vec![0x1b, b'x'])
        );
        // Named keys have no key_char on Windows.
        assert_eq!(
            route_key(&KeyInput::new("enter"), false, false),
            KeyRoute::Encoded(b"\r".to_vec())
        );
        assert_eq!(
            route_key(&KeyInput::new("up"), false, true),
            KeyRoute::Encoded(b"\x1bOA".to_vec())
        );
        // AltGr characters stay with character input.
        assert_eq!(
            route_key(&KeyInput::char('@').ctrl().alt(), true, false),
            KeyRoute::Text
        );
        // A chord the encoder has no bytes for is left to the app.
        assert_eq!(
            route_key(&KeyInput::char('1').ctrl(), false, false),
            KeyRoute::Unhandled
        );
        assert_eq!(
            route_key(&KeyInput::new("shift"), false, false),
            KeyRoute::Unhandled
        );
    }
}
