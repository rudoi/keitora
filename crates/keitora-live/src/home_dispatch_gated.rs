//! A dispatch on the user's real projects, on a REAL server: the pinned keitora-herdr started
//! as the app's own live shell server (`Server::live`, as the app's real-projects
//! host builds it), over a Test home's registry (no Test home root, so the backend treats it
//! as real projects). The lane's pane
//! is a plain shell (cmd, or zsh on a Mac):
//!
//! - with nothing running in it, a dispatch is reserved and queued, and nothing is typed;
//! - once an agent runs in it (our own `keitora-fake-agents`, copied as the worktree's
//!   `claude` and started by typing its path into the shell, as a user types `claude`),
//!   the dispatch line and its Enter reach the agent's input;
//! - a CLI dispatch request is taken only for a lane whose pane runs an agent: requests for
//!   two bare-shell lanes keep their rows exactly as filed, with nothing reserved or logged;
//! - with the permission to drive (and no Keitora app holding the temp `status.db`), a
//!   multi-line drive send goes through the server's own agent prompt: the agent (which
//!   reports itself idle to the server and turned bracketed paste on) reads it as one
//!   bracketed block, then Enter.
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr` (on Windows with
//! its `conpty\` folder beside it), and skips with a note otherwise. The live gate reads a fake
//! live machine (a healthy live herdr with no panes): the user's own herdr is never read,
//! started or touched. Everything else is in temp folders (`KEITORA_HOME` and
//! `KEITORA_CONFIG_HOME` included); the server starts from an env with no inherited
//! `HERDR_*`, inside its own kill-on-close Job, and is stopped before the test ends (also
//! when an assertion fails). No real agent CLI ever runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::server::lifecycle::{LiveGate, LiveShellSpec, RealServerOps, Server};
use crate::server::live_fakes::FakeLive;
use crate::server::ServerSettings;
use futures::executor::block_on;
use keitora_core::run::DataLayout;
use keitora_surfaces::contract::World;
use keitora_surfaces::tasks::Priority;
use keitora_surfaces::SessionState;
use keitora_surfaces::{Sessions as _, Tasks as _};
use keitora_test_home::{FakeSource, TestHome};

use crate::host::LiveHost;
use crate::opener::RecordingOpener;
use crate::real::{Live, LiveDirs};
use crate::sessions::HostParts;
use keitora_test_home::LiveHomes;

const BIN_ENV: &str = "KEITORA_TEST_HERDR_BIN";
const BANNER: &str = "keitora fake agent: claude ready";
const WAIT: Duration = Duration::from_secs(20);
/// Enter as the fake agent reads it: a Unix terminal in line mode turns its `\r` into `\n`.
const ENTER: &[u8] = if cfg!(unix) { b"\n" } else { b"\r" };
/// What the panes' shell quotes a path with.
const QUOTE: char = if cfg!(unix) { '\'' } else { '"' };
/// What the panes' shell's prompt holds.
const PROMPT: char = if cfg!(unix) { '%' } else { '>' };
const PROJECT: &str = "proj-core";
const KEY: &str = "proj";
const MAIN: &str = "proj";
/// The built-in line a dispatch of task 1 ("Write the parser", no description) types.
const LINE_1: &str = "Please pick up Keitora task #1. Run `./keitora task claim 1` to claim it, \
                      then implement it: Write the parser. . When finished, run \
                      `./keitora task done 1`.";

#[allow(clippy::disallowed_methods)] // a test reads its own environment
fn herdr_bin() -> Option<PathBuf> {
    match std::env::var_os(BIN_ENV) {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => {
            eprintln!("skipped: {BIN_ENV} is not set");
            None
        }
    }
}

/// The build's `keitora-fake-agents.exe`, beside this test's `deps` folder.
fn built_fake() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let fake = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join(keitora_test_home::FAKE_AGENTS_EXE);
    assert!(
        fake.is_file(),
        "{} is missing: run cargo build -p keitora-fake-agents",
        fake.display()
    );
    fake
}

/// Stops the server when the test ends without having stopped it (a failed assertion).
struct StopOnDrop(Arc<Server>, bool);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.1 {
            let _ = self.0.stop();
        }
    }
}

fn unhex(log: &str) -> Vec<u8> {
    log.split_whitespace()
        .filter_map(|b| u8::from_str_radix(b, 16).ok())
        .collect()
}

fn until(mut done: impl FnMut() -> bool) -> bool {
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

/// A running real-projects backend on the pin over a Test home, with its live shell server (stopped on drop unless stopped already).
struct Rig {
    b: Live,
    server: Arc<Server>,
    guard: StopOnDrop,
    sb: TestHome,
    _tmp: tempfile::TempDir,
    _env: keitora_tasks::test_env::EnvOverride,
}

/// Start [`Rig`], or `None` (with a note) without the pin.
#[allow(clippy::disallowed_methods)] // a test reads its own environment
fn start() -> Option<Rig> {
    let bin = herdr_bin()?;
    let env = keitora_tasks::test_env::EnvOverride::isolated();
    let tmp = tempfile::Builder::new().prefix("klg-").tempdir().unwrap();
    let live = LiveHomes::from_env();
    let sb = TestHome::create(&tmp.path().join("th"), &World::standard().with_tasks()).unwrap();
    sb.install_fake_agents(FakeSource::Exe(built_fake()))
        .unwrap();
    // Inside the Test home's root (beside, not in, its projects): the live shell server's
    // socket is then the home's, the one server the fake reports its state to.
    let data = sb.root().join("app-data");
    std::fs::create_dir_all(&data).unwrap();

    // The home over the Test home's registry.
    let home = crate::real::Home::on_dirs(
        sb.registry(),
        LiveDirs {
            // Missing: no Keitora app holds it.
            status_db: Some(tmp.path().join("status.db")),
            // The panes carry the temp Keitora homes, as they carry the user's own in the app.
            roots: Some(keitora_tasks::PathRoots::new(
                std::env::var_os(keitora_tasks::KEITORA_HOME_ENV)
                    .unwrap()
                    .into(),
                std::env::var_os(keitora_tasks::CONFIG_HOME_ENV)
                    .unwrap()
                    .into(),
                sb.path_roots().user_profile().to_path_buf(),
            )),
            ..LiveDirs::default()
        },
        &data,
        crate::real::HostEnv::for_tests(),
    )
    .expect("the home over the Test home's registry");
    let shell = home.server_lanes().expect("the home's server lanes");
    assert!(home.real_projects());

    // The app's own live shell server, from the Test home's launch env: no inherited
    // herdr variable, and no home of this machine's.
    #[allow(unused_mut)] // only a Mac adds to it
    let mut vars = sb.launch_env().expect("the Test home's launch env");
    // A Mac's server needs a shell and an exact `PATH`; no login shell is asked for either.
    #[cfg(windows)]
    let login_path = None;
    #[cfg(not(windows))]
    let login_path = {
        vars.retain(|(k, _)| k != "SHELL");
        vars.push(("SHELL".into(), "/bin/zsh".into()));
        let path = vars.iter().find(|(k, _)| k == "PATH");
        Some(crate::login_env::LoginPath::own(
            path.map(|(_, v)| v.clone()),
        ))
    };
    let pane_vars = shell
        .pane_vars
        .clone()
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let spec = LiveShellSpec {
        rules: crate::server::platform::current(),
        server: ServerSettings::for_tests(bin, DataLayout::new(&data).herdr_home),
        data_dir: &data,
        allowed: shell.lanes.iter().map(|l| l.dir.clone()).collect(),
        live: live.paths(),
        vars: &vars,
        pane_vars,
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path,
    };
    let gate = || Ok(LiveGate::new(Arc::new(FakeLive::with_panes(Vec::new()))));
    let server = Arc::new(
        Server::live(gate, spec, Arc::new(RealServerOps)).expect("the live shell server's home"),
    );
    let guard = StopOnDrop(server.clone(), false);
    // The default launcher launches no agent: the lanes stay bare shells, and no CLI on
    // this machine is ever looked up.
    let b = crate::real::tests::quiet_sessions_tuned(
        home,
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(Arc::new(LiveHost::shared(server.clone())))),
        crate::sessions::SessionTuning::default(),
    );
    block_on(b.wait_for_sessions()).expect("the live shell server starts");
    Some(Rig {
        b,
        server,
        guard,
        sb,
        _tmp: tmp,
        _env: env,
    })
}

impl Rig {
    /// Open the shell of `wt` in the project resolved as `project` (registered as `key`),
    /// wait for its prompt, and give its pane id.
    fn shell(&self, project: &str, key: &str, wt: &str) -> String {
        block_on(self.b.session_launch(project, wt, false)).expect("the shell opens");
        let pane = self
            .b
            .session_map()
            .and_then(|m| m.get(key, wt))
            .expect("the shell is bound")
            .pane_id;
        assert!(
            until(|| self
                .server
                .read(&pane, 20)
                .is_ok_and(|s| s.contains(PROMPT))),
            "the shell never prompted:\n{}",
            self.screen(&pane)
        );
        pane
    }

    fn screen(&self, pane: &str) -> String {
        self.server
            .read(pane, 50)
            .unwrap_or_else(|e| format!("(no read: {e})"))
    }

    /// The user starts an agent in `pane`'s shell (our fake, as the worktree's `claude`),
    /// and the server's process list catches up with it.
    fn start_agent(&self, pane: &str) {
        let claude = self.sb.bin().join(keitora_test_home::exe_name("claude"));
        self.server
            .send_text(pane, &format!("{QUOTE}{}{QUOTE}", claude.display()))
            .unwrap();
        self.server.send_keys(pane, "Enter").unwrap();
        assert!(
            until(|| self.server.read(pane, 20).is_ok_and(|s| s.contains(BANNER))),
            "the agent never started:\n{}",
            self.screen(pane)
        );
        let runs_agent = || {
            self.server.process_info(pane).is_ok_and(|i| {
                i.pids.iter().any(|p| {
                    self.server.process_image(*p).is_some_and(|img| {
                        keitora_tasks::path_key::same_path(Path::new(&img), &claude)
                    })
                })
            })
        };
        assert!(
            until(runs_agent),
            "the agent never showed in the pane's processes"
        );
    }

    /// Whether the agent's input log holds `line` and its Enter.
    fn agent_read(&self, line: &str) -> bool {
        let want: Vec<u8> = [line.as_bytes(), ENTER].concat();
        std::fs::read_to_string(self.sb.bin().join("claude.input"))
            .map(|log| unhex(&log).windows(want.len()).any(|w| w == want))
            .unwrap_or(false)
    }

    /// Stop the server: its Job emptied and its PID gone.
    fn stop(mut self) {
        self.guard.1 = true;
        self.b.quiesce();
        self.server.stop().expect("the server stops");
        let facts = self.server.last_stop().expect("a stop was recorded");
        assert!(facts.job_empty, "{facts:?}");
        assert!(facts.process_gone, "{facts:?}");
    }
}

#[test]
fn a_real_projects_drive_send_reaches_the_agent_as_one_bracketed_paste() {
    let Some(l) = start() else { return };
    let pane = l.shell(PROJECT, KEY, MAIN);
    l.start_agent(&pane);
    l.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
    // Keitora's hooks in the worktree, as the hook writer installs them.
    let claude_dir = l.sb.root().join("repos").join(MAIN).join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let hooks = keitora_core::hooks::claude::merged_hooks_settings(
        serde_json::json!({}),
        r"C:\Users\x\bin\keitora.exe",
    );
    std::fs::write(claude_dir.join("settings.local.json"), hooks.to_string()).unwrap();
    l.sb.bind_drive(KEY, "alpha", MAIN, 0).unwrap();
    let id =
        l.sb.file_request(
            KEY,
            "send",
            MAIN,
            "alpha",
            &serde_json::json!({ "text": "first line\nsecond line" }),
        )
        .unwrap();
    let row = || {
        keitora_tasks::LocalStore::open_read_only(&l.sb.task_db(KEY).to_string_lossy())
            .unwrap()
            .drive_request_get(id)
            .unwrap()
            .unwrap()
    };
    let applied = until(|| {
        l.b.poll_sessions_once();
        row().status == "applied"
    });
    assert!(applied, "{:?}\n{}", row(), l.screen(&pane));
    let want = b"\x1b[200~first line\nsecond line\x1b[201~";
    let input = l.sb.bin().join("claude.input");
    let pasted = until(|| {
        std::fs::read_to_string(&input)
            .map(|log| {
                let bytes = unhex(&log);
                bytes.windows(want.len()).any(|w| w == want) && bytes.ends_with(ENTER)
            })
            .unwrap_or(false)
    });
    assert!(
        pasted,
        "never one bracketed block then Enter:\n{}\n-- input:\n{:?}",
        l.screen(&pane),
        String::from_utf8_lossy(&unhex(&std::fs::read_to_string(&input).unwrap_or_default()))
    );
    l.stop();
}

#[test]
fn a_real_projects_dispatch_types_only_into_an_agent_started_in_the_app_s_shell() {
    let Some(l) = start() else { return };
    let pane = l.shell(PROJECT, KEY, MAIN);

    // A bare shell, whatever its row says: reserved and queued, nothing typed.
    l.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
    let input = l.sb.bin().join("claude.input");
    let out = block_on(l.b.dispatch_apply(MAIN, 1)).expect("the dispatch answers");
    assert!(!out.dispatched, "{out:?}\n{}", l.screen(&pane));
    assert_eq!(
        out.reason.as_deref(),
        Some("no agent runs in proj — reserved")
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(!input.exists(), "nothing ran to read it");
    assert!(
        !l.screen(&pane).contains("Please pick up"),
        "typed into a bare shell:\n{}",
        l.screen(&pane)
    );

    // Once the user starts an agent there, the dispatch reaches it.
    l.start_agent(&pane);
    l.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
    let out = block_on(l.b.dispatch_apply(MAIN, 1)).expect("the dispatch answers");
    assert!(out.dispatched, "{out:?}\n{}", l.screen(&pane));
    assert!(
        until(|| l.agent_read(LINE_1)),
        "the dispatch never reached the agent:\n{}\n-- input:\n{}",
        l.screen(&pane),
        String::from_utf8_lossy(&unhex(&std::fs::read_to_string(&input).unwrap_or_default()))
    );
    l.stop();
}

/// Real projects open a shell in every worktree: a CLI request is taken only for the lane
/// whose pane runs an agent. Two bare-shell lanes (one in the same project, one in another)
/// keep their request rows exactly as filed, with no reservation and no audit row.
#[test]
fn a_real_projects_cli_request_is_taken_only_for_a_lane_running_an_agent() {
    const OTHER: &str = "shared-tools";
    let Some(l) = start() else { return };
    let agent = l.shell(PROJECT, KEY, MAIN);
    let alpha = l.shell(PROJECT, KEY, "alpha");
    let bravo = l.shell(OTHER, OTHER, "bravo");
    l.start_agent(&agent);
    for (key, wt) in [(KEY, MAIN), (KEY, "alpha"), (OTHER, "bravo")] {
        l.sb.write_hook(key, wt, SessionState::Idle).unwrap();
    }
    let alpha_task = block_on(l.b.task_new("For alpha", "", Priority::Normal, vec![]))
        .unwrap()
        .id;
    #[allow(clippy::disallowed_methods)] // the stand-in registry's own temp DB
    let other = keitora_tasks::SqliteBackend::open(&l.sb.task_db(OTHER).to_string_lossy()).unwrap();
    let bravo_task = block_on(keitora_tasks::TaskBackend::create(
        &other,
        "me",
        "For bravo",
        "",
        "normal",
        &[],
        None,
    ))
    .unwrap()
    .id;
    drop(other);
    let ours = l.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
    let to_alpha =
        l.sb.file_dispatch_request(KEY, alpha_task, "alpha", "proj")
            .unwrap();
    let to_bravo =
        l.sb.file_dispatch_request(OTHER, bravo_task, "bravo", "proj")
            .unwrap();
    let row = |key: &str, id: i64| {
        keitora_tasks::LocalStore::open_read_only(&l.sb.task_db(key).to_string_lossy())
            .unwrap()
            .dispatch_request_get(id)
            .unwrap()
            .unwrap()
    };
    let (alpha_before, bravo_before) = (row(KEY, to_alpha), row(OTHER, to_bravo));

    l.b.poll_sessions_once();
    let served = row(KEY, ours);
    assert_eq!(
        (served.status.as_str(), served.reason.as_str()),
        ("applied", ""),
        "{served:?}\n{}",
        l.screen(&agent)
    );
    assert!(until(|| l.agent_read(LINE_1)), "{}", l.screen(&agent));
    assert_eq!(
        row(KEY, to_alpha),
        alpha_before,
        "a bare shell's row, as filed"
    );
    assert_eq!(
        row(OTHER, to_bravo),
        bravo_before,
        "a bare shell's row, as filed"
    );
    for (key, task, wt) in [(KEY, alpha_task, "alpha"), (OTHER, bravo_task, "bravo")] {
        let store = keitora_tasks::SqliteBackend::open_read_only(&l.sb.task_db(key)).unwrap();
        let t = block_on(keitora_tasks::TaskBackend::get(&store, task))
            .unwrap()
            .unwrap();
        assert_eq!(t.task.assigned_to, None, "{wt}: nothing reserved");
        let log = block_on(keitora_tasks::TaskBackend::dispatch_log_for(&store, task)).unwrap();
        assert!(log.is_empty(), "{wt}: no audit row: {log:?}");
    }
    for pane in [&alpha, &bravo] {
        assert!(
            !l.screen(pane).contains("Please pick up"),
            "typed into a bare shell:\n{}",
            l.screen(pane)
        );
    }
    l.stop();
}
