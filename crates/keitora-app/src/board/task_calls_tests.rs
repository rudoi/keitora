//! The task calls without a window: what each answer asks of the inspector or the form,
//! and that the controller's call reaches the backend as the call it names.

use std::sync::Arc;

use futures::executor::block_on;
use keitora_demo::{Action, ActionKind, Demo};
use keitora_surfaces::tasks::{Priority, TaskUpdatePatch};
use keitora_surfaces::{BackendError, ManualTimer};

use super::*;
use crate::board::controller::BoardController;

fn ok() -> TaskCallDone {
    TaskCallDone::Unit(Ok(()))
}

fn failed(msg: &str) -> TaskCallDone {
    TaskCallDone::Unit(Err(BackendError::Invalid(msg.into())))
}

fn done() -> TaskCall {
    TaskCall::Done {
        id: 20,
        actor: "main".into(),
    }
}

fn create() -> TaskCall {
    TaskCall::Create {
        title: "a task".into(),
        description: String::new(),
        priority: Priority::Normal,
        tags: vec!["ui".into()],
    }
}

fn update() -> TaskCall {
    TaskCall::Update {
        id: 20,
        patch: TaskUpdatePatch {
            title: Some("renamed".into()),
            ..Default::default()
        },
    }
}

#[test]
fn a_successful_action_reloads_the_board_and_clears_nothing_else() {
    for call in [
        done(),
        TaskCall::Unclaim {
            id: 20,
            actor: "main".into(),
        },
    ] {
        let out = fold(&call, ok(), true);
        assert_eq!(
            out,
            TaskOutcome {
                reload: true,
                ..TaskOutcome::default()
            },
            "{call:?}"
        );
    }
}

#[test]
fn a_failed_call_returns_its_message() {
    for call in [done(), TaskCall::Delete { id: 20 }, create(), update()] {
        let out = fold(&call, failed("refused"), true);
        assert_eq!(
            out,
            TaskOutcome {
                error: Some("refused".into()),
                ..TaskOutcome::default()
            },
            "{call:?}"
        );
    }
}

#[test]
fn a_delete_deselects_only_the_task_still_selected() {
    let call = TaskCall::Delete { id: 20 };
    let still = fold(&call, ok(), true);
    assert!(still.reload && still.deselect);
    let elsewhere = fold(&call, ok(), false);
    assert!(
        elsewhere.reload && !elsewhere.deselect,
        "that selection stays"
    );
    // A failed delete of a task no longer selected says nothing.
    assert_eq!(
        fold(&call, failed("depended on"), false),
        TaskOutcome::default()
    );
}

#[test]
fn a_saved_create_or_update_closes_the_form() {
    for call in [create(), update()] {
        let out = fold(&call, ok(), false);
        assert_eq!(
            out,
            TaskOutcome {
                close_form: true,
                ..TaskOutcome::default()
            },
            "{call:?}"
        );
    }
}

#[test]
fn a_detail_read_carries_the_detail_or_keeps_the_one_shown() {
    let call = TaskCall::Get { id: 20 };
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
    let ctl = BoardController::new(mock.keitora());
    let done = block_on(ctl.call(&call));
    let TaskCallDone::Detail(Ok(Some(detail))) = done.clone() else {
        panic!("a detail: {done:?}");
    };
    assert_eq!(detail.task.id, 20);
    assert_eq!(fold(&call, done, true).detail, Some(Some(*detail)));
    let missing = TaskCallDone::Detail(Ok(None));
    assert_eq!(fold(&call, missing, true).detail, Some(None));
    let err = TaskCallDone::Detail(Err(BackendError::Unavailable("down".into())));
    let out = fold(&call, err, true);
    assert_eq!(out.detail, None, "the detail on screen stays");
    assert_eq!(out.error.as_deref(), Some("down"));
}

#[test]
fn each_call_reaches_the_backend_as_the_call_it_names() {
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
    let ctl = BoardController::new(mock.keitora());
    block_on(mock.keitora().tasks.task_claim(20, "main")).expect("a claim");
    mock.clear_log();
    let calls = [
        (done(), ActionKind::TaskDone),
        (
            TaskCall::Unclaim {
                id: 12,
                actor: "main".into(),
            },
            ActionKind::TaskUnclaim,
        ),
        (update(), ActionKind::TaskUpdate),
        (create(), ActionKind::TaskNew),
    ];
    for (call, kind) in &calls {
        let done = block_on(ctl.call(call));
        assert_eq!(done, ok(), "{call:?}");
        let last = mock.action_log().pop().expect("recorded").action;
        assert_eq!(last.kind(), *kind, "{call:?}");
    }
    let log: Vec<Action> = mock.action_log().into_iter().map(|l| l.action).collect();
    assert_eq!(
        log[0],
        Action::TaskDone {
            id: 20,
            actor: "main".into()
        }
    );
    // A failure comes back as the call's error.
    mock.fail_next(ActionKind::TaskDelete);
    let done = block_on(ctl.call(&TaskCall::Delete { id: 20 }));
    assert!(fold(&TaskCall::Delete { id: 20 }, done, true)
        .error
        .is_some());
}
