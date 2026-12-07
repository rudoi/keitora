//! The banner stack's state and its controller. `BannerStore` holds what the strips draw
//! from (the recovery snapshot, whether the server's restart is advised, the agent update
//! snapshot, the `later` choices, the update runs heard so far) and folds both the backend's
//! events and the stack's own intents;
//! `BannerController` is the one place a banner intent becomes a Surface call.

use futures::future::BoxFuture;
use futures::FutureExt;
use keitora_surfaces::agent_updates::{
    AgentRunEvent, AgentUpdateState, AgentUpdatesSnapshot, UpdateSession,
};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::{
    BackendError, BackendFuture, CliKind, DaemonInfo, DaemonRecovery, DaemonState, Event,
    EventReceiver, Keitora,
};

use crate::banners::agent_update::LaterMap;
use crate::intent::Notice;
use crate::toast::Toast;

/// Something the banner stack asks the backend to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BannerIntent {
    /// The settings section's `check now`.
    CheckAgents,
    /// `skip this version`.
    SkipAgent { cli: CliKind, version: String },
    /// Restart `cli`'s stopped and running sessions (the outcome row, the AgentUpdate dialog).
    RestartAgents { cli: CliKind },
    /// Resume suspended and waiting sessions now, ignoring the memory check.
    ResumeNow,
}

/// The typed result of a banner intent's call.
#[derive(Clone, Debug, PartialEq)]
pub enum BannerDone {
    /// A check or a skip: the new snapshot.
    Snapshot(Result<Box<AgentUpdatesSnapshot>, BackendError>),
    /// The sessions a restart restarts.
    Restarted(Result<Vec<UpdateSession>, BackendError>),
    Unit(Result<(), BackendError>),
}

/// What the strips draw from.
#[derive(Clone, Debug)]
pub struct BannerStore {
    /// Healthy until the seed.
    pub recovery: DaemonRecovery,
    /// A recovery event arrived, so the seed is stale.
    pub recovery_seen: bool,
    pub agent: Option<AgentUpdatesSnapshot>,
    pub later: LaterMap,
    /// Update runs heard so far: the latest is number `run_seq`.
    pub run_seq: u64,
    /// Each CLI's latest run and its number: another CLI's later run never hides it.
    pub runs: ByCli<Option<(u64, AgentRunEvent)>>,
    /// The settings section's manual check is in flight.
    pub checking: bool,
    pub outcome_dismissed: bool,
    /// The running server was adopted with other start inputs than this app's: a restart
    /// would apply them.
    pub restart_advised: bool,
    /// The restart strip was dismissed for this run; cleared once the advice goes.
    pub restart_dismissed: bool,
    /// The server is connected (the strip shows only then).
    pub daemon_connected: bool,
    /// A daemon status event arrived, so the seed is stale.
    pub daemon_seen: bool,
}

impl Default for BannerStore {
    fn default() -> Self {
        BannerStore {
            recovery: DaemonRecovery::healthy(),
            recovery_seen: false,
            agent: None,
            later: ByCli::from_fn(|_| None),
            run_seq: 0,
            runs: ByCli::default(),
            checking: false,
            outcome_dismissed: false,
            restart_advised: false,
            restart_dismissed: false,
            daemon_connected: false,
            daemon_seen: false,
        }
    }
}

impl BannerStore {
    /// Fold a backend event; true when the strips changed. Only recovery, daemon status
    /// and agent update events reach the stack.
    pub fn apply_event(&mut self, ev: &Event) -> bool {
        match ev {
            Event::DaemonRecovery(r) => {
                self.recovery_seen = true;
                self.set_recovery(r.clone())
            }
            Event::DaemonStatus(d) => {
                self.daemon_seen = true;
                self.set_daemon(d)
            }
            Event::AgentUpdatesStatus(s) => {
                self.agent = Some(s.clone());
                true
            }
            Event::AgentUpdateRun(e) => {
                self.run_seq += 1;
                self.runs.set(e.cli, Some((self.run_seq, e.clone())));
                self.outcome_dismissed = false;
                true
            }
            _ => false,
        }
    }

    /// Whether the stack listens for `ev` at all.
    pub fn hears(ev: &Event) -> bool {
        matches!(
            ev,
            Event::DaemonRecovery(_)
                | Event::DaemonStatus(_)
                | Event::AgentUpdatesStatus(_)
                | Event::AgentUpdateRun(_)
        )
    }

    /// The daemon status seed, unless an event already told the stack; true when the strips
    /// changed.
    pub fn seed_daemon(&mut self, d: DaemonInfo) -> bool {
        !self.daemon_seen && self.set_daemon(&d)
    }

    /// Whether the restart strip shows: the restart is advised, connected, and not
    /// dismissed this run.
    pub fn restart_shown(&self) -> bool {
        self.restart_advised && self.daemon_connected && !self.restart_dismissed
    }

    /// Hide the restart strip for this run; true when it hid.
    pub fn dismiss_restart(&mut self) -> bool {
        let shown = self.restart_shown();
        self.restart_dismissed = true;
        shown
    }

    /// Take the server's status; true when the restart strip changed. Once the advice goes
    /// (a restart, a stop), a dismissal goes with it: advice raised again shows again.
    fn set_daemon(&mut self, d: &DaemonInfo) -> bool {
        let shown = self.restart_shown();
        self.restart_advised = d.restart_advised;
        self.daemon_connected = d.state == DaemonState::Connected;
        if !self.restart_advised {
            self.restart_dismissed = false;
        }
        shown != self.restart_shown()
    }

    /// The recovery seed, unless an event already told the stack; true when it changed.
    pub fn seed_recovery(&mut self, r: DaemonRecovery) -> bool {
        !self.recovery_seen && self.set_recovery(r)
    }

    /// The agent update seed, unless an event already brought a snapshot; true when used.
    pub fn seed_agent(&mut self, a: AgentUpdatesSnapshot) -> bool {
        if self.agent.is_some() {
            return false;
        }
        self.agent = Some(a);
        true
    }

    fn set_recovery(&mut self, r: DaemonRecovery) -> bool {
        if r == self.recovery {
            return false;
        }
        self.recovery = r;
        true
    }

    /// `later`: hide `cli`'s row until a newer release (only while one is available); true
    /// when it hid.
    pub fn later(&mut self, cli: CliKind) -> bool {
        let latest = self
            .agent
            .as_ref()
            .and_then(|a| match &a.agents.get(&cli)?.state {
                AgentUpdateState::Available { latest, .. } => Some(latest.clone()),
                _ => None,
            });
        let Some(latest) = latest else {
            return false;
        };
        self.later.set(cli, Some(latest));
        true
    }

    /// Start `intent`: whether it runs. A check waits for one in flight; a restart hides the
    /// outcome row first.
    pub fn begin(&mut self, intent: &BannerIntent) -> bool {
        match intent {
            BannerIntent::CheckAgents if self.checking => false,
            BannerIntent::CheckAgents => {
                self.checking = true;
                true
            }
            BannerIntent::RestartAgents { .. } => {
                self.outcome_dismissed = true;
                true
            }
            BannerIntent::SkipAgent { .. } | BannerIntent::ResumeNow => true,
        }
    }

    /// Fold a settled intent's result; the toasts it raises.
    pub fn settle(&mut self, intent: BannerIntent, done: BannerDone) -> Vec<Notice> {
        let mut notices = Vec::new();
        match (intent, done) {
            (BannerIntent::CheckAgents, BannerDone::Snapshot(r)) => {
                match r {
                    Ok(snapshot) => self.agent = Some(*snapshot),
                    Err(e) => notices.push(Notice::failure(Some("Agent update check failed"), &e)),
                }
                self.checking = false;
            }
            (BannerIntent::SkipAgent { .. }, BannerDone::Snapshot(r)) => match r {
                Ok(snapshot) => self.agent = Some(*snapshot),
                Err(e) => notices.push(Notice::failure(Some("Could not skip"), &e)),
            },
            (BannerIntent::RestartAgents { cli }, BannerDone::Restarted(r)) => {
                let name = cli.as_str();
                notices.push(match r {
                    Ok(keys) if keys.is_empty() => {
                        Notice::Toast(Toast::info(format!("No {name} sessions to restart")))
                    }
                    Ok(keys) => {
                        let n = keys.len();
                        let noun = if n == 1 { "session" } else { "sessions" };
                        Notice::Toast(Toast::info(format!("Restarting {n} {name} {noun}")))
                    }
                    Err(e) => Notice::failure(Some("Could not restart"), &e),
                });
            }
            (BannerIntent::ResumeNow, BannerDone::Unit(Err(e))) => {
                notices.push(Notice::failure(Some("Resume failed"), &e));
            }
            // A resume that went through shows in the recovery events; a result never meets
            // another intent's kind (the controller pairs them).
            _ => {}
        }
        notices
    }
}

#[derive(Clone)]
pub struct BannerController {
    keitora: Keitora,
}

impl BannerController {
    pub fn new(keitora: Keitora) -> Self {
        BannerController { keitora }
    }

    /// The world's events.
    pub fn subscribe(&self) -> EventReceiver {
        self.keitora.subscribe()
    }

    /// The recovery, agent update and daemon status snapshots the stack starts from.
    pub fn seeds(
        &self,
    ) -> (
        BackendFuture<DaemonRecovery>,
        BackendFuture<AgentUpdatesSnapshot>,
        BackendFuture<DaemonInfo>,
    ) {
        (
            self.keitora.sessions.daemon_recovery(),
            self.keitora.agent_updates.agent_updates_status(),
            self.keitora.sessions.daemon_status(),
        )
    }

    /// Run an intent's call.
    pub fn run(&self, intent: BannerIntent) -> BoxFuture<'static, (BannerIntent, BannerDone)> {
        let b = &self.keitora;
        let snapshot = |f: BackendFuture<AgentUpdatesSnapshot>| {
            f.map(|r| BannerDone::Snapshot(r.map(Box::new))).boxed()
        };
        let done: BoxFuture<'static, BannerDone> = match &intent {
            BannerIntent::CheckAgents => snapshot(b.agent_updates.agent_updates_check(true)),
            BannerIntent::SkipAgent { cli, version } => {
                snapshot(b.agent_updates.agent_update_skip(*cli, version))
            }
            BannerIntent::RestartAgents { cli } => b
                .agent_updates
                .agent_update_restart(*cli)
                .map(BannerDone::Restarted)
                .boxed(),
            BannerIntent::ResumeNow => b
                .sessions
                .recovery_resume_now()
                .map(BannerDone::Unit)
                .boxed(),
        };
        async move { (intent, done.await) }.boxed()
    }
}

#[cfg(test)]
#[path = "banner_store_tests.rs"]
mod tests;
