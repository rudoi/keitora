//! Fakes of the move's outside world, for its tests.

use std::collections::HashMap;
use std::path::Path;

use super::identity::{OldSockets, Procs};
use crate::server::isolation::{EndpointProbe, Peer, ProcessFacts, SocketPaths};

/// The old server's PID in the fakes.
pub(crate) const OLD: u32 = 4000;
const UID: u32 = 501;

#[derive(Clone)]
pub(crate) struct FakeSockets {
    pub(crate) paths: SocketPaths,
    pub(crate) api: EndpointProbe,
    pub(crate) client: EndpointProbe,
    pub(crate) api_peer: Option<Peer>,
    pub(crate) client_peer: Option<Peer>,
    pub(crate) folder_ours: bool,
    pub(crate) sockets_ours: bool,
}

impl Default for FakeSockets {
    /// Nothing listens.
    fn default() -> Self {
        FakeSockets {
            paths: SocketPaths::live(Path::new("/Users/x/.keitora")),
            api: EndpointProbe::Absent,
            client: EndpointProbe::Absent,
            api_peer: None,
            client_peer: None,
            folder_ours: true,
            sockets_ours: true,
        }
    }
}

impl FakeSockets {
    /// The old server listens on both.
    pub(crate) fn serving() -> FakeSockets {
        let peer = Some(Peer {
            pid: OLD,
            uid: Some(UID),
        });
        FakeSockets {
            api: EndpointProbe::Present,
            client: EndpointProbe::Present,
            api_peer: peer,
            client_peer: peer,
            ..FakeSockets::default()
        }
    }
}

impl OldSockets for FakeSockets {
    fn paths(&self) -> &SocketPaths {
        &self.paths
    }
    fn folder_is_ours(&self) -> bool {
        self.folder_ours
    }
    fn socket_is_ours(&self, _: &Path) -> bool {
        self.sockets_ours
    }
    fn probe(&self, path: &Path) -> EndpointProbe {
        match path == self.paths.api {
            true => self.api,
            false => self.client,
        }
    }
    fn peer(&self, path: &Path) -> Option<Peer> {
        match path == self.paths.api {
            true => self.api_peer,
            false => self.client_peer,
        }
    }
}

#[derive(Default)]
pub(crate) struct FakeProcs {
    pub(crate) facts: HashMap<u32, ProcessFacts>,
    pub(crate) args: HashMap<u32, Vec<String>>,
    pub(crate) children: HashMap<u32, Option<Vec<(u32, u64)>>>,
    pub(crate) me: u32,
}

impl FakeProcs {
    /// The old server runs, with one shell under it.
    pub(crate) fn with_old_server() -> FakeProcs {
        let mut p = FakeProcs {
            me: 10,
            ..FakeProcs::default()
        };
        p.facts.insert(OLD, facts("/opt/bin/herdr", 7_000_000_123));
        p.args.insert(OLD, vec!["herdr".into(), "server".into()]);
        p.facts.insert(OLD + 1, facts("/bin/zsh", 7_000_000_500));
        p.children.insert(OLD, Some(vec![(OLD + 1, 7_000_000_500)]));
        p
    }

    pub(crate) fn with(mut self, f: impl FnOnce(&mut ProcessFacts)) -> FakeProcs {
        f(self.facts.get_mut(&OLD).unwrap());
        self
    }

    pub(crate) fn with_args(mut self, args: &[&str]) -> FakeProcs {
        let args = args.iter().map(|a| a.to_string()).collect();
        self.args.insert(OLD, args);
        self
    }

    pub(crate) fn without_args(mut self) -> FakeProcs {
        self.args.remove(&OLD);
        self
    }
}

pub(crate) fn facts(image: &str, start_time: u64) -> ProcessFacts {
    ProcessFacts {
        alive: true,
        image: image.into(),
        start_time,
        uid: Some(UID),
    }
}

impl Procs for FakeProcs {
    fn facts(&self, pid: u32) -> Option<ProcessFacts> {
        self.facts.get(&pid).cloned()
    }
    fn args(&self, pid: u32) -> Option<Vec<String>> {
        self.args.get(&pid).cloned()
    }
    fn descendants(&self, pid: u32) -> Option<Vec<(u32, u64)>> {
        self.children.get(&pid).cloned().unwrap_or(Some(Vec::new()))
    }
    fn my_uid(&self) -> u32 {
        UID
    }
    fn my_pid(&self) -> u32 {
        self.me
    }
}
