//! The live-home gate: what the app may learn about the user's live herdr, and the
//! checks a live shell lane must pass before its pane is created.
//!
//! The live herdr is never started, stopped, attached to or connected to except by its own
//! `status` and `pane list`. Every check reads, in this order, and stops at the first
//! refusal, so a down or doubtful server gets no herdr call at all:
//!
//! 1. **markers:** both live markers name the same PID;
//! 2. **process:** that PID is alive, runs a `herdr.exe`, and started no later than its
//!    marker was written (no reused PID);
//! 3. **pipe:** the live API pipe exists, probed without opening it (`WaitNamedPipeW`);
//! 4. **status:** running, its socket the live API socket, a protocol reported;
//! 5. **panes:** `pane list` parsed strictly, every pane with a cwd, and none of them under
//!    the lane's worktree or above it.
//!
//! Keitora has replaced the app that ran the stock herdr, so a stock herdr that is provably
//! down (no call needed) leaves a lane clear ([`lane_gate`]); everything else goes through
//! the five steps.
//!
//! cmd's `AutoRun` (HKCU or HKLM) runs a user script in every new cmd; a live shell lane is
//! refused while either is set ([`autorun_clear`]).

use std::path::{Path, PathBuf};

use crate::server::herdr::{normalize_path, PaneInfo, ServerStatus};
use crate::server::isolation::{filetime_unix_nanos, Marker, PipeProbe, ProcessFacts};

/// What the gate reads of the live machine (tests fake it).
pub trait LiveReads {
    /// The live API and client markers (`None`: no file, or unreadable).
    fn markers(&self) -> (Option<Marker>, Option<Marker>);
    fn process(&self, pid: u32) -> Option<ProcessFacts>;
    /// The live API pipe, probed without opening it.
    fn pipe_probe(&self) -> PipeProbe;
    /// Where the live API socket is.
    fn live_api_socket(&self) -> PathBuf;
    /// `status server --json` through the live read-only client.
    fn status(&self) -> Result<ServerStatus, String>;
    /// `pane list` through the live read-only client: how many entries the answer had, and
    /// those that parsed.
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String>;
    /// The `AutoRun` values that are set (by key), or why they couldn't be read.
    fn autorun(&self) -> Result<Vec<String>, String>;
    /// `path` canonical (junctions, `subst` and 8.3 names resolved); `None` when it can't be.
    fn canonical(&self, path: &Path) -> Option<PathBuf>;
}

/// The live server, as steps 1–4 found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveServer {
    pub pid: u32,
    /// The process's creation time, a `FILETIME` in 100 ns units.
    pub start_time: u64,
    pub version: Option<String>,
    pub protocol: u64,
}

/// What a lane's check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneFacts {
    /// The old herdr; `None` when it was provably down.
    pub server: Option<LiveServer>,
    /// The live server's panes, none of them in the lane's worktree.
    pub pane_count: usize,
}

/// Steps 1–4: the live server is up, is the one its markers name, and answers `status` on
/// the live socket. `Ok(None)` when no live server runs (no markers, or its process gone):
/// nothing was called.
pub fn live_server(r: &dyn LiveReads) -> Result<Option<LiveServer>, String> {
    let (api, client) = r.markers();
    let (api, client) = match (api, client) {
        (None, None) => return Ok(None),
        (Some(a), Some(c)) => (a, c),
        _ => return Err("only one live herdr marker is there".into()),
    };
    if api.pid != client.pid {
        return Err(format!(
            "the live herdr markers disagree: {} vs {}",
            api.pid, client.pid
        ));
    }
    let Some(facts) = r.process(api.pid).filter(|f| f.alive) else {
        return Ok(None);
    };
    if !crate::server::isolation::is_herdr_image(&facts.image) {
        return Err(format!(
            "the live marker's process {} is not herdr ({})",
            api.pid, facts.image
        ));
    }
    if filetime_unix_nanos(facts.start_time) > api.nanos {
        return Err(format!(
            "process {} started after the live marker was written (a reused PID)",
            api.pid
        ));
    }
    match r.pipe_probe() {
        PipeProbe::Present => {}
        PipeProbe::Absent => return Err("the live herdr's pipe is not there".into()),
        PipeProbe::Other(code) => {
            return Err(format!(
                "the live herdr's pipe can't be probed (error {code})"
            ))
        }
    }
    let status = r.status().map_err(|e| format!("the live status: {e}"))?;
    if !status.running {
        return Err("the live status says not running".into());
    }
    let want = normalize_path(&r.live_api_socket().to_string_lossy());
    match &status.socket {
        Some(s) if normalize_path(s) == want => {}
        other => {
            return Err(format!(
                "the live status answers for another socket ({other:?})"
            ))
        }
    }
    let protocol = status
        .protocol
        .ok_or("the live status reports no protocol")?;
    Ok(Some(LiveServer {
        pid: api.pid,
        start_time: facts.start_time,
        version: status.version,
        protocol,
    }))
}

/// The live gate for a lane in `worktree` (no Tauri app runs the stock herdr any more): an
/// old herdr that is provably down ([`old_herdr_is_down`]) leaves the lane clear, with no
/// herdr call; otherwise it must pass the five steps and have no pane in or above the
/// worktree (an empty pane list passes); any doubt refuses.
pub fn lane_gate(r: &dyn LiveReads, worktree: &Path) -> Result<LaneFacts, String> {
    if old_herdr_is_down(r) {
        return Ok(LaneFacts {
            server: None,
            pane_count: 0,
        });
    }
    lane_clear(r, worktree)
}

/// Whether Keitora's old herdr (the stock herdr the retired desktop app ran in the Keitora
/// home) is provably down: its API pipe isn't there (probed without opening it), and neither
/// marker names a live `herdr.exe`. A pipe that's there or can't be probed is doubt; a
/// missing marker, a dead process, a reused PID that is another program, or a process that
/// can't be opened names no live herdr. A `herdr.exe` no marker names (a stock herdr in
/// another home) is never consulted.
///
/// An old herdr mid-start (its process up, its pipe and markers not yet written) reads as
/// down for those seconds; only a hand-started one can race the gate now.
pub fn old_herdr_is_down(r: &dyn LiveReads) -> bool {
    if r.pipe_probe() != PipeProbe::Absent {
        return false;
    }
    let (api, client) = r.markers();
    [api, client].into_iter().flatten().all(|m| {
        r.process(m.pid)
            .is_none_or(|f| !f.alive || !crate::server::isolation::is_herdr_image(&f.image))
    })
}

/// Steps 1–5 for `worktree`: a verified server with no pane in or above it.
fn lane_clear(r: &dyn LiveReads, worktree: &Path) -> Result<LaneFacts, String> {
    let server = live_server(r)?
        .ok_or("the live herdr isn't running, so its sessions can't be checked: refused")?;
    let (raw, panes) = r
        .pane_list()
        .map_err(|e| format!("the live pane list: {e}"))?;
    if raw != panes.len() {
        return Err(format!(
            "the live pane list had {raw} entries but {} parsed",
            panes.len()
        ));
    }
    let lane = r
        .canonical(worktree)
        .ok_or_else(|| format!("{} can't be resolved", worktree.display()))?;
    let lane = lane.to_string_lossy();
    for p in &panes {
        let cwd = p
            .cwd
            .as_deref()
            .ok_or_else(|| format!("live pane {} reports no folder", p.pane_id))?;
        let cwd = r
            .canonical(Path::new(cwd))
            .ok_or_else(|| format!("live pane {}'s folder can't be resolved", p.pane_id))?;
        let cwd = cwd.to_string_lossy();
        if crate::server::lifecycle::overlaps(Path::new(&*cwd), Path::new(&*lane)) {
            return Err(format!(
                "the live herdr already has a pane there ({})",
                p.pane_id
            ));
        }
    }
    Ok(LaneFacts {
        server: Some(server),
        pane_count: panes.len(),
    })
}

/// cmd's `AutoRun` is unset in both hives (a value that can't be read refuses too).
pub fn autorun_clear(r: &dyn LiveReads) -> Result<(), String> {
    let set = r
        .autorun()
        .map_err(|e| format!("cmd's AutoRun can't be read: {e}"))?;
    if set.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "cmd's AutoRun is set ({}): every new cmd would run it in the live worktree",
            set.join(", ")
        ))
    }
}

#[cfg(test)]
#[path = "gate_tests.rs"]
mod tests;
