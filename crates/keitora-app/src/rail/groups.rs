//! The rail's per-project data model (`src/lib/railGroups.ts`): one `GroupModel` per
//! registered project, each with its lanes and a collapsed-header summary.
//!
//! Two strings identify a project and they can differ: the registry key
//! (`ProjectSummary::name`, `ProjectOverview::key`) and the resolved `[project].name`
//! (`ProjectSummary::resolved_name`). Overview entries are matched by key; everything in
//! the session and daemon namespace (activity, live counts, the active project) by
//! resolved name.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::board::lane_state::{block_state_cls, DotState};
use crate::rail::drive_badge::{
    build_lane_drive, driven_count, is_quiet_waiting, with_drive_view, DrivenSummary, DrivenVisual,
    LaneDrive,
};
use keitora_surfaces::format::parse_utc;
use keitora_surfaces::types::{
    AttentionKind, CliKind, DriveView, ProjectOverview, ProjectSummary, SessionState, TaskRef,
    WorktreeActivity, WorktreeInfo, WorktreeSession, WorktreeStatus,
};

use keitora_surfaces::keys::activity_key;

/// One worktree lane.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneModel {
    pub name: String,
    pub path: String,
    pub cli: CliKind,
    pub status: WorktreeStatus,
    /// The user terminated the session (only ever set on an available worktree).
    pub terminated: bool,
    pub session_state: Option<SessionState>,
    /// Active group: from attention. Other groups: `Waiting` iff the session is waiting.
    pub attn: Option<AttentionKind>,
    /// The worktree's active task.
    pub task: Option<TaskRef>,
    /// Only for available worktrees.
    pub activity: Option<WorktreeActivity>,
    /// The session's last hook event; `None` without one.
    pub last_heartbeat: Option<String>,
    pub building: bool,
    pub working: bool,
    pub block_state: DotState,
    /// The session's state could not be confirmed against a fresh herdr snapshot.
    pub stale: bool,
    /// The lane's drive relationship; `None` when it neither drives nor is driven.
    pub drive: Option<LaneDrive>,
}

/// A group's collapsed-header summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryStats {
    /// Daemon sessions for the project (not derived from lanes).
    pub live: u32,
    pub waiting: u32,
    /// Lanes doing work that is not a build.
    pub busy: u32,
    pub building: u32,
    /// Block state of each available lane in lane order, cut to `max_dots`.
    pub dots: Vec<DotState>,
    /// Index into `dots` of the selected lane; active group only.
    pub focused_dot: Option<usize>,
    /// Available lanes left out of `dots` (the "+N").
    pub overflow: usize,
    /// The latest `last_heartbeat` across the lanes.
    pub last_activity: Option<String>,
    /// Some lane is working right now: a busy session, background work, or a build.
    pub active: bool,
    /// Lanes driven by another worktree.
    pub driven: u32,
}

/// One project group.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupModel {
    pub key: String,
    pub resolved_name: String,
    /// The project's summary as `list_projects` returned it (`name` is the key).
    pub summary: ProjectSummary,
    pub is_active: bool,
    /// Built from the overview, which has not loaded yet.
    pub loading: bool,
    pub lanes: Vec<LaneModel>,
    pub summary_stats: SummaryStats,
}

/// Everything `build_groups` reads.
#[derive(Clone, Debug, Default)]
pub struct BuildGroupsInput {
    /// Every registered project in display order.
    pub projects: Vec<ProjectSummary>,
    pub active_resolved_name: Option<String>,
    /// The active project's registry key; only this entry renders the live lanes.
    pub active_key: Option<String>,
    /// The active project's rich sources below belong to it.
    pub active_ready: bool,
    pub active_worktrees: Vec<WorktreeInfo>,
    /// The active project's sessions, keyed by worktree.
    pub sessions: HashMap<String, WorktreeSession>,
    pub attention: HashMap<String, AttentionKind>,
    pub active_task_by_worktree: HashMap<String, TaskRef>,
    pub overview: Option<Vec<ProjectOverview>>,
    /// Keyed by `activity_key(resolved_name, worktree)`.
    pub activity: HashMap<String, WorktreeActivity>,
    /// The active project's drive bindings (`drives_list`), keyed by driven worktree.
    pub drives: HashMap<String, DriveView>,
    /// Daemon session count per resolved name.
    pub live_counts: HashMap<String, u32>,
    /// The active project's selected worktree.
    pub selected: Option<String>,
    pub max_dots: usize,
}

/// One lane's model. `attention` applies only to an available worktree.
pub fn build_lane(
    w: &WorktreeInfo,
    resolved_name: &str,
    session: Option<&WorktreeSession>,
    attention: Option<AttentionKind>,
    task: Option<TaskRef>,
    activity_map: &HashMap<String, WorktreeActivity>,
) -> LaneModel {
    let ok = w.status == WorktreeStatus::Available;
    let activity = if ok {
        activity_map
            .get(&activity_key(resolved_name, &w.name))
            .cloned()
    } else {
        None
    };
    let building = activity
        .as_ref()
        .and_then(|a| a.build.as_ref())
        .is_some_and(|b| b.state == keitora_surfaces::types::BuildState::Running);
    let attn = if ok { attention } else { None };
    let terminated = ok && w.terminated;
    LaneModel {
        name: w.name.clone(),
        path: w.path.clone(),
        cli: w.cli,
        status: w.status,
        terminated,
        session_state: session.map(|s| s.state),
        attn,
        task,
        working: activity.as_ref().is_some_and(|a| a.working),
        last_heartbeat: session
            .map(|s| s.last_heartbeat.clone())
            .filter(|h| !h.is_empty()),
        building,
        block_state: block_state_cls(attn, session, ok, building, terminated),
        stale: session.is_some_and(|s| s.stale),
        drive: build_lane_drive(session, activity.as_ref()),
        activity,
    }
}

/// How a driver lane shows a sibling it drives.
fn driven_visual(l: &LaneModel) -> DrivenVisual {
    let s = l.session_state;
    if l.status != WorktreeStatus::Available
        || s.is_none()
        || s == Some(SessionState::Offline)
        || l.terminated
    {
        return DrivenVisual::Offline;
    }
    if l.drive.as_ref().is_some_and(|d| d.brokered) {
        return DrivenVisual::Deciding;
    }
    if s == Some(SessionState::Waiting) {
        return DrivenVisual::NeedsYou;
    }
    if s == Some(SessionState::Busy) || l.working {
        return DrivenVisual::Busy;
    }
    DrivenVisual::Idle
}

/// Fill each driver lane's `drive.drives` from the same-named sibling lanes of its group
/// (a drive never crosses projects). A name with no sibling lane shows as offline.
pub fn attach_driven_summaries(lanes: Vec<LaneModel>) -> Vec<LaneModel> {
    let filled: Vec<Option<Vec<DrivenSummary>>> = lanes
        .iter()
        .map(|l| {
            let d = l.drive.as_ref().filter(|d| !d.drives.is_empty())?;
            Some(
                d.drives
                    .iter()
                    .map(|s| match lanes.iter().find(|sib| sib.name == s.name) {
                        Some(sib) => DrivenSummary {
                            name: s.name.clone(),
                            visual: driven_visual(sib),
                            pending: sib.drive.as_ref().map_or(0, |d| d.pending_prompts),
                        },
                        None => DrivenSummary {
                            name: s.name.clone(),
                            visual: DrivenVisual::Offline,
                            pending: 0,
                        },
                    })
                    .collect(),
            )
        })
        .collect();
    lanes
        .into_iter()
        .zip(filled)
        .map(|(mut l, drives)| {
            if let (Some(drives), Some(d)) = (drives, l.drive.as_mut()) {
                d.drives = drives;
            }
            l
        })
        .collect()
}

/// The collapsed-header summary of a group's lanes. `focused` names the selected lane
/// (`None` outside the active group). When the dots overflow `max_dots` and the focused
/// lane would be cut, it takes the last visible slot so it stays visible.
pub fn summarize(
    lanes: &[LaneModel],
    live: u32,
    focused: Option<&str>,
    max_dots: usize,
) -> SummaryStats {
    let available: Vec<&LaneModel> = lanes
        .iter()
        .filter(|l| l.status == WorktreeStatus::Available)
        .collect();
    let all: Vec<DotState> = available.iter().map(|l| l.block_state).collect();
    let focus_idx = focused.and_then(|f| available.iter().position(|l| l.name == f));
    let max = max_dots;

    let mut dots = all.clone();
    let mut focused_dot = focus_idx;
    if all.len() > max {
        dots.truncate(max);
        if let Some(fi) = focus_idx.filter(|fi| *fi >= max) {
            if max > 0 {
                dots[max - 1] = all[fi];
                focused_dot = Some(max - 1);
            } else {
                focused_dot = None;
            }
        }
    }

    // Compared as times: heartbeats may come zoneless (SQLite) or as zoned ISO strings.
    let mut last_activity: Option<String> = None;
    let mut latest = i64::MIN;
    for l in lanes {
        if let Some(t) = parse_utc(l.last_heartbeat.as_deref()) {
            if t > latest {
                latest = t;
                last_activity = l.last_heartbeat.clone();
            }
        }
    }

    let count = |f: &dyn Fn(&LaneModel) -> bool| lanes.iter().filter(|l| f(l)).count() as u32;
    SummaryStats {
        live,
        waiting: count(&|l| l.block_state == DotState::Waiting),
        busy: count(&|l| l.working && !l.building),
        building: count(&|l| l.building),
        overflow: all.len() - dots.len(),
        dots,
        focused_dot,
        last_activity,
        active: lanes
            .iter()
            .any(|l| l.working || l.building || l.session_state == Some(SessionState::Busy)),
        driven: driven_count(lanes.iter().map(|l| l.drive.as_ref())),
    }
}

/// The registry key of the active project, given its resolved name. Among several
/// entries resolving to that name, the one the registry marks active wins; with no match
/// the resolved name stands in for the key.
pub fn active_registry_key(
    projects: &[ProjectSummary],
    resolved_name: Option<&str>,
) -> Option<String> {
    let resolved_name = resolved_name?;
    let named: Vec<&ProjectSummary> = projects
        .iter()
        .filter(|p| p.resolved_name == resolved_name)
        .collect();
    let pick = named.iter().find(|p| p.active).or(named.first());
    Some(pick.map_or_else(|| resolved_name.to_string(), |p| p.name.clone()))
}

/// One `GroupModel` per project, in `projects` order.
pub fn build_groups(i: &BuildGroupsInput) -> Vec<GroupModel> {
    i.projects
        .iter()
        .map(|p| {
            let key = &p.name;
            let resolved_name = &p.resolved_name;
            let is_active = i.active_resolved_name.as_deref() == Some(resolved_name.as_str());
            // The active group renders from the rich active-only sources once they belong
            // to it (and to this registry key); until then it falls back to the overview.
            let rich = is_active && i.active_ready && i.active_key.as_deref() == Some(key.as_str());

            let lanes: Vec<LaneModel> = if rich {
                i.active_worktrees
                    .iter()
                    .map(|w| {
                        let mut lane = build_lane(
                            w,
                            resolved_name,
                            i.sessions.get(&w.name),
                            i.attention.get(&w.name).copied(),
                            i.active_task_by_worktree.get(&w.name).cloned(),
                            &i.activity,
                        );
                        if lane.status == WorktreeStatus::Available {
                            lane.drive = with_drive_view(lane.drive, i.drives.get(&w.name));
                        }
                        lane
                    })
                    .collect()
            } else {
                let entry = i
                    .overview
                    .as_ref()
                    .and_then(|o| o.iter().find(|o| &o.key == key));
                match entry {
                    None => Vec::new(),
                    Some(entry) => entry
                        .worktrees
                        .iter()
                        .map(|w| {
                            let session =
                                entry.sessions.iter().rev().find(|s| s.worktree == w.name);
                            let task = entry
                                .active_tasks
                                .iter()
                                .rev()
                                .find(|t| t.worktree == w.name)
                                .map(|t| TaskRef {
                                    id: t.id,
                                    title: t.title.clone(),
                                });
                            // A brokered lane is quiet: its driver is deciding.
                            let attn = if is_quiet_waiting(session) {
                                None
                            } else if session.is_some_and(|s| s.state == SessionState::Waiting) {
                                Some(AttentionKind::Waiting)
                            } else {
                                None
                            };
                            build_lane(w, resolved_name, session, attn, task, &i.activity)
                        })
                        .collect(),
                }
            };
            let lanes = attach_driven_summaries(lanes);
            let live = i.live_counts.get(resolved_name).copied().unwrap_or(0);
            let focused = if rich { i.selected.as_deref() } else { None };
            GroupModel {
                key: key.clone(),
                resolved_name: resolved_name.clone(),
                summary: p.clone(),
                is_active,
                loading: !rich && i.overview.is_none(),
                summary_stats: summarize(&lanes, live, focused, i.max_dots),
                lanes,
            }
        })
        .collect()
}

/// The result of `share_groups`.
#[derive(Clone, Debug)]
pub struct SharedGroups {
    /// The next groups; an unchanged one is the previous `Arc` itself.
    pub groups: Vec<Arc<GroupModel>>,
    /// Keys of the groups that are new or changed (their views need a re-render).
    pub changed: HashSet<String>,
}

/// `next` with every group equal to its counterpart (by key) in `prev` replaced by the
/// previous `Arc`, plus the changed-group set. Equality is structural (`PartialEq`), which
/// is the TS `sameData`: only the changed groups' views are notified.
pub fn share_groups(prev: Option<&[Arc<GroupModel>]>, next: Vec<GroupModel>) -> SharedGroups {
    let Some(prev) = prev else {
        return SharedGroups {
            changed: next.iter().map(|g| g.key.clone()).collect(),
            groups: next.into_iter().map(Arc::new).collect(),
        };
    };
    let prev_by_key: HashMap<&str, &Arc<GroupModel>> =
        prev.iter().map(|g| (g.key.as_str(), g)).collect();
    let mut changed = HashSet::new();
    let groups: Vec<Arc<GroupModel>> = next
        .into_iter()
        .map(|g| match prev_by_key.get(g.key.as_str()) {
            Some(p) if ***p == g => Arc::clone(p),
            _ => {
                changed.insert(g.key.clone());
                Arc::new(g)
            }
        })
        .collect();
    SharedGroups { groups, changed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::types::{ActiveTask, BuildProgress, BuildState};

    // ── Fixtures ────────────────────────────────────────────────────────────────
    // Every project's registry key differs from its resolved name, so any join done on
    // the wrong string shows up as a missing lane or count.

    fn summary(key: &str, resolved: &str) -> ProjectSummary {
        ProjectSummary {
            name: key.into(),
            resolved_name: resolved.into(),
            root: format!("/p/{key}"),
            active: false,
            db_path: format!("/p/{key}/tasks.db"),
            worktrees: Vec::new(),
            backend: "sqlite".into(),
        }
    }

    fn wt(name: &str) -> WorktreeInfo {
        WorktreeInfo {
            name: name.into(),
            path: format!("/w/{name}"),
            status: WorktreeStatus::Available,
            cli: CliKind::Claude,
            terminated: false,
        }
    }

    fn wt_status(name: &str, status: WorktreeStatus) -> WorktreeInfo {
        WorktreeInfo { status, ..wt(name) }
    }

    fn wt_terminated(name: &str, status: WorktreeStatus) -> WorktreeInfo {
        WorktreeInfo {
            status,
            terminated: true,
            ..wt(name)
        }
    }

    fn session(project: &str, worktree: &str, state: SessionState) -> WorktreeSession {
        WorktreeSession::new(project, worktree, state)
    }

    fn running() -> BuildProgress {
        BuildProgress {
            adapter: "ubt".into(),
            label: "Build".into(),
            done: 1,
            total: 2,
            phase: None,
            state: BuildState::Running,
            started_at: 0,
            eta_secs: None,
            percent: 50,
            message: None,
        }
    }

    #[derive(Default)]
    struct Act<'a> {
        working: bool,
        building: bool,
        driven_by: Option<&'a str>,
        drives: &'a [&'a str],
        pending_prompts: u32,
        drive_paused: bool,
    }

    fn activity(project: &str, worktree: &str, o: Act) -> (String, WorktreeActivity) {
        (
            activity_key(project, worktree),
            WorktreeActivity {
                build: o.building.then(running),
                working: o.working,
                driven_by: o.driven_by.map(String::from),
                drives: o.drives.iter().map(|s| s.to_string()).collect(),
                pending_prompts: o.pending_prompts,
                drive_paused: o.drive_paused,
                ..WorktreeActivity::new(project, worktree)
            },
        )
    }

    fn acts<const N: usize>(
        rows: [(String, WorktreeActivity); N],
    ) -> HashMap<String, WorktreeActivity> {
        rows.into_iter().collect()
    }

    fn alpha() -> ProjectSummary {
        summary("alpha", "alpha-res")
    }
    fn beta() -> ProjectSummary {
        summary("beta", "beta-res")
    }

    fn task(worktree: &str, id: i64, title: &str) -> ActiveTask {
        ActiveTask {
            worktree: worktree.into(),
            id,
            title: title.into(),
        }
    }

    fn beta_overview() -> ProjectOverview {
        ProjectOverview {
            key: "beta".into(),
            resolved_name: "beta-res".into(),
            worktrees: vec![wt("b1"), wt("b2"), wt_status("b3", WorktreeStatus::Missing)],
            sessions: vec![
                session("beta-res", "b1", SessionState::Waiting),
                session("beta-res", "b2", SessionState::Busy),
            ],
            active_tasks: vec![
                task("b2", 12, "Beta work"),
                task("gone", 13, "Unconfigured worktree"),
            ],
        }
    }

    fn alpha_overview() -> ProjectOverview {
        ProjectOverview {
            key: "alpha".into(),
            resolved_name: "alpha-res".into(),
            worktrees: vec![wt("ov-only")],
            sessions: Vec::new(),
            active_tasks: vec![task("ov-only", 99, "Stale overview task")],
        }
    }

    fn tref(id: i64, title: &str) -> TaskRef {
        TaskRef {
            id,
            title: title.into(),
        }
    }

    fn input() -> BuildGroupsInput {
        BuildGroupsInput {
            projects: vec![alpha(), beta()],
            active_resolved_name: Some("alpha-res".into()),
            active_key: Some("alpha".into()),
            active_ready: true,
            active_worktrees: vec![wt("a1"), wt("a2")],
            sessions: [(
                "a1".to_string(),
                session("alpha-res", "a1", SessionState::Idle),
            )]
            .into(),
            attention: HashMap::new(),
            active_task_by_worktree: [("a1".to_string(), tref(7, "Fix it"))].into(),
            overview: Some(vec![alpha_overview(), beta_overview()]),
            activity: HashMap::new(),
            drives: HashMap::new(),
            live_counts: HashMap::new(),
            selected: None,
            max_dots: 8,
        }
    }

    fn names(g: &GroupModel) -> Vec<&str> {
        g.lanes.iter().map(|l| l.name.as_str()).collect()
    }

    fn many(n: usize) -> Vec<WorktreeInfo> {
        (0..n).map(|i| wt(&format!("a{i}"))).collect()
    }

    // ── activeRegistryKey ───────────────────────────────────────────────────────

    #[test]
    fn active_key_prefers_the_registrys_active_entry_among_same_named() {
        let twin = summary("alpha-twin", "alpha-res");
        let active = ProjectSummary {
            active: true,
            ..summary("alpha", "alpha-res")
        };
        assert_eq!(
            active_registry_key(&[twin, active], Some("alpha-res")).as_deref(),
            Some("alpha")
        );
    }

    #[test]
    fn active_key_falls_back_to_the_first_match_then_the_resolved_name() {
        assert_eq!(
            active_registry_key(&[alpha(), beta()], Some("beta-res")).as_deref(),
            Some("beta")
        );
        assert_eq!(
            active_registry_key(&[alpha()], Some("unknown")).as_deref(),
            Some("unknown")
        );
        assert_eq!(active_registry_key(&[alpha()], None), None);
    }

    // ── buildGroups ─────────────────────────────────────────────────────────────

    #[test]
    fn live_lanes_only_for_the_active_registry_key_when_two_resolve_alike() {
        let twin = summary("alpha-twin", "alpha-res");
        let twin_overview = ProjectOverview {
            key: "alpha-twin".into(),
            resolved_name: "alpha-res".into(),
            worktrees: vec![wt("t1")],
            sessions: Vec::new(),
            active_tasks: Vec::new(),
        };
        let g = build_groups(&BuildGroupsInput {
            projects: vec![alpha(), twin],
            overview: Some(vec![alpha_overview(), twin_overview]),
            ..input()
        });
        assert_eq!(names(&g[0]), ["a1", "a2"]);
        assert_eq!(names(&g[1]), ["t1"]);
    }

    #[test]
    fn carries_each_lanes_heartbeat_and_the_groups_latest() {
        let hb = |w: &str, t: &str| WorktreeSession {
            last_heartbeat: t.into(),
            ..session("beta-res", w, SessionState::Idle)
        };
        let overview = vec![
            alpha_overview(),
            ProjectOverview {
                sessions: vec![
                    hb("b1", "2026-10-16 09:00:00"),
                    hb("b2", "2026-10-16 11:00:00"),
                ],
                ..beta_overview()
            },
        ];
        let g = build_groups(&BuildGroupsInput {
            overview: Some(overview),
            ..input()
        });
        let (a, b) = (&g[0], &g[1]);
        let beats: Vec<_> = b
            .lanes
            .iter()
            .map(|l| l.last_heartbeat.as_deref())
            .collect();
        assert_eq!(
            beats,
            [
                Some("2026-10-16 09:00:00"),
                Some("2026-10-16 11:00:00"),
                None
            ]
        );
        assert_eq!(
            b.summary_stats.last_activity.as_deref(),
            Some("2026-10-16 11:00:00")
        );
        // Mixed formats compare as times, not strings.
        let mixed = vec![
            alpha_overview(),
            ProjectOverview {
                sessions: vec![
                    hb("b1", "2026-10-16T09:00:00Z"),
                    hb("b2", "2026-10-16 12:00:00"),
                ],
                ..beta_overview()
            },
        ];
        let g2 = build_groups(&BuildGroupsInput {
            overview: Some(mixed),
            ..input()
        });
        assert_eq!(
            g2[1].summary_stats.last_activity.as_deref(),
            Some("2026-10-16 12:00:00")
        );
        assert!(!b.summary_stats.active);
        // A busy session counts as working right now.
        assert!(build_groups(&input())[1].summary_stats.active);
        // An empty heartbeat (the fixture default) counts as none.
        assert_eq!(a.lanes[0].last_heartbeat, None);
        assert_eq!(a.summary_stats.last_activity, None);
    }

    #[test]
    fn keeps_project_order_and_reports_key_and_resolved_name_separately() {
        let g = build_groups(&BuildGroupsInput {
            projects: vec![beta(), alpha()],
            ..input()
        });
        let keys: Vec<_> = g.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["beta", "alpha"]);
        let res: Vec<_> = g.iter().map(|g| g.resolved_name.as_str()).collect();
        assert_eq!(res, ["beta-res", "alpha-res"]);
        assert_eq!(g[0].summary, beta());
    }

    #[test]
    fn marks_the_active_group_by_resolved_name() {
        let g = build_groups(&input());
        assert!(g[0].is_active);
        assert!(!g[1].is_active);
        // A key that happens to equal the active resolved name is not a match.
        let g2 = build_groups(&BuildGroupsInput {
            active_resolved_name: Some("alpha".into()),
            ..input()
        });
        assert!(!g2[0].is_active);
    }

    #[test]
    fn builds_the_active_group_from_the_rich_sources() {
        let g = build_groups(&BuildGroupsInput {
            attention: [("a2".to_string(), AttentionKind::Waiting)].into(),
            ..input()
        });
        let a = &g[0];
        assert!(!a.loading);
        assert_eq!(names(a), ["a1", "a2"]);
        assert_eq!(a.lanes[0].session_state, Some(SessionState::Idle));
        assert_eq!(a.lanes[0].task, Some(tref(7, "Fix it")));
        assert_eq!(a.lanes[1].attn, Some(AttentionKind::Waiting));
        assert_eq!(a.lanes[1].block_state, DotState::Waiting);
    }

    #[test]
    fn marks_a_lane_stale_only_when_its_session_is() {
        let g = build_groups(&BuildGroupsInput {
            sessions: [
                (
                    "a1".to_string(),
                    WorktreeSession {
                        stale: true,
                        ..session("alpha-res", "a1", SessionState::Busy)
                    },
                ),
                (
                    "a2".to_string(),
                    session("alpha-res", "a2", SessionState::Idle),
                ),
            ]
            .into(),
            ..input()
        });
        let stale: Vec<_> = g[0].lanes.iter().map(|l| l.stale).collect();
        assert_eq!(stale, [true, false]);
        assert_eq!(g[0].lanes[0].block_state, DotState::Busy);
    }

    #[test]
    fn carries_a_finished_attention_without_turning_it_orange() {
        let g = build_groups(&BuildGroupsInput {
            attention: [("a1".to_string(), AttentionKind::Finished)].into(),
            ..input()
        });
        assert_eq!(g[0].lanes[0].attn, Some(AttentionKind::Finished));
        assert_eq!(g[0].lanes[0].block_state, DotState::Idle);
    }

    #[test]
    fn builds_a_non_active_group_from_its_overview_entry_by_key() {
        let b = &build_groups(&input())[1];
        assert!(!b.loading);
        assert_eq!(names(b), ["b1", "b2", "b3"]);
        let states: Vec<_> = b.lanes.iter().map(|l| l.session_state).collect();
        assert_eq!(
            states,
            [Some(SessionState::Waiting), Some(SessionState::Busy), None]
        );
    }

    #[test]
    fn shows_a_non_active_groups_tasks_from_its_overview_entry() {
        let g = build_groups(&input());
        let tasks: Vec<_> = g[1].lanes.iter().map(|l| l.task.clone()).collect();
        assert_eq!(tasks, [None, Some(tref(12, "Beta work")), None]);
        let tasks: Vec<_> = g[0].lanes.iter().map(|l| l.task.clone()).collect();
        assert_eq!(tasks, [Some(tref(7, "Fix it")), None]);
    }

    #[test]
    fn surfaces_only_a_waiting_session_as_attention_in_a_non_active_group() {
        let b = &build_groups(&input())[1];
        assert_eq!(b.lanes[0].attn, Some(AttentionKind::Waiting));
        assert_eq!(b.lanes[0].block_state, DotState::Waiting);
        assert_eq!(b.lanes[1].attn, None);
        assert_eq!(b.lanes[1].block_state, DotState::Busy);
        // An unavailable worktree never carries attention.
        let g = build_groups(&BuildGroupsInput {
            overview: Some(vec![ProjectOverview {
                worktrees: vec![wt_status("b1", WorktreeStatus::Missing)],
                sessions: vec![session("beta-res", "b1", SessionState::Waiting)],
                ..beta_overview()
            }]),
            ..input()
        });
        assert_eq!(g[1].lanes[0].attn, None);
    }

    #[test]
    fn falls_back_to_the_overview_until_the_rich_sources_are_ready() {
        let g = build_groups(&BuildGroupsInput {
            active_ready: false,
            ..input()
        });
        assert!(g[0].is_active);
        assert_eq!(names(&g[0]), ["ov-only"]);
        assert_eq!(g[0].summary_stats.focused_dot, None);
    }

    #[test]
    fn flags_loading_while_the_overview_has_not_arrived() {
        let g = build_groups(&BuildGroupsInput {
            overview: None,
            ..input()
        });
        assert!(!g[0].loading);
        assert!(g[1].loading);
        assert!(g[1].lanes.is_empty());
        let g2 = build_groups(&BuildGroupsInput {
            overview: None,
            active_ready: false,
            ..input()
        });
        assert!(g2[0].loading);
        assert!(g2[0].lanes.is_empty());
    }

    #[test]
    fn gives_a_project_missing_from_the_overview_no_lanes_not_loading() {
        let g = build_groups(&BuildGroupsInput {
            overview: Some(vec![alpha_overview()]),
            ..input()
        });
        assert!(!g[1].loading);
        assert!(g[1].lanes.is_empty());
        assert!(g[1].summary_stats.dots.is_empty());
    }

    #[test]
    fn joins_activity_by_resolved_name_only_for_available_worktrees() {
        let g = build_groups(&BuildGroupsInput {
            activity: acts([
                activity(
                    "beta-res",
                    "b1",
                    Act {
                        building: true,
                        ..Act::default()
                    },
                ),
                activity(
                    "beta-res",
                    "b2",
                    Act {
                        working: true,
                        ..Act::default()
                    },
                ),
                activity(
                    "beta-res",
                    "b3",
                    Act {
                        working: true,
                        ..Act::default()
                    },
                ),
                // Keyed by registry key: must not be picked up.
                activity(
                    "beta",
                    "b1",
                    Act {
                        working: true,
                        ..Act::default()
                    },
                ),
            ]),
            ..input()
        });
        let b = &g[1];
        assert!(b.lanes[0].building);
        assert!(!b.lanes[0].working);
        assert_eq!(b.lanes[0].block_state, DotState::Waiting); // waiting wins over a build
        assert!(b.lanes[1].working);
        assert_eq!(b.lanes[2].activity, None); // missing worktree
        assert!(!b.lanes[2].working);
    }

    #[test]
    fn tints_a_building_lane_working_in_the_active_group() {
        let g = build_groups(&BuildGroupsInput {
            activity: acts([activity(
                "alpha-res",
                "a1",
                Act {
                    building: true,
                    ..Act::default()
                },
            )]),
            ..input()
        });
        assert!(g[0].lanes[0].building);
        assert_eq!(g[0].lanes[0].block_state, DotState::Working);
    }

    #[test]
    fn marks_terminated_only_on_available_worktrees() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: vec![
                wt_terminated("a1", WorktreeStatus::Available),
                wt_terminated("a2", WorktreeStatus::NotGit),
            ],
            ..input()
        });
        assert!(g[0].lanes[0].terminated);
        assert_eq!(g[0].lanes[0].block_state, DotState::Terminated);
        assert!(!g[0].lanes[1].terminated);
        assert_eq!(g[0].lanes[1].block_state, DotState::Offline);
    }

    #[test]
    fn counts_waiting_busy_building_and_takes_live_by_resolved_name() {
        let g = build_groups(&BuildGroupsInput {
            overview: Some(vec![ProjectOverview {
                worktrees: vec![wt("b1"), wt("b2"), wt("b3"), wt("b4")],
                sessions: vec![
                    session("beta-res", "b1", SessionState::Waiting),
                    session("beta-res", "b4", SessionState::Waiting),
                ],
                ..beta_overview()
            }]),
            activity: acts([
                activity(
                    "beta-res",
                    "b2",
                    Act {
                        working: true,
                        ..Act::default()
                    },
                ),
                activity(
                    "beta-res",
                    "b3",
                    Act {
                        working: true,
                        building: true,
                        ..Act::default()
                    },
                ),
            ]),
            live_counts: [("beta-res".to_string(), 3), ("beta".to_string(), 99)].into(),
            ..input()
        });
        let s = &g[1].summary_stats;
        assert_eq!(s.waiting, 2);
        assert_eq!(s.busy, 1); // working but not building
        assert_eq!(s.building, 1);
        assert_eq!(s.live, 3);
    }

    #[test]
    fn reports_zero_live_sessions_when_the_project_has_none() {
        assert_eq!(build_groups(&input())[0].summary_stats.live, 0);
    }

    #[test]
    fn lists_dots_for_available_lanes_only_in_lane_order() {
        let b = &build_groups(&input())[1];
        assert_eq!(b.summary_stats.dots, [DotState::Waiting, DotState::Busy]);
        assert_eq!(b.summary_stats.overflow, 0);
    }

    #[test]
    fn marks_the_selected_lanes_dot_in_the_active_group_only() {
        let g = build_groups(&BuildGroupsInput {
            selected: Some("a2".into()),
            ..input()
        });
        assert_eq!(g[0].summary_stats.focused_dot, Some(1));
        assert_eq!(g[1].summary_stats.focused_dot, None);
        let g2 = build_groups(&BuildGroupsInput {
            selected: Some("nope".into()),
            ..input()
        });
        assert_eq!(g2[0].summary_stats.focused_dot, None);
    }

    #[test]
    fn indexes_the_focused_dot_among_available_lanes() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: vec![wt_status("a0", WorktreeStatus::Missing), wt("a1"), wt("a2")],
            selected: Some("a2".into()),
            ..input()
        });
        assert_eq!(g[0].summary_stats.dots.len(), 2);
        assert_eq!(g[0].summary_stats.focused_dot, Some(1));
    }

    #[test]
    fn caps_dots_at_max_dots_and_reports_the_rest_as_overflow() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: many(11),
            sessions: HashMap::new(),
            max_dots: 8,
            ..input()
        });
        assert_eq!(g[0].summary_stats.dots.len(), 8);
        assert_eq!(g[0].summary_stats.overflow, 3);
    }

    #[test]
    fn keeps_an_overflowing_focused_dot_visible_in_the_last_slot() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: many(11),
            sessions: [(
                "a10".to_string(),
                session("alpha-res", "a10", SessionState::Busy),
            )]
            .into(),
            selected: Some("a10".into()),
            max_dots: 8,
            ..input()
        });
        let s = &g[0].summary_stats;
        assert_eq!(s.dots.len(), 8);
        assert_eq!(s.dots[7], DotState::Busy);
        assert_eq!(s.focused_dot, Some(7));
        assert_eq!(s.overflow, 3);
    }

    #[test]
    fn leaves_a_focused_dot_that_already_fits_in_place() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: many(11),
            sessions: HashMap::new(),
            selected: Some("a3".into()),
            max_dots: 8,
            ..input()
        });
        assert_eq!(g[0].summary_stats.focused_dot, Some(3));
    }

    // ── summarize ───────────────────────────────────────────────────────────────

    #[test]
    fn shows_no_dots_and_drops_the_focus_when_max_dots_is_zero() {
        let g = build_groups(&BuildGroupsInput {
            selected: Some("a1".into()),
            ..input()
        });
        let s = summarize(&g[0].lanes, 0, Some("a1"), 0);
        assert!(s.dots.is_empty());
        assert_eq!(s.focused_dot, None);
        assert_eq!(s.overflow, 2);
    }

    // ── buildLane ───────────────────────────────────────────────────────────────

    fn lane_acts() -> HashMap<String, WorktreeActivity> {
        acts([activity(
            "res",
            "a",
            Act {
                building: true,
                working: true,
                ..Act::default()
            },
        )])
    }

    #[test]
    fn lane_derives_block_state_activity_and_attention_when_available() {
        let s = session("res", "a", SessionState::Busy);
        let l = build_lane(
            &wt("a"),
            "res",
            Some(&s),
            Some(AttentionKind::Waiting),
            None,
            &lane_acts(),
        );
        assert_eq!(l.block_state, DotState::Waiting);
        assert_eq!(l.attn, Some(AttentionKind::Waiting));
        assert!(l.building);
        assert!(l.working);
        assert_eq!(l.session_state, Some(SessionState::Busy));
    }

    #[test]
    fn lane_ignores_attention_activity_and_terminated_when_unavailable() {
        let l = build_lane(
            &wt_terminated("a", WorktreeStatus::Missing),
            "res",
            None,
            Some(AttentionKind::Waiting),
            None,
            &lane_acts(),
        );
        assert_eq!(l.attn, None);
        assert_eq!(l.activity, None);
        assert!(!l.terminated);
        assert_eq!(l.block_state, DotState::Offline);
    }

    #[test]
    fn lane_marks_an_available_terminated_worktree_terminated() {
        let l = build_lane(
            &wt_terminated("a", WorktreeStatus::Available),
            "res",
            None,
            None,
            None,
            &HashMap::new(),
        );
        assert!(l.terminated);
        assert_eq!(l.block_state, DotState::Terminated);
    }

    // ── equality (the TS sameData) ──────────────────────────────────────────────

    #[test]
    fn model_equality_is_structural() {
        let a = build_groups(&input());
        let b = build_groups(&input());
        assert_eq!(a, b);
        let c = build_groups(&BuildGroupsInput {
            selected: Some("a1".into()),
            ..input()
        });
        assert_ne!(a[0], c[0]);
        assert_eq!(a[1], c[1]);
    }

    // ── shareGroups ─────────────────────────────────────────────────────────────

    // A fresh build each call, as each activity tick produces.
    fn build_with(over: BuildGroupsInput) -> Vec<GroupModel> {
        build_groups(&over)
    }

    fn base_acts() -> HashMap<String, WorktreeActivity> {
        acts([
            activity("alpha-res", "a1", Act::default()),
            activity("beta-res", "b1", Act::default()),
        ])
    }

    fn shared_input() -> BuildGroupsInput {
        BuildGroupsInput {
            activity: base_acts(),
            ..input()
        }
    }

    fn prev() -> Vec<Arc<GroupModel>> {
        share_groups(None, build_with(shared_input())).groups
    }

    #[test]
    fn share_takes_the_next_groups_as_they_are_without_a_previous_list() {
        let next = build_with(shared_input());
        let s = share_groups(None, next.clone());
        assert_eq!(
            s.groups.iter().map(|g| (**g).clone()).collect::<Vec<_>>(),
            next
        );
        assert_eq!(
            s.changed,
            HashSet::from(["alpha".to_string(), "beta".to_string()])
        );
    }

    #[test]
    fn share_returns_the_previous_list_when_a_rebuild_changed_nothing() {
        let p = prev();
        let s = share_groups(Some(&p), build_with(shared_input()));
        assert!(s.changed.is_empty());
        assert!(s.groups.iter().zip(&p).all(|(a, b)| Arc::ptr_eq(a, b)));
    }

    #[test]
    fn share_keeps_unchanged_groups_replacing_only_what_changed() {
        let p = prev();
        let next = build_with(BuildGroupsInput {
            activity: acts([
                activity("alpha-res", "a1", Act::default()),
                activity(
                    "beta-res",
                    "b1",
                    Act {
                        working: true,
                        ..Act::default()
                    },
                ),
            ]),
            ..input()
        });
        let s = share_groups(Some(&p), next);
        assert!(Arc::ptr_eq(&s.groups[0], &p[0]));
        assert!(!Arc::ptr_eq(&s.groups[1], &p[1]));
        assert_eq!(s.changed, HashSet::from(["beta".to_string()]));
        let (b, pb) = (&s.groups[1], &p[1]);
        assert_ne!(b.lanes[0], pb.lanes[0]);
        assert!(b.lanes[0].working);
        // Siblings of the changed lane, and the unchanged summary, compare equal.
        assert_eq!(b.lanes[1], pb.lanes[1]);
        assert_eq!(b.lanes[2], pb.lanes[2]);
        assert_eq!(b.summary, pb.summary);
        assert_ne!(b.summary_stats, pb.summary_stats);
    }

    #[test]
    fn share_follows_the_next_order_and_drops_or_adds_groups_by_key() {
        let p = prev();
        let gamma = summary("gamma", "gamma-res");
        let s = share_groups(
            Some(&p),
            build_with(BuildGroupsInput {
                projects: vec![beta(), gamma],
                ..shared_input()
            }),
        );
        let keys: Vec<_> = s.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["beta", "gamma"]);
        assert!(Arc::ptr_eq(&s.groups[0], &p[1]));
        assert_eq!(s.changed, HashSet::from(["gamma".to_string()]));
    }

    #[test]
    fn share_does_not_keep_a_group_whose_flags_changed() {
        // beta has no lanes either way; only `loading` flips once an overview arrives.
        let p = share_groups(
            None,
            build_with(BuildGroupsInput {
                overview: None,
                ..shared_input()
            }),
        )
        .groups;
        let s = share_groups(
            Some(&p),
            build_with(BuildGroupsInput {
                overview: Some(vec![alpha_overview()]),
                ..shared_input()
            }),
        );
        assert!(p[1].loading);
        assert!(!s.groups[1].loading);
        assert!(!Arc::ptr_eq(&s.groups[1], &p[1]));
        assert_eq!(s.groups[1].lanes, p[1].lanes);
    }

    #[test]
    fn share_sees_a_reordered_lane_list_as_a_change() {
        let p = prev();
        let s = share_groups(
            Some(&p),
            build_with(BuildGroupsInput {
                active_worktrees: vec![wt("a2"), wt("a1")],
                ..shared_input()
            }),
        );
        let a = &s.groups[0];
        assert_eq!(names(a), ["a2", "a1"]);
        assert!(!Arc::ptr_eq(a, &p[0]));
        assert_eq!(a.lanes[0], p[0].lanes[1]);
        assert_eq!(a.lanes[1], p[0].lanes[0]);
    }

    // ── driving ─────────────────────────────────────────────────────────────────

    fn driven(project: &str, worktree: &str, state: SessionState) -> WorktreeSession {
        WorktreeSession {
            driven_by: Some("a1".into()),
            ..session(project, worktree, state)
        }
    }

    #[test]
    fn maps_the_lanes_drive_from_its_session_and_activity() {
        let a_map = acts([
            activity(
                "res",
                "a",
                Act {
                    drives: &["b"],
                    ..Act::default()
                },
            ),
            activity(
                "res",
                "b",
                Act {
                    driven_by: Some("a"),
                    pending_prompts: 1,
                    drive_paused: true,
                    ..Act::default()
                },
            ),
        ]);
        let a = build_lane(&wt("a"), "res", None, None, None, &a_map);
        assert_eq!(a.drive.as_ref().unwrap().driven_by, None);
        let drives: Vec<_> = a
            .drive
            .as_ref()
            .unwrap()
            .drives
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(drives, ["b"]);
        let s = WorktreeSession {
            driven_by: Some("a".into()),
            brokered: true,
            ..session("res", "b", SessionState::Waiting)
        };
        let b = build_lane(&wt("b"), "res", Some(&s), None, None, &a_map);
        assert_eq!(
            b.drive,
            Some(LaneDrive {
                driven_by: Some("a".into()),
                drives: Vec::new(),
                pending_prompts: 1,
                paused: true,
                brokered: true,
                escalated_reason: None,
            })
        );
        assert_eq!(b.block_state, DotState::Brokered);
        // Neither role: no drive.
        let c = build_lane(&wt("c"), "res", None, None, None, &a_map);
        assert_eq!(c.drive, None);
    }

    #[test]
    fn fills_a_drivers_summaries_from_its_sibling_lanes() {
        let g = build_groups(&BuildGroupsInput {
            active_worktrees: ["a1", "d1", "d2", "d3", "d4", "d5", "d6"].map(wt).to_vec(),
            sessions: [
                ("a1", session("alpha-res", "a1", SessionState::Busy)),
                ("d1", driven("alpha-res", "d1", SessionState::Idle)),
                ("d2", driven("alpha-res", "d2", SessionState::Busy)),
                (
                    "d3",
                    WorktreeSession {
                        brokered: true,
                        ..driven("alpha-res", "d3", SessionState::Waiting)
                    },
                ),
                (
                    "d4",
                    WorktreeSession {
                        escalated_reason: Some("why".into()),
                        ..driven("alpha-res", "d4", SessionState::Waiting)
                    },
                ),
                ("d5", driven("alpha-res", "d5", SessionState::Offline)),
                ("d6", driven("alpha-res", "d6", SessionState::Idle)),
            ]
            .map(|(k, v)| (k.to_string(), v))
            .into(),
            activity: acts([
                activity(
                    "alpha-res",
                    "a1",
                    Act {
                        drives: &["d1", "d2", "d3", "d4", "d5", "d6", "gone"],
                        ..Act::default()
                    },
                ),
                activity(
                    "alpha-res",
                    "d3",
                    Act {
                        driven_by: Some("a1"),
                        pending_prompts: 2,
                        ..Act::default()
                    },
                ),
                activity(
                    "alpha-res",
                    "d6",
                    Act {
                        driven_by: Some("a1"),
                        working: true,
                        ..Act::default()
                    },
                ),
            ]),
            ..input()
        });
        let s = |name: &str, visual, pending| DrivenSummary {
            name: name.into(),
            visual,
            pending,
        };
        use DrivenVisual::*;
        assert_eq!(
            g[0].lanes[0].drive.as_ref().unwrap().drives,
            [
                s("d1", Idle, 0),
                s("d2", Busy, 0),
                s("d3", Deciding, 2),
                s("d4", NeedsYou, 0),
                s("d5", Offline, 0),
                s("d6", Busy, 0),
                s("gone", Offline, 0),
            ]
        );
    }

    #[test]
    fn shows_a_terminated_or_sessionless_sibling_as_offline() {
        let lanes = vec![
            build_lane(
                &wt("a"),
                "r",
                None,
                None,
                None,
                &acts([activity(
                    "r",
                    "a",
                    Act {
                        drives: &["b", "c"],
                        ..Act::default()
                    },
                )]),
            ),
            build_lane(
                &wt_terminated("b", WorktreeStatus::Available),
                "r",
                Some(&driven("r", "b", SessionState::Idle)),
                None,
                None,
                &HashMap::new(),
            ),
            build_lane(&wt("c"), "r", None, None, None, &HashMap::new()),
        ];
        let out = attach_driven_summaries(lanes.clone());
        let visuals: Vec<_> = out[0]
            .drive
            .as_ref()
            .unwrap()
            .drives
            .iter()
            .map(|d| d.visual)
            .collect();
        assert_eq!(visuals, [DrivenVisual::Offline, DrivenVisual::Offline]);
        // Lanes without drives pass through unchanged.
        assert_eq!(out[1], lanes[1]);
    }

    #[test]
    fn keeps_a_brokered_lane_quiet_in_a_non_active_group() {
        let g = build_groups(&BuildGroupsInput {
            overview: Some(vec![
                alpha_overview(),
                ProjectOverview {
                    sessions: vec![
                        WorktreeSession {
                            brokered: true,
                            ..driven("beta-res", "b1", SessionState::Waiting)
                        },
                        driven("beta-res", "b2", SessionState::Waiting),
                    ],
                    ..beta_overview()
                },
            ]),
            ..input()
        });
        let b = &g[1];
        assert_eq!(b.lanes[0].attn, None);
        assert_eq!(b.lanes[0].block_state, DotState::Brokered);
        // An escalated (not brokered) lane still needs the human.
        assert_eq!(b.lanes[1].attn, Some(AttentionKind::Waiting));
        assert_eq!(b.lanes[1].block_state, DotState::Waiting);
        assert_eq!(b.summary_stats.waiting, 1);
        assert_eq!(b.summary_stats.driven, 2);
        assert_eq!(
            b.summary_stats.dots,
            [DotState::Brokered, DotState::Waiting]
        );
    }

    #[test]
    fn the_active_projects_drive_bindings_feed_its_lanes() {
        let view = DriveView {
            driven: "a2".into(),
            driver: "a1".into(),
            since: "2026-10-16 11:00:00".into(),
            forced_from: None,
            paused: true,
            escalate_after_s: 60,
            awaiting_turn: None,
            pending: vec![
                keitora_surfaces::types::PendingPromptView {
                    id: 1,
                    kind: keitora_surfaces::types::PromptKind::Permission,
                    tool_name: "Bash".into(),
                    summary: "cargo build".into(),
                    created_at: "2026-10-16 11:00:01".into(),
                };
                2
            ],
        };
        let g = build_groups(&BuildGroupsInput {
            drives: [("a2".to_string(), view)].into(),
            ..input()
        });
        let a2 = &g[0].lanes[1];
        let d = a2.drive.as_ref().expect("driven");
        assert_eq!(d.driven_by.as_deref(), Some("a1"));
        assert_eq!((d.pending_prompts, d.paused), (2, true));
        assert_eq!(g[0].summary_stats.driven, 1);
        // Without the binding the lane has no drive; other lanes are untouched.
        let plain = build_groups(&input());
        assert_eq!(plain[0].lanes[1].drive, None);
        assert_eq!(g[0].lanes[0].drive, plain[0].lanes[0].drive);
    }

    #[test]
    fn counts_driven_lanes_and_a_group_with_none_reports_zero() {
        let g = build_groups(&BuildGroupsInput {
            activity: acts([activity(
                "alpha-res",
                "a2",
                Act {
                    driven_by: Some("a1"),
                    ..Act::default()
                },
            )]),
            ..input()
        });
        assert_eq!(g[0].summary_stats.driven, 1);
        assert_eq!(g[1].summary_stats.driven, 0);
    }

    #[test]
    fn compares_drives_structurally() {
        let d = LaneDrive {
            driven_by: Some("a".into()),
            drives: Vec::new(),
            pending_prompts: 1,
            paused: false,
            brokered: true,
            escalated_reason: None,
        };
        assert_eq!(Some(d.clone()), Some(d.clone()));
        assert_ne!(
            d,
            LaneDrive {
                pending_prompts: 2,
                ..d.clone()
            }
        );
        assert_ne!(
            d,
            LaneDrive {
                paused: true,
                ..d.clone()
            }
        );
        assert_ne!(None, Some(d.clone()));
        let with_visual = |visual| LaneDrive {
            driven_by: None,
            drives: vec![DrivenSummary {
                name: "b".into(),
                visual,
                pending: 0,
            }],
            ..d.clone()
        };
        assert_ne!(
            with_visual(DrivenVisual::Idle),
            with_visual(DrivenVisual::Busy)
        );
    }

    #[test]
    fn keeps_a_group_when_only_another_groups_drive_changed() {
        let build = |pending| {
            build_groups(&BuildGroupsInput {
                activity: acts([
                    activity(
                        "alpha-res",
                        "a1",
                        Act {
                            drives: &["a2"],
                            ..Act::default()
                        },
                    ),
                    activity(
                        "alpha-res",
                        "a2",
                        Act {
                            driven_by: Some("a1"),
                            pending_prompts: pending,
                            ..Act::default()
                        },
                    ),
                    activity("beta-res", "b1", Act::default()),
                ]),
                ..input()
            })
        };
        let p = share_groups(None, build(0)).groups;
        let s = share_groups(Some(&p), build(1));
        assert!(Arc::ptr_eq(&s.groups[1], &p[1]));
        assert!(!Arc::ptr_eq(&s.groups[0], &p[0]));
        assert_ne!(s.groups[0].lanes[1], p[0].lanes[1]);
        // The driver lane's summary carries the sibling's pending count, so it changes too.
        assert_eq!(
            s.groups[0].lanes[0].drive.as_ref().unwrap().drives[0].pending,
            1
        );
    }
}
