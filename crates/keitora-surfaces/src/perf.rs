//! The perf sampler's wire types (`src/lib/perf.ts`): one sample of the whole breakdown.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Holds the perf sampler running for as long as it lives: the backend counts holders and
/// samples while there is one. Dropping the last one stops sampling at once and clears the
/// snapshot.
#[must_use = "dropping the lease stops sampling"]
pub struct PerfLease {
    release: Option<Box<dyn FnOnce() + Send>>,
}

impl PerfLease {
    /// A lease that runs `release` when dropped.
    pub fn new(release: impl FnOnce() + Send + 'static) -> PerfLease {
        PerfLease {
            release: Some(Box::new(release)),
        }
    }

    /// A lease with nothing to release.
    pub fn none() -> PerfLease {
        PerfLease { release: None }
    }
}

impl Drop for PerfLease {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl fmt::Debug for PerfLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PerfLease")
            .field("held", &self.release.is_some())
            .finish()
    }
}

/// One sample of the whole breakdown, as the overlay pulls it (`perf_snapshot`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PerfSnapshot {
    /// When the sample was taken, unix milliseconds.
    pub at_ms: u64,
    pub machine: PerfMachine,
    pub rows: Vec<PerfRow>,
}

/// Machine-wide totals for the overlay's header.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PerfMachine {
    pub cpu_percent: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
}

/// What a row stands for.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PerfRowKind {
    Project,
    Worktree,
    Keitora,
    Herdr,
    Other,
}

/// One row of the overlay's table.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PerfRow {
    /// `project:{p}`, `worktree:{p}/{w}`, `keitora`, `herdr` or `other`.
    pub key: String,
    pub kind: PerfRowKind,
    /// The resolved project name; set for project and worktree rows.
    pub project: Option<String>,
    /// Set for worktree rows.
    pub worktree: Option<String>,
    /// The session has a pane whose root processes are not known yet.
    pub resolving: bool,
    /// Whole-machine percent, summed over the row's processes.
    pub cpu_percent: f32,
    pub mem_bytes: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub proc_count: u32,
    /// Processes attributed by path rather than by a pane's process tree.
    pub inferred_count: u32,
    pub history: PerfHistory,
    /// Empty for project rows.
    pub top_procs: Vec<PerfProc>,
}

/// A row's recent samples, oldest first, at most [`HISTORY_LEN`] each.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct PerfHistory {
    pub cpu: Vec<f32>,
    pub mem: Vec<u64>,
}

/// One process listed under a row.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PerfProc {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub mem_bytes: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    /// Attributed by path, not by a pane's process tree.
    pub inferred: bool,
}

/// Samples kept per row's history, and the sparkline's slot count.
pub const HISTORY_LEN: usize = 150;

#[cfg(test)]
mod tests {
    #[test]
    fn a_perf_lease_releases_once_when_dropped() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;
        let n = Arc::new(AtomicU32::new(0));
        let c = n.clone();
        let lease = PerfLease::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert!(format!("{lease:?}").contains("true"));
        drop(lease);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(PerfLease::none());
    }

    use serde_json::json;

    use super::*;
    use PerfRowKind::*;

    /// A snapshot parses from the sampler's wire JSON and writes the same JSON back.
    #[test]
    fn snapshot_wire_shape_round_trips() {
        let want = json!({
            "at_ms": 1_700_000_000_123u64,
            "machine": {
                "cpu_percent": 12.5,
                "mem_used": 4096,
                "mem_total": 8192,
                "disk_read_bps": 10,
                "disk_write_bps": 20,
            },
            "rows": [
                {
                    "key": "worktree:proj/alpha",
                    "kind": "worktree",
                    "project": "proj",
                    "worktree": "alpha",
                    "resolving": true,
                    "cpu_percent": 2.5,
                    "mem_bytes": 1024,
                    "disk_read_bps": 1,
                    "disk_write_bps": 2,
                    "proc_count": 3,
                    "inferred_count": 1,
                    "history": {"cpu": [0.5, 2.5], "mem": [512, 1024]},
                    "top_procs": [{
                        "pid": 42,
                        "name": "claude",
                        "cpu_percent": 2.5,
                        "mem_bytes": 1024,
                        "disk_read_bps": 1,
                        "disk_write_bps": 2,
                        "inferred": true,
                    }],
                },
                {
                    "key": "other",
                    "kind": "other",
                    "project": null,
                    "worktree": null,
                    "resolving": false,
                    "cpu_percent": 0.0,
                    "mem_bytes": 0,
                    "disk_read_bps": 0,
                    "disk_write_bps": 0,
                    "proc_count": 0,
                    "inferred_count": 0,
                    "history": {"cpu": [], "mem": []},
                    "top_procs": [],
                },
            ],
        });
        let snap: PerfSnapshot = serde_json::from_value(want.clone()).unwrap();
        assert_eq!(snap.rows[0].kind, Worktree);
        assert!(snap.rows[0].top_procs[0].inferred);
        assert_eq!(serde_json::to_value(&snap).unwrap(), want);
    }

    #[test]
    fn row_kinds_serialize_snake_case() {
        for (kind, s) in [
            (Project, "project"),
            (Worktree, "worktree"),
            (Keitora, "keitora"),
            (Herdr, "herdr"),
            (Other, "other"),
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(s));
            assert_eq!(
                serde_json::from_value::<PerfRowKind>(json!(s)).unwrap(),
                kind
            );
        }
    }
}
