//! The deps intents without a window: what each answer asks of the controller, and that
//! each intent reaches the backend as the call it names.

use std::sync::Arc;

use futures::executor::block_on;
use keitora_demo::{Action, ActionKind, Demo};
use keitora_surfaces::ManualTimer;

use super::*;
use crate::deps_ctl::fixtures;
use crate::toast::ToastKind;

fn boom() -> BackendError {
    BackendError::Failed("boom".into())
}

fn toasts(f: &DepsFolded) -> Vec<(ToastKind, String)> {
    f.notices
        .iter()
        .map(|n| {
            let t = n.toast();
            (t.kind, t.body)
        })
        .collect()
}

fn error(prefix: &str) -> Vec<(ToastKind, String)> {
    vec![(ToastKind::Error, format!("{prefix}: boom"))]
}

#[test]
fn a_recheck_or_a_pin_writes_its_snapshot_back() {
    let s = fixtures::too_old(0);
    for intent in [
        DepsIntent::Recheck { quiet: false },
        DepsIntent::Recheck { quiet: true },
        DepsIntent::SetHerdrBin { path: None },
        DepsIntent::SetHerdrBin {
            path: Some("D:/tools/herdr.exe".into()),
        },
    ] {
        let f = settle(&intent, DepsDone::Status(Ok(Box::new(s.clone()))));
        assert_eq!(f.write_back.as_ref(), Some(&s), "{intent:?}");
        assert!(f.notices.is_empty(), "{intent:?}");
    }
}

#[test]
fn each_failure_says_why_after_its_prefix() {
    let cases = [
        (
            DepsIntent::Install {
                tier: None,
                confirm_overwrite: false,
            },
            DepsDone::Unit(Err(boom())),
            INSTALL_FAILED,
        ),
        (
            DepsIntent::Recheck { quiet: false },
            DepsDone::Status(Err(boom())),
            RECHECK_FAILED,
        ),
        (
            DepsIntent::SetHerdrBin { path: None },
            DepsDone::Status(Err(boom())),
            CLEAR_PIN_FAILED,
        ),
        (
            DepsIntent::SetHerdrBin {
                path: Some("D:/tools/herdr.exe".into()),
            },
            DepsDone::Status(Err(boom())),
            PIN_FAILED,
        ),
        (
            DepsIntent::Details,
            DepsDone::Text(Err(boom())),
            DETAILS_FAILED,
        ),
    ];
    for (intent, done, prefix) in cases {
        let f = settle(&intent, done);
        assert_eq!(toasts(&f), error(prefix), "{intent:?}");
        assert!(
            f.write_back.is_none() && f.clipboard.is_none(),
            "{intent:?}"
        );
    }
}

#[test]
fn a_quiet_recheck_a_doctor_read_and_a_snooze_fail_silently() {
    for (intent, done) in [
        (
            DepsIntent::Recheck { quiet: true },
            DepsDone::Status(Err(boom())),
        ),
        (DepsIntent::Doctor, DepsDone::Rows(Err(boom()))),
        (DepsIntent::SnoozeUpgrade, DepsDone::Unit(Err(boom()))),
    ] {
        assert_eq!(settle(&intent, done), DepsFolded::default(), "{intent:?}");
    }
}

#[test]
fn details_go_to_the_clipboard_with_a_toast() {
    let f = settle(&DepsIntent::Details, DepsDone::Text(Ok("report".into())));
    assert_eq!(f.clipboard.as_deref(), Some("report"));
    assert_eq!(
        toasts(&f),
        [(ToastKind::Success, DETAILS_COPIED.to_string())]
    );
}

#[test]
fn each_intent_reaches_the_backend_as_the_call_it_names() {
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
    let settings = Arc::clone(&mock.keitora().settings);
    let rows = block_on(run(settings.as_ref(), &DepsIntent::Doctor));
    let f = settle(&DepsIntent::Doctor, rows);
    assert!(f.rows.is_some(), "the doctor's rows");
    mock.clear_log();
    for (intent, kind) in [
        (
            DepsIntent::Recheck { quiet: false },
            ActionKind::DepsRecheck,
        ),
        (DepsIntent::SnoozeUpgrade, ActionKind::DepsSnoozeUpgrade),
        (
            DepsIntent::SetHerdrBin { path: None },
            ActionKind::DepsSetHerdrBin,
        ),
    ] {
        let _ = block_on(run(settings.as_ref(), &intent));
        let last: Action = mock.action_log().pop().expect("recorded").action;
        assert_eq!(last.kind(), kind, "{intent:?}");
    }
}
