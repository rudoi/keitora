//! The find-in-history bar on the mock: open, type and count; stepping with a jump
//! that scrolls the pane's own view and highlights the hit as a selection; a hit on
//! a wrapped line; an invalid regex; Esc back to the live tail; highlight-only
//! while the app owns the scroll; re-anchoring after output (which leaves the
//! highlight on its text); Ctrl+C copying the hit.

use super::*;
use crate::focus::pane::search::SEARCH_DEBOUNCE;

impl Rig {
    fn open_search(&self, cx: &mut TestAppContext) {
        self.press(cx, &chord("f"));
        assert!(self.read_pane(cx, |p| p.search_open()), "the bar opened");
    }

    /// Let the debounce and the reads run out.
    fn run_search(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(SEARCH_DEBOUNCE);
        self.pump(cx);
    }

    /// Let a run's reads and the frames after it land.
    fn pump(&self, cx: &mut TestAppContext) {
        for _ in 0..2 {
            cx.run_until_parked();
            self.frame(cx);
        }
        self.settle(cx);
    }

    fn counter(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read_pane(cx, |p| p.search_counter())
    }

    /// The text of the row the selection (the hit) is on.
    fn selected_row(&self, cx: &mut TestAppContext) -> Option<String> {
        let cells = self.read_pane(cx, |p| p.selection_cells());
        let (row, _, _) = *cells.first()?;
        Some(self.row_text(cx, row))
    }

    /// Print `marker one`, 100 lines, `marker two`, 100 lines.
    fn two_markers(&self, cx: &mut TestAppContext) {
        self.term.push_output(MAIN, &["marker one"]);
        self.fill_history(cx, MAIN, 100);
        self.term.push_output(MAIN, &["marker two"]);
        self.fill_history(cx, MAIN, 100);
    }
}

#[gpui::test]
fn ctrl_f_opens_the_bar_and_typing_counts_the_hits(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    assert!(r.exists(cx, ids::pane_search(MAIN)));
    assert_eq!(r.counter(cx).as_deref(), Some(""));
    // Typed text is the field's: nothing reaches the shell.
    let from = r.n_calls(MAIN);
    r.type_text(cx, "marker");
    assert!(r.calls_since(MAIN, from).is_empty());
    // Nothing is searched until typing settles.
    assert_eq!(r.counter(cx).as_deref(), Some(""));
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    assert!(r.texts(cx).contains(&"search: 1 / 2".to_string()));
    // The newest hit is far up: the pane scrolled its own view there (nothing
    // went to herdr), and the hit is selected on the view.
    assert!(r.calls_since(MAIN, from).is_empty());
    assert!(r.view_offset(cx) > 0);
    assert!(r.live_pill(cx));
    assert_eq!(r.selected(cx).as_deref(), Some("marker"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("marker two"));
}

#[gpui::test]
fn enter_and_arrows_step_through_the_hits_and_esc_returns_to_live(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    let newest = r.view_offset(cx);
    // Enter: older.
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("marker one"));
    assert!(r.view_offset(cx) > newest);
    // Shift+Enter: newer.
    r.press(cx, "shift-enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("marker two"));
    assert_eq!(r.view_offset(cx), newest);
    // Up is older and Down newer, though the field takes both for itself.
    r.press(cx, "up");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    r.press(cx, "down");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    // Newer than the newest wraps to the oldest.
    r.press(cx, "down");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    // The ↑ button is older too.
    r.click(cx, ids::pane_search_button(MAIN, "older"));
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));

    // Esc closes: the highlight goes, the view returns to the live tail, and the
    // pane has the keyboard back.
    r.press(cx, "escape");
    r.pump(cx);
    assert!(!r.read_pane(cx, |p| p.search_open()));
    assert!(!r.exists(cx, ids::pane_search(MAIN)));
    assert!(!r.has_selection(cx));
    assert_eq!(r.view_offset(cx), 0);
    let focus = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, _| assert!(focus.is_focused(w)));
    // Esc in the pane is the app's again.
    let from = r.n_calls(MAIN);
    r.press(cx, "escape");
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Bytes(vec![0x1b])]);
}

#[gpui::test]
fn a_hit_on_a_wrapped_lines_second_row_is_reached_and_selected(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let cols = r.read_pane(cx, |p| usize::from(p.model().size().0));
    let long = format!("{} wrapmark tail", "x".repeat(cols + 4));
    r.term.push_output(MAIN, &[long.as_str()]);
    r.fill_history(cx, MAIN, 120);
    r.open_search(cx);
    r.type_text(cx, "wrapmark");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 1"));
    assert!(r.view_offset(cx) > 0);
    assert_eq!(r.selected(cx).as_deref(), Some("wrapmark"));
    // The hit is on the wrapped line's second row, not its first.
    let row = r.selected_row(cx).unwrap();
    assert!(row.starts_with("xxxx wrapmark"), "{row:?}");
}

#[gpui::test]
fn an_invalid_regex_says_so_and_case_narrows_the_hits(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.term.push_output(MAIN, &["Marker upper", "marker lower"]);
    r.settle(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    r.click(cx, ids::pane_search_button(MAIN, "case"));
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 1"));
    r.click(cx, ids::pane_search_button(MAIN, "regex"));
    r.type_text(cx, "(");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("Invalid regex"));
    assert!(r.texts(cx).contains(&"search: Invalid regex".to_string()));
    assert!(!r.has_selection(cx));
    // No hits at all.
    r.press(cx, "backspace");
    r.type_text(cx, "zzz");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("No results"));
}

#[gpui::test]
fn while_the_app_owns_the_scroll_only_visible_hits_are_highlighted(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.term.push_output(MAIN, &["old marker"]);
    r.fill_history(cx, MAIN, 100);
    // Mouse reporting: the history is searched, but nothing scrolls to it.
    r.term.set_app_mode(MAIN, false, true);
    r.term.push_output(MAIN, &["seen marker"]);
    r.settle(cx);
    assert!(r.read_pane(cx, |p| p.model().app_owns_scroll()));
    let from = r.n_calls(MAIN);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    // The newest hit is on screen: highlighted, with no scroll.
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("seen marker"));
    // The older one is in history: counted, but nothing scrolls to it.
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert!(!r.has_selection(cx));
    r.press(cx, "escape");
    r.pump(cx);
    assert!(
        r.calls_since(MAIN, from).is_empty(),
        "nothing goes out: the app owns the scroll"
    );
    assert_eq!(r.view_offset(cx), 0);

    // The alternate screen keeps no history: only its own rows are searched.
    r.term.set_app_mode(MAIN, true, false);
    r.term.push_output(MAIN, &["alt marker"]);
    r.settle(cx);
    let from = r.n_calls(MAIN);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 1"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("alt marker"));
    assert!(r.calls_since(MAIN, from).is_empty());
    assert_eq!(r.view_offset(cx), 0);
}

#[gpui::test]
fn output_while_open_is_re_read_and_the_current_hit_kept(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    // Output the bar didn't ask for: the highlight stays on its text, and the
    // lines read are stale.
    r.term.push_output(MAIN, &["marker three"]);
    r.settle(cx);
    assert!(r.has_selection(cx));
    assert_eq!(r.selected(cx).as_deref(), Some("marker"));
    // The next step re-reads: three hits now, and "older" moves from where the
    // current hit (marker two) is found again, to marker one.
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("3 / 3"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("marker one"));
}

#[gpui::test]
fn ctrl_c_in_the_field_copies_the_hit_and_a_link_click_is_held_off(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let at = r.docs_link(cx);
    r.open_search(cx);
    r.type_text(cx, "now");
    r.run_search(cx);
    assert_eq!(r.selected(cx).as_deref(), Some("now"));
    // A click on the link while the hit shows opens nothing (and takes the
    // keyboard back to the grid).
    r.move_to(cx, at, false);
    r.down(cx, at);
    r.up(cx, at);
    assert!(r.recorded(cx).is_empty());
    // Back in the field, Ctrl+C (Cmd+C on macOS) copies the hit; nothing reaches the shell.
    r.open_search(cx);
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.selected(cx).as_deref(), Some("now"));
    let from = r.n_calls(MAIN);
    r.press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        },
    );
    assert_eq!(r.clipboard(cx).as_deref(), Some("now"));
    assert!(r.calls_since(MAIN, from).is_empty(), "no SIGINT");
}

// Two hits a row apart, both on the live screen above blank rows: each is
// selected on its own row, and nothing scrolls.
#[gpui::test]
fn hits_a_row_apart_on_the_screen_are_each_selected_on_their_own_row(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.term.push_output(MAIN, &["hit one", "hit two"]);
    r.settle(cx);
    let blank_below = r.read_pane(cx, |p| {
        let m = p.model();
        (0..usize::from(m.size().1))
            .rev()
            .take_while(|&y| m.row_text(y).trim().is_empty())
            .count()
    });
    assert!(blank_below > 2, "the screen has room under its prompt");
    let from = r.n_calls(MAIN);
    r.open_search(cx);
    r.type_text(cx, "hit ");
    r.run_search(cx);
    assert_eq!(r.selected_row(cx).as_deref(), Some("hit two"));
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert_eq!(r.selected_row(cx).as_deref(), Some("hit one"));
    assert!(r.calls_since(MAIN, from).is_empty());
    assert_eq!(r.view_offset(cx), 0, "all on screen");
}

#[gpui::test]
fn esc_after_a_jump_returns_the_view_to_live(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    cx.executor().advance_clock(SEARCH_DEBOUNCE);
    cx.run_until_parked();
    // The jump moved the view as soon as the hits were found.
    assert!(r.view_offset(cx) > 0);
    r.press(cx, "escape");
    r.pump(cx);
    assert_eq!(r.view_offset(cx), 0);
    assert!(!r.live_pill(cx));
}

#[gpui::test]
fn a_flag_flip_searches_again_and_output_makes_the_next_step_read_again(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    cx.executor().advance_clock(SEARCH_DEBOUNCE);
    cx.run_until_parked();
    assert!(r.view_offset(cx) > 0, "the jump moved the view");
    // A flag flips: a new run searches.
    r.click(cx, ids::pane_search_button(MAIN, "case"));
    r.run_search(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    // Output now makes the read history stale: the next step re-reads and
    // counts the new hit.
    r.term.push_output(MAIN, &["marker three"]);
    r.settle(cx);
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("3 / 3"));
}

#[gpui::test]
fn a_wheel_scroll_before_a_step_is_where_the_jump_starts_from(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.two_markers(cx);
    r.open_search(cx);
    r.type_text(cx, "marker");
    r.run_search(cx);
    r.press(cx, "enter");
    r.pump(cx);
    let older = r.view_offset(cx);
    r.press(cx, "shift-enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    // The wheel moves the view before the step: the jump goes from there.
    wheel(&r, cx, ScrollDelta::Lines(point(0., -5.)), no_mods());
    let pane = r.pane(cx, MAIN);
    pane.update(cx, |p, cx| p.search_step(-1, cx));
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert_eq!(r.view_offset(cx), older);
    assert_eq!(r.selected_row(cx).as_deref(), Some("marker one"));
}

#[gpui::test]
fn terminal_chords_typed_in_the_field_never_reach_the_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_search(cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("rm -rf x".into()));
    let from = r.n_calls(MAIN);
    for key in ["shift-tab", "tab", "ctrl-shift-v", "ctrl-v", "ctrl-c"] {
        r.open_search(cx);
        r.press(cx, key);
        assert!(
            r.calls_since(MAIN, from).is_empty(),
            "{key} reached the pane: {:?}",
            r.calls_since(MAIN, from)
        );
    }
}

// A search finds hits in the archive, and an older step past the oldest hit asks
// for the chunk above and stays on it; once it lands, the next step searches it
// too (and, finding nothing older there, asks for the next one).
#[gpui::test]
fn a_search_past_the_oldest_hit_fetches_older_history(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.term.serve_history(MAIN, 3000, 0);
    r.wait_model(cx, |m| m.archive().len() == 500);
    r.open_search(cx);
    r.click(cx, ids::pane_search_button(MAIN, "regex"));
    r.type_text(cx, "row 2[89]00$");
    r.run_search(cx);
    // Rows 2500..3000 are archived: 2800 and 2900 match.
    assert_eq!(r.counter(cx).as_deref(), Some("1 / 2"));
    assert_eq!(r.selected(cx).as_deref(), Some("row 2900"));
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert_eq!(r.selected(cx).as_deref(), Some("row 2800"));
    assert_eq!(r.term.history_requests(MAIN), [(3000, 500)]);
    // Past the oldest: a fetch goes out and the step stays on it.
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    assert_eq!(r.selected(cx).as_deref(), Some("row 2800"));
    r.wait_model(cx, |m| m.archive().len() == 1000);
    assert_eq!(r.term.history_requests(MAIN)[1], (2500, 500));
    // The lines are read again with the older rows; still the oldest hit, so the
    // next older chunk is asked for.
    r.press(cx, "enter");
    r.pump(cx);
    assert_eq!(r.counter(cx).as_deref(), Some("2 / 2"));
    r.wait_model(cx, |m| m.archive().len() == 1500);
    assert_eq!(r.term.history_requests(MAIN)[2], (2000, 500));
}

impl Rig {
    /// Whether `text` shows as a tooltip after hovering `id` past the show delay.
    fn tooltip_shows(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
        text: &str,
    ) -> bool {
        let id = id.into();
        self.win(cx, |w, cx| w.hover(id, cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked();
        self.texts(cx).iter().any(|t| t == text)
    }
}

#[gpui::test]
fn the_search_buttons_and_the_live_pill_carry_react_s_titles(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.open_search(cx);
    for (name, title) in [
        ("older", "Older match (Enter)"),
        ("newer", "Newer match (Shift+Enter)"),
        ("case", "Case sensitive"),
        ("regex", "Regular expression"),
        ("close", "Close (Esc)"),
    ] {
        assert!(
            r.tooltip_shows(cx, ids::pane_search_button(MAIN, name), title),
            "{name}"
        );
    }
    r.press(cx, "escape");
    r.fill_history(cx, MAIN, 200);
    r.press(cx, "shift-pageup");
    assert!(r.tooltip_shows(
        cx,
        ids::pane_live(MAIN),
        crate::focus::pane::LIVE_PILL_TITLE
    ));
}
