//! The real-server tests' shared harness: the herdr binary they run with, the server on a
//! Test home as the backend's session host, and waits.
#![allow(dead_code)] // each test file uses part of it

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use keitora_live::server::lifecycle::{LiveGate, LiveShellSpec, RealServerOps, Server};
use keitora_live::server::live_fakes::FakeLive;
use keitora_live::server::{ServerLife, ServerSettings};
use keitora_live::{HostParts, Live, LiveHost, RecordingOpener};
use keitora_test_home::{LiveHomes, TestHome};

pub const BIN_ENV: &str = "KEITORA_TEST_HERDR_BIN";
pub const WAIT: Duration = Duration::from_secs(20);
/// The Test home's registry key.
pub const KEY: &str = "proj";

/// The herdr binary to test with, or `None` (with a note) when the variable is unset.
#[allow(clippy::disallowed_methods)] // a test reads its own environment
pub fn herdr_bin() -> Option<PathBuf> {
    match std::env::var_os(BIN_ENV) {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => {
            eprintln!("skipped: {BIN_ENV} is not set");
            None
        }
    }
}

/// Stops the server when the test ends without having stopped it (a failed assertion).
pub struct StopOnDrop(pub Arc<Server>, pub bool);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.1 {
            let _ = self.0.stop();
        }
    }
}

/// Enter as the fake agent reads it: a Unix terminal in line mode turns its `\r` into `\n`.
pub const ENTER: &[u8] = if cfg!(unix) { b"\n" } else { b"\r" };

/// The bytes a hex log holds (one line per read, two lower-case digits per byte).
pub fn unhex(log: &str) -> Vec<u8> {
    log.split_whitespace()
        .filter_map(|b| u8::from_str_radix(b, 16).ok())
        .collect()
}

/// The task store of the Test home's project.
pub fn store(sb: &TestHome) -> keitora_tasks::LocalStore {
    keitora_tasks::LocalStore::open_read_only(&sb.task_db(KEY).to_string_lossy()).unwrap()
}

/// Waits until `wt`'s hook row reads idle, as the fake writes it once started.
pub fn idle_by_itself(sb: &TestHome, wt: &str) -> bool {
    until(|| {
        store(sb)
            .sessions_list()
            .is_ok_and(|rows| rows.iter().any(|r| r.worktree == wt && r.state == "idle"))
    })
}

/// The Test home `th`'s server started through the backend's sessions, from the Test
/// home's launch env (no inherited herdr variable), and the backend over the home its Run
/// settings name. The server, its stop-on-drop guard, and the backend.
///
/// The server is the home's, on its lanes and pane variables, behind a gate over a live
/// herdr with no panes.
pub fn start(bin: PathBuf, th: &TestHome) -> (Arc<Server>, StopOnDrop, Live) {
    #[allow(unused_mut)] // only a Mac adds to it
    let mut vars = th.launch_env().expect("the Test home's launch env");
    // A Mac's server needs a shell and an exact `PATH`; no login shell is asked for either.
    #[cfg(not(windows))]
    let login_path = {
        if !vars.iter().any(|(k, _)| k == "SHELL") {
            vars.push(("SHELL".into(), "/bin/zsh".into()));
        }
        let path = vars.iter().find(|(k, _)| k == "PATH");
        Some(keitora_live::login_env::LoginPath::own(
            path.map(|(_, v)| v.clone()),
        ))
    };
    #[cfg(windows)]
    let login_path = None;
    let settings = th.run_settings().expect("the Test home's Run settings");
    let lanes = keitora_live::Home::new(&settings)
        .expect("the Test home's home")
        .server_lanes()
        .expect("the home's server lanes");
    let homes = settings.homes.as_ref().expect("the Test home's homes");
    let live = LiveHomes::from_env();
    // The home's server, `<root>\herdr`, ending with the test.
    let server = ServerSettings {
        life: ServerLife::KillOnClose,
        ..ServerSettings::from_homes(homes, &bin)
    };
    let spec = LiveShellSpec {
        rules: keitora_live::server::platform::current(),
        server,
        data_dir: &homes.data_dir,
        allowed: lanes.lanes.iter().map(|l| l.dir.clone()).collect(),
        live: live.paths(),
        vars: &vars,
        pane_vars: lanes
            .pane_vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path,
    };
    let gate = || Ok(LiveGate::new(Arc::new(FakeLive::with_panes(Vec::new()))));
    let server = Arc::new(
        Server::live(gate, spec, Arc::new(RealServerOps)).expect("the Test home's server home"),
    );
    let guard = StopOnDrop(server.clone(), false);
    let b = Live::open(
        keitora_live::Home::new(&settings).expect("the Test home's home"),
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(Arc::new(LiveHost::shared(server.clone())))),
    );
    futures::executor::block_on(b.wait_for_sessions()).expect("the Test home's server starts");
    (server, guard, b)
}

/// Wait up to [`WAIT`] for `done`.
pub fn until(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
