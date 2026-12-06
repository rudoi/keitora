//! The dispatch decisions and the task store's write opening on their own, and a dispatch on
//! a Test home whose sessions run on the fake host: what is typed into which pane, what is
//! answered, and what the audit trail records.

use super::*;

/// A session row as the rail shows it: `state` written by a present agent, confirmed.
fn row(state: &str) -> WorktreeSession {
    WorktreeSession {
        project: "proj-core".into(),
        worktree: "alpha".into(),
        state: state.into(),
        current_task_id: None,
        pid: None,
        last_heartbeat: "2026-01-01 00:00:00".into(),
        driven_by: None,
        brokered: false,
        escalated_reason: None,
        agent: Some("present".into()),
        herdr_status: None,
        stale: false,
    }
}

/// The gate reads a hook row as the rail shows it: a starting agent waits, a busy one is
/// not idle, an idle one goes.
#[test]
fn the_gate_reads_a_hook_row_as_the_rail_shows_it() {
    let gate = |r: &WorktreeSession| {
        let shown: Option<keitora_surfaces::WorktreeSession> = map_one(r);
        dispatch_gate(shown.as_ref(), true, true, false)
    };
    assert_eq!(gate(&row("idle")), Gate::Go);
    assert_eq!(gate(&row("busy")), Gate::NotIdle("busy".into()));
    let mut starting = row("idle");
    starting.agent = Some("starting".into());
    assert_eq!(gate(&starting), Gate::Starting);
}

/// A CLI request for a lane whose pane runs no agent names why it can't go.
#[test]
fn a_request_for_a_bare_shell_lane_is_refused() {
    let why = gated_request_refusal(None, 1, "alpha", &[], &Gate::NoAgent);
    assert!(why.is_some());
}

/// A task DB on this build's schema whose `drive_turns` table is dropped: an older schema.
fn older_db(dir: &Path) -> PathBuf {
    let db = dir.join("tasks.db");
    #[allow(clippy::disallowed_methods)] // the test's own temp DB
    drop(SqliteBackend::open(&db.to_string_lossy()).unwrap());
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE drive_turns")
        .unwrap();
    db
}

/// Whether the DB at `db` reads as this build's schema.
fn current(db: &Path) -> bool {
    let c = rusqlite::Connection::open(db).unwrap();
    keitora_tasks::existing::task_schema_version(&c).unwrap()
        == keitora_tasks::existing::expected_task_schema_version()
}

#[test]
fn a_write_creates_a_missing_db_and_opens_a_current_one() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db = tmp.path().join("new").join("tasks.db");
    assert_eq!(write_open(&db, false).unwrap(), WriteOpen::Create);
    let store = task_store_at(&db, false).unwrap();
    block_on(store.create("me", "t", "", "normal", &[], None)).unwrap();
    drop(store);
    assert!(current(&db));
    assert_eq!(write_open(&db, false).unwrap(), WriteOpen::Current);
    request_store_at(&db, false).unwrap();
}

#[test]
fn an_older_task_schema_is_migrated_when_this_build_owns_the_cli() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db = older_db(tmp.path());
    assert_eq!(write_open(&db, true).unwrap(), WriteOpen::Migrate);
    let store = task_store_at(&db, true).unwrap();
    block_on(store.create("me", "t", "", "normal", &[], None)).unwrap();
    drop(store);
    assert!(current(&db), "migrated in place");
    let tmp = tempfile::TempDir::new().unwrap();
    let db = older_db(tmp.path());
    request_store_at(&db, true).unwrap();
    assert!(current(&db), "the request rows' opener migrates it too");
}

#[test]
fn an_older_task_schema_is_refused_when_another_cli_may_read_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let db = older_db(tmp.path());
    let before = std::fs::read(&db).unwrap();
    for e in [
        task_store_at(&db, false).map(drop).unwrap_err(),
        request_store_at(&db, false).map(drop).unwrap_err(),
    ] {
        match e {
            BackendError::Unavailable(m) => assert!(
                m.contains("until the keitora CLI and Keitora run the same version"),
                "{m}"
            ),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(std::fs::read(&db).unwrap(), before, "left as it was");
    assert!(!current(&db));
}

/// A board dispatch that queues on a real project's bare shell says no agent runs there:
/// never "busy", which reads as a running agent.
#[test]
fn a_bare_shell_queues_with_its_own_reason() {
    assert_eq!(
        queue_reason(&Gate::NoAgent, "alpha", false),
        "no agent runs in alpha — reserved"
    );
    assert_eq!(
        queue_reason(&Gate::NoAgent, "alpha", true),
        "alpha is terminated — reserved"
    );
    assert_eq!(
        queue_reason(&Gate::NotIdle("busy".into()), "alpha", false),
        "alpha busy — reserved"
    );
    assert_eq!(
        queue_reason(&Gate::Offline, "alpha", false),
        "alpha busy — reserved"
    );
}

#[test]
fn only_fresh_requests_for_a_lane_running_an_agent_are_taken() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-03-01T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert!(takes_request(true, "2026-03-01 11:59:00", now));
    assert!(
        !takes_request(false, "2026-03-01 11:59:00", now),
        "a bare shell, or no shell of the app's"
    );
    assert!(!takes_request(true, "2026-03-01 11:40:00", now), "too old");
    assert!(
        !takes_request(true, "2026-03-01 12:05:00", now),
        "from the future"
    );
    assert!(!takes_request(true, "yesterday", now), "unreadable");
}

#[test]
fn a_delivered_dispatch_holds_its_lane_until_the_agent_writes_again() {
    let holds = SendHolds::default();
    let t0 = Instant::now();
    let idle = row("idle");
    assert!(
        !holds.settling("proj-core", "alpha", &idle, t0),
        "no hold yet"
    );
    holds.mark("proj-core", "alpha", &idle, t0);
    assert!(holds.settling("proj-core", "alpha", &idle, t0));
    assert!(
        !holds.settling("proj-core", "bravo", &idle, t0),
        "only that lane"
    );
    assert!(
        !holds.settling("other-proj", "alpha", &idle, t0),
        "only that project"
    );
    // The agent's hook writes busy: the hold ends, and is forgotten.
    assert!(!holds.settling("proj-core", "alpha", &row("busy"), t0));
    assert!(
        !holds.settling("proj-core", "alpha", &idle, t0),
        "forgotten"
    );
}

#[test]
fn a_hold_ends_on_a_fresh_heartbeat_or_after_the_settle_timeout() {
    let t0 = Instant::now();
    let idle = row("idle");
    let sent = Sent {
        at: t0,
        state: "idle".into(),
        heartbeat: idle.last_heartbeat.clone(),
    };
    assert!(held(&sent, &idle, t0 + Duration::from_secs(29)));
    assert!(!held(&sent, &idle, t0 + SEND_SETTLE));
    let mut again = idle.clone();
    again.last_heartbeat = "2026-01-01 00:00:05".into();
    assert!(!held(&sent, &again, t0), "the agent wrote idle again");
}

#[test]
fn the_detail_names_a_terminated_lane_else_the_refusal() {
    let refused = Err(PaneError::Refused(
        "the agent in @alpha isn't running".into(),
    ));
    assert_eq!(injection_detail(&refused, true), TERMINATED_DETAIL);
    assert_eq!(
        injection_detail(&refused, false),
        "the agent in @alpha isn't running"
    );
    assert_eq!(injection_detail(&Ok(()), true), "");
}

#[test]
fn a_request_is_refused_by_the_lanes_gate_after_the_tasks_own_refusals() {
    let wts = vec!["proj".to_string(), "alpha".to_string()];
    let open = keitora_tasks::TaskWithDeps {
        task: keitora_tasks::Task {
            id: 5,
            title: "t".into(),
            description: "d".into(),
            status: "open".into(),
            priority: "normal".into(),
            assigned_to: None,
            created_by: None,
            tags: vec![],
            branch: None,
            pr_url: None,
            created_at: String::new(),
            updated_at: String::new(),
        },
        blocked_by: vec![],
        blocks: vec![],
    };
    let refuse = |gate: Gate| gated_request_refusal(Some(&open), 5, "alpha", &wts, &gate);
    assert_eq!(refuse(Gate::Go), None);
    assert_eq!(
        refuse(Gate::Offline).as_deref(),
        Some("@alpha is offline; start its session first (dispatch never launches an agent)")
    );
    assert_eq!(
        refuse(Gate::NotIdle("busy".into())).as_deref(),
        Some(
            "@alpha is busy; dispatch only sends to an idle session (queue it on the board instead)"
        )
    );
    assert_eq!(
        refuse(Gate::Starting).as_deref(),
        Some("@alpha is not ready for input yet (starting); try again shortly")
    );
    assert_eq!(
        refuse(Gate::SendSettling).as_deref(),
        Some(
            "@alpha is not ready for input yet (a send to it is still settling); try again shortly"
        )
    );
    // The task's and the worktree's own refusals come first.
    assert_eq!(
        gated_request_refusal(None, 9, "alpha", &wts, &Gate::Starting).as_deref(),
        Some("task #9 not found")
    );
    assert_eq!(
        gated_request_refusal(Some(&open), 5, "ghost", &wts, &Gate::Go).as_deref(),
        Some("unknown worktree `ghost`; expected one of: proj, alpha")
    );
}

// ── On a Test home with its fake agents launched, over the fake host ──────────────────

// It launches agents, which start on Windows only for now.
#[cfg(any(windows, target_os = "macos"))]
mod launched {
    use keitora_surfaces::{Sessions as _, Tasks as _};
    use std::sync::Arc;

    use futures::executor::block_on;
    use keitora_surfaces::contract::World;
    use keitora_surfaces::tasks::{Priority, ALREADY_DISPATCHED};
    use keitora_surfaces::BackendError;
    use keitora_surfaces::SessionState;
    use keitora_tasks::{SqliteBackend, TaskBackend};
    use keitora_test_home::{FakeSource, TempHome, TestHome};

    use crate::opener::RecordingOpener;
    use crate::real::{Home, Live};
    use crate::sessions::fake::FakeHost;
    use crate::sessions::HostParts;

    /// The active project, its registry key, and its main worktree.
    const P: &str = "proj-core";
    const KEY: &str = "proj";
    const MAIN: &str = "proj";

    /// The built-in line a dispatch of task 1 ("Write the parser", no description) types.
    const LINE_1: &str = "Please pick up Keitora task #1. Run `./keitora task claim 1` to claim \
                          it, then implement it: Write the parser. . When finished, run \
                          `./keitora task done 1`.";

    struct Rig {
        b: Live,
        host: Arc<FakeHost>,
        sb: TempHome,
    }

    impl Rig {
        /// The project's task store, for reading what a dispatch recorded.
        fn store(&self) -> SqliteBackend {
            SqliteBackend::open_read_only(&self.sb.task_db(KEY)).unwrap()
        }

        /// `(decision, rationale)` of the newest audit row for task `id` on `wt`.
        fn last_log(&self, id: i64, wt: &str) -> Option<(String, String)> {
            block_on(self.store().dispatch_log_latest_for(id, wt))
                .unwrap()
                .map(|e| (e.decision, e.rationale))
        }

        fn assigned(&self, id: i64) -> Option<String> {
            block_on(self.store().get(id))
                .unwrap()
                .unwrap()
                .task
                .assigned_to
        }

        /// Launch `wt`'s session, then write its agent's hook row as `state`.
        fn running(&self, wt: &str, state: Option<SessionState>) {
            block_on(self.b.session_launch(P, wt, false)).unwrap();
            if let Some(state) = state {
                self.sb.write_hook(KEY, wt, state).unwrap();
            }
            self.host.clear();
        }

        /// The text typed into panes, and the keys pressed, in order.
        fn typed(&self) -> Vec<String> {
            self.host
                .io_calls()
                .into_iter()
                .filter(|c| c.starts_with("send-"))
                .collect()
        }
    }

    /// A Test home of the standard world with tasks and its fake agent CLIs (inert
    /// placeholders), and its home's backend launching them as the production launcher
    /// does, its sessions on the fake host (started).
    fn rig() -> Rig {
        let sb = TestHome::temp(&World::standard().with_tasks());
        sb.install_fake_agents(FakeSource::Placeholder).unwrap();
        let home = Home::new(&sb.run_settings().unwrap()).unwrap();
        let tuning = crate::real::tests::agent_tuning(
            sb.root(),
            &home,
            crate::sessions::fake::quick_tuning(Arc::default()),
        );
        let host = Arc::new(FakeHost::default());
        let b = crate::real::tests::quiet_sessions_tuned(
            home,
            Arc::new(RecordingOpener::default()),
            Some(HostParts::of(host.clone())),
            tuning,
        );
        block_on(b.wait_for_sessions()).unwrap();
        Rig { b, host, sb }
    }

    #[test]
    fn an_idle_running_lane_gets_the_task_typed_in() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(out.dispatched, "{out:?}");
        assert_eq!(out.reason, None);
        let pane = &r.host.panes()[0].pane_id;
        assert_eq!(
            r.typed(),
            vec![
                format!("send-text {pane} {LINE_1}"),
                format!("send-keys {pane} Enter"),
            ]
        );
        assert_eq!(
            r.last_log(1, MAIN),
            Some(("dispatched".into(), String::new()))
        );
        assert_eq!(r.assigned(1).as_deref(), Some(MAIN));
        // The board shows it sent.
        let board = block_on(r.b.board_snapshot()).unwrap();
        assert!(
            board
                .reservations
                .iter()
                .any(|s| s.task_id == 1 && s.worktree == MAIN),
            "{:?}",
            board.reservations
        );
        // A re-apply types nothing more.
        r.host.clear();
        let again = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(again.dispatched);
        assert_eq!(again.reason.as_deref(), Some(ALREADY_DISPATCHED));
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    #[test]
    fn configured_steps_are_typed_one_submitted_line_each() {
        let r = rig();
        let toml = r.sb.root().join("repos").join(KEY).join("keitora.toml");
        let mut text = std::fs::read_to_string(&toml).unwrap();
        assert!(!text.contains("[dispatch]"), "{text}");
        text.push_str("\n[dispatch]\nclaude_steps = [\"/clear\", \"  \", \"/go {task_number}: {task_title}\"]\n");
        std::fs::write(&toml, text).unwrap();
        r.running(MAIN, Some(SessionState::Idle));
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(out.dispatched, "{out:?}");
        let pane = &r.host.panes()[0].pane_id;
        assert_eq!(
            r.typed(),
            vec![
                format!("send-text {pane} /clear"),
                format!("send-keys {pane} Enter"),
                format!("send-text {pane} /go 0001: Write the parser"),
                format!("send-keys {pane} Enter"),
            ]
        );
    }

    #[test]
    fn a_lane_that_cannot_take_it_now_gets_it_queued() {
        // Busy: the agent wrote busy.
        let r = rig();
        r.running("alpha", Some(SessionState::Busy));
        let out = block_on(r.b.dispatch_apply("alpha", 1)).unwrap();
        assert!(!out.dispatched);
        assert_eq!(out.reason.as_deref(), Some("alpha busy — reserved"));
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        assert_eq!(
            r.last_log(1, "alpha"),
            Some(("queued".into(), String::new()))
        );
        assert_eq!(r.assigned(1).as_deref(), Some("alpha"));

        // Starting: the pane runs but its agent hasn't written.
        let r = rig();
        r.running(MAIN, None);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert_eq!(
            (out.dispatched, out.reason.as_deref()),
            (false, Some("proj busy — reserved"))
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());

        // No running session: the hook row says idle, but nothing this backend bound runs.
        let r = rig();
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert_eq!(
            (out.dispatched, out.reason.as_deref()),
            (false, Some("proj busy — reserved"))
        );
        assert!(r.host.io_calls().is_empty(), "{:?}", r.host.io_calls());
    }

    #[test]
    fn a_terminated_lane_is_named_in_the_queued_reason() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        block_on(r.b.session_terminate(P, MAIN)).unwrap();
        r.host.clear();
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(!out.dispatched);
        assert_eq!(out.reason.as_deref(), Some("proj is terminated — reserved"));
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        assert_eq!(r.last_log(1, MAIN), Some(("queued".into(), String::new())));
    }

    #[test]
    fn a_write_the_panes_refuse_leaves_it_queued_with_why() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        // The pane takes the line but not its Enter.
        refuse_enter(&r.host);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(!out.dispatched);
        let reason = out.reason.unwrap();
        let why = reason
            .strip_prefix("proj: reserved — could not inject (")
            .and_then(|r| r.strip_suffix(')'))
            .unwrap_or_else(|| panic!("{reason}"));
        assert_eq!(r.last_log(1, MAIN), Some(("queued".into(), why.into())));
        assert_eq!(r.assigned(1).as_deref(), Some(MAIN), "it stays reserved");
    }

    #[test]
    fn a_second_dispatch_waits_for_the_first_ones_turn() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        let two = block_on(r.b.task_new("Another", "", Priority::Normal, vec![])).unwrap();
        let three = block_on(r.b.task_new("Yet another", "", Priority::Normal, vec![])).unwrap();
        assert!(block_on(r.b.dispatch_apply(MAIN, 1)).unwrap().dispatched);
        r.host.clear();
        // Typed a moment ago, its turn not seen yet: the next one queues.
        let out = block_on(r.b.dispatch_apply(MAIN, two.id)).unwrap();
        assert_eq!(
            (out.dispatched, out.reason.as_deref()),
            (false, Some("proj busy — reserved"))
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        // The agent's turn starts (busy), then ends (idle): the lane takes the next.
        r.sb.write_hook(KEY, MAIN, SessionState::Busy).unwrap();
        let out = block_on(r.b.dispatch_apply(MAIN, three.id)).unwrap();
        assert!(!out.dispatched, "busy queues: {out:?}");
        // Queued on the lane, it is sent once the lane is idle again.
        r.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
        let out = block_on(r.b.dispatch_apply(MAIN, three.id)).unwrap();
        assert!(out.dispatched, "{out:?}");
        assert_eq!(
            r.typed().len(),
            2,
            "one line and its Enter: {:?}",
            r.typed()
        );
    }

    #[test]
    fn refusals_come_before_anything_is_reserved_or_typed() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        assert!(matches!(
            block_on(r.b.dispatch_apply("ghost", 1)),
            Err(BackendError::Invalid(_))
        ));
        assert!(
            matches!(
                block_on(r.b.dispatch_apply(MAIN, 2)),
                Err(BackendError::Invalid(_))
            ),
            "blocked"
        );
        {
            let state = r.b.state();
            let _transfer = state.transfers.begin(P, MAIN).unwrap();
            assert_eq!(
                block_on(r.b.dispatch_apply(MAIN, 1)).unwrap_err(),
                BackendError::Invalid(
                    "a transfer or switch is in progress for worktree `proj`; try again when it \
                     finishes"
                        .into()
                )
            );
        }
        assert_eq!(r.assigned(1), None);
        assert_eq!(r.last_log(1, MAIN), None);
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    // ── CLI dispatch requests ──────────────────────────────────────────────────

    impl Rig {
        /// File a request as `keitora task dispatch` does, then run one poll tick.
        fn request(&self, id: i64, wt: &str) -> i64 {
            let req = self.sb.file_dispatch_request(KEY, id, wt, "bravo").unwrap();
            self.b.poll_sessions_once();
            req
        }

        /// `(status, reason)` of request `req`.
        fn request_row(&self, req: i64) -> (String, String) {
            let db = self.sb.task_db(KEY);
            let r = keitora_tasks::LocalStore::open_read_only(&db.to_string_lossy())
                .unwrap()
                .dispatch_request_get(req)
                .unwrap()
                .unwrap();
            (r.status, r.reason)
        }
    }

    fn applied() -> (String, String) {
        ("applied".into(), String::new())
    }

    fn refused(why: &str) -> (String, String) {
        ("refused".into(), why.into())
    }

    /// The pane refuses every Enter (a line typed is cleared again): a write the panes
    /// refuse once the gate let it through.
    fn refuse_enter(host: &FakeHost) {
        *keitora_core::locks::lock(&host.fail_key) = Some(crate::sessions::PaneKey::Enter);
    }

    /// `(status, reason)` as `refused` with a reason starting `head` and ending `tail`.
    fn refused_like(row: (String, String), head: &str, tail: &str) {
        assert_eq!(row.0, "refused", "{row:?}");
        assert!(row.1.starts_with(head) && row.1.ends_with(tail), "{row:?}");
    }

    #[test]
    fn a_request_to_an_idle_running_lane_is_typed_and_applied() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        let req = r.request(1, MAIN);
        assert_eq!(r.request_row(req), applied());
        let pane = &r.host.panes()[0].pane_id;
        assert_eq!(
            r.typed(),
            vec![
                format!("send-text {pane} {LINE_1}"),
                format!("send-keys {pane} Enter"),
            ]
        );
        assert_eq!(
            r.last_log(1, MAIN),
            Some(("dispatched".into(), String::new()))
        );
        assert_eq!(r.assigned(1).as_deref(), Some(MAIN));
        // Taken once: a later tick leaves the resolved row alone.
        r.host.clear();
        r.b.poll_sessions_once();
        assert_eq!(r.request_row(req), applied());
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        // The gate comes before the reserve: while the send still
        // settles a request is refused, even for the task already sent.
        let again = r.request(1, MAIN);
        assert_eq!(
            r.request_row(again),
            refused(
                "@proj is not ready for input yet (a send to it is still settling); try again \
                 shortly"
            )
        );
        // The agent's turn starts and ends: a request for it is applied, idempotently.
        r.sb.write_hook(KEY, MAIN, SessionState::Busy).unwrap();
        let busy = r.request(1, MAIN);
        assert_eq!(r.request_row(busy).0, "refused");
        r.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
        let again = r.request(1, MAIN);
        assert_eq!(
            r.request_row(again),
            ("applied".into(), ALREADY_DISPATCHED.into())
        );
        assert_eq!(r.assigned(1).as_deref(), Some(MAIN), "still reserved there");
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    #[test]
    fn a_request_a_lane_cannot_take_now_is_refused_and_reserves_nothing() {
        let r = rig();
        r.running("alpha", Some(SessionState::Busy));
        let req = r.request(1, "alpha");
        assert_eq!(
            r.request_row(req),
            refused(
                "@alpha is busy; dispatch only sends to an idle session (queue it on the board \
                 instead)"
            )
        );
        // Not running at all, or no such worktree: no agent runs there, so it is left as
        // filed (for an app that runs one, until it expires).
        for wt in [MAIN, "ghost"] {
            let req = r.request(1, wt);
            assert_eq!(
                r.request_row(req),
                ("pending".into(), String::new()),
                "{wt}"
            );
        }
        // A blocked task.
        let req = r.request(2, "alpha");
        assert_eq!(r.request_row(req), refused("task #2 is blocked by #1"));
        assert_eq!(r.assigned(1), None);
        assert_eq!(r.last_log(1, "alpha"), None);
        assert!(r.typed().is_empty(), "{:?}", r.typed());

        // Starting: the pane runs but its agent hasn't written.
        let r = rig();
        r.running(MAIN, None);
        let req = r.request(1, MAIN);
        assert_eq!(
            r.request_row(req),
            refused("@proj is not ready for input yet (starting); try again shortly")
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    #[test]
    fn a_request_whose_send_misses_undoes_its_reserve_unless_it_was_queued_there() {
        let r = rig();
        r.running(MAIN, Some(SessionState::Idle));
        refuse_enter(&r.host);
        let req = r.request(1, MAIN);
        refused_like(
            r.request_row(req),
            "could not send to @proj (",
            "); nothing is left reserved",
        );
        assert_eq!(r.assigned(1), None);
        assert_eq!(
            r.last_log(1, MAIN),
            Some(("released".into(), "nothing was sent".into()))
        );

        // A card already queued on the lane stays queued there.
        let r = rig();
        r.running(MAIN, Some(SessionState::Busy));
        assert!(!block_on(r.b.dispatch_apply(MAIN, 1)).unwrap().dispatched);
        r.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
        refuse_enter(&r.host);
        let req = r.request(1, MAIN);
        refused_like(
            r.request_row(req),
            "could not send to @proj (",
            "); it stays queued on the board as before",
        );
        assert_eq!(r.assigned(1).as_deref(), Some(MAIN));
    }

    #[test]
    fn an_old_request_expires_unprocessed() {
        let r = rig();
        // Filed and aged before the lane runs its agent, so no pass can take it before then
        // (one that sees it aged refuses it the same way).
        let req = r.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        rusqlite::Connection::open(r.sb.task_db(KEY))
            .unwrap()
            .execute(
                "UPDATE dispatch_requests SET created_at = datetime('now', '-11 minutes') \
                 WHERE id = ?1",
                [req],
            )
            .unwrap();
        r.running(MAIN, Some(SessionState::Idle));
        r.b.poll_sessions_once();
        assert_eq!(
            r.request_row(req),
            refused("expired: no running Keitora app picked it up in time")
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        assert_eq!(r.assigned(1), None);
    }

    /// A backend with no sessions runs no agent, so it takes no request: only the one
    /// backend over the Test home, so no other poll races it.
    #[test]
    fn without_sessions_requests_are_left_alone() {
        let sb = TestHome::temp(&World::standard().with_tasks());
        sb.install_fake_agents(FakeSource::Placeholder).unwrap();
        let req = sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        let b = crate::real::tests::quiet(
            Home::new(&sb.run_settings().unwrap()).unwrap(),
            Arc::new(RecordingOpener::default()),
        );
        b.poll_sessions_once();
        let row = keitora_tasks::LocalStore::open_read_only(&sb.task_db(KEY).to_string_lossy())
            .unwrap()
            .dispatch_request_get(req)
            .unwrap()
            .unwrap();
        assert_eq!((row.status, row.reason), ("pending".into(), String::new()));
    }
}

// ── On real projects (a Test home), over the fake host ─────────────────────────────────

// It launches agents, which start on Windows only for now.
#[cfg(any(windows, target_os = "macos"))]
mod real_projects {
    use keitora_surfaces::{Sessions as _, Tasks as _};
    use std::sync::Arc;

    use futures::executor::block_on;
    use keitora_surfaces::contract::World;
    use keitora_surfaces::tasks::Priority;
    use keitora_surfaces::BackendError;
    use keitora_surfaces::SessionState;
    use keitora_tasks::{SqliteBackend, TaskBackend};

    use keitora_test_home::{TempHome, TestHome};

    use crate::opener::RecordingOpener;
    use crate::real::{Home, Live};
    use crate::sessions::fake::{FakeHost, Procs, BARE_SHELL};
    use crate::sessions::pane_io::PaneProcesses;
    use crate::sessions::HostParts;

    const P: &str = "proj-core";
    const KEY: &str = "proj";
    const MAIN: &str = "proj";
    /// The pid a scripted agent runs as in a pane.
    const AGENT: u32 = 7001;
    /// Where a user's own agent CLI might be installed.
    const CLAUDE: &str = if cfg!(unix) {
        "/Users/x/.local/bin/claude"
    } else {
        r"C:\Users\x\.local\bin\claude.exe"
    };
    /// A program that is no agent.
    const NODE: &str = if cfg!(unix) {
        "/opt/homebrew/bin/node"
    } else {
        r"C:\Program Files\nodejs\node.exe"
    };

    struct Rig {
        b: Live,
        host: Arc<FakeHost>,
        sb: TempHome,
    }

    impl Rig {
        fn store(&self) -> SqliteBackend {
            SqliteBackend::open_read_only(&self.sb.task_db(KEY)).unwrap()
        }

        /// The `status.db` this home reads (missing unless a test writes it: no other
        /// Keitora app holds it).
        fn status_db(&self) -> std::path::PathBuf {
            self.sb.home().join("status.db")
        }

        fn typed(&self) -> Vec<String> {
            self.host
                .io_calls()
                .into_iter()
                .filter(|c| c.starts_with("send-"))
                .collect()
        }

        /// The app's shell in `wt`, and its agent's hook row as `state`.
        fn shell(&self, wt: &str, state: SessionState) {
            block_on(self.b.session_launch(P, wt, false)).unwrap();
            self.sb.write_hook(KEY, wt, state).unwrap();
            self.host.clear();
        }

        /// The pane's foreground process is the program at `image` (besides its shell).
        fn runs(&self, image: &str) {
            *keitora_core::locks::lock(&self.host.procs) = Procs::Fixed(Ok(PaneProcesses {
                shell_pid: Some(BARE_SHELL),
                pids: vec![AGENT],
            }));
            keitora_core::locks::lock(&self.host.images).insert(AGENT, image.to_string());
        }

        fn request_row(&self, req: i64) -> (String, String) {
            let r =
                keitora_tasks::LocalStore::open_read_only(&self.sb.task_db(KEY).to_string_lossy())
                    .unwrap()
                    .dispatch_request_get(req)
                    .unwrap()
                    .unwrap();
            (r.status, r.reason)
        }
    }

    /// A Test home of the standard world with tasks, and its home's backend with `shape`
    /// shaping it (permissions), on the fake host (sessions started) with the `tuning` made
    /// for that home, if any.
    fn rig_with(
        shape: impl FnOnce(Home) -> Home,
        tuning: impl FnOnce(&TestHome) -> Option<crate::sessions::SessionTuning>,
    ) -> Rig {
        let sb = TestHome::temp(&World::standard().with_tasks());
        let tuning = tuning(&sb);
        let home = shape(Home::new(&sb.run_settings().unwrap()).unwrap());
        let host = Arc::new(FakeHost::default());
        let parts = Some(HostParts::of(host.clone()));
        let opener = Arc::new(RecordingOpener::default());
        let b = match tuning {
            Some(t) => crate::real::tests::quiet_sessions_tuned(home, opener, parts, t),
            None => crate::real::tests::quiet_sessions(home, opener, parts),
        };
        block_on(b.wait_for_sessions()).unwrap();
        Rig { b, host, sb }
    }

    /// Real projects on a Test home: plain shells in every worktree (no agent launched),
    /// its sessions on the fake host.
    fn rig() -> Rig {
        rig_with(|h| h, |_| None)
    }

    // ── An agent the app launched through a shim ─────────────────────────────────

    /// Real projects on a Test home (its `status.db` missing), with agents on live lanes
    /// launched through `.cmd` shims (as npm installs a CLI; empty, never-run files) and a
    /// launch's hooks naming a temp `keitora`; its shells on the fake host. `MAIN` is the
    /// driven lane.
    fn shim_rig() -> Rig {
        let r = rig_with(
            |h| h,
            |th| {
                let bin = th
                    .root()
                    .join("hook-bin")
                    .join(keitora_test_home::exe_name("keitora"));
                std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
                keitora_core::hooks::claude::write_executable(&bin, "");
                let bin = bin.display().to_string();
                // On Unix an npm shim is a script.
                let shims = th.root().join("live-bin");
                std::fs::create_dir_all(&shims).unwrap();
                #[cfg(unix)]
                keitora_core::hooks::claude::write_executable(
                    &shims.join("claude"),
                    "#!/usr/bin/env node\n",
                );
                Some(crate::sessions::SessionTuning {
                    live_launcher: Arc::new(
                        crate::sessions::launcher::FakeLauncher::with_cmd_shims(shims),
                    ),
                    hook_live: Arc::new(move || crate::hooks::LivePaths {
                        on_path: Some(bin.clone()),
                        ..Default::default()
                    }),
                    ..crate::sessions::fake::quick_tuning(Arc::default())
                })
            },
        );
        r.sb.bind_drive(KEY, DRIVER, MAIN, 0).unwrap();
        r
    }

    /// The pid of `MAIN`'s shell in a shim rig's pane (the fake host's first pane).
    const SHIM_SHELL: u32 = BARE_SHELL;

    /// `MAIN`'s lane launched with its agent through a shim, idle; its pane's foreground
    /// is then `node.exe` (the CLI's interpreter) beside the shell.
    fn shim_lane(r: &Rig) {
        block_on(r.b.session_launch(P, MAIN, false)).unwrap();
        let b = r.b.session_map().unwrap().get(KEY, MAIN).unwrap();
        assert!(b.via_shim, "{b:?}");
        r.sb.write_hook(KEY, MAIN, SessionState::Idle).unwrap();
        r.node_runs();
        r.host.clear();
    }

    impl Rig {
        /// The pane's foreground: its shell and `node.exe`.
        fn node_runs(&self) {
            *keitora_core::locks::lock(&self.host.procs) = Procs::Fixed(Ok(PaneProcesses {
                shell_pid: Some(SHIM_SHELL),
                pids: vec![SHIM_SHELL, AGENT],
            }));
            keitora_core::locks::lock(&self.host.images).insert(AGENT, NODE.to_string());
        }

        /// The pane's foreground: its shell alone.
        fn shell_only(&self) {
            *keitora_core::locks::lock(&self.host.procs) = Procs::Fixed(Ok(PaneProcesses {
                shell_pid: Some(SHIM_SHELL),
                pids: vec![SHIM_SHELL],
            }));
        }
    }

    /// A lane the app launched through a shim runs its agent while a process besides
    /// its shell runs (the CLI under `node.exe`), and not once the shell is alone.
    #[test]
    fn a_shim_launched_lane_runs_its_agent_through_its_interpreter() {
        let r = shim_rig();
        shim_lane(&r);
        assert!(r.b.state().pane_runs_agent(KEY, MAIN));
        assert!(r.b.state().runs_agent_lane(P, MAIN));
        r.shell_only();
        assert!(!r.b.state().pane_runs_agent(KEY, MAIN));
        assert!(!r.b.state().runs_agent_lane(P, MAIN));
    }

    /// A lane whose launch is still under way is not running to any reader outside the
    /// launch, whatever its binding says; it is again once the launch settles.
    #[test]
    fn a_lane_whose_launch_is_under_way_reads_as_not_running() {
        use keitora_core::transfer::{PaneControl, PaneError};

        let r = shim_rig();
        shim_lane(&r);
        let state = r.b.state();
        let sessions = r.b.sessions.as_ref().unwrap().0.clone();
        let panes = crate::sessions::pane_io::SessionPanes {
            sessions: sessions.clone(),
            state: Arc::downgrade(state),
        };
        let handoff = crate::sessions::pane_io::HandoffPanes::new(sessions, Arc::downgrade(state));
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        let map = r.b.session_map().unwrap();
        let listed = |r: &Rig| {
            let user = r.b.state().load().unwrap();
            let se = &r.b.sessions.as_ref().unwrap().0;
            let overlay = se.overlay(&r.b.state().view, &user);
            overlay.apply(P, &[], Vec::new()).len()
        };
        let live = crate::real::Foreground::Agent;

        let gen = map.get(KEY, MAIN).unwrap().gen;
        assert!(state.pane_runs_agent(KEY, MAIN));
        assert!(state.runs_agent_lane(P, MAIN));
        assert_eq!(state.session_gen(KEY, MAIN), Some(gen));
        assert!(panes.is_live(&key));
        assert_eq!(panes.live_gen(&key), Ok(Some(gen)));
        assert_eq!(state.pane_foreground(KEY, MAIN), live);
        assert_eq!(state.live_sessions(keitora_tasks::CliKind::Claude).len(), 1);
        assert_eq!(listed(&r), 1);

        map.set_pending(KEY, MAIN, true);
        let refused = PaneError::Refused("the agent in @proj isn't running".into());
        assert!(!state.pane_runs_agent(KEY, MAIN));
        assert!(!state.runs_agent_lane(P, MAIN));
        assert_eq!(state.session_gen(KEY, MAIN), None);
        assert!(!panes.is_live(&key));
        assert_eq!(panes.live_gen(&key), Ok(None));
        assert_eq!(panes.write_line(&key, "go", 0), Err(refused.clone()));
        assert_eq!(handoff.write_line(&key, "go", 0), Err(refused));
        assert_eq!(panes.kill(&key, gen), Ok(()));
        assert!(map.get_raw(KEY, MAIN).is_some(), "a kill closes nothing");
        assert_eq!(
            state.pane_foreground(KEY, MAIN),
            crate::real::Foreground::Unknown
        );
        assert!(state
            .live_sessions(keitora_tasks::CliKind::Claude)
            .is_empty());
        assert_eq!(listed(&r), 0);

        map.set_pending(KEY, MAIN, false);
        assert!(state.pane_runs_agent(KEY, MAIN));
        assert!(state.runs_agent_lane(P, MAIN));
        assert_eq!(state.session_gen(KEY, MAIN), Some(gen));
        assert!(panes.is_live(&key));
        assert_eq!(panes.live_gen(&key), Ok(Some(gen)));
        assert_eq!(state.pane_foreground(KEY, MAIN), live);
        assert_eq!(state.live_sessions(keitora_tasks::CliKind::Claude).len(), 1);
        assert_eq!(listed(&r), 1);
    }

    /// An idle agent the app launched through a shim takes a dispatch.
    #[test]
    fn a_shim_launched_idle_agent_gets_the_task_typed_in() {
        let r = shim_rig();
        shim_lane(&r);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(out.dispatched, "{out:?}");
        let typed = r.typed();
        assert_eq!(typed.len(), 2, "{typed:?}");
        assert!(typed[0].contains("Keitora task #1"), "{typed:?}");
    }

    /// A waking drive send to an agent the app launched through a shim is a plain
    /// send: it is served into the running agent, never refused as a relaunch (nor the
    /// agent restarted).
    #[test]
    fn a_waking_send_to_a_shim_launched_agent_goes_in_without_a_relaunch() {
        let r = shim_rig();
        shim_lane(&r);
        install_hooks(&r);
        let id = file(
            &r,
            "send",
            serde_json::json!({ "text": "go", "wake": true }),
        );
        let row = served(&r, id, false);
        assert_eq!(row.status, "applied", "{row:?}");
        assert_eq!(r.host.prompts(), [("p1".to_string(), "go".to_string())]);
        assert!(
            !r.host.calls().iter().any(|c| c.starts_with("create")
                || c.starts_with("run ")
                || c.starts_with("close")),
            "no relaunch: {:?}",
            r.host.calls()
        );
    }

    // ── Drive requests on real projects ──────────────────────────────────────────────

    /// Real projects on a Test home, its `status.db` missing unless a test writes one, its shells on the fake host; `proj` drives `alpha`... here `MAIN` is the driven lane, bound by `OTHER`.
    fn drive_rig() -> (Rig, std::path::PathBuf) {
        let r = rig();
        r.sb.bind_drive(KEY, DRIVER, MAIN, 0).unwrap();
        let status = r.status_db();
        (r, status)
    }

    /// The driver of `MAIN` in these tests.
    const DRIVER: &str = "alpha";

    /// Keitora's Claude hooks in `MAIN`'s worktree, as the hook writer installs them.
    fn install_hooks(r: &Rig) {
        let dir = r.sb.root().join("repos").join(MAIN).join(".claude");
        std::fs::create_dir_all(&dir).unwrap();
        let v = keitora_core::hooks::claude::merged_hooks_settings(
            serde_json::json!({}),
            r"C:\Users\x\bin\keitora.exe",
        );
        std::fs::write(dir.join("settings.local.json"), v.to_string()).unwrap();
    }

    /// A lane whose shell runs the user's agent, idle, with the hooks installed.
    fn agent_lane(r: &Rig) {
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        install_hooks(r);
    }

    fn file(r: &Rig, kind: &str, payload: serde_json::Value) -> i64 {
        r.sb.file_request(KEY, kind, MAIN, DRIVER, &payload)
            .unwrap()
    }

    /// A `send` filed with `--queue`, as the CLI files it.
    fn file_queued(r: &Rig, text: &str) -> i64 {
        #[allow(clippy::disallowed_methods)] // the Test home's own store
        let store = keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
        store
            .drive_request_add(
                "send",
                MAIN,
                DRIVER,
                &serde_json::json!({ "text": text }),
                true,
            )
            .unwrap()
            .id
    }

    // ── The installed Keitora writes the user's status.db ─────────────────────────────

    /// Only the installed Keitora's own build publishes the user's `status.db` on real
    /// projects it serves: it takes the free lease, writes each project's presence (open
    /// with a lane), and its own lease doesn't stop its serving, while another app's does.
    #[test]
    fn the_installed_keitora_publishes_the_user_s_status_db_and_serves_under_its_lease() {
        let r = rig();
        let state = std::sync::Arc::clone(r.b.state());
        let home = state.home();
        let Some(target) = home.status_target() else {
            panic!("the installed Keitora publishes on real projects it serves");
        };
        let link = crate::status::StatusLink::start(target);
        let status = r.status_db();
        let reader = keitora_tasks::StatusReader::open(&status).unwrap().unwrap();
        let writer = reader.writer().unwrap().unwrap();
        assert_eq!(writer.instance_id, link.instance_id());
        // The writer row carries the app's version, as the Run settings give it.
        let versioned = home.clone().with_host(crate::real::HostEnv {
            app_version: "9.8.7",
            ..crate::real::HostEnv::for_tests()
        });
        assert_eq!(versioned.status_target().unwrap().version, "9.8.7");
        // Before the link names itself, its own fresh lease reads as another app's.
        assert!(!home.live_requests_open());
        home.set_status_owner(link.instance_id());
        assert!(home.live_requests_open(), "its own lease is no other app");
        link.pass(&state, keitora_tasks::now_ms(), None);
        // Rows are by project name: the registry key's project.
        let name = state
            .configs_by_key(&state.load().unwrap())
            .into_iter()
            .find(|(k, _)| k == KEY)
            .map(|(_, pc)| pc.project.name)
            .unwrap();
        let row = reader.app_project(&name).unwrap().unwrap();
        assert!(row.open, "a project with a lane is open");
        assert_eq!(row.watcher_state, "running");
        // It gives the file up; another app takes it: serving stops.
        drop(link);
        assert_eq!(reader.writer().unwrap(), None);
        assert!(
            reader.app_project(&name).unwrap().is_none(),
            "its rows go with it"
        );
        let _app = app_holds(&status);
        assert!(!home.live_requests_open());
    }

    /// The installed Keitora recreates a `status.db` it can't use when no live writer holds
    /// it: the damaged file is replaced by its own, whose lease it takes.
    #[test]
    fn an_unusable_status_db_with_no_live_writer_is_recreated() {
        let r = rig();
        let status = r.status_db();
        std::fs::write(&status, b"not a status database").unwrap();
        let target = r.b.state().home().status_target().unwrap();
        let link = crate::status::StatusLink::start(target);
        assert_eq!(
            keitora_core::health::FindingSink::lease(&link),
            keitora_core::status::publisher::LeaseState::Owned
        );
        let reader = keitora_tasks::StatusReader::open(&status).unwrap().unwrap();
        let writer = reader.writer().unwrap().unwrap();
        assert_eq!(writer.instance_id, link.instance_id());
        drop(link);
    }

    /// A Keitora app holding the user's `status.db` (just acquired: not ready yet).
    fn app_holds(status: &std::path::Path) -> keitora_tasks::StatusWriter {
        app_held_at(status, keitora_tasks::now_ms())
    }

    /// A Keitora app that took the user's `status.db` at `at_ms` and wrote nothing since.
    fn app_held_at(status: &std::path::Path, at_ms: i64) -> keitora_tasks::StatusWriter {
        let mut w = keitora_tasks::StatusWriter::open(status).unwrap();
        let me = keitora_tasks::WriterIdentity {
            instance_id: "app".into(),
            pid: 42,
            version: "0.0.0-test".into(),
            started_at: at_ms,
        };
        w.try_acquire(&me, at_ms).unwrap();
        w
    }

    /// Row `id` as the CLI reads it; a read that meets the serve's write mid-flight
    /// (`database is locked`) is tried again (bounded).
    fn drive_get(r: &Rig, id: i64) -> keitora_tasks::DriveRequest {
        let db = r.sb.task_db(KEY).to_string_lossy().into_owned();
        let mut tries = 0;
        loop {
            let read = keitora_tasks::LocalStore::open_read_only(&db)
                .and_then(|s| s.drive_request_get(id));
            match read {
                Ok(row) => return row.unwrap(),
                Err(_) if tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => panic!("row {id}: {e}"),
            }
        }
    }

    /// Poll once, then wait (bounded) for row `id` to leave `pending`/`running`, or to be
    /// noted when `noted`, and for the serve pass that did it to end (it forgets its claim
    /// only after it settles the row).
    fn served(r: &Rig, id: i64, noted: bool) -> keitora_tasks::DriveRequest {
        r.b.poll_sessions_once();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let row = drive_get(r, id);
            let done = if noted {
                !row.wait_reason.is_empty()
            } else {
                row.status != "pending" && row.status != "running"
            };
            if done && !r.b.state().serving() {
                return row;
            }
            assert!(std::time::Instant::now() < until, "row {id}: {row:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A row a pass must leave alone: still pending, unnoted, after a pass and a moment.
    fn untouched(r: &Rig, id: i64) {
        r.b.poll_sessions_once();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let row = drive_get(r, id);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(row.wait_reason.is_empty(), "{row:?}");
    }

    // ── Drive turns (the installed Keitora's, under its status lease) ─────────────────

    /// A status lease the tests hold or lose at will.
    struct Lease {
        owned: std::cell::Cell<bool>,
        generation: std::cell::Cell<u64>,
    }

    impl Lease {
        fn held() -> Lease {
            Lease {
                owned: std::cell::Cell::new(true),
                generation: std::cell::Cell::new(1),
            }
        }
    }

    impl crate::flows::turns::TurnLease for Lease {
        fn owned(&self) -> bool {
            self.owned.get()
        }
        fn generation(&self) -> u64 {
            self.generation.get()
        }
    }

    /// The agent list the fake server answers: `MAIN`'s pane `p1` running Claude.
    fn agent_says(r: &Rig, status: &str, scs: u64, cs: Option<u64>) {
        *keitora_core::locks::lock(&r.host.agent_list) =
            Some(vec![crate::sessions::fake::fake_agent(
                "p1", "t1", "claude", status, scs, cs,
            )]);
    }

    fn no_agent(r: &Rig) {
        *keitora_core::locks::lock(&r.host.agent_list) = Some(vec![]);
    }

    /// Passes of `engine` at `at` seconds after `t0`.
    fn turn_pass(
        r: &Rig,
        engine: &crate::flows::turns::TurnEngine,
        lease: &Lease,
        t0: std::time::Instant,
        at: f64,
    ) {
        let at = std::time::Duration::from_secs_f64(at);
        let ms = i64::try_from(at.as_millis()).unwrap();
        engine.pass(r.b.state(), lease, t0 + at, 1_800_000_000_000 + ms);
    }

    fn turns(r: &Rig) -> Vec<keitora_tasks::DriveTurn> {
        keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
            .unwrap()
            .drive_turns_unacked(MAIN)
            .unwrap()
    }

    /// Pass every half second from `from` until `MAIN` has a turn row (bounded: the reply
    /// wait and its lookup thread end within a few seconds of engine time).
    fn pass_until_a_turn(
        r: &Rig,
        engine: &crate::flows::turns::TurnEngine,
        lease: &Lease,
        t0: std::time::Instant,
        from: f64,
    ) -> keitora_tasks::DriveTurn {
        let mut at = from;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            turn_pass(r, engine, lease, t0, at);
            if let Some(t) = turns(r).into_iter().next() {
                return t;
            }
            assert!(std::time::Instant::now() < until, "no turn by {at}s");
            at += 0.5;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A live send, then working, then a settled idle with a new completion: one driver
    /// turn, finished, for the send's delivery.
    #[test]
    fn a_live_send_s_turn_is_recorded_once_it_settles() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        assert_eq!(served(&r, id, false).status, "applied");
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        turn_pass(&r, &engine, &lease, t0, 0.0);
        agent_says(&r, "working", 42, Some(7));
        turn_pass(&r, &engine, &lease, t0, 1.0);
        agent_says(&r, "idle", 43, Some(8));
        let t = pass_until_a_turn(&r, &engine, &lease, t0, 2.0);
        assert_eq!(
            (t.kind.as_str(), t.outcome.as_str()),
            ("driver", "finished"),
            "{t:?}"
        );
        let delivery =
            keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
                .unwrap()
                .drive_delivery_get(MAIN)
                .unwrap()
                .unwrap();
        assert_eq!(t.delivery_id, delivery.delivery_id);
        assert_eq!(turns(&r).len(), 1, "recorded once");
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        let health = engine.turn_health();
        assert!(
            health
                .iter()
                .any(|(k, h)| *k == key && !h.recent.is_empty()),
            "{health:?}"
        );
        let keys = engine.key_health();
        assert!(
            keys.iter()
                .any(|(k, h)| *k == key && h.pane_id.as_deref() == Some("p1")),
            "{keys:?}"
        );
        assert!(matches!(engine.last_read(), Some(Ok(_))));
        let (views, _) = engine.views();
        assert!(views.iter().any(|(k, _)| *k == key), "{views:?}");
        assert!(!engine.unjudged(&key));
    }

    /// A transcript reader that answers `answer` to every lookup, records what it was asked,
    /// and, when `held`, answers only once the test releases it.
    struct FakeTranscripts {
        answer: Result<keitora_core::status::turns::TurnReply, &'static str>,
        held: bool,
        release: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        asked: std::sync::Mutex<Vec<keitora_core::status::turns::ReplyQuery>>,
        answered: std::sync::atomic::AtomicBool,
    }

    impl FakeTranscripts {
        fn answering(answer: Result<&str, &'static str>) -> Arc<FakeTranscripts> {
            Arc::new(FakeTranscripts {
                answer: answer.map(|t| keitora_core::status::turns::TurnReply { text: t.into() }),
                held: false,
                release: std::sync::Mutex::new(None),
                asked: std::sync::Mutex::default(),
                answered: Default::default(),
            })
        }

        /// One that answers `text` only once the returned sender is used (or dropped).
        fn held(text: &str) -> (Arc<FakeTranscripts>, std::sync::mpsc::Sender<()>) {
            let (tx, rx) = std::sync::mpsc::channel();
            let fake = Arc::new(FakeTranscripts {
                answer: Ok(keitora_core::status::turns::TurnReply { text: text.into() }),
                held: true,
                release: std::sync::Mutex::new(Some(rx)),
                asked: std::sync::Mutex::default(),
                answered: Default::default(),
            });
            (fake, tx)
        }

        fn asked(&self) -> Vec<keitora_core::status::turns::ReplyQuery> {
            keitora_core::locks::lock(&self.asked).clone()
        }

        fn answered(&self) -> bool {
            self.answered.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// Wait (bounded) until no lookup is in flight: the engine clones its handle on the
        /// reader before spawning a lookup and drops it once the answer is stored, so only
        /// the test's and the engine's remain when none is. A lookup thread that has not run
        /// yet still counts, so a loaded machine never lets a pass outrun its answer.
        fn wait_settled(self: &Arc<Self>) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while Arc::strong_count(self) > 2 {
                assert!(std::time::Instant::now() < until, "a lookup never settled");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        /// Wait (bounded) until the lookup has answered and the engine's lookup thread has
        /// handed the answer over: that thread holds its own handle on the reader until its
        /// answer is stored, so only the test's and the engine's remain after.
        fn wait_answered(self: &Arc<Self>) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !self.answered() || Arc::strong_count(self) > 2 {
                assert!(
                    std::time::Instant::now() < until,
                    "the lookup never answered"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    impl keitora_core::status::turns::TranscriptSource for FakeTranscripts {
        fn reply(
            &self,
            q: &keitora_core::status::turns::ReplyQuery,
        ) -> Result<keitora_core::status::turns::TurnReply, &'static str> {
            keitora_core::locks::lock(&self.asked).push(q.clone());
            let release = keitora_core::locks::lock(&self.release).take();
            if let Some(rx) = release {
                let _ = rx.recv();
            }
            self.answered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.answer.clone()
        }
    }

    /// A live send whose agent then works and settles with a new completion, under an
    /// engine reading `fake`; `on_answer` runs once the lookup answered (never for a held
    /// fake), before the pass that takes the answer. Returns the turn row and the engine.
    fn transcript_turn(
        r: &Rig,
        fake: &Arc<FakeTranscripts>,
        on_answer: impl FnOnce(),
    ) -> (keitora_tasks::DriveTurn, crate::flows::turns::TurnEngine) {
        agent_lane(r);
        agent_says(r, "idle", 41, Some(7));
        let id = file(r, "send", serde_json::json!({ "text": "go" }));
        assert_eq!(served(r, id, false).status, "applied");
        let engine = crate::flows::turns::TurnEngine::with_transcripts(
            Arc::clone(fake) as Arc<dyn keitora_core::status::turns::TranscriptSource>
        );
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        turn_pass(r, &engine, &lease, t0, 0.0);
        agent_says(r, "working", 42, Some(7));
        turn_pass(r, &engine, &lease, t0, 1.0);
        agent_says(r, "idle", 43, Some(8));
        pass_until_rows(r, &engine, &lease, t0, 2.0, fake, 1, on_answer);
        let t = turns(r).into_iter().next().unwrap();
        (t, engine)
    }

    /// Pass every half second from `from` until `MAIN` has `rows` turn rows (bounded). Each
    /// time `fake` is asked again (never when held), wait for its answer to reach the engine
    /// before the next pass, and run `on_answer` the first time. Returns the last pass's time.
    #[allow(clippy::too_many_arguments)]
    fn pass_until_rows(
        r: &Rig,
        engine: &crate::flows::turns::TurnEngine,
        lease: &Lease,
        t0: std::time::Instant,
        from: f64,
        fake: &Arc<FakeTranscripts>,
        rows: usize,
        on_answer: impl FnOnce(),
    ) -> f64 {
        let mut on_answer = Some(on_answer);
        let mut seen = fake.asked().len();
        let mut at = from;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if !fake.held {
                fake.wait_settled();
            }
            let asked = fake.asked().len();
            if !fake.held && asked > seen {
                seen = asked;
                if let Some(f) = on_answer.take() {
                    f();
                }
            }
            turn_pass(r, engine, lease, t0, at);
            if turns(r).len() >= rows {
                return at;
            }
            assert!(std::time::Instant::now() < until, "no turn by {at}s");
            at += 0.5;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The transcript miss the engine noted for `MAIN`'s latest completion.
    fn latest_miss(engine: &crate::flows::turns::TurnEngine) -> Option<&'static str> {
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        let health = engine.turn_health();
        let (_, h) = health
            .iter()
            .find(|(k, _)| *k == key)
            .expect("MAIN's health");
        h.recent.last().expect("a completion").transcript_miss
    }

    /// A hook-less driver turn takes its reply from the agent's transcript: the reader is
    /// asked for the lane's key and the delivery's time, and the row says `transcript`.
    #[test]
    fn a_hook_less_turn_takes_its_reply_from_the_transcript() {
        let (r, _status) = drive_rig();
        let fake = FakeTranscripts::answering(Ok("from the transcript"));
        let (t, engine) = transcript_turn(&r, &fake, || {});
        assert_eq!(
            (t.kind.as_str(), t.signal.as_str()),
            ("driver", "herdr"),
            "{t:?}"
        );
        assert_eq!(
            (t.reply_source.as_str(), t.reply.as_str()),
            ("transcript", "from the transcript"),
            "{t:?}"
        );
        assert_eq!(latest_miss(&engine), None);
        let asked = fake.asked();
        assert_eq!(asked.len(), 1, "{asked:?}");
        let delivered =
            keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
                .unwrap()
                .drive_delivery_get(MAIN)
                .unwrap()
                .unwrap()
                .baseline
                .unwrap()
                .delivered_at_ms;
        let q = &asked[0];
        assert_eq!((q.key.project.as_str(), q.key.worktree.as_str()), (P, MAIN));
        assert_eq!(q.delivered_at_ms, delivered);
        assert_eq!(q.agent.as_deref(), Some("claude"));
    }

    /// A transcript with no reply for the turn: the row has none, and the miss is noted.
    #[test]
    fn a_transcript_miss_records_no_reply_and_its_reason() {
        let (r, _status) = drive_rig();
        let fake = FakeTranscripts::answering(Err("not_this_turn"));
        let (t, engine) = transcript_turn(&r, &fake, || {});
        assert_eq!(
            (t.reply_source.as_str(), t.reply.as_str()),
            ("none", ""),
            "{t:?}"
        );
        assert_eq!(latest_miss(&engine), Some("not_this_turn"));
    }

    /// A lookup that answers after the reply wait: the turn is written with none, and the
    /// late answer is dropped (no second row).
    #[test]
    fn a_late_transcript_answer_is_dropped() {
        let (r, _status) = drive_rig();
        let (fake, release) = FakeTranscripts::held("too late");
        let (t, engine) = transcript_turn(&r, &fake, || {});
        assert_eq!(t.reply_source, "none", "{t:?}");
        assert_eq!(fake.asked().len(), 1);
        release.send(()).unwrap();
        fake.wait_answered();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        for at in [30.0, 31.0, 32.5, 34.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        let rows = turns(&r);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].reply_source, "none");
    }

    /// The Stop hook's reply wins over a transcript answer in hand at the same pass.
    #[test]
    fn a_stop_hook_reply_wins_over_the_transcript() {
        let (r, _status) = drive_rig();
        let fake = FakeTranscripts::answering(Ok("from the transcript"));
        let (t, _engine) = transcript_turn(&r, &fake, || {
            #[allow(clippy::disallowed_methods)] // the Test home's own store
            let store =
                keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
            store
                .session_reply_record_for_turn(MAIN, "from the hook", None, None)
                .unwrap();
        });
        assert_eq!(
            (t.reply_source.as_str(), t.reply.as_str()),
            ("hook", "from the hook"),
            "{t:?}"
        );
    }

    /// `completion_without_stop` over what the engine recorded for `MAIN`: two hook-less
    /// turns (the driver's, then the user's own), each looked up in the transcript `fake`
    /// answers from. Judged by the shared core check.
    fn completion_without_stop_after(
        fake: Arc<FakeTranscripts>,
    ) -> Option<keitora_core::health::Finding> {
        let (r, _status) = drive_rig();
        let (_, engine) = transcript_turn(&r, &fake, || {});
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        turn_pass(&r, &engine, &lease, t0, 30.0);
        agent_says(&r, "working", 44, Some(8));
        turn_pass(&r, &engine, &lease, t0, 31.0);
        agent_says(&r, "idle", 45, Some(9));
        pass_until_rows(&r, &engine, &lease, t0, 32.0, &fake, 2, || {});
        assert_eq!(fake.asked().len(), 2, "both turns looked up");
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        let mut w = keitora_core::health::WorktreeInputs::new(MAIN, keitora_tasks::CliKind::Claude);
        w.driven = true;
        w.turns = engine
            .turn_health()
            .into_iter()
            .find_map(|(k, h)| (k == key).then_some(h));
        assert_eq!(w.turns.as_ref().map(|t| t.recent.len()), Some(2));
        let p = keitora_core::health::ProjectInputs {
            name: P.into(),
            worktrees: vec![w],
            ..Default::default()
        };
        keitora_core::health::completion_without_stop(&p, &p.worktrees[0])
    }

    /// Hook-less turns whose replies came from the transcript are info, as in the desktop
    /// app; with no reply anywhere, the latest warns.
    #[test]
    fn hook_less_turns_are_info_with_transcript_replies_and_warn_without() {
        let info = completion_without_stop_after(FakeTranscripts::answering(Ok("done")))
            .expect("two hook-less turns");
        assert_eq!(
            info.severity,
            keitora_core::health::Severity::Info,
            "{info:?}"
        );
        assert!(
            info.message.ends_with("came from the transcript"),
            "{info:?}"
        );
        let warn = completion_without_stop_after(FakeTranscripts::answering(Err("not_found")))
            .expect("two hook-less turns");
        assert_eq!(
            warn.severity,
            keitora_core::health::Severity::Warn,
            "{warn:?}"
        );
        assert!(
            warn.message
                .ends_with("came from nowhere (use keitora read)"),
            "{warn:?}"
        );
    }

    // ── The installed Keitora publishes its session views ─────────────────────────────────

    /// The installed build's link with the turn engine as on its poll: its lease, the
    /// engine's pass, then the link's.
    fn views_pass(
        r: &Rig,
        engine: &crate::flows::turns::TurnEngine,
        link: &crate::status::StatusLink,
        now: i64,
    ) {
        engine.pass(r.b.state(), link, std::time::Instant::now(), now);
        link.pass(r.b.state(), now, Some(engine));
        link.beat(now);
    }

    /// With the lease and a read of the agents, the lane's view reads fresh for the CLI, the
    /// link reads up with the snapshot; a failed read sets the link down and the lane stale,
    /// so the CLI reads the hook rows; a lease lost forgets the views; dropping the link
    /// deletes its rows.
    #[test]
    fn the_installed_keitora_publishes_its_session_views() {
        let (r, status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let state = std::sync::Arc::clone(r.b.state());
        let target = state.home().status_target().unwrap();
        let link = crate::status::StatusLink::start(target);
        state.home().set_status_owner(link.instance_id());
        let engine = crate::flows::turns::TurnEngine::new();
        let now = keitora_tasks::now_ms();
        views_pass(&r, &engine, &link, now);
        let reader = keitora_tasks::StatusReader::open(&status).unwrap().unwrap();
        let read = reader.project_status(P, now).engine_read(MAIN);
        assert!(
            matches!(&read, keitora_tasks::EngineRead::Fresh { view: Some(v), .. }
                if v.agent == "present"),
            "{read:?}"
        );
        let facts = link.link_facts().unwrap();
        assert_eq!(facts.link, keitora_core::status::HerdrLink::Up);
        assert!(facts.last_snapshot_at.is_some());
        let since = facts.since_ms;
        // A second pass keeps the link's `since`: it changes only with the link.
        views_pass(&r, &engine, &link, now + 2_500);
        assert_eq!(link.link_facts().unwrap().since_ms, since);
        // The server stops answering: link down, the lane stale (the hooks' to read).
        *keitora_core::locks::lock(&r.host.fail_agents) = Some(crate::sessions::HostError::Failed(
            "the server isn't answering".into(),
        ));
        views_pass(&r, &engine, &link, now + 5_000);
        assert_eq!(
            link.link_facts().unwrap().link,
            keitora_core::status::HerdrLink::Down
        );
        let read = reader.project_status(P, now + 5_000).engine_read(MAIN);
        assert!(
            matches!(read, keitora_tasks::EngineRead::NotReady { .. }),
            "{read:?}"
        );
        // Gone with the link.
        drop(link);
        assert!(
            reader.sessions(P).unwrap().is_empty(),
            "its rows go with it"
        );
    }

    /// A read that answered too long ago (a pass that returned early) is a failed one.
    #[test]
    fn an_old_read_publishes_the_views_stale() {
        let (r, status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let state = std::sync::Arc::clone(r.b.state());
        let link = crate::status::StatusLink::start(state.home().status_target().unwrap());
        let engine = crate::flows::turns::TurnEngine::new();
        let now = keitora_tasks::now_ms();
        engine.pass(&state, &link, std::time::Instant::now(), now);
        // No engine pass since: its read is 30 s old by the link's pass.
        let later = now + 30_000;
        link.pass(&state, later, Some(&engine));
        link.beat(later);
        assert_eq!(
            link.link_facts().unwrap().link,
            keitora_core::status::HerdrLink::Down
        );
        let reader = keitora_tasks::StatusReader::open(&status).unwrap().unwrap();
        assert!(matches!(
            reader.project_status(P, later).engine_read(MAIN),
            keitora_tasks::EngineRead::NotReady { .. }
        ));
    }

    /// The health checks read a lane as stale exactly when the status file publishes its row
    /// stale (one pass, both read): a fresh view of a present agent whose hooks are silent
    /// raises `hooks_vs_herdr`; a failed read, or a delivery another server made, publishes
    /// the row stale and the check stays silent.
    #[test]
    fn the_health_checks_read_a_lane_as_stale_as_the_status_file_publishes_it() {
        let (r, status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let state = std::sync::Arc::clone(r.b.state());
        let link = crate::status::StatusLink::start(state.home().status_target().unwrap());
        state.home().set_status_owner(link.instance_id());
        let engine = crate::flows::turns::TurnEngine::new();
        let reader = keitora_tasks::StatusReader::open(&status).unwrap().unwrap();
        // Its hook row says offline the whole time.
        #[allow(clippy::disallowed_methods)] // the Test home's own store
        let store = keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
        store.session_upsert(MAIN, "offline", None, None).unwrap();
        // Both read at `now`: whether the row is published stale, and whether the check fired.
        let both_read = |now: i64| {
            views_pass(&r, &engine, &link, now);
            let row = reader
                .sessions(P)
                .unwrap()
                .into_iter()
                .find(|s| s.worktree == MAIN)
                .expect("a row for the lane");
            let mut m = turn_checks();
            let feeds = crate::health::Feeds {
                launches: &|_: &keitora_core::session::SessionKey| None,
                turns: Some(&engine),
                link: link.link_facts(),
            };
            m.evaluate(&state, std::time::Instant::now(), now, feeds);
            let fired = monitor_finding(&m, keitora_core::health::HOOKS_VS_HERDR).is_some();
            (row.stale, fired)
        };
        let t0 = keitora_tasks::now_ms();
        both_read(t0);
        assert_eq!(
            both_read(t0 + 31_000),
            (false, true),
            "fresh, and its hooks silent"
        );
        *keitora_core::locks::lock(&r.host.fail_agents) = Some(crate::sessions::HostError::Failed(
            "the server isn't answering".into(),
        ));
        assert_eq!(both_read(t0 + 33_000), (true, false), "a failed read");
        *keitora_core::locks::lock(&r.host.fail_agents) = None;
        assert_eq!(both_read(t0 + 35_000), (false, true), "read again");
        let foreign = keitora_tasks::Baseline {
            agent: Some("claude".into()),
            pane_id: "p1".into(),
            terminal_id: "t1".into(),
            agent_session: None,
            state_change_seq: 41,
            completion_seq: Some(7),
            status: "idle".into(),
            delivered_at_ms: t0,
            server: Some("another-server".into()),
        };
        store.drive_begin_delivery(MAIN, &foreign).unwrap().unwrap();
        assert_eq!(both_read(t0 + 37_000), (true, false), "unjudged");
        drop(link);
    }

    /// An agent that leaves its pane mid-turn ends the delivery as restarted.
    #[test]
    fn an_agent_that_exits_mid_turn_records_a_restarted_turn() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        assert_eq!(served(&r, id, false).status, "applied");
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        agent_says(&r, "working", 42, Some(7));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        no_agent(&r);
        let t = pass_until_a_turn(&r, &engine, &lease, t0, 1.0);
        assert_eq!(
            (t.kind.as_str(), t.outcome.as_str()),
            ("driver", "restarted")
        );
    }

    /// With no delivery, a settled completion is the human's turn.
    #[test]
    fn a_completion_with_no_delivery_is_a_human_turn() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        agent_says(&r, "idle", 10, Some(1));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        turn_pass(&r, &engine, &lease, t0, 1.5);
        agent_says(&r, "working", 11, Some(1));
        turn_pass(&r, &engine, &lease, t0, 2.0);
        agent_says(&r, "idle", 12, Some(2));
        let t = pass_until_a_turn(&r, &engine, &lease, t0, 3.0);
        assert_eq!(t.kind, "human", "{t:?}");
    }

    /// A new lease forgets the old one's memory without counting again what it already
    /// recorded: its ledger starts from what it first sees.
    #[test]
    fn a_new_lease_never_records_a_completion_twice() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        agent_says(&r, "idle", 10, Some(1));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        turn_pass(&r, &engine, &lease, t0, 1.5);
        agent_says(&r, "working", 11, Some(1));
        turn_pass(&r, &engine, &lease, t0, 2.0);
        agent_says(&r, "idle", 12, Some(2));
        pass_until_a_turn(&r, &engine, &lease, t0, 3.0);
        lease.generation.set(2);
        for at in [20.0, 21.5, 23.0, 26.0, 30.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        assert_eq!(turns(&r).len(), 1, "{:?}", turns(&r));
    }

    /// A delivery whose baseline names no server (a synthetic or another app's) is left to
    /// the Stop hook: reported unjudged, never recorded.
    #[test]
    fn a_delivery_from_another_server_is_left_unjudged() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        #[allow(clippy::disallowed_methods)] // the Test home's own store
        let store = keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
        let foreign = keitora_tasks::Baseline {
            agent: Some("claude".into()),
            pane_id: "w9:p9".into(),
            terminal_id: "t9".into(),
            agent_session: None,
            state_change_seq: 1,
            completion_seq: None,
            status: "idle".into(),
            delivered_at_ms: 1,
            server: None,
        };
        store.drive_begin_delivery(MAIN, &foreign).unwrap().unwrap();
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        agent_says(&r, "working", 42, Some(7));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        agent_says(&r, "idle", 43, Some(8));
        for at in [1.0, 2.5, 4.0, 6.0, 9.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        assert!(engine.unjudged(&key));
        assert!(turns(&r).is_empty(), "{:?}", turns(&r));
        // Its Stop hook replying ends it, with the hook's reply.
        store
            .session_reply_record_for_turn(MAIN, "done there", None, None)
            .unwrap();
        turn_pass(&r, &engine, &lease, t0, 10.0);
        let t = turns(&r).into_iter().next().expect("closed by the hook");
        assert_eq!(
            (t.kind.as_str(), t.signal.as_str(), t.reply.as_str()),
            ("driver", "hook", "done there"),
            "{t:?}"
        );
        assert!(!engine.unjudged(&key));
    }

    // ── The turn checks over the engine's memory ──────────────────────────────────────

    /// A health monitor evaluated only when asked.
    fn turn_checks() -> crate::health::HealthMonitor {
        crate::health::HealthMonitor::new(crate::health::HealthParts::for_tests(), None)
    }

    /// Evaluate `m` now with `engine` as the poll's turn tracker.
    fn check_turns(
        r: &Rig,
        m: &mut crate::health::HealthMonitor,
        engine: &crate::flows::turns::TurnEngine,
    ) {
        let feeds = crate::health::Feeds {
            launches: &|_: &keitora_core::session::SessionKey| None,
            turns: Some(engine),
            link: None,
        };
        m.evaluate(
            r.b.state(),
            std::time::Instant::now(),
            keitora_tasks::now_ms(),
            feeds,
        );
    }

    /// `MAIN`'s `check` finding in `list`, if any.
    fn main_finding(
        list: &[keitora_surfaces::HealthFinding],
        check: &str,
    ) -> Option<keitora_surfaces::HealthFinding> {
        list.iter()
            .find(|f| f.project == P && f.worktree == MAIN && f.check_id == check)
            .cloned()
    }

    fn monitor_finding(
        m: &crate::health::HealthMonitor,
        check: &str,
    ) -> Option<keitora_surfaces::HealthFinding> {
        main_finding(&keitora_core::locks::lock(&m.list()), check)
    }

    /// Pass every half second from `from` until `MAIN` has `n` turn rows (bounded); the
    /// engine time reached.
    fn pass_until_turns(
        r: &Rig,
        engine: &crate::flows::turns::TurnEngine,
        lease: &Lease,
        t0: std::time::Instant,
        from: f64,
        n: usize,
    ) -> f64 {
        let mut at = from;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            turn_pass(r, engine, lease, t0, at);
            if turns(r).len() >= n {
                return at;
            }
            assert!(std::time::Instant::now() < until, "no turn {n} by {at}s");
            at += 0.5;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Two turns herdr saw finish, no Stop hook replying: `completion_without_stop`, in
    /// core's words and severity: a warning, since no transcript answers (the miss says so).
    /// Once the lease is lost the engine forgets, and the finding clears at once.
    #[test]
    fn herdr_only_turns_reach_the_health_check_and_a_lost_lease_clears_it() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        agent_says(&r, "idle", 10, Some(1));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        turn_pass(&r, &engine, &lease, t0, 1.5);
        agent_says(&r, "working", 11, Some(1));
        turn_pass(&r, &engine, &lease, t0, 2.0);
        agent_says(&r, "idle", 12, Some(2));
        let at = pass_until_turns(&r, &engine, &lease, t0, 3.0, 1);
        let mut m = turn_checks();
        check_turns(&r, &mut m, &engine);
        assert!(
            monitor_finding(&m, keitora_core::health::COMPLETION_WITHOUT_STOP).is_none(),
            "one turn isn't a pattern"
        );
        agent_says(&r, "working", 13, Some(2));
        turn_pass(&r, &engine, &lease, t0, at + 1.0);
        agent_says(&r, "idle", 14, Some(3));
        pass_until_turns(&r, &engine, &lease, t0, at + 2.0, 2);
        check_turns(&r, &mut m, &engine);
        let f = monitor_finding(&m, keitora_core::health::COMPLETION_WITHOUT_STOP)
            .expect("completion_without_stop");
        assert_eq!(
            f.message,
            "@proj: 2 of the last 2 turns finished with no Stop hook; reply text came from \
             nowhere (use keitora read)"
        );
        assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
        let misses = f.detail["transcript_misses"].as_array().unwrap().clone();
        assert!(
            !misses.is_empty() && misses.iter().all(|m| m == "no_provider_support"),
            "{f:#?}"
        );
        assert!(f.cleared_at.is_none());
        // Standby: another app holds the status file, so this one judges nothing.
        lease.owned.set(false);
        turn_pass(&r, &engine, &lease, t0, at + 30.0);
        assert!(engine.turn_health().is_empty());
        check_turns(&r, &mut m, &engine);
        let f = monitor_finding(&m, keitora_core::health::COMPLETION_WITHOUT_STOP).unwrap();
        assert!(f.cleared_at.is_some(), "{f:#?}");
    }

    /// A delivery another server made is the Stop hook's: however long it sits, its lane
    /// gives the turn checks no stall and no completion.
    #[test]
    fn an_unjudged_delivery_raises_no_turn_finding() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        #[allow(clippy::disallowed_methods)] // the Test home's own store
        let store = keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
        let foreign = keitora_tasks::Baseline {
            agent: Some("claude".into()),
            pane_id: "p1".into(),
            terminal_id: "t1".into(),
            agent_session: None,
            state_change_seq: 41,
            completion_seq: Some(7),
            status: "idle".into(),
            delivered_at_ms: 1,
            server: Some("another-server".into()),
        };
        store.drive_begin_delivery(MAIN, &foreign).unwrap().unwrap();
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        let t0 = std::time::Instant::now();
        // Settled idle at the baseline, long past the stall.
        agent_says(&r, "idle", 41, Some(7));
        for at in [0.0, 1.5, 3.0, 40.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        // Then a completion herdr saw.
        agent_says(&r, "working", 42, Some(7));
        turn_pass(&r, &engine, &lease, t0, 41.0);
        agent_says(&r, "idle", 43, Some(8));
        for at in [42.0, 43.5, 45.0, 48.0, 52.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        assert!(engine.unjudged(&key));
        for (k, h) in engine.turn_health() {
            assert!(
                h.recent.is_empty() && h.no_activity.is_none(),
                "{k:?}: {h:?}"
            );
        }
        let mut m = turn_checks();
        check_turns(&r, &mut m, &engine);
        let list = keitora_core::locks::lock(&m.list()).clone();
        for check in [
            keitora_core::health::COMPLETION_WITHOUT_STOP,
            keitora_core::health::TURN_START_NOT_OBSERVED,
        ] {
            assert!(main_finding(&list, check).is_none(), "{list:#?}");
        }
    }

    /// One poll tick steps the turn engine before the health monitor's turn, so a send
    /// that stalls in that tick's pass is reported in the same tick; a completion later
    /// clears it at once.
    #[test]
    fn one_poll_tick_steps_the_turns_before_the_health_checks_read_them() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let state = Arc::clone(r.b.state());
        let target = state.home().status_target().unwrap();
        let link = Arc::new(crate::status::StatusLink::start(target));
        assert!(crate::flows::turns::TurnLease::owned(&*link));
        // A send this server made a minute ago, untouched since.
        let server = state.sessions().unwrap().server_id();
        let now_ms = keitora_tasks::now_ms();
        #[allow(clippy::disallowed_methods)] // the Test home's own store
        let store = keitora_tasks::LocalStore::open(&r.sb.task_db(KEY).to_string_lossy()).unwrap();
        let baseline = keitora_tasks::Baseline {
            agent: Some("claude".into()),
            pane_id: "p1".into(),
            terminal_id: "t1".into(),
            agent_session: None,
            state_change_seq: 41,
            completion_seq: Some(7),
            status: "idle".into(),
            delivered_at_ms: now_ms - 60_000,
            server: Some(server),
        };
        store
            .drive_begin_delivery(MAIN, &baseline)
            .unwrap()
            .unwrap();
        let engine = Arc::new(crate::flows::turns::TurnEngine::new());
        // The engine's first sight of the idle agent: not settled yet, so no stall.
        let earlier = std::time::Instant::now() - std::time::Duration::from_secs(10);
        engine.pass(&state, &*link, earlier, now_ms - 10_000);
        assert!(
            engine
                .turn_health()
                .iter()
                .all(|(_, h)| h.no_activity.is_none()),
            "{:?}",
            engine.turn_health()
        );
        let poller = crate::poll::Poller::new();
        poller.publish_status(Arc::downgrade(&link));
        poller.track_turns(Arc::clone(&engine));
        poller.watch_health(turn_checks());
        poller.run_once(&state);
        assert_eq!(poller.panics(), 0);
        let f = main_finding(
            &poller.health_list(),
            keitora_core::health::TURN_START_NOT_OBSERVED,
        )
        .expect("seen in the tick whose pass found it");
        assert_eq!(f.severity, keitora_surfaces::Severity::Warn);
        assert!(f
            .message
            .starts_with("@proj: a send showed no herdr activity"));
        // The agent works and finishes: the turn is recorded, the stall forgotten.
        agent_says(&r, "working", 42, Some(7));
        engine.pass(
            &state,
            &*link,
            std::time::Instant::now(),
            keitora_tasks::now_ms(),
        );
        agent_says(&r, "idle", 43, Some(8));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while turns(&r).is_empty() {
            assert!(std::time::Instant::now() < until, "no turn recorded");
            std::thread::sleep(std::time::Duration::from_millis(200));
            engine.pass(
                &state,
                &*link,
                std::time::Instant::now(),
                keitora_tasks::now_ms(),
            );
        }
        poller.evaluate_health(&state);
        let f = main_finding(
            &poller.health_list(),
            keitora_core::health::TURN_START_NOT_OBSERVED,
        )
        .unwrap();
        assert!(f.cleared_at.is_some(), "{f:#?}");
        drop(link);
    }

    /// A queued send waits when the agent read fails, instead of being refused.
    #[test]
    fn a_queued_live_send_waits_when_its_agent_can_t_be_read() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        *keitora_core::locks::lock(&r.host.agent_list) = Some(vec![]);
        let id = file_queued(&r, "go");
        let row = served(&r, id, true);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(r.host.prompts().is_empty());
    }

    /// Without the lease nothing is read or recorded, and memory is forgotten; a new lease
    /// starts afresh rather than recording what the old one saw.
    #[test]
    fn without_the_lease_no_turn_is_recorded_and_memory_is_forgotten() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        agent_says(&r, "idle", 41, Some(7));
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        assert_eq!(served(&r, id, false).status, "applied");
        let engine = crate::flows::turns::TurnEngine::new();
        let lease = Lease::held();
        lease.owned.set(false);
        let t0 = std::time::Instant::now();
        agent_says(&r, "working", 42, Some(7));
        turn_pass(&r, &engine, &lease, t0, 0.0);
        agent_says(&r, "idle", 43, Some(8));
        for at in [1.0, 2.5, 4.0, 6.0, 9.0] {
            turn_pass(&r, &engine, &lease, t0, at);
        }
        assert!(turns(&r).is_empty());
        assert!(engine.views().0.is_empty(), "no lease, no views");
    }

    /// A live send's baseline is the lane's `agent list` entry read just before the prompt,
    /// stamped with the server it runs on: what the turn engine judges it against.
    #[test]
    fn a_live_send_s_baseline_is_its_agent_read_fresh_and_names_its_server() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        *keitora_core::locks::lock(&r.host.agent_list) = Some(vec![
            crate::sessions::fake::fake_agent("p1", "t1", "claude", "idle", 41, Some(7)),
            crate::sessions::fake::fake_agent("p9", "t9", "codex", "working", 3, None),
        ]);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        assert_eq!(served(&r, id, false).status, "applied");
        let store = keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
            .unwrap();
        let b = store
            .drive_delivery_get(MAIN)
            .unwrap()
            .unwrap()
            .baseline
            .unwrap();
        assert_eq!(
            (b.pane_id.as_str(), b.terminal_id.as_str()),
            ("p1", "t1"),
            "{b:?}"
        );
        assert_eq!((b.state_change_seq, b.completion_seq), (41, Some(7)));
        assert_eq!(b.agent.as_deref(), Some("claude"));
        let server = b.server.expect("names its server");
        assert!(server.ends_with("herdr"), "{server}");
    }

    /// No agent entry for the lane's pane: nothing is typed and the send is refused.
    #[test]
    fn a_live_send_with_no_agent_entry_is_refused_untyped() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        *keitora_core::locks::lock(&r.host.agent_list) = Some(vec![]);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        let row = served(&r, id, false);
        assert_eq!(row.status, "refused", "{row:?}");
        assert!(r.host.prompts().is_empty());
    }

    #[test]
    fn a_drive_send_goes_to_an_idle_agent_through_the_server_s_agent_prompt() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let id = file(&r, "send", serde_json::json!({ "text": "first\nsecond" }));
        let row = served(&r, id, false);
        assert_eq!(row.status, "applied", "{row:?}");
        assert_eq!(
            r.host.prompts(),
            [("p1".to_string(), "first\nsecond".to_string())]
        );
        assert!(
            r.host.pasted_chunks().is_empty(),
            "no raw paste on real projects"
        );
        assert!(
            r.typed().is_empty(),
            "no send-text, no keys: the server presses Enter"
        );
        let store = keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
            .unwrap();
        let delivery = store.drive_delivery_get(MAIN).unwrap().unwrap();
        assert_eq!(delivery.awaiting_turn, Some(1));
        // Nothing of this pass is left recorded as claimed (the pass has ended).
        let claims = std::fs::read_to_string(
            r.sb.root()
                .parent()
                .unwrap()
                .join("data/live-herdr/drive-claims.txt"),
        )
        .unwrap_or_default();
        assert!(claims.trim().is_empty(), "{claims:?}");
    }

    #[test]
    fn a_bare_shell_s_row_waits_noted_and_unclaimed() {
        let (r, _status) = drive_rig();
        r.shell(MAIN, SessionState::Idle);
        install_hooks(&r);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        let row = served(&r, id, true);
        assert_eq!(row.status, "pending");
        assert!(row.wait_reason.contains("an agent in @proj"), "{row:?}");
        assert!(r.host.prompts().is_empty());
        assert!(r.typed().is_empty());
    }

    #[test]
    fn nothing_is_touched_while_a_keitora_app_holds_the_status_file() {
        let (r, status) = drive_rig();
        agent_lane(&r);
        // With no app, the banner may stop a driver from the app.
        block_on(r.b.drive(
            P,
            MAIN,
            keitora_surfaces::drive::DriveAction::Pause { paused: true },
        ))
        .unwrap();
        block_on(r.b.drive(
            P,
            MAIN,
            keitora_surfaces::drive::DriveAction::Pause { paused: false },
        ))
        .unwrap();
        let w = app_holds(&status);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        untouched(&r, id);
        assert!(r.host.prompts().is_empty());
        // Nor may the banner change a drive under the running app.
        let e = block_on(r.b.drive(
            P,
            MAIN,
            keitora_surfaces::drive::DriveAction::Pause { paused: true },
        ))
        .unwrap_err();
        assert!(
            matches!(&e, BackendError::Unavailable(m) if m.contains("your Keitora app is running")),
            "{e:?}"
        );
        drop(w);
    }

    /// A home serves its drive requests with no switch: a `send` into the lane's idle agent
    /// is typed into its pane.
    #[test]
    fn a_drive_request_is_served_on_the_home() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        let row = served(&r, id, false);
        assert_eq!(row.status, "applied", "{row:?}");
        assert_eq!(r.host.prompts(), [("p1".to_string(), "go".to_string())]);
    }

    /// [`drive_rig`] with the health monitor (evaluating only when a test asks), and no
    /// poll timer: nothing serves a request unless the test asks.
    fn health_rig() -> Rig {
        let sb = TestHome::temp(&World::standard().with_tasks());
        let home = Home::new(&sb.run_settings().unwrap()).unwrap();
        let host = Arc::new(FakeHost::default());
        let b = Live::with_sessions_and_health(
            home,
            Arc::new(RecordingOpener::default()),
            Some(HostParts::of(host.clone())),
            crate::sessions::fake::quick_tuning(Arc::default()),
            crate::health::HealthParts::for_tests(),
        );
        block_on(b.wait_for_sessions()).unwrap();
        b.stop_poll_timer();
        // The baseline tick's serve ends before a test starts, so a pass the test asks for
        // never finds one in flight (it would wait for a tick that no longer comes).
        let _ = block_on(b.job(|_| Ok(())));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while b.state().serving() {
            assert!(
                std::time::Instant::now() < until,
                "the baseline serve never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let r = Rig { b, host, sb };
        r.sb.bind_drive(KEY, DRIVER, MAIN, 0).unwrap();
        r
    }

    /// A request nothing served for two minutes makes the health monitor request a pass for
    /// its project; that pass serves the request with no poll tick, and serves no other
    /// project.
    #[test]
    fn a_request_pass_remedy_serves_the_pending_requests_of_its_project() {
        let r = health_rig();
        agent_lane(&r);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        rusqlite::Connection::open(r.sb.task_db(KEY))
            .unwrap()
            .execute(
                "UPDATE drive_requests SET created_at = datetime('now', '-2 minutes') \
                 WHERE id = ?1",
                [id],
            )
            .unwrap();
        let others = ["other-proj", "shared-tools"];
        let before: Vec<_> = others.iter().map(|o| r.b.state().last_pass(o)).collect();
        let mine = r.b.state().last_pass(P);
        r.b.evaluate_health_now();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let row = loop {
            let row = drive_get(&r, id);
            if row.status != "pending" && row.status != "running" && !r.b.state().serving() {
                break row;
            }
            assert!(std::time::Instant::now() < until, "row {id}: {row:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(row.status, "applied", "{row:?}");
        assert_eq!(r.host.prompts(), [("p1".to_string(), "go".to_string())]);
        assert_ne!(r.b.state().last_pass(P), mine, "a pass of its project");
        let after: Vec<_> = others.iter().map(|o| r.b.state().last_pass(o)).collect();
        assert_eq!(after, before, "no other project's pass");
    }

    /// A waking `send` to a lane whose shell runs no agent is refused at once: only `wake`
    /// starts one.
    #[test]
    fn a_wake_on_a_lane_with_no_agent_is_refused() {
        let (r, _status) = drive_rig();
        r.shell(MAIN, SessionState::Idle);
        install_hooks(&r);
        let id = file(
            &r,
            "send",
            serde_json::json!({ "text": "go", "wake": true }),
        );
        let row = served(&r, id, false);
        assert_eq!(
            (row.status.as_str(), row.reason.as_str()),
            ("refused", crate::flows::drive_live::NO_AGENT_TO_WAKE),
            "{row:?}"
        );
        assert!(r.host.prompts().is_empty());
    }

    #[test]
    fn a_relaunch_the_launcher_refuses_is_refused_and_a_read_is_served() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let reset = file(&r, "reset", serde_json::json!({}));
        let row = served(&r, reset, false);
        assert_eq!(row.status, "refused");
        assert_eq!(
            row.reason,
            format!(
                "reset failed: {}",
                crate::sessions::launcher::LIVE_LAUNCH_REFUSAL
            ),
            "{row:?}"
        );
        *keitora_core::locks::lock(&r.host.read_answer) = Some(Ok("agent output".into()));
        let read = file(&r, "read", serde_json::json!({ "lines": 20 }));
        let row = served(&r, read, false);
        assert_eq!(row.status, "applied", "{row:?}");
        assert!(row.result.contains("agent output"), "{row:?}");
    }

    #[test]
    fn a_send_the_server_finds_busy_is_refused_unless_queued() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        let busy = || {
            *keitora_core::locks::lock(&r.host.fail_prompt) = Some(
                crate::sessions::HostError::Failed("herdr error agent_not_idle: busy".into()),
            );
        };
        busy();
        let direct = file(&r, "send", serde_json::json!({ "text": "now" }));
        let row = served(&r, direct, false);
        assert_eq!(row.status, "refused", "{row:?}");
        assert!(row.reason.contains("busy"), "{row:?}");
        busy();
        let id = file_queued(&r, "go");
        let row = served(&r, id, true);
        assert_eq!(row.status, "pending", "{row:?}");
        assert!(row.wait_reason.contains("to be idle"), "{row:?}");
        let store = keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(KEY).to_string_lossy())
            .unwrap();
        let delivery = store.drive_delivery_get(MAIN).unwrap();
        assert_eq!(delivery.and_then(|d| d.awaiting_turn), None, "put back");
    }

    #[test]
    fn a_prompt_call_that_timed_out_counts_as_delivered() {
        let (r, _status) = drive_rig();
        agent_lane(&r);
        *keitora_core::locks::lock(&r.host.fail_prompt) = Some(crate::sessions::HostError::Failed(
            "herdr agent prompt p1 <2 bytes> timed out".into(),
        ));
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        let row = served(&r, id, false);
        assert_eq!(row.status, "applied", "it may have landed: {row:?}");
    }

    #[test]
    fn a_send_without_the_hooks_waits_noted() {
        let (r, _status) = drive_rig();
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        let id = file(&r, "send", serde_json::json!({ "text": "go" }));
        let row = served(&r, id, true);
        assert!(row.wait_reason.contains("hooks"), "{row:?}");
        assert!(r.host.prompts().is_empty());
    }

    /// The rows an earlier run left claimed are in the task DB and the claims file before
    /// this run's backend starts, as after a restart: its first pass refuses its own and
    /// leaves another app's alone. (Claimed after the start, a periodic pass that served the
    /// project first would already have spent this run's one sweep.)
    #[test]
    fn a_leftover_this_app_claimed_is_refused_at_its_next_start() {
        let filed: std::cell::Cell<Option<(i64, i64, std::path::PathBuf)>> = Default::default();
        let r = rig_with(
            |home| {
                let (lost, theirs, db) = filed.take().expect("filed before the home");
                let claims = home.drive_claims_file().unwrap();
                std::fs::create_dir_all(claims.parent().unwrap()).unwrap();
                std::fs::write(&claims, format!("{lost}\t{}\n", db.display())).unwrap();
                filed.set(Some((lost, theirs, db)));
                home
            },
            |th| {
                th.bind_drive(KEY, DRIVER, MAIN, 0).unwrap();
                let payload = |t: &str| serde_json::json!({ "text": t });
                let lost = th
                    .file_request(KEY, "send", MAIN, DRIVER, &payload("lost"))
                    .unwrap();
                // Another app's in-flight row: never ours to refuse.
                let theirs = th
                    .file_request(KEY, "send", MAIN, DRIVER, &payload("theirs"))
                    .unwrap();
                let db = th.task_db(KEY);
                #[allow(clippy::disallowed_methods)] // the Test home's own store
                let store = keitora_tasks::LocalStore::open(&db.to_string_lossy()).unwrap();
                assert!(store.drive_request_begin(lost).unwrap());
                assert!(store.drive_request_begin(theirs).unwrap());
                filed.set(Some((lost, theirs, db)));
                None
            },
        );
        agent_lane(&r);
        let (lost, theirs, _) = filed.take().unwrap();
        let row = served(&r, lost, false);
        assert_eq!(row.status, "refused");
        assert!(
            row.reason.contains("restarted before this finished"),
            "{row:?}"
        );
        assert_eq!(drive_get(&r, theirs).status, "running");
    }

    #[test]
    fn a_paste_on_a_lane_prompts_its_agent() {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        let key = keitora_core::session::SessionKey {
            project: P.into(),
            worktree: MAIN.into(),
        };
        let panes = Arc::clone(&r.b.state().panes);
        panes.paste_line(&key, "a\nb", 0).unwrap();
        assert_eq!(r.host.prompts(), [("p1".to_string(), "a\nb".to_string())]);
        assert!(r.host.pasted_chunks().is_empty(), "prompted, not pasted");
        panes.write_line(&key, "carry on", 0).unwrap();
        assert_eq!(r.typed(), ["send-text p1 carry on", "send-keys p1 Enter"]);
    }

    #[test]
    fn task_changes_land_in_the_home_s_task_db() {
        let r = rig();
        let t = block_on(r.b.task_new("Live one", "", Priority::High, vec![])).unwrap();
        block_on(r.b.task_claim(t.id, MAIN)).unwrap();
        let got = block_on(r.store().get(t.id)).unwrap().unwrap();
        assert_eq!(got.task.assigned_to.as_deref(), Some(MAIN));
        block_on(r.b.task_done(t.id, MAIN)).unwrap();
        block_on(r.b.task_delete(t.id)).unwrap();
        assert!(block_on(r.store().get(t.id)).unwrap().is_none());
    }

    #[test]
    fn a_task_db_is_created_when_a_write_finds_none() {
        let r = rig();
        let db = r.sb.task_db(KEY);
        r.b.settle_background_reads();
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
        }
        assert!(!db.exists(), "the test's own delete took");
        let t = block_on(r.b.task_new("x", "", Priority::Normal, vec![])).unwrap();
        assert!(db.is_file(), "the write made the DB");
        assert_eq!(
            block_on(r.store().get(t.id)).unwrap().unwrap().task.title,
            "x"
        );
    }

    /// A dispatch types only into a pane that runs the worktree's agent: a bare shell, or a
    /// shell running another program, gets it reserved and queued there with nothing typed;
    /// once the agent runs in it, the dispatch goes in.
    #[test]
    fn a_dispatch_types_only_into_a_pane_that_runs_the_agent() {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(!out.dispatched, "{out:?}");
        r.runs(NODE);
        assert!(!block_on(r.b.dispatch_apply(MAIN, 1)).unwrap().dispatched);
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        r.runs(CLAUDE);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(out.dispatched, "{out:?}");
        assert_eq!(r.typed().len(), 2, "{:?}", r.typed());
    }

    /// The app's shell with no agent in it is never typed into: the task is reserved
    /// and queued there. Nor is one running another program.
    #[test]
    fn a_bare_shell_queues_the_dispatch() {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(!out.dispatched, "{out:?}");
        assert_eq!(
            out.reason.as_deref(),
            Some("no agent runs in proj — reserved"),
            "queued, never claimed running"
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        let t = block_on(r.store().get(1)).unwrap().unwrap();
        assert_eq!(t.task.assigned_to.as_deref(), Some(MAIN), "reserved");
        let others = match cfg!(unix) {
            true => [
                "/bin/zsh",
                "/Users/x/bin/claude-helper",
                "/Users/x/bin/codex",
            ],
            false => [
                r"C:\Windows\System32\cmd.exe",
                r"C:\Users\x\bin\claude-helper.exe",
                r"C:\Users\x\bin\codex.exe",
            ],
        };
        for image in [NODE].into_iter().chain(others) {
            r.runs(image);
            let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
            assert!(!out.dispatched, "{image}: {out:?}");
        }
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    /// An idle agent the user started in the app's shell takes the dispatch.
    #[test]
    fn an_idle_agent_in_the_app_s_shell_gets_the_task_typed_in() {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(out.dispatched, "{out:?}");
        let typed = r.typed();
        assert_eq!(typed.len(), 2, "{typed:?}");
        assert!(typed[0].contains("Keitora task #1"), "{typed:?}");
        assert!(typed[1].ends_with(" Enter"), "{typed:?}");
    }

    #[test]
    fn a_busy_agent_queues_the_dispatch() {
        let r = rig();
        r.shell(MAIN, SessionState::Busy);
        r.runs(CLAUDE);
        let out = block_on(r.b.dispatch_apply(MAIN, 1)).unwrap();
        assert!(!out.dispatched, "{out:?}");
        assert!(r.typed().is_empty(), "{:?}", r.typed());
    }

    /// Real projects open a shell in every worktree: a CLI request is taken only for the
    /// lane whose pane runs an agent. The bare shells' rows (one in the same project, one in
    /// another) stay exactly as filed (not claimed, not answered), with no reservation and
    /// no audit row for their tasks.
    #[test]
    fn a_dispatch_request_for_a_bare_shell_lane_is_left_as_filed() {
        use crate::sessions::SessionHost as _;
        const OTHER: &str = "shared-tools";
        let r = rig();
        // Shells in three worktrees, every hook row idle.
        for (project, key, wt) in [(P, KEY, MAIN), (P, KEY, "alpha"), (OTHER, OTHER, "bravo")] {
            block_on(r.b.session_launch(project, wt, false)).unwrap();
            r.sb.write_hook(key, wt, SessionState::Idle).unwrap();
        }
        // The user starts an agent in the main worktree's shell only.
        let main = r.b.session_map().unwrap().get(KEY, MAIN).unwrap().pane();
        r.host
            .run_agent(
                &main,
                std::path::Path::new(CLAUDE),
                crate::sessions::AgentArgs::none(),
            )
            .unwrap();
        let alpha_task = block_on(r.b.task_new("For alpha", "", Priority::Normal, vec![]))
            .unwrap()
            .id;
        #[allow(clippy::disallowed_methods)] // the Test home's own temp DB
        let other_store = SqliteBackend::open(&r.sb.task_db(OTHER).to_string_lossy()).unwrap();
        let bravo_task = block_on(other_store.create("me", "For bravo", "", "normal", &[], None))
            .unwrap()
            .id;
        drop(other_store);
        let ours = r.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        let to_alpha =
            r.sb.file_dispatch_request(KEY, alpha_task, "alpha", "proj")
                .unwrap();
        let to_bravo =
            r.sb.file_dispatch_request(OTHER, bravo_task, "bravo", "proj")
                .unwrap();
        let row = |key: &str, id: i64| {
            keitora_tasks::LocalStore::open_read_only(&r.sb.task_db(key).to_string_lossy())
                .unwrap()
                .dispatch_request_get(id)
                .unwrap()
                .unwrap()
        };
        let (alpha_before, bravo_before) = (row(KEY, to_alpha), row(OTHER, to_bravo));
        r.host.clear();
        r.b.poll_sessions_once();
        assert_eq!(r.request_row(ours), ("applied".into(), String::new()));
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
            let store = SqliteBackend::open_read_only(&r.sb.task_db(key)).unwrap();
            let t = block_on(store.get(task)).unwrap().unwrap();
            assert_eq!(t.task.assigned_to, None, "{wt}: nothing reserved");
            let log = block_on(store.dispatch_log_for(task)).unwrap();
            assert!(log.is_empty(), "{wt}: no audit row: {log:?}");
        }
        let typed = r.typed();
        assert_eq!(typed.len(), 2, "{typed:?}");
        assert!(
            typed.iter().all(|c| c.contains(main.pane_id.as_str())),
            "typed only into the agent's pane: {typed:?}"
        );
    }

    /// CLI requests are served for a lane whose pane runs an agent; a request for another
    /// worktree stays pending, as filed.
    #[test]
    fn requests_are_served_for_lanes_running_an_agent_only() {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        let other =
            r.sb.file_dispatch_request(KEY, 2, "alpha", "bravo")
                .unwrap();
        let ours = r.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        r.b.poll_sessions_once();
        assert_eq!(r.request_row(ours), ("applied".into(), String::new()));
        assert_eq!(
            r.request_row(other),
            ("pending".into(), String::new()),
            "no agent runs there: left as filed"
        );
        assert_eq!(r.typed().len(), 2, "{:?}", r.typed());
    }

    /// A rig whose `MAIN` shell runs the agent, idle, and the request filed for it (task 1),
    /// with the host's record cleared.
    fn agent_lane_with_request() -> (Rig, i64) {
        let r = rig();
        r.shell(MAIN, SessionState::Idle);
        r.runs(CLAUDE);
        let req = r.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        r.host.clear();
        (r, req)
    }

    /// A dispatch request left exactly as filed (nothing typed, nothing reserved): the
    /// dispatch counterpart of the drive tests' `untouched`.
    fn left_as_filed(r: &Rig, req: i64) {
        assert_eq!(r.request_row(req), ("pending".into(), String::new()));
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        let t = block_on(r.store().get(1)).unwrap().unwrap();
        assert_eq!(t.task.assigned_to, None, "nothing reserved");
    }

    /// While a Keitora app holds the user's `status.db`, the requests are its to serve: even
    /// the app's own agent lane's stays as filed.
    #[test]
    fn requests_wait_while_a_keitora_app_holds_the_status_file() {
        let (r, req) = agent_lane_with_request();
        let w = app_holds(&r.status_db());
        r.b.poll_sessions_once();
        left_as_filed(&r, req);
        drop(w);
    }

    /// A `status.db` the gate can't read keeps it shut (it fails closed).
    #[test]
    fn an_unreadable_status_file_keeps_requests_waiting() {
        let (r, req) = agent_lane_with_request();
        std::fs::write(r.status_db(), b"not a database").unwrap();
        r.b.poll_sessions_once();
        left_as_filed(&r, req);
    }

    /// A request older than its age is refused as expired, unprocessed: nothing typed or
    /// reserved, even for a lane whose agent could take it.
    #[test]
    fn an_expired_dispatch_request_is_refused_unprocessed() {
        let r = rig();
        // Filed and aged while the lane's shell is bare, so no pass can take it before then.
        r.shell(MAIN, SessionState::Idle);
        let req = r.sb.file_dispatch_request(KEY, 1, MAIN, "bravo").unwrap();
        rusqlite::Connection::open(r.sb.task_db(KEY))
            .unwrap()
            .execute(
                "UPDATE dispatch_requests SET created_at = datetime('now', '-11 minutes') \
                 WHERE id = ?1",
                [req],
            )
            .unwrap();
        r.runs(CLAUDE);
        r.host.clear();
        r.b.poll_sessions_once();
        assert_eq!(
            r.request_row(req),
            (
                "refused".into(),
                "expired: no running Keitora app picked it up in time".into()
            )
        );
        assert!(r.typed().is_empty(), "{:?}", r.typed());
        let t = block_on(r.store().get(1)).unwrap().unwrap();
        assert_eq!(t.task.assigned_to, None, "nothing reserved");
    }

    /// An app that went away (its heartbeat long stale) no longer holds the requests back.
    #[test]
    fn an_app_that_exited_lets_this_one_serve_again() {
        let (r, req) = agent_lane_with_request();
        let gone = keitora_tasks::now_ms() - 10 * keitora_tasks::STATUS_FRESH_MS;
        drop(app_held_at(&r.status_db(), gone));
        r.b.poll_sessions_once();
        assert_eq!(r.request_row(req), ("applied".into(), String::new()));
    }
}
