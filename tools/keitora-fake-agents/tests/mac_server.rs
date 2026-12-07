//! The home's server on a Mac with a real process and real sockets: the fake terminal server,
//! copied into each test's own folder and ended with the test. Nothing here reaches another
//! server: a test only ever ends a process it started, by PID and start time.
#![allow(clippy::disallowed_methods)] // tests of a crate that is its own process: they read their environment
#![cfg(target_os = "macos")]

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use keitora_live::server::isolation::{EndpointProbe, ProcessId};
use keitora_live::server::lifecycle::{
    Ensured, LiveGate, LiveShellSpec, RealServerOps, Server, ServerError, StopFound,
};
use keitora_live::server::live_fakes::Unread;
use keitora_live::server::{start_record, PaneEnv, ServerLife, ServerOps, ServerSettings};

const FAKE: &str = env!("CARGO_BIN_EXE_keitora-fake-herdr");
/// Selects the child probe's work, and gives it its folder.
const ROLE: &str = "KEITORA_TEST_SERVER_ROLE";
const DIR: &str = "KEITORA_TEST_SERVER_DIR";

/// A test's folder: the helper, and a server's home. Whatever server the home has when this
/// is dropped is ended.
struct Dir {
    tmp: tempfile::TempDir,
}

impl Dir {
    fn new(switches: &str) -> Dir {
        let tmp = tempfile::Builder::new()
            .prefix("ks-")
            .tempdir_in("/private/tmp")
            .unwrap();
        std::fs::set_permissions(tmp.path(), PermissionsExt::from_mode(0o700)).unwrap();
        let d = Dir { tmp };
        std::fs::create_dir(d.path().join("app")).unwrap();
        std::fs::copy(FAKE, d.bin()).unwrap();
        d.switch(switches);
        d
    }

    fn path(&self) -> &Path {
        self.tmp.path()
    }

    fn bin(&self) -> PathBuf {
        self.path().join("app").join("keitora-herdr")
    }

    fn switch(&self, words: &str) {
        std::fs::write(self.path().join("app/keitora-herdr.switches"), words).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.path().join("h")
    }

    fn server(&self) -> Server {
        server_of(&self.bin(), &self.home(), ServerLife::Detached)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        // A test that failed half way: end what its record names, if it is that helper.
        let record =
            start_record::Record::of(start_record::read_plain(&start_record::path(&self.home())));
        if let start_record::Record::Names(id) = record {
            end(id, &self.bin());
        }
    }
}

/// End the server `id` this test started, if it still is that server.
fn end(id: ProcessId, bin: &Path) {
    if let Ok(image) = RealServerOps.kernel_path(bin) {
        let _ = RealServerOps.kill(id, &image);
    }
}

fn server_of(bin: &Path, home: &Path, life: ServerLife) -> Server {
    let vars: Vec<(OsString, OsString)> = [
        ("HOME", home.parent().unwrap().to_str().unwrap()),
        ("SHELL", "/bin/sh"),
        ("PATH", "/usr/bin:/bin"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    let data = home.parent().unwrap().join("data");
    let spec = LiveShellSpec {
        rules: &keitora_live::server::platform::MacRules,
        server: ServerSettings {
            life,
            pane_env: PaneEnv::Stock,
            ..ServerSettings::for_tests(bin.into(), home.into())
        },
        data_dir: &data,
        allowed: vec![home.parent().unwrap().join("wt")],
        live: &[],
        vars: &vars,
        pane_vars: vec![("KEITORA_PANE".into(), "1".into())],
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: None,
    };
    Server::live(
        || Ok(LiveGate::new(Arc::new(Unread))),
        spec,
        Arc::new(RealServerOps),
    )
    .expect("the test's server home")
}

fn runs(id: ProcessId) -> bool {
    RealServerOps
        .process(id.pid)
        .is_some_and(|f| f.start_time == id.start_time)
}

fn wait_gone(id: ProcessId) {
    let until = Instant::now() + Duration::from_secs(10);
    while runs(id) {
        assert!(Instant::now() < until, "{id:?} still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn id(e: &Ensured) -> ProcessId {
    e.started().id()
}

/// Run in a child process: a launcher that starts or finds the home's server and ends.
#[test]
#[ignore = "run in a child process by the Mac server tests"]
fn child_probe() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    let server = server_of(
        &dir.join("app").join("keitora-herdr"),
        &dir.join("h"),
        match role.as_str() {
            "group" => ServerLife::KillOnClose,
            _ => ServerLife::Detached,
        },
    );
    match server.ensure() {
        Ok(Ensured::Started(s)) => println!("\nstarted {} {}", s.pid, s.start_time),
        Ok(Ensured::Adopted(s)) => println!("\nadopted {} {}", s.pid, s.start_time),
        Err(e) => println!("\nfailed {e}"),
    }
    if role == "group" {
        // As a crash ends it: no drop runs.
        std::process::abort();
    }
}

fn launcher(dir: &Dir, role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["child_probe", "--exact", "--ignored", "--nocapture"])
        .env(ROLE, role)
        .env(DIR, dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

/// What a launcher said: its word, and the server it means.
fn said(out: std::process::Output) -> (String, Option<ProcessId>) {
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = text
        .lines()
        .find(|l| {
            ["started", "adopted", "failed"]
                .iter()
                .any(|w| l.starts_with(w))
        })
        .unwrap_or_else(|| panic!("{text}"))
        .to_string();
    let mut words = line.split_whitespace();
    let word = words.next().unwrap().to_string();
    let id = match (word.as_str(), words.next(), words.next()) {
        ("failed", ..) => None,
        (_, Some(pid), Some(t)) => Some(ProcessId {
            pid: pid.parse().unwrap(),
            start_time: t.parse().unwrap(),
        }),
        _ => None,
    };
    (word, id)
}

#[test]
fn a_server_is_started_called_and_stopped() {
    let dir = Dir::new("slow");
    let server = dir.server();
    let started = server.ensure().unwrap();
    assert!(matches!(started, Ensured::Started(_)));
    assert!(runs(id(&started)));
    assert!(server.status().unwrap().running);
    let exit = server.exit_signal().unwrap();
    server.stop().unwrap();
    wait_gone(id(&started));
    assert_eq!(exit.recv_blocking(), Ok(None));
    assert!(!start_record::path(&dir.home()).exists());
    assert_eq!(dir.server().stop_found(), Ok(StopFound::NothingRan));
}

#[test]
fn a_server_left_by_a_run_that_ended_is_adopted_and_stopped_by_the_next() {
    let other = Dir::new("");
    let theirs = other.server();
    let bystander = theirs.ensure().unwrap();

    let dir = Dir::new("");
    let (word, left) = said(launcher(&dir, "detached").output().unwrap());
    assert_eq!(word, "started");
    let left = left.unwrap();
    assert!(runs(left), "it outlived its launcher");
    // Found by this run, and by a second launcher.
    let (word, again) = said(launcher(&dir, "detached").output().unwrap());
    assert_eq!((word.as_str(), again), ("adopted", Some(left)));
    let server = dir.server();
    let adopted = server.ensure().unwrap();
    assert!(matches!(adopted, Ensured::Adopted(_)));
    assert_eq!(id(&adopted), left);
    server.stop().unwrap();
    wait_gone(left);

    // A server of another home is never touched.
    assert!(runs(id(&bystander)));
    theirs.stop().unwrap();
}

#[test]
fn the_installers_stop_finds_a_server_another_run_left() {
    let dir = Dir::new("");
    let (_, left) = said(launcher(&dir, "detached").output().unwrap());
    assert_eq!(dir.server().stop_found(), Ok(StopFound::Stopped));
    wait_gone(left.unwrap());
}

#[test]
fn an_ignored_stop_ends_the_process_itself() {
    let dir = Dir::new("ignore-stop");
    let server = dir.server();
    let started = server.ensure().unwrap();
    server.stop().unwrap();
    wait_gone(id(&started));
    // Its socket files are still there, and no longer in the way.
    assert!(server.home().sockets().api.exists());
    let again = server.ensure().unwrap();
    assert!(matches!(again, Ensured::Started(_)));
    dir.switch("");
    server.stop().unwrap();
}

#[test]
fn a_crashed_server_is_started_anew() {
    let dir = Dir::new("");
    let server = dir.server();
    let first = server.ensure().unwrap();
    let exit = server.exit_signal().unwrap();
    end(id(&first), &dir.bin());
    assert_eq!(exit.recv_blocking(), Ok(None));
    wait_gone(id(&first));
    assert!(server.home().sockets().api.exists(), "a leftover file");
    for name in server.home().endpoints() {
        assert_eq!(RealServerOps.endpoint_probe(name), EndpointProbe::Absent);
    }
    let second = server.ensure().unwrap();
    assert!(matches!(second, Ensured::Started(_)));
    assert_ne!(id(&first), id(&second));
    server.stop().unwrap();
}

#[test]
fn of_two_starts_at_once_one_wins_and_stays() {
    let dir = Dir::new("slow");
    let spawned: Vec<_> = (0..2)
        .map(|_| launcher(&dir, "detached").spawn().unwrap())
        .collect();
    let said: Vec<_> = spawned
        .into_iter()
        .map(|c| said(c.wait_with_output().unwrap()))
        .collect();
    let won: Vec<ProcessId> = said.iter().filter_map(|(_, id)| *id).collect();
    assert!(!won.is_empty(), "{said:?}");
    assert!(won.iter().all(|w| *w == won[0]), "{said:?}");
    assert!(runs(won[0]));
    let server = dir.server();
    assert_eq!(id(&server.ensure().unwrap()), won[0]);
    server.stop().unwrap();
    wait_gone(won[0]);
}

#[test]
fn a_copy_of_the_helper_at_another_path_is_not_ours() {
    let dir = Dir::new("");
    let copy = dir.path().join("app2").join("keitora-herdr");
    std::fs::create_dir(copy.parent().unwrap()).unwrap();
    std::fs::copy(FAKE, &copy).unwrap();
    let theirs = server_of(&copy, &dir.home(), ServerLife::Detached);
    let started = theirs.ensure().unwrap();
    let server = dir.server();
    for r in [server.ensure().map(drop), server.stop_found().map(drop)] {
        match r {
            Err(ServerError::NotOurs(m)) => assert!(m.contains("not the bundled build"), "{m}"),
            r => panic!("{r:?}"),
        }
    }
    assert!(runs(id(&started)));
    theirs.stop().unwrap();
    wait_gone(id(&started));
}

#[test]
fn a_replaced_or_deleted_helper_is_refused_and_left_running() {
    let dir = Dir::new("");
    let server = dir.server();
    let started = server.ensure().unwrap();
    let keep = dir.path().join("app").join("kept");
    std::fs::rename(dir.bin(), &keep).unwrap();
    std::fs::copy(FAKE, dir.bin()).unwrap();
    for r in [server.status().map(drop), server.stop()] {
        assert!(matches!(r, Err(ServerError::NotOurs(_))), "{r:?}");
    }
    let found = dir.server().stop_found();
    assert!(matches!(found, Err(ServerError::NotOurs(_))), "{found:?}");
    assert!(runs(id(&started)));
    // Back in its place, it is ours again.
    std::fs::rename(&keep, dir.bin()).unwrap();
    assert_eq!(dir.server().stop_found(), Ok(StopFound::Stopped));
    wait_gone(id(&started));
}

/// A busy server's sockets read as a dead one's: the start record is what refuses.
#[test]
fn a_busy_server_is_never_started_over() {
    let dir = Dir::new("");
    let server = dir.server();
    let started = server.ensure().unwrap();
    server.stop().unwrap();
    wait_gone(id(&started));
    dir.switch("busy one-socket");
    let mut child = Command::new(dir.bin())
        .arg("server")
        .env_clear()
        .env("HERDR_SOCKET_PATH", &server.home().sockets().api)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let busy = ProcessId {
        pid: child.id(),
        start_time: RealServerOps.process(child.id()).unwrap().start_time,
    };
    std::fs::write(start_record::path(&dir.home()), start_record::text(busy)).unwrap();
    let api = &server.home().endpoints()[0];
    let until = Instant::now() + Duration::from_secs(10);
    // A live listener, and yet refused every time.
    while !server.home().sockets().api.exists()
        || RealServerOps.endpoint_probe(api) != EndpointProbe::Absent
    {
        assert!(Instant::now() < until, "the queue never filled");
    }
    let says = format!(
        "a terminal server (process {}) may still be running but doesn't answer",
        busy.pid
    );
    assert_eq!(
        server.ensure(),
        Err(ServerError::NotOurs(says.clone())),
        "never a second server"
    );
    assert_eq!(dir.server().stop_found(), Err(ServerError::NotOurs(says)));
    assert!(runs(busy));
    // Our own child, not reaped.
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(dir.server().stop_found(), Ok(StopFound::NothingRan));
}

#[test]
fn a_start_that_never_gets_ready_ends_its_own_child() {
    for switches in ["one-socket", "wrong-status"] {
        let dir = Dir::new(switches);
        let server = dir.server();
        assert!(server.ensure().is_err(), "{switches}");
        assert!(!start_record::path(&dir.home()).exists());
        let api = &server.home().endpoints()[0];
        assert_eq!(RealServerOps.endpoint_probe(api), EndpointProbe::Absent);
    }
}

#[test]
fn a_kill_on_close_server_ends_with_a_launcher_that_crashes() {
    let dir = Dir::new("");
    let (word, server) = said(launcher(&dir, "group").output().unwrap());
    assert_eq!(word, "started");
    wait_gone(server.unwrap());
}

#[test]
fn a_kill_on_close_server_is_stopped_with_its_group_and_never_adopts() {
    let dir = Dir::new("");
    let server = server_of(&dir.bin(), &dir.home(), ServerLife::KillOnClose);
    let started = server.ensure().unwrap();
    let second = server_of(&dir.bin(), &dir.home(), ServerLife::KillOnClose);
    assert_eq!(second.ensure(), Err(ServerError::AlreadyRunning));
    assert!(runs(id(&started)));
    server.stop().unwrap();
    wait_gone(id(&started));
}

#[test]
fn a_folder_others_can_write_in_is_refused() {
    let dir = Dir::new("");
    std::fs::create_dir(dir.home()).unwrap();
    std::fs::set_permissions(dir.home(), PermissionsExt::from_mode(0o777)).unwrap();
    match dir.server().ensure() {
        Err(ServerError::Refused(m)) => assert_eq!(
            m,
            format!("{} must be yours alone (chmod 700)", dir.home().display())
        ),
        r => panic!("{r:?}"),
    }
    assert!(!dir.home().join("logs").exists(), "nothing was started");
}

/// The exit code of the installer's stop on the home in `dir`, with the helper at `bin`.
fn installers_stop(dir: &Dir, bin: &Path) -> i32 {
    let vars: Vec<(OsString, OsString)> = vec![("HOME".into(), dir.path().into())];
    let settings = ServerSettings {
        life: ServerLife::Detached,
        ..ServerSettings::for_tests(bin.into(), dir.home())
    };
    keitora_live::server::installed::stop_on(
        &keitora_live::server::platform::MacRules,
        settings,
        &vars,
        Some(Arc::new(RealServerOps)),
    )
}

#[test]
fn the_installers_stop_says_whether_anything_is_left_running() {
    let dir = Dir::new("");
    let bin = dir.bin();
    assert_eq!(installers_stop(&dir, &bin), 0, "nothing runs");
    let gone = dir.path().join("none").join("keitora-herdr");
    assert_eq!(
        installers_stop(&dir, &gone),
        0,
        "nothing runs, and no helper"
    );

    let started = dir.server().ensure().unwrap();
    let other = dir.path().join("app2").join("keitora-herdr");
    std::fs::create_dir(other.parent().unwrap()).unwrap();
    std::fs::copy(FAKE, &other).unwrap();
    assert_eq!(installers_stop(&dir, &other), 1, "another helper's server");
    assert_eq!(installers_stop(&dir, &gone), 1, "no helper to name it");
    assert!(runs(id(&started)));

    // Its helper is deleted under it.
    let kept = dir.path().join("kept");
    std::fs::rename(&bin, &kept).unwrap();
    assert_eq!(installers_stop(&dir, &bin), 1, "deleted");
    assert!(runs(id(&started)));
    std::fs::rename(&kept, &bin).unwrap();

    assert_eq!(installers_stop(&dir, &bin), 0, "stopped");
    wait_gone(id(&started));

    // A crash leaves socket files and the record behind: nothing runs.
    let started = dir.server().ensure().unwrap();
    end(id(&started), &bin);
    wait_gone(id(&started));
    assert!(dir.home().join("k.sock").exists());
    assert_eq!(installers_stop(&dir, &bin), 0, "only leftovers");
}

/// The stop asks the server through its helper. One that can't be run any more leaves a
/// server found, but not stopped.
#[test]
fn a_server_whose_helper_may_no_longer_run_is_reported_as_not_stopped() {
    let dir = Dir::new("");
    let started = dir.server().ensure().unwrap();
    std::fs::set_permissions(dir.bin(), PermissionsExt::from_mode(0o644)).unwrap();
    assert_eq!(installers_stop(&dir, &dir.bin()), 1);
    assert!(runs(id(&started)));
    std::fs::set_permissions(dir.bin(), PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(installers_stop(&dir, &dir.bin()), 0);
    wait_gone(id(&started));
}
