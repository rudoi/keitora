//! The perf overlay in the shell: the Ctrl/Cmd+Shift+P chord (wherever focus is), the
//! rail's perf button and its pressed state, the close button, focus-on-click across
//! projects, and the render counts that keep typing off the banners and the overlay.

use gpui::{KeyContext, Keystroke};
use keitora_demo::SCRIPT_STEP;

use super::*;
use crate::focus::TogglePerf;

impl Rig {
    fn perf_open(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.shell.read(cx).perf_overlay().is_some())
    }

    /// Run `n` mock script steps (250 ms each on the driver's clock).
    fn script_steps(&self, cx: &mut TestAppContext, n: u32) {
        for _ in 0..n {
            self.timer.advance(SCRIPT_STEP);
            cx.run_until_parked();
        }
        self.settle(cx);
    }

    fn pane_focused(&self, cx: &mut TestAppContext) -> bool {
        let pane = self.visible(cx).unwrap();
        self.win(cx, |w, cx| pane.read(cx).focus_handle().is_focused(w))
    }
}

/// Ported `perf.toggle binding`: the chord resolves to `TogglePerf` in the shell's
/// context.
#[gpui::test]
fn perf_toggle_is_bound_to_ctrl_shift_p_in_the_shell(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let typed = Keystroke::parse(if cfg!(target_os = "macos") {
        "cmd-shift-p"
    } else {
        "ctrl-shift-p"
    })
    .unwrap();
    let bindings = r.win(cx, |w, _| {
        w.bindings_for_action_in_context(
            &TogglePerf,
            KeyContext::parse(super::super::CONTEXT).unwrap(),
        )
    });
    assert_eq!(bindings.len(), 1, "bound once");
    assert_eq!(bindings[0].match_keystrokes(&[typed]), Some(false));
}

/// Ported `perf.toggle binding`: dispatching the action toggles the overlay.
#[gpui::test]
fn perf_toggle_toggles_the_overlay(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert!(!r.perf_open(cx));
    r.act(cx, |w, cx| w.dispatch_action(Box::new(TogglePerf), cx));
    assert!(r.perf_open(cx));
    assert!(r.exists(cx, ids::PERF_OVERLAY));
    r.act(cx, |w, cx| w.dispatch_action(Box::new(TogglePerf), cx));
    assert!(!r.perf_open(cx));
    assert!(!r.exists(cx, ids::PERF_OVERLAY));
}

/// The footer opens it, and so does the chord with a pane focused: the shell's binding
/// matches under the pane's `Terminal` context, and the pane keeps the keyboard.
#[gpui::test]
fn opens_from_the_footer_and_the_chord_even_with_a_pane_focused(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    // The shown pane has the keyboard from the start.
    assert!(r.pane_focused(cx));
    let from = r.n_calls(MAIN);
    r.press(cx, &chord("shift-p"));
    assert!(r.perf_open(cx));
    assert!(r.exists(cx, ids::PERF_OVERLAY));
    assert!(r.pane_focused(cx), "the pane keeps the keyboard");
    assert!(
        r.calls_since(MAIN, from).is_empty(),
        "the chord never reached the shell"
    );
    r.press(cx, &chord("shift-p"));
    assert!(!r.perf_open(cx));
    r.click(cx, ids::FOOTER_PERF);
    assert!(r.perf_open(cx));
    r.click(cx, ids::FOOTER_PERF);
    assert!(!r.perf_open(cx));
}

/// Closed by ✕, the footer and the chord.
#[gpui::test]
fn closes_from_x_footer_and_chord(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.press(cx, &chord("shift-p"));
    assert!(r.perf_open(cx));
    r.click(cx, ids::PERF_CLOSE);
    assert!(!r.perf_open(cx));
    r.press(cx, &chord("shift-p"));
    r.click(cx, ids::FOOTER_PERF);
    assert!(!r.perf_open(cx));
    r.press(cx, &chord("shift-p"));
    assert!(r.perf_open(cx));
    r.press(cx, &chord("shift-p"));
    assert!(!r.perf_open(cx));
}

/// The rail's perf button reads pressed exactly while the overlay is open, whichever
/// way it opened or closed.
#[gpui::test]
fn the_footer_button_shows_pressed_while_open(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let pressed = |cx: &mut TestAppContext| cx.read(|cx| r.rail.read(cx).perf_open());
    assert!(!pressed(cx));
    r.click(cx, ids::FOOTER_PERF);
    assert!(pressed(cx));
    r.click(cx, ids::PERF_CLOSE);
    assert!(!pressed(cx));
    r.press(cx, &chord("shift-p"));
    assert!(pressed(cx));
    r.press(cx, &chord("shift-p"));
    assert!(!pressed(cx));
}

/// A worktree name focuses its lane, switching project when it isn't the active one;
/// the overlay stays open.
#[gpui::test]
fn a_worktree_click_selects_its_lane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.press(cx, &chord("shift-p"));
    r.script_steps(cx, 4);
    r.click(cx, ids::perf_focus("worktree:my-game/alpha"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some("my-game/alpha"));
    // `proj` resolves to `proj-core`: the click names the resolved project.
    r.click(cx, ids::perf_focus("worktree:proj-core/bravo"));
    let target = cx.read(|cx| r.shell.read(cx).target().clone());
    assert_eq!(target.project.as_deref(), Some("proj"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some("proj/bravo"));
    assert!(r.perf_open(cx));
}

/// A project no rail group resolves to does nothing (React's `find` misses).
#[gpui::test]
fn an_unknown_project_does_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.press(cx, &chord("shift-p"));
    let before = cx.read(|cx| r.shell.read(cx).target().clone());
    r.mock.clear_log();
    cx.update(|cx| {
        r.shell
            .update(cx, |s, cx| s.focus_session("nowhere", "main", cx))
    });
    r.settle(cx);
    assert_eq!(cx.read(|cx| r.shell.read(cx).target().clone()), before);
    assert_eq!(r.actions(), []);
    assert!(r.perf_open(cx));
}

/// With an update banner showing and the overlay open, ten keys typed into the focused
/// pane and the output they bring re-render neither cached view; the overlay re-renders
/// once per sample.
#[gpui::test]
fn typing_re_renders_neither_the_banners_nor_the_perf_overlay(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock
        .set_update_available("0.6.0", "https://example.com/releases/0.6.0");
    r.settle(cx);
    assert!(r.exists(cx, ids::UPDATE_BANNER));
    r.press(cx, &chord("shift-p"));
    r.script_steps(cx, 4);
    assert!(r.pane_focused(cx));
    let (banners, overlay) = cx.read(|cx| {
        let s = r.shell.read(cx);
        (s.banners().clone(), s.perf_overlay().unwrap().clone())
    });
    // Baseline after a plain frame (a refresh re-renders cached views once).
    r.frame(cx);
    let counts = |cx: &mut TestAppContext| {
        cx.read(|cx| (banners.read(cx).renders(), overlay.read(cx).renders()))
    };
    let before = counts(cx);
    let from = r.n_calls(MAIN);
    // Keystrokes dispatched as the platform does, each followed by a plain frame (the
    // test window's `input` helper refreshes every view, which would hide the point).
    for key in "abcdefghij".chars() {
        r.win(cx, |w, cx| {
            let text = key.to_string();
            let mut k = Keystroke::parse_with_os(&text, cx.platform_info().os).unwrap();
            k.key_char = Some(text);
            w.dispatch_keystroke(k, cx);
        });
        r.catch_up(cx);
        r.frame(cx);
    }
    r.term.push_output(MAIN, &["typed output"]);
    r.catch_up(cx);
    r.frame(cx);
    assert_eq!(
        r.calls_since(MAIN, from).len(),
        10,
        "every key reached the pane"
    );
    assert_eq!(
        counts(cx),
        before,
        "typing re-rendered a banner or the overlay"
    );
    // A sample re-renders the overlay once, and the banners not at all.
    for _ in 0..8 {
        r.timer.advance(SCRIPT_STEP);
        cx.run_until_parked();
    }
    r.frame(cx);
    assert_eq!(counts(cx), (before.0, before.1 + 1));
}
