//! The Sessions contract: the lanes' sessions, the server and its crash recovery, the
//! hooks, and the transfer, handoff and drive flows.

use super::*;

/// The active project's sessions, and every project's overview rows, are the world's
/// hook-written sessions.
pub fn sessions_follow_the_world(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let active = block_on(s.keitora.sessions.sessions_list()).unwrap();
    assert_eq!(session_rows(&active), world_session_rows(&world, "proj"));
    for o in block_on(s.keitora.projects.projects_overview()).unwrap() {
        assert_eq!(
            session_rows(&o.sessions),
            world_session_rows(&world, &o.key),
            "{}",
            o.key
        );
    }
}

/// A session is marked stale exactly when no herdr server is connected to confirm it.
pub fn stale_iff_no_server(make: Make) {
    let s = make(&World::standard());
    let connected =
        block_on(s.keitora.sessions.daemon_status()).unwrap().state == DaemonState::Connected;
    let mut rows = block_on(s.keitora.sessions.sessions_list()).unwrap();
    for o in block_on(s.keitora.projects.projects_overview()).unwrap() {
        rows.extend(o.sessions);
    }
    assert!(!rows.is_empty());
    for r in rows {
        assert_eq!(r.stale, !connected, "{}/{}", r.project, r.worktree);
    }
}

/// Each available worktree of every project shows its branch and workflow stage; a
/// missing worktree shows nothing.
pub fn activity_follows_the_world(make: Make) {
    let world = World::standard();
    let s = make(&world);
    let mut got: Vec<(String, String, Option<String>, Option<String>)> =
        block_on(s.keitora.sessions.worktree_activity())
            .unwrap()
            .into_iter()
            .map(|a| (a.project, a.worktree, a.branch, a.workflow.map(|w| w.stage)))
            .collect();
    got.sort();
    let mut want: Vec<(String, String, Option<String>, Option<String>)> = world
        .projects
        .iter()
        .flat_map(|p| {
            let world = &world;
            p.worktrees
                .iter()
                .filter(|w| w.status == WorktreeStatus::Available)
                .map(move |w| {
                    (
                        p.resolved_name.clone(),
                        w.name.clone(),
                        Some(World::branch_of(p, &w.name)),
                        world.stage_of(&p.key, &w.name).map(str::to_string),
                    )
                })
        })
        .collect();
    want.sort();
    assert_eq!(got, want);
}

/// Without a herdr server nothing confirms a session, so a lane works only while a
/// build runs.
pub fn working_iff_build_without_a_server(make: Make) {
    let s = make(&World::standard().without_server());
    assert_ne!(
        block_on(s.keitora.sessions.daemon_status()).unwrap().state,
        DaemonState::Connected
    );
    for a in block_on(s.keitora.sessions.worktree_activity()).unwrap() {
        let building = a
            .build
            .as_ref()
            .is_some_and(|b| b.state == crate::BuildState::Running);
        assert_eq!(a.working, building, "{}/{}", a.project, a.worktree);
    }
}

/// Without a herdr server recovery is healthy, resuming does nothing, and the server
/// can't be restarted.
pub fn recovery_is_quiet_without_a_server(make: Make) {
    let s = make(&World::standard().without_server());
    let b = &s.keitora;
    let recovery = block_on(b.sessions.daemon_recovery()).unwrap();
    assert_eq!(recovery.phase, crate::RecoveryPhase::Healthy);
    assert!(recovery.queue.is_empty());
    assert!(matches!(
        block_on(b.sessions.daemon_restart()),
        Err(BackendError::Unavailable(_))
    ));
    block_on(b.sessions.recovery_resume_now()).unwrap();
}

/// The herdr server's status and stats agree, and without a connected server there is
/// nothing to restart and no session for the quit prompt to stop.
pub fn daemon_status_is_well_formed(make: Make) {
    let s = make(&World::standard());
    let info = block_on(s.keitora.sessions.daemon_status()).unwrap();
    let stats = block_on(s.keitora.sessions.daemon_stats()).unwrap();
    let connected = info.state == DaemonState::Connected;
    assert_eq!(stats.running, connected);
    if !connected {
        assert_eq!(info.session_count, 0);
        assert!(!info.restartable);
    }
}

/// Launch, terminate and restart follow the mock: a launch runs the session (idle,
/// confirmed, a new generation each time), terminate takes it offline and marks the
/// worktree terminated, a restart of a terminated session is refused, and a launch clears
/// the mark. Without a server of the backend's own, every one is `Unavailable`.
pub fn launch_terminate_restart_follow_the_mock(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let (p, w) = ("proj-core", "alpha");
    if !connected(b) {
        assert!(unavailable(block_on(
            b.sessions.session_launch(p, w, false)
        )));
        assert!(unavailable(block_on(
            b.sessions.session_restart(p, w, false)
        )));
        assert!(unavailable(block_on(b.sessions.session_terminate(p, w))));
        return;
    }
    let mut rx = b.subscribe();
    let idle = |b: &Keitora| {
        let r = session_row(b, w).expect("a row for the launched session");
        assert_eq!(r.state, SessionState::Idle);
        assert!(!r.stale);
    };
    let g1 = block_on(b.sessions.session_launch(p, w, false)).unwrap();
    idle(b);
    assert!(!terminated(b, w));
    let hints = block_on(b.sessions.daemon_list_sessions()).unwrap();
    assert!(
        hints
            .iter()
            .any(|h| h.project == p && h.worktree == w && h.gen == g1),
        "{hints:?}"
    );
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::SessionsChanged)));

    block_on(b.sessions.session_terminate(p, w)).unwrap();
    assert_eq!(session_row(b, w).unwrap().state, SessionState::Offline);
    assert!(terminated(b, w));
    assert!(matches!(
        block_on(b.sessions.session_restart(p, w, false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(terminated(b, w), "a refused restart changes nothing");

    let g2 = block_on(b.sessions.session_launch(p, w, false)).unwrap();
    assert!(g2 > g1);
    idle(b);
    assert!(!terminated(b, w));
    let g3 = block_on(b.sessions.session_restart(p, w, true)).unwrap();
    assert!(g3 > g2);
    idle(b);

    assert!(matches!(
        block_on(b.sessions.session_launch(p, "nope", false)),
        Err(BackendError::NotFound(_))
    ));
    assert!(matches!(
        block_on(b.sessions.session_launch("nope", w, false)),
        Err(BackendError::NotFound(_))
    ));
    assert!(matches!(
        block_on(b.sessions.session_launch(p, "charlie", false)),
        Err(BackendError::Invalid(_))
    ));
}

/// A restart after a launch resumes the launch's conversation, and says so once.
pub fn a_restart_resumes_the_launch_conversation(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let (p, w) = (RESUME_PROJECT, RESUME_FIRST);
    let mut rx = b.subscribe();
    block_on(b.sessions.session_launch(p, w, false)).unwrap();
    drain(&mut rx);
    block_on(b.sessions.session_restart(p, w, false)).unwrap();
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
}

/// A fresh restart starts a new conversation without a notice, and the next restart
/// resumes it.
pub fn fresh_starts_a_new_conversation_and_the_next_restart_resumes_it(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let (p, w) = (RESUME_PROJECT, RESUME_FIRST);
    let mut rx = b.subscribe();
    block_on(b.sessions.session_launch(p, w, false)).unwrap();
    drain(&mut rx);
    block_on(b.sessions.session_restart(p, w, true)).unwrap();
    assert!(
        notices(&drain(&mut rx)).is_empty(),
        "a plain fresh start says nothing"
    );
    block_on(b.sessions.session_restart(p, w, false)).unwrap();
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
}

/// A crash recovers only the sessions that were running: a terminated one stays offline
/// and terminated, and nothing says it resumed.
pub fn a_terminated_session_is_not_resumed_by_recovery(make: Make) {
    let s = make(&recovery_world());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let Some(crash) = &s.crash_server else { return };
    let p = RESUME_PROJECT;
    block_on(b.sessions.session_launch(p, RESUME_FIRST, false)).unwrap();
    block_on(b.sessions.session_launch(p, RESUME_SECOND, false)).unwrap();
    block_on(b.sessions.session_terminate(p, RESUME_SECOND)).unwrap();
    let mut rx = b.subscribe();
    crash(false);
    let r = until_recovery(&s, healthy);
    assert_eq!(r.resumed, 1, "{r:?}");
    let settled: Vec<(&str, &str)> = r
        .settled
        .iter()
        .map(|x| (x.project.as_str(), x.worktree.as_str()))
        .collect();
    assert_eq!(settled, [(p, RESUME_FIRST)]);
    assert!(!noticed_worktrees(&drain(&mut rx)).contains(&RESUME_SECOND.to_string()));
    assert_eq!(
        session_row(b, RESUME_SECOND).map(|r| r.state),
        Some(SessionState::Offline)
    );
    assert!(terminated(b, RESUME_SECOND));
}

/// A server crash is recovered: recovery walks down, restarting, resuming and healthy,
/// resumes both running sessions (each says so), and its last event is its snapshot.
pub fn a_server_crash_is_recovered_and_its_sessions_resumed(make: Make) {
    let s = make(&recovery_world());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let Some(crash) = &s.crash_server else { return };
    let p = RESUME_PROJECT;
    block_on(b.sessions.session_launch(p, RESUME_FIRST, false)).unwrap();
    block_on(b.sessions.session_launch(p, RESUME_SECOND, false)).unwrap();
    let mut rx = b.subscribe();
    crash(false);
    let r = until_recovery(&s, healthy);
    let events = drain(&mut rx);
    let recoveries: Vec<&DaemonRecovery> = events
        .iter()
        .filter_map(|e| match e {
            Event::DaemonRecovery(r) => Some(r),
            _ => None,
        })
        .collect();
    let phases: Vec<RecoveryPhase> = recoveries.iter().map(|r| r.phase).collect();
    assert!(
        in_order(
            &phases,
            &[
                RecoveryPhase::Down,
                RecoveryPhase::Restarting,
                RecoveryPhase::Resuming,
                RecoveryPhase::Healthy
            ]
        ),
        "{phases:?}"
    );
    assert_eq!((r.resumed, r.failed), (2, 0), "{r:?}");
    assert!(r.queue.is_empty());
    assert_eq!(recoveries.last().copied(), Some(&r));
    assert_eq!(
        notices(&events),
        [
            (ResumeOutcome::Resumed, false),
            (ResumeOutcome::Resumed, false)
        ]
    );
}

/// A crash that waits for memory holds until the user says resume now.
pub fn resume_now_ends_a_memory_wait(make: Make) {
    let s = make(&recovery_world());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let Some(crash) = &s.crash_server else { return };
    block_on(
        b.sessions
            .session_launch(RESUME_PROJECT, RESUME_FIRST, false),
    )
    .unwrap();
    crash(true);
    until_recovery(&s, waiting_for_memory);
    block_on(b.sessions.recovery_resume_now()).unwrap();
    let r = until_recovery(&s, healthy);
    assert_eq!(r.resumed, 1, "{r:?}");
}

/// Focusing a waiting session's pane resumes it first; the others keep waiting.
pub fn recovery_focus_resumes_a_queued_session_first(make: Make) {
    let s = make(&recovery_world());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let Some(crash) = &s.crash_server else { return };
    let p = RESUME_PROJECT;
    block_on(b.sessions.session_launch(p, RESUME_FIRST, false)).unwrap();
    block_on(b.sessions.session_launch(p, RESUME_SECOND, false)).unwrap();
    crash(true);
    until_recovery(&s, |r| waiting_with(r, RESUME_SECOND));
    block_on(b.sessions.recovery_focus(p, RESUME_SECOND)).unwrap();
    let r = until_recovery(&s, |r| {
        r.settled
            .iter()
            .any(|x| x.project == p && x.worktree == RESUME_SECOND)
    });
    // Still waiting its turn (queued, or parked until memory frees up), not resumed.
    let first = r
        .queue
        .iter()
        .find(|q| q.project == p && q.worktree == RESUME_FIRST);
    assert!(
        matches!(
            first.map(|q| q.state),
            Some(RecoveryItemState::Queued | RecoveryItemState::Suspended)
        ),
        "{r:?}"
    );
    assert!(
        !r.settled
            .iter()
            .any(|x| x.project == p && x.worktree == RESUME_FIRST),
        "{r:?}"
    );
    block_on(b.sessions.recovery_resume_now()).unwrap();
    until_recovery(&s, healthy);
}

/// Start fresh resumes a waiting session as a new conversation (without a notice); the
/// next restart resumes that one, and a second start fresh finds nothing to do.
pub fn recovery_start_fresh_resumes_it_fresh(make: Make) {
    let s = make(&recovery_world());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let Some(crash) = &s.crash_server else { return };
    let (p, w) = (RESUME_PROJECT, RESUME_FIRST);
    block_on(b.sessions.session_launch(p, w, false)).unwrap();
    crash(true);
    until_recovery(&s, |r| waiting_with(r, w));
    let mut rx = b.subscribe();
    assert!(block_on(b.sessions.recovery_start_fresh(p, w)).unwrap());
    until_recovery(&s, healthy);
    assert!(
        notices(&drain(&mut rx)).is_empty(),
        "a plain fresh start says nothing"
    );
    block_on(b.sessions.session_restart(p, w, false)).unwrap();
    assert_eq!(notices(&drain(&mut rx)), [(ResumeOutcome::Resumed, false)]);
    assert!(!block_on(b.sessions.recovery_start_fresh(p, w)).unwrap());
}

/// Stop-all takes every session the backend runs offline: nothing is left for the quit
/// prompt to count. Without a server of the backend's own it is `Unavailable` or a no-op.
pub fn stop_all_takes_every_session_offline(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if !connected(b) {
        let r = block_on(b.sessions.stop_all_sessions());
        assert!(r.is_ok() || unavailable(r));
        assert!(block_on(b.sessions.daemon_list_sessions())
            .unwrap()
            .is_empty());
        return;
    }
    block_on(b.sessions.session_launch("proj-core", "alpha", false)).unwrap();
    block_on(b.sessions.session_launch("shared-tools", "bravo", false)).unwrap();
    let mut rx = b.subscribe();
    block_on(b.sessions.stop_all_sessions()).unwrap();
    assert!(drain(&mut rx)
        .iter()
        .any(|e| matches!(e, Event::SessionsChanged)));
    assert!(block_on(b.sessions.daemon_list_sessions())
        .unwrap()
        .is_empty());
    assert_eq!(
        block_on(b.sessions.daemon_status()).unwrap().session_count,
        0
    );
    assert_eq!(
        session_row(b, "alpha").unwrap().state,
        SessionState::Offline
    );
    let bravo = block_on(b.projects.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.resolved_name == "shared-tools")
        .and_then(|o| o.sessions.into_iter().find(|r| r.worktree == "bravo"));
    assert_eq!(bravo.unwrap().state, SessionState::Offline);
    // Stopped, not terminated: a restart is allowed.
    assert!(!terminated(b, "alpha"));
    block_on(b.sessions.session_restart("proj-core", "alpha", false)).unwrap();
}

/// Daemon shutdown stops the backend's own server, or is refused when it has none: never
/// another's. Once down, nothing runs, every session action is `Unavailable`, and a second
/// shutdown is refused.
pub fn daemon_shutdown_stops_only_its_own_server(make: Make) {
    for world in [World::standard(), World::standard().without_server()] {
        let s = make(&world);
        let b = &s.keitora;
        if !connected(b) {
            assert!(unavailable(block_on(b.sessions.daemon_shutdown())));
            continue;
        }
        let mut rx = b.subscribe();
        block_on(b.sessions.daemon_shutdown()).unwrap();
        let ev = drain(&mut rx);
        // A status that no longer reads connected: a poll's read-out of the running server
        // doesn't count.
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::DaemonStatus(d) if d.state != DaemonState::Connected)),
            "{ev:?}"
        );
        let info = block_on(b.sessions.daemon_status()).unwrap();
        assert_ne!(info.state, DaemonState::Connected);
        assert_eq!(info.session_count, 0);
        assert!(!block_on(b.sessions.daemon_stats()).unwrap().running);
        assert!(block_on(b.sessions.daemon_list_sessions())
            .unwrap()
            .is_empty());
        for r in block_on(b.sessions.sessions_list()).unwrap() {
            assert!(
                r.state == SessionState::Offline || r.stale,
                "{}/{} still reads live",
                r.project,
                r.worktree
            );
        }
        assert!(unavailable(block_on(b.sessions.session_launch(
            "proj-core",
            "alpha",
            false
        ))));
        assert!(unavailable(block_on(b.sessions.daemon_shutdown())));
    }
}

/// A hook writing a session tells the rail once, by the next tick, and the session reads
/// back as written; a tick with nothing new tells nothing.
pub fn a_hook_change_tells_sessions_changed(make: Make) {
    let s = make(&World::standard());
    (s.tick)(); // the baseline
    let mut rx = s.keitora.subscribe();
    (s.set_hook)("proj", "alpha", SessionState::Waiting);
    (s.tick)();
    let told = |ev: &[Event]| {
        ev.iter()
            .filter(|e| matches!(e, Event::SessionsChanged))
            .count()
    };
    let ev = drain(&mut rx);
    assert_eq!(told(&ev), 1, "{ev:?}");
    let alpha = block_on(s.keitora.sessions.sessions_list())
        .unwrap()
        .into_iter()
        .find(|r| r.worktree == "alpha")
        .unwrap();
    assert_eq!(alpha.state, SessionState::Waiting);
    (s.tick)();
    let ev = drain(&mut rx);
    assert_eq!(told(&ev), 0, "{ev:?}");
}

/// A hook writing a session of a project that isn't the active one reaches the overview
/// (what background attention reads) by the next tick, and tells the rail.
pub fn a_background_hook_change_reaches_the_overview(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    (s.tick)(); // the baseline
    let mut rx = b.subscribe();
    for state in [SessionState::Busy, SessionState::Waiting] {
        (s.set_hook)("shared-tools", "shared-tools", state);
        (s.tick)();
        assert!(
            drain(&mut rx)
                .iter()
                .any(|e| matches!(e, Event::SessionsChanged)),
            "{state:?} told nothing"
        );
        let r = overview_row(b, "shared-tools", "shared-tools").expect("a row");
        assert_eq!(r.state, state);
    }
}

/// A session launched in a project that isn't the active one reads idle with its agent
/// starting, then as its agent's hook writes it: busy, then waiting.
pub fn a_launched_background_lane_shows_its_agent_s_hook_state(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let (key, w) = ("shared-tools", "shared-tools");
    block_on(b.sessions.session_launch(key, w, false)).unwrap();
    let r = overview_row(b, key, w).expect("the launched lane's row");
    assert_eq!(lane(&r), STARTING);
    assert!(!r.stale);
    (s.tick)();
    for state in [SessionState::Busy, SessionState::Waiting] {
        (s.set_hook)(key, w, state);
        (s.tick)();
        let r = overview_row(b, key, w).unwrap();
        let want = (state, Some(AgentPresence::Present));
        assert_eq!(lane(&r), want, "after the hook wrote {state:?}");
        assert!(!r.stale);
    }
}

/// A launch or a restart starts a new agent: the last one's prompt or turn is not its own.
pub fn a_relaunch_forgets_the_last_agent_s_prompt(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if !connected(b) {
        return;
    }
    let (p, w) = ("proj-core", "alpha");
    // The world's hook left `alpha` busy.
    let read = |b: &Keitora| lane(&session_row(b, w).unwrap());
    block_on(b.sessions.session_launch(p, w, false)).unwrap();
    assert_eq!(read(b), STARTING);
    (s.set_hook)("proj", w, SessionState::Waiting);
    (s.tick)();
    assert_eq!(
        read(b),
        (SessionState::Waiting, Some(AgentPresence::Present))
    );
    block_on(b.sessions.session_restart(p, w, false)).unwrap();
    assert_eq!(
        read(b),
        STARTING,
        "the restart's agent hasn't asked anything"
    );
}

/// The active project's sessions read the same in the overview and the session list,
/// including a lane launched there.
pub fn the_overview_and_sessions_list_agree_on_the_active_project(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    if connected(b) {
        block_on(b.sessions.session_launch("other-proj", "other-proj", false)).unwrap();
    }
    block_on(b.projects.set_active_project("other-proj")).unwrap();
    let shape = |rows: Vec<WorktreeSession>| {
        let mut v: Vec<_> = rows
            .into_iter()
            .map(|r| (r.worktree, r.state, r.agent, r.stale))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    let overview = block_on(b.projects.projects_overview())
        .unwrap()
        .into_iter()
        .find(|o| o.key == "other-proj")
        .unwrap()
        .sessions;
    let listed = block_on(b.sessions.sessions_list()).unwrap();
    assert_eq!(shape(overview), shape(listed));
}

/// A drive swap answer for a request nothing waits for is refused as no longer waiting, and
/// an app may say it confirms swaps at any time.
pub fn a_swap_report_nothing_waits_for_is_unavailable(make: Make) {
    use crate::drive::SwapReport;
    let s = make(&World::standard());
    let b = &s.keitora;
    block_on(b.sessions.drive_swaps_confirmed_here()).unwrap();
    for report in [
        SwapReport::Accepted,
        SwapReport::Applied("done".into()),
        SwapReport::Refused("no".into()),
    ] {
        let e = block_on(b.sessions.drive_swap_report("proj", 4242, report.clone())).unwrap_err();
        assert!(
            matches!(&e, BackendError::Unavailable(m) if m == crate::SWAP_NOT_WAITING),
            "{report:?}: {e:?}"
        );
    }
}

/// Claude to Codex walks its phases in order and resolves with the imported thread; the
/// worktree runs Codex after.
pub fn a_transfer_walks_its_phases_then_imports(make: Make) {
    let s = make(&World::standard());
    let mut rx = s.keitora.subscribe();
    let out = import(&s);
    assert_eq!(
        out,
        TransferOutcome::Imported {
            thread_id: s.codex.thread_id.clone()
        }
    );
    let seen = phases(&drain(&mut rx));
    use TransferPhase::{Importing, Persisting, Preflight};
    assert!(
        subsequence(&seen, &[Preflight, Importing, Persisting]),
        "{seen:?}"
    );
    assert_eq!(cli_of(&s.keitora, MAIN), CliKind::Codex);
}

/// A cancel during the import resolves `Cancelled` and persists nothing: the worktree
/// stays on Claude, and takes a new transfer at once.
pub fn a_cancel_mid_import_cancels_and_persists_nothing(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let p = resolved(b);
    let fut = b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Codex,
        crate::transfer::TransferMode::Transfer,
        None,
    );
    (s.run_until)(Until::Phase(TransferPhase::Importing));
    block_on(b.sessions.cancel_transfer(&p, MAIN)).unwrap();
    (s.run_until)(Until::Settled);
    let out = block_on(fut).unwrap();
    (s.codex.release)();
    assert_eq!(out, TransferOutcome::Cancelled);
    assert_eq!(cli_of(b, MAIN), CliKind::Claude);
    let again = b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Antigravity,
        crate::transfer::TransferMode::Switch,
        None,
    );
    assert!(matches!(
        finish(&s, again, false),
        TransferOutcome::Switched { .. }
    ));
}

/// Once the import persisted, a cancel changes nothing: it still imports.
pub fn a_cancel_after_the_persist_is_a_no_op(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let p = resolved(b);
    let fut = b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Codex,
        crate::transfer::TransferMode::Transfer,
        None,
    );
    if s.codex.hold_at_importing {
        (s.run_until)(Until::Phase(TransferPhase::Importing));
        (s.codex.release)();
    }
    (s.run_until)(Until::Phase(TransferPhase::Persisting));
    block_on(b.sessions.cancel_transfer(&p, MAIN)).unwrap();
    (s.run_until)(Until::Settled);
    assert!(matches!(
        block_on(fut).unwrap(),
        TransferOutcome::Imported { .. }
    ));
    assert_eq!(cli_of(b, MAIN), CliKind::Codex);
}

/// After a transfer persisted, the worktree takes no other transfer or switch until the
/// app says it settled (its restart is done); then it does.
pub fn a_second_transfer_is_refused_until_it_settles(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let p = resolved(b);
    assert!(matches!(import(&s), TransferOutcome::Imported { .. }));
    let refused = block_on(b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Claude,
        crate::transfer::TransferMode::Transfer,
        None,
    ))
    .unwrap_err();
    assert!(matches!(refused, BackendError::Failed(_)), "{refused:?}");
    assert_eq!(refused.message(), TRANSFER_IN_PROGRESS);
    let refused = block_on(b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Claude,
        crate::transfer::TransferMode::Switch,
        None,
    ))
    .unwrap_err();
    assert_eq!(refused.message(), TRANSFER_IN_PROGRESS);
    block_on(b.sessions.transfer_settled(&p, MAIN)).unwrap();
    let fut = b.sessions.transfer(
        &p,
        MAIN,
        CliKind::Claude,
        crate::transfer::TransferMode::Transfer,
        None,
    );
    assert_eq!(finish(&s, fut, false), TransferOutcome::Done);
}

/// Codex to Claude resolves `Done`, the worktree runs Claude, and the handoff summary is
/// typed into its session once.
pub fn codex_to_claude_is_done_and_inject_types_once(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert_eq!(hand_back(&s), TransferOutcome::Done);
    assert_eq!(cli_of(b, MAIN), CliKind::Claude);
    let p = resolved(b);
    assert!(block_on(b.sessions.inject_handoff_summary(&p, MAIN)).unwrap());
    assert_eq!((s.panes.handoffs)(), 1);
}

/// With no handoff pending, nothing is typed.
pub fn inject_with_no_handoff_is_false(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert!(!block_on(b.sessions.inject_handoff_summary(&resolved(b), MAIN)).unwrap());
    assert_eq!((s.panes.handoffs)(), 0);
}

/// A handoff is typed once: a second inject has nothing left to type.
pub fn inject_twice_is_true_then_false(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert_eq!(hand_back(&s), TransferOutcome::Done);
    let p = resolved(b);
    assert!(block_on(b.sessions.inject_handoff_summary(&p, MAIN)).unwrap());
    assert!(!block_on(b.sessions.inject_handoff_summary(&p, MAIN)).unwrap());
    assert_eq!((s.panes.handoffs)(), 1);
}

/// A handoff not typed yet outlives the transfer's settle and is typed later.
pub fn a_handoff_that_is_never_injected_stays_injectable(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert_eq!(hand_back(&s), TransferOutcome::Done);
    let p = resolved(b);
    block_on(b.sessions.transfer_settled(&p, MAIN)).unwrap();
    assert_eq!((s.panes.handoffs)(), 0);
    assert!(block_on(b.sessions.inject_handoff_summary(&p, MAIN)).unwrap());
    assert_eq!((s.panes.handoffs)(), 1);
}

/// A switch resolves `Switched` from the old CLI to the new, which the worktree runs after.
/// (Claude and Codex transfer; a switch goes to another provider.)
pub fn a_switch_ends_switched(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let fut = b.sessions.transfer(
        &resolved(b),
        MAIN,
        CliKind::Antigravity,
        crate::transfer::TransferMode::Switch,
        None,
    );
    assert_eq!(
        finish(&s, fut, false),
        TransferOutcome::Switched {
            from: CliKind::Claude,
            to: CliKind::Antigravity
        }
    );
    assert_eq!(cli_of(b, MAIN), CliKind::Antigravity);
}

/// The transfer preview of the main worktree names the world's live Claude transcript (its
/// file, the first line the user typed, a path ending in that file, when it was written)
/// and is only a read: no transfer progress, nothing moved.
pub fn a_transfer_preview_names_the_live_claude_transcript(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let p = resolved(b);
    let mut rx = b.subscribe();
    let preview = block_on(b.sessions.transfer_preview(&p, MAIN)).unwrap();
    assert_eq!(preview.filename, crate::MAIN_TRANSCRIPT_FILE);
    assert_eq!(preview.first_user_line, crate::MAIN_TRANSCRIPT_FIRST_LINE);
    let path = preview.path.replace('\\', "/");
    assert!(
        path.ends_with(&format!("/{}", crate::MAIN_TRANSCRIPT_FILE)),
        "{path}"
    );
    assert!(preview.mtime.contains('T'), "{}", preview.mtime);
    assert_eq!(cli_of(b, MAIN), CliKind::Claude);
    let told = drain(&mut rx);
    assert!(
        !told
            .iter()
            .any(|e| matches!(e, Event::TransferProgress(_) | Event::WorktreesChanged)),
        "{told:?}"
    );
}

/// A worktree that runs Codex (once imported) has no Claude transcript to preview: refused
/// as invalid. A project nobody registered is not found.
pub fn a_transfer_preview_refuses_a_codex_worktree(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert!(matches!(import(&s), TransferOutcome::Imported { .. }));
    let e = block_on(b.sessions.transfer_preview(&resolved(b), MAIN)).unwrap_err();
    assert!(matches!(e, BackendError::Invalid(_)), "{e:?}");
    not_found(
        "an unknown project",
        block_on(b.sessions.transfer_preview("nope", MAIN)),
    );
}

/// A worktree no transfer ran on has no diagnostics to copy.
pub fn transfer_diagnostics_are_none_without_a_trail(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    assert_eq!(
        block_on(b.sessions.transfer_diagnostics(&resolved(b), MAIN)).unwrap(),
        None
    );
}

/// The banner reads the binding: its driver, its driven worktree, not paused, and each
/// pending prompt.
pub fn drives_list_has_the_binding_and_its_prompts(make: Make) {
    let s = make(&World::standard());
    let p = seeded(&s, 2);
    let drives = block_on(s.keitora.sessions.drives_list(&p)).unwrap();
    assert_eq!(drives.len(), 1, "{drives:?}");
    let d = &drives[0];
    assert_eq!((d.driver.as_str(), d.driven.as_str()), (MAIN, DRIVEN));
    assert!(!d.paused);
    assert_eq!(d.pending.len(), 2);
}

/// Taking over hands the pending prompts to the human (their count) and keeps the binding.
pub fn take_over_keeps_the_binding_and_counts_the_pending(make: Make) {
    let s = make(&World::standard());
    let p = seeded(&s, 3);
    assert_eq!(
        block_on(
            s.keitora
                .sessions
                .drive(&p, DRIVEN, crate::drive::DriveAction::TakeOver)
        )
        .unwrap(),
        3
    );
    let drives = block_on(s.keitora.sessions.drives_list(&p)).unwrap();
    assert_eq!(drives.len(), 1, "the binding stays: {drives:?}");
    assert!(drives[0].pending.is_empty());
}

/// Nothing drives the worktree: nothing to take over.
pub fn take_over_of_an_undriven_worktree_is_zero(make: Make) {
    let s = make(&World::standard());
    let p = resolved(&s.keitora);
    assert_eq!(
        block_on(
            s.keitora
                .sessions
                .drive(&p, DRIVEN, crate::drive::DriveAction::TakeOver)
        )
        .unwrap(),
        0
    );
}

/// Pause, then resume: the flag follows.
pub fn pause_then_resume_flips_the_flag(make: Make) {
    let s = make(&World::standard());
    let p = seeded(&s, 0);
    let b = &s.keitora;
    block_on(b.sessions.drive(
        &p,
        DRIVEN,
        crate::drive::DriveAction::Pause { paused: true },
    ))
    .unwrap();
    assert!(block_on(b.sessions.drives_list(&p)).unwrap()[0].paused);
    block_on(b.sessions.drive(
        &p,
        DRIVEN,
        crate::drive::DriveAction::Pause { paused: false },
    ))
    .unwrap();
    assert!(!block_on(b.sessions.drives_list(&p)).unwrap()[0].paused);
}

/// Releasing ends the binding and tells the rail.
pub fn release_removes_the_binding_and_tells(make: Make) {
    let s = make(&World::standard());
    let p = seeded(&s, 1);
    let mut rx = s.keitora.subscribe();
    block_on(
        s.keitora
            .sessions
            .drive(&p, DRIVEN, crate::drive::DriveAction::Release),
    )
    .unwrap();
    assert!(block_on(s.keitora.sessions.drives_list(&p))
        .unwrap()
        .is_empty());
    wait_for(&mut rx, |e| {
        *e == Event::DrivesChanged { project: p.clone() }
    });
}

/// Releasing or pausing a worktree nothing drives fails in the task store's words.
pub fn release_or_pause_of_an_undriven_worktree_fails_with_the_store_text(make: Make) {
    let s = make(&World::standard());
    let b = &s.keitora;
    let p = resolved(b);
    let want = format!("@{DRIVEN} isn't driven");
    let released = block_on(
        b.sessions
            .drive(&p, DRIVEN, crate::drive::DriveAction::Release),
    )
    .unwrap_err();
    assert!(matches!(released, BackendError::Failed(_)), "{released:?}");
    assert_eq!(released.message(), want);
    let paused = block_on(b.sessions.drive(
        &p,
        DRIVEN,
        crate::drive::DriveAction::Pause { paused: true },
    ))
    .unwrap_err();
    assert!(matches!(paused, BackendError::Failed(_)), "{paused:?}");
    assert_eq!(paused.message(), want);
}

/// A take over tells the banner (`DrivesChanged` for the project) and the lanes
/// (`SessionsChanged`).
pub fn a_drive_change_tells_the_rail(make: Make) {
    let s = make(&World::standard());
    let p = seeded(&s, 0);
    let mut rx = s.keitora.subscribe();
    block_on(
        s.keitora
            .sessions
            .drive(&p, DRIVEN, crate::drive::DriveAction::TakeOver),
    )
    .unwrap();
    let mut seen = wait_for(&mut rx, |e| {
        *e == Event::DrivesChanged { project: p.clone() }
    });
    if !seen.contains(&Event::SessionsChanged) {
        seen.extend(wait_for(&mut rx, |e| *e == Event::SessionsChanged));
    }
}

/// One `#[test]` per sessions contract, over the subjects `$make` (`fn(&World) -> Subject`)
/// builds.
///
/// `launches:` marks the cases that launch a session or run the live switch and inject flows
/// over the world's sessions (with the real backend, over `FakeHost` on every OS); give a
/// `#[cfg(..)]` for a world that can run them only on some.
///
/// `fakes:` marks the cases that drive the world's fakes (an import, the update pane, the
/// drives a CLI binds, an installer): `#[cfg(any())]` leaves them out for a world built
/// without them.
#[macro_export]
macro_rules! sessions_contract {
    ($make:expr $(, launches: #[$launch:meta])? $(, fakes: #[$fakes:meta])?) => {
        mod sessions_contract {
            #[allow(unused_imports)]
            use super::*;
            use $crate::contract as c;

            fn make(world: &c::World) -> c::Subject {
                ($make)(world)
            }

            #[test]
            fn sessions_follow_the_world() {
                c::sessions::sessions_follow_the_world(&make);
            }
            #[test]
            fn stale_iff_no_server() {
                c::sessions::stale_iff_no_server(&make);
            }
            #[test]
            fn activity_follows_the_world() {
                c::sessions::activity_follows_the_world(&make);
            }
            #[test]
            fn working_iff_build_without_a_server() {
                c::sessions::working_iff_build_without_a_server(&make);
            }
            #[test]
            fn recovery_is_quiet_without_a_server() {
                c::sessions::recovery_is_quiet_without_a_server(&make);
            }
            #[test]
            fn daemon_status_is_well_formed() {
                c::sessions::daemon_status_is_well_formed(&make);
            }
            #[test]
            $(#[$launch])?
            fn launch_terminate_restart_follow_the_mock() {
                c::sessions::launch_terminate_restart_follow_the_mock(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_restart_resumes_the_launch_conversation() {
                c::sessions::a_restart_resumes_the_launch_conversation(&make);
            }
            #[test]
            $(#[$launch])?
            fn fresh_starts_a_new_conversation_and_the_next_restart_resumes_it() {
                c::sessions::fresh_starts_a_new_conversation_and_the_next_restart_resumes_it(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_terminated_session_is_not_resumed_by_recovery() {
                c::sessions::a_terminated_session_is_not_resumed_by_recovery(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_server_crash_is_recovered_and_its_sessions_resumed() {
                c::sessions::a_server_crash_is_recovered_and_its_sessions_resumed(&make);
            }
            #[test]
            $(#[$launch])?
            fn resume_now_ends_a_memory_wait() {
                c::sessions::resume_now_ends_a_memory_wait(&make);
            }
            #[test]
            $(#[$launch])?
            fn recovery_focus_resumes_a_queued_session_first() {
                c::sessions::recovery_focus_resumes_a_queued_session_first(&make);
            }
            #[test]
            $(#[$launch])?
            fn recovery_start_fresh_resumes_it_fresh() {
                c::sessions::recovery_start_fresh_resumes_it_fresh(&make);
            }
            #[test]
            $(#[$launch])?
            fn stop_all_takes_every_session_offline() {
                c::sessions::stop_all_takes_every_session_offline(&make);
            }
            #[test]
            fn daemon_shutdown_stops_only_its_own_server() {
                c::sessions::daemon_shutdown_stops_only_its_own_server(&make);
            }
            #[test]
            fn a_hook_change_tells_sessions_changed() {
                c::sessions::a_hook_change_tells_sessions_changed(&make);
            }
            #[test]
            fn a_background_hook_change_reaches_the_overview() {
                c::sessions::a_background_hook_change_reaches_the_overview(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_launched_background_lane_shows_its_agent_s_hook_state() {
                c::sessions::a_launched_background_lane_shows_its_agent_s_hook_state(&make);
            }
            #[test]
            $(#[$launch])?
            fn a_relaunch_forgets_the_last_agent_s_prompt() {
                c::sessions::a_relaunch_forgets_the_last_agent_s_prompt(&make);
            }
            #[test]
            $(#[$launch])?
            fn the_overview_and_sessions_list_agree_on_the_active_project() {
                c::sessions::the_overview_and_sessions_list_agree_on_the_active_project(&make);
            }
            #[test]
            fn a_swap_report_nothing_waits_for_is_unavailable() {
                c::sessions::a_swap_report_nothing_waits_for_is_unavailable(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_transfer_walks_its_phases_then_imports() {
                c::sessions::a_transfer_walks_its_phases_then_imports(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_cancel_mid_import_cancels_and_persists_nothing() {
                c::sessions::a_cancel_mid_import_cancels_and_persists_nothing(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_cancel_after_the_persist_is_a_no_op() {
                c::sessions::a_cancel_after_the_persist_is_a_no_op(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_second_transfer_is_refused_until_it_settles() {
                c::sessions::a_second_transfer_is_refused_until_it_settles(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn codex_to_claude_is_done_and_inject_types_once() {
                c::sessions::codex_to_claude_is_done_and_inject_types_once(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn inject_with_no_handoff_is_false() {
                c::sessions::inject_with_no_handoff_is_false(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn inject_twice_is_true_then_false() {
                c::sessions::inject_twice_is_true_then_false(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_handoff_that_is_never_injected_stays_injectable() {
                c::sessions::a_handoff_that_is_never_injected_stays_injectable(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_switch_ends_switched() {
                c::sessions::a_switch_ends_switched(&make);
            }
            #[test]
            $(#[$fakes])?
            fn a_transfer_preview_names_the_live_claude_transcript() {
                c::sessions::a_transfer_preview_names_the_live_claude_transcript(&make);
            }
            #[test]
            $(#[$launch])?
            $(#[$fakes])?
            fn a_transfer_preview_refuses_a_codex_worktree() {
                c::sessions::a_transfer_preview_refuses_a_codex_worktree(&make);
            }
            #[test]
            fn transfer_diagnostics_are_none_without_a_trail() {
                c::sessions::transfer_diagnostics_are_none_without_a_trail(&make);
            }
            #[test]
            $(#[$fakes])?
            fn drives_list_has_the_binding_and_its_prompts() {
                c::sessions::drives_list_has_the_binding_and_its_prompts(&make);
            }
            #[test]
            $(#[$fakes])?
            fn take_over_keeps_the_binding_and_counts_the_pending() {
                c::sessions::take_over_keeps_the_binding_and_counts_the_pending(&make);
            }
            #[test]
            $(#[$fakes])?
            fn take_over_of_an_undriven_worktree_is_zero() {
                c::sessions::take_over_of_an_undriven_worktree_is_zero(&make);
            }
            #[test]
            $(#[$fakes])?
            fn pause_then_resume_flips_the_flag() {
                c::sessions::pause_then_resume_flips_the_flag(&make);
            }
            #[test]
            $(#[$fakes])?
            fn release_removes_the_binding_and_tells() {
                c::sessions::release_removes_the_binding_and_tells(&make);
            }
            #[test]
            $(#[$fakes])?
            fn release_or_pause_of_an_undriven_worktree_fails_with_the_store_text() {
                c::sessions::release_or_pause_of_an_undriven_worktree_fails_with_the_store_text(&make);
            }
            #[test]
            $(#[$fakes])?
            fn a_drive_change_tells_the_rail() {
                c::sessions::a_drive_change_tells_the_rail(&make);
            }
        }
    };
}
