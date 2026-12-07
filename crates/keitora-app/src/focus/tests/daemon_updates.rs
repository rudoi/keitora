//! The drawer's Daemon, Updates and Agent CLI updates sections in the shell, and the
//! AgentUpdate dialog the agent update banner opens: the watched restart's three outcomes,
//! the inline stop confirm and its refusal, the auto-check toggle's state file, the check
//! interval's save rules, and the dialog's steps on the mock.

use crate::banners::agent_update::{interrupt_run_copy, AgentUpdateStep};
use crate::banners::recovery::RESTART_FALLBACK;
use futures::executor::block_on;
use keitora_demo::ActionKind;
use keitora_surfaces::agent_updates::{
    AgentUpdateEntry, AgentUpdateState, InstallKind, RunOutcome,
};
use keitora_surfaces::SettingsSection;
use keitora_surfaces::{CliKind, DaemonRecovery, RecoveryPhase, CLI_KINDS};

use super::*;
use crate::dialog::agent_update::{AgentUpdate, STARTING, UPDATING};
use crate::model::{RESTARTED, RESTART_SLOW};
use crate::settings::daemon::{confirm_stop_line, RESTART, RESTARTING};
use crate::state_file::AUTO_CHECK_KEY;

const COMMAND: &str = "npm install -g @openai/codex@latest";

fn codex_available() -> AgentUpdateEntry {
    AgentUpdateEntry {
        state: AgentUpdateState::Available {
            installed: "0.160.0".into(),
            latest: "0.163.0".into(),
            command: Some(COMMAND.into()),
        },
        installed: Some("0.160.0".into()),
        latest: Some("0.163.0".into()),
        install_kind: Some(InstallKind::Npm),
        command: Some(COMMAND.into()),
        ..AgentUpdateEntry::unchecked(CliKind::Codex)
    }
}

fn updated() -> RunOutcome {
    RunOutcome::Updated {
        from: Some("0.160.0".into()),
        to: "0.163.0".into(),
    }
}

/// The drawer open at General in a tall window over `state`.
fn open_drawer(cx: &mut TestAppContext, state: StateFile) -> Rig {
    let r = super::settings::open_tall(cx, state);
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    r.mock.clear_log();
    r
}

/// The shell (no drawer) with Codex's update on offer.
fn open_offer(cx: &mut TestAppContext) -> Rig {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.mock.set_agent_update(codex_available());
    cx.run_until_parked();
    r.settle(cx);
    r.mock.clear_log();
    r
}

impl Rig {
    fn shows(&self, cx: &mut TestAppContext, want: &str) -> bool {
        self.texts(cx).iter().any(|t| t == want)
    }

    fn notice_body(&self, cx: &mut TestAppContext) -> Option<String> {
        self.notice(cx).map(|t| t.body)
    }

    /// Restart daemon, then the restart confirm's Confirm.
    fn confirm_restart(&self, cx: &mut TestAppContext) {
        self.click(cx, ids::SETTINGS_DAEMON_RESTART);
        assert!(
            self.exists(cx, ids::CONFIRM_OK),
            "the restart confirm opens"
        );
        self.click(cx, ids::CONFIRM_OK);
        self.settle(cx);
    }

    fn watched(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.model.read(cx).restart_watched())
    }

    fn agent_dialog(&self, cx: &mut TestAppContext) -> Option<Entity<AgentUpdate>> {
        let shell = self.shell.clone();
        self.win(cx, |w, cx| {
            let host = crate::dialog::Host::for_window(w, cx);
            shell.read(cx).agent_update_dialog(&host)
        })
    }

    fn agent_step(&self, cx: &mut TestAppContext) -> Option<AgentUpdateStep> {
        let d = self.agent_dialog(cx)?;
        Some(cx.read(|cx| d.read(cx).step().clone()))
    }

    fn asks(&self, cx: &mut TestAppContext, asks: bool) {
        self.shell.update(cx, |s, _| s.set_agent_update_asks(asks));
    }

    fn hours_text(&self, cx: &mut TestAppContext) -> String {
        let d = self.drawer(cx).unwrap();
        cx.read(|cx| {
            let a = d.read(cx).agents().read(cx);
            a.hours_input().read(cx).value().to_string()
        })
    }

    fn saved_hours(&self, cx: &mut TestAppContext) -> Option<u32> {
        let d = self.drawer(cx).unwrap();
        cx.read(|cx| d.read(cx).agents().read(cx).saved_hours())
    }

    /// Replace the interval's text (a click focuses it), then `key`.
    fn type_hours(&self, cx: &mut TestAppContext, text: &str, key: &str) {
        self.click(cx, ids::SETTINGS_AGENTS_HOURS);
        self.press(cx, &chord("a"));
        self.press(cx, "backspace");
        let text = text.to_string();
        self.act(cx, move |w, cx| w.input(&text, cx));
        self.press(cx, key);
    }
}

// ── Daemon ────────────────────────────────────────────────────────────────────

/// The section's order: the restart prompt's place, then Daemon, Updates, Agent CLI updates,
/// Dependencies, Health.
#[gpui::test]
fn the_new_sections_sit_between_the_providers_and_dependencies(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    let top = |r: &Rig, cx: &mut TestAppContext, id: &'static str| {
        r.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id).bounds().origin.y
        })
    };
    let order = [
        ids::SETTINGS_DAEMON,
        ids::SETTINGS_UPDATES,
        ids::SETTINGS_AGENTS,
        ids::SETTINGS_DEPS,
        ids::SETTINGS_HEALTH,
    ];
    let tops: Vec<_> = order.iter().map(|id| top(&r, cx, id)).collect();
    assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
    let provider = top(&r, cx, "settings-provider:codex");
    assert!(provider < tops[0]);
    assert!(r.shows(
        cx,
        "Live status, CPU, memory, and uptime are shown in the side rail."
    ));
}

/// No build has a switch for the user's projects: the app always runs on its home.
#[gpui::test]
fn no_build_shows_a_real_projects_switch(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    assert!(!r.shows(cx, "Use my real projects"));
    assert!(r.exists(cx, ids::SETTINGS_UPDATES) && r.exists(cx, ids::SETTINGS_AGENTS));
}

/// Restart: the confirm, `Restarting…` while recovery runs, then `Daemon restarted` once it
/// is healthy on a new pid.
#[gpui::test]
fn a_restart_that_comes_back_toasts_restarted(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.confirm_restart(cx);
    assert!(r.actions().contains(&Action::DaemonRestart));
    assert!(r.watched(cx));
    assert!(r.shows(cx, RESTARTING));
    assert_eq!(r.notice_body(cx), None, "nothing to say yet");
    // The mock walks Restarting → Resuming (a new pid) → Healthy.
    for _ in 0..2 {
        r.mock.tick();
        cx.run_until_parked();
    }
    r.settle(cx);
    assert_eq!(r.notice_body(cx).as_deref(), Some(RESTARTED));
    assert!(!r.watched(cx));
    assert!(r.shows(cx, RESTART));
}

/// A restart that lands in Down says why.
#[gpui::test]
fn a_restart_that_fails_toasts_the_reason(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.confirm_restart(cx);
    r.mock.set_recovery(DaemonRecovery {
        phase: RecoveryPhase::Down,
        reason: Some("herdr server exited".into()),
        ..DaemonRecovery::healthy()
    });
    cx.run_until_parked();
    r.settle(cx);
    assert_eq!(
        r.notice_body(cx).as_deref(),
        Some("Daemon restart failed: herdr server exited")
    );
    assert!(!r.watched(cx));
}

/// A restart that reports nothing for two minutes is slow.
#[gpui::test]
fn a_restart_that_hangs_toasts_slow(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.confirm_restart(cx);
    cx.executor()
        .advance_clock(RESTART_FALLBACK - Duration::from_secs(1));
    cx.run_until_parked();
    assert!(r.watched(cx), "not before the fallback");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    r.settle(cx);
    assert_eq!(r.notice_body(cx).as_deref(), Some(RESTART_SLOW));
    assert!(!r.watched(cx));
    assert!(r.shows(cx, RESTART));
}

/// A restart the backend refuses toasts that and stops watching; Cancel in the confirm
/// starts nothing.
#[gpui::test]
fn a_refused_or_cancelled_restart_is_not_watched(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.click(cx, ids::SETTINGS_DAEMON_RESTART);
    r.click(cx, ids::CONFIRM_CANCEL);
    assert!(!r.watched(cx));
    assert!(!r.actions().contains(&Action::DaemonRestart));
    r.mock.fail_next(ActionKind::DaemonRestart);
    r.confirm_restart(cx);
    assert!(!r.watched(cx));
    assert_eq!(
        r.notice_body(cx).as_deref(),
        Some("Could not restart daemon: injected failure: DaemonRestart")
    );
}

/// The restart strip's Restart is the Settings drawer's: the model's confirm (a cancel
/// restarts nothing), then the watched restart and its toast; the restarted server is no
/// longer advised, so the strip goes.
#[gpui::test]
fn the_restart_strip_restarts_through_the_settings_path(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.mock.set_restart_advised(true);
    cx.run_until_parked();
    r.settle(cx);
    assert!(r.exists(cx, ids::RESTART_ADVISED_BANNER));
    r.mock.clear_log();

    r.click(cx, ids::RESTART_ADVISED);
    assert!(r.exists(cx, ids::CONFIRM_OK), "the restart confirm opens");
    r.click(cx, ids::CONFIRM_CANCEL);
    r.settle(cx);
    assert!(!r.watched(cx));
    assert!(r.actions().is_empty(), "a cancel restarts nothing");
    assert!(r.exists(cx, ids::RESTART_ADVISED_BANNER));

    r.click(cx, ids::RESTART_ADVISED);
    assert!(r.exists(cx, ids::CONFIRM_OK));
    r.click(cx, ids::CONFIRM_OK);
    r.settle(cx);
    assert_eq!(r.actions(), vec![Action::DaemonRestart]);
    assert!(r.watched(cx), "the watched restart, as from Settings");
    assert!(!r.exists(cx, ids::RESTART_ADVISED_BANNER));
    for _ in 0..2 {
        r.mock.tick();
        cx.run_until_parked();
    }
    r.settle(cx);
    assert_eq!(r.notice_body(cx).as_deref(), Some(RESTARTED));
    assert!(!r.watched(cx));
    assert!(!r.exists(cx, ids::RESTART_ADVISED_BANNER));
}

/// Stop asks inline with the session count; Confirm shuts the daemon down; Cancel doesn't.
#[gpui::test]
fn stop_asks_inline_then_shuts_down(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    let sessions = cx.read(|cx| r.model.read(cx).store().daemon().unwrap().session_count);
    r.click(cx, ids::SETTINGS_DAEMON_STOP);
    assert!(r.shows(cx, &confirm_stop_line(sessions)));
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CANCEL);
    assert!(!r.shows(cx, &confirm_stop_line(sessions)));
    assert!(r.actions().is_empty());
    r.click(cx, ids::SETTINGS_DAEMON_STOP);
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM);
    assert_eq!(r.actions(), vec![Action::DaemonShutdown]);
    assert!(!r.exists(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM));
}

/// Confirm is disabled while the stop is in flight: a second click stops nothing more.
/// Once it settles (refused here, so the daemon stays up) a new stop goes through.
#[gpui::test]
fn a_second_confirm_while_stopping_does_nothing(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.mock
        .delay(ActionKind::DaemonShutdown, Duration::from_secs(1));
    r.mock.fail_next(ActionKind::DaemonShutdown);
    r.click(cx, ids::SETTINGS_DAEMON_STOP);
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM);
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM);
    assert_eq!(r.actions(), vec![Action::DaemonShutdown]);
    assert!(
        r.exists(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM),
        "still settling"
    );
    r.timer.advance(Duration::from_secs(1));
    r.settle(cx);
    assert!(!r.exists(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM));
    // Settled: a new stop asks and stops again.
    r.mock.clear_delay(ActionKind::DaemonShutdown);
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_DAEMON_STOP);
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM);
    assert_eq!(r.actions(), vec![Action::DaemonShutdown]);
}

/// A refused stop (the real backend never stops a server) toasts and drops the confirm.
#[gpui::test]
fn a_refused_stop_toasts(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.mock.fail_next(ActionKind::DaemonShutdown);
    r.click(cx, ids::SETTINGS_DAEMON_STOP);
    r.click(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM);
    assert_eq!(
        r.notice_body(cx).as_deref(),
        Some("Could not stop daemon: injected failure: DaemonShutdown")
    );
    assert!(!r.exists(cx, ids::SETTINGS_DAEMON_STOP_CONFIRM));
}

/// Reveal log asks the backend; a failure toasts.
#[gpui::test]
fn reveal_log_asks_the_backend(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.click(cx, ids::SETTINGS_DAEMON_REVEAL);
    assert_eq!(r.actions(), vec![Action::RevealDaemonLog]);
    r.mock.fail_next(ActionKind::RevealDaemonLog);
    r.click(cx, ids::SETTINGS_DAEMON_REVEAL);
    assert_eq!(
        r.notice_body(cx).as_deref(),
        Some("Could not reveal log: injected failure: RevealDaemonLog")
    );
}

// ── Updates ───────────────────────────────────────────────────────────────────

/// The auto-check toggle writes the app's own state file, not a backend setting.
#[gpui::test]
fn the_auto_check_toggle_writes_the_state_file(cx: &mut TestAppContext) {
    let dir = TempDir::new("drawer-auto-check");
    let file = dir.0.join("state.json");
    let r = open_drawer(cx, StateFile::at(&file));
    assert!(r.shows(cx, "Enabled"), "on by default");
    r.click(cx, ids::SETTINGS_UPDATES_AUTO);
    assert!(r.shows(cx, "Disabled"));
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v[AUTO_CHECK_KEY], serde_json::json!(false));
    assert!(r.actions().is_empty(), "nothing reaches the backend");
    r.click(cx, ids::SETTINGS_UPDATES_AUTO);
    assert!(StateFile::at(&file).load_auto_check());
}

/// Check now goes through the app's updates store; an available update shows its install
/// button and notes.
#[gpui::test]
fn check_now_goes_through_the_store(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    let version = format!(
        "Keitora {}",
        cx.read(|cx| crate::updates::store(cx)
            .read(cx)
            .state()
            .current_version
            .clone())
    );
    assert!(r.shows(cx, &version));
    r.click(cx, ids::SETTINGS_UPDATES_CHECK);
    assert!(r.actions().contains(&Action::UpdateCheck));
    r.mock
        .set_update_available("0.6.0", "https://example.com/releases/0.6.0");
    cx.run_until_parked();
    r.settle(cx);
    assert!(r.shows(cx, "Version 0.6.0 is available"));
    assert!(r.exists(cx, ids::SETTINGS_UPDATES_INSTALL));
}

// ── Agent CLI updates ─────────────────────────────────────────────────────────

/// Each CLI has its lines; `check now` asks the backend with force.
#[gpui::test]
fn agent_lines_and_check_now(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    r.mock.set_agent_update(codex_available());
    cx.run_until_parked();
    r.settle(cx);
    for cli in CLI_KINDS {
        assert!(r.exists(cx, ids::settings_agent(cli.as_str())));
    }
    assert!(r.shows(cx, "0.163.0 available"));
    assert!(r.shows(cx, "installed 0.160.0 · latest 0.163.0 · via npm"));
    r.mock.clear_log();
    r.click(cx, ids::SETTINGS_AGENTS_CHECK);
    assert_eq!(r.actions(), vec![Action::AgentUpdatesCheck { force: true }]);
}

/// The interval: a new value saves on Enter or blur; an invalid one goes back to the saved
/// one; the same value saves nothing; a failed save goes back and toasts.
#[gpui::test]
fn the_check_interval_saves_on_enter_or_blur(cx: &mut TestAppContext) {
    let r = open_drawer(cx, StateFile::memory());
    let seeded = r.saved_hours(cx).expect("the read landed");
    assert_eq!(r.hours_text(cx), seeded.to_string(), "seeded from the read");

    r.type_hours(cx, "12", "enter");
    assert_eq!(
        r.actions(),
        vec![Action::SetAgentUpdateCheckHours { hours: 12 }]
    );
    assert_eq!(r.saved_hours(cx), Some(12));

    r.mock.clear_log();
    r.type_hours(cx, "abc", "enter");
    assert_eq!(r.hours_text(cx), "12", "invalid goes back");
    r.type_hours(cx, "500", "enter");
    assert_eq!(r.hours_text(cx), "12", "over 168 goes back");
    r.type_hours(cx, "12", "enter");
    assert!(r.actions().is_empty(), "unchanged and invalid save nothing");

    r.mock.fail_next(ActionKind::SetAgentUpdateCheckHours);
    r.type_hours(cx, "3", "enter");
    assert_eq!(r.hours_text(cx), "12", "a failed save goes back");
    assert_eq!(r.saved_hours(cx), Some(12));
    assert_eq!(
        r.notice_body(cx).as_deref(),
        Some("Could not save setting: injected failure: SetAgentUpdateCheckHours")
    );

    // Blur saves too.
    r.mock.clear_log();
    r.type_hours(cx, "0", "end");
    let drawer = r.drawer(cx).unwrap();
    r.act(cx, |w, cx| {
        let h = drawer.read(cx).focus_handle().clone();
        w.focus(&h, cx);
    });
    assert_eq!(
        r.actions(),
        vec![Action::SetAgentUpdateCheckHours { hours: 0 }]
    );
}

/// Without a settings read (the real backend's is not there yet) the interval is unknown:
/// the field is empty, not a guessed 6, and any valid value saves.
#[gpui::test]
fn without_a_settings_read_the_interval_is_unknown(cx: &mut TestAppContext) {
    let r = super::settings::open_tall(cx, StateFile::memory());
    cx.update(|cx| cx.set_reduce_motion(true));
    r.activate(cx);
    r.mock.fail_next_settings_read();
    r.open_settings(cx, SettingsSection::General);
    r.settle(cx);
    r.mock.clear_log();
    assert_eq!(r.hours_text(cx), "", "unknown, not the default");
    assert_eq!(r.saved_hours(cx), None);
    // Invalid goes back to unknown.
    r.type_hours(cx, "abc", "enter");
    assert_eq!(r.hours_text(cx), "");
    assert!(r.actions().is_empty());
    // The default's value saves: nothing says it is the saved one.
    r.type_hours(cx, "6", "enter");
    assert_eq!(
        r.actions(),
        vec![Action::SetAgentUpdateCheckHours { hours: 6 }]
    );
    assert_eq!(r.saved_hours(cx), Some(6));
    // A failed save goes back to unknown.
    r.mock.fail_next(ActionKind::SetAgentUpdateCheckHours);
    r.type_hours(cx, "3", "enter");
    assert_eq!(r.saved_hours(cx), Some(6), "back to the last saved");
    assert_eq!(r.hours_text(cx), "6");
}

// ── The AgentUpdate dialog ────────────────────────────────────────────────────

/// The banner's `update` opens the dialog (no stub); it runs at once where nothing asks,
/// shows the command, takes the outcome that arrives after its start, and its restart
/// asks the banner's restart and closes the update pane.
#[gpui::test]
fn the_banner_opens_the_dialog_which_runs_and_reports(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, false);
    // An outcome from before this run never counts.
    r.mock
        .finish_agent_run(CliKind::Codex, RunOutcome::TimedOut);
    cx.run_until_parked();
    r.mock.clear_log();
    r.click(cx, ids::agent_update("codex"));
    assert!(r.actions().contains(&Action::AgentUpdateRun {
        cli: CliKind::Codex
    }));
    assert!(matches!(
        r.agent_step(cx),
        Some(AgentUpdateStep::Running(_))
    ));
    assert!(r.shows(cx, "Update Codex"));
    assert!(r.shows(cx, &format!("Running {COMMAND}")));
    assert!(r.shows(cx, UPDATING), "the old outcome is not this run's");

    r.mock.finish_agent_run(CliKind::Codex, updated());
    cx.run_until_parked();
    r.settle(cx);
    assert!(r.shows(
        cx,
        "Codex updated to 0.163.0 — running sessions keep the old version until restarted"
    ));
    r.mock.clear_log();
    r.click(cx, ids::AGENT_UPDATE_RESTART);
    assert!(r.actions().contains(&Action::AgentUpdateClose));
    assert!(r.actions().contains(&Action::AgentUpdateRestart {
        cli: CliKind::Codex
    }));
    assert!(r.agent_dialog(cx).is_none(), "closed");
}

/// Another CLI's later outcome doesn't hide this dialog's: outcomes are kept per CLI.
#[gpui::test]
fn another_clis_outcome_does_not_hide_this_runs(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, false);
    r.click(cx, ids::agent_update("codex"));
    assert!(r.shows(cx, UPDATING));
    // Claude's outcome first (not this run's), then Codex's, then Claude's again.
    r.mock
        .finish_agent_run(CliKind::Claude, RunOutcome::TimedOut);
    cx.run_until_parked();
    r.settle(cx);
    assert!(r.shows(cx, UPDATING), "Claude's outcome isn't this run's");
    r.mock.finish_agent_run(CliKind::Codex, updated());
    r.mock
        .finish_agent_run(CliKind::Claude, RunOutcome::TimedOut);
    cx.run_until_parked();
    r.settle(cx);
    assert!(
        r.shows(
            cx,
            "Codex updated to 0.163.0 — running sessions keep the old version until restarted"
        ),
        "Codex's outcome stays after Claude's"
    );
    assert!(!r.shows(cx, UPDATING));
}

/// Only Windows asks to stop sessions before an agent update.
#[gpui::test]
fn a_new_shell_asks_before_an_agent_update_on_windows_only(cx: &mut TestAppContext) {
    let r = open(cx, "normal");
    let asks = cx.read(|cx| r.shell.read(cx).agent_update_asks());
    assert_eq!(asks, cfg!(windows));
}

/// On Windows with live sessions it asks first: stop then run, update anyway, or cancel.
#[gpui::test]
fn on_windows_with_live_sessions_it_asks_first(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, true);
    // A CLI the mock's sessions run.
    let (cli, live) = CLI_KINDS
        .into_iter()
        .map(|c| {
            (
                c,
                block_on(r.mock.keitora().agent_updates.agent_update_live_sessions(c)).unwrap(),
            )
        })
        .find(|(_, live)| !live.is_empty())
        .expect("the normal scenario runs sessions");
    let mut entry = codex_available();
    entry.cli = cli;
    r.mock.set_agent_update(entry);
    cx.run_until_parked();
    r.settle(cx);

    // Cancel: nothing ran, so nothing to close.
    r.click(cx, ids::agent_update(cli.as_str()));
    assert_eq!(
        r.agent_step(cx),
        Some(AgentUpdateStep::Ask { count: live.len() })
    );
    r.mock.clear_log();
    r.click(cx, ids::AGENT_UPDATE_CANCEL);
    assert!(r.agent_dialog(cx).is_none());
    assert!(r.actions().is_empty());

    // Stop, then run.
    r.click(cx, ids::agent_update(cli.as_str()));
    r.click(cx, ids::AGENT_UPDATE_STOP);
    let acts = r.actions();
    let stop = acts
        .iter()
        .position(|a| *a == Action::AgentUpdateStop { cli });
    let run = acts
        .iter()
        .position(|a| *a == Action::AgentUpdateRun { cli });
    assert!(stop.is_some() && run.is_some() && stop < run, "{acts:?}");
    assert!(matches!(
        r.agent_step(cx),
        Some(AgentUpdateStep::Running(_))
    ));
}

/// `update anyway` runs without stopping.
#[gpui::test]
fn update_anyway_runs_without_stopping(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, true);
    let cli = CLI_KINDS
        .into_iter()
        .find(|c| {
            !block_on(
                r.mock
                    .keitora()
                    .agent_updates
                    .agent_update_live_sessions(*c),
            )
            .unwrap()
            .is_empty()
        })
        .unwrap();
    let mut entry = codex_available();
    entry.cli = cli;
    r.mock.set_agent_update(entry);
    cx.run_until_parked();
    r.settle(cx);
    r.click(cx, ids::agent_update(cli.as_str()));
    r.mock.clear_log();
    r.click(cx, ids::AGENT_UPDATE_ANYWAY);
    assert_eq!(r.actions(), vec![Action::AgentUpdateRun { cli }]);
}

/// A refused run or stop shows the error; closing then closes the update pane.
#[gpui::test]
fn a_failed_run_or_stop_shows_the_error(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, false);
    r.mock.fail_next(ActionKind::AgentUpdateRun);
    r.click(cx, ids::agent_update("codex"));
    assert_eq!(
        r.agent_step(cx),
        Some(AgentUpdateStep::Error {
            message: "injected failure: AgentUpdateRun".into()
        })
    );
    assert!(r.shows(cx, "injected failure: AgentUpdateRun"));
    r.mock.clear_log();
    r.click(cx, ids::AGENT_UPDATE_CLOSE);
    assert!(r.agent_dialog(cx).is_none());
    assert_eq!(r.actions(), vec![Action::AgentUpdateClose]);

    r.asks(cx, true);
    let cli = CLI_KINDS
        .into_iter()
        .find(|c| {
            !block_on(
                r.mock
                    .keitora()
                    .agent_updates
                    .agent_update_live_sessions(*c),
            )
            .unwrap()
            .is_empty()
        })
        .unwrap();
    let mut entry = codex_available();
    entry.cli = cli;
    r.mock.set_agent_update(entry);
    cx.run_until_parked();
    r.settle(cx);
    r.click(cx, ids::agent_update(cli.as_str()));
    r.mock.fail_next(ActionKind::AgentUpdateStop);
    r.click(cx, ids::AGENT_UPDATE_STOP);
    assert_eq!(
        r.agent_step(cx),
        Some(AgentUpdateStep::Error {
            message: "Could not stop sessions: injected failure: AgentUpdateStop".into()
        })
    );
}

/// Closing mid-run asks inline; keep running stays; close anyway closes the update pane.
/// Escape mid-run asks the same.
#[gpui::test]
fn closing_mid_run_asks_first(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, false);
    r.click(cx, ids::agent_update("codex"));
    let copy = interrupt_run_copy(CliKind::Codex);
    r.click(cx, ids::AGENT_UPDATE_CLOSE);
    assert!(r.shows(cx, &copy));
    r.click(cx, ids::AGENT_UPDATE_KEEP);
    assert!(!r.shows(cx, &copy));
    assert!(r.agent_dialog(cx).is_some());

    r.press(cx, "escape");
    assert!(r.agent_dialog(cx).is_some(), "Escape mid-run asks too");
    assert!(r.shows(cx, &copy));
    r.mock.clear_log();
    r.click(cx, ids::AGENT_UPDATE_CLOSE_ANYWAY);
    assert!(r.agent_dialog(cx).is_none());
    assert_eq!(r.actions(), vec![Action::AgentUpdateClose]);
}

/// Once the outcome is in, closing doesn't ask; before the run starts the dialog shows
/// `Starting the update…`.
#[gpui::test]
fn after_the_outcome_close_just_closes(cx: &mut TestAppContext) {
    let r = open_offer(cx);
    r.asks(cx, false);
    r.mock
        .delay(ActionKind::AgentUpdateRun, Duration::from_secs(1));
    r.click(cx, ids::agent_update("codex"));
    assert_eq!(r.agent_step(cx), Some(AgentUpdateStep::Preparing));
    assert!(r.shows(cx, STARTING));
    r.timer.advance(Duration::from_secs(1));
    cx.run_until_parked();
    r.settle(cx);
    r.mock.finish_agent_run(
        CliKind::Codex,
        RunOutcome::Failed {
            code: 1,
            hint: None,
        },
    );
    cx.run_until_parked();
    r.settle(cx);
    assert!(r.shows(cx, "The update failed (exit 1)"));
    assert!(
        !r.exists(cx, ids::AGENT_UPDATE_RESTART),
        "nothing to restart"
    );
    r.click(cx, ids::AGENT_UPDATE_CLOSE);
    assert!(r.agent_dialog(cx).is_none());
}

// ── Accessibility ────────────────────────────────────────────────────────────

impl Rig {
    fn agent_snap(
        &self,
        cx: &mut TestAppContext,
        id: &'static str,
    ) -> gpui_kit::test::ElementSnapshot {
        self.win(cx, |w, cx| {
            w.render_frame(cx);
            w.find(id)
        })
    }
}

/// The dialog's progress lines are statuses named by what they say: `Starting the
/// update…`, then `Updating…`, then the outcome.
#[gpui::test]
fn the_update_progress_is_a_status(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open_offer(cx);
    r.asks(cx, false);
    r.mock
        .delay(ActionKind::AgentUpdateRun, Duration::from_secs(1));
    r.click(cx, ids::agent_update("codex"));
    let starting = r.agent_snap(cx, ids::AGENT_UPDATE_PROGRESS);
    assert_eq!(
        (starting.role(), starting.label()),
        (Some(Role::Status), Some(STARTING))
    );
    r.timer.advance(Duration::from_secs(1));
    cx.run_until_parked();
    r.settle(cx);
    let status = r.agent_snap(cx, ids::AGENT_UPDATE_STATUS);
    assert_eq!(
        (status.role(), status.label()),
        (Some(Role::Status), Some(UPDATING))
    );
    r.mock.finish_agent_run(CliKind::Codex, updated());
    cx.run_until_parked();
    r.settle(cx);
    let status = r.agent_snap(cx, ids::AGENT_UPDATE_STATUS);
    assert_eq!(
        status.label(),
        Some("Codex updated to 0.163.0 — running sessions keep the old version until restarted")
    );
}

/// The inline interrupt confirm is an alert dialog named `Interrupt the update?` (React's
/// `role="alertdialog"`), described by its line.
#[gpui::test]
fn the_interrupt_confirm_is_a_named_alert_dialog(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open_offer(cx);
    r.asks(cx, false);
    r.click(cx, ids::agent_update("codex"));
    r.click(cx, ids::AGENT_UPDATE_CLOSE);
    let row = r.agent_snap(cx, ids::AGENT_UPDATE_INTERRUPT);
    assert_eq!(
        (row.role(), row.label()),
        (
            Some(Role::AlertDialog),
            Some(crate::dialog::agent_update::INTERRUPT_NAME)
        )
    );
    let copy = interrupt_run_copy(CliKind::Codex);
    assert_eq!(row.description(), Some(copy.as_str()));
    let dialogs = r.win(cx, |w, _| {
        use gpui_kit::test::TestQueryExt;
        w.find_all_by_role(Role::Dialog)
    });
    assert!(
        dialogs.iter().any(|d| d.label() == Some("Update Codex")),
        "the dialog is named by its title"
    );
}
