//! The rail's root view (`Rail.tsx`): the top row, the scrolling list of project groups
//! and the pinned dock. It owns the `RailStore`, the pump that feeds it, the state file,
//! and one `GroupView` entity per project, each drawn cached at its model height.
//!
//! The root only lays out: it is notified when the list (order, membership or a height)
//! changes. A group whose props changed is notified on its own, and so is the dock, its
//! own view drawn cached (`RailDock`): a daemon stats change re-renders the dock, never a
//! group. GPUI re-renders every ancestor of a notified view, so the root's thin render
//! still runs on any change below it; it reuses every cached group and the dock.
//!
//! Every rail interaction lands here, whichever view it starts in: group toggles and the
//! project menu, lane selection and the worktree menu (switching project first when the
//! lane's project is not active and ready), the Ctrl-held lane numbers, and the dock.
//!
//! Drag reorder (`RailProjects.tsx`): a group header starts a GPUI drag; one
//! `on_drag_move` on the list tracks it against the card bounds recorded at prepaint;
//! the drop shows the new order at once (a transient override in the store) and saves it
//! through a latest-wins queue, rolling back when the save fails. Escape cancels, and the
//! list auto-scrolls while the pointer is held near its top or bottom edge.

pub mod activity;
pub mod announce;
pub mod attention;
pub mod badges;
pub mod counts;
pub mod drive_badge;
pub mod drop;
pub mod expand;
pub mod group_view;
pub mod groups;
pub mod layout;
pub mod menus;
pub mod modifier_hint;
pub mod order;
pub mod stage;
pub mod titles;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::banners::recovery::{restart_outcome, RestartOutcome, RESTART_FALLBACK};
use crate::board::lane_state::{lane_menu_action, PendingAction, WorktreeMenuItem};
use crate::dialog::copy::{RestartCopy, SessionKill};
use crate::focus::launch_failure::LaunchFailure;
use crate::rail::attention::ShellView;
use crate::rail::drive_badge::DriveMenuItem;
use crate::rail::drive_badge::PaneDrive;
use crate::rail::drop::VSpan;
use crate::rail::expand::{collapse_others, expand_all, toggle};
use crate::rail::group_view::{clamp_view_top, reveal_target};
use crate::rail::menus::{MenuRow, ProjectMenuItem};
use crate::rail::modifier_hint::{hint_reducer, HintAction, HintState, HINT_DELAY};
use crate::rail_controller::{Done, RailController, RailIntent, Settled};
use crate::settings::deps_copy::{CardActionKind, CardModel, CardTone};
use crate::theme::color::{Rgba, TRANSPARENT};
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, point, px, svg, App, BackgroundExecutor, Bounds, BoxShadow, Context, Div, DragMoveEvent,
    Entity, FocusHandle, FontWeight, Hsla, IntoElement, KeyBinding, KeyDownEvent, Modifiers,
    ModifiersChangedEvent, Pixels, Point, Render, Role, ScrollEvent, ScrollHandle, SharedString,
    StyleRefinement, Task, TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::clock::Clock;
use keitora_surfaces::transfer::{TransferMode, TransferPreview};
use keitora_surfaces::CliKind;
use keitora_surfaces::{DaemonInfo, DaemonRecovery, DaemonState};
use keitora_surfaces::{Event, Keitora, Projects, SettingsSection, Timer, ACTIVITY_POLL};

use crate::a11y::A11yFlagsExt as _;
use crate::assets::{icon, UI_FONT};
use crate::board::store::BoardInputs;
use crate::dialog;
use crate::dialog::confirm::{Choice, ConfirmOptions};
use crate::drag::{autoscroll_step, cancel_orphan_drag, scrolled_offset, AutoScroll, GroupDrag};
use crate::group::{DragPreview, GroupStop, GroupView};
use crate::ids;
use crate::state_file::StateFile;
use crate::store::intents::LaunchEffect;
use crate::store::{
    first_batch_reads, route_event, AttentionNews, Changes, DaemonView, DockModel, FocusTarget,
    LaneRoute, RailStore, Read, ReadyAction, Update,
};
use crate::theme::{hsla, mix, RailTheme};
use crate::toast::{self, Toast, ToastLayer};

gpui_kit::actions!(
    rail,
    [
        SelectLane1,
        SelectLane2,
        SelectLane3,
        SelectLane4,
        SelectLane5,
        SelectLane6,
        SelectLane7,
        SelectLane8,
        SelectLane9,
        ReorderPickUp,
        ReorderUp,
        ReorderDown,
        ReorderDrop,
        ReorderCancel
    ]
);

/// The key context of a group's grip, where the reorder keys live.
pub const REORDER_CONTEXT: &str = "RailGrip";

/// Keyboard reorder on a focused grip, as dnd-kit's keyboard sensor binds it: Space or
/// Enter picks the group up (and drops it again), Up and Down move its slot, Tab drops it
/// and Escape puts it back. Every key but the pick-up passes on while no keyboard drag
/// runs. They aren't rows of the keymap (`crate::keymap`): React's `keybindings.ts` doesn't
/// list them either (dnd-kit's sensor owns them), and the keymap leaves Tab, Enter, Space,
/// Escape and the plain arrows to focus traversal everywhere but here, the grip's own context.
pub fn bind_reorder_keys(cx: &mut App) {
    let ctx = Some(REORDER_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", ReorderPickUp, ctx),
        KeyBinding::new("enter", ReorderPickUp, ctx),
        KeyBinding::new("up", ReorderUp, ctx),
        KeyBinding::new("down", ReorderDown, ctx),
        KeyBinding::new("tab", ReorderDrop, ctx),
        KeyBinding::new("escape", ReorderCancel, ctx),
    ]);
}

/// A reorder key on a group's grip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyReorder {
    /// Space or Enter: pick the group up (or drop it, while it is held).
    PickUp(String),
    /// Up (-1) or Down (+1).
    Step(i32),
    /// Tab: drop it where the line is.
    Drop,
    /// Escape: put it back.
    Cancel,
}

/// How often a reveal steps the scroll.
const REVEAL_TICK: std::time::Duration = std::time::Duration::from_millis(16);

/// The rail's key context. The window root (`gpui_base::Root`) binds Tab, Shift+Tab and
/// Ctrl+C in its own context; none of the rail's chords collide with those.
pub const KEY_CONTEXT: &str = "Rail";

/// A shortcut chord on the platform's main modifier: Cmd on macOS, Ctrl elsewhere.
/// (`KeyBinding::new` can't resolve `secondary-` without a keyboard mapper.)
#[cfg(target_os = "macos")]
macro_rules! chord {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! chord {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

/// The rail's shortcuts: Ctrl+1..9 (Cmd on macOS) select the active project's lanes.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(chord!("1"), SelectLane1, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("2"), SelectLane2, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("3"), SelectLane3, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("4"), SelectLane4, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("5"), SelectLane5, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("6"), SelectLane6, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("7"), SelectLane7, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("8"), SelectLane8, Some(KEY_CONTEXT)),
        KeyBinding::new(chord!("9"), SelectLane9, Some(KEY_CONTEXT)),
    ]);
    bind_reorder_keys(cx);
}

/// The modifier that shows the lane numbers: Ctrl, or Cmd (React listens for both).
fn hint_modifier(m: &Modifiers) -> bool {
    m.control || m.platform
}

/// The mock's (and later any backend's) timer, on GPUI's executor: test clocks drive it
/// under `advance_clock`.
pub struct GpuiTimer(pub BackgroundExecutor);

impl Timer for GpuiTimer {
    fn after(&self, d: Duration) -> BoxFuture<'static, ()> {
        let t = self.0.timer(d);
        async move {
            t.await;
        }
        .boxed()
    }
}

/// How the rail runs.
#[derive(Clone, Debug)]
pub struct RailOptions {
    /// Poll activity every 2.5 s (off for screenshots, which freeze the world).
    pub poll: bool,
    /// Where the open groups persist.
    pub state: StateFile,
    /// Start with these groups open instead of the stored ones (screenshots, perf runs).
    pub expanded: Option<Vec<String>>,
    /// Start with the lane numbers showing (screenshots).
    pub hints: bool,
    /// The user's home (from the Run settings), for the `~` paths; `None` when unknown.
    pub user_home: Option<String>,
}

impl RailOptions {
    /// Polling, persisting nowhere.
    #[cfg(test)]
    pub fn in_memory(poll: bool) -> Self {
        RailOptions {
            poll,
            state: StateFile::memory(),
            expanded: None,
            hints: false,
            user_home: None,
        }
    }

    /// The store a rail starts from, seeded before any view exists: these options' open
    /// groups (or else the state file's), and the lane numbers when asked for.
    pub fn store(&self, clock: Arc<dyn Clock>) -> RailStore {
        let mut store = RailStore::new(clock, self.user_home.clone());
        match &self.expanded {
            Some(keys) => store.load_expanded(Some(keys.clone())),
            None => store.load_expanded(self.state.load()),
        }
        store.set_hints(self.hints);
        store
    }
}

/// A lane's open buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    Folder,
    Shell,
}

/// A dock footer button (settings is a stub until ported; perf and help open overlays).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterButton {
    Settings,
    Perf,
    Shortcuts,
}

/// The menu a right-click or the ⋯ button last built, with the rows it showed.
#[derive(Clone, Debug, PartialEq)]
pub enum OpenedMenu {
    Worktree {
        key: String,
        name: String,
        rows: Vec<MenuRow<WorktreeMenuItem>>,
    },
    Project {
        key: String,
        rows: Vec<MenuRow<ProjectMenuItem>>,
    },
}

/// The rail's activity reads: at most one in flight, plus whether another was asked for
/// while it ran.
#[derive(Default)]
struct ActivityRead {
    running: bool,
    again: bool,
}

/// A restart the settings drawer asked for, watched until recovery reports how it went
/// (`restart_outcome`): the daemon's pid and the recovery `seq` when it was confirmed.
struct RestartWatch {
    start_pid: Option<u32>,
    start_seq: u64,
    started: Instant,
    /// Says the restart is slow after [`RESTART_FALLBACK`]; dropped with the watch.
    _fallback: Task<()>,
}

/// The settings drawer's restart toasts.
pub const RESTARTED: &str = "Daemon restarted";
pub const RESTART_SLOW: &str = "Daemon restart is taking longer than expected";

/// The toast for a watched restart's outcome, or `None` while it is pending.
pub fn restart_toast(outcome: &RestartOutcome) -> Option<Toast> {
    match outcome {
        RestartOutcome::Pending => None,
        RestartOutcome::Success => Some(Toast::success(RESTARTED)),
        RestartOutcome::Failure { reason } => Some(Toast::error(format!(
            "Daemon restart failed: {}",
            reason.as_deref().unwrap_or("see log")
        ))),
        RestartOutcome::Slow => Some(Toast::info(RESTART_SLOW)),
    }
}

/// A dock button the rail can remember.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockStop {
    Settings,
    Perf,
    Shortcuts,
    Offline,
    Restart,
}

/// A rail stop F6 comes back to: the top row's +, a dock button, or a group's header
/// control (by project key). Kept by name, not by handle, and resolved against the rail as
/// it is when F6 lands ([`RailView::region_stop`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RailStop {
    Add,
    Dock(DockStop),
    Group { key: String, part: GroupStop },
}

pub struct RailView {
    store: RailStore,
    /// Handed to the dialogs that call the registry themselves (add project, new worktree).
    projects: Arc<dyn Projects>,
    /// Runs the rail's intents; the store folds their results.
    controller: RailController,
    state: StateFile,
    groups: HashMap<String, Entity<GroupView>>,
    focus: FocusHandle,
    hint: HintState,
    hint_timer: Option<Task<()>>,
    last_menu: Option<OpenedMenu>,
    /// The initial load has been applied.
    loaded: bool,
    /// An activity read has been applied (or the first one failed): lane rows that come
    /// from activity (stage, branch, build) are in place.
    activity_applied: bool,
    /// The activity read in flight, if any, and whether another was asked for meanwhile.
    activity_read: ActivityRead,
    /// The project list's scroll position (auto-scrolled while dragging).
    scroll: ScrollHandle,
    /// The auto-scroll loop, and whether it is still stepping.
    autoscroll: AutoScroll,
    /// The selection the selected lane was last revealed for, and the scroll bringing it
    /// into view (dropped, which stops it, by a wheel or a drag).
    reveal_key: Option<(String, String, bool)>,
    reveal: Option<Task<()>>,
    /// What the focus view last heard (`RailEvent::Focus`).
    last_focus: (FocusTarget, Option<DaemonState>),
    /// What the board last heard (`RailEvent::Board`).
    last_board: BoardInputs,
    /// The stage lanes' drive banner facts the focus view last heard (`RailEvent::Drive`).
    last_drive: Vec<Option<PaneDrive>>,
    /// The badge count last emitted.
    last_badge: usize,
    /// The pinned dock.
    dock: Entity<RailDock>,
    /// The app's toasts, when the rail is the window's root (`--view rail`).
    toasts: Option<Entity<ToastLayer>>,
    /// The window's dialogs; without one (a screenshot), nothing that asks first runs.
    dialogs: Option<dialog::Host>,
    /// The settings drawer's restart, from its confirm until recovery says how it went.
    restart_watch: Option<RestartWatch>,
    /// What the settings drawer's Daemon section last heard (`RailEvent::Daemon`).
    last_daemon: (Option<DaemonInfo>, bool),
    /// The recovery snapshot last passed on (`RailEvent::Recovery`).
    last_recovery: Option<DaemonRecovery>,
    /// The perf overlay is open (the shell says so): the perf button reads pressed.
    perf_open: bool,
    /// Inside the focus shell, which runs the lane chords (`set_hosted`).
    hosted: bool,
    /// The top row's + (Add project): a Tab stop.
    add_focus: FocusHandle,
    /// Whether the last render built an accessibility tree: on the first one that does, the
    /// last drag's message is dropped, so a newly attached screen reader doesn't hear it.
    a11y_was_active: bool,
    /// Puts the keyboard back when a focused rail control goes away (`watch_focus_loss`).
    _focus_lost: Option<gpui_kit::Subscription>,
    /// The stop the keyboard last left the rail from, where F6 brings it back.
    remembered: Option<RailStop>,
    /// Records `remembered` when the keyboard leaves the rail (`watch_focus_loss`).
    _focus_out: Option<gpui_kit::Subscription>,
    _tasks: Vec<Task<()>>,
}

/// What the rail tells the view around it.
#[derive(Clone, Debug, PartialEq)]
pub enum RailEvent {
    /// The focus target (active project, selected lane) or the daemon state changed.
    Focus,
    /// What the board reads from the rail changed (`RailStore::board_inputs`).
    Board,
    /// A lane was clicked (or picked by number) in project `key`: its view is Focus.
    LaneSelected { key: String },
    /// Worktrees of the active project newly need input.
    Attention(Vec<AttentionNews>),
    /// The count of the active project's worktrees needing input changed (the taskbar
    /// badge).
    Badge(usize),
    /// A lane's diff button, once its project is the active, ready one: open the diff view
    /// for `worktree` of project `key` (registry key).
    OpenDiff { key: String, worktree: String },
    /// The footer's perf button: open or close the perf overlay.
    TogglePerf,
    /// The footer's shortcuts button: open the keybinding help.
    OpenHelp,
    /// A stage lane's drive banner facts changed (`RailStore::pane_drive`).
    Drive,
    /// The footer's settings button (`General`) or a lane's health glyph (`Health`): open
    /// the settings drawer there.
    OpenSettings(SettingsSection),
    /// The health findings changed (the settings drawer's Health section follows them).
    Health,
    /// The deps snapshot or its install progress changed (the shell's deps controller
    /// follows them).
    Deps,
    /// The daemon's status or the settings drawer's restart watch changed (the drawer's
    /// Daemon section follows them).
    Daemon,
    /// The recovery snapshot changed (the stage's panes follow it).
    Recovery,
    /// The deps line's Install, Try direct download or Upgrade: the shell's deps
    /// controller runs it. "Restart to finish" stays the rail's own restart.
    DepsAction(CardActionKind),
}

impl gpui_kit::EventEmitter<RailEvent> for RailView {}

/// A failed backend call's toast: its message, after `prefix` when there is one.
impl RailView {
    /// A rail over `keitora`, starting from `store` (see `RailOptions::store`).
    pub fn new(
        keitora: Keitora,
        store: RailStore,
        opts: RailOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tasks = Vec::new();
        let projects = Arc::clone(&keitora.projects);
        let controller = RailController::new(keitora);
        // Subscribe before the first read, so nothing between the two is missed.
        let mut events = controller.subscribe();
        let c = controller.clone();
        tasks.push(cx.spawn(async move |this, cx| {
            // Activity is read on its own after this batch: the rail shows without waiting
            // for it.
            let ups = c.read(first_batch_reads()).await;
            if this.update(cx, |v, cx| v.apply(ups, cx)).is_err() {
                return;
            }
            let active = this
                .read_with(cx, |v, _| v.store.active_resolved().map(str::to_string))
                .ok()
                .flatten();
            if let Some(project) = active {
                let ups = c.read(vec![Read::Drives(project)]).await;
                let _ = this.update(cx, |v, cx| v.apply(ups, cx));
            }
            // Observers (`when_loaded`) see this notification. The activity follow-up runs
            // as its own task so the event loop below keeps going while it is answered.
            let _ = this.update(cx, |v, cx| {
                v.loaded = true;
                keitora_probe_counters::stamps::stamp("first_rail_apply");
                cx.notify();
                v.read_activity(cx);
            });
            while let Some(ev) = events.next().await {
                // An activity re-read is a whole-home compute: it runs off this loop and is
                // coalesced, so a burst of announcements never holds up the other events.
                if matches!(ev, Event::ActivityChanged) {
                    if this.update(cx, |v, cx| v.read_activity(cx)).is_err() {
                        break;
                    }
                    continue;
                }
                let (mut ups, reads) = route_event(ev);
                ups.extend(c.read(reads).await);
                if this.update(cx, |v, cx| v.apply(ups, cx)).is_err() {
                    break;
                }
            }
        }));
        if opts.poll {
            tasks.push(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(ACTIVITY_POLL).await;
                if this.update(cx, |v, cx| v.read_activity(cx)).is_err() {
                    break;
                }
            }));
        }
        let hint = if store.ui.hints {
            HintState::Visible
        } else {
            HintState::Idle
        };
        let dock = {
            let (model, rail) = (store.dock().clone(), cx.weak_entity());
            cx.new(|cx| RailDock::new(model, rail, cx))
        };
        RailView {
            store,
            projects,
            controller,
            state: opts.state,
            groups: HashMap::new(),
            focus: cx.focus_handle(),
            hint,
            hint_timer: None,
            last_menu: None,
            loaded: false,
            activity_applied: false,
            activity_read: ActivityRead::default(),
            scroll: ScrollHandle::new(),
            autoscroll: AutoScroll::default(),
            reveal_key: None,
            reveal: None,
            last_focus: (FocusTarget::default(), None),
            last_drive: Vec::new(),
            last_board: BoardInputs::default(),
            last_badge: 0,
            dock,
            toasts: None,
            dialogs: None,
            restart_watch: None,
            last_daemon: (None, false),
            last_recovery: None,
            perf_open: false,
            hosted: false,
            add_focus: cx.focus_handle().tab_stop(true),
            a11y_was_active: false,
            _focus_lost: None,
            remembered: None,
            _focus_out: None,
            _tasks: tasks,
        }
    }

    /// When the focused element goes away from inside the rail (a lane button whose group
    /// collapsed, or whose worktree left), give the keyboard to the toggle of the group that
    /// had it, else to the rail, rather than to nothing.
    pub fn watch_focus_loss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._focus_lost = Some(cx.on_focus_lost(window, |this, window, cx| {
            if window.focus_lost_restore_target(cx).as_ref() != Some(&this.focus) {
                return;
            }
            let toggle = this
                .groups
                .values()
                .map(|g| g.read(cx))
                .find(|g| g.focus_within())
                .map(|g| g.toggle_focus().clone());
            window.focus(toggle.as_ref().unwrap_or(&this.focus), cx);
        }));
        // However the keyboard leaves the rail (F6, Tab, a click), remember the stop it
        // left from; a handle that is no stop (the rail itself) keeps the last one. An open
        // project menu closes, as nothing in the rail holds it any more (the menu is drawn
        // inside its group, so the keyboard in it is still in the rail). The window going
        // inactive empties the focus path too; that is no leaving, so the menu stays open.
        let root = self.focus.clone();
        self._focus_out = Some(cx.on_focus_out(&root, window, |this, ev, window, cx| {
            if let Some(stop) = this.stop_of(&|h| ev.blurred == *h, cx) {
                this.remembered = Some(stop);
            }
            if window.is_window_active() {
                this.close_menus(cx);
            }
        }));
    }

    /// The stop `is` picks out, if any (see [`GroupView::stop_part`] for a group's).
    fn stop_of(&self, is: &dyn Fn(&FocusHandle) -> bool, cx: &App) -> Option<RailStop> {
        if is(&self.add_focus) {
            return Some(RailStop::Add);
        }
        let dock = self.dock.read(cx);
        if let Some((stop, _)) = dock.focus.stops().into_iter().find(|(_, h)| is(h)) {
            return Some(RailStop::Dock(stop));
        }
        self.groups.iter().find_map(|(key, g)| {
            g.read(cx).stop_part(is, cx).map(|part| RailStop::Group {
                key: key.clone(),
                part,
            })
        })
    }

    /// The stop that has the keyboard now, if one does: a lane button counts as its
    /// group's toggle, an open project menu as its ⋯.
    pub fn focused_stop(&self, window: &Window, cx: &App) -> Option<RailStop> {
        self.stop_of(&|h| h.contains_focused(window, cx), cx)
    }

    /// The remembered stop.
    #[cfg(test)]
    pub fn remembered(&self) -> Option<&RailStop> {
        self.remembered.as_ref()
    }

    #[cfg(test)]
    pub fn set_remembered(&mut self, stop: RailStop) {
        self.remembered = Some(stop);
    }

    /// Where F6 lands in the rail: the remembered stop as the rail is now, or the top +
    /// when nothing is remembered or it is gone (an undrawn dock button, a removed group).
    pub fn region_stop(&self, cx: &App) -> FocusHandle {
        self.remembered
            .as_ref()
            .and_then(|stop| self.stop_handle(stop, cx))
            .unwrap_or_else(|| self.add_focus.clone())
    }

    /// A stop's handle, while it is drawn.
    fn stop_handle(&self, stop: &RailStop, cx: &App) -> Option<FocusHandle> {
        match stop {
            RailStop::Add => Some(self.add_focus.clone()),
            RailStop::Dock(d) => {
                let dock = self.dock.read(cx);
                let offline = match &dock.model.daemon {
                    DaemonView::Offline { restart, .. } => Some(restart.is_some()),
                    _ => None,
                };
                let drawn = match d {
                    DockStop::Settings | DockStop::Perf | DockStop::Shortcuts => true,
                    DockStop::Offline => offline.is_some(),
                    DockStop::Restart => offline == Some(true),
                };
                if !drawn {
                    return None;
                }
                dock.focus
                    .stops()
                    .into_iter()
                    .find_map(|(s, h)| (s == *d).then(|| h.clone()))
            }
            RailStop::Group { key, part } => {
                let shown = self.store.props().iter().any(|p| &p.group.key == key);
                let g = self.groups.get(key).filter(|_| shown)?;
                g.read(cx).stop_handle(*part).cloned()
            }
        }
    }

    /// F6 is leaving the rail: remember the stop it leaves from and close an open project
    /// menu (it would otherwise stay open with nothing holding it).
    pub fn leave_region(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(stop) = self.focused_stop(window, cx) {
            self.remembered = Some(stop);
        }
        self.close_menus(cx);
    }

    /// Close every group's project menu.
    fn close_menus(&mut self, cx: &mut Context<Self>) {
        for g in self.groups.values() {
            g.update(cx, |g, cx| g.close_menu(cx));
        }
    }

    /// Whether a keyboard reorder runs (its grip holds the keyboard).
    pub fn keyboard_drag_active(&self) -> bool {
        self.store.drag().is_some_and(|d| d.keyboard)
    }

    /// Run `f` once the rail's initial load has been applied (now, if it has).
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn when_loaded(rail: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
        Self::once(rail, cx, |r| r.loaded, f);
    }

    /// Run `f` once the initial load and the first activity answer have both been applied
    /// (now, if they have): the lanes' activity rows, and so their heights, are in place.
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn when_settled(rail: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
        Self::once(rail, cx, |r| r.loaded && r.activity_applied, f);
    }

    /// Run `f` the first time `ready` holds for the rail (now, if it does).
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    fn once(
        rail: &Entity<Self>,
        cx: &mut App,
        ready: fn(&Self) -> bool,
        f: impl FnOnce(&mut App) + 'static,
    ) {
        if ready(rail.read(cx)) {
            f(cx);
            return;
        }
        // The observation ends itself after its one call.
        type Slot = std::rc::Rc<std::cell::RefCell<Option<gpui_kit::Subscription>>>;
        let slot = Slot::default();
        let held = Slot::clone(&slot);
        let mut f = Some(f);
        let sub = cx.observe(rail, move |rail, cx| {
            if !ready(rail.read(cx)) {
                return;
            }
            if let Some(f) = f.take() {
                let sub = held.borrow_mut().take();
                cx.defer(move |_| drop(sub));
                f(cx);
            }
        });
        *slot.borrow_mut() = Some(sub);
    }

    /// Draw the app's toasts: the rail is the window's root.
    pub fn host_toasts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toasts = Some(toast::host(window, cx));
        self.host_dialogs(window, cx);
    }

    /// Ask in `window`'s dialogs (the rail's confirms open there).
    pub fn host_dialogs(&mut self, window: &Window, cx: &mut App) {
        self.dialogs = Some(dialog::Host::for_window(window, cx));
    }

    /// Take keyboard focus (the lane shortcuts and the Ctrl hint listen on the rail) and
    /// hide the hint when the window loses focus.
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host_dialogs(window, cx);
        self.watch_focus_loss(window, cx);
        self.focus.focus(window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.hint_action(HintAction::Release, cx);
                // A keyboard drag doesn't outlive the window losing focus.
                this.key_reorder(KeyReorder::Cancel, window, cx);
            }
        })
        .detach();
    }

    /// Toast a worktree that newly needs input; a click on it jumps to its lane.
    pub fn toast_attention(rail: WeakEntity<RailView>, n: &AttentionNews, cx: &mut App) {
        let (key, wt) = (n.key.clone(), n.worktree.clone());
        toast::show_with(
            cx,
            n.toast(),
            toast::Handlers::on_click(move |_, cx| {
                let _ = rail.update(cx, |r, cx| r.jump_to(&key, &wt, cx));
            }),
        );
    }

    /// An attention toast or OS notification was clicked: select its lane, switching to its
    /// project when it isn't the active one (a background project's, or one left since).
    /// A project the registry no longer has jumps nowhere.
    pub(crate) fn jump_to(&mut self, key: &str, worktree: &str, cx: &mut Context<Self>) {
        let Some((key, route, ch)) = self.store.jump_lane(key, worktree) else {
            return;
        };
        cx.emit(RailEvent::LaneSelected { key: key.clone() });
        self.follow_route(&key, (route, ch), cx);
    }

    /// Track the attention of the projects that aren't the active one too: the shell does
    /// when it posts OS notifications, the only place their news shows.
    pub fn set_background_tracking(&mut self, on: bool) {
        self.store.set_background_tracking(on);
    }

    pub fn store(&self) -> &RailStore {
        &self.store
    }

    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// The first activity answer has been applied (see `when_settled`).
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn activity_settled(&self) -> bool {
        self.activity_applied
    }

    /// Mark the first activity answer as applied (see `when_settled`) and notify observers.
    fn settle_activity(&mut self, cx: &mut Context<Self>) {
        self.activity_applied = true;
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The menu most recently built (by a right-click or the ⋯ button).
    #[cfg(test)]
    pub fn last_menu(&self) -> Option<&OpenedMenu> {
        self.last_menu.as_ref()
    }

    /// The rail list's scroll (the offset a wheel sets).
    #[cfg(any(test, feature = "perf"))]
    pub fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    /// The group entity for a project key.
    #[cfg(test)]
    pub fn group(&self, key: &str) -> Option<&Entity<GroupView>> {
        self.groups.get(key)
    }

    /// The top row's + handle, and the dock's buttons' (settings, perf, shortcuts, the
    /// offline badge, restart).
    #[cfg(test)]
    pub fn chrome_focus(&self, cx: &App) -> (FocusHandle, [FocusHandle; 5]) {
        let d = &self.dock.read(cx).focus;
        (
            self.add_focus.clone(),
            [
                d.settings.clone(),
                d.perf.clone(),
                d.shortcuts.clone(),
                d.offline.clone(),
                d.restart.clone(),
            ],
        )
    }

    /// The rail's root focus.
    #[cfg(test)]
    pub fn root_focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// How many times the dock has rendered.
    #[cfg(test)]
    pub fn dock_renders(&self, cx: &App) -> u64 {
        self.dock.read(cx).renders()
    }

    /// Apply updates to the store, notify exactly what changed, and run any pending lane
    /// action whose project just became ready.
    pub fn apply(&mut self, updates: Vec<Update>, cx: &mut Context<Self>) {
        if updates.is_empty() {
            return;
        }
        // Whichever activity read lands first (the follow-up, the poll or an
        // `ActivityChanged` re-read) settles the rail.
        if !self.activity_applied && updates.iter().any(|u| matches!(u, Update::Activity(_))) {
            // The rail now shows its activity: the end of the time to a filled rail.
            keitora_probe_counters::stamps::stamp("first_activity_apply");
            self.settle_activity(cx);
        }
        let changes = self.store.apply_all(updates);
        self.sync(changes, cx);
        for a in self.store.take_ready() {
            self.run_action(a, cx);
        }
    }

    /// What the user is looking at changed (the shell's view, or its window's focus): the
    /// worktree they now view is acknowledged, and the badge follows at once.
    pub fn set_viewing(&mut self, view: ShellView, app_focused: bool, cx: &mut Context<Self>) {
        let changes = self.store.set_viewing(view, app_focused);
        self.sync(changes, cx);
    }

    /// Pass on the badge and any attention news the last change derived.
    fn emit_attention(&mut self, cx: &mut Context<Self>) {
        let badge = self.store.badge();
        if badge != self.last_badge {
            self.last_badge = badge;
            cx.emit(RailEvent::Badge(badge));
        }
        let news = self.store.take_attention_news();
        if news.is_empty() {
            return;
        }
        if self.toasts.is_some() {
            // The rail is the window's root: no view shows a terminal, so none is
            // suppressed (the board's rule). It posts no OS notifications, so a background
            // project's news (never tracked here) has nowhere to show.
            for n in news.iter().filter(|n| !n.background) {
                Self::toast_attention(cx.weak_entity(), n, cx);
            }
        } else {
            cx.emit(RailEvent::Attention(news));
        }
    }

    fn sync(&mut self, ch: Changes, cx: &mut Context<Self>) {
        self.emit_attention(cx);
        if ch.save_expanded {
            if let Err(e) = self.state.save(&self.store.ui.stored) {
                eprintln!("keitora-app: could not save the rail state: {e}");
            }
        }
        // Each is rebuilt only when one of its sources changed; the equality guards
        // keep the events to real changes.
        if self.store.take_focus_dirty() {
            let focus = (self.store.focus_target(), self.store.daemon_state());
            if focus != self.last_focus {
                self.last_focus = focus;
                cx.emit(RailEvent::Focus);
            }
        }
        // A created worktree's lane was selected: show it, as a click on it would.
        if self.store.take_landed_select() {
            if let Some(key) = self.store.active_key() {
                cx.emit(RailEvent::LaneSelected { key });
            }
        }
        self.reveal_selected(cx);
        if self.store.take_board_dirty() {
            let board = self.store.board_inputs();
            if board != self.last_board {
                self.last_board = board;
                cx.emit(RailEvent::Board);
            }
        }
        // A few row lookups per lane, on rail updates only (never per pane batch or frame):
        // every lane the stage can show (the grid shows all of them).
        let drive: Vec<Option<PaneDrive>> = self
            .last_focus
            .0
            .lanes
            .iter()
            .map(|l| self.store.pane_drive(l))
            .collect();
        if drive != self.last_drive {
            self.last_drive = drive;
            cx.emit(RailEvent::Drive);
        }
        if self.store.take_health_dirty() {
            cx.emit(RailEvent::Health);
        }
        if self.store.take_deps_dirty() {
            cx.emit(RailEvent::Deps);
        }
        self.check_restart(None, cx);
        self.daemon_news(cx);
        self.recovery_news(cx);
        if ch.is_empty() {
            return;
        }
        let rail = cx.weak_entity();
        for p in self.store.props() {
            let key = &p.group.key;
            match self.groups.get(key) {
                Some(view) => {
                    if ch.changed.contains(key) {
                        let p = p.clone();
                        view.update(cx, |g, cx| g.set_props(p, cx));
                    }
                }
                None => {
                    let p = p.clone();
                    let (rail, rail_focus) = (rail.clone(), self.focus.clone());
                    let view = cx.new(|cx| GroupView::new(p, rail, rail_focus, cx));
                    self.groups.insert(key.clone(), view);
                }
            }
        }
        if ch.list_changed {
            let present: std::collections::HashSet<&str> = self
                .store
                .props()
                .iter()
                .map(|p| p.group.key.as_str())
                .collect();
            self.groups.retain(|k, _| present.contains(k.as_str()));
        }
        if ch.dock_changed {
            let model = self.store.dock().clone();
            self.dock.update(cx, |d, cx| d.set_model(model, cx));
        }
        if ch.list_changed {
            cx.notify();
        }
    }

    /// Run an intent: the store begins it (or refuses it), the controller makes its call,
    /// and [`Self::settled`] folds the result.
    fn dispatch(&mut self, intent: RailIntent, cx: &mut Context<Self>) {
        let begun = self.store.begin(&intent);
        if let Some(l) = begun.launch {
            apply_launch(l, cx);
        }
        if !begun.changes.is_empty() {
            self.sync(begun.changes, cx);
        }
        if !begun.run {
            return;
        }
        let run = self.controller.run(intent);
        cx.spawn(async move |this, cx| {
            let settled = run.await;
            let _ = this.update(cx, |v, cx| v.settled(settled, cx));
        })
        .detach();
    }

    /// Fold an intent's result: notify what changed, raise its toasts, tell the pane
    /// overlay store, and dispatch what it asks for next.
    fn settled(&mut self, settled: Settled, cx: &mut Context<Self>) {
        let f = self.store.settle(settled);
        self.sync(f.changes, cx);
        for n in f.notices {
            n.show(cx);
        }
        if let Some(l) = f.launch {
            apply_launch(l, cx);
        }
        for next in f.follow {
            self.dispatch(next, cx);
        }
    }

    // ── Groups ───────────────────────────────────────────────────────────────

    /// Open or close a group (its header or tile).
    pub fn toggle_group(&mut self, key: &str, cx: &mut Context<Self>) {
        let ch = self.store.update_expanded(|s| toggle(s, key));
        self.sync(ch, cx);
    }

    fn collapse_others(&mut self, key: &str, cx: &mut Context<Self>) {
        let ch = self.store.update_expanded(|_| collapse_others(key));
        self.sync(ch, cx);
    }

    fn expand_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.store.keys().map(str::to_string).collect();
        let ch = self.store.update_expanded(|s| expand_all(s, &keys));
        self.sync(ch, cx);
    }

    // ── Drag reorder ─────────────────────────────────────────────────────────

    /// The visible part of the list, in window coordinates (once laid out).
    pub fn list_view(&self) -> Option<VSpan> {
        let b = self.scroll.bounds();
        let (top, bottom) = (f32::from(b.top()), f32::from(b.bottom()));
        (bottom > top).then(|| VSpan::new(top, bottom))
    }

    /// The drop line in window coordinates, while it shows: its centre y, and the list's
    /// left edge and width.
    pub fn drop_line_in_window(&self) -> Option<(f32, f32, f32)> {
        let line = self.store.drop_line()?;
        let g = self.store.layout().scrolled(self.scroll_y());
        Some((g.list_top + line, g.card_left, g.card_width))
    }

    fn scroll_y(&self) -> f32 {
        f32::from(self.scroll.offset().y)
    }

    /// Bring the selected lane into view when the selection, the active project or its
    /// group's openness changes, once the project is ready (`scrollIntoView({ block:
    /// "nearest" })`, smooth unless motion is reduced); never on other updates, and not
    /// while a drag owns the scroll.
    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        let key = self.store.reveal_key();
        if key == self.reveal_key {
            return;
        }
        // A new selection takes over from a reveal still running.
        self.reveal = None;
        let view_h = f32::from(self.scroll.bounds().size.height);
        // Not laid out yet, or a drag owns the scroll: try again on a later sync, so the
        // selection still gets revealed.
        if key.is_some() && (view_h <= 0.0 || self.store.drag().is_some()) {
            return;
        }
        self.reveal_key = key;
        if self.reveal_key.is_none() {
            return;
        }
        let Some((top, bottom, pad)) = self.store.selected_lane_span() else {
            return;
        };
        let Some(target) = reveal_target(top, bottom, -self.scroll_y(), view_h, pad) else {
            return;
        };
        if cx.reduce_motion() {
            self.scroll.set_offset(point(px(0.), px(-target)));
            cx.notify();
            return;
        }
        self.reveal = Some(cx.spawn(async move |this, cx| {
            let mut last = None;
            loop {
                cx.background_executor().timer(REVEAL_TICK).await;
                let more = this.update(cx, |v, cx| {
                    let now = -v.scroll_y();
                    // The list clamps its offset at layout: a target past its end (the content
                    // shrank meanwhile) is as far as it goes, so a step that didn't move ends.
                    if last == Some(now) {
                        return false;
                    }
                    last = Some(now);
                    // Ease out: a third of the way each frame, then land on it.
                    let next = now + (target - now) * 0.35;
                    let done = (target - next).abs() < 1.0;
                    let y = if done { target } else { next };
                    v.scroll.set_offset(point(px(0.), px(-y)));
                    cx.notify();
                    !done
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Hold the list's offset inside what it can scroll before anything reads it this
    /// frame, so a wheel past an end stops there instead of carrying a pinned header past
    /// it for a frame. From the model's height, as the pins are; skipped before the first
    /// layout and with no groups.
    fn clamp_scroll(&mut self) {
        let view_h = f32::from(self.scroll.bounds().size.height);
        let Some(content_h) = self.store.content_height().filter(|_| view_h > 0.0) else {
            return;
        };
        let view_top = -self.scroll_y();
        let held = clamp_view_top(view_top, content_h, view_h);
        if held != view_top {
            let x = self.scroll.offset().x;
            self.scroll.set_offset(point(x, px(-held)));
        }
    }

    /// Pin each open group's header at the top of the list's view while its card scrolls
    /// past (the sticky header). Worked out from the model's heights and this frame's
    /// scroll offset, before the groups lay out, so a pin is never a frame late; only a
    /// group whose pin moved re-renders.
    fn pin_headers(&mut self, cx: &mut Context<Self>) {
        let pins = self.store.header_pins(-self.scroll_y());
        if pins == self.store.pins() {
            return;
        }
        let was = self.store.pins();
        for (i, (p, pin)) in self.store.props().iter().zip(&pins).enumerate() {
            // Only the groups whose pin moved hear of it (or that are new to the list).
            if was.get(i) == Some(pin) && was.len() == pins.len() {
                continue;
            }
            if let Some(view) = self.groups.get(&p.group.key) {
                let pin = *pin;
                view.update(cx, |g, cx| g.set_pin(pin, cx));
            }
        }
        self.store.set_pins(pins);
    }

    /// The group cards were laid out (the list's prepaint): record them for the drag.
    fn record_layout(&mut self, cards: &[Bounds<Pixels>]) {
        let spans = cards
            .iter()
            .map(|b| VSpan::new(f32::from(b.top()), f32::from(b.bottom())));
        let x = cards.first().map_or((0.0, 0.0), |b| {
            (f32::from(b.left()), f32::from(b.size.width))
        });
        let scroll_y = self.scroll_y();
        self.store.set_layout(spans, x, scroll_y);
    }

    /// GPUI started a drag on the header of `key`, grabbed at `offset` from the header's
    /// top-left: pick the group up and build its lifted copy.
    pub fn begin_drag(
        &mut self,
        key: &str,
        offset: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> DragPreview {
        // The drag owns the scroll now.
        self.reveal = None;
        let ch = self.store.begin_drag(key, f32::from(offset.y));
        self.sync(ch, cx);
        cx.notify();
        let border = self.store.metrics().card_border;
        DragPreview {
            group: self.store.group(key).cloned(),
            width: (self.store.layout().card_width - 2.0 * border).max(0.0),
            height: self.store.head_height(key).unwrap_or(0.0),
            grab: (f32::from(offset.x), f32::from(offset.y)),
            rail: Some(cx.weak_entity()),
        }
    }

    /// The pointer moved during a drag: re-track it, and scroll while it is held near an
    /// edge of the list.
    fn drag_move(&mut self, pointer_y: f32, cx: &mut Context<Self>) {
        if self.store.drag().is_none() {
            return;
        }
        // A wheel since the last frame may have left the offset past an end.
        self.clamp_scroll();
        let view = self.list_view();
        if self.store.drag_to(Some(pointer_y), self.scroll_y(), view) {
            cx.notify();
        }
        let step = view.map_or(0.0, |v| autoscroll_step(pointer_y, v));
        if step != 0.0 {
            self.autoscroll
                .start(cx, |v| &mut v.autoscroll, Self::autoscroll_tick);
        }
    }

    /// One auto-scroll step; false once the pointer has left the edge band or the drag
    /// is over (the loop then ends).
    fn autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let pointer = self.store.drag().and_then(|d| d.pointer_y);
        let step = match (pointer, self.list_view()) {
            (Some(y), Some(v)) => autoscroll_step(y, v),
            _ => 0.0,
        };
        if step == 0.0 {
            return false;
        }
        let off = self.scroll.offset();
        let max = f32::from(self.scroll.max_offset().y);
        let y = scrolled_offset(f32::from(off.y), step, max);
        if y != f32::from(off.y) {
            self.scroll.set_offset(point(off.x, px(y)));
            let view = self.list_view();
            self.store.drag_to(None, y, view);
            cx.notify();
        }
        true
    }

    fn stop_autoscroll(&mut self) {
        self.autoscroll.stop();
    }

    /// The drag was dropped with the pointer at `pointer_y`: land the group where the
    /// line was, show the new order and save it.
    fn drop_drag(&mut self, pointer_y: f32, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        let view = self.list_view();
        self.store.drag_to(Some(pointer_y), self.scroll_y(), view);
        let (order, ch) = self.store.drop_drag();
        self.sync(ch, cx);
        cx.notify();
        if let Some(order) = order {
            self.save_order(order, cx);
        }
    }

    /// Whether a reorder key would be used: the pick-up while nothing is dragged, and
    /// every key while a keyboard drag runs. The others pass on (Tab moves the focus).
    pub fn wants_reorder_key(&self, k: &KeyReorder) -> bool {
        match self.store.drag() {
            None => matches!(k, KeyReorder::PickUp(_)),
            Some(d) => d.keyboard,
        }
    }

    /// A reorder key on a group's grip; one it doesn't want ([`Self::wants_reorder_key`])
    /// does nothing.
    pub fn key_reorder(&mut self, k: KeyReorder, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wants_reorder_key(&k) {
            return;
        }
        let keyboard = self.store.drag().is_some_and(|d| d.keyboard);
        match k {
            KeyReorder::PickUp(key) if !keyboard => {
                let ch = self.store.begin_keyboard_drag(&key);
                self.sync(ch, cx);
                self.store.drag_to(None, self.scroll_y(), self.list_view());
            }
            KeyReorder::PickUp(_) | KeyReorder::Drop => {
                let (order, ch) = self.store.drop_drag();
                self.sync(ch, cx);
                if let Some(order) = order {
                    self.save_order(order, cx);
                }
            }
            KeyReorder::Step(dir) => {
                self.store.step_keyboard_drag(dir);
                // Scroll the slot itself into view, then place the line against the view.
                self.reveal_drop_slot();
                self.store.drag_to(None, self.scroll_y(), self.list_view());
            }
            KeyReorder::Cancel => self.cancel_drag(window, cx),
        }
        cx.notify();
    }

    /// Keep a keyboard drag's slot in view as it moves (dnd-kit scrolls its target in):
    /// from where the slot is, not the line as last placed (which is held inside the view).
    fn reveal_drop_slot(&mut self) {
        let (Some(line), Some(view)) = (self.store.drop_slot_offset(), self.list_view()) else {
            return;
        };
        let y = crate::store::LIST_PAD + line;
        let view_h = view.bottom - view.top;
        if let Some(target) = reveal_target(y - 12.0, y + 12.0, -self.scroll_y(), view_h, 0.0) {
            self.scroll.set_offset(point(px(0.), px(-target)));
        }
    }

    /// Put the dragged group back: Escape, or the drag ended without a drop.
    fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_active_drag(window);
        self.stop_autoscroll();
        let ch = self.store.cancel_drag();
        self.sync(ch, cx);
        cx.notify();
    }

    /// Save a dropped order: now if no save runs, else after it (replacing any order
    /// still waiting, which then never runs).
    /// A failed save shows the backend's order again, unless a later drop replaced it.
    fn save_order(&mut self, order: Vec<String>, cx: &mut Context<Self>) {
        self.dispatch(
            RailIntent::SaveOrder {
                order,
                waited: false,
            },
            cx,
        );
    }

    // ── Lanes ────────────────────────────────────────────────────────────────

    /// Ask the backend to switch project; the pending focus or action rides along in the
    /// store and lands once the new project is ready.
    pub fn switch_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.switch_to(key, false, cx)
    }

    /// Switch to `key` without the toast: the settings drawer's pick, whose own notice (edits
    /// it discarded) shares the toast's slot and must not be replaced.
    pub fn switch_project_quietly(&mut self, key: &str, cx: &mut Context<Self>) {
        self.switch_to(key, true, cx)
    }

    /// Switch to `key`; unless `silent` (a lane picked in another project, which lands on
    /// the lane itself), a switch that succeeds says so (`switchProject`'s toast).
    fn switch_to(&mut self, key: &str, silent: bool, cx: &mut Context<Self>) {
        let key = key.to_string();
        self.dispatch(RailIntent::SwitchProject { key, quiet: silent }, cx);
    }

    /// The rail sits inside the focus shell, whose keymap dispatcher runs the lane chords
    /// (the rail's own Ctrl+1..9, bound for a rail that is the window's root, pass them
    /// on).
    pub fn set_hosted(&mut self) {
        self.hosted = true;
    }

    /// A non-modifier key the shell's keymap took: the lane numbers hide, as for any key.
    pub fn other_key(&mut self, cx: &mut Context<Self>) {
        self.hint_action(HintAction::OtherKey, cx);
    }

    /// Select `name` in the active project (a lane chord). With `focus` it is a lane pick
    /// that shows Focus (Ctrl+N); without, the view stays (Ctrl+Up/Down).
    pub fn select_active_lane(&mut self, name: &str, focus: bool, cx: &mut Context<Self>) {
        let Some(key) = self.store.active_key() else {
            return;
        };
        if focus {
            self.select_lane(&key, name, cx);
        } else {
            self.route_select(&key, name, cx);
        }
    }

    /// Select a lane, switching to its project first when needed.
    fn route_select(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        let route = self.store.select_lane(key, name);
        self.follow_route(key, route, cx);
    }

    /// Show a lane selection made in place, or switch to its project to land it.
    fn follow_route(&mut self, key: &str, route: (LaneRoute, Changes), cx: &mut Context<Self>) {
        match route {
            (LaneRoute::Here(_), ch) => self.sync(ch, cx),
            (LaneRoute::Switch, _) => self.switch_to(key, true, cx),
        }
    }

    /// A lane click: select it, switching to its project first when needed; its view is
    /// Focus. `LaneSelected` goes first, so the stage leaves the grid for Focus before it
    /// hears of the new selection (the grid never lays out, opens or closes panes for it).
    pub fn select_lane(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        cx.emit(RailEvent::LaneSelected {
            key: key.to_string(),
        });
        self.route_select(key, name, cx);
    }

    /// A lane action: run it now, or switch to its project and run it once ready.
    pub fn lane_action(
        &mut self,
        key: &str,
        worktree: Option<&str>,
        action: PendingAction,
        cx: &mut Context<Self>,
    ) {
        match self.store.lane_action(key, worktree, action) {
            LaneRoute::Here(Some(a)) => self.run_action(a, cx),
            LaneRoute::Here(None) => {}
            LaneRoute::Switch => self.switch_to(key, true, cx),
        }
    }

    /// Run a lane action against the active project (`runPendingAction`).
    fn run_action(&mut self, a: ReadyAction, cx: &mut Context<Self>) {
        let (p, w) = (a.resolved.as_str(), a.worktree.clone().unwrap_or_default());
        match a.action {
            PendingAction::NewWorktree => self.create_worktree(a.key, cx),
            _ if a.worktree.is_none() => {}
            PendingAction::Restart { fresh } => {
                let kill = if fresh {
                    SessionKill::Fresh
                } else {
                    SessionKill::Restart
                };
                self.kill_session(kill, p.to_string(), w, cx)
            }
            PendingAction::Terminate => {
                self.kill_session(SessionKill::Terminate, p.to_string(), w, cx)
            }
            PendingAction::Launch { fresh } => self.dispatch(
                RailIntent::Launch {
                    resolved: a.resolved.clone(),
                    worktree: w,
                    fresh,
                },
                cx,
            ),
            PendingAction::Transfer { to } => {
                self.transfer(&a.key, &a.resolved, &w, to, TransferMode::Transfer, cx)
            }
            PendingAction::Switch { to } => {
                self.transfer(&a.key, &a.resolved, &w, to, TransferMode::Switch, cx)
            }
            PendingAction::Diff => cx.emit(RailEvent::OpenDiff {
                key: a.key,
                worktree: w,
            }),
        }
    }

    /// Restart, start fresh or terminate `worktree`'s session. While it may be running the
    /// user confirms first (React's confirm-kill), whichever control asked: the menu, the
    /// keymap, the pane or the board all route here. Without a dialog host it never kills
    /// unasked.
    fn kill_session(
        &mut self,
        kill: SessionKill,
        resolved: String,
        worktree: String,
        cx: &mut Context<Self>,
    ) {
        if !self.kill_needs_confirm(&resolved, &worktree) {
            self.run_kill(kill, &resolved, &worktree, cx);
            return;
        }
        let Some(host) = self.dialogs.clone() else {
            return;
        };
        let ask = dialog::confirm::confirm(&host, kill_confirm(kill), cx);
        cx.spawn(async move |this, cx| {
            if ask.await != Choice::Confirm {
                return;
            }
            let _ = this.update(cx, |v, cx| v.run_kill(kill, &resolved, &worktree, cx));
        })
        .detach();
    }

    fn run_kill(
        &mut self,
        kill: SessionKill,
        resolved: &str,
        worktree: &str,
        cx: &mut Context<Self>,
    ) {
        let intent = RailIntent::SessionRun {
            kind: kill,
            resolved: resolved.to_string(),
            worktree: worktree.to_string(),
        };
        self.dispatch(intent, cx);
    }

    /// "Start fresh conversation" on a recovering or suspended pane. It always asks first
    /// (a recovering session reads offline, so the kill rule would skip the confirm); then
    /// recovery starts the session fresh in its own turn. When recovery holds no entry for
    /// it (or the call fails), the ordinary fresh restart does it, as in React.
    pub fn recovery_start_fresh(
        &mut self,
        resolved: String,
        worktree: String,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.dialogs.clone() else {
            return;
        };
        let ask = dialog::confirm::confirm(&host, kill_confirm(SessionKill::Fresh), cx);
        cx.spawn(async move |this, cx| {
            if ask.await != Choice::Confirm {
                return;
            }
            let intent = RailIntent::StartFresh { resolved, worktree };
            let _ = this.update(cx, |v, cx| v.dispatch(intent, cx));
        })
        .detach();
    }

    /// A pane's Resume (or a click on its suspended overlay, or its becoming active):
    /// recovery resumes its session ahead of the queue.
    pub fn recovery_focus(&mut self, resolved: String, worktree: String, cx: &mut Context<Self>) {
        self.dispatch(RailIntent::RecoveryFocus { resolved, worktree }, cx);
    }

    /// Whether `worktree`'s session may be running, from the latest snapshot.
    fn kill_needs_confirm(&self, resolved: &str, worktree: &str) -> bool {
        let snap = &self.store.snap;
        let terminated = snap
            .worktrees
            .as_ref()
            .filter(|l| l.project.as_deref() == Some(resolved))
            .and_then(|l| l.worktrees.iter().find(|w| w.name == worktree))
            .is_some_and(|w| w.terminated);
        let state = snap
            .sessions
            .iter()
            .find(|s| s.worktree == worktree && (s.project == resolved || s.project.is_empty()))
            .map(|s| s.state);
        SessionKill::needs_confirm(terminated, state)
    }

    /// A transfer or switch. A transfer to Codex imports the Claude session and can't be
    /// undone, so it first reads the transcript it would import and asks, naming it; a
    /// failed read toasts and starts nothing, and without a dialog host it never starts
    /// unasked (as a kill). Every other move starts at once.
    fn transfer(
        &mut self,
        key: &str,
        resolved: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        cx: &mut Context<Self>,
    ) {
        if mode == TransferMode::Transfer && to == CliKind::Codex {
            self.confirm_import(key, resolved, worktree, cx);
        } else {
            self.start_transfer(key, resolved, worktree, to, mode, None, cx);
        }
    }

    /// Claude to Codex: show the worktree, read its transcript, and ask; on a confirm the
    /// transfer imports exactly the transcript the confirm named.
    fn confirm_import(
        &mut self,
        key: &str,
        resolved: &str,
        worktree: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.dialogs.clone() else {
            return;
        };
        if crate::pane_overlay_store::store_opt(cx).is_some() {
            self.select_lane(key, worktree, cx);
        }
        let read = self.controller.run(RailIntent::TransferPreview {
            resolved: resolved.to_string(),
            worktree: worktree.to_string(),
        });
        let (key, resolved, worktree) =
            (key.to_string(), resolved.to_string(), worktree.to_string());
        cx.spawn(async move |this, cx| {
            let settled = read.await;
            let preview = match &settled.done {
                Done::Preview(Ok(p)) => p.clone(),
                // The fold toasts why; nothing has happened yet.
                _ => {
                    let _ = this.update(cx, |v, cx| v.settled(settled, cx));
                    return;
                }
            };
            let Ok(ask) = this.update(cx, |_, cx| {
                dialog::confirm::confirm(&host, transfer_confirm(&worktree, &preview), cx)
            }) else {
                return;
            };
            if ask.await != Choice::Confirm {
                return;
            }
            let _ = this.update(cx, |v, cx| {
                v.start_transfer(
                    &key,
                    &resolved,
                    &worktree,
                    CliKind::Codex,
                    TransferMode::Transfer,
                    Some(preview.path),
                    cx,
                )
            });
        })
        .detach();
    }

    /// Show the worktree in Focus first (the overlay draws on a shown pane, as in React),
    /// then hand the move to the pane overlay store, which runs the phases. Without the
    /// store (a rail-only window) the call runs bare and its outcome is dropped.
    #[allow(clippy::too_many_arguments)]
    fn start_transfer(
        &mut self,
        key: &str,
        resolved: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match crate::pane_overlay_store::store_opt(cx) {
            Some(store) => {
                self.select_lane(key, worktree, cx);
                store.update(cx, |s, cx| s.begin(resolved, worktree, to, mode, jsonl, cx));
            }
            None => {
                let intent = RailIntent::TransferDirect {
                    resolved: resolved.to_string(),
                    worktree: worktree.to_string(),
                    to,
                    mode,
                    jsonl,
                };
                self.dispatch(intent, cx);
            }
        }
    }

    /// Read the activity rows now, as the poll would (the screenshot demos run no poll).
    #[cfg_attr(not(any(test, feature = "screenshot")), allow(dead_code))] // the demos
    pub(crate) fn poll_activity_now(&mut self, cx: &mut Context<Self>) {
        self.read_activity(cx);
    }

    /// Read the activity rows in a task of their own: the startup follow-up, the poll and
    /// `ActivityChanged` all come here. While a read is in flight a request only marks it
    /// stale, so any number of requests meanwhile costs one more read once it lands.
    fn read_activity(&mut self, cx: &mut Context<Self>) {
        if self.activity_read.running {
            self.activity_read.again = true;
            return;
        }
        self.activity_read.running = true;
        let read = self.controller.read(vec![Read::Activity]);
        cx.spawn(async move |this, cx| {
            let ups = read.await;
            let _ = this.update(cx, |v, cx| {
                v.apply(ups, cx);
                // Settled even when the read failed, so `when_settled` never hangs.
                if !v.activity_applied {
                    v.settle_activity(cx);
                }
                v.activity_read.running = false;
                if std::mem::take(&mut v.activity_read.again) {
                    v.read_activity(cx);
                }
            });
        })
        .detach();
    }

    /// A worktree menu pick, against the group as it is now (`pickLaneItem`).
    pub fn pick_lane_item(
        &mut self,
        key: &str,
        name: &str,
        item: WorktreeMenuItem,
        cx: &mut Context<Self>,
    ) {
        let Some(g) = self.store.group(key) else {
            return;
        };
        let resolved = g.resolved_name.clone();
        match item {
            WorktreeMenuItem::Focus => self.select_lane(key, name, cx),
            // Drive entries write the task store only: never switch the project.
            WorktreeMenuItem::Drive(d) => {
                let driver = g
                    .lanes
                    .iter()
                    .find(|l| l.name == name)
                    .and_then(|l| l.drive.as_ref()?.driven_by.clone())
                    .unwrap_or_default();
                self.drive_action(&resolved, name, d, driver, cx);
            }
            _ => {
                if let Some(action) = lane_menu_action(item) {
                    self.lane_action(key, Some(name), action, cx);
                }
            }
        }
    }

    /// Run a drive action on `driven` and toast its result or its error (`runDriveAction`).
    pub(crate) fn drive_action(
        &mut self,
        resolved: &str,
        driven: &str,
        item: DriveMenuItem,
        driver: String,
        cx: &mut Context<Self>,
    ) {
        let intent = RailIntent::Drive {
            item,
            resolved: resolved.to_string(),
            driven: driven.to_string(),
            driver,
        };
        self.dispatch(intent, cx);
    }

    /// A project menu pick.
    pub fn pick_project_item(&mut self, key: &str, item: ProjectMenuItem, cx: &mut Context<Self>) {
        let Some(g) = self.store.group(key) else {
            return;
        };
        let active = g.is_active;
        match item {
            ProjectMenuItem::NewWorktree => self.new_worktree(key, cx),
            ProjectMenuItem::Reveal => {
                let key = key.to_string();
                self.dispatch(RailIntent::RevealProject { key }, cx)
            }
            ProjectMenuItem::CollapseOthers => self.collapse_others(key, cx),
            ProjectMenuItem::ExpandAll => self.expand_all(cx),
            ProjectMenuItem::Remove if active => {}
            ProjectMenuItem::Remove => self.remove_project(key, cx),
        }
    }

    /// Remove a project once its confirm says so, then forget its open state; the list
    /// refresh follows the backend's events.
    fn remove_project(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(host) = self.dialogs.clone() else {
            return;
        };
        let ask = dialog::confirm::confirm(&host, remove_confirm(key), cx);
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            if ask.await != Choice::Confirm {
                return;
            }
            let _ = this.update(cx, |v, cx| {
                v.dispatch(RailIntent::RemoveProject { key }, cx)
            });
        })
        .detach();
    }

    /// "New worktree…" (the ⊕ button or the project menu): its dialog opens in the
    /// project, after switching to it.
    pub fn new_worktree(&mut self, key: &str, cx: &mut Context<Self>) {
        self.lane_action(key, None, PendingAction::NewWorktree, cx);
    }

    /// Ask for a new worktree's name and create it in project `key` (the active one);
    /// its lane is selected once the worktrees read lists it.
    fn create_worktree(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(host) = self.dialogs.clone() else {
            return;
        };
        let ask = dialog::create_worktree::ask(&host, Arc::clone(&self.projects), key.clone(), cx);
        cx.spawn(async move |this, cx| {
            let Some(name) = ask.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let ch = v.store.select_when_listed(&key, &name);
                v.sync(ch, cx);
            });
        })
        .detach();
    }

    /// A lane's folder or shell button: works for any project, by registry key.
    pub fn open_lane(&mut self, key: &str, name: &str, target: OpenTarget, cx: &mut Context<Self>) {
        let intent = RailIntent::OpenLane {
            key: key.to_string(),
            name: name.to_string(),
            target,
        };
        self.dispatch(intent, cx);
    }

    /// A lane's diff button (`openLaneDiff`).
    pub fn open_diff(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        self.lane_action(key, Some(name), PendingAction::Diff, cx);
    }

    /// A lane's health glyph: Settings at its Health section.
    pub fn open_health(&mut self, cx: &mut Context<Self>) {
        self.open_settings(SettingsSection::Health, cx);
    }

    /// Ask the shell for the settings drawer at `section`.
    fn open_settings(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        cx.emit(RailEvent::OpenSettings(section));
    }

    /// A menu was just built: remember what it showed, and refresh provider availability
    /// for a worktree menu (`onWorktreeMenuOpen`).
    pub fn menu_opened(&mut self, menu: OpenedMenu, cx: &mut Context<Self>) {
        if matches!(menu, OpenedMenu::Worktree { .. }) {
            let read = self.controller.read(vec![Read::Providers]);
            cx.spawn(async move |this, cx| {
                let ups = read.await;
                let _ = this.update(cx, |v, cx| v.apply(ups, cx));
            })
            .detach();
        }
        self.last_menu = Some(menu);
    }

    // ── Number hints ─────────────────────────────────────────────────────────

    fn hint_action(&mut self, action: HintAction, cx: &mut Context<Self>) {
        let next = hint_reducer(self.hint, action);
        if next == self.hint {
            return;
        }
        self.hint = next;
        if next == HintState::Pending {
            self.hint_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HINT_DELAY).await;
                let _ = this.update(cx, |v, cx| v.hint_action(HintAction::TimerFired, cx));
            }));
        } else {
            self.hint_timer = None;
        }
        let ch = self.store.set_hints(next == HintState::Visible);
        self.sync(ch, cx);
        cx.notify();
    }

    pub fn modifiers_changed(&mut self, m: &Modifiers, cx: &mut Context<Self>) {
        let action = if hint_modifier(m) {
            HintAction::ModifierDown
        } else {
            HintAction::Release
        };
        self.hint_action(action, cx);
    }

    /// Ctrl+`n`: the active project's `n`th available lane.
    pub fn select_by_number(&mut self, n: usize, cx: &mut Context<Self>) {
        self.hint_action(HintAction::OtherKey, cx);
        if let Some((key, name)) = self.store.hint_lane(n) {
            self.select_lane(&key, &name, cx);
        }
    }

    // ── Dock ─────────────────────────────────────────────────────────────────

    /// The offline card: retry the status read.
    pub fn refresh_daemon(&mut self, cx: &mut Context<Self>) {
        let read = self.controller.read(vec![Read::Daemon]);
        cx.spawn(async move |this, cx| {
            let ups = read.await;
            let _ = this.update(cx, |v, cx| v.apply(ups, cx));
        })
        .detach();
    }

    /// A restart, after `ask`'s confirm when there is one (and the confirm needs the
    /// window's dialogs). The button reads "Restarting…" once confirmed, while the request
    /// runs and, after that, while recovery reports one.
    ///
    /// Answers whether the restart went through (`None` when none could start: nothing to
    /// restart, one already pending, or no dialogs to ask in).
    fn restart(
        &mut self,
        ask: Option<RestartCopy>,
        finish: bool,
        watch: bool,
        cx: &mut Context<Self>,
    ) -> Option<Task<bool>> {
        // Asking needs the window's dialogs.
        if ask.is_some() && self.dialogs.is_none() {
            return None;
        }
        if !self.store.ask_restart() {
            return None;
        }
        let ask = ask.and_then(|copy| {
            let host = self.dialogs.clone()?;
            Some(dialog::confirm::confirm(
                &host,
                ConfirmOptions::restart(copy),
                cx,
            ))
        });
        let controller = self.controller.clone();
        Some(cx.spawn(async move |this, cx| {
            let confirmed = match ask {
                Some(ask) => ask.await == Choice::Confirm,
                None => true,
            };
            let intent = RailIntent::RestartDaemon { finish };
            let go = this.update(cx, |v, cx| {
                if !confirmed {
                    v.store.drop_restart();
                    return false;
                }
                let begun = v.store.begin(&intent);
                if begun.run && watch {
                    v.watch_restart(cx);
                }
                v.sync(begun.changes, cx);
                begun.run
            });
            if !matches!(go, Ok(true)) {
                return false;
            }
            let settled = controller.run(intent).await;
            let ok = settled.done.error().is_none();
            let _ = this.update(cx, |v, cx| {
                // A refused restart reports nothing more to watch for.
                if !ok && watch && v.restart_watch.take().is_some() {
                    v.daemon_news(cx);
                }
                v.settled(settled, cx);
            });
            ok
        }))
    }

    /// The offline card's Restart button.
    pub fn restart_daemon(&mut self, cx: &mut Context<Self>) {
        let sessions = self.store.dock().session_count;
        if let Some(t) = self.restart(Some(RestartCopy::daemon(sessions)), false, false, cx) {
            t.detach();
        }
    }

    /// The settings drawer's Restart daemon: the same confirm as the offline card's, then the
    /// restart, watched until recovery says how it went (its toasts; `restart_watched`
    /// meanwhile).
    pub fn restart_watched_daemon(&mut self, cx: &mut Context<Self>) {
        let sessions = self.store.dock().session_count;
        if let Some(t) = self.restart(Some(RestartCopy::daemon(sessions)), false, true, cx) {
            t.detach();
        }
    }

    /// A watched restart is under way (the drawer's button reads `Restarting…`).
    pub fn restart_watched(&self) -> bool {
        self.restart_watch.is_some()
    }

    /// Start watching a confirmed restart: the pid and recovery `seq` it replaces, and the
    /// fallback timer.
    fn watch_restart(&mut self, cx: &mut Context<Self>) {
        let fallback = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTART_FALLBACK).await;
            let _ = this.update(cx, |v, cx| v.check_restart(Some(RESTART_FALLBACK), cx));
        });
        self.restart_watch = Some(RestartWatch {
            start_pid: self.store.daemon().and_then(|d| d.pid),
            start_seq: self.store.recovery().map_or(0, |r| r.seq),
            started: Instant::now(),
            _fallback: fallback,
        });
        self.daemon_news(cx);
    }

    /// How the watched restart went, from what the store holds now; once it is decided,
    /// toast it and stop watching. `elapsed` overrides the time since it was confirmed
    /// (the fallback timer's).
    fn check_restart(&mut self, elapsed: Option<Duration>, cx: &mut Context<Self>) {
        let Some(w) = &self.restart_watch else {
            return;
        };
        let healthy = DaemonRecovery::healthy();
        let recovery = self.store.recovery().unwrap_or(&healthy);
        let pid = self.store.daemon().and_then(|d| d.pid);
        let elapsed = elapsed.unwrap_or_else(|| w.started.elapsed());
        let outcome = restart_outcome(w.start_pid, w.start_seq, pid, recovery, elapsed);
        let Some(t) = restart_toast(&outcome) else {
            return;
        };
        self.restart_watch = None;
        toast::show(cx, t);
        self.daemon_news(cx);
    }

    /// Tell the drawer's Daemon section when its inputs changed.
    fn daemon_news(&mut self, cx: &mut Context<Self>) {
        let (daemon, watched) = (self.store.daemon(), self.restart_watch.is_some());
        if daemon == self.last_daemon.0.as_ref() && watched == self.last_daemon.1 {
            return;
        }
        self.last_daemon = (daemon.cloned(), watched);
        cx.emit(RailEvent::Daemon);
    }

    /// Tell the stage when the recovery snapshot changed.
    fn recovery_news(&mut self, cx: &mut Context<Self>) {
        if self.store.recovery() == self.last_recovery.as_ref() {
            return;
        }
        self.last_recovery = self.store.recovery().cloned();
        cx.emit(RailEvent::Recovery);
    }

    /// A restart with no confirm (the settings drawer's restart prompt, which is its own
    /// question): whether it went through, or `None` when none could start.
    pub fn restart_now(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        self.restart(None, false, false, cx)
    }

    /// "Restart to finish" (the deps line and the settings drawer's herdr row): restart
    /// herdr onto the new binary, asking first only when sessions are running. Whether it
    /// went through, or `None` when none could start.
    pub fn restart_to_finish(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        // With nothing running there is nothing to interrupt: no confirm.
        let sessions = self.store.dock().session_count;
        let ask = (sessions > 0).then(|| RestartCopy::to_finish(sessions));
        self.restart(ask, true, false, cx)
    }

    /// The deps line's button: "Restart to finish" restarts here; the others go to the
    /// shell's deps controller.
    fn deps_action(&mut self, kind: CardActionKind, cx: &mut Context<Self>) {
        if kind == CardActionKind::RestartToFinish {
            if let Some(t) = self.restart_to_finish(cx) {
                t.detach();
            }
            return;
        }
        cx.emit(RailEvent::DepsAction(kind));
    }

    /// Whether the perf overlay is open (the perf button reads pressed).
    #[cfg(test)]
    pub fn perf_open(&self) -> bool {
        self.perf_open
    }

    /// The shell tells the rail whether the perf overlay is open; only the dock
    /// re-renders.
    pub fn set_perf_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.perf_open != open {
            self.perf_open = open;
            self.dock.update(cx, |d, cx| d.set_perf_open(open, cx));
        }
    }

    fn footer(&mut self, button: FooterButton, cx: &mut Context<Self>) {
        match button {
            FooterButton::Settings => self.open_settings(SettingsSection::General, cx),
            // The overlays are the shell's; with the rail as the root, nobody listens.
            FooterButton::Perf => cx.emit(RailEvent::TogglePerf),
            FooterButton::Shortcuts => cx.emit(RailEvent::OpenHelp),
        }
    }

    /// The + button: the add-project dialog.
    pub fn add_project(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.dialogs.clone() {
            dialog::add_project::open(&host, Arc::clone(&self.projects), cx);
        }
    }
}

/// The confirm before a Claude to Codex transfer: the transcript it would import (its
/// file, when it was written and the first line the user typed), on an urgent button,
/// since the import can't be undone (React's copy, without its mid-turn note).
pub(crate) fn transfer_confirm(worktree: &str, p: &TransferPreview) -> ConfirmOptions {
    ConfirmOptions::new(
        format!("Transfer {worktree} to Codex?"),
        format!(
            "Codex will import this Claude session and it cannot be undone:\n\u{2022} {} \
             (modified {})\n\u{201c}{}\u{201d}\n\nIf this isn't the session you expect, cancel \
             and check the worktree first.",
            p.filename, p.mtime, p.first_user_line
        ),
        "Transfer to Codex",
    )
    .danger()
}

/// The project menu's "Remove project…" confirm (`Rail.tsx`).
/// The confirm before a session kill: React's copy, with an urgent confirm button.
pub(crate) fn kill_confirm(kill: SessionKill) -> ConfirmOptions {
    let c = kill.copy();
    ConfirmOptions::new(c.title, c.message, c.confirm_label).danger()
}

pub fn remove_confirm(key: &str) -> ConfirmOptions {
    ConfirmOptions::new(
        format!("Remove {key}?"),
        "It is removed from Keitora's registry only. Files on disk are not touched.",
        "Remove",
    )
    .danger()
}

macro_rules! on_select_lane {
    ($el:expr, $cx:expr, $($action:ident => $n:expr),* $(,)?) => {
        $el$(.on_action($cx.listener(|this, _: &$action, _, cx| {
            if this.hosted {
                cx.propagate();
            } else {
                this.select_by_number($n, cx);
            }
        })))*
    };
}

impl Render for RailView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::counters::rail_rendered();
        crate::startup_phases::stamp_first_root_render();
        let t = RailTheme::of(cx);
        // A drag released outside the window, or ended by the platform, is put back.
        // A keyboard drag ends once its grip loses the keyboard (a click elsewhere in the
        // window); a focus change redraws the window, so this sees it.
        if let Some(key) = self
            .store
            .drag()
            .filter(|d| d.keyboard)
            .map(|d| d.key.clone())
        {
            let held = self
                .groups
                .get(&key)
                .is_some_and(|g| g.read(cx).grip_focus().is_focused(window));
            if !held {
                cx.defer_in(window, |this, window, cx| {
                    this.key_reorder(KeyReorder::Cancel, window, cx);
                });
            }
        }
        // A pointer drag of ours with no GPUI drag behind it ended outside; a keyboard
        // drag never has one.
        cancel_orphan_drag(
            self,
            window,
            cx,
            |v| v.store.drag().is_some_and(|d| !d.keyboard),
            Self::cancel_drag,
        );
        self.clamp_scroll();
        self.pin_headers(cx);
        // Uncached only when a reused view would drop its nodes (`crate::a11y::uncached`).
        let a11y = crate::a11y::uncached(window, cx);
        let groups: Vec<_> = self
            .store
            .props()
            .iter()
            .filter_map(|p| {
                let view = self.groups.get(&p.group.key)?.clone();
                Some(crate::a11y::cached_view(
                    view,
                    StyleRefinement::default()
                        .w_full()
                        .flex_none()
                        .h(px(p.height)),
                    a11y,
                ))
            })
            .collect();
        // Before the first load, and with no projects at all, the list says so.
        let empty = groups.is_empty().then(|| {
            div()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(11.5))
                .text_color(hsla(t.tx3))
                .child(if self.loaded {
                    "No projects"
                } else {
                    "Loading…"
                })
        });
        let hints = self.hint == HintState::Visible;
        let line = self.store.drop_line().map(|top| drop_line(top, t));
        if a11y && !self.a11y_was_active {
            self.store.clear_announcement();
        }
        self.a11y_was_active = a11y;
        // The reorder announcements (`RailProjects.tsx`'s dnd-kit live region): one polite
        // live node, named by the latest message, out of sight. The rail root is never
        // cached, so the node is in every frame's tree.
        let announcer = self.store.announcement().map(|m| {
            div()
                .id(ids::RAIL_ANNOUNCER)
                .role(Role::Status)
                .aria_label(m.clone())
                .a11y_live()
                .test_support()
                .absolute()
                .size_0()
                .overflow_hidden()
        });
        let rail = cx.weak_entity();
        let list = div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(self.store.metrics().group_gap))
            // The cards' bounds as laid out this frame: what the drag tracks against.
            .on_children_prepainted(move |bounds, _, cx| {
                let _ = rail.update(cx, |r, _| {
                    let n = r.store.props().len().min(bounds.len());
                    r.record_layout(&bounds[..n]);
                });
            })
            .children(groups)
            .children(empty)
            .children(line);

        let root = div()
            .id(ids::RAIL)
            .role(Role::Navigation)
            .aria_label("Projects")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, cx| {
                this.modifiers_changed(&e.modifiers, cx)
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.store.drag().is_some() {
                    cx.stop_propagation();
                    this.cancel_drag(window, cx);
                    return;
                }
                this.hint_action(HintAction::OtherKey, cx)
            }))
            // Dropped anywhere in the rail: land where the line is.
            .on_drop(cx.listener(|this, _: &GroupDrag, window, cx| {
                this.drop_drag(f32::from(window.mouse_position().y), cx)
            }));
        on_select_lane!(root, cx,
            SelectLane1 => 1, SelectLane2 => 2, SelectLane3 => 3,
            SelectLane4 => 4, SelectLane5 => 5, SelectLane6 => 6,
            SelectLane7 => 7, SelectLane8 => 8, SelectLane9 => 9,
        )
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .bg(hsla(t.bg1))
        .border_r_1()
        .border_color(hsla(t.line))
        .p(px(10.))
        .font_family(UI_FONT)
        .text_size(px(13.))
        .text_color(hsla(t.tx1))
        .child(top_row(t, hints, &self.add_focus, cx))
        .child(
            div()
                .id(ids::RAIL_LIST)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                // A wheel takes the scroll back from a reveal in progress.
                .on_scroll(cx.listener(|this, _: &ScrollEvent, _, _| {
                    this.reveal = None;
                }))
                // The one drag listener: every pointer move of a group drag, wherever
                // the pointer is.
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<GroupDrag>, _, cx| {
                    this.drag_move(f32::from(e.event.position.y), cx)
                }))
                // The padding keeps a line above the first or below the last card
                // inside the scroll area's clip.
                .child(div().py(px(crate::store::LIST_PAD)).child(list)),
        )
        .child(
            // The dock bleeds past the rail's padding to its edges.
            div()
                .flex_none()
                .mt(px(8.))
                .mx(px(-10.))
                .mb(px(-10.))
                .child(RailDock::element(&self.dock, a11y, cx)),
        )
        .children(announcer)
        .children(self.toasts.clone())
        .test_support()
    }
}

/// Where a dragged group will land (`.rail-drop-line`), centred `top` px below the
/// list's top.
fn drop_line(top: f32, t: &RailTheme) -> impl IntoElement {
    drop_line_bar(t)
        .id(ids::DROP_LINE)
        .left(px(4.))
        .right(px(4.))
        .top(px(top - 1.))
        .test_support()
}

/// The drop line's bar: 2px of accent with a soft glow and round end caps, positioned
/// absolutely by the caller.
pub fn drop_line_bar(t: &RailTheme) -> Div {
    let cap = |left: bool| {
        let d = div()
            .absolute()
            .top(px(-2.))
            .size(px(6.))
            .rounded_full()
            .bg(hsla(t.accent));
        if left {
            d.left(px(-3.))
        } else {
            d.right(px(-3.))
        }
    };
    div()
        .absolute()
        .h(px(2.))
        .rounded(px(1.))
        .bg(hsla(t.accent))
        .shadow(vec![BoxShadow {
            color: hsla(mix(t.accent, 55.0, TRANSPARENT)),
            offset: point(px(0.), px(0.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        }])
        .child(cap(true))
        .child(cap(false))
}

/// The shortcut modifier's label in the hint (`modKeyLabel`).
fn mod_key_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    }
}

/// "PROJECTS", the project-cycle hint while Ctrl is held, and the add button.
fn top_row(
    t: &RailTheme,
    hints: bool,
    add: &FocusHandle,
    cx: &mut Context<RailView>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .pr(px(4.))
        .child(
            div()
                .pt(px(6.))
                .px(px(8.))
                .pb(px(8.))
                .text_size(px(10.5))
                .font_weight(FontWeight(650.))
                .text_color(hsla(t.tx3))
                // `text-transform: uppercase`; the 1px letter-spacing has no GPUI style.
                .child("PROJECTS"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(hints, |d| {
                    d.child(
                        div()
                            .text_size(px(10.))
                            .text_color(hsla(t.tx3))
                            .child(format!("{} ← →", mod_key_label())),
                    )
                })
                .child(crate::a11y::tab_stop(
                    div()
                        .id(ids::ADD_PROJECT)
                        .role(Role::Button)
                        .aria_label("Add project")
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(16.))
                        .line_height(px(16.))
                        .text_color(hsla(t.tx3))
                        .cursor_pointer()
                        .hover(|s| s.bg(hsla(t.bg3)).text_color(hsla(t.tx1)))
                        .tooltip(|w, cx| Tooltip::new("Add project").build(w, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.add_project(cx)))
                        .child("+")
                        .test_support(),
                    add,
                    hsla(t.accent_text),
                )),
        )
}

fn status_dot(color: Rgba, glowing: bool) -> Div {
    div()
        .flex_none()
        .size(px(8.))
        .rounded_full()
        .bg(hsla(color))
        .when(glowing, |d| {
            d.shadow(vec![BoxShadow {
                color: hsla(color),
                offset: gpui_kit::point(px(0.), px(0.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
        })
}

/// The dock's outlined button (`.rail-daemon-restart`).
fn dock_button(label: &str, enabled: bool, t: &RailTheme) -> Div {
    div()
        .flex_none()
        .mx(px(2.))
        .mb(px(4.))
        .px(px(10.))
        .py(px(2.))
        .rounded(px(6.))
        .border_1()
        .border_color(hsla(t.busy))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(t.tx1))
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.6))
        .child(label.to_string())
}

/// The deps line (`DepsRailLine`): its text when asked or when it matters, and its button.
fn deps_line(
    model: &CardModel,
    with_text: bool,
    can_restart: bool,
    t: &RailTheme,
    rail: &WeakEntity<RailView>,
) -> Div {
    let color = match model.tone {
        CardTone::Info => t.tx3,
        CardTone::Warn => t.busy,
        CardTone::Error => t.urgent,
    };
    let show_text = with_text
        || model.busy
        || (model.tone == CardTone::Error
            && model
                .action
                .as_ref()
                .is_none_or(|a| a.kind != CardActionKind::Install));
    let button = model.action.as_ref().map(|a| {
        let kind = a.kind;
        // "Restart to finish" waits out a restart the same way the offline card does.
        let blocked = kind == CardActionKind::RestartToFinish && !can_restart;
        let label = if blocked {
            "Restarting…"
        } else {
            a.label.as_str()
        };
        div()
            .id(ids::DEPS_ACTION)
            .when(!blocked, |d| {
                d.on_click(on_rail(rail, move |r, cx| r.deps_action(kind, cx)))
            })
            .child(dock_button(label, !blocked, t))
            .test_support()
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(4.))
        .px(px(6.))
        .pb(px(2.))
        .text_size(px(11.))
        .when(show_text, |d| {
            d.child(
                div()
                    .w_full()
                    .text_color(hsla(color))
                    .child(model.text.clone()),
            )
        })
        .children(button)
}

fn metric(label: &str, value: &str, t: &RailTheme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(10.))
                .text_color(hsla(t.tx3))
                .child(label.to_string()),
        )
        .child(
            div()
                .min_w(px(24.))
                .text_color(hsla(t.tx2))
                .child(value.to_string()),
        )
}

/// The daemon readout: the info card, the pending dot, or the offline card.
fn daemon(
    model: &DockModel,
    t: &RailTheme,
    rail: &WeakEntity<RailView>,
    focus: &DockFocus,
) -> Option<Div> {
    Some(match &model.daemon {
        DaemonView::Hidden => return None,
        DaemonView::Pending { .. } => div().px(px(4.)).child(
            div()
                .id(ids::DAEMON_PENDING)
                .flex()
                .items_center()
                .py(px(4.))
                .px(px(2.))
                .child(status_dot(t.idle, false).opacity(0.4))
                .test_support(),
        ),
        DaemonView::Card {
            version,
            uptime,
            cpu,
            mem,
            count,
        } => {
            let name = match version {
                Some(v) => format!("herdr {v}"),
                None => "herdr".to_string(),
            };
            let row = || {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .min_w_0()
                    .h(px(14.3))
            };
            div()
                .flex()
                .flex_col()
                .px(px(4.))
                .child(
                    div()
                        .id(ids::DAEMON_CARD)
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .py(px(6.))
                        .px(px(2.))
                        .text_size(px(11.))
                        .line_height(px(14.3))
                        .text_color(hsla(t.tx2))
                        .child(
                            row()
                                .child(status_dot(t.idle, true))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(hsla(t.tx1))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(hsla(t.tx3))
                                        .child(format!("up {uptime}")),
                                ),
                        )
                        .child(
                            row()
                                .gap(px(10.))
                                .child(metric("CPU", cpu, t))
                                .child(metric("MEM", mem, t))
                                .child(
                                    div()
                                        .flex_none()
                                        .ml_auto()
                                        .text_color(hsla(t.tx3))
                                        .child(format!("{count} sess")),
                                ),
                        )
                        .test_support(),
                )
                .when_some(model.deps.as_ref(), |d, m| {
                    d.child(deps_line(m, true, model.can_restart, t, rail))
                })
        }
        DaemonView::Offline { reason, restart } => {
            let label = reason.clone().unwrap_or_else(|| "Daemon offline".into());
            let title: SharedString = reason
                .clone()
                .unwrap_or_else(|| "Daemon offline — click to retry".into())
                .into();
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(4.))
                .child(crate::a11y::tab_stop(
                    div()
                        .id(ids::DAEMON_OFFLINE)
                        .role(Role::Button)
                        .aria_label(title.clone())
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .py(px(6.))
                        .px(px(2.))
                        .text_size(px(11.))
                        .cursor_pointer()
                        .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
                        .on_click(on_rail(rail, |r, cx| r.refresh_daemon(cx)))
                        .child(status_dot(t.offline, false))
                        .child(div().min_w_0().text_color(hsla(t.busy)).child(label))
                        .test_support(),
                    &focus.offline,
                    hsla(t.accent_text),
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .when_some(model.deps.as_ref(), |d, m| {
                            d.child(deps_line(m, false, model.can_restart, t, rail))
                        })
                        .when_some(*restart, |d, enabled| {
                            let name = if enabled { "Restart" } else { "Restarting…" };
                            d.child(crate::a11y::tab_stop(
                                div()
                                    .id(ids::DAEMON_RESTART)
                                    .role(Role::Button)
                                    .aria_label(name)
                                    .rounded(px(6.))
                                    .when(enabled, |d| {
                                        d.on_click(on_rail(rail, |r, cx| r.restart_daemon(cx)))
                                    })
                                    .child(dock_button(name, enabled, t))
                                    .a11y_disabled(!enabled)
                                    .test_support(),
                                &focus.restart,
                                hsla(t.accent_text),
                            ))
                        }),
                )
        }
    })
}

/// A footer button's label and icon colour: `accent-text` while pressed, else `tx-3`.
fn footer_tone(pressed: bool, t: &RailTheme) -> Hsla {
    hsla(if pressed { t.accent_text } else { t.tx3 })
}

impl FooterButton {
    /// The button's id, Lucide icon, label and tooltip.
    fn spec(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            FooterButton::Settings => (ids::FOOTER_SETTINGS, "settings", "settings", "Settings"),
            FooterButton::Perf => (
                ids::FOOTER_PERF,
                "activity",
                "perf",
                if cfg!(target_os = "macos") {
                    "Performance (⌘+Shift+P)"
                } else {
                    "Performance (Ctrl+Shift+P)"
                },
            ),
            FooterButton::Shortcuts => (
                ids::FOOTER_SHORTCUTS,
                "circle-question-mark",
                "shortcuts",
                "Keyboard shortcuts (?)",
            ),
        }
    }
}

fn footer_button(
    button: FooterButton,
    pressed: bool,
    t: &RailTheme,
    rail: &WeakEntity<RailView>,
    focus: &FocusHandle,
) -> impl IntoElement {
    let (id, icon_name, label, tooltip) = button.spec();
    let tone = footer_tone(pressed, t);
    // Named by its text, described by its tooltip (React's `title`); perf says pressed.
    let e = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_description(tooltip)
        .when(button == FooterButton::Perf, |d| {
            d.aria_toggled(crate::a11y::toggled(pressed))
        })
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap(px(7.))
        .pt(px(9.))
        .px(px(6.))
        .pb(px(2.))
        .text_size(px(12.))
        .text_color(tone)
        .cursor_pointer()
        .hover(|s| s.text_color(hsla(t.tx1)))
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .on_click(on_rail(rail, move |r, cx| r.footer(button, cx)))
        .child(svg().path(icon(icon_name)).size(px(14.)).text_color(tone))
        .child(label)
        .test_support();
    crate::a11y::tab_stop(e, focus, hsla(t.accent_text))
}

/// The pinned dock: the daemon readout, then settings / perf / shortcuts.
fn dock(
    model: &DockModel,
    perf_open: bool,
    t: &RailTheme,
    rail: &WeakEntity<RailView>,
    focus: &DockFocus,
) -> impl IntoElement {
    div()
        .id(ids::RAIL_DOCK)
        .flex()
        .flex_col()
        .flex_none()
        .pt(px(8.))
        .px(px(10.))
        .pb(px(10.))
        .border_t_1()
        .border_color(hsla(t.line))
        .bg(hsla(t.bg0))
        .children(daemon(model, t, rail, focus))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(footer_button(
                    FooterButton::Settings,
                    false,
                    t,
                    rail,
                    &focus.settings,
                ))
                .child(footer_button(
                    FooterButton::Perf,
                    perf_open,
                    t,
                    rail,
                    &focus.perf,
                ))
                .child(footer_button(
                    FooterButton::Shortcuts,
                    false,
                    t,
                    rail,
                    &focus.shortcuts,
                )),
        )
        .test_support()
}

// ── Dock view ────────────────────────────────────────────────────────────────

/// The pinned dock as its own view, drawn cached by the rail's root: a dock change (the
/// daemon's stats, every tick) re-renders the dock and no group, and a group change
/// reuses the dock.
///
/// A cached view is laid out at a given size, not measured from its contents, so the
/// dock draws uncached once for each shape of its model and records its height; from
/// then on it is drawn cached at that height. A height that still moves (the rail's
/// width changed) is re-measured and corrected on the next frame.
/// The dock's buttons' focus: keyboard stops (React's `<button>`s).
struct DockFocus {
    settings: FocusHandle,
    perf: FocusHandle,
    shortcuts: FocusHandle,
    offline: FocusHandle,
    restart: FocusHandle,
}

impl DockFocus {
    /// The dock's stops by name: the one table both directions read.
    fn stops(&self) -> [(DockStop, &FocusHandle); 5] {
        [
            (DockStop::Settings, &self.settings),
            (DockStop::Perf, &self.perf),
            (DockStop::Shortcuts, &self.shortcuts),
            (DockStop::Offline, &self.offline),
            (DockStop::Restart, &self.restart),
        ]
    }
}

pub struct RailDock {
    model: DockModel,
    focus: DockFocus,
    /// Whether the perf overlay is open (the perf button reads pressed).
    perf_open: bool,
    rail: WeakEntity<RailView>,
    /// The laid-out height for the model's shape; `None` until measured.
    height: Option<f32>,
    /// How many times the dock has rendered.
    #[cfg(test)]
    renders: u64,
}

/// A dock button's click: it acts on the rail. (Not a dock listener: the rail's
/// handlers update the dock, which must not be borrowed then.)
fn on_rail(
    rail: &WeakEntity<RailView>,
    f: impl Fn(&mut RailView, &mut Context<RailView>) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let rail = rail.clone();
    move |_, _, cx| {
        let _ = rail.update(cx, |r, cx| f(r, cx));
    }
}

/// What sizes the dock: its model without the daemon card's readings, which are each one
/// line whatever they say.
fn dock_shape(m: &DockModel) -> DockModel {
    let mut s = m.clone();
    if let DaemonView::Card {
        version,
        uptime,
        cpu,
        mem,
        count,
    } = &mut s.daemon
    {
        *version = None;
        uptime.clear();
        cpu.clear();
        mem.clear();
        *count = 0;
    }
    s.session_count = 0;
    s
}

/// What a dock height measured in a draw means for the dock's cached layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Measured {
    /// Within half a pixel of the cached height: nothing to do.
    Keep,
    /// The first measurement of this shape: cache it from the next render on.
    Record,
    /// Drawn cached at another height: lay the dock out again.
    Relayout,
}

/// Sub-pixel layout jitter is not a new height.
const DOCK_HEIGHT_SLACK: f32 = 0.5;

fn measured(cached: Option<f32>, h: f32) -> Measured {
    match cached {
        None => Measured::Record,
        Some(c) if (c - h).abs() < DOCK_HEIGHT_SLACK => Measured::Keep,
        Some(_) => Measured::Relayout,
    }
}

impl RailDock {
    fn new(model: DockModel, rail: WeakEntity<RailView>, cx: &mut App) -> Self {
        let stop = || cx.focus_handle().tab_stop(true);
        RailDock {
            focus: DockFocus {
                settings: stop(),
                perf: stop(),
                shortcuts: stop(),
                offline: stop(),
                restart: stop(),
            },
            model,
            perf_open: false,
            rail,
            height: None,
            #[cfg(test)]
            renders: 0,
        }
    }

    /// A new model from the store: re-renders the dock alone. A new shape is measured
    /// again.
    fn set_model(&mut self, model: DockModel, cx: &mut Context<Self>) {
        if dock_shape(&model) != dock_shape(&self.model) {
            self.height = None;
        }
        self.model = model;
        cx.notify();
    }

    /// The perf button's pressed look; re-renders the dock alone on a change.
    fn set_perf_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.perf_open != open {
            self.perf_open = open;
            cx.notify();
        }
    }

    /// The dock in the rail's layout: cached at its measured height (unless `a11y`), else
    /// uncached.
    fn element(dock: &Entity<Self>, a11y: bool, cx: &App) -> gpui_kit::AnyElement {
        match dock.read(cx).height {
            Some(h) => crate::a11y::cached_view(
                dock.clone(),
                StyleRefinement::default().w_full().h(px(h)),
                a11y,
            ),
            None => dock.clone().into_any_element(),
        }
    }

    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    #[cfg(test)]
    pub fn height(&self) -> Option<f32> {
        self.height
    }
}

impl Render for RailDock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = RailTheme::of(cx);
        let this = cx.weak_entity();
        div()
            .w_full()
            .on_children_prepainted(move |bounds, _, cx| {
                let Some(b) = bounds.first() else { return };
                let h = f32::from(b.size.height);
                let _ = this.update(cx, |d, cx| match measured(d.height, h) {
                    Measured::Keep => {}
                    Measured::Record => d.height = Some(h),
                    // Drawn cached at another height: lay it out again. A notify inside
                    // the draw schedules no frame, so it waits until the draw is done.
                    Measured::Relayout => {
                        d.height = Some(h);
                        let dock = cx.entity();
                        cx.defer(move |cx| dock.update(cx, |_, cx| cx.notify()));
                    }
                });
            })
            .child(dock(
                &self.model,
                self.perf_open,
                t,
                &self.rail,
                &self.focus,
            ))
    }
}

#[cfg(test)]
mod tests;

/// Tell the pane overlay store how a session launch went: one started (or was terminated)
/// forgets its last failed launch; a failed one keeps it for the pane's spawn-failed screen.
fn apply_launch(effect: LaunchEffect, cx: &mut gpui_kit::App) {
    let Some(store) = crate::pane_overlay_store::store_opt(cx) else {
        return;
    };
    match effect {
        LaunchEffect::Clear { key } => store.update(cx, |s, cx| s.launch_started(&key, cx)),
        LaunchEffect::Failed {
            key,
            cli,
            message,
            fresh,
        } => {
            let f = LaunchFailure::new(cli, message, false, fresh);
            store.update(cx, |s, cx| s.launch_failed(&key, f, cx));
        }
    }
}
