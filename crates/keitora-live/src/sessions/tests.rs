use keitora_surfaces::Settings as _;
use keitora_surfaces::{Events as _, Projects as _, Sessions as _, Tasks as _};
use std::sync::Arc;

use futures::executor::block_on;
use keitora_surfaces::contract::World;
use keitora_surfaces::drive::DriveSwapAsk;
use keitora_surfaces::drive::SwapReport;
use keitora_surfaces::AgentPresence;
use keitora_surfaces::BackendError;
use keitora_surfaces::SessionState;
use keitora_surfaces::{DaemonState, RecoveryPhase};
use keitora_tasks::UserConfig;
use std::time::Duration;

use super::fake::FakeHost;
use super::*;
use crate::opener::RecordingOpener;
use crate::real::{Home, Live};
use crate::test_util::eventually;
use keitora_test_home::{FakeSource, TempHome, TestHome};

pub(super) const P: &str = "proj-core";
pub(super) const W: &str = "alpha";

/// A scratch folder a test may fill, and a standard Test home with no agent CLIs in its
/// `bin` yet.
fn bare_test_home() -> (tempfile::TempDir, TempHome) {
    let tmp = tempfile::TempDir::new().unwrap();
    (tmp, TestHome::temp(&World::standard()))
}

/// [`bare_test_home`] with the fake agent CLIs in the Test home's `bin` (inert placeholders:
/// the sessions run on a fake host, so nothing is ever spawned).
pub(super) fn test_home() -> (tempfile::TempDir, TempHome) {
    let (tmp, sb) = bare_test_home();
    sb.install_fake_agents(FakeSource::Placeholder).unwrap();
    (tmp, sb)
}

/// The home the Test home's Run settings name.
fn home_of(sb: &TestHome) -> Home {
    Home::new(&sb.run_settings().unwrap()).unwrap()
}

/// `tuning` launching agents as the production launcher does on `home` (from the Test
/// home's `bin`), a launch's hooks naming a `keitora` and Antigravity files under `sb`'s
/// root (never the machine's).
fn home_tuning(sb: &TestHome, home: &Home, tuning: SessionTuning) -> SessionTuning {
    crate::real::tests::agent_tuning(sb.root(), home, tuning)
}

/// The claude fake a launch in `sb` runs.
fn claude(sb: &TestHome) -> std::path::PathBuf {
    pane_io::cli_exe(&sb.bin(), keitora_tasks::CliKind::Claude)
}

/// Set `sb`'s worktree `wt` of the project registered as `key` to run `cli`, with `id` as
/// its registry conversation for `cli` (`None`: the ids kept), as a switch persists it.
fn switch_lane(sb: &TestHome, key: &str, wt: &str, cli: keitora_tasks::CliKind, id: Option<&str>) {
    use keitora_tasks::{FieldIntent, ProviderIds};
    let view = crate::registry_view::RegistryView::at(sb.registry());
    let config = view.project_config(key).unwrap();
    let ids = match id {
        Some(id) => ProviderIds::keep().with(cli, FieldIntent::Set(id.into())),
        None => ProviderIds::keep(),
    };
    #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
    keitora_core::transfer::persist::persist_worktree_cli_at(&sb.registry(), &config, wt, cli, ids)
        .unwrap();
}

pub(super) fn backend(sb: &TestHome, host: &Arc<FakeHost>) -> Live {
    let home = home_of(sb);
    let tuning = home_tuning(sb, &home, fake::quick_tuning(Arc::default()));
    let b = crate::real::tests::quiet_sessions_tuned(
        home,
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(host.clone())),
        tuning,
    );
    // The server's start (and its resume) is the session worker's first job.
    block_on(b.wait_for_sessions()).unwrap();
    b
}

/// [`backend`] whose recovery runs with `tuning`.
pub(super) fn backend_tuned(sb: &TestHome, host: &Arc<FakeHost>, tuning: SessionTuning) -> Live {
    let home = home_of(sb);
    let tuning = home_tuning(sb, &home, tuning);
    let b = crate::real::tests::quiet_sessions_tuned(
        home,
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(host.clone())),
        tuning,
    );
    block_on(b.wait_for_sessions()).unwrap();
    b
}

/// Quick recovery that waits out an hour's backoff after a death: the server stays down
/// until the user restarts it.
pub(super) fn waiting_tuning() -> SessionTuning {
    SessionTuning {
        recovery: Some(keitora_core::recovery::machine::RecoveryParams {
            backoff: vec![std::time::Duration::from_secs(60 * 60)],
            ..fake::quick_recovery()
        }),
        headroom: Arc::new(fake::SwitchHeadroom::default()),
        ..Default::default()
    }
}

/// Recovery's phase, as `daemon_recovery` reads it.
pub(super) fn phase(b: &Live) -> RecoveryPhase {
    block_on(b.daemon_recovery()).unwrap().phase
}

fn unavailable<T: std::fmt::Debug>(r: Result<T, BackendError>) -> bool {
    matches!(r, Err(BackendError::Unavailable(_)))
}

/// Panes whose shell can't start an agent: a launch and a Restart open a plain shell and say
/// why, keeping the conversation; a launch that must start the agent opens nothing.
#[test]
fn a_shell_that_starts_no_agent_opens_plain_with_a_message() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let why = "the pane's shell dash can't start an agent";
    *keitora_core::locks::lock(&host.no_agent_shell) = Some(why.into());
    let mut rx = b.subscribe();
    let mut notices = || {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if let keitora_surfaces::Event::PlainShellNotice {
                project,
                worktree,
                why,
            } = e
            {
                assert_eq!((project.as_str(), worktree.as_str()), (P, W));
                out.push(why);
            }
        }
        out
    };
    block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(notices(), [why]);
    for fresh in [false, true] {
        block_on(b.session_restart(P, W, fresh)).unwrap();
        assert_eq!(notices(), [why]);
    }
    assert!(host.runs().is_empty(), "{:?}", host.calls());
    let se = b.sessions_for_test().unwrap();
    let key = SessionKey {
        project: P.into(),
        worktree: W.into(),
    };
    assert_eq!(se.resume_store().row(&key), None, "no resume row");
    host.clear();
    let must = se.launch_agent(b.state(), P, W, true, false);
    assert_eq!(must, Err(BackendError::Unavailable(why.into())));
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    assert!(notices().is_empty());
}

/// Every action on a herdr server, by name, with its result reduced to `Unavailable` or
/// not.
fn every_action(b: &Live) -> Vec<(&'static str, bool)> {
    vec![
        (
            "launch",
            unavailable(block_on(b.session_launch(P, W, false))),
        ),
        (
            "restart",
            unavailable(block_on(b.session_restart(P, W, false))),
        ),
        (
            "terminate",
            unavailable(block_on(b.session_terminate(P, W))),
        ),
        ("stop all", unavailable(block_on(b.stop_all_sessions()))),
        ("shutdown", unavailable(block_on(b.daemon_shutdown()))),
        ("daemon restart", unavailable(block_on(b.daemon_restart()))),
    ]
}

pub(super) fn flags(sb: &TestHome) -> SessionFlags {
    FlagStore::open(&sb.herdr_home()).0.load().unwrap()
}

// ---- refusals -------------------------------------------------------------------

#[test]
fn without_a_host_every_session_action_is_refused() {
    let (_tmp, sb) = test_home();
    let b = crate::real::tests::quiet(home_of(&sb), Arc::new(RecordingOpener::default()));
    for (what, refused) in every_action(&b) {
        assert!(refused, "{what}");
    }
    assert!(b.session_map().is_none());
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::NeverStarted
    );
    assert!(!sb.herdr_home().join(flags::FILE).exists());
}

#[test]
fn a_server_that_is_not_the_test_home_s_is_refused_with_no_call() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    host.clear();
    host.set_not_ours(true);
    for (what, refused) in every_action(&b) {
        // A daemon restart is handed to recovery, whose stop and starts are refused in
        // turn (it ends paused).
        assert_eq!(refused, what != "daemon restart", "{what}");
    }
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Paused);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    // Nothing ours was forgotten: the pane is still bound.
    assert!(b.session_map().unwrap().get("proj", W).is_some());
}

#[test]
fn a_start_refused_leaves_the_server_down_and_every_launch_refused() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    host.set_occupied(true);
    let b = backend(&sb, &host);
    let info = block_on(b.daemon_status()).unwrap();
    assert_eq!(info.state, DaemonState::Disconnected);
    assert!(info.reason.unwrap().contains("already runs"));
    assert!(unavailable(block_on(b.session_launch(P, W, false))));
    assert!(unavailable(block_on(b.daemon_shutdown())));
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

/// The home's agents are found only in its agents folder: without the worktree CLI there, a
/// launch is refused before any pane, naming the CLI.
#[test]
fn a_launch_without_the_cli_is_refused_naming_it() {
    let (_tmp, sb) = bare_test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let Err(BackendError::Unavailable(m)) = block_on(b.session_launch(P, W, false)) else {
        panic!("not refused as unavailable");
    };
    assert!(m.contains("claude wasn't found"), "{m}");
    assert_eq!(host.calls(), vec!["start".to_string()]);
}

/// Antigravity is found like the others: a worktree on it with no `agy` in the agents
/// folder is refused before any pane, naming it.
#[test]
fn an_antigravity_worktree_without_its_cli_is_refused_naming_it() {
    let (_tmp, sb) = bare_test_home();
    let mut user = UserConfig::load_from(&sb.registry()).unwrap();
    user.default_cli = Some(keitora_tasks::CliKind::Antigravity);
    #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
    user.save_to(&sb.registry()).unwrap();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let Err(BackendError::Unavailable(m)) = block_on(b.session_launch(P, W, false)) else {
        panic!("not refused as unavailable");
    };
    assert!(m.contains("agy wasn't found"), "{m}");
    assert_eq!(host.calls(), vec!["start".to_string()]);
}

#[test]
fn a_name_two_registry_keys_resolve_to_is_refused() {
    let (_tmp, sb) = test_home();
    let mut user = UserConfig::load_from(&sb.registry()).unwrap();
    let path = user.projects["proj"].path.clone();
    user.register("proj-again", path);
    #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
    user.save_to(&sb.registry()).unwrap();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    assert!(matches!(
        block_on(b.session_launch(P, W, false)),
        Err(BackendError::Invalid(_))
    ));
    assert_eq!(host.calls(), vec!["start".to_string()]);
}

// ---- semantics --------------------------------------------------------------------

/// A launch runs the worktree's CLI from the home's agents folder in a pane carrying the
/// home's pane env.
#[test]
fn a_launch_runs_the_cli_in_the_worktree_with_the_home_s_pane_env() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let gen = block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(gen, 1);
    let (cwd, env) = host.last_create.lock().unwrap().clone().unwrap();
    assert!(
        keitora_tasks::path_key::inside(sb.root(), &cwd),
        "{}",
        cwd.display()
    );
    assert_eq!(
        calls_but_lists(&host),
        vec![
            "start".to_string(),
            format!("create {}", cwd.display()),
            format!("run p1 {}", claude(&sb).display()),
        ]
    );
    let get = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(get("KEITORA_HOME"), sb.home().into_os_string());
    assert_eq!(
        get("KEITORA_CONFIG_HOME"),
        sb.config_home().into_os_string()
    );
    // The pane keeps the server's own PATH and gets no herdr variable.
    assert!(env
        .iter()
        .all(|(k, _)| k != "PATH" && !k.starts_with("HERDR_")));
    // Bound for the pane source, live in the store, idle and confirmed on the rail.
    let binding = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!((binding.pane_id.as_str(), binding.gen), ("p1", 1));
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: true,
            terminated: false
        }
    );
    let row = block_on(b.sessions_list())
        .unwrap()
        .into_iter()
        .find(|r| r.worktree == W)
        .unwrap();
    assert_eq!(row.state, SessionState::Idle);
    assert!(!row.stale);
    assert_eq!(row.pid, None);
}

#[test]
fn terminate_persists_the_flag_before_closing_the_pane() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    // The close is refused, yet the flag is already down on disk.
    host.set_not_ours(true);
    assert!(unavailable(block_on(b.session_terminate(P, W))));
    assert!(flags(&sb).get("proj", W).terminated);
    host.set_not_ours(false);
    host.clear();
    block_on(b.session_terminate(P, W)).unwrap();
    assert_eq!(host.calls(), vec!["close p1".to_string()]);
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: false,
            terminated: true
        }
    );
    assert!(b.session_map().unwrap().get("proj", W).is_none());
}

#[test]
fn restart_is_refused_when_terminated_and_launch_clears_the_flag() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_terminate(P, W)).unwrap();
    host.clear();
    assert!(matches!(
        block_on(b.session_restart(P, W, false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(host.calls().is_empty());
    assert_eq!(block_on(b.session_launch(P, W, false)).unwrap(), 2);
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: true,
            terminated: false
        }
    );
    // A restart makes the new pane before it closes the old one.
    host.clear();
    assert_eq!(block_on(b.session_restart(P, W, true)).unwrap(), 3);
    let calls = host.calls();
    assert!(calls[0].starts_with("create "), "{calls:?}");
    assert_eq!(calls[1], "close p2");
}

/// `W`'s hook row in `sb`'s `proj` store (`None`: none).
fn hook_state(sb: &TestHome) -> Option<String> {
    keitora_tasks::LocalStore::open_read_only(&sb.task_db("proj").to_string_lossy())
        .unwrap()
        .sessions_list()
        .unwrap()
        .into_iter()
        .find(|r| r.worktree == W)
        .map(|r| r.state)
}

/// A relaunch creates the new pane first, then closes the old pane and resets the lane's
/// hook row, then runs the agent: while the new pane is made the old one and its row are
/// as they were, and a create the server refuses leaves both. Windows-only: a live agent's
/// path must be a drive path, so a launch elsewhere is refused before any pane is made.
#[test]
fn a_relaunch_creates_the_new_pane_before_closing_the_old_one() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    sb.write_hook("proj", W, SessionState::Busy).unwrap();
    // Refused at the create: nothing closed, the row untouched.
    host.clear();
    *keitora_core::locks::lock(&host.refuse_create) =
        Some(crate::sessions::HostError::Refused("no".into()));
    assert!(block_on(b.session_restart(P, W, true)).is_err());
    *keitora_core::locks::lock(&host.refuse_create) = None;
    assert!(
        !host.calls().contains(&"close p1".to_string()),
        "{:?}",
        host.calls()
    );
    assert_eq!(hook_state(&sb).as_deref(), Some("busy"));
    assert_eq!(
        b.session_map().unwrap().get("proj", W).unwrap().pane_id,
        "p1"
    );
    // At the create the old pane and its row are still there.
    host.clear();
    let seen = Arc::new(std::sync::Mutex::new(None));
    let (at_create, th) = (Arc::clone(&seen), sb.root().to_path_buf());
    *keitora_core::locks::lock(&host.on_create) = Some(Box::new(move || {
        let th = TestHome::open(&th).unwrap();
        *at_create.lock().unwrap() = hook_state(&th);
    }));
    block_on(b.session_restart(P, W, true)).unwrap();
    assert_eq!(seen.lock().unwrap().as_deref(), Some("busy"));
    let calls = host.calls();
    let at = |want: &dyn Fn(&String) -> bool| calls.iter().position(want).unwrap();
    let create = at(&|c| c.starts_with("create "));
    let close = at(&|c| c == "close p1");
    let run = at(&|c| c.starts_with("run p2 "));
    assert!(create < close && close < run, "{calls:?}");
    // Reset before the agent runs: the new agent's hooks write the row from there.
    assert_eq!(hook_state(&sb).as_deref(), Some("offline"));
}

#[test]
fn stop_all_closes_only_the_session_panes_and_keeps_terminated_flags() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    block_on(b.session_launch("shared-tools", "bravo", false)).unwrap();
    block_on(b.session_terminate(P, "proj")).unwrap();
    host.clear();
    block_on(b.stop_all_sessions()).unwrap();
    let mut calls = host.calls();
    calls.sort();
    assert_eq!(calls, vec!["close p1".to_string(), "close p3".into()]);
    assert!(host.panes().is_empty());
    let f = flags(&sb);
    assert_eq!(f.to_resume(), Vec::<(String, String)>::new());
    assert!(f.get("proj", "proj").terminated);
    assert!(!f.get("proj", W).terminated);
    assert!(b.session_map().unwrap().is_empty());
}

#[test]
fn daemon_shutdown_stops_the_server_and_keeps_the_flags_for_its_next_start() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    host.clear();
    block_on(b.daemon_shutdown()).unwrap();
    assert_eq!(host.calls(), vec!["stop".to_string()]);
    assert_eq!(flags(&sb).to_resume(), vec![("proj".into(), W.into())]);
    let info = block_on(b.daemon_status()).unwrap();
    assert_eq!(info.state, DaemonState::Disconnected);
    assert!(info.restartable);
    assert!(b.session_map().unwrap().is_empty());
    // Down: the rows read as their hooks wrote them, unconfirmed.
    assert!(block_on(b.sessions_list()).unwrap().iter().all(|r| r.stale));
    host.clear();
    block_on(b.daemon_restart()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    // The new server starts empty; the live session is launched on it again.
    let calls = calls_but_lists(&host);
    assert_eq!(calls[0], "start");
    assert!(calls[1].starts_with("create "), "{calls:?}");
    assert!(calls[2].starts_with("run p"), "{calls:?}");
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, 2);
}

// ---- resume -----------------------------------------------------------------------

/// Flags as a previous run left them.
pub(super) fn seed_flags(sb: &TestHome, entries: &[(&str, &str, Flag)]) {
    FlagStore::open(&sb.herdr_home())
        .0
        .update(|f| {
            for (key, wt, flag) in entries {
                f.set(key, wt, *flag);
            }
        })
        .unwrap();
}

pub(super) const LIVE: Flag = Flag {
    live: true,
    terminated: false,
};

#[test]
fn a_start_relaunches_the_live_sessions_and_never_the_terminated() {
    let (_tmp, sb) = test_home();
    seed_flags(
        &sb,
        &[
            ("proj", W, LIVE),
            (
                "proj",
                "proj",
                Flag {
                    live: true,
                    terminated: true,
                },
            ),
            (
                "shared-tools",
                "bravo",
                Flag {
                    live: false,
                    terminated: false,
                },
            ),
        ],
    );
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let calls = calls_but_lists(&host);
    assert_eq!(calls[0], "start");
    assert!(calls[1].starts_with("create "), "{calls:?}");
    // The resume runs the CLI's fake (the registry persisted no conversation to resume).
    assert_eq!(calls[2], format!("run p1 {}", claude(&sb).display()));
    assert_eq!(calls.len(), 3, "only the live, unterminated one: {calls:?}");
    let map = b.session_map().unwrap();
    assert_eq!(map.get("proj", W).unwrap().gen, 1);
    assert!(map.get("proj", "proj").is_none());
    assert!(map.get("shared-tools", "bravo").is_none());
    // The flags are as the launch path leaves them: the terminated one stays terminated.
    let f = flags(&sb);
    assert_eq!(f.get("proj", W), LIVE);
    assert!(f.get("proj", "proj").terminated);
}

#[test]
fn a_session_that_no_longer_resolves_is_skipped_and_the_rest_resume() {
    let (_tmp, sb) = test_home();
    seed_flags(
        &sb,
        &[
            ("gone-proj", W, LIVE),
            ("proj", "deleted-wt", LIVE),
            ("proj", W, LIVE),
        ],
    );
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let creates = host
        .calls()
        .iter()
        .filter(|c| c.starts_with("create "))
        .count();
    assert_eq!(creates, 1, "{:?}", host.calls());
    assert!(b.session_map().unwrap().get("proj", W).is_some());
}

#[test]
fn a_refused_start_resumes_nothing() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let host = Arc::new(FakeHost::default());
    host.set_occupied(true);
    let b = backend(&sb, &host);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert!(b.session_map().unwrap().is_empty());
    assert_eq!(flags(&sb).get("proj", W), LIVE, "kept for the next start");
}

#[test]
fn without_a_host_nothing_resumes() {
    let (_tmp, sb) = test_home();
    seed_flags(&sb, &[("proj", W, LIVE)]);
    let before = std::fs::read(sb.herdr_home().join(flags::FILE)).unwrap();
    let b = crate::real::tests::quiet(home_of(&sb), Arc::new(RecordingOpener::default()));
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::NeverStarted
    );
    assert!(b.session_map().is_none());
    assert_eq!(
        std::fs::read(sb.herdr_home().join(flags::FILE)).unwrap(),
        before,
        "the flags are left alone"
    );
}

// ---- a server that outlived the app ---------------------------------------------

/// A session launched on `host`, then the app quits leaving the server running: the
/// session's binding as the quit left it.
fn launched_then_quit(sb: &TestHome, host: &Arc<FakeHost>) -> Binding {
    let b = backend(sb, host);
    let gen = block_on(b.session_launch(P, W, false)).unwrap();
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!(bound.gen, gen);
    let saved = flags(sb).pane("proj", W).cloned().unwrap();
    assert_eq!(
        (
            saved.pane_id.as_str(),
            saved.terminal_id.as_str(),
            saved.generation
        ),
        (bound.pane_id.as_str(), bound.terminal_id.as_str(), gen),
        "the launch recorded its pane"
    );
    drop(b);
    bound
}

#[test]
fn restart_adopts_panes_recorded_in_flags() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let before = launched_then_quit(&sb, &host);
    host.leave_running();
    host.clear();
    let b = backend(&sb, &host);
    // The same pane, its generation and no resume: nothing is created or run.
    let calls = host.calls();
    assert_eq!(
        calls[..2],
        ["start".to_string(), format!("adopt {}", before.pane_id)]
    );
    assert!(
        !calls
            .iter()
            .any(|c| c.starts_with("create ") || c.starts_with("run ")),
        "{calls:?}"
    );
    let after = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!(after, before);
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    assert_eq!(flags(&sb).get("proj", W), LIVE);
    // The pane taken back is the session's own: a restart replaces it, under a generation
    // past the one taken back.
    host.clear();
    let gen = block_on(b.session_restart(P, W, false)).unwrap();
    assert!(gen > before.gen, "{gen} after {}", before.gen);
    let calls = host.calls();
    assert!(
        calls.contains(&format!("close {}", before.pane_id)),
        "{calls:?}"
    );
}

#[test]
fn lost_pane_falls_back_to_new_generation() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let before = launched_then_quit(&sb, &host);
    // The pane went while the app was closed: the session resumes on a new pane.
    host.remove_pane(&before.pane());
    host.leave_running();
    host.clear();
    let b = backend(&sb, &host);
    let calls = host.calls();
    assert_eq!(
        calls[..2],
        ["start".to_string(), format!("adopt {}", before.pane_id)]
    );
    assert!(calls[2].starts_with("create "), "{calls:?}");
    let after = b.session_map().unwrap().get("proj", W).unwrap();
    assert_ne!(after.pane_id, before.pane_id);
    assert_eq!(
        flags(&sb).pane("proj", W).map(|p| p.pane_id.clone()),
        Some(after.pane_id.clone()),
        "the new pane is the one recorded"
    );
    drop(b);
    // A server that started anew runs none of the old panes: nothing is taken back, the
    // recorded pane is forgotten and the session resumes.
    host.clear();
    let b = backend(&sb, &host);
    let calls = host.calls();
    assert_eq!(calls[0], "start");
    assert!(!calls.iter().any(|c| c.starts_with("adopt")), "{calls:?}");
    assert!(calls[1].starts_with("create "), "{calls:?}");
    let resumed = b.session_map().unwrap().get("proj", W).unwrap();
    assert_ne!(resumed.pane_id, after.pane_id);
}

/// A perf run seeds sessions, then its process ends with no stop and no server stop (its
/// kill-on-close Job takes the server with it): every launched lane's live flag is still
/// on disk, and the next start on a new server resumes each of them.
#[cfg(windows)]
#[test]
fn live_flags_survive_the_end_of_the_seed_process_over_the_fake_host() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    // The process ends: no stop_all, no shutdown.
    drop(b);
    let mut live = flags(&sb).to_resume();
    live.sort();
    assert_eq!(
        live,
        vec![
            ("proj".to_string(), "alpha".to_string()),
            ("proj".into(), "proj".into())
        ]
    );
    assert_eq!(flags(&sb).get("proj", W), LIVE);
    // The Job ended the server: the next start is on a new one, with none of the old panes.
    let fresh = Arc::new(FakeHost::default());
    let b = backend(&sb, &fresh);
    let calls = fresh.calls();
    assert_eq!(calls[0], "start");
    assert!(!calls.iter().any(|c| c.starts_with("adopt")), "{calls:?}");
    let creates = calls.iter().filter(|c| c.starts_with("create ")).count();
    assert_eq!(creates, 2, "{calls:?}");
    let map = b.session_map().unwrap();
    assert!(map.get("proj", W).is_some() && map.get("proj", "proj").is_some());
}

#[test]
fn the_overlay_reads_launched_lanes_and_leaves_the_rest_as_hooks_wrote_them() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let rows = |b: &Live| {
        block_on(b.sessions_list())
            .unwrap()
            .into_iter()
            .map(|r| (r.worktree, r.state, r.stale))
            .collect::<Vec<_>>()
    };
    // Connected, nothing launched: every row confirmed, as its hook wrote it.
    assert_eq!(
        rows(&b),
        vec![
            (W.to_string(), SessionState::Busy, false),
            ("proj".into(), SessionState::Idle, false),
        ]
    );
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    block_on(b.session_terminate(P, "proj")).unwrap();
    assert_eq!(
        rows(&b),
        vec![
            (W.to_string(), SessionState::Idle, false),
            ("proj".into(), SessionState::Offline, false),
        ]
    );
    let wts = block_on(b.worktrees()).unwrap().worktrees;
    let terminated: Vec<&str> = wts
        .iter()
        .filter(|w| w.terminated)
        .map(|w| w.name.as_str())
        .collect();
    assert_eq!(terminated, vec!["proj"]);
    let hints = block_on(b.daemon_list_sessions()).unwrap();
    assert_eq!(hints.len(), 1);
    assert_eq!((hints[0].project.as_str(), hints[0].gen), (P, 1));
}

/// `key`'s overview rows: (worktree, state, agent).
fn overview_rows(b: &Live, key: &str) -> Vec<(String, SessionState, Option<AgentPresence>)> {
    block_on(b.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.key == key)
        .unwrap()
        .sessions
        .into_iter()
        .map(|r| (r.worktree, r.state, r.agent))
        .collect()
}

#[test]
fn a_failed_reset_creates_no_pane_and_settles_the_map() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let db = sb.task_db("other-proj");
    let _ = std::fs::remove_file(&db);
    std::fs::create_dir_all(&db).unwrap();
    let map = b.session_map().unwrap();
    let mut rx = map.subscribe();
    host.clear();
    let r = block_on(b.session_launch("other-proj", "other-proj", false));
    assert!(matches!(r, Err(BackendError::Failed(_))), "{r:?}");
    assert!(
        !host.calls().iter().any(|c| c.starts_with("create")),
        "{:?}",
        host.calls()
    );
    let mut heard = Vec::new();
    while let Ok(k) = rx.try_recv() {
        heard.push(k);
    }
    assert!(
        heard.contains(&("other-proj".to_string(), "other-proj".to_string())),
        "{heard:?}"
    );
    assert!(map.get("other-proj", "other-proj").is_none());
}

#[test]
fn a_running_lane_whose_task_db_is_gone_still_shows_in_the_overview() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch("other-proj", "other-proj", false)).unwrap();
    let db = sb.task_db("other-proj");
    assert!(db.is_file(), "the launch's reset created the DB");
    // The backend's own first poll pass and the drive serve it starts read every task DB
    // while the launch runs; Windows refuses to delete a file one of them still has open.
    b.settle_background_reads();
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    assert!(!db.exists());
    let want = vec![(
        "other-proj".to_string(),
        SessionState::Idle,
        Some(AgentPresence::Starting),
    )];
    assert_eq!(overview_rows(&b, "other-proj"), want);
    block_on(b.set_active_project("other-proj")).unwrap();
    let listed: Vec<_> = block_on(b.sessions_list())
        .unwrap()
        .into_iter()
        .map(|r| (r.worktree, r.state, r.agent))
        .collect();
    assert_eq!(listed, want, "the overview and the session list agree");
}

// ---- which conversation a launch comes back in -------------------------------------

/// A backend whose host plays Claude over the Test home's own Claude home (each fresh start
/// writes a transcript there).
pub(super) fn on_transcripts(sb: &TestHome) -> (Live, Arc<FakeHost>) {
    let host = Arc::new(FakeHost::with_claude_projects(claude_projects(sb)));
    let b = backend(sb, &host);
    (b, host)
}

/// `wts` of `P` launched once each on [`on_transcripts`] (each conversation's transcript
/// written), then their panes gone and forgotten: live in the flags with no pane anywhere,
/// ready to resume.
pub(super) fn resumable(sb: &TestHome, wts: &[&str]) -> (Live, Arc<FakeHost>) {
    let (b, host) = on_transcripts(sb);
    let map = b.session_map().unwrap();
    for wt in wts {
        block_on(b.session_launch(P, wt, false)).unwrap();
        let bound = map.get("proj", wt).unwrap();
        host.remove_pane(&bound.pane());
        map.unbind("proj", wt);
    }
    host.clear();
    (b, host)
}

pub(super) fn claude_projects(sb: &TestHome) -> std::path::PathBuf {
    sb.user().join(".claude").join("projects")
}

/// The resume store's key of `P`/`W`.
fn resume_key() -> SessionKey {
    SessionKey {
        project: P.into(),
        worktree: W.into(),
    }
}

/// `W`'s folder, as its launch's create saw it.
pub(super) fn worktree_dir(b: &Live) -> std::path::PathBuf {
    b.session_map().unwrap().get("proj", W).unwrap().cwd
}

/// The folder of the home's lane `key`/`wt` (where its launches create their panes).
pub(super) fn lane_folder(b: &Live, key: &str, wt: &str) -> std::path::PathBuf {
    let se = b.sessions_for_test().unwrap();
    let lanes = &se.paths().lanes;
    lanes
        .iter()
        .find(|l| l.key == key && l.worktree == wt)
        .unwrap_or_else(|| panic!("no lane {key}/{wt}: {lanes:?}"))
        .dir
        .clone()
}

/// The calls that ran on `host`, less its pane list reads: the shared poller reads the
/// list on its own schedule, so the count is no launch's own.
pub(super) fn calls_but_lists(host: &FakeHost) -> Vec<String> {
    host.calls().into_iter().filter(|c| c != "list").collect()
}

/// The `n`th transcript a fresh Claude start writes on the fake host.
pub(super) fn fake_conversation(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// Write `<id>.jsonl` in `cwd`'s transcript folder, modified `secs` from now.
pub(super) fn write_transcript(sb: &TestHome, cwd: &std::path::Path, id: &str, secs: u64) {
    let dir = claude_projects(sb)
        .join(keitora_core::transfer::transcript::encoded_cwd_dir_name(cwd).unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{id}.jsonl"));
    std::fs::write(&file, "{}\n").unwrap();
    let mtime = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
}

/// `W`'s stored (id, cleared id).
fn stored(b: &Live) -> (Option<String>, Option<String>) {
    let row = b
        .sessions_for_test()
        .unwrap()
        .resume_store()
        .row(&resume_key())
        .unwrap();
    (row.session_id, row.cleared_id)
}

/// The resume notices in `events`, as (outcome, fell back).
fn notices(events: &[keitora_surfaces::Event]) -> Vec<(keitora_surfaces::ResumeOutcome, bool)> {
    events
        .iter()
        .filter_map(|e| match e {
            keitora_surfaces::Event::ResumeNotice {
                project,
                worktree,
                outcome,
                fell_back,
            } => {
                assert_eq!((project.as_str(), worktree.as_str()), (P, W));
                Some((*outcome, *fell_back))
            }
            _ => None,
        })
        .collect()
}

/// The last agent run that reached the host, without its pane.
fn last_run(host: &FakeHost) -> String {
    let run = host.runs().pop().unwrap();
    run.split_once(' ')
        .unwrap()
        .1
        .split_once(' ')
        .unwrap()
        .1
        .to_string()
}

fn claude_line(sb: &TestHome, tail: &str) -> String {
    let exe = claude(sb).display().to_string();
    if tail.is_empty() {
        exe
    } else {
        format!("{exe} {tail}")
    }
}

/// A Test home lane running Antigravity launches its fake from `bin` (`agy.exe`, our own
/// compiled fake), fresh while the Test home's own brain folder doesn't hold the registry's
/// conversation; once it does, a Restart resumes it with `--conversation <id>`, and a Fresh
/// starts new again.
#[test]
fn a_test_home_antigravity_lane_launches_its_fake_and_resumes_its_conversation() {
    use keitora_tasks::CliKind;
    let (_tmp, sb) = test_home();
    let id = "0b9e6c3e-1f2a";
    switch_lane(&sb, "proj", W, CliKind::Antigravity, Some(id));
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let agy = pane_io::cli_exe(&sb.bin(), CliKind::Antigravity);
    assert!(agy.is_file(), "the sandbox's own fake");
    let agy = agy.display().to_string();
    block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(last_run(&host), agy, "no brain folder: fresh, never -c");
    let brain = keitora_core::run::tools::agy_state_dir(&sb.user()).join("brain");
    assert!(
        brain.starts_with(sb.root()),
        "the sandbox's own: {}",
        brain.display()
    );
    std::fs::create_dir_all(brain.join(id)).unwrap();
    host.clear();
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(last_run(&host), format!("{agy} --conversation {id}"));
    host.clear();
    block_on(b.session_restart(P, W, true)).unwrap();
    assert_eq!(last_run(&host), agy, "fresh");
}

#[test]
fn a_restart_resumes_the_conversation_the_launch_started() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    let mut rx = b.subscribe();
    block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, ""));
    assert!(
        notices(&drain(&mut rx)).is_empty(),
        "a new conversation says nothing"
    );
    block_on(b.session_restart(P, W, false)).unwrap();
    let first = fake_conversation(1);
    assert_eq!(
        last_run(&host),
        claude_line(&sb, &format!("--resume {first}"))
    );
    let events = drain(&mut rx);
    assert_eq!(notices(&events), [(ResumeOutcome::Resumed, false)]);
    // The notice follows the launch's own events.
    let at = |want: fn(&keitora_surfaces::Event) -> bool| events.iter().position(want);
    let notice = at(|e| matches!(e, keitora_surfaces::Event::ResumeNotice { .. })).unwrap();
    let worktrees = at(|e| matches!(e, keitora_surfaces::Event::WorktreesChanged)).unwrap();
    assert!(worktrees < notice, "{events:?}");
    assert_eq!(stored(&b), (Some(first), None));
}

#[test]
fn fresh_clears_the_conversation_and_the_next_restart_resumes_the_new_one() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    let mut rx = b.subscribe();
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_restart(P, W, true)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, ""));
    assert!(
        notices(&drain(&mut rx)).is_empty(),
        "a plain fresh start says nothing"
    );
    assert_eq!(stored(&b), (None, Some(fake_conversation(1))));
    block_on(b.session_restart(P, W, false)).unwrap();
    let second = fake_conversation(2);
    assert_eq!(
        last_run(&host),
        claude_line(&sb, &format!("--resume {second}"))
    );
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
    assert_eq!(stored(&b), (Some(second), Some(fake_conversation(1))));
}

/// A fresh launch (not only a restart) starts anew too.
#[test]
fn a_fresh_launch_starts_anew() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_terminate(P, W)).unwrap();
    block_on(b.session_launch(P, W, true)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, ""));
    assert_eq!(stored(&b), (None, Some(fake_conversation(1))));
}

/// After `/clear` the worktree's newest transcript is the new conversation: a fresh start
/// clears that one, not the conversation the launch began.
#[test]
fn a_clear_command_then_fresh_clears_the_newest_conversation() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    write_transcript(&sb, &worktree_dir(&b), "after-clear-1", 10);
    block_on(b.session_restart(P, W, true)).unwrap();
    assert_eq!(stored(&b), (None, Some("after-clear-1".into())));
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(
        last_run(&host),
        claude_line(&sb, &format!("--resume {}", fake_conversation(2)))
    );
}

/// The known edge: a fresh start whose conversation wrote no transcript yet leaves only
/// the old one, cleared and never taken back, so the next restart continues the newest.
#[test]
fn a_restart_before_the_fresh_conversation_wrote_a_transcript_continues() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    // This host writes no transcript: only the one seeded below exists.
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    write_transcript(&sb, &worktree_dir(&b), "old-1", 0);
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, "--resume old-1"));
    block_on(b.session_restart(P, W, true)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, ""));
    let mut rx = b.subscribe();
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, "--continue"));
    assert_eq!(
        notices(&drain(&mut rx)),
        [(ResumeOutcome::Continued, false)]
    );
    assert_eq!(stored(&b), (None, Some("old-1".into())));
}

/// A stored id too long to type continues instead.
#[test]
fn a_stored_id_over_64_bytes_continues() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let long = "a".repeat(host::RESUME_ID_MAX + 1);
    write_transcript(&sb, &worktree_dir(&b), &long, 10);
    let mut rx = b.subscribe();
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(stored(&b).0.as_deref(), Some(long.as_str()), "it is stored");
    assert_eq!(last_run(&host), claude_line(&sb, "--continue"));
    assert_eq!(
        notices(&drain(&mut rx)),
        [(ResumeOutcome::Continued, false)]
    );
}

/// A live lane writes no resume row and says nothing.
#[test]
fn a_live_lane_launch_touches_no_resume_row() {
    let (tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = live_lane(&sb, &tmp, &host);
    let mut rx = b.subscribe();
    block_on(b.session_launch(P, W, true)).unwrap();
    let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, keitora_surfaces::Event::ResumeNotice { .. })),
        "{events:?}"
    );
    let db = sb.herdr_home().join(resume::FILE);
    let (store, _) = resume::ResumeStore::open(db.parent().unwrap());
    assert_eq!(
        store.row(&SessionKey {
            project: P.into(),
            worktree: W.into()
        }),
        None
    );
}

// ---- the server going by itself, and reads that never wait -----------------------

use keitora_surfaces::contract::{drain, drain_told};

/// What `rx` was told, without recovery's own read-outs: a user launch tells recovery it
/// took the lane, and the driver emits its payload whenever that settles a new lane, on its
/// own thread, so a test subscribed after a launch may or may not hear it.
fn told_but_recovery(rx: &mut keitora_surfaces::EventReceiver) -> Vec<keitora_surfaces::Event> {
    drain_told(rx)
        .into_iter()
        .filter(|e| !matches!(e, keitora_surfaces::Event::DaemonRecovery(_)))
        .collect()
}

/// How long a test here waits for what a thread of its own hears (an exit), and how often
/// it looks.
pub(super) const WAIT: Duration = Duration::from_secs(5);
pub(super) const POLL: Duration = Duration::from_millis(10);

#[test]
fn a_server_that_exits_by_itself_reads_down_and_its_sessions_go() {
    use keitora_surfaces::Event;
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    // Recovery waits out a long backoff: the server stays down until the user restarts it.
    let b = backend_tuned(&sb, &host, waiting_tuning());
    block_on(b.session_launch(P, W, false)).unwrap();
    let mut rx = b.subscribe();
    host.crash("killed");
    assert!(eventually(WAIT, POLL, || block_on(b.daemon_status())
        .unwrap()
        .state
        == DaemonState::Disconnected));
    let info = block_on(b.daemon_status()).unwrap();
    assert!(info.reason.unwrap().contains("killed"));
    assert!(info.restartable);
    assert!(b.session_map().unwrap().is_empty());
    assert!(block_on(b.daemon_list_sessions()).unwrap().is_empty());
    assert!(eventually(WAIT, POLL, || {
        let ev = drain(&mut rx);
        ev.iter().any(|e| {
            matches!(e, Event::DaemonStatus(d)
            if d.state == DaemonState::Disconnected)
        }) || ev.iter().any(|e| matches!(e, Event::SessionsChanged))
    }));
    // The flags stay: a daemon restart resumes the session on a new server.
    assert_eq!(flags(&sb).to_resume(), vec![("proj".into(), W.into())]);
    assert!(eventually(WAIT, POLL, || phase(&b) == RecoveryPhase::Down));
    block_on(b.daemon_restart()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, 2);
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
}

/// The rail reads the server once when it opens; the poll keeps its dock and the quit
/// question's session count current from then on (the dock's own tests cover its cadence).
#[test]
fn each_poll_tells_the_dock_the_servers_session_count_and_stats() {
    use keitora_surfaces::Event;
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    b.stop_poll_timer();
    let mut rx = b.subscribe();
    let counts = |ev: &[Event]| -> Vec<u32> {
        ev.iter()
            .filter_map(|e| match e {
                Event::DaemonStatus(d) if d.state == DaemonState::Connected => {
                    Some(d.session_count)
                }
                _ => None,
            })
            .collect()
    };

    // The status may already have been told (the backend's first pass can run before the
    // subscription); the stats are told on every pass while the server runs.
    b.poll_sessions_once();
    let ev = drain(&mut rx);
    assert!(counts(&ev).iter().all(|&n| n == 0), "{ev:?}");
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::DaemonStats(s) if s.running)),
        "{ev:?}"
    );

    block_on(b.session_launch(P, W, false)).unwrap();
    drain(&mut rx);
    b.poll_sessions_once();
    let ev = drain(&mut rx);
    assert_eq!(
        counts(&ev),
        vec![1],
        "the launched session is counted: {ev:?}"
    );
}
#[test]
fn a_shutdown_is_not_an_exit_and_an_old_exit_changes_nothing() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.daemon_shutdown()).unwrap();
    // A late exit after the stop is not news: the reason stays the shutdown's.
    host.crash("late");
    std::thread::sleep(std::time::Duration::from_millis(100));
    let info = block_on(b.daemon_status()).unwrap();
    assert_eq!(info.reason.as_deref(), Some("shut down"));
    block_on(b.daemon_restart()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    assert!(b.session_map().unwrap().get("proj", W).is_some());
}

#[test]
fn the_daemon_reads_answer_while_a_session_action_runs() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let dir = lane_folder(&b, "proj", W);
    let release = host.hold_create_in(&dir);
    // The launch holds the session worker inside its create.
    let launch = b.session_launch(P, W, false);
    let launching = std::thread::spawn(move || block_on(launch));
    assert!(eventually(WAIT, POLL, || !host.create_hold_waits_in(&dir)));
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    assert!(block_on(b.daemon_stats()).unwrap().running);
    assert!(block_on(b.daemon_list_sessions()).unwrap().is_empty());
    release.send(()).unwrap();
    assert_eq!(launching.join().unwrap().unwrap(), 1);
}

#[test]
fn a_refused_restart_tells_the_pane_source_at_once() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let map = b.session_map().unwrap();
    let mut rx = map.subscribe();
    host.set_not_ours(true);
    assert!(unavailable(block_on(b.session_restart(P, W, false))));
    let mut heard = Vec::new();
    while let Ok(k) = rx.try_recv() {
        heard.push(k);
    }
    assert!(
        heard.contains(&("proj".to_string(), W.to_string())),
        "{heard:?}"
    );
    assert!(!map.pending("proj", W));
    // The session it had is still bound.
    assert_eq!(map.get("proj", W).unwrap().gen, 1);
}

#[test]
fn a_broken_flag_file_never_fails_an_action() {
    let (_tmp, sb) = test_home();
    std::fs::create_dir_all(sb.herdr_home()).unwrap();
    std::fs::write(sb.herdr_home().join(flags::FILE), "{not json").unwrap();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    assert_eq!(block_on(b.session_launch(P, W, false)).unwrap(), 1);
    block_on(b.session_terminate(P, W)).unwrap();
    assert!(flags(&sb).get("proj", W).terminated);
    let aside = std::fs::read_dir(sb.herdr_home())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".broken-"))
        .count();
    assert_eq!(aside, 1, "the broken file was moved aside, not deleted");
}

// ---- an agent that exits at once, and one the user quit -----------------------------

/// A host with one pane running a fake agent at `exe` (in `dir`).
fn host_with_agent(dir: &std::path::Path) -> (Arc<FakeHost>, HostPane, std::path::PathBuf) {
    let host = Arc::new(FakeHost::default());
    host.start().unwrap();
    let pane = host.create(dir, &[], None).unwrap();
    let exe = dir.join(keitora_test_home::exe_name("claude"));
    host.run_agent(&pane, &exe, AgentArgs::none()).unwrap();
    (host, pane, exe)
}

/// A pane poller over `host`, under a generation that never moves.
fn poller_of(host: &Arc<FakeHost>) -> Arc<pane_io::PanePoller> {
    pane_io::PanePoller::new(host.clone(), Arc::default())
}

#[test]
fn a_pane_gone_from_the_list_is_seen_gone_without_waiting_the_cap() {
    use std::time::{Duration, Instant};
    let tmp = tempfile::TempDir::new().unwrap();
    let (host, pane, exe) = host_with_agent(tmp.path());
    let poller = poller_of(&host);
    host.remove_pane(&pane);
    let started = Instant::now();
    let mut waiter = poller.watch(&pane.pane_id);
    let seen = pane_io::wait_seen(
        host.rules().flavor(),
        &*host,
        Some(&mut waiter),
        &pane,
        &exe,
        SEEN_CAP,
        &|| true,
    );
    assert_eq!(seen, Seen::Gone);
    assert!(started.elapsed() < SEEN_CAP / 5, "{:?}", started.elapsed());
    // Without a waiter (an update line's wait) the pane just doesn't run it.
    let short = Duration::from_millis(200);
    assert!(!pane_io::wait_runs(
        host.rules().flavor(),
        &*host,
        &pane,
        &exe,
        short
    ));
    // A list that can't be read is unknown, never gone: the process list answers.
    host.fail_list
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let seen = pane_io::wait_seen(
        host.rules().flavor(),
        &*host,
        Some(&mut waiter),
        &pane,
        &exe,
        short,
        &|| true,
    );
    assert_eq!(seen, Seen::NoPids);
}

/// A launch told to stop ends its seen wait and its watch at the next look, without
/// reading the lists again.
#[test]
fn a_stop_ends_a_seen_wait_and_a_watch_at_the_next_look() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    let tmp = tempfile::TempDir::new().unwrap();
    let (host, pane, _exe) = host_with_agent(tmp.path());
    let poller = poller_of(&host);
    let other = tmp.path().join(keitora_test_home::exe_name("codex"));
    // Two looks go on as usual; the third is told to stop.
    let looks = AtomicU32::new(0);
    let still = || looks.fetch_add(1, Ordering::SeqCst) < 2;
    host.clear();
    let started = Instant::now();
    let mut waiter = poller.watch(&pane.pane_id);
    let seen = pane_io::wait_seen(
        host.rules().flavor(),
        &*host,
        Some(&mut waiter),
        &pane,
        &other,
        SEEN_CAP,
        &still,
    );
    drop(waiter);
    assert_eq!(seen, Seen::Stopped);
    assert!(started.elapsed() < SEEN_CAP / 5, "{:?}", started.elapsed());
    let lists = |host: &FakeHost| host.calls().iter().filter(|c| *c == "list").count();
    assert_eq!(lists(&host), 2, "{:?}", host.calls());
    looks.store(0, Ordering::SeqCst);
    host.clear();
    let window = Duration::from_secs(5);
    let started = Instant::now();
    let mut waiter = poller.watch(&pane.pane_id);
    assert_eq!(
        pane_io::watch_window(&mut waiter, window, &still),
        pane_io::Watch::Stopped
    );
    assert!(started.elapsed() < window / 5, "{:?}", started.elapsed());
    assert_eq!(lists(&host), 2, "{:?}", host.calls());
}

#[test]
fn the_window_sees_a_pane_leave_and_never_takes_a_failed_list_for_one() {
    use std::time::Instant;
    let tmp = tempfile::TempDir::new().unwrap();
    let host = Arc::new(FakeHost::default());
    host.start().unwrap();
    let poller = poller_of(&host);
    let exe = tmp.path().join(keitora_test_home::exe_name("claude"));
    host.exit_after_lists_in(tmp.path(), [1]);
    let leaving = host.create(tmp.path(), &[], None).unwrap();
    host.run_agent(&leaving, &exe, AgentArgs::none()).unwrap();
    let watch = |pane: &HostPane| {
        let mut waiter = poller.watch(&pane.pane_id);
        pane_io::watch_window(&mut waiter, EARLY_EXIT_WINDOW, &|| true)
    };
    assert_eq!(watch(&leaving), pane_io::Watch::Gone);
    let staying = host.create(tmp.path(), &[], None).unwrap();
    host.run_agent(&staying, &exe, AgentArgs::none()).unwrap();
    let started = Instant::now();
    assert_eq!(watch(&staying), pane_io::Watch::Stayed);
    assert!(started.elapsed() >= EARLY_EXIT_WINDOW);
    host.remove_pane(&staying);
    host.fail_list
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(watch(&staying), pane_io::Watch::Stayed);
}

/// A `.cmd` shim never runs as itself: it is seen once a process other than the pane's
/// shell runs, never by the shell alone nor by a list that names no shell; an `.exe` still
/// needs its own image. Not on Linux: there the rules are Windows' while the fake's
/// processes are Unix ones.
#[test]
fn a_cmd_shim_is_seen_by_a_process_besides_the_shell_only() {
    use std::time::Duration;
    let tmp = tempfile::TempDir::new().unwrap();
    let host = FakeHost::default();
    host.start().unwrap();
    let pane = host.create(tmp.path(), &[], None).unwrap();
    let cmd = tmp.path().join("claude.cmd");
    let exe = tmp.path().join(keitora_test_home::exe_name("claude"));
    let look = |exe: &std::path::Path| {
        pane_io::wait_seen(
            host.rules().flavor(),
            &host,
            None,
            &pane,
            exe,
            Duration::ZERO,
            &|| true,
        )
    };
    let fixed = |shell_pid, pids| {
        *keitora_core::locks::lock(&host.procs) =
            fake::Procs::Fixed(Ok(PaneProcesses { shell_pid, pids }));
    };
    fixed(Some(1001), vec![1001]);
    assert_eq!(look(&cmd), Seen::Others, "the shell alone");
    fixed(None, vec![7]);
    assert_eq!(look(&cmd), Seen::Others, "no shell to tell it from");
    fixed(Some(1001), vec![]);
    assert_eq!(look(&cmd), Seen::NoPids);
    *keitora_core::locks::lock(&host.procs) = fake::Procs::Auto;
    // The shim runs under the shell as another process (a `cmd.exe` running the batch).
    host.run_agent(&pane, &cmd, AgentArgs::none()).unwrap();
    assert_eq!(look(&cmd), Seen::Runs);
    assert_eq!(look(&exe), Seen::Others, "an .exe needs its own image");
}

/// The agent runs that reached the host, each without its pane, and the panes they ran in.
fn runs_and_panes(host: &FakeHost) -> (Vec<String>, Vec<String>) {
    host.runs()
        .iter()
        .map(|run| {
            let (pane, line) = run.strip_prefix("run ").unwrap().split_once(' ').unwrap();
            (line.to_string(), pane.to_string())
        })
        .unzip()
}

/// `W`'s transcript folder.
pub(super) fn transcript_dir(sb: &TestHome, b: &Live) -> std::path::PathBuf {
    claude_projects(sb)
        .join(keitora_core::transfer::transcript::encoded_cwd_dir_name(&worktree_dir(b)).unwrap())
}

/// A resume whose transcript went between the decision and the run exits at once; so does
/// the continue after it (nothing left); the fresh start runs, on a pane of its own each
/// time, and the notice says it fell back. The stored id stays.
#[test]
fn a_resume_whose_transcript_went_falls_back_to_continue_then_fresh() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let dir = transcript_dir(&sb, &b);
    *keitora_core::locks::lock(&host.on_create) = Some(Box::new(move || {
        std::fs::remove_dir_all(&dir).unwrap();
    }));
    host.clear();
    let mut rx = b.subscribe();
    let first = fake_conversation(1);
    block_on(b.session_restart(P, W, false)).unwrap();
    let (runs, panes) = runs_and_panes(&host);
    assert_eq!(
        runs,
        [
            claude_line(&sb, &format!("--resume {first}")),
            claude_line(&sb, "--continue"),
            claude_line(&sb, ""),
        ]
    );
    assert_eq!(panes, ["p2", "p3", "p4"], "a new pane each time");
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Fresh, true)]);
    assert_eq!(stored(&b), (Some(first), None), "the stored id is kept");
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!(bound.pane_id, "p4");
    assert_eq!(host.panes(), [bound.pane()]);
    assert!(flags(&sb).get("proj", W).live);
}

/// A resume and the continue after it each exit within the window after being bound; the
/// fresh start stays, bound on its own pane with the generation after theirs.
#[test]
fn a_chain_of_exits_within_the_window_falls_back_to_fresh() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    // The resume and the continue are seen at their first read, then gone at their next.
    host.exit_after_lists_in(&worktree_dir(&b), [1, 1]);
    host.clear();
    let mut rx = b.subscribe();
    let first = fake_conversation(1);
    let gen = block_on(b.session_restart(P, W, false)).unwrap();
    let (runs, panes) = runs_and_panes(&host);
    assert_eq!(
        runs,
        [
            claude_line(&sb, &format!("--resume {first}")),
            claude_line(&sb, "--continue"),
            claude_line(&sb, ""),
        ]
    );
    assert_eq!(panes, ["p2", "p3", "p4"]);
    assert_eq!(gen, 4);
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!((bound.gen, bound.pane_id.as_str()), (4, "p4"));
    assert_eq!(host.panes(), [bound.pane()]);
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Fresh, true)]);
}

/// An agent that exits at every step (its transcript gone before the resume and the
/// continue, the fresh one's pane gone at once) did not start: the error names the CLI,
/// the last step's reason and every step tried, the last pane
/// is closed and nothing is bound. The spawn-failed screen shows it as it is.
#[test]
fn an_agent_that_exits_at_every_step_did_not_start_naming_each_step() {
    use keitora_surfaces::launch_error::spawn_failed_copy;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let dir = transcript_dir(&sb, &b);
    *keitora_core::locks::lock(&host.on_create) = Some(Box::new(move || {
        std::fs::remove_dir_all(&dir).unwrap();
    }));
    // The resume and the continue exit before they run; the fresh one runs, then goes at
    // its first list read.
    host.exit_after_lists_in(&worktree_dir(&b), [0]);
    host.clear();
    let first = fake_conversation(1);
    let err = block_on(b.session_restart(P, W, false)).unwrap_err();
    let want = format!(
        "claude did not start: {} exited at once (tried: resume {first} -> continue -> fresh)",
        claude_line(&sb, "")
    );
    assert_eq!(err, BackendError::Unavailable(want.clone()));
    let (runs, panes) = runs_and_panes(&host);
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert_eq!(panes, ["p2", "p3", "p4"]);
    assert!(host.panes().is_empty(), "{:?}", host.panes());
    assert!(b.session_map().unwrap().get("proj", W).is_none());
    assert_eq!(
        spawn_failed_copy(keitora_surfaces::CliKind::Claude, Some(err.message())),
        (want, None)
    );
}

/// A continue with nothing to continue (the stored id's transcript is gone, and the only
/// file left goes before the run) starts fresh; the stored id is never cleared.
#[test]
fn a_continue_with_nothing_to_continue_falls_back_to_fresh_and_keeps_the_stored_id() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let first = fake_conversation(1);
    // A restart resumes it, and so stores it.
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(stored(&b), (Some(first.clone()), None));
    let dir = transcript_dir(&sb, &b);
    std::fs::remove_file(dir.join(format!("{first}.jsonl"))).unwrap();
    // A subagent's transcript: never a conversation to resume, but `--continue` sees it.
    write_transcript(&sb, &worktree_dir(&b), "agent-1", 0);
    *keitora_core::locks::lock(&host.on_create) = Some(Box::new(move || {
        std::fs::remove_file(dir.join("agent-1.jsonl")).unwrap();
    }));
    host.clear();
    let mut rx = b.subscribe();
    block_on(b.session_restart(P, W, false)).unwrap();
    let (runs, _) = runs_and_panes(&host);
    assert_eq!(runs, [claude_line(&sb, "--continue"), claude_line(&sb, "")]);
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Fresh, true)]);
    assert_eq!(stored(&b), (Some(first), None));
}

/// What a probe records at each pane list read: `P`/`W`'s binding generation and pending
/// flag.
pub(super) type Reads = Arc<Mutex<Vec<(Option<u64>, bool)>>>;

/// What `P`/`W`'s binding and pending flag were at every pane list read from now on.
pub(super) fn probe_lists(b: &Live, host: &FakeHost) -> Reads {
    probe_lists_with(b, host, |_| {})
}

/// [`probe_lists`], running `on_read` with each read's count (from 1) once it is recorded.
fn probe_lists_with(
    b: &Live,
    host: &FakeHost,
    on_read: impl Fn(usize) + Send + Sync + 'static,
) -> Reads {
    let seen: Reads = Arc::default();
    let (map, record) = (b.session_map().unwrap(), seen.clone());
    *keitora_core::locks::lock(&host.on_every_list) = Some(Arc::new(move || {
        // Raw: the probe looks inside the launch, while the lane is pending.
        let now = (
            map.get_raw("proj", W).map(|b| b.gen),
            map.pending("proj", W),
        );
        let n = {
            let mut record = keitora_core::locks::lock(&record);
            record.push(now);
            record.len()
        };
        on_read(n);
    }));
    seen
}

/// A resumed agent is bound as soon as it is seen, while its lane is still pending: every
/// read of the watch finds the new binding, and a quit check mid-window takes nothing.
#[test]
fn a_resumed_agent_is_bound_before_the_window_ends() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let live = flags(&sb).get("proj", W).live;
    // On the second read (the watch's first), a quit check runs.
    let (se, st) = parts(&b);
    let map = b.session_map().unwrap();
    let checked = Arc::new(Mutex::new(None::<(Option<u64>, bool)>));
    let (c, m, home) = (checked.clone(), map.clone(), sb.herdr_home());
    let seen = probe_lists_with(&b, &host, move |n| {
        if n == 2 {
            se.check_quit(&st);
            let live = FlagStore::open(&home).0.load().unwrap().get("proj", W).live;
            *keitora_core::locks::lock(&c) = Some((m.get_raw("proj", W).map(|b| b.gen), live));
        }
    });
    let gen = block_on(b.session_restart(P, W, false)).unwrap();
    *keitora_core::locks::lock(&host.on_every_list) = None;
    assert_eq!(gen, 2);
    let seen = keitora_core::locks::lock(&seen).clone();
    assert_eq!(seen[0], (None, true), "the seen check: {seen:?}");
    assert!(seen.len() >= 2, "the watch read at least once: {seen:?}");
    assert!(seen[1..].iter().all(|r| *r == (Some(2), true)), "{seen:?}");
    assert_eq!(
        *keitora_core::locks::lock(&checked),
        Some((Some(2), live)),
        "a pane mid-window is never a quit"
    );
    assert!(!map.pending("proj", W));
    assert_eq!(map.get("proj", W).map(|b| b.gen), Some(2));
}

/// An agent seen running that exits within the window falls back one step: its early
/// binding is dropped, and the next step binds its own pane with the next generation.
#[test]
fn a_resumed_agent_that_exits_within_the_window_falls_back_one_step() {
    use keitora_surfaces::ResumeOutcome;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    // Seen running at the first list read, gone at the next.
    host.exit_after_lists_in(&worktree_dir(&b), [1]);
    host.clear();
    let mut rx = b.subscribe();
    let first = fake_conversation(1);
    let seen = probe_lists(&b, &host);
    let gen = block_on(b.session_restart(P, W, false)).unwrap();
    *keitora_core::locks::lock(&host.on_every_list) = None;
    let (runs, _) = runs_and_panes(&host);
    assert_eq!(
        runs,
        [
            claude_line(&sb, &format!("--resume {first}")),
            claude_line(&sb, "--continue"),
        ]
    );
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Continued, true)]);
    assert_eq!(stored(&b), (Some(first), None));
    let seen = keitora_core::locks::lock(&seen).clone();
    assert!(seen.len() >= 4, "{seen:?}");
    assert_eq!(
        seen[..3],
        [(None, true), (Some(2), true), (None, true)],
        "seen, gone within the window, the next step's seen check"
    );
    assert!(seen[3..].iter().all(|r| *r == (Some(3), true)), "{seen:?}");
    assert_eq!(gen, 3);
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!((bound.gen, bound.pane_id.as_str()), (3, "p3"));
    assert_eq!(flags(&sb).pane("proj", W).map(|p| p.generation), Some(3));
}

/// A plain fresh launch is never watched: one wait on the pane poller (the seen check), no
/// window. A watched window registers its own wait after the bind, so a single one proves
/// none was watched (a wall-clock bound would only measure the machine's load).
#[test]
fn an_ordinary_fresh_launch_waits_no_window() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    let poller = Arc::clone(b.sessions_for_test().unwrap().poller());
    let before = poller.watched();
    host.clear();
    block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(last_run(&host), claude_line(&sb, ""));
    assert_eq!(poller.watched() - before, 1, "{:?}", host.calls());
}

/// A fresh launch whose pane is already gone fails at once (no wait for the cap), never
/// falling back.
#[test]
fn a_fresh_launch_whose_pane_is_gone_fails_at_once() {
    use std::time::Instant;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    host.exit_after_lists_in(&lane_folder(&b, "proj", W), [0]);
    let poller = Arc::clone(b.sessions_for_test().unwrap().poller());
    let before = poller.watched();
    host.clear();
    let started = Instant::now();
    let err = block_on(b.session_launch(P, W, false)).unwrap_err();
    // No wait for the pane to be seen: one wait on the poller that ends at its first fresh
    // list, well inside the cap (a wait would look until the cap), and no window after it.
    assert_eq!(poller.watched() - before, 1, "{:?}", host.calls());
    assert!(started.elapsed() < SEEN_CAP, "{:?}", started.elapsed());
    assert_eq!(
        err,
        BackendError::Unavailable(format!(
            "claude did not start: {} exited at once (tried: fresh)",
            claude_line(&sb, "")
        ))
    );
    assert_eq!(host.runs().len(), 1);
    assert!(b.session_map().unwrap().get("proj", W).is_none());
}

/// The sessions and the state, for a session call run on the test's thread.
pub(super) fn parts(b: &Live) -> (Arc<Sessions>, Arc<crate::real::State>) {
    (
        Arc::clone(b.sessions_for_test().unwrap()),
        Arc::clone(b.state()),
    )
}

/// An agent the user quit is forgotten and its live flag cleared, so no start resumes it;
/// a later restart still comes back in its conversation.
#[test]
fn an_agent_the_user_quit_is_forgotten_and_not_resumed() {
    use keitora_surfaces::Event;
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let mut rx = b.subscribe();
    // Nothing gone: nothing changes.
    se.check_quit(&st);
    assert!(told_but_recovery(&mut rx).is_empty());
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    se.check_quit(&st);
    assert!(b.session_map().unwrap().get("proj", W).is_none());
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: false,
            terminated: false
        }
    );
    assert!(flags(&sb).to_resume().is_empty());
    assert_eq!(told_but_recovery(&mut rx), [Event::SessionsChanged]);
    host.clear();
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(
        last_run(&host),
        claude_line(&sb, &format!("--resume {}", fake_conversation(1)))
    );
}

/// A list that can't be read is never a quit.
#[test]
fn a_failed_list_read_is_never_a_quit() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    host.fail_list
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut rx = b.subscribe();
    se.check_quit(&st);
    assert_eq!(b.session_map().unwrap().get("proj", W), Some(bound));
    assert!(flags(&sb).get("proj", W).live);
    assert!(told_but_recovery(&mut rx).is_empty());
}

/// A pane rebound, or a server changed, while the check read the list is not a quit.
#[test]
fn a_rebound_pane_or_a_new_server_is_not_a_quit() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let old = b.session_map().unwrap().get("proj", W).unwrap();
    host.remove_pane(&old.pane());
    let map = b.session_map().unwrap();
    let cwd = old.cwd.clone();
    *keitora_core::locks::lock(&host.on_list) = Some(Box::new(move || {
        let pane = HostPane {
            pane_id: "p9".into(),
            terminal_id: "t9".into(),
        };
        map.bind("proj", W, pane, cwd, P);
    }));
    se.check_quit(&st);
    let now = b.session_map().unwrap().get("proj", W).unwrap();
    assert_eq!((now.pane_id.as_str(), now.gen), ("p9", old.gen + 1));
    assert!(flags(&sb).get("proj", W).live);
    // The new binding's pane isn't listed either; a server change mid-read is not a quit.
    let bump = Arc::clone(&se);
    *keitora_core::locks::lock(&host.on_list) = Some(Box::new(move || {
        bump.bump_epoch_for_test();
    }));
    se.check_quit(&st);
    assert_eq!(b.session_map().unwrap().get("proj", W), Some(now));
    assert!(flags(&sb).get("proj", W).live);
}

/// A binding mid-launch is not looked at.
#[test]
fn a_pending_binding_is_not_a_quit() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    let map = b.session_map().unwrap();
    map.set_pending("proj", W, true);
    host.clear();
    se.check_quit(&st);
    assert!(
        host.calls().is_empty(),
        "nothing to look at: {:?}",
        host.calls()
    );
    assert_eq!(map.get_raw("proj", W), Some(bound));
    map.set_pending("proj", W, false);
}

/// Launching a terminated lane tells the rail its flag cleared before the new pane is even
/// seen (so its terminated pane opens again and attaches on the bind), and only a terminated
/// lane's launch does.
#[test]
fn launching_a_terminated_lane_says_so_before_its_pane_binds() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_terminate(P, W)).unwrap();
    let rx = Arc::new(Mutex::new(b.subscribe()));
    // At the first pane list read (the seen check, before any bind): what the rail heard.
    let heard = Arc::new(Mutex::new(None::<bool>));
    let (r, h) = (rx.clone(), heard.clone());
    let changed = |rx: &Mutex<keitora_surfaces::EventReceiver>| {
        let mut rx = keitora_core::locks::lock(rx);
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| e == keitora_surfaces::Event::WorktreesChanged)
    };
    probe_lists_with(&b, &host, move |n| {
        if n == 1 {
            *keitora_core::locks::lock(&h) = Some(changed(&r));
        }
    });
    block_on(b.session_launch(P, W, false)).unwrap();
    assert_eq!(
        *keitora_core::locks::lock(&heard),
        Some(true),
        "told before the bind"
    );
    // A lane that wasn't terminated says nothing before its bind.
    changed(&rx);
    *keitora_core::locks::lock(&heard) = None;
    let (r, h) = (rx.clone(), heard.clone());
    probe_lists_with(&b, &host, move |n| {
        if n == 1 {
            *keitora_core::locks::lock(&h) = Some(changed(&r));
        }
    });
    block_on(b.session_restart(P, W, false)).unwrap();
    assert_eq!(*keitora_core::locks::lock(&heard), Some(false));
}

/// A lane mid-launch is its launch's: a release (its project removed) or a stop of every
/// pane leaves its pane alone, as when it had no binding yet, so the launch never takes
/// the close for its agent exiting early.
#[test]
fn a_release_or_a_stop_leaves_a_lane_mid_launch_to_its_launch() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let map = b.session_map().unwrap();
    let bound = map.get("proj", W).unwrap();
    map.set_pending("proj", W, true);
    host.clear();
    se.release(&st, "proj", W).unwrap();
    se.stop_all(&st).unwrap();
    assert!(
        !host.calls().iter().any(|c| c.starts_with("close")),
        "no close: {:?}",
        host.calls()
    );
    assert_eq!(map.get_raw("proj", W), Some(bound));
    map.set_pending("proj", W, false);
}

// ---- the live home's one shell lane --------------------------------------------------

/// The Test home's home with its lanes and the default launcher (which launches no agent:
/// no CLI is ever looked up); the backend on a fake host.
fn live_lane(sb: &TestHome, _tmp: &tempfile::TempDir, host: &Arc<FakeHost>) -> Live {
    let b = crate::real::tests::quiet_sessions_tuned(
        home_of(sb),
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(host.clone())),
        SessionTuning::default(),
    );
    block_on(b.wait_for_sessions()).unwrap();
    b
}

/// The app on the Test home's projects, built from its Run settings; on a fake host.
fn real_projects(sb: &TestHome, _tmp: &tempfile::TempDir, host: &Arc<FakeHost>) -> Live {
    let home = home_of(sb);
    // The default launcher launches no agent: no CLI on this machine is ever looked up.
    let b = crate::real::tests::quiet_sessions_tuned(
        home,
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(host.clone())),
        SessionTuning::default(),
    );
    block_on(b.wait_for_sessions()).unwrap();
    b
}

#[test]
fn real_projects_open_a_shell_in_any_worktree_and_run_nothing_else() {
    let (tmp, sb) = bare_test_home();
    let host = Arc::new(FakeHost::default());
    let b = real_projects(&sb, &tmp, &host);
    host.clear();
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch("other-proj", "other-proj", false)).unwrap();
    let calls = host.calls();
    assert_eq!(calls.len(), 2, "two creates, no agent: {calls:?}");
    assert!(calls.iter().all(|c| c.starts_with("create ")), "{calls:?}");
    // The pane carries the Keitora pane marker and the home's own Keitora folders, and
    // keeps the server's PATH.
    let (_, env) = host.last_create.lock().unwrap().clone().unwrap();
    assert_eq!(
        env,
        [
            ("KEITORA_PANE".to_string(), "1".into()),
            ("KEITORA_HOME".to_string(), sb.home().into_os_string()),
            (
                "KEITORA_CONFIG_HOME".to_string(),
                sb.config_home().into_os_string()
            ),
        ]
    );
    host.clear();
    assert!(unavailable(block_on(b.session_restart(P, W, false))));
    // A worktree that wasn't on disk at start is no lane.
    assert!(block_on(b.session_launch(P, "charlie", false)).is_err());
    assert!(host.calls().is_empty(), "{:?}", host.calls());
}

/// Real projects read the whole registry; a task write lands in the active project's task
/// DB (the task tests cover the rest).
#[test]
fn real_projects_read_every_project_and_write_tasks() {
    let (tmp, sb) = bare_test_home();
    let host = Arc::new(FakeHost::default());
    let b = real_projects(&sb, &tmp, &host);
    let keys: Vec<String> = block_on(b.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert!(keys.len() > 1, "every project: {keys:?}");
    let t =
        block_on(b.task_new("x", "", keitora_surfaces::tasks::Priority::Normal, vec![])).unwrap();
    assert_eq!(t.title, "x");
}

/// Only real projects let the hook writer touch the user's files: never a Test home or the
/// plain live home.
#[test]
fn a_live_lane_launches_a_shell_and_nothing_else() {
    let (tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = live_lane(&sb, &tmp, &host);
    host.clear();
    block_on(b.session_launch(P, W, false)).unwrap();
    let calls = host.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("create "), "{calls:?}");
    let flags = FlagStore::open(&sb.herdr_home()).0.load().unwrap();
    assert!(
        flags.get("proj", W).live,
        "the flag lives in the home's server home"
    );
}

/// With a launcher that launches no agent, a live lane is never restarted, and a worktree
/// that is no lane never opens.
#[test]
fn a_live_lane_without_a_launchable_agent_is_never_restarted() {
    let (tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = live_lane(&sb, &tmp, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    host.clear();
    assert!(unavailable(block_on(b.session_restart(P, W, false))));
    // `charlie` is configured but has no folder, so it is no lane.
    assert!(matches!(
        block_on(b.session_launch(P, "charlie", false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(
        !host.calls().iter().any(|c| c.starts_with("create")),
        "{:?}",
        host.calls()
    );
}

// ── Drive requests served on a running lane ──────────────────────────────────

/// Where the drive helpers find the `proj` task store: a Test home's or a Test home's.
trait ProjStore {
    fn proj_db(&self) -> std::path::PathBuf;
}

impl ProjStore for keitora_test_home::TestHome {
    fn proj_db(&self) -> std::path::PathBuf {
        self.task_db("proj")
    }
}

fn drive_get(sb: &impl ProjStore, id: i64) -> keitora_tasks::DriveRequest {
    let local = keitora_tasks::LocalStore::open_read_only(&sb.proj_db().to_string_lossy()).unwrap();
    local.drive_request_get(id).unwrap().unwrap()
}

/// The Test home's `proj` store, writable, as the CLI opens it.
fn drive_store(sb: &impl ProjStore) -> keitora_tasks::LocalStore {
    #[allow(clippy::disallowed_methods)] // the sandbox's own DB, as the CLI writes it
    keitora_tasks::LocalStore::open(&sb.proj_db().to_string_lossy()).unwrap()
}

fn file_kind(sb: &impl ProjStore, kind: &str, payload: serde_json::Value) -> i64 {
    drive_store(sb)
        .drive_request_add(kind, W, "proj", &payload, false)
        .unwrap()
        .id
}

// ── Drive swaps ──────────────────────────────────────────────────────────────

/// File a swap to `to`, serve it, and wait for its ask (bounded).
fn ask_swap(sb: &impl ProjStore, b: &Live, to: &str) -> (i64, DriveSwapAsk) {
    let mut rx = b.subscribe();
    let id = file_kind(sb, "swap", serde_json::json!({ "to": to }));
    b.poll_sessions_once();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        for ev in drain(&mut rx) {
            if let keitora_surfaces::Event::DriveSwap(ask) = ev {
                return (id, ask);
            }
        }
        assert!(
            std::time::Instant::now() < until,
            "no ask: {:?}",
            drive_get(sb, id)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits (bounded) until row `id` reads as `done` says.
fn wait_row(
    sb: &impl ProjStore,
    id: i64,
    done: impl Fn(&keitora_tasks::DriveRequest) -> bool,
) -> keitora_tasks::DriveRequest {
    let until = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let row = drive_get(sb, id);
        if done(&row) {
            return row;
        }
        assert!(std::time::Instant::now() < until, "{row:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Row `id` once resolved (applied or refused).
fn swap_row(sb: &impl ProjStore, id: i64) -> keitora_tasks::DriveRequest {
    wait_row(sb, id, |r| r.status == "applied" || r.status == "refused")
}

/// Row `id` once it reads `status`.
fn row_reads(sb: &impl ProjStore, id: i64, status: &str) -> keitora_tasks::DriveRequest {
    wait_row(sb, id, |r| r.status == status)
}

// ---- recovery ---------------------------------------------------------------------

/// What a set of sessions told its recovery.
type Told = std::sync::mpsc::Receiver<keitora_core::recovery::machine::Event>;

/// A second set of sessions over `b`'s paths, on `host`, whose recovery is a recording
/// handle: what it tells recovery is read back from the receiver. Nothing runs it.
fn recorded(b: &Live, host: &Arc<FakeHost>) -> (Arc<Sessions>, Told) {
    let paths = b.sessions_for_test().unwrap().paths().clone();
    let se = Arc::new(Sessions::new(HostParts::of(host.clone()), paths));
    let (handle, rx) = keitora_core::recovery::driver::recording_handle();
    se.attach_recovery(recovery::Recovery::new(handle, Arc::default()));
    (se, rx)
}

/// Sessions judge a pane by the rules their host hands them, not by the build: a fake host
/// told to play Windows rules makes its sessions read a pane as Windows would.
#[test]
fn sessions_judge_a_pane_by_their_host_s_rules() {
    use crate::server::agent::Flavor;
    use crate::server::platform::{MacRules, PlatformRules, WindowsRules};
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let paths = b.sessions_for_test().unwrap().paths().clone();
    let over = |host: Arc<FakeHost>| Sessions::new(HostParts::of(host), paths.clone());
    let family = if cfg!(windows) {
        Flavor::Windows
    } else {
        Flavor::Unix
    };
    assert_eq!(over(Arc::new(FakeHost::default())).flavor(), family);
    // The pane's only pid is its shell's, whose image is the agent's, not a shell: on Unix the
    // agent took the shell's place; on Windows a shell's own pid is never the agent.
    let procs = PaneProcesses {
        shell_pid: Some(7),
        pids: vec![7],
    };
    for (rules, flavor, runs) in [
        (&MacRules as &'static dyn PlatformRules, Flavor::Unix, true),
        (&WindowsRules, Flavor::Windows, false),
    ] {
        let host = Arc::new(FakeHost::default().with_rules(rules));
        host.images
            .lock()
            .unwrap()
            .insert(7, "/opt/tools/codex".into());
        *host.procs.lock().unwrap() = fake::Procs::Fixed(Ok(procs.clone()));
        let se = over(host.clone());
        assert_eq!(se.flavor(), flavor);
        host.start().unwrap();
        let pane = host.create(sb.root(), &[], None).unwrap();
        let io = se.io();
        let listed = io.processes(&pane).unwrap();
        assert_eq!(
            pane_io::runs_agent_cli(
                se.flavor(),
                &*io,
                &listed,
                keitora_tasks::CliKind::Codex,
                false
            ),
            runs,
            "{flavor:?}"
        );
    }
}

/// Set flags through `b`'s own store (the one its sessions read), as a launch or a stop
/// would have left them.
pub(super) fn set_flags(b: &Live, entries: &[(&str, &str, Flag)]) {
    b.sessions_for_test()
        .unwrap()
        .write_flags(|f| {
            for (key, wt, flag) in entries {
                f.set(key, wt, *flag);
            }
        })
        .unwrap();
}

fn told(rx: &Told) -> Vec<keitora_core::recovery::machine::Event> {
    rx.try_iter().collect()
}

pub(super) fn key(w: &str) -> SessionKey {
    key_in(P, w)
}

/// The session key of worktree `w` of the project resolving to `project`.
pub(super) fn key_in(project: &str, w: &str) -> SessionKey {
    SessionKey {
        project: project.into(),
        worktree: w.into(),
    }
}

#[test]
fn the_server_generation_only_moves_forward() {
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let (se, _rx) = recorded(&b, &Arc::new(FakeHost::default()));
    assert_eq!(se.generation(), Generation(0));
    for n in 1..=3 {
        assert_eq!(se.bump_generation(), Generation(n));
        assert_eq!(se.generation(), Generation(n));
    }
}

/// The app's start records the server, listens for its exit, then hands the boot to
/// recovery under a new generation, naming the instance; it resumes nothing itself. The
/// server's exit is then a death of that instance, under the next generation.
#[test]
fn boot_hands_recovery_the_running_server_and_resumes_nothing_itself() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    set_flags(&b, &[("proj", W, LIVE)]);
    se.boot(b.state()).unwrap();
    assert_eq!(host.calls(), ["start"], "no resume of its own");
    assert_eq!(se.daemon_info().state, DaemonState::Connected);
    let instance = ServerInstance {
        pid: fake::PID,
        start_time: 1,
    };
    assert_eq!(se.server_for_test().1, Some(instance));
    assert_eq!(
        told(&rx),
        [Rec::BootRecovery {
            generation: Generation(1),
            live: Some(instance),
            bypass_gate: true,
            owed: 0,
        }]
    );
    host.crash("test crash");
    let death = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let Rec::Death { ev, generation } = death else {
        panic!("not a death: {death:?}");
    };
    assert_eq!(generation, Generation(2));
    assert_eq!(se.generation(), Generation(2));
    assert_eq!((ev.instance, ev.source), (instance, DeathSource::Child));
    assert_eq!(se.daemon_info().state, DaemonState::Disconnected);
}

/// A start that fails hands recovery the retries (no live server) and still fails.
#[test]
fn a_failed_boot_hands_recovery_no_server_and_still_fails() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    host.set_occupied(true);
    let (se, rx) = recorded(&b, &host);
    assert!(unavailable(se.boot(b.state())));
    assert_eq!(
        told(&rx),
        [Rec::BootRecovery {
            generation: Generation(1),
            live: None,
            bypass_gate: true,
            owed: 0,
        }]
    );
}

/// An exit heard for an older server is stale: nothing changes and recovery hears nothing.
#[test]
fn a_stale_exit_tells_recovery_nothing() {
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    se.boot(b.state()).unwrap();
    told(&rx);
    let (epoch, _) = se.server_for_test();
    se.server_gone(b.state(), epoch - 1, "an older server");
    assert!(told(&rx).is_empty());
    assert_eq!(se.generation(), Generation(1));
    assert_eq!(se.daemon_info().state, DaemonState::Connected);
}

/// A start that adopts a server started with other inputs says, while it runs, that a
/// restart would apply them; a stop, an exit, a failed start and a start afresh clear it.
#[test]
fn the_daemon_info_says_restart_advised_after_an_adopt_with_drift_and_clears_on_stop() {
    use std::sync::atomic::Ordering::SeqCst;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, _rx) = recorded(&b, &host);
    let adopt_drifted = || {
        host.leave_running();
        host.adopt_drifted.store(true, SeqCst);
    };
    let advised = || {
        // Only ever said while connected.
        let info = se.daemon_info();
        if info.restart_advised {
            assert_eq!(info.state, DaemonState::Connected, "{info:?}");
        }
        info.restart_advised
    };
    // A start afresh, and an adoption with the same inputs: nothing to apply.
    se.boot(b.state()).unwrap();
    assert!(!advised());
    host.leave_running();
    se.recovery_start(b.state(), false).unwrap();
    assert!(!advised());

    // Adopted with other inputs: said while it runs.
    adopt_drifted();
    se.recovery_start(b.state(), false).unwrap();
    assert!(advised());
    assert!(se.daemon_info().restartable);
    // A user restart stops it and starts it afresh.
    se.recovery_start(b.state(), true).unwrap();
    assert!(!advised());

    // A stop on purpose.
    adopt_drifted();
    se.recovery_start(b.state(), false).unwrap();
    assert!(advised());
    se.stopped("stopped on purpose");
    assert_eq!(se.daemon_info().state, DaemonState::Disconnected);
    assert!(!se.daemon_info().restart_advised);

    // An exit.
    adopt_drifted();
    se.recovery_start(b.state(), false).unwrap();
    assert!(advised());
    let (epoch, _) = se.server_for_test();
    se.server_gone(b.state(), epoch, "test exit");
    assert_eq!(se.daemon_info().state, DaemonState::Disconnected);
    assert!(!se.daemon_info().restart_advised);

    // A failed start.
    adopt_drifted();
    se.recovery_start(b.state(), false).unwrap();
    assert!(advised());
    host.set_occupied(true);
    assert!(se.recovery_start(b.state(), false).is_err());
    assert!(!se.daemon_info().restart_advised);
}

/// Two starts never name the same instance, even on a host that reuses the server's pid
/// (recovery drops a death of the instance it last saw die).
#[test]
fn two_starts_on_a_reused_pid_are_two_instances() {
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    host.reuse_pid
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (se, _rx) = recorded(&b, &host);
    se.boot(b.state()).unwrap();
    let first = se.server_for_test().1.unwrap();
    host.crash("test crash");
    let second = se.recovery_start(b.state(), false).unwrap();
    assert_eq!(first.pid, second.pid);
    assert_eq!((first.start_time, second.start_time), (1, 2));
    assert_ne!(first, second);
}

/// A user restart of a running server stops it first and forgets its panes; the new
/// server starts empty.
#[test]
fn recovery_s_start_stops_a_running_server_first_and_forgets_its_panes() {
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, _rx) = recorded(&b, &host);
    se.boot(b.state()).unwrap();
    let pane = HostPane {
        pane_id: "p9".into(),
        terminal_id: "t9".into(),
    };
    se.map().bind("proj", W, pane, sb.root().to_path_buf(), P);
    let started = se.recovery_start(b.state(), true).unwrap();
    assert_eq!(host.calls(), ["start", "stop", "start"]);
    assert_eq!(started.start_time, 2);
    assert!(se.map().is_empty());
    assert_eq!(se.daemon_info().state, DaemonState::Connected);
}

/// A terminate with the server down still persists the flag and tells recovery, and
/// answers `Ok` (there is no pane to close).
#[test]
fn terminate_while_the_server_is_down_persists_the_flag_and_cancels() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    set_flags(&b, &[("proj", W, LIVE)]);
    se.terminate(b.state(), P, W).unwrap();
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: false,
            terminated: true
        }
    );
    assert_eq!(told(&rx), [Rec::Cancel(key(W))]);
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

/// A shutdown moves the generation on and tells recovery to stand down before it stops.
#[test]
fn a_shutdown_stands_recovery_down_under_a_new_generation() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    se.boot(b.state()).unwrap();
    told(&rx);
    se.shutdown(b.state()).unwrap();
    assert_eq!(told(&rx), [Rec::ExplicitStop]);
    assert_eq!(se.generation(), Generation(2));
    assert_eq!(host.calls(), ["start", "stop"]);
}

/// A user launch tells recovery it took the lane even while recovery reads healthy: a
/// healthy recovery may still hold a budget-suspended entry for the lane, which its healthy
/// reset would otherwise queue again over the user's pane.
#[test]
fn a_user_launch_tells_recovery_it_took_the_lane_while_healthy() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    se.boot(b.state()).unwrap();
    told(&rx);
    assert_eq!(se.recovery().unwrap().phase(), Phase::Healthy);
    se.launch(b.state(), P, W, false, false).unwrap();
    assert_eq!(told(&rx), [Rec::UserTook(key(W))]);
}

/// A user restart asks recovery under a new generation, but resumes keep running under the
/// one they had until recovery reconciles under the new one (it may drop the request).
#[test]
fn a_user_restart_asks_recovery_under_a_new_generation() {
    use keitora_core::recovery::machine::Event as Rec;
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    let host = Arc::new(FakeHost::default());
    let (se, rx) = recorded(&b, &host);
    assert_eq!(se.user_restart(), Generation(1));
    assert_eq!(
        told(&rx),
        [Rec::UserRestart {
            generation: Generation(1)
        }]
    );
    assert_eq!(se.generation(), Generation(0), "resumes still run");
    // Down, recovery's generation is not taken; up, it is.
    se.adopt_generation(Generation(1));
    assert_eq!(se.generation(), Generation(0));
    se.boot(b.state()).unwrap();
    assert_eq!(
        se.generation(),
        Generation(2),
        "never one handed out before"
    );
    se.adopt_generation(Generation(1));
    assert_eq!(se.generation(), Generation(1));
}

/// Recovery owes a resume to every live, unterminated session that still resolves, by
/// resolved name, sorted.
#[test]
fn recovery_owes_the_live_sessions_that_still_resolve_sorted() {
    let (_tmp, sb) = test_home();
    let b = backend(&sb, &Arc::new(FakeHost::default()));
    set_flags(
        &b,
        &[
            ("shared-tools", "bravo", LIVE),
            ("proj", "proj", LIVE),
            ("proj", W, LIVE),
            ("gone-proj", W, LIVE),
            ("proj", "deleted-wt", LIVE),
            (
                "other-proj",
                "other-proj",
                Flag {
                    live: false,
                    terminated: false,
                },
            ),
            (
                "shared-tools",
                "main",
                Flag {
                    live: true,
                    terminated: true,
                },
            ),
        ],
    );
    let se = b.sessions_for_test().unwrap();
    let keys: Vec<(String, String)> = se
        .recovery_plan(b.state())
        .into_iter()
        .map(|k| (k.project, k.worktree))
        .collect();
    assert_eq!(
        keys,
        [
            ("proj-core".to_string(), W.to_string()),
            ("proj-core".into(), "proj".into()),
            ("shared-tools".into(), "bravo".into()),
        ]
    );
}

/// A recovery that paused (here: every start refused) refuses user launches and restarts
/// with its own text.
#[test]
fn a_paused_recovery_refuses_launches_and_restarts_saying_so() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    host.set_occupied(true);
    let b = backend(&sb, &host);
    assert_eq!(phase(&b), RecoveryPhase::Paused);
    for r in [
        block_on(b.session_launch(P, W, false)),
        block_on(b.session_restart(P, W, false)),
    ] {
        let Err(BackendError::Unavailable(m)) = r else {
            panic!("not refused: {r:?}");
        };
        assert_eq!(m, recovery::PAUSED);
    }
}

// The runner: each check on its own.

/// Resume `w` as recovery's runner does, in the current generation.
pub(super) fn resume_as_runner(b: &Live, w: &str, mode: ResumeMode) -> Option<ResumeReport> {
    let se = b.sessions_for_test().unwrap();
    se.resume_one(b.state(), &key(w), se.generation(), mode)
}

/// A resume of `w` in the current generation, on its own thread (as recovery's runner).
pub(super) fn resume_on_thread(b: &Live, w: &str) -> std::thread::JoinHandle<Option<ResumeReport>> {
    let (se, st) = parts(b);
    let (key, generation) = (key(w), se.generation());
    std::thread::spawn(move || se.resume_one(&st, &key, generation, ResumeMode::Stored))
}

pub(super) fn outcome(r: Option<ResumeReport>) -> (ResumeOutcomeKind, bool) {
    let r = r.expect("not skipped");
    (r.outcome, r.load_related)
}

#[test]
fn a_resume_of_an_older_generation_is_skipped_and_touches_nothing() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    set_flags(&b, &[("proj", W, LIVE)]);
    host.clear();
    let se = b.sessions_for_test().unwrap();
    let old = Generation(se.generation().0 - 1);
    assert_eq!(
        se.resume_one(b.state(), &key(W), old, ResumeMode::Stored),
        None
    );
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    assert!(se.map().is_empty());
}

#[test]
fn a_terminated_or_quit_session_is_not_resumed() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    set_flags(
        &b,
        &[
            (
                "proj",
                W,
                Flag {
                    live: true,
                    terminated: true,
                },
            ),
            (
                "proj",
                "proj",
                Flag {
                    live: false,
                    terminated: false,
                },
            ),
        ],
    );
    host.clear();
    for w in [W, "proj"] {
        assert_eq!(
            outcome(resume_as_runner(&b, w, ResumeMode::Stored)),
            (ResumeOutcomeKind::Cancelled, false),
            "{w}"
        );
    }
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

/// A bound lane that is terminated or no longer live (its terminate or quit still closing
/// the pane) is `Cancelled`, as an unbound one is, its pane left alone (a live bound lane
/// stays `AlreadyRunning`: [`a_running_or_launching_session_is_already_running_and_left_alone`]).
#[test]
fn a_bound_lane_terminated_or_not_live_is_cancelled_not_already_running() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let terminated = Flag {
        live: true,
        terminated: true,
    };
    let quit = Flag {
        live: false,
        terminated: false,
    };
    let lanes = [
        (W, terminated, ResumeOutcomeKind::Cancelled),
        ("proj", quit, ResumeOutcomeKind::Cancelled),
    ];
    let map = b.session_map().unwrap();
    for (n, (w, flag, _)) in lanes.iter().enumerate() {
        set_flags(&b, &[("proj", w, *flag)]);
        let pane = HostPane {
            pane_id: format!("p9{n}"),
            terminal_id: format!("t9{n}"),
        };
        map.bind("proj", w, pane, sb.root().to_path_buf(), P);
    }
    host.clear();
    for (w, _, want) in lanes {
        assert_eq!(
            outcome(resume_as_runner(&b, w, ResumeMode::Stored)),
            (want, false),
            "{w}"
        );
        assert!(map.get_raw("proj", w).is_some(), "{w}: its pane left bound");
    }
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

/// A session the user already started again is left as it is: a bound one is
/// `AlreadyRunning` at once; one mid-launch is waited for, and still pending at the wait's
/// bound fails (not counted settled), its launch untouched.
#[test]
fn a_running_or_launching_session_is_already_running_and_left_alone() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let tuning = SessionTuning {
        lost_claim_wait: std::time::Duration::from_millis(50),
        ..fake::quick_tuning(Arc::default())
    };
    let b = backend_tuned(&sb, &host, tuning);
    block_on(b.session_launch(P, W, false)).unwrap();
    set_flags(&b, &[("proj", "proj", LIVE)]);
    let map = b.session_map().unwrap();
    map.set_pending("proj", "proj", true);
    host.clear();
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::AlreadyRunning, false)
    );
    assert_eq!(
        outcome(resume_as_runner(&b, "proj", ResumeMode::Stored)),
        (
            ResumeOutcomeKind::Failed("proj is still starting".into()),
            false
        )
    );
    assert!(map.pending("proj", "proj"), "the launch still holds it");
    map.set_pending("proj", "proj", false);
    assert!(host.calls().is_empty(), "{:?}", host.calls());
    assert_eq!(
        map.get("proj", W).unwrap().gen,
        1,
        "its pane is not replaced"
    );
}

/// A held session, and one that no longer resolves, fail without a launch.
#[test]
fn a_held_or_vanished_session_fails_without_a_launch() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    set_flags(&b, &[("proj", W, LIVE)]);
    host.clear();
    let hold = b.state().holds.hold(&key(W));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Failed(held_text(W)), false)
    );
    drop(hold);
    let se = b.sessions_for_test().unwrap();
    let gone = SessionKey {
        project: "gone-proj".into(),
        worktree: W.into(),
    };
    assert_eq!(
        outcome(se.resume_one(b.state(), &gone, se.generation(), ResumeMode::Stored)),
        (
            ResumeOutcomeKind::Failed("worktree no longer exists".into()),
            false
        )
    );
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

/// A stored resume comes back in the worktree's conversation; a fresh one clears the row
/// first and starts anew.
#[test]
fn a_resume_comes_back_in_its_conversation_and_a_fresh_one_clears_it() {
    let (_tmp, sb) = test_home();
    let (b, _host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let map = b.session_map().unwrap();
    // The server went: its panes are forgotten.
    map.unbind("proj", W);
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Resumed, false)
    );
    map.unbind("proj", W);
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Fresh)),
        (ResumeOutcomeKind::StartedFresh, false)
    );
    assert_eq!(stored(&b), (None, Some(fake_conversation(1))));
}

/// The resume stamps bracket only a resume that won its lane's claim and launches, keyed by
/// the lane's `project/worktree`; a skipped one and every early return (a lane already
/// running, one no longer live, a worktree gone) stamp nothing.
#[cfg(windows)]
#[test]
fn resume_one_stamps_start_and_done_only_around_a_won_claim() {
    use keitora_probe_counters::stamps::{observe, with_shared_recorder};
    use std::{cell::RefCell, rc::Rc};
    // Only the resume's own stamps: the launch path it runs stamps others too.
    let seen_log = Rc::new(RefCell::new(Vec::new()));
    let seen = || seen_log.borrow().clone();
    let (_tmp, sb) = test_home();
    let (b, _host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let se = b.sessions_for_test().unwrap();
    let resume = |k: &SessionKey, g: Generation| {
        let log = Rc::clone(&seen_log);
        observe(
            move |n| {
                if n.starts_with("resume_one") {
                    log.borrow_mut().push(n);
                }
            },
            || se.resume_one(b.state(), k, g, ResumeMode::Stored),
        )
    };
    // An older generation: skipped before anything, so nothing is stamped.
    assert_eq!(resume(&key(W), Generation(se.generation().0 - 1)), None);
    // Already running: the claim lost to the lane's pane.
    assert_eq!(
        outcome(resume(&key(W), se.generation())),
        (ResumeOutcomeKind::AlreadyRunning, false)
    );
    // A worktree that no longer resolves.
    let gone = SessionKey {
        project: "gone-proj".into(),
        worktree: W.into(),
    };
    assert!(matches!(
        outcome(resume(&gone, se.generation())).0,
        ResumeOutcomeKind::Failed(_)
    ));
    // The claim won, the lane no longer live: cancelled before any launch.
    b.session_map().unwrap().unbind("proj", W);
    let not_live = Flag {
        live: false,
        terminated: false,
    };
    set_flags(&b, &[("proj", W, not_live)]);
    assert_eq!(
        outcome(resume(&key(W), se.generation())),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert!(seen().is_empty(), "{:?}", seen());
    // A full resume through the launch path: one pair.
    set_flags(&b, &[("proj", W, LIVE)]);
    assert_eq!(
        outcome(resume(&key(W), se.generation())),
        (ResumeOutcomeKind::Resumed, false)
    );
    assert_eq!(seen(), ["resume_one_start", "resume_one_done"]);
    // Keyed by the lane: seen by a shared recorder (no observer on this thread). Other
    // tests' stamps may land in it too, so only this lane's are looked at.
    b.session_map().unwrap().unbind("proj", W);
    let lane = format!("{P}/{W}");
    let (resumed, stamps) = with_shared_recorder(|| {
        se.resume_one(b.state(), &key(W), se.generation(), ResumeMode::Stored)
    });
    assert_eq!(outcome(resumed).0, ResumeOutcomeKind::Resumed);
    let mine: Vec<&str> = stamps
        .iter()
        .filter(|(n, k)| n.starts_with("resume_one") && k.as_deref() == Some(lane.as_str()))
        .map(|(n, _)| *n)
        .collect();
    assert!(
        mine.windows(2)
            .any(|w| w == ["resume_one_start", "resume_one_done"]),
        "{stamps:?}"
    );
}

/// A resume whose agent fell back to a weaker decision came up: it is not load-related, so
/// recovery's cap stays where it was.
#[test]
fn a_resume_that_fell_back_is_not_load_related() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    // The stored conversation's transcript goes after the resume decided on it.
    let dir = transcript_dir(&sb, &b);
    b.session_map().unwrap().unbind("proj", W);
    *keitora_core::locks::lock(&host.on_create) = Some(Box::new(move || {
        std::fs::remove_dir_all(&dir).unwrap();
    }));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::StartedFresh, false)
    );
}

/// A pane that never showed its agent fails the resume as load-related (the nearest thing
/// to a timeout), so recovery still caps to one at a time.
#[test]
fn a_resume_whose_pane_never_ran_its_agent_is_load_related() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    set_flags(&b, &[("proj", W, LIVE)]);
    *keitora_core::locks::lock(&host.procs) = fake::Procs::Fixed(Ok(PaneProcesses {
        shell_pid: None,
        pids: vec![],
    }));
    let (kind, load_related) = outcome(resume_as_runner(&b, W, ResumeMode::Stored));
    let ResumeOutcomeKind::Failed(text) = kind else {
        panic!("not failed: {kind:?}");
    };
    assert!(launch_error::is_did_not_start(&text), "{text}");
    assert!(text.contains(NEVER_RAN), "{text}");
    assert!(load_related);
    assert!(!b.session_map().unwrap().pending("proj", W));
}

// The recovery driver over the Test home's server.

/// How long a recovery test waits for the driver over a real server.
const RECOVERY_WAIT: Duration = Duration::from_secs(30);

/// The recovery phases among `events`, in order.
fn phases(events: &[keitora_surfaces::Event]) -> Vec<RecoveryPhase> {
    events
        .iter()
        .filter_map(|e| match e {
            keitora_surfaces::Event::DaemonRecovery(r) => Some(r.phase),
            _ => None,
        })
        .collect()
}

/// Whether `want` appears in `seen` in order.
fn in_order(seen: &[RecoveryPhase], want: &[RecoveryPhase]) -> bool {
    let mut it = seen.iter();
    want.iter().all(|w| it.any(|s| s == w))
}

/// A server that dies again on a reused pid is recovered again: the second death is not
/// taken for the first.
#[test]
fn a_second_crash_on_a_reused_pid_is_recovered_too() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    host.reuse_pid
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let map = b.session_map().unwrap();
    for gen in [2, 3] {
        host.crash("test crash");
        assert!(
            eventually(RECOVERY_WAIT, POLL, || map
                .get("proj", W)
                .is_some_and(|x| x.gen == gen)),
            "not resumed as {gen}: {:?}",
            block_on(b.daemon_recovery())
        );
        assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Healthy));
    }
    let r = block_on(b.daemon_recovery()).unwrap();
    assert_eq!((r.resumed, r.failed), (1, 0), "{r:?}");
}

/// The server dies under a running session: the one recovery driver, the backend's, restarts
/// it and resumes the session, and the app hears all of it through events alone: the
/// server going and coming back, the recovery phases in order, and the sessions changing.
#[test]
fn recovery_reports_server_restart_through_events() {
    use keitora_surfaces::Event;
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    // Only recovery's own events: no poll pass's dock read-out can stand in for them.
    b.stop_poll_timer();
    block_on(b.session_launch(P, W, false)).unwrap();
    let mut rx = b.subscribe();
    host.crash("test crash");
    let map = b.session_map().unwrap();
    assert!(
        eventually(RECOVERY_WAIT, POLL, || map
            .get("proj", W)
            .is_some_and(|x| x.gen == 2)
            && phase(&b) == RecoveryPhase::Healthy),
        "{:?}",
        block_on(b.daemon_recovery())
    );
    block_on(b.wait_for_sessions()).unwrap();
    let mut seen = Vec::new();
    assert!(eventually(RECOVERY_WAIT, POLL, || {
        seen.extend(drain(&mut rx));
        in_order(
            &phases(&seen),
            &[
                RecoveryPhase::Restarting,
                RecoveryPhase::Resuming,
                RecoveryPhase::Healthy,
            ],
        ) && seen.iter().any(|e| matches!(e, Event::SessionsChanged))
            && seen
                .iter()
                .any(|e| matches!(e, Event::DaemonStatus(d) if d.state == DaemonState::Connected))
    }));
    let calls = host.calls();
    assert_eq!(
        calls.iter().filter(|c| *c == "start").count(),
        2,
        "started again once: {calls:?}"
    );
}

/// Settings' restart of a healthy server: recovery stops it (forgetting its panes), starts
/// it, and resumes the live session on it; a read right after the call never sees the
/// healthy state from before.
#[test]
fn a_daemon_restart_goes_through_recovery_and_resumes_the_session() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let before = block_on(b.daemon_recovery()).unwrap();
    let mut rx = b.subscribe();
    host.clear();
    block_on(b.daemon_restart()).unwrap();
    let after = block_on(b.daemon_recovery()).unwrap();
    assert!(
        after.phase != RecoveryPhase::Healthy || after.generation > before.generation,
        "{after:?}"
    );
    block_on(b.wait_for_sessions()).unwrap();
    let calls = host.calls();
    assert_eq!(&calls[..2], ["stop", "start"], "{calls:?}");
    assert!(!calls.iter().any(|c| c.starts_with("close ")), "{calls:?}");
    assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, 2);
    let seen = phases(&drain(&mut rx));
    assert!(
        in_order(
            &seen,
            &[
                RecoveryPhase::Restarting,
                RecoveryPhase::Resuming,
                RecoveryPhase::Healthy
            ]
        ),
        "{seen:?}"
    );
}

/// While recovery resumes, a daemon restart is refused at once; a user launch of a lane
/// recovery doesn't hold is admitted and completes while the resume is held, and a restart
/// of the lane being resumed is refused by the resume's claim.
#[test]
fn while_recovery_resumes_restarts_are_refused_and_other_launches_admitted() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let dir = lane_folder(&b, "proj", W);
    // The resume holds its own thread inside its create.
    let release = host.hold_create_in(&dir);
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Resuming));
    assert!(eventually(WAIT, POLL, || !host.create_hold_waits_in(&dir)));
    let started = std::time::Instant::now();
    let restart = block_on(b.daemon_restart());
    let Err(BackendError::Unavailable(m)) = restart else {
        panic!("not refused: {restart:?}");
    };
    assert_eq!(m, recovery::RECOVERING);
    let again = block_on(b.session_restart(P, W, false));
    assert_eq!(
        again,
        Err(BackendError::Unavailable(format!(
            "{}: @{W} is being resumed",
            recovery::RECOVERING
        )))
    );
    // Another lane launches while the resume is still held.
    let gen = block_on(b.session_launch(P, "proj", false)).expect("admitted while resuming");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        phase(&b),
        RecoveryPhase::Resuming,
        "the resume is still held"
    );
    assert_eq!(
        b.session_map().unwrap().get("proj", "proj").unwrap().gen,
        gen
    );
    release.send(()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, 2);
}

/// A user launch is refused while the server is down (recovery waiting out its backoff),
/// as in every phase but healthy and resuming.
#[test]
fn while_the_server_is_down_a_user_launch_is_refused() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend_tuned(&sb, &host, waiting_tuning());
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Down));
    assert_eq!(
        block_on(b.session_launch(P, W, false)),
        Err(BackendError::Unavailable(recovery::RECOVERING.into()))
    );
    // Recovery settles before the backend closes.
    block_on(b.daemon_restart()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
}

/// A user restart that reaches recovery only after a crash already set it restarting is
/// dropped by recovery; the resumes it then runs are still current, so the episode ends
/// healthy with the session back, never stuck resuming.
#[test]
fn a_user_restart_racing_a_crash_never_strands_recovery_resuming() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = Arc::new(backend(&sb, &host));
    block_on(b.session_launch(P, W, false)).unwrap();
    // A launch of another worktree holds the session worker inside its create, so the
    // crash's recovery start waits behind it with recovery already restarting.
    let dir = lane_folder(&b, "proj", "proj");
    let release = host.hold_create_in(&dir);
    let launch = {
        let b = Arc::clone(&b);
        std::thread::spawn(move || block_on(b.session_launch(P, "proj", false)))
    };
    assert!(eventually(WAIT, POLL, || !host.create_hold_waits_in(&dir)));
    host.crash("test crash");
    assert!(
        eventually(RECOVERY_WAIT, POLL, || phase(&b)
            == RecoveryPhase::Restarting),
        "{:?}",
        block_on(b.daemon_recovery())
    );
    // The restart the user asked for as the server went (its gate check passed while
    // recovery still read healthy).
    b.sessions_for_test().unwrap().user_restart();
    release.send(()).unwrap();
    assert!(launch.join().unwrap().is_err(), "the server went under it");
    assert!(
        eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Healthy
            && b.session_map().unwrap().get("proj", W).is_some()),
        "{:?}",
        block_on(b.daemon_recovery())
    );
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    block_on(b.session_launch(P, "proj", false)).expect("a launch is admitted again");
}

/// A server with no session in it that dies is started again, with nothing to resume.
#[test]
fn a_server_without_sessions_is_recovered_too() {
    let (_tmp, sb) = bare_test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    host.crash("test crash");
    let starts = || host.calls().iter().filter(|c| *c == "start").count();
    assert!(crate::test_util::eventually(
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(10),
        || starts() == 2 && phase(&b) == RecoveryPhase::Healthy
    ));
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(
        block_on(b.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    assert!(b.session_map().unwrap().is_empty());
}

/// Settings' restart needs no session, and a shutdown stays down.
#[test]
fn a_server_without_sessions_restarts_and_shuts_down_as_asked() {
    let (_tmp, sb) = bare_test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    host.clear();
    block_on(b.daemon_restart()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(&host.calls()[..2], ["stop", "start"]);
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    host.clear();
    block_on(b.daemon_shutdown()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(host.calls(), ["stop"]);
    let info = block_on(b.daemon_status()).unwrap();
    assert_eq!(info.reason.as_deref(), Some("shut down"));
}

/// A shutdown stands recovery down: nothing is restarted or resumed after it.
#[test]
fn after_a_daemon_shutdown_nothing_is_resumed() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    host.clear();
    block_on(b.daemon_shutdown()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(host.calls(), ["stop"]);
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    assert!(b.session_map().unwrap().is_empty());
}

/// A backend over `host` whose memory a test starves.
fn starvable(sb: &TestHome, host: &Arc<FakeHost>) -> (Live, Arc<fake::SwitchHeadroom>) {
    let switch = Arc::new(fake::SwitchHeadroom::default());
    let b = backend_tuned(sb, host, fake::quick_tuning(Arc::clone(&switch)));
    (b, switch)
}

/// Crash the server with memory enough to restart it but not to resume anything: recovery
/// waits for memory, the server up and its sessions queued.
fn crash_starved(b: &Live, host: &FakeHost, switch: &fake::SwitchHeadroom, owed: usize) {
    switch.starve_after(1);
    host.crash("test crash");
    assert!(
        eventually(RECOVERY_WAIT, POLL, || {
            let r = block_on(b.daemon_recovery()).unwrap();
            r.phase == RecoveryPhase::AwaitHeadroom && r.queue.len() == owed
        }),
        "{:?}",
        block_on(b.daemon_recovery())
    );
}

/// While recovery waits for memory: a launch is refused; a terminate persists its flag
/// and leaves the queue; a settled session's pane is closed, and a session still owed its
/// resume (no pane on the new server) has nothing to close, so its terminate succeeds.
#[test]
fn while_recovery_waits_a_terminate_cancels_and_closes_only_a_settled_pane() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let (b, switch) = starvable(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    crash_starved(&b, &host, &switch, 2);
    let Err(BackendError::Unavailable(m)) = block_on(b.session_launch(P, "proj", false)) else {
        panic!("a launch while recovering is refused");
    };
    assert_eq!(m, recovery::RECOVERING);
    // `proj` resumes first on focus and settles; recovery waits again for the rest.
    block_on(b.recovery_focus(P, "proj")).unwrap();
    assert!(eventually(RECOVERY_WAIT, POLL, || {
        let r = block_on(b.daemon_recovery()).unwrap();
        r.phase == RecoveryPhase::AwaitHeadroom && r.settled.iter().any(|s| s.worktree == "proj")
    }));
    block_on(b.session_terminate(P, "proj")).unwrap();
    assert!(b.session_map().unwrap().get("proj", "proj").is_none());
    host.clear();
    block_on(b.session_terminate(P, W)).expect("no pane: nothing for the gate to refuse");
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    assert!(flags(&sb).get("proj", W).terminated, "the flag is down");
    assert!(eventually(RECOVERY_WAIT, POLL, || block_on(
        b.daemon_recovery()
    )
    .unwrap()
    .queue
    .is_empty()));
    block_on(b.recovery_resume_now()).unwrap();
    assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Healthy));
    assert!(b.session_map().unwrap().get("proj", W).is_none());
}

/// A terminate of a session recovery already resumed closes its pane even when the driver
/// acts on the terminate's cancel (which takes the session out of the settled set) before
/// the close: the gate is asked about the view the terminate found.
#[test]
fn a_terminate_closes_a_settled_pane_however_soon_recovery_hears_the_cancel() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let (b, switch) = starvable(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    crash_starved(&b, &host, &switch, 2);
    block_on(b.recovery_focus(P, "proj")).unwrap();
    assert!(eventually(RECOVERY_WAIT, POLL, || {
        let r = block_on(b.daemon_recovery()).unwrap();
        r.phase == RecoveryPhase::AwaitHeadroom && r.settled.iter().any(|s| s.worktree == "proj")
    }));
    // The terminate waits, once it told recovery, until the driver has dropped the session
    // from the settled set it publishes.
    b.sessions_for_test().unwrap().after_terminate_told(|se| {
        assert!(
            eventually(RECOVERY_WAIT, POLL, || !se
                .gate_view()
                .settled
                .iter()
                .any(|k| k.worktree == "proj")),
            "the driver never heard the cancel"
        );
    });
    host.clear();
    block_on(b.session_terminate(P, "proj")).expect("a settled pane closes");
    assert!(b.session_map().unwrap().get("proj", "proj").is_none());
    assert!(
        host.calls().iter().any(|c| c.starts_with("close ")),
        "{:?}",
        host.calls()
    );
}

/// A removed project's sessions leave recovery's queue.
#[test]
fn a_removed_project_leaves_the_recovery_queue() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let (b, switch) = starvable(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    crash_starved(&b, &host, &switch, 1);
    // The active project can't be removed: switch away first.
    block_on(b.set_active_project("other-proj")).unwrap();
    block_on(b.remove_project("proj")).unwrap();
    assert!(eventually(RECOVERY_WAIT, POLL, || block_on(
        b.daemon_recovery()
    )
    .unwrap()
    .queue
    .is_empty()));
}

// ---- agents on live lanes ------------------------------------------------------------

/// Real projects with the user's "Launch agents on live lanes": the launcher, the gate's
/// refusal, recovery's live filter and the banner's line for the lanes it skips. Every test
/// runs over a Test home's registry on a fake host, with a fake launcher, one that never
/// launches, or the production one asked only about empty files: no real CLI and no real
/// server is ever reached.
mod live_agents {
    use super::launcher::{FakeLauncher, LiveAgentLauncher, LIVE_LAUNCH_REFUSAL};
    use super::*;

    /// The live gate's refusal of a lane another Keitora has a pane in.
    const GATE: &str = "the live herdr already has a pane there (p1)";

    /// The app on real projects over `sb`'s registry (never the user's), its server's
    /// data under `<tmp>\data`, its agents launched by `launcher`
    /// (`None`: one that never launches), Claude's transcripts observed in `projects` when
    /// given, a launch's hooks naming the `keitora` at [`hook_bin`] (never the live one),
    /// and quick recovery.
    fn live_backend(
        sb: &TestHome,
        tmp: &tempfile::TempDir,
        host: &Arc<FakeHost>,
        launcher: Option<Arc<dyn LiveAgentLauncher>>,
        projects: Option<std::path::PathBuf>,
    ) -> Live {
        live_backend_counting(sb, tmp, host, launcher, projects).0
    }

    /// [`live_backend`], and how many times a launch has looked the live binaries up for
    /// its hooks (once per hook fill).
    fn live_backend_counting(
        sb: &TestHome,
        tmp: &tempfile::TempDir,
        host: &Arc<FakeHost>,
        launcher: Option<Arc<dyn LiveAgentLauncher>>,
        projects: Option<std::path::PathBuf>,
    ) -> (Live, Arc<std::sync::atomic::AtomicUsize>) {
        live_backend_built(sb, tmp, host, launcher, projects, None)
    }

    /// [`live_backend`] with the health monitor on its test parts.
    fn live_backend_health(
        sb: &TestHome,
        tmp: &tempfile::TempDir,
        host: &Arc<FakeHost>,
        launcher: Option<Arc<dyn LiveAgentLauncher>>,
    ) -> Live {
        let health = crate::health::HealthParts::for_tests();
        live_backend_built(sb, tmp, host, launcher, None, Some(health)).0
    }

    /// [`live_backend_counting`], with the health monitor when `health` is given.
    fn live_backend_built(
        sb: &TestHome,
        tmp: &tempfile::TempDir,
        host: &Arc<FakeHost>,
        launcher: Option<Arc<dyn LiveAgentLauncher>>,
        projects: Option<std::path::PathBuf>,
        health: Option<crate::health::HealthParts>,
    ) -> (Live, Arc<std::sync::atomic::AtomicUsize>) {
        let mut home = home_of(sb);
        if let Some(projects) = projects {
            home = home.with_claude_projects(projects);
        }
        let bin = hook_bin(tmp);
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        keitora_core::hooks::claude::write_executable(&bin, "");
        let bin = bin.display().to_string();
        let fills = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&fills);
        let agy = agy_targets(tmp);
        let hook_live: crate::sessions::HookLive = Arc::new(move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::hooks::LivePaths {
                on_path: Some(bin.clone()),
                agy: Some(agy.clone()),
                ..Default::default()
            }
        });
        let tuning = SessionTuning {
            hook_live,
            ..fake::quick_tuning(Arc::default())
        };
        let tuning = match launcher {
            Some(live_launcher) => SessionTuning {
                live_launcher,
                ..tuning
            },
            None => tuning,
        };
        let (opener, host) = (
            Arc::new(RecordingOpener::default()),
            Some(HostParts::of(host.clone())),
        );
        let b = match health {
            Some(health) => Live::with_sessions_and_health(home, opener, host, tuning, health),
            None => crate::real::tests::quiet_sessions_tuned(home, opener, host, tuning),
        };
        block_on(b.wait_for_sessions()).unwrap();
        (b, fills)
    }

    /// The global Antigravity files a live launch's hooks fill: under `<tmp>\gemini`, never
    /// the user's.
    fn agy_targets(tmp: &tempfile::TempDir) -> keitora_core::hooks::fill::AgyTargets {
        let base = tmp.path().join("gemini");
        keitora_core::hooks::fill::AgyTargets {
            hooks_file: base.join("config").join("hooks.json"),
            trust_file: base.join("antigravity-cli").join("settings.json"),
        }
    }

    /// The `keitora` a live launch's hooks name: `<tmp>\hook-bin\keitora.exe`.
    fn hook_bin(tmp: &tempfile::TempDir) -> std::path::PathBuf {
        tmp.path()
            .join("hook-bin")
            .join(keitora_test_home::exe_name("keitora"))
    }

    /// The live lane `key`/`wt`'s folder in `b`.
    fn lane_dir(b: &Live, key: &str, wt: &str) -> std::path::PathBuf {
        let paths = b.sessions_for_test().unwrap().paths().clone();
        let lanes = &paths.lanes;
        lanes
            .iter()
            .find(|l| l.key == key && l.worktree == wt)
            .unwrap_or_else(|| panic!("no lane {key}/{wt}: {lanes:?}"))
            .dir
            .clone()
    }

    fn hooks_file(dir: &std::path::Path) -> std::path::PathBuf {
        dir.join(".claude").join("settings.local.json")
    }

    /// Every live lane's Claude hook file in `b`, as it is on disk (`None`: none).
    fn every_hooks_file(b: &Live) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
        let paths = b.sessions_for_test().unwrap().paths().clone();
        let lanes = &paths.lanes;
        lanes
            .iter()
            .map(|l| (l.dir.clone(), std::fs::read(hooks_file(&l.dir)).ok()))
            .collect()
    }

    /// The project that is not shown (the registry's active one is `proj`) and its lane.
    const OTHER: (&str, &str) = ("shared-tools", "bravo");

    /// On: a live Restart in a project that is not shown fills that lane's hooks, naming
    /// the live `keitora`, before any pane is made (a gate refusing the create still finds
    /// them written), then runs; no other lane's files change.
    #[test]
    fn a_live_launch_fills_its_own_lanes_hooks_first() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l), None);
        let dir = lane_dir(&b, OTHER.0, OTHER.1);
        let before: Vec<_> = every_hooks_file(&b)
            .into_iter()
            .filter(|(d, _)| *d != dir)
            .collect();
        assert!(!hooks_file(&dir).exists(), "nothing there yet");
        *keitora_core::locks::lock(&host.refuse_create) = Some(HostError::Refused(GATE.into()));
        host.clear();
        let m = refusal(block_on(b.session_restart(OTHER.0, OTHER.1, true)));
        assert_eq!(m, GATE);
        let text = std::fs::read_to_string(hooks_file(&dir)).unwrap();
        let named = hook_bin(&tmp).display().to_string().replace('\\', "/");
        assert!(
            text.replace("\\\\", "/").contains(&named),
            "names {named}: {text}"
        );
        assert!(host.runs().is_empty(), "{:?}", host.calls());
        *keitora_core::locks::lock(&host.refuse_create) = None;
        block_on(b.session_restart(OTHER.0, OTHER.1, true)).unwrap();
        assert_eq!(host.runs().len(), 1, "{:?}", host.calls());
        assert_eq!(std::fs::read_to_string(hooks_file(&dir)).unwrap(), text);
        let after: Vec<_> = every_hooks_file(&b)
            .into_iter()
            .filter(|(d, _)| *d != dir)
            .collect();
        assert_eq!(after, before, "no other lane's files change");
    }

    /// On: a live Antigravity launch in a project that is not shown fills the global
    /// Antigravity files (Keitora's hook key naming the live `keitora`, and the lane's
    /// workspace trust, both in the test's own folder) before any pane is made, writes no
    /// worktree hook file, then runs the launcher's `agy` fresh.
    #[test]
    fn a_live_antigravity_launch_fills_its_global_hook_and_trust_first() {
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l.clone()), None);
        switch_lane(&sb, OTHER.0, OTHER.1, CliKind::Antigravity, None);
        let dir = lane_dir(&b, OTHER.0, OTHER.1);
        let agy = agy_targets(&tmp);
        assert!(!agy.hooks_file.exists() && !agy.trust_file.exists());
        *keitora_core::locks::lock(&host.refuse_create) = Some(HostError::Refused(GATE.into()));
        host.clear();
        let m = refusal(block_on(b.session_restart(OTHER.0, OTHER.1, true)));
        assert_eq!(m, GATE);
        let hooks = std::fs::read_to_string(&agy.hooks_file).unwrap();
        let named = hook_bin(&tmp).display().to_string().replace('\\', "/");
        assert!(
            hooks
                .replace("\\\\", "/")
                .replace('\\', "/")
                .contains(&named),
            "names {named}: {hooks}"
        );
        let trust: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&agy.trust_file).unwrap()).unwrap();
        assert_eq!(
            trust["trustedWorkspaces"],
            serde_json::json!([dir.to_string_lossy()]),
            "{trust}"
        );
        assert!(
            !hooks_file(&dir).exists(),
            "no worktree file for Antigravity"
        );
        assert!(host.runs().is_empty(), "{:?}", host.calls());
        *keitora_core::locks::lock(&host.refuse_create) = None;
        block_on(b.session_restart(OTHER.0, OTHER.1, true)).unwrap();
        let exe = pane_io::cli_exe(&tmp.path().join("live-bin"), CliKind::Antigravity);
        let run = last_run(&host);
        assert!(run.starts_with(&exe.display().to_string()), "{run}");
        assert!(
            !run.contains("--conversation") && !run.ends_with(" -c"),
            "fresh: {run}"
        );
        assert_eq!(
            l.asked().last().map(|(c, _)| *c),
            Some(CliKind::Antigravity)
        );
    }

    /// On: a lane whose hooks are already in place, for another `keitora` that still runs,
    /// keeps its file as it is (gaps only).
    #[test]
    fn a_live_launch_never_rewrites_a_live_hook_entry() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        let dir = lane_dir(&b, OTHER.0, OTHER.1);
        let theirs = tmp
            .path()
            .join("their-bin")
            .join(keitora_test_home::exe_name("keitora"));
        std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
        keitora_core::hooks::claude::write_executable(&theirs, "");
        let theirs = theirs.display().to_string().replace('\\', "/");
        let doc =
            keitora_core::hooks::claude::merged_hooks_settings(serde_json::json!({}), &theirs);
        keitora_core::hooks::json::write_json_atomic(&hooks_file(&dir), &doc).unwrap();
        let before = std::fs::read(hooks_file(&dir)).unwrap();
        block_on(b.session_restart(OTHER.0, OTHER.1, true)).unwrap();
        assert_eq!(host.runs().len(), 1, "{:?}", host.calls());
        assert_eq!(std::fs::read(hooks_file(&dir)).unwrap(), before);
    }

    /// On: a fill that fails (a hook file that isn't JSON) refuses the launch, CLI-named
    /// with the project and why, before any pane, run or store write; the file is left as
    /// it was, and the pane's screen reads the line as it is.
    #[test]
    fn a_failed_hook_fill_refuses_the_launch_before_any_pane() {
        use keitora_surfaces::launch_error::spawn_failed_copy;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        let dir = lane_dir(&b, OTHER.0, OTHER.1);
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(hooks_file(&dir), "{not json").unwrap();
        let se = b.sessions_for_test().unwrap();
        let flag = se.flag(OTHER.0, OTHER.1);
        host.clear();
        for fresh in [false, true] {
            let m = refusal(block_on(b.session_restart(OTHER.0, OTHER.1, fresh)));
            assert!(
                m.starts_with(
                    "claude did not start: Keitora's hooks could not be written for \
                     shared-tools: "
                ) && m.contains("settings.local.json could not be read"),
                "{m}"
            );
            assert_eq!(
                spawn_failed_copy(keitora_surfaces::CliKind::Claude, Some(&m)),
                (m.clone(), None)
            );
        }
        let m = refusal(block_on(b.session_launch(OTHER.0, OTHER.1, false)));
        assert!(m.contains("hooks could not be written"), "{m}");
        assert!(host.attempts().is_empty(), "{:?}", host.attempts());
        assert_eq!(se.flag(OTHER.0, OTHER.1), flag, "no flag write");
        assert!(b.session_map().unwrap().get(OTHER.0, OTHER.1).is_none());
        assert_eq!(
            std::fs::read_to_string(hooks_file(&dir)).unwrap(),
            "{not json"
        );
    }

    /// Every live launch fills its hooks exactly once: a rail launch, a Restart whose agent
    /// exits at once and falls back (two runs, one fill), and recovery's resume after a
    /// crash.
    #[test]
    fn every_live_launch_fills_once() {
        use std::sync::atomic::Ordering::SeqCst;
        let (tmp, sb) = bare_test_home();
        let projects = tmp.path().join("claude-projects");
        let host = Arc::new(FakeHost::with_claude_projects(projects.clone()));
        let (b, fills) =
            live_backend_counting(&sb, &tmp, &host, Some(launcher(&tmp)), Some(projects));
        block_on(b.session_launch(P, W, false)).unwrap();
        assert_eq!(fills.load(SeqCst), 1);
        // The resume is seen running at the first list read, gone at the next: one step
        // weaker.
        host.exit_after_lists_in(&lane_folder(&b, "proj", W), [1]);
        host.clear();
        block_on(b.session_restart(P, W, false)).unwrap();
        assert_eq!(host.runs().len(), 2, "fell back: {:?}", host.calls());
        assert_eq!(fills.load(SeqCst), 2, "one fill for the launch");
        crash_and_recover(&b, &host);
        assert_eq!(fills.load(SeqCst), 3, "recovery's resume");
    }

    /// The test launcher, answering `<tmp>\live-bin\<cli>.exe`.
    fn launcher(tmp: &tempfile::TempDir) -> Arc<FakeLauncher> {
        Arc::new(FakeLauncher::new(tmp.path().join("live-bin")))
    }

    fn claude_exe(tmp: &tempfile::TempDir) -> String {
        pane_io::cli_exe(&tmp.path().join("live-bin"), keitora_tasks::CliKind::Claude)
            .display()
            .to_string()
    }

    fn refusal<T: std::fmt::Debug>(r: Result<T, BackendError>) -> String {
        match r {
            Err(BackendError::Unavailable(m)) => m,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn creates(host: &FakeHost) -> usize {
        host.attempts()
            .iter()
            .filter(|c| c.starts_with("create "))
            .count()
    }

    fn reason_code(b: &Live) -> Option<String> {
        block_on(b.daemon_recovery()).unwrap().reason_code
    }

    /// Crash the server and wait for recovery to end healthy.
    fn crash_and_recover(b: &Live, host: &FakeHost) {
        host.crash("test crash");
        assert!(
            eventually(RECOVERY_WAIT, POLL, || {
                let r = block_on(b.daemon_recovery()).unwrap();
                r.phase == RecoveryPhase::Healthy && r.generation >= 2 && r.reason_code.is_none()
            }),
            "{:?}",
            block_on(b.daemon_recovery())
        );
    }

    /// On, with a launcher that never launches: the rail's "Launch fresh" on a terminated lane is
    /// a rail launch, so it opens a plain shell as before (the launcher can't launch),
    /// never the launcher's refusal.
    #[test]
    fn on_an_unlaunchable_launcher_a_rail_launch_fresh_opens_a_shell() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, None, None);
        block_on(b.session_launch(P, W, false)).unwrap();
        block_on(b.session_terminate(P, W)).unwrap();
        host.clear();
        block_on(b.session_launch(P, W, true)).expect("a plain shell");
        assert!(host.runs().is_empty(), "no agent: {:?}", host.calls());
        assert_eq!(creates(&host), 1, "{:?}", host.calls());
        assert!(b.session_map().unwrap().get("proj", W).is_some());
        assert!(!b.sessions_for_test().unwrap().is_terminated("proj", W));
    }

    /// On, with a launcher that never launches: a launch still opens a plain shell, but a Restart
    /// (fresh or not) is refused with the launcher's text before any pane or store write.
    #[test]
    fn on_an_unlaunchable_launcher_a_restart_is_refused_before_any_write() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, None, None);
        block_on(b.session_launch(P, W, false)).unwrap();
        assert!(host.runs().is_empty(), "a plain shell: {:?}", host.calls());
        let se = b.sessions_for_test().unwrap();
        let key = SessionKey {
            project: P.into(),
            worktree: W.into(),
        };
        let flag = se.flag("proj", W);
        let gen = b.session_map().unwrap().get("proj", W).unwrap().gen;
        host.clear();
        for fresh in [false, true] {
            let r = block_on(b.session_restart(P, W, fresh));
            assert_eq!(refusal(r), LIVE_LAUNCH_REFUSAL, "fresh {fresh}");
        }
        assert!(host.attempts().is_empty(), "{:?}", host.attempts());
        assert_eq!(se.flag("proj", W), flag, "no flag write");
        assert_eq!(se.resume_store().row(&key), None, "no resume row");
        assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, gen);
    }

    /// Recovery owes every live lane its resume and queues each one through the launcher:
    /// with one that never launches the lane comes back as a plain shell, with one that
    /// launches it comes back running its agent. Nothing is left for the user to relaunch.
    #[test]
    fn recovery_queues_every_owed_lane_through_the_launcher() {
        let (tmp, sb) = bare_test_home();
        let key = SessionKey {
            project: P.into(),
            worktree: W.into(),
        };
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, None, None);
        block_on(b.session_launch(P, W, false)).unwrap();
        let se = b.sessions_for_test().unwrap();
        assert_eq!(se.recovery_plan(b.state()), std::slice::from_ref(&key));
        host.clear();
        crash_and_recover(&b, &host);
        let r = block_on(b.daemon_recovery()).unwrap();
        assert_eq!((r.failed, r.total), (0, 1), "{r:?}");
        assert_eq!(
            creates(&host),
            1,
            "the lane's shell again: {:?}",
            host.calls()
        );
        assert!(host.runs().is_empty(), "no agent: {:?}", host.calls());
        assert_eq!(reason_code(&b), None);
        drop(b);

        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        let se = b.sessions_for_test().unwrap();
        assert_eq!(se.recovery_plan(b.state()), [key]);
        host.clear();
        crash_and_recover(&b, &host);
        let r = block_on(b.daemon_recovery()).unwrap();
        assert_eq!((r.failed, r.total), (0, 1), "{r:?}");
        assert!(
            last_run(&host).starts_with(&claude_exe(&tmp)),
            "{:?}",
            host.calls()
        );
    }

    /// A Restart on a live lane launches the lane's agent through the launcher, never a
    /// plain shell.
    #[test]
    fn a_restart_on_a_lane_launches_the_agent() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l.clone()), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        host.clear();
        block_on(b.session_restart(P, W, true)).unwrap();
        assert_eq!(creates(&host), 1, "{:?}", host.calls());
        assert_eq!(last_run(&host), claude_exe(&tmp));
        assert!(!l.asked().is_empty(), "the launcher was asked");
    }

    /// On, with a launcher that can launch, a lane another Keitora has a pane in:
    /// the gate refuses the create, so no agent run reaches the host, nothing is bound and
    /// no notice is sent; the refusal reaches the caller and the pane source stops waiting,
    /// while the observation and the Fresh's clear stand.
    #[test]
    fn a_lane_the_gate_refuses_runs_no_agent_and_binds_nothing() {
        let (tmp, sb) = bare_test_home();
        let projects = tmp.path().join("claude-projects");
        let host = Arc::new(FakeHost::with_claude_projects(projects.clone()));
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l.clone()), Some(projects.clone()));
        // A conversation the lane's agent had: the observation picks it up.
        let paths = b.sessions_for_test().unwrap().paths().clone();
        let lanes = &paths.lanes;
        let dir = &lanes
            .iter()
            .find(|l| l.key == "proj" && l.worktree == W)
            .unwrap()
            .dir;
        let seen =
            projects.join(keitora_core::transfer::transcript::encoded_cwd_dir_name(dir).unwrap());
        std::fs::create_dir_all(&seen).unwrap();
        std::fs::write(seen.join(format!("{}.jsonl", fake_conversation(7))), "{}\n").unwrap();
        *keitora_core::locks::lock(&host.refuse_create) = Some(HostError::Refused(GATE.into()));
        let map = b.session_map().unwrap();
        let mut heard = map.subscribe();
        let mut rx = b.subscribe();
        host.clear();
        let m = refusal(block_on(b.session_restart(P, W, true)));
        assert_eq!(m, GATE);
        assert_eq!(l.asked().len(), 1, "asked first");
        assert!(
            !host.attempts().iter().any(|c| c.starts_with("run ")),
            "{:?}",
            host.attempts()
        );
        assert_eq!(creates(&host), 1);
        assert!(map.get("proj", W).is_none(), "no binding");
        assert!(!map.pending("proj", W));
        let mut keys = Vec::new();
        while let Ok(k) = heard.try_recv() {
            keys.push(k);
        }
        assert!(
            keys.contains(&("proj".to_string(), W.to_string())),
            "{keys:?}"
        );
        assert!(
            !drain(&mut rx)
                .iter()
                .any(|e| matches!(e, keitora_surfaces::Event::ResumeNotice { .. })),
            "no notice"
        );
        let row = b
            .sessions_for_test()
            .unwrap()
            .resume_store()
            .row(&SessionKey {
                project: P.into(),
                worktree: W.into(),
            })
            .unwrap();
        assert_eq!(row.session_id, None, "the Fresh's clear stands");
        assert_eq!(
            row.cleared_id,
            Some(fake_conversation(7)),
            "observed, then cleared"
        );
    }

    /// A running live lane whose relaunch the gate refuses keeps its shell: the new pane is
    /// made (and vetted) before the old one goes, for a rail Restart and a drive's reset
    /// (which launches the agent) alike.
    #[test]
    fn a_refused_relaunch_of_a_running_live_lane_keeps_its_shell() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l), None);
        block_on(b.session_restart(P, W, false)).unwrap();
        let map = b.session_map().unwrap();
        let before = map.get("proj", W).expect("running").pane();
        *keitora_core::locks::lock(&host.refuse_create) = Some(HostError::Refused(GATE.into()));
        let restart = || refusal(block_on(b.session_restart(P, W, true)));
        let reset = || {
            let se = b.sessions_for_test().unwrap();
            refusal(se.launch_agent(b.state(), P, W, true, false))
        };
        let relaunches: [(&str, &dyn Fn() -> String); 2] =
            [("rail restart", &restart), ("drive reset", &reset)];
        for (what, relaunch) in relaunches {
            assert_eq!(relaunch(), GATE, "{what}");
            let now = map
                .get("proj", W)
                .unwrap_or_else(|| panic!("{what}: no shell"));
            assert_eq!(now.pane(), before, "{what}: the same pane");
            assert!(!map.pending("proj", W), "{what}");
            assert!(
                host.list().unwrap().contains(&before),
                "{what}: still open: {:?}",
                host.list()
            );
        }
        assert!(
            !host.calls().contains(&format!("close {}", before.pane_id)),
            "{:?}",
            host.calls()
        );
        // Once the gate lets it through, the old pane goes and the new one is bound.
        *keitora_core::locks::lock(&host.refuse_create) = None;
        block_on(b.session_restart(P, W, true)).unwrap();
        let after = map.get("proj", W).unwrap().pane();
        assert_ne!(after, before);
        assert!(
            !host.list().unwrap().contains(&before),
            "the old pane closed"
        );
    }

    /// A running live lane whose old pane won't close keeps its binding; the new pane, which
    /// won't close either, is named in the error rather than dropped unheard.
    #[test]
    fn an_old_pane_that_won_t_close_keeps_its_binding_and_names_the_new_pane() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        block_on(b.session_restart(P, W, false)).unwrap();
        let map = b.session_map().unwrap();
        let before = map.get("proj", W).expect("running").pane();
        host.fail_close
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let e = block_on(b.session_restart(P, W, true)).unwrap_err();
        let m = e.message().to_string();
        assert!(m.contains("close failed"), "{m}");
        assert!(m.contains("couldn't be closed either"), "{m}");
        assert_eq!(map.get("proj", W).map(|b| b.pane()), Some(before), "kept");
    }

    /// On, with a launcher that can launch: the lane's agent is the launcher's, a crash
    /// resumes it and so does the next start, each in the conversation it had (as a Test home
    /// lane's), and recovery skips nothing.
    #[test]
    fn on_a_launching_launcher_resumes_a_live_lane_as_a_home_lane() {
        use keitora_surfaces::ResumeOutcome;
        let (tmp, sb) = bare_test_home();
        let projects = tmp.path().join("claude-projects");
        let host = Arc::new(FakeHost::with_claude_projects(projects.clone()));
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l.clone()), Some(projects.clone()));
        block_on(b.session_launch(P, W, false)).unwrap();
        let exe = claude_exe(&tmp);
        assert_eq!(last_run(&host), exe, "a fresh start");
        assert_eq!(
            host.create_agents(),
            [Some(std::path::PathBuf::from(&exe))],
            "the live pane is made for its agent, whose folder leads its PATH"
        );
        let resumed = format!("{exe} --resume {}", fake_conversation(1));
        let mut rx = b.subscribe();
        host.crash("test crash");
        let map = b.session_map().unwrap();
        assert!(
            eventually(RECOVERY_WAIT, POLL, || map
                .get("proj", W)
                .is_some_and(|x| x.gen == 2)),
            "{:?}",
            block_on(b.daemon_recovery())
        );
        assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b) == RecoveryPhase::Healthy));
        assert_eq!(last_run(&host), resumed);
        assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
        let r = block_on(b.daemon_recovery()).unwrap();
        assert_eq!(
            (r.resumed, r.failed, r.reason_code.as_deref()),
            (1, 0, None),
            "{r:?}"
        );
        drop(b);
        let host = Arc::new(FakeHost::with_claude_projects(projects.clone()));
        let b = live_backend(&sb, &tmp, &host, Some(l), Some(projects));
        let map = b.session_map().unwrap();
        assert!(
            eventually(RECOVERY_WAIT, POLL, || map.get("proj", W).is_some()),
            "{:?}",
            block_on(b.daemon_recovery())
        );
        assert_eq!(last_run(&host), resumed, "the next start resumes it too");
    }

    /// Set the registry's `cli` autonomy and default CLI in `sb`'s own registry.
    fn set_provider(sb: &TestHome, cli: keitora_tasks::CliKind, autonomy: bool) {
        let mut user = UserConfig::load_from(&sb.registry()).unwrap();
        user.default_cli = Some(cli);
        keitora_tasks::user_provider_mut(&mut user, cli).autonomy = Some(autonomy);
        #[allow(clippy::disallowed_methods)] // a test sandbox's own registry
        user.save_to(&sb.registry()).unwrap();
    }

    /// `exe` followed by `words`, as the fake host records a run.
    fn line(exe: &std::path::Path, words: &[String]) -> String {
        std::iter::once(exe.display().to_string())
            .chain(words.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A live Codex that never shows in its pane while the pane shows Codex's update
    /// screen fails as the update prompt: the screen is read before the pane is closed.
    /// Without the screen it did not start, naming Codex and the step.
    #[test]
    fn a_codex_parked_on_its_update_screen_fails_as_the_update_prompt() {
        use keitora_surfaces::launch_error::spawn_failed_copy;
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        set_provider(&sb, CliKind::Codex, false);
        // Another program runs in the pane, never Codex.
        keitora_core::locks::lock(&host.images).insert(7, fake::CMD_IMAGE.into());
        *keitora_core::locks::lock(&host.procs) = fake::Procs::Fixed(Ok(PaneProcesses {
            shell_pid: Some(1),
            pids: vec![7],
        }));
        *keitora_core::locks::lock(&host.read_answer) = Some(Ok(
            "Update available! 1.2.3 -> 1.2.4\n1. Update now\n2. Skip\n3. Skip until next version"
                .into(),
        ));
        host.clear();
        let err = block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(err, BackendError::Failed("AgentUpdatePrompt: codex".into()));
        let io = host.io_calls();
        let read = io
            .iter()
            .position(|c| c.starts_with("read "))
            .expect("read");
        let pane = io[read].split(' ').nth(1).unwrap().to_string();
        assert!(
            host.calls().contains(&format!("close {pane}")),
            "{:?}",
            host.calls()
        );
        assert!(b.session_map().unwrap().get("proj", W).is_none());
        assert_eq!(
            spawn_failed_copy(keitora_surfaces::CliKind::Codex, Some(err.message())).0,
            "Codex wants to update before it starts"
        );
        // No update screen (its pane gone at once): it did not start.
        *keitora_core::locks::lock(&host.procs) = fake::Procs::Auto;
        host.exit_after_lists_in(&lane_folder(&b, "proj", W), [0]);
        let exe = pane_io::cli_exe(&tmp.path().join("live-bin"), CliKind::Codex);
        let err = block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(
            err,
            BackendError::Unavailable(format!(
                "codex did not start: {} exited at once (tried: fresh)",
                exe.display()
            ))
        );
    }

    /// A live CLI installed as a `.cmd` shim (as npm installs one; on Unix a script) is seen
    /// running through the process it starts in the pane, and the lane comes up.
    #[test]
    fn a_live_cmd_shim_is_seen_through_its_process_and_comes_up() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let shims = tmp.path().join("live-bin");
        let l = Arc::new(FakeLauncher::with_cmd_shims(shims.clone()));
        let cmd = shims.join(if cfg!(unix) { "claude" } else { "claude.cmd" });
        std::fs::create_dir_all(&shims).unwrap();
        keitora_core::hooks::claude::write_executable(&cmd, "#!/usr/bin/env node\n");
        let b = live_backend(&sb, &tmp, &host, Some(l), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        assert!(b.session_map().unwrap().get("proj", W).unwrap().via_shim);
        assert_eq!(last_run(&host), cmd.display().to_string());
        assert!(b.session_map().unwrap().get("proj", W).is_some());
        host.clear();
        block_on(b.session_restart(P, W, true)).unwrap();
        assert_eq!(last_run(&host), cmd.display().to_string());
        assert!(b.session_map().unwrap().get("proj", W).is_some());
    }

    /// The live Restart and Fresh lines are the core's `agent_args` (hook trust on),
    /// with the registry's autonomy, for every CLI (Antigravity's included).
    #[test]
    fn a_live_restart_runs_the_desktop_apps_line_with_the_registrys_autonomy() {
        use keitora_core::resume::{agent_args, AgentArgsOpts};
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l.clone()), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        // Each restart reads the registry again: its CLI and that CLI's autonomy.
        for cli in CliKind::ALL {
            for autonomy in [false, true] {
                set_provider(&sb, cli, autonomy);
                host.clear();
                block_on(b.session_restart(P, W, true)).unwrap();
                let exe = pane_io::cli_exe(&tmp.path().join("live-bin"), cli);
                let opts = AgentArgsOpts {
                    autonomy,
                    hook_trust: true,
                };
                let want = agent_args(cli, &ResumeDecision::Fresh, &opts);
                assert_eq!(last_run(&host), line(&exe, &want), "{cli:?} {autonomy}");
                assert_eq!(l.asked().last().map(|(c, _)| *c), Some(cli));
            }
        }
    }

    /// A live Restart resumes Claude's newest transcript in the live projects folder with
    /// `--resume <id>`, and a Fresh then clears it and starts a new conversation.
    #[test]
    fn a_live_restart_resumes_the_observed_transcript_and_fresh_starts_new() {
        use keitora_surfaces::ResumeOutcome;
        let (tmp, sb) = bare_test_home();
        let projects = tmp.path().join("claude-projects");
        let host = Arc::new(FakeHost::with_claude_projects(projects.clone()));
        let l = launcher(&tmp);
        let b = live_backend(&sb, &tmp, &host, Some(l), Some(projects.clone()));
        block_on(b.session_launch(P, W, false)).unwrap();
        let exe = claude_exe(&tmp);
        // The lane's agent wrote conversation 1; a newer one appears beside it.
        let paths = b.sessions_for_test().unwrap().paths().clone();
        let lanes = &paths.lanes;
        let dir = &lanes
            .iter()
            .find(|l| l.key == "proj" && l.worktree == W)
            .unwrap()
            .dir;
        let seen =
            projects.join(keitora_core::transfer::transcript::encoded_cwd_dir_name(dir).unwrap());
        let newer = fake_conversation(9);
        let file = seen.join(format!("{newer}.jsonl"));
        std::fs::write(&file, "{}\n").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let mut rx = b.subscribe();
        host.clear();
        block_on(b.session_restart(P, W, false)).unwrap();
        assert_eq!(last_run(&host), format!("{exe} --resume {newer}"));
        assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
        host.clear();
        block_on(b.session_restart(P, W, true)).unwrap();
        assert_eq!(last_run(&host), exe, "fresh: no resume words");
        let row = b
            .sessions_for_test()
            .unwrap()
            .resume_store()
            .row(&SessionKey {
                project: P.into(),
                worktree: W.into(),
            })
            .unwrap();
        assert_ne!(row.session_id, Some(newer.clone()), "the Fresh cleared it");
    }

    /// The production wiring: the user's CLI launcher on real projects, never in the run's
    /// data folder; nobody on a Test home.
    #[test]
    fn the_production_launcher_runs_the_user_s_cli_outside_the_data_folder() {
        let (tmp, sb) = bare_test_home();
        let data = sb.data();
        std::fs::create_dir_all(&data).unwrap();
        let home = home_of(&sb);
        let l =
            crate::real::live_launcher(&home, Some(crate::sessions::fake::build_rules().flavor()));
        assert!(l.can_launch());
        let lane = LiveLane {
            key: "proj".into(),
            worktree: W.into(),
            dir: tmp.path().into(),
        };
        let exe = data.join(keitora_test_home::exe_name("claude"));
        keitora_core::hooks::claude::write_executable(&exe, "");
        let got = l.exe_for(
            keitora_tasks::CliKind::Claude,
            &lane,
            Some(&exe.display().to_string()),
        );
        // The saved path in the run's data folder is never taken. It falls back to
        // discovery, which on this machine may find a Claude elsewhere (only files are
        // looked at, nothing is run), else its own refusal stands.
        match got {
            Ok(found) => assert_ne!(found, exe),
            other => assert!(refusal(other).contains("holds no user CLI")),
        }
    }

    /// Live Claude transcripts are read from `CLAUDE_CONFIG_DIR`, else the user's home.
    #[test]
    fn live_claude_projects_follow_claudes_config_dir() {
        use crate::real::{live_claude_projects as projects, LiveDirs};
        let dirs = |cfg: Option<&str>, home: Option<&str>| LiveDirs {
            claude_config_dir: cfg.map(Into::into),
            user_home: home.map(Into::into),
            ..LiveDirs::default()
        };
        let (home, cfg) = match cfg!(unix) {
            true => ("/Users/x", "/t/claude-cfg"),
            false => (r"C:\Users\x", r"D:\scratch\claude-cfg"),
        };
        assert_eq!(
            projects(&dirs(Some(cfg), Some(home))),
            Some(std::path::Path::new(cfg).join("projects"))
        );
        assert_eq!(
            projects(&dirs(Some(""), Some(home))),
            Some(std::path::Path::new(home).join(".claude").join("projects"))
        );
        assert_eq!(projects(&dirs(None, None)), None);
        // Through the Run settings: the Test home's Claude config reaches the sessions.
        let (_tmp, sb) = bare_test_home();
        assert_eq!(
            home_of(&sb).session_paths().unwrap().claude_projects,
            Some(sb.claude_config().join("projects"))
        );
    }

    // ---- launch records ----------------------------------------------------------------

    /// `P`/`W`'s session key (the resolved project name).
    fn key_pw() -> keitora_core::session::SessionKey {
        keitora_core::session::SessionKey {
            project: P.into(),
            worktree: W.into(),
        }
    }

    /// `P`/`W`'s last launch record.
    fn record_pw(b: &Live) -> Option<keitora_core::hooks::facts::LaunchRecord> {
        b.sessions_for_test().unwrap().last_launch(&key_pw())
    }

    /// A live launch that comes up leaves its record: no refusal, the launch line's
    /// Codex hook-trust bypass, the pane env's names (the pane marker among them), no
    /// per-launch Claude settings and the current hook version.
    #[test]
    fn a_live_launch_that_comes_up_records_its_line_and_env() {
        use keitora_core::hooks::claude::{HOOK_VERSION, PANE_MARKER_ENV};
        use keitora_core::hooks::facts::ClaudeSettings;
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        let claude = record_pw(&b).expect("a Claude launch's record");
        assert_eq!(claude.cli, CliKind::Claude);
        assert_eq!(claude.start_refused, None);
        assert!(
            !claude.trust_bypass,
            "Claude's line carries no Codex bypass"
        );
        set_provider(&sb, CliKind::Codex, false);
        let before = keitora_tasks::now_ms();
        block_on(b.session_restart(P, W, true)).unwrap();
        let rec = record_pw(&b).expect("a Codex launch's record");
        assert_eq!(rec.cli, CliKind::Codex);
        assert_eq!(rec.start_refused, None);
        assert!(rec.trust_bypass, "{rec:?}");
        assert!(
            rec.env_names.iter().any(|n| n == PANE_MARKER_ENV),
            "{:?}",
            rec.env_names
        );
        assert_eq!(rec.claude_settings, ClaudeSettings::NotApplicable);
        assert_eq!(rec.hook_version, HOOK_VERSION);
        assert!(rec.at_ms >= before && rec.at_ms <= keitora_tasks::now_ms());
        // Another lane keeps no record of this one's launch.
        let other = keitora_core::session::SessionKey {
            project: OTHER.0.into(),
            worktree: OTHER.1.into(),
        };
        assert_eq!(b.sessions_for_test().unwrap().last_launch(&other), None);
    }

    /// Each way a live launch gives up records its own code on that launch: a pane that
    /// never shows the agent, an agent gone at once, Codex parked on its update screen and
    /// a server that refuses the run line.
    #[test]
    fn each_live_give_up_records_its_code() {
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        block_on(b.session_launch(P, W, false)).unwrap();
        set_provider(&sb, CliKind::Codex, false);
        let code = |b: &Live| record_pw(b).and_then(|r| r.start_refused);
        // Another program runs in the pane, never Codex, and the screen is blank.
        keitora_core::locks::lock(&host.images).insert(7, fake::CMD_IMAGE.into());
        *keitora_core::locks::lock(&host.procs) = fake::Procs::Fixed(Ok(PaneProcesses {
            shell_pid: Some(1),
            pids: vec![7],
        }));
        block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(code(&b).as_deref(), Some(launch_error::START_NEVER_RAN));
        // The same, with Codex's update screen up.
        *keitora_core::locks::lock(&host.read_answer) = Some(Ok(
            "Update available! 1.2.3 -> 1.2.4\n1. Update now\n2. Skip\n3. Skip until next version"
                .into(),
        ));
        block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(code(&b).as_deref(), Some(launch_error::START_UPDATE_PROMPT));
        *keitora_core::locks::lock(&host.read_answer) = None;
        // A fresh agent gone at once.
        *keitora_core::locks::lock(&host.procs) = fake::Procs::Auto;
        host.exit_after_lists_in(&lane_folder(&b, "proj", W), [0]);
        block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(
            code(&b).as_deref(),
            Some(launch_error::START_EXITED_AT_ONCE)
        );
        // The server refuses the run line.
        *keitora_core::locks::lock(&host.refuse_run) =
            Some(HostError::Refused("not a line this lane runs".into()));
        block_on(b.session_restart(P, W, true)).unwrap_err();
        assert_eq!(code(&b).as_deref(), Some(launch_error::START_RUN_REFUSED));
        *keitora_core::locks::lock(&host.refuse_run) = None;
        // The next launch that comes up records no refusal.
        block_on(b.session_restart(P, W, true)).unwrap();
        assert_eq!(code(&b), None);
        assert!(record_pw(&b).is_some());
    }

    /// Nothing is recorded for a launch that never runs an agent: hooks that could not be
    /// written, a plain live shell, or a launch the live gate refuses before any run.
    #[test]
    fn a_launch_that_runs_no_agent_records_nothing() {
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, Some(launcher(&tmp)), None);
        let dir = lane_dir(&b, "proj", W);
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(hooks_file(&dir), "{not json").unwrap();
        let m = refusal(block_on(b.session_restart(P, W, true)));
        assert!(m.contains("hooks could not be written"), "{m}");
        assert_eq!(record_pw(&b), None);
        std::fs::remove_file(hooks_file(&dir)).unwrap();
        *keitora_core::locks::lock(&host.refuse_create) = Some(HostError::Refused(GATE.into()));
        assert_eq!(refusal(block_on(b.session_restart(P, W, true))), GATE);
        assert_eq!(record_pw(&b), None);
        drop(b);
        // A launcher that never launches: a plain shell.
        let host = Arc::new(FakeHost::default());
        let b = live_backend(&sb, &tmp, &host, None, None);
        block_on(b.session_launch(P, W, false)).unwrap();
        assert!(host.runs().is_empty(), "{:?}", host.calls());
        assert_eq!(record_pw(&b), None);
    }

    /// A refused live launch reaches the health monitor through the poll: the desktop
    /// app's `agent_start_refused`, worded as core words it; the next launch that comes
    /// up clears it after two evaluations without it.
    #[test]
    fn a_refused_live_launch_raises_agent_start_refused_until_a_launch_comes_up() {
        use keitora_core::health::{
            agent_start_refused, ProjectInputs, WorktreeInputs, AGENT_START_REFUSED,
        };
        use keitora_tasks::CliKind;
        let (tmp, sb) = bare_test_home();
        let host = Arc::new(FakeHost::default());
        let b = live_backend_health(&sb, &tmp, &host, Some(launcher(&tmp)));
        block_on(b.session_launch(P, W, false)).unwrap();
        set_provider(&sb, CliKind::Codex, false);
        host.exit_after_lists_in(&lane_folder(&b, "proj", W), [0]);
        block_on(b.session_restart(P, W, true)).unwrap_err();
        b.evaluate_health_now();
        let all = block_on(b.health_list()).unwrap();
        let f = all
            .iter()
            .find(|f| f.project == P && f.worktree == W && f.check_id == AGENT_START_REFUSED)
            .unwrap_or_else(|| panic!("no {AGENT_START_REFUSED}: {all:#?}"));
        let rec = record_pw(&b).unwrap();
        let facts = keitora_core::hooks::facts::HookFacts {
            bin: None,
            codex: None,
            claude: None,
            agy: None,
            last_launch: Some(rec),
            last_hook_error: None,
        };
        let w = WorktreeInputs {
            name: W.into(),
            folder: None,
            provider: CliKind::Codex,
            driven: false,
            view: None,
            key: None,
            hook: None,
            turns: None,
            facts: Some(facts),
            codex_config: None,
        };
        let p = ProjectInputs {
            name: P.into(),
            ..ProjectInputs::default()
        };
        let core = agent_start_refused(&p, &w).unwrap();
        assert_eq!(f.message, core.message);
        assert_eq!(
            f.message,
            "@alpha: herdr could not start its codex agent (exited_at_once); open its pane to \
             see why"
        );
        assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
        assert!(f.cleared_at.is_none());
        block_on(b.session_restart(P, W, true)).unwrap();
        b.evaluate_health_now();
        b.evaluate_health_now();
        let all = block_on(b.health_list()).unwrap();
        let f = all
            .iter()
            .find(|f| f.project == P && f.worktree == W && f.check_id == AGENT_START_REFUSED)
            .unwrap();
        assert!(f.cleared_at.is_some(), "{f:#?}");
    }
}

/// A launch resumes exactly the ids the home server's grammar takes, and continues on
/// any other.
#[test]
fn a_launch_resumes_only_an_id_the_server_takes() {
    use crate::server::agent::{resume_id, RESUME_ID_MAX};
    let max = "a".repeat(RESUME_ID_MAX);
    let long = "a".repeat(RESUME_ID_MAX + 1);
    for id in [
        "abc-1",
        "a_b",
        "0",
        max.as_str(),
        "",
        "-x",
        "_x",
        "a b",
        "a&b",
        "a%b",
        "a\nb",
        long.as_str(),
    ] {
        let d = ResumeDecision::Resume {
            cli: keitora_tasks::CliKind::Claude,
            id: id.into(),
        };
        let resumes = matches!(degrade(d), ResumeDecision::Resume { .. });
        assert_eq!(resumes, resume_id(id), "{id:?}");
        assert_eq!(resumes, ["abc-1", "a_b", "0", max.as_str()].contains(&id));
    }
}

/// The transfer and switch on live lanes.
#[path = "live_flow_tests.rs"]
mod live_flows;
