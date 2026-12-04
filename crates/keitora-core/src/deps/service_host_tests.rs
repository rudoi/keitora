//! The service over a host with no herdr server, as the app runs it: installs need
//! an installer, a pin answers at once, the host's view shows in the snapshot, and the
//! events leave through the sink by name.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::fakes::{FakeFs, FakeProc};
use super::floor::{FloorSlot, FloorState};
use super::host_fakes::{herdr_file, release_installer, FakeDepsHost, MemHerdrConfig};
use super::manifest::{Net, NetError, Platform};
use super::service::RunState;
use super::*;
use crate::agent_updates::fakes::{FakeProber, Recorder};
use crate::emit::EmitSink;

struct Rig {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    host: Arc<FakeDepsHost>,
    /// The pin, in memory; holds a read only when armed.
    cfg: Arc<GatedHerdrConfig>,
    events: Arc<Recorder>,
    svc: DepsService,
}

fn rig(installer: Option<Installer>) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let host = Arc::new(FakeDepsHost::default());
    let cfg = Arc::new(GatedHerdrConfig::default());
    let events = Arc::new(Recorder::default());
    let svc = DepsService::new(parts(
        &dir,
        host.clone(),
        installer,
        events.clone(),
        Box::new(cfg.clone()),
    ));
    Rig {
        _tmp: tmp,
        dir,
        host,
        cfg,
        events,
        svc,
    }
}

/// The service's parts over a sandbox at `dir`.
fn parts(
    dir: &std::path::Path,
    host: Arc<FakeDepsHost>,
    installer: Option<Installer>,
    sink: Arc<dyn EmitSink>,
    config: Box<dyn HerdrConfig>,
) -> DepsParts {
    let home = dir.join("user");
    let khome = dir.join("keitora");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&khome).unwrap();
    DepsParts {
        host,
        floor: Arc::new(FloorSlot::new()),
        probe_proc: Box::new(FakeProc::version("herdr 0.9.6\n")),
        read_fs: Box::new(FakeFs::default()),
        installer,
        sink,
        platform: Some(Platform::MacosAarch64),
        ctx: DepsContext {
            keitora_home: khome,
            home: Some(home),
            env: Vec::new(),
            release_build: false,
            app_version: "0.5.0".into(),
            config,
            prober: Box::new(FakeProber::default()),
        },
    }
}

/// The last `deps://status` event, decoded.
fn last_status(events: &Recorder) -> Option<DepsSnapshot> {
    events
        .named(STATUS_EVENT)
        .last()
        .map(|v| serde_json::from_value(v.clone()).unwrap())
}

/// The manual route is refused in its own words, installer or not.
#[test]
fn the_manual_tier_is_refused_without_an_installer_too() {
    let r = rig(None);
    assert!(matches!(
        r.svc.start_install(Some(Tier::Manual), false),
        Err(InstallError::Refused(_))
    ));
}

#[test]
fn without_an_installer_an_install_is_unavailable_and_nothing_runs() {
    let r = rig(None);
    assert_eq!(
        r.svc.start_install(None, false),
        Err(InstallError::Unavailable)
    );
    assert_eq!(
        r.svc.start_install(Some(Tier::Direct), true),
        Err(InstallError::Unavailable)
    );
    assert_eq!(r.svc.snapshot().run, RunState::Idle);
    assert!(r.events.named(PROGRESS_EVENT).is_empty());
    assert!(r.events.named(STATUS_EVENT).is_empty());
}

/// With no server, a pin restarts nothing live: the host's restart answers at once, the
/// pin reads back, and the floor stays unknown (nothing judged a server).
#[test]
fn a_pin_with_no_server_answers_ok_and_reads_back() {
    let r = rig(None);
    let herdr = herdr_file(&r.dir);
    let snap = r.svc.set_herdr_bin(Some(herdr.clone())).unwrap();
    assert_eq!(snap.pinned_bin, Some(herdr.display().to_string()));
    assert_eq!(snap.floor, FloorState::Unknown);
    assert_eq!(r.host.restarts.load(Ordering::SeqCst), 1);
    assert_eq!(last_status(&r.events).unwrap().pinned_bin, snap.pinned_bin);
    assert_eq!(r.svc.set_herdr_bin(None).unwrap().pinned_bin, None);
}

/// A quiet refresh reads the pin into the snapshot and tells nobody.
#[test]
fn a_refresh_reads_the_pin_quietly() {
    let r = rig(None);
    let herdr = herdr_file(&r.dir);
    r.svc.set_herdr_bin(Some(herdr.clone())).unwrap();
    let told = r.events.named(STATUS_EVENT).len();
    r.svc.refresh();
    assert_eq!(r.events.named(STATUS_EVENT).len(), told);
    assert_eq!(
        r.svc.snapshot().pinned_bin,
        Some(herdr.display().to_string())
    );
}

#[test]
fn the_snapshot_shows_the_hosts_view() {
    let r = rig(None);
    r.host.missing.store(true, Ordering::SeqCst);
    r.host.live.store(3, Ordering::SeqCst);
    let snap = r.svc.snapshot();
    assert!(!snap.herdr_installed);
    assert_eq!(snap.live_sessions, 3);
    r.host.missing.store(false, Ordering::SeqCst);
    assert!(r.svc.recheck().herdr_installed);
}

/// A fresh install over a fake installer with no server: progress, then a status that
/// ends the run done with nothing pending, the new herdr pinned.
#[test]
fn a_fake_install_with_no_server_ends_done_and_pins_it() {
    let r = rig(Some(release_installer()));
    r.svc.start_install(None, false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let snap = loop {
        let snap = r.svc.snapshot();
        if !matches!(snap.run, RunState::Running { .. }) {
            break snap;
        }
        assert!(Instant::now() < deadline, "the install never finished");
        std::thread::sleep(Duration::from_millis(20));
    };
    match &snap.run {
        RunState::Done {
            restart_pending, ..
        } => assert!(!restart_pending),
        other => panic!("{other:?}"),
    }
    assert!(snap.pinned_bin.is_some());
    assert_eq!(last_status(&r.events).unwrap().pinned_bin, snap.pinned_bin);
    assert!(!r.events.named(PROGRESS_EVENT).is_empty());
    assert!(matches!(
        last_status(&r.events).unwrap().run,
        RunState::Done { .. }
    ));
}

/// Reads the service's snapshot as the run's terminal progress event leaves: the moment a
/// host's UI learns the run ended. (Sinks must not call back into the service; a snapshot
/// emits nothing and takes no emit lock, so this read is safe.)
struct ProbeAtDone {
    svc: std::sync::OnceLock<std::sync::Weak<DepsService>>,
    seen: std::sync::Mutex<Vec<(RunState, Option<String>)>>,
}

impl EmitSink for ProbeAtDone {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if event != PROGRESS_EVENT || payload["stage"] != "done" {
            return;
        }
        let Some(svc) = self.svc.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        let snap = svc.snapshot();
        self.seen.lock().unwrap().push((snap.run, snap.pinned_bin));
    }
}

/// A finished install is never seen done without its pin: whoever reads the snapshot
/// once the run says done also sees the new herdr pinned.
#[test]
fn a_finished_install_is_never_seen_done_without_its_pin() {
    let tmp = tempfile::tempdir().unwrap();
    let probe = Arc::new(ProbeAtDone {
        svc: std::sync::OnceLock::new(),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let svc = Arc::new(DepsService::new(parts(
        tmp.path(),
        Arc::new(FakeDepsHost::default()),
        Some(release_installer()),
        probe.clone(),
        Box::new(MemHerdrConfig::default()),
    )));
    assert!(probe.svc.set(Arc::downgrade(&svc)).is_ok());
    svc.start_install(None, false).unwrap();
    assert!(svc.wait_idle(Duration::from_secs(20)), "the install ended");
    let seen = probe.seen.lock().unwrap();
    assert_eq!(
        seen.len(),
        1,
        "probed once, at the terminal event: {seen:?}"
    );
    let (run, pinned) = &seen[0];
    assert!(matches!(run, RunState::Done { .. }), "{run:?}");
    assert!(
        pinned.is_some(),
        "done, but the pin isn't in the snapshot yet"
    );
}

/// Waiting for idle returns once the install thread has ended, its run no longer
/// running; with nothing started it is idle at once.
#[test]
fn waiting_for_idle_returns_once_the_install_thread_ends() {
    let r = rig(Some(release_installer()));
    assert!(r.svc.wait_idle(Duration::ZERO), "nothing started yet");
    r.svc.start_install(None, false).unwrap();
    assert!(
        r.svc.wait_idle(Duration::from_secs(20)),
        "the install thread ended"
    );
    assert!(!matches!(r.svc.snapshot().run, RunState::Running { .. }));
}

/// A network that holds every request until released.
struct HeldNet(std::sync::Mutex<std::sync::mpsc::Receiver<()>>);

impl Net for HeldNet {
    fn get_text(&self, _url: &str) -> Result<String, NetError> {
        let _ = self.0.lock().unwrap().recv();
        Err(NetError::Offline)
    }
    fn download(
        &self,
        _url: &str,
        _dest: &std::path::Path,
        _on_bytes: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), NetError> {
        Err(NetError::Offline)
    }
}

/// A run still going when the limit passes is reported, not waited out.
#[test]
fn waiting_for_idle_gives_up_at_its_limit_on_a_run_still_going() {
    let (release, held) = std::sync::mpsc::channel();
    let r = rig(Some(Installer {
        net: Box::new(HeldNet(std::sync::Mutex::new(held))),
        proc_: Box::new(FakeProc::version("herdr 0.9.6\n")),
        fs: Box::new(FakeFs::default()),
    }));
    r.svc.start_install(Some(Tier::Direct), false).unwrap();
    assert!(
        !r.svc.wait_idle(Duration::from_millis(100)),
        "the run is held"
    );
    release.send(()).unwrap();
    assert!(
        r.svc.wait_idle(Duration::from_secs(20)),
        "released, it ends"
    );
}

#[test]
fn an_install_error_reads_as_the_desktop_apps_words() {
    assert_eq!(
        InstallError::Refused("brew upgrade herdr".into()).to_string(),
        "brew upgrade herdr"
    );
    assert!(InstallError::Unavailable
        .to_string()
        .contains("not available"));
}

// ── Machine reads in the order they started ──

/// A pin in memory whose `pinned()` can be held once, on its Nth call after arming:
/// it takes the value, says it is parked, waits to be released, then returns the value.
/// `current_exe` reads the inner config, never the gate.
#[derive(Default)]
struct GatedHerdrConfig {
    inner: MemHerdrConfig,
    gate: std::sync::Mutex<Option<Gate>>,
}

struct Gate {
    calls_left: usize,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

/// The test's end of an armed gate.
struct Held {
    entered: std::sync::mpsc::Receiver<()>,
    release: std::sync::mpsc::Sender<()>,
}

impl Held {
    /// Wait until the held read is parked; fails (rather than hangs) when it never is.
    fn wait_parked(&self) {
        self.entered
            .recv_timeout(Duration::from_secs(20))
            .expect("the read never reached the gate");
    }
}

impl GatedHerdrConfig {
    fn arm(&self, nth_call: usize) -> Held {
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        *self.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(Gate {
            calls_left: nth_call,
            entered: entered_tx,
            release: release_rx,
        });
        Held { entered, release }
    }

    fn pin(&self, path: &std::path::Path) {
        self.inner.set_pinned(Some(path.to_path_buf())).unwrap();
    }
}

impl HerdrConfig for GatedHerdrConfig {
    fn pinned(&self) -> Option<PathBuf> {
        let value = self.inner.pinned();
        let fired = {
            let mut gate = self.gate.lock().unwrap_or_else(|e| e.into_inner());
            match gate.as_mut() {
                Some(g) if g.calls_left > 1 => {
                    g.calls_left -= 1;
                    None
                }
                Some(_) => gate.take(),
                None => None,
            }
        };
        if let Some(g) = fired {
            let _ = g.entered.send(());
            let _ = g.release.recv();
        }
        value
    }
    fn set_pinned(&self, path: Option<PathBuf>) -> Result<(), String> {
        self.inner.set_pinned(path)
    }
    fn current_exe(&self) -> Option<PathBuf> {
        self.inner.current_exe()
    }
}

/// A recheck on its own thread, parked at the gate armed for `nth_call`.
fn park_recheck(r: &Rig, nth_call: usize) -> (Held, std::thread::JoinHandle<DepsSnapshot>) {
    let held = r.cfg.arm(nth_call);
    let svc = r.svc.clone();
    let read = std::thread::spawn(move || svc.recheck());
    held.wait_parked();
    (held, read)
}

/// Two herdr paths under the rig's sandbox, the first one pinned.
fn pin_a_of_two(r: &Rig) -> (PathBuf, PathBuf) {
    let (a, b) = (r.dir.join("a").join("herdr"), r.dir.join("b").join("herdr"));
    r.cfg.pin(&a);
    (a, b)
}

/// A read that started before the pin moved never overwrites the read of the new pin,
/// however late it finishes.
#[test]
fn a_read_that_started_earlier_never_overwrites_a_newer_pin() {
    let r = rig(None);
    let (_, b) = pin_a_of_two(&r);
    // Held at its consistency check, so it is a whole read of `a`.
    let (held, stale) = park_recheck(&r, 2);
    r.cfg.pin(&b);
    r.svc.refresh();
    held.release.send(()).unwrap();
    let returned = stale.join().unwrap();
    let want = Some(b.display().to_string());
    assert_eq!(r.svc.snapshot().pinned_bin, want, "the newer read stands");
    assert_eq!(
        returned.pinned_bin, want,
        "the late read reports what stands"
    );
    assert_eq!(last_status(&r.events).unwrap().pinned_bin, want);
}

/// A read that saw the pin move while it ran is never stored half old, half new.
#[test]
fn a_read_never_stores_two_pins_at_once() {
    let r = rig(None);
    let (_, b) = pin_a_of_two(&r);
    // Held right after it read `a`; the pin then moves with no other read.
    let (held, read) = park_recheck(&r, 1);
    r.cfg.pin(&b);
    held.release.send(()).unwrap();
    let snap = read.join().unwrap();
    let machine = r.svc.machine_for_tests();
    assert_eq!(machine.pinned.as_deref(), Some(b.as_path()));
    assert_eq!(machine.current.as_deref(), Some(b.as_path()));
    assert_eq!(snap.pinned_bin, Some(b.display().to_string()));
}

/// A check that started before an install pinned never brings back the old pin once
/// the install is done.
#[test]
fn a_check_that_started_before_an_install_never_undoes_its_pin() {
    let r = rig(Some(release_installer()));
    let (held, stale) = park_recheck(&r, 2);
    r.svc.start_install(None, false).unwrap();
    assert!(
        r.svc.wait_idle(Duration::from_secs(20)),
        "the install ended"
    );
    let pinned = r.svc.snapshot().pinned_bin;
    assert!(pinned.is_some(), "the install pinned");
    assert!(matches!(r.svc.snapshot().run, RunState::Done { .. }));
    held.release.send(()).unwrap();
    let returned = stale.join().unwrap();
    assert_eq!(
        r.svc.snapshot().pinned_bin,
        pinned,
        "the old read was dropped"
    );
    assert_eq!(returned.pinned_bin, pinned);
    assert_eq!(last_status(&r.events).unwrap().pinned_bin, pinned);
}
