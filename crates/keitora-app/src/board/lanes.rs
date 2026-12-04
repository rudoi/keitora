//! The board's lanes: `buildLanes` (`src/components/board/useBoardLanes.ts`), the lane
//! header's `laneStatusText` (`LaneHeader.tsx`), `frontReservedByWorktree` (`Board.tsx`)
//! and `cardDecorators` (`board/cardHelpers.ts`).

use std::collections::{HashMap, HashSet};

use keitora_surfaces::tasks::{Reservation, TaskStatus, TaskWithDeps};
use keitora_surfaces::{SessionState, WorktreeSession};

/// The Open lane's key.
pub const OPEN_LANE: &str = "open";
/// The Done lane's key.
pub const DONE_LANE: &str = "done";

/// Which kind of lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LaneKind {
    /// The Open lane: open or active tasks with no known assignee.
    Unassigned,
    Worktree,
    /// Done and cancelled tasks.
    Done,
}

/// One lane of the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    /// `open`, `done`, or the worktree's name.
    pub key: String,
    pub kind: LaneKind,
    pub label: String,
    pub tasks: Vec<TaskWithDeps>,
    /// The worktree's session row, when it has one.
    pub session: Option<WorktreeSession>,
    pub count: usize,
    /// A worktree lane with no tasks whose session is absent or offline.
    pub is_empty_offline: bool,
}

impl Lane {
    /// The lane's session state; a missing session reads as offline.
    pub fn state(&self) -> SessionState {
        self.session
            .as_ref()
            .map_or(SessionState::Offline, |s| s.state)
    }
}

/// A worktree's session state from `sessions`; absent is offline.
pub fn session_state(sessions: &HashMap<String, WorktreeSession>, worktree: &str) -> SessionState {
    sessions
        .get(worktree)
        .map_or(SessionState::Offline, |s| s.state)
}

/// Lanes from tasks, worktrees and sessions: Open, then each worktree in
/// `worktree_names` order (offline ones included), then Done.
///
/// - backlog → left out entirely;
/// - done or cancelled → Done;
/// - assigned to a known worktree → that worktree's lane, active tasks first (the sort
///   is stable, so the rest keep their order);
/// - anything else → Open.
pub fn build_lanes(
    tasks: &[TaskWithDeps],
    worktree_names: &[String],
    sessions: &HashMap<String, WorktreeSession>,
) -> Vec<Lane> {
    let mut unassigned = Vec::new();
    let mut done = Vec::new();
    let mut by_wt: HashMap<&str, Vec<TaskWithDeps>> = worktree_names
        .iter()
        .map(|n| (n.as_str(), Vec::new()))
        .collect();

    for t in tasks {
        match t.status {
            TaskStatus::Done | TaskStatus::Cancelled => done.push(t.clone()),
            TaskStatus::Backlog => {}
            TaskStatus::Open | TaskStatus::Active => {
                match t.assigned_to.as_deref().and_then(|a| by_wt.get_mut(a)) {
                    Some(lane) => lane.push(t.clone()),
                    None => unassigned.push(t.clone()),
                }
            }
        }
    }

    let mut lanes = Vec::with_capacity(worktree_names.len() + 2);
    let count = unassigned.len();
    lanes.push(Lane {
        key: OPEN_LANE.to_string(),
        kind: LaneKind::Unassigned,
        label: "Open".to_string(),
        tasks: unassigned,
        session: None,
        count,
        is_empty_offline: false,
    });
    for n in worktree_names {
        let mut wt_tasks = by_wt.remove(n.as_str()).unwrap_or_default();
        wt_tasks.sort_by_key(|t| t.status != TaskStatus::Active);
        let session = sessions.get(n).cloned();
        let offline = session
            .as_ref()
            .is_none_or(|s| s.state == SessionState::Offline);
        lanes.push(Lane {
            key: n.clone(),
            kind: LaneKind::Worktree,
            label: n.clone(),
            count: wt_tasks.len(),
            is_empty_offline: wt_tasks.is_empty() && offline,
            tasks: wt_tasks,
            session,
        });
    }
    let count = done.len();
    lanes.push(Lane {
        key: DONE_LANE.to_string(),
        kind: LaneKind::Done,
        label: "Done".to_string(),
        tasks: done,
        session: None,
        count,
        is_empty_offline: false,
    });
    lanes
}

/// A worktree lane's queue depth: its reserved (open and assigned to it) tasks.
fn queued_count(lane: &Lane) -> usize {
    lane.tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Open && t.assigned_to.as_deref() == Some(&lane.key))
        .count()
}

/// The lane header's plain-language status line.
pub fn lane_status_text(lane: &Lane) -> String {
    match lane.kind {
        LaneKind::Unassigned => return "unassigned · drag to a worktree".to_string(),
        LaneKind::Done => return "completed".to_string(),
        LaneKind::Worktree => {}
    }
    let q = queued_count(lane);
    match lane.state() {
        SessionState::Idle => "idle · ready".to_string(),
        SessionState::Busy if q > 0 => format!("busy · {q} queued"),
        SessionState::Busy => "busy".to_string(),
        SessionState::Waiting if q > 0 => format!("waiting · {q} queued"),
        SessionState::Waiting => "waiting".to_string(),
        SessionState::Offline => "offline".to_string(),
    }
}

/// Per worktree lane, the id of its front reserved (open and assigned) card: highest
/// priority, then lowest id. Only that card turns into a live `Dispatch ↵` when its
/// worktree is idle; the rest stay `queued`.
pub fn front_reserved_by_worktree(lanes: &[Lane]) -> HashMap<String, i64> {
    lanes
        .iter()
        .filter(|l| l.kind == LaneKind::Worktree)
        .filter_map(|lane| {
            lane.tasks
                .iter()
                .filter(|t| {
                    t.status == TaskStatus::Open && t.assigned_to.as_deref() == Some(&lane.key)
                })
                .min_by_key(|t| (t.priority.rank(), t.id))
                .map(|t| (lane.key.clone(), t.id))
        })
        .collect()
}

/// The `(task_id, worktree)` pairs already dispatched (the cards that show `sent ✓`).
pub fn dispatched_set(reservations: &[Reservation]) -> HashSet<(i64, String)> {
    reservations
        .iter()
        .map(|r| (r.task_id, r.worktree.clone()))
        .collect()
}

/// What a worktree lane confers on one of its cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardDecorators {
    /// The lane's front reserved card, on an idle lane: it shows `Dispatch ↵`.
    pub is_front_reserved: bool,
    /// Already dispatched and still reserved here: it shows `sent ✓`.
    pub already_dispatched: bool,
}

/// The decorators `lane` confers on `t`. Open and Done never reserve or dispatch, so
/// both flags are false there.
pub fn card_decorators(
    t: &TaskWithDeps,
    lane: &Lane,
    front_reserved: &HashMap<String, i64>,
    sessions: &HashMap<String, WorktreeSession>,
    dispatched: &HashSet<(i64, String)>,
) -> CardDecorators {
    if lane.kind != LaneKind::Worktree {
        return CardDecorators::default();
    }
    CardDecorators {
        is_front_reserved: front_reserved.get(&lane.key) == Some(&t.id)
            && session_state(sessions, &lane.key) == SessionState::Idle,
        already_dispatched: dispatched.contains(&(t.id, lane.key.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::{Priority, Task};

    fn task(id: i64, status: TaskStatus, assigned_to: Option<&str>) -> TaskWithDeps {
        let mut t = Task::new(id, &format!("Task {id}"), status);
        t.assigned_to = assigned_to.map(String::from);
        t.created_at = "2026-01-01 00:00:00".into();
        t.updated_at = "2026-01-01 00:00:00".into();
        TaskWithDeps::new(t)
    }

    fn session(worktree: &str, state: SessionState) -> WorktreeSession {
        let mut s = WorktreeSession::new("test-project", worktree, state);
        s.last_heartbeat = "2026-01-01 00:00:00".into();
        s
    }

    fn sessions(rows: &[(&str, SessionState)]) -> HashMap<String, WorktreeSession> {
        rows.iter()
            .map(|(w, st)| (w.to_string(), session(w, *st)))
            .collect()
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    fn no_sessions() -> HashMap<String, WorktreeSession> {
        HashMap::new()
    }

    fn lane<'a>(lanes: &'a [Lane], key: &str) -> &'a Lane {
        lanes.iter().find(|l| l.key == key).unwrap()
    }

    fn kind(lanes: &[Lane], k: LaneKind) -> &Lane {
        lanes.iter().find(|l| l.kind == k).unwrap()
    }

    fn ids(l: &Lane) -> Vec<i64> {
        l.tasks.iter().map(|t| t.id).collect()
    }

    use SessionState::{Busy, Idle, Offline, Waiting};
    use TaskStatus::{Active, Backlog, Cancelled, Done, Open};

    // ── buildLanes ───────────────────────────────────────────────────────────

    #[test]
    fn routes_an_assigned_task_to_its_worktree_lane() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-a"))],
            &names(&["wt-a", "wt-b"]),
            &no_sessions(),
        );
        assert_eq!(ids(lane(&lanes, "wt-a")), [1]);
    }

    #[test]
    fn routes_a_task_assigned_to_an_unknown_worktree_to_open() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-unknown"))],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert_eq!(ids(kind(&lanes, LaneKind::Unassigned)), [1]);
        assert!(lane(&lanes, "wt-a").tasks.is_empty());
    }

    #[test]
    fn routes_an_unassigned_open_task_to_open() {
        let lanes = build_lanes(&[task(2, Open, None)], &names(&["wt-a"]), &no_sessions());
        assert_eq!(kind(&lanes, LaneKind::Unassigned).tasks.len(), 1);
    }

    #[test]
    fn leaves_backlog_tasks_out_of_every_lane() {
        let lanes = build_lanes(
            &[task(1, Backlog, None), task(2, Backlog, Some("wt-a"))],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert!(lanes.iter().all(|l| l.tasks.is_empty()));
    }

    #[test]
    fn routes_done_tasks_to_done() {
        let lanes = build_lanes(&[task(1, Done, None)], &names(&["wt-a"]), &no_sessions());
        assert_eq!(ids(kind(&lanes, LaneKind::Done)), [1]);
    }

    #[test]
    fn routes_cancelled_tasks_to_done() {
        let lanes = build_lanes(
            &[task(1, Cancelled, None)],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert_eq!(kind(&lanes, LaneKind::Done).tasks.len(), 1);
    }

    #[test]
    fn orders_open_then_worktrees_in_input_order_then_done() {
        let lanes = build_lanes(&[], &names(&["wt-b", "wt-a"]), &no_sessions());
        let keys: Vec<&str> = lanes.iter().map(|l| l.key.as_str()).collect();
        assert_eq!(keys, ["open", "wt-b", "wt-a", "done"]);
    }

    #[test]
    fn keeps_worktree_input_order_with_tasks_present() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-z")), task(2, Open, Some("wt-a"))],
            &names(&["wt-z", "wt-a"]),
            &no_sessions(),
        );
        let keys: Vec<&str> = lanes.iter().map(|l| l.key.as_str()).collect();
        let pos = |k: &str| keys.iter().position(|x| *x == k).unwrap();
        assert!(pos("wt-z") < pos("wt-a"));
    }

    #[test]
    fn empty_offline_without_a_session() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &no_sessions());
        assert!(lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn empty_offline_with_an_offline_session() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &sessions(&[("wt-a", Offline)]));
        assert!(lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn not_empty_offline_with_tasks_even_offline() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-a"))],
            &names(&["wt-a"]),
            &sessions(&[("wt-a", Offline)]),
        );
        assert!(!lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn not_empty_offline_when_idle() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &sessions(&[("wt-a", Idle)]));
        assert!(!lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn not_empty_offline_when_busy() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &sessions(&[("wt-a", Busy)]));
        assert!(!lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn not_empty_offline_when_waiting() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &sessions(&[("wt-a", Waiting)]));
        assert!(!lane(&lanes, "wt-a").is_empty_offline);
    }

    #[test]
    fn open_and_done_are_never_empty_offline() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &no_sessions());
        assert!(!kind(&lanes, LaneKind::Unassigned).is_empty_offline);
        assert!(!kind(&lanes, LaneKind::Done).is_empty_offline);
    }

    #[test]
    fn attaches_the_session_to_its_worktree_lane() {
        let s = sessions(&[("wt-a", Idle)]);
        let lanes = build_lanes(&[], &names(&["wt-a"]), &s);
        assert_eq!(lane(&lanes, "wt-a").session.as_ref(), s.get("wt-a"));
    }

    #[test]
    fn leaves_the_session_empty_without_one() {
        let lanes = build_lanes(&[], &names(&["wt-a"]), &no_sessions());
        assert!(lane(&lanes, "wt-a").session.is_none());
    }

    #[test]
    fn count_is_the_lanes_task_count() {
        let lanes = build_lanes(
            &[
                task(1, Open, Some("wt-a")),
                task(2, Open, Some("wt-a")),
                task(3, Open, None),
            ],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert_eq!(lane(&lanes, "wt-a").count, 2);
        assert_eq!(kind(&lanes, LaneKind::Unassigned).count, 1);
    }

    #[test]
    fn active_tasks_lead_a_worktree_lane() {
        let lanes = build_lanes(
            &[
                task(1, Open, Some("wt-a")),
                task(2, Active, Some("wt-a")),
                task(3, Open, Some("wt-a")),
            ],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        let wt = lane(&lanes, "wt-a");
        assert_eq!(wt.tasks[0].id, 2);
        assert_eq!(wt.tasks[0].status, Active);
    }

    #[test]
    fn non_active_tasks_keep_their_order() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-a")), task(2, Open, Some("wt-a"))],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert_eq!(ids(lane(&lanes, "wt-a")), [1, 2]);
    }

    #[test]
    fn a_lane_with_only_an_active_task() {
        let lanes = build_lanes(
            &[task(1, Active, Some("wt-a"))],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        assert_eq!(lane(&lanes, "wt-a").tasks[0].id, 1);
    }

    // ── laneStatusText ───────────────────────────────────────────────────────

    fn mk_lane(
        key: &str,
        kind: LaneKind,
        state: Option<SessionState>,
        tasks: Vec<TaskWithDeps>,
    ) -> Lane {
        Lane {
            key: key.into(),
            kind,
            label: key.into(),
            count: tasks.len(),
            tasks,
            session: state.map(|s| WorktreeSession::new("p", key, s)),
            is_empty_offline: false,
        }
    }

    #[test]
    fn status_of_the_open_lane() {
        let l = mk_lane("open", LaneKind::Unassigned, None, vec![]);
        assert_eq!(lane_status_text(&l), "unassigned · drag to a worktree");
    }

    #[test]
    fn status_of_the_done_lane() {
        let l = mk_lane("done", LaneKind::Done, None, vec![]);
        assert_eq!(lane_status_text(&l), "completed");
    }

    #[test]
    fn status_of_an_idle_worktree() {
        let l = mk_lane("test", LaneKind::Worktree, Some(Idle), vec![]);
        assert_eq!(lane_status_text(&l), "idle · ready");
    }

    #[test]
    fn status_of_a_busy_worktree_with_no_queue() {
        let l = mk_lane("test", LaneKind::Worktree, Some(Busy), vec![]);
        assert_eq!(lane_status_text(&l), "busy");
    }

    #[test]
    fn status_of_a_busy_worktree_with_a_queue() {
        let l = mk_lane(
            "mywt",
            LaneKind::Worktree,
            Some(Busy),
            vec![
                task(1, Open, Some("mywt")),
                task(2, Open, Some("mywt")),
                // Active: not queued.
                task(3, Active, Some("mywt")),
            ],
        );
        assert_eq!(lane_status_text(&l), "busy · 2 queued");
    }

    #[test]
    fn status_of_a_waiting_worktree_with_a_queue() {
        let l = mk_lane(
            "mywt",
            LaneKind::Worktree,
            Some(Waiting),
            vec![task(1, Open, Some("mywt"))],
        );
        assert_eq!(lane_status_text(&l), "waiting · 1 queued");
    }

    #[test]
    fn status_without_a_session_is_offline() {
        let l = mk_lane("test", LaneKind::Worktree, None, vec![]);
        assert_eq!(lane_status_text(&l), "offline");
    }

    #[test]
    fn status_of_an_offline_session() {
        let l = mk_lane("test", LaneKind::Worktree, Some(Offline), vec![]);
        assert_eq!(lane_status_text(&l), "offline");
    }

    // ── frontReservedByWorktree ──────────────────────────────────────────────

    fn prio(mut t: TaskWithDeps, p: Priority) -> TaskWithDeps {
        t.task.priority = p;
        t
    }

    #[test]
    fn the_front_card_is_the_highest_priority_then_the_lowest_id() {
        let lanes = build_lanes(
            &[
                prio(task(5, Open, Some("wt-a")), Priority::Normal),
                prio(task(9, Open, Some("wt-a")), Priority::Urgent),
                prio(task(7, Open, Some("wt-a")), Priority::Urgent),
                prio(task(3, Open, Some("wt-b")), Priority::Low),
                prio(task(2, Open, Some("wt-b")), Priority::Low),
            ],
            &names(&["wt-a", "wt-b"]),
            &no_sessions(),
        );
        let front = front_reserved_by_worktree(&lanes);
        assert_eq!(front.get("wt-a"), Some(&7));
        assert_eq!(front.get("wt-b"), Some(&2));
    }

    #[test]
    fn the_front_card_ignores_active_and_lanes_without_reservations() {
        let lanes = build_lanes(
            &[
                prio(task(1, Active, Some("wt-a")), Priority::Urgent),
                prio(task(4, Open, Some("wt-a")), Priority::Low),
                task(6, Active, Some("wt-b")),
                prio(task(8, Open, None), Priority::Urgent),
            ],
            &names(&["wt-a", "wt-b", "wt-c"]),
            &no_sessions(),
        );
        let front = front_reserved_by_worktree(&lanes);
        assert_eq!(front.len(), 1, "{front:?}");
        assert_eq!(front.get("wt-a"), Some(&4));
    }

    // ── cardDecorators ───────────────────────────────────────────────────────

    #[test]
    fn the_front_card_on_an_idle_lane_is_ready() {
        let s = sessions(&[("wt-a", Idle), ("wt-b", Busy)]);
        let tasks = [
            task(1, Open, Some("wt-a")),
            task(2, Open, Some("wt-a")),
            task(3, Open, Some("wt-b")),
        ];
        let lanes = build_lanes(&tasks, &names(&["wt-a", "wt-b"]), &s);
        let front = front_reserved_by_worktree(&lanes);
        let none = HashSet::new();
        let a = lane(&lanes, "wt-a");
        let b = lane(&lanes, "wt-b");
        assert!(card_decorators(&a.tasks[0], a, &front, &s, &none).is_front_reserved);
        // Not the front card.
        assert!(!card_decorators(&a.tasks[1], a, &front, &s, &none).is_front_reserved);
        // The front card of a busy lane stays queued.
        assert!(!card_decorators(&b.tasks[0], b, &front, &s, &none).is_front_reserved);
    }

    #[test]
    fn a_reserved_card_is_already_dispatched_only_on_its_own_lane() {
        let s = sessions(&[("wt-a", Busy)]);
        let lanes = build_lanes(&[task(1, Open, Some("wt-a"))], &names(&["wt-a"]), &s);
        let front = front_reserved_by_worktree(&lanes);
        let sent = dispatched_set(&[
            Reservation {
                task_id: 1,
                worktree: "wt-a".into(),
            },
            Reservation {
                task_id: 2,
                worktree: "wt-b".into(),
            },
        ]);
        let a = lane(&lanes, "wt-a");
        let d = card_decorators(&a.tasks[0], a, &front, &s, &sent);
        assert!(d.already_dispatched && !d.is_front_reserved);
        // The same id on another lane doesn't count.
        let other = mk_lane("wt-b", LaneKind::Worktree, Some(Idle), vec![]);
        let t = task(1, Open, Some("wt-a"));
        assert!(!card_decorators(&t, &other, &front, &s, &sent).already_dispatched);
    }

    #[test]
    fn open_and_done_confer_nothing() {
        let s = sessions(&[("wt-a", Idle)]);
        let t = task(1, Open, Some("wt-a"));
        let mut front = HashMap::new();
        front.insert("open".to_string(), 1);
        let sent = dispatched_set(&[Reservation {
            task_id: 1,
            worktree: "open".into(),
        }]);
        for k in [LaneKind::Unassigned, LaneKind::Done] {
            let l = mk_lane("open", k, Some(Idle), vec![t.clone()]);
            assert_eq!(
                card_decorators(&t, &l, &front, &s, &sent),
                CardDecorators::default()
            );
        }
    }

    #[test]
    fn a_missing_session_is_offline_so_never_ready() {
        let lanes = build_lanes(
            &[task(1, Open, Some("wt-a"))],
            &names(&["wt-a"]),
            &no_sessions(),
        );
        let front = front_reserved_by_worktree(&lanes);
        let a = lane(&lanes, "wt-a");
        assert_eq!(a.state(), Offline);
        assert!(
            !card_decorators(&a.tasks[0], a, &front, &no_sessions(), &HashSet::new())
                .is_front_reserved
        );
    }
}
