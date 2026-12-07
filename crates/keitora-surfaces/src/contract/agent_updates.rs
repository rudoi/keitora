//! The AgentUpdates contract: the provider CLIs' update checks and the update pane.

use super::*;

/// Claude has no update to run: refused as invalid in the core's words, and nothing runs.
pub fn a_run_needs_a_command(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let err = block_on(b.agent_updates.agent_update_run(CliKind::Claude)).unwrap_err();
    assert!(matches!(err, BackendError::Invalid(_)), "{err:?}");
    assert_eq!(
        err.message(),
        "Keitora can't update Claude here; run the suggested command in your own terminal"
    );
    assert_eq!(status(b).running, None);
}

/// A run reports itself running, then its outcome; then it is over.
pub fn a_run_reports_running_then_its_outcome(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let mut rx = b.subscribe();
    let plan = block_on(b.agent_updates.agent_update_run(CliKind::Codex)).unwrap();
    assert!(plan.command.contains("codex"), "{}", plan.command);
    assert_eq!(status(b).running, Some(CliKind::Codex));
    (s.finish_run)(CliKind::Codex, 0);
    wait_for(
        &mut rx,
        |e| matches!(e, Event::AgentUpdateRun(r) if r.cli == CliKind::Codex),
    );
    let until = Instant::now() + Duration::from_secs(5);
    while status(b).running.is_some() {
        assert!(Instant::now() < until, "the run never ended");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The run's command is the vetted npm update of Codex, typed once where there is a pane.
pub fn a_run_types_the_vetted_command(make: Make) {
    let s = make(&World::standard());
    let plan = block_on(s.keitora.agent_updates.agent_update_run(CliKind::Codex)).unwrap();
    assert!(
        plan.command.ends_with("install -g @openai/codex@latest"),
        "{}",
        plan.command
    );
    if let Some(lines) = (s.panes.update_lines)() {
        assert_eq!(lines.len(), 1, "{lines:?}");
        let program = plan
            .command
            .trim_end_matches(" install -g @openai/codex@latest");
        let file = program.rsplit(['/', '\\']).next().unwrap();
        assert!(lines[0].contains(file), "{lines:?}");
        assert!(
            lines[0].contains("install -g @openai/codex@latest"),
            "{lines:?}"
        );
    }
}

/// Closing the pane ends the run; closing again is fine and changes nothing.
pub fn close_ends_the_run_and_is_idempotent(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    block_on(b.agent_updates.agent_update_run(CliKind::Codex)).unwrap();
    block_on(b.agent_updates.agent_update_close()).unwrap();
    assert_eq!(status(b).running, None);
    block_on(b.agent_updates.agent_update_close()).unwrap();
    assert_eq!(status(b).running, None);
}

/// Stopping a CLI's sessions tells the panes first (with the stopped keys); a restart hands
/// them back and tells the panes which.
pub fn stop_emits_first_and_restart_hands_back_the_stopped(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let mut rx = b.subscribe();
    let keys = block_on(b.agent_updates.agent_update_stop(CliKind::Codex)).unwrap();
    wait_for(
        &mut rx,
        |e| matches!(e, Event::AgentUpdateStop(ev) if ev.cli == CliKind::Codex && ev.keys == keys),
    );
    let restarted = block_on(b.agent_updates.agent_update_restart(CliKind::Codex)).unwrap();
    assert!(keys.iter().all(|k| restarted.contains(k)), "{restarted:?}");
    wait_for(
        &mut rx,
        |e| matches!(e, Event::AgentUpdateRestart(ev) if ev.cli == CliKind::Codex && ev.keys == restarted),
    );
}

/// The update picture has one entry per provider, before and after a check.
pub fn agent_updates_cover_every_provider(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let keys = |snap: crate::agent_updates::AgentUpdatesSnapshot| {
        snap.agents.keys().copied().collect::<Vec<_>>()
    };
    assert_eq!(
        keys(block_on(b.agent_updates.agent_updates_status()).unwrap()),
        CLI_KINDS
    );
    assert_eq!(
        keys(block_on(b.agent_updates.agent_updates_check(true)).unwrap()),
        CLI_KINDS
    );
}

/// A skip is saved for its CLI alone, whatever the update state.
pub fn a_skip_is_saved(make: Make) {
    let s = make(&World::standard());
    block_on(
        s.keitora
            .agent_updates
            .agent_update_skip(CliKind::Codex, "9.9.9"),
    )
    .unwrap();
    let saved = (s.saved)();
    assert_eq!(saved.skipped.get(CliKind::Codex).as_deref(), Some("9.9.9"));
    assert_eq!(*saved.skipped.get(CliKind::Claude), None);
    assert_eq!(*saved.skipped.get(CliKind::Antigravity), None);
}

/// The check interval is saved as given (readers clamp it).
pub fn check_hours_are_saved_as_given(make: Make) {
    let s = make(&World::standard());
    block_on(s.keitora.agent_updates.set_agent_update_check_hours(0)).unwrap();
    assert_eq!((s.saved)().check_hours, Some(0));
    block_on(s.keitora.agent_updates.set_agent_update_check_hours(500)).unwrap();
    assert_eq!((s.saved)().check_hours, Some(500));
}

/// One `#[test]` per agent_updates contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
///
/// `launches:` marks the cases that run, stop or restart through the update flows, which launch
/// sessions (with the real backend, over `FakeHost` on every OS); give a `#[cfg(..)]` for a
/// world that can run them only on some.
#[macro_export]
macro_rules! agent_updates_contract {
    ($make:expr $(, launches: #[$launch:meta])?) => {
        mod agent_updates_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            $(#[$launch])?
            fn a_run_needs_a_command() {
                c::agent_updates::a_run_needs_a_command(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_run_reports_running_then_its_outcome() {
                c::agent_updates::a_run_reports_running_then_its_outcome(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_run_types_the_vetted_command() {
                c::agent_updates::a_run_types_the_vetted_command(&make);
            }
            #[test]
            $(#[$launch])?
            fn close_ends_the_run_and_is_idempotent() {
                c::agent_updates::close_ends_the_run_and_is_idempotent(&make);
            }
            #[test]
            $(#[$launch])?
            fn stop_emits_first_and_restart_hands_back_the_stopped() {
                c::agent_updates::stop_emits_first_and_restart_hands_back_the_stopped(&make);
            }
            #[test]
            fn agent_updates_cover_every_provider() {
                c::agent_updates::agent_updates_cover_every_provider(&make);
            }
            #[test]
            fn a_skip_is_saved() {
                c::agent_updates::a_skip_is_saved(&make);
            }
            #[test]
            fn check_hours_are_saved_as_given() {
                c::agent_updates::check_hours_are_saved_as_given(&make);
            }
        }
    };
}
