//! The pane overlays' seam on the mock: the scripted transfer and switch, cancel, the hooks
//! and the agent update events. Futures are polled with `now_or_never` between script steps,
//! so nothing here needs an executor or a timer.

use futures::executor::block_on;
use futures::FutureExt;
use keitora_surfaces::transfer::{TransferOutcome, TransferPhase};

use keitora_surfaces::{
    AgentUpdates as _, EventReceiver, Events as _, Projects as _, Sessions as _,
};

use super::*;
use keitora_surfaces::ManualTimer;

fn mock(name: &str) -> Demo {
    Demo::named(name, Arc::new(ManualTimer::new())).unwrap()
}

fn drain(rx: &mut EventReceiver) -> Vec<Event> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

/// The progress phases among `events`, in order.
fn phases(events: &[Event]) -> Vec<TransferPhase> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::TransferProgress(p) => Some(p.phase),
            _ => None,
        })
        .collect()
}

fn poll<T>(fut: &mut BackendFuture<T>) -> Option<BackendResult<T>> {
    fut.now_or_never()
}

fn worktree_cli(m: &Demo, wt: &str) -> CliKind {
    block_on(m.worktrees())
        .unwrap()
        .worktrees
        .into_iter()
        .find(|w| w.name == wt)
        .unwrap()
        .cli
}

fn activity_cli(m: &Demo, wt: &str) -> String {
    block_on(m.worktree_activity())
        .unwrap()
        .into_iter()
        .find(|a| a.project == "my-game" && a.worktree == wt)
        .unwrap()
        .cli
}

/// Steps the default Claude→Codex script takes to its end.
const CODEX_STEPS: u32 = 1 + 2 + 2 + 2 + 3 + 2 + 2 + 2;

// The default import walks every phase in order, then resolves `Imported`.
#[test]
fn a_claude_to_codex_transfer_walks_its_phases_then_resolves_imported() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(m.scripts_active(), "a registered transfer steps the driver");
    m.step_scripts(CODEX_STEPS - 1);
    assert!(poll(&mut fut).is_none(), "not done one step early");
    let events = drain(&mut rx);
    use TransferPhase::*;
    assert_eq!(
        phases(&events),
        [
            Preflight,
            StartingCodex,
            Initializing,
            Importing,
            AwaitingCompletion,
            ReadingLedger,
            Persisting
        ]
    );
    let importing = events.iter().find_map(|e| match e {
        Event::TransferProgress(p) if p.phase == Importing => Some(p.clone()),
        _ => None,
    });
    let importing = importing.unwrap();
    assert_eq!(
        (importing.project.as_str(), importing.worktree.as_str()),
        ("my-game", "main")
    );
    assert_eq!(
        importing.message.as_deref(),
        Some("Imported 12 of 40 turns")
    );
    assert_eq!(importing.elapsed_ms, (1 + 2 + 2 + 2) * 250_u64);
    m.step_scripts(1);
    assert_eq!(
        poll(&mut fut).unwrap().unwrap(),
        TransferOutcome::Imported {
            thread_id: "mock-thread-1".into()
        }
    );
    assert!(!m.scripts_active());
    assert_eq!(m.transfers_in_flight(), 0);
}

// Success persists the new CLI where the mock keeps it and says the worktrees changed.
#[test]
fn a_successful_transfer_persists_the_cli() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(CODEX_STEPS);
    assert!(poll(&mut fut).unwrap().is_ok());
    assert_eq!(worktree_cli(&m, "main"), CliKind::Codex);
    assert_eq!(activity_cli(&m, "main"), "codex");
    assert!(drain(&mut rx).contains(&Event::WorktreesChanged));
}

// Codex to Claude has no import progress: `Done` after eight steps.
#[test]
fn a_codex_to_claude_transfer_resolves_done_without_progress() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let mut fut = m.transfer(
        "my-game",
        "alpha",
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(7);
    assert!(poll(&mut fut).is_none());
    m.step_scripts(1);
    assert_eq!(poll(&mut fut).unwrap().unwrap(), TransferOutcome::Done);
    assert!(phases(&drain(&mut rx)).is_empty());
    assert_eq!(worktree_cli(&m, "alpha"), CliKind::Claude);
}

// A switch resolves `Switched` from the worktree's old CLI after two steps.
#[test]
fn a_switch_resolves_switched_with_the_old_cli() {
    let m = mock("normal");
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    m.step_scripts(1);
    assert!(poll(&mut fut).is_none());
    m.step_scripts(1);
    assert_eq!(
        poll(&mut fut).unwrap().unwrap(),
        TransferOutcome::Switched {
            from: CliKind::Claude,
            to: CliKind::Antigravity
        }
    );
    assert_eq!(worktree_cli(&m, "main"), CliKind::Antigravity);
    let log: Vec<ActionKind> = m.action_log().iter().map(|l| l.action.kind()).collect();
    assert_eq!(log, [ActionKind::Transfer]);
}

// Cancel mid-import: no event of its own, then `Cancelled`, nothing persisted.
#[test]
fn cancel_mid_import_resolves_cancelled_and_persists_nothing() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(3);
    drain(&mut rx);
    block_on(m.cancel_transfer("my-game", "main")).unwrap();
    assert_eq!(drain(&mut rx), [], "a cancel tells nothing");
    m.step_scripts(1);
    assert_eq!(poll(&mut fut).unwrap().unwrap(), TransferOutcome::Cancelled);
    assert_eq!(worktree_cli(&m, "main"), CliKind::Claude);
    assert!(!drain(&mut rx).contains(&Event::WorktreesChanged));
    assert_eq!(m.transfers_in_flight(), 0);
}

// Once the import persists, a cancel changes nothing.
#[test]
fn cancel_after_persisting_is_a_no_op() {
    let m = mock("normal");
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(CODEX_STEPS - 1);
    block_on(m.cancel_transfer("my-game", "main")).unwrap();
    m.step_scripts(1);
    assert!(matches!(
        poll(&mut fut).unwrap().unwrap(),
        TransferOutcome::Imported { .. }
    ));
    // Nothing in flight: also fine.
    block_on(m.cancel_transfer("my-game", "bravo")).unwrap();
    let kinds: Vec<ActionKind> = m.action_log().iter().map(|l| l.action.kind()).collect();
    assert_eq!(
        kinds,
        [
            ActionKind::Transfer,
            ActionKind::CancelTransfer,
            ActionKind::CancelTransfer
        ]
    );
}

// One transfer or switch at a time per worktree.
#[test]
fn a_second_transfer_or_switch_for_the_same_worktree_is_refused() {
    let m = mock("normal");
    let _first = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    let mut again = m.transfer(
        "my-game",
        "main",
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    let err = poll(&mut again).unwrap().unwrap_err();
    assert_eq!(
        err,
        BackendError::Failed(
            "a transfer or switch is already in progress for this worktree".into()
        )
    );
    assert_eq!(m.transfers_in_flight(), 1);
}

// An armed failure fails at once and registers nothing.
#[test]
fn fail_next_fails_a_transfer_at_once() {
    let m = mock("normal");
    m.fail_next(ActionKind::Transfer);
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(poll(&mut fut).unwrap().is_err());
    assert_eq!(m.transfers_in_flight(), 0);
    assert!(!m.scripts_active());
}

// A script with no end hangs: refused for its key, cancellable, and the driver parks.
#[test]
fn a_hanging_script_never_resolves_and_lets_the_driver_park() {
    let m = mock("normal");
    m.set_transfer_script(TransferScript {
        steps: vec![(1, TransferPhase::Importing, Some("half".into()))],
        end: None,
        end_wait: 1,
    });
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(1);
    assert!(!m.scripts_active(), "nothing left to step");
    m.step_scripts(20);
    assert!(poll(&mut fut).is_none());
    assert_eq!(m.transfers_in_flight(), 1);
    let mut again = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(poll(&mut again).unwrap().is_err());
    // A cancel still ends it.
    block_on(m.cancel_transfer("my-game", "main")).unwrap();
    assert!(m.scripts_active());
    m.step_scripts(1);
    assert_eq!(poll(&mut fut).unwrap().unwrap(), TransferOutcome::Cancelled);
    // The script was for one transfer only: the next uses the default.
    let mut next = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(CODEX_STEPS);
    assert!(poll(&mut next).unwrap().is_ok());
}

// A transfer nobody waits for any more is dropped at its next step.
#[test]
fn a_dropped_reply_unregisters_the_transfer() {
    let m = mock("normal");
    drop(m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    ));
    assert_eq!(m.transfers_in_flight(), 1);
    m.step_scripts(1);
    assert_eq!(m.transfers_in_flight(), 0);
}

// The settle and handoff calls are recorded and answer at once; with no handoff pending
// nothing is typed.
#[test]
fn settle_and_handoff_are_recorded() {
    let m = mock("normal");
    block_on(m.transfer_settled("my-game", "main")).unwrap();
    assert!(!block_on(m.inject_handoff_summary("my-game", "main")).unwrap());
    let kinds: Vec<ActionKind> = m.action_log().iter().map(|l| l.action.kind()).collect();
    assert_eq!(
        kinds,
        [ActionKind::TransferSettled, ActionKind::InjectHandoff]
    );
    assert_eq!(m.handoffs_typed(), 0);
}

// A persisted transfer keeps its worktree marked until it settles: a new transfer or
// switch is refused until then; a cancelled one never marks.
#[test]
fn a_persisted_transfer_is_marked_until_it_settles() {
    let m = mock("normal");
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    m.step_scripts(2);
    assert!(poll(&mut fut).unwrap().is_ok());
    assert_eq!(m.transfers_in_flight(), 0);
    let mut again = m.transfer(
        "my-game",
        "main",
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert_eq!(
        poll(&mut again).unwrap().unwrap_err().message(),
        "a transfer or switch is already in progress for this worktree"
    );
    block_on(m.transfer_settled("my-game", "main")).unwrap();
    let mut after = m.transfer(
        "my-game",
        "main",
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(poll(&mut after).is_none(), "registered, not refused");

    let mut cancelled = m.transfer(
        "my-game",
        "bravo",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    block_on(m.cancel_transfer("my-game", "bravo")).unwrap();
    m.step_scripts(1);
    assert_eq!(
        poll(&mut cancelled).unwrap().unwrap(),
        TransferOutcome::Cancelled
    );
    let mut next = m.transfer(
        "my-game",
        "bravo",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(poll(&mut next).is_none(), "a cancel never marks");
}

// A Codex to Claude handoff is typed once; a switch to Claude leaves none.
#[test]
fn a_handoff_is_typed_once_after_codex_to_claude() {
    let m = mock("normal");
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    m.step_scripts(2);
    assert!(poll(&mut fut).unwrap().is_ok());
    block_on(m.transfer_settled("my-game", "main")).unwrap();
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    m.step_scripts(2);
    assert!(poll(&mut fut).unwrap().is_ok());
    assert!(!block_on(m.inject_handoff_summary("my-game", "main")).unwrap());
    block_on(m.transfer_settled("my-game", "main")).unwrap();
    let mut fut = m.transfer(
        "my-game",
        "main",
        CliKind::Claude,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    m.step_scripts(8);
    assert_eq!(poll(&mut fut).unwrap().unwrap(), TransferOutcome::Done);
    assert!(block_on(m.inject_handoff_summary("my-game", "main")).unwrap());
    assert!(!block_on(m.inject_handoff_summary("my-game", "main")).unwrap());
    assert_eq!(m.handoffs_typed(), 1);
}

// The prompt hook emits the event the panes hear.
#[test]
fn the_prompt_hook_emits_the_prompt_event() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    m.agent_update_prompt("my-game", "main", CliKind::Claude);
    assert_eq!(
        drain(&mut rx),
        [Event::AgentUpdatePrompt {
            project: "my-game".into(),
            worktree: "main".into(),
            cli: CliKind::Claude
        }]
    );
}

// Asking for a restart onto an updated CLI tells the panes which sessions.
#[test]
fn agent_update_restart_emits_the_restart_event_with_its_keys() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    let keys = block_on(m.agent_update_restart(CliKind::Claude)).unwrap();
    assert!(!keys.is_empty());
    let restart = drain(&mut rx).into_iter().find_map(|e| match e {
        Event::AgentUpdateRestart(e) => Some((e.cli, e.keys)),
        _ => None,
    });
    assert_eq!(restart, Some((CliKind::Claude, keys)));
}

// The drive hooks seed the escalated and took-over demos.
#[test]
fn the_drive_hooks_change_the_session_and_the_view() {
    let m = mock("normal");
    let mut rx = m.subscribe();
    m.set_drive_session(
        "my-game",
        "alpha",
        false,
        Some("needs prod credentials".into()),
    )
    .unwrap();
    m.update_drive("my-game", "alpha", |v| {
        v.forced_from = Some("charlie".into())
    })
    .unwrap();
    let s = block_on(m.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.resolved_name == "my-game")
        .unwrap()
        .sessions
        .into_iter()
        .find(|s| s.worktree == "alpha")
        .unwrap();
    assert!(!s.brokered);
    assert_eq!(
        s.escalated_reason.as_deref(),
        Some("needs prod credentials")
    );
    let v = block_on(m.drives_list("my-game")).unwrap();
    assert_eq!(v[0].forced_from.as_deref(), Some("charlie"));
    let events = drain(&mut rx);
    assert!(events.contains(&Event::DrivesChanged {
        project: "my-game".into()
    }));
    assert!(events.contains(&Event::SessionsChanged));
}

// The perf demo waits for the sampler, not for any script.
#[test]
fn perf_active_tracks_the_sampler_only() {
    let m = mock("normal");
    let _t = m.transfer(
        "my-game",
        "main",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Transfer,
        None,
    );
    assert!(m.scripts_active());
    assert!(!m.perf_active());
}

// A hung transfer nobody waits for is dropped when the worktree's next transfer starts.
#[test]
fn a_dropped_hung_transfer_never_blocks_the_next() {
    let m = mock("normal");
    m.set_transfer_script(TransferScript {
        steps: Vec::new(),
        end: None,
        end_wait: 1,
    });
    drop(m.transfer(
        "my-game",
        "main",
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    ));
    // Hung with no steps left, the driver has parked: nothing steps it out.
    assert!(!m.scripts_active());
    let mut next = m.transfer(
        "my-game",
        "main",
        CliKind::Antigravity,
        keitora_surfaces::transfer::TransferMode::Switch,
        None,
    );
    assert!(poll(&mut next).is_none(), "registered, not refused");
    m.step_scripts(2);
    assert!(poll(&mut next).unwrap().is_ok());
}

#[test]
fn a_switch_with_a_transcript_is_invalid() {
    let m = mock("normal");
    let refused = block_on(m.transfer(
        "my-game",
        "alpha",
        CliKind::Codex,
        TransferMode::Switch,
        Some("{}".into()),
    ));
    assert_eq!(
        refused.unwrap_err(),
        BackendError::Invalid("a switch carries no transcript".into())
    );
    assert_eq!(m.transfers_in_flight(), 0, "nothing starts");
    assert!(m.action_log().is_empty(), "nothing is logged");
}
