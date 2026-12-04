//! The rail's intents without a window: begin in the store, run through the controller over
//! a `Demo`, fold the result, and check the recorded calls, the store and the notices.

use std::sync::Arc;

use futures::executor::block_on;
use keitora_demo::{Action, ActionKind, Demo, LoggedAction};
use keitora_surfaces::clock::FixedClock;
use keitora_surfaces::{DaemonRecovery, DepsRunState, ManualTimer, RecoveryPhase};

use super::*;
use crate::store::intents::{Folded, LaunchEffect};
use crate::store::{initial_reads, RailStore};
use crate::toast::ToastKind;

struct Rig {
    mock: Demo,
    ctl: RailController,
    store: RailStore,
}

fn rig(scenario: &str) -> Rig {
    let mock = Demo::named(scenario, Arc::new(ManualTimer::new())).expect("scenario");
    let mut store = RailStore::new(Arc::new(FixedClock::new(mock.now_ms())), mock.user_home());
    let ctl = RailController::new(mock.keitora());
    store.apply_all(block_on(ctl.read(initial_reads())));
    mock.clear_log();
    Rig { mock, ctl, store }
}

impl Rig {
    /// Dispatch as the view does: begin, then (when it runs) the call and its fold.
    fn dispatch(&mut self, intent: RailIntent) -> Option<Folded> {
        if !self.store.begin(&intent).run {
            return None;
        }
        Some(self.store.settle(block_on(self.ctl.run(intent))))
    }

    fn settle(&mut self, intent: RailIntent) -> Folded {
        self.dispatch(intent).expect("it runs")
    }

    fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|l: LoggedAction| l.action)
            .collect()
    }
}

fn s(v: &str) -> String {
    v.to_string()
}

/// The toasts the notices raise, as (tone, text).
fn toasts(f: &Folded) -> Vec<(ToastKind, String)> {
    f.notices
        .iter()
        .map(|n| {
            let t = n.toast();
            (t.kind, t.body)
        })
        .collect()
}

fn session_run(kind: SessionKill, worktree: &str) -> RailIntent {
    RailIntent::SessionRun {
        kind,
        resolved: s("my-game"),
        worktree: s(worktree),
    }
}

#[test]
fn a_loud_switch_toasts_and_a_quiet_one_does_not() {
    let mut r = rig("normal");
    let f = r.settle(RailIntent::SwitchProject {
        key: s("proj"),
        quiet: false,
    });
    assert_eq!(r.actions(), [Action::SetActiveProject { key: s("proj") }]);
    assert_eq!(toasts(&f), [(ToastKind::Info, s("Switched to proj."))]);
    let f = r.settle(RailIntent::SwitchProject {
        key: s("my-game"),
        quiet: true,
    });
    assert!(f.notices.is_empty(), "{:?}", f.notices);
}

/// A failed switch drops the lane focus or action parked for it, and says why.
#[test]
fn a_failed_switch_forgets_what_waited_for_it() {
    let mut r = rig("normal");
    let lane = r.store.group("proj").unwrap().lanes[0].name.clone();
    let _ = r.store.select_lane("proj", &lane);
    assert!(
        r.store.ui.pending.is_some(),
        "the lane waits for the switch"
    );
    r.mock.fail_next(ActionKind::SetActiveProject);
    let f = r.settle(RailIntent::SwitchProject {
        key: s("proj"),
        quiet: true,
    });
    assert!(r.store.ui.pending.is_none());
    let [(kind, body)] = toasts(&f).try_into().unwrap();
    assert!(kind == ToastKind::Error && body.contains("injected failure"));
}

#[test]
fn lane_actions_settle_into_a_success_or_a_failure_notice() {
    let mut r = rig("normal");
    let drive = |item, driven: &str| RailIntent::Drive {
        item,
        resolved: s("my-game"),
        driven: s(driven),
        driver: s("main"),
    };
    // A drive entry confirms what it did (`runDriveAction`).
    let f = r.settle(drive(DriveMenuItem::PauseDriver, "alpha"));
    let [(kind, body)] = toasts(&f).try_into().unwrap();
    assert_eq!(kind, ToastKind::Success);
    assert!(
        body.starts_with("Paused ") && body.ends_with("'s drive of alpha."),
        "{body}"
    );
    // A failed one says why, verbatim.
    r.mock.fail_next(ActionKind::Drive);
    let f = r.settle(drive(DriveMenuItem::Release, "alpha"));
    let [(kind, body)] = toasts(&f).try_into().unwrap();
    assert!(kind == ToastKind::Error && body.contains("injected failure"));
    // A failed terminate names the worktree (`TerminalPane.tsx`), and clears no pane.
    r.mock.fail_next(ActionKind::SessionTerminate);
    let f = r.settle(session_run(SessionKill::Terminate, "bravo"));
    let [(_, body)] = toasts(&f).try_into().unwrap();
    assert!(body.starts_with("Could not terminate bravo: "), "{body}");
    assert_eq!(f.launch, None);
    // Any other lane action toasts the backend's message.
    r.mock.fail_next(ActionKind::SessionRestart);
    let f = r.settle(session_run(SessionKill::Restart, "main"));
    let [(kind, body)] = toasts(&f).try_into().unwrap();
    assert!(kind == ToastKind::Error && body.contains("injected failure"));
    assert!(!body.starts_with("Could not"));
    assert_eq!(
        r.actions(),
        [
            Action::Drive {
                project: s("my-game"),
                driven: s("alpha"),
                action: keitora_surfaces::drive::DriveAction::Pause { paused: true }
            },
            Action::Drive {
                project: s("my-game"),
                driven: s("alpha"),
                action: keitora_surfaces::drive::DriveAction::Release
            },
            Action::SessionTerminate {
                project: s("my-game"),
                worktree: s("bravo")
            },
            Action::SessionRestart {
                project: s("my-game"),
                worktree: s("main"),
                fresh: false
            },
        ]
    );
}

/// A take-over that found nothing to take is a note, not a confirmation.
#[test]
fn a_take_over_with_nothing_to_take_is_an_info_note() {
    let mut r = rig("normal");
    let f = r.settle(RailIntent::Drive {
        item: DriveMenuItem::TakeOver,
        resolved: s("my-game"),
        driven: s("bravo"),
        driver: s("main"),
    });
    assert_eq!(
        toasts(&f),
        [(ToastKind::Info, s("No pending prompts to take over."))]
    );
}

/// A session run clears the pane's last failed launch before the call; a failed restart or
/// launch hands the pane its failure, with the lane's CLI and whether it was fresh.
#[test]
fn a_session_run_clears_the_panes_failure_and_a_failed_one_reports_it() {
    let mut r = rig("normal");
    let key = keitora_surfaces::keys::transfer_key("my-game", "main");
    for kind in [
        SessionKill::Restart,
        SessionKill::Fresh,
        SessionKill::Terminate,
    ] {
        let begun = r.store.begin(&session_run(kind, "main"));
        assert!(begun.run);
        assert_eq!(begun.launch, Some(LaunchEffect::Clear { key: key.clone() }));
    }
    let cli = r.store.lane("my-game", "main").unwrap().cli;
    r.mock.fail_next(ActionKind::SessionRestart);
    let f = r.settle(session_run(SessionKill::Fresh, "main"));
    assert_eq!(
        f.launch,
        Some(LaunchEffect::Failed {
            key: key.clone(),
            cli,
            message: s("injected failure: SessionRestart"),
            fresh: true,
        })
    );
    r.mock.fail_next(ActionKind::SessionLaunch);
    let launch = RailIntent::Launch {
        resolved: s("my-game"),
        worktree: s("main"),
        fresh: false,
    };
    assert_eq!(
        r.store.begin(&launch).launch,
        Some(LaunchEffect::Clear { key: key.clone() })
    );
    let f = r.settle(launch);
    assert!(matches!(
        f.launch,
        Some(LaunchEffect::Failed { fresh: false, .. })
    ));
    assert_eq!(f.notices.len(), 1);
    // A lane that is gone has no pane to tell.
    r.mock.fail_next(ActionKind::SessionRestart);
    let f = r.settle(session_run(SessionKill::Restart, "nowhere"));
    assert_eq!((f.launch, f.notices.len()), (None, 1));
    // One that went through reports nothing.
    let f = r.settle(session_run(SessionKill::Restart, "main"));
    assert_eq!(f, Folded::default());
}

#[test]
fn a_refused_start_fresh_follows_up_with_a_fresh_restart() {
    let mut r = rig("normal");
    // Recovery holds no entry for charlie: it refuses, and the ordinary restart does it.
    let f = r.settle(RailIntent::StartFresh {
        resolved: s("my-game"),
        worktree: s("charlie"),
    });
    let next = session_run(SessionKill::Fresh, "charlie");
    assert_eq!(f.follow, vec![next.clone()]);
    assert!(f.notices.is_empty());
    r.settle(next);
    assert_eq!(
        r.actions(),
        [
            Action::RecoveryStartFresh {
                project: s("my-game"),
                worktree: s("charlie")
            },
            Action::SessionRestart {
                project: s("my-game"),
                worktree: s("charlie"),
                fresh: true
            },
        ]
    );
}

/// A session recovery holds starts fresh in recovery's own turn: no follow-up.
#[test]
fn a_start_fresh_recovery_takes_needs_no_follow_up() {
    let mut r = rig("normal");
    r.mock.crash_server(false);
    r.mock.clear_log();
    let f = r.settle(RailIntent::StartFresh {
        resolved: s("my-game"),
        worktree: s("main"),
    });
    assert_eq!(f, Folded::default());
    assert_eq!(
        r.actions(),
        [Action::RecoveryStartFresh {
            project: s("my-game"),
            worktree: s("main")
        }]
    );
}

#[test]
fn a_failed_resume_names_the_worktree() {
    let mut r = rig("normal");
    let focus = RailIntent::RecoveryFocus {
        resolved: s("my-game"),
        worktree: s("alpha"),
    };
    assert!(r.settle(focus.clone()).notices.is_empty());
    r.mock.fail_next(ActionKind::RecoveryFocus);
    let [(kind, body)] = toasts(&r.settle(focus)).try_into().unwrap();
    assert_eq!(kind, ToastKind::Error);
    assert!(body.starts_with("Could not resume alpha: "), "{body}");
    assert_eq!(
        r.actions(),
        vec![
            Action::RecoveryFocus {
                project: s("my-game"),
                worktree: s("alpha")
            };
            2
        ]
    );
}

#[test]
fn a_direct_transfer_runs_its_call_and_toasts_a_failure() {
    let mut r = rig("normal");
    let transfer = |mode| RailIntent::TransferDirect {
        resolved: s("my-game"),
        worktree: s("alpha"),
        to: CliKind::Codex,
        mode,
        jsonl: None,
    };
    r.mock.fail_next(ActionKind::Transfer);
    let f = r.settle(transfer(TransferMode::Transfer));
    assert_eq!(f.notices.len(), 1);
    r.mock.fail_next(ActionKind::Transfer);
    let f = r.settle(transfer(TransferMode::Switch));
    assert_eq!(f.notices.len(), 1);
    assert_eq!(
        r.actions(),
        [
            Action::Transfer {
                project: s("my-game"),
                worktree: s("alpha"),
                to: CliKind::Codex,
                mode: keitora_surfaces::transfer::TransferMode::Transfer,
                jsonl: None,
            },
            Action::Transfer {
                project: s("my-game"),
                worktree: s("alpha"),
                to: CliKind::Codex,
                mode: keitora_surfaces::transfer::TransferMode::Switch,
                jsonl: None,
            },
        ]
    );
}

#[test]
fn a_transfer_preview_reads_the_transcript_and_toasts_a_failure() {
    let mut r = rig("normal");
    let preview = || RailIntent::TransferPreview {
        resolved: s("my-game"),
        worktree: s("main"),
    };
    let settled = block_on(r.ctl.run(preview()));
    assert_eq!(
        settled.done,
        Done::Preview(Ok(keitora_demo::default_preview()))
    );
    assert!(r.store.settle(settled).notices.is_empty());
    r.mock.fail_next(ActionKind::TransferPreview);
    let f = r.settle(preview());
    assert_eq!(f.notices.len(), 1);
    assert_eq!(
        r.actions(),
        vec![
            Action::TransferPreview {
                project: s("my-game"),
                worktree: s("main")
            };
            2
        ]
    );
}

#[test]
fn a_direct_transfer_hands_its_confirmed_transcript_to_the_backend() {
    let mut r = rig("normal");
    // Failed at once: the call (and what it was handed) is logged all the same.
    r.mock.fail_next(ActionKind::Transfer);
    r.settle(RailIntent::TransferDirect {
        resolved: s("my-game"),
        worktree: s("main"),
        to: CliKind::Codex,
        mode: TransferMode::Transfer,
        jsonl: Some(s("C:/Users/x/a.jsonl")),
    });
    assert_eq!(
        r.actions(),
        [Action::Transfer {
            project: s("my-game"),
            worktree: s("main"),
            to: CliKind::Codex,
            mode: TransferMode::Transfer,
            jsonl: Some(s("C:/Users/x/a.jsonl")),
        }]
    );
}

#[test]
fn removing_a_project_forgets_its_open_state_and_says_so() {
    let mut r = rig("normal");
    r.store
        .update_expanded(|s| crate::rail::expand::toggle(s, "shared-tools"));
    assert!(r.store.ui.expanded.contains("shared-tools"));
    let f = r.settle(RailIntent::RemoveProject {
        key: s("shared-tools"),
    });
    assert!(!r.store.ui.expanded.contains("shared-tools"));
    assert!(f.changes.save_expanded, "the open groups are saved again");
    assert_eq!(
        toasts(&f),
        [(
            ToastKind::Success,
            s("Removed shared-tools from the registry.")
        )]
    );
    // A failed removal keeps the open state and says why.
    r.store
        .update_expanded(|s| crate::rail::expand::toggle(s, "proj"));
    r.mock.fail_next(ActionKind::RemoveProject);
    let f = r.settle(RailIntent::RemoveProject { key: s("proj") });
    assert!(r.store.ui.expanded.contains("proj"));
    let [(kind, _)] = toasts(&f).try_into().unwrap();
    assert_eq!(kind, ToastKind::Error);
}

#[test]
fn reveal_open_and_stub_calls_toast_only_a_failure() {
    let mut r = rig("normal");
    let intents = [
        (
            RailIntent::RevealProject { key: s("proj") },
            ActionKind::RevealProjectRoot,
        ),
        (
            RailIntent::OpenLane {
                key: s("my-game"),
                name: s("main"),
                target: OpenTarget::Folder,
            },
            ActionKind::OpenWorktreeFolder,
        ),
        (
            RailIntent::OpenLane {
                key: s("my-game"),
                name: s("main"),
                target: OpenTarget::Shell,
            },
            ActionKind::OpenWorktreeShell,
        ),
    ];
    for (intent, kind) in intents {
        assert_eq!(r.settle(intent.clone()), Folded::default(), "{intent:?}");
        r.mock.fail_next(kind);
        let f = r.settle(intent.clone());
        let [(tone, body)] = toasts(&f).try_into().unwrap();
        assert!(
            tone == ToastKind::Error && body.starts_with("injected failure"),
            "{intent:?}: {body}"
        );
    }
}

#[test]
fn restart_to_finish_applies_the_returned_deps_and_clears_the_pending_flag() {
    let mut r = rig("offline");
    let mut deps = r.store.snap.deps.clone().unwrap();
    deps.run = DepsRunState::Idle;
    r.store.apply_all([crate::store::Update::Deps(deps)]);
    assert!(r.store.dock().deps.is_some(), "the line offers the restart");
    assert!(r.store.ask_restart());
    let restart = RailIntent::RestartDaemon { finish: true };
    let begun = r.store.begin(&restart);
    assert!(begun.run && begun.changes.dock_changed);
    assert!(r.store.ui.restart_requesting);
    let f = r.store.settle(block_on(r.ctl.run(restart)));
    assert_eq!(r.actions(), [Action::DepsRestartToFinish]);
    assert_eq!(f.restarted, Some(true));
    assert!(f.notices.is_empty());
    assert!(
        r.store.dock().deps.is_none(),
        "the returned deps were applied"
    );
    assert!(!r.store.ui.restart_pending && !r.store.ui.restart_requesting);
    assert!(r.store.ask_restart(), "a later restart can start");
}

#[test]
fn a_failed_restart_names_what_it_restarted_and_reports_it_did_not_go_through() {
    for (finish, kind, prefix) in [
        (
            false,
            ActionKind::DaemonRestart,
            "Could not restart daemon: ",
        ),
        (
            true,
            ActionKind::DepsRestartToFinish,
            "Could not restart herdr: ",
        ),
    ] {
        let mut r = rig("offline");
        assert!(r.store.ask_restart());
        r.mock.fail_next(kind);
        let f = r.settle(RailIntent::RestartDaemon { finish });
        assert_eq!(f.restarted, Some(false));
        let [(tone, body)] = toasts(&f).try_into().unwrap();
        assert!(
            tone == ToastKind::Error && body.starts_with(prefix),
            "{body}"
        );
        assert!(!r.store.ui.restart_pending && !r.store.ui.restart_requesting);
    }
}

/// While a restart is under way (recovery reports it), a restart is refused: nothing is
/// called and the pending flag is dropped, so the button comes back once it can help.
#[test]
fn a_restart_is_refused_while_one_is_under_way() {
    let mut r = rig("offline");
    assert!(r.store.ask_restart());
    assert!(!r.store.ask_restart(), "one at a time");
    r.store
        .apply_all([crate::store::Update::Recovery(DaemonRecovery {
            phase: RecoveryPhase::Restarting,
            ..DaemonRecovery::healthy()
        })]);
    assert!(r
        .dispatch(RailIntent::RestartDaemon { finish: false })
        .is_none());
    assert_eq!(r.actions(), []);
    assert!(!r.store.ui.restart_pending && !r.store.ui.restart_requesting);
    assert!(
        !r.store.ask_restart(),
        "nothing to restart until it settles"
    );
}
