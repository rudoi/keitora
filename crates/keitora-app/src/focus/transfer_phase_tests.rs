//! Ports of `transferPhase.test.ts` (the reducer, the switch, the helpers and the
//! controller's visible-entry filter) and the overlay's content.

use super::*;
use crate::toast::queue::ToastKind;
use CliKind::{Antigravity, Claude, Codex};

const KEY: &str = "proj/alpha";

fn key() -> String {
    KEY.to_string()
}

fn begin_to(to: CliKind, project: &str, worktree: &str) -> TransferEvent {
    TransferEvent::Begin {
        project: project.into(),
        worktree: worktree.into(),
        to,
        now_ms: 1000,
        mode: TransferMode::Transfer,
    }
}

fn begin(to: CliKind) -> TransferEvent {
    begin_to(to, "proj", "alpha")
}

fn begin_switch(to: CliKind) -> TransferEvent {
    TransferEvent::Begin {
        project: "proj".into(),
        worktree: "alpha".into(),
        to,
        now_ms: 1000,
        mode: TransferMode::Switch,
    }
}

fn progress(phase: TransferPhase, message: Option<&str>) -> TransferProgress {
    TransferProgress {
        project: "proj".into(),
        worktree: "alpha".into(),
        phase,
        message: message.map(String::from),
        elapsed_ms: 0,
        deadline_ms: 150_000,
    }
}

fn prog(phase: TransferPhase) -> TransferEvent {
    TransferEvent::Progress {
        key: key(),
        progress: progress(phase, None),
    }
}

fn outcome(o: TransferOutcome) -> TransferEvent {
    TransferEvent::Outcome {
        key: key(),
        outcome: o,
    }
}

fn imported() -> TransferOutcome {
    TransferOutcome::Imported {
        thread_id: "thread-a".into(),
    }
}

fn fresh() -> TransferOutcome {
    TransferOutcome::Fresh {
        reason_text: "Codex did not start in time".into(),
    }
}

fn switched() -> TransferOutcome {
    TransferOutcome::Switched {
        from: Claude,
        to: Antigravity,
    }
}

fn settled(ok: bool) -> TransferEvent {
    TransferEvent::SpawnSettled {
        key: key(),
        result: if ok {
            SpawnResult::Ok
        } else {
            SpawnResult::Err("no codex".into())
        },
    }
}

fn spawn_err(error: &str) -> TransferEvent {
    TransferEvent::SpawnSettled {
        key: key(),
        result: SpawnResult::Err(error.into()),
    }
}

fn failed(error: &str) -> TransferEvent {
    TransferEvent::Failed {
        key: key(),
        error: error.into(),
    }
}

fn backstop() -> TransferEvent {
    TransferEvent::Backstop { key: key() }
}

fn cancel() -> TransferEvent {
    TransferEvent::CancelRequested { key: key() }
}

fn resume(fell_back: bool) -> TransferEvent {
    TransferEvent::ResumeNotice {
        key: key(),
        fell_back,
    }
}

/// A toast effect; `diagnostics` offers the transfer's own trail (`proj`/`alpha`).
fn toast(message: &str, tone: ToastKind, diagnostics: bool) -> TransferEffect {
    TransferEffect::Toast {
        message: message.into(),
        tone,
        diagnostics: diagnostics.then(|| ("proj".to_string(), "alpha".to_string())),
    }
}

fn settle() -> TransferEffect {
    TransferEffect::Settle {
        project: "proj".into(),
        worktree: "alpha".into(),
    }
}

fn report(ok: bool, message: &str) -> TransferEffect {
    TransferEffect::Report {
        project: "proj".into(),
        worktree: "alpha".into(),
        ok,
        message: message.into(),
    }
}

fn restart(fresh: bool) -> TransferEffect {
    TransferEffect::Restart {
        project: "proj".into(),
        worktree: "alpha".into(),
        fresh,
    }
}

/// Fold `events` from `start`, collecting every effect.
fn run_from(start: TransferMap, events: Vec<TransferEvent>) -> (TransferMap, Vec<TransferEffect>) {
    let mut map = start;
    let mut effects = Vec::new();
    for ev in events {
        effects.extend(transfer_reduce(&mut map, ev).effects);
    }
    (map, effects)
}

fn run(events: Vec<TransferEvent>) -> (TransferMap, Vec<TransferEffect>) {
    run_from(TransferMap::new(), events)
}

/// `event` on `map` changes nothing and has no effects.
fn assert_noop(map: &TransferMap, event: TransferEvent) {
    let mut after = map.clone();
    let step = transfer_reduce(&mut after, event);
    assert!(!step.changed);
    assert!(step.effects.is_empty());
    assert_eq!(&after, map);
}

fn entry() -> TransferEntry {
    TransferEntry {
        project: "proj".into(),
        worktree: "alpha".into(),
        to: Codex,
        mode: TransferMode::Transfer,
        phase: EntryPhase::Importing,
        started_at_ms: 0,
        progress: None,
        cancelling: false,
        result: None,
    }
}

// ── transferReducer ──────────────────────────────────────────────────────────

#[test]
fn begin_adds_an_importing_entry_with_no_effects() {
    let (map, effects) = run(vec![begin(Codex)]);
    assert_eq!(map.len(), 1);
    assert_eq!(
        map[KEY],
        TransferEntry {
            started_at_ms: 1000,
            ..entry()
        }
    );
    assert!(effects.is_empty());
}

#[test]
fn begin_on_an_existing_key_is_a_no_op() {
    let (map, _) = run(vec![begin(Codex)]);
    assert_noop(&map, begin(Claude));
}

#[test]
fn progress_updates_an_importing_entry() {
    let (map, _) = run(vec![
        begin(Codex),
        prog(TransferPhase::Preflight),
        TransferEvent::Progress {
            key: key(),
            progress: progress(TransferPhase::Importing, Some("50%")),
        },
    ]);
    assert_eq!(
        map[KEY].progress,
        Some(progress(TransferPhase::Importing, Some("50%")))
    );
    assert!(!map[KEY].cancelling);
}

#[test]
fn progress_with_phase_cancelling_sets_cancelling() {
    let (map, _) = run(vec![begin(Codex), prog(TransferPhase::Cancelling)]);
    assert!(map[KEY].cancelling);
}

#[test]
fn progress_for_a_restarting_entry_or_unknown_key_is_ignored() {
    let (map, _) = run(vec![begin(Codex), outcome(imported())]);
    assert_noop(&map, prog(TransferPhase::Importing));
    assert_noop(
        &map,
        TransferEvent::Progress {
            key: transfer_key("proj", "bravo"),
            progress: progress(TransferPhase::Importing, None),
        },
    );
}

#[test]
fn cancel_requested_marks_a_codex_import_cancelling() {
    let (map, effects) = run(vec![begin(Codex), cancel()]);
    assert!(map[KEY].cancelling);
    assert!(effects.is_empty());
}

#[test]
fn cancel_requested_is_ignored_for_claude_when_already_cancelling_and_when_restarting() {
    assert_noop(&run(vec![begin(Claude)]).0, cancel());
    assert_noop(&run(vec![begin(Codex), cancel()]).0, cancel());
    assert_noop(&run(vec![begin(Codex), outcome(imported())]).0, cancel());
}

#[test]
fn outcome_imported_moves_to_restarting_and_asks_for_a_non_fresh_restart() {
    let (map, effects) = run(vec![begin(Codex), outcome(imported())]);
    assert_eq!(map[KEY].phase, EntryPhase::Restarting);
    assert_eq!(map[KEY].result, Some(TransferResult::Imported));
    assert_eq!(effects, [restart(false)]);
}

#[test]
fn outcome_fresh_moves_to_restarting_and_asks_for_a_fresh_restart() {
    let (map, effects) = run(vec![begin(Codex), outcome(fresh())]);
    assert_eq!(map[KEY].phase, EntryPhase::Restarting);
    assert_eq!(
        map[KEY].result,
        Some(TransferResult::Fresh {
            reason_text: Some("Codex did not start in time".into())
        })
    );
    assert_eq!(effects, [restart(true)]);
}

#[test]
fn outcome_done_asks_for_a_non_fresh_restart_only() {
    let (map, effects) = run(vec![begin(Claude), outcome(TransferOutcome::Done)]);
    assert_eq!(map[KEY].result, Some(TransferResult::Done));
    assert_eq!(effects, [restart(false)]);
}

#[test]
fn outcome_cancelled_removes_the_entry_toasts_and_settles() {
    let (map, effects) = run(vec![begin(Codex), outcome(TransferOutcome::Cancelled)]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects,
        [
            toast("Transfer cancelled.", ToastKind::Info, false),
            settle(),
            report(false, "Transfer cancelled."),
        ]
    );
}

#[test]
fn failed_removes_the_entry_toasts_the_error_verbatim_and_settles() {
    let (map, effects) = run(vec![begin(Codex), failed("boom")]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects,
        [
            toast("boom", ToastKind::Error, true),
            settle(),
            report(false, "boom")
        ]
    );
    let (_, claude) = run(vec![begin(Claude), failed("boom")]);
    assert_eq!(
        claude,
        [
            toast("boom", ToastKind::Error, false),
            settle(),
            report(false, "boom")
        ]
    );
}

#[test]
fn spawn_settled_ok_after_imported_toasts_transferred_and_settles() {
    let (map, effects) = run(vec![begin(Codex), outcome(imported()), settled(true)]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects[1..],
        [
            toast("Transferred alpha to Codex.", ToastKind::Success, true),
            settle(),
            report(true, "Transferred alpha to Codex."),
        ]
    );
}

#[test]
fn spawn_settled_ok_after_done_toasts_and_injects_the_handoff() {
    let (map, effects) = run(vec![
        begin(Claude),
        outcome(TransferOutcome::Done),
        settled(true),
    ]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects[1..],
        [
            toast("Transferred alpha to Claude.", ToastKind::Success, false),
            settle(),
            report(true, "Transferred alpha to Claude."),
            TransferEffect::InjectHandoff {
                project: "proj".into(),
                worktree: "alpha".into()
            },
        ]
    );
}

#[test]
fn spawn_settled_not_ok_after_done_never_injects_the_handoff() {
    let inject = |e: &TransferEffect| matches!(e, TransferEffect::InjectHandoff { .. });
    let (_, effects) = run(vec![
        begin(Claude),
        outcome(TransferOutcome::Done),
        spawn_err("no claude"),
    ]);
    assert!(!effects.iter().any(inject));
    let (_, late) = run(vec![
        begin(Claude),
        outcome(TransferOutcome::Done),
        backstop(),
    ]);
    assert!(!late.iter().any(inject));
}

#[test]
fn spawn_settled_ok_after_fresh_toasts_the_fresh_copy_with_diagnostics() {
    let msg = "Couldn't carry the Claude history over (Codex did not start in time). Started a fresh Codex session.";
    let (_, effects) = run(vec![begin(Codex), outcome(fresh()), settled(true)]);
    assert_eq!(
        effects[1..],
        [
            toast(msg, ToastKind::Info, true),
            settle(),
            report(true, msg)
        ]
    );
}

#[test]
fn spawn_settled_not_ok_toasts_the_error_verbatim_with_diagnostics_for_codex() {
    let err = "codex did not start: x (tried: fresh)";
    let (map, effects) = run(vec![begin(Codex), outcome(imported()), spawn_err(err)]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects[1..],
        [
            toast(err, ToastKind::Error, true),
            settle(),
            report(false, err)
        ]
    );
}

#[test]
fn resume_notice_fell_back_turns_an_imported_result_into_the_fallback_fresh_toast() {
    let msg = "Codex couldn't resume the imported conversation. Started a fresh Codex session.";
    let (_, effects) = run(vec![
        begin(Codex),
        outcome(imported()),
        resume(true),
        settled(true),
    ]);
    assert_eq!(
        effects[1..],
        [
            toast(msg, ToastKind::Info, true),
            settle(),
            report(true, msg)
        ]
    );
}

#[test]
fn resume_notice_fell_back_after_a_fresh_outcome_does_not_toast_twice() {
    let (_, effects) = run(vec![
        begin(Codex),
        outcome(fresh()),
        resume(true),
        settled(true),
    ]);
    let toasts: Vec<_> = effects
        .iter()
        .filter(|e| matches!(e, TransferEffect::Toast { .. }))
        .collect();
    assert_eq!(toasts.len(), 1);
    assert_eq!(
        toasts[0],
        &toast(
            &fresh_toast_message(Some("Codex did not start in time")),
            ToastKind::Info,
            true
        )
    );
}

#[test]
fn resume_notice_without_fell_back_for_claude_or_while_importing_is_ignored() {
    assert_noop(
        &run(vec![begin(Codex), outcome(imported())]).0,
        resume(false),
    );
    assert_noop(
        &run(vec![begin(Claude), outcome(TransferOutcome::Done)]).0,
        resume(true),
    );
    assert_noop(&run(vec![begin(Codex)]).0, resume(true));
}

#[test]
fn a_second_outcome_or_a_second_spawn_settled_is_a_no_op() {
    let (restarting, _) = run(vec![begin(Codex), outcome(imported())]);
    assert_noop(&restarting, outcome(fresh()));
    let (settled_map, _) = run_from(restarting, vec![settled(true)]);
    assert_noop(&settled_map, settled(true));
}

#[test]
fn spawn_settled_while_importing_is_ignored() {
    assert_noop(&run(vec![begin(Codex)]).0, settled(true));
}

#[test]
fn outcome_while_restarting_is_ignored() {
    assert_noop(
        &run(vec![begin(Codex), outcome(fresh())]).0,
        outcome(imported()),
    );
}

#[test]
fn backstop_on_a_restarting_entry_toasts_the_timeout_copy_and_settles() {
    let msg = "Codex did not report that it started within 120 seconds. Check the alpha pane.";
    let (map, effects) = run(vec![begin(Codex), outcome(imported()), backstop()]);
    assert!(!map.contains_key(KEY));
    assert_eq!(
        effects[1..],
        [
            toast(msg, ToastKind::Error, true),
            settle(),
            report(false, msg)
        ]
    );
}

#[test]
fn report_is_ok_only_for_a_restart_that_spawned_and_every_terminal_path_reports_once() {
    let reports = |events| -> Vec<TransferEffect> {
        run(events)
            .1
            .into_iter()
            .filter(|e| matches!(e, TransferEffect::Report { .. }))
            .collect()
    };
    assert_eq!(
        reports(vec![begin(Codex), outcome(imported()), settled(true)]),
        [report(true, "Transferred alpha to Codex.")]
    );
    for events in [
        vec![begin(Codex), failed("boom")],
        vec![begin(Codex), outcome(TransferOutcome::Cancelled)],
        vec![begin(Codex), outcome(imported()), settled(false)],
        vec![begin(Codex), outcome(imported()), backstop()],
    ] {
        let r = reports(events);
        assert_eq!(r.len(), 1);
        assert!(matches!(r[0], TransferEffect::Report { ok: false, .. }));
    }
    assert!(reports(vec![begin(Codex), outcome(imported())]).is_empty());
}

#[test]
fn backstop_on_an_importing_entry_is_ignored() {
    assert_noop(&run(vec![begin(Codex)]).0, backstop());
}

#[test]
fn same_worktree_name_in_two_projects_is_isolated() {
    let other = transfer_key("other-proj", "alpha");
    let (map, effects) = run(vec![
        begin_to(Codex, "proj", "alpha"),
        begin_to(Codex, "other-proj", "alpha"),
        outcome(imported()),
        settled(true),
    ]);
    assert!(!map.contains_key(KEY));
    assert_eq!(map[&other].phase, EntryPhase::Importing);
    for e in &effects {
        if let TransferEffect::Restart { project, .. }
        | TransferEffect::Settle { project, .. }
        | TransferEffect::Report { project, .. } = e
        {
            assert_eq!(project, "proj");
        }
    }
}

// ── transferReducer: switch ──────────────────────────────────────────────────

#[test]
fn begin_switch_enters_restarting_with_no_result() {
    let (map, effects) = run(vec![begin_switch(Antigravity)]);
    assert_eq!(
        map[KEY],
        TransferEntry {
            to: Antigravity,
            mode: TransferMode::Switch,
            phase: EntryPhase::Restarting,
            started_at_ms: 1000,
            ..entry()
        }
    );
    assert!(effects.is_empty());
}

#[test]
fn switched_outcome_requests_a_fresh_restart() {
    let (map, effects) = run(vec![begin_switch(Antigravity), outcome(switched())]);
    assert_eq!(effects, [restart(true)]);
    assert_eq!(map[KEY].result, Some(TransferResult::Switched));
    assert_eq!(map[KEY].phase, EntryPhase::Restarting);
}

#[test]
fn switched_outcome_is_ignored_for_a_transfer_entry() {
    assert_noop(&run(vec![begin(Codex)]).0, outcome(switched()));
}

#[test]
fn a_second_switch_outcome_is_ignored() {
    assert_noop(
        &run(vec![begin_switch(Antigravity), outcome(switched())]).0,
        outcome(switched()),
    );
}

#[test]
fn switch_failure_finishes_with_the_error_and_no_diagnostics() {
    let (map, effects) = run(vec![
        begin_switch(Antigravity),
        failed("Antigravity isn't installed"),
    ]);
    assert!(map.is_empty());
    assert_eq!(
        effects,
        [
            toast("Antigravity isn't installed", ToastKind::Error, false),
            settle(),
            report(false, "Antigravity isn't installed"),
        ]
    );
}

#[test]
fn a_switch_to_codex_gets_no_codex_diagnostics_on_failure() {
    let start = TransferMap::from([(
        key(),
        TransferEntry {
            mode: TransferMode::Switch,
            to: Codex,
            phase: EntryPhase::Restarting,
            result: Some(TransferResult::Switched),
            ..entry()
        },
    )]);
    let (_, effects) = run_from(start, vec![spawn_err("boom")]);
    assert_eq!(effects[0], toast("boom", ToastKind::Error, false));
}

#[test]
fn switch_spawn_settled_ok_toasts_switched_and_settles() {
    let (map, effects) = run(vec![
        begin_switch(Antigravity),
        outcome(switched()),
        settled(true),
    ]);
    assert!(map.is_empty());
    assert_eq!(
        effects[1..],
        [
            toast("Switched alpha to Antigravity.", ToastKind::Success, false),
            settle(),
            report(true, "Switched alpha to Antigravity."),
        ]
    );
}

#[test]
fn spawn_settled_before_the_switch_outcome_is_ignored() {
    assert_noop(&run(vec![begin_switch(Antigravity)]).0, settled(true));
}

#[test]
fn cancel_requested_is_ignored_for_a_switch() {
    assert_noop(&run(vec![begin_switch(Codex)]).0, cancel());
}

#[test]
fn switch_backstop_names_the_target() {
    let msg =
        "Antigravity did not report that it started within 120 seconds. Check the alpha pane.";
    let (_, effects) = run(vec![begin_switch(Antigravity), backstop()]);
    assert_eq!(
        effects,
        [
            toast(msg, ToastKind::Error, false),
            settle(),
            report(false, msg)
        ]
    );
}

// ── transfer helpers ─────────────────────────────────────────────────────────

#[test]
fn fresh_toast_message_uses_the_reason_verbatim_and_the_null_reason_fallback() {
    assert_eq!(
        fresh_toast_message(Some("Codex did not start in time")),
        "Couldn't carry the Claude history over (Codex did not start in time). Started a fresh Codex session."
    );
    assert_eq!(
        fresh_toast_message(None),
        "Codex couldn't resume the imported conversation. Started a fresh Codex session."
    );
}

#[test]
fn progress_label_covers_all_eight_phases_and_none() {
    use TransferPhase::*;
    let label = |p| progress_label(Some(&progress(p, None)));
    assert_eq!(progress_label(None), "Preparing transfer…");
    assert_eq!(label(Preflight), "Checking the Claude session…");
    assert_eq!(label(StartingCodex), "Starting Codex…");
    assert_eq!(label(Initializing), "Initializing Codex…");
    assert_eq!(label(Importing), "Importing the conversation…");
    assert_eq!(
        label(AwaitingCompletion),
        "Waiting for Codex to finish the import…"
    );
    assert_eq!(label(ReadingLedger), "Checking the imported session…");
    assert_eq!(label(Persisting), "Saving the transfer…");
    assert_eq!(label(Cancelling), "Cancelling…");
}

#[test]
fn format_elapsed_formats_m_ss_and_clamps_negatives() {
    assert_eq!(format_elapsed(0), "0:00");
    assert_eq!(format_elapsed(5_999), "0:05");
    assert_eq!(format_elapsed(65_000), "1:05");
    assert_eq!(format_elapsed(600_000), "10:00");
    assert_eq!(format_elapsed(-5_000), "0:00");
}

#[test]
fn can_cancel_table() {
    let with = |p: Option<TransferPhase>| TransferEntry {
        progress: p.map(|p| progress(p, None)),
        ..entry()
    };
    assert!(can_cancel(&entry()));
    assert!(can_cancel(&with(Some(TransferPhase::Importing))));
    assert!(!can_cancel(&with(Some(TransferPhase::Persisting))));
    assert!(!can_cancel(&with(Some(TransferPhase::Cancelling))));
    assert!(!can_cancel(&TransferEntry {
        cancelling: true,
        ..entry()
    }));
    assert!(!can_cancel(&TransferEntry {
        to: Claude,
        ..entry()
    }));
    assert!(!can_cancel(&TransferEntry {
        phase: EntryPhase::Restarting,
        ..entry()
    }));
}

#[test]
fn blocks_input_is_true_only_while_importing() {
    assert!(blocks_input(Some(&entry())));
    assert!(!blocks_input(Some(&TransferEntry {
        phase: EntryPhase::Restarting,
        result: Some(TransferResult::Imported),
        ..entry()
    })));
    assert!(!blocks_input(None));
}

#[test]
fn blocks_input_is_true_while_a_switch_awaits_its_outcome_and_false_after() {
    let switch = TransferEntry {
        mode: TransferMode::Switch,
        phase: EntryPhase::Restarting,
        ..entry()
    };
    assert!(blocks_input(Some(&switch)));
    assert!(!blocks_input(Some(&TransferEntry {
        result: Some(TransferResult::Switched),
        ..switch
    })));
}

#[test]
fn the_in_flight_refusal_matches_reacts_two_texts() {
    assert_eq!(
        already_in_flight_message(TransferMode::Transfer),
        "A transfer is already in progress for this worktree."
    );
    assert_eq!(
        already_in_flight_message(TransferMode::Switch),
        "A transfer or switch is already in progress for this worktree."
    );
}

// The controller drops a progress event that changes nothing the overlay shows.
#[test]
fn a_progress_event_that_changes_nothing_visible_is_the_same_visible_entry() {
    let a = TransferEntry {
        progress: Some(TransferProgress {
            elapsed_ms: 1_000,
            ..progress(TransferPhase::Importing, Some("50%"))
        }),
        ..entry()
    };
    let later = TransferEntry {
        progress: Some(TransferProgress {
            elapsed_ms: 2_000,
            ..progress(TransferPhase::Importing, Some("50%"))
        }),
        ..entry()
    };
    assert!(same_visible_entry(&a, &later));
    let moved = TransferEntry {
        progress: Some(progress(TransferPhase::Importing, Some("60%"))),
        ..entry()
    };
    assert!(!same_visible_entry(&a, &moved));
    assert!(!same_visible_entry(
        &a,
        &TransferEntry {
            cancelling: true,
            ..a.clone()
        }
    ));
    assert!(!same_visible_entry(
        &a,
        &TransferEntry {
            phase: EntryPhase::Restarting,
            ..a.clone()
        }
    ));
}

// ── The overlay ──────────────────────────────────────────────────────────────

#[test]
fn a_switch_awaiting_its_outcome_shows_switching() {
    let v = transfer_overlay_view(
        &TransferEntry {
            mode: TransferMode::Switch,
            to: Antigravity,
            phase: EntryPhase::Restarting,
            ..entry()
        },
        5_000,
    );
    assert_eq!(v.spinner_label, "Switching");
    assert_eq!(v.title, "Switching to Antigravity…");
    assert_eq!((v.progress, v.cancel, v.ticking), (None, None, false));
    assert!(v.details.is_empty());
}

#[test]
fn an_import_shows_progress_detail_elapsed_the_pause_note_and_cancel() {
    let e = TransferEntry {
        started_at_ms: 1_000,
        progress: Some(progress(
            TransferPhase::Importing,
            Some("Imported 12 of 40 turns"),
        )),
        ..entry()
    };
    let v = transfer_overlay_view(&e, 66_000);
    assert_eq!(v.spinner_label, "Transferring");
    assert_eq!(v.title, "Transferring to Codex…");
    assert_eq!(v.progress, Some("Importing the conversation…"));
    assert_eq!(
        v.details,
        [
            "Imported 12 of 40 turns",
            "Elapsed 1:05",
            "Input is paused while the conversation is imported."
        ]
    );
    assert_eq!(v.cancel, Some(("Cancel", true)));
    assert!(v.ticking);
    // No message, or an empty one: no detail line.
    let bare = transfer_overlay_view(
        &TransferEntry {
            progress: Some(progress(TransferPhase::Preflight, Some(""))),
            ..entry()
        },
        0,
    );
    assert_eq!(bare.details.len(), 2);
    assert_eq!(bare.progress, Some("Checking the Claude session…"));
}

#[test]
fn cancel_shows_only_for_a_codex_import_and_dims_once_it_cannot_cancel() {
    let to_claude = transfer_overlay_view(
        &TransferEntry {
            to: Claude,
            ..entry()
        },
        0,
    );
    assert_eq!(to_claude.cancel, None);
    assert_eq!(to_claude.title, "Transferring to Claude…");
    let cancelling = transfer_overlay_view(
        &TransferEntry {
            cancelling: true,
            ..entry()
        },
        0,
    );
    assert_eq!(cancelling.cancel, Some(("Cancelling…", false)));
    let persisting = transfer_overlay_view(
        &TransferEntry {
            progress: Some(progress(TransferPhase::Persisting, None)),
            ..entry()
        },
        0,
    );
    assert_eq!(persisting.cancel, Some(("Cancel", false)));
}

#[test]
fn a_restart_shows_starting_and_stops_ticking() {
    for e in [
        TransferEntry {
            phase: EntryPhase::Restarting,
            result: Some(TransferResult::Imported),
            ..entry()
        },
        TransferEntry {
            mode: TransferMode::Switch,
            to: Antigravity,
            phase: EntryPhase::Restarting,
            result: Some(TransferResult::Switched),
            ..entry()
        },
    ] {
        let v = transfer_overlay_view(&e, 0);
        assert_eq!(v.title, format!("Starting {}…", cli_title(e.to)));
        assert_eq!((v.progress, v.cancel, v.ticking), (None, None, false));
        assert!(v.details.is_empty());
    }
}
