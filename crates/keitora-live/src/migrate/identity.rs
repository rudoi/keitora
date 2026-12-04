//! Is the process behind the old app's two sockets the old app's herdr server? Only a server
//! that passes every check here may be asked anything, and only one found again just before
//! may be stopped.

use std::path::Path;

use crate::server::isolation::{EndpointProbe, Peer, ProcessFacts, SocketPaths};

use super::journal::ServerRecord;
use super::keymap::Instance;

/// The old app's two sockets.
pub trait OldSockets: Send + Sync {
    fn paths(&self) -> &SocketPaths;
    /// The sockets' folder is a real folder of this user.
    fn folder_is_ours(&self) -> bool;
    /// `path` is a socket of this user.
    fn socket_is_ours(&self, path: &Path) -> bool;
    fn probe(&self, path: &Path) -> EndpointProbe;
    fn peer(&self, path: &Path) -> Option<Peer>;
}

/// What the system says of processes. Read only.
pub trait Procs: Send + Sync {
    fn facts(&self, pid: u32) -> Option<ProcessFacts>;
    fn args(&self, pid: u32) -> Option<Vec<String>>;
    /// Every process under `pid` with its start, or `None` when that may not be all.
    fn descendants(&self, pid: u32) -> Option<Vec<(u32, u64)>>;
    fn my_uid(&self) -> u32;
    fn my_pid(&self) -> u32;
}

/// A server that passed every check just now. Only [`check`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked(ServerRecord);

impl Checked {
    pub fn record(&self) -> &ServerRecord {
        &self.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing listens on either socket.
    Absent,
    Found(Checked),
    /// Anything else: left alone, for this reason.
    Doubt(String),
}

fn doubt(why: impl Into<String>) -> Verdict {
    Verdict::Doubt(why.into())
}

/// Nothing at `path`, or a dead socket of this user.
fn absent(s: &dyn OldSockets, path: &Path) -> Result<bool, String> {
    match s.probe(path) {
        EndpointProbe::Absent => Ok(true),
        EndpointProbe::Present => Ok(false),
        EndpointProbe::Other(code) => Err(format!("{} can't be checked ({code})", path.display())),
    }
}

/// The old server behind the sockets. `keymap` is the server the old app last wrote down;
/// `not` are PIDs it can't be (this app's own server's).
pub fn check(s: &dyn OldSockets, p: &dyn Procs, keymap: Option<Instance>, not: &[u32]) -> Verdict {
    let paths = s.paths().clone();
    let (api, client) = match (absent(s, &paths.api), absent(s, &paths.client)) {
        (Ok(api), Ok(client)) => (api, client),
        (Err(e), _) | (_, Err(e)) => return doubt(e),
    };
    match (api, client) {
        // A server too busy to take a connection is refused like a dead one: while the
        // server the old app last wrote down still runs, nothing is gone.
        (true, true) => match keymap.filter(|k| last_known_runs(p, k)) {
            Some(k) => {
                return doubt(format!(
                    "the old terminal server (PID {}) still runs but doesn't answer",
                    k.pid
                ))
            }
            None => return Verdict::Absent,
        },
        (false, false) => {}
        _ => return doubt("only one of the old server's two sockets answers"),
    }
    if !s.folder_is_ours() {
        return doubt("the old server's folder is not a folder of yours");
    }
    if !(s.socket_is_ours(&paths.api) && s.socket_is_ours(&paths.client)) {
        return doubt("the old server's sockets are not yours");
    }
    let (Some(a), Some(b)) = (s.peer(&paths.api), s.peer(&paths.client)) else {
        return doubt("the process behind the old server's sockets can't be read");
    };
    if a.pid != b.pid {
        return doubt("two processes answer on the old server's sockets");
    }
    let pid = a.pid;
    if pid == p.my_pid() || not.contains(&pid) {
        return doubt("Keitora's own process answers on the old server's sockets");
    }
    let uid = p.my_uid();
    if a.uid != Some(uid) || b.uid != Some(uid) {
        return doubt(format!(
            "the process {pid} on the old server's sockets is not yours"
        ));
    }
    let Some(f) = p.facts(pid).filter(|f| f.alive) else {
        return doubt(format!("the process {pid} can't be read"));
    };
    if f.uid != Some(uid) {
        return doubt(format!("the process {pid} is not yours"));
    }
    if Path::new(&f.image).file_name().is_none_or(|n| n != "herdr") {
        return doubt(format!("the process {pid} is not a herdr"));
    }
    match p.args(pid) {
        Some(args) if args.len() == 2 && args[1] == "server" => {}
        _ => return doubt(format!("the process {pid} is not a plain `herdr server`")),
    }
    if f.start_time == 0 {
        return doubt(format!("when the process {pid} started can't be read"));
    }
    if let Some(k) = keymap.filter(|k| k.pid == pid) {
        if (f.start_time / 1_000_000).abs_diff(k.start_time) > 1 {
            return doubt(format!(
                "the process {pid} is not the server the old app started"
            ));
        }
    }
    Verdict::Found(Checked(ServerRecord {
        pid,
        start_time: f.start_time,
        uid,
        program: f.image.into(),
        api: paths.api,
        client: paths.client,
    }))
}

/// Whether the server the old app last wrote down still runs: its PID holds a live process
/// of this user that started within a second of the time written down.
fn last_known_runs(p: &dyn Procs, k: &Instance) -> bool {
    p.facts(k.pid).is_some_and(|f| {
        f.alive
            && f.uid == Some(p.my_uid())
            && f.start_time != 0
            && (f.start_time / 1_000_000).abs_diff(k.start_time) <= 1
    })
}

/// Whether `id` still runs: its PID holds the process that started then.
pub fn alive(p: &dyn Procs, pid: u32, start_time: u64) -> bool {
    p.facts(pid)
        .is_some_and(|f| f.alive && (f.start_time == start_time || f.start_time == 0))
}

#[cfg(test)]
mod tests {
    use super::super::fakes::{FakeProcs, FakeSockets, OLD};
    use super::*;

    fn found(s: &FakeSockets, p: &FakeProcs) -> ServerRecord {
        match check(s, p, None, &[]) {
            Verdict::Found(c) => c.0,
            other => panic!("{other:?}"),
        }
    }

    fn doubted(s: &FakeSockets, p: &FakeProcs, keymap: Option<Instance>, not: &[u32]) -> String {
        match check(s, p, keymap, not) {
            Verdict::Doubt(why) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_server_that_passes_every_check_is_found() {
        let (s, p) = (FakeSockets::serving(), FakeProcs::with_old_server());
        let r = found(&s, &p);
        assert_eq!((r.pid, r.uid), (OLD, 501));
        assert_eq!(r.program, Path::new("/opt/bin/herdr"));
        assert_eq!(r.api, s.paths().api);
        let matching = Instance {
            pid: OLD,
            start_time: r.start_time / 1_000_000 + 1,
        };
        assert!(matches!(
            check(&s, &p, Some(matching), &[7]),
            Verdict::Found(_)
        ));
        let other = Instance {
            pid: OLD + 1,
            start_time: 1,
        };
        assert!(matches!(check(&s, &p, Some(other), &[]), Verdict::Found(_)));
    }

    #[test]
    fn nothing_on_either_socket_is_absent() {
        let s = FakeSockets::default();
        assert_eq!(check(&s, &FakeProcs::default(), None, &[]), Verdict::Absent);
        // The last known server is gone, or its PID is another process now.
        let p = FakeProcs::with_old_server();
        let gone = Instance {
            pid: OLD + 7,
            start_time: 7_000,
        };
        assert_eq!(check(&s, &p, Some(gone), &[]), Verdict::Absent);
        let reused = Instance {
            pid: OLD,
            start_time: 9_000,
        };
        assert_eq!(check(&s, &p, Some(reused), &[]), Verdict::Absent);
        // Dead sockets of ours count as nothing too, whatever their folder.
        let s = FakeSockets {
            folder_ours: false,
            ..FakeSockets::default()
        };
        assert_eq!(check(&s, &FakeProcs::default(), None, &[]), Verdict::Absent);
    }

    #[test]
    fn quiet_sockets_while_the_last_known_server_runs_are_a_doubt() {
        let s = FakeSockets::default();
        let p = FakeProcs::with_old_server();
        let last = Instance {
            pid: OLD,
            start_time: 7_000,
        };
        let why = doubted(&s, &p, Some(last), &[]);
        assert!(why.contains("still runs but doesn't answer"), "{why}");
        // Another user's process on that PID is not the old server.
        let theirs = p.with(|f| f.uid = Some(0));
        assert_eq!(check(&s, &theirs, Some(last), &[]), Verdict::Absent);
    }

    #[test]
    fn each_check_failing_alone_is_a_doubt() {
        let p = FakeProcs::with_old_server;
        let serving = FakeSockets::serving;
        let cases: Vec<(&str, FakeSockets, FakeProcs)> = vec![
            (
                "one",
                FakeSockets {
                    client: EndpointProbe::Absent,
                    ..serving()
                },
                p(),
            ),
            (
                "can't be checked",
                FakeSockets {
                    api: EndpointProbe::Other(5),
                    ..serving()
                },
                p(),
            ),
            (
                "not a folder",
                FakeSockets {
                    folder_ours: false,
                    ..serving()
                },
                p(),
            ),
            (
                "not yours",
                FakeSockets {
                    sockets_ours: false,
                    ..serving()
                },
                p(),
            ),
            (
                "can't be read",
                FakeSockets {
                    client_peer: None,
                    ..serving()
                },
                p(),
            ),
            (
                "two processes",
                FakeSockets {
                    client_peer: Some(Peer {
                        pid: 9,
                        uid: Some(501),
                    }),
                    ..serving()
                },
                p(),
            ),
            (
                "not yours",
                FakeSockets {
                    api_peer: Some(Peer {
                        pid: OLD,
                        uid: Some(0),
                    }),
                    ..serving()
                },
                p(),
            ),
            ("not yours", serving(), p().with(|f| f.uid = Some(0))),
            ("can't be read", serving(), p().with(|f| f.alive = false)),
            (
                "not a herdr",
                serving(),
                p().with(|f| f.image = "/opt/bin/keitora-herdr".into()),
            ),
            (
                "not a herdr",
                serving(),
                p().with(|f| f.image = String::new()),
            ),
            (
                "plain",
                serving(),
                p().with_args(&["herdr", "server", "--x"]),
            ),
            ("plain", serving(), p().with_args(&["herdr"])),
            ("plain", serving(), p().without_args()),
            ("started", serving(), p().with(|f| f.start_time = 0)),
        ];
        for (want, s, p) in cases {
            let why = doubted(&s, &p, None, &[]);
            assert!(why.contains(want), "{want}: {why}");
        }
        let (s, p) = (serving(), p());
        assert!(doubted(&s, &p, None, &[OLD]).contains("own"));
        let late = Instance {
            pid: OLD,
            start_time: found(&s, &p).start_time / 1_000_000 + 2,
        };
        assert!(doubted(&s, &p, Some(late), &[]).contains("not the server"));
        let me = FakeSockets {
            api_peer: Some(Peer {
                pid: p.me,
                uid: Some(501),
            }),
            client_peer: Some(Peer {
                pid: p.me,
                uid: Some(501),
            }),
            ..serving()
        };
        assert!(doubted(&me, &p, None, &[]).contains("own"));
    }

    #[test]
    fn a_process_is_alive_only_with_its_own_start() {
        let p = FakeProcs::with_old_server();
        let start = p.facts(OLD).unwrap().start_time;
        assert!(alive(&p, OLD, start));
        assert!(!alive(&p, OLD, start + 1));
        assert!(!alive(&p, OLD + 5, start));
    }
}
