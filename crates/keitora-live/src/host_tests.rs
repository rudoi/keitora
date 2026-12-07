use super::*;
use crate::sessions::fake::FakeHost;

/// What every session host does, whichever server is behind it: down until it starts, its
/// own panes created, listed, typed into, read and closed, any other pane refused, and a
/// stop that is never told as an exit. `lane` is a folder the host may open a pane in, and
/// `env` the variables every pane carries.
fn keep_the_host_contract<H: SessionHost + PaneIo>(
    name: &str,
    host: &H,
    lane: &Path,
    env: &[(String, OsString)],
) {
    assert!(
        matches!(host.status(), Err(HostError::Down(_))),
        "{name}: down before its start"
    );
    let up = host
        .start()
        .unwrap_or_else(|e| panic!("{name}: start: {e}"));
    assert!(up.running && up.pid.is_some(), "{name}: {up:?}");
    assert!(host.status().unwrap().running, "{name}: up after its start");
    let exits = host.exited().expect("a host tells its server's exit");

    let pane = host
        .create(lane, env, None)
        .unwrap_or_else(|e| panic!("{name}: create: {e}"));
    assert!(
        host.list().unwrap().contains(&pane),
        "{name}: lists its pane"
    );
    host.send_text(&pane, "echo hi")
        .unwrap_or_else(|e| panic!("{name}: send-text: {e}"));
    host.send_keys(&pane, PaneKey::Enter)
        .unwrap_or_else(|e| panic!("{name}: send-keys: {e}"));
    host.read(&pane, 5)
        .unwrap_or_else(|e| panic!("{name}: read: {e}"));

    let other = HostPane {
        pane_id: "p999".into(),
        terminal_id: "t999".into(),
    };
    assert!(
        matches!(host.send_text(&other, "x"), Err(HostError::Refused(_))),
        "{name}: types only into its own panes"
    );
    assert!(
        matches!(host.read(&other, 5), Err(HostError::Refused(_))),
        "{name}: reads only its own panes"
    );

    host.close(&pane)
        .unwrap_or_else(|e| panic!("{name}: close: {e}"));
    assert!(
        !host.list().unwrap().contains(&pane),
        "{name}: a closed pane is gone"
    );

    host.stop().unwrap_or_else(|e| panic!("{name}: stop: {e}"));
    assert!(
        !matches!(host.status(), Ok(HostStatus { running: true, .. })),
        "{name}: not running after its stop"
    );
    assert!(exits.try_recv().is_err(), "{name}: a stop is not an exit");
}

/// The test host keeps the contract.
fn the_fake_host_keeps_the_contract() {
    keep_the_host_contract(
        "fake",
        &FakeHost::default(),
        Path::new(r"D:\scratch\proj"),
        &[("KEITORA_PANE".into(), "1".into())],
    );
}

/// The home's own host (over the server on a fake OS) and the test host keep the same
/// contract.
#[cfg(windows)]
#[test]
fn sessions_host_contract() {
    let fake = crate::server::lifecycle::tests::fake_server();
    let host = LiveHost::new(fake.server);
    keep_the_host_contract("live", &host, &fake.lane, &fake.pane_env);
    the_fake_host_keeps_the_contract();
}

/// The same, over the server with a Mac's rules (a fake system, so on every Unix).
#[cfg(unix)]
#[test]
fn sessions_host_contract() {
    let (server, lane, env) = crate::server::lifecycle::mac_tests::fake_server();
    keep_the_host_contract("live", &LiveHost::new(server), &lane, &env);
    the_fake_host_keeps_the_contract();
}

/// The build the host's running server runs by its launch record (`record`: the record's
/// text, none: no record; unless `alive`, the server ended), over the fake's server.
fn running_build_with(record: Option<&str>, alive: bool) -> Option<String> {
    #[cfg(windows)]
    {
        let fake = crate::server::lifecycle::tests::running_with_launch(record, alive);
        LiveHost::new(fake.server).running_build()
    }
    #[cfg(unix)]
    {
        LiveHost::new(crate::server::lifecycle::mac_tests::running_with_launch(
            record, alive,
        ))
        .running_build()
    }
}

#[cfg(unix)]
use crate::server::lifecycle::mac_tests::RUNNING;
#[cfg(windows)]
use crate::server::lifecycle::tests::RUNNING;

use crate::server::lifecycle::test_support::FP as RUNNING_FP;

/// The record of a launch of `id` with `fingerprint`.
fn launch_text(id: crate::server::isolation::ProcessId, fingerprint: Option<&str>) -> String {
    let inputs = Some("a".repeat(64));
    crate::server::lifecycle::test_support::launch_text(id, fingerprint, inputs)
}

/// A launch record that names the live server gives its build, whoever started it.
#[test]
fn running_build_reads_the_launch_record_of_a_live_server() {
    let record = launch_text(RUNNING, Some(RUNNING_FP));
    assert_eq!(
        running_build_with(Some(&record), true).as_deref(),
        Some(RUNNING_FP)
    );
}

/// Anything else says nothing about the running build: no record, one with no fingerprint
/// (a dev or pinned build's), one that can't be read, one of another process (another PID,
/// or the same PID started at another time) and one of a server that ended.
#[test]
fn running_build_ignores_a_record_of_another_or_a_dead_process() {
    use crate::server::isolation::ProcessId;
    let reused = ProcessId {
        start_time: RUNNING.start_time + 1,
        ..RUNNING
    };
    let other = ProcessId {
        pid: RUNNING.pid + 1,
        ..RUNNING
    };
    let cases = [
        ("no record", None, true),
        ("no fingerprint", Some(launch_text(RUNNING, None)), true),
        ("unreadable", Some("not a launch record".to_string()), true),
        (
            "a reused pid",
            Some(launch_text(reused, Some(RUNNING_FP))),
            true,
        ),
        (
            "another pid",
            Some(launch_text(other, Some(RUNNING_FP))),
            true,
        ),
        ("ended", Some(launch_text(RUNNING, Some(RUNNING_FP))), false),
    ];
    for (what, record, alive) in cases {
        assert_eq!(running_build_with(record.as_deref(), alive), None, "{what}");
    }
}

/// A start that adopts a server started with other inputs says so in its status; one with
/// the same inputs, a fresh start and a status read never do.
#[test]
fn the_status_of_a_start_carries_restart_advised() {
    for drifted in [false, true] {
        #[cfg(windows)]
        let fake = crate::server::lifecycle::tests::adopting_server(drifted);
        #[cfg(windows)]
        let host = LiveHost::new(fake.server);
        #[cfg(unix)]
        let host = LiveHost::new(crate::server::lifecycle::mac_tests::adopting_server(
            drifted,
        ));
        let up = host.start().unwrap();
        assert_eq!(up.how, HostStart::Adopted, "{drifted}");
        assert_eq!(up.restart_advised, drifted, "{up:?}");
        assert!(!host.status().unwrap().restart_advised, "{drifted}");
    }
    #[cfg(windows)]
    let fake = crate::server::lifecycle::tests::fake_server();
    #[cfg(windows)]
    let host = LiveHost::new(fake.server);
    #[cfg(unix)]
    let host = LiveHost::new(crate::server::lifecycle::mac_tests::fake_server().0);
    let up = host.start().unwrap();
    assert_eq!(up.how, HostStart::Started);
    assert!(!up.restart_advised);
}

/// Where no server runs, no server host is built: without one a home has no sessions and
/// so no live flows, which is what keeps them off such a system.
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn no_server_host_is_built_where_no_server_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let sb = keitora_test_home::TestHome::create(
        &tmp.path().join("home"),
        &keitora_surfaces::contract::World::standard(),
    )
    .unwrap();
    let settings = sb.run_settings().unwrap();
    let lanes = crate::ServerLanes {
        lanes: Vec::new(),
        pane_vars: Vec::new(),
        herdr_home: tmp.path().join("herdr"),
        herdr_pin: None,
        login_tools: None,
    };
    let refused = home_host(&lanes, None, &[], &settings, None).err();
    assert!(refused.is_some_and(|why| why.contains("Windows and macOS")));
}

#[test]
fn server_errors_map_to_refusals_down_and_failures() {
    use crate::server::herdr::HerdrError;
    let refused = [
        ServerError::NotOurs("the pipe is served by 9".into()),
        ServerError::Refused("outside the lanes".into()),
        ServerError::AlreadyRunning,
    ];
    for e in refused {
        assert!(matches!(host_error(e), HostError::Refused(_)));
    }
    match host_error(ServerError::NotOurs("served by 9".into())) {
        HostError::Refused(m) => assert!(m.contains("not this home's server"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        host_error(ServerError::Down("gone".into())),
        HostError::Down(_)
    ));
    assert!(matches!(
        host_error(ServerError::Herdr(HerdrError::Refused("x".into()))),
        HostError::Failed(_)
    ));
    // As the backend reads them: a refusal and a down server are unavailable.
    let e: keitora_surfaces::BackendError = host_error(ServerError::NotOurs("x".into())).into();
    assert!(matches!(e, keitora_surfaces::BackendError::Unavailable(_)));
}

/// A home's server stays clear of every real home but the run's own data folder, which
/// holds it.
#[test]
fn the_server_is_kept_clear_of_every_real_home_but_its_own_data_folder() {
    let data = PathBuf::from(r"C:\Users\x\AppData\Local\com.keitora.dispatch");
    let other = PathBuf::from(r"C:\Users\x\.keitora");
    assert_eq!(
        clear_of(vec![other.clone(), data.clone()], &data),
        vec![other.clone()]
    );
    let given = PathBuf::from(r"D:\scratch\th\data");
    assert_eq!(
        clear_of(vec![other.clone(), data.clone()], &given),
        vec![other, data]
    );
}

#[test]
fn a_slow_stop_is_left_to_finish_on_its_own_thread() {
    // A stop that is quick reports at once.
    assert_eq!(
        wait_for_stop(|| Ok(()), Duration::from_secs(5)),
        StopOutcome::Stopped
    );
    assert_eq!(
        wait_for_stop(
            || Err(ServerError::Down("x".into())),
            Duration::from_secs(5)
        ),
        StopOutcome::Failed(ServerError::Down("x".into()).to_string())
    );
    // A stop slower than the wait is left to finish on its own thread.
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let at = std::time::Instant::now();
    let outcome = wait_for_stop(
        move || {
            let _ = rx.recv();
            Ok(())
        },
        Duration::from_millis(20),
    );
    assert!(at.elapsed() < Duration::from_secs(2));
    assert_eq!(outcome, StopOutcome::Stopping);
    let _ = tx.send(());
}

mod on_a_fake_os {
    use super::*;
    use crate::server::herdr::{HerdrError, RawOutput};
    use crate::server::isolation::{
        EndpointProbe, IsolationError, Peer, ProcessFacts, ServerProcess,
    };
    use crate::server::lifecycle::{LiveGate, LiveShellSpec, ServerHome};
    use crate::server::{live_fakes, ServerOps};
    use std::io;
    use std::process::Command;
    use std::sync::atomic::AtomicUsize;

    #[cfg(not(windows))]
    const BIN: &str = "/opt/keitora-test/keitora-herdr";
    #[cfg(not(windows))]
    const AGENT: &str = "/opt/tools/claude";
    #[cfg(not(windows))]
    const LIVE_HOME: &str = "/Users/x/.keitora";
    #[cfg(not(windows))]
    const VARS: [(&str, &str); 2] = [("HOME", "/Users/x"), ("SHELL", "/bin/sh")];
    #[cfg(windows)]
    const AGENT: &str = r"C:\Windows\System32\cmd.exe";
    #[cfg(windows)]
    const LIVE_HOME: &str = r"C:\Users\x\.keitora";
    #[cfg(windows)]
    const VARS: [(&str, &str); 2] = [
        ("USERPROFILE", r"C:\Users\x"),
        ("SystemRoot", r"C:\Windows"),
    ];
    #[cfg(windows)]
    const BIN: &str = r"C:\Program Files\Keitora\herdr\keitora-herdr.exe";

    /// Ops that count every OS call; the server is never started through them.
    #[derive(Default)]
    struct Counting(AtomicUsize);

    impl Counting {
        fn hit(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl ServerOps for Counting {
        fn endpoint_probe(&self, _: &str) -> EndpointProbe {
            self.hit();
            EndpointProbe::Present
        }
        fn endpoint_peer(&self, _: &str) -> Option<Peer> {
            self.hit();
            None
        }
        fn process(&self, _: u32) -> Option<ProcessFacts> {
            self.hit();
            None
        }
        fn read_file(&self, _: &Path) -> io::Result<String> {
            self.hit();
            Err(io::ErrorKind::NotFound.into())
        }
        fn write_file(&self, _: &Path, _: &str) -> io::Result<()> {
            self.hit();
            Ok(())
        }
        fn create_dir_all(&self, _: &Path) -> io::Result<()> {
            self.hit();
            Ok(())
        }
        fn remove(&self, _: &Path) -> io::Result<()> {
            self.hit();
            Ok(())
        }
        fn spawn_kill_on_close(
            &self,
            _: Command,
            _: &Path,
        ) -> Result<Box<dyn ServerProcess>, IsolationError> {
            self.hit();
            Err(IsolationError::Refused("never in a test".into()))
        }
        fn run(&self, _: Command, _: &str, _: Duration) -> Result<RawOutput, HerdrError> {
            self.hit();
            Err(HerdrError::Refused("never in a test".into()))
        }
        fn sleep(&self, _: Duration) {}
    }

    fn vars() -> Vec<(OsString, OsString)> {
        VARS.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    /// A server home under `tmp` for the host tests, its lane `<root>\repos`, and its root.
    fn server_home(tmp: &Path) -> (PathBuf, ServerHome) {
        let root = tmp.join("home");
        std::fs::create_dir_all(root.join("repos")).unwrap();
        let vars = vars();
        let data = root.join("data");
        let spec = LiveShellSpec {
            rules: if cfg!(windows) {
                &crate::server::platform::WindowsRules
            } else {
                &crate::server::platform::MacRules
            },
            server: crate::server::ServerSettings::for_tests(
                BIN.into(),
                keitora_core::run::DataLayout::new(&data).herdr_home,
            ),
            data_dir: &data,
            allowed: vec![root.join("repos")],
            live: &[],
            vars: &vars,
            pane_vars: vec![("KEITORA_PANE".into(), "1".into())],
            app_dir: None,
            update_home: None,
            cli_dir: None,
            login_path: None,
        };
        let home = ServerHome::live_shell(|| Ok(LiveGate::new(Arc::new(live_fakes::Unread))), spec)
            .unwrap();
        (root, home)
    }

    fn host_on(tmp: &Path) -> (PathBuf, LiveHost, Arc<Counting>) {
        let (root, home) = server_home(tmp);
        let ops = Arc::new(Counting::default());
        let host = LiveHost::new(Server::new(home, ops.clone()));
        (root, host, ops)
    }

    #[test]
    fn a_host_whose_server_never_started_refuses_every_call_with_no_os_call() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, host, ops) = host_on(tmp.path());
        let pane = HostPane {
            pane_id: "p1".into(),
            terminal_id: "t1".into(),
        };
        let cwd = root.join("repos");
        assert!(matches!(host.status(), Err(HostError::Down(_))));
        assert!(matches!(host.list(), Err(HostError::Down(_))));
        // Not this server's pane, so no agent typed into it.
        assert!(matches!(host.close(&pane), Err(HostError::Refused(_))));
        assert!(matches!(
            host.run_agent(&pane, Path::new(AGENT), AgentArgs::none()),
            Err(HostError::Refused(_))
        ));
        // Nor any pane verb on a pane it didn't make.
        assert!(matches!(
            host.send_text(&pane, "x"),
            Err(HostError::Refused(_))
        ));
        assert!(matches!(
            host.send_keys(&pane, PaneKey::Enter),
            Err(HostError::Refused(_))
        ));
        assert!(matches!(host.read(&pane, 5), Err(HostError::Refused(_))));
        assert!(matches!(host.processes(&pane), Err(HostError::Refused(_))));
        assert!(matches!(
            host.create(Path::new(LIVE_HOME), &[], None),
            Err(HostError::Refused(_))
        ));
        assert!(host.create(&cwd, &[], None).is_err());
        assert_eq!(ops.0.load(Ordering::SeqCst), 0, "nothing reached the OS");
        // A stop of a server that never started is a no-op.
        assert_eq!(host.stop(), Ok(()));
        // Something already answers the server's pipes: the start is refused, nothing
        // spawned.
        assert!(matches!(host.start(), Err(HostError::Refused(_))));
        assert!(ops.0.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn a_host_that_adopted_nothing_takes_no_pane_back_and_an_update_stops_only_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (_root, host, ops) = host_on(tmp.path());
        let pane = HostPane {
            pane_id: "p1".into(),
            terminal_id: "t1".into(),
        };
        assert!(matches!(
            host.adopt(std::slice::from_ref(&pane)),
            Err(HostError::Refused(_))
        ));
        assert_eq!(ops.0.load(Ordering::SeqCst), 0, "nothing reached the OS");
        // Something answers the home's pipes, but no process of the home's build serves
        // them: the update's stop fails rather than end what it can't name.
        assert!(host.stop_for_update().is_err());
        assert!(host.started().is_none());
    }

    #[test]
    fn a_bounded_stop_of_a_server_that_never_started_reports_it_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, host, _) = host_on(tmp.path());
        assert_eq!(
            host.stop_within(Duration::from_secs(5)),
            StopOutcome::Stopped
        );
        assert!(host.started().is_none());
    }

    #[test]
    fn an_exit_of_its_own_reaches_the_backend_and_a_stop_never_does() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, host, _) = host_on(tmp.path());
        let shell = host.exits();
        let backend = host.exited().unwrap();
        let epoch = host.watch.epoch.load(Ordering::SeqCst);
        host.watch.heard_exit(epoch, Some(3));
        let why = backend.try_recv().unwrap();
        assert!(why.contains("exited"), "{why}");
        assert_eq!(shell.try_recv(), Ok(Some(3)));
        assert_eq!(host.gone().as_deref(), Some(why.as_str()));
        // A listener that comes after the exit hears it at once.
        assert!(host.exited().unwrap().try_recv().is_ok());
        // After a stop, a late exit of the old server reaches nobody.
        *lock(&host.watch.gone) = None;
        let after = host.exited().unwrap();
        host.stop().unwrap();
        host.watch.heard_exit(epoch, Some(1));
        assert!(after.try_recv().is_err());
        assert!(shell.try_recv().is_err());
        assert_eq!(host.gone(), None);
    }
}

#[cfg(target_os = "macos")]
mod mac_shell_env {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn pairs() -> Vec<(OsString, OsString)> {
        [("HOME", "/t/u"), ("SHELL", "/bin/sh"), ("PATH", "/t/bin")]
            .map(|(k, v)| (k.into(), v.into()))
            .to_vec()
    }

    fn shells(vars: &[(OsString, OsString)]) -> Vec<&OsString> {
        let shells = vars.iter().filter(|(k, _)| k == "SHELL");
        shells.map(|(_, v)| v).collect()
    }

    #[test]
    fn a_test_home_keeps_its_own_shell_and_path_and_asks_nothing() {
        let (vars, path) = mac_shell(
            false,
            &pairs(),
            || panic!("the account was asked"),
            |_, _| panic!("a login shell was asked"),
        )
        .unwrap();
        assert_eq!(shells(&vars), ["/bin/sh"]);
        assert_eq!(path.get(), "/t/bin");
    }

    #[test]
    fn the_machine_s_run_takes_the_account_s_shell_and_asks_it_once_when_needed() {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let (vars, path) = mac_shell(
            true,
            &pairs(),
            || Some("/bin/zsh".into()),
            move |shell, env| {
                count.fetch_add(1, Ordering::SeqCst);
                assert_eq!(shell, Path::new("/bin/zsh"));
                assert_eq!(shells(env), ["/bin/zsh"]);
                Ok("/t/login".into())
            },
        )
        .unwrap();
        assert_eq!(shells(&vars), ["/bin/zsh"]);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "only once it is needed");
        assert_eq!(path.get(), "/t/login:/t/bin");
        assert_eq!(path.get(), "/t/login:/t/bin");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_home_s_host_is_built_without_starting_anything_and_needs_a_helper_that_can_run() {
        use keitora_test_home::TestHome;
        use std::os::unix::fs::PermissionsExt;
        let sb = TestHome::temp(&keitora_surfaces::World::standard());
        let settings = sb.run_settings().unwrap();
        let lanes = crate::Home::new(&settings).unwrap().server_lanes().unwrap();
        let app = tempfile::tempdir().unwrap();
        let bin = app.path().join("keitora-herdr");
        let build = || home_host(&lanes, Some(bin.clone()), &[], &settings, None);
        assert!(build().is_err(), "no helper");
        std::fs::write(&bin, "").unwrap();
        let why = build().err().expect("a helper that can't run");
        assert!(why.contains("can't be run"), "{why}");
        std::fs::set_permissions(&bin, PermissionsExt::from_mode(0o755)).unwrap();
        let host = build().unwrap();
        assert!(host.started().is_none());
        assert!(matches!(host.status(), Err(HostError::Down(_))));
        // A CLI's update opens in the run's own user home; the panes' CLI folder is asked for
        // only at the first pane.
        let homes = settings.homes.as_ref().unwrap();
        assert_eq!(
            host.server().home().extras(),
            (Some(homes.user.home.as_path()), true)
        );
        assert!(!homes.data_dir.join("pane-bin").exists());
    }
}
