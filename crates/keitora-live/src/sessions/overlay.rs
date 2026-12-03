//! The rail's sessions with the host's sessions laid over the hook rows.
//!
//! While the host's server runs, every row is confirmed (`stale` false):
//! - a lane with a pane reads as its agent's hook last wrote it (busy, waiting, idle). A
//!   launch resets the hook row to `offline` before the pane exists, so a lane whose agent
//!   hasn't written yet (or has no row) reads `idle` with its agent `starting`, which
//!   attention treats as no turn at all. An agent whose hooks never write stays there
//!   indefinitely (no grace timer). The pane ends with its agent (a launch types
//!   `"<agent>" & exit`), so a dead agent's last state never lingers on a live lane.
//!   Hook rows carry nothing that ties them to a launch: a hook the closed agent fired
//!   just before a restart, landing after the reset, reads as the new agent's (a narrow
//!   window; closing it needs a per-launch token in the hook's payload);
//! - a lane this backend launched before but whose pane is gone reads `offline`;
//! - every other lane reads as its hook wrote it.
//!
//! Terminated lanes come from the flag store. Without a running server the hook rows read
//! as written and stale.

use std::collections::{HashMap, HashSet};

use keitora_core::projects::sessions::reconciled_sessions_in;
use keitora_core::projects::SessionSource;
use keitora_tasks::{LocalStore, ProjectConfig, UserConfig, WorktreeSession};

use super::flags::SessionFlags;
use super::map::SessionMap;
use crate::registry_view::RegistryView;

/// One read's view of the host's sessions, keyed by resolved name.
#[derive(Debug, Default)]
pub(crate) struct SessionOverlay {
    connected: bool,
    /// Worktrees with a running pane.
    live: HashMap<String, HashSet<String>>,
    /// Worktrees this backend launched at some point.
    known: HashMap<String, HashSet<String>>,
    terminated: HashMap<String, HashSet<String>>,
}

impl SessionOverlay {
    /// The overlay for `user`'s projects now, resolved through `view`.
    pub(crate) fn build(
        view: &RegistryView,
        user: &UserConfig,
        map: &SessionMap,
        flags: &SessionFlags,
        connected: bool,
    ) -> SessionOverlay {
        let resolved: HashMap<&str, String> = user
            .projects
            .iter()
            .filter_map(|(key, pref)| {
                let c = view.resolve(pref).ok()?;
                Some((key.as_str(), c.project.name))
            })
            .collect();
        let mut o = SessionOverlay {
            connected,
            ..SessionOverlay::default()
        };
        if connected {
            for ((key, wt), _) in map.all() {
                if let Some(r) = resolved.get(key.as_str()) {
                    o.live.entry(r.clone()).or_default().insert(wt);
                }
            }
        }
        for e in &flags.entries {
            let Some(r) = resolved.get(e.key.as_str()) else {
                continue;
            };
            o.known
                .entry(r.clone())
                .or_default()
                .insert(e.worktree.clone());
            if e.flag.terminated {
                o.terminated
                    .entry(r.clone())
                    .or_default()
                    .insert(e.worktree.clone());
            }
        }
        o
    }

    /// `project`'s hook `rows` with the host's sessions laid over them; `configured` scopes
    /// the lanes a running pane adds (none: every lane).
    pub(crate) fn apply(
        &self,
        project: &str,
        configured: &[String],
        mut rows: Vec<WorktreeSession>,
    ) -> Vec<WorktreeSession> {
        if !self.connected {
            return rows;
        }
        let none = HashSet::new();
        let live = self.live.get(project).unwrap_or(&none);
        let known = self.known.get(project).unwrap_or(&none);
        for r in &mut rows {
            r.stale = false;
            if live.contains(&r.worktree) {
                if r.state == "offline" {
                    starting(r);
                } else {
                    present(r);
                }
            } else if known.contains(&r.worktree) {
                r.state = "offline".into();
                r.agent = Some("absent".into());
                r.pid = None;
            }
        }
        let in_scope = |wt: &str| configured.is_empty() || configured.iter().any(|c| c == wt);
        let mut added: Vec<&String> = live
            .iter()
            .filter(|wt| in_scope(wt) && !rows.iter().any(|r| &r.worktree == *wt))
            .collect();
        added.sort();
        for wt in added {
            let mut r = WorktreeSession {
                project: project.to_string(),
                worktree: wt.clone(),
                state: String::new(),
                current_task_id: None,
                pid: None,
                last_heartbeat: String::new(),
                driven_by: None,
                brokered: false,
                escalated_reason: None,
                agent: None,
                herdr_status: None,
                stale: false,
            };
            starting(&mut r);
            rows.push(r);
        }
        rows.sort_by(|a, b| a.worktree.cmp(&b.worktree));
        rows
    }
}

/// A row whose pane runs but whose agent hasn't spoken: idle, agent starting (herdr
/// reports no pid).
fn starting(r: &mut WorktreeSession) {
    r.state = "idle".into();
    r.agent = Some("starting".into());
    r.pid = None;
}

/// A row whose pane runs and whose agent has written: its state as written.
fn present(r: &mut WorktreeSession) {
    r.agent = Some("present".into());
    r.pid = None;
}

impl SessionSource for SessionOverlay {
    fn terminated_keys(&self, project: &str) -> HashSet<String> {
        self.terminated.get(project).cloned().unwrap_or_default()
    }

    fn sessions(
        &self,
        local: &LocalStore,
        project: &str,
        config: &ProjectConfig,
    ) -> Result<Vec<WorktreeSession>, String> {
        let rows = reconciled_sessions_in(local, None, project, config)?.sessions;
        Ok(self.apply(project, &config.worktrees(), rows))
    }

    fn sessions_without_db(&self, project: &str, config: &ProjectConfig) -> Vec<WorktreeSession> {
        self.apply(project, &config.worktrees(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(wt: &str, state: &str, stale: bool) -> WorktreeSession {
        WorktreeSession {
            project: "proj".into(),
            worktree: wt.into(),
            state: state.into(),
            current_task_id: None,
            pid: Some(7),
            last_heartbeat: String::new(),
            driven_by: None,
            brokered: false,
            escalated_reason: None,
            agent: None,
            herdr_status: None,
            stale,
        }
    }

    /// While the server runs, a lane with a pane is confirmed (a reset row reads as its
    /// agent starting, a written one as written), a lane launched before whose pane is gone
    /// reads offline, a running lane with no row gets one, and a terminated lane is hidden.
    #[test]
    fn running_lanes_are_confirmed_and_a_gone_one_reads_offline() {
        let set = |wts: &[&str]| -> HashMap<String, HashSet<String>> {
            HashMap::from([(
                "proj".to_string(),
                wts.iter().map(|w| w.to_string()).collect(),
            )])
        };
        let o = SessionOverlay {
            connected: true,
            live: set(&["alpha", "bravo", "delta"]),
            known: set(&["alpha", "bravo", "charlie", "delta"]),
            terminated: set(&["charlie"]),
        };
        let rows = vec![
            row("alpha", "busy", true),
            row("charlie", "waiting", true),
            row("delta", "offline", true),
        ];
        let out = o.apply(
            "proj",
            &[
                "alpha".into(),
                "bravo".into(),
                "charlie".into(),
                "delta".into(),
            ],
            rows,
        );
        let by = |wt: &str| out.iter().find(|r| r.worktree == wt).unwrap().clone();
        let alpha = by("alpha");
        assert_eq!(
            (alpha.state.as_str(), alpha.agent.as_deref(), alpha.stale),
            ("busy", Some("present"), false)
        );
        let bravo = by("bravo");
        assert_eq!(
            (bravo.state.as_str(), bravo.agent.as_deref()),
            ("idle", Some("starting")),
            "a running lane with no row yet"
        );
        let charlie = by("charlie");
        assert_eq!(
            (charlie.state.as_str(), charlie.agent.as_deref()),
            ("offline", Some("absent")),
            "launched before, its pane gone"
        );
        let delta = by("delta");
        assert_eq!(
            (delta.state.as_str(), delta.agent.as_deref()),
            ("idle", Some("starting")),
            "a reset row whose agent hasn't written"
        );
        assert_eq!(
            o.terminated_keys("proj"),
            HashSet::from(["charlie".to_string()])
        );
    }
}
