//! The home's server on a Mac with the REAL pinned keitora-herdr. Runs only with
//! `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr`, and skips with a note otherwise.
//!
//! Each test copies the helper into a short folder of its own, which also holds the server's
//! home, its sockets and the panes' `HOME`, so no startup file or server of the user's is
//! reached. A server is ended with its test, by PID and start time, also when the test fails.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(target_os = "macos")]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use keitora_live::login_env::LoginPath;
use keitora_live::server::herdr::PaneInfo;
use keitora_live::server::isolation::{EndpointProbe, ProcessId};
use keitora_live::server::lifecycle::{
    Ensured, LiveGate, LiveShellSpec, RealServerOps, Server, ServerError, StopFound,
};
use keitora_live::server::live_fakes::FakeLive;
use keitora_live::server::{PaneEnv, ServerLife, ServerOps, ServerSettings};

const BIN_ENV: &str = "KEITORA_TEST_HERDR_BIN";
const WAIT: Duration = Duration::from_secs(20);
/// A folder only the login `PATH` a test gives names.
const ON_PATH: &str = "/keitora-test-path";

struct Rig {
    tmp: tempfile::TempDir,
    server: Server,
    id: ProcessId,
}

/// Where every server's and pane's `HOME` is; made once, and left to the system's clean-up.
fn user_home() -> PathBuf {
    PathBuf::from(format!("/private/tmp/kr-home-{}", std::process::id()))
}

/// Empty this process's environment, which a server inherits, of everything of the user's,
/// once, before any server starts. Gives the helper to test with.
fn clean_env() -> Option<PathBuf> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let bin = std::env::var_os(BIN_ENV).filter(|v| !v.is_empty())?;
        for (name, _) in std::env::vars_os() {
            std::env::remove_var(name);
        }
        let home = user_home();
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
        std::env::set_var("TERM", "xterm-256color");
        for name in ["HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"] {
            std::env::set_var(name, &home);
        }
        Some(PathBuf::from(bin))
    })
    .clone()
    .or_else(|| {
        eprintln!("skipped: {BIN_ENV} is not set");
        None
    })
}

/// The helper to test with, copied into a new folder; `None` (with a note) when none is named.
fn folder() -> Option<tempfile::TempDir> {
    let bin = clean_env()?;
    let tmp = tempfile::Builder::new()
        .prefix("kr-")
        .tempdir_in("/private/tmp")
        .unwrap();
    std::fs::set_permissions(tmp.path(), PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::create_dir(tmp.path().join("app")).unwrap();
    std::fs::create_dir(tmp.path().join("wt")).unwrap();
    std::fs::copy(bin, tmp.path().join("app").join("keitora-herdr")).unwrap();
    Some(tmp)
}

fn server_in(dir: &Path, bin: PathBuf, life: ServerLife) -> Server {
    let vars: Vec<(OsString, OsString)> = vec![
        ("HOME".into(), user_home().into()),
        ("SHELL".into(), "/bin/zsh".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ];
    let data = dir.join("data");
    let spec = LiveShellSpec {
        rules: &keitora_live::server::platform::MacRules,
        server: ServerSettings {
            life,
            pane_env: PaneEnv::Process,
            ..ServerSettings::for_tests(bin, dir.join("h"))
        },
        data_dir: &data,
        allowed: vec![dir.join("wt")],
        live: &[],
        vars: &vars,
        pane_vars: pane_vars(),
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: Some(LoginPath::own(Some(
            format!("{ON_PATH}:/usr/bin:/bin").into(),
        ))),
    };
    Server::live(
        || Ok(LiveGate::new(Arc::new(FakeLive::stopped()))),
        spec,
        Arc::new(RealServerOps),
    )
    .expect("the test's server home")
}

fn pane_vars() -> Vec<(String, OsString)> {
    vec![("KEITORA_PANE".into(), "1".into())]
}

fn rig(life: ServerLife) -> Option<Rig> {
    let tmp = folder()?;
    let server = server_in(tmp.path(), tmp.path().join("app/keitora-herdr"), life);
    let at = Instant::now();
    let ensured = server.ensure().expect("the server starts");
    eprintln!("{life:?} start: {:?}", at.elapsed());
    assert!(matches!(ensured, Ensured::Started(_)), "{ensured:?}");
    Some(Rig {
        tmp,
        server,
        id: ensured.started().id(),
    })
}

impl Rig {
    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    fn bin(&self) -> PathBuf {
        self.dir().join("app").join("keitora-herdr")
    }

    /// Another run's view of the same home.
    fn other(&self) -> Server {
        server_in(self.dir(), self.bin(), ServerLife::Detached)
    }

    fn shell(&self) -> PaneInfo {
        self.server
            .create(&self.dir().join("wt"), &pane_vars(), None)
            .expect("a plain shell")
    }

    /// Type `line` and Enter.
    fn type_line(&self, pane: &PaneInfo, line: &str) {
        self.server.send_text(&pane.pane_id, line).unwrap();
        self.server.send_keys(&pane.pane_id, "Enter").unwrap();
    }

    /// Run `what` in the pane until its output is in a file; gives it.
    fn output(&self, pane: &PaneInfo, what: &str) -> String {
        let out = self.dir().join("out");
        let part = self.dir().join("part");
        let _ = std::fs::remove_file(&out);
        let line = format!(
            "{{ {what}; }} > {0}; mv {0} {1}",
            part.display(),
            out.display()
        );
        let until = Instant::now() + WAIT;
        self.type_line(pane, &line);
        while !out.exists() {
            assert!(
                Instant::now() < until,
                "{:?}",
                self.server.read(&pane.pane_id, 50)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::read_to_string(out).unwrap()
    }

    fn stop(&self) {
        let at = Instant::now();
        self.server.stop().expect("the server stops");
        eprintln!("stop: {:?}", at.elapsed());
        wait_gone(self.id);
    }

    /// The helper's own word on whether it is detached.
    fn says_detached(&self) -> bool {
        let out = Command::new(self.bin())
            .args(["status", "server", "--json"])
            .env_clear()
            .env("HOME", user_home())
            .env("XDG_CONFIG_HOME", self.dir().join("h/config"))
            .env("XDG_STATE_HOME", self.dir().join("h/state"))
            .env("HERDR_SOCKET_PATH", &self.server.home().sockets().api)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v.pointer("/capabilities/detached_server_daemon")
            .and_then(serde_json::Value::as_bool)
            .expect("a capability")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.server.stop();
        // Ended whatever became of its program: by the PID and start time it was started as.
        if runs(self.id) {
            signal(self.id, libc::SIGKILL);
        }
    }
}

fn runs(id: ProcessId) -> bool {
    RealServerOps
        .process(id.pid)
        .is_some_and(|f| f.start_time == id.start_time)
}

/// Send a signal to a process of this test's own, if it still is that process.
fn signal(id: ProcessId, what: libc::c_int) {
    assert!(id.pid > 1 && runs(id), "{id:?}");
    // SAFETY: one positive PID, just checked.
    unsafe { libc::kill(id.pid as libc::pid_t, what) };
}

fn wait_gone(id: ProcessId) {
    let until = Instant::now() + WAIT;
    while runs(id) {
        assert!(Instant::now() < until, "{id:?} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn peers(server: &Server) -> Vec<Option<u32>> {
    server
        .home()
        .endpoints()
        .iter()
        .map(|e| RealServerOps.endpoint_peer(e).map(|p| p.pid))
        .collect()
}

fn probes(server: &Server) -> Vec<EndpointProbe> {
    server
        .home()
        .endpoints()
        .iter()
        .map(|e| RealServerOps.endpoint_probe(e))
        .collect()
}

fn not_ours<T: std::fmt::Debug>(r: Result<T, ServerError>) -> String {
    match r {
        Err(ServerError::NotOurs(m)) => m,
        r => panic!("{r:?}"),
    }
}

fn shell_id(rig: &Rig, pane: &PaneInfo) -> ProcessId {
    let pid = rig
        .server
        .process_info(&pane.pane_id)
        .unwrap()
        .shell_pid
        .expect("a shell");
    ProcessId {
        pid,
        start_time: RealServerOps.process(pid).expect("it runs").start_time,
    }
}

#[test]
fn both_sockets_are_served_by_the_child_and_a_group_is_not_detached() {
    let Some(rig) = rig(ServerLife::KillOnClose) else {
        return;
    };
    assert_eq!(peers(&rig.server), [Some(rig.id.pid); 2]);
    assert!(!rig.says_detached());
    let f = RealServerOps.process(rig.id.pid).unwrap();
    assert_eq!(
        Path::new(&f.image),
        RealServerOps.kernel_path(&rig.bin()).unwrap()
    );
    rig.stop();
}

#[test]
fn a_pane_runs_the_given_shell_as_a_login_shell_with_the_servers_environment() {
    let Some(rig) = rig(ServerLife::KillOnClose) else {
        return;
    };
    let pane = rig.shell();
    let shell = shell_id(&rig, &pane);
    assert_eq!(
        rig.server.process_image(shell.pid).as_deref(),
        Some("/bin/zsh")
    );
    let login = rig.output(&pane, "[[ -o login ]] && echo yes");
    assert_eq!(login.trim(), "yes");
    let env = rig.output(&pane, "env");
    let get = |k: &str| {
        env.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(str::to_string)
    };
    assert_eq!(get("HOME").map(PathBuf::from), Some(user_home()));
    assert_eq!(get("SHELL").as_deref(), Some("/bin/zsh"));
    assert_eq!(get("KEITORA_PANE").as_deref(), Some("1"));
    let path = get("PATH").unwrap();
    assert!(path.split(':').any(|p| p == ON_PATH), "{path}");
    for gone in ["KEITORA_PANE_ENV", "HERDR_MACOS_SERVER_CONTEXT"] {
        assert_eq!(get(gone), None, "{gone}");
    }
    let cwd = rig.output(&pane, "pwd");
    assert_eq!(Path::new(cwd.trim()), rig.dir().join("wt"));
    rig.stop();
    // The panes end with the server.
    wait_gone(shell);
}

#[test]
fn a_detached_server_is_detached_adopted_and_stopped_by_another_run() {
    let Some(rig) = rig(ServerLife::Detached) else {
        return;
    };
    assert!(rig.says_detached());
    assert_eq!(peers(&rig.server), [Some(rig.id.pid); 2]);
    // It would warn in its own log if it couldn't take the user context it was asked for.
    let log = rig
        .server
        .home()
        .config_path()
        .with_file_name("herdr-server.log");
    let log = std::fs::read_to_string(log).expect("the server's log");
    assert!(!log.contains("user service context"), "{log}");
    let pane = rig.shell();
    let env = rig.output(&pane, "env");
    assert!(!env.contains("HERDR_MACOS_SERVER_CONTEXT"));
    let shell = shell_id(&rig, &pane);
    let other = rig.other();
    let adopted = other.ensure().unwrap();
    assert!(matches!(adopted, Ensured::Adopted(_)));
    assert_eq!(adopted.started().id(), rig.id);
    let report = other
        .adopt_panes(&[(&pane.pane_id, &pane.terminal_id)])
        .unwrap();
    assert_eq!(report.adopted.len(), 1);
    drop(other);
    assert!(runs(rig.id) && runs(shell));
    let at = Instant::now();
    assert_eq!(rig.other().stop_found(), Ok(StopFound::Stopped));
    eprintln!("stop: {:?}", at.elapsed());
    wait_gone(rig.id);
    wait_gone(shell);
    assert_eq!(rig.other().stop_found(), Ok(StopFound::NothingRan));
}

#[test]
fn a_server_under_load_still_stops() {
    let Some(rig) = rig(ServerLife::KillOnClose) else {
        return;
    };
    let shells: Vec<ProcessId> = (0..3)
        .map(|_| {
            let pane = rig.shell();
            let id = shell_id(&rig, &pane);
            rig.type_line(
                &pane,
                "while true; do echo some output that scrolls by; done",
            );
            id
        })
        .collect();
    std::thread::sleep(Duration::from_secs(1));
    rig.stop();
    shells.into_iter().for_each(wait_gone);
}

#[test]
fn a_killed_server_leaves_its_sockets_and_is_started_anew() {
    let Some(mut rig) = rig(ServerLife::Detached) else {
        return;
    };
    let shell = shell_id(&rig, &rig.shell());
    let exit = rig.server.exit_signal().unwrap();
    signal(rig.id, libc::SIGKILL);
    assert_eq!(exit.recv_blocking(), Ok(None));
    wait_gone(rig.id);
    wait_gone(shell);
    assert!(rig.server.home().sockets().api.exists());
    assert!(rig.server.home().sockets().client.exists());
    assert_eq!(probes(&rig.server), [EndpointProbe::Absent; 2]);
    assert_eq!(peers(&rig.server), [None; 2]);
    let again = rig.server.ensure().expect("it comes up again");
    assert!(matches!(again, Ensured::Started(_)));
    let first = std::mem::replace(&mut rig.id, again.started().id());
    assert_ne!(first, rig.id);
    let pane = rig.shell();
    assert_eq!(rig.output(&pane, "echo up").trim(), "up");
    rig.stop();
}

/// A stopped (paused) server whose queue fills answers as a dead one's file does.
#[test]
fn a_busy_server_is_refused_and_never_started_over() {
    let Some(rig) = rig(ServerLife::Detached) else {
        return;
    };
    signal(rig.id, libc::SIGSTOP);
    let api = &rig.server.home().sockets().api;
    assert_eq!(peers(&rig.server)[0], Some(rig.id.pid), "room in the queue");
    let mut queue = Vec::new();
    while let Ok(s) = UnixStream::connect(api) {
        queue.push(s);
        assert!(queue.len() < 100_000);
    }
    eprintln!("queue full after {} connections", queue.len());
    assert_eq!(probes(&rig.server)[0], EndpointProbe::Absent);
    let other = rig.other();
    for r in [other.ensure().map(drop), other.stop_found().map(drop)] {
        not_ours(r);
    }
    assert!(runs(rig.id));
    drop(queue);
    signal(rig.id, libc::SIGCONT);
    let until = Instant::now() + WAIT;
    while probes(&rig.server) != [EndpointProbe::Present; 2] {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(50));
    }
    rig.stop();
}

#[test]
fn a_moved_helper_is_followed_and_a_deleted_one_refused() {
    let Some(rig) = rig(ServerLife::Detached) else {
        return;
    };
    let moved = rig.dir().join("moved");
    std::fs::rename(rig.dir().join("app"), &moved).unwrap();
    let bin = moved.join("keitora-herdr");
    let f = RealServerOps.process(rig.id.pid).unwrap();
    assert_eq!(
        Path::new(&f.image),
        RealServerOps.kernel_path(&bin).unwrap()
    );
    let there = || server_in(rig.dir(), bin.clone(), ServerLife::Detached);
    assert!(matches!(there().ensure(), Ok(Ensured::Adopted(_))));
    assert!(not_ours(rig.server.status()).contains("moved, replaced or deleted"));
    std::fs::remove_file(&bin).unwrap();
    let f = RealServerOps.process(rig.id.pid).unwrap();
    eprintln!("deleted: {f:?}");
    assert!(f.alive);
    assert!(not_ours(there().ensure()).contains(&format!("end process {}", rig.id.pid)));
    assert!(not_ours(there().stop_found()).contains(&format!("end process {}", rig.id.pid)));
    assert!(runs(rig.id));
}

/// Put another file at the helper's path, as an update that swaps the app does.
fn replace_helper(bin: &Path) {
    let new = bin.with_file_name("keitora-herdr.new");
    std::fs::copy(bin, &new).unwrap();
    std::fs::rename(&new, bin).unwrap();
}

#[test]
fn a_server_whose_helper_was_replaced_is_stopped_by_its_own_stop_and_started_afresh() {
    let Some(mut rig) = rig(ServerLife::Detached) else {
        return;
    };
    let shell = shell_id(&rig, &rig.shell());
    replace_helper(&rig.bin());
    // The run that held it refuses it; only a start stops it.
    assert!(not_ours(rig.server.status()).contains("moved, replaced or deleted"));
    let next = rig.other();
    let at = Instant::now();
    let again = next.ensure().expect("the old build's server is replaced");
    eprintln!("replace: {:?}", at.elapsed());
    assert!(matches!(again, Ensured::Started(_)), "{again:?}");
    let old = std::mem::replace(&mut rig.id, again.started().id());
    assert_ne!(old, rig.id);
    assert!(!runs(old), "the old server ended by its own stop");
    wait_gone(shell);
    assert_eq!(peers(&next), [Some(rig.id.pid); 2]);
    let pane = next
        .create(&rig.dir().join("wt"), &pane_vars(), None)
        .expect("a plain shell on the new server");
    assert!(next
        .list()
        .unwrap()
        .iter()
        .any(|p| p.pane_id == pane.pane_id));
    // The stop-only path stops one by the same rule.
    replace_helper(&rig.bin());
    drop(next);
    assert_eq!(rig.other().stop_found(), Ok(StopFound::Stopped));
    assert!(!runs(rig.id));
    assert_eq!(probes(&rig.server), [EndpointProbe::Absent; 2]);
    assert_eq!(rig.other().stop_found(), Ok(StopFound::NothingRan));
}

#[test]
fn a_thousand_probes_cost_little_and_leave_nothing_open() {
    let Some(rig) = rig(ServerLife::KillOnClose) else {
        return;
    };
    let time = |n: u32| {
        let at = Instant::now();
        for _ in 0..n {
            rig.server.status().unwrap();
        }
        at.elapsed() / n
    };
    let open = || {
        let out = Command::new("/usr/sbin/lsof")
            .args(["-n", "-P", "-p", &rig.id.pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        out.stdout.iter().filter(|b| **b == b'\n').count()
    };
    let (before, held) = (time(5), open());
    for _ in 0..1000 {
        assert_eq!(probes(&rig.server), [EndpointProbe::Present; 2]);
    }
    std::thread::sleep(Duration::from_millis(500));
    let (after, left) = (time(5), open());
    eprintln!("status {before:?} then {after:?}; open {held} then {left}");
    assert!(after < before * 4 + Duration::from_millis(100));
    assert!(left <= held + 8, "{held} then {left}");
    rig.stop();
}
