//! The App model: the one entity holding the app's shared state. It owns the plain
//! [`RailStore`], the [`RailController`] that runs the rail's intents, the backend's event
//! pump and the activity poll, the window's dialog host and the settings drawer's restart
//! watch. Views subscribe to it and act on it; none reaches the store through another view.
//!
//! After every fold it emits one [`ModelEvent::Changed`] carrying the [`Changes`] (which
//! groups' props moved) and the [`Slices`] (which parts of the store moved, each reported
//! only on a real change). It never notifies its observers for a fold: each view notifies
//! itself for the slices it shows. Attention news and the navigation outcomes of its
//! intents (a lane selected, a diff to open) are their own events.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::StreamExt;
#[cfg(any(test, feature = "perf", feature = "screenshot"))]
use gpui_kit::Entity;
use gpui_kit::{App, Context, Task, WeakEntity, Window};
use keitora_surfaces::transfer::{TransferMode, TransferPreview};
use keitora_surfaces::{CliKind, DaemonRecovery, Event, Keitora, Projects, ACTIVITY_POLL};

use crate::banners::recovery::{restart_outcome, RestartOutcome, RESTART_FALLBACK};
use crate::board::lane_state::PendingAction;
use crate::dialog;
use crate::dialog::confirm::{Choice, ConfirmOptions};
use crate::dialog::copy::{RestartCopy, SessionKill};
use crate::focus::launch_failure::LaunchFailure;
use crate::rail::drive_badge::DriveMenuItem;
use crate::rail::expand::{collapse_others, expand_all, toggle};
use crate::rail::{OpenTarget, RailOptions};
use crate::rail_controller::{Done, RailController, RailIntent, Settled};
use crate::state_file::StateFile;
use crate::store::intents::LaunchEffect;
use crate::store::{
    first_batch_reads, route_event, AttentionNews, Changes, LaneRoute, RailStore, Read,
    ReadyAction, Slices, Update,
};
use crate::toast::{self, Toast};

/// What the user is looking at: the board, one terminal (Focus) or the grid of them. The
/// view switch offers them in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Board = 0,
    Focus = 1,
    Grid = 2,
}

/// Every view, in the switch's order (each at its [`View::index`]).
pub const VIEWS: [View; 3] = [View::Board, View::Focus, View::Grid];

impl View {
    /// Its place in [`VIEWS`].
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            View::Board => "Board",
            View::Focus => "Focus",
            View::Grid => "Grid",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            View::Board => "board",
            View::Focus => "focus",
            View::Grid => "grid",
        }
    }
}

/// What the App model tells the views that follow it.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelEvent {
    /// A fold landed: the groups whose props changed, and the store's slices that did.
    Changed { changes: Changes, slices: Slices },
    /// Worktrees newly need input (drained once, so it is its own event).
    Attention(Vec<AttentionNews>),
    /// A lane was selected (a click, a jump or a created worktree's lane) in project `key`:
    /// its view is Focus. It goes before the selection's own `Changed`.
    LaneSelected { key: String },
    /// A lane's diff, once its project is the active, ready one: open the diff view for
    /// `worktree` of project `key` (registry key).
    OpenDiff { key: String, worktree: String },
}

impl gpui_kit::EventEmitter<ModelEvent> for AppModel {}

/// The activity reads: at most one in flight, plus whether another was asked for while it
/// ran.
#[derive(Default)]
struct ActivityRead {
    running: bool,
    again: bool,
}

/// Which restart the model runs ([`AppModel::restart`]).
#[derive(Clone, Copy, Debug)]
enum Restart {
    /// The daemon restart's confirm, then the restart; `watch`ed until recovery reports how
    /// it went.
    Daemon { watch: bool },
    /// No confirm: the caller asked its own question.
    Now,
    /// Herdr onto the new binary ("Restart to finish"), asking first only when sessions run.
    ToFinish,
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

pub struct AppModel {
    store: RailStore,
    /// Handed to the dialogs that call the registry themselves (add project, new worktree).
    projects: Arc<dyn Projects>,
    /// Runs the intents; the store folds their results.
    controller: RailController,
    /// Where the open groups persist.
    state: StateFile,
    /// The initial load has been applied.
    loaded: bool,
    /// An activity read has been applied (or the first one failed): lane rows that come
    /// from activity (stage, branch, build) are in place.
    activity_applied: bool,
    /// The activity read in flight, if any, and whether another was asked for meanwhile.
    activity_read: ActivityRead,
    /// The window's dialogs; without one (a screenshot), nothing that asks first runs.
    dialogs: Option<dialog::Host>,
    /// The settings drawer's restart, from its confirm until recovery says how it went.
    restart_watch: Option<RestartWatch>,
    /// Whether a restart watch was running when the slices were last reported: its start
    /// and end are the daemon slice's news.
    watch_reported: bool,
    _tasks: Vec<Task<()>>,
}

impl AppModel {
    /// The model over `keitora`, starting from `store` (see `RailOptions::store`): it reads
    /// the first batch, then follows the backend's events, and polls activity when `opts`
    /// asks.
    pub fn new(
        keitora: Keitora,
        store: RailStore,
        opts: &RailOptions,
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
            if this.update(cx, |m, cx| m.apply(ups, cx)).is_err() {
                return;
            }
            let active = this
                .read_with(cx, |m, _| m.store.active_resolved().map(str::to_string))
                .ok()
                .flatten();
            if let Some(project) = active {
                let ups = c.read(vec![Read::Drives(project)]).await;
                let _ = this.update(cx, |m, cx| m.apply(ups, cx));
            }
            // Observers (`when_loaded`) see this notification. The activity follow-up runs
            // as its own task so the event loop below keeps going while it is answered.
            let _ = this.update(cx, |m, cx| {
                m.loaded = true;
                keitora_probe_counters::stamps::stamp("first_rail_apply");
                cx.notify();
                m.read_activity(cx);
            });
            while let Some(ev) = events.next().await {
                // An activity re-read is a whole-home compute: it runs off this loop and is
                // coalesced, so a burst of announcements never holds up the other events.
                if matches!(ev, Event::ActivityChanged) {
                    if this.update(cx, |m, cx| m.read_activity(cx)).is_err() {
                        break;
                    }
                    continue;
                }
                let (mut ups, reads) = route_event(ev);
                ups.extend(c.read(reads).await);
                if this.update(cx, |m, cx| m.apply(ups, cx)).is_err() {
                    break;
                }
            }
        }));
        if opts.poll {
            tasks.push(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(ACTIVITY_POLL).await;
                if this.update(cx, |m, cx| m.read_activity(cx)).is_err() {
                    break;
                }
            }));
        }
        AppModel {
            store,
            projects,
            controller,
            state: opts.state.clone(),
            loaded: false,
            activity_applied: false,
            activity_read: ActivityRead::default(),
            dialogs: None,
            restart_watch: None,
            watch_reported: false,
            _tasks: tasks,
        }
    }

    /// The plain store the model holds.
    pub fn store(&self) -> &RailStore {
        &self.store
    }

    /// The store, for a view's own UI state in it (layout, drag, pins, hints); the view
    /// passes the [`Changes`] it gets back to [`Self::sync`].
    pub fn store_mut(&mut self) -> &mut RailStore {
        &mut self.store
    }

    /// Change the store with `f` and pass on what changed.
    pub fn fold(&mut self, f: impl FnOnce(&mut RailStore) -> Changes, cx: &mut Context<Self>) {
        let ch = f(&mut self.store);
        self.sync(ch, cx);
    }

    /// Whether the initial load has been applied.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Pass on what a fold changed: its attention news, a created worktree's lane
    /// selected, then one `Changed` with the slices that really changed. The open groups
    /// are saved when they changed, and a watched restart is checked.
    pub fn sync(&mut self, ch: Changes, cx: &mut Context<Self>) {
        let news = self.store.take_attention_news();
        if !news.is_empty() {
            cx.emit(ModelEvent::Attention(news));
        }
        if ch.save_expanded {
            if let Err(e) = self.state.save(&self.store.ui.stored) {
                eprintln!("keitora-app: could not save the rail state: {e}");
            }
        }
        // A created worktree's lane was selected: show it, as a click on it would.
        if self.store.take_landed_select() {
            if let Some(key) = self.store.active_key() {
                cx.emit(ModelEvent::LaneSelected { key });
            }
        }
        self.check_restart(None, cx);
        let mut slices = self.store.take_slices();
        let watched = self.restart_watch.is_some();
        if watched != self.watch_reported {
            self.watch_reported = watched;
            slices.daemon = true;
        }
        if ch.is_empty() && !slices.any() {
            return;
        }
        cx.emit(ModelEvent::Changed {
            changes: ch,
            slices,
        });
    }

    /// Re-read which providers are available (a worktree menu opened).
    pub fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        self.read(vec![Read::Providers], cx, |_, _| {});
    }

    /// Read `reads` in a task of their own, apply what they answer, then run `then`.
    fn read(
        &mut self,
        reads: Vec<Read>,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let read = self.controller.read(reads);
        cx.spawn(async move |this, cx| {
            let ups = read.await;
            let _ = this.update(cx, |m, cx| {
                m.apply(ups, cx);
                then(m, cx);
            });
        })
        .detach();
    }

    /// Run a project menu's reveal.
    pub fn reveal_project(&mut self, key: &str, cx: &mut Context<Self>) {
        let key = key.to_string();
        self.dispatch(RailIntent::RevealProject { key }, cx)
    }

    /// Run `f` once the initial load has been applied (now, if it has).
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn when_loaded(model: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
        Self::once(model, cx, |m| m.loaded, f);
    }

    /// Run `f` once the initial load and the first activity answer have both been applied
    /// (now, if they have): the lanes' activity rows, and so their heights, are in place.
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn when_settled(model: &Entity<Self>, cx: &mut App, f: impl FnOnce(&mut App) + 'static) {
        Self::once(model, cx, |m| m.loaded && m.activity_applied, f);
    }

    /// Run `f` the first time `ready` holds for the model (now, if it does).
    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    fn once(
        model: &Entity<Self>,
        cx: &mut App,
        ready: fn(&Self) -> bool,
        f: impl FnOnce(&mut App) + 'static,
    ) {
        if ready(model.read(cx)) {
            f(cx);
            return;
        }
        // The observation ends itself after its one call.
        type Slot = std::rc::Rc<std::cell::RefCell<Option<gpui_kit::Subscription>>>;
        let slot = Slot::default();
        let held = Slot::clone(&slot);
        let mut f = Some(f);
        let sub = cx.observe(model, move |model, cx| {
            if !ready(model.read(cx)) {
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

    /// Ask in `window`'s dialogs (the rail's confirms open there).
    pub fn host_dialogs(&mut self, window: &Window, cx: &mut App) {
        self.dialogs = Some(dialog::Host::for_window(window, cx));
    }

    /// Toast a worktree that newly needs input; a click on it jumps to its lane.
    pub fn toast_attention(model: WeakEntity<AppModel>, n: &AttentionNews, cx: &mut App) {
        let (key, wt) = (n.key.clone(), n.worktree.clone());
        toast::show_with(
            cx,
            n.toast(),
            toast::Handlers::on_click(move |_, cx| {
                let _ = model.update(cx, |m, cx| m.jump_to(&key, &wt, cx));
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
        cx.emit(ModelEvent::LaneSelected { key: key.clone() });
        self.follow_route(&key, (route, ch), cx);
    }

    /// Track the attention of the projects that aren't the active one too: the shell does
    /// when it posts OS notifications, the only place their news shows.
    pub fn set_background_tracking(&mut self, on: bool) {
        self.store.set_background_tracking(on);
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

    /// The view on screen (the shell's one writer is `FocusShell::show_view`).
    pub fn view(&self) -> View {
        self.store.viewing()
    }

    /// Whether the window has the user's focus.
    pub fn app_focused(&self) -> bool {
        self.store.app_focused()
    }

    /// The view on screen changed: the worktree the user now views is acknowledged, and
    /// the badge follows at once.
    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        let changes = self.store.set_viewing(view, self.store.app_focused());
        self.sync(changes, cx);
    }

    /// The window gained or lost the user's focus (the same acknowledgement as a view
    /// change).
    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        let changes = self.store.set_viewing(self.store.viewing(), active);
        self.sync(changes, cx);
    }

    /// Run an intent: the store begins it (or refuses it), the controller makes its call,
    /// and [`Self::settled`] folds the result.
    pub(crate) fn dispatch(&mut self, intent: RailIntent, cx: &mut Context<Self>) {
        drop(self.run_intent(intent, cx));
    }

    /// [`Self::dispatch`], for a caller that waits for the outcome: the receiver says
    /// `true` once the call succeeded and its result is folded, `false` when it failed or
    /// the store refused or coalesced it.
    pub(crate) fn run_intent(
        &mut self,
        intent: RailIntent,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        let begun = self.store.begin(&intent);
        if let Some(l) = begun.launch {
            apply_launch(l, cx);
        }
        if !begun.changes.is_empty() {
            self.sync(begun.changes, cx);
        }
        if !begun.run {
            let _ = tx.send(false);
            return rx;
        }
        let run = self.controller.run(intent);
        cx.spawn(async move |this, cx| {
            let settled = run.await;
            let ok = settled.done.error().is_none();
            let _ = this.update(cx, |v, cx| v.settled(settled, cx));
            let _ = tx.send(ok);
        })
        .detach();
        rx
    }

    /// Fold an intent's result: notify what changed, raise its toasts, tell the pane
    /// overlay store, and dispatch what it asks for next.
    pub(crate) fn settled(&mut self, settled: Settled, cx: &mut Context<Self>) {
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

    /// Open or close a group (its header or tile).
    pub fn toggle_group(&mut self, key: &str, cx: &mut Context<Self>) {
        let ch = self.store.update_expanded(|s| toggle(s, key));
        self.sync(ch, cx);
    }

    pub(crate) fn collapse_others(&mut self, key: &str, cx: &mut Context<Self>) {
        let ch = self.store.update_expanded(|_| collapse_others(key));
        self.sync(ch, cx);
    }

    pub(crate) fn expand_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.store.keys().map(str::to_string).collect();
        let ch = self.store.update_expanded(|s| expand_all(s, &keys));
        self.sync(ch, cx);
    }

    /// Save a dropped order: now if no save runs, else after it (replacing any order
    /// still waiting, which then never runs).
    /// A failed save shows the backend's order again, unless a later drop replaced it.
    pub(crate) fn save_order(&mut self, order: Vec<String>, cx: &mut Context<Self>) {
        self.dispatch(
            RailIntent::SaveOrder {
                order,
                waited: false,
            },
            cx,
        );
    }

    /// Ask the backend to switch to project `key`; the pending focus or action rides along
    /// in the store and lands once the new project is ready. Unless `quiet`, a switch that
    /// succeeds says so (`switchProject`'s toast). Quiet: a lane picked in another project,
    /// which lands on the lane itself, and the settings drawer's pick, whose own notice
    /// (edits it discarded) shares the toast's slot and must not be replaced.
    pub fn switch_project(&mut self, key: &str, quiet: bool, cx: &mut Context<Self>) {
        let key = key.to_string();
        self.dispatch(RailIntent::SwitchProject { key, quiet }, cx);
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
            (LaneRoute::Switch, _) => self.switch_project(key, true, cx),
        }
    }

    /// A lane click: select it, switching to its project first when needed; its view is
    /// Focus. `LaneSelected` goes first, so the stage leaves the grid for Focus before it
    /// hears of the new selection (the grid never lays out, opens or closes panes for it).
    pub fn select_lane(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        cx.emit(ModelEvent::LaneSelected {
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
            LaneRoute::Switch => self.switch_project(key, true, cx),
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
            PendingAction::Diff => cx.emit(ModelEvent::OpenDiff {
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

    /// Read the activity rows in a task of their own: the startup follow-up, the poll,
    /// `ActivityChanged` and the screenshot demos (which run no poll) all come here. While a
    /// read is in flight a request only marks it stale, so any number of requests meanwhile
    /// costs one more read once it lands.
    pub(crate) fn read_activity(&mut self, cx: &mut Context<Self>) {
        if self.activity_read.running {
            self.activity_read.again = true;
            return;
        }
        self.activity_read.running = true;
        self.read(vec![Read::Activity], cx, |v, cx| {
            // Settled even when the read failed, so `when_settled` never hangs.
            if !v.activity_applied {
                v.settle_activity(cx);
            }
            v.activity_read.running = false;
            if std::mem::take(&mut v.activity_read.again) {
                v.read_activity(cx);
            }
        });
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

    /// Remove a project once its confirm says so, then forget its open state; the list
    /// refresh follows the backend's events.
    pub(crate) fn remove_project(&mut self, key: &str, cx: &mut Context<Self>) {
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

    /// The offline card: retry the status read.
    pub fn refresh_daemon(&mut self, cx: &mut Context<Self>) {
        self.read(vec![Read::Daemon], cx, |_, _| {});
    }

    /// A restart of `kind`, after its confirm when it asks one (and the confirm needs the
    /// window's dialogs). The button reads "Restarting…" once confirmed, while the request
    /// runs and, after that, while recovery reports one.
    ///
    /// Answers whether the restart went through (`None` when none could start: nothing to
    /// restart, one already pending, or no dialogs to ask in).
    fn restart(&mut self, kind: Restart, cx: &mut Context<Self>) -> Option<Task<bool>> {
        let sessions = self.store.dock().session_count;
        let (ask, finish, watch) = match kind {
            Restart::Daemon { watch } => (Some(RestartCopy::daemon(sessions)), false, watch),
            Restart::Now => (None, false, false),
            // With nothing running there is nothing to interrupt: no confirm.
            Restart::ToFinish => (
                (sessions > 0).then(|| RestartCopy::to_finish(sessions)),
                true,
                false,
            ),
        };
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
                    v.sync(Changes::default(), cx);
                }
                v.settled(settled, cx);
            });
            ok
        }))
    }

    /// The offline card's Restart button, and (`watched`) the settings drawer's Restart
    /// daemon: a confirm, then the restart; a watched one is followed until recovery says
    /// how it went (its toasts; `restart_watched` meanwhile).
    pub fn restart_daemon(&mut self, watched: bool, cx: &mut Context<Self>) {
        if let Some(t) = self.restart(Restart::Daemon { watch: watched }, cx) {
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
            let _ = this.update(cx, |v, cx| {
                v.check_restart(Some(RESTART_FALLBACK), cx);
                v.sync(Changes::default(), cx);
            });
        });
        self.restart_watch = Some(RestartWatch {
            start_pid: self.store.daemon().and_then(|d| d.pid),
            start_seq: self.store.recovery().map_or(0, |r| r.seq),
            started: Instant::now(),
            _fallback: fallback,
        });
        self.sync(Changes::default(), cx);
    }

    /// How the watched restart went, from what the store holds now; once it is decided,
    /// toast it and stop watching (the next `sync` reports the daemon slice). `elapsed` overrides the time since it was confirmed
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
    }

    /// A restart with no confirm (the settings drawer's restart prompt, which is its own
    /// question): whether it went through, or `None` when none could start.
    pub fn restart_now(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        self.restart(Restart::Now, cx)
    }

    /// "Restart to finish" (the deps line and the settings drawer's herdr row): restart
    /// herdr onto the new binary, asking first only when sessions are running. Whether it
    /// went through, or `None` when none could start.
    pub fn restart_to_finish(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        self.restart(Restart::ToFinish, cx)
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

/// The confirm before a session kill: React's copy, with an urgent confirm button.
pub(crate) fn kill_confirm(kill: SessionKill) -> ConfirmOptions {
    let c = kill.copy();
    ConfirmOptions::new(c.title, c.message, c.confirm_label).danger()
}

/// The project menu's "Remove project…" confirm (`Rail.tsx`).
pub fn remove_confirm(key: &str) -> ConfirmOptions {
    ConfirmOptions::new(
        format!("Remove {key}?"),
        "It is removed from Keitora's registry only. Files on disk are not touched.",
        "Remove",
    )
    .danger()
}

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
