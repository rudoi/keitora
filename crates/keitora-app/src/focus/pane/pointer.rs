//! The pane's pointer: selection (drag, double- and triple-click, Alt+drag rectangle,
//! a drag bounded to the viewport), copy, the context menu, and links (hover,
//! underline, tooltip, activation).
//!
//! The element registers window-wide mouse listeners in its paint and forwards every
//! event here ([`TerminalPane::pointer_down`], [`TerminalPane::pointer_move`],
//! [`TerminalPane::pointer_up`]), so a drag keeps going outside the pane. The
//! selection reads the model's rows (archive, history, screen) in absolute rows, so
//! scrolls and output leave it on its text; links read the rows the view shows.
//!
//! **Hover cost.** The link under the pointer is only read again when the cell
//! under it or the model's version changed; a row's links are found once per
//! (row, version, width) and kept; and output or a scroll only marks the hover
//! stale, which the next render resolves once, however many came in before it.

use std::collections::HashMap;
use std::rc::Rc;

use crate::rail::menus::{Emphasis, MenuRow};
use gpui_kit::{
    ClipboardItem, Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Window,
};
use keitora_term::links::{
    activate_terminal_link, link_at_cell, links_at_row, should_activate, CellPos, DragTracker,
    LinkRange, LinkReading, RowLink,
};
use keitora_term::selection::{pointer_at, Pointer, SelectionMode};
use keitora_term::selection_text::ScreenRect;
use keitora_terminal::prompt_chrome::strip_prompt_chrome;

use super::super::links::{PaneLinkOpener, Request};
use super::super::metrics::cell_at;
use super::TerminalPane;

/// The link under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverLink {
    /// The link's text (or an OSC 8 link's URI): what opens, and the tooltip.
    pub text: String,
    pub delimited: bool,
    pub fallbacks: Vec<LinkReading>,
    /// Its cells, first to last (inclusive), to underline.
    pub range: LinkRange,
}

/// The context menu's entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    Copy,
    Paste,
}

/// The model version and grid width a row's links were found for.
type LinksKey = (u64, usize);

/// The pointer's state between events.
#[derive(Default)]
pub struct PointerState {
    /// Whether the press that started this gesture moved more than the slop.
    drag: DragTracker,
    /// A left press on the grid is held.
    left_down: bool,
    /// The view top the held drag's head was last placed under the pointer at.
    drag_top: Option<usize>,
    /// The press landed while the search's highlight showed: its click opens no link.
    on_highlight: bool,
    /// Where the pointer last was, in window pixels.
    pos: Option<Point<Pixels>>,
    hover: Option<HoverLink>,
    /// The cell under the pointer and the model version `hover` was read for.
    hover_key: Option<(Option<(usize, usize)>, u64)>,
    /// Output came in since `hover` was read: the next render reads it again.
    hover_stale: bool,
    /// Each row's links, for the model version and width in the key.
    row_links: (LinksKey, HashMap<usize, Rc<[RowLink]>>),
    /// Rows whose links were looked for (a test reads it).
    #[cfg(test)]
    row_scans: u64,
    /// The context menu's rows when it last opened.
    pub(super) menu: Option<Vec<MenuRow<MenuItem>>>,
}

impl PointerState {
    /// The link under the pointer.
    pub(super) fn hover(&self) -> Option<&HoverLink> {
        self.hover.as_ref()
    }

    /// Drop the hovered link (the text it described moved or went); the next
    /// read looks again.
    pub(super) fn clear_hover(&mut self) {
        self.hover = None;
        self.hover_key = None;
    }
}

/// The selection mode for a press: three clicks select lines, two words, Alt a
/// rectangle, otherwise characters.
pub fn press_mode(click_count: usize, modifiers: Modifiers) -> SelectionMode {
    match click_count {
        n if n >= 3 => SelectionMode::Line,
        2 => SelectionMode::Word,
        _ if modifiers.alt => SelectionMode::Rect,
        _ => SelectionMode::Char,
    }
}

/// The context menu's rows: Copy (with a selection) and Paste (while running).
pub fn menu_rows(has_selection: bool, can_paste: bool) -> Vec<MenuRow<MenuItem>> {
    let entry = |item, label: &str, disabled: Option<&str>| MenuRow::Entry {
        item,
        label: label.into(),
        disabled: disabled.map(Into::into),
        emphasis: Emphasis::Normal,
    };
    vec![
        entry(
            MenuItem::Copy,
            "Copy",
            (!has_selection).then_some("Nothing is selected"),
        ),
        entry(
            MenuItem::Paste,
            "Paste",
            (!can_paste).then_some("The terminal is not running"),
        ),
    ]
}

impl TerminalPane {
    // ── Reads ────────────────────────────────────────────────────────────────

    /// The screen's rectangle in window pixels, and its grid.
    fn screen_rect(&self) -> Option<(ScreenRect, usize, usize)> {
        let (m, origin) = self.metrics?;
        let (cols, rows) = self.model.size();
        let (cols, rows) = (usize::from(cols), usize::from(rows));
        Some((
            ScreenRect {
                left: f32::from(origin.x),
                top: f32::from(origin.y),
                width: m.cell_w * cols as f32,
                height: m.line_h * rows as f32,
            },
            cols,
            rows,
        ))
    }

    fn pointer_for(&self, pos: Point<Pixels>) -> Option<Pointer> {
        let (screen, cols, rows) = self.screen_rect()?;
        Some(pointer_at(
            f32::from(pos.x),
            f32::from(pos.y),
            screen,
            cols,
            rows,
        ))
    }

    /// Whether text is selected (Ctrl+C copies it rather than sending SIGINT).
    pub fn has_selection(&self) -> bool {
        self.selection.has_selection()
    }

    /// The selected cells of each painted row, as `(row, from, to)`.
    pub(crate) fn selection_cells(&self) -> Vec<(usize, usize, usize)> {
        self.selection.visible_row_spans()
    }

    /// The text a copy would take now (CRLF on Windows).
    #[cfg(any(test, feature = "perf"))]
    pub fn selection_text(&self) -> Option<String> {
        self.copy_text()
    }

    /// The selection's text as a copy takes it: CRLF on Windows, prompt
    /// chrome stripped.
    fn copy_text(&self) -> Option<String> {
        self.selection
            .copy_text_with(&self.model, cfg!(windows), |text, eol| {
                strip_prompt_chrome(&text, eol)
            })
    }

    #[cfg(test)]
    pub fn selection_model(&self) -> &keitora_term::selection::SelectionModel {
        &self.selection
    }

    /// The center of cell `(col, row)` in window pixels, once laid out.
    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn cell_center(&self, col: usize, row: usize) -> Option<Point<Pixels>> {
        let (m, origin) = self.metrics?;
        Some(gpui_kit::point(
            origin.x + gpui_kit::px(m.cell_w * (col as f32 + 0.5)),
            origin.y + gpui_kit::px(m.line_h * (row as f32 + 0.5)),
        ))
    }

    /// The link under the pointer.
    #[cfg(any(test, feature = "perf"))]
    pub fn hovered_link(&self) -> Option<&HoverLink> {
        self.pointer.hover()
    }

    /// Rows whose links were looked for so far.
    #[cfg(test)]
    pub fn link_row_scans(&self) -> u64 {
        self.pointer.row_scans
    }

    /// The context menu's rows as `(label, enabled)` when it last opened.
    #[cfg(test)]
    pub fn last_menu(&self) -> Option<Vec<(String, bool)>> {
        self.pointer.menu.as_ref().map(|rows| {
            rows.iter()
                .filter_map(|r| match r {
                    MenuRow::Entry {
                        label, disabled, ..
                    } => Some((label.clone(), disabled.is_none())),
                    _ => None,
                })
                .collect()
        })
    }

    // ── The pointer ──────────────────────────────────────────────────────────

    /// A left press on the grid: a selection starts in the press's mode.
    pub fn pointer_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        if ev.button != MouseButton::Left {
            return;
        }
        let Some(at) = self.pointer_for(ev.position) else {
            return;
        };
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.pointer.drag.mouse_down(x, y);
        self.pointer.left_down = true;
        self.pointer.on_highlight = self.search_highlight_shown();
        self.pointer.pos = Some(ev.position);
        let mode = press_mode(ev.click_count, ev.modifiers);
        self.pointer.drag_top = Some(self.model.view_top());
        self.selection.set_view_top(self.model.view_top());
        self.selection.press(&self.model, at, mode);
        self.changed(cx);
    }

    /// The pointer moved anywhere in the window (`over` is whether it is over the
    /// grid): a held press drags the selection, else the link under it is hovered.
    pub fn pointer_move(&mut self, ev: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        let held = ev.pressed_button == Some(MouseButton::Left);
        if self.pointer.left_down && !held {
            // The release happened somewhere we never heard of.
            self.end_drag();
        }
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.pointer.drag.mouse_move(x, y, held);
        if self.pointer.left_down {
            self.pointer.pos = Some(ev.position);
            self.drag_to_pointer();
            let had_hover = self.pointer.hover.is_some();
            self.pointer.clear_hover();
            if had_hover || self.selection.dragging() {
                self.changed(cx);
            }
            return;
        }
        self.pointer.pos = over.then_some(ev.position);
        self.refresh_hover(cx);
    }

    /// The button came up: the drag ends, and a plain click on a link opens it.
    pub fn pointer_up(&mut self, ev: &MouseUpEvent, over: bool, cx: &mut Context<Self>) {
        if ev.button != MouseButton::Left || !self.pointer.left_down {
            return;
        }
        self.pointer.pos = Some(ev.position);
        self.drag_to_pointer();
        self.end_drag();
        let link = over
            .then(|| self.link_at(ev.position))
            .flatten()
            .filter(|_| {
                should_activate(
                    self.visible,
                    true,
                    self.pointer.drag.dragged(),
                    self.has_selection() || self.pointer.on_highlight,
                )
            });
        if let Some(link) = link {
            self.open_link(&link, cx);
        }
        self.pointer.pos = over.then_some(ev.position);
        self.refresh_hover(cx);
        self.changed(cx);
    }

    fn end_drag(&mut self) {
        self.pointer.left_down = false;
        self.selection.release();
    }

    /// Move the selection's head to the pointer, clamped onto the screen: a drag
    /// past an edge stays bounded to the viewport (no auto-scroll).
    fn drag_to_pointer(&mut self) {
        if !self.selection.dragging() {
            return;
        }
        let Some(at) = self.pointer.pos.and_then(|p| self.pointer_for(p)) else {
            return;
        };
        let top = self.model.view_top();
        self.pointer.drag_top = Some(top);
        self.selection.set_view_top(top);
        self.selection.drag(&self.model, at);
    }

    // ── Output and scrolls ───────────────────────────────────────────────────

    /// Output arrived: the selection stays on its text; a held drag whose view
    /// moved (output scrolled the live tail) carries its head onto the text now
    /// under the pointer; otherwise the link under the pointer is read again at
    /// the next render.
    pub(super) fn after_output(&mut self) {
        if self.pointer.left_down {
            if self.pointer.drag_top != Some(self.model.view_top()) {
                self.drag_to_pointer();
            }
        } else {
            self.pointer.hover_stale = true;
        }
    }

    /// The view moved (the selection already followed): a held drag's head is
    /// carried onto the text now under the pointer, and the link under the
    /// pointer is read again at the next render.
    pub(super) fn after_view_moved(&mut self) {
        self.drag_to_pointer();
        if !self.pointer.left_down {
            self.pointer.hover_stale = true;
        }
    }

    /// Input went out: as in xterm, typing clears the selection.
    pub(super) fn typed(&mut self) {
        self.selection.typed();
    }

    // ── Copy and the context menu ────────────────────────────────────────────

    /// Copy the selection (rejoined, CRLF on Windows, prompt chrome stripped; a
    /// rectangle raw) to the clipboard and clear it; whether anything was copied.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.copy_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.selection.clear();
        self.changed(cx);
        true
    }

    /// The context menu is opening: its rows as things are now.
    pub fn menu_opened(&mut self) -> Vec<MenuRow<MenuItem>> {
        let rows = menu_rows(self.has_selection(), self.input_allowed());
        self.pointer.menu = Some(rows.clone());
        rows
    }

    pub fn menu_pick(&mut self, item: MenuItem, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            MenuItem::Copy => {
                self.copy_selection(cx);
            }
            MenuItem::Paste => self.paste_clipboard(cx),
        }
        window.focus(&self.focus, cx);
    }

    // ── Links ────────────────────────────────────────────────────────────────

    /// The cell under `pos`, as `(col, row)`.
    fn cell_under(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let (m, origin) = self.metrics?;
        let (cols, rows) = self.model.size();
        let (col, row) = cell_at(pos, origin, m, cols, rows)?;
        Some((usize::from(col), usize::from(row)))
    }

    /// `row`'s links at this model version, found once and kept.
    fn row_links(&mut self, row: usize) -> Rc<[RowLink]> {
        let cols = usize::from(self.model.size().0);
        let (key, rows) = &mut self.pointer.row_links;
        if *key != (self.version, cols) {
            *key = (self.version, cols);
            rows.clear();
        }
        if let Some(links) = rows.get(&row) {
            return links.clone();
        }
        #[cfg(test)]
        {
            self.pointer.row_scans += 1;
        }
        keitora_probe_counters::inc(keitora_probe_counters::Counter::LinkRowScan);
        let links: Rc<[RowLink]> = links_at_row(&self.model.viewport(), cols, row).into();
        self.pointer.row_links.1.insert(row, links.clone());
        links
    }

    /// The link under `pos`.
    fn link_at(&mut self, pos: Point<Pixels>) -> Option<HoverLink> {
        let cell = self.cell_under(pos)?;
        self.link_at_cell(cell)
    }

    /// The link on cell `(col, row)`: an OSC 8 hyperlink on the cell, else a web or
    /// file link on the logical line the cell's row belongs to.
    fn link_at_cell(&mut self, (col, row): (usize, usize)) -> Option<HoverLink> {
        if let Some((uri, from, to)) = self.model.hyperlink_at(row, col) {
            return Some(HoverLink {
                text: uri,
                delimited: false,
                fallbacks: Vec::new(),
                range: LinkRange {
                    start: CellPos { x: from, y: row },
                    end: CellPos { x: to, y: row },
                },
            });
        }
        let links = self.row_links(row);
        let l = link_at_cell(&links, CellPos { x: col, y: row })?;
        Some(HoverLink {
            text: l.text.clone(),
            delimited: l.delimited,
            fallbacks: l.fallbacks.clone(),
            range: l.range,
        })
    }

    /// Re-read the link under the pointer; redraw when it changed.
    fn refresh_hover(&mut self, cx: &mut Context<Self>) {
        if self.resolve_hover() {
            self.changed(cx);
        }
    }

    /// Re-read the link under the pointer unless neither the cell under it nor the
    /// model changed since the last read; whether the link changed.
    pub(super) fn resolve_hover(&mut self) -> bool {
        self.pointer.hover_stale = false;
        let cell = if self.visible {
            self.pointer.pos.and_then(|p| self.cell_under(p))
        } else {
            None
        };
        let key = (cell, self.version);
        if self.pointer.hover_key == Some(key) {
            return false;
        }
        self.pointer.hover_key = Some(key);
        let hover = cell.and_then(|c| self.link_at_cell(c));
        if hover == self.pointer.hover {
            return false;
        }
        self.pointer.hover = hover;
        true
    }

    /// The next render re-reads the link under the pointer: output came in.
    pub(super) fn hover_stale(&self) -> bool {
        self.pointer.hover_stale
    }

    /// Open `link` through the run's opener; a failure toasts.
    fn open_link(&mut self, link: &HoverLink, cx: &mut Context<Self>) {
        let opener = PaneLinkOpener::new(&self.links, self.cwd.as_deref());
        let result = activate_terminal_link(&link.text, link.delimited, &link.fallbacks, &opener);
        // Only a real run collects requests (`boot::link_opener`); tests never get here.
        for req in opener.take() {
            match req {
                Request::Url(url) => cx.open_url(&url),
                Request::File(path) => cx.open_with_system(&path),
            }
        }
        if let Err(message) = result {
            crate::toast::error(cx, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_and_alt_pick_the_selection_mode() {
        let none = Modifiers::default();
        let alt = Modifiers { alt: true, ..none };
        assert_eq!(press_mode(1, none), SelectionMode::Char);
        assert_eq!(press_mode(1, alt), SelectionMode::Rect);
        assert_eq!(press_mode(2, alt), SelectionMode::Word);
        assert_eq!(press_mode(3, none), SelectionMode::Line);
        assert_eq!(press_mode(4, none), SelectionMode::Line);
    }

    #[test]
    fn the_menu_enables_copy_with_a_selection_and_paste_while_running() {
        let enabled = |rows: Vec<MenuRow<MenuItem>>| -> Vec<bool> {
            rows.iter()
                .map(|r| matches!(r, MenuRow::Entry { disabled: None, .. }))
                .collect()
        };
        assert_eq!(enabled(menu_rows(true, true)), [true, true]);
        assert_eq!(enabled(menu_rows(false, true)), [false, true]);
        assert_eq!(enabled(menu_rows(true, false)), [true, false]);
        assert_eq!(
            menu_rows(false, false)
                .iter()
                .filter_map(|r| r.item())
                .collect::<Vec<_>>(),
            [MenuItem::Copy, MenuItem::Paste]
        );
    }
}
