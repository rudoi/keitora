//! `RailStore`: plain data, no GPUI. It holds the latest backend snapshot plus the rail's
//! UI state, runs `build_groups` when an input changes, and reports which group views
//! need a re-render (the changed-group set) and whether the list or the dock changed.
//!
//! Each group view renders from a `GroupProps`, which is everything it reads: the
//! group model, whether it is open, the selected lane, its subtitle, its health glyphs
//! and its cached height. A group is "changed" exactly when its props differ.
//!
//! The UI state follows the earlier `Rail` and `App` components: the open groups (persisted by the view
//! through `Changes::save_expanded`), the selected lane, a lane focus or action parked
//! on a project switch (`Pending`), the Ctrl-held lane numbers and the restart request.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use futures::future::join_all;

pub mod intents;

use crate::banners::recovery::{can_restart_now, show_rail_restart};
use crate::board::lane_state::{PendingAction, WorktreeMenuItem};
use crate::board::store::{board_inputs, BoardInputs};
use crate::drag::{track, DragState, DropGeometry};
use crate::model::View;
use crate::rail::announce::Announcer;
use crate::rail::attention::{
    attention_toast, background_attention_toast, background_notification_title, escalation_body,
    is_worktree_focused, notification_title, should_suppress_notification, AttentionLatch,
};
use crate::rail::counts::counts_by_project;
use crate::rail::drive_badge::{pane_drive, PaneDrive};
use crate::rail::drop::{line_offset, step_slot, VSpan};
use crate::rail::expand::{apply_expanded, ensure_expanded, ExpandedSet};
use crate::rail::group_view::{header_pins, lane_hint_badges, last_activity_label_until, PinCard};
use crate::rail::groups::{
    active_registry_key, build_groups, share_groups, BuildGroupsInput, GroupModel, LaneModel,
};
use crate::rail::layout::{group_height, header_height, lane_height, RailMetrics};
use crate::rail::menus::{
    project_menu_rows, worktree_menu_rows, MenuRow, ProjectMenuItem, WorktreeMenuInput,
};
use crate::rail::order::{apply_order, move_to_slot, settle_override, LatestWins};
use crate::settings::deps_copy::{card_model, CardModel};
use crate::settings::health_rows::{glyph_view, GlyphView, HealthIndex};
use keitora_surfaces::clock::Clock;
use keitora_surfaces::format::{
    format_bytes, format_cpu, format_uptime, short_path, tail_path, TAIL_LEVELS,
};
use keitora_surfaces::keys::activity_key;
use keitora_surfaces::providers::{initial_availability, with_claude_available, ByCli};
use keitora_surfaces::{
    ActiveTask, AttentionKind, DaemonInfo, DaemonRecovery, DaemonState, DaemonStats,
    DepsProgressEvent, DepsStatus, DriveView, HealthFinding, ProjectOverview, ProjectSummary,
    RecoveryPhase, SessionHint, TaskRef, WorktreeActivity, WorktreeSession, WorktreeStatus,
};
use keitora_surfaces::{BackendError, Event, Keitora, ProjectWorktrees};

/// How many dots a collapsed header shows before "+N" (the earlier TypeScript rail's `maxDots`).
pub const MAX_DOTS: usize = 8;

/// The rail list's padding above its first card (and below its last).
pub const LIST_PAD: f32 = 4.0;

/// The rail's row sizes as GPUI lays them out (computed once). GPUI snaps layout to whole
/// pixels, so the two fractional CSS line boxes (the task title, 11.5px × 1.35, and the
/// branch, 9.5px × 1.3) are rounded here; the cached height and the rendered rows then
/// agree exactly.
pub fn rail_metrics() -> &'static RailMetrics {
    static METRICS: OnceLock<RailMetrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let m = RailMetrics::default();
        RailMetrics {
            lane_task_row: m.lane_task_row.round(),
            lane_branch_row: m.lane_branch_row.round(),
            ..m
        }
    })
}

/// The rail's argument-free reads, each named after the `Update` it produces, with the
/// backend call that answers it and the startup phase its first answer stamps. One table
/// gives the `Read` enum, the startup reads, `load` and the phase names, so they can't drift
/// apart.
macro_rules! reads {
    ($($name:ident => $surface:ident . $call:ident as $phase:literal),* $(,)?) => {
        /// One backend read the rail makes.
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Read {
            $($name,)*
            /// A project's drive bindings, by resolved name.
            Drives(String),
        }

        /// The reads the rail makes once at startup: every argument-free one. Drive
        /// bindings follow once the active project is known.
        pub fn initial_reads() -> Vec<Read> {
            vec![$(Read::$name),*]
        }

        impl Read {
            /// The startup phase stamped when this read's answer arrives.
            pub fn phase(&self) -> &'static str {
                match self {
                    $(Read::$name => $phase,)*
                    Read::Drives(_) => "read_drives",
                }
            }
        }

        /// Run one read against the Surfaces.
        pub async fn load(keitora: &Keitora, read: Read) -> Result<Update, BackendError> {
            Ok(match read {
                $(Read::$name => Update::$name(keitora.$surface.$call().await?),)*
                Read::Drives(project) => Update::Drives {
                    drives: keitora.sessions.drives_list(&project).await?,
                    project,
                },
            })
        }
    };
}

reads! {
    Projects => projects.list_projects as "read_projects",
    Current => projects.current_project as "read_current",
    Overview => projects.projects_overview as "read_overview",
    Worktrees => projects.worktrees as "read_worktrees",
    Sessions => sessions.sessions_list as "read_sessions",
    Activity => sessions.worktree_activity as "read_activity",
    Daemon => sessions.daemon_status as "read_daemon",
    Stats => sessions.daemon_stats as "read_stats",
    Recovery => sessions.daemon_recovery as "read_recovery",
    Hints => sessions.daemon_list_sessions as "read_hints",
    Health => settings.health_list as "read_health",
    Deps => settings.deps_status as "read_deps",
    Providers => settings.available_providers as "read_providers",
    ActiveTasks => tasks.active_tasks as "read_active_tasks",
}

/// The rail's first batch: every startup read but `Activity`, which follows in its own
/// read so the rail can show before workflow states are known.
pub fn first_batch_reads() -> Vec<Read> {
    initial_reads()
        .into_iter()
        .filter(|r| *r != Read::Activity)
        .collect()
}

/// A read's result, or an event's payload, as a store update.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Projects(Vec<ProjectSummary>),
    Current(Option<ProjectSummary>),
    Overview(Vec<ProjectOverview>),
    Worktrees(ProjectWorktrees),
    Sessions(Vec<WorktreeSession>),
    Activity(Vec<WorktreeActivity>),
    Daemon(DaemonInfo),
    Stats(DaemonStats),
    Recovery(DaemonRecovery),
    Hints(Vec<SessionHint>),
    Health(Vec<HealthFinding>),
    Drives {
        project: String,
        drives: Vec<DriveView>,
    },
    Deps(DepsStatus),
    /// `deps://progress`: the running install's latest step (the settings drawer and the
    /// upgrade dialog show its download progress; the rail's line does not).
    DepsProgress(DepsProgressEvent),
    Providers(ByCli<bool>),
    ActiveTasks(Vec<ActiveTask>),
}

/// The snapshot slot an update writes. What reads each slot decides what a changed slot
/// costs: only a slot the groups read rebuilds them (`build_input`, `props_for` and
/// `settle_ui`); the rest feed the dock or the menus, which are built on demand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Projects,
    Current,
    Overview,
    Worktrees,
    Sessions,
    Activity,
    Daemon,
    Stats,
    Recovery,
    Hints,
    Health,
    Drives,
    Deps,
    DepsProgress,
    Providers,
    ActiveTasks,
}

impl Slot {
    #[cfg(test)]
    pub const ALL: [Slot; 16] = [
        Slot::Projects,
        Slot::Current,
        Slot::Overview,
        Slot::Worktrees,
        Slot::Sessions,
        Slot::Activity,
        Slot::Daemon,
        Slot::Stats,
        Slot::Recovery,
        Slot::Hints,
        Slot::Health,
        Slot::Drives,
        Slot::Deps,
        Slot::DepsProgress,
        Slot::Providers,
        Slot::ActiveTasks,
    ];

    /// The groups read it: `build_input` (projects, the active project, its worktrees,
    /// sessions, tasks and drives, the overview, activity and the live
    /// counts from the hints), `props_for` (health), and
    /// `settle_ui` (the active project and its worktrees).
    pub fn feeds_groups(self) -> bool {
        !matches!(
            self,
            Slot::Daemon
                | Slot::Stats
                | Slot::Recovery
                | Slot::Deps
                | Slot::DepsProgress
                | Slot::Providers
        )
    }

    /// `focus_target` reads it (the active project, its readiness, the selected lane and
    /// its status, all from the projects, the active project and its worktrees), or the
    /// focus event's daemon state does.
    pub fn feeds_focus(self) -> bool {
        matches!(
            self,
            Slot::Projects | Slot::Current | Slot::Worktrees | Slot::Daemon
        )
    }

    /// `board_inputs` reads it: the active project, its worktree names and sessions, and
    /// the selection (settled from the projects and worktrees).
    pub fn feeds_board(self) -> bool {
        matches!(
            self,
            Slot::Projects | Slot::Current | Slot::Worktrees | Slot::Sessions
        )
    }
}

impl Update {
    /// The slot this update writes.
    pub fn slot(&self) -> Slot {
        match self {
            Update::Projects(_) => Slot::Projects,
            Update::Current(_) => Slot::Current,
            Update::Overview(_) => Slot::Overview,
            Update::Worktrees(_) => Slot::Worktrees,
            Update::Sessions(_) => Slot::Sessions,
            Update::Activity(_) => Slot::Activity,
            Update::Daemon(_) => Slot::Daemon,
            Update::Stats(_) => Slot::Stats,
            Update::Recovery(_) => Slot::Recovery,
            Update::Hints(_) => Slot::Hints,
            Update::Health(_) => Slot::Health,
            Update::Drives { .. } => Slot::Drives,
            Update::Deps(_) => Slot::Deps,
            Update::DepsProgress(_) => Slot::DepsProgress,
            Update::Providers(_) => Slot::Providers,
            Update::ActiveTasks(_) => Slot::ActiveTasks,
        }
    }
}

/// What an event means for the store: payloads to apply as they are, and reads to repeat.
pub fn route_event(event: Event) -> (Vec<Update>, Vec<Read>) {
    match event {
        Event::ProjectsReordered(_) => (vec![], vec![Read::Projects]),
        // The registry changed under the app: every project-wide read again (the drives
        // follow through each project's `DrivesChanged`).
        Event::ProjectsChanged => (
            vec![],
            vec![
                Read::Projects,
                Read::Current,
                Read::Overview,
                Read::Worktrees,
                Read::Sessions,
                Read::Hints,
                Read::ActiveTasks,
            ],
        ),
        Event::ProjectChanged(current) => {
            let mut reads = vec![
                Read::Projects,
                Read::Worktrees,
                Read::Sessions,
                Read::ActiveTasks,
                Read::Overview,
            ];
            // The new project's drive bindings feed its lanes.
            if let Some(p) = &current {
                reads.push(Read::Drives(p.resolved_name.clone()));
            }
            (vec![Update::Current(current)], reads)
        }
        Event::WorktreesChanged => (vec![], vec![Read::Worktrees, Read::Overview]),
        Event::SessionsChanged => (vec![], vec![Read::Sessions, Read::Hints, Read::Overview]),
        Event::HealthChanged(findings) => (vec![Update::Health(findings)], vec![]),
        Event::DaemonStatus(info) => (vec![Update::Daemon(info)], vec![]),
        Event::DaemonStats(stats) => (vec![Update::Stats(stats)], vec![]),
        Event::DaemonRecovery(r) => (vec![Update::Recovery(r)], vec![]),
        Event::DepsStatus(s) => (vec![Update::Deps(s)], vec![]),
        Event::DepsProgress(p) => (vec![Update::DepsProgress(p)], vec![]),
        Event::DrivesChanged { project } => (vec![], vec![Read::Drives(project)]),
        // A background workflow discovery changed a selection: the stage rows read again.
        // The rail takes this event before routing, to run the read off its event loop and
        // coalesce a burst of them into one.
        Event::ActivityChanged => (vec![], vec![Read::Activity]),
        // The rail shows each worktree's claimed task; the board reads the rest itself.
        Event::TasksChanged => (vec![], vec![Read::ActiveTasks, Read::Overview]),
        // Only an open diff view reads diffs; the rail has nothing to repeat.
        Event::DiffBaseChanged { .. } => (vec![], vec![]),
        // The banners, the updater store, the perf overlay and the pane overlay store read
        // these themselves.
        Event::AgentUpdatesStatus(_)
        | Event::AgentUpdateRun(_)
        | Event::AgentUpdateStop(_)
        | Event::AgentUpdateRestart(_)
        | Event::PerfSnapshot
        | Event::TransferProgress(_)
        | Event::AgentUpdatePrompt { .. }
        | Event::ResumeNotice { .. }
        | Event::PlainShellNotice { .. }
        | Event::DriveSwap(_) => (vec![], vec![]),
    }
}

/// Run reads concurrently; the updates come back in the order asked. A failed read is
/// reported and skipped, so one bad call never blocks the rest.
pub async fn load_all(keitora: &Keitora, reads: Vec<Read>) -> Vec<Update> {
    let results = join_all(reads.into_iter().map(|read| async move {
        let what = format!("{read:?}");
        let phase = read.phase();
        let loaded = load(keitora, read).await;
        if loaded.is_ok() {
            keitora_probe_counters::stamps::stamp(phase);
        }
        loaded.map_err(|e| (what, e))
    }))
    .await;
    results
        .into_iter()
        .filter_map(|r| {
            r.map_err(|(what, e)| eprintln!("keitora-app: {what} failed: {e}"))
                .ok()
        })
        .collect()
}

/// The latest backend snapshot. `None` (or empty) until its read lands.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub projects: Vec<ProjectSummary>,
    pub current: Option<ProjectSummary>,
    pub overview: Option<Vec<ProjectOverview>>,
    pub worktrees: Option<ProjectWorktrees>,
    pub sessions: Vec<WorktreeSession>,
    pub activity: Vec<WorktreeActivity>,
    pub daemon: Option<DaemonInfo>,
    pub stats: Option<DaemonStats>,
    pub recovery: Option<DaemonRecovery>,
    pub hints: Vec<SessionHint>,
    pub health: Vec<HealthFinding>,
    pub drives: HashMap<String, Vec<DriveView>>,
    pub deps: Option<DepsStatus>,
    pub deps_progress: Option<DepsProgressEvent>,
    pub home: Option<String>,
    pub providers: ByCli<bool>,
    pub active_tasks: Vec<ActiveTask>,
    pub attention: HashMap<String, AttentionKind>,
}

/// A lane focus and/or action parked until its project is active and ready (the earlier
/// TypeScript app's pending switch).
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    /// The project switched to (registry key).
    pub key: String,
    pub worktree: Option<String>,
    pub action: Option<PendingAction>,
    /// The target has been the active project; the switch moving on drops this.
    pub reached: bool,
}

impl Pending {
    /// A lane of project `key` to select once it is ready, with no action.
    fn lane(key: &str, name: &str) -> Self {
        Pending {
            key: key.to_string(),
            worktree: Some(name.to_string()),
            action: None,
            reached: false,
        }
    }
}

/// A lane action to run now, against the active, ready project.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadyAction {
    pub key: String,
    /// The project's resolved name (what session calls take).
    pub resolved: String,
    pub worktree: Option<String>,
    pub action: PendingAction,
}

/// Where a lane click or action goes.
#[derive(Clone, Debug, PartialEq)]
pub enum LaneRoute {
    /// The lane's project is active and ready: done (a selection) or run this.
    Here(Option<ReadyAction>),
    /// The project must be switched to first; the store parked the rest.
    Switch,
}

/// The rail's own state.
#[derive(Clone, Debug, Default)]
pub struct UiState {
    /// The persisted open groups; `None` until something was stored (first run).
    pub stored: Option<Vec<String>>,
    /// The open groups' registry keys (`stored` as a set).
    pub expanded: ExpandedSet,
    /// The active project's key as last seen, so a change of project opens its group.
    pub prev_active: Option<String>,
    /// The active project's selected worktree.
    pub selected: Option<String>,
    pub pending: Option<Pending>,
    /// The Ctrl-held lane numbers are showing.
    pub hints: bool,
    /// Our daemon restart request is in flight.
    pub restart_requesting: bool,
    /// A restart is being asked about or run: further clicks wait (the dock reads
    /// "Restarting…" only once it is confirmed, `restart_requesting`).
    pub restart_pending: bool,
    /// A dropped order the backend has not reported back yet. Transient: never persisted,
    /// and dropped once the backend's order catches up or its projects change.
    pub order: Option<Vec<String>>,
    /// The group drag in progress.
    pub drag: Option<DragState>,
    /// A worktree to select once the worktrees read lists it: (registry key, name), as a
    /// created worktree shows up a read later. Dropped when another project is active.
    pub pending_select: Option<(String, String)>,
    /// A pending selection just landed (in the active project), for the view to show it.
    pub landed_select: bool,
}

/// Everything one group view renders from.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupProps {
    pub group: Arc<GroupModel>,
    pub expanded: bool,
    /// The selected lane; only the active group has one.
    pub selected: Option<String>,
    /// The subtitle's path (`tailPath(shortPath(root, home))`).
    pub path: String,
    /// The subtitle's last activity (`active`, `5m`, …).
    pub ago: Option<String>,
    /// The header's health glyph.
    pub glyph: Option<GlyphView>,
    /// Each lane's health glyph, in lane order.
    pub lane_glyphs: Vec<Option<GlyphView>>,
    /// The cached height (`group_height`).
    pub height: f32,
    /// Show the lane numbers (the active group only, while Ctrl is held).
    pub hints: bool,
    /// This group is being dragged: it stays in place, dimmed.
    pub dragging: bool,
}

impl GroupProps {
    /// Equal in everything but the group model, whose own change `share_groups` reports
    /// (destructured, so a new field can't be left out).
    fn same_view_state(&self, o: &GroupProps) -> bool {
        let GroupProps {
            group: _,
            expanded,
            selected,
            path,
            ago,
            glyph,
            lane_glyphs,
            height,
            hints,
            dragging,
        } = self;
        *expanded == o.expanded
            && *selected == o.selected
            && *path == o.path
            && *ago == o.ago
            && *glyph == o.glyph
            && *lane_glyphs == o.lane_glyphs
            && *height == o.height
            && *hints == o.hints
            && *dragging == o.dragging
    }
}

/// A group's subtitle as last derived: kept while its model and the home directory stay
/// the same, and (the relative time) until `ago_until`.
#[derive(Clone, Debug)]
struct Subtitle {
    group: Arc<GroupModel>,
    home: Option<String>,
    path: String,
    ago: Option<String>,
    ago_until: i64,
}

/// The daemon part of the dock.
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonView {
    /// Never started (or not read yet): nothing.
    Hidden,
    /// Connected, before the first stats sample: a dim dot.
    Pending { count: u32 },
    /// Connected with stats: the info card.
    Card {
        version: Option<String>,
        uptime: String,
        cpu: String,
        mem: String,
        count: u32,
    },
    /// Disconnected: the reason, and the Restart button (`Some(enabled)`) when it helps.
    Offline {
        reason: Option<String>,
        restart: Option<bool>,
    },
}

/// The dock: the daemon readout and the dependency line.
#[derive(Clone, Debug, PartialEq)]
pub struct DockModel {
    pub daemon: DaemonView,
    pub deps: Option<CardModel>,
    /// A restart can start now (not while one runs or ours is in flight).
    pub can_restart: bool,
    /// Live sessions; "Restart to finish" asks first when there are any.
    pub session_count: u32,
}

/// The dock from a snapshot (`DaemonStatusBadge`, `DaemonCard`, `OfflineCard`);
/// `requesting` is our own restart request in flight.
pub fn dock_model(s: &Snapshot, requesting: bool) -> DockModel {
    let phase = s
        .recovery
        .as_ref()
        .map_or(RecoveryPhase::Healthy, |r| r.phase);
    let can_restart = can_restart_now(phase, requesting);
    let daemon = match &s.daemon {
        None => DaemonView::Hidden,
        Some(info) => match info.state {
            DaemonState::NeverStarted => DaemonView::Hidden,
            DaemonState::Connected => match s.stats.as_ref().filter(|st| st.running) {
                None => DaemonView::Pending {
                    count: info.session_count,
                },
                Some(st) => DaemonView::Card {
                    version: st.version.clone(),
                    uptime: st
                        .uptime_secs
                        .map_or_else(|| "—".to_string(), |u| format_uptime(u * 1000)),
                    cpu: st.cpu_percent.map_or_else(|| "—".to_string(), format_cpu),
                    mem: st
                        .mem_bytes
                        .map_or_else(|| "—".to_string(), |b| format_bytes(b as f64)),
                    count: info.session_count,
                },
            },
            DaemonState::Disconnected => DaemonView::Offline {
                reason: info.reason.clone(),
                restart: show_rail_restart(info).then_some(can_restart),
            },
        },
    };
    DockModel {
        daemon,
        deps: card_model(s.deps.as_ref()),
        can_restart,
        session_count: s.daemon.as_ref().map_or(0, |d| d.session_count),
    }
}

/// What the focus view shows: the TopBar's breadcrumb and the stage's lane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusTarget {
    /// The active project's registry key (the breadcrumb's first part).
    pub project: Option<String>,
    /// The selected worktree, once the active project is ready.
    pub worktree: Option<String>,
    /// The lane the stage shows; `None` leaves the stage empty.
    pub lane: Option<StageLane>,
    /// The active project's available lanes in order, once it is ready: the grid's lanes.
    pub lanes: Vec<StageLane>,
}

pub use crate::rail::stage::StageLane;

/// The stage's lane for `selected` in `group`: none when nothing is selected or the
/// worktree is not available (a missing folder leaves the stage empty, as in React).
/// Whether it is missing comes from the backend's state, never from the filesystem.
#[cfg(any(test, feature = "perf"))]
pub fn stage_lane(group: &GroupModel, selected: Option<&str>) -> Option<StageLane> {
    let name = selected?;
    let lane = group.lanes.iter().find(|l| l.name == name)?;
    (lane.status == WorktreeStatus::Available).then(|| to_stage_lane(group, lane))
}

/// Every available lane of `group`, in lane order: the lanes the grid can show.
pub fn stage_lanes(group: &GroupModel) -> Vec<StageLane> {
    group
        .lanes
        .iter()
        .filter(|l| l.status == WorktreeStatus::Available)
        .map(|l| to_stage_lane(group, l))
        .collect()
}

fn to_stage_lane(group: &GroupModel, lane: &LaneModel) -> StageLane {
    StageLane {
        key: format!("{}/{}", group.key, lane.name),
        project: group.key.clone(),
        worktree: lane.name.clone(),
        terminated: lane.terminated,
    }
}

/// What an update changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Keys of the groups whose props changed (new groups included).
    pub changed: BTreeSet<String>,
    /// The group list changed in order, membership, or a group's height.
    pub list_changed: bool,
    pub dock_changed: bool,
    /// The open groups changed: write them to the state file.
    pub save_expanded: bool,
}

impl Changes {
    pub fn merge(&mut self, other: Changes) {
        self.changed.extend(other.changed);
        self.list_changed |= other.list_changed;
        self.dock_changed |= other.dock_changed;
        self.save_expanded |= other.save_expanded;
    }

    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && !self.list_changed && !self.dock_changed && !self.save_expanded
    }
}

/// Which slices of the store changed in a fold, each only on a real change: what the App
/// model's `Changed` tells the views that follow one slice each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slices {
    /// The focus target (active project, selected lane, stage lanes) or the daemon state.
    pub focus: bool,
    /// What the board reads ([`RailStore::board_inputs`]).
    pub board: bool,
    /// A stage lane's drive banner facts ([`RailStore::pane_drive`]).
    pub drive: bool,
    /// The health findings.
    pub health: bool,
    /// The deps snapshot or its install progress.
    pub deps: bool,
    /// The daemon's status, or whether a watched restart is under way.
    pub daemon: bool,
    /// The recovery snapshot.
    pub recovery: bool,
    /// The count of worktrees needing input (the taskbar badge).
    pub badge: bool,
}

impl Slices {
    pub fn any(&self) -> bool {
        self.focus
            || self.board
            || self.drive
            || self.health
            || self.deps
            || self.daemon
            || self.recovery
            || self.badge
    }
}

/// What the slices were last reported as: a slice is reported again only when it differs.
#[derive(Default)]
struct Emitted {
    focus: (FocusTarget, Option<DaemonState>),
    board: BoardInputs,
    drive: Vec<Option<PaneDrive>>,
    badge: usize,
    daemon: Option<DaemonInfo>,
    recovery: Option<DaemonRecovery>,
}

pub struct RailStore {
    pub snap: Snapshot,
    pub ui: UiState,
    clock: Arc<dyn Clock>,
    /// One per group, in display order; the groups' models are `props[i].group`.
    props: Vec<GroupProps>,
    dock: DockModel,
    /// Each group's derived subtitle, by key.
    subtitles: HashMap<String, Subtitle>,
    /// The earliest time a shown relative time ("5m") goes stale.
    labels_until: i64,
    /// The header spans in `geom` need re-deriving (the props changed since).
    heads_stale: bool,
    /// Group rebuilds run, for the tests.
    #[cfg(test)]
    recomputes: u32,
    /// A source of `focus_target` (or the daemon state) changed since the view last
    /// asked (`take_focus_dirty`).
    focus_dirty: bool,
    /// A source of `board_inputs` changed since the view last asked.
    board_dirty: bool,
    /// The health findings changed since the view last asked.
    health_dirty: bool,
    /// The deps snapshot or its progress changed since the view last asked.
    deps_dirty: bool,
    /// The open groups changed since the last recompute reported it.
    expanded_dirty: bool,
    /// Pending actions whose project became ready, for the view to run.
    ready: Vec<ReadyAction>,
    /// Where the groups were laid out at the last prepaint.
    geom: DropGeometry,
    /// How far each group's header is pinned down its card (the sticky header).
    pins: Vec<Option<f32>>,
    /// Derives the active project's attention from its sessions.
    latch: AttentionLatch,
    /// A copy of the active latch as of its last look at its own sessions while its project
    /// was ready (under its key), with the project's resolved name and the overview
    /// generation then: what the handover moves. Not the latch itself, which a switch's
    /// first reads (the new project's sessions, under the old key) reset.
    handover: Option<(String, u64, BgLatch)>,
    /// Background projects' trackers, by resolved name (twin keys share one task DB), while
    /// background tracking is on (`set_background_tracking`).
    background: bool,
    bg_latches: HashMap<String, BgLatch>,
    /// Bumped when the overview changes; and the overview and active project the
    /// background pass last ran for.
    overview_gen: u64,
    bg_from: Option<(u64, String)>,
    /// Bumped whenever the sessions change, and what the attention was last derived from:
    /// a recompute that changes none of it (a tick that moved only activity) skips it.
    sessions_gen: u64,
    derived_from: Option<AttentionInputs>,
    /// What the user is looking at (the shell's view, and whether its window is focused):
    /// the worktree they view is acknowledged and never toasts.
    viewing: View,
    app_focused: bool,
    /// Attention news for the view to toast.
    news: Vec<AttentionNews>,
    /// How many worktrees of the active project need input and haven't been seen (the
    /// taskbar badge).
    badge: usize,
    /// What a screen reader hears about the drag (`rail_announce`), and the latest message
    /// (kept until the next one; the view drops it when a screen reader attaches).
    announcer: Announcer,
    announcement: Option<gpui_kit::SharedString>,
    /// Order saves: one at a time, and the latest waiting drop replaces any other.
    reorder: LatestWins<Vec<String>>,
    /// The last failed order save's message (the rail toasts it).
    reorder_error: Option<String>,
    /// The slices as last reported (`take_slices`).
    emitted: Emitted,
}

/// Everything the attention derivation reads; unchanged, it would derive the same.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AttentionInputs {
    sessions: u64,
    key: Option<String>,
    ready: bool,
    selected: Option<String>,
    viewing: View,
    app_focused: bool,
}

/// A worktree that newly needs input: what its toast says.
#[derive(Clone, Debug, PartialEq)]
pub struct AttentionNews {
    /// The project's registry key.
    pub key: String,
    pub worktree: String,
    pub body: String,
    /// A project that isn't the active one: never on screen, titled with its project.
    pub background: bool,
    /// The user is looking at this worktree (the selected one, in a view that shows
    /// terminals, in a focused window): it never notifies. A background item never is.
    pub suppressed: bool,
}

impl AttentionNews {
    /// Its OS notification's title: `Keitora — {worktree}`, with the project for a
    /// background one.
    pub fn title(&self) -> String {
        if self.background {
            background_notification_title(&self.key, &self.worktree)
        } else {
            notification_title(&self.worktree)
        }
    }

    /// Its in-app toast (a background one keyed by its project too).
    pub fn toast(&self) -> crate::toast::queue::Toast {
        if self.background {
            background_attention_toast(&self.key, &self.worktree, self.body.clone())
        } else {
            attention_toast(&self.worktree, self.body.clone())
        }
    }
}

/// A worktree's attention toast body: its escalation, else its task's title, else
/// `needs attention`.
fn news_body<'a>(
    mut sessions: impl Iterator<Item = &'a WorktreeSession>,
    tasks: &[ActiveTask],
    worktree: &str,
) -> String {
    sessions
        .find(|s| s.worktree == worktree)
        .and_then(escalation_body)
        .or_else(|| {
            tasks
                .iter()
                .find(|t| t.worktree == worktree)
                .map(|t| t.title.clone())
        })
        .unwrap_or_else(|| "needs attention".to_string())
}

/// A background project's attention tracker.
struct BgLatch {
    latch: AttentionLatch,
    /// The key it is stepped under (the one it was created or last active with), so a latch
    /// moved from the active project never resets.
    id: String,
    /// Not stepped until the overview changes past this generation: a latch moved from the
    /// active project waits for an overview at least as fresh as its last sessions.
    hold_until: u64,
}

impl RailStore {
    /// A store on `clock`, shortening paths under `home` (the Run settings' user home).
    pub fn new(clock: Arc<dyn Clock>, home: Option<String>) -> Self {
        let snap = Snapshot {
            providers: initial_availability(),
            home,
            ..Snapshot::default()
        };
        let dock = dock_model(&snap, false);
        RailStore {
            snap,
            ui: UiState::default(),
            clock,
            props: Vec::new(),
            dock,
            subtitles: HashMap::new(),
            labels_until: i64::MAX,
            heads_stale: true,
            #[cfg(test)]
            recomputes: 0,
            focus_dirty: true,
            board_dirty: true,
            health_dirty: false,
            deps_dirty: false,
            expanded_dirty: false,
            ready: Vec::new(),
            geom: DropGeometry::default(),
            pins: Vec::new(),
            latch: AttentionLatch::new(),
            handover: None,
            background: false,
            bg_latches: HashMap::new(),
            overview_gen: 0,
            bg_from: None,
            sessions_gen: 0,
            derived_from: None,
            viewing: View::Board,
            app_focused: false,
            news: Vec::new(),
            badge: 0,
            announcer: Announcer::default(),
            announcement: None,
            reorder: LatestWins::new(),
            reorder_error: None,
            emitted: Emitted::default(),
        }
    }

    /// The drag's latest announcement.
    pub fn announcement(&self) -> Option<&gpui_kit::SharedString> {
        self.announcement.as_ref()
    }

    /// Forget the latest announcement (a screen reader just attached: a node it finds
    /// already named would speak a stale drop).
    pub fn clear_announcement(&mut self) {
        self.announcement = None;
    }

    fn announce(&mut self, message: Option<String>) {
        if let Some(m) = message {
            self.announcement = Some(m.into());
        }
    }

    /// The drag's slot may have moved: say where it would land, once per new position.
    fn announce_move(&mut self) {
        let n = self.props.len();
        let message = self
            .ui
            .drag
            .as_ref()
            .map(|d| (d.key.clone(), d.slot, d.from))
            .and_then(|(key, slot, from)| self.announcer.moved(&key, slot, from, n));
        self.announce(message);
    }

    /// Attention news since the last call (`RailView` toasts it).
    pub fn take_attention_news(&mut self) -> Vec<AttentionNews> {
        std::mem::take(&mut self.news)
    }

    /// The taskbar badge: how many worktrees of the active project need input and haven't
    /// been seen.
    pub fn badge(&self) -> usize {
        self.badge
    }

    /// The view on screen (Board until a shell says otherwise: a root rail shows no
    /// terminal).
    pub fn viewing(&self) -> View {
        self.viewing
    }

    /// Whether the window has the user's focus.
    pub fn app_focused(&self) -> bool {
        self.app_focused
    }

    /// What the user is looking at, for the attention acknowledgement: the shell's view
    /// and whether its window is focused. A root rail shows no terminal: Board.
    pub fn set_viewing(&mut self, view: View, app_focused: bool) -> Changes {
        if (self.viewing, self.app_focused) == (view, app_focused) {
            return Changes::default();
        }
        (self.viewing, self.app_focused) = (view, app_focused);
        self.recompute()
    }

    /// Derive the active project's attention from its sessions (`useAttention`): the
    /// kinds the lanes show, the badge, and the news to toast. Only the active project's
    /// own rows count, and only while it is ready, so a switch never reads the previous
    /// project's sessions as this one's.
    fn derive_attention(&mut self, active_key: Option<&str>, ready: bool) {
        let inputs = AttentionInputs {
            sessions: self.sessions_gen,
            key: active_key.map(str::to_string),
            ready,
            selected: self.ui.selected.clone(),
            viewing: self.viewing,
            app_focused: self.app_focused,
        };
        if self.derived_from.as_ref() == Some(&inputs) {
            return;
        }
        self.derived_from = Some(inputs);
        let resolved = self.active_resolved().map(str::to_string);
        let viewing = self
            .ui
            .selected
            .as_deref()
            .filter(|w| self.app_focused && is_worktree_focused(self.viewing, Some(w), w));
        let own = |s: &&WorktreeSession| resolved.as_deref() == Some(s.project.as_str());
        let view = self.latch.update(
            active_key,
            ready,
            self.snap.sessions.iter().filter(own),
            viewing,
        );
        self.badge = view.badge;
        if let (true, Some(key), Some(resolved), true) =
            (self.background, active_key, resolved.as_deref(), ready)
        {
            if self.snap.sessions.iter().any(|s| own(&s)) {
                let bg = BgLatch {
                    latch: self.latch.clone(),
                    id: key.to_string(),
                    hold_until: 0,
                };
                self.handover = Some((resolved.to_string(), self.overview_gen, bg));
            }
        }
        if let Some(key) = active_key {
            for worktree in view.news {
                let body = news_body(
                    self.snap.sessions.iter().filter(own),
                    &self.snap.active_tasks,
                    &worktree,
                );
                let suppressed = should_suppress_notification(
                    self.app_focused,
                    self.viewing,
                    self.ui.selected.as_deref(),
                    &worktree,
                );
                self.news.push(AttentionNews {
                    key: key.to_string(),
                    worktree,
                    body,
                    background: false,
                    suppressed,
                });
            }
        }
        self.snap.attention = view.kinds;
    }

    /// Track attention in the projects that aren't the active one too (`bg_notifier.rs`),
    /// or stop. Turning it on looks at every background project at once: a silent seed, so
    /// the next real transition is news. The shell turns it on when it posts OS
    /// notifications; nothing else would show a background project's news.
    pub fn set_background_tracking(&mut self, on: bool) {
        self.background = on;
        self.bg_latches.clear();
        self.handover = None;
        self.bg_from = None;
        if on {
            // Look at the active project again (no transition, so no news) to take the
            // handover copy now, not only after its sessions next change.
            let (key, ready) = (self.active_key(), self.active_ready());
            self.derived_from = None;
            self.derive_attention(key.as_deref(), ready);
            let active = self.active_resolved().map(str::to_string);
            self.derive_background(active.as_deref());
        }
    }

    /// A project stopped being the active one: its active tracker becomes its background
    /// one, keeping what it knew, so nothing it already reported is news again and a turn
    /// that ends now still is. Runs before `derive_attention` looks under the new key.
    fn hand_over_attention(&mut self) {
        // No active project for a moment is no move: it may come back the same.
        let moved = matches!(
            (&self.handover, self.active_resolved()),
            (Some((resolved, ..)), Some(active)) if resolved != active
        );
        if let Some((resolved, gen, mut bg)) = self.handover.take_if(|_| moved) {
            // An overview refreshed since the latch's last look steps it at once; an older
            // one waits for the next, so a stale overview can't step it backwards.
            bg.hold_until = if gen < self.overview_gen { 0 } else { gen };
            self.bg_latches.insert(resolved, bg);
        }
    }

    /// Step every background project's tracker from the overview, once per overview or
    /// active-project change, and queue its news (labelled with the registry's twin for
    /// that resolved name). Projects that left the overview, or became the active one, are
    /// forgotten: the active tracker seeds afresh once its project is ready.
    fn derive_background(&mut self, active: Option<&str>) {
        // With no active project for a moment, every project (the one on screen too)
        // would count as background.
        let Some(active) = active.filter(|_| self.background) else {
            return;
        };
        if matches!(&self.bg_from, Some((gen, a)) if *gen == self.overview_gen && a == active) {
            return;
        }
        self.bg_from = Some((self.overview_gen, active.to_string()));
        let Some(overview) = self.snap.overview.as_ref() else {
            return;
        };
        let mut seen = HashSet::new();
        for entry in overview {
            let resolved = entry.resolved_name.as_str();
            if resolved == active || !seen.insert(resolved) {
                continue;
            }
            // Labelled with a registry key (a click switches by it): the twin the registry
            // marks active, else the first, else the overview's own; a latch handed over
            // keeps the key the user was on.
            let projects = &self.snap.projects;
            let bg = self
                .bg_latches
                .entry(resolved.to_string())
                .or_insert_with(|| BgLatch {
                    latch: AttentionLatch::new(),
                    id: active_registry_key(projects, Some(resolved))
                        .filter(|k| projects.iter().any(|p| &p.name == k))
                        .unwrap_or_else(|| entry.key.clone()),
                    hold_until: 0,
                });
            if self.overview_gen <= bg.hold_until {
                continue;
            }
            let view = bg.latch.update(Some(&bg.id), true, &entry.sessions, None);
            for worktree in view.news {
                let body = news_body(entry.sessions.iter(), &entry.active_tasks, &worktree);
                self.news.push(AttentionNews {
                    key: bg.id.clone(),
                    worktree,
                    body,
                    background: true,
                    suppressed: false,
                });
            }
        }
        self.bg_latches.retain(|r, _| seen.contains(r.as_str()));
    }

    /// Start from the state file's open groups (`None`: never stored).
    pub fn load_expanded(&mut self, stored: Option<Vec<String>>) {
        self.ui.expanded = stored.iter().flatten().cloned().collect();
        self.ui.stored = stored;
    }

    /// Apply a set update to the open groups; true when it changed them.
    fn set_expanded_with(&mut self, f: impl FnOnce(&ExpandedSet) -> ExpandedSet) -> bool {
        let next = match apply_expanded(&self.ui.stored, f) {
            Cow::Borrowed(_) => return false,
            Cow::Owned(next) => next,
        };
        self.ui.expanded = next.iter().flatten().cloned().collect();
        self.ui.stored = next;
        self.expanded_dirty = true;
        true
    }

    /// Change the open groups (toggle, collapse others, expand all, forget).
    pub fn update_expanded(&mut self, f: impl FnOnce(&ExpandedSet) -> ExpandedSet) -> Changes {
        self.set_expanded_with(f);
        self.recompute()
    }

    /// Every group's key, in display order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.props.iter().map(|p| p.group.key.as_str())
    }

    pub fn group(&self, key: &str) -> Option<&Arc<GroupModel>> {
        self.props.iter().map(|p| &p.group).find(|g| g.key == key)
    }

    /// Group `key`'s lane `name`.
    pub fn lane(&self, key: &str, name: &str) -> Option<&LaneModel> {
        self.group(key)?.lanes.iter().find(|l| l.name == name)
    }

    /// The registry key of the first group, in display order, whose resolved name is
    /// `resolved`.
    pub fn key_for_resolved(&self, resolved: &str) -> Option<String> {
        self.props
            .iter()
            .find(|p| p.group.resolved_name == resolved)
            .map(|p| p.group.key.clone())
    }

    /// Every project's registry key, in registry order (React's `registryProjects`), for
    /// the project chords. Empty until the active project is ready, so a second chord
    /// mid-switch doesn't cycle from the project being left.
    pub fn project_keys(&self) -> Vec<String> {
        if !self.active_ready() {
            return Vec::new();
        }
        self.snap.projects.iter().map(|p| p.name.clone()).collect()
    }

    /// The active project's available lanes, in rail order: what Ctrl+1..9 number and
    /// Ctrl+Up/Down cycle. Empty until the active project is ready.
    pub fn available_lanes(&self) -> Vec<String> {
        let lanes = (|| {
            let g = self.group(&self.active_key()?)?;
            Some(
                lane_hint_badges(&g.lanes)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
            )
        })();
        lanes.filter(|_| self.active_ready()).unwrap_or_default()
    }

    /// The active project's registry key.
    pub fn active_key(&self) -> Option<String> {
        active_registry_key(&self.snap.projects, self.active_resolved())
    }

    /// Whether a lane action on `key` can run in place: it is the active project and
    /// its worktrees are loaded.
    pub fn is_here(&self, key: &str) -> bool {
        self.active_ready() && self.active_key().as_deref() == Some(key)
    }

    /// A lane click (`selectLane`): select it in place, or park it and switch project.
    pub fn select_lane(&mut self, key: &str, name: &str) -> (LaneRoute, Changes) {
        if self.is_here(key) {
            self.ui.selected = Some(name.to_string());
            return (LaneRoute::Here(None), self.recompute());
        }
        self.ui.pending = Some(Pending::lane(key, name));
        (LaneRoute::Switch, Changes::default())
    }

    /// An attention notification's click: select its lane as a click on it would,
    /// switching to its project when it isn't the active one. A project the registry no
    /// longer has is `None` (nothing to jump to). The active project, still loading, has
    /// the lane parked to land once it is ready, with no second switch.
    ///
    /// A twin of the active project (another key for the same resolved name) is the active
    /// project: the lane is selected there, never by switching twins. The key the
    /// selection went to comes back with the route.
    pub fn jump_lane(&mut self, key: &str, name: &str) -> Option<(String, LaneRoute, Changes)> {
        let resolved = self
            .snap
            .projects
            .iter()
            .find(|p| p.name == key)?
            .resolved_name
            .clone();
        let key = match self.active_key() {
            Some(active) if self.active_resolved() == Some(resolved.as_str()) => active,
            _ => key.to_string(),
        };
        if self.active_key().as_deref() == Some(key.as_str()) && !self.active_ready() {
            // Parked in place; an action already parked for it (a lane action that
            // started the switch) still runs.
            match &mut self.ui.pending {
                Some(p) if p.key == key => p.worktree = Some(name.to_string()),
                pending => *pending = Some(Pending::lane(&key, name)),
            }
            return Some((key, LaneRoute::Here(None), self.recompute()));
        }
        let (route, ch) = self.select_lane(&key, name);
        Some((key, route, ch))
    }

    /// A lane action (`laneAction`, and `newWorktreeIn` without a worktree): run it in
    /// place, or select the lane and run it once the switch to its project settles.
    pub fn lane_action(
        &mut self,
        key: &str,
        worktree: Option<&str>,
        action: PendingAction,
    ) -> LaneRoute {
        if self.is_here(key) {
            let resolved = self.group(key).map(|g| g.resolved_name.clone());
            return LaneRoute::Here(resolved.map(|resolved| ReadyAction {
                key: key.to_string(),
                resolved,
                worktree: worktree.map(str::to_string),
                action,
            }));
        }
        self.ui.pending = Some(Pending {
            key: key.to_string(),
            worktree: worktree.map(str::to_string),
            action: Some(action),
            reached: false,
        });
        LaneRoute::Switch
    }

    /// Select worktree `name` of project `key` (registry key) as soon as the worktrees
    /// read lists it (a worktree just created).
    pub fn select_when_listed(&mut self, key: &str, name: &str) -> Changes {
        self.ui.pending_select = Some((key.to_string(), name.to_string()));
        self.recompute()
    }

    /// Whether a pending selection landed since the last call.
    pub fn take_landed_select(&mut self) -> bool {
        std::mem::take(&mut self.ui.landed_select)
    }

    /// The switch a pending action waits on failed: forget it.
    pub fn drop_pending(&mut self, key: &str) {
        if self.ui.pending.as_ref().is_some_and(|p| p.key == key) {
            self.ui.pending = None;
        }
    }

    /// Pending actions that became runnable, oldest first.
    pub fn take_ready(&mut self) -> Vec<ReadyAction> {
        std::mem::take(&mut self.ready)
    }

    /// Show or hide the lane numbers.
    pub fn set_hints(&mut self, on: bool) -> Changes {
        if self.ui.hints == on {
            return Changes::default();
        }
        self.ui.hints = on;
        self.recompute()
    }

    /// The lane that Ctrl+`n` jumps to: the `n`th of [`Self::available_lanes`].
    pub fn hint_lane(&self, n: usize) -> Option<(String, String)> {
        let name = self.available_lanes().into_iter().nth(n.checked_sub(1)?)?;
        Some((self.active_key()?, name))
    }

    /// Our restart request started or finished: only the dock reads it.
    pub fn set_restart_requesting(&mut self, on: bool) -> Changes {
        self.ui.restart_requesting = on;
        Changes {
            dock_changed: self.redock(),
            ..Changes::default()
        }
    }

    /// The worktree menu for a lane, as it is now; `None` when the lane is gone or is
    /// not an available worktree (those have no menu).
    pub fn worktree_menu(&self, key: &str, name: &str) -> Option<Vec<MenuRow<WorktreeMenuItem>>> {
        let g = self.group(key)?;
        let lane = g.lanes.iter().find(|l| l.name == name)?;
        if lane.status != WorktreeStatus::Available {
            return None;
        }
        Some(worktree_menu_rows(&WorktreeMenuInput {
            project_key: &g.key,
            name,
            cli: lane.cli,
            terminated: lane.terminated,
            inactive: !g.is_active,
            drive: lane.drive.as_ref(),
            available: &self.snap.providers,
            // No transfer runs in the rail yet (`transferBusyKeys` is a stub).
            transfer_busy: false,
        }))
    }

    /// The project menu for a group, as it is now.
    pub fn project_menu(&self, key: &str) -> Option<Vec<MenuRow<ProjectMenuItem>>> {
        let g = self.group(key)?;
        Some(project_menu_rows(
            &g.key,
            &g.summary.root,
            self.active_key().as_deref(),
            std::env::consts::OS,
        ))
    }

    /// The groups' props in display order.
    pub fn props(&self) -> &[GroupProps] {
        &self.props
    }

    pub fn dock(&self) -> &DockModel {
        &self.dock
    }

    pub fn metrics(&self) -> &'static RailMetrics {
        rail_metrics()
    }

    /// What the focus view shows now (the TopBar gets the active project's key
    /// and, once it is ready, the selected worktree; the stage shows that lane).
    pub fn focus_target(&self) -> FocusTarget {
        let ready = self.active_ready();
        let project = self.active_key();
        let worktree = self.ui.selected.clone().filter(|_| ready);
        let group = project
            .as_deref()
            .and_then(|k| self.group(k))
            .filter(|_| ready);
        let lanes = group.map(|g| stage_lanes(g)).unwrap_or_default();
        // The selected lane is one of the available ones (none for a missing worktree).
        let lane = worktree
            .as_deref()
            .and_then(|name| lanes.iter().find(|l| l.worktree == name))
            .cloned();
        FocusTarget {
            project,
            worktree,
            lane,
            lanes,
        }
    }

    /// What the board reads from the rail: the active project (once its worktrees are
    /// loaded), its worktree names and sessions, and the actor (the selected worktree).
    pub fn board_inputs(&self) -> BoardInputs {
        let names: Vec<String> = self
            .snap
            .worktrees
            .iter()
            .flat_map(|w| &w.worktrees)
            .map(|w| w.name.clone())
            .collect();
        board_inputs(
            self.active_resolved(),
            self.active_ready(),
            &names,
            &self.snap.sessions,
            self.ui.selected.as_deref(),
        )
    }

    /// The board's inputs as the board slice last reported them ([`Self::take_slices`]):
    /// what a view following that slice reads, without building them again.
    pub fn reported_board_inputs(&self) -> &BoardInputs {
        &self.emitted.board
    }

    /// Whether a source of `focus_target` or the daemon state changed since the last
    /// call: the view rebuilds the target only then.
    pub fn take_focus_dirty(&mut self) -> bool {
        std::mem::take(&mut self.focus_dirty)
    }

    /// Whether a source of `board_inputs` changed since the last call.
    pub fn take_board_dirty(&mut self) -> bool {
        std::mem::take(&mut self.board_dirty)
    }

    /// Which slices changed since the last call, each only when what it shows really
    /// differs from what was last reported. (The model marks the daemon slice itself when
    /// its restart watch starts or ends.)
    pub fn take_slices(&mut self) -> Slices {
        let mut s = Slices::default();
        let badge = self.badge();
        if badge != self.emitted.badge {
            self.emitted.badge = badge;
            s.badge = true;
        }
        // Each is rebuilt only when one of its sources changed; the equality guards keep
        // the report to real changes.
        if self.take_focus_dirty() {
            let focus = (self.focus_target(), self.daemon_state());
            if focus != self.emitted.focus {
                self.emitted.focus = focus;
                s.focus = true;
            }
        }
        if self.take_board_dirty() {
            let board = self.board_inputs();
            if board != self.emitted.board {
                self.emitted.board = board;
                s.board = true;
            }
        }
        // A few row lookups per lane, on folds only (never per pane batch or frame): every
        // lane the stage can show (the grid shows all of them).
        let drive: Vec<Option<PaneDrive>> = self
            .emitted
            .focus
            .0
            .lanes
            .iter()
            .map(|l| self.pane_drive(l))
            .collect();
        if drive != self.emitted.drive {
            self.emitted.drive = drive;
            s.drive = true;
        }
        s.health = self.take_health_dirty();
        s.deps = self.take_deps_dirty();
        if self.daemon() != self.emitted.daemon.as_ref() {
            self.emitted.daemon = self.daemon().cloned();
            s.daemon = true;
        }
        if self.recovery() != self.emitted.recovery.as_ref() {
            self.emitted.recovery = self.recovery().cloned();
            s.recovery = true;
        }
        s
    }

    /// The resolved name of `lane`'s project: the daemon namespace its sessions, events
    /// and overlay state use.
    pub fn resolved_of(&self, lane: &StageLane) -> Option<String> {
        self.group(&lane.project).map(|g| g.resolved_name.clone())
    }

    /// The drive banner's facts for `lane` (`paneDrive`): its session and activity rows and
    /// its drive binding, all read by the lane's resolved name.
    pub fn pane_drive(&self, lane: &StageLane) -> Option<PaneDrive> {
        let resolved = self.resolved_of(lane)?;
        let session = self
            .snap
            .sessions
            .iter()
            .find(|s| s.project == resolved && s.worktree == lane.worktree);
        let activity = self
            .snap
            .activity
            .iter()
            .find(|a| a.project == resolved && a.worktree == lane.worktree);
        let view = self
            .snap
            .drives
            .get(&resolved)
            .and_then(|vs| vs.iter().find(|v| v.driven == lane.worktree));
        pane_drive(activity, session, view)
    }

    /// Whether the health findings changed since the last call.
    pub fn take_health_dirty(&mut self) -> bool {
        std::mem::take(&mut self.health_dirty)
    }

    /// Whether the deps snapshot or its progress changed since the last call.
    pub fn take_deps_dirty(&mut self) -> bool {
        std::mem::take(&mut self.deps_dirty)
    }

    /// The deps snapshot, once read (the rail's line, the drawer and the upgrade dialog
    /// all read this one).
    pub fn deps(&self) -> Option<&DepsStatus> {
        self.snap.deps.as_ref()
    }

    /// The running install's latest progress event.
    pub fn deps_progress(&self) -> Option<&DepsProgressEvent> {
        self.snap.deps_progress.as_ref()
    }

    /// Every health finding, active and recently cleared (the settings drawer's Health).
    pub fn health(&self) -> &[HealthFinding] {
        &self.snap.health
    }

    /// The store's clock (the Health section's ages).
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// The daemon's connection state, once read.
    pub fn daemon_state(&self) -> Option<DaemonState> {
        self.snap.daemon.as_ref().map(|d| d.state)
    }

    /// The daemon's status, once read (the settings drawer's Daemon section).
    pub fn daemon(&self) -> Option<&DaemonInfo> {
        self.snap.daemon.as_ref()
    }

    /// The recovery snapshot, once read (a restart's outcome).
    pub fn recovery(&self) -> Option<&DaemonRecovery> {
        self.snap.recovery.as_ref()
    }

    /// The active project's resolved name.
    pub fn active_resolved(&self) -> Option<&str> {
        self.snap.current.as_ref().map(|p| p.resolved_name.as_str())
    }

    /// Apply several updates, then recompute once. The groups are rebuilt only when a
    /// slot they read changed, or a shown relative time has gone stale; a batch that
    /// changed only what the dock reads (daemon stats) recomputes the dock alone, and
    /// one that changed nothing (an unchanged poll) recomputes nothing.
    pub fn apply_all(&mut self, updates: impl IntoIterator<Item = Update>) -> Changes {
        let (mut changed, mut groups) = (false, false);
        for u in updates {
            let slot = u.slot();
            if self.set(u) {
                changed = true;
                groups |= slot.feeds_groups();
                self.focus_dirty |= slot.feeds_focus();
                self.board_dirty |= slot.feeds_board();
                self.health_dirty |= slot == Slot::Health;
                self.deps_dirty |= matches!(slot, Slot::Deps | Slot::DepsProgress);
            }
        }
        if groups || self.clock.now_ms() >= self.labels_until {
            return self.rebuild();
        }
        Changes {
            dock_changed: changed && self.redock(),
            ..Changes::default()
        }
    }

    /// Apply one update and recompute.
    #[cfg(test)]
    pub fn apply(&mut self, update: Update) -> Changes {
        self.apply_all([update])
    }

    /// Store an update's data without recomputing; true when it changed the snapshot.
    fn set(&mut self, update: Update) -> bool {
        /// Replace `slot` with `v` unless they are equal.
        fn put<T: PartialEq>(slot: &mut T, v: T) -> bool {
            let changed = *slot != v;
            if changed {
                *slot = v;
            }
            changed
        }
        let s = &mut self.snap;
        match update {
            Update::Projects(v) => {
                let changed = put(&mut s.projects, v);
                // A keyboard drag's slots belong to the old list.
                if changed && self.ui.drag.as_ref().is_some_and(|d| d.keyboard) {
                    self.ui.drag = None;
                }
                changed
            }
            Update::Current(v) => put(&mut s.current, v),
            Update::Overview(v) => {
                let changed = put(&mut s.overview, Some(v));
                self.overview_gen += u64::from(changed);
                changed
            }
            Update::Worktrees(v) => put(&mut s.worktrees, Some(v)),
            Update::Sessions(v) => {
                let changed = put(&mut s.sessions, v);
                self.sessions_gen += u64::from(changed);
                changed
            }
            Update::Activity(v) => put(&mut s.activity, v),
            Update::Daemon(v) => put(&mut s.daemon, Some(v)),
            Update::Stats(v) => put(&mut s.stats, Some(v)),
            Update::Recovery(v) => put(&mut s.recovery, Some(v)),
            Update::Hints(v) => put(&mut s.hints, v),
            Update::Health(v) => put(&mut s.health, v),
            Update::Drives { project, drives } => {
                s.drives.get(&project) != Some(&drives) && {
                    s.drives.insert(project, drives);
                    true
                }
            }
            Update::Deps(v) => put(&mut s.deps, Some(v)),
            Update::DepsProgress(v) => put(&mut s.deps_progress, Some(v)),
            Update::Providers(v) => put(&mut s.providers, with_claude_available(v)),
            Update::ActiveTasks(v) => put(&mut s.active_tasks, v),
        }
    }

    /// Whether the active project's worktrees and sessions belong to it.
    fn active_ready(&self) -> bool {
        match (self.active_resolved(), &self.snap.worktrees) {
            (Some(active), Some(w)) => w.project.as_deref() == Some(active),
            _ => false,
        }
    }

    /// Seed the first-run expansion, open the group of a newly active project, land a
    /// pending lane focus whose project is ready, and keep the selection on an available
    /// lane of the active project.
    fn settle_ui(&mut self, active_key: Option<&str>, active_ready: bool) {
        if let Some(key) = active_key {
            // First run: open the active project's group.
            if self.ui.stored.is_none() {
                self.set_expanded_with(|_| BTreeSet::from([key.to_string()]));
            }
            // A change of active project opens its group; the first key seen only primes.
            if self
                .ui
                .prev_active
                .as_deref()
                .is_some_and(|prev| prev != key)
            {
                self.set_expanded_with(|s| ensure_expanded(s, key).into_owned());
            }
            self.ui.prev_active = Some(key.to_string());
        }
        self.settle_pending(active_key, active_ready);
        self.settle_pending_select(active_key, active_ready);
        if !active_ready {
            return;
        }
        let available: Vec<&str> = self
            .snap
            .worktrees
            .iter()
            .flat_map(|w| &w.worktrees)
            .filter(|w| w.status == WorktreeStatus::Available)
            .map(|w| w.name.as_str())
            .collect();
        let keep = self
            .ui
            .selected
            .as_deref()
            .is_some_and(|s| available.contains(&s));
        if !keep {
            self.ui.selected = available.first().map(|s| s.to_string());
        }
    }

    /// Select the pending worktree once the active project's worktrees list it; drop it
    /// when another project is active.
    fn settle_pending_select(&mut self, active_key: Option<&str>, active_ready: bool) {
        let Some((key, name)) = &self.ui.pending_select else {
            return;
        };
        if active_key != Some(key.as_str()) {
            self.ui.pending_select = None;
            return;
        }
        if !active_ready {
            return;
        }
        let status = self
            .snap
            .worktrees
            .iter()
            .flat_map(|l| &l.worktrees)
            .find(|x| &x.name == name)
            .map(|x| x.status);
        // Listed at all ends the wait: selected when available, else left alone (a lane
        // turning available much later must not take the stage).
        let Some(status) = status else {
            return;
        };
        if let Some((_, name)) = self.ui.pending_select.take() {
            if status == WorktreeStatus::Available {
                self.ui.selected = Some(name);
                self.ui.landed_select = true;
            }
        }
    }

    /// Consume a pending lane focus once its project is active and ready, or drop it when
    /// the active project moved on after reaching it.
    fn settle_pending(&mut self, active_key: Option<&str>, active_ready: bool) {
        let Some(p) = self.ui.pending.as_mut() else {
            return;
        };
        if active_key != Some(p.key.as_str()) {
            if p.reached {
                self.ui.pending = None;
            }
            return;
        }
        p.reached = true;
        if !active_ready {
            return;
        }
        let Some(p) = self.ui.pending.take() else {
            return;
        };
        if let Some(w) = &p.worktree {
            let available = self
                .snap
                .worktrees
                .iter()
                .flat_map(|l| &l.worktrees)
                .any(|x| &x.name == w && x.status == WorktreeStatus::Available);
            if available {
                self.ui.selected = Some(w.clone());
            }
        }
        if let (Some(action), Some(resolved)) = (p.action, self.active_resolved()) {
            self.ready.push(ReadyAction {
                key: p.key,
                resolved: resolved.to_string(),
                worktree: p.worktree,
                action,
            });
        }
    }

    /// `build_groups` input from the snapshot.
    fn build_input(&self, active_key: Option<String>, active_ready: bool) -> BuildGroupsInput {
        let s = &self.snap;
        let active = self.active_resolved().map(str::to_string);
        BuildGroupsInput {
            projects: s.projects.clone(),
            active_resolved_name: active.clone(),
            active_key,
            active_ready,
            active_worktrees: s
                .worktrees
                .as_ref()
                .map(|w| w.worktrees.clone())
                .unwrap_or_default(),
            sessions: s
                .sessions
                .iter()
                .map(|r| (r.worktree.clone(), r.clone()))
                .collect(),
            attention: s.attention.clone(),
            active_task_by_worktree: s
                .active_tasks
                .iter()
                .map(|t| {
                    (
                        t.worktree.clone(),
                        TaskRef {
                            id: t.id,
                            title: t.title.clone(),
                        },
                    )
                })
                .collect(),
            overview: s.overview.clone(),
            activity: s
                .activity
                .iter()
                .map(|a| (activity_key(&a.project, &a.worktree), a.clone()))
                .collect(),
            // Only the active project's bindings (a late answer for another project
            // never shows), keyed by driven worktree (`drivesFor`).
            drives: active
                .as_deref()
                .and_then(|p| s.drives.get(p))
                .map(|views| {
                    views
                        .iter()
                        .map(|v| (v.driven.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            live_counts: counts_by_project(&s.hints),
            selected: self.ui.selected.clone(),
            max_dots: MAX_DOTS,
        }
    }

    /// A group's subtitle: the cached one while its model and home are unchanged (and its
    /// relative time still holds), else derived afresh.
    fn subtitle(&self, g: &Arc<GroupModel>, now: i64) -> Subtitle {
        let home = self.snap.home.as_deref();
        if let Some(c) = self.subtitles.get(&g.key) {
            if Arc::ptr_eq(&c.group, g) && c.home.as_deref() == home && now < c.ago_until {
                return c.clone();
            }
        }
        let (ago, ago_until) = last_activity_label_until(&g.summary_stats, now);
        Subtitle {
            group: Arc::clone(g),
            home: home.map(str::to_string),
            path: tail_path(&short_path(&g.summary.root, home), TAIL_LEVELS),
            ago,
            ago_until,
        }
    }

    fn props_for(&self, g: &Arc<GroupModel>, sub: &Subtitle, health: &HealthIndex) -> GroupProps {
        let expanded = self.ui.expanded.contains(&g.key);
        GroupProps {
            group: Arc::clone(g),
            expanded,
            selected: if g.is_active {
                self.ui.selected.clone()
            } else {
                None
            },
            path: sub.path.clone(),
            ago: sub.ago.clone(),
            glyph: glyph_view(health.scoped(&g.resolved_name, None)),
            lane_glyphs: g
                .lanes
                .iter()
                .map(|l| glyph_view(health.scoped(&g.resolved_name, Some(&l.name))))
                .collect(),
            height: group_height(g, expanded, rail_metrics()),
            hints: g.is_active && self.ui.hints,
            dragging: self.ui.drag.as_ref().is_some_and(|d| d.key == g.key),
        }
    }

    // ── Order and drag ───────────────────────────────────────────────────────

    /// The dropped order still showing, if any.
    #[cfg(test)]
    pub fn order_override(&self) -> Option<&[String]> {
        self.ui.order.as_deref()
    }

    /// A save of `failed` did not go through: show the backend's order again, unless a
    /// later drop has replaced it.
    pub fn rollback_order(&mut self, failed: &[String]) -> Changes {
        if self.ui.order.as_deref() != Some(failed) {
            return Changes::default();
        }
        self.ui.order = None;
        self.recompute()
    }

    /// Record where the group cards were laid out (`cards`, in display order, window
    /// coordinates; `x` is their left edge and width) at a list scroll offset of
    /// `scroll_y`. The headers follow from the model's fixed header heights, re-derived
    /// only when the cards or the groups moved: an unchanged frame (the usual case) costs
    /// a comparison and no allocation. A layout that doesn't match the groups is ignored.
    pub fn set_layout<I>(&mut self, cards: I, x: (f32, f32), scroll_y: f32)
    where
        I: IntoIterator<Item = VSpan>,
        I::IntoIter: ExactSizeIterator + Clone,
    {
        let cards = cards.into_iter();
        if cards.len() != self.props.len() {
            return;
        }
        let g = &self.geom;
        if !self.heads_stale
            && (g.card_left, g.card_width) == x
            && g.scroll_y == scroll_y
            && g.cards.iter().copied().eq(cards.clone())
        {
            return;
        }
        let cards: Vec<VSpan> = cards.collect();
        let m = rail_metrics();
        let heads = cards
            .iter()
            .zip(&self.props)
            .enumerate()
            .map(|(i, (c, p))| {
                // A pinned header is where it is drawn, not where it sits in its card.
                let pin = self.pins.get(i).copied().flatten().unwrap_or(0.0);
                let top = c.top + m.card_border + pin;
                VSpan::new(
                    top,
                    top + header_height(&p.group.summary_stats, p.expanded, m),
                )
            })
            .collect();
        self.geom = DropGeometry {
            list_top: cards.first().map_or(0.0, |c| c.top),
            cards,
            heads,
            card_left: x.0,
            card_width: x.1,
            scroll_y,
        };
        self.heads_stale = false;
    }

    pub fn layout(&self) -> &DropGeometry {
        &self.geom
    }

    /// Where each group's header pins with the list's view top `view_top` px into the
    /// list (the scrolled distance): from the model's heights, in list order.
    pub fn header_pins(&self, view_top: f32) -> Vec<Option<f32>> {
        let m = self.metrics();
        let cards: Vec<PinCard> = self
            .card_tops()
            .map(|(top, p)| {
                let head = header_height(&p.group.summary_stats, p.expanded, m);
                PinCard {
                    head_top: top + m.card_border,
                    room: p.height - 2.0 * m.card_border - head,
                    open: p.expanded,
                }
            })
            .collect();
        header_pins(&cards, view_top)
    }

    /// The list's full height in px (its padding, cards and the gaps between them), from
    /// the model's heights; `None` with no groups, whose placeholder the model doesn't size.
    pub fn content_height(&self) -> Option<f32> {
        let n = self.props.len();
        (n > 0).then(|| {
            let cards: f32 = self.props.iter().map(|p| p.height).sum();
            2.0 * LIST_PAD + cards + (n - 1) as f32 * self.metrics().group_gap
        })
    }

    /// Each group's card top in list px, from the model's heights, with its props.
    fn card_tops(&self) -> impl Iterator<Item = (f32, &GroupProps)> {
        let gap = self.metrics().group_gap;
        self.props.iter().scan(LIST_PAD, move |top, p| {
            let at = *top;
            *top += p.height + gap;
            Some((at, p))
        })
    }

    /// What selects the lane to reveal: the active project, its selected worktree and
    /// whether its group is open, once it is ready; `None` before then.
    pub fn reveal_key(&self) -> Option<(String, String, bool)> {
        let key = self.active_key().filter(|_| self.active_ready())?;
        let selected = self.ui.selected.clone()?;
        let open = self.ui.expanded.contains(&key);
        Some((key, selected, open))
    }

    /// The active group's selected lane in list px (from the model's heights, as laid
    /// out), and the room its pinned header needs above it (`scroll-padding-top`: the
    /// open header and 8 px). `None` while the group is closed or nothing is selected.
    pub fn selected_lane_span(&self) -> Option<(f32, f32, f32)> {
        let selected = self.ui.selected.as_deref()?;
        let m = self.metrics();
        let (top, p) = self.card_tops().find(|(_, p)| p.group.is_active)?;
        if !p.expanded {
            return None;
        }
        let head = header_height(&p.group.summary_stats, true, m);
        let mut y = top + m.card_border + head + m.lanes_pad_t;
        for lane in &p.group.lanes {
            let h = lane_height(lane, m);
            if lane.name == selected {
                return Some((y, y + h, head + 8.0));
            }
            y += h + m.lane_margin_b;
        }
        None
    }

    /// The headers' pins as last drawn.
    pub fn pins(&self) -> &[Option<f32>] {
        &self.pins
    }

    /// The headers' pins as drawn; the drag's header spans follow them.
    pub fn set_pins(&mut self, pins: Vec<Option<f32>>) {
        if self.pins != pins {
            self.pins = pins;
            self.heads_stale = true;
        }
    }

    /// The header height of the group `key` (the lifted copy's box).
    pub fn head_height(&self, key: &str) -> Option<f32> {
        let p = self.props.iter().find(|p| p.group.key == key)?;
        Some(header_height(
            &p.group.summary_stats,
            p.expanded,
            rail_metrics(),
        ))
    }

    /// Pick up the group `key`, held `grab_y` below its header's top.
    pub fn begin_drag(&mut self, key: &str, grab_y: f32) -> Changes {
        let Some(from) = self.props.iter().position(|p| p.group.key == key) else {
            return Changes::default();
        };
        let head_h = self.head_height(key).unwrap_or(0.0);
        self.ui.drag = Some(DragState::new(key, from, grab_y, head_h));
        let picked = self.announcer.start(key, from, self.props.len());
        self.announce(Some(picked));
        self.recompute()
    }

    pub fn drag(&self) -> Option<&DragState> {
        self.ui.drag.as_ref()
    }

    /// Pick group `key` up from the keyboard: no pointer tracks it, and it starts where
    /// it is.
    pub fn begin_keyboard_drag(&mut self, key: &str) -> Changes {
        let Some(from) = self.props.iter().position(|p| p.group.key == key) else {
            return Changes::default();
        };
        let head_h = self.head_height(key).unwrap_or(0.0);
        self.ui.drag = Some(DragState::keyboard(key, from, head_h));
        let picked = self.announcer.start(key, from, self.props.len());
        self.announce(Some(picked));
        self.recompute()
    }

    /// Where a drag's slot is, from the list's top, as last laid out (unlike the line, not
    /// held inside the view).
    pub fn drop_slot_offset(&self) -> Option<f32> {
        let d = self.ui.drag.as_ref()?;
        line_offset(&self.geom.cards, d.slot as i64, self.geom.list_top)
    }

    /// Move a keyboard drag's slot one step (`dir` -1 up, +1 down), past the slots that
    /// would leave the group where it is.
    pub fn step_keyboard_drag(&mut self, dir: i32) {
        let n = self.props.len();
        if let Some(d) = self.ui.drag.as_mut().filter(|d| d.keyboard) {
            d.slot = step_slot(d.slot, dir, d.from, n);
        }
        self.announce_move();
    }

    /// The drop line's offset from the list's top, while it shows.
    pub fn drop_line(&self) -> Option<f32> {
        self.ui.drag.as_ref().and_then(|d| d.line)
    }

    /// Re-derive the slot and the line against the last layout, shifted to the list's
    /// scroll offset now (`scroll_y`); `pointer_y` is a new pointer position, if any.
    /// True when the slot or the line changed.
    pub fn drag_to(&mut self, pointer_y: Option<f32>, scroll_y: f32, view: Option<VSpan>) -> bool {
        let Some(d) = self.ui.drag.as_mut() else {
            return false;
        };
        let geom = self.geom.scrolled(scroll_y);
        if geom.heads.len() != self.props.len() {
            return false;
        }
        if pointer_y.is_some() {
            d.pointer_y = pointer_y;
        }
        let from = self.props.iter().position(|p| p.group.key == d.key);
        let changed = track(d, from, &geom, view);
        if changed {
            self.announce_move();
        }
        changed
    }

    /// Drop the dragged group where the line is: show the new order at once and return it
    /// to be saved; `None` when nothing moves.
    pub fn drop_drag(&mut self) -> (Option<Vec<String>>, Changes) {
        let Some(d) = self.ui.drag.take() else {
            return (None, Changes::default());
        };
        let keys: Vec<String> = self.keys().map(str::to_string).collect();
        let dropped = self.announcer.dropped(&d.key, d.slot, d.from, keys.len());
        self.announce(Some(dropped));
        let next = move_to_slot(&keys, &d.key, d.slot as i64);
        if let Some(order) = &next {
            self.ui.order = Some(order.clone());
        }
        (next, self.recompute())
    }

    /// Put the group back: the drag was cancelled or ended without a drop.
    pub fn cancel_drag(&mut self) -> Changes {
        let Some(d) = self.ui.drag.take() else {
            return Changes::default();
        };
        let cancelled = self.announcer.cancelled(&d.key);
        self.announce(Some(cancelled));
        self.recompute()
    }

    /// Rebuild the groups, their props and the dock after a change to the rail's own
    /// state; report what changed since the last call. The selection may have moved, so
    /// the focus target and the board inputs are rebuilt on the next ask.
    pub fn recompute(&mut self) -> Changes {
        self.focus_dirty = true;
        self.board_dirty = true;
        self.rebuild()
    }

    /// The dock from the snapshot; true when it changed.
    fn redock(&mut self) -> bool {
        let dock = dock_model(&self.snap, self.ui.restart_requesting);
        let changed = dock != self.dock;
        if changed {
            self.dock = dock;
        }
        changed
    }

    /// Rebuild the groups and their props, and the dock; report what changed.
    fn rebuild(&mut self) -> Changes {
        #[cfg(test)]
        {
            self.recomputes += 1;
        }
        let active_key = self.active_key();
        let ready = self.active_ready();
        self.settle_ui(active_key.as_deref(), ready);
        self.hand_over_attention();
        self.derive_attention(active_key.as_deref(), ready);
        let active = self.active_resolved().map(str::to_string);
        self.derive_background(active.as_deref());

        let mut next = build_groups(&self.build_input(active_key, ready));
        // A dropped order shows until the backend's own order catches up with it.
        let incoming: Vec<String> = next.iter().map(|g| g.key.clone()).collect();
        self.ui.order = settle_override(self.ui.order.as_deref(), &incoming);
        if let Some(order) = &self.ui.order {
            next = apply_order(&next, Some(order), |g| g.key.as_str());
        }
        let prev_groups: Vec<Arc<GroupModel>> =
            self.props.iter().map(|p| Arc::clone(&p.group)).collect();
        // The one change test for a group's model: `share_groups` keeps an equal model's
        // `Arc` and names the rest; the props compare only what is left.
        let shared = share_groups(Some(&prev_groups), next);

        let now = self.clock.now_ms();
        let health = HealthIndex::new(&self.snap.health);
        let mut subtitles = HashMap::with_capacity(shared.groups.len());
        let mut props = Vec::with_capacity(shared.groups.len());
        for g in &shared.groups {
            let sub = self.subtitle(g, now);
            props.push(self.props_for(g, &sub, &health));
            subtitles.insert(g.key.clone(), sub);
        }
        self.labels_until = subtitles
            .values()
            .map(|s| s.ago_until)
            .min()
            .unwrap_or(i64::MAX);
        self.subtitles = subtitles;

        let prev: HashMap<&str, &GroupProps> = self
            .props
            .iter()
            .map(|p| (p.group.key.as_str(), p))
            .collect();
        let mut changes = Changes {
            save_expanded: std::mem::take(&mut self.expanded_dirty),
            ..Changes::default()
        };
        for p in &props {
            let key = p.group.key.as_str();
            match prev.get(key) {
                Some(old) if !shared.changed.contains(key) && old.same_view_state(p) => {}
                Some(old) => {
                    if old.height != p.height {
                        changes.list_changed = true;
                    }
                    changes.changed.insert(key.to_string());
                }
                None => {
                    changes.changed.insert(key.to_string());
                }
            }
        }
        if props.len() != self.props.len()
            || props
                .iter()
                .zip(&self.props)
                .any(|(a, b)| a.group.key != b.group.key)
        {
            changes.list_changed = true;
        }
        if changes.list_changed || !changes.changed.is_empty() {
            self.heads_stale = true;
        }
        self.props = props;
        changes.dock_changed = self.redock();
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::expand::{collapse_others, expand_all, forget, toggle};
    use futures::executor::block_on;
    use keitora_demo::{Demo, TICK_MS};
    use keitora_surfaces::clock::FixedClock;
    use keitora_surfaces::ManualTimer;
    use keitora_surfaces::SessionState;

    fn mock(name: &str) -> Demo {
        Demo::named(name, Arc::new(ManualTimer::new())).expect("scenario")
    }

    /// A store loaded from a mock, with a clock frozen at the mock's start.
    fn loaded(m: &Demo) -> (RailStore, Changes) {
        let mut store = RailStore::new(Arc::new(FixedClock::new(m.now_ms())), m.user_home());
        let updates = block_on(load_all(&m.keitora(), initial_reads()));
        let changes = store.apply_all(updates);
        (store, changes)
    }

    fn keys(store: &RailStore) -> Vec<&str> {
        store.props().iter().map(|p| p.group.key.as_str()).collect()
    }

    #[test]
    fn slices_are_reported_once_per_real_change() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let first = store.take_slices();
        assert!(first.focus && first.board && first.daemon, "{first:?}");
        // Nothing moved since: nothing to report.
        assert!(!store.take_slices().any());
    }

    #[test]
    fn the_content_height_is_the_padded_cards_and_the_gaps_between_them() {
        let empty = RailStore::new(Arc::new(FixedClock::new(0)), None);
        assert_eq!(empty.content_height(), None);
        let m = mock("normal");
        let (store, _) = loaded(&m);
        assert!(store.props().len() > 1);
        // The last card's bottom plus the bottom padding: no trailing gap.
        let (top, last) = store.card_tops().last().unwrap();
        assert_eq!(store.content_height(), Some(top + last.height + LIST_PAD));
    }

    #[test]
    fn gpui_metrics_are_whole_pixels() {
        let m = rail_metrics();
        assert_eq!(m.lane_task_row, 16.0);
        assert_eq!(m.lane_branch_row, 12.0);
        assert_eq!(m.lane_head_row, RailMetrics::default().lane_head_row);
    }

    #[test]
    fn the_initial_load_builds_every_group_in_display_order() {
        let m = mock("normal");
        let (store, changes) = loaded(&m);
        assert_eq!(
            keys(&store),
            ["my-game", "shared-tools", "proj", "other-proj"]
        );
        assert!(changes.list_changed && changes.dock_changed);
        assert_eq!(changes.changed.len(), 4);
        // The active group renders its rich lanes and is the only one open.
        let active = &store.props()[0];
        assert!(active.group.is_active && active.expanded);
        assert!(!active.group.loading);
        assert_eq!(active.group.lanes.len(), 4);
        assert!(store.props()[1..].iter().all(|p| !p.expanded));
        // The selection lands on the first available lane.
        assert_eq!(active.selected.as_deref(), Some("main"));
        assert_eq!(store.ui.selected.as_deref(), Some("main"));
    }

    /// The perf overlay names a project by its resolved name; the shell needs the
    /// registry key to select a lane in it.
    #[test]
    fn key_for_resolved_maps_a_resolved_name_to_its_registry_key() {
        let m = mock("normal");
        let (store, _) = loaded(&m);
        assert_eq!(store.key_for_resolved("proj-core").as_deref(), Some("proj"));
        assert_eq!(
            store.key_for_resolved("my-game").as_deref(),
            Some("my-game")
        );
    }

    /// An unknown name maps to nothing (React's `find` misses, and nothing happens).
    #[test]
    fn key_for_resolved_has_no_key_for_an_unknown_name() {
        let m = mock("normal");
        let (store, _) = loaded(&m);
        assert_eq!(store.key_for_resolved("nowhere"), None);
        // A registry key is not a resolved name.
        assert_eq!(store.key_for_resolved("proj"), None);
    }

    /// Two projects sharing a resolved name: the first in display order wins.
    #[test]
    fn key_for_resolved_takes_the_first_group_in_display_order() {
        let mut scenario = keitora_demo::Scenario::named("normal").unwrap();
        let other = scenario
            .projects
            .iter_mut()
            .find(|p| p.key == "other-proj")
            .unwrap();
        other.resolved_name = Some("proj-core".into());
        let m = Demo::new(scenario, Arc::new(ManualTimer::new()));
        let (store, _) = loaded(&m);
        assert_eq!(
            keys(&store),
            ["my-game", "shared-tools", "proj", "other-proj"]
        );
        assert_eq!(store.key_for_resolved("proj-core").as_deref(), Some("proj"));
    }

    #[test]
    fn the_focus_target_is_the_active_project_and_its_selected_lane() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let t = store.focus_target();
        assert_eq!(t.project.as_deref(), Some("my-game"));
        assert_eq!(t.worktree.as_deref(), Some("main"));
        let lane = t.lane.unwrap();
        assert_eq!(lane.key, "my-game/main");
        assert_eq!(
            (lane.project.as_str(), lane.worktree.as_str()),
            ("my-game", "main")
        );
        assert!(!lane.terminated);
        // A terminated lane is still shown (with its Launch overlay).
        store.select_lane("my-game", "charlie");
        let lane = store.focus_target().lane.unwrap();
        assert_eq!(lane.key, "my-game/charlie");
        assert!(lane.terminated);
        assert_eq!(store.daemon_state(), Some(DaemonState::Connected));
        // Before anything is loaded there is no project and no lane.
        let empty = RailStore::new(Arc::new(FixedClock::new(0)), None);
        assert_eq!(empty.focus_target(), FocusTarget::default());
        assert_eq!(empty.daemon_state(), None);
    }

    #[test]
    fn the_board_inputs_are_the_active_projects_worktrees_sessions_and_actor() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let b = store.board_inputs();
        assert_eq!(b.project.as_deref(), Some("my-game"));
        assert_eq!(b.worktree_names, ["main", "alpha", "bravo", "charlie"]);
        assert_eq!(b.actor.as_deref(), Some("main"));
        assert_eq!(b.sessions.len(), 4);
        assert_eq!(
            b.sessions["bravo"].state,
            keitora_surfaces::SessionState::Idle
        );
        store.select_lane("my-game", "alpha");
        assert_eq!(store.board_inputs().actor.as_deref(), Some("alpha"));
        let empty = RailStore::new(Arc::new(FixedClock::new(0)), None);
        assert_eq!(empty.board_inputs(), BoardInputs::default());
    }

    #[test]
    fn a_missing_worktree_leaves_the_stage_empty() {
        let m = mock("normal");
        let (store, _) = loaded(&m);
        let proj = store.group("proj").unwrap();
        let charlie = proj.lanes.iter().find(|l| l.name == "charlie").unwrap();
        assert_eq!(charlie.status, WorktreeStatus::Missing);
        assert_eq!(stage_lane(proj, Some("charlie")), None);
        assert_eq!(stage_lane(proj, None), None);
        assert_eq!(stage_lane(proj, Some("nope")), None);
        assert_eq!(
            stage_lane(proj, Some("main")).map(|l| l.key),
            Some("proj/main".to_string())
        );
        // The grid's lanes: every available one in lane order, so never `charlie`.
        let want: Vec<&str> = proj
            .lanes
            .iter()
            .filter(|l| l.status == WorktreeStatus::Available)
            .map(|l| l.name.as_str())
            .collect();
        let got = stage_lanes(proj);
        assert_eq!(
            got.iter().map(|l| l.worktree.as_str()).collect::<Vec<_>>(),
            want
        );
        assert!(want.len() >= 2 && !want.contains(&"charlie"), "{want:?}");
        assert!(got.iter().all(|l| l.key == format!("proj/{}", l.worktree)));
    }

    #[test]
    fn props_carry_the_cached_height_and_subtitle() {
        let m = mock("normal");
        let (store, _) = loaded(&m);
        for p in store.props() {
            assert_eq!(
                p.height,
                group_height(&p.group, p.expanded, store.metrics()),
                "{}",
                p.group.key
            );
            assert_eq!(p.lane_glyphs.len(), p.group.lanes.len());
        }
        // A path outside home stays whole when it is no deeper than the tail.
        assert_eq!(store.props()[0].path, "D:/repos/my-game");
        assert!(store.props()[0].ago.is_some());
    }

    #[test]
    fn a_repeated_load_changes_nothing() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let again = block_on(load_all(&m.keitora(), initial_reads()));
        let changes = store.apply_all(again);
        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn a_tick_changes_only_the_groups_whose_data_moved() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let before: Vec<GroupProps> = store.props().to_vec();
        let mut rx = m.keitora().subscribe();
        m.tick();
        // The activity poll, then the events the tick pushed, routed as the pump does.
        let mut changes = store.apply_all(block_on(load_all(&m.keitora(), vec![Read::Activity])));
        while let Ok(ev) = rx.try_recv() {
            let (ups, reads) = route_event(ev);
            changes.merge(store.apply_all(ups));
            changes.merge(store.apply_all(block_on(load_all(&m.keitora(), reads))));
        }
        assert!(!changes.changed.is_empty(), "a tick moves something");
        for p in store.props() {
            let old = before.iter().find(|b| b.group.key == p.group.key).unwrap();
            if changes.changed.contains(&p.group.key) {
                assert_ne!(old, p, "{} reported but equal", p.group.key);
            } else {
                assert_eq!(old, p, "{} changed but not reported", p.group.key);
                // Unchanged groups keep the very same model.
                assert!(Arc::ptr_eq(&old.group, &p.group));
            }
        }
    }

    #[test]
    fn an_unchanged_update_skips_the_recompute_until_a_label_goes_stale() {
        let m = mock("normal");
        let clock = Arc::new(FixedClock::new(m.now_ms()));
        let mut store = RailStore::new(clock.clone(), m.user_home());
        store.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        let (runs, before) = (store.recomputes, store.props().to_vec());
        // The same activity again: nothing to rebuild.
        let ch = store.apply_all(block_on(load_all(&m.keitora(), vec![Read::Activity])));
        assert!(ch.is_empty(), "{ch:?}");
        assert_eq!(store.recomputes, runs);
        // An hour on, the shown relative times are stale: the same update recomputes, and
        // only the groups whose label moved change.
        clock.advance(3_600_000);
        let ch = store.apply_all(block_on(load_all(&m.keitora(), vec![Read::Activity])));
        assert_eq!(store.recomputes, runs + 1);
        assert!(!ch.changed.is_empty());
        for p in store.props() {
            let old = before.iter().find(|b| b.group.key == p.group.key).unwrap();
            assert_eq!(ch.changed.contains(&p.group.key), old.ago != p.ago);
        }
    }

    #[test]
    fn read_phase_names_are_distinct_and_cover_initial_reads() {
        let mut reads = initial_reads();
        reads.push(Read::Drives("proj".into()));
        let names: Vec<&str> = reads.iter().map(Read::phase).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{names:?}");
        for n in &names {
            assert!(
                n.starts_with("read_")
                    && n[5..].bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{n}"
            );
        }
        assert_eq!(Read::Projects.phase(), "read_projects");
        assert_eq!(Read::Drives("x".into()).phase(), "read_drives");
        assert!(names.contains(&"read_activity"));
    }

    #[test]
    fn the_first_batch_is_every_startup_read_but_activity() {
        let all = initial_reads();
        assert!(all.contains(&Read::Activity));
        let first = first_batch_reads();
        assert!(!first.contains(&Read::Activity));
        for r in all.iter().filter(|r| **r != Read::Activity) {
            assert!(first.contains(r), "{r:?} is in the first batch");
        }
        assert_eq!(first.len() + 1, all.len());
    }

    #[test]
    fn load_all_keeps_the_order_asked_and_skips_failures() {
        let m = mock("normal");
        let ups = block_on(load_all(
            &m.keitora(),
            vec![Read::Deps, Read::Drives("nope".into()), Read::Daemon],
        ));
        assert!(
            matches!(ups[..], [Update::Deps(_), Update::Daemon(_)]),
            "{ups:?}"
        );
    }

    #[test]
    fn health_marks_only_the_affected_group() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let finding = HealthFinding {
            project: "other-proj".into(),
            worktree: "main".into(),
            check_id: "check".into(),
            severity: keitora_surfaces::Severity::Error,
            message: "broken".into(),
            detail: serde_json::Value::Null,
            first_seen: 0,
            last_seen: 0,
            occurrences: 1,
            cleared_at: None,
            remedy: String::new(),
            remedy_at: None,
        };
        store.take_focus_dirty();
        store.take_board_dirty();
        let mut findings = store.snap.health.clone();
        findings.push(finding);
        let changes = store.apply(Update::Health(findings));
        assert_eq!(changes.changed, BTreeSet::from(["other-proj".to_string()]));
        assert!(!changes.list_changed);
        assert!(
            !store.take_focus_dirty() && !store.take_board_dirty(),
            "health rebuilds neither the focus target nor the board inputs"
        );
        let p = store
            .props()
            .iter()
            .find(|p| p.group.key == "other-proj")
            .unwrap();
        assert!(p.glyph.is_some());
    }

    #[test]
    fn expanding_a_group_changes_its_height_and_the_list() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let changes = store.update_expanded(|s| toggle(s, "shared-tools"));
        assert!(changes.save_expanded);
        assert_eq!(
            changes.changed,
            BTreeSet::from(["shared-tools".to_string()])
        );
        assert!(changes.list_changed, "a height change relays the list");
    }

    #[test]
    fn a_reorder_event_reloads_the_projects_and_moves_the_list() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        let order: Vec<String> = ["proj", "my-game", "shared-tools", "other-proj"]
            .map(String::from)
            .to_vec();
        block_on(m.keitora().projects.reorder_projects(&order)).unwrap();
        let ev = rx.try_recv().unwrap();
        let (ups, reads) = route_event(ev);
        assert_eq!(reads, vec![Read::Projects]);
        let mut changes = store.apply_all(ups);
        changes.merge(store.apply_all(block_on(load_all(&m.keitora(), reads))));
        assert_eq!(
            keys(&store),
            ["proj", "my-game", "shared-tools", "other-proj"]
        );
        assert!(changes.list_changed);
        assert!(changes.changed.is_empty(), "no group's data moved");
    }

    #[test]
    fn projects_changed_rereads_the_list_the_active_project_and_the_lanes() {
        let (ups, reads) = route_event(Event::ProjectsChanged);
        assert!(ups.is_empty());
        for read in [
            Read::Projects,
            Read::Current,
            Read::Overview,
            Read::Worktrees,
            Read::Sessions,
            Read::Hints,
            Read::ActiveTasks,
        ] {
            assert!(reads.contains(&read), "{read:?} in {reads:?}");
        }
        // As the backend tells it: the event, then each project's drives.
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        m.registry_changed();
        assert!(matches!(rx.try_recv(), Ok(Event::ProjectsChanged)));
        let mut drives = 0;
        while let Ok(ev) = rx.try_recv() {
            drives += usize::from(matches!(ev, Event::DrivesChanged { .. }));
        }
        assert_eq!(drives, keys(&store).len());
        let changes = store.apply_all(block_on(load_all(&m.keitora(), reads)));
        assert!(changes.changed.is_empty(), "nothing moved on disk");
    }

    #[test]
    fn events_route_to_payloads_and_reads() {
        let (ups, reads) = route_event(Event::WorktreesChanged);
        assert!(ups.is_empty());
        assert_eq!(reads, vec![Read::Worktrees, Read::Overview]);
        let (ups, reads) = route_event(Event::DrivesChanged {
            project: "proj".into(),
        });
        assert!(ups.is_empty());
        assert_eq!(reads, vec![Read::Drives("proj".into())]);
        let (ups, reads) = route_event(Event::ProjectChanged(None));
        assert_eq!(ups, vec![Update::Current(None)]);
        assert!(reads.contains(&Read::Worktrees) && reads.contains(&Read::Projects));
        let (_, reads) = route_event(Event::SessionsChanged);
        assert!(reads.contains(&Read::Hints));
        let (ups, reads) = route_event(Event::TasksChanged);
        assert!(ups.is_empty());
        assert_eq!(reads, vec![Read::ActiveTasks, Read::Overview]);
    }

    /// A finished workflow discovery re-reads activity and nothing else.
    #[test]
    fn an_activity_change_routes_to_the_activity_read_only() {
        assert_eq!(
            route_event(Event::ActivityChanged),
            (vec![], vec![Read::Activity])
        );
    }

    /// A resume notice is for the pane overlay store: the rail neither updates nor
    /// re-reads anything for it.
    #[test]
    fn a_resume_notice_routes_to_nothing() {
        let (ups, reads) = route_event(Event::ResumeNotice {
            project: "proj-core".into(),
            worktree: "alpha".into(),
            outcome: keitora_surfaces::ResumeOutcome::Resumed,
            fell_back: false,
        });
        assert_eq!((ups, reads), (vec![], vec![]));
    }

    /// So is a plain shell's notice.
    #[test]
    fn a_plain_shell_notice_routes_to_nothing() {
        let (ups, reads) = route_event(Event::PlainShellNotice {
            project: "proj-core".into(),
            worktree: "alpha".into(),
            why: "no agent".into(),
        });
        assert_eq!((ups, reads), (vec![], vec![]));
    }

    /// `deps://status` replaces the rail's deps snapshot with no re-read.
    #[test]
    fn a_deps_status_event_replaces_the_deps_line() {
        let s = keitora_surfaces::DepsStatus::default();
        let (ups, reads) = route_event(Event::DepsStatus(s.clone()));
        assert!(reads.is_empty());
        assert!(matches!(ups.as_slice(), [Update::Deps(d)] if *d == s));
    }

    /// `deps://progress` folds into its own slot, which marks the deps dirty (the drawer
    /// and the upgrade dialog follow it) but rebuilds no group and leaves the dock alone.
    #[test]
    fn deps_progress_folds_into_the_store() {
        let p = keitora_surfaces::DepsProgressEvent {
            run_id: 1,
            stage: keitora_surfaces::DepsStage::Downloading,
            downloaded: 10,
            total: Some(100),
            line: None,
        };
        let (ups, reads) = route_event(Event::DepsProgress(p.clone()));
        assert!(reads.is_empty());
        assert!(matches!(ups.as_slice(), [Update::DepsProgress(e)] if *e == p));
        assert!(!Slot::DepsProgress.feeds_groups());
        assert!(!Slot::DepsProgress.feeds_focus());
        assert!(!Slot::DepsProgress.feeds_board());
        let mut store = RailStore::new(Arc::new(FixedClock::new(0)), None);
        store.take_deps_dirty();
        let ch = store.apply(Update::DepsProgress(p.clone()));
        assert!(!ch.dock_changed);
        assert_eq!(store.deps_progress(), Some(&p));
        assert!(store.take_deps_dirty());
        assert!(!store.take_deps_dirty());
        // The same event again changes nothing.
        store.apply(Update::DepsProgress(p));
        assert!(!store.take_deps_dirty());
        store.apply(Update::Deps(keitora_surfaces::DepsStatus::default()));
        assert!(store.take_deps_dirty());
    }

    /// The banner and overlay events are someone else's: the rail neither updates nor
    /// re-reads anything on them.
    #[test]
    fn banner_and_overlay_events_leave_the_rail_alone() {
        use keitora_surfaces::agent_updates::{
            AgentRunEvent, AgentSessionsEvent, AgentUpdatesSnapshot, RunOutcome,
        };
        let events = [
            Event::AgentUpdatesStatus(AgentUpdatesSnapshot::default()),
            Event::AgentUpdateRun(AgentRunEvent {
                cli: keitora_surfaces::CliKind::Claude,
                outcome: RunOutcome::TimedOut,
            }),
            Event::AgentUpdateStop(AgentSessionsEvent {
                cli: keitora_surfaces::CliKind::Claude,
                keys: Vec::new(),
            }),
            Event::AgentUpdateRestart(AgentSessionsEvent {
                cli: keitora_surfaces::CliKind::Codex,
                keys: Vec::new(),
            }),
            Event::PerfSnapshot,
        ];
        for ev in events {
            let (ups, reads) = route_event(ev.clone());
            assert!(ups.is_empty() && reads.is_empty(), "{ev:?}");
        }
    }

    #[test]
    fn a_project_change_rereads_the_new_projects_drives() {
        let m = mock("normal");
        let current = block_on(m.keitora().projects.current_project()).unwrap();
        let resolved = current.as_ref().unwrap().resolved_name.clone();
        let (_, reads) = route_event(Event::ProjectChanged(current));
        assert_eq!(reads.last(), Some(&Read::Drives(resolved)));
        let (_, reads) = route_event(Event::ProjectChanged(None));
        assert!(!reads.iter().any(|r| matches!(r, Read::Drives(_))));
    }

    #[test]
    fn a_drives_changed_event_updates_the_lanes_drive_chip() {
        use crate::rail::drive_badge::drive_tag;
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        // The rail reads the active project's bindings once it is known.
        let active = store.active_resolved().unwrap().to_string();
        store.apply_all(block_on(load_all(
            &m.keitora(),
            vec![Read::Drives(active.clone())],
        )));
        let alpha = |s: &RailStore| {
            s.props()[0]
                .group
                .lanes
                .iter()
                .find(|l| l.name == "alpha")
                .cloned()
                .unwrap()
        };
        let chip = |s: &RailStore| {
            let l = alpha(s);
            drive_tag(l.drive.as_ref(), l.session_state).unwrap().text
        };
        assert_eq!(alpha(&store).drive.unwrap().pending_prompts, 2);
        assert!(!chip(&store).contains("paused"), "{}", chip(&store));

        // Pausing the driver pushes only `DrivesChanged`: no activity poll runs here.
        let mut rx = m.keitora().subscribe();
        block_on(m.keitora().sessions.drive(
            &active,
            "alpha",
            keitora_surfaces::drive::DriveAction::Pause { paused: true },
        ))
        .unwrap();
        let mut changes = Changes::default();
        while let Ok(ev) = rx.try_recv() {
            assert!(matches!(ev, Event::DrivesChanged { .. }), "{ev:?}");
            let (ups, reads) = route_event(ev);
            changes.merge(store.apply_all(ups));
            changes.merge(store.apply_all(block_on(load_all(&m.keitora(), reads))));
        }
        assert!(alpha(&store).drive.unwrap().paused);
        assert!(chip(&store).contains("paused"), "{}", chip(&store));
        assert!(changes.changed.contains("my-game"));
    }

    #[test]
    fn the_dock_reads_the_connected_card() {
        let m = mock("normal");
        let (store, _) = loaded(&m);
        match &store.dock().daemon {
            DaemonView::Card {
                version,
                uptime,
                count,
                ..
            } => {
                assert_eq!(version.as_deref(), Some("0.9.5"));
                assert_eq!(uptime, &format_uptime(7_200_000));
                assert_eq!(*count, 8);
            }
            other => panic!("expected the card, got {other:?}"),
        }
        assert_eq!(store.dock().deps, None);
    }

    #[test]
    fn the_dock_reads_the_offline_card() {
        let m = mock("offline");
        let (store, _) = loaded(&m);
        assert!(
            matches!(store.dock().daemon, DaemonView::Offline { .. }),
            "{:?}",
            store.dock().daemon
        );
    }

    #[test]
    fn a_cold_switch_shows_the_overview_until_the_project_is_ready() {
        let m = mock("cold");
        let (mut store, _) = loaded(&m);
        let active = store
            .props()
            .iter()
            .find(|p| p.group.is_active)
            .expect("an active group");
        assert!(!m.active_ready());
        // Not ready: the active group falls back to the overview, with no selection.
        assert!(active.selected.is_none());
        let mut rx = m.keitora().subscribe();
        while !m.active_ready() {
            m.tick();
        }
        while let Ok(ev) = rx.try_recv() {
            let (ups, reads) = route_event(ev);
            store.apply_all(ups);
            store.apply_all(block_on(load_all(&m.keitora(), reads)));
        }
        store.apply_all(block_on(load_all(
            &m.keitora(),
            vec![Read::Worktrees, Read::Sessions],
        )));
        let active = store.props().iter().find(|p| p.group.is_active).unwrap();
        assert!(active.selected.is_some(), "ready: the selection settles");
    }

    #[test]
    fn the_large_scenario_builds_twelve_groups() {
        let m = mock("large");
        let (store, _) = loaded(&m);
        assert_eq!(store.props().len(), 12);
        assert!(store.props().iter().filter(|p| p.expanded).count() == 1);
        let _ = TICK_MS;
    }

    /// Pump the mock's queued events into the store, as the rail's pump does.
    fn pump(store: &mut RailStore, m: &Demo, rx: &mut keitora_surfaces::EventReceiver) {
        while let Ok(ev) = rx.try_recv() {
            let (ups, reads) = route_event(ev);
            store.apply_all(ups);
            store.apply_all(block_on(load_all(&m.keitora(), reads)));
        }
    }

    // ── Background projects' attention ───────────────────────────────────────

    /// A store over `m` with background tracking on, and its event stream.
    fn tracking(m: &Demo) -> (RailStore, keitora_surfaces::EventReceiver) {
        let rx = m.keitora().subscribe();
        let (mut store, _) = loaded(m);
        store.set_background_tracking(true);
        assert!(
            store.take_attention_news().is_empty(),
            "turning it on seeds silently"
        );
        (store, rx)
    }

    /// Move `key`'s `worktree` to `state` and read what the store hears.
    fn step(
        store: &mut RailStore,
        m: &Demo,
        rx: &mut keitora_surfaces::EventReceiver,
        key: &str,
        worktree: &str,
        state: SessionState,
    ) -> Vec<AttentionNews> {
        m.set_session(key, worktree, state).unwrap();
        pump(store, m, rx);
        store.take_attention_news()
    }

    fn news_of(news: &[AttentionNews]) -> Vec<(&str, &str, bool)> {
        news.iter()
            .map(|n| (n.key.as_str(), n.worktree.as_str(), n.background))
            .collect()
    }

    /// The news items in a fresh store over `normal`, viewing `view` with the window
    /// focused or not, each with whether it would notify: the selected worktree (`main`)
    /// and another (`bravo`) each start a turn and wait.
    fn notifying_when(view: View, focused: bool) -> Vec<(String, bool)> {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        assert_eq!(store.ui.selected.as_deref(), Some("main"));
        store.set_viewing(view, focused);
        let mut out = Vec::new();
        for wt in ["main", "bravo"] {
            step(&mut store, &m, &mut rx, "my-game", wt, Busy);
            let n = step(&mut store, &m, &mut rx, "my-game", wt, Waiting);
            out.extend(n.iter().map(|n| (n.worktree.clone(), !n.suppressed)));
        }
        out
    }

    /// The worktree on screen never notifies (the latch acknowledges it, and the store
    /// marks any news of it suppressed); off screen, every worktree does.
    #[test]
    fn only_the_worktree_on_screen_in_a_focused_window_never_notifies() {
        let notifies = |v: &[(String, bool)], wt: &str| v.iter().any(|(w, n)| w == wt && *n);
        for view in [View::Focus, View::Grid] {
            let n = notifying_when(view, true);
            assert!(!notifies(&n, "main"), "{view:?}: {n:?}");
            assert!(notifies(&n, "bravo"), "{view:?}: {n:?}");
        }
        // The board shows no terminal; an unfocused window shows nothing to the user.
        for (view, focused) in [(View::Board, true), (View::Focus, false)] {
            let n = notifying_when(view, focused);
            assert!(
                notifies(&n, "main") && notifies(&n, "bravo"),
                "{view:?}: {n:?}"
            );
        }
    }

    #[test]
    fn background_news_is_never_suppressed() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        store.set_viewing(View::Focus, true);
        step(&mut store, &m, &mut rx, "shared-tools", "main", Busy);
        let n = step(&mut store, &m, &mut rx, "shared-tools", "main", Waiting);
        assert_eq!(news_of(&n), [("shared-tools", "main", true)]);
        assert!(!n[0].suppressed);
    }

    #[test]
    fn a_background_prompt_or_finished_turn_is_news_once() {
        use SessionState::{Busy, Idle, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        assert_eq!(store.active_key().as_deref(), Some("my-game"));
        assert!(step(&mut store, &m, &mut rx, "shared-tools", "alpha", Busy).is_empty());
        let n = step(&mut store, &m, &mut rx, "shared-tools", "alpha", Waiting);
        assert_eq!(news_of(&n), [("shared-tools", "alpha", true)]);
        // Still waiting, or waiting -> finished: no rising edge.
        assert!(step(&mut store, &m, &mut rx, "shared-tools", "alpha", Idle).is_empty());
        // A new turn that finishes is news again.
        step(&mut store, &m, &mut rx, "shared-tools", "alpha", Busy);
        let n = step(&mut store, &m, &mut rx, "shared-tools", "alpha", Idle);
        assert_eq!(news_of(&n), [("shared-tools", "alpha", true)]);
        // The badge stays the active project's.
        assert_eq!(store.badge(), 0);
    }

    #[test]
    fn without_tracking_a_background_project_is_never_news() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let mut rx = m.keitora().subscribe();
        let (mut store, _) = loaded(&m);
        step(&mut store, &m, &mut rx, "shared-tools", "alpha", Busy);
        assert!(step(&mut store, &m, &mut rx, "shared-tools", "alpha", Waiting).is_empty());
    }

    #[test]
    fn the_active_project_s_news_is_never_background() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        step(&mut store, &m, &mut rx, "my-game", "bravo", Busy);
        let n = step(&mut store, &m, &mut rx, "my-game", "bravo", Waiting);
        assert_eq!(news_of(&n), [("my-game", "bravo", false)]);
    }

    #[test]
    fn switching_away_keeps_what_the_project_knew_and_a_turn_ending_in_the_switch_fires() {
        use SessionState::{Busy, Idle, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        // While active: bravo waits (news, as active), alpha is busy.
        step(&mut store, &m, &mut rx, "my-game", "bravo", Busy);
        let n = step(&mut store, &m, &mut rx, "my-game", "bravo", Waiting);
        assert_eq!(news_of(&n), [("my-game", "bravo", false)]);
        m.set_session("my-game", "main", Busy).unwrap();
        pump(&mut store, &m, &mut rx);
        store.take_attention_news();
        // main finishes in the same batch as the switch away.
        m.set_session("my-game", "main", Idle).unwrap();
        block_on(m.keitora().projects.set_active_project("shared-tools")).unwrap();
        pump(&mut store, &m, &mut rx);
        m.tick();
        m.tick();
        pump(&mut store, &m, &mut rx);
        let n = store.take_attention_news();
        assert_eq!(store.active_key().as_deref(), Some("shared-tools"));
        // main's finished turn is news, in the background; bravo, already told, isn't.
        assert!(
            news_of(&n).contains(&("my-game", "main", true)),
            "{:?}",
            news_of(&n)
        );
        assert!(
            !n.iter().any(|x| x.worktree == "bravo"),
            "{:?}",
            news_of(&n)
        );
    }

    #[test]
    fn becoming_active_hands_a_project_back_to_its_silent_seed() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        step(&mut store, &m, &mut rx, "shared-tools", "alpha", Busy);
        let n = step(&mut store, &m, &mut rx, "shared-tools", "alpha", Waiting);
        assert_eq!(news_of(&n), [("shared-tools", "alpha", true)]);
        block_on(m.keitora().projects.set_active_project("shared-tools")).unwrap();
        pump(&mut store, &m, &mut rx);
        m.tick();
        m.tick();
        pump(&mut store, &m, &mut rx);
        // The active tracker seeds: alpha, still waiting, isn't news a second time.
        let n = store.take_attention_news();
        assert!(
            !n.iter().any(|x| x.worktree == "alpha"),
            "{:?}",
            news_of(&n)
        );
        assert_eq!(store.active_key().as_deref(), Some("shared-tools"));
    }

    #[test]
    fn background_news_is_labelled_with_the_registry_key_not_the_resolved_name() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        // `proj` resolves to `proj-core`: its latch is by the name, its news by the key.
        step(&mut store, &m, &mut rx, "proj", "main", Busy);
        let n = step(&mut store, &m, &mut rx, "proj", "main", Waiting);
        assert_eq!(news_of(&n), [("proj", "main", true)]);
        assert!(store.bg_latches.contains_key("proj-core"));
    }

    #[test]
    fn turning_tracking_off_forgets_and_stops_background_news() {
        use SessionState::{Busy, Waiting};
        let m = mock("normal");
        let (mut store, mut rx) = tracking(&m);
        step(&mut store, &m, &mut rx, "shared-tools", "alpha", Busy);
        store.set_background_tracking(false);
        assert!(store.bg_latches.is_empty());
        assert!(step(&mut store, &m, &mut rx, "shared-tools", "alpha", Waiting).is_empty());
        // Back on: a silent seed, so the prompt already showing isn't news.
        store.set_background_tracking(true);
        assert!(store.take_attention_news().is_empty());
    }

    #[test]
    fn a_notification_click_jumps_anywhere_known_and_never_switches_twice() {
        let m = mock("normal");
        let mut rx = m.keitora().subscribe();
        let (mut store, _) = loaded(&m);
        assert!(store.jump_lane("no-such-project", "alpha").is_none());
        assert!(store.ui.pending.is_none());
        // A background project's lane switches to it.
        assert!(matches!(
            store.jump_lane("shared-tools", "alpha"),
            Some((_, LaneRoute::Switch, _))
        ));
        // The switch lands, cold: a second click parks in place, with no second switch.
        m.set_cold_ticks(2);
        block_on(m.keitora().projects.set_active_project("proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert!(!store.is_here("proj"));
        assert!(matches!(
            store.jump_lane("proj", "alpha"),
            Some((_, LaneRoute::Here(None), _))
        ));
        for _ in 0..3 {
            m.tick();
        }
        pump(&mut store, &m, &mut rx);
        assert!(store.is_here("proj"));
        assert_eq!(store.ui.selected.as_deref(), Some("alpha"));
    }

    #[test]
    fn a_notification_click_while_its_project_loads_keeps_the_parked_action() {
        let m = mock("normal");
        let mut rx = m.keitora().subscribe();
        let (mut store, _) = loaded(&m);
        m.set_cold_ticks(2);
        let route = store.lane_action("proj", Some("main"), PendingAction::Restart { fresh: true });
        assert_eq!(route, LaneRoute::Switch);
        block_on(m.keitora().projects.set_active_project("proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert!(!store.is_here("proj"));
        store.jump_lane("proj", "alpha");
        for _ in 0..3 {
            m.tick();
        }
        pump(&mut store, &m, &mut rx);
        assert_eq!(store.ui.selected.as_deref(), Some("alpha"));
        let ready = store.take_ready();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].action, PendingAction::Restart { fresh: true });
    }

    fn open_keys(store: &RailStore) -> Vec<&str> {
        store.ui.expanded.iter().map(String::as_str).collect()
    }

    #[test]
    fn the_first_run_seeds_the_active_group_and_asks_to_save() {
        let m = mock("normal");
        let (store, changes) = loaded(&m);
        assert_eq!(store.ui.stored, Some(vec!["my-game".to_string()]));
        assert!(changes.save_expanded);
    }

    #[test]
    fn a_stored_set_wins_over_the_seed_even_when_empty() {
        let m = mock("normal");
        let mut store = RailStore::new(Arc::new(FixedClock::new(m.now_ms())), m.user_home());
        store.load_expanded(Some(Vec::new()));
        let changes = store.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        assert!(open_keys(&store).is_empty());
        assert!(!changes.save_expanded);
        assert!(store.props().iter().all(|p| !p.expanded));
    }

    #[test]
    fn collapse_others_and_expand_all_and_forget() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let keys: Vec<String> = store.keys().map(str::to_string).collect();
        let ch = store.update_expanded(|s| expand_all(s, &keys));
        assert!(ch.save_expanded && ch.list_changed);
        assert_eq!(open_keys(&store).len(), 4);
        store.update_expanded(|_| collapse_others("proj"));
        assert_eq!(open_keys(&store), ["proj"]);
        // An unchanged set asks for no save.
        let ch = store.update_expanded(|_| collapse_others("proj"));
        assert!(!ch.save_expanded);
        store.update_expanded(|s| forget(s, "proj").into_owned());
        assert_eq!(store.ui.stored, Some(Vec::new()));
    }

    #[test]
    fn selecting_in_the_active_project_is_immediate() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let (route, ch) = store.select_lane("my-game", "bravo");
        assert_eq!(route, LaneRoute::Here(None));
        assert_eq!(ch.changed, BTreeSet::from(["my-game".to_string()]));
        assert_eq!(store.props()[0].selected.as_deref(), Some("bravo"));
        assert!(store.ui.pending.is_none());
    }

    #[test]
    fn a_lane_action_in_the_active_project_runs_in_place() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let route = store.lane_action("my-game", Some("main"), PendingAction::Terminate);
        assert_eq!(
            route,
            LaneRoute::Here(Some(ReadyAction {
                key: "my-game".into(),
                resolved: "my-game".into(),
                worktree: Some("main".into()),
                action: PendingAction::Terminate,
            }))
        );
    }

    #[test]
    fn a_cold_switch_parks_the_focus_and_action_until_ready() {
        let m = mock("normal");
        m.set_cold_ticks(2);
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        let route = store.lane_action(
            "proj",
            Some("alpha"),
            PendingAction::Restart { fresh: true },
        );
        assert_eq!(route, LaneRoute::Switch);
        block_on(m.keitora().projects.set_active_project("proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        // Active but cold: reached, not consumed.
        let p = store.ui.pending.clone().unwrap();
        assert!(p.reached);
        assert!(store.take_ready().is_empty());
        // The group of the newly active project opened.
        assert!(store.ui.expanded.contains("proj"));
        m.tick();
        m.tick();
        pump(&mut store, &m, &mut rx);
        assert!(store.ui.pending.is_none());
        assert_eq!(store.ui.selected.as_deref(), Some("alpha"));
        assert_eq!(
            store.take_ready(),
            vec![ReadyAction {
                key: "proj".into(),
                resolved: "proj-core".into(),
                worktree: Some("alpha".into()),
                action: PendingAction::Restart { fresh: true },
            }]
        );
        assert!(store.take_ready().is_empty(), "runs once");
    }

    #[test]
    fn a_pending_focus_is_dropped_when_the_switch_moves_on() {
        let m = mock("normal");
        m.set_cold_ticks(3);
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        store.select_lane("proj", "alpha");
        block_on(m.keitora().projects.set_active_project("proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert!(store.ui.pending.as_ref().is_some_and(|p| p.reached));
        // Something else switches the project before it was ready.
        block_on(m.keitora().projects.set_active_project("other-proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert!(store.ui.pending.is_none());
        // A failed switch drops its own pending only.
        store.select_lane("shared-tools", "main");
        store.drop_pending("proj");
        assert!(store.ui.pending.is_some());
        store.drop_pending("shared-tools");
        assert!(store.ui.pending.is_none());
    }

    #[test]
    fn a_created_worktree_is_selected_once_listed() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        assert_eq!(store.ui.selected.as_deref(), Some("main"));
        // Asked before the backend lists it: it waits.
        store.select_when_listed("my-game", "delta");
        assert_eq!(store.ui.selected.as_deref(), Some("main"));
        assert!(!store.take_landed_select());
        block_on(m.keitora().projects.create_worktree("my-game", "delta")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert_eq!(store.ui.selected.as_deref(), Some("delta"));
        assert!(store.take_landed_select());
        assert!(store.ui.pending_select.is_none());
        assert!(!store.take_landed_select(), "once");
    }

    #[test]
    fn a_pending_selection_is_dropped_when_the_project_changes() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        store.select_when_listed("my-game", "delta");
        block_on(m.keitora().projects.set_active_project("proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert!(store.ui.pending_select.is_none());
        // Back in the first project, with the worktree there now: nothing is selected for it.
        block_on(m.keitora().projects.create_worktree("my-game", "delta")).unwrap();
        block_on(m.keitora().projects.set_active_project("my-game")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert_ne!(store.ui.selected.as_deref(), Some("delta"));
        assert!(!store.take_landed_select());
    }

    #[test]
    fn hints_show_on_the_active_group_and_number_its_available_lanes() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        assert!(store.set_hints(false).is_empty());
        let ch = store.set_hints(true);
        assert_eq!(ch.changed, BTreeSet::from(["my-game".to_string()]));
        assert!(store.props()[0].hints);
        assert!(store.props()[1..].iter().all(|p| !p.hints));
        assert_eq!(
            store.hint_lane(2),
            Some(("my-game".to_string(), "alpha".to_string()))
        );
        assert_eq!(store.hint_lane(9), None);
    }

    #[test]
    fn menus_are_built_from_the_current_groups() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let rows = store.worktree_menu("my-game", "charlie").unwrap();
        let labels: Vec<_> = rows
            .iter()
            .filter_map(|r| match r {
                MenuRow::Entry { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["Launch", "Launch fresh"]);
        assert!(store.worktree_menu("my-game", "nope").is_none());
        assert!(store.worktree_menu("nope", "main").is_none());
        // A missing worktree has no menu.
        store.update_expanded(|s| toggle(s, "proj"));
        assert!(store.worktree_menu("proj", "charlie").is_none());
        let active = store.project_menu("my-game").unwrap();
        assert!(matches!(
            active.last(),
            Some(MenuRow::Entry {
                disabled: Some(_),
                ..
            })
        ));
        let other = store.project_menu("proj").unwrap();
        assert!(matches!(
            other.last(),
            Some(MenuRow::Entry { disabled: None, .. })
        ));
    }

    #[test]
    fn a_restart_request_disables_restart() {
        let m = mock("offline");
        let (mut store, _) = loaded(&m);
        assert!(store.dock().can_restart);
        let ch = store.set_restart_requesting(true);
        assert!(ch.dock_changed);
        assert!(matches!(
            store.dock().daemon,
            DaemonView::Offline {
                restart: Some(false),
                ..
            }
        ));
        store.set_restart_requesting(false);
        assert!(store.dock().can_restart);
        assert_eq!(store.dock().session_count, 0);
    }

    // ── Drag reorder (store level, over recorded fake bounds) ──────────────────

    fn v(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    /// Lay the groups out from y = 100 at their model heights with the rail's gap, as a
    /// prepaint would record them.
    fn lay_out(store: &mut RailStore, scroll_y: f32) {
        let gap = store.metrics().group_gap;
        let mut y = 100.0 + scroll_y;
        let cards = store
            .props()
            .iter()
            .map(|p| {
                let c = VSpan::new(y, y + p.height);
                y = c.bottom + gap;
                c
            })
            .collect::<Vec<_>>();
        store.set_layout(cards, (10.0, 284.0), scroll_y);
    }

    /// A pointer y that puts the copy's centre (grabbed at the header's middle) on `slot`.
    fn aim(store: &RailStore, slot: usize) -> f32 {
        crate::rail::drop::slot_target_y(&store.layout().heads, slot as i64).unwrap()
    }

    fn grab(store: &mut RailStore, key: &str) -> Changes {
        let h = store.head_height(key).unwrap();
        store.begin_drag(key, h / 2.0)
    }

    #[test]
    fn the_layout_derives_each_header_from_its_card() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        lay_out(&mut store, 0.0);
        let g = store.layout();
        assert_eq!(g.cards.len(), 4);
        assert_eq!(g.list_top, 100.0);
        for (i, p) in store.props().iter().enumerate() {
            let head = g.heads[i];
            assert_eq!(head.top, g.cards[i].top + 1.0, "{}", p.group.key);
            assert!(head.bottom <= g.cards[i].bottom);
        }
        // The open group's header is a small part of its card.
        assert!(g.heads[0].bottom - g.heads[0].top < (g.cards[0].bottom - g.cards[0].top) / 2.0);
        // A layout of the wrong length is ignored.
        store.set_layout(vec![VSpan::new(0.0, 10.0)], (10.0, 284.0), 0.0);
        assert_eq!(store.layout().cards.len(), 4);
    }

    #[test]
    fn an_unchanged_layout_is_kept_and_a_props_change_rederives_the_headers() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        lay_out(&mut store, 0.0);
        let before = store.layout().clone();
        lay_out(&mut store, 0.0);
        assert_eq!(*store.layout(), before);
        // Opening a group changes its header (no dot strip) while its card hasn't been
        // laid out again yet: the same cards still re-derive the headers.
        let cards = before.cards.clone();
        store.update_expanded(|s| toggle(s, "proj"));
        store.set_layout(cards, (10.0, 284.0), 0.0);
        let i = store.keys().position(|k| k == "proj").unwrap();
        assert_ne!(store.layout().heads[i], before.heads[i]);
    }

    #[test]
    fn a_drag_dims_only_its_group() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        lay_out(&mut store, 0.0);
        let ch = grab(&mut store, "proj");
        assert_eq!(ch.changed, BTreeSet::from(["proj".to_string()]));
        assert!(!ch.list_changed);
        let dragging: Vec<&str> = store
            .props()
            .iter()
            .filter(|p| p.dragging)
            .map(|p| p.group.key.as_str())
            .collect();
        assert_eq!(dragging, ["proj"]);
        let ch = store.cancel_drag();
        assert_eq!(ch.changed, BTreeSet::from(["proj".to_string()]));
        assert!(store.props().iter().all(|p| !p.dragging));
        assert!(store.cancel_drag().is_empty());
    }

    #[test]
    fn a_drop_shows_the_new_order_until_the_backend_reports_it() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        lay_out(&mut store, 0.0);
        grab(&mut store, "proj");
        let y = aim(&store, 0);
        assert!(store.drag_to(Some(y), 0.0, None));
        assert_eq!(store.drag().unwrap().slot, 0);
        assert_eq!(store.drop_line(), Some(-3.0));

        let (order, ch) = store.drop_drag();
        let want = v(&["proj", "my-game", "shared-tools", "other-proj"]);
        assert_eq!(order.as_ref(), Some(&want));
        assert!(ch.list_changed);
        assert_eq!(keys(&store), want);
        assert_eq!(store.order_override(), Some(&want[..]));
        assert!(store.drag().is_none() && store.drop_line().is_none());

        // An unrelated update keeps the dropped order while the registry is behind.
        store.apply_all(block_on(load_all(&m.keitora(), vec![Read::Projects])));
        assert_eq!(keys(&store), want);

        block_on(m.keitora().projects.reorder_projects(&want)).unwrap();
        pump(&mut store, &m, &mut rx);
        assert_eq!(keys(&store), want);
        assert_eq!(
            store.order_override(),
            None,
            "settled once the backend caught up"
        );
    }

    #[test]
    fn a_drop_into_a_noop_slot_moves_nothing() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        lay_out(&mut store, 0.0);
        grab(&mut store, "shared-tools");
        for slot in [1, 2] {
            store.drag_to(Some(aim(&store, slot)), 0.0, None);
            assert_eq!(store.drag().unwrap().slot, slot);
            assert_eq!(store.drop_line(), None);
        }
        let (order, _) = store.drop_drag();
        assert_eq!(order, None);
        assert_eq!(store.order_override(), None);
        assert_eq!(
            keys(&store),
            ["my-game", "shared-tools", "proj", "other-proj"]
        );
    }

    #[test]
    fn a_failed_save_rolls_back_only_its_own_order() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let first = v(&["shared-tools", "my-game", "proj", "other-proj"]);
        let second = v(&["other-proj", "shared-tools", "my-game", "proj"]);
        store.ui.order = Some(first.clone());
        store.recompute();
        assert_eq!(keys(&store), first);
        // A later drop replaced it: the failure of the earlier save keeps the later order.
        store.ui.order = Some(second.clone());
        store.recompute();
        assert!(store.rollback_order(&first).is_empty());
        assert_eq!(keys(&store), second);
        let ch = store.rollback_order(&second);
        assert!(ch.list_changed);
        assert_eq!(
            keys(&store),
            ["my-game", "shared-tools", "proj", "other-proj"]
        );
    }

    /// A registry with no active project (the real backend can start that way): every
    /// group shows, none active, none with a selected lane.
    #[test]
    fn no_active_project_shows_every_group_with_none_active() {
        let mut scenario = keitora_demo::Scenario::named("normal").unwrap();
        scenario.active = None;
        let m = Demo::new(scenario, Arc::new(ManualTimer::new()));
        let (store, _) = loaded(&m);
        assert_eq!(store.active_resolved(), None);
        assert_eq!(
            keys(&store),
            ["my-game", "shared-tools", "proj", "other-proj"]
        );
        assert!(store.props().iter().all(|p| !p.group.is_active));
        assert!(store.props().iter().all(|p| p.selected.is_none()));
    }

    #[test]
    fn the_override_drops_when_the_projects_change_under_it() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let mut rx = m.keitora().subscribe();
        store.ui.order = Some(v(&["other-proj", "proj", "shared-tools", "my-game"]));
        store.recompute();
        block_on(m.keitora().projects.remove_project("other-proj")).unwrap();
        pump(&mut store, &m, &mut rx);
        assert_eq!(store.order_override(), None);
        assert_eq!(keys(&store), ["my-game", "shared-tools", "proj"]);
    }

    #[test]
    fn a_drag_tracks_the_list_scrolling_under_a_still_pointer() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        lay_out(&mut store, 0.0);
        grab(&mut store, "other-proj");
        let y = aim(&store, 1);
        store.drag_to(Some(y), 0.0, None);
        assert_eq!(store.drag().unwrap().slot, 1);
        // The list scrolls up under the still pointer until the copy is past the next
        // header's middle.
        let h1 = store.layout().heads[1];
        let scroll = -((h1.top + h1.bottom) / 2.0 - y + 1.0);
        assert!(store.drag_to(None, scroll, None));
        assert_eq!(store.drag().unwrap().slot, 2);
    }

    /// A daemon stats update with a new reading.
    fn new_stats(store: &RailStore) -> Update {
        let mut stats = store.snap.stats.clone().expect("stats read");
        stats.cpu_percent = Some(stats.cpu_percent.unwrap_or(0.0) + 1.0);
        Update::Stats(stats)
    }

    #[test]
    fn each_slot_is_pinned_to_what_reads_it() {
        use Slot::*;
        // (slot, the groups read it, the focus target does, the board inputs do)
        let table = [
            (Projects, true, true, true),
            (Current, true, true, true),
            (Overview, true, false, false),
            (Worktrees, true, true, true),
            (Sessions, true, false, true),
            (Activity, true, false, false),
            (Daemon, false, true, false),
            (Stats, false, false, false),
            (Recovery, false, false, false),
            (Hints, true, false, false),
            (Health, true, false, false),
            (Drives, true, false, false),
            (Deps, false, false, false),
            (DepsProgress, false, false, false),
            (Providers, false, false, false),
            (ActiveTasks, true, false, false),
        ];
        assert_eq!(table.map(|r| r.0), Slot::ALL);
        for (slot, groups, focus, board) in table {
            let got = (slot.feeds_groups(), slot.feeds_focus(), slot.feeds_board());
            assert_eq!(got, (groups, focus, board), "{slot:?}");
        }
        // Every update writes the slot of its own name.
        let m = mock("normal");
        let mut ups = block_on(load_all(&m.keitora(), initial_reads()));
        let active = ups.iter().find_map(|u| match u {
            Update::Current(Some(p)) => Some(p.resolved_name.clone()),
            _ => None,
        });
        ups.extend(block_on(load_all(
            &m.keitora(),
            vec![Read::Drives(active.unwrap())],
        )));
        // The install progress has no read: it only arrives as `deps://progress`.
        ups.push(Update::DepsProgress(keitora_surfaces::DepsProgressEvent {
            run_id: 1,
            stage: keitora_surfaces::DepsStage::Checking,
            downloaded: 0,
            total: None,
            line: None,
        }));
        // One update of each variant, and each writes its own slot: every variant
        // maps to a slot, and no two share one.
        assert_eq!(ups.len(), Slot::ALL.len());
        let slots: Vec<Slot> = ups.iter().map(Update::slot).collect();
        for slot in Slot::ALL {
            let n = slots.iter().filter(|s| **s == slot).count();
            assert_eq!(n, 1, "{slot:?} is written by exactly one update");
        }
        for u in ups {
            let name = format!("{:?}", u.slot());
            assert!(format!("{u:?}").starts_with(&name), "{name}: {u:?}");
        }
    }

    /// The classification against a full rebuild: what the groups don't read (the
    /// offline scenario's daemon, stats, recovery, deps and providers) moves no group.
    #[test]
    fn what_the_groups_dont_read_never_moves_a_group() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let before = store.props().to_vec();
        let other: Vec<Update> = block_on(load_all(&mock("offline").keitora(), initial_reads()))
            .into_iter()
            .filter(|u| !u.slot().feeds_groups())
            .collect();
        assert_eq!(other.len(), 5);
        let ch = store.apply_all(other);
        assert_eq!(
            ch,
            Changes {
                dock_changed: true,
                ..Changes::default()
            }
        );
        assert!(matches!(store.dock().daemon, DaemonView::Offline { .. }));
        let full = store.recompute();
        assert!(full.changed.is_empty() && !full.list_changed, "{full:?}");
        assert_eq!(store.props(), &before[..]);
    }

    #[test]
    fn a_stats_only_batch_rebuilds_no_group() {
        let m = mock("large");
        let (mut store, _) = loaded(&m);
        let (runs, before) = (store.recomputes, store.props().to_vec());
        let dock = store.dock().clone();
        let ch = store.apply(new_stats(&store));
        assert_eq!(
            ch,
            Changes {
                dock_changed: true,
                ..Changes::default()
            }
        );
        assert_eq!(store.recomputes, runs, "no group rebuild");
        assert_ne!(store.dock(), &dock);
        for (old, p) in before.iter().zip(store.props()) {
            assert!(Arc::ptr_eq(&old.group, &p.group), "{}", p.group.key);
            assert_eq!(old, p);
        }
        // The same reading again changes nothing.
        let same = Update::Stats(store.snap.stats.clone().unwrap());
        assert!(store.apply(same).is_empty());
    }

    #[test]
    fn a_stats_only_batch_still_rebuilds_once_a_label_goes_stale() {
        let m = mock("normal");
        let clock = Arc::new(FixedClock::new(m.now_ms()));
        let mut store = RailStore::new(clock.clone(), m.user_home());
        store.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        let (runs, before) = (store.recomputes, store.props().to_vec());
        clock.advance(3_600_000);
        let ch = store.apply(new_stats(&store));
        assert_eq!(store.recomputes, runs + 1);
        assert!(ch.dock_changed && !ch.changed.is_empty(), "{ch:?}");
        for p in store.props() {
            let old = before.iter().find(|b| b.group.key == p.group.key).unwrap();
            assert_eq!(ch.changed.contains(&p.group.key), old.ago != p.ago);
        }
    }

    #[test]
    fn a_restart_request_redraws_only_the_dock() {
        let m = mock("offline");
        let (mut store, _) = loaded(&m);
        let runs = store.recomputes;
        let ch = store.set_restart_requesting(true);
        assert_eq!(
            ch,
            Changes {
                dock_changed: true,
                ..Changes::default()
            }
        );
        assert_eq!(store.recomputes, runs);
        assert!(!store.dock().can_restart);
    }

    #[test]
    fn only_their_sources_mark_the_focus_target_and_board_inputs() {
        let m = mock("normal");
        let (mut store, _) = loaded(&m);
        let dirty = |s: &mut RailStore| (s.take_focus_dirty(), s.take_board_dirty());
        assert_eq!(dirty(&mut store), (true, true), "the first load");
        assert_eq!(dirty(&mut store), (false, false), "taken");
        // Stats, and a tick's activity: neither.
        store.apply(new_stats(&store));
        m.tick();
        let ch = store.apply_all(block_on(load_all(&m.keitora(), vec![Read::Activity])));
        assert!(!ch.changed.is_empty(), "the tick moved a group");
        assert_eq!(dirty(&mut store), (false, false));
        // Sessions: the board only.
        let mut sessions = store.snap.sessions.clone();
        sessions.pop().expect("a session");
        store.apply(Update::Sessions(sessions));
        assert_eq!(dirty(&mut store), (false, true));
        // The daemon: the focus event carries its state.
        let mut daemon = store.snap.daemon.clone().unwrap();
        daemon.session_count += 1;
        store.apply(Update::Daemon(daemon));
        assert_eq!(dirty(&mut store), (true, false));
        // An unchanged update marks nothing, even one of their sources.
        let same = Update::Worktrees(store.snap.worktrees.clone().unwrap());
        store.apply(same);
        assert_eq!(dirty(&mut store), (false, false));
        // The rail's own state (a lane click) may move the selection: both.
        store.select_lane("my-game", "alpha");
        assert_eq!(dirty(&mut store), (true, true));
    }

    /// The tick's cost split (`cargo test --release -p keitora-app -- --ignored
    /// --nocapture profile_the_tick`): the large scenario with every group open, each
    /// tick's updates as one batch (the live perf's `tick_cost`), and a stats-only batch
    /// (the pump applies each event on its own). Prints each part's share of a tick.
    #[test]
    #[ignore]
    fn profile_the_tick() {
        use std::time::{Duration, Instant};
        const TICKS: usize = 400;
        let m = mock("large");
        let mut rx = m.keitora().subscribe();
        let (mut store, _) = loaded(&m);
        let all: Vec<String> = store.keys().map(str::to_string).collect();
        store.update_expanded(|_| all.iter().cloned().collect());
        // The batches first, so the mock's reads are not timed.
        let mut batches = Vec::new();
        let mut stats = Vec::new();
        for _ in 0..TICKS {
            m.tick();
            let mut ups = block_on(load_all(&m.keitora(), vec![Read::Activity]));
            while let Ok(ev) = rx.try_recv() {
                let (payloads, reads) = route_event(ev);
                for p in &payloads {
                    if matches!(p, Update::Stats(_)) {
                        stats.push(vec![p.clone()]);
                    }
                }
                ups.extend(payloads);
                ups.extend(block_on(load_all(&m.keitora(), reads)));
            }
            batches.push(ups);
        }
        // Each group's cache, as its view holds it.
        let mut caches: HashMap<String, (GroupProps, crate::group::BenchCache)> = store
            .props()
            .iter()
            .map(|p| {
                let c = crate::group::BenchCache::new(p);
                (p.group.key.clone(), (p.clone(), c))
            })
            .collect();
        store.take_focus_dirty();
        store.take_board_dirty();
        let mut t = [Duration::ZERO; 7];
        let (mut changed_groups, mut lanes_built) = (0usize, 0usize);
        for ups in batches {
            let s = Instant::now();
            let ch = store.apply_all(ups);
            t[0] += s.elapsed();
            // As the view's sync asks for them.
            let s = Instant::now();
            if store.take_focus_dirty() {
                std::hint::black_box(store.focus_target());
            }
            t[1] += s.elapsed();
            let s = Instant::now();
            if store.take_board_dirty() {
                std::hint::black_box(store.board_inputs());
            }
            t[2] += s.elapsed();
            let changed: Vec<GroupProps> = store
                .props()
                .iter()
                .filter(|p| ch.changed.contains(&p.group.key))
                .cloned()
                .collect();
            let s = Instant::now();
            for p in changed {
                let (old, cache) = caches.get_mut(&p.group.key).unwrap();
                lanes_built += cache.update(old, &p);
                *old = p;
            }
            t[3] += s.elapsed();
            changed_groups += ch.changed.len();
            // The recompute's parts again, on this state.
            let (key, ready) = (store.active_key(), store.active_ready());
            let s = Instant::now();
            let input = store.build_input(key, ready);
            t[4] += s.elapsed();
            let s = Instant::now();
            let groups: Vec<Arc<GroupModel>> =
                build_groups(&input).into_iter().map(Arc::new).collect();
            t[5] += s.elapsed();
            let (now, health) = (store.clock.now_ms(), HealthIndex::new(&store.snap.health));
            let s = Instant::now();
            for g in &groups {
                let sub = store.subtitle(g, now);
                std::hint::black_box(store.props_for(g, &sub, &health));
            }
            t[6] += s.elapsed();
        }
        let us = |d: Duration| d.as_secs_f64() * 1e6 / TICKS as f64;
        let tick = us(t[0]) + us(t[1]) + us(t[2]) + us(t[3]);
        let row = |name: &str, d: Duration| {
            eprintln!(
                "{name:<34} {:>8.1} us  {:>5.1}%",
                us(d),
                us(d) / tick * 100.0
            );
        };
        eprintln!("tick (apply_all + focus + board + caches) {tick:.1} us");
        row("apply_all", t[0]);
        row("  build_input", t[4]);
        row("  build_groups", t[5]);
        row("  subtitle + props_for", t[6]);
        row("focus_target", t[1]);
        row("board_inputs", t[2]);
        row("group caches (changed groups)", t[3]);
        eprintln!(
            "changed groups per tick {:.2}, lanes rebuilt per tick {:.2}",
            changed_groups as f64 / TICKS as f64,
            lanes_built as f64 / TICKS as f64
        );
        let n = stats.len();
        let s = Instant::now();
        for b in stats {
            std::hint::black_box(store.apply_all(b));
            if store.take_focus_dirty() {
                std::hint::black_box(store.focus_target());
            }
            if store.take_board_dirty() {
                std::hint::black_box(store.board_inputs());
            }
        }
        eprintln!(
            "stats-only batch (apply_all + focus + board) {:.1} us over {n}",
            s.elapsed().as_secs_f64() * 1e6 / n.max(1) as f64
        );
    }
}
