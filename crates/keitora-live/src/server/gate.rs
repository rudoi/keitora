//! The live-home gate: what the app may learn about the user's live herdr, and the
//! checks a live shell lane must pass before its pane is created.
//!
//! The live herdr is never started, stopped, attached to or connected to except by its own
//! `status` and `pane list`. Every check reads, in this order, and stops at the first
//! refusal, so a down or doubtful server gets no herdr call at all:
//!
//! 1. **markers:** both live markers name the same PID;
//! 2. **process:** that PID is alive, started no later than its marker was written (no
//!    reused PID), and runs a `herdr.exe`; a PID that can't be opened, or was reused, is a
//!    leftover marker (no server) only while the live API pipe is absent;
//! 3. **pipe:** the live API pipe exists, probed without opening it (`WaitNamedPipeW`);
//! 4. **status:** running, its socket the live API socket, a protocol reported;
//! 5. **panes:** `pane list` parsed strictly, every pane with a cwd, and none of them under
//!    the lane's worktree or above it.
//!
//! A Mac's herdr writes no markers: there the process at the other end of both live sockets
//! takes the place of the first three ([`OwnershipProof::SocketPeers`]).
//!
//! Keitora has replaced the app that ran the stock herdr, so a stock herdr that is provably
//! down (no call needed) leaves a lane clear ([`lane_gate`]); everything else goes through
//! the five steps.
//!
//! cmd's `AutoRun` (HKCU or HKLM) runs a user script in every new cmd; a live shell lane is
//! refused while either is set ([`autorun_clear`]).

use std::path::{Path, PathBuf};

use crate::server::herdr::{normalize_path, PaneInfo, ServerStatus};
use crate::server::isolation::{
    filetime_unix_nanos, is_herdr_image, is_stock_herdr_image, Marker, Peer, PipeProbe,
    ProcessFacts,
};
use crate::server::platform::{MacRules, OwnershipProof, PlatformRules};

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
    /// What shows which process the live server is.
    fn proof(&self) -> OwnershipProof {
        OwnershipProof::Markers
    }
    /// Whether this system's shells have an `AutoRun` to check ([`autorun_clear`]).
    fn has_autorun(&self) -> bool {
        true
    }
    /// The live client socket, probed with no byte sent (socket peers only).
    fn client_probe(&self) -> PipeProbe {
        PipeProbe::Other(0)
    }
    /// The process behind the live API socket (socket peers only).
    fn api_peer(&self) -> Option<Peer> {
        None
    }
    /// The process behind the live client socket (socket peers only).
    fn client_peer(&self) -> Option<Peer> {
        None
    }
    /// The user this process runs as (socket peers only).
    fn user(&self) -> Option<u32> {
        None
    }
    /// Whether neither live socket's file is there at all (socket peers only).
    fn sockets_missing(&self) -> bool {
        false
    }
    /// A stock herdr server of this user's, whatever home it serves: its PID (socket peers
    /// only).
    fn any_stock_server(&self) -> Result<Option<u32>, String> {
        Err("not read here".into())
    }
}

/// The live server, as steps 1–4 found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveServer {
    pub pid: u32,
    /// The process's start time, in the system's own unit ([`ProcessFacts::start_time`]).
    pub start_time: u64,
    pub version: Option<String>,
    pub protocol: u64,
}

/// A server known by its two markers, as [`marked_server`] found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkedServer {
    pub api: Marker,
    pub client: Marker,
    /// The live process both markers name.
    pub facts: ProcessFacts,
}

/// Why a server's markers or process failed [`marked_server`]; each caller words it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkedRefusal {
    /// Only one of the two markers is there.
    OneMarker,
    /// The markers name different PIDs.
    Disagree { api: u32, client: u32 },
    /// The PID runs an image the caller refuses.
    Image { pid: u32, image: String },
    /// The process started after its API marker was written (a reused PID) while the
    /// server's pipe is there, or can't be probed.
    ReusedPid { pid: u32 },
    /// The process can't be opened (gone, or not this process's to read) while the server's
    /// pipe is there, or can't be probed (`probe`).
    Unopenable { pid: u32, probe: PipeProbe },
}

/// The steps the live gate and the perf harness's guards share for a server known by its
/// markers (`api`, `client`, as read): neither there is no server; one alone, or two naming
/// different PIDs, refuse. Then the process the PID names:
///
/// - dead: a stale marker (no server);
/// - not readable (`process` gives `None`): gone, or not this process's to open (elevated,
///   another session's), which only the server's API pipe (`pipe`, probed without opening it)
///   tells apart: no pipe is a stale marker, a pipe there (or one that can't be probed)
///   refuses ([`MarkedRefusal::Unopenable`]);
/// - started after its API marker was written: the PID was reused, so the marker is a
///   leftover unless the pipe is still served: no pipe is no server, any other probe refuses
///   ([`MarkedRefusal::ReusedPid`]). This comes before the image, so a leftover marker whose
///   PID another program took is not refused forever;
/// - an image `image_ok` refuses: refused.
///
/// Reads nothing itself: a caller that fails closed on an unreadable marker does so before
/// handing the markers over.
pub fn marked_server(
    (api, client): (Option<Marker>, Option<Marker>),
    process: &dyn Fn(u32) -> Option<ProcessFacts>,
    image_ok: &dyn Fn(&str) -> bool,
    pipe: &dyn Fn() -> PipeProbe,
) -> Result<Option<MarkedServer>, MarkedRefusal> {
    let (api, client) = match (api, client) {
        (None, None) => return Ok(None),
        (Some(a), Some(c)) => (a, c),
        _ => return Err(MarkedRefusal::OneMarker),
    };
    if api.pid != client.pid {
        return Err(MarkedRefusal::Disagree {
            api: api.pid,
            client: client.pid,
        });
    }
    let Some(facts) = process(api.pid) else {
        return match pipe() {
            PipeProbe::Absent => Ok(None),
            probe => Err(MarkedRefusal::Unopenable {
                pid: api.pid,
                probe,
            }),
        };
    };
    if !facts.alive {
        return Ok(None);
    }
    if filetime_unix_nanos(facts.start_time) > api.nanos {
        return match pipe() {
            PipeProbe::Absent => Ok(None),
            _ => Err(MarkedRefusal::ReusedPid { pid: api.pid }),
        };
    }
    if !image_ok(&facts.image) {
        return Err(MarkedRefusal::Image {
            pid: api.pid,
            image: facts.image,
        });
    }
    Ok(Some(MarkedServer { api, client, facts }))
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
/// the live socket. `Ok(None)` when no live server runs (no markers, or a leftover marker:
/// its process dead, or gone or reused with no live pipe; [`marked_server`]): nothing was
/// called.
pub fn live_server(r: &dyn LiveReads) -> Result<Option<LiveServer>, String> {
    if r.proof() == OwnershipProof::SocketPeers {
        return match peers_down(r)? {
            true => Ok(None),
            false => live_peer(r).map(Some),
        };
    }
    let marked = marked_server(r.markers(), &|pid| r.process(pid), &is_herdr_image, &|| {
        r.pipe_probe()
    })
    .map_err(|e| match e {
        MarkedRefusal::OneMarker => "only one live herdr marker is there".to_string(),
        MarkedRefusal::Disagree { api, client } => {
            format!("the live herdr markers disagree: {api} vs {client}")
        }
        MarkedRefusal::Image { pid, image } => {
            format!("the live marker's process {pid} is not herdr ({image})")
        }
        MarkedRefusal::ReusedPid { pid } => format!(
            "process {pid} started after the live marker was written (a reused PID) and the \
             live herdr's pipe isn't provably gone"
        ),
        MarkedRefusal::Unopenable { pid, probe } => match probe {
            PipeProbe::Other(code) => format!(
                "the live marker's process {pid} can't be opened and the live herdr's pipe \
                 can't be probed (error {code})"
            ),
            _ => format!(
                "the live marker's process {pid} can't be opened and the live herdr's pipe \
                 is there"
            ),
        },
    })?;
    let Some(MarkedServer { api, facts, .. }) = marked else {
        return Ok(None);
    };
    match r.pipe_probe() {
        PipeProbe::Present => {}
        PipeProbe::Absent => return Err("the live herdr's pipe is not there".into()),
        PipeProbe::Other(code) => {
            return Err(format!(
                "the live herdr's pipe can't be probed (error {code})"
            ))
        }
    }
    vouched(r, api.pid, facts.start_time, |a, b| {
        normalize_path(a) == normalize_path(b)
    })
    .map(Some)
}

/// The live server `pid`, once `status` says it runs on the live API socket.
fn vouched(
    r: &dyn LiveReads,
    pid: u32,
    start_time: u64,
    same: impl Fn(&str, &str) -> bool,
) -> Result<LiveServer, String> {
    let status = r.status().map_err(|e| format!("the live status: {e}"))?;
    if !status.running {
        return Err("the live status says not running".into());
    }
    let want = r.live_api_socket();
    match &status.socket {
        Some(s) if same(s, &want.to_string_lossy()) => {}
        other => {
            return Err(format!(
                "the live status answers for another socket ({other:?})"
            ))
        }
    }
    let protocol = status
        .protocol
        .ok_or("the live status reports no protocol")?;
    Ok(LiveServer {
        pid,
        start_time,
        version: status.version,
        protocol,
    })
}

/// The live server behind both live sockets: one process of this user's, a stock herdr, the
/// same when read twice. Its folder is not checked: the old app ran the person's own herdr.
fn live_peer(r: &dyn LiveReads) -> Result<LiveServer, String> {
    for (what, probe) in [("API", r.pipe_probe()), ("client", r.client_probe())] {
        match probe {
            PipeProbe::Present => {}
            PipeProbe::Absent => return Err(format!("the live herdr's {what} socket is silent")),
            PipeProbe::Other(code) => {
                return Err(format!(
                    "the live herdr's {what} socket can't be probed (error {code})"
                ))
            }
        }
    }
    let (Some(api), Some(client)) = (r.api_peer(), r.client_peer()) else {
        return Err("the live herdr's sockets have no readable process".into());
    };
    let pid = api.pid;
    if pid != client.pid || pid <= 1 {
        return Err(format!(
            "the live herdr's sockets disagree: {pid} vs {}",
            client.pid
        ));
    }
    let me = r.user().ok_or("this user can't be read")?;
    let facts = r
        .process(pid)
        .filter(|f| f.alive)
        .ok_or_else(|| format!("the live herdr's process {pid} can't be read"))?;
    if [api.uid, client.uid, facts.uid]
        .iter()
        .any(|u| *u != Some(me))
    {
        return Err(format!("the live herdr {pid} runs as another user"));
    }
    if !is_stock_herdr_image(&facts.image, &MacRules) {
        return Err(format!(
            "the process {pid} on the live socket is not herdr ({})",
            facts.image
        ));
    }
    if facts.start_time == 0 || r.process(pid).as_ref() != Some(&facts) {
        return Err(format!("the live herdr {pid} changed while it was read"));
    }
    vouched(r, pid, facts.start_time, |a, b| MacRules.same_path(a, b))
}

/// Whether no old herdr can be behind the live sockets: `Ok(true)` when none is, `Ok(false)`
/// when one answers (or a socket can't be told), and an error when a leftover socket file may
/// belong to a server that is only too busy to answer.
fn peers_down(r: &dyn LiveReads) -> Result<bool, String> {
    if [r.pipe_probe(), r.client_probe()] != [PipeProbe::Absent; 2] {
        return Ok(false);
    }
    // No file at all: another home's herdr is never consulted.
    if r.sockets_missing() {
        return Ok(true);
    }
    match r.any_stock_server() {
        Ok(None) => Ok(true),
        Ok(Some(pid)) => Err(format!(
            "a herdr server (process {pid}) may be the old app's, which doesn't answer: its \
             sessions can't be checked"
        )),
        Err(e) => Err(format!("the running herdr servers can't be listed: {e}")),
    }
}

/// The live gate for a lane in `worktree` (no Tauri app runs the stock herdr any more): an
/// old herdr that is provably down ([`old_herdr_is_down`]) leaves the lane clear, with no
/// herdr call; otherwise it must pass the five steps and have no pane in or above the
/// worktree (an empty pane list passes); any doubt refuses.
pub fn lane_gate(
    rules: &dyn PlatformRules,
    r: &dyn LiveReads,
    worktree: &Path,
) -> Result<LaneFacts, String> {
    let down = match r.proof() {
        OwnershipProof::Markers => old_herdr_is_down(r),
        OwnershipProof::SocketPeers => peers_down(r)?,
    };
    if down {
        return Ok(LaneFacts {
            server: None,
            pane_count: 0,
        });
    }
    lane_clear(rules, r, worktree)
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
///
/// With socket peers: both sockets are silent, and either neither has a file or no stock
/// herdr server of this user's runs at all (a busy server's socket reads as a dead one's).
pub fn old_herdr_is_down(r: &dyn LiveReads) -> bool {
    if r.proof() == OwnershipProof::SocketPeers {
        return peers_down(r) == Ok(true);
    }
    if r.pipe_probe() != PipeProbe::Absent {
        return false;
    }
    let (api, client) = r.markers();
    [api, client].into_iter().flatten().all(|m| {
        r.process(m.pid)
            .is_none_or(|f| !f.alive || !is_herdr_image(&f.image))
    })
}

/// Steps 1–5 for `worktree`: a verified server with no pane in or above it, folders
/// compared by `rules`.
fn lane_clear(
    rules: &dyn PlatformRules,
    r: &dyn LiveReads,
    worktree: &Path,
) -> Result<LaneFacts, String> {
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
        if crate::server::lifecycle::overlaps(rules, Path::new(&*cwd), Path::new(&*lane)) {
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
