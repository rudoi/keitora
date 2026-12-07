//! The banner stack's intents and events without a window: begin in the store, run through
//! the controller over a `Demo`, fold the result, and check the recorded calls, the
//! store and the notices.

use std::sync::Arc;

use futures::executor::block_on;
use keitora_demo::{Action, ActionKind, Demo};
use keitora_surfaces::agent_updates::{
    AgentUpdateEntry, AgentUpdateState, RunOutcome, StoppedSession,
};
use keitora_surfaces::{ManualTimer, RecoveryPhase};

use super::*;
use crate::toast::ToastKind;

struct Rig {
    mock: Demo,
    ctl: BannerController,
    store: BannerStore,
}

/// A stack's store over the `normal` scenario, seeded as the stack seeds it.
fn rig() -> Rig {
    let mock = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
    let ctl = BannerController::new(mock.keitora());
    let mut store = BannerStore::default();
    let (recovery, agent, daemon) = ctl.seeds();
    store.seed_recovery(block_on(recovery).unwrap());
    store.seed_agent(block_on(agent).unwrap());
    store.seed_daemon(block_on(daemon).unwrap());
    mock.clear_log();
    Rig { mock, ctl, store }
}

impl Rig {
    /// Dispatch as the stack does: begin, then (when it runs) the call and its fold.
    fn dispatch(&mut self, intent: BannerIntent) -> Option<Vec<Notice>> {
        if !self.store.begin(&intent) {
            return None;
        }
        let (intent, done) = block_on(self.ctl.run(intent));
        Some(self.store.settle(intent, done))
    }

    fn settle(&mut self, intent: BannerIntent) -> Vec<Notice> {
        self.dispatch(intent).expect("it runs")
    }

    fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|l| l.action)
            .collect()
    }

    /// `cli`'s update shows as available.
    fn available(&mut self, cli: CliKind) {
        let entry = AgentUpdateEntry {
            state: AgentUpdateState::Available {
                installed: "2.0.9".into(),
                latest: "2.1.0".into(),
                command: Some("claude update".into()),
            },
            installed: Some("2.0.9".into()),
            latest: Some("2.1.0".into()),
            command: Some("claude update".into()),
            ..AgentUpdateEntry::unchecked(cli)
        };
        self.mock.set_agent_update(entry);
        let snap = block_on(self.ctl.seeds().1).unwrap();
        self.store.apply_event(&Event::AgentUpdatesStatus(snap));
    }

    fn state(&self, cli: CliKind) -> Option<AgentUpdateState> {
        let agent = self.store.agent.as_ref()?;
        Some(agent.agents.get(&cli)?.state.clone())
    }
}

/// The toasts the notices raise, as (tone, text).
fn toasts(notices: &[Notice]) -> Vec<(ToastKind, String)> {
    notices
        .iter()
        .map(|n| {
            let t = n.toast();
            (t.kind, t.body)
        })
        .collect()
}

fn skip() -> BannerIntent {
    BannerIntent::SkipAgent {
        cli: CliKind::Claude,
        version: "2.1.0".into(),
    }
}

#[test]
fn skip_replaces_the_snapshot() {
    let mut r = rig();
    r.available(CliKind::Claude);
    assert!(matches!(
        r.state(CliKind::Claude),
        Some(AgentUpdateState::Available { .. })
    ));
    let notices = r.settle(skip());
    assert!(notices.is_empty());
    assert_eq!(
        r.actions(),
        [Action::AgentUpdateSkip {
            cli: CliKind::Claude,
            version: "2.1.0".into()
        }]
    );
    assert!(
        !matches!(
            r.state(CliKind::Claude),
            Some(AgentUpdateState::Available { .. })
        ),
        "the reply replaced the snapshot: {:?}",
        r.state(CliKind::Claude)
    );
}

#[test]
fn a_failed_skip_toasts() {
    let mut r = rig();
    r.available(CliKind::Claude);
    let before = r.store.agent.clone();
    r.mock.fail_next(ActionKind::AgentUpdateSkip);
    let notices = r.settle(skip());
    assert_eq!(
        toasts(&notices),
        [(
            ToastKind::Error,
            "Could not skip: injected failure: AgentUpdateSkip".to_string()
        )]
    );
    assert_eq!(r.store.agent, before, "the row stays");
}

#[test]
fn resume_calls_the_backend() {
    let mut r = rig();
    assert!(r.settle(BannerIntent::ResumeNow).is_empty());
    assert_eq!(r.actions(), [Action::RecoveryResumeNow]);
}

#[test]
fn a_failed_resume_toasts() {
    let mut r = rig();
    r.mock.fail_next(ActionKind::RecoveryResumeNow);
    assert_eq!(
        toasts(&r.settle(BannerIntent::ResumeNow)),
        [(
            ToastKind::Error,
            "Resume failed: injected failure: RecoveryResumeNow".to_string()
        )]
    );
}

#[test]
fn a_restart_reply_names_how_many_sessions_it_restarts() {
    let mut r = rig();
    let restart = |cli| BannerIntent::RestartAgents { cli };
    // A restart hides the outcome row before its call.
    assert!(r.store.begin(&restart(CliKind::Antigravity)));
    assert!(r.store.outcome_dismissed);
    let (intent, done) = block_on(r.ctl.run(restart(CliKind::Antigravity)));
    assert_eq!(
        toasts(&r.store.settle(intent, done)),
        [(
            ToastKind::Info,
            "No antigravity sessions to restart".to_string()
        )]
    );
    // One stopped session, plus the fixture's five live Claude sessions.
    r.mock.set_agent_stopped(vec![StoppedSession {
        session: UpdateSession {
            project: "my-game".into(),
            worktree: "charlie".into(),
        },
        cli: CliKind::Claude,
    }]);
    assert_eq!(
        toasts(&r.settle(restart(CliKind::Claude))),
        [(ToastKind::Info, "Restarting 6 claude sessions".to_string())]
    );
    r.mock.fail_next(ActionKind::AgentUpdateRestart);
    assert_eq!(
        toasts(&r.settle(restart(CliKind::Claude))),
        [(
            ToastKind::Error,
            "Could not restart: injected failure: AgentUpdateRestart".to_string()
        )]
    );
    assert_eq!(
        r.actions()
            .into_iter()
            .filter(|a| matches!(a, Action::AgentUpdateRestart { .. }))
            .count(),
        3
    );
}

#[test]
fn a_check_is_ignored_while_one_is_in_flight_and_its_reply_replaces_the_snapshot() {
    let mut r = rig();
    assert!(r.store.begin(&BannerIntent::CheckAgents));
    assert!(r.store.checking);
    assert!(
        r.dispatch(BannerIntent::CheckAgents).is_none(),
        "a second check waits"
    );
    assert_eq!(r.actions(), [], "nothing called for it");
    let (intent, done) = block_on(r.ctl.run(BannerIntent::CheckAgents));
    assert!(r.store.settle(intent, done).is_empty());
    assert!(!r.store.checking);
    assert_eq!(r.actions(), [Action::AgentUpdatesCheck { force: true }]);
    // A failed check says so and is no longer in flight.
    r.mock.fail_next(ActionKind::AgentUpdatesCheck);
    let notices = r.settle(BannerIntent::CheckAgents);
    let [(tone, body)] = toasts(&notices).try_into().unwrap();
    assert!(
        tone == ToastKind::Error && body.starts_with("Agent update check failed: "),
        "{body}"
    );
    assert!(!r.store.checking);
}

/// A seed applies only if no event of its kind arrived first.
#[test]
fn a_seed_never_overrides_an_event() {
    let mut store = BannerStore::default();
    let restarting = DaemonRecovery {
        phase: RecoveryPhase::Restarting,
        ..DaemonRecovery::healthy()
    };
    assert!(store.apply_event(&Event::DaemonRecovery(restarting.clone())));
    assert!(!store.seed_recovery(DaemonRecovery::healthy()));
    assert_eq!(store.recovery, restarting);
    let mut fresh = BannerStore::default();
    assert!(fresh.seed_recovery(restarting.clone()));
    assert_eq!(fresh.recovery, restarting);

    let snapshot = rig().store.agent.unwrap();
    assert!(store.apply_event(&Event::AgentUpdatesStatus(snapshot.clone())));
    assert!(!store.seed_agent(snapshot.clone()), "the event came first");
    assert!(fresh.seed_agent(snapshot.clone()));
    assert!(!fresh.seed_agent(snapshot), "one seed only");
}

/// A run's event numbers it and brings the outcome row back; `later` hides only an
/// available release.
#[test]
fn events_number_the_runs_and_later_needs_an_available_release() {
    let mut r = rig();
    r.store.outcome_dismissed = true;
    let run = |cli| {
        Event::AgentUpdateRun(AgentRunEvent {
            cli,
            outcome: RunOutcome::TimedOut,
        })
    };
    assert!(r.store.apply_event(&run(CliKind::Claude)));
    assert!(r.store.apply_event(&run(CliKind::Codex)));
    assert_eq!(r.store.run_seq, 2);
    assert!(!r.store.outcome_dismissed);
    assert_eq!(
        r.store.runs.get(CliKind::Claude).as_ref().map(|(n, _)| *n),
        Some(1)
    );
    assert!(
        !r.store.apply_event(&Event::TasksChanged),
        "not the stack's"
    );
    assert!(!r.store.later(CliKind::Codex), "nothing available");
    r.available(CliKind::Claude);
    assert!(r.store.later(CliKind::Claude));
    assert_eq!(r.store.later.get(CliKind::Claude).as_deref(), Some("2.1.0"));
}

// ---- the restart advice ---------------------------------------------------------------

fn daemon(state: DaemonState, restart_advised: bool) -> Event {
    Event::DaemonStatus(DaemonInfo {
        state,
        restart_advised,
        ..DaemonInfo::never_started()
    })
}

#[test]
fn the_restart_advice_shows_only_while_advised_and_connected() {
    let mut r = rig();
    assert!(r.store.daemon_connected, "seeded from the normal scenario");
    assert!(!r.store.restart_shown());
    assert!(BannerStore::hears(&daemon(DaemonState::Connected, true)));
    assert!(r.store.apply_event(&daemon(DaemonState::Connected, true)));
    assert!(r.store.restart_shown());
    // The same status again changes nothing (no redraw).
    assert!(!r.store.apply_event(&daemon(DaemonState::Connected, true)));
    for state in [DaemonState::Disconnected, DaemonState::NeverStarted] {
        let mut s = BannerStore::default();
        assert!(!s.apply_event(&daemon(state, true)));
        assert!(!s.restart_shown(), "{state:?}");
    }
    assert!(r.store.apply_event(&daemon(DaemonState::Connected, false)));
    assert!(!r.store.restart_shown());
}

#[test]
fn a_dismissal_lasts_until_the_advice_goes() {
    let mut s = BannerStore::default();
    s.apply_event(&daemon(DaemonState::Connected, true));
    assert!(s.dismiss_restart());
    assert!(!s.restart_shown());
    assert!(!s.dismiss_restart(), "already hidden");
    // The same advice told again stays dismissed, also across a disconnect while advised.
    assert!(!s.apply_event(&daemon(DaemonState::Connected, true)));
    assert!(!s.apply_event(&daemon(DaemonState::Disconnected, true)));
    assert!(!s.apply_event(&daemon(DaemonState::Connected, true)));
    assert!(!s.restart_shown());
    // A status without the advice clears the dismissal: advice raised again shows.
    assert!(!s.apply_event(&daemon(DaemonState::Connected, false)));
    assert!(!s.restart_dismissed);
    assert!(s.apply_event(&daemon(DaemonState::Connected, true)));
    assert!(s.restart_shown());
}

#[test]
fn the_daemon_seed_applies_only_before_any_status_event() {
    let mut s = BannerStore::default();
    let advised = DaemonInfo {
        state: DaemonState::Connected,
        restart_advised: true,
        ..DaemonInfo::never_started()
    };
    assert!(s.seed_daemon(advised.clone()));
    assert!(s.restart_shown());
    let mut s = BannerStore::default();
    s.apply_event(&daemon(DaemonState::Connected, false));
    assert!(!s.seed_daemon(advised), "an event already told the stack");
    assert!(!s.restart_shown());
}
