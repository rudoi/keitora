//! Canary: the real backend on a Test home touches nothing outside the Test home's root.
//!
//! This test binary points `KEITORA_CONFIG_HOME` and `KEITORA_HOME` (the process's
//! registry and Keitora home) at one empty temp dir, then runs the Surfaces' contracts
//! (its sessions on a fake server, crashed and recovered by the recovery cases; the cases
//! that need the contract's flow and installer fakes left out)
//! and every registry, diff, open and task write the backend has on a Test home. Each test
//! ends by checking the canary dir is still empty: a write through
//! any process-wide path (a self-saving registry method, a default under Keitora's
//! home) lands there and fails the test, even where the live-path guard lets it
//! through because the canary dir is a temp dir.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use futures::executor::block_on;
use keitora_live::{
    agent_tuning, quick_tuning, FakeHost, Home, HostParts, Live, RecordingOpener, SwitchHeadroom,
};
use keitora_surfaces::contract::{FakeCodexScript, FakePanes, Saved, Subject, Until, World};
use keitora_surfaces::diff::DiffBase;
use keitora_test_home::{FakeSource, TestHome};

const PREFIX: &str = "keitora-live-canary";

/// The canary dir, created (and the process env pointed at it) once, before any backend
/// exists. Kept for the process: tests run in parallel and share it. Empty canaries a
/// day old or more, left by earlier runs, are removed first.
fn canary() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        remove_stale_canaries();
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir()
            .unwrap()
            .keep();
        keitora_tasks::test_env::set_for_process(
            keitora_tasks::CONFIG_HOME_ENV,
            dir.join("config"),
        );
        keitora_tasks::test_env::set_for_process(keitora_tasks::KEITORA_HOME_ENV, dir.join("home"));
        dir
    })
}

fn remove_stale_canaries() {
    let day_ago = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < day_ago);
        if old && e.file_name().to_string_lossy().starts_with(PREFIX) {
            // Only an empty one: `remove_dir` refuses anything else.
            let _ = std::fs::remove_dir(e.path());
        }
    }
}

/// Fails the test, as it ends, if anything was written under the canary dir.
struct Untouched;

impl Drop for Untouched {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let written = walk(canary());
        assert!(
            written.is_empty(),
            "the real backend wrote outside its Test home: {written:?}"
        );
    }
}

/// Everything under `dir`, not following links.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for e in entries.flatten() {
        found.push(e.path());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            found.extend(walk(&e.path()));
        }
    }
    found
}

/// A real backend on a fresh Test home of `world`, with the canary armed. When the world
/// has a herdr server, the backend's sessions run on a fake server (playing Claude over the
/// Test home's own Claude home) that the subject can crash, the Test home gets its
/// placeholder agents, and recovery runs quick over a memory headroom the subject switches.
/// Drops the Test home before checking the canary.
fn real(world: &World) -> Subject {
    canary();
    let tmp = tempfile::TempDir::new().unwrap();
    let sb = TestHome::create(&tmp.path().join("sb"), world).unwrap();
    let crash: Option<Box<dyn Fn(bool)>>;
    let backend = if world.server {
        sb.install_fake_agents(FakeSource::Placeholder).unwrap();
        let projects = sb.user().join(".claude").join("projects");
        let host = Arc::new(FakeHost::with_claude_projects(projects));
        let switch = Arc::new(SwitchHeadroom::default());
        let home = Home::new(&sb.run_settings().unwrap()).unwrap();
        let tuning = agent_tuning(sb.root(), &home, quick_tuning(Arc::clone(&switch)));
        let backend = Arc::new(Live::with_tuned_sessions(
            home,
            Arc::new(RecordingOpener::default()),
            Some(HostParts::of(host.clone())),
            tuning,
        ));
        block_on(backend.wait_for_sessions()).unwrap();
        let crashed = Arc::downgrade(&backend);
        crash = Some(Box::new(move |starved| {
            if starved {
                switch.starve_after(1);
            } else {
                switch.plenty();
            }
            let b = crashed.upgrade().expect("the subject's backend");
            let k = b.keitora(std::sync::Arc::new(keitora_surfaces::UpdatesOff::new(
                "0.0.0",
            )));
            let before = block_on(k.sessions.daemon_recovery()).unwrap().generation;
            host.crash("test crash");
            // The exit is heard on a thread of its own: wait until recovery took it up.
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while block_on(k.sessions.daemon_recovery()).unwrap().generation <= before {
                assert!(std::time::Instant::now() < deadline, "no recovery");
                std::thread::sleep(Duration::from_millis(5));
            }
        }));
        backend
    } else {
        crash = None;
        Arc::new(Live::open(
            Home::new(&sb.run_settings().unwrap()).unwrap(),
            Arc::new(RecordingOpener::default()),
            None,
        ))
    };
    let poller = Arc::downgrade(&backend);
    let sb2 = TestHome::open(sb.root()).unwrap();
    let keitora = backend.keitora(Arc::new(keitora_surfaces::UpdatesOff::new("0.0.0")));
    Subject {
        keitora,
        // The backend lives as long as the subject (its crash and tick reach it weakly) and
        // goes before its home.
        keep: Box::new((backend, tmp, Untouched)),
        set_hook: Box::new(move |key, worktree, state| {
            sb.write_hook(key, worktree, state).unwrap()
        }),
        set_task_title: Box::new(move |key, id, title| sb2.rename_task(key, id, title).unwrap()),
        tick: Box::new(move || {
            if let Some(b) = poller.upgrade() {
                b.poll_sessions_once();
            }
        }),
        crash_server: crash,
        // The recovery driver runs on its own thread: a step is a short wait.
        step_recovery: Box::new(|| std::thread::sleep(Duration::from_millis(50))),
        // The backend runs the production flows and installer: the cases that drive the
        // contract's fakes are left out (`fakes:` below), and these are inert.
        codex: FakeCodexScript {
            thread_id: String::new(),
            hold_at_importing: false,
            release: Box::new(|| {}),
        },
        panes: FakePanes {
            handoffs: Box::new(|| 0),
            update_lines: Box::new(|| None),
        },
        finish_run: Box::new(|_, _| {}),
        run_until: Box::new(|until| {
            if let Until::Steps(n) = until {
                std::thread::sleep(Duration::from_millis(10 * u64::from(n)));
            }
        }),
        seed_drive: Box::new(|_, _, _, _| {}),
        saved: Box::new(Saved::default),
        herdr_fixture: Box::new(String::new),
    }
}

keitora_surfaces::sessions_contract!(real, launches: #[cfg(any(windows, target_os = "macos"))], fakes: #[cfg(any())]);
keitora_surfaces::tasks_contract!(real);
keitora_surfaces::projects_contract!(real);
keitora_surfaces::diff_contract!(real);
keitora_surfaces::settings_contract!(real, fakes: #[cfg(any())]);

/// The canary's subject on a server can crash it: no recovery case skips for want of it.
#[test]
fn the_canary_subject_on_a_server_can_crash_it() {
    let s = real(&World::standard());
    assert!(s.crash_server.is_some());
    assert!(real(&World::standard().without_server())
        .crash_server
        .is_none());
}

#[test]
fn diff_base_writes_stay_in_the_test_home() {
    let s = real(&World::standard());
    let b = &s.keitora;
    for base in [Some(DiffBase::Upstream), None] {
        // Trunk may not serve diffs yet: only where a write lands is under test.
        let _ = block_on(b.diff.set_diff_base("proj", "alpha", base));
    }
}

#[test]
fn registry_and_open_writes_stay_in_the_test_home() {
    let s = real(&World::standard());
    let b = &s.keitora;
    block_on(b.projects.reorder_projects(&[
        "shared-tools".into(),
        "proj".into(),
        "other-proj".into(),
    ]))
    .unwrap();
    block_on(b.projects.set_active_project("other-proj")).unwrap();
    block_on(b.projects.open_worktree_folder("proj", "alpha")).unwrap();
    block_on(b.projects.open_worktree_shell("proj", "alpha")).unwrap();
    let _ = block_on(b.projects.reveal_project_root("proj"));
    block_on(b.projects.remove_project("shared-tools")).unwrap();
}

#[test]
fn task_writes_stay_in_the_test_home() {
    let s = real(&World::standard());
    let b = &s.keitora;
    // No such task in a fresh Test home: the calls only reach for the task DB.
    let _ = block_on(b.tasks.task_claim(1, "alpha"));
    let _ = block_on(b.tasks.task_release(1));
}

/// A Test home touches nothing outside its root: after the backend's registry, open, diff
/// and task writes, the folder around the root holds the root alone, and the canary (the
/// process's own Keitora homes) stays empty.
#[test]
fn a_test_home_touches_nothing_outside_its_root() {
    let _armed = (canary(), Untouched);
    let around = tempfile::TempDir::new().unwrap();
    let root = around.path().join("home");
    let th = TestHome::create(&root, &World::standard()).unwrap();
    let b = Live::open(
        Home::new(&th.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        None,
    );
    let k = b.keitora(std::sync::Arc::new(keitora_surfaces::UpdatesOff::new(
        "0.0.0",
    )));
    block_on(k.projects.reorder_projects(&[
        "shared-tools".into(),
        "proj".into(),
        "other-proj".into(),
    ]))
    .unwrap();
    block_on(k.projects.set_active_project("other-proj")).unwrap();
    block_on(k.projects.open_worktree_folder("proj", "alpha")).unwrap();
    let _ = block_on(
        k.diff
            .set_diff_base("proj", "alpha", Some(DiffBase::Upstream)),
    );
    let _ = block_on(k.tasks.task_claim(1, "alpha"));
    block_on(k.projects.remove_project("shared-tools")).unwrap();
    drop(k);
    drop(b);
    let outside: Vec<PathBuf> = walk(around.path())
        .into_iter()
        .filter(|p| !p.starts_with(&root))
        .collect();
    assert!(outside.is_empty(), "written outside the root: {outside:?}");
}
