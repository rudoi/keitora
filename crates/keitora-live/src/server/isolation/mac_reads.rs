//! The live machine as the gate reads it on a Mac ([`crate::server::gate::LiveReads`]): the
//! old herdr's two sockets, probed with no byte sent, the process behind them, and `status`
//! and `pane list` through the read-only live client. Login shells run the person's own
//! startup files, as in any terminal, so there is no `AutoRun` to check.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::server::gate::LiveReads;
use crate::server::herdr::{HerdrClient, HerdrTarget, PaneInfo, ServerStatus};
use crate::server::isolation::{
    is_stock_herdr_image, Marker, Peer, PipeProbe, ProcessFacts, SocketPaths,
};
use crate::server::mac::{process, socket};
use crate::server::platform::{MacRules, OwnershipProof};

/// The live machine as it is.
pub struct RealLiveReads {
    sockets: SocketPaths,
    /// The read-only client, or why there is none (no stock herdr to run it as): only
    /// `status` and `pane list` need it.
    client: Result<HerdrClient, String>,
}

impl RealLiveReads {
    /// Over the old herdr of the Keitora home `keitora_home`, the client run as `pinned_exe`
    /// (discovered when unset) with the Run settings' child environment `vars`.
    pub fn new(
        keitora_home: &Path,
        pinned_exe: Option<PathBuf>,
        vars: &[(OsString, OsString)],
    ) -> Result<RealLiveReads, String> {
        let client = HerdrTarget::live_with(keitora_home, pinned_exe, vars)
            .map(|t| t.client())
            .map_err(|e| e.to_string());
        Ok(RealLiveReads {
            sockets: SocketPaths::live(keitora_home),
            client,
        })
    }

    fn client(&self) -> Result<&HerdrClient, String> {
        self.client.as_ref().map_err(String::clone)
    }
}

/// Whether nothing at all is at `path`.
fn missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether a live process may be a stock herdr server: it runs a `herdr` with exactly the
/// argument `server`, or what it runs or was given can't be read.
fn may_be_stock_server(facts: &ProcessFacts, args: Option<&[String]>) -> bool {
    let named = match facts.image.is_empty() {
        // A program deleted under its process keeps its name in the arguments.
        true => args.is_none_or(|a| {
            a.first()
                .is_some_and(|name| is_stock_herdr_image(name, &MacRules))
        }),
        false => is_stock_herdr_image(&facts.image, &MacRules),
    };
    named && args.is_none_or(|a| a.len() == 2 && a[1] == "server")
}

/// The first of `pids` that may be a stock herdr server.
fn stock_server_among(pids: &[u32]) -> Option<u32> {
    pids.iter().copied().find(|pid| {
        process::facts(*pid).filter(|f| f.alive).is_some_and(|f| {
            // Arguments are read only where the program could be one.
            (f.image.is_empty() || is_stock_herdr_image(&f.image, &MacRules))
                && may_be_stock_server(&f, process::args(*pid).as_deref())
        })
    })
}

impl LiveReads for RealLiveReads {
    fn markers(&self) -> (Option<Marker>, Option<Marker>) {
        (None, None)
    }

    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        process::facts(pid)
    }

    fn pipe_probe(&self) -> PipeProbe {
        socket::probe(&self.sockets.api)
    }

    fn live_api_socket(&self) -> PathBuf {
        self.sockets.api.clone()
    }

    fn status(&self) -> Result<ServerStatus, String> {
        self.client()?.server_up().map_err(|e| e.to_string())
    }

    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        self.client()?.pane_list_strict().map_err(|e| e.to_string())
    }

    fn autorun(&self) -> Result<Vec<String>, String> {
        Err("a Mac has no AutoRun".into())
    }

    fn canonical(&self, path: &Path) -> Option<PathBuf> {
        std::fs::canonicalize(path).ok()
    }

    fn proof(&self) -> OwnershipProof {
        OwnershipProof::SocketPeers
    }

    fn has_autorun(&self) -> bool {
        false
    }

    fn client_probe(&self) -> PipeProbe {
        socket::probe(&self.sockets.client)
    }

    fn api_peer(&self) -> Option<Peer> {
        socket::peer(&self.sockets.api)
    }

    fn client_peer(&self) -> Option<Peer> {
        socket::peer(&self.sockets.client)
    }

    fn user(&self) -> Option<u32> {
        Some(process::my_uid())
    }

    fn sockets_missing(&self) -> bool {
        missing(&self.sockets.api) && missing(&self.sockets.client)
    }

    fn any_stock_server(&self) -> Result<Option<u32>, String> {
        process::of_this_user()
            .map(|pids| stock_server_among(&pids))
            .ok_or_else(|| "no answer from the system".into())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;
    use crate::server::gate::{lane_gate, live_server};
    use crate::server::mac::tests::{dir, Kid};

    /// The reads of the Keitora home `home`, with a client that is never run.
    fn reads(home: &Path) -> RealLiveReads {
        RealLiveReads::new(home, Some(home.join("no-client")), &[]).unwrap()
    }

    #[test]
    fn a_keitora_home_with_no_sockets_leaves_a_lane_clear() {
        let tmp = dir();
        let r = reads(tmp.path());
        assert!(r.sockets_missing());
        assert_eq!(r.pipe_probe(), PipeProbe::Absent);
        assert_eq!(live_server(&r), Ok(None));
        assert!(lane_gate(&MacRules, &r, tmp.path())
            .unwrap()
            .server
            .is_none());
    }

    #[test]
    fn a_program_on_the_live_sockets_that_is_not_herdr_is_refused_before_any_call() {
        let tmp = dir();
        let r = reads(tmp.path());
        let api = r.sockets.api.clone();
        std::fs::create_dir_all(api.parent().unwrap()).unwrap();
        let _api = UnixListener::bind(&api).unwrap();
        // Only one of the two.
        assert!(lane_gate(&MacRules, &r, tmp.path())
            .unwrap_err()
            .contains("client socket"));
        let _client = UnixListener::bind(&r.sockets.client).unwrap();
        assert!(!r.sockets_missing());
        let me = std::process::id();
        assert_eq!(r.api_peer().map(|p| p.pid), Some(me));
        assert_eq!(r.client_peer().and_then(|p| p.uid), r.user());
        let e = lane_gate(&MacRules, &r, tmp.path()).unwrap_err();
        assert!(
            e.contains(&format!("the process {me} on the live socket is not herdr")),
            "{e}"
        );
    }

    #[test]
    fn a_process_counts_by_its_program_and_its_exact_arguments() {
        let facts = |image: &str| ProcessFacts {
            alive: true,
            image: image.into(),
            start_time: 1,
            uid: None,
        };
        let counts = |image: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            may_be_stock_server(&facts(image), Some(&args))
        };
        assert!(counts("/b/herdr", &["herdr", "server"]));
        assert!(
            counts("", &["/b/herdr", "server"]),
            "its program was deleted"
        );
        assert!(may_be_stock_server(&facts("/b/herdr"), None));
        assert!(may_be_stock_server(&facts(""), None));
        for args in [
            &["herdr"][..],
            &["herdr", "server", "stop"],
            &["herdr", "status"],
        ] {
            assert!(!counts("/b/herdr", args), "{args:?}");
        }
        assert!(!counts("/b/keitora-herdr", &["keitora-herdr", "server"]));
        assert!(!counts("", &["/b/keitora-herdr", "server"]));
        assert!(!may_be_stock_server(&facts("/b/other"), None));
    }

    /// Only this test's own processes are looked at.
    #[test]
    fn a_process_that_is_no_herdr_is_not_found() {
        let kid = Kid::start();
        assert_eq!(stock_server_among(&[std::process::id(), kid.pid()]), None);
        assert_eq!(stock_server_among(&[]), None);
    }
}
