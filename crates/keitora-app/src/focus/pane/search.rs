//! The pane's find-in-history bar (`TerminalSearch.tsx`).
//!
//! The bar searches the pane's own rows (the archive, the model's history and the
//! screen, as logical lines: [`SearchLines`], debounced by [`SEARCH_DEBOUNCE`]),
//! finds the hits with `historySearch`, scrolls the view to the current one, and
//! selects exactly the cells the hit covers (across a wrap too). The highlight is a
//! real selection, so Ctrl+C copies it, and a click on a link while it shows does
//! not open the link.
//!
//! - **Keys.** Enter or Up goes to an older hit, Shift+Enter or Down to a newer one,
//!   Esc closes. The field is gpui-component's `Input`, which takes Up, Down and Esc
//!   itself, so those are bound again in the more specific `"TerminalSearch > Input"`.
//! - **Output while open** makes the lines stale: the next step reads them again and
//!   finds the current hit again (`reanchorIndex`).
//! - **Past the oldest hit** an older step asks for the next chunk of history above
//!   the archive (when the server has more) and stays put; once the chunk lands, the
//!   next step reads the lines again and goes on into it.
//! - **The app owns the scroll** (alternate screen or mouse reporting): the bar
//!   moves no view and only highlights a hit already on screen.
//! - **Closing** drops the bar's own highlight and, when a jump moved the view,
//!   returns the pane to its live tail.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::TestTextExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, AnyElement, AsyncApp, Context, Entity, KeyBinding, Role, SharedString, Subscription,
    Task, TestSupportExt, WeakEntity, Window,
};
use keitora_terminal::history_search::{
    find_in_lines, reanchor_index, step_index, target_offset, Match, SearchError, SearchFlags,
    SearchLines,
};
use keitora_terminal::selection::SelPoint;

use super::TerminalPane;
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// The bar's key context (the field inside it is `"Input"`).
pub const SEARCH_CONTEXT: &str = "TerminalSearch";

/// Typing settles this long before the history is searched.
pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

gpui_kit::actions!(
    terminal_search,
    [
        /// Open the bar (Ctrl+F), or focus it again.
        OpenSearch,
        /// The next older hit.
        FindOlder,
        /// The next newer hit.
        FindNewer,
        /// Close the bar.
        CloseSearch,
        /// Copy the highlighted hit (Ctrl+C in the field with no text selected in it).
        CopyHit,
    ]
);

/// Ctrl+F (Cmd+F on macOS) in the pane opens the bar; Up, Down and Esc in its field
/// step and close (the field binds them itself, so they are bound again deeper).
pub fn bind_keys(cx: &mut gpui_kit::App) {
    let open = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    let copy = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    let field = Some("TerminalSearch > Input");
    cx.bind_keys([
        KeyBinding::new(copy, CopyHit, field),
        KeyBinding::new(open, OpenSearch, Some(super::CONTEXT)),
        KeyBinding::new("up", FindOlder, field),
        KeyBinding::new("down", FindNewer, field),
        KeyBinding::new("escape", CloseSearch, field),
    ]);
}

/// Why the bar shows no count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitsError {
    InvalidRegex,
}

/// The searched lines' hits and the current one. The hits are shared, so a step
/// (a new index) clones none of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hits {
    pub line_count: usize,
    pub matches: Rc<[Match]>,
    pub index: Option<usize>,
    pub error: Option<HitsError>,
}

/// The counter's text. Counted from the newest hit, so the first one shown is 1.
pub fn describe(hits: Option<&Hits>) -> String {
    let Some(h) = hits else {
        return String::new();
    };
    if h.error == Some(HitsError::InvalidRegex) {
        return "Invalid regex".into();
    }
    let count = h.matches.len();
    match h.index {
        _ if count == 0 => "No results".into(),
        Some(i) => format!("{} / {count}", count - i),
        None => format!("0 / {count}"),
    }
}

/// The index a step lands on after a re-read: the old hit found again, or (when it
/// is gone) the newest, then moved by `delta` with wrapping.
pub fn step_after_reread(reanchored: Option<usize>, count: usize, delta: i64) -> usize {
    let from = reanchored.map_or(count as i64 - 1 - delta, |i| i as i64);
    let from = usize::try_from(from.rem_euclid(count.max(1) as i64)).unwrap_or(0);
    step_index(from, count, delta)
}

/// Where a step goes from hit `from` of `count`: older past the oldest stays on it
/// when older history is coming (`fetching`), and wraps otherwise.
pub fn step_target(from: usize, count: usize, delta: i64, fetching: bool) -> usize {
    if fetching && delta < 0 && from == 0 {
        0
    } else {
        step_index(from, count, delta)
    }
}

/// What a run does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    /// Search for the query and land on the newest hit.
    Search,
    /// Step through the hits (-1 older, +1 newer).
    Step(i64),
}

/// The open bar's state.
pub struct SearchBar {
    input: Entity<InputState>,
    _events: Subscription,
    query: String,
    flags: SearchFlags,
    /// What the counter shows; `None` for an empty query.
    shown: Option<Hits>,
    /// The query and flags `shown` was found for.
    searched: Option<(String, SearchFlags)>,
    /// The lines last read.
    lines: Option<Rc<SearchLines>>,
    /// Output (or older history) has come in since `lines` were read.
    stale: bool,
    /// Bumped by every search, step and close, so a debounced run that is no longer
    /// wanted drops out.
    seq: u64,
    /// A jump moved the view (so closing returns it to the live tail).
    moved: bool,
    /// The selection the bar made, so it only ever clears its own.
    highlight: Option<(SelPoint, SelPoint)>,
    task: Option<Task<()>>,
}

impl SearchBar {
    fn key(&self) -> (String, SearchFlags) {
        (self.query.clone(), self.flags)
    }
}

impl TerminalPane {
    // ── Reads ────────────────────────────────────────────────────────────────

    #[cfg(test)]
    pub fn search_open(&self) -> bool {
        self.search.is_some()
    }

    /// The counter's text (empty while there is no query).
    #[cfg(any(test, feature = "perf"))]
    pub fn search_counter(&self) -> Option<String> {
        self.search.as_ref().map(|s| describe(s.shown.as_ref()))
    }

    /// Whether the bar's highlight is what is selected now.
    pub fn search_highlight_shown(&self) -> bool {
        self.search
            .as_ref()
            .and_then(|s| s.highlight)
            .is_some_and(|h| self.selection.points() == Some(h))
    }

    // ── Opening, typing, toggles ─────────────────────────────────────────────

    pub(super) fn on_open_search(
        &mut self,
        _: &OpenSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search(window, cx);
    }

    /// Open the bar (or focus it again) with the field focused.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find..."));
            let events = cx.subscribe_in(&input, window, Self::on_search_input);
            self.search = Some(SearchBar {
                input,
                _events: events,
                query: String::new(),
                flags: SearchFlags::default(),
                shown: None,
                searched: None,
                lines: None,
                stale: false,
                seq: 0,
                moved: false,
                highlight: None,
                task: None,
            });
        }
        if let Some(s) = &self.search {
            s.input.update(cx, |i, cx| i.focus(window, cx));
        }
        self.changed(cx);
    }

    /// Open the bar with `query` typed in (a screenshot's demo).
    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(window, cx);
        if let Some(s) = self.search.as_mut() {
            s.query = query.to_string();
            let input = s.input.clone();
            input.update(cx, |i, cx| i.set_value(query.to_string(), window, cx));
        }
        self.search_changed(cx);
    }

    fn on_search_input(
        &mut self,
        input: &Entity<InputState>,
        ev: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            InputEvent::Change => {
                let query = input.read(cx).value().to_string();
                if let Some(s) = self.search.as_mut() {
                    s.query = query;
                }
                self.search_changed(cx);
            }
            InputEvent::PressEnter { shift, .. } => {
                self.search_step(if *shift { 1 } else { -1 }, cx)
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    /// Flip case sensitivity (`case`) or regex mode, and search again.
    pub fn toggle_search_flag(&mut self, case: bool, cx: &mut Context<Self>) {
        if let Some(s) = self.search.as_mut() {
            if case {
                s.flags.case_sensitive = !s.flags.case_sensitive;
            } else {
                s.flags.regex = !s.flags.regex;
            }
        }
        self.search_changed(cx);
    }

    /// The query or a flag changed: search again once typing settles.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        s.seq += 1;
        let seq = s.seq;
        if s.query.is_empty() {
            s.task = None;
            s.shown = None;
            self.clear_search_highlight();
            self.changed(cx);
            return;
        }
        s.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            run(this, seq, Op::Search, cx);
        }));
    }

    pub(super) fn on_find_older(&mut self, _: &FindOlder, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(-1, cx);
    }

    pub(super) fn on_find_newer(&mut self, _: &FindNewer, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(1, cx);
    }

    /// Ctrl+C in the field: the highlighted hit is copied, unless text is selected
    /// in the field itself (then the field copies it).
    pub(super) fn on_copy_hit(&mut self, _: &CopyHit, _: &mut Window, cx: &mut Context<Self>) {
        let field_selected = self
            .search
            .as_ref()
            .is_some_and(|s| !s.input.read(cx).selected_range().is_empty());
        if field_selected || !self.copy_selection(cx) {
            cx.propagate();
        }
    }

    pub(super) fn on_close_search(
        &mut self,
        _: &CloseSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_search(window, cx);
    }

    /// Step through the hits: -1 toward older output, +1 toward newer, wrapping. If
    /// the hits shown are for an earlier query (still debouncing), search now.
    pub fn search_step(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        if s.query.is_empty() {
            return;
        }
        s.seq += 1;
        s.task = None;
        let seq = s.seq;
        let op = if s.searched.as_ref() == Some(&s.key()) {
            Op::Step(delta)
        } else {
            Op::Search
        };
        self.search_run(seq, op, cx);
    }

    /// Close the bar: drop its highlight, return to the live tail if a jump moved
    /// the view, and give the keyboard back to the pane.
    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.search.take() else {
            return;
        };
        if s.highlight.is_some() && self.selection.points() == s.highlight {
            self.selection.clear();
        }
        if s.moved {
            self.scroll_to_live(cx);
        }
        window.focus(&self.focus, cx);
        self.changed(cx);
    }

    // ── The model feed ───────────────────────────────────────────────────────

    /// Output (or older history) came in: the lines as read are stale.
    pub(super) fn search_saw_output(&mut self) {
        if let Some(s) = self.search.as_mut() {
            s.stale = true;
        }
    }

    // ── A run's steps ────────────────────────────────────────────────────────

    /// One search or step: find the hits, show them, move the view to the current
    /// one and select it. Drops out when a newer run started.
    fn search_run(&mut self, seq: u64, op: Op, cx: &mut Context<Self>) {
        let Some((next, fetch)) = self.search_compute(seq, op) else {
            return;
        };
        if fetch {
            self.fetch_older_history();
        }
        let Some(lines) = self.search.as_ref().and_then(|s| s.lines.clone()) else {
            return;
        };
        self.jump(&next, &lines, cx);
    }

    /// The lines to search, read from the model unless the ones read before are
    /// still good.
    fn search_lines(&mut self) -> Option<(Rc<SearchLines>, bool)> {
        let s = self.search.as_mut()?;
        if let (Some(lines), false) = (&s.lines, s.stale) {
            return Some((lines.clone(), false));
        }
        // Stale lines are read again from where the archive's (which never
        // change) end.
        let lines = Rc::new(match s.lines.take() {
            Some(old) => Rc::unwrap_or_clone(old).reread(&self.model),
            None => SearchLines::read(&self.model),
        });
        s.stale = false;
        s.lines = Some(lines.clone());
        Some((lines, true))
    }

    /// Find the hits for `op` (over lines read again when they were stale): the hits
    /// to jump to, and whether to ask for older history (an older step past the
    /// oldest hit, with more history to come). `None` when the run ends here.
    fn search_compute(&mut self, seq: u64, op: Op) -> Option<(Hits, bool)> {
        if self.search.as_ref()?.seq != seq {
            return None;
        }
        let can_fetch = self.can_fetch_older_history();
        let (lines, reread) = self.search_lines()?;
        let s = self.search.as_mut()?;
        let found = || {
            let r = find_in_lines(lines.lines(), &s.query, s.flags);
            let error = r
                .error
                .map(|SearchError::InvalidRegex| HitsError::InvalidRegex);
            (r, error)
        };
        let mut fetch = false;
        let next = match op {
            Op::Search => {
                let (r, error) = found();
                let index = r.matches.len().checked_sub(1);
                Hits {
                    line_count: r.line_count,
                    matches: r.matches.into(),
                    index,
                    error,
                }
            }
            Op::Step(delta) => {
                let before = s.shown.clone().unwrap_or_default();
                if reread {
                    let (r, error) = found();
                    if error.is_some() || r.matches.is_empty() {
                        Hits {
                            line_count: r.line_count,
                            matches: r.matches.into(),
                            index: None,
                            error,
                        }
                    } else {
                        let old = before.index.and_then(|i| before.matches.get(i).copied());
                        let anchored = old.and_then(|old| {
                            reanchor_index(old, before.line_count, &r.matches, r.line_count)
                        });
                        let count = r.matches.len();
                        let index = match anchored {
                            Some(0) if can_fetch && delta < 0 => {
                                fetch = true;
                                0
                            }
                            _ => step_after_reread(anchored, count, delta),
                        };
                        Hits {
                            line_count: r.line_count,
                            matches: r.matches.into(),
                            index: Some(index),
                            error: None,
                        }
                    }
                } else {
                    if before.matches.is_empty() || before.error.is_some() {
                        return None;
                    }
                    let from = before.index.unwrap_or(before.matches.len() - 1);
                    fetch = can_fetch && delta < 0 && from == 0;
                    Hits {
                        index: Some(step_target(from, before.matches.len(), delta, fetch)),
                        ..before
                    }
                }
            }
        };
        if op == Op::Search {
            s.searched = Some(s.key());
        }
        Some((next, fetch))
    }

    /// Show `next`, drop the old highlight, move the view to the current hit
    /// (unless the app owns the scroll) and select the cells it covers; while the
    /// app owns the scroll, only a hit already on screen is selected.
    fn jump(&mut self, next: &Hits, lines: &SearchLines, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        s.shown = Some(next.clone());
        self.clear_search_highlight();
        self.changed(cx);
        let Some(m) = next.index.and_then(|i| next.matches.get(i).copied()) else {
            return;
        };
        let Some(hit) = lines.locate(&self.model, m) else {
            return;
        };
        let rows = usize::from(self.model.size().1);
        if self.model.app_owns_scroll() {
            let top = self.model.view_top();
            let on_screen =
                (top..top + rows).contains(&hit.start.0) && (top..top + rows).contains(&hit.end.0);
            if !on_screen {
                return;
            }
        } else {
            let target = target_offset(hit.start.0, self.model.total_rows(), rows);
            let current = self.model.display_offset();
            let delta = i32::try_from(target as i64 - current as i64).unwrap_or(0);
            if self.scroll_view(delta, cx) != 0 {
                if let Some(s) = self.search.as_mut() {
                    s.moved = true;
                }
            }
        }
        let start = SelPoint::new(hit.start.0 as i64, hit.start.1);
        let end = SelPoint::new(hit.end.0 as i64, hit.end.1);
        let highlight = self.selection.select_span(start, end);
        if let Some(s) = self.search.as_mut() {
            s.highlight = highlight;
        }
        self.changed(cx);
    }

    /// Drop the bar's highlight if it is still the selection.
    fn clear_search_highlight(&mut self) {
        let Some(h) = self.search.as_mut().and_then(|s| s.highlight.take()) else {
            return;
        };
        if self.selection.points() == Some(h) {
            self.selection.clear();
        }
    }

    // ── Drawing ──────────────────────────────────────────────────────────────

    /// The bar, top right of the pane.
    pub(super) fn search_bar(&self, t: &RailTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.search.as_ref()?;
        let lane = self.lane.clone();
        let counter = describe(s.shown.as_ref());
        // `title`: React's title, the button's accessible name (its text is a symbol) and
        // its hover tooltip; `pressed`: a toggle's state.
        let button =
            |name: &str, label: &'static str, title: &'static str, pressed: Option<bool>| {
                let active = pressed == Some(true);
                let mut b = div()
                    .id(ids::pane_search_button(&lane, name))
                    .role(Role::Button)
                    .aria_label(title)
                    .tooltip(crate::banners::tip(title.into()))
                    .when_some(pressed, |d, on| d.aria_toggled(crate::a11y::toggled(on)))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(3.))
                    .text_size(px(12.))
                    .text_color(hsla(t.tx2))
                    .cursor_pointer()
                    .child(label);
                if active {
                    b = b.bg(hsla(t.accent_dim)).text_color(hsla(t.accent_text));
                }
                b
            };
        let (case, regex) = (s.flags.case_sensitive, s.flags.regex);
        Some(
            div()
                .id(ids::pane_search(&self.lane))
                .key_context(SEARCH_CONTEXT)
                .absolute()
                .top(px(8.))
                .right(px(8.))
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(6.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(hsla(t.bg2))
                .border_1()
                .border_color(hsla(t.line))
                // Clicks on the bar are the bar's, not the grid's.
                .occlude()
                .child(
                    div()
                        .w(px(160.))
                        .child(Input::new(&s.input).appearance(false).small()),
                )
                .child(
                    div()
                        .min_w(px(60.))
                        .text_size(px(11.))
                        .text_color(hsla(t.tx3))
                        .flex()
                        .justify_end()
                        .child(SharedString::from(counter.clone()))
                        .test_text(format!("search: {counter}")),
                )
                .child(
                    button("older", "↑", "Older match (Enter)", None)
                        .on_click(cx.listener(|p, _, _, cx| p.search_step(-1, cx)))
                        .test_support(),
                )
                .child(
                    button("newer", "↓", "Newer match (Shift+Enter)", None)
                        .on_click(cx.listener(|p, _, _, cx| p.search_step(1, cx)))
                        .test_support(),
                )
                .child(
                    button("case", "Aa", "Case sensitive", Some(case))
                        .on_click(cx.listener(|p, _, _, cx| p.toggle_search_flag(true, cx)))
                        .test_support(),
                )
                .child(
                    button("regex", ".*", "Regular expression", Some(regex))
                        .on_click(cx.listener(|p, _, _, cx| p.toggle_search_flag(false, cx)))
                        .test_support(),
                )
                .child(
                    button("close", "✕", "Close (Esc)", None)
                        .on_click(cx.listener(|p, _, window, cx| p.close_search(window, cx)))
                        .test_support(),
                )
                .test_support()
                .into_any_element(),
        )
    }
}

/// A debounced search, once typing settled: dropped when a newer run started.
fn run(this: WeakEntity<TerminalPane>, seq: u64, op: Op, cx: &mut AsyncApp) {
    let _ = this.update(cx, |p, cx| p.search_run(seq, op, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(n: usize, index: Option<usize>) -> Hits {
        Hits {
            line_count: 10,
            matches: (0..n).map(|i| Match::new(i, 0, 1)).collect(),
            index,
            error: None,
        }
    }

    #[test]
    fn the_counter_counts_from_the_newest_hit() {
        assert_eq!(describe(None), "");
        assert_eq!(describe(Some(&hits(0, None))), "No results");
        assert_eq!(describe(Some(&hits(5, Some(4)))), "1 / 5");
        assert_eq!(describe(Some(&hits(5, Some(0)))), "5 / 5");
        let mut bad = hits(5, Some(4));
        bad.error = Some(HitsError::InvalidRegex);
        assert_eq!(describe(Some(&bad)), "Invalid regex");
    }

    #[test]
    fn a_copy_of_the_hits_shares_them() {
        let h = hits(3, Some(2));
        let stepped = Hits {
            index: Some(1),
            ..h.clone()
        };
        assert!(Rc::ptr_eq(&h.matches, &stepped.matches));
    }

    #[test]
    fn a_step_after_a_reread_moves_from_the_old_hit_or_from_the_newest() {
        // The old hit found again at 3: older is 2, newer is 4.
        assert_eq!(step_after_reread(Some(3), 6, -1), 2);
        assert_eq!(step_after_reread(Some(3), 6, 1), 4);
        // Gone: the step lands on the newest hit, either way.
        assert_eq!(step_after_reread(None, 6, -1), 5);
        assert_eq!(step_after_reread(None, 6, 1), 5);
        // Wrapping.
        assert_eq!(step_after_reread(Some(0), 6, -1), 5);
        assert_eq!(step_after_reread(Some(5), 6, 1), 0);
    }

    // Older past the oldest hit waits for older history when it is coming, and
    // wraps to the newest when there is none.
    #[test]
    fn an_older_step_past_the_oldest_hit_waits_for_history_or_wraps() {
        assert_eq!(step_target(0, 4, -1, true), 0);
        assert_eq!(step_target(0, 4, -1, false), 3);
        assert_eq!(step_target(2, 4, -1, true), 1);
        assert_eq!(step_target(0, 4, 1, true), 1);
    }
}
