//! What the app knows about a herdr server process: its identity, its
//! generation, how it started, how it died, and what reconciling its panes did. Plain
//! values, shared by the recovery policy and the runtime that drives it.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::headroom::HeadroomSnapshot;
use crate::session::SessionKey;

/// Identity of one running herdr server process. `start_time` is seconds since
/// the epoch (as sysinfo reports it); 0 when it could not be read (and a pid of
/// 0 means nothing is known).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInstance {
    pub pid: u32,
    pub start_time: u64,
}

impl ServerInstance {
    /// Whether `other` is the same server process, as far as can be told:
    /// `None` when either side is unknown (pid 0); by pid alone when either
    /// start time is unknown (a pid never changes for one process, so a
    /// different pid is always another server).
    pub fn same_process(&self, other: &ServerInstance) -> Option<bool> {
        if self.pid == 0 || other.pid == 0 {
            return None;
        }
        if self.start_time == 0 || other.start_time == 0 {
            return Some(self.pid == other.pid);
        }
        Some(self == other)
    }
}

/// Monotonic count of server instances the keymap has seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub struct Generation(pub u64);

impl Generation {
    pub fn next(self) -> Self {
        Generation(self.0 + 1)
    }
}

/// How a server instance came to be running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStartHow {
    // Every start now goes through recovery and is labelled by its reason; a
    // plain spawn remains for callers outside it (tests).
    #[allow(dead_code)]
    Spawned,
    Adopted,
    Restart,
    BootRecovery,
}

impl ServerStartHow {
    pub fn as_str(&self) -> &'static str {
        match self {
            ServerStartHow::Spawned => "spawned",
            ServerStartHow::Adopted => "adopted",
            ServerStartHow::Restart => "restart",
            ServerStartHow::BootRecovery => "boot_recovery",
        }
    }
}

/// Which observer noticed the death.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathSource {
    /// Our own child's `wait()` returned.
    Child,
    /// An adopted server stopped answering (or reported itself not running).
    Adopted,
}

impl DeathSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DeathSource::Child => "child",
            DeathSource::Adopted => "adopted",
        }
    }
}

/// One observed server death.
#[derive(Clone, Debug, PartialEq)]
pub struct DeathEvent {
    /// Child only: `ExitStatus::code()`. `None` for an adopted server, or a unix
    /// death by signal.
    pub exit_code: Option<i32>,
    /// Unix only: the terminating signal. Always `None` on Windows.
    pub signal: Option<i32>,
    pub source: DeathSource,
    pub uptime: Duration,
    /// The machine's headroom just after the death (best-effort evidence).
    pub headroom_at_death: Option<HeadroomSnapshot>,
    pub instance: ServerInstance,
    pub detected_at: SystemTime,
}

/// What reconciling a server with the panes it should hold did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// Same lineage: the live panes were re-adopted.
    Adopted,
    /// These sessions (sorted) are owed a resume: a replaced server's restored
    /// shells were closed, or an adopted server has no pane for them.
    NewGeneration { to_resume: Vec<SessionKey> },
}

/// The subset of `herdr status server --json` the backend surfaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerStatus {
    pub running: bool,
    pub version: Option<String>,
    pub protocol: Option<u64>,
    pub socket: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_next_increments() {
        assert_eq!(Generation::default(), Generation(0));
        assert_eq!(Generation(4).next(), Generation(5));
        assert!(Generation(1) < Generation(2));
    }

    #[test]
    fn same_process_compares_as_far_as_the_identities_go() {
        let i = |pid, start_time| ServerInstance { pid, start_time };
        assert_eq!(i(5, 100).same_process(&i(5, 100)), Some(true));
        assert_eq!(
            i(5, 100).same_process(&i(5, 200)),
            Some(false),
            "pid reused"
        );
        assert_eq!(i(5, 100).same_process(&i(6, 100)), Some(false));
        assert_eq!(i(5, 0).same_process(&i(5, 100)), Some(true), "pid only");
        assert_eq!(i(5, 100).same_process(&i(6, 0)), Some(false));
        assert_eq!(i(0, 0).same_process(&i(5, 100)), None, "unknown");
        assert_eq!(i(5, 100).same_process(&i(0, 0)), None);
    }

    #[test]
    fn server_instance_and_generation_round_trip_json() {
        let i = ServerInstance {
            pid: 12345,
            start_time: 1_759_700_000,
        };
        let s = serde_json::to_string(&i).unwrap();
        assert_eq!(s, r#"{"pid":12345,"start_time":1759700000}"#);
        assert_eq!(serde_json::from_str::<ServerInstance>(&s).unwrap(), i);
        let g: Generation = serde_json::from_str("7").unwrap();
        assert_eq!(g, Generation(7));
    }
}
