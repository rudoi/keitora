//! The resume notice line in the shell: the shown pane draws its session's line from the
//! pane overlay store, a hidden pane draws none, the line goes when its time is up, and it
//! never takes a pointer press from the terminal under it.

use keitora_surfaces::Event;
use keitora_surfaces::ResumeOutcome;

use super::*;
use crate::focus::overlay::RESUME_NOTICE_FOR;

const LINE: &str = "\u{2014} resumed previous conversation \u{2014}";

impl Rig {
    /// The pane overlay store hears a resume notice for `worktree` of my-game.
    fn resumed(&self, cx: &mut TestAppContext, worktree: &str) {
        let ev = Event::ResumeNotice {
            project: "my-game".into(),
            worktree: worktree.into(),
            outcome: ResumeOutcome::Resumed,
            fell_back: false,
        };
        cx.update(|cx| crate::pane_overlay_store::store(cx).update(cx, |s, cx| s.hear(ev, cx)));
        cx.run_until_parked();
        self.settle(cx);
    }

    fn notice_of(&self, cx: &mut TestAppContext, lane: &str) -> Option<String> {
        let pane = self.pane(cx, lane);
        cx.read(|cx| pane.read(cx).notice().map(str::to_string))
    }
}

// The shown pane draws its session's line; a notice for a hidden pane's session draws
// nothing there.
#[gpui::test]
fn the_shown_pane_draws_its_notice_and_a_hidden_one_does_not(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::lane("my-game", "alpha"));
    r.settle(cx);
    r.click(cx, ids::lane("my-game", "main"));
    r.settle(cx);
    assert_eq!(r.visible_lane(cx).as_deref(), Some(MAIN));
    r.resumed(cx, "main");
    assert_eq!(r.notice_of(cx, MAIN).as_deref(), Some(LINE));
    assert!(r.exists(cx, ids::pane_notice(MAIN)));
    assert!(r.texts(cx).iter().any(|t| t == LINE));

    r.resumed(cx, "alpha");
    assert_eq!(r.notice_of(cx, ALPHA), None, "alpha is hidden");
    assert!(!r.exists(cx, ids::pane_notice(ALPHA)));
    // Shown, alpha draws its own line.
    r.click(cx, ids::lane("my-game", "alpha"));
    r.settle(cx);
    assert_eq!(r.notice_of(cx, ALPHA).as_deref(), Some(LINE));
    assert!(r.exists(cx, ids::pane_notice(ALPHA)));
    assert_eq!(r.notice_of(cx, MAIN), None, "main is hidden now");
}

// The line goes once its time is up.
#[gpui::test]
fn the_notice_goes_after_its_time(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.resumed(cx, "main");
    assert!(r.exists(cx, ids::pane_notice(MAIN)));
    cx.executor().advance_clock(RESUME_NOTICE_FOR);
    r.settle(cx);
    assert_eq!(r.notice_of(cx, MAIN), None);
    assert!(!r.exists(cx, ids::pane_notice(MAIN)));
}

// A press on the line reaches the pane under it: the pane takes the keyboard.
#[gpui::test]
fn a_click_on_the_notice_reaches_the_pane(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.resumed(cx, "main");
    let focus = r.read_pane(cx, |p| p.focus_handle().clone());
    r.win(cx, |w, cx| w.blur(cx));
    r.win(cx, |w, _| {
        assert!(!focus.is_focused(w), "the keyboard is elsewhere")
    });
    r.click(cx, ids::pane_notice(MAIN));
    r.win(cx, |w, _| {
        assert!(focus.is_focused(w), "the press reached the pane")
    });
}
