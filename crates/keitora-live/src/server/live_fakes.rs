//! Fakes of the user's live machine for tests that build a home's server and for the live
//! gate's own tests: nothing here reaches the user's machine. [`FakeLive::healthy`] is a
//! healthy herdr server with its markers, its process and its pipe, and two panes elsewhere;
//! each test spoils one thing through the public fields.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::server::gate::LiveReads;
use crate::server::herdr::{normalize_path, PaneInfo, ServerStatus};
use crate::server::isolation::FILETIME_UNIX_EPOCH;
use crate::server::isolation::{Marker, PipeProbe, ProcessFacts};

pub const PID: u32 = 4321;
/// A `FILETIME` an hour after the Unix epoch, and a marker written a second after it.
pub const START: u64 = FILETIME_UNIX_EPOCH + 36_000_000_000;
pub const MARKED: u128 = 3_601_000_000_000;
const SOCKET: &str = r"C:\Users\x\.keitora\herdr\config\herdr\herdr.sock";
/// The lane's worktree.
pub const LANE: &str = r"D:\repos\proj-wt\main";

pub fn pane(id: &str, cwd: Option<&str>) -> PaneInfo {
    PaneInfo {
        workspace_id: "w1".into(),
        pane_id: id.into(),
        terminal_id: "t1".into(),
        cwd: cwd.map(str::to_string),
    }
}

pub struct FakeLive {
    pub api: Option<Marker>,
    pub client: Option<Marker>,
    /// The machine's processes by PID: the old herdr's at [`PID`] on a healthy machine.
    pub processes: Vec<(u32, ProcessFacts)>,
    pub pipe: PipeProbe,
    pub status: Result<ServerStatus, String>,
    pub panes: Result<(usize, Vec<PaneInfo>), String>,
    pub autorun: Result<Vec<String>, String>,
    /// Paths `canonical` can't resolve.
    pub unresolvable: Vec<String>,
    /// herdr calls made: `status` and `pane list`.
    pub calls: AtomicUsize,
}

impl FakeLive {
    pub fn healthy() -> FakeLive {
        let m = Marker {
            pid: PID,
            nanos: MARKED,
        };
        FakeLive {
            api: Some(m),
            client: Some(m),
            processes: vec![(
                PID,
                ProcessFacts {
                    alive: true,
                    image: r"C:\Users\x\.keitora\bin\herdr.exe".into(),
                    start_time: START,
                },
            )],
            pipe: PipeProbe::Present,
            status: Ok(ServerStatus {
                running: true,
                version: Some("0.9.5".into()),
                protocol: Some(22),
                socket: Some(SOCKET.into()),
            }),
            panes: Ok((
                2,
                vec![
                    pane("p1", Some(r"D:\repos\other-proj")),
                    pane("p2", Some(r"D:\repos\proj-wt\alpha")),
                ],
            )),
            autorun: Ok(Vec::new()),
            unresolvable: Vec::new(),
            calls: AtomicUsize::new(0),
        }
    }

    /// No old herdr: none running, no markers, no pipe.
    pub fn stopped() -> FakeLive {
        FakeLive {
            api: None,
            client: None,
            processes: Vec::new(),
            pipe: PipeProbe::Absent,
            ..FakeLive::healthy()
        }
    }

    /// The old herdr's process, at [`PID`].
    #[cfg(test)]
    pub fn old_process(&mut self) -> &mut ProcessFacts {
        &mut self
            .processes
            .iter_mut()
            .find(|(pid, _)| *pid == PID)
            .expect("the old herdr's process")
            .1
    }

    /// The same machine with exactly these live panes. With none, every lane's gate passes.
    pub fn with_panes(panes: Vec<PaneInfo>) -> FakeLive {
        FakeLive {
            panes: Ok((panes.len(), panes)),
            ..FakeLive::healthy()
        }
    }

    /// herdr calls made so far.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl LiveReads for FakeLive {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        (self.api, self.client)
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        self.processes
            .iter()
            .find(|(p, _)| *p == pid)
            .map(|(_, f)| f.clone())
    }
    fn pipe_probe(&self) -> PipeProbe {
        self.pipe
    }
    fn live_api_socket(&self) -> PathBuf {
        PathBuf::from(SOCKET)
    }
    fn status(&self) -> Result<ServerStatus, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.status.clone()
    }
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.panes.clone()
    }
    fn autorun(&self) -> Result<Vec<String>, String> {
        self.autorun.clone()
    }
    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        let p = path.to_string_lossy();
        if self.unresolvable.iter().any(|u| *u == p) {
            return None;
        }
        Some(PathBuf::from(normalize_path(&p)))
    }
}

/// A live machine a test never reads (no lane opens): every herdr read fails.
pub struct Unread;

impl LiveReads for Unread {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        (None, None)
    }
    fn process(&self, _: u32) -> Option<ProcessFacts> {
        None
    }
    fn pipe_probe(&self) -> PipeProbe {
        PipeProbe::Present
    }
    fn live_api_socket(&self) -> PathBuf {
        PathBuf::from(SOCKET)
    }
    fn status(&self) -> Result<ServerStatus, String> {
        Err("never read in a test".into())
    }
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        Err("never read in a test".into())
    }
    fn autorun(&self) -> Result<Vec<String>, String> {
        Err("never read in a test".into())
    }
    fn canonical(&self, _: &Path) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::gate::{autorun_clear, lane_gate};

    #[test]
    fn no_live_panes_passes_every_lane_s_gate() {
        let live = FakeLive::with_panes(Vec::new());
        assert!(autorun_clear(&live).is_ok());
        let facts = lane_gate(&live, Path::new(r"D:\repos\proj")).unwrap();
        assert_eq!(facts.pane_count, 0);
        assert_eq!(facts.server.map(|s| s.pid), Some(PID));
    }

    #[test]
    fn unread_fails_every_herdr_read() {
        assert!(Unread.status().is_err());
        assert!(Unread.pane_list().is_err());
        assert!(Unread.autorun().is_err());
        assert_eq!(Unread.markers(), (None, None));
    }
}
