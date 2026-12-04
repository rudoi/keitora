//! Served terminals: the panes run on a server the run owns ([`ServerRun`]), the home's own
//! (`home_run`) or, for `--terminals isolated-patched`, a private patched herdr server the
//! harness starts through [`start`], never on the live one.
//!
//! The private server's lifecycle, behind a seam so it is tested with fakes:
//! - **Start** ([`start`]): an [`IsolatedBoot`] runs every guard (the live server's
//!   identity and shared state recorded, the pipes probed, the server spawned
//!   suspended into its own Job, its markers and status verified) and hands back a
//!   Scratch source aimed at the private server. Any failure becomes
//!   [`Terminals::Failed`]: the stage shows the error and no pane is ever opened.
//!   There is no fallback to the live server.
//! - **While running**, the shell waits on the server's exit ([`ServerRun::exited`]:
//!   one message from a thread blocked on the process, no polling); if it goes, the
//!   stage shows the error, the panes close and the run is torn down. Every call to
//!   the private server still checks it is alive first.
//! - **Teardown** ([`ServerHandle::teardown`]) runs once: after the panes are
//!   closed and the source dropped, the boot's run accounts for the private panes,
//!   ends the Job and re-checks the live server. Dropping the last handle without
//!   a teardown still runs it.

use std::sync::{Arc, Mutex};

use keitora_terminal::source::TerminalSource;
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

use super::Terminals;

/// One message once the server has exited (its exit code, if known).
pub type Exited = async_channel::Receiver<Option<i32>>;

/// What a teardown found.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerReport {
    pub clean: bool,
    /// One line for the log.
    pub summary: String,
    /// The details, for a run's report.
    pub json: Value,
}

/// A started server the panes run on: the home's own, or a private one.
pub trait ServerRun: Send {
    /// What the server is called in the shell's failure text.
    fn label(&self) -> &'static str {
        "private herdr server"
    }
    /// What the start found (for a run's report).
    fn start_json(&self) -> Value {
        Value::Null
    }
    /// `Err` once the server is gone.
    fn check(&self) -> Result<(), String>;
    /// One message once the server has exited.
    fn exited(&self) -> Exited;
    /// Account for the private panes, end the Job, re-check the live server. Called
    /// once, after the source is dropped.
    fn teardown(self: Box<Self>) -> ServerReport;
}

/// A started boot: the source on the private server, and the run that owns it.
pub type Booted = (Arc<dyn TerminalSource>, Box<dyn ServerRun>);

/// Starts a private server through every guard.
pub trait IsolatedBoot {
    /// The source on the private server and the run that owns the server. An `Err`
    /// has already torn down whatever it started.
    fn boot(&self) -> Result<Booted, String>;
}

struct Inner {
    label: &'static str,
    run: Mutex<Option<Box<dyn ServerRun>>>,
    report: Mutex<Option<ServerReport>>,
    exited: Exited,
    #[cfg(any(test, feature = "perf"))]
    start: Value,
}

impl Inner {
    fn teardown(&self) -> Option<ServerReport> {
        let run = lock(&self.run).take();
        if let Some(run) = run {
            let report = run.teardown();
            eprintln!("keitora-app: private herdr torn down: {}", report.summary);
            *lock(&self.report) = Some(report);
        }
        lock(&self.report).clone()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The last handle went without a teardown: run it now.
        self.teardown();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The running server, shared by clones; torn down once.
#[derive(Clone)]
pub struct ServerHandle(Arc<Inner>);

impl ServerHandle {
    pub fn new(run: Box<dyn ServerRun>) -> Self {
        ServerHandle(Arc::new(Inner {
            label: run.label(),
            #[cfg(any(test, feature = "perf"))]
            start: run.start_json(),
            exited: run.exited(),
            run: Mutex::new(Some(run)),
            report: Mutex::new(None),
        }))
    }

    /// What the start found, for a run's report.
    #[cfg(any(test, feature = "perf"))]
    pub fn start_json(&self) -> &Value {
        &self.0.start
    }

    /// `Ok` while the server runs; `Err` once it is gone or torn down.
    pub fn check(&self) -> Result<(), String> {
        match lock(&self.0.run).as_ref() {
            Some(run) => run.check(),
            None => Err("torn down".into()),
        }
    }

    /// What the server is called in the shell's failure text.
    pub fn label(&self) -> &'static str {
        self.0.label
    }

    /// One message once the server has exited.
    pub fn exited(&self) -> Exited {
        self.0.exited.clone()
    }

    /// Tear down (the first call) and return the report (every call).
    pub fn teardown(&self) -> Option<ServerReport> {
        self.0.teardown()
    }

    pub fn report(&self) -> Option<ServerReport> {
        lock(&self.0.report).clone()
    }
}

/// The panes' terminals for `--terminals isolated-patched`: the private server's
/// source, or the error that stopped it.
pub fn start(boot: &dyn IsolatedBoot) -> Terminals {
    match boot.boot() {
        Ok((source, run)) => Terminals::Served {
            source,
            run: ServerHandle::new(run),
        },
        Err(e) => {
            eprintln!("keitora-app: no private herdr: {e}");
            Terminals::Failed(format!("The private herdr server did not start: {e}"))
        }
    }
}

#[cfg(test)]
pub mod fakes {
    //! A boot and a run that count what the app asks of them.

    use super::*;
    use keitora_terminal::source::mock::MockSource;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    pub struct FakeServer {
        pub teardowns: Arc<AtomicUsize>,
        /// Set to make the next check fail.
        pub fail: Arc<Mutex<Option<String>>>,
        exit: (async_channel::Sender<Option<i32>>, Exited),
    }

    impl Default for FakeServer {
        fn default() -> Self {
            Self {
                teardowns: Arc::default(),
                fail: Arc::default(),
                exit: async_channel::bounded(1),
            }
        }
    }

    impl FakeServer {
        pub fn teardowns(&self) -> usize {
            self.teardowns.load(Ordering::SeqCst)
        }

        /// The server exits: checks fail, and its exit message goes out.
        pub fn kill(&self, why: &str) {
            *lock(&self.fail) = Some(why.into());
            let _ = self.exit.0.try_send(Some(1));
        }
    }

    pub struct FakeRun(pub FakeServer);

    impl ServerRun for FakeRun {
        fn start_json(&self) -> Value {
            json!({ "server": "fake" })
        }
        fn check(&self) -> Result<(), String> {
            match lock(&self.0.fail).clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        fn exited(&self) -> Exited {
            self.0.exit.1.clone()
        }
        fn teardown(self: Box<Self>) -> ServerReport {
            self.0.teardowns.fetch_add(1, Ordering::SeqCst);
            ServerReport {
                clean: true,
                summary: "clean".into(),
                json: json!({ "clean": true }),
            }
        }
    }

    pub struct FakeBoot {
        pub server: FakeServer,
        pub source: MockSource,
        /// Refuse, as a failed guard does.
        pub refuse: Option<String>,
    }

    impl IsolatedBoot for FakeBoot {
        fn boot(&self) -> Result<Booted, String> {
            if let Some(e) = &self.refuse {
                return Err(e.clone());
            }
            Ok((
                Arc::new(self.source.clone()),
                Box::new(FakeRun(self.server.clone())),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fakes::*;
    use super::*;
    use keitora_terminal::source::mock::MockSource;

    #[test]
    fn a_refused_boot_is_a_failed_stage_and_never_a_live_source() {
        let boot = FakeBoot {
            server: FakeServer::default(),
            source: MockSource::new(),
            refuse: Some("pipe in use".into()),
        };
        match start(&boot) {
            Terminals::Failed(e) => assert!(e.contains("pipe in use"), "{e}"),
            _ => panic!("expected the failed stage"),
        }
        // Nothing started, so nothing to tear down.
        assert_eq!(boot.server.teardowns(), 0);
    }

    #[test]
    fn a_handle_tears_down_once_and_on_its_last_drop() {
        let server = FakeServer::default();
        let h = ServerHandle::new(Box::new(FakeRun(server.clone())));
        assert_eq!(h.check(), Ok(()));
        assert_eq!(h.start_json()["server"], "fake");
        let again = h.clone();
        assert!(h.teardown().is_some_and(|r| r.clean));
        assert!(again.teardown().is_some());
        assert_eq!(server.teardowns(), 1);
        assert!(h.check().is_err(), "a torn-down server is not running");
        drop((h, again));
        assert_eq!(server.teardowns(), 1);

        let server = FakeServer::default();
        let h = ServerHandle::new(Box::new(FakeRun(server.clone())));
        let c = h.clone();
        drop(h);
        assert_eq!(server.teardowns(), 0, "a clone still holds it");
        drop(c);
        assert_eq!(server.teardowns(), 1, "the last drop tears down");
    }

    #[test]
    fn an_exit_is_one_message_and_the_check_says_why() {
        let server = FakeServer::default();
        let h = ServerHandle::new(Box::new(FakeRun(server.clone())));
        let exited = h.exited();
        assert!(exited.try_recv().is_err(), "running");
        server.kill("isolated server exited (Some(1))");
        assert_eq!(exited.try_recv(), Ok(Some(1)));
        assert_eq!(h.check(), Err("isolated server exited (Some(1))".into()));
    }
}
