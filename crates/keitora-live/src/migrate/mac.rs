//! The move's outside world on a Mac: the old sockets, the processes, the old app and the
//! clock. Everything here only reads; the one stop is the old server's own, in the client.

use std::path::Path;
use std::time::Duration;

use super::driver::{Clock, OldApp};
use super::identity::{OldSockets, Procs};
use crate::server::isolation::{EndpointProbe, Peer, ProcessFacts, SocketPaths};
use crate::server::mac::{process, socket};

/// The old app's two sockets.
pub struct MacSockets {
    pub paths: SocketPaths,
}

impl OldSockets for MacSockets {
    fn paths(&self) -> &SocketPaths {
        &self.paths
    }
    fn folder_is_ours(&self) -> bool {
        self.paths.api.parent().is_some_and(socket::is_own_dir)
    }
    fn socket_is_ours(&self, path: &Path) -> bool {
        socket::is_own_socket(path)
    }
    fn probe(&self, path: &Path) -> EndpointProbe {
        socket::probe(path)
    }
    fn peer(&self, path: &Path) -> Option<Peer> {
        socket::peer(path)
    }
}

pub struct MacProcs;

impl Procs for MacProcs {
    fn facts(&self, pid: u32) -> Option<ProcessFacts> {
        process::facts(pid)
    }
    fn args(&self, pid: u32) -> Option<Vec<String>> {
        process::args(pid)
    }
    fn descendants(&self, pid: u32) -> Option<Vec<(u32, u64)>> {
        let all = process::all_descendants(pid)?;
        Some(all.iter().map(|d| (d.id.pid, d.id.start_time)).collect())
    }
    fn my_uid(&self) -> u32 {
        process::my_uid()
    }
    fn my_pid(&self) -> u32 {
        std::process::id()
    }
}

/// A check that answers true or false.
pub type Check = Box<dyn Fn() -> bool + Send + Sync>;

/// The old app, as three checks: another app with this app's bundle id (the app asks the
/// system), another `keitora-app` of this user, and the data's status file.
pub struct MacOldApp {
    pub bundle_running: Check,
    pub named_running: Check,
    pub data_free: Check,
}

impl OldApp for MacOldApp {
    fn running(&self) -> bool {
        (self.bundle_running)() || (self.named_running)()
    }
    fn data_free(&self) -> bool {
        (self.data_free)()
    }
}

/// Whether a process among `pids`, not this one, runs a program named `keitora-app`. A list
/// that can't be read says yes.
pub fn other_app_among(
    pids: Option<Vec<u32>>,
    facts: impl Fn(u32) -> Option<ProcessFacts>,
) -> bool {
    let Some(pids) = pids else { return true };
    let me = std::process::id();
    pids.into_iter().filter(|p| *p != me).any(|pid| {
        facts(pid).is_some_and(|f| {
            f.alive
                && Path::new(&f.image)
                    .file_name()
                    .is_some_and(|n| n == "keitora-app")
        })
    })
}

/// [`other_app_among`] this user's processes.
pub fn other_app_running() -> bool {
    other_app_among(process::of_this_user(), process::facts)
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::super::identity::{check, Verdict};
    use super::*;
    use crate::server::mac::tests::{copied_program, dir, Kid};

    #[test]
    fn a_keitora_app_among_the_processes_is_another_app() {
        let tmp = dir();
        let other = Kid::of(&copied_program(tmp.path(), "keitora-app"));
        let plain = Kid::start();
        assert!(other_app_among(Some(vec![other.pid()]), process::facts));
        assert!(!other_app_among(Some(vec![plain.pid()]), process::facts));
        assert!(!other_app_among(Some(vec![std::process::id()]), |_| {
            Some(crate::migrate::fakes::facts("/x/keitora-app", 1))
        }));
        assert!(other_app_among(None, process::facts), "unknown");
    }

    /// Sockets this test serves itself: the process behind them is this test, no herdr.
    #[test]
    fn sockets_served_by_another_program_are_doubted_and_none_are_absent() {
        let tmp = dir();
        let paths = SocketPaths::live(tmp.path());
        let s = MacSockets {
            paths: paths.clone(),
        };
        assert_eq!(check(&s, &MacProcs, None, &[]), Verdict::Absent);
        std::fs::create_dir_all(paths.api.parent().unwrap()).unwrap();
        let _api = UnixListener::bind(&paths.api).unwrap();
        let _client = UnixListener::bind(&paths.client).unwrap();
        assert!(s.folder_is_ours() && s.socket_is_ours(&paths.api));
        match check(&s, &MacProcs, None, &[]) {
            Verdict::Doubt(why) => assert!(why.contains("Keitora's own"), "{why}"),
            other => panic!("{other:?}"),
        }
        let kid = Kid::start();
        assert_eq!(MacProcs.descendants(kid.pid()), Some(Vec::new()));
        let mine = MacProcs.descendants(std::process::id()).unwrap();
        assert!(mine.iter().any(|(pid, _)| *pid == kid.pid()));
    }

    #[test]
    fn a_dead_socket_of_ours_is_absent() {
        let tmp = dir();
        let paths = SocketPaths::live(tmp.path());
        std::fs::create_dir_all(paths.api.parent().unwrap()).unwrap();
        drop(UnixListener::bind(&paths.api).unwrap());
        drop(UnixListener::bind(&paths.client).unwrap());
        let s = MacSockets { paths };
        assert_eq!(check(&s, &MacProcs, None, &[]), Verdict::Absent);
    }

    #[test]
    fn the_clock_moves() {
        let before = SystemClock.now_secs();
        SystemClock.sleep(Duration::from_millis(1));
        assert!(SystemClock.now_secs() >= before && before > 1_700_000_000);
    }
}
