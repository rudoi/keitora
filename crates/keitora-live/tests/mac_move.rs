//! The move against a real herdr server this test starts itself, standing in for the old
//! app's: in a short temp folder, from an environment built from scratch, stopped by the
//! move's own `server stop` and by nothing else (a server still running at the end is ended
//! through this test's own child handle).
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr`, and skips with a
//! note otherwise. It reads no process but the one it started and those under it.
#![cfg(target_os = "macos")]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::herdr_bin;
use keitora_live::migrate::client::RealCli;
use keitora_live::migrate::driver::{Ask, Move, NewSide, Parts, RestartAnswer};
use keitora_live::migrate::files::Disk;
use keitora_live::migrate::journal::{JournalFile, SavedSession, SessionResult, State};
use keitora_live::migrate::mac::{MacOldApp, MacProcs, MacSockets, SystemClock};
use keitora_live::migrate::machine::Outcome;
use keitora_live::migrate::matching::{Lane, Plan};
use keitora_live::server::isolation::SocketPaths;

struct NoAsk;

impl Ask for NoAsk {
    fn old_app_open(&self) -> bool {
        panic!("asked about the old app")
    }
    fn unmatched(&self, _: &Plan) -> bool {
        panic!("asked about unmatched panes")
    }
    fn restart_old(&self, _: usize) -> RestartAnswer {
        panic!("asked to restart")
    }
    fn process_left(&self, what: &str) -> bool {
        panic!("a process was left: {what}")
    }
    fn working(&self) {}
}

/// A new app with no worktrees and nothing written.
struct Empty(PathBuf);

impl NewSide for Empty {
    fn server_ready(&self) -> bool {
        true
    }
    fn server_pids(&self) -> Vec<u32> {
        Vec::new()
    }
    fn lanes(&self) -> Result<Vec<Lane>, String> {
        Ok(Vec::new())
    }
    fn cleared(&self) -> BTreeSet<(String, String, String)> {
        BTreeSet::new()
    }
    fn sessions_file(&self) -> PathBuf {
        self.0.join("sessions.json")
    }
    fn copy_resume(&self, to: &Path) -> Result<(), String> {
        #[allow(clippy::disallowed_methods)] // a test's own DB in a temp folder
        let db = keitora_tasks::LocalStore::open(&self.0.join("new.db").to_string_lossy())
            .map_err(|e| e.to_string())?;
        db.copy_into(to).map_err(|e| e.to_string())
    }
    fn fingerprints(&self, _: &[SavedSession]) -> BTreeMap<String, String> {
        BTreeMap::new()
    }
    fn write(&self, _: &[SavedSession], _: &BTreeMap<String, String>) -> Result<(), String> {
        Ok(())
    }
    fn results(&self, _: &[SavedSession]) -> BTreeMap<String, SessionResult> {
        BTreeMap::new()
    }
}

/// The stand-in, ended by its handle if it outlives the test.
struct StandIn(Child);

impl Drop for StandIn {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

#[test]
fn the_move_stops_a_real_old_server_with_its_own_stop() {
    let Some(bin) = herdr_bin() else { return };
    let tmp = tempfile::Builder::new()
        .prefix("km-")
        .tempdir_in("/private/tmp")
        .unwrap();
    std::fs::set_permissions(tmp.path(), PermissionsExt::from_mode(0o700)).unwrap();
    let root = tmp.path();
    let (kh, home, data) = (root.join("kh"), root.join("home"), root.join("data"));
    let exe = root.join("bin/herdr");
    for d in [&kh, &home, &data, &root.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::copy(&bin, &exe).unwrap();
    let paths = SocketPaths::live(&kh);
    let config = kh.join("herdr/config");
    let vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("HOME".into(), home.clone().into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("TMPDIR".into(), root.into()),
    ];
    let log = std::fs::File::create(root.join("server.log")).unwrap();
    let child = Command::new(&exe)
        .arg("server")
        .env_clear()
        .envs(vars.iter().cloned())
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_STATE_HOME", kh.join("herdr/state"))
        .env("HERDR_CONFIG_PATH", config.join("herdr/config.toml"))
        .env("HERDR_SOCKET_PATH", &paths.api)
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut stand_in = StandIn(child);
    let pid = stand_in.0.id();
    let until = Instant::now() + Duration::from_secs(20);
    while !(paths.api.exists() && paths.client.exists()) {
        assert!(Instant::now() < until, "the stand-in never served");
        std::thread::sleep(Duration::from_millis(50));
    }
    let parts = Parts {
        data: data.clone(),
        old_herdr: kh.join("herdr"),
        files: Box::new(Disk),
        old_app: Box::new(MacOldApp {
            bundle_running: Box::new(|| false),
            named_running: Box::new(|| false),
            data_free: Box::new(|| true),
        }),
        sockets: Box::new(MacSockets {
            paths: paths.clone(),
        }),
        procs: Box::new(MacProcs),
        cli: Box::new(RealCli {
            keitora_home: kh.clone(),
            vars,
            login_path: None,
        }),
        clock: Box::new(SystemClock),
        new: Box::new(Empty(data.clone())),
        ask: Box::new(NoAsk),
        hold: None,
    };
    let report = Move::new(parts).run().unwrap();
    let server_log = std::fs::read_to_string(root.join("server.log")).unwrap_or_default();
    assert_eq!(report.outcome, Outcome::Done, "{server_log}");
    let until = Instant::now() + Duration::from_secs(10);
    while stand_in.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "the stand-in {pid} still runs");
        std::thread::sleep(Duration::from_millis(50));
    }
    let journal = JournalFile::in_data(&data).load(&Disk).unwrap().unwrap();
    assert_eq!(journal.state, State::Done);
    assert_eq!(journal.server.as_ref().map(|s| s.pid), Some(pid));
    let backup = data.join("migration-backup").join(journal.backup.unwrap());
    assert!(backup.join("panes.json").is_file());
}
