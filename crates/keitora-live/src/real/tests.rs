use keitora_surfaces::{
    AgentUpdates as _, Diff as _, Events as _, Perf as _, Projects as _, Sessions as _,
    Settings as _, Tasks as _,
};
use std::sync::Arc;

use futures::executor::block_on;
use keitora_surfaces::contract::{Subject, World};
use keitora_surfaces::{CliKind, DaemonInfo};

use super::*;
use crate::opener::{Opened, RecordingOpener};
use crate::poll::Poller;
use keitora_test_home::TestHome;

pub(crate) use crate::sessions::fake::agent_tuning;

/// A backend state on a fresh Test home built from `world`, opening nothing: the home is the
/// one the Test home's Run settings name.
pub(crate) fn test_state(world: &World) -> (keitora_test_home::TempHome, Arc<State>) {
    let th = keitora_test_home::TestHome::temp(world);
    let settings = th.run_settings().unwrap();
    let home = Home::new(&settings).unwrap();
    let state = State::new(home, Arc::new(RecordingOpener::default()));
    (th, state)
}

/// The app builds the home's terminal server from its lanes: every registered worktree on
/// disk, what each pane carries, the sessions' own flag folder and the registry's pinned
/// herdr.
#[test]
fn a_home_hands_the_app_its_server_lanes_and_the_registry_s_pin() {
    let th = keitora_test_home::TestHome::temp(&World::standard());
    let pin = th
        .root()
        .join("pinned")
        .join(keitora_test_home::exe_name("herdr"));
    #[allow(clippy::disallowed_methods)] // the Test home's own registry
    keitora_tasks::UserConfig::set_herdr_bin_at(&th.registry(), Some(pin.clone())).unwrap();
    let home = Home::new(&th.run_settings().unwrap()).unwrap();
    let server = home.server_lanes().unwrap();
    assert!(!server.lanes.is_empty());
    assert!(server.lanes.iter().all(|l| l.dir.is_dir()));
    assert_eq!(server.herdr_home, th.herdr_home());
    assert_eq!(server.herdr_pin, Some(pin));
    let get = |k: &str| {
        server
            .pane_vars
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(get("KEITORA_PANE"), Some("1".into()));
    assert_eq!(
        get(keitora_tasks::KEITORA_HOME_ENV),
        Some(th.home().into_os_string())
    );
}

#[test]
fn a_home_from_settings_reads_the_registry_the_settings_name() {
    let (th, state) = test_state(&World::standard());
    let home = state.home();
    assert_eq!(home.registry, th.registry());
    let user = state.load().unwrap();
    let keys: Vec<&str> = user.projects.keys().map(String::as_str).collect();
    for key in ["proj", "other-proj", "shared-tools"] {
        assert!(keys.contains(&key), "{keys:?}");
    }
    assert_eq!(user.active.as_deref(), Some("proj"));
    // The server home is the settings' (under the Test home's root), and the frozen layout
    // sits under its data folder.
    let paths = home.session_paths().unwrap();
    assert_eq!(paths.herdr_home, th.herdr_home());
    assert!(home.has_lane("proj"));
    assert_eq!(
        home.drive_claims_file(),
        Some(keitora_core::run::DataLayout::new(&th.data()).drive_claims)
    );
    assert_eq!(home.tools().user_home(), Some(th.user()));
}

/// A live home's folders are the Run settings' (the user, Claude and Codex homes, the
/// status DB and the Keitora homes), never the machine's own.
#[test]
fn the_live_dirs_come_from_the_settings_not_the_machine() {
    use keitora_core::run::{resolve_with, Guard, OsDirs, RunArgs};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let args = RunArgs {
        home_root: Some(root.clone()),
        ..RunArgs::default()
    };
    let settings = resolve_with(&args, &|_| None, &OsDirs::default(), &[], Guard::Off).unwrap();
    let homes = settings.homes.as_ref().unwrap();
    let dirs = LiveDirs::from_settings(homes, &HostEnv::from_settings(&settings));
    assert_eq!(dirs.user_home.as_deref(), Some(homes.user.home.as_path()));
    assert_eq!(
        dirs.codex_home.as_deref(),
        Some(homes.user.codex_home.as_path())
    );
    assert_eq!(
        dirs.claude_config_dir.as_deref(),
        Some(homes.user.claude_config.as_os_str())
    );
    assert_eq!(dirs.status_db, Some(homes.status_db()));
    let given = dirs.roots.as_ref().unwrap();
    assert_eq!(given.keitora_home(), homes.keitora_home);
    assert_eq!(given.config_home(), homes.config_home);
    for p in [
        dirs.user_home.as_deref(),
        dirs.codex_home.as_deref(),
        dirs.status_db.as_deref(),
        Some(given.keitora_home()),
        Some(given.config_home()),
    ] {
        assert!(p.unwrap().starts_with(&root), "{p:?}");
    }
    // No `PATH` given to the children: no `keitora` on it.
    assert_eq!(dirs.keitora_on_path, None);
    let home = Home::new(&settings).unwrap();
    assert_eq!(
        home.tools().user_home().as_deref(),
        Some(homes.user.home.as_path())
    );
    assert_eq!(
        home.tools().codex_home().as_deref(),
        Some(homes.user.codex_home.as_path())
    );
}

/// A host on `/usr/bin:/bin` with its user at `/home/u`, asking the login shell through
/// `tools` when given.
fn spawn_path_host(tools: Option<keitora_core::run::ToolEnv>) -> HostEnv {
    HostEnv {
        spawn: keitora_core::run::SpawnEnv::new(vec![("PATH".into(), "/usr/bin:/bin".into())]),
        login_shell_path: tools.is_some(),
        user_home: Some(PathBuf::from("/home/u")),
        tools,
        ..HostEnv::for_tests()
    }
}

fn leaked_slot() -> &'static keitora_tasks::SpawnPathSlot {
    Box::leak(Box::new(keitora_tasks::SpawnPathSlot::new()))
}

fn slot_text(slot: &keitora_tasks::SpawnPathSlot) -> Option<String> {
    slot.get().map(|p| p.to_string_lossy().into_owned())
}

const USUAL_THEN_INHERITED: &str =
    "/opt/homebrew/bin:/usr/local/bin:/home/u/.local/bin:/usr/bin:/bin";

/// A run given its tools asks no login shell, yet `git` still gets the usual folders.
#[test]
fn without_login_tools_git_gets_the_usual_folders_at_once() {
    let slot = leaked_slot();
    assert!(
        set_spawn_path(&spawn_path_host(None), slot).is_none(),
        "nothing asked"
    );
    assert_eq!(slot_text(slot).as_deref(), Some(USUAL_THEN_INHERITED));
}

/// The usual folders are there before the login shell answers, and its `PATH` goes in
/// front once it does.
#[test]
fn the_spawn_path_has_the_usual_folders_before_the_login_shell_answers_then_upgrades() {
    let (answer, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let tools = keitora_core::run::ToolEnv::from_parts(
        Some("/usr/bin:/bin".into()),
        Some(PathBuf::from("/home/u")),
        None,
        None,
        move || {
            wait.lock().unwrap().recv().ok()?;
            Some("/login/bin".into())
        },
    );
    let slot = leaked_slot();
    let asking = set_spawn_path(&spawn_path_host(Some(tools)), slot).expect("asks the shell");
    assert_eq!(
        slot_text(slot).as_deref(),
        Some(USUAL_THEN_INHERITED),
        "set before the shell answers"
    );
    answer.send(()).unwrap();
    asking.join().unwrap();
    assert_eq!(
        slot_text(slot),
        Some(format!("/login/bin:{USUAL_THEN_INHERITED}")),
        "upgraded to the login shell's composition"
    );
}

/// A failed login shell leaves the usual folders in place, and a second host's base is
/// ignored: the first home wins.
#[test]
fn a_failed_login_shell_keeps_the_base_and_the_first_host_wins() {
    let tools = keitora_core::run::ToolEnv::from_parts(None, None, None, None, || None);
    let slot = leaked_slot();
    set_spawn_path(&spawn_path_host(Some(tools)), slot)
        .expect("asks the shell")
        .join()
        .unwrap();
    assert_eq!(slot_text(slot).as_deref(), Some(USUAL_THEN_INHERITED));
    let other = HostEnv {
        user_home: Some(PathBuf::from("/home/x")),
        ..spawn_path_host(None)
    };
    assert!(set_spawn_path(&other, slot).is_none());
    assert_eq!(slot_text(slot).as_deref(), Some(USUAL_THEN_INHERITED));
}

/// Only a run told to read the machine asks the login shell; its answer is searched.
#[cfg(unix)]
#[test]
fn the_login_shell_is_read_only_when_asked() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("keitora");
    keitora_core::hooks::claude::write_executable(&bin, "");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spawn = keitora_core::run::SpawnEnv::new(Vec::new());
    let asked = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&asked);
    let dir = tmp.path().to_string_lossy().into_owned();
    let tools = keitora_core::run::ToolEnv::from_parts(None, None, None, None, move || {
        flag.store(true, Ordering::SeqCst);
        Some(dir.clone())
    });
    assert_eq!(keitora_on_path(&spawn, None), None);
    assert!(!asked.load(Ordering::SeqCst));
    assert_eq!(keitora_on_path(&spawn, Some(&tools)), Some(bin));
    assert!(asked.load(Ordering::SeqCst));
}

#[cfg(unix)]
#[test]
fn without_the_login_shell_only_the_given_path_is_searched() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let put = |dir: &str, mode: u32| {
        let dir = tmp.path().join(dir);
        std::fs::create_dir(&dir).unwrap();
        let bin = dir.join("keitora");
        keitora_core::hooks::claude::write_executable(&bin, "");
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(mode)).unwrap();
        dir
    };
    let (inert, exec) = (put("inert", 0o644), put("exec", 0o755));
    let found = |dirs: &[&PathBuf]| {
        let path = std::env::join_paths(dirs).unwrap();
        let spawn = keitora_core::run::SpawnEnv::new(vec![("PATH".into(), path)]);
        keitora_on_path(&spawn, None)
    };
    assert_eq!(found(&[&inert, &exec]), Some(exec.join("keitora")));
    assert_eq!(found(&[&inert]), None);
}

/// A pane's `KEITORA_BIN` is the registry's CLI, else the one found on `PATH`, else unset.
#[test]
fn a_pane_carries_the_cli_it_resolved() {
    let roots = keitora_tasks::TempRoots::new();
    let bin_of = |user: &UserConfig, dirs: &LiveDirs| {
        real_pane_vars(user, dirs, &roots)
            .into_iter()
            .find(|(k, _)| *k == "KEITORA_BIN")
            .map(|(_, v)| PathBuf::from(v))
    };
    let pinned = PathBuf::from("/opt/pinned/keitora");
    let found = PathBuf::from("/opt/found/keitora");
    let mut user = UserConfig::default();
    let mut dirs = LiveDirs::default();
    assert_eq!(bin_of(&user, &dirs), None);
    dirs.keitora_on_path = Some(found.clone());
    assert_eq!(bin_of(&user, &dirs), Some(found));
    user.cli.path = Some(pinned.to_string_lossy().into_owned());
    assert_eq!(bin_of(&user, &dirs), Some(pinned));
}

#[test]
fn a_test_home_run_never_reads_the_login_shell() {
    use keitora_core::run::{resolve_with, Guard, OsDirs, RunArgs};
    let th = TestHome::temp(&World::standard());
    let given = th.run_settings().unwrap();
    assert!(!HostEnv::from_settings(&given).login_shell_path);
    // An installed run on the user's own home (a stand-in here) reads the machine.
    let tmp = tempfile::tempdir().unwrap();
    let os = OsDirs {
        home: Some(tmp.path().to_path_buf()),
        config: Some(tmp.path().join("config")),
        data_local: Some(tmp.path().join("local")),
        state: None,
    };
    let args = RunArgs {
        installed: true,
        ..RunArgs::default()
    };
    let own = resolve_with(&args, &|_| None, &os, &[], Guard::Off).unwrap();
    assert!(HostEnv::from_settings(&own).login_shell_path);
}

/// The backend's launcher vets a live agent against the terminal server's own forbidden
/// set: a Claude installed at `~/.claude/local/claude.exe` (where discovery looks) passes,
/// as the server lets it; one in the run's data folder is refused, as the server refuses it.
#[test]
fn the_live_launcher_takes_a_claude_in_its_own_home_and_never_one_in_the_data_folder() {
    use crate::sessions::launcher::{LiveAgentLauncher, RealCliLauncher};
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
    let user = tmp.path().join("user");
    let data = tmp.path().join("data");
    let local = user.join(".claude").join("local");
    for d in [&local, &data] {
        std::fs::create_dir_all(d).unwrap();
        keitora_core::hooks::claude::write_executable(
            &d.join(keitora_test_home::exe_name("claude")),
            "",
        );
    }
    let home = Home::on_dirs(
        sb.registry(),
        LiveDirs {
            user_home: Some(user.clone()),
            ..LiveDirs::default()
        },
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    let app = tmp
        .path()
        .join("app")
        .join(keitora_test_home::exe_name("keitora"));
    let forbidden = live_agent_forbidden_of(
        &home,
        crate::sessions::fake::build_rules().flavor(),
        Some(&app),
    );
    assert_eq!(
        forbidden,
        crate::server::agent::live_agent_forbidden(
            crate::sessions::fake::build_rules().flavor(),
            &data,
            keitora_core::herdr_bundle::bundled_or_pinned(None, Some(&app)).as_deref(),
            app.parent(),
            Some(&user),
        )
    );
    let l = RealCliLauncher::new(
        Arc::new(|_| None),
        forbidden,
        crate::sessions::fake::build_rules().flavor(),
    );
    let lane = crate::sessions::LiveLane {
        key: "proj".into(),
        worktree: "alpha".into(),
        dir: tmp.path().join("lane"),
    };
    let claude = keitora_tasks::CliKind::Claude;
    let ok = local.join(keitora_test_home::exe_name("claude"));
    assert_eq!(
        l.exe_for(claude, &lane, Some(&ok.display().to_string())),
        Ok(ok)
    );
    let inside = data
        .join(keitora_test_home::exe_name("claude"))
        .display()
        .to_string();
    match l.exe_for(claude, &lane, Some(&inside)) {
        Err(keitora_surfaces::BackendError::Unavailable(m)) => {
            assert!(m.contains("holds no user CLI"), "{m}")
        }
        other => panic!("not refused: {other:?}"),
    }
}

/// The live backend on a fresh Test home built from `world`, opening nothing, with every
/// fake the contract drives: the Test home's fake agent CLIs, a Claude transcript for the
/// main worktree, a fake installer and probe, an update pane that records what it is
/// typed, and imports held at a gate. When the world has a herdr server, the backend gets a
/// fake home server as its session host (playing Claude over the Test home's own Claude
/// home), which the subject can crash.
fn real(world: &World) -> Subject {
    use crate::flows::fakes::{FakeLauncher, Gate};
    use crate::flows::FlowParts;
    use crate::sessions::fake::{FakeHost, SwitchHeadroom};
    use keitora_core::agent_updates::UpdatePane;
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), world).unwrap();
    sb.install_fake_agents(keitora_test_home::FakeSource::Placeholder)
        .unwrap();
    flows::write_main_transcript(&sb);
    let gate = Arc::new(Gate::default());
    let fakes = flows::Fakes::new(FakeLauncher::held(flows::THREAD, Arc::clone(&gate)));
    let parts = settings::parts(Arc::default());
    let pane: Arc<dyn UpdatePane> = fakes.pane.clone();
    assert!(parts.pane.set(pane).is_ok());
    let switch = Arc::new(SwitchHeadroom::default());
    let host = world.server.then(|| {
        let projects = sb.claude_config().join("projects");
        Arc::new(FakeHost::with_claude_projects(projects))
    });
    let home = Home::new(&sb.run_settings().unwrap()).unwrap();
    let tuning = agent_tuning(
        sb.root(),
        &home,
        crate::sessions::fake::quick_tuning(Arc::clone(&switch)),
    );
    let backend = Arc::new(Live::with_flow_parts(
        home,
        Arc::new(RecordingOpener::default()),
        parts,
        host.clone().map(crate::sessions::HostParts::of),
        FlowParts {
            panes: None,
            launcher: fakes.launcher.clone(),
            reader: None,
            app_env: None,
        },
        tuning,
    ));
    // The server's start is the session worker's first job.
    block_on(backend.wait_for_sessions()).unwrap();
    let tmp = HomeDir::new(tmp, &backend);
    let crash: Option<Box<dyn Fn(bool)>> = host.clone().map(|host| {
        let crashed = Arc::downgrade(&backend);
        Box::new(move |starved| {
            // Starved: memory enough to restart the server, never to resume a session,
            // until the user says resume now.
            if starved {
                switch.starve_after(1);
            } else {
                switch.plenty();
            }
            let b = crashed.upgrade().expect("the subject's backend");
            crash_and_wait(&b, &host);
        }) as Box<dyn Fn(bool)>
    });
    let mut s = subject_with(backend.clone(), tmp, Fakes::of(&sb, fakes, gate, host));
    s.crash_server = crash;
    // The recovery driver runs on its own thread: a step is a short wait.
    s.step_recovery = Box::new(|| std::thread::sleep(RECOVERY_STEP));
    s
}

/// Crash `host`'s server under `b` and wait until recovery took the death up (the exit is
/// heard on a thread of its own), so a case never reads the healthy state from before.
fn crash_and_wait(b: &Live, host: &crate::sessions::fake::FakeHost) {
    let before = block_on(b.daemon_recovery()).unwrap().generation;
    host.crash("test crash");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while block_on(b.daemon_recovery()).unwrap().generation <= before {
        assert!(
            std::time::Instant::now() < deadline,
            "recovery never heard of the crash"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A contract step of the real backend's recovery.
const RECOVERY_STEP: std::time::Duration = std::time::Duration::from_millis(50);

/// [`real`]'s backend on a fake server, its Test home dir, the server, and the memory
/// headroom its recovery reads.
struct OnHost {
    backend: Arc<Live>,
    tmp: HomeDir,
    host: Arc<crate::sessions::fake::FakeHost>,
    switch: Arc<crate::sessions::fake::SwitchHeadroom>,
}

/// A backend on a server, and its Test home dir.
fn real_on_host(world: &World) -> (Arc<Live>, HomeDir) {
    let on = on_host(world, |_| {});
    (on.backend, on.tmp)
}

/// A backend on a fake server, `before` run on the Test home before the backend starts.
/// Returned once the server's start and its recovery have settled.
fn on_host(world: &World, before: impl FnOnce(&TestHome)) -> OnHost {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), world).unwrap();
    sb.install_fake_agents(keitora_test_home::FakeSource::Placeholder)
        .unwrap();
    before(&sb);
    let projects = sb.user().join(".claude").join("projects");
    let host = Arc::new(crate::sessions::fake::FakeHost::with_claude_projects(
        projects,
    ));
    let switch = Arc::new(crate::sessions::fake::SwitchHeadroom::default());
    let home = Home::new(&sb.run_settings().unwrap()).unwrap();
    let tuning = agent_tuning(
        sb.root(),
        &home,
        crate::sessions::fake::quick_tuning(Arc::clone(&switch)),
    );
    let backend = Arc::new(quiet_sessions_tuned(
        home,
        Arc::new(RecordingOpener::default()),
        Some(crate::sessions::HostParts::of(host.clone())),
        tuning,
    ));
    // The server's start is the session worker's first job.
    block_on(backend.wait_for_sessions()).unwrap();
    let tmp = HomeDir::new(tmp, &backend);
    OnHost {
        backend,
        tmp,
        host,
        switch,
    }
}

/// What a subject's flows run through: the import's gate, the update pane, the server the
/// handoffs are typed into, and the Test home the drives are bound in.
struct Fakes {
    sb: TestHome,
    flows: Option<flows::Fakes>,
    gate: Option<Arc<crate::flows::fakes::Gate>>,
    host: Option<Arc<crate::sessions::fake::FakeHost>>,
}

impl Fakes {
    fn of(
        sb: &TestHome,
        flows: flows::Fakes,
        gate: Arc<crate::flows::fakes::Gate>,
        host: Option<Arc<crate::sessions::fake::FakeHost>>,
    ) -> Fakes {
        Fakes {
            sb: sb.clone(),
            flows: Some(flows),
            gate: Some(gate),
            host,
        }
    }

    /// None of the flows' fakes: an import never waits, nothing records what it is typed.
    fn inert(sb: TestHome) -> Fakes {
        Fakes {
            sb,
            flows: None,
            gate: None,
            host: None,
        }
    }
}

/// `backend` under contract, keeping its Test home `tmp`: hooks write the Test home's task
/// DBs, and a tick is one session poll. When the subject goes, the poll is checked
/// panic-free and the backend (with its poll) goes before the Test home is deleted. The
/// flows run on none of the contract's fakes.
fn subject(backend: Arc<Live>, tmp: HomeDir) -> Subject {
    let sb = th_of(&tmp);
    subject_with(backend, tmp, Fakes::inert(sb))
}

/// [`subject`] whose flows run through `fakes`.
fn subject_with(backend: Arc<Live>, tmp: HomeDir, fakes: Fakes) -> Subject {
    use keitora_surfaces::contract::{FakeCodexScript, FakePanes, Until};
    use keitora_surfaces::Event;
    use std::time::{Duration, Instant};
    let sb = th_of(&tmp);
    let sb2 = th_of(&tmp);
    let poller = Arc::downgrade(&backend);
    let keitora = backend.keitora(Arc::new(keitora_surfaces::UpdatesOff::new("0.0.0")));
    let rx = std::sync::Mutex::new(keitora.subscribe());
    let registry = fakes.sb.registry();
    let fixture = fakes.sb.clone();
    let home = fakes.sb.clone();
    let release = fakes.gate.clone();
    let handoffs = fakes.host.clone();
    let lines = fakes.flows.as_ref().map(|f| Arc::clone(&f.pane));
    let history = lines.clone();
    Subject {
        keitora,
        // The Test home quiets the backend first, so the panic count is read once every
        // tick has finished.
        keep: Box::new((tmp, PollsClean(backend), fakes)),
        set_hook: Box::new(move |key, worktree, state| {
            sb.write_hook(key, worktree, state).unwrap()
        }),
        set_task_title: Box::new(move |key, id, title| sb2.rename_task(key, id, title).unwrap()),
        tick: Box::new(move || {
            if let Some(b) = poller.upgrade() {
                b.poll_sessions_once();
            }
        }),
        crash_server: None,
        step_recovery: Box::new(|| {}),
        codex: FakeCodexScript {
            thread_id: flows::THREAD.into(),
            hold_at_importing: release.is_some(),
            release: Box::new(move || {
                if let Some(gate) = &release {
                    gate.open();
                }
            }),
        },
        panes: FakePanes {
            handoffs: Box::new(move || handoffs.as_ref().map_or(0, |h| h.sent().len() as u32)),
            update_lines: Box::new(move || {
                lines
                    .as_ref()
                    .map(|p| p.typed().into_iter().map(|(_, l)| l).collect())
            }),
        },
        finish_run: Box::new(move |_, code| {
            let line = format!("{}{code}", keitora_core::agent_updates::model::SENTINEL);
            if let Some(pane) = &history {
                *keitora_core::locks::lock(&pane.history) = Box::new(move || Some(line.clone()));
            }
        }),
        run_until: Box::new(move |until| match until {
            Until::Phase(phase) => {
                let until = Instant::now() + Duration::from_secs(20);
                let mut rx = rx.lock().unwrap();
                loop {
                    while let Ok(e) = rx.try_recv() {
                        if matches!(&e, Event::TransferProgress(p) if p.phase == phase) {
                            return;
                        }
                    }
                    assert!(Instant::now() < until, "no {phase:?} progress");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            // The reply itself waits on the transfer thread.
            Until::Settled => {}
            Until::Steps(n) => std::thread::sleep(Duration::from_millis(10 * u64::from(n))),
        }),
        seed_drive: Box::new(move |key, driver, driven, pending| {
            home.bind_drive(key, driver, driven, pending).unwrap()
        }),
        saved: Box::new(move || settings::saved_at(&registry)),
        herdr_fixture: Box::new(move || settings::tool(&fixture, "herdr").display().to_string()),
    }
}

/// A Test home's temp dir that, as it goes, first quiets the backend over it
/// ([`Live::quiesce`]), so no poll tick reads the Test home while it is deleted. The
/// helpers hand it out beside the backend: in `let (b, tmp) = …` the dir drops first.
pub(crate) struct HomeDir {
    tmp: tempfile::TempDir,
    backend: std::sync::Weak<Live>,
}

impl HomeDir {
    fn new(tmp: tempfile::TempDir, backend: &Arc<Live>) -> HomeDir {
        HomeDir {
            tmp,
            backend: Arc::downgrade(backend),
        }
    }
}

impl std::ops::Deref for HomeDir {
    type Target = tempfile::TempDir;
    fn deref(&self) -> &tempfile::TempDir {
        &self.tmp
    }
}

impl Drop for HomeDir {
    fn drop(&mut self) {
        if let Some(b) = self.backend.upgrade() {
            b.quiesce();
        }
    }
}

/// Fails the test, as it ends, if a session poll tick panicked.
struct PollsClean(Arc<Live>);

impl Drop for PollsClean {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert_eq!(
                self.0.session_poll_panics(),
                0,
                "a session poll tick panicked"
            );
        }
    }
}

fn real_backend(world: &World) -> (Arc<Live>, Arc<RecordingOpener>, HomeDir) {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), world).unwrap();
    let opener = Arc::new(RecordingOpener::default());
    let backend = Arc::new(quiet(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        opener.clone(),
    ));
    let tmp = HomeDir::new(tmp, &backend);
    (backend, opener, tmp)
}

/// The production settings services without the agent-update schedule: its thread isn't
/// joined with the backend, and a check running as a test's Test home goes would read it.
fn th_of(tmp: &tempfile::TempDir) -> TestHome {
    TestHome::open(&tmp.path().join("sb")).unwrap()
}

keitora_surfaces::sessions_contract!(real);
keitora_surfaces::tasks_contract!(real);
keitora_surfaces::projects_contract!(real);
keitora_surfaces::diff_contract!(real);
keitora_surfaces::settings_contract!(real);
keitora_surfaces::agent_updates_contract!(real);
keitora_surfaces::perf_contract!(real);

/// The real subject on a server can crash it (so no recovery contract case skips for want
/// of it), and its recovery brings the server back.
#[test]
fn the_real_subject_on_a_server_crashes_it_and_recovers() {
    use keitora_surfaces::contract::until_recovery;
    use keitora_surfaces::{DaemonState, RecoveryPhase};
    let s = real(&World::standard());
    let b = &s.keitora;
    assert_eq!(
        block_on(b.sessions.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    let before = block_on(b.sessions.daemon_recovery()).unwrap();
    let crash = s
        .crash_server
        .as_ref()
        .expect("the real subject crashes its server");
    crash(false);
    let r = until_recovery(&s, |r| {
        r.phase == RecoveryPhase::Healthy && r.generation > before.generation
    });
    assert_eq!((r.resumed, r.failed), (0, 0), "{r:?}");
    assert_eq!(
        block_on(b.sessions.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    // Without a server there is nothing to crash.
    assert!(real(&World::standard().without_server())
        .crash_server
        .is_none());
}

/// The boot episode (here resuming a session left running) has settled once the backend's
/// `wait_for_sessions` resolves: a launch right after it is admitted.
#[test]
fn a_launch_right_after_boot_is_admitted() {
    use crate::sessions::{Flag, FlagStore};
    let on = on_host(&World::standard(), |sb| {
        FlagStore::open(&sb.herdr_home())
            .0
            .update(|f| {
                f.set(
                    "proj",
                    "proj",
                    Flag {
                        live: true,
                        terminated: false,
                    },
                )
            })
            .unwrap();
    });
    let b = &on.backend;
    block_on(b.session_launch("proj-core", "alpha", false)).unwrap();
    let map = b.session_map().unwrap();
    assert!(map.get("proj", "proj").is_some(), "the boot resumed it");
    assert!(map.get("proj", "alpha").is_some());
}

/// Wait (bounded) until `b`'s recovery snapshot satisfies `pred`.
fn recovery_until(b: &Live, pred: impl Fn(&keitora_surfaces::DaemonRecovery) -> bool) {
    for _ in 0..600 {
        let r = block_on(b.daemon_recovery()).unwrap();
        if pred(&r) {
            return;
        }
        std::thread::sleep(RECOVERY_STEP);
    }
    panic!(
        "recovery never got there: {:?}",
        block_on(b.daemon_recovery())
    );
}

/// The real side of recovery's start-fresh case: the fresh resume clears the stored
/// conversation (never accepted again) and starts a new one.
#[test]
fn recovery_s_start_fresh_clears_the_stored_conversation() {
    use keitora_core::transfer::transcript::{encoded_cwd_dir_name, pick_jsonl};
    use keitora_surfaces::RecoveryPhase;
    let on = on_host(&World::standard(), |_| {});
    let b = &on.backend;
    let (p, w) = ("proj-core", "alpha");
    block_on(b.session_launch(p, w, false)).unwrap();
    let cwd = b.session_map().unwrap().get("proj", w).unwrap().cwd;
    let dir = th_of(&on.tmp)
        .user()
        .join(".claude")
        .join("projects")
        .join(encoded_cwd_dir_name(&cwd).unwrap());
    let newest = || {
        let path = pick_jsonl(&dir).unwrap();
        path.file_stem().unwrap().to_string_lossy().into_owned()
    };
    let first = newest();
    on.switch.starve_after(1);
    on.host.crash("test crash");
    recovery_until(b, |r| {
        r.phase == RecoveryPhase::AwaitHeadroom && r.queue.iter().any(|q| q.worktree == w)
    });
    assert!(block_on(b.recovery_start_fresh(p, w)).unwrap());
    recovery_until(b, |r| r.phase == RecoveryPhase::Healthy);
    let key = keitora_core::session::SessionKey {
        project: p.into(),
        worktree: w.into(),
    };
    let row = b
        .sessions_for_test()
        .unwrap()
        .resume_store()
        .row(&key)
        .unwrap();
    assert_eq!(row.session_id, None);
    assert_eq!(row.cleared_id.as_deref(), Some(first.as_str()));
    assert_ne!(newest(), first, "the fresh start wrote a new conversation");
}

/// The real side of the fresh-start contract case: a fresh restart clears the stored
/// conversation (the one the launch started, never accepted again), and the next restart
/// resumes the conversation the fresh start wrote.
#[test]
fn a_fresh_restart_clears_the_stored_conversation_and_the_next_resumes_the_new_one() {
    use keitora_core::transfer::transcript::{encoded_cwd_dir_name, pick_jsonl};
    let (b, tmp) = real_on_host(&World::standard());
    let (p, w) = ("proj-core", "alpha");
    let key = keitora_core::session::SessionKey {
        project: p.into(),
        worktree: w.into(),
    };
    let row = || {
        b.sessions_for_test()
            .unwrap()
            .resume_store()
            .row(&key)
            .unwrap()
    };
    block_on(b.session_launch(p, w, false)).unwrap();
    let cwd = b.session_map().unwrap().get("proj", w).unwrap().cwd;
    let dir = th_of(&tmp)
        .user()
        .join(".claude")
        .join("projects")
        .join(encoded_cwd_dir_name(&cwd).unwrap());
    let newest = || {
        let path = pick_jsonl(&dir).unwrap();
        path.file_stem().unwrap().to_string_lossy().into_owned()
    };
    let first = newest();
    block_on(b.session_restart(p, w, true)).unwrap();
    let cleared = row();
    assert_eq!(cleared.session_id, None);
    assert_eq!(cleared.cleared_id.as_deref(), Some(first.as_str()));
    let second = newest();
    assert_ne!(second, first, "the fresh start wrote a new conversation");
    block_on(b.session_restart(p, w, false)).unwrap();
    let resumed = row();
    assert_eq!(resumed.session_id.as_deref(), Some(second.as_str()));
    assert_eq!(resumed.cleared_id.as_deref(), Some(first.as_str()));
}

/// A hook rewriting the state a lane already has (a heartbeat) tells nothing, in the
/// active project or another: the poll stays quiet until something the rail shows changes.
#[test]
fn a_same_state_hook_write_tells_nothing() {
    let s = real(&World::standard());
    // The launch creates `other-proj`'s DB, so the baseline already has it.
    block_on(
        s.keitora
            .sessions
            .session_launch("other-proj", "other-proj", false),
    )
    .unwrap();
    (s.tick)();
    let mut rx = s.keitora.subscribe();
    (s.set_hook)("proj", "alpha", keitora_surfaces::SessionState::Busy);
    (s.set_hook)(
        "shared-tools",
        "bravo",
        keitora_surfaces::SessionState::Waiting,
    );
    (s.tick)();
    let told = received(&mut rx);
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, keitora_surfaces::Event::SessionsChanged)),
        "{told:?}"
    );
}

/// A backend on `home` whose settings services are the test fakes: no version probe of a
/// real tool, no network fetch, no check schedule.
pub(crate) fn quiet(home: Home, opener: Arc<dyn Opener>) -> Live {
    Live::with_settings(home, opener, settings::parts(Arc::default()))
}

/// [`quiet`] whose sessions run on `host`.
pub(crate) fn quiet_sessions(
    home: Home,
    opener: Arc<dyn Opener>,
    host: Option<crate::sessions::HostParts>,
) -> Live {
    quiet_sessions_tuned(
        home,
        opener,
        host,
        crate::sessions::fake::quick_tuning(Arc::default()),
    )
}

/// [`quiet_sessions`] whose recovery runs with `tuning`.
pub(crate) fn quiet_sessions_tuned(
    home: Home,
    opener: Arc<dyn Opener>,
    host: Option<crate::sessions::HostParts>,
    tuning: crate::sessions::SessionTuning,
) -> Live {
    Live::with_parts(home, opener, settings::parts(Arc::default()), host, tuning)
}

#[test]
fn a_panicking_job_answers_failed_and_the_worker_carries_on() {
    let (worker, _thread) = Worker::spawn("test-worker");
    let boom: Result<(), BackendError> = block_on(worker.run(|| panic!("boom")));
    assert!(matches!(boom, Err(BackendError::Failed(_))), "{boom:?}");
    assert_eq!(block_on(worker.run(|| Ok(7))).unwrap(), 7);
}

#[test]
fn the_worker_ends_when_its_backend_is_dropped() {
    let (worker, thread) = Worker::spawn("test-worker");
    let pending = worker.run(|| Ok(1));
    drop(worker);
    assert_eq!(block_on(pending).unwrap(), 1, "queued work still runs");
    thread.join().unwrap();
}

/// Without a session host (the backend `new` builds), nothing runs on a herdr server.
#[test]
fn skeleton_surfaces_answer_empty_or_unavailable() {
    let (backend, _, tmp) = real_backend(&World::standard());
    let s = subject(backend, tmp);
    let b = &s.keitora;
    assert!(block_on(b.sessions.daemon_list_sessions())
        .unwrap()
        .is_empty());
    assert!(block_on(b.settings.health_list()).unwrap().is_empty());
    assert!(block_on(b.sessions.drives_list("proj-core"))
        .unwrap()
        .is_empty());
    let unavailable = |r: Result<(), BackendError>| matches!(r, Err(BackendError::Unavailable(_)));
    assert!(unavailable(block_on(
        b.sessions.session_terminate("proj-core", "proj")
    )));
    assert!(unavailable(block_on(b.sessions.daemon_restart())));
}

/// Without the live flows and an update pane, a run is refused as unavailable and nothing pretends to
/// run; closing still answers (nothing runs to close), there are no live sessions to list,
/// and no perf sample is ever read before a subscription.
#[test]
fn the_update_pane_flows_without_a_pane() {
    // No herdr server: no session host, so no update pane.
    let (backend, _, _tmp) = real_backend(&World::standard());
    let b = &*backend;
    let r = block_on(b.agent_update_run(CliKind::Codex)).map(drop);
    assert!(matches!(r, Err(BackendError::Unavailable(_))), "{r:?}");
    assert_eq!(block_on(b.agent_updates_status()).unwrap().running, None);
    block_on(b.agent_update_close()).unwrap();
    block_on(b.agent_update_close()).unwrap();
    assert!(block_on(b.agent_update_live_sessions(CliKind::Claude))
        .unwrap()
        .is_empty());
    assert_eq!(
        block_on(b.perf_snapshot()).unwrap(),
        None,
        "nothing sampled before a subscription"
    );
}

#[test]
fn no_herdr_server_runs_so_its_status_says_it_never_started() {
    let (backend, _, tmp) = real_backend(&World::standard());
    let s = subject(backend, tmp);
    let b = &s.keitora;
    assert_eq!(
        block_on(b.sessions.daemon_status()).unwrap(),
        DaemonInfo::never_started()
    );
    assert!(!block_on(b.sessions.daemon_stats()).unwrap().running);
}

#[test]
fn a_project_s_first_hook_row_tells_sessions_changed() {
    let (b, _, tmp) = real_backend(&World::standard());
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    let sb = th_of(&tmp);
    sb.write_hook(
        "other-proj",
        "other-proj",
        keitora_surfaces::SessionState::Busy,
    )
    .unwrap();
    b.poll_sessions_once();
    let mut told = 0;
    while let Ok(e) = rx.try_recv() {
        told += usize::from(matches!(e, Event::SessionsChanged));
    }
    assert_eq!(told, 1);
}

/// The poll tells the banner of a drive change made by a CLI: the baseline tells nothing,
/// a bind and a pause each tell that project only, and a tick with no write tells nothing.
#[test]
fn the_poll_tells_drives_changed_for_the_project_a_cli_wrote() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    let mut rx = b.subscribe();
    b.poll_sessions_once();
    let drives = |rx: &mut keitora_surfaces::EventReceiver| -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|e| match e {
                Event::DrivesChanged { project } => Some(project),
                _ => None,
            })
            .collect()
    };
    assert!(drives(&mut rx).is_empty(), "the baseline tells nothing");
    sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
    b.poll_sessions_once();
    assert_eq!(drives(&mut rx), ["proj-core"]);
    b.poll_sessions_once();
    assert!(drives(&mut rx).is_empty(), "no write, nothing told");
    #[allow(clippy::disallowed_methods)] // the sandbox's own DB, as the CLI writes it
    let cli = LocalStore::open(&sb.task_db("proj").to_string_lossy()).unwrap();
    cli.drive_set_paused("alpha", true).unwrap();
    b.poll_sessions_once();
    assert_eq!(drives(&mut rx), ["proj-core"]);
}

#[test]
fn an_unreadable_registry_skips_a_tick_and_keeps_the_last_view() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    let registry = std::fs::read(sb.registry()).unwrap();
    std::fs::write(sb.registry(), "not toml [").unwrap();
    b.poll_sessions_once();
    std::fs::write(sb.registry(), &registry).unwrap();
    b.poll_sessions_once();
    let mut told = 0;
    while let Ok(e) = rx.try_recv() {
        told += usize::from(matches!(e, Event::SessionsChanged));
    }
    assert_eq!(
        told, 0,
        "a failed read is not a change, and nothing changed"
    );
    sb.write_hook("proj", "alpha", keitora_surfaces::SessionState::Waiting)
        .unwrap();
    b.poll_sessions_once();
    assert!(matches!(rx.try_recv(), Ok(Event::SessionsChanged)));
    assert_eq!(b.session_poll_panics(), 0);
}

// ── Registry refresh ─────────────────────────────────────────────────────────

/// How many `ProjectsChanged` the receiver holds, and the projects its `DrivesChanged` name.
fn projects_told(rx: &mut keitora_surfaces::EventReceiver) -> (usize, Vec<String>) {
    let (mut told, mut drives) = (0, Vec::new());
    while let Ok(e) = rx.try_recv() {
        match e {
            Event::ProjectsChanged => told += 1,
            Event::DrivesChanged { project } => drives.push(project),
            _ => {}
        }
    }
    (told, drives)
}

/// Append a line to `path` (its length moves, so a write within one timestamp tick still
/// shows).
fn touch(path: &std::path::Path, line: &str) {
    let mut text = std::fs::read_to_string(path).unwrap();
    text.push_str(line);
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_baseline_tick_and_a_quiet_tick_tell_no_projects_changed() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let mut rx = b.subscribe();
    b.poll_sessions_once();
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx), (0, vec![]));
}

#[test]
fn a_rewritten_registry_tells_projects_changed_once() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    touch(&sb.registry(), "\n");
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 1);
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0, "no write, nothing told");
}

#[test]
fn a_changed_project_keitora_toml_tells_projects_changed() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    touch(
        &sb.root()
            .join("repos")
            .join("other-proj")
            .join("keitora.toml"),
        "# edited by hand\n",
    );
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 1);
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0);
}

#[test]
fn projects_changed_also_tells_drives_changed_for_every_project() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    touch(&sb.registry(), "\n");
    b.poll_sessions_once();
    let (told, mut drives) = projects_told(&mut rx);
    drives.sort();
    assert_eq!(told, 1);
    assert_eq!(drives, ["other-proj", "proj-core", "shared-tools"]);
}

/// A tick whose projects and one project's drives both moved tells that project's
/// `DrivesChanged` once, not twice.
#[test]
fn projects_and_drives_moving_together_tell_each_project_s_drives_once() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    sb.bind_drive("proj", "proj", "alpha", 0).unwrap();
    touch(&sb.registry(), "\n");
    b.poll_sessions_once();
    let (told, mut drives) = projects_told(&mut rx);
    drives.sort();
    assert_eq!(told, 1);
    assert_eq!(drives, ["other-proj", "proj-core", "shared-tools"]);
}

/// The app's own registry writes tell their own events: the next tick tells no
/// `ProjectsChanged` for them, while a write from outside the app still does.
#[test]
fn an_app_registry_write_tells_no_projects_changed_but_an_outside_one_does() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    block_on(b.set_active_project("other-proj")).unwrap();
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0, "setting the active project");
    let mut order: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    order.reverse();
    block_on(b.reorder_projects(&order)).unwrap();
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0, "reordering the projects");
    block_on(b.remove_project("shared-tools")).unwrap();
    assert_eq!(
        projects_told(&mut rx).0,
        1,
        "removing a project tells its own"
    );
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0, "removing a project");
    touch(&sb.registry(), "\n");
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 1, "a write from outside the app");
    assert_eq!(b.session_poll_panics(), 0);
}

/// A project added from the CLI and an app reorder within one tick: the reorder doesn't
/// take the CLI's write as its own, so the next tick still tells `ProjectsChanged`.
#[test]
fn an_outside_write_before_an_app_write_in_one_tick_is_still_told() {
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    let repo = sb.root().join("repos").join("my-game");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    #[allow(clippy::disallowed_methods)]
    keitora_core::projects::registry::register_at(
        &sb.registry(),
        &repo.to_string_lossy(),
        &sb.path_roots(),
    )
    .unwrap();
    let mut order: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    order.reverse();
    block_on(b.reorder_projects(&order)).unwrap();
    b.poll_sessions_once();
    let (told, drives) = projects_told(&mut rx);
    assert_eq!(told, 1, "the CLI's add is told");
    assert!(drives.iter().any(|p| p == "my-game"), "{drives:?}");
    assert_eq!(b.session_poll_panics(), 0);
}

/// Removing a project that isn't the active one still refreshes every project-wide read
/// (the overview and the sessions drop its lanes), not only the order.
#[test]
fn removing_a_project_that_is_not_active_tells_projects_changed() {
    let (b, _, _tmp) = real_backend(&World::standard());
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    assert_ne!(
        block_on(b.current_project()).unwrap().map(|p| p.name),
        Some("shared-tools".to_string())
    );
    block_on(b.remove_project("shared-tools")).unwrap();
    assert_eq!(projects_told(&mut rx).0, 1);
}

#[test]
fn an_unreadable_registry_still_tells_projects_changed_when_its_file_changed_and_never_panics() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    let registry = std::fs::read(sb.registry()).unwrap();
    std::fs::write(sb.registry(), "not toml [").unwrap();
    b.poll_sessions_once();
    assert_eq!(
        projects_told(&mut rx),
        (1, vec![]),
        "the file moved; no project can be named"
    );
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 0, "still broken, but unchanged");
    std::fs::write(sb.registry(), &registry).unwrap();
    b.poll_sessions_once();
    assert_eq!(projects_told(&mut rx).0, 1, "repaired");
    assert_eq!(b.session_poll_panics(), 0);
}

#[test]
fn a_project_added_from_the_cli_appears_after_the_next_tick() {
    // The CLI's summary resolves Keitora's home from the environment: a temp one here.
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    let repo = sb.root().join("repos").join("my-game");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    // As the keitora CLI registers a project, into the Test home's own registry.
    #[allow(clippy::disallowed_methods)]
    keitora_core::projects::registry::register_at(
        &sb.registry(),
        &repo.to_string_lossy(),
        &sb.path_roots(),
    )
    .unwrap();
    b.poll_sessions_once();
    let (told, drives) = projects_told(&mut rx);
    assert_eq!(told, 1);
    assert!(drives.iter().any(|p| p == "my-game"), "{drives:?}");
    let names: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert!(names.iter().any(|n| n == "my-game"), "{names:?}");
}

#[test]
fn the_session_poll_timer_ends_when_its_stop_sender_goes() {
    // Production's path (a test build's drop also quiets the backend explicitly): the
    // timer ends on the channel disconnecting, long before its period.
    let poller = Poller::new();
    let (stop, timer) = poller.spawn(
        std::sync::Weak::new(),
        |_| true,
        std::time::Duration::from_secs(3600),
        None,
    );
    drop(stop);
    timer.join().unwrap();
}

/// The after-tick hook queues one quit check at a time: a second tick before the first
/// check started queues nothing, one after it queues the next.
#[test]
fn the_quit_hook_queues_one_check_at_a_time() {
    let jobs: Arc<Mutex<Vec<Job>>> = Arc::default();
    let q = Arc::clone(&jobs);
    let hook = super::quit_hook(std::sync::Weak::new(), std::sync::Weak::new(), move |job| {
        q.lock().unwrap().push(job);
        true
    });
    hook();
    hook();
    assert_eq!(jobs.lock().unwrap().len(), 1);
    let first = jobs.lock().unwrap().pop().unwrap();
    first();
    hook();
    hook();
    assert_eq!(jobs.lock().unwrap().len(), 1);
    // A queue that refuses leaves room for the next try.
    let refused = super::quit_hook(std::sync::Weak::new(), std::sync::Weak::new(), |_| false);
    refused();
    let tried = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let t = Arc::clone(&tried);
    let counting = super::quit_hook(std::sync::Weak::new(), std::sync::Weak::new(), move |_| {
        t.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    });
    counting();
    counting();
    assert_eq!(tried.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[test]
fn the_session_poll_ends_with_its_backend() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let thread = b.take_poll_thread().unwrap();
    drop(b);
    thread.join().unwrap();
}

#[test]
fn a_test_home_is_deleted_only_once_its_backend_is_quiet() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (b, _, tmp) = real_backend(&World::standard());
    let root = tmp.path().to_path_buf();
    // Work still queued on the worker when the Test home goes (a poll tick, say).
    let done = Arc::new(AtomicBool::new(false));
    let d = Arc::clone(&done);
    let _queued = b.job(move |_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        d.store(true, Ordering::SeqCst);
        Ok(())
    });
    drop(tmp);
    assert!(done.load(Ordering::SeqCst), "the queued work ran first");
    assert!(
        b.take_poll_thread().is_none(),
        "the poll was stopped and joined"
    );
    assert!(!root.exists(), "then the sandbox went");
}

#[test]
fn a_tick_queued_after_quiesce_reads_nothing() {
    let (b, _, tmp) = real_backend(&World::standard());
    // A test holding the timer's handle: quiesce can't join it, so a late tick may queue.
    let _timer = b.take_poll_thread().unwrap();
    let mut rx = b.subscribe();
    b.quiesce();
    th_of(&tmp)
        .write_hook("proj", "alpha", keitora_surfaces::SessionState::Waiting)
        .unwrap();
    b.poll_sessions_once();
    let told: Vec<Event> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        !told.iter().any(|e| matches!(e, Event::SessionsChanged)),
        "{told:?}"
    );
}

#[test]
fn a_hook_row_for_an_unconfigured_worktree_is_not_shown() {
    let (b, _, tmp) = real_backend(&World::standard());
    th_of(&tmp)
        .write_hook("proj", "ghost", keitora_surfaces::SessionState::Busy)
        .unwrap();
    let sessions = block_on(b.sessions_list()).unwrap();
    assert!(!sessions.is_empty());
    assert!(sessions.iter().all(|s| s.worktree != "ghost"));
}

#[test]
fn an_active_project_no_hook_has_written_has_no_sessions() {
    let s = real(&World::standard().with_active(Some("other-proj")));
    assert!(block_on(s.keitora.sessions.sessions_list())
        .unwrap()
        .is_empty());
}

#[test]
fn opening_resolves_the_folder_from_the_registry_and_hands_shells_the_run_settings_env() {
    let (b, opener, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    block_on(b.reveal_project_root("proj")).unwrap();
    block_on(b.open_worktree_folder("proj", "alpha")).unwrap();
    block_on(b.open_worktree_shell("proj", "proj")).unwrap();
    let calls = opener.calls();
    let repo = sb.root().join("repos").join("proj");
    assert_eq!(calls[0], Opened::Path(repo.clone()));
    let Opened::Path(alpha) = &calls[1] else {
        panic!("{calls:?}")
    };
    assert!(alpha.ends_with("alpha"), "{}", alpha.display());
    let Opened::Shell { dir, env } = &calls[2] else {
        panic!("{calls:?}")
    };
    assert_eq!(
        std::fs::canonicalize(dir).unwrap(),
        std::fs::canonicalize(&repo).unwrap()
    );
    // A shell carries the Keitora homes the Run settings name, and nothing else of the panes'.
    let homes: Vec<(&'static str, std::ffi::OsString)> = vec![
        (keitora_tasks::KEITORA_HOME_ENV, sb.home().into_os_string()),
        (
            keitora_tasks::CONFIG_HOME_ENV,
            sb.config_home().into_os_string(),
        ),
    ];
    assert_eq!(*env, homes);
}

#[test]
fn opening_refuses_unknown_projects_and_worktrees() {
    let (b, opener, _tmp) = real_backend(&World::standard());
    let err = block_on(b.reveal_project_root("gone")).unwrap_err();
    assert!(matches!(err, BackendError::NotFound(_)), "{err:?}");
    let err = block_on(b.open_worktree_shell("gone", "proj")).unwrap_err();
    assert!(matches!(err, BackendError::NotFound(_)), "{err:?}");
    // `charlie` is configured but has no folder; `bravo` belongs to another project.
    for wt in ["charlie", "bravo"] {
        let err = block_on(b.open_worktree_folder("proj", wt)).unwrap_err();
        assert!(matches!(err, BackendError::Invalid(_)), "{wt}: {err:?}");
    }
    assert!(opener.calls().is_empty());
}

#[test]
fn reordering_skips_a_project_whose_config_cannot_load() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    let repo = sb.root().join("repos").join("broken");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("keitora.toml"), "not = [valid toml").unwrap();
    let mut registry = UserConfig::load_from(&sb.registry()).unwrap();
    registry.register("broken", repo);
    #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
    registry.save_to(&sb.registry()).unwrap();
    let order: Vec<String> = ["other-proj", "shared-tools", "proj"]
        .map(String::from)
        .to_vec();
    block_on(b.reorder_projects(&order)).unwrap();
    let keys: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(keys, order);
}

#[test]
fn a_live_project_without_a_committed_config_reads_its_drives() {
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
    let repo = UserConfig::load_from(&sb.registry()).unwrap().projects["proj"]
        .path
        .clone();
    std::fs::remove_file(repo.join("keitora.toml")).unwrap();
    // The Test home's rails refuse a file-less project, so the home is built over its
    // folders directly.
    let data = sb.data();
    std::fs::create_dir_all(&data).unwrap();
    let b = quiet(
        Home::on_dirs(
            sb.registry(),
            LiveDirs::default(),
            &data,
            crate::real::HostEnv::for_tests(),
        )
        .unwrap(),
        Arc::new(RecordingOpener::default()),
    );
    let names: Vec<String> =
        block_on(b.job(|s| Ok(crate::poll::task_dbs(&s.configs_by_key(&s.load()?)))))
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    for name in names {
        let drives = block_on(b.drives_list(&name));
        assert!(drives.is_ok(), "{name}: {drives:?}");
    }
    b.quiesce();
}

#[test]
fn a_registry_that_cannot_be_read_never_announces_no_project() {
    let (b, _, tmp) = real_backend(&World::standard());
    let sb = th_of(&tmp);
    let mut rx = b.subscribe();
    let state = State::new(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
    );
    std::fs::write(sb.registry(), "not = [valid toml").unwrap();
    let (tx, mut own) = futures::channel::mpsc::unbounded();
    state.subscribers.lock().unwrap().push(tx);
    state.emit(registry::PROJECT_CHANGED, serde_json::Value::Null);
    state.emit(registry::PROJECTS_REORDERED, serde_json::Value::Null);
    state.emit(registry::WORKTREES_CHANGED, serde_json::Value::Null);
    assert_eq!(own.try_recv().unwrap(), Event::WorktreesChanged);
    assert!(own.try_recv().is_err(), "nothing else was announced");
    assert!(block_on(b.list_projects()).is_err());
    assert!(rx.try_recv().is_err());
}

// ── Activity, perf and the herdr server's surfaces ───────────────────────────

/// The events `rx` has received so far.
fn received(rx: &mut keitora_surfaces::EventReceiver) -> Vec<Event> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

fn refuses_server_actions(b: &Live) {
    let mut rx = b.subscribe();
    for r in [
        block_on(b.daemon_restart()),
        block_on(b.stop_all_sessions()),
        block_on(b.reveal_daemon_log()),
    ] {
        let err = r.unwrap_err();
        assert!(
            matches!(&err, BackendError::Unavailable(m) if m.contains("no private herdr server")),
            "{err:?}"
        );
    }
    let told = received(&mut rx);
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, Event::DaemonStatus(_) | Event::DaemonRecovery(_))),
        "{told:?}"
    );
}

#[test]
fn server_actions_refuse_without_a_private_server_on_a_test_home() {
    let (b, _, _tmp) = real_backend(&World::standard());
    refuses_server_actions(&b);
}

#[test]
fn recovery_is_healthy_and_resuming_is_a_no_op_without_a_server() {
    let (b, _, _tmp) = real_backend(&World::standard());
    assert_eq!(
        block_on(b.daemon_recovery()).unwrap(),
        keitora_surfaces::DaemonRecovery::healthy()
    );
    block_on(b.recovery_resume_now()).unwrap();
    assert!(block_on(b.health_list()).unwrap().is_empty());
}

#[test]
fn a_home_on_a_root_tails_no_ubt_log_and_scans_no_process() {
    let th = TestHome::temp(&World::standard());
    let home = Home::new(&th.run_settings().unwrap()).unwrap();
    // Under one root the Run settings name no OS local data, so no UBT log: never the user's.
    assert_eq!(home.ubt_log, None);
    assert!(!home.scan_processes);
}

#[test]
fn a_build_in_the_home_s_ubt_log_lights_its_worktree_lane() {
    let sb = TestHome::temp(&World::standard());
    let data = sb.data();
    std::fs::create_dir_all(&data).unwrap();
    let mut home = Home::on_dirs(
        sb.registry(),
        LiveDirs {
            ubt_log: Some(sb.ubt_log()),
            ..LiveDirs::default()
        },
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    home.scan_processes = false;
    let b = quiet(home, Arc::new(RecordingOpener::default()));
    let alpha = keitora_tasks::strip_extended_prefix_str(
        &sb.root()
            .join("repos")
            .join("proj-wt")
            .join("alpha")
            .canonicalize()
            .unwrap()
            .to_string_lossy(),
    );
    let uproject = format!(r"{alpha}\MyGame.uproject");
    let log = [
        "Log started at 01/01/2026 12:00:00 (2026-01-01T12:00:00Z)".to_string(),
        format!(
            r"Command line: C:\UE\UnrealBuildTool.dll MyGameEditor Win64 Development -Project={uproject} -Progress"
        ),
        "Building UnrealEditor - MyGameEditor - Win64 - Development".to_string(),
        "Using Unreal Build Accelerator local executor to run 130 action(s)".to_string(),
        "[1/130] Compile [x64] Module.MyGame.1.cpp".to_string(),
        "[2/130] Compile [x64] Module.MyGame.2.cpp".to_string(),
        String::new(),
    ]
    .join("\n");
    std::fs::write(sb.ubt_log(), log).unwrap();
    let rows = block_on(b.worktree_activity()).unwrap();
    let lane = rows.iter().find(|r| r.worktree == "alpha").unwrap();
    let build = lane
        .build
        .as_ref()
        .expect("the build is attributed to alpha");
    assert_eq!(build.state, keitora_surfaces::BuildState::Running);
    assert!(lane.working, "a running build works the lane");
    assert!(rows
        .iter()
        .filter(|r| r.worktree != "alpha")
        .all(|r| !r.working));
    b.quiesce();
}

/// Remove alpha's root workflow file and put a nested one in its place, recording alpha's
/// own branch, so only a discovery walk can find it.
fn nest_alpha_workflow(sb: &TestHome) {
    let alpha = sb.root().join("repos").join("proj-wt").join("alpha");
    let _ = std::fs::remove_file(alpha.join("WORKFLOW_STATE.json"));
    let dir = alpha.join("plans").join("x");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("WORKFLOW_STATE.json"),
        r#"{"stage":"testing","branch":"alpha"}"#,
    )
    .unwrap();
}

#[test]
fn a_nested_workflow_file_is_announced_once_discovery_finishes() {
    let (b, _, tmp) = real_backend(&World::standard());
    nest_alpha_workflow(&th_of(&tmp));
    let mut rx = b.subscribe();
    let first = block_on(b.worktree_activity()).unwrap();
    let alpha = first.iter().find(|r| r.worktree == "alpha").unwrap();
    assert!(alpha.workflow.is_none(), "the read never walks");
    b.quiesce();
    let told = received(&mut rx);
    assert!(
        told.iter().any(|e| matches!(e, Event::ActivityChanged)),
        "{told:?}"
    );
    let again = block_on(b.worktree_activity()).unwrap();
    let alpha = again.iter().find(|r| r.worktree == "alpha").unwrap();
    assert_eq!(
        alpha.workflow.as_ref().map(|w| w.stage.as_str()),
        Some("testing")
    );
    b.quiesce();
}

#[test]
fn nothing_is_announced_once_the_backend_is_dropped() {
    let (b, _, tmp) = real_backend(&World::standard());
    nest_alpha_workflow(&th_of(&tmp));
    let mut rx = b.subscribe();
    block_on(b.worktree_activity()).unwrap();
    let state = Arc::downgrade(&b.state);
    b.state.drain_activity_discovery();
    let _ = received(&mut rx);
    drop(tmp);
    drop(b);
    assert!(state.upgrade().is_none(), "the hook holds no strong state");
    assert!(received(&mut rx).is_empty());
}

#[test]
fn a_switch_with_a_transcript_is_invalid() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let refused = block_on(b.transfer(
        "proj",
        "alpha",
        CliKind::Codex,
        keitora_surfaces::transfer::TransferMode::Switch,
        Some("{}".into()),
    ));
    assert_eq!(
        refused.unwrap_err(),
        BackendError::Invalid("a switch carries no transcript".into())
    );
}

#[test]
fn a_perf_watch_renews_the_lease_before_its_start_runs() {
    let (b, _, _tmp) = real_backend(&World::standard());
    // Hold the worker, as slow work ahead of the start would.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let busy = b.job(move |_| {
        let _ = held.recv();
        Ok(())
    });
    let lease = b.perf_watch();
    assert!(
        b.state.perf.lease.is_active(std::time::Instant::now()),
        "renewed while the start still waits"
    );
    release.send(()).unwrap();
    block_on(busy).unwrap();
    drop(lease);
}

/// Wait up to `limit` for `done`, polling.
fn perf_wait(limit: std::time::Duration, what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + limit;
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} within {limit:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Let every job queued on the worker so far run.
fn perf_flush(b: &Live) {
    block_on(b.job(|_| Ok(()))).unwrap();
}

#[test]
fn a_perf_watch_starts_sampling_and_tells() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let mut rx = b.subscribe();
    let lease = b.perf_watch();
    // No renewal by hand: the poll renews the sampler's lease while the watch is held,
    // past the 10 s a first sample can take on a loaded machine.
    let limit = std::time::Duration::from_secs(30);
    perf_wait(limit, "a sample", || {
        block_on(b.perf_snapshot()).unwrap().is_some()
    });
    let snap = block_on(b.perf_snapshot()).unwrap().unwrap();
    assert!(snap.machine.mem_total > 0);
    assert!(received(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::PerfSnapshot)));
    let shared = Arc::clone(&b.state.perf);
    drop(b);
    assert!(
        !shared.lease.is_active(std::time::Instant::now()),
        "released with the backend"
    );
    drop(lease);
}

#[test]
fn dropping_the_last_watch_stops_sampling_and_clears_the_snapshot() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let lease = b.perf_watch();
    let limit = std::time::Duration::from_secs(30);
    perf_wait(limit, "a sample", || {
        block_on(b.perf_snapshot()).unwrap().is_some()
    });
    drop(lease);
    assert!(
        !b.state.perf.lease.is_active(std::time::Instant::now()),
        "released at once"
    );
    perf_wait(limit, "the sampler stopping", || {
        !b.state
            .perf
            .running
            .load(std::sync::atomic::Ordering::SeqCst)
    });
    assert_eq!(block_on(b.perf_snapshot()).unwrap(), None);
}

#[test]
fn a_second_watch_keeps_sampling_until_both_drop() {
    let (b, _, _tmp) = real_backend(&World::standard());
    let first = b.perf_watch();
    let second = b.perf_watch();
    perf_flush(&b);
    let running = || {
        b.state
            .perf
            .running
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    assert!(running(), "started on the worker");
    drop(first);
    perf_flush(&b);
    assert!(
        b.state.perf.lease.is_active(std::time::Instant::now()),
        "one watch still holds it"
    );
    assert!(running());
    drop(second);
    assert!(!b.state.perf.lease.is_active(std::time::Instant::now()));
    perf_wait(
        std::time::Duration::from_secs(30),
        "the sampler stopping",
        || !running(),
    );
}

// ── Diff ─────────────────────────────────────────────────────────────────────

/// A concrete real backend (not behind the trait) on a fresh standard Test home.
fn concrete() -> (Arc<Live>, HomeDir) {
    let (b, _, tmp) = real_backend(&World::standard());
    (b, tmp)
}

/// Wait for the real backend's watcher count on `proj/alpha` to reach `n`: up to 10 s, as
/// the acquire queues behind whatever the worker is doing on a loaded machine.
fn watchers_reach(b: &Live, n: usize) -> bool {
    for _ in 0..2000 {
        if b.diff_watchers("proj", "alpha") == n {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[test]
fn the_test_home_s_changed_worktree_shows_every_kind_of_change() {
    use keitora_surfaces::diff::DiffStatus::*;
    let (b, _tmp) = concrete();
    let rows = block_on(b.diff.diff_summary("proj", "alpha", true)).unwrap();
    let status = |path: &str| rows.iter().find(|r| r.path == path).map(|r| r.status);
    assert_eq!(status("src/timer.rs"), Some(Added));
    assert_eq!(status("src/clock.rs"), Some(Modified));
    assert_eq!(status("docs/retired.md"), Some(Deleted));
    assert_eq!(status("notes/draft-plan.md"), Some(Untracked));
    let renamed = rows.iter().find(|r| r.path == "src/panel.ts").unwrap();
    assert_eq!(renamed.status, Renamed);
    assert_eq!(renamed.old_path.as_deref(), Some("src/old_panel.ts"));
    // The committed rows have the commit only: no untracked file, and clock.rs without its
    // uncommitted edit (fewer added lines).
    let committed = block_on(b.diff.diff_committed("proj", "alpha", true)).unwrap();
    assert!(committed.iter().all(|r| r.status != Untracked));
    let full = rows.iter().find(|r| r.path == "src/clock.rs").unwrap();
    let only = committed.iter().find(|r| r.path == "src/clock.rs").unwrap();
    assert!(full.added > only.added, "{full:?} vs {only:?}");
    // A Rust file's diff carries highlight spans.
    let q = keitora_surfaces::diff::FileDiffQuery::for_row(full, true);
    let d = block_on(b.diff.file_diff("proj", "alpha", &q)).unwrap();
    assert!(d
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .any(|l| l.spans.is_some()));
    // The main worktree is clean.
    assert!(block_on(b.diff.diff_summary("proj", "proj", true))
        .unwrap()
        .is_empty());
}

#[test]
fn a_set_base_reads_straight_back_and_a_bad_one_empties_the_diff() {
    use keitora_surfaces::diff::{Compare, DiffBase};
    let (b, _tmp) = concrete();
    let mut rx = b.subscribe();
    // Warm the base cache first, so the read-back proves the write invalidated it.
    let auto = block_on(b.diff.diff_base("proj", "alpha")).unwrap();
    assert_eq!(
        (auto.ref_name.as_str(), auto.compare),
        ("main", Compare::MergeBase)
    );
    let tip = DiffBase::Ref {
        name: "main".into(),
    };
    block_on(b.diff.set_diff_base("proj", "alpha", Some(tip))).unwrap();
    let got = block_on(b.diff.diff_base("proj", "alpha")).unwrap();
    assert_eq!((got.ref_name.as_str(), got.compare), ("main", Compare::Tip));
    let events = keitora_surfaces::contract::drain_told(&mut rx);
    assert_eq!(events, [Event::DiffBaseChanged { key: "proj".into() }]);
    let gone = DiffBase::Ref {
        name: "gone".into(),
    };
    block_on(b.diff.set_diff_base("proj", "alpha", Some(gone))).unwrap();
    let bad = block_on(b.diff.diff_base("proj", "alpha")).unwrap();
    assert_eq!(bad.error.as_deref(), Some("base ref 'gone' not found"));
    assert!(block_on(b.diff.diff_summary("proj", "alpha", true))
        .unwrap()
        .is_empty());
    block_on(b.diff.set_diff_base("proj", "alpha", None)).unwrap();
    assert!(!block_on(b.diff.diff_summary("proj", "alpha", true))
        .unwrap()
        .is_empty());
}

#[test]
fn watch_guards_follow_the_worker_and_outlive_the_backend_harmlessly() {
    let (b, _tmp) = concrete();
    let g1 = b.diff.diff_watch("proj", "alpha");
    let g2 = b.diff.diff_watch("proj", "alpha");
    assert!(watchers_reach(&b, 2));
    drop(g1);
    assert!(watchers_reach(&b, 1));
    // An unknown worktree's guard holds nothing and releases nothing.
    drop(b.diff.diff_watch("proj", "zulu"));
    drop(g2);
    assert!(watchers_reach(&b, 0));
    let late = b.diff.diff_watch("proj", "alpha");
    drop(b);
    drop(late);
}

#[test]
fn the_revision_holds_while_watched_and_moves_while_not() {
    let (b, _tmp) = concrete();
    // Unwatched: a fresh value every read, so a poll always re-reads.
    let first = block_on(b.diff.diff_revision("proj", "alpha")).unwrap();
    let second = block_on(b.diff.diff_revision("proj", "alpha")).unwrap();
    assert_ne!(first, second);
    let _guard = b.diff.diff_watch("proj", "alpha");
    assert!(watchers_reach(&b, 1));
    let _ = block_on(b.diff.diff_summary("proj", "alpha", true)).unwrap();
    let x = block_on(b.diff.diff_revision("proj", "alpha")).unwrap();
    let y = block_on(b.diff.diff_revision("proj", "alpha")).unwrap();
    assert_eq!(x, y);
}

#[test]
fn a_base_set_after_a_call_resolved_is_read_afresh_on_a_cache_miss() {
    use keitora_surfaces::diff::DiffBase;
    let (b, _tmp) = concrete();
    let registry = b.registry_path();
    let user = keitora_tasks::UserConfig::load_from(&registry).unwrap();
    // A call resolved its target with the base still automatic...
    let t = crate::diff::target(&user, &b.state.view, "proj", "alpha").unwrap();
    assert_eq!(crate::diff::spec(&t), keitora_tasks::DiffBase::Auto);
    // ...then a base is set before its git work misses the cache: it reads the new one.
    let tip = DiffBase::Ref {
        name: "main".into(),
    };
    block_on(b.diff.set_diff_base("proj", "alpha", Some(tip))).unwrap();
    assert_eq!(
        crate::diff::spec(&t),
        keitora_tasks::DiffBase::Ref {
            name: "main".into()
        }
    );
}

#[test]
fn the_main_worktree_diffs_even_when_it_is_not_listed() {
    let (b, _tmp) = concrete();
    let registry = b.registry_path();
    let user = keitora_tasks::UserConfig::load_from(&registry).unwrap();
    let roots = crate::registry_view::roots_beside(&registry);
    let main = keitora_tasks::effective_config(&user.projects["proj"], &roots)
        .unwrap()
        .main_worktree();
    assert!(crate::diff::target(&user, &b.state.view, "proj", &main).is_ok());
}

// ── Tasks ────────────────────────────────────────────────────────────────────

fn tasks_backend() -> (Arc<Live>, HomeDir) {
    let (b, _, tmp) = real_backend(&World::standard().with_tasks());
    (b, tmp)
}

fn rewrite_proj_toml(tmp: &tempfile::TempDir, edit: impl Fn(&str) -> String) {
    let file = th_of(tmp)
        .root()
        .join("repos")
        .join("proj")
        .join("keitora.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, edit(&text)).unwrap();
}

#[test]
fn a_task_write_tells_the_rail_once() {
    let (b, _tmp) = tasks_backend();
    b.poll_sessions_once();
    let mut rx = b.subscribe();
    block_on(b.task_new(
        "A new one",
        "",
        keitora_surfaces::tasks::Priority::Normal,
        vec![],
    ))
    .unwrap();
    b.poll_sessions_once();
    let told = received(&mut rx);
    let tasks = told
        .iter()
        .filter(|e| matches!(e, Event::TasksChanged))
        .count();
    assert_eq!(tasks, 1, "{told:?}");
}

#[test]
fn a_github_task_store_is_not_served() {
    let (b, tmp) = tasks_backend();
    rewrite_proj_toml(&tmp, |t| {
        t.replacen("[tasks]\n", "[tasks]\nbackend = \"github\"\n", 1)
    });
    let r = block_on(b.board_snapshot());
    assert!(matches!(r, Err(BackendError::Unavailable(_))), "{r:?}");
}

// ── Turn replies from agent transcripts ──────────────────────────────────────

/// When the fixture's turn was delivered (unix ms) and its transcript lines' timestamp,
/// half a second later.
const TURN_AT_MS: i64 = 1_800_000_000_000;
const TURN_LINE_AT: &str = "2027-01-15T08:00:00.500Z";

/// A real-projects home over `sb`'s registry with no permission beside it (no live
/// agents), the user's home at `user`, its data folder `data`.
fn transcript_home(sb: &TestHome, user: &Path, data: &Path) -> Home {
    std::fs::create_dir_all(data).unwrap();
    Home::on_dirs(
        sb.registry(),
        LiveDirs {
            user_home: Some(user.to_path_buf()),
            ..LiveDirs::default()
        },
        data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap()
}

fn transcript_test_home(tmp: &tempfile::TempDir, world: &World) -> TestHome {
    TestHome::create(&tmp.path().join("sb"), world).unwrap()
}

fn claude_query(project: &str, worktree: &str) -> keitora_core::status::turns::ReplyQuery {
    keitora_core::status::turns::ReplyQuery {
        key: SessionKey {
            project: project.into(),
            worktree: worktree.into(),
        },
        agent: Some("claude".into()),
        agent_session: None,
        agent_session_kind: None,
        delivered_at_ms: TURN_AT_MS,
        detected_at_ms: TURN_AT_MS + 3_000,
    }
}

/// A Claude transcript for `worktree` under `projects`, written just after the delivery,
/// whose one turn replies `reply`.
fn claude_transcript(projects: &Path, worktree: &Path, reply: &str) {
    let encoded = keitora_core::transfer::transcript::encoded_cwd_dir_name(worktree).unwrap();
    let dir = projects.join(encoded);
    std::fs::create_dir_all(&dir).unwrap();
    let body = format!(
        "{}\n{}\n",
        serde_json::json!({"type": "user", "timestamp": TURN_LINE_AT,
            "message": {"role": "user", "content": "say it"}}),
        serde_json::json!({"type": "assistant", "timestamp": TURN_LINE_AT,
            "message": {"role": "assistant", "content": [{"type": "text", "text": reply}]}}),
    );
    let path = dir.join("s-1.jsonl");
    std::fs::write(&path, body).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(TURN_AT_MS as u64 + 1_000),
        )
        .unwrap();
}

/// On real projects the turn engine reads a hook-less turn's reply from the agent's own
/// transcript: Claude's newest fresh one in the worktree's project folder (the fake agent
/// names no session), the worktree found through the registry.
#[test]
fn real_projects_read_a_turn_s_reply_from_the_claude_transcript() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = transcript_test_home(&tmp, &World::standard());
    let user = tmp.path().join("user");
    let home = transcript_home(&sb, &user, &tmp.path().join("data"));
    let state = State::new(home, Arc::new(RecordingOpener::default()));
    let source = transcript_source(state.home(), &state, &[]).expect("a transcript reader");
    let alpha = state.worktree_dir("proj-core", "alpha").unwrap();
    claude_transcript(
        &user.join(".claude").join("projects"),
        &alpha,
        "from the transcript",
    );
    assert_eq!(
        source.reply(&claude_query("proj-core", "alpha")),
        Ok(keitora_core::status::turns::TurnReply {
            text: "from the transcript".into()
        })
    );
    // A worktree with no transcript, a project the registry doesn't know, and an agent
    // with no transcript reader.
    assert_eq!(
        source.reply(&claude_query("proj-core", "proj")),
        Err(keitora_tasks::transcript::miss::NOT_FOUND)
    );
    assert_eq!(
        source.reply(&claude_query("no-such-proj", "alpha")),
        Err(keitora_tasks::transcript::miss::NOT_FOUND)
    );
    let mut shell = claude_query("proj-core", "alpha");
    shell.agent = Some("shell".into());
    assert_eq!(
        source.reply(&shell),
        Err(keitora_tasks::transcript::miss::NO_PROVIDER_SUPPORT)
    );
    // Once the backend's state is gone, a lookup finds no worktree.
    drop(state);
    assert_eq!(
        source.reply(&claude_query("proj-core", "alpha")),
        Err(keitora_tasks::transcript::miss::NOT_FOUND)
    );
}

/// The transcript folders of a real-projects home: the user's Claude projects folder even
/// without the live-agents permission, Codex's home from `CODEX_HOME` when the app env sets
/// it (else under the user's home), and Antigravity's conversations.
#[test]
fn real_projects_transcript_dirs_need_no_agents_permission_and_honour_codex_home() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = transcript_test_home(&tmp, &World::standard());
    let user = tmp.path().join("user");
    let home = transcript_home(&sb, &user, &tmp.path().join("data"));
    assert!(home.real_projects());
    let dirs = home
        .transcript_dirs(&[])
        .expect("real projects read transcripts");
    assert_eq!(
        dirs.claude_projects,
        Some(user.join(".claude").join("projects"))
    );
    assert_eq!(dirs.codex_home, Some(user.join(".codex")));
    assert_eq!(
        dirs.agy_conversations,
        Some(keitora_core::run::tools::agy_state_dir(&user).join("conversations"))
    );
    let codex = tmp.path().join("codex-elsewhere");
    let env = [("CODEX_HOME".to_string(), codex.clone().into_os_string())];
    assert_eq!(home.transcript_dirs(&env).unwrap().codex_home, Some(codex));
}

/// A worktree's directory by its project's resolved name: the main worktree is the
/// project's root, another its stored path; a name two projects share is no project.
#[test]
fn worktree_dir_resolves_through_the_registry_and_refuses_a_shared_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = transcript_test_home(&tmp, &World::standard());
    let state = State::new(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
    );
    let user = keitora_tasks::UserConfig::load_from(&sb.registry()).unwrap();
    let root = &user.projects["proj"].path;
    let main = state.worktree_dir("proj-core", "proj").unwrap();
    assert!(
        keitora_tasks::path_key::same_path(&main, root),
        "{main:?} vs {root:?}"
    );
    let alpha = state.worktree_dir("proj-core", "alpha").unwrap();
    assert!(alpha.is_dir(), "{alpha:?}");
    assert!(!keitora_tasks::path_key::same_path(&alpha, root));
    let config = state.project_config(&user.projects["proj"]).unwrap();
    assert_eq!(alpha, config.worktree_path("alpha"));
    assert_eq!(state.worktree_dir("no-such-proj", "alpha"), None);

    let tmp2 = tempfile::TempDir::new().unwrap();
    let mut shared = World::standard();
    shared.projects[1].resolved_name = "proj-core".into();
    let sb2 = transcript_test_home(&tmp2, &shared);
    let state2 = State::new(
        Home::new(&sb2.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
    );
    assert_eq!(state2.worktree_dir("proj-core", "proj"), None);
    assert_eq!(state2.project_by_name("proj-core"), None);
}

// ── Settings: dependency setup and agent update tracking ─────────────────────

pub(crate) mod settings {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use keitora_core::deps::fakes::FakeProc;
    use keitora_core::deps::host_fakes::release_installer;
    use keitora_core::deps::manifest::Platform;
    use keitora_surfaces::agent_updates::AgentUpdateState;
    use keitora_surfaces::contract::Saved;
    use keitora_surfaces::providers::ByCli;
    use keitora_surfaces::{BackendError, Event};
    use keitora_surfaces::{CliKind, DepsRunState, DepsTier};
    use keitora_tasks::UserConfig;

    use super::*;
    use crate::settings::{tasks_cli, SettingsParts, Versions};

    /// Every CLI reports the same version.
    pub(crate) struct FixedVersions(pub(crate) &'static str);

    impl Versions for FixedVersions {
        fn installed(
            &self,
            _: &crate::flows::FlowGuard,
            _: keitora_tasks::CliKind,
            _: &str,
        ) -> Option<String> {
            Some(self.0.to_string())
        }
        fn invalidate(&self, _: keitora_tasks::CliKind, _: &str) {}
    }

    /// Fakes for everything that would leave the process: a fake installer and probe,
    /// a fetch that answers a newer release for any URL and counts the calls, no schedule.
    pub(crate) fn parts(fetches: Arc<AtomicUsize>) -> SettingsParts {
        SettingsParts {
            probe_proc: Box::new(FakeProc::version("herdr 0.9.6\n")),
            installer: Some(release_installer()),
            fetch: Arc::new(move |_| {
                fetches.fetch_add(1, Ordering::SeqCst);
                Some(r#"{"version": "1.1.0"}"#.to_string())
            }),
            versions: Arc::new(FixedVersions("1.0.0")),
            platform: Some(Platform::MacosAarch64),
            schedule: false,
            pane: Default::default(),
        }
    }

    fn on_tools_home(parts: SettingsParts) -> (Arc<Live>, TestHome, HomeDir) {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
        let backend = Live::with_settings(
            Home::new(&sb.run_settings().unwrap()).unwrap(),
            Arc::new(RecordingOpener::default()),
            parts,
        );
        let backend = Arc::new(backend);
        let tmp = HomeDir::new(tmp, &backend);
        (backend, sb, tmp)
    }

    /// What the registry at `registry` holds of the settings writes.
    pub(crate) fn saved_at(registry: &Path) -> Saved {
        let c = UserConfig::load_from(registry).unwrap();
        Saved {
            check_hours: c.updates.agent_check_hours,
            skipped: ByCli::from_fn(|cli| {
                c.updates.skipped(tasks_cli(cli).unwrap()).map(String::from)
            }),
            herdr_bin: c.pty.herdr_bin.map(|p| p.display().to_string()),
        }
    }

    /// `name` as an executable in the Test home's `bin`.
    pub(crate) fn tool(sb: &TestHome, name: &str) -> PathBuf {
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        let p = sb.bin().join(file);
        std::fs::write(&p, b"fake").unwrap();
        p
    }

    fn drain(rx: &mut keitora_surfaces::EventReceiver) -> Vec<Event> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    /// A backend with no installer never installs: the run stays idle and no progress is
    /// told.
    #[test]
    fn a_backend_without_an_installer_never_installs() {
        let (backend, _sb, _tmp) = on_tools_home(SettingsParts {
            schedule: false,
            installer: None,
            ..parts(Arc::default())
        });
        let mut rx = backend.subscribe();
        for tier in [None, Some(DepsTier::Direct), Some(DepsTier::Script)] {
            let r = block_on(backend.deps_install(tier, true));
            assert!(
                matches!(r, Err(BackendError::Unavailable(_))),
                "{tier:?}: {r:?}"
            );
        }
        assert_eq!(
            block_on(backend.deps_status()).unwrap().run,
            DepsRunState::Idle
        );
        assert!(!drain(&mut rx)
            .iter()
            .any(|e| matches!(e, Event::DepsProgress(_))));
    }

    /// A backend on a fresh Test home with the settings `parts`.
    fn on_test_home(parts: SettingsParts) -> (keitora_test_home::TempHome, Arc<Live>) {
        on_test_home_with(keitora_test_home::TestHome::temp(&World::standard()), parts)
    }

    /// [`on_test_home`] on `th`.
    fn on_test_home_with(
        th: keitora_test_home::TempHome,
        parts: SettingsParts,
    ) -> (keitora_test_home::TempHome, Arc<Live>) {
        let home = Home::new(&th.run_settings().unwrap()).unwrap();
        let b = Live::with_settings(home, Arc::new(RecordingOpener::default()), parts);
        (th, Arc::new(b))
    }

    /// The run once it leaves `Running`.
    fn finished(b: &Live) -> DepsRunState {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let run = block_on(b.deps_status()).unwrap().run;
            if !matches!(run, DepsRunState::Running { .. }) {
                return run;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the run never finished"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// An install on a Test home runs to done and pins the managed herdr it downloaded
    /// under the home's own Keitora home, in the home's own registry.
    #[test]
    fn deps_install_runs_on_the_home() {
        let (th, b) = on_test_home(parts(Arc::default()));
        assert_eq!(saved_at(&th.registry()).herdr_bin, None);
        block_on(b.deps_install(None, false)).unwrap();
        let run = finished(&b);
        assert!(matches!(run, DepsRunState::Done { .. }), "{run:?}");
        let pinned = saved_at(&th.registry()).herdr_bin.expect("pinned");
        assert!(
            Path::new(&pinned).starts_with(th.home()),
            "{pinned} under {:?}",
            th.home()
        );
        b.quiesce();
    }

    /// A herdr the user installed upgrades their way (the route says so, and an install
    /// left to choose is refused); once they confirm the Keitora-managed copy instead, the
    /// upgrade runs on the home and moves the pin to it.
    #[test]
    fn deps_upgrade_runs_on_the_home_after_the_confirm() {
        let th = keitora_test_home::TestHome::temp(&World::standard());
        let old = th.tmp().join("herdr-old");
        std::fs::create_dir_all(&old).unwrap();
        let old = keitora_core::deps::host_fakes::herdr_file(&old);
        #[allow(clippy::disallowed_methods)] // the Test home's own registry
        UserConfig::set_herdr_bin_at(&th.registry(), Some(old.clone())).unwrap();
        let (th, b) = on_test_home_with(th, parts(Arc::default()));
        let snap = block_on(b.deps_recheck()).unwrap();
        assert!(
            matches!(
                snap.route,
                Some(keitora_surfaces::UpgradeRoute::External { .. })
            ),
            "{snap:?}"
        );
        assert!(block_on(b.deps_install(None, false)).is_err());
        // Nothing ran before the confirm.
        assert_eq!(block_on(b.deps_status()).unwrap().run, DepsRunState::Idle);
        assert_eq!(
            saved_at(&th.registry()).herdr_bin,
            Some(old.display().to_string())
        );

        block_on(b.deps_install(Some(DepsTier::Direct), true)).unwrap();
        let run = finished(&b);
        assert!(matches!(run, DepsRunState::Done { .. }), "{run:?}");
        let pinned = saved_at(&th.registry()).herdr_bin.expect("pinned");
        assert_ne!(pinned, old.display().to_string());
        assert!(Path::new(&pinned).starts_with(th.home()), "{pinned}");
        b.quiesce();
    }

    /// A herdr at any path is pinned (validated by its `--version` first), shown and saved
    /// in the home's registry.
    #[test]
    fn a_pinned_herdr_is_taken_from_any_path() {
        let (th, b) = on_test_home(parts(Arc::default()));
        let elsewhere = tempfile::TempDir::new().unwrap();
        let herdr = keitora_core::deps::host_fakes::herdr_file(elsewhere.path());
        let snap = block_on(b.deps_set_herdr_bin(Some(herdr.display().to_string()))).unwrap();
        assert_eq!(snap.pinned_bin, Some(herdr.display().to_string()));
        assert!(snap.herdr_installed);
        assert_eq!(
            saved_at(&th.registry()).herdr_bin,
            Some(herdr.display().to_string())
        );
        b.quiesce();
    }

    /// The settings writes (a skip, the check interval, the pin) change the Test home's
    /// registry.
    #[test]
    fn a_settings_write_changes_the_registry() {
        let (th, b) = on_test_home(parts(Arc::default()));
        let before = saved_at(&th.registry());
        assert_eq!(before.check_hours, None);
        block_on(b.agent_update_skip(CliKind::Codex, "9.9.9")).unwrap();
        block_on(b.set_agent_update_check_hours(3)).unwrap();
        let saved = saved_at(&th.registry());
        assert_eq!(saved.check_hours, Some(3));
        assert_eq!(saved.skipped.get(CliKind::Codex).as_deref(), Some("9.9.9"));
        // The rest of the registry is kept.
        let after = registry_of(&th);
        assert!(after.projects.contains_key("proj") && after.projects.contains_key("other-proj"));
        b.quiesce();
    }

    /// The Test home finds only what is in its own `bin`: nothing at first (and nothing is
    /// fetched for a CLI that isn't there), then a CLI put there, assessed against the
    /// latest release.
    #[test]
    fn the_test_home_finds_only_its_own_tools() {
        let fetches = Arc::new(AtomicUsize::new(0));
        let (backend, sb, _tmp) = on_tools_home(parts(Arc::clone(&fetches)));
        let snap = block_on(backend.agent_updates_check(true)).unwrap();
        assert!(snap
            .agents
            .values()
            .all(|e| e.state == AgentUpdateState::NotInstalled));
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        let found = block_on(backend.available_providers()).unwrap();
        assert!(!*found.get(CliKind::Codex));
        assert!(!block_on(backend.deps_status()).unwrap().herdr_installed);

        tool(&sb, "codex");
        let found = block_on(backend.available_providers()).unwrap();
        assert!(*found.get(CliKind::Codex));
        let snap = block_on(backend.agent_updates_check(true)).unwrap();
        let codex = &snap.agents[&CliKind::Codex];
        assert_eq!(codex.installed.as_deref(), Some("1.0.0"));
        assert_eq!(codex.latest.as_deref(), Some("1.1.0"));
        assert!(
            matches!(codex.state, AgentUpdateState::Available { .. }),
            "{:?}",
            codex.state
        );
        // herdr is the registry's pin or the Run settings' own, never discovered in `bin`.
        tool(&sb, "herdr");
        assert!(!block_on(backend.deps_recheck()).unwrap().herdr_installed);
    }

    /// A pin saved before the backend started shows in its first status: the service reads
    /// the pin and the herdr in use as it starts.
    #[test]
    fn a_saved_pin_shows_in_the_first_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sb = TestHome::create(&tmp.path().join("sb"), &World::standard()).unwrap();
        let herdr = tool(&sb, "herdr");
        #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
        UserConfig::set_herdr_bin_at(&sb.registry(), Some(herdr.clone())).unwrap();
        let backend = Live::with_settings(
            Home::new(&sb.run_settings().unwrap()).unwrap(),
            Arc::new(RecordingOpener::default()),
            parts(Arc::default()),
        );
        let snap = block_on(backend.deps_status()).unwrap();
        assert_eq!(snap.pinned_bin, Some(herdr.display().to_string()));
        assert!(snap.herdr_installed);
    }

    /// The production backend refuses the manual tier in its own words, as the mock does.
    #[test]
    fn the_production_backend_refuses_the_manual_tier_as_invalid() {
        let (backend, _sb, _tmp) = on_tools_home(SettingsParts {
            schedule: false,
            installer: None,
            ..parts(Arc::default())
        });
        assert!(matches!(
            block_on(backend.deps_install(Some(DepsTier::Manual), false)),
            Err(BackendError::Invalid(_))
        ));
    }

    /// A skip is told to the banner as the new update picture.
    #[test]
    fn a_skip_tells_the_update_picture() {
        let (backend, _sb, _tmp) = on_tools_home(parts(Arc::default()));
        let mut rx = backend.subscribe();
        block_on(backend.agent_update_skip(CliKind::Claude, "2.0.0")).unwrap();
        assert!(drain(&mut rx)
            .iter()
            .any(|e| matches!(e, Event::AgentUpdatesStatus(_))));
    }

    /// No herdr server runs here: "Restart to finish" is refused as unavailable.
    #[test]
    fn restart_to_finish_needs_a_server() {
        let (backend, _sb, _tmp) = on_tools_home(parts(Arc::default()));
        assert!(matches!(
            block_on(backend.deps_restart_to_finish()),
            Err(BackendError::Unavailable(_))
        ));
    }
}

/// A backend on a fresh Test home built from `world`, quiet (no agent-update schedule), and
/// its sessions on `host` when given (plain shells: its launcher launches no agent).
pub(crate) fn test_backend(
    world: &World,
    host: Option<&Arc<crate::sessions::fake::FakeHost>>,
) -> (keitora_test_home::TempHome, Arc<Live>) {
    let th = keitora_test_home::TestHome::temp(world);
    let home = Home::new(&th.run_settings().unwrap()).unwrap();
    let opener = Arc::new(RecordingOpener::default());
    let b = Arc::new(match host {
        Some(host) => quiet_sessions(
            home,
            opener,
            Some(crate::sessions::HostParts::of(Arc::clone(host))),
        ),
        None => quiet(home, opener),
    });
    if host.is_some() {
        block_on(b.wait_for_sessions()).unwrap();
    }
    (th, b)
}

/// The Test home's registry, as read now.
fn registry_of(th: &keitora_test_home::TestHome) -> UserConfig {
    UserConfig::load_from(&th.registry()).unwrap()
}

/// Switching project writes the registry's own `active`, and the rail re-reads it; an
/// unknown project changes nothing.
#[test]
fn set_active_writes_the_registrys_active_project() {
    let (th, b) = test_backend(&World::standard(), None);
    assert_eq!(registry_of(&th).active.as_deref(), Some("proj"));
    let mut rx = b.subscribe();
    block_on(b.set_active_project("other-proj")).unwrap();
    assert_eq!(registry_of(&th).active.as_deref(), Some("other-proj"));
    assert_eq!(
        block_on(b.current_project())
            .unwrap()
            .map(|p| p.name)
            .as_deref(),
        Some("other-proj")
    );
    assert!(received(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::ProjectChanged(_))));
    let before = std::fs::read(th.registry()).unwrap();
    assert!(matches!(
        block_on(b.set_active_project("nope")),
        Err(BackendError::NotFound(_))
    ));
    assert_eq!(std::fs::read(th.registry()).unwrap(), before);
}

#[test]
fn reorder_projects_writes_the_registry_order() {
    let (th, b) = test_backend(&World::standard(), None);
    let mut order: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    order.reverse();
    block_on(b.reorder_projects(&order)).unwrap();
    assert_eq!(registry_of(&th).ordered_project_names(), order);
}

/// Removing a project writes the registry, then closes the sessions it had open.
#[test]
fn remove_project_writes_the_registry_and_closes_its_sessions() {
    let host = Arc::new(crate::sessions::fake::FakeHost::default());
    let (th, b) = test_backend(&World::standard(), Some(&host));
    block_on(b.session_launch("proj-core", "alpha", false)).unwrap();
    let map = b.session_map().unwrap();
    assert!(map.get("proj", "alpha").is_some());
    host.clear();
    // The active project can't be removed: switch away first.
    block_on(b.set_active_project("other-proj")).unwrap();
    block_on(b.remove_project("proj")).unwrap();
    assert!(!registry_of(&th).projects.contains_key("proj"));
    assert!(map.get("proj", "alpha").is_none(), "its session closed");
    assert!(
        host.calls().iter().any(|c| c.starts_with("close ")),
        "{:?}",
        host.calls()
    );
}

/// Every registry write checks the file round-trips first: a key this build doesn't know
/// (the `keitora` CLI or another build wrote it) refuses the write, and names the key.
#[test]
fn a_registry_write_is_refused_when_the_file_does_not_round_trip() {
    use keitora_surfaces::CliKind;
    let (th, b) = test_backend(&World::standard(), None);
    let text = std::fs::read_to_string(th.registry()).unwrap();
    let text = format!("from_a_newer_build = true\n{text}");
    std::fs::write(th.registry(), &text).unwrap();
    let refused = |what: &str, r: Result<(), BackendError>| match r {
        Err(BackendError::Unavailable(m)) => {
            assert!(m.contains("from_a_newer_build"), "{what}: {m}")
        }
        other => panic!("{what}: not refused: {other:?}"),
    };
    refused("set active", block_on(b.set_active_project("other-proj")));
    refused("remove", block_on(b.remove_project("shared-tools")));
    refused(
        "skip permissions",
        block_on(b.set_skip_permissions(CliKind::Claude, true)),
    );
    refused("check hours", block_on(b.set_agent_update_check_hours(12)));
    assert_eq!(std::fs::read_to_string(th.registry()).unwrap(), text);
}

/// The settings services write the home's registry: the agent-update check interval, and
/// the drawer's skip-permissions switch.
#[test]
fn a_settings_save_writes_the_registry() {
    use keitora_surfaces::CliKind;
    let (th, b) = test_backend(&World::standard(), None);
    block_on(b.set_agent_update_check_hours(12)).unwrap();
    block_on(b.set_skip_permissions(CliKind::Codex, true)).unwrap();
    let user = registry_of(&th);
    assert_eq!(user.updates.agent_check_hours, Some(12));
    assert_eq!(user.codex.autonomy, Some(true));
}

/// Removing a project drops only its registry entry: its folder and its `keitora.toml`
/// stay as they were, and the active project stays active.
#[test]
fn remove_project_drops_the_registry_entry_and_leaves_the_folder() {
    let (th, b) = test_backend(&World::standard(), None);
    assert_eq!(registry_of(&th).active.as_deref(), Some("proj"));
    let root =
        keitora_tasks::effective_config(&registry_of(&th).projects["other-proj"], &th.path_roots())
            .unwrap()
            .root;
    let toml = root.join("keitora.toml");
    let before = std::fs::read(&toml).unwrap();
    block_on(b.remove_project("other-proj")).unwrap();
    let after = registry_of(&th);
    assert!(!after.projects.contains_key("other-proj"));
    assert!(root.is_dir(), "the project folder stays");
    assert_eq!(
        std::fs::read(&toml).unwrap(),
        before,
        "its file is untouched"
    );
    assert_eq!(
        after.active.as_deref(),
        Some("proj"),
        "the active one stays"
    );
    assert_eq!(block_on(b.current_project()).unwrap().unwrap().name, "proj");
}

/// A diff base is saved on the worktree's own entry in the Test home's registry; the
/// project's worktree list is the same before and after.
#[test]
fn a_diff_base_is_saved_in_the_test_homes_registry() {
    use keitora_surfaces::diff::DiffBase;
    let (th, b) = test_backend(&World::standard(), None);
    let config = |th: &keitora_test_home::TestHome| {
        keitora_tasks::effective_config(&registry_of(th).projects["proj"], &th.path_roots())
            .unwrap()
    };
    let before = config(&th).worktrees();
    let tip = DiffBase::Ref {
        name: "main".into(),
    };
    block_on(b.diff.set_diff_base("proj", "alpha", Some(tip))).unwrap();
    let main = keitora_tasks::DiffBase::Ref {
        name: "main".into(),
    };
    let saved = registry_of(&th).projects["proj"]
        .worktrees
        .clone()
        .unwrap_or_default();
    let alpha = saved.iter().find(|e| e.name == "alpha").expect("alpha");
    assert_eq!(alpha.diff_base.as_ref(), Some(&main));
    assert_eq!(config(&th).diff_base(Some("alpha")), main);
    assert_eq!(config(&th).worktrees(), before);
}

/// Each operation that used to be refused on the user's home, and the tests that run it
/// through its Surface on a Test home. [`every_newly_enabled_operation_has_a_test`] keeps
/// the list true: a test renamed or deleted fails it.
const NEWLY_ENABLED: &[(&str, &str)] = &[
    ("set active", "set_active_switches_and_tells"),
    (
        "set active",
        "set_active_writes_the_registrys_active_project",
    ),
    ("set active", "onboarding_a_project_makes_it_active"),
    ("reorder", "reorder_persists_a_permutation"),
    ("reorder", "reorder_projects_writes_the_registry_order"),
    (
        "remove project",
        "remove_project_writes_the_registry_and_closes_its_sessions",
    ),
    (
        "remove project",
        "remove_project_drops_the_registry_entry_and_leaves_the_folder",
    ),
    (
        "diff base",
        "set_diff_base_tells_once_and_keeps_the_worktrees",
    ),
    (
        "diff base",
        "a_diff_base_is_saved_in_the_test_homes_registry",
    ),
    (
        "legacy import",
        "a_legacy_config_in_a_registered_repo_is_found_and_imported",
    ),
    (
        "worktree removal",
        "removing_a_worktree_closes_its_session_after_the_registry_write",
    ),
    (
        "worktree removal",
        "set_worktrees_drops_an_entry_without_touching_its_folder",
    ),
    (
        "task DB create",
        "a_task_db_is_created_when_a_write_finds_none",
    ),
    (
        "task DB migrate",
        "an_older_task_schema_is_migrated_when_this_build_owns_the_cli",
    ),
    (
        "task DB migrate",
        "an_older_task_schema_is_refused_when_another_cli_may_read_it",
    ),
    ("request pass", "a_health_request_pass_runs_on_the_home"),
    (
        "request pass",
        "a_request_pass_remedy_serves_the_pending_requests_of_its_project",
    ),
    ("deps install", "an_install_runs_to_done_and_tells"),
    ("deps install", "deps_install_runs_on_the_home"),
    (
        "deps upgrade",
        "deps_upgrade_runs_on_the_home_after_the_confirm",
    ),
    ("settings writes", "every_settings_write_resolves"),
    ("settings writes", "the_project_form_saves_and_reads_back"),
    (
        "settings writes",
        "the_user_form_and_skip_permissions_read_back",
    ),
    ("settings writes", "a_settings_save_writes_the_registry"),
    ("settings writes", "a_settings_write_changes_the_registry"),
    (
        "settings writes",
        "a_commit_rewrites_its_file_and_keeps_its_comments",
    ),
];

/// The operations the list must cover, each with at least one test.
const ENABLED_OPERATIONS: &[&str] = &[
    "set active",
    "reorder",
    "remove project",
    "diff base",
    "legacy import",
    "worktree removal",
    "task DB create",
    "task DB migrate",
    "request pass",
    "deps install",
    "deps upgrade",
    "settings writes",
];

/// Every newly enabled operation names at least one test, and every named test is defined
/// in the test sources of this crate or of the Surfaces' contract suite.
#[test]
fn every_newly_enabled_operation_has_a_test() {
    const SOURCES: &[&str] = &[
        include_str!("tests.rs"),
        include_str!("../setup_tests.rs"),
        include_str!("../tasks_tests.rs"),
        include_str!("../health_tests.rs"),
        include_str!("../drawer_tests.rs"),
        include_str!("../../../keitora-surfaces/src/contract/projects.rs"),
        include_str!("../../../keitora-surfaces/src/contract/diff.rs"),
        include_str!("../../../keitora-surfaces/src/contract/settings.rs"),
    ];
    for op in ENABLED_OPERATIONS {
        assert!(
            NEWLY_ENABLED.iter().any(|(o, _)| o == op),
            "{op} names no test"
        );
    }
    for (op, name) in NEWLY_ENABLED {
        assert!(
            ENABLED_OPERATIONS.contains(op),
            "{op} is not an enabled operation"
        );
        let needle = format!("fn {name}(");
        assert!(
            SOURCES.iter().any(|s| s.contains(&needle)),
            "{op}: no test named {name}"
        );
    }
}

/// A worktree no transfer ran on has no diagnostics; once its trail holds an entry, the
/// diagnostics name this build's version and the worktree, and show the user's home (as
/// the Run settings name it) only as `~`.
#[test]
fn transfer_diagnostics_is_none_without_a_trail_and_scrubs_the_home_with_one() {
    use keitora_core::transfer::registry::TrailStage;
    let (th, b) = test_backend(&World::standard(), None);
    assert_eq!(
        block_on(b.transfer_diagnostics("proj-core", "proj")).unwrap(),
        None
    );
    let user = th.user().to_string_lossy().into_owned();
    let picked = format!("{user}/.claude/projects/proj/one.jsonl");
    // A transfer that ran and ended, leaving its trail.
    let ran = b
        .state()
        .transfers
        .begin_owned("proj-core", "proj")
        .unwrap();
    b.state().transfers.trail_on(
        log::Level::Info,
        "proj-core",
        "proj",
        TrailStage::Import,
        serde_json::json!({ "path": picked }),
    );
    drop(ran);
    let text = block_on(b.transfer_diagnostics("proj-core", "proj"))
        .unwrap()
        .expect("diagnostics for a trail");
    assert!(
        text.contains(&format!("app: keitora {}", env!("CARGO_PKG_VERSION"))),
        "{text}"
    );
    assert!(text.contains("transfer: proj-core/proj"), "{text}");
    assert!(text.contains("~/.claude/projects/proj/one.jsonl"), "{text}");
    assert!(!text.contains(&user), "{text}");
    assert_eq!(
        block_on(b.transfer_diagnostics("proj-core", "alpha")).unwrap(),
        None,
        "another worktree's trail is its own"
    );
}

// ── Flows: transfer, drive and the update pane, over the Test home's fakes ────

pub(crate) mod flows {
    use std::sync::atomic::AtomicUsize;

    use keitora_core::agent_updates::fakes::FakePane;
    use keitora_core::agent_updates::UpdatePane;
    use keitora_core::transfer::transcript::encoded_cwd_dir_name;
    use keitora_tasks::UserConfig;

    use super::*;
    use crate::flows::drive::{NoPaneReader, PaneReader};
    use crate::flows::fakes::{FakeLauncher, FakePaneControl};
    use crate::flows::FlowParts;
    use crate::sessions::fake::FakeHost;
    use crate::sessions::HostParts;

    /// The thread every fake import resolves with.
    pub(crate) const THREAD: &str = "mock-thread-1";

    /// A Test home of `world` with the fake agent CLIs in its `bin` (inert placeholders),
    /// and a Claude transcript for the main worktree.
    pub(crate) struct Fixture {
        pub sb: keitora_test_home::TempHome,
    }

    pub(crate) fn fixture(world: &World) -> Fixture {
        let sb = keitora_test_home::TestHome::temp(world);
        sb.install_fake_agents(keitora_test_home::FakeSource::Placeholder)
            .unwrap();
        write_main_transcript(&sb);
        Fixture { sb }
    }

    /// The Claude transcript every world holds for the main worktree of `proj-core`
    /// ([`keitora_surfaces::MAIN_TRANSCRIPT_FILE`], its first user line
    /// [`keitora_surfaces::MAIN_TRANSCRIPT_FIRST_LINE`]), when the world has the project;
    /// its path.
    pub(crate) fn write_main_transcript(sb: &TestHome) -> Option<PathBuf> {
        let dir = main_transcript_dir(sb)?;
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(keitora_surfaces::MAIN_TRANSCRIPT_FILE);
        std::fs::write(
            &file,
            transcript(keitora_surfaces::MAIN_TRANSCRIPT_FIRST_LINE),
        )
        .unwrap();
        Some(file)
    }

    /// The folder the main worktree of `proj-core`'s Claude transcripts are in, under the
    /// Test home's Claude config folder.
    pub(crate) fn main_transcript_dir(sb: &TestHome) -> Option<PathBuf> {
        let config = UserConfig::load_from(&sb.registry())
            .unwrap()
            .project_config_by_name("proj-core", &sb.path_roots())?;
        let cwd = config.worktree_path("proj");
        Some(
            sb.claude_config()
                .join("projects")
                .join(encoded_cwd_dir_name(&cwd).unwrap()),
        )
    }

    /// A Claude transcript whose first user line is `first`.
    pub(crate) fn transcript(first: &str) -> String {
        let user = serde_json::json!({
            "type": "user",
            "message": { "role": "user", "content": first },
        });
        format!("{{\"type\":\"summary\"}}\n{user}\n")
    }

    /// The home `f`'s Run settings name.
    pub(crate) fn home_of(f: &Fixture) -> Home {
        Home::new(&f.sb.run_settings().unwrap()).unwrap()
    }

    /// What a test backend's flows run through.
    pub(crate) struct Fakes {
        pub launcher: Arc<FakeLauncher>,
        pub panes: Arc<FakePaneControl>,
        pub pane: Arc<FakePane>,
        pub reader: Arc<dyn PaneReader>,
    }

    impl Fakes {
        pub(crate) fn new(launcher: FakeLauncher) -> Fakes {
            Fakes {
                launcher: Arc::new(launcher),
                panes: Arc::default(),
                pane: Arc::new(FakePane::with_shell(Some(if cfg!(unix) {
                    "zsh"
                } else {
                    "cmd.exe"
                }))),
                reader: Arc::new(NoPaneReader),
            }
        }
    }

    /// A backend on `f`'s Test home whose flows run on `fakes`, vetting against `f`'s fake;
    /// with `pane`, its update pane is wired in. Its sessions run on a fake host, as a real
    /// home's run on its server: the live flows exist only with a host.
    pub(crate) fn backend(f: &Fixture, fakes: &Fakes, pane: bool) -> Arc<Live> {
        let host =
            crate::sessions::HostParts::of(Arc::new(crate::sessions::fake::FakeHost::default()));
        let b = backend_with(f, fakes, pane, Some(host));
        futures::executor::block_on(b.wait_for_sessions()).unwrap();
        b
    }

    /// [`backend`] whose sessions run on `host`.
    pub(crate) fn backend_with(
        f: &Fixture,
        fakes: &Fakes,
        pane: bool,
        host: Option<crate::sessions::HostParts>,
    ) -> Arc<Live> {
        let parts = super::settings::parts(Arc::new(AtomicUsize::new(0)));
        if pane {
            let p: Arc<dyn UpdatePane> = fakes.pane.clone();
            assert!(parts.pane.set(p).is_ok());
        }
        let home = home_of(f);
        let tuning = super::agent_tuning(
            f.sb.root(),
            &home,
            crate::sessions::fake::quick_tuning(Arc::default()),
        );
        Arc::new(Live::with_flow_parts(
            home,
            Arc::new(RecordingOpener::default()),
            parts,
            host,
            FlowParts {
                panes: Some(fakes.panes.clone()),
                launcher: fakes.launcher.clone(),
                reader: Some(Arc::clone(&fakes.reader)),
                app_env: None,
            },
            tuning,
        ))
    }

    /// A backend on `f`'s Test home whose sessions run on `host` and whose flows type into
    /// and read those sessions (the strict send rule included); the launcher and the update
    /// pane are `fakes`'.
    pub(crate) fn backend_on_sessions(
        f: &Fixture,
        fakes: &Fakes,
        host: &Arc<FakeHost>,
    ) -> Arc<Live> {
        let parts = super::settings::parts(Arc::new(AtomicUsize::new(0)));
        let p: Arc<dyn UpdatePane> = fakes.pane.clone();
        assert!(parts.pane.set(p).is_ok());
        let home = home_of(f);
        let tuning = super::agent_tuning(
            f.sb.root(),
            &home,
            crate::sessions::fake::quick_tuning(Arc::default()),
        );
        let b = Arc::new(Live::with_flow_parts(
            home,
            Arc::new(RecordingOpener::default()),
            parts,
            Some(HostParts::of(Arc::clone(host))),
            FlowParts {
                panes: None,
                launcher: fakes.launcher.clone(),
                reader: None,
                app_env: None,
            },
            tuning,
        ));
        futures::executor::block_on(b.wait_for_sessions()).unwrap();
        b
    }
}

// ── The home's lanes and panes ───────────────────────────────────────────────

/// A home's pane carries the Keitora homes the Run settings name, so the `keitora` CLI in
/// it reads this run's registry and task store, never the machine's.
#[test]
fn a_home_s_pane_vars_carry_the_settings_homes() {
    let th = keitora_test_home::TestHome::temp(&World::standard());
    let settings = th.run_settings().unwrap();
    let homes = settings.homes.as_ref().unwrap();
    let dirs = LiveDirs::from_settings(homes, &HostEnv::from_settings(&settings));
    let vars = real_pane_vars(&UserConfig::default(), &dirs, &th.path_roots());
    let get = |k: &str| {
        vars.iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| PathBuf::from(v))
    };
    assert_eq!(
        get(keitora_tasks::KEITORA_HOME_ENV).as_deref(),
        Some(homes.keitora_home.as_path())
    );
    assert_eq!(
        get(keitora_tasks::CONFIG_HOME_ENV).as_deref(),
        Some(homes.config_home.as_path())
    );
    assert!(homes.keitora_home.starts_with(th.root()));
    // No homes given (a test's bare folders): no home variable at all.
    let bare = real_pane_vars(
        &UserConfig::default(),
        &LiveDirs::default(),
        &th.path_roots(),
    );
    assert!(
        bare.iter()
            .all(|(k, _)| *k == "KEITORA_PANE" || *k == "KEITORA_BIN"),
        "{bare:?}"
    );
}

/// A fresh install (no registry file) and a registry with no worktree on disk both open a
/// home with no lane: no terminal server until a project's worktree is on disk.
#[test]
fn a_home_with_no_worktree_on_disk_has_its_lanes_pending() {
    let tmp = tempfile::TempDir::new().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::write(empty.join("keitora.toml"), "").unwrap();
    for (what, registry) in [
        (
            "no registry yet",
            tmp.path().join("cfg").join("keitora.toml"),
        ),
        ("an empty registry", empty.join("keitora.toml")),
    ] {
        let home = Home::on_dirs(
            registry,
            LiveDirs::default(),
            &data,
            crate::real::HostEnv::for_tests(),
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(home.lanes_pending(), "{what}");
        assert!(home.server_lanes().unwrap().lanes.is_empty(), "{what}");
    }
    let th = keitora_test_home::TestHome::temp(&World::standard());
    let home = Home::new(&th.run_settings().unwrap()).unwrap();
    assert!(!home.lanes_pending(), "lanes on disk are not pending");
}

/// A project registered the `keitora` CLI's way (no `keitora.toml` in its folder, its
/// worktrees listed in the registry) gets a lane for every worktree on disk.
#[test]
fn a_file_less_project_gets_a_lane_per_worktree_on_disk() {
    // A file-less project's task store resolves under the Keitora home: an isolated one.
    let _env = keitora_tasks::test_env::EnvOverride::isolated();
    let tmp = tempfile::TempDir::new().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let gone = tmp.path().join("repos").join("proj-wt").join("gone");
    let registry = crate::registry_view::file_less_registry(tmp.path(), &[("gone", gone)]);
    let home = Home::on_dirs(
        registry,
        LiveDirs::default(),
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    let server = home.server_lanes().unwrap();
    let mut lanes: Vec<&str> = server.lanes.iter().map(|l| l.worktree.as_str()).collect();
    lanes.sort_unstable();
    assert_eq!(lanes, ["alpha", "proj"], "a worktree not on disk has none");
}

/// A home resolves every registered worktree on disk up front and reads the registry
/// without writing it; a worktree missing on disk has no lane.
#[test]
fn a_home_opens_every_worktree_on_disk_read_only_up_front() {
    let th = keitora_test_home::TestHome::temp(&World::standard());
    let before = std::fs::read(th.registry()).unwrap();
    let data = th.data();
    std::fs::create_dir_all(&data).unwrap();
    let home = Home::on_dirs(
        th.registry(),
        LiveDirs {
            keitora_on_path: Some(PathBuf::from(r"C:\Users\x\bin\keitora.exe")),
            ..LiveDirs::default()
        },
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    let server = home.server_lanes().unwrap();
    let keys: Vec<&str> = server.pane_vars.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, ["KEITORA_PANE", "KEITORA_BIN"]);
    let lanes: Vec<(&str, &str)> = server
        .lanes
        .iter()
        .map(|l| (l.key.as_str(), l.worktree.as_str()))
        .collect();
    assert!(lanes.contains(&("proj", "alpha")), "{lanes:?}");
    assert!(lanes.contains(&("other-proj", "other-proj")), "{lanes:?}");
    assert!(
        !lanes.contains(&("proj", "charlie")),
        "missing on disk: {lanes:?}"
    );
    assert!(server.lanes.iter().all(|l| l.dir.is_dir()));
    assert_eq!(std::fs::read(th.registry()).unwrap(), before);
}

/// A home with no path to its status.db serves no request and publishes no status file.
#[test]
fn a_home_without_a_status_path_serves_and_publishes_nothing() {
    let th = keitora_test_home::TestHome::temp(&World::standard());
    let data = th.data();
    std::fs::create_dir_all(&data).unwrap();
    let home = Home::on_dirs(
        th.registry(),
        LiveDirs::default(),
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .unwrap();
    assert!(
        !home.live_requests_open(),
        "with no status.db path to read, requests are never served"
    );
    assert!(home.status_target().is_none());
}

/// No text the backend shows names a mode: never the preview, a sandbox or a sign-off.
#[test]
fn user_facing_texts_name_no_mode() {
    let texts = [
        crate::flows::drive_serve::LEFTOVER,
        crate::flows::drive_live::OWN_SHELL,
        crate::flows::drive_live::NO_AGENT_LAUNCH,
        crate::flows::drive_live::NO_AGENT_TO_WAKE,
        crate::flows::drive::NO_SWAP,
        crate::flows::drive_swap::NO_CONFIRMER,
        crate::health::NOT_REPAIRED_CLI,
        crate::hooks::FILL_NOT_SHOWN,
        crate::flows::NO_PANES,
        keitora_surfaces::SWAP_NOT_WAITING,
    ];
    for t in texts {
        let lower = t.to_ascii_lowercase();
        for word in ["preview", "sandbox", "sign-off", "signoff", "sign off"] {
            assert!(!lower.contains(word), "{t:?} names {word}");
        }
    }
}

// ── Drive request serves ─────────────────────────────────────────────────────

/// Serves on `state` run `hook` in place of a real serve.
fn hook_serves(state: &State, hook: impl Fn(&[String]) + Send + Sync + 'static) {
    *lock(&state.serve_hook) = Some(Arc::new(hook));
}

/// Wait (at most ten seconds) until `done` holds.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() {
        assert!(
            std::time::Instant::now() < until,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_panicking_serve_is_caught_and_a_later_serve_still_runs() {
    let (_th, state) = test_state(&World::standard());
    let (tx, rx) = mpsc::channel::<Vec<String>>();
    let tx = Mutex::new(tx);
    hook_serves(&state, move |batch| {
        lock(&tx).send(batch.to_vec()).unwrap();
        assert!(batch != ["boom"], "a serve hit a bug");
    });
    state.serve_requests_if(vec!["boom".into()], true);
    assert_eq!(rx.recv().unwrap(), ["boom"]);
    wait_until("the panicked serve to clear", || !state.serving());
    assert_eq!(
        state.last_pass("boom"),
        None,
        "a panicked serve records no pass"
    );
    state.serve_requests_if(vec!["proj".into()], true);
    assert_eq!(rx.recv().unwrap(), ["proj"]);
    wait_until("the serve's pass", || state.last_pass("proj").is_some());
}

#[test]
fn a_serve_queued_when_stop_begins_serves_nothing() {
    let (_th, state) = test_state(&World::standard());
    let served = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&served);
    hook_serves(&state, move |_| seen.store(true, Ordering::SeqCst));
    // Hold the serve worker so the serve below waits in its queue.
    let (gate_tx, gate) = mpsc::channel::<()>();
    let (held_tx, held) = mpsc::channel::<()>();
    assert!(state.serve_worker().0.queue(Box::new(move || {
        held_tx.send(()).unwrap();
        let _ = gate.recv();
    })));
    held.recv().unwrap();
    state.serve_requests_if(vec!["proj".into()], true);
    let stopping = Arc::clone(&state);
    let stopper = std::thread::spawn(move || stopping.stop());
    wait_until("stop to begin", || !state.is_live());
    drop(gate_tx);
    stopper.join().unwrap();
    assert!(
        !served.load(Ordering::SeqCst),
        "the queued serve ran after stop"
    );
    assert!(!state.serving());
}

#[test]
fn stop_returns_once_the_serve_in_flight_finishes() {
    let (_th, state) = test_state(&World::standard());
    let (started_tx, started) = mpsc::channel::<()>();
    let started_tx = Mutex::new(started_tx);
    let (gate_tx, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let finished = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&finished);
    hook_serves(&state, move |_| {
        lock(&started_tx).send(()).unwrap();
        let _ = lock(&gate).recv();
        done.store(true, Ordering::SeqCst);
    });
    state.serve_requests_if(vec!["proj".into()], true);
    started.recv().unwrap();
    let stopping = Arc::clone(&state);
    let stopper = std::thread::spawn(move || stopping.stop());
    wait_until("stop to begin", || !state.is_live());
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!stopper.is_finished(), "stop waits for the serve in flight");
    drop(gate_tx);
    stopper.join().unwrap();
    assert!(
        finished.load(Ordering::SeqCst),
        "stop returned before the serve ended"
    );
}

#[test]
fn a_refused_serve_queue_puts_its_projects_back_in_pending() {
    let (_th, state) = test_state(&World::standard());
    // A serve worker whose thread is gone: every queue is refused.
    let (tx, rx) = mpsc::channel::<Job>();
    drop(rx);
    let other = std::thread::spawn(|| std::thread::current().id())
        .join()
        .unwrap();
    assert!(state.serve_worker.set((Worker { tx }, other)).is_ok());
    state.serve_requests_if(vec!["proj".into(), "other-proj".into()], true);
    assert!(!state.serving(), "a refused serve isn't in flight");
    let pending: Vec<String> = lock(&state.serve_pending).iter().cloned().collect();
    assert_eq!(pending, ["other-proj", "proj"]);
}

#[cfg(unix)]
#[test]
fn the_cli_on_path_is_ours_only_when_it_is_the_shipped_file() {
    let tmp = tempfile::tempdir().unwrap();
    let shipped = tmp.path().join("app/keitora-cli");
    let other = tmp.path().join("other/keitora");
    for f in [&shipped, &other] {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "").unwrap();
    }
    // The installed link into the app is the shipped CLI.
    let link = tmp.path().join("bin/keitora");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&shipped, &link).unwrap();
    assert!(cli_is_shipped(Some(&link), &shipped));
    assert!(cli_is_shipped(Some(&shipped), &shipped));
    // No CLI on PATH: nothing to lock out.
    assert!(cli_is_shipped(None, &shipped));
    // Another CLI, or one that can't be resolved, is not ours.
    assert!(!cli_is_shipped(Some(&other), &shipped));
    assert!(!cli_is_shipped(Some(&tmp.path().join("gone")), &shipped));
}

#[test]
fn worker_queue_wait_is_recorded_for_queued_jobs() {
    static REG: keitora_probe_counters::Registry = keitora_probe_counters::Registry::new();
    let (worker, _thread) = Worker::spawn("keitora-test-queue-wait");
    let a = worker.run_probed(|| Ok(1), &REG);
    let b = worker.run_probed(|| Ok(2), &REG);
    assert_eq!(block_on(a).unwrap() + block_on(b).unwrap(), 3);
    // A job queued through the sender directly is not measured.
    let (tx, rx) = mpsc::channel();
    worker
        .sender()
        .send(Box::new(move || tx.send(()).unwrap()))
        .unwrap();
    rx.recv().unwrap();
    assert_eq!(REG.hist(Hist::WorkerQueueWait).n, 2);
}

#[test]
fn send_counts_events_and_deliveries() {
    let reg = keitora_probe_counters::Registry::new();
    let (a, _a_rx) = futures::channel::mpsc::unbounded::<Event>();
    let (b, b_rx) = futures::channel::mpsc::unbounded::<Event>();
    let (c, _c_rx) = futures::channel::mpsc::unbounded::<Event>();
    let mut subs = vec![a, b, c];
    broadcast(&mut subs, &Event::SessionsChanged, &reg);
    // One subscriber goes away: the next event reaches two.
    drop(b_rx);
    broadcast(&mut subs, &Event::TasksChanged, &reg);
    assert_eq!(subs.len(), 2);
    assert_eq!(reg.counter(Counter::EventsSent), 2);
    assert_eq!(reg.counter(Counter::EventDeliveries), 3 + 2);
    assert_eq!(reg.gauge(Gauge::SubscribersPeak), 3);
}
