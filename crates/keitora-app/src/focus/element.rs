//! The terminal element: paints a pane's grid snapshot (background spans as quads, one
//! shaped line per row with a run per style, the cursor and an IME composition), and
//! reports the grid that fits its bounds back to the pane, which sizes the terminal.
//!
//! Shaping is the expensive part, so shaped rows are cached per pane ([`LineCache`]),
//! keyed by the row's content key (hashed once, when the snapshot built the row) mixed
//! with the frame's key (the font size, the cell width and the theme, hashed once per
//! frame). A frame that changes one row shapes one row; a row's text and runs are only
//! built when its shape is not cached. The focused cursor's glyph is cached the same way.
//!
//! The selection is painted as quads under the glyphs, and the hovered link as an
//! underline over them. The element's hitbox carries the pointer cursor (a pointing
//! hand over a link) and its window-wide mouse listeners hand every press, move and
//! release to the pane, so a drag carries on outside it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use gpui_kit::{
    fill, point, px, rgb, size, App, Bounds, ContentMask, CursorStyle, DispatchPhase, Element,
    ElementId, ElementInputHandler, Entity, FocusHandle, Font, FontStyle, FontWeight,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ShapedLine, StrikethroughStyle, Style, TextAlign,
    TextRun, UnderlineStyle, Window,
};
use keitora_terminal::model::{CellStyle, GridSnapshot, Rgb};
use keitora_terminal::render::{bg_spans, mix_keys, row_text_runs, Fnv64};
use keitora_terminal::terminal_links::LinkRange;
use keitora_terminal::themes::Rgba;

use super::metrics::{Metrics, MetricsSource};
use super::pane::TerminalPane;

/// Shaped rows by key. Rows used in a frame are kept for the next one; the rest are
/// dropped when the frame finishes, so the cache never holds more than about a screen.
#[derive(Debug)]
pub struct LineCache<V> {
    live: HashMap<u64, V>,
    next: HashMap<u64, V>,
    hits: u64,
    misses: u64,
}

impl<V> Default for LineCache<V> {
    fn default() -> Self {
        LineCache {
            live: HashMap::new(),
            next: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }
}

impl<V: Clone> LineCache<V> {
    /// The value for `key`, from the last frame or this one, or else `make()`.
    pub fn get_or_insert_with(&mut self, key: u64, make: impl FnOnce() -> V) -> V {
        if let Some(v) = self.next.get(&key) {
            self.hits += 1;
            return v.clone();
        }
        let v = match self.live.remove(&key) {
            Some(v) => {
                self.hits += 1;
                v
            }
            None => {
                self.misses += 1;
                make()
            }
        };
        self.next.insert(key, v.clone());
        v
    }

    /// The frame is done: keep what it used, drop the rest.
    pub fn finish_frame(&mut self) {
        self.live = std::mem::take(&mut self.next);
    }

    /// Lookups served from the cache, and the ones that had to make a value.
    #[cfg(test)]
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }

    /// Values made so far: the rows a prepaint shaped are the change across it.
    #[cfg(any(test, feature = "perf"))]
    pub fn misses(&self) -> u64 {
        self.misses
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.live.len()
    }
}

/// What every shaped line of a frame depends on besides its row: the font size, the
/// cell width (the shaper forces every glyph to it) and the theme.
pub fn frame_key(font_size: f32, cell_w: f32, theme: &str) -> u64 {
    let mut h = Fnv64::default();
    font_size.to_bits().hash(&mut h);
    cell_w.to_bits().hash(&mut h);
    theme.hash(&mut h);
    h.finish()
}

/// The focused cursor's glyph: its character and style, kept apart from rows.
pub fn cursor_key(ch: char, style: CellStyle) -> u64 {
    let mut h = Fnv64::default();
    let CellStyle {
        bold,
        italic,
        underline,
        strikeout,
    } = style;
    ("cursor", ch, bold, italic, underline, strikeout).hash(&mut h);
    h.finish()
}

pub fn color(c: Rgb) -> Hsla {
    rgb((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)).into()
}

/// A colour with its alpha (the theme's selection).
pub fn color_alpha(c: Rgba) -> Hsla {
    color(c.rgb).opacity(c.alpha)
}

/// The cells of `range` on each row it spans, as `(row, from, to)` with `to`
/// exclusive, over a `cols`-wide grid.
pub fn range_rows(range: LinkRange, cols: usize) -> Vec<(usize, usize, usize)> {
    (range.start.y..=range.end.y)
        .filter_map(|y| {
            let from = if y == range.start.y { range.start.x } else { 0 };
            let to = if y == range.end.y {
                range.end.x + 1
            } else {
                cols
            };
            let to = to.min(cols);
            (from < to).then_some((y, from, to))
        })
        .collect()
}

fn styled_font(base: &Font, style: CellStyle) -> Font {
    let mut f = base.clone();
    if style.bold {
        f.weight = FontWeight::BOLD;
    }
    if style.italic {
        f.style = FontStyle::Italic;
    }
    f
}

fn run(len: usize, font: Font, fg: Hsla, style: CellStyle) -> TextRun {
    TextRun {
        len,
        font,
        color: fg,
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(fg),
            wavy: false,
        }),
        strikethrough: style.strikeout.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(fg),
        }),
    }
}

/// The colours the element paints with besides the cells' own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneColors {
    pub background: Rgb,
    pub foreground: Rgb,
    pub cursor: Rgb,
    pub cursor_accent: Rgb,
    pub selection: Rgba,
}

/// Paints one pane's grid.
pub struct TerminalElement {
    pub view: Entity<TerminalPane>,
    pub snap: Rc<GridSnapshot>,
    pub focus: FocusHandle,
    pub font: Font,
    pub font_size: f32,
    pub metrics: MetricsSource,
    pub colors: PaneColors,
    pub theme: &'static str,
    /// Shaped lines by key; `None` for a row that paints no text.
    pub lines: Rc<RefCell<LineCache<Option<ShapedLine>>>>,
    pub marked: Option<String>,
    /// Stamp when this paint reaches the screen, as model version `n` (the typing
    /// latency run).
    pub stamp: Option<u64>,
    /// When the pane's render began, for a stamped paint's frame trace.
    #[cfg(any(test, feature = "perf"))]
    pub rendered_at: Option<std::time::Instant>,
    /// The selected cells of each row, as `(row, from, to)`.
    pub selection: Vec<(usize, usize, usize)>,
    /// The hovered link's cells: underlined, with a pointing-hand cursor.
    pub link: Option<LinkRange>,
}

pub struct Prepainted {
    line_h: Pixels,
    lines: Vec<(Point, ShapedLine)>,
    bgs: Vec<(Bounds<Pixels>, Hsla)>,
    cursor: Option<(Bounds<Pixels>, bool)>,
    /// The glyph under a focused (filled) cursor, in the accent colour.
    cursor_glyph: Option<(Point, ShapedLine)>,
    marked: Option<(Point, ShapedLine)>,
    selection: Vec<Bounds<Pixels>>,
    underline: Vec<Bounds<Pixels>>,
    hitbox: Hitbox,
    /// A stamped paint's trace so far (through its prepaint).
    #[cfg(any(test, feature = "perf"))]
    trace: Option<PaintTrace>,
}

/// A stamped paint's trace through its prepaint (the frame trace; the pane adds
/// when its paint ended and its `Present` returned).
#[cfg(any(test, feature = "perf"))]
#[derive(Debug, Clone, Copy)]
pub struct PaintTrace {
    pub version: u64,
    pub render: std::time::Instant,
    pub prepaint_start: std::time::Instant,
    pub prepaint_end: std::time::Instant,
    /// Rows the prepaint shaped (line-cache misses).
    pub shaped: u64,
}

type Point = gpui_kit::Point<Pixels>;

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui_kit::relative(1.).into();
        style.size.height = gpui_kit::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        keitora_probe_counters::zone!("keitora.prepaint");
        #[cfg(any(test, feature = "perf"))]
        let traced = self.stamp.zip(self.rendered_at).map(|(v, r)| {
            (
                v,
                r,
                std::time::Instant::now(),
                self.lines.borrow().misses(),
            )
        });
        let ts = window.text_system().clone();
        let font_size = px(self.font_size);
        let m: Metrics = self.metrics.metrics(self.font_size, || {
            let id = ts.resolve_font(&self.font);
            ts.em_advance(id, font_size).ok().map(f32::from)
        });
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (cols, rows) = m.grid(w, h);
        let shown = w > 0.0 && h > 0.0;
        let origin = bounds.origin;
        let again = self.view.update(cx, |p, cx| {
            p.layout_measured(m, (cols, rows), shown, origin, cx)
        });
        if again {
            window.request_animation_frame();
        }

        let (cell_w, line_h) = (px(m.cell_w), px(m.line_h));
        let at = |row: usize, col: usize| {
            point(
                origin.x + cell_w * col as f32,
                origin.y + line_h * row as f32,
            )
        };
        let frame = frame_key(self.font_size, m.cell_w, self.theme);
        let mut cache = self.lines.borrow_mut();
        let mut lines = Vec::with_capacity(self.snap.rows.len());
        let mut bgs = Vec::new();
        #[cfg(test)]
        let mut painted = Vec::new();
        for (r, cells) in self.snap.rows.iter().enumerate() {
            for (c0, len, bg) in bg_spans(cells, self.colors.background) {
                bgs.push((
                    Bounds::new(at(r, c0), size(cell_w * len as f32, line_h)),
                    color(bg),
                ));
            }
            #[cfg(test)]
            {
                let (text, _) = row_text_runs(cells);
                if !text.is_empty() {
                    painted.push((r, text.trim_end().to_string()));
                }
            }
            let row = self.snap.keys.get(r).copied().unwrap_or_default();
            let font = &self.font;
            // The text and runs are only built when the shape is not cached.
            let shaped = cache.get_or_insert_with(mix_keys(row, frame), || {
                keitora_probe_counters::inc(keitora_probe_counters::Counter::RowsRebuilt);
                let (text, spans) = row_text_runs(cells);
                (!text.is_empty()).then(|| {
                    let runs: Vec<TextRun> = spans
                        .iter()
                        .map(|s| run(s.len, styled_font(font, s.style), color(s.fg), s.style))
                        .collect();
                    ts.shape_line(text.into(), font_size, &runs, Some(cell_w))
                })
            });
            if let Some(shaped) = shaped {
                lines.push((at(r, 0), shaped));
            }
        }
        #[cfg(test)]
        self.view.update(cx, |p, _| p.record_painted(painted));

        let focused = self.focus.is_focused(window);
        let cur = self.snap.cursor;
        let under = self
            .snap
            .rows
            .get(cur.row)
            .and_then(|r| r.get(cur.col))
            .copied();
        let cursor = cur.visible.then(|| {
            (
                Bounds::new(at(cur.row, cur.col), size(cell_w, line_h)),
                focused,
            )
        });
        let cursor_glyph = match (cursor, under) {
            (Some((_, true)), Some(cell)) if !cell.ch.is_whitespace() && cell.ch != '\0' => {
                let style = cell.style;
                let key = mix_keys(cursor_key(cell.ch, style), frame);
                let shaped = cache.get_or_insert_with(key, || {
                    let text: String = cell.ch.to_string();
                    let r = run(
                        text.len(),
                        styled_font(&self.font, style),
                        color(self.colors.cursor_accent),
                        style,
                    );
                    Some(ts.shape_line(text.into(), font_size, &[r], Some(cell_w)))
                });
                shaped.map(|s| (at(cur.row, cur.col), s))
            }
            _ => None,
        };
        cache.finish_frame();
        drop(cache);
        let marked = self.marked.as_ref().map(|m| {
            let fg = color(self.colors.foreground);
            let mut r = run(m.len(), self.font.clone(), fg, CellStyle::default());
            r.background_color = Some(color(self.colors.background));
            r.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(fg),
                wavy: false,
            });
            (
                at(cur.row, cur.col),
                ts.shape_line(m.clone().into(), font_size, &[r], None),
            )
        });
        let cols = self.snap.cols;
        let span = |row: usize, from: usize, to: usize, top: Pixels, h: Pixels| {
            let o = at(row, from);
            Bounds::new(point(o.x, o.y + top), size(cell_w * (to - from) as f32, h))
        };
        let selection = self
            .selection
            .iter()
            .map(|&(r, a, b)| span(r, a, b.min(cols), px(0.), line_h))
            .collect();
        let underline = self.link.map_or_else(Vec::new, |range| {
            range_rows(range, cols)
                .into_iter()
                .map(|(r, a, b)| span(r, a, b, line_h - px(2.), px(1.)))
                .collect()
        });
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        #[cfg(any(test, feature = "perf"))]
        let trace = traced.map(|(version, render, prepaint_start, misses)| PaintTrace {
            version,
            render,
            prepaint_start,
            prepaint_end: std::time::Instant::now(),
            shaped: self.lines.borrow().misses() - misses,
        });
        Prepainted {
            line_h,
            lines,
            bgs,
            cursor,
            cursor_glyph,
            marked,
            selection,
            underline,
            hitbox,
            #[cfg(any(test, feature = "perf"))]
            trace,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        pp: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        keitora_probe_counters::zone!("keitora.paint");
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, color(self.colors.background)));
            for (b, c) in pp.bgs.drain(..) {
                window.paint_quad(fill(b, c));
            }
            // The selection sits under the glyphs, as xterm's does.
            let sel = color_alpha(self.colors.selection);
            for b in pp.selection.drain(..) {
                window.paint_quad(fill(b, sel));
            }
            keitora_probe_counters::inc_by(
                keitora_probe_counters::Counter::RowsPainted,
                pp.lines.len() as u64,
            );
            let mut glyphs = 0;
            for (origin, line) in &pp.lines {
                glyphs += line.len() as u64;
                let _ = line.paint(*origin, pp.line_h, TextAlign::Left, None, window, cx);
            }
            keitora_probe_counters::inc_by(keitora_probe_counters::Counter::GlyphsPainted, glyphs);
            let fg = color(self.colors.foreground);
            for b in pp.underline.drain(..) {
                window.paint_quad(fill(b, fg));
            }
            match pp.cursor {
                // Focused: a filled block with the glyph redrawn in the accent colour.
                Some((b, true)) => {
                    window.paint_quad(fill(b, color(self.colors.cursor)));
                    if let Some((origin, glyph)) = &pp.cursor_glyph {
                        let _ = glyph.paint(*origin, pp.line_h, TextAlign::Left, None, window, cx);
                    }
                }
                // Unfocused: an outline, as xterm draws it.
                Some((b, false)) => {
                    window.paint_quad(gpui_kit::outline(
                        b,
                        color(self.colors.cursor),
                        gpui_kit::BorderStyle::Solid,
                    ));
                }
                None => {}
            }
            if let Some((origin, line)) = &pp.marked {
                let _ = line.paint(*origin, pp.line_h, TextAlign::Left, None, window, cx);
            }
        });
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let cursor = if self.link.is_some() {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        };
        window.set_cursor_style(cursor, &pp.hitbox);
        self.listen(&pp.hitbox, window);
        #[cfg(any(test, feature = "perf"))]
        if let Some(trace) = pp.trace {
            let paint_end = std::time::Instant::now();
            // Effects flush when the draw's outer update ends, after `Present`
            // returned: the first moment the frame is the platform's.
            let view = self.view.downgrade();
            cx.defer(move |cx| {
                let presented = std::time::Instant::now();
                let _ = view.update(cx, |p, _| p.on_drawn(trace, paint_end, presented));
            });
        }
        if let Some(version) = self.stamp {
            // Next-frame callbacks run when the platform asks for the frame after this
            // one, i.e. once this frame has been presented.
            let view = self.view.downgrade();
            window.on_next_frame(move |_, cx| {
                let t = std::time::Instant::now();
                let _ = view.update(cx, |p, _| p.on_painted(version, t));
            });
        }
    }
}

impl TerminalElement {
    /// Hand the pane every press on the grid, and every move and release anywhere
    /// in the window (a drag carries on outside the pane).
    fn listen(&self, hitbox: &Hitbox, window: &mut Window) {
        let (view, hb) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                view.update(cx, |p, cx| p.pointer_down(e, cx));
            }
        });
        let (view, hb) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let over = hb.is_hovered(window);
                view.update(cx, |p, cx| p.pointer_move(e, over, cx));
            }
        });
        let (view, hb) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let over = hb.is_hovered(window);
                view.update(cx, |p, cx| p.pointer_up(e, over, cx));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_terminal::terminal_links::CellPos;

    #[test]
    fn a_link_range_underlines_each_row_it_spans() {
        let r = |sx, sy, ex, ey| LinkRange {
            start: CellPos { x: sx, y: sy },
            end: CellPos { x: ex, y: ey },
        };
        assert_eq!(range_rows(r(2, 1, 5, 1), 10), [(1, 2, 6)]);
        assert_eq!(
            range_rows(r(7, 0, 1, 2), 10),
            [(0, 7, 10), (1, 0, 10), (2, 0, 2)]
        );
        // A range past the last column is clipped to the grid.
        assert_eq!(range_rows(r(8, 0, 12, 0), 10), [(0, 8, 10)]);
    }

    #[test]
    fn the_cache_keeps_what_a_frame_used() {
        let mut c: LineCache<String> = LineCache::default();
        let made = std::cell::Cell::new(0);
        let get = |c: &mut LineCache<String>, k: u64| {
            c.get_or_insert_with(k, || {
                made.set(made.get() + 1);
                format!("v{k}")
            })
        };
        assert_eq!(get(&mut c, 1), "v1");
        assert_eq!(get(&mut c, 1), "v1", "a repeated row in one frame");
        get(&mut c, 2);
        c.finish_frame();
        assert_eq!(c.len(), 2);
        // Next frame: row 1 unchanged, row 2 replaced by row 3.
        get(&mut c, 1);
        get(&mut c, 3);
        c.finish_frame();
        assert_eq!(c.len(), 2);
        get(&mut c, 2);
        c.finish_frame();
        assert_eq!(made.get(), 4, "1, 2, 3, then 2 again after it was dropped");
        assert_eq!(c.stats(), (2, 4));
    }

    #[test]
    fn the_frame_key_covers_size_width_and_theme() {
        let base = frame_key(13.0, 7.8, "dark");
        assert_eq!(base, frame_key(13.0, 7.8, "dark"));
        for (i, k) in [
            frame_key(14.0, 7.8, "dark"),
            frame_key(13.0, 8.4, "dark"),
            frame_key(13.0, 7.8, "light"),
        ]
        .iter()
        .enumerate()
        {
            assert_ne!(*k, base, "variant {i}");
        }
        // A row's key under two frames gives two lines.
        assert_ne!(mix_keys(7, base), mix_keys(7, frame_key(14.0, 7.8, "dark")));
    }

    #[test]
    fn the_cursor_key_covers_its_glyph_and_style() {
        let plain = CellStyle::default();
        let bold = CellStyle {
            bold: true,
            ..plain
        };
        let base = cursor_key('a', plain);
        assert_eq!(base, cursor_key('a', plain));
        assert_ne!(base, cursor_key('b', plain));
        assert_ne!(base, cursor_key('a', bold));
    }

    /// Every keystroke-path zone, once, in the file the profiling notes name. Without a
    /// profiler this pins the zone names the notes list.
    #[test]
    fn zone_names_match_the_documented_set() {
        const PANE: &str = include_str!("pane.rs");
        const ELEMENT: &str = include_str!("element.rs");
        const PRESENT: &str = include_str!("../present.rs");
        const STREAM: &str = include_str!("../../../keitora-stream/src/stream.rs");
        let zones: [(&str, &str); 8] = [
            ("keitora.key_down", PANE),
            ("keitora.send_input", PANE),
            ("keitora.stream_write", STREAM),
            ("keitora.service", PANE),
            ("keitora.stream_pump", STREAM),
            ("keitora.prepaint", ELEMENT),
            ("keitora.paint", ELEMENT),
            ("keitora.present", PRESENT),
        ];
        for (name, source) in zones {
            // Built at run time so this test's own text never matches.
            // The source text is the whole file on every OS, so a zone in Windows-only
            // code (the eager present) is still counted once.
            let call = format!("zone!(\"{name}\")");
            assert_eq!(source.matches(&call).count(), 1, "{name}");
        }
    }
}
