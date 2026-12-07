//! A session's failed launch on its pane: the spawn-failed screen names the CLI and says why,
//! a launch stopped by the CLI's update screen offers the update, and the restart buttons
//! repeat a failed transfer launch's flavour.

use super::*;
use crate::board::lane_state::PendingAction;
use crate::focus::launch_failure::LaunchFailure;
use keitora_demo::ActionKind;
use keitora_surfaces::BackendError;
use keitora_surfaces::CliKind;

/// A session-backed rig whose `main` has no session yet: its pane fails to open.
fn no_session(cx: &mut TestAppContext) -> (Rig, Arc<Sessions>) {
    let sessions = Arc::new(Sessions::default());
    let src = sessions.clone();
    let r = open_terminals(cx, "normal", StateFile::memory(), move |_| {
        Terminals::Live(src.clone())
    });
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::SpawnFailed));
    (r, sessions)
}

fn launch(r: &Rig, cx: &mut TestAppContext) {
    cx.update(|cx| {
        r.model.update(cx, |v, cx| {
            v.lane_action(
                "my-game",
                Some("main"),
                PendingAction::Launch { fresh: false },
                cx,
            )
        })
    });
    r.settle(cx);
}

fn restarts(r: &Rig) -> Vec<bool> {
    r.mock
        .action_log()
        .iter()
        .filter_map(|l| match &l.action {
            Action::SessionRestart {
                worktree, fresh, ..
            } if worktree == "main" => Some(*fresh),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_failed_launch_names_the_cli_and_shows_why(cx: &mut TestAppContext) {
    let (r, _sessions) = no_session(cx);
    r.mock.refuse_next(
        ActionKind::SessionLaunch,
        BackendError::Failed("the server is down".into()),
    );
    launch(&r, cx);
    let texts = r.texts(cx);
    assert!(
        texts
            .iter()
            .any(|t| t == "Failed to launch claude — is it on PATH?"),
        "{texts:?}"
    );
    assert!(texts.iter().any(|t| t == "the server is down"), "{texts:?}");
    assert!(
        !texts.iter().any(|t| t.contains("scratch pane")),
        "{texts:?}"
    );
    // A launch that then starts clears it: the scratch copy is back for the next failure.
    launch(&r, cx);
    let texts = r.texts(cx);
    assert!(
        !texts.iter().any(|t| t.contains("is it on PATH")),
        "{texts:?}"
    );
}

#[gpui::test]
fn a_launch_stopped_by_the_cli_s_update_screen_offers_the_update(cx: &mut TestAppContext) {
    let (r, _sessions) = no_session(cx);
    r.mock.refuse_next(
        ActionKind::SessionLaunch,
        BackendError::Failed("AgentUpdatePrompt: codex".into()),
    );
    launch(&r, cx);
    let texts = r.texts(cx);
    assert!(
        texts
            .iter()
            .any(|t| t == "Codex wants to update before it starts"),
        "{texts:?}"
    );
    let update = ids::pane_button(MAIN, OverlayButton::UpdateAgent(CliKind::Codex).id());
    assert!(r.exists(cx, update.clone()));
    assert!(r.exists(cx, ids::pane_button(MAIN, OverlayButton::RetryLaunch.id())));
    r.click(cx, update);
    r.settle(cx);
    assert!(
        r.texts(cx).iter().any(|t| t == "Update Codex"),
        "the update dialog opened: {:?}",
        r.texts(cx)
    );
}

#[gpui::test]
fn restarting_after_a_failed_fresh_transfer_keeps_it_fresh(cx: &mut TestAppContext) {
    let (r, _sessions) = no_session(cx);
    let failed = |fresh| LaunchFailure {
        cli: CliKind::Codex,
        error: "the server is down".into(),
        transfer: true,
        fresh,
    };
    cx.update(|cx| {
        crate::pane_overlay_store::store(cx)
            .update(cx, |s, cx| s.launch_failed(MAIN, failed(true), cx))
    });
    r.settle(cx);
    let pane = r.visible(cx).unwrap();
    let press = |cx: &mut TestAppContext, b: OverlayButton| {
        cx.update(|cx| pane.update(cx, |p, cx| p.press(b, cx)));
        r.settle(cx);
        if r.exists(cx, ids::CONFIRM_OK) {
            r.click(cx, ids::CONFIRM_OK);
            r.settle(cx);
        }
    };
    press(cx, OverlayButton::KillRestart);
    assert_eq!(
        restarts(&r),
        [true],
        "the transfer came over fresh: stays fresh"
    );
    // A plain failure restarts as chosen.
    cx.update(|cx| {
        crate::pane_overlay_store::store(cx).update(cx, |s, cx| {
            let plain = LaunchFailure {
                transfer: false,
                ..failed(true)
            };
            s.launch_failed(MAIN, plain, cx)
        })
    });
    r.settle(cx);
    assert_eq!(cx.read(|cx| pane.read(cx).status()), Status::SpawnFailed);
    press(cx, OverlayButton::KillRestart);
    assert_eq!(
        restarts(&r),
        [true, false],
        "a plain failure restarts as chosen"
    );
}

#[gpui::test]
fn a_running_session_clears_its_failed_launch(cx: &mut TestAppContext) {
    let (r, sessions) = no_session(cx);
    r.mock.refuse_next(
        ActionKind::SessionLaunch,
        BackendError::Failed("the server is down".into()),
    );
    launch(&r, cx);
    assert!(cx.read(|cx| crate::pane_overlay_store::store(cx)
        .read(cx)
        .launch_failure(MAIN)
        .is_some()));
    sessions.change(MAIN, true);
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Running));
    assert_eq!(
        cx.read(|cx| crate::pane_overlay_store::store(cx)
            .read(cx)
            .launch_failure(MAIN)
            .cloned()),
        None
    );
}

#[gpui::test]
fn a_terminated_lane_s_failed_launch_keeps_its_launch_buttons(cx: &mut TestAppContext) {
    let r = open_terminals(cx, "normal", StateFile::memory(), |term| {
        Terminals::Live(Arc::new(SessionBacked(term.clone())))
    });
    r.settle(cx);
    let pane = r.visible(cx).unwrap();
    cx.update(|cx| pane.update(cx, |p, cx| p.set_terminated(true, cx)));
    r.settle(cx);
    assert_eq!(r.status(cx), Some(Status::Terminated));
    r.mock.refuse_next(
        ActionKind::SessionLaunch,
        BackendError::Failed("AgentUpdatePrompt: claude".into()),
    );
    launch(&r, cx);
    assert_eq!(
        r.status(cx),
        Some(Status::Terminated),
        "a launch never restarts it"
    );
    assert!(r
        .texts(cx)
        .iter()
        .any(|t| t == "Claude wants to update before it starts"));
    let launches = |r: &Rig| {
        r.mock
            .action_log()
            .iter()
            .filter(|l| matches!(l.action, Action::SessionLaunch { .. }))
            .count()
    };
    let before = launches(&r);
    r.click(cx, ids::pane_button(MAIN, OverlayButton::RetryLaunch.id()));
    r.settle(cx);
    assert_eq!(launches(&r), before + 1, "Retry launches it again");
    assert_eq!(restarts(&r), Vec::<bool>::new(), "never a restart");
    // Terminating it clears the failure.
    r.mock.refuse_next(
        ActionKind::SessionLaunch,
        BackendError::Failed("the server is down".into()),
    );
    launch(&r, cx);
    assert!(r.texts(cx).iter().any(|t| t.contains("is it on PATH")));
    cx.update(|cx| {
        r.model.update(cx, |v, cx| {
            v.lane_action("my-game", Some("main"), PendingAction::Terminate, cx)
        })
    });
    r.settle(cx);
    if r.exists(cx, ids::CONFIRM_OK) {
        r.click(cx, ids::CONFIRM_OK);
        r.settle(cx);
    }
    assert_eq!(
        cx.read(|cx| crate::pane_overlay_store::store(cx)
            .read(cx)
            .launch_failure(MAIN)
            .cloned()),
        None
    );
}
