//! The board's intents without a window: begin in the store, run through the controller
//! over a `Demo`, fold the result, and check the recorded calls, the store and the
//! notices.

use std::sync::Arc;

use futures::executor::block_on;
use keitora_demo::{Action, ActionKind, Demo};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::tasks::TaskStatus;
use keitora_surfaces::ManualTimer;

use super::*;
use crate::board::store::intents::BoardFolded;
use crate::board::store::BoardStore;
use crate::board::QUEUED_TOAST;
use crate::store::{initial_reads, load_all, RailStore};
use crate::toast::ToastKind;

struct Rig {
    mock: Demo,
    ctl: BoardController,
    store: BoardStore,
}

/// A board over the `normal` scenario, its inputs as the rail reads them (main is the
/// actor) and its first read applied.
fn rig() -> Rig {
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
    let mut rail = RailStore::new(Arc::new(FixedClock::new(mock.now_ms())), mock.user_home());
    rail.apply_all(block_on(load_all(&mock.keitora(), initial_reads())));
    let mut store = BoardStore::new(false);
    store.set_inputs(rail.board_inputs());
    let ctl = BoardController::new(mock.keitora());
    let mut r = Rig { mock, ctl, store };
    r.settle(r.reload());
    r.mock.clear_log();
    r
}

impl Rig {
    fn reload(&self) -> BoardIntent {
        BoardIntent::Reload {
            project: self.store.inputs().project.clone(),
        }
    }

    /// Dispatch as the view does: begin, then (when it runs) the call and its fold.
    fn dispatch(&mut self, intent: BoardIntent) -> Option<BoardFolded> {
        if !self.store.begin(&intent).run {
            return None;
        }
        let (intent, done) = block_on(self.ctl.run(intent));
        Some(self.store.settle(intent, done))
    }

    fn settle(&mut self, intent: BoardIntent) -> BoardFolded {
        self.dispatch(intent).expect("it runs")
    }

    fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|l| l.action)
            .collect()
    }

    fn status(&self, id: i64) -> TaskStatus {
        self.store.task(id).expect("the task").status
    }
}

fn claim(id: i64) -> BoardIntent {
    BoardIntent::Claim {
        id,
        actor: "main".into(),
    }
}

#[test]
fn a_failed_claim_sets_the_inline_error_and_frees_the_task() {
    let mut r = rig();
    r.mock.fail_next(ActionKind::TaskClaim);
    let f = r.settle(claim(20));
    assert!(r
        .store
        .error()
        .is_some_and(|e| e.contains("injected failure")));
    assert!(f.changes.board, "the header shows the error");
    // Only inline: React's `act` doesn't toast, and nothing is read again.
    assert!(f.notices.is_empty() && !f.reload);
    assert!(!r.store.in_flight(20), "the task is free for another try");
    // The next action clears the error before its call.
    let begun = r.store.begin(&claim(20));
    assert!(begun.run && begun.changes.board);
    assert_eq!(r.store.error(), None);
}

#[test]
fn a_claim_then_a_release_reloads_after_each() {
    let mut r = rig();
    let f = r.settle(claim(20));
    assert!(f.reload && f.notices.is_empty());
    r.settle(r.reload());
    assert_eq!(r.status(20), TaskStatus::Active);
    let f = r.settle(BoardIntent::Release { id: 20 });
    assert!(f.reload);
    r.settle(r.reload());
    assert_eq!(r.status(20), TaskStatus::Open);
    let (claims, releases): (Vec<_>, Vec<_>) = r
        .actions()
        .into_iter()
        .filter(|a| matches!(a, Action::TaskClaim { .. } | Action::TaskRelease { .. }))
        .partition(|a| matches!(a, Action::TaskClaim { .. }));
    assert_eq!(
        claims,
        [Action::TaskClaim {
            id: 20,
            actor: "main".into()
        }]
    );
    assert_eq!(releases, [Action::TaskRelease { id: 20 }]);
}

#[test]
fn an_injected_dispatch_asks_for_a_fly_in_and_a_queued_one_toasts() {
    let mut r = rig();
    // bravo is idle: the task is injected and flies in.
    let f = r.settle(BoardIntent::Dispatch {
        worktree: "bravo".into(),
        id: 16,
    });
    assert_eq!(f.fly_in, Some((16, "bravo".to_string())));
    assert!(f.reload && f.notices.is_empty());
    assert_eq!(
        r.actions(),
        [Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 16
        }]
    );
    // main is busy: the task is queued and a keyed toast says so.
    let open = r
        .store
        .tasks()
        .iter()
        .find(|t| t.status == TaskStatus::Open && t.id != 16)
        .map(|t| t.id)
        .expect("an open task");
    let f = r.settle(BoardIntent::Dispatch {
        worktree: "main".into(),
        id: open,
    });
    assert_eq!(f.fly_in, None);
    let [n] = f.notices.as_slice() else {
        panic!("one notice: {:?}", f.notices)
    };
    let t = n.toast();
    assert_eq!(t.kind, ToastKind::Info);
    assert_eq!(t.key.as_deref(), Some(QUEUED_TOAST));
    assert_eq!(t.body, format!("Queued #{open} — @main busy"));
}

#[test]
fn a_failed_release_or_dispatch_toasts_and_sets_the_inline_error() {
    let mut r = rig();
    for (intent, kind) in [
        (BoardIntent::Release { id: 24 }, ActionKind::TaskRelease),
        (
            BoardIntent::Dispatch {
                worktree: "bravo".into(),
                id: 16,
            },
            ActionKind::DispatchApply,
        ),
    ] {
        r.mock.fail_next(kind);
        let f = r.settle(intent.clone());
        let [n] = f.notices.as_slice() else {
            panic!("{intent:?}: one notice: {:?}", f.notices)
        };
        let t = n.toast();
        assert_eq!(t.kind, ToastKind::Error);
        assert_eq!(Some(t.body.as_str()), r.store.error(), "{intent:?}");
        assert!(!f.reload && f.fly_in.is_none());
    }
}

#[test]
fn a_dispatch_is_ignored_while_the_same_task_has_a_call_in_flight() {
    let mut r = rig();
    let dispatch = BoardIntent::Dispatch {
        worktree: "bravo".into(),
        id: 16,
    };
    assert!(r.store.begin(&dispatch).run);
    assert!(r.store.in_flight(16));
    assert!(!r.store.begin(&dispatch).run, "a second dispatch");
    assert!(
        !r.store.begin(&BoardIntent::Release { id: 16 }).run,
        "or release"
    );
    assert!(r.store.begin(&claim(20)).run, "another task runs");
    let (intent, done) = block_on(r.ctl.run(dispatch.clone()));
    r.store.settle(intent, done);
    assert!(!r.store.in_flight(16));
    assert!(r.store.begin(&dispatch).run, "free again once it settled");
}

/// With no worktree selected there is nobody to claim as: the claim is refused.
#[test]
fn a_claim_is_refused_with_no_actor() {
    let mut r = rig();
    let mut inputs = r.store.inputs().clone();
    inputs.actor = None;
    r.store.set_inputs(inputs);
    assert!(r.dispatch(claim(20)).is_none());
    assert!(!r.store.in_flight(20));
    assert_eq!(r.actions(), []);
}

#[test]
fn a_reload_applies_its_snapshot_and_a_failed_one_shows_its_error() {
    let mut r = rig();
    assert!(
        r.dispatch(BoardIntent::Reload { project: None }).is_none(),
        "no project: nothing to read"
    );
    let before = r.store.revision();
    let f = r.settle(r.reload());
    assert!(r.store.revision() > before, "the read was applied");
    assert!(f.notices.is_empty() && !f.reload);
    // A failed read shows its error only while its project is still the active one.
    let other = BoardIntent::Reload {
        project: Some("other-proj".into()),
    };
    let done = BoardDone::Snapshot(Err(keitora_surfaces::BackendError::Failed("x".into())));
    r.store.settle(other, done.clone());
    assert_eq!(r.store.error(), None);
    r.store.settle(r.reload(), done);
    assert_eq!(r.store.error(), Some("x"));
}
