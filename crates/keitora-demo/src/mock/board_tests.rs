//! The mock's task store: the board snapshot, dispatch, claim and release, the agent's
//! claim, the knobs, and the rail's view of the store.

use std::time::Duration;

use futures::executor::{block_on, LocalPool};
use futures::task::LocalSpawnExt;
use keitora_surfaces::tasks::{BoardSnapshot, ClaimOutcome, TaskStatus, TaskWithDeps};

use keitora_surfaces::{EventReceiver, Events as _, Projects as _, Sessions as _, Tasks as _};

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

fn board(m: &Demo) -> BoardSnapshot {
    block_on(m.board_snapshot()).unwrap()
}

fn task(m: &Demo, id: i64) -> TaskWithDeps {
    board(m).tasks.into_iter().find(|t| t.id == id).unwrap()
}

fn sent(m: &Demo) -> Vec<(i64, String)> {
    board(m)
        .reservations
        .into_iter()
        .map(|r| (r.task_id, r.worktree))
        .collect()
}

fn state(m: &Demo, wt: &str) -> SessionState {
    block_on(m.sessions_list())
        .unwrap()
        .into_iter()
        .find(|s| s.worktree == wt)
        .unwrap()
        .state
}

fn refusal<T: std::fmt::Debug>(r: Result<T, BackendError>) -> String {
    match r.unwrap_err() {
        BackendError::Invalid(m) => m,
        e => panic!("not a refusal: {e:?}"),
    }
}

/// The rail's active tasks and session pointers match the board's active cards.
fn assert_rail_matches_board(m: &Demo) {
    let b = board(m);
    let mut want: Vec<(String, i64)> = Vec::new();
    for t in b.tasks.iter().filter(|t| t.status == TaskStatus::Active) {
        let wt = t.assigned_to.clone().unwrap();
        match want.iter_mut().find(|(w, _)| *w == wt) {
            Some(slot) => slot.1 = slot.1.min(t.id),
            None => want.push((wt, t.id)),
        }
    }
    want.sort();
    let got: Vec<(String, i64)> = block_on(m.active_tasks())
        .unwrap()
        .into_iter()
        .map(|a| (a.worktree, a.id))
        .collect();
    assert_eq!(got, want, "active tasks");
    for s in block_on(m.sessions_list()).unwrap() {
        let expect = want
            .iter()
            .find(|(w, _)| *w == s.worktree)
            .map(|(_, id)| *id);
        assert_eq!(s.current_task_id, expect, "current task of {}", s.worktree);
    }
    // The overview agrees with the active-project reads.
    let ov = block_on(m.projects_overview()).unwrap();
    let mine = ov.iter().find(|o| o.resolved_name == b.project).unwrap();
    assert_eq!(mine.active_tasks, block_on(m.active_tasks()).unwrap());
}

// ── Reads ────────────────────────────────────────────────────────────────────

#[test]
fn the_snapshot_is_the_active_projects_board_stamped_with_its_name() {
    let (m, _) = mock("normal");
    let b = board(&m);
    assert_eq!(b.project, "my-game");
    assert_eq!(b.tasks.len(), 13, "the backlog task is left off the board");
    assert_eq!(sent(&m), [(17, "alpha".to_string())]);
    // The blocked card carries its edge, and its blocker the reverse one.
    let t21 = task(&m, 21);
    assert_eq!(t21.blocked_by, [18]);
    assert_eq!(task(&m, 18).blocks, [21]);
    assert_rail_matches_board(&m);
}

#[test]
fn the_stamp_follows_project_switches_and_the_resolved_name() {
    let (m, _) = mock("normal");
    let r0 = board(&m);
    block_on(m.set_active_project("proj")).unwrap();
    assert_eq!(board(&m).project, "proj-core");
    assert_ne!(board(&m), r0, "a switch moves the board");
    block_on(m.set_active_project("my-game")).unwrap();
    assert_eq!(board(&m).project, "my-game");
    assert_eq!(board(&m).tasks.len(), 13);
}

#[test]
fn a_cold_switch_serves_the_old_board_stamped_with_the_old_project() {
    let (m, _) = mock("normal");
    m.set_cold_ticks(2);
    block_on(m.set_active_project("proj")).unwrap();
    // Still the old project's board: its stamp is what lets the board drop it.
    assert_eq!(board(&m).project, "my-game");
    m.tick();
    m.tick();
    assert_eq!(board(&m).project, "proj-core");
}

#[test]
fn before_the_first_project_is_ready_there_is_no_board() {
    let (m, _) = mock("cold");
    assert!(matches!(
        block_on(m.board_snapshot()),
        Err(BackendError::Unavailable(_))
    ));
    assert!(matches!(
        block_on(m.dispatch_apply("main", 1)),
        Err(BackendError::Unavailable(_))
    ));
}

#[test]
fn the_board_moves_with_every_change_and_only_then() {
    let (m, _) = mock("normal");
    let r0 = board(&m);
    board(&m);
    assert_eq!(board(&m), r0);
    block_on(m.task_release(15)).unwrap();
    let r1 = board(&m);
    assert_ne!(r1, r0);
    // A refusal changes nothing.
    assert!(block_on(m.task_release(9)).is_err());
    assert_eq!(board(&m), r1);
}

// ── Dispatch ─────────────────────────────────────────────────────────────────

#[test]
fn dispatch_to_an_idle_worktree_reserves_injects_and_stays_open() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let out = block_on(m.dispatch_apply("bravo", 18)).unwrap();
    assert!(out.dispatched);
    assert_eq!(out.reason, None);
    let t = task(&m, 18);
    assert_eq!(t.status, TaskStatus::Open);
    assert_eq!(t.assigned_to.as_deref(), Some("bravo"));
    assert!(sent(&m).contains(&(18, "bravo".to_string())));
    assert_eq!(
        m.typed_prompts(),
        [TypedPrompt {
            project: "my-game".into(),
            worktree: "bravo".into(),
            task_id: 18,
            text: "Work on task #18: Crash on level load".into(),
        }]
    );
    // The agent started a turn on it.
    assert_eq!(state(&m, "bravo"), SessionState::Busy);
    let ev = drain(&mut rx);
    assert_eq!(ev, [Event::TasksChanged, Event::SessionsChanged]);
    assert_eq!(
        m.action_log().last().unwrap().action,
        Action::DispatchApply {
            worktree: "bravo".into(),
            task_id: 18
        }
    );
    assert_rail_matches_board(&m);
}

#[test]
fn dispatch_to_a_busy_or_waiting_worktree_queues_without_a_reservation() {
    let (m, _) = mock("normal");
    let out = block_on(m.dispatch_apply("main", 19)).unwrap();
    assert!(!out.dispatched);
    assert_eq!(out.reason.as_deref(), Some("main busy — reserved"));
    let out = block_on(m.dispatch_apply("alpha", 20)).unwrap();
    assert!(!out.dispatched);
    for (id, wt) in [(19, "main"), (20, "alpha")] {
        let t = task(&m, id);
        assert_eq!(t.status, TaskStatus::Open);
        assert_eq!(t.assigned_to.as_deref(), Some(wt));
    }
    assert_eq!(sent(&m), [(17, "alpha".to_string())]);
    assert!(m.typed_prompts().is_empty());
}

#[test]
fn dispatch_to_a_terminated_worktree_queues_and_says_so() {
    let (m, _) = mock("normal");
    let out = block_on(m.dispatch_apply("charlie", 22)).unwrap();
    assert!(!out.dispatched);
    assert_eq!(
        out.reason.as_deref(),
        Some("charlie is terminated — reserved")
    );
    assert_eq!(task(&m, 22).assigned_to.as_deref(), Some("charlie"));
}

#[test]
fn the_ready_card_dispatches_onto_its_own_idle_lane() {
    let (m, _) = mock("normal");
    let out = block_on(m.dispatch_apply("bravo", 16)).unwrap();
    assert!(out.dispatched && out.reason.is_none());
    assert!(sent(&m).contains(&(16, "bravo".to_string())));
}

#[test]
fn a_second_dispatch_of_a_sent_card_is_an_idempotent_noop() {
    let (m, _) = mock("normal");
    let r0 = board(&m);
    let mut rx = m.subscribe();
    let out = block_on(m.dispatch_apply("alpha", 17)).unwrap();
    assert!(out.dispatched);
    assert_eq!(out.reason.as_deref(), Some("already dispatched"));
    assert_eq!(board(&m), r0);
    assert!(drain(&mut rx).is_empty());
    assert!(m.typed_prompts().is_empty());
}

#[test]
fn redispatching_a_card_reserved_elsewhere_is_refused() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let msg = refusal(block_on(m.dispatch_apply("bravo", 15)));
    assert_eq!(msg, "task #15 is already assigned to @main");
    // Sent cards too.
    let msg = refusal(block_on(m.dispatch_apply("main", 17)));
    assert_eq!(msg, "task #17 is already assigned to @alpha");
    assert_eq!(task(&m, 15).assigned_to.as_deref(), Some("main"));
    assert!(drain(&mut rx).is_empty(), "a refusal emits nothing");
}

#[test]
fn an_unknown_worktree_is_invalid_and_an_unknown_task_not_found() {
    let (m, _) = mock("normal");
    assert!(matches!(
        block_on(m.dispatch_apply("zulu", 18)),
        Err(BackendError::Invalid(_))
    ));
    assert!(matches!(
        block_on(m.dispatch_apply("bravo", 999)),
        Err(BackendError::NotFound(_))
    ));
}

// ── The agent's claim ────────────────────────────────────────────────────────

#[test]
fn the_agent_claims_an_injected_task_a_few_ticks_later() {
    let (m, _) = mock("normal");
    block_on(m.dispatch_apply("bravo", 18)).unwrap();
    let mut rx = m.subscribe();
    for _ in 1..CLAIM_TICKS {
        m.tick();
    }
    assert_eq!(task(&m, 18).status, TaskStatus::Open);
    drain(&mut rx);
    m.tick();
    let t = task(&m, 18);
    assert_eq!(t.status, TaskStatus::Active);
    assert_eq!(t.assigned_to.as_deref(), Some("bravo"));
    assert!(!sent(&m).iter().any(|(id, _)| *id == 18));
    let ev = drain(&mut rx);
    assert!(ev.contains(&Event::TasksChanged));
    assert!(ev.contains(&Event::SessionsChanged));
    assert_rail_matches_board(&m);
    let bravo = block_on(m.sessions_list())
        .unwrap()
        .into_iter()
        .find(|s| s.worktree == "bravo")
        .unwrap();
    assert_eq!(bravo.current_task_id, Some(18));
}

#[test]
fn a_test_can_make_the_agent_claim_now() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    m.agent_claims(17).unwrap();
    assert_eq!(task(&m, 17).status, TaskStatus::Active);
    assert!(sent(&m).is_empty());
    assert_eq!(
        drain(&mut rx),
        [Event::TasksChanged, Event::SessionsChanged]
    );
    assert_rail_matches_board(&m);
    // Only an open card reserved to a worktree can be claimed by its agent.
    assert_eq!(
        m.agent_claims(18).unwrap_err().message(),
        "task #18 is not reserved to a worktree"
    );
    assert_eq!(
        m.agent_claims(12).unwrap_err().message(),
        "task #12 is not open (it is active)"
    );
    assert!(drain(&mut rx).is_empty());
}

#[test]
fn releasing_an_injected_task_cancels_its_claim() {
    let (m, _) = mock("normal");
    block_on(m.dispatch_apply("bravo", 18)).unwrap();
    block_on(m.task_release(18)).unwrap();
    for _ in 0..CLAIM_TICKS + 1 {
        m.tick();
    }
    let t = task(&m, 18);
    assert_eq!(t.status, TaskStatus::Open);
    assert_eq!(t.assigned_to, None);
}

#[test]
fn fixture_reservations_wait_for_a_claim() {
    let (m, _) = mock("normal");
    for _ in 0..8 {
        m.tick();
    }
    assert_eq!(sent(&m), [(17, "alpha".to_string())]);
}

// ── Claim and release ────────────────────────────────────────────────────────

#[test]
fn claim_follows_the_real_outcomes() {
    let (m, _) = mock("normal");
    let c = block_on(m.task_claim(19, "bravo")).unwrap();
    assert_eq!(c.outcome, ClaimOutcome::Claimed);
    assert_eq!(c.task.status, TaskStatus::Active);
    assert_eq!(c.task.assigned_to.as_deref(), Some("bravo"));
    let again = block_on(m.task_claim(19, "bravo")).unwrap();
    assert_eq!(again.outcome, ClaimOutcome::AlreadyYours);
    // A card queued on the actor's own lane is already theirs.
    let mine = block_on(m.task_claim(16, "bravo")).unwrap();
    assert_eq!(mine.outcome, ClaimOutcome::AlreadyYours);
    assert_eq!(task(&m, 16).status, TaskStatus::Active);
    assert_rail_matches_board(&m);
}

#[test]
fn claiming_a_sent_card_drops_its_reservation() {
    let (m, _) = mock("normal");
    block_on(m.task_claim(17, "alpha")).unwrap();
    assert!(sent(&m).is_empty());
}

#[test]
fn release_returns_a_card_to_open() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    for id in [15, 12, 17] {
        block_on(m.task_release(id)).unwrap();
        let t = task(&m, id);
        assert_eq!(t.status, TaskStatus::Open, "#{id}");
        assert_eq!(t.assigned_to, None, "#{id}");
    }
    assert!(sent(&m).is_empty());
    let ev = drain(&mut rx);
    assert_eq!(ev.len(), 6);
    assert!(ev
        .chunks(2)
        .all(|c| c == [Event::TasksChanged, Event::SessionsChanged]));
    // Releasing main's active task clears the rail's pointer.
    assert_rail_matches_board(&m);
    assert!(!block_on(m.active_tasks())
        .unwrap()
        .iter()
        .any(|a| a.worktree == "main"));
}

#[test]
fn fail_next_fails_a_dispatch_without_touching_the_store() {
    let (m, _) = mock("normal");
    m.fail_next(ActionKind::DispatchApply);
    let r0 = board(&m);
    assert!(matches!(
        block_on(m.dispatch_apply("bravo", 18)),
        Err(BackendError::Failed(_))
    ));
    assert_eq!(task(&m, 18).assigned_to, None);
    assert_eq!(board(&m), r0);
    assert!(m.action_log().last().unwrap().failed);
    // Armed once.
    assert!(block_on(m.dispatch_apply("bravo", 18)).is_ok());
}

#[test]
fn refuse_next_answers_its_errors_in_order_without_touching_the_store() {
    let (m, _) = mock("normal");
    m.refuse_next(
        ActionKind::DispatchApply,
        BackendError::Unavailable("not yet".into()),
    );
    m.refuse_next(
        ActionKind::DispatchApply,
        BackendError::Invalid("never".into()),
    );
    let r0 = board(&m);
    assert_eq!(
        block_on(m.dispatch_apply("bravo", 18)).unwrap_err(),
        BackendError::Unavailable("not yet".into())
    );
    assert_eq!(
        block_on(m.dispatch_apply("bravo", 18)).unwrap_err(),
        BackendError::Invalid("never".into())
    );
    assert_eq!(task(&m, 18).assigned_to, None);
    assert_eq!(board(&m), r0);
    assert!(m.action_log().last().unwrap().failed);
    assert!(block_on(m.dispatch_apply("bravo", 18)).is_ok());
}

#[test]
fn delay_holds_a_release_and_a_claim_until_the_timer_fires() {
    let (m, timer) = mock("normal");
    m.delay(ActionKind::TaskRelease, Duration::from_millis(400));
    m.fail_next(ActionKind::TaskClaim);
    let mut pool = LocalPool::new();
    let fut = m.task_release(15);
    pool.spawner()
        .spawn_local(async move {
            fut.await.unwrap();
        })
        .unwrap();
    pool.run_until_stalled();
    assert_eq!(task(&m, 15).assigned_to.as_deref(), Some("main"));
    timer.advance(Duration::from_millis(400));
    pool.run_until_stalled();
    assert_eq!(task(&m, 15).assigned_to, None);
    assert!(block_on(m.task_claim(19, "bravo")).is_err());
    assert_eq!(task(&m, 19).status, TaskStatus::Open);
}

// ── The rail stays one with the store ────────────────────────────────────────

#[test]
fn the_rail_follows_every_kind_of_change() {
    let (m, _) = mock("normal");
    block_on(m.dispatch_apply("bravo", 18)).unwrap();
    assert_rail_matches_board(&m);
    m.agent_claims(18).unwrap();
    assert_rail_matches_board(&m);
    block_on(m.task_claim(20, "alpha")).unwrap();
    assert_rail_matches_board(&m);
    block_on(m.task_release(14)).unwrap();
    assert_rail_matches_board(&m);
    // alpha's lowest active task is now 20.
    let alpha = block_on(m.active_tasks())
        .unwrap()
        .into_iter()
        .find(|a| a.worktree == "alpha")
        .unwrap();
    assert_eq!(alpha.id, 20);
}

#[test]
fn the_large_board_dispatches_too() {
    let (m, _) = mock("large");
    let b = board(&m);
    assert_eq!(b.project, "proj-01");
    assert_eq!(
        b.tasks.len(),
        194,
        "the large board's backlog tasks are left off"
    );
    assert_rail_matches_board(&m);
    let open = b
        .tasks
        .iter()
        .find(|t| t.status == TaskStatus::Open && t.assigned_to.is_none() && !t.is_blocked())
        .unwrap()
        .id;
    let idle = block_on(m.sessions_list())
        .unwrap()
        .into_iter()
        .find(|s| s.state == SessionState::Idle)
        .unwrap()
        .worktree;
    assert!(block_on(m.dispatch_apply(&idle, open)).unwrap().dispatched);
}

// ── The inspector's and the task form's calls ────────────────────────────────

use keitora_surfaces::tasks::{Priority, TaskDetail, TaskUpdatePatch};

fn detail(m: &Demo, id: i64) -> TaskDetail {
    block_on(m.task_get(id)).unwrap().unwrap()
}

/// The activity's actions, newest first.
fn actions_of(m: &Demo, id: i64) -> Vec<(String, String, String)> {
    detail(m, id)
        .logs
        .into_iter()
        .map(|l| (l.action, l.worktree, l.detail))
        .collect()
}

fn entry(action: &str, worktree: &str, detail: &str) -> (String, String, String) {
    (action.into(), worktree.into(), detail.into())
}

#[test]
fn dependencies_are_edges_with_the_lists_derived_from_them() {
    let (m, _) = mock("normal");
    // #21 waits on #18, which waits on the finished #9.
    assert_eq!(task(&m, 21).blocked_by, [18]);
    assert!(
        task(&m, 18).blocked_by.is_empty(),
        "a done dependency doesn't block"
    );
    assert_eq!(task(&m, 18).blocks, [21]);
    assert_eq!(task(&m, 9).blocks, [18]);
}

#[test]
fn a_detail_carries_the_dependency_tree_and_the_activity() {
    let (m, _) = mock("normal");
    let d = detail(&m, 21);
    assert_eq!(d.task.id, 21);
    let tree: Vec<(i64, u32, TaskStatus)> =
        d.deps.iter().map(|n| (n.id, n.depth, n.status)).collect();
    assert_eq!(tree, [(18, 1, TaskStatus::Open), (9, 2, TaskStatus::Done)]);
    assert_eq!(
        actions_of(&m, 12),
        [
            entry("updated", "main", "priority"),
            entry("claimed", "main", ""),
            entry("created", "keitora", "Speed up the asset cooker"),
        ]
    );
    assert!(detail(&m, 22).deps.is_empty() && detail(&m, 22).logs.is_empty());
    assert_eq!(block_on(m.task_get(999)).unwrap(), None);
}

#[test]
fn task_gets_can_be_held_failed_and_counted() {
    let (m, _) = mock("normal");
    m.fail_next_task_get();
    assert!(block_on(m.task_get(21)).is_err());
    assert!(block_on(m.task_get(21)).is_ok());
    // A held read answers from the state at the call, delivered on release.
    m.hold_task_gets();
    let held = m.task_get(22);
    block_on(m.task_update(
        22,
        TaskUpdatePatch {
            title: Some("Changed".into()),
            ..Default::default()
        },
    ))
    .unwrap();
    m.release_task_gets();
    assert_eq!(
        block_on(held).unwrap().unwrap().task.title,
        "Sketch the photo mode"
    );
    assert_eq!(m.task_gets(), 3);
    // Reads aren't actions.
    assert!(m
        .action_log()
        .iter()
        .all(|l| l.action.kind() == ActionKind::TaskUpdate));
}

#[test]
fn done_finishes_the_actor_s_task_and_names_what_it_unblocked() {
    let (m, _) = mock("normal");
    block_on(m.task_claim(18, "alpha")).unwrap();
    let mut rx = m.subscribe();
    let before = board(&m);
    let r = block_on(m.task_done(18, "alpha")).unwrap();
    assert_eq!(
        (r.task.status, r.unblocked.as_slice()),
        (TaskStatus::Done, &[21][..])
    );
    assert!(task(&m, 21).blocked_by.is_empty());
    assert_ne!(board(&m), before);
    assert!(drain(&mut rx).contains(&Event::TasksChanged));
    assert_eq!(
        actions_of(&m, 18)[..2],
        [
            entry("status_changed", "alpha", "done"),
            entry("claimed", "alpha", ""),
        ]
    );
    // A dependency now done shows as such in the dependent's tree.
    assert_eq!(detail(&m, 21).deps[0].status, TaskStatus::Done);
}

#[test]
fn done_is_fine_when_already_done_and_refused_off_the_actor_s_task() {
    let (m, _) = mock("normal");
    assert!(matches!(
        block_on(m.task_done(14, "bravo")),
        Err(BackendError::Invalid(_))
    ));
    assert_eq!(task(&m, 14).status, TaskStatus::Active);
    let r = block_on(m.task_done(9, "anyone")).unwrap();
    assert!(r.unblocked.is_empty());
    match block_on(m.task_done(999, "alpha")) {
        Err(BackendError::NotFound(msg)) => assert_eq!(msg, "task #999 not found"),
        r => panic!("{r:?}"),
    }
}

#[test]
fn unclaim_gives_the_actor_s_task_back() {
    let (m, _) = mock("normal");
    assert_eq!(
        refusal(block_on(m.task_unclaim(14, "bravo"))),
        "task #14 is not assigned to @bravo"
    );
    block_on(m.task_unclaim(14, "alpha")).unwrap();
    let t = task(&m, 14);
    assert_eq!(
        (t.status, t.assigned_to.as_deref()),
        (TaskStatus::Open, None)
    );
    assert_eq!(actions_of(&m, 14)[0], entry("unclaimed", "alpha", ""));
}

#[test]
fn update_sets_the_given_fields_and_logs_their_names() {
    let (m, _) = mock("normal");
    assert_eq!(
        refusal(block_on(m.task_update(22, TaskUpdatePatch::default()))),
        "nothing to update"
    );
    let patch = TaskUpdatePatch {
        title: Some("Sketch the photo mode UI".into()),
        description: Some("Mock up the HUD.".into()),
        priority: Some(Priority::High),
        ..Default::default()
    };
    block_on(m.task_update(22, patch)).unwrap();
    let t = task(&m, 22);
    assert_eq!(
        (t.title.as_str(), t.description.as_str(), t.priority),
        (
            "Sketch the photo mode UI",
            "Mock up the HUD.",
            Priority::High
        )
    );
    assert_eq!(
        actions_of(&m, 22)[0],
        entry("updated", "keitora", "title, description, priority")
    );
    // Sent unchanged, it still logs.
    let same = TaskUpdatePatch {
        title: Some("Sketch the photo mode UI".into()),
        ..Default::default()
    };
    block_on(m.task_update(22, same)).unwrap();
    assert_eq!(actions_of(&m, 22).len(), 2);
}

#[test]
fn delete_refuses_a_task_others_depend_on() {
    let (m, _) = mock("normal");
    assert_eq!(
        refusal(block_on(m.task_delete(18))),
        "task 18 is depended on by [21]"
    );
    // A done dependency still counts.
    assert_eq!(
        refusal(block_on(m.task_delete(9))),
        "task 9 is depended on by [18]"
    );
    // A reserved task goes with its reservation.
    assert!(sent(&m).iter().any(|(id, _)| *id == 17));
    block_on(m.task_delete(17)).unwrap();
    assert!(board(&m).tasks.iter().all(|t| t.id != 17));
    assert!(sent(&m).iter().all(|(id, _)| *id != 17));
    // Deleting the dependent frees the dependency.
    block_on(m.task_delete(21)).unwrap();
    assert!(task(&m, 18).blocks.is_empty());
    block_on(m.task_delete(18)).unwrap();
}

#[test]
fn a_new_task_is_open_with_a_fresh_id() {
    let (m, _) = mock("normal");
    let mut rx = m.subscribe();
    let t = block_on(m.task_new(
        "Write the patch notes",
        "For the next build.",
        Priority::Low,
        vec!["docs".into()],
    ))
    .unwrap();
    assert_eq!(t.id, 25);
    assert_eq!(
        (
            t.status,
            t.priority,
            t.created_by.as_deref(),
            t.tags.as_slice()
        ),
        (
            TaskStatus::Open,
            Priority::Low,
            Some("keitora"),
            &["docs".to_string()][..]
        )
    );
    assert!(board(&m).tasks.iter().any(|x| x.id == 25));
    assert!(drain(&mut rx).contains(&Event::TasksChanged));
    assert_eq!(
        actions_of(&m, 25),
        [entry("created", "keitora", "Write the patch notes")]
    );
    // Ids aren't reused after a delete.
    block_on(m.task_delete(25)).unwrap();
    let again = block_on(m.task_new("Again", "", Priority::Normal, Vec::new())).unwrap();
    assert_eq!(again.id, 26);
}

#[test]
fn claim_dispatch_and_release_leave_activity() {
    let (m, _) = mock("normal");
    block_on(m.task_claim(19, "bravo")).unwrap();
    assert_eq!(actions_of(&m, 19)[0], entry("claimed", "bravo", ""));
    block_on(m.task_release(19)).unwrap();
    assert_eq!(actions_of(&m, 19)[0], entry("released", "keitora", ""));
    block_on(m.dispatch_apply("bravo", 20)).unwrap();
    assert_eq!(
        actions_of(&m, 20)[0],
        entry("assigned", "keitora", "to @bravo")
    );
}

#[test]
fn the_task_writes_can_be_failed() {
    let (m, _) = mock("normal");
    for kind in [
        ActionKind::TaskNew,
        ActionKind::TaskUpdate,
        ActionKind::TaskDone,
        ActionKind::TaskUnclaim,
        ActionKind::TaskDelete,
    ] {
        m.fail_next(kind);
    }
    let patch = TaskUpdatePatch {
        title: Some("x".into()),
        ..Default::default()
    };
    assert!(block_on(m.task_new("x", "", Priority::Normal, Vec::new())).is_err());
    assert!(block_on(m.task_update(22, patch)).is_err());
    assert!(block_on(m.task_done(14, "alpha")).is_err());
    assert!(block_on(m.task_unclaim(14, "alpha")).is_err());
    assert!(block_on(m.task_delete(22)).is_err());
    // Nothing changed.
    assert_eq!(task(&m, 14).status, TaskStatus::Active);
    assert!(board(&m).tasks.iter().any(|t| t.id == 22));
    assert_eq!(m.action_log().len(), 5);
}
