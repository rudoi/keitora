use std::cell::RefCell;
use std::rc::Rc;

use futures::executor::{block_on, LocalPool};
use futures::task::LocalSpawnExt;
use keitora_surfaces::{RecoveryPhase, Severity};

use keitora_surfaces::diff::{DiffBaseInfo, DiffFileSummary, FileDiff, FileDiffQuery};
use keitora_surfaces::{
    AgentUpdates as _, Diff as _, EventReceiver, Events as _, Perf as _, PerfLease, Projects,
    Sessions as _, Settings as _, Tasks as _, WorktreeActivity,
};

use super::*;
use keitora_surfaces::ManualTimer;

fn mock(name: &str) -> (Demo, ManualTimer) {
    let timer = ManualTimer::new();
    let m = Demo::named(name, Arc::new(timer.clone())).unwrap();
    (m, timer)
}

fn drain(rx: &mut EventReceiver) -> Vec<Event> {
    let mut out = Vec::new();
    while let Ok(e) = rx.try_recv() {
        out.push(e);
    }
    out
}

fn keys(m: &Demo) -> Vec<String> {
    block_on(m.list_projects())
        .unwrap()
        .into_iter()
        .map(|p| p.name)
        .collect()
}

fn session(m: &Demo, resolved: &str, wt: &str) -> WorktreeSession {
    block_on(m.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.resolved_name == resolved)
        .unwrap()
        .sessions
        .into_iter()
        .find(|s| s.worktree == wt)
        .unwrap()
}

fn activity(m: &Demo, resolved: &str, wt: &str) -> WorktreeActivity {
    block_on(m.worktree_activity())
        .unwrap()
        .into_iter()
        .find(|a| a.project == resolved && a.worktree == wt)
        .unwrap()
}

/// Everything observable, as JSON, for determinism checks.
fn snapshot(m: &Demo) -> serde_json::Value {
    serde_json::json!({
        "overview": block_on(m.projects_overview()).unwrap(),
        "activity": block_on(m.worktree_activity()).unwrap(),
        "daemon": block_on(m.daemon_status()).unwrap(),
        "stats": block_on(m.daemon_stats()).unwrap(),
        "recovery": block_on(m.daemon_recovery()).unwrap(),
        "health": block_on(m.health_list()).unwrap(),
        "now": m.now_ms(),
    })
}

// ── Reads ────────────────────────────────────────────────────────────────────

#[test]
fn normal_reads_serve_the_active_project() {
    let (m, _) = mock("normal");
    assert_eq!(keys(&m), ["my-game", "shared-tools", "proj", "other-proj"]);
    let cur = block_on(m.current_project()).unwrap().unwrap();
    assert_eq!(cur.name, "my-game");
    assert!(cur.active);
    assert_eq!(cur.worktrees, ["main", "alpha", "bravo", "charlie"]);

    let wts = block_on(m.worktrees()).unwrap();
    assert_eq!(wts.project.as_deref(), Some("my-game"));
    assert_eq!(wts.worktrees.len(), 4);
    let sessions = block_on(m.sessions_list()).unwrap();
    assert!(sessions.iter().all(|s| s.project == "my-game"));
    assert_eq!(block_on(m.active_tasks()).unwrap().len(), 2);
    let alpha = sessions.iter().find(|s| s.worktree == "alpha").unwrap();
    assert_eq!(alpha.state, SessionState::Waiting);
    assert!(m.active_ready());

    // Overview stamps sessions with the resolved name, which can differ from the key.
    let ov = block_on(m.projects_overview()).unwrap();
    let proj = ov.iter().find(|o| o.key == "proj").unwrap();
    assert_eq!(proj.resolved_name, "proj-core");
    assert!(proj.sessions.iter().all(|s| s.project == "proj-core"));

    // Live hints skip offline sessions; the daemon's count agrees.
    let hints = block_on(m.daemon_list_sessions()).unwrap();
    assert!(!hints.iter().any(|h| h.worktree == "charlie"));
    assert_eq!(
        block_on(m.daemon_status()).unwrap().session_count as usize,
        hints.len()
    );

    let drives = block_on(m.drives_list("my-game")).unwrap();
    assert_eq!(drives[0].pending.len(), 2);
    assert!(matches!(
        block_on(m.drives_list("nope")),
        Err(BackendError::NotFound(_))
    ));
    assert_eq!(m.user_home().as_deref(), Some("C:/Users/x"));
    let av = block_on(m.available_providers()).unwrap();
    assert!(av.claude && av.codex && !av.antigravity);
    assert_eq!(block_on(m.deps_status()).unwrap().floor, FloorState::Ok);
}

// ── Ticks ────────────────────────────────────────────────────────────────────

#[test]
fn ticks_are_deterministic() {
    let run = || {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let mut frames = Vec::new();
        for _ in 0..15 {
            m.tick();
            frames.push(snapshot(&m));
        }
        (frames, drain(&mut rx))
    };
    let (a_frames, a_events) = run();
    let (b_frames, b_events) = run();
    assert_eq!(a_frames, b_frames);
    assert_eq!(a_events, b_events);
    assert_ne!(a_frames[0], a_frames[14], "the world moves");
}

#[test]
fn a_running_build_progresses_then_clears() {
    let (m, _) = mock("normal");
    let start = m.now_ms();
    m.tick();
    assert_eq!(m.now_ms(), start + TICK_MS);
    let b = activity(&m, "my-game", "main").build.unwrap();
    // 480 total, step 60 per tick.
    assert_eq!((b.done, b.percent, b.state), (180, 37, BuildState::Running));
    assert_eq!(b.eta_secs, Some(5 * 5 / 2));
    for _ in 0..4 {
        m.tick();
    }
    let b = activity(&m, "my-game", "main").build.unwrap();
    assert_eq!((b.done, b.percent, b.state), (420, 87, BuildState::Running));
    m.tick();
    let b = activity(&m, "my-game", "main").build.unwrap();
    assert_eq!(
        (b.done, b.state, b.eta_secs),
        (480, BuildState::Succeeded, None)
    );
    m.tick();
    assert_eq!(activity(&m, "my-game", "main").build, None);
    // A failed build the mock didn't run stays put.
    let failed = activity(&m, "proj-core", "bravo").build.unwrap();
    assert_eq!(failed.state, BuildState::Failed);
}

#[test]
fn busy_turns_finish_and_idle_sessions_wake() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    // proj-core's bravo is busy for the default 4 ticks.
    for _ in 0..3 {
        m.tick();
    }
    assert_eq!(session(&m, "proj-core", "bravo").state, SessionState::Busy);
    drain(&mut rx);
    m.tick();
    let bravo = session(&m, "proj-core", "bravo");
    assert_eq!(bravo.state, SessionState::Idle);
    assert_eq!(bravo.last_heartbeat, format_utc(m.now_ms()));
    assert!(!activity(&m, "proj-core", "bravo").working);
    let ev = drain(&mut rx);
    assert!(ev.contains(&Event::SessionsChanged));
    assert!(ev.iter().any(|e| matches!(e, Event::DaemonStats(_))));

    // Tick 6 wakes the stalest idle, undriven session in each project.
    for _ in 0..2 {
        m.tick();
    }
    assert_eq!(m.ticks(), 6);
    // shared-tools: alpha (10:05) is staler than main (11:31).
    assert_eq!(
        session(&m, "shared-tools", "alpha").state,
        SessionState::Busy
    );
    assert_eq!(
        session(&m, "shared-tools", "main").state,
        SessionState::Idle
    );
    assert!(activity(&m, "shared-tools", "alpha").working);
    // proj-core: main is the only idle one.
    assert_eq!(session(&m, "proj-core", "main").state, SessionState::Busy);
}

#[test]
fn a_busy_turn_advances_its_workflow_counter() {
    let (m, _) = mock("large");
    let a = |m: &Demo| activity(m, "proj-01", "main").workflow.unwrap().done;
    let before = a(&m).unwrap();
    assert_eq!(session(&m, "proj-01", "main").state, SessionState::Busy);
    m.tick();
    assert_eq!(a(&m), Some(before + 1));
}

#[test]
fn ticker_ticks_on_the_timer() {
    let (m, timer) = mock("normal");
    let mut pool = LocalPool::new();
    pool.spawner()
        .spawn_local(m.ticker(Arc::new(timer.clone()), ACTIVITY_POLL))
        .unwrap();
    pool.run_until_stalled();
    assert_eq!(m.ticks(), 0);
    timer.advance(ACTIVITY_POLL);
    pool.run_until_stalled();
    assert_eq!(m.ticks(), 1);
    timer.advance(ACTIVITY_POLL * 3);
    pool.run_until_stalled();
    // One period at a time: the loop re-arms after each wake.
    assert_eq!(m.ticks(), 2);
    timer.advance(ACTIVITY_POLL);
    pool.run_until_stalled();
    assert_eq!(m.ticks(), 3);
}

#[test]
fn the_ticker_stops_once_the_backend_is_gone() {
    let (m, timer) = mock("normal");
    let mut pool = LocalPool::new();
    let done = Rc::new(RefCell::new(false));
    let fut = m.ticker(Arc::new(timer.clone()), ACTIVITY_POLL);
    let flag = done.clone();
    pool.spawner()
        .spawn_local(async move {
            fut.await;
            *flag.borrow_mut() = true;
        })
        .unwrap();
    pool.run_until_stalled();
    drop(m);
    timer.advance(ACTIVITY_POLL);
    pool.run_until_stalled();
    assert!(*done.borrow());
}

// ── Actions ──────────────────────────────────────────────────────────────────

#[test]
fn reorder_saves_the_order_and_emits_it() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let order: Vec<String> = ["proj", "my-game", "other-proj", "shared-tools"]
        .map(String::from)
        .to_vec();
    block_on(m.reorder_projects(&order)).unwrap();
    assert_eq!(keys(&m), order);
    assert_eq!(drain(&mut rx), [Event::ProjectsReordered(order)]);
}

#[test]
fn reorder_rejects_a_non_permutation() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let bad = ["proj".to_string(), "my-game".to_string()];
    assert!(matches!(
        block_on(m.reorder_projects(&bad)),
        Err(BackendError::Invalid(_))
    ));
    assert_eq!(keys(&m), ["my-game", "shared-tools", "proj", "other-proj"]);
    assert!(drain(&mut rx).is_empty());
}

#[test]
fn fail_next_fails_one_call_without_touching_state() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let order: Vec<String> = ["other-proj", "proj", "shared-tools", "my-game"]
        .map(String::from)
        .to_vec();
    m.fail_next(ActionKind::ReorderProjects);
    let err = block_on(m.reorder_projects(&order)).unwrap_err();
    assert!(matches!(err, BackendError::Failed(_)));
    assert_eq!(keys(&m), ["my-game", "shared-tools", "proj", "other-proj"]);
    assert!(drain(&mut rx).is_empty());
    // Only the next call: the retry succeeds.
    block_on(m.reorder_projects(&order)).unwrap();
    assert_eq!(keys(&m), order);
    let log = m.action_log();
    assert_eq!(log.len(), 2);
    assert!(log[0].failed && !log[1].failed);
}

#[test]
fn delay_holds_an_action_until_the_timer_passes() {
    let (m, timer) = mock("normal");
    let mut rx = m.subscribe();
    m.delay(ActionKind::ReorderProjects, Duration::from_millis(400));
    let first: Vec<String> = ["proj", "my-game", "shared-tools", "other-proj"]
        .map(String::from)
        .to_vec();
    let second: Vec<String> = ["other-proj", "proj", "my-game", "shared-tools"]
        .map(String::from)
        .to_vec();
    let mut pool = LocalPool::new();
    let results = Rc::new(RefCell::new(Vec::new()));
    for (tag, order) in [("first", first.clone()), ("second", second.clone())] {
        let fut = m.reorder_projects(&order);
        let results = results.clone();
        pool.spawner()
            .spawn_local(async move {
                let r = fut.await;
                results.borrow_mut().push((tag, r.is_ok()));
            })
            .unwrap();
        timer.advance(Duration::from_millis(100));
    }
    pool.run_until_stalled();
    assert_eq!(keys(&m), ["my-game", "shared-tools", "proj", "other-proj"]);
    assert!(results.borrow().is_empty());

    // The first was armed at t=0, the second at t=100.
    timer.advance(Duration::from_millis(200));
    pool.run_until_stalled();
    assert_eq!(keys(&m), first);
    timer.advance(Duration::from_millis(100));
    pool.run_until_stalled();
    assert_eq!(keys(&m), second);
    assert_eq!(*results.borrow(), [("first", true), ("second", true)]);
    assert_eq!(
        drain(&mut rx),
        [
            Event::ProjectsReordered(first),
            Event::ProjectsReordered(second)
        ]
    );
    assert!(m
        .action_log()
        .iter()
        .all(|l| l.delay == Some(Duration::from_millis(400))));

    m.clear_delay(ActionKind::ReorderProjects);
    let order = keys(&m);
    block_on(m.reorder_projects(&order)).unwrap();
    assert_eq!(m.action_log().last().unwrap().delay, None);
}

#[test]
fn a_delayed_failure_fails_after_the_delay() {
    let (m, timer) = mock("normal");
    m.delay(ActionKind::SessionTerminate, Duration::from_millis(50));
    m.fail_next(ActionKind::SessionTerminate);
    let mut pool = LocalPool::new();
    let out = Rc::new(RefCell::new(None));
    let fut = m.session_terminate("my-game", "main");
    let slot = out.clone();
    pool.spawner()
        .spawn_local(async move { *slot.borrow_mut() = Some(fut.await) })
        .unwrap();
    pool.run_until_stalled();
    assert!(out.borrow().is_none());
    timer.advance(Duration::from_millis(50));
    pool.run_until_stalled();
    assert!(matches!(*out.borrow(), Some(Err(BackendError::Failed(_)))));
    assert_eq!(session(&m, "my-game", "main").state, SessionState::Busy);
}

#[test]
fn set_active_project_switches_at_once_when_warm() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    block_on(m.set_active_project("proj")).unwrap();
    let cur = block_on(m.current_project()).unwrap().unwrap();
    assert_eq!(cur.name, "proj");
    assert_eq!(
        block_on(m.worktrees()).unwrap().project.as_deref(),
        Some("proj-core")
    );
    let list = block_on(m.list_projects()).unwrap();
    assert_eq!(list.iter().filter(|p| p.active).count(), 1);
    assert_eq!(
        drain(&mut rx),
        [
            Event::ProjectChanged(Some(cur)),
            Event::WorktreesChanged,
            Event::SessionsChanged
        ]
    );
    assert!(matches!(
        block_on(m.set_active_project("nope")),
        Err(BackendError::NotFound(_))
    ));
}

#[test]
fn a_cold_switch_is_ready_after_n_ticks() {
    let (m, _) = mock("normal");
    m.set_cold_ticks(2);
    let mut rx = m.subscribe();
    block_on(m.set_active_project("shared-tools")).unwrap();
    assert!(!m.active_ready());
    // The reads still serve the previous project, tagged as such.
    assert_eq!(
        block_on(m.worktrees()).unwrap().project.as_deref(),
        Some("my-game")
    );
    let ev = drain(&mut rx);
    assert!(matches!(ev.as_slice(), [Event::ProjectChanged(Some(p))] if p.name == "shared-tools"));
    m.tick();
    assert!(!m.active_ready());
    assert!(!drain(&mut rx).contains(&Event::WorktreesChanged));
    m.tick();
    assert!(m.active_ready());
    assert_eq!(
        block_on(m.worktrees()).unwrap().project.as_deref(),
        Some("shared-tools")
    );
    let ev = drain(&mut rx);
    assert!(ev.contains(&Event::WorktreesChanged) && ev.contains(&Event::SessionsChanged));
}

#[test]
fn the_cold_scenario_boots_unready() {
    let (m, _) = mock("cold");
    assert!(!m.active_ready());
    let w = block_on(m.worktrees()).unwrap();
    assert_eq!(w.project, None);
    assert!(w.worktrees.is_empty());
    assert!(block_on(m.sessions_list()).unwrap().is_empty());
    assert_eq!(
        block_on(m.current_project()).unwrap().unwrap().name,
        "other-proj"
    );
    m.tick();
    m.tick();
    assert!(!m.active_ready());
    m.tick();
    assert!(m.active_ready());
    assert_eq!(block_on(m.sessions_list()).unwrap().len(), 1);
}

#[test]
fn remove_project_drops_it_and_refuses_the_active_one() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    block_on(m.remove_project("shared-tools")).unwrap();
    assert_eq!(keys(&m), ["my-game", "proj", "other-proj"]);
    assert_eq!(drain(&mut rx), [Event::ProjectsReordered(keys(&m))]);
    let err = block_on(m.remove_project("my-game")).unwrap_err();
    assert_eq!(
        err,
        BackendError::Invalid(seam::REMOVE_ACTIVE_PROJECT.to_string())
    );
    assert_eq!(keys(&m), ["my-game", "proj", "other-proj"]);
    assert_eq!(
        block_on(m.current_project()).unwrap().unwrap().name,
        "my-game"
    );
    assert_eq!(drain(&mut rx), []);
    assert!(matches!(
        block_on(m.remove_project("gone")),
        Err(BackendError::NotFound(_))
    ));
}

/// With no active project, any registered project can go.
#[test]
fn remove_project_with_none_active_drops_it() {
    let world = keitora_surfaces::World::standard().with_active(None);
    let m = Demo::new(
        crate::Scenario::from_world(&world),
        Arc::new(ManualTimer::new()),
    );
    block_on(m.remove_project("proj")).unwrap();
    assert_eq!(keys(&m), ["other-proj", "shared-tools"]);
    assert_eq!(block_on(m.current_project()).unwrap(), None);
}

#[test]
fn terminate_then_launch_round_trips_a_session() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let count = |m: &Demo| block_on(m.daemon_status()).unwrap().session_count;
    let before = count(&m);
    block_on(m.session_terminate("my-game", "main")).unwrap();
    let s = session(&m, "my-game", "main");
    assert_eq!((s.state, s.pid), (SessionState::Offline, None));
    let wt = block_on(m.worktrees()).unwrap();
    assert!(wt
        .worktrees
        .iter()
        .any(|w| w.name == "main" && w.terminated));
    assert!(!activity(&m, "my-game", "main").working);
    assert_eq!(count(&m), before - 1);
    assert_eq!(
        drain(&mut rx),
        [Event::SessionsChanged, Event::WorktreesChanged]
    );

    // Restart refuses a terminated worktree; launch brings it back.
    assert!(matches!(
        block_on(m.session_restart("my-game", "main", false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(drain(&mut rx).is_empty());
    let gen = block_on(m.session_launch("my-game", "main", true)).unwrap();
    assert_eq!(gen, 2);
    let s = session(&m, "my-game", "main");
    assert_eq!(s.state, SessionState::Idle);
    assert_eq!(s.pid, Some(FIRST_PID));
    assert_eq!(s.last_heartbeat, format_utc(m.now_ms()));
    assert_eq!(count(&m), before);
    // A fresh launch starts a new conversation: no resume notice.
    let ev = drain(&mut rx);
    assert!(!ev.iter().any(|e| matches!(e, Event::ResumeNotice { .. })));
    assert_eq!(ev, [Event::SessionsChanged, Event::WorktreesChanged]);
    let hint = block_on(m.daemon_list_sessions())
        .unwrap()
        .into_iter()
        .find(|h| h.project == "my-game" && h.worktree == "main")
        .unwrap();
    assert_eq!(hint.gen, 2);
}

#[test]
fn launching_a_terminated_worktree_creates_its_session() {
    let (m, _) = mock("normal");
    // charlie starts terminated with an offline row.
    let gen = block_on(m.session_launch("my-game", "charlie", false)).unwrap();
    assert_eq!(gen, 1);
    assert_eq!(session(&m, "my-game", "charlie").state, SessionState::Idle);
    // other-proj/main has no session row at all.
    block_on(m.session_launch("other-proj", "main", false)).unwrap();
    assert_eq!(session(&m, "other-proj", "main").project, "other-proj");
}

#[test]
fn restart_bumps_the_generation_and_clears_worktree_health() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let gen = block_on(m.session_restart("proj-core", "bravo", false)).unwrap();
    assert_eq!(gen, 2);
    assert!(!session(&m, "proj-core", "bravo").stale);
    let ev = drain(&mut rx);
    let Some(Event::HealthChanged(findings)) = ev.first() else {
        panic!("health first: {ev:?}");
    };
    let err = findings
        .iter()
        .find(|f| f.severity == Severity::Error)
        .unwrap();
    assert_eq!(err.cleared_at, Some(m.now_ms()));
    // Its first restart starts the conversation: no resume notice.
    assert!(!ev.iter().any(|e| matches!(e, Event::ResumeNotice { .. })));
    assert_eq!(ev[1..], [Event::SessionsChanged, Event::WorktreesChanged]);
}

#[test]
fn session_actions_check_their_target() {
    let (m, _) = mock("normal");
    assert!(matches!(
        block_on(m.session_launch("proj-core", "charlie", false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(matches!(
        block_on(m.session_terminate("proj-core", "nope")),
        Err(BackendError::NotFound(_))
    ));
    assert!(matches!(
        block_on(m.session_terminate("nope", "main")),
        Err(BackendError::NotFound(_))
    ));
    let (off, _) = mock("offline");
    assert!(matches!(
        block_on(off.session_launch("proj", "main", false)),
        Err(BackendError::Unavailable(_))
    ));
}

#[test]
fn drive_pause_and_release_update_the_lane_facts() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    block_on(m.drive(
        "my-game",
        "alpha",
        keitora_surfaces::drive::DriveAction::Pause { paused: true },
    ))
    .unwrap();
    assert!(block_on(m.drives_list("my-game")).unwrap()[0].paused);
    assert!(activity(&m, "my-game", "alpha").drive_paused);
    assert_eq!(
        drain(&mut rx),
        [Event::DrivesChanged {
            project: "my-game".into()
        }]
    );

    block_on(m.drive(
        "my-game",
        "alpha",
        keitora_surfaces::drive::DriveAction::Release,
    ))
    .unwrap();
    assert!(block_on(m.drives_list("my-game")).unwrap().is_empty());
    let alpha = activity(&m, "my-game", "alpha");
    assert_eq!(
        (alpha.driven_by, alpha.pending_prompts, alpha.drive_paused),
        (None, 0, false)
    );
    assert!(activity(&m, "my-game", "bravo").drives.is_empty());
    let s = session(&m, "my-game", "alpha");
    assert!(s.driven_by.is_none() && !s.brokered);
    assert_eq!(
        drain(&mut rx),
        [
            Event::DrivesChanged {
                project: "my-game".into()
            },
            Event::SessionsChanged
        ]
    );
    assert_eq!(
        block_on(m.drive(
            "my-game",
            "alpha",
            keitora_surfaces::drive::DriveAction::Release
        )),
        Err(BackendError::Failed("@alpha isn't driven".into()))
    );
    assert_eq!(
        block_on(m.drive(
            "my-game",
            "alpha",
            keitora_surfaces::drive::DriveAction::Pause { paused: true }
        )),
        Err(BackendError::Failed("@alpha isn't driven".into()))
    );
}

#[test]
fn drive_take_over_hands_back_the_pending_prompts() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    assert_eq!(
        block_on(m.drive(
            "my-game",
            "alpha",
            keitora_surfaces::drive::DriveAction::TakeOver
        ))
        .unwrap(),
        2
    );
    let drives = block_on(m.drives_list("my-game")).unwrap();
    assert_eq!(drives.len(), 1, "the binding stays");
    assert!(drives[0].pending.is_empty());
    let alpha = activity(&m, "my-game", "alpha");
    assert!(alpha.driven_by.is_some());
    assert_eq!(alpha.pending_prompts, 0);
    assert!(!session(&m, "my-game", "alpha").brokered);
    assert_eq!(
        drain(&mut rx),
        [
            Event::DrivesChanged {
                project: "my-game".into()
            },
            Event::SessionsChanged
        ]
    );
    assert_eq!(
        block_on(m.drive(
            "my-game",
            "bravo",
            keitora_surfaces::drive::DriveAction::TakeOver
        ))
        .unwrap(),
        0
    );
}

#[test]
fn add_drive_binds_with_its_pending_prompts() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    m.add_drive("my-game", "charlie", "main", 2).unwrap();
    let drives = block_on(m.drives_list("my-game")).unwrap();
    let d = drives.iter().find(|d| d.driven == "main").unwrap();
    assert_eq!(d.driver, "charlie");
    assert_eq!(d.pending.len(), 2);
    assert!(d
        .pending
        .iter()
        .all(|p| p.kind == keitora_surfaces::PromptKind::Permission));
    assert_eq!(
        session(&m, "my-game", "main").driven_by.as_deref(),
        Some("charlie")
    );
    let events = drain(&mut rx);
    assert!(events.contains(&Event::DrivesChanged {
        project: "my-game".into()
    }));
    assert!(events.contains(&Event::SessionsChanged));
}

#[test]
fn a_drive_conflict_reads_as_the_store_words() {
    let (m, _) = mock("normal");
    m.add_drive("my-game", "charlie", "main", 0).unwrap();
    assert_eq!(
        m.add_drive("my-game", "alpha", "main", 0),
        Err(BackendError::Invalid(
            keitora_tasks::rules::already_driven_refusal("main", "charlie")
        ))
    );
}

#[test]
fn os_actions_are_only_recorded() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let before = snapshot(&m);
    block_on(m.open_worktree_folder("my-game", "alpha")).unwrap();
    block_on(m.open_worktree_shell("my-game", "bravo")).unwrap();
    block_on(m.reveal_project_root("proj")).unwrap();
    assert_eq!(snapshot(&m), before);
    assert!(drain(&mut rx).is_empty());
    let log: Vec<Action> = m.action_log().into_iter().map(|l| l.action).collect();
    assert_eq!(
        log,
        [
            Action::OpenWorktreeFolder {
                project: "my-game".into(),
                worktree: "alpha".into()
            },
            Action::OpenWorktreeShell {
                project: "my-game".into(),
                worktree: "bravo".into()
            },
            Action::RevealProjectRoot { key: "proj".into() },
        ]
    );
    m.clear_log();
    assert!(m.action_log().is_empty());
}

#[test]
fn the_log_records_calls_in_order_even_when_they_fail() {
    let (m, _) = mock("normal");
    let _ = block_on(m.set_active_project("nope"));
    let _ = block_on(m.daemon_restart());
    let _ = block_on(m.deps_restart_to_finish());
    let kinds: Vec<ActionKind> = m.action_log().iter().map(|l| l.action.kind()).collect();
    assert_eq!(
        kinds,
        [
            ActionKind::SetActiveProject,
            ActionKind::DaemonRestart,
            ActionKind::DepsRestartToFinish
        ]
    );
    assert!(m.action_log().iter().all(|l| !l.failed));
}

#[test]
fn restart_advice_is_told_only_while_connected_and_any_stop_clears_it() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    assert!(!block_on(m.daemon_status()).unwrap().restart_advised);
    m.set_restart_advised(true);
    let d = block_on(m.daemon_status()).unwrap();
    assert!(d.restart_advised && d.state == DaemonState::Connected);
    assert!(matches!(&drain(&mut rx)[..], [Event::DaemonStatus(d)] if d.restart_advised));
    // A user restart stops the server: nothing is left to apply.
    block_on(m.daemon_restart()).unwrap();
    assert!(!block_on(m.daemon_status()).unwrap().restart_advised);
    // Nor after a shutdown; and a stopped server is never told.
    m.tick();
    m.set_restart_advised(true);
    block_on(m.daemon_shutdown()).unwrap();
    assert!(!block_on(m.daemon_status()).unwrap().restart_advised);
    m.set_restart_advised(true);
    assert!(!block_on(m.daemon_status()).unwrap().restart_advised);
}

#[test]
fn daemon_restart_walks_through_recovery() {
    let (m, _) = mock("offline");
    let mut rx = m.subscribe();
    assert_eq!(
        block_on(m.daemon_status()).unwrap().state,
        DaemonState::Disconnected
    );
    assert!(block_on(m.daemon_list_sessions()).unwrap().is_empty());
    block_on(m.daemon_restart()).unwrap();
    let rec = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(rec.phase, RecoveryPhase::Restarting);
    let ev = drain(&mut rx);
    assert!(matches!(ev[0], Event::DaemonStatus(_)));
    assert!(matches!(&ev[1], Event::DaemonRecovery(r) if r.phase == RecoveryPhase::Restarting));

    m.tick();
    let d = block_on(m.daemon_status()).unwrap();
    assert_eq!(d.state, DaemonState::Connected);
    assert!(!d.restartable && d.pid.is_some());
    let rec = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(rec.phase, RecoveryPhase::Resuming);
    assert!(rec
        .queue
        .iter()
        .all(|q| q.state == RecoveryItemState::Resuming));
    drain(&mut rx);

    m.tick();
    let rec = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(rec.phase, RecoveryPhase::Healthy);
    assert_eq!((rec.resumed, rec.failed, rec.settled.len()), (2, 0, 2));
    assert!(rec.queue.is_empty());
    assert_eq!(session(&m, "proj", "main").state, SessionState::Idle);
    assert_eq!(block_on(m.daemon_status()).unwrap().session_count, 2);
    assert!(block_on(m.health_list()).unwrap().is_empty());
    let ev = drain(&mut rx);
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::HealthChanged(h) if h.is_empty())));
    assert!(ev.contains(&Event::SessionsChanged));
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::DaemonStats(s) if s.running)));
}

#[test]
fn restarting_a_connected_daemon_takes_its_sessions_down_and_back() {
    let (m, _) = mock("normal");
    let live = block_on(m.daemon_list_sessions()).unwrap().len();
    block_on(m.daemon_restart()).unwrap();
    assert_eq!(session(&m, "my-game", "main").state, SessionState::Offline);
    assert_eq!(block_on(m.daemon_recovery()).unwrap().total as usize, live);
    m.tick();
    m.tick();
    assert_eq!(block_on(m.daemon_list_sessions()).unwrap().len(), live);
}

#[test]
fn deps_restart_to_finish_settles_the_floor() {
    let (m, _) = mock("offline");
    let d = block_on(m.deps_restart_to_finish()).unwrap();
    assert_eq!((d.floor, d.run), (FloorState::Ok, DepsRunState::Idle));
    assert!(matches!(
        block_on(m.deps_restart_to_finish()),
        Err(BackendError::Invalid(_))
    ));
}

#[test]
fn every_subscriber_sees_every_event_and_dropped_ones_are_pruned() {
    let (m, _) = mock("normal");
    let mut a = m.subscribe();
    let b = m.subscribe();
    drop(b);
    m.tick();
    let got = drain(&mut a);
    assert!(!got.is_empty());
    assert_eq!(m.inner.subscribers.lock().unwrap().len(), 1);
}

#[test]
fn the_large_scenario_ticks() {
    let (m, _) = mock("large");
    assert_eq!(block_on(m.list_projects()).unwrap().len(), 12);
    for _ in 0..20 {
        m.tick();
    }
    assert_eq!(m.ticks(), 20);
}

#[test]
fn the_mock_is_usable_as_a_shared_trait_object() {
    let (m, _) = mock("normal");
    let b: Arc<dyn Projects> = Arc::new(m);
    let fut = b.list_projects();
    drop(b);
    assert_eq!(block_on(fut).unwrap().len(), 4);
}

#[test]
fn daemon_status_reads_are_counted() {
    let (m, _) = mock("offline");
    assert_eq!(m.daemon_status_reads(), 0);
    block_on(m.daemon_status()).unwrap();
    block_on(m.daemon_status()).unwrap();
    assert_eq!(m.daemon_status_reads(), 2);
}

#[test]
fn doctor_reads_are_counted() {
    let (m, _) = mock("normal");
    assert_eq!(m.doctor_reads(), 0);
    block_on(m.deps_doctor()).unwrap();
    assert_eq!(m.doctor_reads(), 1);
}

#[test]
fn the_mock_is_a_clock_that_follows_its_ticks() {
    use keitora_surfaces::clock::Clock;
    let m = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(m.clone());
    let before = clock.now_ms();
    assert_eq!(before, m.now_ms());
    m.tick();
    assert!(clock.now_ms() > before);
}

#[test]
fn stopping_all_sessions_takes_every_project_offline() {
    let (m, _) = mock("normal");
    assert!(block_on(m.daemon_status()).unwrap().session_count > 0);
    let mut rx = m.subscribe();
    block_on(m.stop_all_sessions()).unwrap();
    assert_eq!(block_on(m.daemon_status()).unwrap().session_count, 0);
    assert!(block_on(m.daemon_list_sessions()).unwrap().is_empty());
    assert!(block_on(m.sessions_list())
        .unwrap()
        .iter()
        .all(|s| s.state == SessionState::Offline));
    let ev = drain(&mut rx);
    assert!(ev.iter().any(|e| matches!(e, Event::SessionsChanged)));
    assert!(ev
        .iter()
        .any(|e| matches!(e, Event::DaemonStatus(d) if d.session_count == 0)));
    assert_eq!(
        m.action_log().last().map(|l| l.action.clone()),
        Some(Action::StopAllSessions)
    );
}

#[test]
fn a_failed_stop_leaves_the_sessions_running() {
    let (m, _) = mock("normal");
    let before = block_on(m.daemon_status()).unwrap().session_count;
    m.fail_next(ActionKind::StopAllSessions);
    assert!(block_on(m.stop_all_sessions()).is_err());
    assert_eq!(block_on(m.daemon_status()).unwrap().session_count, before);
}

// ── Diff ─────────────────────────────────────────────────────────────────────

mod diff {
    use super::*;
    use crate::mock_diff::{DiffRead, LARGE_FILES, LONG_FILE};
    use keitora_surfaces::diff::{Compare, DiffLineKind, DiffStatus};
    use std::task::Poll;

    #[test]
    fn the_summary_committed_and_file_reads_agree() {
        let (m, _) = mock("normal");
        let all = block_on(m.diff_summary("my-game", "alpha", true)).unwrap();
        let committed = block_on(m.diff_committed("my-game", "alpha", true)).unwrap();
        assert!(!all.is_empty());
        assert!(committed.iter().all(|r| all.contains(r)));
        assert!(committed.iter().all(|r| r.status != DiffStatus::Untracked));
        let row = all.iter().find(|r| !r.binary && r.added > 0).unwrap();
        let q = FileDiffQuery::for_row(row, true);
        let d = block_on(m.file_diff("my-game", "alpha", &q)).unwrap();
        let adds = d
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .filter(|l| l.kind == DiffLineKind::Add)
            .count() as u32;
        assert_eq!(adds, row.added);
        // Reads of the same set share one built diff.
        let again = block_on(m.file_diff("my-game", "alpha", &q)).unwrap();
        assert!(Arc::ptr_eq(&d, &again));
    }

    #[test]
    fn unknown_projects_and_worktrees_are_not_found() {
        let (m, _) = mock("normal");
        assert!(matches!(
            block_on(m.diff_summary("nope", "alpha", true)),
            Err(BackendError::NotFound(_))
        ));
        assert!(matches!(
            block_on(m.diff_base("my-game", "zulu")),
            Err(BackendError::NotFound(_))
        ));
    }

    #[test]
    fn diff_calls_take_the_registry_key() {
        // `proj` resolves to `proj-core`; the diff seam is keyed on the registry key.
        let (m, _) = mock("normal");
        assert!(block_on(m.diff_summary("proj", "alpha", true)).is_ok());
        assert!(block_on(m.diff_summary("proj-core", "alpha", true)).is_err());
    }

    #[test]
    fn setting_a_base_resolves_records_bumps_and_emits() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let before = block_on(m.diff_revision("my-game", "alpha")).unwrap();
        let auto = block_on(m.diff_base("my-game", "alpha")).unwrap();
        assert_eq!(
            (auto.ref_name.as_str(), auto.compare),
            ("origin/main", Compare::MergeBase)
        );
        let base = DiffBase::Ref {
            name: "develop".into(),
        };
        block_on(m.set_diff_base("my-game", "alpha", Some(base.clone()))).unwrap();
        let tip = block_on(m.diff_base("my-game", "alpha")).unwrap();
        assert_eq!(
            (tip.ref_name.as_str(), tip.compare),
            ("develop", Compare::Tip)
        );
        assert_ne!(
            block_on(m.diff_revision("my-game", "alpha")).unwrap(),
            before
        );
        assert!(drain(&mut rx).contains(&Event::DiffBaseChanged {
            key: "my-game".into()
        }));
        assert_eq!(
            m.action_log().last().unwrap().action,
            Action::SetDiffBase {
                key: "my-game".into(),
                worktree: "alpha".into(),
                base: Some(base)
            }
        );
        // Clearing goes back to the default.
        block_on(m.set_diff_base("my-game", "alpha", None)).unwrap();
        assert_eq!(block_on(m.diff_base("my-game", "alpha")).unwrap(), auto);
    }

    #[test]
    fn a_broken_base_reports_its_error_and_empties_the_diff() {
        let (m, _) = mock("normal");
        let base = DiffBase::Ref {
            name: "gone".into(),
        };
        block_on(m.set_diff_base("my-game", "alpha", Some(base))).unwrap();
        let info = block_on(m.diff_base("my-game", "alpha")).unwrap();
        assert_eq!(info.error.as_deref(), Some("base ref 'gone' not found"));
        assert!(block_on(m.diff_summary("my-game", "alpha", true))
            .unwrap()
            .is_empty());
        assert!(block_on(m.diff_committed("my-game", "alpha", true))
            .unwrap()
            .is_empty());
        block_on(m.set_diff_base("my-game", "main", Some(DiffBase::Upstream))).unwrap();
        assert_eq!(
            block_on(m.diff_base("my-game", "main"))
                .unwrap()
                .error
                .as_deref(),
            Some("no upstream is configured for this branch")
        );
    }

    #[test]
    fn set_diff_base_honours_fail_next() {
        let (m, _) = mock("normal");
        m.fail_next(ActionKind::SetDiffBase);
        assert!(block_on(m.set_diff_base("my-game", "alpha", Some(DiffBase::Upstream))).is_err());
        assert_eq!(
            block_on(m.diff_base("my-game", "alpha")).unwrap().ref_name,
            "origin/main"
        );
    }

    #[test]
    fn touching_a_worktree_moves_its_revision_and_its_set() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let rev = block_on(m.diff_revision("my-game", "alpha")).unwrap();
        let bravo = block_on(m.diff_revision("my-game", "bravo")).unwrap();
        let rows = block_on(m.diff_summary("my-game", "alpha", true)).unwrap();
        m.touch_diff("my-game", "alpha");
        assert_ne!(block_on(m.diff_revision("my-game", "alpha")).unwrap(), rev);
        assert!(drain(&mut rx).contains(&Event::WorktreesChanged));
        let moved = (0..6).any(|_| {
            let now = block_on(m.diff_summary("my-game", "alpha", true)).unwrap();
            m.touch_diff("my-game", "alpha");
            now != rows
        });
        assert!(moved, "an edit changes the change set");
        // Another worktree's revision didn't move.
        assert_eq!(
            block_on(m.diff_revision("my-game", "bravo")).unwrap(),
            bravo
        );
    }

    #[test]
    fn watch_guards_count_holders_and_release_on_drop() {
        let (m, _) = mock("normal");
        let a = m.diff_watch("my-game", "alpha");
        let b = m.diff_watch("my-game", "alpha");
        assert_eq!(m.diff_watchers("my-game", "alpha"), 2);
        drop(a);
        assert_eq!(m.diff_watchers("my-game", "alpha"), 1);
        drop(b);
        assert_eq!(m.diff_watchers("my-game", "alpha"), 0);
        // A guard outliving the backend releases into nothing.
        let late = m.diff_watch("my-game", "bravo");
        drop(m);
        drop(late);
    }

    #[test]
    fn held_reads_resolve_on_release_in_order() {
        let (m, _) = mock("normal");
        m.hold_diff_reads(DiffRead::Summary);
        let mut first = m.diff_summary("my-game", "alpha", true);
        let mut second = m.diff_summary("my-game", "alpha", false);
        let waker = futures::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(first.as_mut().poll(&mut cx).is_pending());
        // Other kinds aren't held.
        assert!(block_on(m.diff_committed("my-game", "alpha", true)).is_ok());
        m.release_diff_reads(DiffRead::Summary);
        let Poll::Ready(Ok(a)) = first.as_mut().poll(&mut cx) else {
            panic!("released")
        };
        let Poll::Ready(Ok(b)) = second.as_mut().poll(&mut cx) else {
            panic!("released")
        };
        assert!(
            b.len() > a.len(),
            "the whitespace file shows only in the second"
        );
        assert_eq!(m.diff_reads(DiffRead::Summary), 2);
        // No longer held.
        assert!(block_on(m.diff_summary("my-game", "alpha", true)).is_ok());
    }

    #[test]
    fn held_activity_reads_resolve_on_release_in_call_order() {
        let (m, _) = mock("normal");
        m.hold_activity_reads();
        let mut first = m.worktree_activity();
        // A tick moves the builds: the second read answers from the later state.
        m.tick();
        let mut second = m.worktree_activity();
        let waker = futures::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        assert_eq!(m.activity_reads(), 2);
        m.release_activity_reads();
        let Poll::Ready(Ok(a)) = first.as_mut().poll(&mut cx) else {
            panic!("released")
        };
        let Poll::Ready(Ok(b)) = second.as_mut().poll(&mut cx) else {
            panic!("released")
        };
        assert!(!a.is_empty());
        assert_ne!(a, b, "each read answers from the state at its call");
        // No longer held; an armed failure fails once.
        assert!(block_on(m.worktree_activity()).is_ok());
        m.fail_next_activity_read();
        assert!(block_on(m.worktree_activity()).is_err());
        assert!(block_on(m.worktree_activity()).is_ok());
        assert_eq!(m.activity_reads(), 5);
    }

    #[test]
    fn announcing_an_activity_change_reaches_subscribers() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        m.announce_activity_changed();
        assert!(drain(&mut rx)
            .iter()
            .any(|e| matches!(e, Event::ActivityChanged)));
    }

    #[test]
    fn an_armed_read_failure_fails_once() {
        let (m, _) = mock("normal");
        m.fail_next_diff_read(DiffRead::File);
        let q = FileDiffQuery {
            path: "x".into(),
            old_path: None,
            ignore_ws: true,
            untracked: false,
        };
        assert!(block_on(m.file_diff("my-game", "alpha", &q)).is_err());
        // A path the set doesn't have reads as no textual changes.
        let d = block_on(m.file_diff("my-game", "alpha", &q)).unwrap();
        assert!(d.hunks.is_empty() && !d.binary);
    }

    #[test]
    fn the_large_scenario_gives_proj_01_main_the_large_set() {
        let (m, _) = mock("large");
        let rows = block_on(m.diff_summary("proj-01", "main", true)).unwrap();
        assert_eq!(rows.len(), LARGE_FILES);
        assert!(rows.iter().any(|r| r.path == LONG_FILE));
        let small = block_on(m.diff_summary("proj-01", "alpha", true)).unwrap();
        assert!(small.len() < 30);
    }

    #[test]
    fn the_engine_wire_golden_reads_into_the_model_types() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Golden {
            file_diff: FileDiff,
            summary: Vec<DiffFileSummary>,
            base: DiffBaseInfo,
        }
        let g: Golden =
            serde_json::from_str(include_str!("../../fixtures/diff_wire.json")).unwrap();
        let lines = &g.file_diff.hunks[0].lines;
        assert_eq!(lines.len(), 5);
        let del = lines.iter().find(|l| l.kind == DiffLineKind::Del).unwrap();
        let add = lines.iter().find(|l| l.kind == DiffLineKind::Add).unwrap();
        assert_eq!((del.old_no, del.new_no), (Some(2), None));
        assert!(del.spans.is_some() && add.spans.is_some());
        // Spans count code points: the added line has a non-ASCII character.
        let covered: usize = add.spans.as_ref().unwrap().iter().map(|s| s.len).sum();
        assert_eq!(covered, add.text.chars().count());
        assert_eq!(g.summary[1].old_path.as_deref(), Some("docs/old.md"));
        assert_eq!(g.summary[1].status, DiffStatus::Renamed);
        assert_eq!(g.base.compare, Compare::Tip);
        assert!(g.base.error.is_some());
    }
}

// ── Onboarding and worktrees ─────────────────────────────────────────────────

use crate::folders::{EMPTY_PROJ, LEGACY_PROJ, NEW_PROJ, PLAIN_DIR};
use keitora_surfaces::WorktreeEntry;

fn names(m: &Demo, key: &str) -> Vec<String> {
    block_on(m.list_projects())
        .unwrap()
        .into_iter()
        .find(|p| p.name == key)
        .unwrap()
        .worktrees
}

#[test]
fn onboarding_a_repository_registers_and_activates_it() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let p = block_on(m.onboard_project(NEW_PROJ)).unwrap();
    assert_eq!(
        (p.name.as_str(), p.root.as_str(), p.active),
        ("new-proj", NEW_PROJ, true)
    );
    assert_eq!(p.worktrees, ["main"]);
    assert_eq!(keys(&m).last().map(String::as_str), Some("new-proj"));
    assert_eq!(
        block_on(m.current_project()).unwrap().unwrap().name,
        "new-proj"
    );
    let events = drain(&mut rx);
    assert!(
        matches!(events[0], Event::ProjectsReordered(_)),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ProjectChanged(Some(p)) if p.name == "new-proj")),
        "{events:?}"
    );
}

#[test]
fn onboarding_refuses_what_core_refuses() {
    let (m, _) = mock("normal");
    let before = keys(&m);
    let err = block_on(m.onboard_project("D:/repos/nowhere")).unwrap_err();
    assert_eq!(err.message(), "Path is not a directory: D:/repos/nowhere");
    let err = block_on(m.onboard_project(PLAIN_DIR)).unwrap_err();
    assert_eq!(
        err.message(),
        format!("Path is not a git repository (no .git): {PLAIN_DIR}")
    );
    assert_eq!(keys(&m), before);
}

#[test]
fn onboarding_a_registered_root_makes_it_active_again() {
    let (m, _) = mock("normal");
    let before = keys(&m);
    let p = block_on(m.onboard_project(r"D:\repos\proj\")).unwrap();
    assert_eq!((p.name.as_str(), p.active), ("proj", true));
    assert_eq!(keys(&m), before, "nothing new registered");
}

#[test]
fn a_legacy_config_is_offered_and_imported_once() {
    let (m, _) = mock("normal");
    assert_eq!(block_on(m.detect_legacy()).unwrap(), None);
    assert_eq!(block_on(m.migrate_legacy()).unwrap(), None);
    let found = format!("{LEGACY_PROJ}/shared/task-config.json");
    m.set_legacy(Some(&found));
    assert_eq!(block_on(m.detect_legacy()).unwrap(), Some(found));
    let p = block_on(m.migrate_legacy()).unwrap().unwrap();
    assert_eq!((p.name.as_str(), p.active), ("legacy-proj", true));
    assert_eq!(block_on(m.detect_legacy()).unwrap(), None);
}

#[test]
fn discovery_lists_a_repository_s_worktrees_flagging_the_tracked_ones() {
    let (m, _) = mock("normal");
    block_on(m.onboard_project(NEW_PROJ)).unwrap();
    let found = block_on(m.discover_worktrees(NEW_PROJ)).unwrap();
    let got: Vec<(&str, Option<&str>, &str, bool)> = found
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.branch.as_deref(),
                c.path.as_str(),
                c.already_tracked,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("main", Some("main"), NEW_PROJ, true),
            (
                "alpha",
                Some("feature/alpha"),
                "D:/repos/new-proj-wt/alpha",
                false
            ),
            (
                "bravo",
                Some("fix/bravo"),
                "D:/repos/new-proj-wt/bravo",
                false
            ),
        ]
    );
    assert!(block_on(m.discover_worktrees(EMPTY_PROJ))
        .unwrap()
        .is_empty());
    assert!(block_on(m.discover_worktrees(PLAIN_DIR)).is_err());
    // A registered project's own worktrees, all tracked.
    let mine = block_on(m.discover_worktrees("D:/repos/proj")).unwrap();
    assert_eq!(mine.len(), 4);
    assert!(mine.iter().all(|c| c.already_tracked));
}

#[test]
fn tracking_replaces_the_worktree_list_and_drops_the_sessions_that_left() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let entries = vec![
        WorktreeEntry {
            name: "main".into(),
            path: "D:/repos/proj".into(),
        },
        WorktreeEntry {
            name: "delta".into(),
            path: "D:/repos/proj-wt/delta".into(),
        },
    ];
    block_on(m.set_worktrees("proj", entries)).unwrap();
    assert_eq!(names(&m, "proj"), ["main", "delta"]);
    let sessions: Vec<String> = block_on(m.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.key == "proj")
        .unwrap()
        .sessions
        .into_iter()
        .map(|s| s.worktree)
        .collect();
    assert_eq!(sessions, ["main"]);
    let events = drain(&mut rx);
    assert!(events.contains(&Event::WorktreesChanged), "{events:?}");
    assert!(events.contains(&Event::SessionsChanged), "{events:?}");
    assert!(block_on(m.set_worktrees("nope", Vec::new())).is_err());
}

#[test]
fn creating_a_worktree_appends_it_by_the_task_store_s_rules() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    assert_eq!(
        block_on(m.create_worktree("proj", "delta")).unwrap(),
        "delta"
    );
    assert_eq!(names(&m, "proj").last().map(String::as_str), Some("delta"));
    assert_eq!(drain(&mut rx), [Event::WorktreesChanged]);
    for (bad, why) in [
        ("", "worktree name must not be empty"),
        ("   ", "worktree name must not be empty"),
        (
            "a/b",
            r#"invalid worktree name "a/b": must not contain '/', '\', '..', or start with '.'"#,
        ),
        ("alpha", "worktree \"alpha\" is already configured"),
    ] {
        let err = block_on(m.create_worktree("proj", bad)).unwrap_err();
        assert_eq!(err.message(), why, "{bad:?}");
    }
    assert!(drain(&mut rx).is_empty(), "a refusal changes nothing");
}

#[test]
fn the_project_setup_calls_are_logged_and_can_be_failed() {
    let (m, _) = mock("normal");
    for kind in [
        ActionKind::OnboardProject,
        ActionKind::DiscoverWorktrees,
        ActionKind::SetWorktrees,
        ActionKind::CreateWorktree,
        ActionKind::MigrateLegacy,
    ] {
        m.fail_next(kind);
    }
    assert!(block_on(m.onboard_project(NEW_PROJ)).is_err());
    assert!(block_on(m.discover_worktrees(NEW_PROJ)).is_err());
    assert!(block_on(m.set_worktrees("proj", Vec::new())).is_err());
    assert!(block_on(m.create_worktree("proj", "delta")).is_err());
    assert!(block_on(m.migrate_legacy()).is_err());
    let log: Vec<Action> = m.action_log().into_iter().map(|l| l.action).collect();
    assert_eq!(
        log,
        [
            Action::OnboardProject {
                path: NEW_PROJ.into()
            },
            Action::DiscoverWorktrees {
                root: NEW_PROJ.into()
            },
            Action::SetWorktrees {
                key: "proj".into(),
                entries: Vec::new()
            },
            Action::CreateWorktree {
                key: "proj".into(),
                name: "delta".into()
            },
            Action::MigrateLegacy,
        ]
    );
    // Nothing changed.
    assert!(!keys(&m).contains(&"new-proj".to_string()));
    assert_eq!(names(&m, "proj").len(), 4);
}

// ── Banners and overlays ─────────────────────────────────────────────────────
//
// Written against the Surfaces plus the Demo's hooks, so a contract suite can lift them
// for a real backend.

mod deps_and_agent_flows {
    use keitora_surfaces::agent_updates::{
        AgentSessionsEvent, AgentUpdateEntry, AgentUpdateState, StoppedSession,
    };
    use keitora_surfaces::{
        DepsProgressEvent, DepsStage, DepsTier, DoctorAction, DoctorStatus, UpgradePrompt,
        UpgradePromptKind, UpgradeRoute,
    };

    use super::*;

    fn logged(m: &Demo) -> Vec<Action> {
        m.action_log().into_iter().map(|l| l.action).collect()
    }

    fn deps_events(events: &[Event]) -> Vec<DepsStatus> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::DepsStatus(s) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    fn missing(m: &Demo) {
        m.set_deps(DepsStatus {
            herdr_installed: false,
            platform: Some("windows-x86_64".into()),
            ..DepsStatus::default()
        });
    }

    #[test]
    fn restart_to_finish_and_recheck_tell_the_snapshot() {
        let (m, _) = mock("offline");
        let mut rx = m.subscribe();
        let d = block_on(m.deps_restart_to_finish()).unwrap();
        assert_eq!(deps_events(&drain(&mut rx)), std::slice::from_ref(&d));
        let again = block_on(m.deps_recheck()).unwrap();
        assert_eq!(again, d);
        assert_eq!(deps_events(&drain(&mut rx)), [d]);
        assert_eq!(
            logged(&m),
            [Action::DepsRestartToFinish, Action::DepsRecheck]
        );
    }

    /// A fresh install reports Checking then Done, pins the managed herdr and tells the
    /// snapshot once.
    #[test]
    fn an_install_runs_to_the_end_and_pins_the_managed_herdr() {
        let (m, _) = mock("normal");
        missing(&m);
        let mut rx = m.subscribe();
        block_on(m.deps_install(None, false)).unwrap();
        let events = drain(&mut rx);
        let stages: Vec<DepsStage> = events
            .iter()
            .filter_map(|e| match e {
                Event::DepsProgress(DepsProgressEvent {
                    run_id: 1, stage, ..
                }) => Some(*stage),
                _ => None,
            })
            .collect();
        assert_eq!(stages, [DepsStage::Checking, DepsStage::Done]);
        let d = block_on(m.deps_status()).unwrap();
        assert_eq!(deps_events(&events), std::slice::from_ref(&d));
        assert!(d.herdr_installed);
        assert_eq!(d.floor, FloorState::Ok);
        assert_eq!(d.pinned_bin.as_deref(), Some(MOCK_MANAGED_HERDR));
        assert!(matches!(d.run, DepsRunState::Done { run_id: 1, .. }));
        assert_eq!(
            logged(&m),
            [Action::DepsInstall {
                tier: None,
                confirm_overwrite: false
            }]
        );
    }

    /// The refusals: the manual tier, an external install's own route, an
    /// unconfirmed overwrite; a refusal tells nothing.
    #[test]
    fn an_install_refuses_manual_external_and_an_unconfirmed_overwrite() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let invalid = |r: BackendResult<()>| matches!(r, Err(BackendError::Invalid(_)));
        assert!(invalid(block_on(
            m.deps_install(Some(DepsTier::Manual), false)
        )));
        m.set_deps(DepsStatus {
            route: Some(UpgradeRoute::External {
                instruction: "brew upgrade herdr".into(),
            }),
            ..block_on(m.deps_status()).unwrap()
        });
        assert_eq!(
            block_on(m.deps_install(None, false)),
            Err(BackendError::Invalid("brew upgrade herdr".into()))
        );
        m.set_deps(DepsStatus {
            route: None,
            overwrite_target: Some("/Users/me/.local/bin/herdr".into()),
            ..block_on(m.deps_status()).unwrap()
        });
        assert!(invalid(block_on(
            m.deps_install(Some(DepsTier::Script), false)
        )));
        assert!(drain(&mut rx).is_empty());
        block_on(m.deps_install(Some(DepsTier::Script), true)).unwrap();
        assert_eq!(block_on(m.deps_status()).unwrap().overwrite_target, None);
    }

    #[test]
    fn snooze_clears_a_soft_prompt_and_keeps_a_hard_one() {
        let (m, _) = mock("normal");
        let prompt = |hard| UpgradePrompt {
            kind: UpgradePromptKind::TooOld,
            found: "0.9.1".into(),
            hard,
        };
        let base = block_on(m.deps_status()).unwrap();
        m.set_deps(DepsStatus {
            prompt: Some(prompt(true)),
            ..base.clone()
        });
        let mut rx = m.subscribe();
        block_on(m.deps_snooze_upgrade()).unwrap();
        assert_eq!(
            block_on(m.deps_status()).unwrap().prompt,
            Some(prompt(true))
        );
        assert!(drain(&mut rx).is_empty());
        m.set_deps(DepsStatus {
            prompt: Some(prompt(false)),
            ..base
        });
        block_on(m.deps_snooze_upgrade()).unwrap();
        assert_eq!(block_on(m.deps_status()).unwrap().prompt, None);
        assert_eq!(deps_events(&drain(&mut rx)).len(), 1);
    }

    #[test]
    fn set_herdr_bin_pins_clears_and_refuses_a_blank_path() {
        let (m, _) = mock("normal");
        let d = block_on(m.deps_set_herdr_bin(Some("D:/scratch/herdr.exe".into()))).unwrap();
        assert_eq!(d.pinned_bin.as_deref(), Some("D:/scratch/herdr.exe"));
        assert_eq!(
            block_on(m.deps_set_herdr_bin(None)).unwrap().pinned_bin,
            None
        );
        assert!(matches!(
            block_on(m.deps_set_herdr_bin(Some("  ".into()))),
            Err(BackendError::Invalid(_))
        ));
    }

    /// herdr's row follows the snapshot, git is found, and each provider follows the
    /// availability (a missing Antigravity carries its install hint).
    #[test]
    fn the_doctor_rows_follow_the_world() {
        let (m, _) = mock("normal");
        let rows = block_on(m.deps_doctor()).unwrap();
        let tools: Vec<&str> = rows.iter().map(|r| r.tool.as_str()).collect();
        assert_eq!(tools, ["herdr", "git", "claude", "codex", "antigravity"]);
        assert_eq!(rows[0].status, DoctorStatus::Ok);
        assert_eq!(rows[0].floor, Some(HERDR_FLOOR.to_string()));
        missing(&m);
        let rows = block_on(m.deps_doctor()).unwrap();
        assert_eq!(
            (rows[0].status, rows[0].action),
            (DoctorStatus::Missing, Some(DoctorAction::Install))
        );
        m.set_deps(DepsStatus {
            herdr_installed: true,
            floor: FloorState::TooOld {
                found: "0.9.1".into(),
            },
            ..DepsStatus::default()
        });
        let rows = block_on(m.deps_doctor()).unwrap();
        assert_eq!(rows[0].version.as_deref(), Some("0.9.1"));
        assert_eq!(rows[0].action, Some(DoctorAction::Upgrade));
        let providers = block_on(m.available_providers()).unwrap();
        for r in &rows[2..] {
            let cli = keitora_surfaces::CLI_KINDS
                .into_iter()
                .find(|c| c.as_str() == r.tool)
                .unwrap();
            let found = *providers.get(cli);
            assert_eq!(r.status == DoctorStatus::Ok, found, "{}", r.tool);
            assert_eq!(
                r.hint.is_some(),
                !found && cli == CliKind::Antigravity,
                "{}",
                r.tool
            );
        }
        let details = block_on(m.deps_details()).unwrap();
        assert!(details.contains("herdr: TooOld 0.9.1"), "{details}");
        assert!(details.contains("git: Ok 2.43.0"), "{details}");
    }

    #[test]
    fn check_hours_are_kept_as_set() {
        let (m, _) = mock("normal");
        assert_eq!(m.agent_check_hours(), None);
        block_on(m.set_agent_update_check_hours(0)).unwrap();
        assert_eq!(m.agent_check_hours(), Some(0));
        block_on(m.set_agent_update_check_hours(24)).unwrap();
        assert_eq!(m.agent_check_hours(), Some(24));
        assert_eq!(
            logged(&m),
            [
                Action::SetAgentUpdateCheckHours { hours: 0 },
                Action::SetAgentUpdateCheckHours { hours: 24 }
            ]
        );
    }

    /// A run needs an update with a command; it marks the CLI running until closed.
    #[test]
    fn a_run_needs_a_command_and_close_ends_it() {
        let (m, _) = mock("normal");
        assert!(matches!(
            block_on(m.agent_update_run(CliKind::Codex)),
            Err(BackendError::Invalid(_))
        ));
        m.set_agent_update(AgentUpdateEntry {
            state: AgentUpdateState::Available {
                installed: "1.0.0".into(),
                latest: "1.1.0".into(),
                command: Some("npm i -g @example/codex".into()),
            },
            ..AgentUpdateEntry::unchecked(CliKind::Codex)
        });
        let plan = block_on(m.agent_update_run(CliKind::Codex)).unwrap();
        assert_eq!(plan.command, "npm i -g @example/codex");
        assert_eq!(
            block_on(m.agent_updates_status()).unwrap().running,
            Some(CliKind::Codex)
        );
        block_on(m.agent_update_close()).unwrap();
        block_on(m.agent_update_close()).unwrap();
        assert_eq!(block_on(m.agent_updates_status()).unwrap().running, None);
    }

    /// Stop tells the panes first, takes the CLI's live sessions offline and remembers
    /// them; restart then hands them back and tells the panes.
    #[test]
    fn stop_then_restart_round_trips_the_cli_sessions() {
        let (m, _) = mock("normal");
        let live = block_on(m.agent_update_live_sessions(CliKind::Claude)).unwrap();
        assert!(!live.is_empty());
        let mut rx = m.subscribe();
        let stopped = block_on(m.agent_update_stop(CliKind::Claude)).unwrap();
        assert_eq!(stopped, live);
        let events = drain(&mut rx);
        assert_eq!(
            events.first(),
            Some(&Event::AgentUpdateStop(AgentSessionsEvent {
                cli: CliKind::Claude,
                keys: live.clone()
            }))
        );
        assert!(events.contains(&Event::SessionsChanged));
        assert!(block_on(m.agent_update_live_sessions(CliKind::Claude))
            .unwrap()
            .is_empty());
        let snap = block_on(m.agent_updates_status()).unwrap();
        assert_eq!(
            snap.stopped,
            live.iter()
                .map(|k| StoppedSession {
                    session: k.clone(),
                    cli: CliKind::Claude
                })
                .collect::<Vec<_>>()
        );
        let back = block_on(m.agent_update_restart(CliKind::Claude)).unwrap();
        assert_eq!(back, live);
        assert!(
            drain(&mut rx).contains(&Event::AgentUpdateRestart(AgentSessionsEvent {
                cli: CliKind::Claude,
                keys: live
            }))
        );
    }
}

mod banners_and_overlays {
    use std::cell::Cell;

    use keitora_surfaces::agent_updates::{
        AgentUpdateEntry, AgentUpdateState, RunOutcome, StoppedSession, UpdateSession,
    };
    use keitora_surfaces::perf::{PerfRowKind, HISTORY_LEN};
    use keitora_surfaces::updates::{
        UpdatePhase, UpdateProgress, UpdateProgressEvent, UpdateStatus,
    };

    use super::*;
    use keitora_surfaces::{UpdateEvent, Updates};

    fn progress_events(events: &[UpdateEvent]) -> Vec<UpdateProgressEvent> {
        events
            .iter()
            .filter_map(|e| match e {
                UpdateEvent::Progress(p) => Some(*p),
                _ => None,
            })
            .collect()
    }

    fn perf_events(events: &[Event]) -> usize {
        events.iter().filter(|e| **e == Event::PerfSnapshot).count()
    }

    fn ready(m: &Demo) {
        m.set_update_phase(
            UpdatePhase::Ready,
            Some(UpdateProgress {
                downloaded: DOWNLOAD_TOTAL,
                total: Some(DOWNLOAD_TOTAL),
            }),
        );
    }

    fn phase(b: &dyn Updates) -> UpdatePhase {
        block_on(b.update_status()).unwrap().phase
    }

    fn logged(m: &Demo) -> Vec<Action> {
        m.action_log().into_iter().map(|l| l.action).collect()
    }

    fn session(project: &str, worktree: &str) -> UpdateSession {
        UpdateSession {
            project: project.into(),
            worktree: worktree.into(),
        }
    }

    fn available(cli: CliKind, installed: &str, latest: &str) -> AgentUpdateEntry {
        AgentUpdateEntry {
            state: AgentUpdateState::Available {
                installed: installed.into(),
                latest: latest.into(),
                command: Some("update".into()),
            },
            installed: Some(installed.into()),
            latest: Some(latest.into()),
            ..AgentUpdateEntry::unchecked(cli)
        }
    }

    // ── Updater ──────────────────────────────────────────────────────────────

    /// A download emits its start and four timed steps while Downloading, then parks in
    /// Ready and resolves; nothing is left on the timer.
    #[test]
    fn update_download_steps_progress_then_parks_ready() {
        let (m, timer) = mock("normal");
        m.set_update_available("0.6.0", "https://example.com/releases/0.6.0");
        let b: &dyn Updates = &m;
        let mut rx = m.subscribe_updates();
        let mut pool = LocalPool::new();
        let done = Rc::new(Cell::new(None));
        let fut = b.update_download();
        let d = done.clone();
        pool.spawner()
            .spawn_local(async move { d.set(Some(fut.await)) })
            .unwrap();
        pool.run_until_stalled();
        for _ in 0..DOWNLOAD_STEPS {
            assert_eq!(done.take(), None, "still downloading");
            timer.advance(DOWNLOAD_STEP);
            pool.run_until_stalled();
        }
        assert_eq!(done.take(), Some(Ok(())));
        let step = DOWNLOAD_TOTAL / DOWNLOAD_STEPS;
        let ev = |phase, downloaded| UpdateProgressEvent {
            phase,
            downloaded,
            total: Some(DOWNLOAD_TOTAL),
        };
        assert_eq!(
            progress_events(&keitora_surfaces::contract::drain(&mut rx)),
            [
                ev(UpdatePhase::Downloading, 0),
                ev(UpdatePhase::Downloading, step),
                ev(UpdatePhase::Downloading, 2 * step),
                ev(UpdatePhase::Downloading, 3 * step),
                ev(UpdatePhase::Downloading, DOWNLOAD_TOTAL),
                ev(UpdatePhase::Ready, DOWNLOAD_TOTAL),
            ]
        );
        assert_eq!(phase(b), UpdatePhase::Ready);
        assert_eq!(timer.pending(), 0);
        assert_eq!(logged(&m), [Action::UpdateDownload]);
    }

    /// A retry after a failed apply downloads nothing again.
    #[test]
    fn a_download_in_ready_is_a_no_op() {
        let (m, _) = mock("normal");
        ready(&m);
        let mut rx = m.subscribe_updates();
        assert_eq!(block_on(m.update_download()), Ok(()));
        assert!(keitora_surfaces::contract::drain(&mut rx).is_empty());
        assert_eq!(phase(&m), UpdatePhase::Ready);
    }

    #[test]
    fn apply_moves_to_applying() {
        let (m, _) = mock("normal");
        ready(&m);
        let mut rx = m.subscribe_updates();
        assert_eq!(block_on(m.update_apply()), Ok(()));
        assert_eq!(phase(&m), UpdatePhase::Applying);
        assert_eq!(
            progress_events(&keitora_surfaces::contract::drain(&mut rx)),
            [UpdateProgressEvent {
                phase: UpdatePhase::Applying,
                downloaded: DOWNLOAD_TOTAL,
                total: Some(DOWNLOAD_TOTAL),
            }]
        );
        assert_eq!(logged(&m), [Action::UpdateApply]);
    }

    /// An injected download failure changes nothing and says which action failed.
    #[test]
    fn a_failed_download_stays_idle() {
        let (m, _) = mock("normal");
        m.fail_next(ActionKind::UpdateDownload);
        let mut rx = m.subscribe_updates();
        let err = block_on(m.update_download()).unwrap_err();
        assert_eq!(err.message(), "injected failure: UpdateDownload");
        assert_eq!(phase(&m), UpdatePhase::Idle);
        assert!(keitora_surfaces::contract::drain(&mut rx).is_empty());
    }

    /// A cancelled download goes back to Idle and its future fails at its next step.
    #[test]
    fn a_cancelled_download_ends_idle_with_an_error() {
        let (m, timer) = mock("normal");
        m.set_update_available("0.6.0", "https://example.com/releases/0.6.0");
        let mut pool = LocalPool::new();
        let done = Rc::new(Cell::new(None));
        let fut = m.update_download();
        let d = done.clone();
        pool.spawner()
            .spawn_local(async move { d.set(Some(fut.await)) })
            .unwrap();
        pool.run_until_stalled();
        m.update_cancel();
        assert_eq!(phase(&m), UpdatePhase::Idle);
        timer.advance(DOWNLOAD_STEP);
        pool.run_until_stalled();
        assert_eq!(
            done.take(),
            Some(Err(BackendError::Invalid(
                "The download was cancelled.".into()
            )))
        );
        // Outside a download a cancel does nothing.
        ready(&m);
        m.update_cancel();
        assert_eq!(phase(&m), UpdatePhase::Ready);
    }

    #[test]
    fn an_abort_returns_an_apply_to_ready() {
        let (m, _) = mock("normal");
        ready(&m);
        m.update_abort();
        assert_eq!(phase(&m), UpdatePhase::Ready);
        block_on(m.update_apply()).unwrap();
        m.update_abort();
        assert_eq!(phase(&m), UpdatePhase::Ready);
    }

    #[test]
    fn a_failed_apply_stays_ready() {
        let (m, _) = mock("normal");
        ready(&m);
        m.fail_next(ActionKind::UpdateApply);
        let err = block_on(m.update_apply()).unwrap_err();
        assert_eq!(err.message(), "injected failure: UpdateApply");
        assert_eq!(phase(&m), UpdatePhase::Ready);
    }

    /// Nothing to download until a check found an update.
    #[test]
    fn a_download_without_an_update_is_refused() {
        let (m, _) = mock("normal");
        assert_eq!(
            block_on(m.update_download()),
            Err(BackendError::Invalid("No update is available.".into()))
        );
        assert_eq!(phase(&m), UpdatePhase::Idle);
    }

    /// The phase table's refusals, with the backend's messages.
    #[test]
    fn apply_before_download_is_refused() {
        let (m, _) = mock("normal");
        assert_eq!(
            block_on(m.update_apply()),
            Err(BackendError::Invalid(
                "The update hasn't been downloaded yet.".into()
            ))
        );
        m.set_update_phase(UpdatePhase::Downloading, None);
        assert_eq!(
            block_on(m.update_apply()),
            Err(BackendError::Invalid(
                "The update is still downloading.".into()
            ))
        );
        assert_eq!(
            block_on(m.update_download()),
            Err(BackendError::Invalid(
                "The update is already downloading.".into()
            ))
        );
        m.set_update_phase(UpdatePhase::Applying, None);
        for result in [block_on(m.update_download()), block_on(m.update_apply())] {
            assert_eq!(
                result,
                Err(BackendError::Invalid(
                    "The update is already being applied.".into()
                ))
            );
        }
    }

    #[test]
    fn update_status_seeds_the_current_state() {
        let (m, _) = mock("normal");
        let seed = block_on(m.update_status()).unwrap();
        assert_eq!(seed.status, UpdateStatus::Unchecked);
        assert_eq!(seed.phase, UpdatePhase::Idle);
        assert_eq!(seed.progress, None);
        assert_eq!(seed.current_version, MOCK_CURRENT_VERSION);
        let mut rx = m.subscribe_updates();
        m.set_update_available("0.6.0", "https://example.com/releases/0.6.0");
        let available = UpdateStatus::Available {
            version: "0.6.0".into(),
            notes: String::new(),
            release_url: "https://example.com/releases/0.6.0".into(),
            published_at: None,
        };
        assert_eq!(block_on(m.update_status()).unwrap().status, available);
        assert_eq!(
            keitora_surfaces::contract::drain(&mut rx),
            [UpdateEvent::Status(UpdateStatusEvent {
                status: available,
                manual: false
            })]
        );
    }

    #[test]
    fn update_check_emits_a_manual_status() {
        let (m, _) = mock("normal");
        m.set_update_status(UpdateStatus::UpToDate, false);
        let mut rx = m.subscribe_updates();
        assert_eq!(block_on(m.update_check()), Ok(UpdateStatus::UpToDate));
        assert_eq!(
            keitora_surfaces::contract::drain(&mut rx),
            [UpdateEvent::Status(UpdateStatusEvent {
                status: UpdateStatus::UpToDate,
                manual: true
            })]
        );
        assert_eq!(logged(&m), [Action::UpdateCheck]);
    }

    // ── Agent updates ────────────────────────────────────────────────────────

    /// Skipping the offered version marks it skipped and announces the snapshot; another
    /// version leaves the offer alone.
    #[test]
    fn skip_marks_the_version_skipped_and_emits() {
        let (m, _) = mock("normal");
        m.set_agent_update(available(CliKind::Claude, "2.0.9", "2.1.0"));
        let mut rx = m.subscribe();
        let s = block_on(m.agent_update_skip(CliKind::Claude, "2.0.0")).unwrap();
        assert!(matches!(
            s.agents[&CliKind::Claude].state,
            AgentUpdateState::Available { .. }
        ));
        let s = block_on(m.agent_update_skip(CliKind::Claude, "2.1.0")).unwrap();
        assert_eq!(
            s.agents[&CliKind::Claude].state,
            AgentUpdateState::Skipped {
                latest: "2.1.0".into()
            }
        );
        assert_eq!(block_on(m.agent_updates_status()).unwrap(), s);
        assert_eq!(drain(&mut rx).last(), Some(&Event::AgentUpdatesStatus(s)));
        assert_eq!(
            logged(&m).last(),
            Some(&Action::AgentUpdateSkip {
                cli: CliKind::Claude,
                version: "2.1.0".into()
            })
        );
    }

    /// The keys are the CLI's stopped sessions (taken off the list), then its live ones in
    /// every project by registry and fixture order, each once; no session changes.
    #[test]
    fn restart_returns_stopped_then_live_keys_across_projects_and_changes_nothing() {
        let (m, _) = mock("normal");
        let stopped = |p: &str, w: &str, cli| StoppedSession {
            session: session(p, w),
            cli,
        };
        m.set_agent_stopped(vec![
            stopped("my-game", "charlie", CliKind::Claude),
            stopped("shared-tools", "alpha", CliKind::Codex),
            stopped("proj-core", "alpha", CliKind::Claude),
        ]);
        let before = block_on(m.projects_overview()).unwrap();
        let keys = block_on(m.agent_update_restart(CliKind::Claude)).unwrap();
        assert_eq!(
            keys,
            [
                session("my-game", "charlie"),
                session("proj-core", "alpha"),
                session("my-game", "main"),
                session("my-game", "bravo"),
                session("shared-tools", "main"),
                session("proj-core", "main"),
            ]
        );
        assert_eq!(block_on(m.projects_overview()).unwrap(), before);
        assert_eq!(
            block_on(m.agent_updates_status()).unwrap().stopped,
            [stopped("shared-tools", "alpha", CliKind::Codex)]
        );
        assert_eq!(
            logged(&m),
            [Action::AgentUpdateRestart {
                cli: CliKind::Claude
            }]
        );
    }

    #[test]
    fn finish_agent_run_emits_the_run() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let outcome = RunOutcome::Updated {
            from: Some("2.0.9".into()),
            to: "2.1.0".into(),
        };
        m.finish_agent_run(CliKind::Claude, outcome.clone());
        let events = drain(&mut rx);
        assert_eq!(
            events[0],
            Event::AgentUpdateRun(keitora_surfaces::agent_updates::AgentRunEvent {
                cli: CliKind::Claude,
                outcome
            })
        );
        assert!(
            matches!(&events[1..], [Event::AgentUpdatesStatus(s)] if s.running.is_none()),
            "{events:?}"
        );
    }

    /// The default snapshot reports every provider up to date.
    #[test]
    fn agent_updates_start_up_to_date() {
        let (m, _) = mock("normal");
        let s = block_on(m.agent_updates_status()).unwrap();
        assert!(s
            .agents
            .values()
            .all(|e| e.state == AgentUpdateState::UpToDate
                && e.installed.as_deref() == Some("1.0.0")));
        assert!(s.checked_at.is_some());
        assert_eq!(block_on(m.agent_updates_check(true)).unwrap(), s);
        assert_eq!(logged(&m), [Action::AgentUpdatesCheck { force: true }]);
    }

    // ── Recovery ─────────────────────────────────────────────────────────────

    fn paused(queue: Vec<RecoveryQueueItem>) -> DaemonRecovery {
        DaemonRecovery {
            phase: RecoveryPhase::Paused,
            reason: Some("Recovery paused after repeated failures".into()),
            reason_code: Some("resume_failed".into()),
            total: queue.len() as u32,
            queue,
            can_resume_now: true,
            ..DaemonRecovery::healthy()
        }
    }

    /// Resume-now moves waiting items into Resuming and the tick's resume finishes them;
    /// with an empty queue it does nothing.
    #[test]
    fn resume_now_releases_the_queue_into_resuming_and_the_tick_finishes_it() {
        let (m, _) = mock("normal");
        block_on(m.recovery_resume_now()).unwrap();
        assert_eq!(
            block_on(m.daemon_recovery()).unwrap().phase,
            RecoveryPhase::Healthy
        );

        m.set_recovery(paused(vec![RecoveryQueueItem {
            project: "proj-core".into(),
            worktree: "alpha".into(),
            state: RecoveryItemState::Suspended,
        }]));
        let seq = block_on(m.daemon_recovery()).unwrap().seq;
        let mut rx = m.subscribe();
        block_on(m.recovery_resume_now()).unwrap();
        let r = block_on(m.daemon_recovery()).unwrap();
        assert_eq!(r.phase, RecoveryPhase::Resuming);
        assert_eq!(r.queue[0].state, RecoveryItemState::Resuming);
        assert!(!r.can_resume_now);
        assert_eq!(r.seq, seq + 1);
        assert_eq!(drain(&mut rx), [Event::DaemonRecovery(r)]);

        m.tick();
        let r = block_on(m.daemon_recovery()).unwrap();
        assert_eq!(r.phase, RecoveryPhase::Healthy);
        assert_eq!(r.resumed, 1);
        assert_eq!(
            logged(&m),
            [Action::RecoveryResumeNow, Action::RecoveryResumeNow]
        );
    }

    /// Resume-now from a waiting phase with nothing queued ends the episode (and says
    /// so), so the banner's button never looks dead.
    #[test]
    fn resume_now_with_an_empty_queue_ends_a_waiting_episode() {
        let (m, _) = mock("normal");
        m.set_recovery(DaemonRecovery {
            phase: RecoveryPhase::AwaitHeadroom,
            reason: Some("Waiting for memory headroom".into()),
            can_resume_now: true,
            ..DaemonRecovery::healthy()
        });
        let seq = block_on(m.daemon_recovery()).unwrap().seq;
        let mut rx = m.subscribe();
        block_on(m.recovery_resume_now()).unwrap();
        let r = block_on(m.daemon_recovery()).unwrap();
        assert_eq!(r.phase, RecoveryPhase::Healthy);
        assert!(!r.can_resume_now);
        assert_eq!(r.reason, None);
        assert_eq!(r.seq, seq + 1);
        assert_eq!(drain(&mut rx), [Event::DaemonRecovery(r)]);
    }

    /// The hook reaches the phases the tick leaves alone, and each set moves `seq` on.
    #[test]
    fn set_recovery_reaches_paused_and_await_headroom_and_the_tick_leaves_them() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        m.set_recovery(paused(Vec::new()));
        m.tick();
        let r = block_on(m.daemon_recovery()).unwrap();
        assert_eq!(r.phase, RecoveryPhase::Paused);
        assert_eq!(r.seq, 1);
        m.set_recovery(DaemonRecovery {
            phase: RecoveryPhase::AwaitHeadroom,
            reason: Some("Waiting for memory headroom".into()),
            can_resume_now: true,
            ..DaemonRecovery::healthy()
        });
        m.tick();
        let r = block_on(m.daemon_recovery()).unwrap();
        assert_eq!(r.phase, RecoveryPhase::AwaitHeadroom);
        assert_eq!(r.seq, 2);
        let recoveries = drain(&mut rx)
            .into_iter()
            .filter(|e| matches!(e, Event::DaemonRecovery(_)))
            .count();
        assert_eq!(recoveries, 2, "only the two sets announce a recovery");
    }

    // ── Perf sampler ─────────────────────────────────────────────────────────

    /// The script driver, spawned on a local pool over the manual timer.
    struct Driver {
        pool: LocalPool,
        timer: ManualTimer,
    }

    impl Driver {
        fn spawn(m: &Demo, timer: &ManualTimer) -> Self {
            let mut pool = LocalPool::new();
            pool.spawner()
                .spawn_local(m.scripts(Arc::new(timer.clone())))
                .unwrap();
            pool.run_until_stalled();
            Driver {
                pool,
                timer: timer.clone(),
            }
        }

        /// Take a perf lease, and let the driver wake for it.
        fn watch(&mut self, m: &Demo) -> PerfLease {
            let lease = m.perf_watch();
            self.pool.run_until_stalled();
            lease
        }

        /// Advance the clock `n` script steps, one at a time.
        fn steps(&mut self, n: u32) {
            for _ in 0..n {
                self.timer.advance(SCRIPT_STEP);
                self.pool.run_until_stalled();
            }
        }
    }

    #[test]
    fn no_samples_without_a_lease() {
        let (m, timer) = mock("normal");
        let mut rx = m.subscribe();
        let mut d = Driver::spawn(&m, &timer);
        assert_eq!(timer.pending(), 0, "an idle driver arms no timer");
        m.step_scripts(100);
        d.steps(4);
        assert_eq!(block_on(m.perf_snapshot()).unwrap(), None);
        assert_eq!(perf_events(&drain(&mut rx)), 0);
        assert!(!m.scripts_active());
    }

    /// Through the driver: the first sample lands 1 s after the watch, then every 2 s.
    #[test]
    fn first_sample_after_one_second_then_every_two() {
        let (m, timer) = mock("normal");
        let mut rx = m.subscribe();
        let mut d = Driver::spawn(&m, &timer);
        let _lease = d.watch(&m);
        assert!(m.scripts_active());
        d.steps(PERF_FIRST_SAMPLE_STEPS as u32 - 1);
        assert_eq!(perf_events(&drain(&mut rx)), 0);
        assert_eq!(block_on(m.perf_snapshot()).unwrap(), None);
        d.steps(1);
        assert_eq!(perf_events(&drain(&mut rx)), 1);
        let first = block_on(m.perf_snapshot()).unwrap().unwrap();
        d.steps(PERF_SAMPLE_STEPS as u32 - 1);
        assert_eq!(perf_events(&drain(&mut rx)), 0);
        d.steps(1);
        assert_eq!(perf_events(&drain(&mut rx)), 1);
        assert_ne!(block_on(m.perf_snapshot()).unwrap().unwrap(), first);
        assert_eq!(timer.now(), SCRIPT_STEP * 12);
    }

    #[test]
    fn a_perf_watch_starts_sampling_and_tells() {
        let (m, _) = mock("normal");
        let mut rx = m.subscribe();
        let lease = m.perf_watch();
        assert!(m.perf_active());
        // Held, it samples on and on: no lease lapses.
        m.step_scripts(PERF_FIRST_SAMPLE_STEPS as u32 + 100 * PERF_SAMPLE_STEPS as u32);
        assert!(m.scripts_active());
        assert_eq!(perf_events(&drain(&mut rx)), 101);
        assert!(block_on(m.perf_snapshot()).unwrap().is_some());
        assert_eq!(logged(&m), [Action::PerfWatch]);
        drop(lease);
    }

    /// The last drop stops at once and forgets the snapshot and the histories.
    #[test]
    fn dropping_the_last_watch_stops_sampling_and_clears_the_snapshot() {
        let (m, _) = mock("normal");
        let lease = m.perf_watch();
        m.step_scripts(PERF_FIRST_SAMPLE_STEPS as u32 + PERF_SAMPLE_STEPS as u32);
        assert_eq!(
            block_on(m.perf_snapshot()).unwrap().unwrap().rows[0]
                .history
                .cpu
                .len(),
            2
        );
        drop(lease);
        assert!(!m.scripts_active());
        assert_eq!(block_on(m.perf_snapshot()).unwrap(), None);
        let again = m.perf_watch();
        m.step_scripts(PERF_FIRST_SAMPLE_STEPS as u32);
        let fresh = block_on(m.perf_snapshot()).unwrap().unwrap();
        assert!(fresh.rows.iter().all(|r| r.history.cpu.len() == 1));
        assert_eq!(
            logged(&m),
            [Action::PerfWatch, Action::PerfRelease, Action::PerfWatch]
        );
        drop(again);
    }

    #[test]
    fn a_second_watch_keeps_sampling_until_both_drop() {
        let (m, _) = mock("normal");
        let first = m.perf_watch();
        let second = m.perf_watch();
        m.step_scripts(PERF_FIRST_SAMPLE_STEPS as u32);
        drop(first);
        assert!(m.scripts_active());
        m.step_scripts(PERF_SAMPLE_STEPS as u32);
        assert_eq!(
            block_on(m.perf_snapshot()).unwrap().unwrap().rows[0]
                .history
                .cpu
                .len(),
            2,
            "still sampling"
        );
        drop(second);
        assert!(!m.scripts_active());
        assert_eq!(block_on(m.perf_snapshot()).unwrap(), None);
    }

    /// After the last drop the driver goes back to waiting on its channel with no timer
    /// armed, and the next watch wakes it.
    #[test]
    fn the_driver_idles_after_the_last_drop() {
        let (m, timer) = mock("normal");
        let mut d = Driver::spawn(&m, &timer);
        let lease = d.watch(&m);
        assert_eq!(
            timer.pending(),
            1,
            "the driver steps on the timer while active"
        );
        drop(lease);
        d.steps(1);
        assert!(!m.scripts_active());
        assert_eq!(timer.pending(), 0, "no timer left once idle");
        let _again = d.watch(&m);
        assert_eq!(timer.pending(), 1, "a new lease wakes the driver");
    }

    /// One row per live session under its project's resolved name, a summing project row
    /// per project, the pinned rows last; the generator is deterministic.
    #[test]
    fn rows_follow_the_sessions_with_resolved_project_names() {
        let sample = || {
            let (m, _) = mock("normal");
            let _lease = m.perf_watch();
            m.step_scripts(PERF_FIRST_SAMPLE_STEPS as u32);
            block_on(m.perf_snapshot()).unwrap().unwrap()
        };
        let snap = sample();
        let keys: Vec<&str> = snap.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "project:my-game",
                "worktree:my-game/main",
                "worktree:my-game/alpha",
                "worktree:my-game/bravo",
                "project:shared-tools",
                "worktree:shared-tools/main",
                "worktree:shared-tools/alpha",
                "project:proj-core",
                "worktree:proj-core/main",
                "worktree:proj-core/alpha",
                "worktree:proj-core/bravo",
                "keitora",
                "herdr",
                "other",
            ]
        );
        let row = |k: &str| snap.rows.iter().find(|r| r.key == k).unwrap();
        let wt = row("worktree:proj-core/alpha");
        assert_eq!(wt.project.as_deref(), Some("proj-core"));
        assert_eq!(wt.worktree.as_deref(), Some("alpha"));
        for r in snap.rows.iter().filter(|r| r.kind == PerfRowKind::Worktree) {
            assert!((0.5..=20.0).contains(&r.cpu_percent), "{}", r.key);
            assert_eq!(r.proc_count as usize, r.top_procs.len());
            assert_eq!(
                r.top_procs.iter().map(|p| p.mem_bytes).sum::<u64>(),
                r.mem_bytes,
                "processes sum to their row"
            );
        }
        let project = row("project:my-game");
        assert_eq!(
            project.mem_bytes,
            ["main", "alpha", "bravo"]
                .iter()
                .map(|w| row(&format!("worktree:my-game/{w}")).mem_bytes)
                .sum::<u64>()
        );
        assert!(project.top_procs.is_empty());
        assert!(row("worktree:my-game/main").top_procs[1].inferred);
        assert_eq!(row("worktree:my-game/main").inferred_count, 1);
        assert!(row("worktree:my-game/bravo").resolving);
        assert!(!row("worktree:proj-core/bravo").resolving);
        let other: Vec<&str> = row("other")
            .top_procs
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(other, ["system", "browser", "indexer"]);
        assert_eq!(snap.machine.mem_total, 32 * 1024 * 1024 * 1024);
        assert_eq!(sample(), snap, "the same world samples the same rows");
    }

    /// Histories keep the newest `HISTORY_LEN` samples.
    #[test]
    fn history_keeps_150_samples() {
        let (m, _) = mock("normal");
        let _lease = m.perf_watch();
        m.perf_sample_now(HISTORY_LEN + 10);
        let snap = block_on(m.perf_snapshot()).unwrap().unwrap();
        for r in &snap.rows {
            assert_eq!(r.history.cpu.len(), HISTORY_LEN, "{}", r.key);
            assert_eq!(r.history.mem.len(), HISTORY_LEN, "{}", r.key);
            assert_eq!(r.history.cpu.last(), Some(&r.cpu_percent));
        }
    }
}

#[test]
fn a_hook_for_a_worktree_the_project_does_not_configure_is_refused() {
    let world = keitora_surfaces::World::standard();
    let m = Demo::new(
        crate::Scenario::from_world(&world),
        Arc::new(ManualTimer::new()),
    );
    let err = m
        .set_session("proj", "ghost", SessionState::Busy)
        .unwrap_err();
    assert!(matches!(err, BackendError::Invalid(_)), "{err:?}");
    m.set_session("proj", "charlie", SessionState::Busy)
        .unwrap();
}

// ── Resume notices and crash recovery ───────────────────────────────────────

/// The `ResumeNotice`s among `events`, as `(project, worktree, outcome, fell_back)`.
fn notices(events: &[Event]) -> Vec<(String, String, ResumeOutcome, bool)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ResumeNotice {
                project,
                worktree,
                outcome,
                fell_back,
            } => Some((project.clone(), worktree.clone(), *outcome, *fell_back)),
            _ => None,
        })
        .collect()
}

fn resumed(project: &str, worktree: &str) -> (String, String, ResumeOutcome, bool) {
    (
        project.to_string(),
        worktree.to_string(),
        ResumeOutcome::Resumed,
        false,
    )
}

fn actions(m: &Demo) -> Vec<Action> {
    m.action_log().into_iter().map(|l| l.action).collect()
}

/// A worktree's first launch starts its conversation: a plain Fresh start says nothing.
#[test]
fn a_first_launch_emits_no_resume_notice() {
    let (m, _) = mock("normal");
    assert_eq!(m.conversation("proj-core", "alpha"), None);
    let mut rx = m.subscribe();
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    assert!(notices(&drain(&mut rx)).is_empty());
    assert!(m.conversation("proj-core", "alpha").is_some());
}

/// A restart after a launch resumes the launch's conversation, and says so after the
/// launch's own events.
#[test]
fn a_restart_after_a_launch_resumes_its_conversation() {
    let (m, _) = mock("normal");
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    let conv = m.conversation("proj-core", "alpha");
    let mut rx = m.subscribe();
    block_on(m.session_restart("proj-core", "alpha", false)).unwrap();
    let ev = drain(&mut rx);
    assert_eq!(notices(&ev), [resumed("proj-core", "alpha")]);
    let n = ev.len();
    assert!(matches!(ev[n - 1], Event::ResumeNotice { .. }), "{ev:?}");
    assert_eq!(
        ev[n - 3..n - 1],
        [Event::SessionsChanged, Event::WorktreesChanged]
    );
    assert_eq!(m.conversation("proj-core", "alpha"), conv);
}

/// A fresh restart replaces the conversation without a notice; the next restart resumes
/// the new one.
#[test]
fn a_fresh_restart_replaces_the_conversation_and_the_next_restart_resumes_it() {
    let (m, _) = mock("normal");
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    let old = m.conversation("proj-core", "alpha").unwrap();
    let mut rx = m.subscribe();
    block_on(m.session_restart("proj-core", "alpha", true)).unwrap();
    assert!(notices(&drain(&mut rx)).is_empty());
    let new = m.conversation("proj-core", "alpha").unwrap();
    assert_ne!(new, old);
    block_on(m.session_restart("proj-core", "alpha", false)).unwrap();
    assert_eq!(notices(&drain(&mut rx)), [resumed("proj-core", "alpha")]);
    assert_eq!(m.conversation("proj-core", "alpha"), Some(new));
}

/// Terminate keeps the conversation: a later launch resumes it.
#[test]
fn a_launch_after_terminate_resumes_the_conversation() {
    let (m, _) = mock("normal");
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    let conv = m.conversation("proj-core", "alpha");
    block_on(m.session_terminate("proj-core", "alpha")).unwrap();
    assert_eq!(m.conversation("proj-core", "alpha"), conv);
    let mut rx = m.subscribe();
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    assert_eq!(notices(&drain(&mut rx)), [resumed("proj-core", "alpha")]);
}

/// The phases of the `DaemonRecovery` events among `events`, in order.
fn phases(events: &[Event]) -> Vec<RecoveryPhase> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::DaemonRecovery(r) => Some(r.phase),
            _ => None,
        })
        .collect()
}

/// A crash takes the server down, and ticks walk it back up and resume every session it
/// ran; the ones with a conversation say they resumed.
#[test]
fn a_crash_walks_down_restarting_resuming_healthy_and_settles_the_sessions() {
    let (m, _) = mock("normal");
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    let live = block_on(m.daemon_list_sessions()).unwrap().len();
    let mut rx = m.subscribe();
    m.crash_server(false);
    assert_eq!(
        block_on(m.daemon_status()).unwrap().state,
        DaemonState::Disconnected
    );
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::Down);
    assert_eq!(r.queue.len(), live);
    assert_eq!(
        session(&m, "proj-core", "alpha").state,
        SessionState::Offline
    );
    for _ in 0..3 {
        m.tick();
    }
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::Healthy);
    assert_eq!(
        (r.resumed as usize, r.failed, r.settled.len()),
        (live, 0, live)
    );
    assert!(r.queue.is_empty());
    assert_eq!(
        block_on(m.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    assert_eq!(session(&m, "proj-core", "alpha").state, SessionState::Idle);
    let ev = drain(&mut rx);
    assert_eq!(
        phases(&ev),
        [
            RecoveryPhase::Down,
            RecoveryPhase::Restarting,
            RecoveryPhase::Resuming,
            RecoveryPhase::Healthy
        ]
    );
    assert_eq!(notices(&ev), [resumed("proj-core", "alpha")]);
    let last = ev.iter().rposition(|e| matches!(e, Event::SessionsChanged));
    let notice = ev
        .iter()
        .position(|e| matches!(e, Event::ResumeNotice { .. }));
    assert!(
        notice > last,
        "the notice follows the sessions change: {ev:?}"
    );
}

/// A starved crash waits for memory: no tick moves it on, resume-now does.
#[test]
fn a_starved_crash_waits_until_resume_now() {
    let (m, _) = mock("normal");
    let live = block_on(m.daemon_list_sessions()).unwrap().len();
    m.crash_server(true);
    for _ in 0..5 {
        m.tick();
    }
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::AwaitHeadroom);
    assert!(r.can_resume_now);
    assert!(r.queue.iter().all(|q| q.state == RecoveryItemState::Queued));
    assert_eq!(r.queue.len(), live);
    block_on(m.recovery_resume_now()).unwrap();
    m.tick();
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::Healthy);
    assert_eq!(r.resumed as usize, live);
    assert!(!r.can_resume_now);
    assert_eq!(
        block_on(m.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
}

/// Focus resumes only the focused session; the rest keep waiting.
#[test]
fn recovery_focus_resumes_only_the_focused_session() {
    let (m, _) = mock("normal");
    m.crash_server(true);
    m.tick();
    let mut rx = m.subscribe();
    block_on(m.recovery_focus("proj-core", "bravo")).unwrap();
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::Resuming);
    assert_eq!(
        (r.queue[0].worktree.as_str(), r.queue[0].state),
        ("bravo", RecoveryItemState::Resuming)
    );
    assert!(r.queue[1..]
        .iter()
        .all(|q| q.state == RecoveryItemState::Queued));
    assert_eq!(drain(&mut rx), [Event::DaemonRecovery(r.clone())]);
    let waiting = r.queue.len() - 1;

    m.tick();
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::AwaitHeadroom);
    assert!(r.can_resume_now);
    assert_eq!(r.resumed, 1);
    assert_eq!(r.settled.len(), 1);
    assert_eq!(
        (
            r.settled[0].project.as_str(),
            r.settled[0].worktree.as_str()
        ),
        ("proj-core", "bravo")
    );
    assert_eq!(r.queue.len(), waiting);
    assert!(r.queue.iter().all(|q| q.state == RecoveryItemState::Queued));
    assert_eq!(session(&m, "proj-core", "bravo").state, SessionState::Idle);
    assert_eq!(
        session(&m, "proj-core", "main").state,
        SessionState::Offline
    );

    // An unknown key, or one already settled, changes nothing.
    block_on(m.recovery_focus("proj-core", "nope")).unwrap();
    block_on(m.recovery_focus("proj-core", "bravo")).unwrap();
    assert_eq!(block_on(m.daemon_recovery()).unwrap(), r);
    let focus = |w: &str| Action::RecoveryFocus {
        project: "proj-core".into(),
        worktree: w.into(),
    };
    assert_eq!(actions(&m), [focus("bravo"), focus("nope"), focus("bravo")]);
}

/// Start fresh resumes a waiting session as a new conversation (no notice); a second one
/// finds nothing to do.
#[test]
fn recovery_start_fresh_replaces_the_conversation_once() {
    let (m, _) = mock("normal");
    block_on(m.session_launch("proj-core", "alpha", false)).unwrap();
    let old = m.conversation("proj-core", "alpha").unwrap();
    m.crash_server(true);
    m.tick();
    let mut rx = m.subscribe();
    assert!(block_on(m.recovery_start_fresh("proj-core", "alpha")).unwrap());
    let r = block_on(m.daemon_recovery()).unwrap();
    assert_eq!(r.phase, RecoveryPhase::Resuming);
    assert_eq!(
        (r.queue[0].worktree.as_str(), r.queue[0].state),
        ("alpha", RecoveryItemState::Resuming)
    );
    m.tick();
    assert!(notices(&drain(&mut rx)).is_empty());
    let new = m.conversation("proj-core", "alpha").unwrap();
    assert_ne!(new, old);
    assert_eq!(session(&m, "proj-core", "alpha").state, SessionState::Idle);
    assert!(!block_on(m.recovery_start_fresh("proj-core", "alpha")).unwrap());
    assert!(!block_on(m.recovery_start_fresh("proj-core", "nope")).unwrap());
    assert_eq!(m.conversation("proj-core", "alpha"), Some(new));
    assert!(actions(&m).contains(&Action::RecoveryStartFresh {
        project: "proj-core".into(),
        worktree: "alpha".into()
    }));
}
