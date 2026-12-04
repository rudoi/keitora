//! The keybinding help in the shell: `?` with the rail focused (and not from a pane),
//! the rail's shortcuts button, closing by Esc, `?`, the backdrop and ✕, focus going back
//! to a live remembered handle, the directly handled keys the help lists, and the paint
//! order against the perf overlay and a toast.

use gpui::Keystroke;
use keitora_demo::SCRIPT_STEP;

use super::*;
use crate::keymap::bindings::DEFAULT_BINDINGS;
use crate::keymap::{gpui_binding, Handled};

/// `?` as a US layout types it on Windows: Shift+/ producing `?`.
const QUESTION: &str = "shift-/->?";

impl Rig {
    pub(super) fn help_open(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.shell.read(cx).help_overlay().is_some())
    }

    pub(super) fn type_keystroke(&self, cx: &mut TestAppContext, keystroke: &'static str) {
        let k = Keystroke::parse(keystroke).unwrap();
        self.act(cx, |w, cx| {
            w.dispatch_keystroke(k, cx);
        });
    }

    pub(super) fn focus_rail(&self, cx: &mut TestAppContext) {
        let h = cx.read(|cx| self.rail.read(cx).focus_handle().clone());
        self.act(cx, |w, cx| w.focus(&h, cx));
    }

    pub(super) fn rail_focused(&self, cx: &mut TestAppContext) -> bool {
        let h = cx.read(|cx| self.rail.read(cx).focus_handle().clone());
        self.win(cx, |w, _| h.is_focused(w))
    }

    pub(super) fn help_focused(&self, cx: &mut TestAppContext) -> bool {
        let help = cx.read(|cx| self.shell.read(cx).help_overlay().cloned());
        let Some(help) = help else { return false };
        self.win(cx, |w, cx| help.read(cx).focus_handle().is_focused(w))
    }

    pub(super) fn shell_focused(&self, cx: &mut TestAppContext) -> bool {
        let h = cx.read(|cx| self.shell.read(cx).focus_handle().clone());
        self.win(cx, |w, _| h.is_focused(w))
    }

    pub(super) fn open_help(&self, cx: &mut TestAppContext) {
        let shell = self.shell.clone();
        self.act(cx, |w, cx| shell.update(cx, |s, cx| s.open_help(w, cx)));
        assert!(self.help_open(cx));
    }

    pub(super) fn bounds_of(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
    ) -> Bounds<gpui::Pixels> {
        let id = id.into();
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id).bounds()
        })
    }

    pub(super) fn click_point(&self, cx: &mut TestAppContext, at: Point<gpui::Pixels>) {
        self.act(cx, |w, cx| {
            w.dispatch_event(
                MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            w.render_frame(cx);
            w.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            w.dispatch_event(
                MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        });
    }
}

/// `?` opens the help while the rail has the keyboard; so does the rail's shortcuts
/// button. The help takes the keyboard.
#[gpui::test]
fn opens_from_question_mark_with_the_rail_focused_and_from_the_footer(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.focus_rail(cx);
    r.type_keystroke(cx, QUESTION);
    assert!(r.help_open(cx));
    assert!(r.exists(cx, ids::HELP_CARD));
    assert!(r.help_focused(cx), "the help takes the keyboard");
    r.press(cx, "escape");
    assert!(!r.help_open(cx));
    r.mock.clear_log();
    r.click(cx, ids::FOOTER_SHORTCUTS);
    assert!(r.help_open(cx));
    assert_eq!(r.actions(), [], "the button is no longer a stub");
}

/// Typed into a focused pane, `?` is the shell's input: it reaches the terminal and no
/// help opens (`help.toggle` is not a global chord).
#[gpui::test]
fn question_mark_in_a_pane_reaches_the_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(r.pane_has_focus(cx));
    let from = r.n_calls(MAIN);
    r.type_keystroke(cx, QUESTION);
    assert!(!r.help_open(cx));
    assert_eq!(r.calls_since(MAIN, from), vec![MockCall::Input("?".into())]);
}

/// Closed by Esc, a second `?`, a backdrop click and ✕.
#[gpui::test]
fn closes_on_escape_question_mark_backdrop_and_x(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.focus_rail(cx);
    for close in ["escape", "question", "backdrop", "x"] {
        r.type_keystroke(cx, QUESTION);
        assert!(r.help_open(cx), "{close}: opened");
        match close {
            "escape" => r.press(cx, "escape"),
            "question" => r.type_keystroke(cx, QUESTION),
            "backdrop" => {
                let b = r.bounds_of(cx, ids::HELP_BACKDROP);
                r.click_point(cx, b.origin + point(px(5.), px(5.)));
            }
            _ => r.click(cx, ids::HELP_CLOSE),
        }
        assert!(!r.help_open(cx), "{close}: closed");
        assert!(
            r.rail_focused(cx),
            "{close}: the rail has the keyboard again"
        );
    }
    // A click on the card itself keeps it open.
    r.type_keystroke(cx, QUESTION);
    r.click(cx, ids::HELP_CARD);
    assert!(r.help_open(cx));
}

/// On close, focus goes back to the remembered handle while it is live and inside the
/// shell; otherwise to the shell.
#[gpui::test]
fn focus_returns_to_the_remembered_handle_or_the_shell(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // The pane had it.
    r.open_help(cx);
    assert!(r.help_focused(cx));
    r.press(cx, "escape");
    assert!(r.pane_has_focus(cx));
    // A live handle outside the shell: the shell takes it.
    let outside = cx.update(|cx| cx.focus_handle());
    r.act(cx, |w, cx| w.focus(&outside, cx));
    r.open_help(cx);
    r.press(cx, "escape");
    assert!(r.shell_focused(cx));
    // A handle gone meanwhile: the shell takes it.
    let gone = cx.update(|cx| cx.focus_handle());
    r.act(cx, |w, cx| w.focus(&gone, cx));
    r.open_help(cx);
    drop(gone);
    drop(outside);
    r.press(cx, "escape");
    assert!(r.shell_focused(cx));
}

/// Each directly handled row's key does what the help says, in a pane with history, so
/// the help can't list a key that does nothing.
#[gpui::test]
fn scroll_rows_work_by_key(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.fill_history(cx, MAIN, 200);
    let page = usize::from(r.read_pane(cx, |p| p.size()).unwrap().rows) - 1;
    let direct: Vec<_> = DEFAULT_BINDINGS
        .iter()
        .map(|row| (row.id, gpui_binding(row.command)))
        .filter(|(_, g)| g.handled() == Handled::Directly)
        .collect();
    assert_eq!(direct.len(), 3);
    for (id, g) in direct {
        let key = g.keystrokes[0];
        match id {
            "terminal.scrollUp" => {
                r.press(cx, key);
                assert_eq!(r.view_offset(cx), page, "{id}");
            }
            "terminal.scrollDown" => {
                r.press(cx, "shift-pageup");
                r.press(cx, key);
                assert_eq!(r.view_offset(cx), page, "{id}");
            }
            "terminal.scrollToLive" => {
                assert!(
                    r.view_offset(cx) > 0 && r.live_pill(cx),
                    "scrolled, pill showing"
                );
                r.press(cx, key);
                assert_eq!(r.view_offset(cx), 0, "{id}");
                assert!(!r.live_pill(cx));
            }
            id => panic!("no key-press check for the directly handled row {id}"),
        }
    }
}

/// With the perf overlay, the help and a toast all open, a click where all three overlap
/// hits the toast; with the toast gone, the help card (not the perf overlay beneath).
#[gpui::test]
fn help_paints_above_perf_and_below_a_toast(cx: &mut TestAppContext) {
    let r = open_terminals_sized(
        cx,
        "normal",
        StateFile::memory(),
        size(px(1000.), px(400.)),
        |term| Terminals::Mock(term.clone()),
    );
    r.settle(cx);
    r.activate(cx);
    r.press(cx, &chord("shift-p"));
    for _ in 0..4 {
        r.timer.advance(SCRIPT_STEP);
        cx.run_until_parked();
    }
    r.settle(cx);
    cx.update(|cx| crate::toast::show(cx, Toast::info("a notice")));
    r.settle(cx);
    r.focus_rail(cx);
    r.type_keystroke(cx, QUESTION);
    assert!(r.help_open(cx) && r.perf_open_now(cx));
    let toast = r.bounds_of(cx, ids::TOAST_NOTICE);
    let card = r.bounds_of(cx, ids::HELP_CARD);
    let perf = r.bounds_of(cx, ids::PERF_OVERLAY);
    let all = toast.intersect(&card).intersect(&perf);
    assert!(
        all.size.width > px(4.) && all.size.height > px(4.),
        "the three overlap: {toast:?} {card:?} {perf:?}"
    );
    let at = all.center();
    let downs = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            r.shell
                .read(cx)
                .help_overlay()
                .unwrap()
                .read(cx)
                .card_downs()
        })
    };
    r.click_point(cx, at);
    assert_eq!(downs(cx), 0, "the toast took the click");
    assert!(r.help_open(cx), "the backdrop didn't get it either");
    assert!(r.notice(cx).is_some());
    r.click(cx, ids::TOAST_NOTICE_CLOSE);
    assert!(r.notice(cx).is_none());
    r.click_point(cx, at);
    assert_eq!(
        downs(cx),
        1,
        "the help card took the click, above the perf overlay"
    );
    assert!(r.help_open(cx) && r.perf_open_now(cx));
}

impl Rig {
    pub(super) fn pane_has_focus(&self, cx: &mut TestAppContext) -> bool {
        let pane = self.visible(cx).unwrap();
        self.win(cx, |w, cx| pane.read(cx).focus_handle().is_focused(w))
    }

    fn perf_open_now(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.shell.read(cx).perf_overlay().is_some())
    }
}
