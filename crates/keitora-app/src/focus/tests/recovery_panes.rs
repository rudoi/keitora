//! The per-pane recovery UI in the shell: a crash turns the panes recovery holds into
//! recovering panes saying where their session stands, Start fresh shows only for a session
//! recovery queued, a suspended pane offers Resume and Start fresh, and a click on it, its
//! Resume button and its becoming the active pane each ask recovery to resume it.

use crate::banners::recovery::{pane_recovery_state, recovery_item, recovery_pane_message};
use keitora_surfaces::{DaemonRecovery, RecoveryItemState, RecoveryPhase, RecoveryQueueItem};

use super::*;

const WAITING: &str = "Waiting for its turn to resume\u{2026}";
const RESUMING: &str = "Resuming your conversation\u{2026}";
const MEMORY: &str = "Waiting for memory \u{2014} your session will resume automatically";
const SUSPENDED: &str = "Suspended after herdr crash \u{2014} click to resume";

fn queued(worktree: &str, state: RecoveryItemState) -> RecoveryQueueItem {
    RecoveryQueueItem {
        project: "my-game".into(),
        worktree: worktree.into(),
        state,
    }
}

impl Rig {
    /// The recovery snapshot the rail holds.
    fn recovery(&self, cx: &mut TestAppContext) -> DaemonRecovery {
        cx.read(|cx| self.model.read(cx).store().recovery().cloned())
            .unwrap_or_else(DaemonRecovery::healthy)
    }

    /// Let the shell hear the mock's events, then settle.
    fn heard(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        self.settle(cx);
    }

    /// One recovery tick of the mock.
    fn recovery_tick(&self, cx: &mut TestAppContext) {
        self.mock.tick();
        self.heard(cx);
    }

    /// Store `r` as the mock's recovery snapshot.
    fn set_recovery(&self, cx: &mut TestAppContext, r: DaemonRecovery) {
        self.mock.set_recovery(r);
        self.heard(cx);
    }

    /// my-game's `worktree` parked suspended, recovery otherwise idle.
    fn suspend(&self, cx: &mut TestAppContext, worktree: &str) {
        let mut r = DaemonRecovery::healthy();
        r.queue = vec![queued(worktree, RecoveryItemState::Suspended)];
        self.set_recovery(cx, r);
    }

    fn pane_status(&self, cx: &mut TestAppContext, lane: &str) -> Status {
        let pane = self.pane(cx, lane);
        cx.read(|cx| pane.read(cx).status())
    }

    /// The `recovery_focus` calls since the log was cleared.
    fn focuses(&self) -> Vec<String> {
        self.actions()
            .into_iter()
            .filter_map(|a| match a {
                Action::RecoveryFocus { project, worktree } => {
                    Some(format!("{project}/{worktree}"))
                }
                _ => None,
            })
            .collect()
    }

    fn has_button(&self, cx: &mut TestAppContext, lane: &str, b: OverlayButton) -> bool {
        self.exists(cx, ids::pane_button(lane, b.id()))
    }
}

// A crash turns the shown pane recovering, saying what recovery is doing with its session
// at each step, and it runs again once recovery is healthy.
#[gpui::test]
fn a_crash_shows_the_pane_recovering_until_healthy(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    assert_eq!(r.status(cx), Some(Status::Running));
    r.mock.crash_server(false);
    r.heard(cx);
    let mut seen = Vec::new();
    for _ in 0..8 {
        let info = r.recovery(cx);
        if info.phase == RecoveryPhase::Healthy {
            break;
        }
        let item = recovery_item(&info, "my-game", "main");
        let message = recovery_pane_message(&info, item);
        assert_eq!(r.status(cx), Some(Status::Recovering), "{:?}", info.phase);
        assert_eq!(
            r.read_pane(cx, |p| p.recovery()),
            pane_recovery_state(&info, "my-game", "main")
        );
        assert!(
            r.texts(cx).iter().any(|t| t == message),
            "{:?}: {message}",
            info.phase
        );
        // main's session is queued: it can start fresh.
        assert!(r.has_button(cx, MAIN, OverlayButton::RecoveryStartFresh));
        assert!(!r.has_button(cx, MAIN, OverlayButton::RecoveryResume));
        seen.push(message);
        r.recovery_tick(cx);
    }
    assert_eq!(r.recovery(cx).phase, RecoveryPhase::Healthy);
    assert!(
        seen.contains(&WAITING) && seen.contains(&RESUMING),
        "{seen:?}"
    );
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(r.read_pane(cx, |p| p.recovery()), None);
    assert!(!r.exists(cx, ids::pane_overlay(MAIN)));
    // Nothing in this run asked recovery for anything.
    assert!(r.focuses().is_empty());
}

// While recovery waits for memory, a queued session's pane waits for its turn and offers
// Start fresh, which asks first: Cancel calls nothing, Confirm hands it to recovery.
#[gpui::test]
fn a_queued_pane_waits_its_turn_and_starts_fresh_after_a_confirm(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.crash_server(true);
    r.heard(cx);
    r.recovery_tick(cx);
    assert_eq!(r.recovery(cx).phase, RecoveryPhase::AwaitHeadroom);
    assert_eq!(r.status(cx), Some(Status::Recovering));
    assert!(r.texts(cx).iter().any(|t| t == WAITING));
    assert!(r.exists(cx, "pane-spinner"));
    assert!(r.has_button(cx, MAIN, OverlayButton::RecoveryStartFresh));

    r.mock.clear_log();
    r.click(
        cx,
        ids::pane_button(MAIN, OverlayButton::RecoveryStartFresh.id()),
    );
    assert!(r.exists(cx, ids::CONFIRM_OK), "Start fresh asks first");
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(r.actions().is_empty(), "declined: nothing called");

    r.click(
        cx,
        ids::pane_button(MAIN, OverlayButton::RecoveryStartFresh.id()),
    );
    r.click(cx, ids::CONFIRM_OK);
    assert_eq!(
        r.actions(),
        [Action::RecoveryStartFresh {
            project: "my-game".into(),
            worktree: "main".into()
        }],
        "recovery held it: no ordinary restart"
    );
}

// A recovering pane recovery has not queued says it waits for memory, without Start fresh.
#[gpui::test]
fn a_recovering_pane_without_an_entry_offers_nothing(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let mut down = DaemonRecovery::healthy();
    down.phase = RecoveryPhase::Down;
    r.set_recovery(cx, down);
    assert_eq!(r.status(cx), Some(Status::Recovering));
    assert!(r.texts(cx).iter().any(|t| t == MEMORY));
    assert!(!r.has_button(cx, MAIN, OverlayButton::RecoveryStartFresh));
    assert!(!r.has_button(cx, MAIN, OverlayButton::RecoveryResume));
    // Healthy again, it runs.
    r.set_recovery(cx, DaemonRecovery::healthy());
    assert_eq!(r.status(cx), Some(Status::Running));
}

// A suspended pane (shown in the grid, not the selected one) offers Resume and Start fresh;
// its Resume button, a click on its overlay and its becoming the active pane each resume it
// once.
#[gpui::test]
fn a_suspended_pane_resumes_on_its_button_a_click_or_focus(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.click(cx, ids::view_button("grid"));
    r.mock.clear_log();
    r.suspend(cx, "alpha");
    assert_eq!(r.pane_status(cx, ALPHA), Status::Suspended);
    assert!(r.texts(cx).iter().any(|t| t == SUSPENDED));
    assert!(r.has_button(cx, ALPHA, OverlayButton::RecoveryResume));
    assert!(r.has_button(cx, ALPHA, OverlayButton::RecoveryStartFresh));
    // main is not suspended, and alpha is not the active pane: nothing resumed yet.
    assert_eq!(r.pane_status(cx, MAIN), Status::Running);
    assert!(r.focuses().is_empty());

    // The Resume button (its press is not also a click on the overlay).
    r.click(
        cx,
        ids::pane_button(ALPHA, OverlayButton::RecoveryResume.id()),
    );
    assert_eq!(r.focuses(), ["my-game/alpha"]);

    // A click anywhere on the overlay.
    r.suspend(cx, "alpha");
    r.mock.clear_log();
    r.click(cx, ids::pane_overlay(ALPHA));
    assert_eq!(r.focuses(), ["my-game/alpha"]);

    // Its Start fresh asks first.
    r.suspend(cx, "alpha");
    r.mock.clear_log();
    r.click(
        cx,
        ids::pane_button(ALPHA, OverlayButton::RecoveryStartFresh.id()),
    );
    assert!(r.exists(cx, ids::CONFIRM_OK));
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(r.actions().is_empty());

    // Becoming the selected lane's pane resumes it, once.
    r.click(cx, ids::lane("my-game", "alpha"));
    assert_eq!(r.visible_lane(cx).as_deref(), Some(ALPHA));
    assert_eq!(r.focuses(), ["my-game/alpha"]);
}

// The selected pane resumes as soon as its session is suspended.
#[gpui::test]
fn the_active_pane_resumes_when_suspended(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    r.mock.clear_log();
    r.suspend(cx, "main");
    assert_eq!(r.focuses(), ["my-game/main"]);
    // The mock now resumes it first: the pane recovers rather than waiting.
    assert_eq!(r.status(cx), Some(Status::Recovering));
    assert!(r.texts(cx).iter().any(|t| t == RESUMING));
}
