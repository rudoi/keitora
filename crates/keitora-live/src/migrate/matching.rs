//! Which old panes are which sessions, and how each comes back. No I/O but the resolving of
//! paths, and no guess: a pane that could be more than one thing is listed as unmatched, and
//! the person is asked before it is closed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use keitora_tasks::is_safe_session_id;
use keitora_tasks::path_key::disk_key;
use keitora_tasks::{CliKind, ResumeRow, RESERVED_PROJECT_NAME};

use super::journal::{Kind, SavedSession, Unmatched};
use super::keymap::{Entry, Keymap};
use super::panes::{OldPane, PaneList};

/// A worktree the new app knows, its folder there or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    pub key: String,
    /// The resolved name.
    pub project: String,
    pub worktree: String,
    pub dir: std::path::PathBuf,
}

/// The old app's stored rows, and the conversations the person cleared in either app.
#[derive(Clone, Debug, Default)]
pub struct Stored {
    /// By resolved project name and worktree.
    pub rows: HashMap<(String, String), ResumeRow>,
    pub ended: BTreeSet<(String, String)>,
    /// The conversations cleared in the new app.
    pub cleared: BTreeSet<(String, String, String)>,
}

/// What to do with every old session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub sessions: Vec<SavedSession>,
    pub unmatched: Vec<Unmatched>,
    /// Panes of sessions the person had ended, which will be closed.
    pub closing: Vec<Unmatched>,
}

impl Plan {
    /// How many sessions come back.
    pub fn restarts(&self) -> usize {
        let back = |s: &&SavedSession| matches!(s.kind, Kind::Shell | Kind::Agent);
        self.sessions.iter().filter(back).count()
    }

    pub fn needs_asking(&self) -> bool {
        !self.unmatched.is_empty() || !self.closing.is_empty()
    }
}

/// The lane `project`/`worktree` names, when its project's name is its alone and its folder
/// is there.
fn lane_named<'a>(lanes: &'a [Lane], project: &str, worktree: &str) -> Option<&'a Lane> {
    let of_project = || lanes.iter().filter(|l| l.project == project);
    let keys: BTreeSet<&str> = of_project().map(|l| l.key.as_str()).collect();
    if keys.len() != 1 {
        return None;
    }
    let mut found = of_project().filter(|l| l.worktree == worktree);
    let lane = found.next().filter(|l| l.dir.is_dir())?;
    found.next().is_none().then_some(lane)
}

fn entry_of<'a>(pane: &OldPane, keymap: Option<&'a Keymap>) -> Option<&'a Entry> {
    let here = disk_key(Path::new(&pane.cwd));
    keymap?.entries.iter().find(|e| {
        e.pane_id == pane.pane_id
            && e.terminal_id == pane.terminal_id
            && disk_key(Path::new(&e.cwd)) == here
    })
}

/// The lane of `pane`, and whether the keymap named it.
fn lane_of<'a>(
    pane: &OldPane,
    keymap: Option<&Keymap>,
    lanes: &'a [Lane],
) -> Option<(&'a Lane, bool)> {
    if pane.cwd.is_empty() {
        return None;
    }
    let here = disk_key(Path::new(&pane.cwd));
    if let Some(e) = entry_of(pane, keymap) {
        let lane = lane_named(lanes, &e.project, &e.worktree)?;
        let root = disk_key(&lane.dir);
        let inside = here == root || here.starts_with(&format!("{root}/"));
        return inside.then_some((lane, true));
    }
    let mut found = lanes.iter().filter(|l| disk_key(&l.dir) == here);
    let lane = found.next()?;
    if found.next().is_some() {
        return None;
    }
    lane_named(lanes, &lane.project, &lane.worktree).map(|l| (l, false))
}

fn what(pane: &OldPane, keymap: Option<&Keymap>) -> String {
    if entry_of(pane, keymap).is_some_and(|e| e.project == RESERVED_PROJECT_NAME) {
        return "agent update".into();
    }
    pane.agent.clone().unwrap_or_else(|| "shell".into())
}

fn listed(pane: &OldPane, keymap: Option<&Keymap>) -> Unmatched {
    Unmatched {
        pane_id: pane.pane_id.clone(),
        folder: pane.cwd.clone(),
        what: what(pane, keymap),
    }
}

/// `cli`'s conversation in `pane`: the live one, else the stored one; never one the person
/// cleared.
fn conversation(
    pane: &OldPane,
    cli: CliKind,
    name: &(String, String),
    s: &Stored,
) -> Option<String> {
    let live = pane.agent_session.as_ref().filter(|a| {
        pane.agent
            .as_ref()
            .is_some_and(|agent| a.source == format!("herdr:{agent}"))
            && a.kind == "id"
    });
    let live = live
        .map(|a| a.value.clone())
        .filter(|v| is_safe_session_id(v));
    live.or_else(|| stored(cli, name, s))
        .filter(|id| !cleared(id, name, s))
}

fn stored(cli: CliKind, name: &(String, String), s: &Stored) -> Option<String> {
    let row = s.rows.get(name)?;
    if row.cli != cli || !row.agent_present {
        return None;
    }
    row.session_id.clone().filter(|id| is_safe_session_id(id))
}

fn cleared(id: &str, name: &(String, String), s: &Stored) -> bool {
    let old = s.rows.get(name).and_then(|r| r.cleared_id.as_deref());
    old == Some(id)
        || s.cleared
            .contains(&(name.0.clone(), name.1.clone(), id.to_string()))
}

fn session(lane: &Lane, kind: Kind) -> SavedSession {
    SavedSession {
        key: lane.key.clone(),
        project: lane.project.clone(),
        worktree: lane.worktree.clone(),
        dir: lane.dir.clone(),
        kind,
        cli: None,
        conversation: None,
    }
}

/// A pane, its lane, and whether the keymap named it.
type Found<'a> = (&'a OldPane, &'a Lane, bool);

/// The plan for a running old server's `panes`.
pub fn plan(panes: &PaneList, keymap: Option<&Keymap>, lanes: &[Lane], s: &Stored) -> Plan {
    let mut out = Plan::default();
    let mut by_lane: BTreeMap<(String, String), Vec<Found<'_>>> = BTreeMap::new();
    for pane in &panes.0 {
        match lane_of(pane, keymap, lanes) {
            Some((lane, named)) => by_lane
                .entry((lane.key.clone(), lane.worktree.clone()))
                .or_default()
                .push((pane, lane, named)),
            None => out.unmatched.push(listed(pane, keymap)),
        }
    }
    for found in by_lane.into_values() {
        let named = found.iter().filter(|(.., named)| *named).count();
        let winner = match (found.len(), named) {
            (1, _) => Some(0),
            (_, 1) => found.iter().position(|(.., named)| *named),
            _ => None,
        };
        for (i, (pane, lane, _)) in found.into_iter().enumerate() {
            if Some(i) != winner {
                out.unmatched.push(listed(pane, keymap));
                continue;
            }
            let name = (lane.project.clone(), lane.worktree.clone());
            let cli = match &pane.agent {
                None => None,
                Some(agent) => match CliKind::from_herdr_agent(agent) {
                    Some(cli) => Some(cli),
                    None => {
                        out.unmatched.push(listed(pane, keymap));
                        continue;
                    }
                },
            };
            if s.ended.contains(&name) {
                out.closing.push(listed(pane, keymap));
                continue;
            }
            let quit = || s.rows.get(&name).is_some_and(|r| !r.agent_present);
            let mut session = session(
                lane,
                match cli {
                    Some(_) => Kind::Agent,
                    None if quit() => Kind::Quit,
                    None => Kind::Shell,
                },
            );
            session.cli = cli;
            session.conversation = cli.and_then(|cli| conversation(pane, cli, &name, s));
            out.sessions.push(session);
        }
    }
    add_ended(&mut out, lanes, s);
    out
}

/// The plan with no old server left: the agents the old app would bring back, whose
/// conversation it stored.
pub fn plan_without_server(keymap: Option<&Keymap>, lanes: &[Lane], s: &Stored) -> Plan {
    let mut out = Plan::default();
    for name in keymap.map(|k| k.wanted.as_slice()).unwrap_or_default() {
        if s.ended.contains(name) {
            continue;
        }
        let (Some(row), Some(lane)) = (s.rows.get(name), lane_named(lanes, &name.0, &name.1))
        else {
            continue;
        };
        let Some(id) = stored(row.cli, name, s).filter(|id| !cleared(id, name, s)) else {
            continue;
        };
        out.sessions.push(SavedSession {
            cli: Some(row.cli),
            conversation: Some(id),
            ..session(lane, Kind::Agent)
        });
    }
    add_ended(&mut out, lanes, s);
    out
}

/// The sessions the person had ended stay ended.
fn add_ended(out: &mut Plan, lanes: &[Lane], s: &Stored) {
    for (project, worktree) in &s.ended {
        if let Some(lane) = lane_named(lanes, project, worktree) {
            out.sessions.push(session(lane, Kind::Ended));
        }
    }
    out.sessions
        .sort_by(|a, b| (&a.key, &a.worktree).cmp(&(&b.key, &b.worktree)));
    out.unmatched.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));
    out.closing.sort_by(|a, b| a.pane_id.cmp(&b.pane_id));
}

#[cfg(test)]
#[path = "matching_tests.rs"]
mod tests;
