//! The focus view (the earlier `App` component's focus layout): the TopBar over the rail and the stage,
//! where the selected lane's terminal pane is drawn.
//!
//! `FocusShell` owns the rail, the terminal source and up to [`MAX_PANES`] terminal
//! panes, one per lane opened, least recently used first. Selecting a lane (a click or
//! Ctrl+1..9) shows its pane, creating it the first time; a fifth closes the least
//! recently used. Hidden panes keep their session and keep parsing. The shell decides
//! which of its panes close: it closes one before opening another, so the source never
//! has to evict a pane the shell still holds.
//!
//! The visible pane is drawn cached, so the rail's pulses never re-render the terminal.
//! The rail is drawn uncached, as the board is: GPUI re-renders every cached view
//! nested in a cached view that re-renders, and a group's notify dirties the rail above
//! it, so a cached rail would re-render every group on any group's pulse. Uncached, a
//! pulse re-renders its group and the rail's thin root; the other groups are reused, and
//! a terminal frame re-renders the rail's root but no group.
//!
//! The board (`board::BoardView`) is the stage's sibling: the TopBar's Board and
//! Focus switch between them, the choice is remembered per project for the session (not
//! saved), and a rail lane click goes back to Focus, as in React. In board view no pane
//! is shown or focused; the panes stay alive, hidden.
//!
//! The font zoom (Ctrl+= / Ctrl+- / Ctrl+0, 8–32 px) applies to every pane, shows its
//! size briefly, and is saved in the state file when the run persists.
//!
//! **Keys.** The shell runs the whole keymap (`crate::keymap`, React's `keybindings.ts`):
//! every keymap action's listener goes through [`FocusShell::run_command`], which reads the
//! rail, the board and the view into the model's `KeyCtx` and applies what the binding's
//! rule asks for. Ctrl+Up/Down cycle the active project's lanes (the view stays), Ctrl+1..9
//! pick one and show Focus, Ctrl+Left/Right switch project in registry order, Ctrl+Shift+D
//! opens the selected lane's diff, `d` the selected card's menu. Mid-switch the lane and
//! diff chords do nothing. While the help is open it keeps the keyboard: whatever a chord
//! shows under it is where closing it gives the keyboard back.

pub mod app_overlays;
pub mod element;
#[cfg(any(test, feature = "perf"))]
pub mod frame_trace;
pub mod home_run;
pub mod isolated;
pub mod launch_failure;
pub mod links;
pub mod metrics;
pub mod overlay;
pub mod pane;
pub mod pane_overlays;
#[cfg(any(test, feature = "perf"))]
pub mod probe;
pub mod topbar;
pub mod transfer_phase;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::banners::recovery::{pane_recovery_state_of, recovery_item, recovery_pane_message};
use crate::board::lane_state::PendingAction;
use crate::focus::pane_overlays::compose::{compose, PaneOverlayInputs};
use crate::focus::transfer_phase::{transfer_overlay_view, EntryPhase};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, FocusHandle, Modifiers, ModifiersChangedEvent, MouseButton,
    Render, Role, ScrollHandle, StyleRefinement, Subscription, Task, TestSupportExt, Window,
};
use keitora_surfaces::keys::transfer_key;
use keitora_surfaces::Keitora;
use keitora_terminal::font_size::{clamp_font_size, zoom_font_size, FontZoom};
use keitora_terminal::pane_status::{DaemonState, Status};
use keitora_terminal::source::mock::{MockScript, MockSource};
use keitora_terminal::source::TerminalSource;
use keitora_terminal::themes::{theme_or_default, TerminalTheme};

use crate::assets::UI_FONT;
use crate::banners::{BannerStack, BannerStackEvent};
use crate::board::BoardView;
use crate::config::RAIL_WIDTH;
use crate::deps_ctl::DepsController;
use crate::dialog::agent_update::AgentUpdate;
use crate::diff::{DiffEvent, DiffView};
use crate::help::{HelpEvent, HelpOverlay};
use crate::ids;
use crate::keymap::bindings::{Command, Effect, KeyCtx};
use crate::model::{AppModel, ModelEvent};
use crate::perf_overlay::{PerfOverlay, PerfOverlayEvent};
use crate::present::{EagerPresent, PresentMode};
use crate::rail::attention::{news_route, Route};
use crate::rail::stage;
use crate::rail::{
    RailEvent, RailView, SelectLane1, SelectLane2, SelectLane3, SelectLane4, SelectLane5,
    SelectLane6, SelectLane7, SelectLane8, SelectLane9,
};
use crate::settings::{SettingsDrawer, SettingsEvent};
use crate::shell::notify;
use crate::state_file::StateFile;
use crate::store::{AttentionNews, FocusTarget, StageLane};
use crate::theme::{hsla, AppTheme, RailTheme};
use crate::toast::ToastLayer;
use keitora_surfaces::CliKind;

use app_overlays::AppOverlays;
use isolated::ServerHandle;
use links::LinkOpeners;
use metrics::MetricsSource;
#[cfg(any(test, feature = "perf"))]
use pane::PaneObserver;
use pane::{PaneConfig, PaneRequest, TerminalPane};
use pane_overlays::{PaneOverlays, PaneOverlaysEvent};
pub use topbar::View;
use topbar::{topbar, OnView, VIEWS};

/// The shell's key context: its bindings work whether the rail or a pane has focus.
pub const CONTEXT: &str = "FocusShell";

/// At most this many panes are open; opening another closes the least recently used.
pub const MAX_PANES: usize = 4;

// A full grid never asks the source for more panes than it can hold.
const _: () = assert!(MAX_PANES <= keitora_live::server::scratch_source::SCRATCH_CAP);

/// The grid's gap between cells and rows (`.stage.grid`'s `gap: 8px`).
const GRID_GAP: f32 = 8.;
/// The grid's shortest row (`grid-auto-rows: minmax(200px, 1fr)`).
pub const GRID_MIN_ROW: f32 = 200.;

/// How long the font size readout stays after a zoom.
pub const HUD_TIME: Duration = Duration::from_millis(900);

gpui_kit::actions!(
    focus,
    [
        ZoomIn,
        ZoomOut,
        ZoomReset,
        TogglePerf,
        ToggleHelp,
        CloseHelp,
        PrevWorktree,
        NextWorktree,
        PrevProject,
        NextProject,
        OpenDiffView,
        NextRegion,
        PrevRegion
    ]
);

/// A chord on the platform's main modifier (Cmd on macOS, Ctrl elsewhere).
macro_rules! chord {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}
pub(crate) use chord;

/// The shell's shortcuts: the whole keymap (`crate::keymap`), wherever focus is (a
/// pane's `Terminal` context sits inside the shell's), plus the pane's, the board's, the
/// diff view's, the settings drawer's and the dialogs' own keys.
pub fn bind_keys(cx: &mut App) {
    pane::bind_keys(cx);
    crate::board::bind_keys(cx);
    crate::diff::bind_keys(cx);
    crate::keymap::bind_keys(cx);
    crate::settings::bind_keys(cx);
    crate::dialog::bind_keys(cx);
}

/// Whether the stage's keyboard owner has the keyboard. The shell's own root (the owner
/// when no pane is shown) holds every region, so it counts only when it is itself focused;
/// any other owner counts when focus is anywhere in it.
fn owner_has_keyboard(owner: &FocusHandle, root: &FocusHandle, window: &Window, cx: &App) -> bool {
    if owner == root {
        owner.is_focused(window)
    } else {
        owner.contains_focused(window, cx)
    }
}

/// The regions F6 and Shift+F6 move the keyboard between, in reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    /// The TopBar's view switch.
    TopBar,
    /// The banners under the TopBar (skipped while none shows).
    Banners,
    Rail,
    /// The stage, or the board in board view.
    Stage,
    /// The toasts (skipped while none shows).
    Toasts,
}

impl Region {
    const ORDER: [Region; 5] = [
        Region::TopBar,
        Region::Banners,
        Region::Rail,
        Region::Stage,
        Region::Toasts,
    ];
}

/// Where F6 (`forward`) or Shift+F6 goes from region `from` (`None`: outside every region):
/// the next or previous region in reading order, wrapping, that has somewhere to land
/// (`landing`), with that landing. From outside, F6 tries the first region first and
/// Shift+F6 the last.
fn next_region<T>(
    from: Option<Region>,
    forward: bool,
    mut landing: impl FnMut(Region) -> Option<T>,
) -> Option<(Region, T)> {
    let mut order = Region::ORDER;
    if !forward {
        order.reverse();
    }
    // The regions after `from` first, `from` itself last.
    if let Some(at) = from.and_then(|r| order.iter().position(|&o| o == r)) {
        order.rotate_left(at + 1);
    }
    order.into_iter().find_map(|r| landing(r).map(|to| (r, to)))
}

/// Where the panes' terminals come from.
#[derive(Clone)]
pub enum Terminals {
    /// The scripted mock: tests, screenshots, and the default run.
    Mock(MockSource),
    /// A source handed in as is (tests).
    #[cfg(test)]
    Live(Arc<dyn TerminalSource>),
    /// Panes on a keitora-herdr server the run owns: the home's own, or a scripted run's
    /// private one (`--terminals isolated-patched`). `run` hears its exit and ends it.
    Served {
        source: Arc<dyn TerminalSource>,
        run: ServerHandle,
    },
    /// The terminals could not start: the stage shows why, and no pane opens.
    Failed(String),
}

/// What the shell takes from [`Terminals`].
struct Parts {
    source: Option<Arc<dyn TerminalSource>>,
    mock: Option<MockSource>,
    server: Option<ServerHandle>,
    error: Option<String>,
}

impl Terminals {
    /// The source, and the mock when it is one. The source is moved out, not cloned:
    /// the shell must hold its only strong reference, or dropping it on shutdown would
    /// not close the Scratch panes.
    fn into_parts(self) -> Parts {
        let none = Parts {
            source: None,
            mock: None,
            server: None,
            error: None,
        };
        match self {
            Terminals::Mock(m) => Parts {
                source: Some(Arc::new(m.clone())),
                mock: Some(m),
                ..none
            },
            #[cfg(test)]
            Terminals::Live(s) => Parts {
                source: Some(s),
                ..none
            },
            Terminals::Served { source, run } => Parts {
                source: Some(source),
                server: Some(run),
                ..none
            },
            Terminals::Failed(e) => Parts {
                error: Some(e),
                ..none
            },
        }
    }
}

/// How the shell runs.
#[derive(Clone)]
pub struct FocusOptions {
    pub terminals: Terminals,
    pub theme: &'static TerminalTheme,
    /// `--terminal-theme` chose the terminal palette: it stays when the app's look changes.
    pub theme_pinned: bool,
    /// The starting font size (the stored one, or a flag's).
    pub font_size: f32,
    pub metrics: MetricsSource,
    /// Where the font size is saved (memory for runs that don't persist).
    pub state: StateFile,
    /// "Send F6 to terminal", as stored: F6 in a focused pane goes to its program.
    pub send_f6: bool,
    /// Where pasted clipboard images are saved.
    pub clip_dir: PathBuf,
    /// What opens a clicked link: it records unless the run is plain and interactive.
    pub links: LinkOpeners,
    /// The world the board, the diff view, the settings and the overlays read and act on.
    pub keitora: Keitora,
    /// The view the first project opens in (`--view board`).
    pub view: View,
    /// When a shown pane's new output is drawn (`--present`).
    pub present: PresentMode,
    /// Attention goes to OS notifications (routed per `attention::route`); only the app
    /// itself posts them.
    pub os_notifications: bool,
}

/// The demo content a mock lane starts with: a prompt under a placeholder home, a
/// coloured `git status` and test run, and a line of wide glyphs.
pub fn demo_script(project: &str, worktree: &str) -> MockScript {
    let prompt = format!(r"C:\Users\x\{project}\{worktree}>");
    let lines = [
        "keitora mock terminal".to_string(),
        String::new(),
        format!("{prompt}git status"),
        format!("On branch \x1b[32m{worktree}\x1b[0m"),
        "Changes not staged for commit:".into(),
        "        \x1b[31mmodified:   Source/MyGame/MyPlayerController.cpp\x1b[0m".into(),
        "        \x1b[31mmodified:   Source/MyGame/MyGame.Build.cs\x1b[0m".into(),
        String::new(),
        format!("{prompt}cargo test -p shared-tools"),
        "\x1b[1;32m   Compiling\x1b[0m shared-tools v0.1.0 (C:\\Users\\x\\shared-tools)".into(),
        "\x1b[1;32m    Finished\x1b[0m `test` profile [unoptimized + debuginfo] in 2.41s".into(),
        "running 12 tests".into(),
        "test result: \x1b[32mok\x1b[0m. 12 passed; 0 failed; 0 ignored".into(),
        String::new(),
        format!("{prompt}echo 日本語 ✓ wide glyphs"),
        "日本語 ✓ wide glyphs".into(),
        String::new(),
    ];
    MockScript {
        lines: lines.to_vec(),
        prompt,
    }
}

/// An open pane, with its subscription (dropped with it, so an evicted pane's
/// requests never reach the shell).
struct Held {
    lane: String,
    /// The lane's session key (`transfer_key(resolved, worktree)`), as the pane overlay
    /// store keys it.
    session: String,
    /// The lane's project (resolved) and worktree, as recovery keys its session.
    resolved: String,
    worktree: String,
    pane: Entity<TerminalPane>,
    _sub: Subscription,
}

/// The least recently used pane whose lane isn't shown: the one to close at the cap.
fn evictable(panes: &[Held], shown: &[StageLane]) -> Option<usize> {
    panes
        .iter()
        .position(|h| !shown.iter().any(|l| l.key == h.lane))
}

/// One shown pane's overlay view, with the subscription that hears its clicks.
struct LaneOverlays {
    lane: String,
    view: Entity<PaneOverlays>,
    _sub: Subscription,
}

/// The open diff view, with the subscription that hears it ask to close.
struct OpenDiff {
    view: Entity<DiffView>,
    /// The shown pane that had the keyboard when the diff opened (in the grid, not
    /// necessarily the selected one); it gets it back on close.
    back: Option<String>,
    _sub: Subscription,
}

pub struct FocusShell {
    rail: Entity<RailView>,
    /// The deps snapshot's actions and the upgrade dialog, which outlive the drawer.
    deps: Entity<DepsController>,
    /// The agent CLI update dialog, open or waiting its turn.
    agent_update: Option<(crate::dialog::Token, Entity<AgentUpdate>)>,
    /// Whether the agent update dialog asks to stop live sessions first: on Windows only,
    /// where a running program's file can't be replaced (tests choose).
    agent_update_asks: bool,
    /// The world the board, the diff view, the settings and the overlays read and act on.
    keitora: Keitora,
    /// The diff view, drawn over the rail and the stage while open.
    diff: Option<OpenDiff>,
    /// A worktree whose diff opens once the active project is known (`--diff`).
    pending_diff: Option<String>,
    /// The board, the stage's sibling: built the first time it shows, so the focus
    /// view never pays for it.
    board: Option<Entity<BoardView>>,
    /// Each project's view this session (registry key).
    views: HashMap<String, View>,
    /// The mock, when the panes run on it.
    mock: Option<MockSource>,
    /// The only strong reference: dropping it on shutdown closes every Scratch pane.
    /// Declared before `server`, so a dropped shell closes its panes before the
    /// server is torn down.
    source: Option<Arc<dyn TerminalSource>>,
    /// The server the panes run on, when the run owns one ([`Terminals::Served`]).
    server: Option<ServerHandle>,
    /// Why the stage shows no pane: the terminals did not start, or their server
    /// failed.
    stage_error: Option<String>,
    /// Waits for the server's exit.
    watch: Option<Task<()>>,
    /// Open panes by lane key, least recently used first.
    panes: Vec<Held>,
    /// Every pane added so far (a replaced pane counts as a new one).
    panes_added: u64,
    /// The failed launches' change and [`Self::panes_added`] the panes were last handed
    /// theirs at.
    launches_seen: Option<(u64, u64)>,
    /// The lanes whose panes are shown, in cell order.
    shown: Vec<String>,
    /// The view the shown set was last laid out for.
    shown_view: View,
    /// The grid's lanes past the pane cap, in order.
    capped: Vec<StageLane>,
    /// The grid's scroll position (it scrolls only on a short stage).
    grid_scroll: ScrollHandle,
    /// The focus target the stage was last laid out for (the store's `focus_target` at the
    /// last refresh): the baseline a refresh diffs against to spot a project change and
    /// plan the stage. It is never read to decide attention or acknowledgement: those
    /// read the App model.
    target: FocusTarget,
    daemon: DaemonState,
    font_size: f32,
    theme: &'static TerminalTheme,
    /// The terminal palette was chosen by a flag: the look's changes leave it.
    theme_pinned: bool,
    metrics: MetricsSource,
    state: StateFile,
    /// "Send F6 to terminal": read at startup, updated by the drawer's switch.
    send_f6: bool,
    clip_dir: PathBuf,
    links: LinkOpeners,
    /// Lanes whose pane was closed to stay under the cap.
    evicted: HashSet<String>,
    /// The size readout, while it shows.
    hud: Option<f32>,
    hud_task: Option<Task<()>>,
    focus: FocusHandle,
    /// What a measurement run hooked into every pane, now and to come.
    #[cfg(any(test, feature = "perf"))]
    pane_observers: Vec<Rc<dyn PaneObserver>>,
    /// Kicks the window's paint when a shown pane's output arrives (`None`: wait
    /// for the next vsync tick, and always off Windows).
    eager: Option<Rc<EagerPresent>>,
    /// Drops `eager` when the window closes.
    _eager_closed: Option<Subscription>,
    _rail_sub: Subscription,
    _model_sub: Subscription,
    /// The app's shared state.
    model: Entity<AppModel>,
    /// The app's toasts, drawn over everything.
    toasts: Entity<ToastLayer>,
    /// Attention may go to OS notifications.
    os_notifications: bool,
    /// A keyboard move waited for a dialog to close (see `take_keyboard`).
    keyboard_waits: bool,
    /// The open app overlays, drawn over the body and the window.
    overlays: AppOverlays,
    /// The in-flow banners under the TopBar (zero height when empty).
    banners: Entity<BannerStack>,
    _banners_sub: Subscription,
    /// What each shown pane draws over its terminal, for the panes that draw anything: a
    /// pane with nothing to show gets no child at all.
    pane_overlays: Vec<LaneOverlays>,
    /// Re-composes the shown pane's overlays when the pane overlay store changes.
    _overlay_store_sub: Option<Subscription>,
    /// Each shown transfer the keyboard last followed, by lane: its phase and whether it had
    /// a Cancel. The keyboard moves only when one of these changes.
    overlay_focus: HashMap<String, (EntryPhase, bool)>,
    /// Whether cached views are drawn uncached this frame (`crate::a11y::uncached`: a test
    /// forces it, or a reused view would drop its nodes). Set at the top of each render.
    a11y: bool,
    #[cfg(test)]
    renders: u64,
    /// Status events heard from the panes.
    #[cfg(test)]
    status_events: u64,
    /// Follows the app's look (`theme::AppTheme`).
    _theme_sub: Subscription,
    /// The TopBar's view buttons' keyboard stops, in [`VIEWS`] order.
    view_stops: [FocusHandle; VIEWS.len()],
    /// Gives the keyboard back when a focused control under the shell root goes away.
    _focus_lost: Subscription,
}

impl FocusShell {
    pub fn new(
        model: Entity<AppModel>,
        rail: Entity<RailView>,
        opts: FocusOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The rail's confirms open in this window (`attach` does it too; a screenshot
        // run doesn't attach).
        model.update(cx, |m, cx| m.host_dialogs(window, cx));
        rail.update(cx, |r, cx| r.watch_focus_loss(window, cx));
        // A keyboard move held back by a dialog lands once the dialogs are gone.
        let this = cx.weak_entity();
        crate::dialog::Host::for_window(window, cx).on_idle(move |window, cx| {
            let _ = this.update(cx, |s, cx| s.keyboard_after_dialogs(window, cx));
        });
        let sub = cx.subscribe_in(
            &rail,
            window,
            |this, _, ev: &RailEvent, window, cx| match ev {
                RailEvent::TogglePerf => this.toggle_perf(cx),
                RailEvent::OpenHelp => this.open_help(window, cx),
                RailEvent::OpenSettings(section) => this.open_settings(*section, window, cx),
                RailEvent::DepsAction(kind) => {
                    let kind = *kind;
                    this.deps.update(cx, |d, cx| d.card_action(kind, cx));
                }
            },
        );
        // The model's news and navigation, then its slices in a fixed order: the badge,
        // the stage, the drive banners, then recovery. The rail subscribed first (it is
        // built before the shell), so its groups and reveal are in place when the stage
        // reads them.
        let model_sub = cx.subscribe_in(
            &model,
            window,
            |this, model, ev: &ModelEvent, window, cx| {
                let slices = match ev {
                    ModelEvent::Attention(news) => return this.attention(news, cx),
                    ModelEvent::LaneSelected { key } => return this.lane_selected(key, window, cx),
                    ModelEvent::OpenDiff { key, worktree } => {
                        return this.open_diff(key, worktree, window, cx)
                    }
                    ModelEvent::Changed { slices, .. } => slices,
                };
                if slices.badge {
                    let n = model.read(cx).store().badge();
                    crate::shell::badge::set(n, cx);
                }
                if slices.focus {
                    this.refresh(window, cx);
                }
                if slices.drive {
                    this.sync_pane_overlay(window, cx);
                }
                if slices.recovery {
                    this.push_recovery(cx);
                }
            },
        );
        rail.update(cx, |r, _| r.set_hosted());
        let opts_view = opts.view;
        model.update(cx, |m, _| m.set_background_tracking(opts.os_notifications));
        let banners = {
            let (keitora, links) = (opts.keitora.clone(), opts.links.clone());
            cx.new(|cx| BannerStack::new(keitora, links, cx))
        };
        // A cached view is laid out at the height the shell gives it: follow the strips'.
        let banners_sub = cx.subscribe_in(
            &banners,
            window,
            |this, _, ev: &BannerStackEvent, window, cx| match ev {
                BannerStackEvent::Resized => cx.notify(),
                BannerStackEvent::AgentUpdate(cli) => this.open_agent_update(*cli, window, cx),
                // The one restart path: the model's confirm, then its watched restart.
                BannerStackEvent::RestartServer => {
                    this.model.update(cx, |m, cx| m.restart_daemon(true, cx));
                }
            },
        );
        // A new look swaps every pane's palette; System follows the OS appearance.
        let theme_sub = cx.observe_global::<AppTheme>(|s, cx| s.follow_app_theme(cx));
        window
            .observe_window_appearance(|window, cx| {
                crate::theme::os_appearance(
                    crate::theme::is_dark_appearance(window.appearance()),
                    cx,
                );
            })
            .detach();
        let parts = opts.terminals.into_parts();
        let watch = parts.server.as_ref().map(|server| {
            let exited = server.exited();
            cx.spawn(async move |this, cx| {
                if exited.recv().await.is_ok() {
                    let _ = this.update(cx, |s, cx| s.server_exited(cx));
                }
            })
        });
        let eager = match opts.present {
            PresentMode::Eager => EagerPresent::for_window(window, cx),
            PresentMode::Vsync => None,
        };
        let eager_closed = eager.is_some().then(|| {
            let id = window.window_handle().window_id();
            let this = cx.weak_entity();
            cx.on_window_closed(move |cx, closed| {
                if closed == id {
                    let _ = this.update(cx, |s, cx| s.stop_eager(cx));
                }
            })
        });
        let keitora = opts.keitora.clone();
        let deps = {
            let (model, settings) = (model.clone(), Arc::clone(&keitora.settings));
            let (host, links) = (
                crate::dialog::Host::for_window(window, cx),
                opts.links.clone(),
            );
            cx.new(|cx| DepsController::new(model, settings, Some(host), links, cx))
        };
        let overlay_store_sub = crate::pane_overlay_store::store_opt(cx).map(|store| {
            cx.observe_in(&store, window, |this, _, window, cx| {
                this.sync_pane_overlay(window, cx)
            })
        });
        // A focused control that goes away (a stop whose element is gone) leaves nothing
        // focused; when its closest surviving focusable ancestor is the shell root (or a
        // toast's card, which only watches the keyboard), the keyboard goes to whoever should
        // have it (the work area), not to nothing.
        let focus_lost = cx.on_focus_lost(window, |this: &mut Self, window, cx| {
            let lost = window
                .focus_lost_restore_target(cx)
                .is_some_and(|t| t == this.focus || this.toasts.read(cx).is_card(&t));
            if lost {
                let owner = this.keyboard_owner(cx);
                this.take_keyboard(&owner, window, cx);
            }
        });
        let mut shell = FocusShell {
            rail,
            deps,
            agent_update: None,
            agent_update_asks: cfg!(windows),
            keitora,
            diff: None,
            pending_diff: None,
            board: None,
            views: HashMap::new(),
            mock: parts.mock,
            source: parts.source,
            server: parts.server,
            stage_error: parts.error,
            watch,
            panes: Vec::new(),
            panes_added: 0,
            launches_seen: None,
            shown: Vec::new(),
            shown_view: View::Focus,
            capped: Vec::new(),
            grid_scroll: ScrollHandle::new(),
            target: FocusTarget::default(),
            daemon: DaemonState::NeverStarted,
            font_size: clamp_font_size(opts.font_size),
            theme: opts.theme,
            theme_pinned: opts.theme_pinned,
            metrics: opts.metrics,
            state: opts.state,
            send_f6: opts.send_f6,
            clip_dir: opts.clip_dir,
            links: opts.links,
            evicted: HashSet::new(),
            hud: None,
            hud_task: None,
            focus: cx.focus_handle(),
            #[cfg(any(test, feature = "perf"))]
            pane_observers: Vec::new(),
            eager,
            _eager_closed: eager_closed,
            _rail_sub: sub,
            _model_sub: model_sub,
            model: model.clone(),
            toasts: crate::toast::host(window, cx),
            os_notifications: opts.os_notifications,
            keyboard_waits: false,
            overlays: AppOverlays::default(),
            banners,
            _banners_sub: banners_sub,
            pane_overlays: Vec::new(),
            _overlay_store_sub: overlay_store_sub,
            overlay_focus: HashMap::new(),
            a11y: false,
            #[cfg(test)]
            renders: 0,
            #[cfg(test)]
            status_events: 0,
            _theme_sub: theme_sub,
            view_stops: VIEWS.map(|_| cx.focus_handle().tab_stop(true)),
            _focus_lost: focus_lost,
        };
        // An activation puts the taskbar badge back (Explorer may have dropped it); either
        // edge tells the rail whether the user can see the window.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                crate::shell::badge::refresh(cx);
            }
            let active = window.is_window_active();
            this.model
                .update(cx, |m, cx| m.set_window_active(active, cx));
        })
        .detach();
        shell.show_view(opts_view, window, cx);
        shell.refresh(window, cx);
        shell
    }

    /// Give `handle` the keyboard, unless the help, the settings drawer or a dialog holds
    /// it (checked in that order). The open help or drawer keeps the keyboard, and
    /// `handle` is where closing the drawer (or the help, without the drawer) gives the
    /// keyboard back. A backend event (a project change, a lane becoming ready) must not
    /// pull focus out from under an open dialog; that move is made once the dialogs are
    /// gone (`keyboard_after_dialogs`).
    fn take_keyboard(&mut self, handle: &FocusHandle, window: &mut Window, cx: &mut App) {
        let drawer = self.overlays.settings.as_ref().map(|(d, _)| d.clone());
        if let Some((help, _)) = &self.overlays.help {
            // The help keeps the keyboard; closing it hands the keyboard back to the drawer
            // under it, or to `handle`.
            match drawer {
                Some(d) => d.update(cx, |d, _| d.set_previous(handle.downgrade())),
                None => help.update(cx, |h, _| h.set_previous(handle.downgrade())),
            }
        } else if let Some(d) = drawer {
            // The drawer keeps the keyboard; closing it hands the keyboard to `handle`.
            d.update(cx, |d, _| d.set_previous(handle.downgrade()));
        } else if crate::dialog::Host::is_open_in(window, cx) {
            self.keyboard_waits = true;
        } else {
            window.focus(handle, cx);
        }
    }

    /// The last dialog closed: give the keyboard to whatever should have it now, when a
    /// move waited on the dialog (gpui-component put the focus back where it was before).
    /// While the drawer is open it gets the keyboard, and the move waits for its close.
    fn keyboard_after_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.keyboard_waits) {
            let handle = self.keyboard_owner(cx);
            match self.overlays.settings.as_ref().map(|(d, _)| d.clone()) {
                Some(d) => {
                    let drawer = d.update(cx, |d, _| {
                        d.set_previous(handle.downgrade());
                        d.focus_handle().clone()
                    });
                    window.focus(&drawer, cx);
                }
                None => window.focus(&handle, cx),
            }
        }
    }

    /// Whether attention goes to OS notifications.
    #[cfg(any(test, feature = "perf"))]
    pub fn os_notifications(&self) -> bool {
        self.os_notifications
    }

    /// Route attention to OS notifications from now on (the app sets it at start; the
    /// home's session run turns it on for its background step).
    #[cfg(any(test, feature = "perf"))]
    pub fn set_os_notifications(&mut self, on: bool, cx: &mut App) {
        self.os_notifications = on;
        self.model
            .clone()
            .update(cx, |m, _| m.set_background_tracking(on));
    }

    /// The app's dependency state and actions (the rail's deps line, the settings
    /// drawer's Dependencies section and the upgrade dialog share it).
    #[cfg(test)]
    pub fn deps(&self) -> &Entity<DepsController> {
        &self.deps
    }

    pub fn rail(&self) -> &Entity<RailView> {
        &self.rail
    }

    /// The App model, through the rail.
    pub fn model(&self) -> &Entity<AppModel> {
        &self.model
    }

    /// The board, once it has been built.
    #[cfg(test)]
    pub fn board(&self) -> Option<&Entity<BoardView>> {
        self.board.as_ref()
    }

    /// The board, built now if it hasn't been (hidden until it shows).
    pub fn ensure_board(&mut self, cx: &mut Context<Self>) -> Entity<BoardView> {
        if let Some(board) = &self.board {
            return board.clone();
        }
        let (model, keitora, state) =
            (self.model.clone(), self.keitora.clone(), self.state.clone());
        let board = cx.new(|cx| BoardView::new(model, keitora, state, cx));
        self.board = Some(board.clone());
        board
    }

    /// The view shown: what the App model holds (the shell is its one writer, in
    /// [`Self::show_view`]).
    pub fn view(&self, cx: &App) -> View {
        self.model.read(cx).view()
    }

    /// The open diff view.
    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn diff(&self) -> Option<&Entity<DiffView>> {
        self.diff.as_ref().map(|d| &d.view)
    }

    /// Open the diff view for `worktree` of project `key` (registry key), over the rail and
    /// the stage; a view already open is replaced, so the new target starts fresh. It takes
    /// the keyboard.
    pub fn open_diff(
        &mut self,
        key: &str,
        worktree: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (diff, state) = (Arc::clone(&self.keitora.diff), self.state.clone());
        let events = self.keitora.subscribe();
        let view = cx.new(|cx| DiffView::new(diff, events, key, worktree, state, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &DiffEvent, window, cx| match ev {
                DiffEvent::Close => this.close_diff(window, cx),
            },
        );
        // A replaced diff view keeps the pane the first one would have returned to.
        let back = match self.diff.take() {
            Some(old) => old.back,
            None => self.focused_lane(window, cx),
        };
        let handle = gpui_kit::Focusable::focus_handle(view.read(cx), cx);
        self.take_keyboard(&handle, window, cx);
        self.diff = Some(OpenDiff {
            view,
            back,
            _sub: sub,
        });
        cx.notify();
    }

    /// The shown pane that has the keyboard, if one does.
    fn focused_lane(&self, window: &Window, cx: &App) -> Option<String> {
        self.shown_panes()
            .into_iter()
            .find(|(_, p)| p.read(cx).focus_handle().contains_focused(window, cx))
            .map(|(l, _)| l.to_string())
    }

    /// Open `worktree`'s diff in the active project as soon as there is one (`--diff`).
    pub fn open_diff_on_start(
        &mut self,
        worktree: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_diff = Some(worktree);
        self.refresh(window, cx);
    }

    /// Close the diff view and give the keyboard back to what had it: the board, the shown
    /// pane that had it (in the grid, the one the user clicked), or the shell.
    pub fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(diff) = self.diff.take() else {
            return;
        };
        let back = diff
            .back
            .filter(|l| self.view(cx) != View::Board && self.shown.contains(l))
            .and_then(|l| self.pane(&l))
            .map(|p| p.read(cx).focus_handle().clone());
        let handle = back.unwrap_or_else(|| self.keyboard_owner(cx));
        self.take_keyboard(&handle, window, cx);
        cx.notify();
    }

    /// F6 / Shift+F6: move the keyboard to the next or previous region, in reading order:
    /// the top bar, the banners, the rail, the stage, the toasts, wrapping. A region with
    /// nothing to land on is skipped (the banners or the toasts while none shows).
    /// From the pane, F6 goes on to the toasts or the top bar and Shift+F6 to the rail. From
    /// outside every region (the shell root while a pane shows), F6 goes to the top bar and
    /// Shift+F6 to the last region; with no pane shown the shell root is the stage.
    ///
    /// The top bar lands on the selected view's button, the banners on their first enabled
    /// button (top strip first), the rail on the stop it was left from (else its top +), the
    /// stage on whoever should have the keyboard there, the toasts on the newest toast's
    /// action (else an attention toast's body, else its close). Leaving
    /// the stage closes the board's open menu; leaving the rail closes its menus and
    /// remembers its stop.
    ///
    /// Inert while the help, the settings drawer or the diff view is open (they hold the
    /// keyboard, under the shell), and during a keyboard reorder (leaving its grip would
    /// cancel it). Dialogs are outside the shell, so the binding never reaches them.
    ///
    /// With "Send F6 to terminal" on, F6 in a pane (the terminal itself, not its search
    /// field) goes on to the pane, which sends it to the program.
    fn cycle_region(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.send_f6 && self.any_shown_pane(cx, |h| h.is_focused(window)) {
            cx.propagate();
            return;
        }
        if self.region_cycling_blocked(cx) {
            return;
        }
        let from = Region::ORDER
            .into_iter()
            .find(|&r| self.region_has_keyboard(r, window, cx));
        let Some((to, target)) = next_region(from, forward, |r| self.region_landing(r, cx)) else {
            return;
        };
        if from != Some(to) {
            match from {
                Some(Region::Stage) => {
                    if let Some(board) = self.board.clone().filter(|_| self.view(cx) == View::Board)
                    {
                        board.update(cx, |b, cx| b.close_open_menu(window, cx));
                    }
                }
                Some(Region::Rail) => self.rail.update(cx, |r, cx| r.leave_region(window, cx)),
                _ => {}
            }
        }
        window.focus(&target, cx);
        cx.notify();
    }

    /// Whether the keyboard is in `region`.
    fn region_has_keyboard(&self, region: Region, window: &Window, cx: &App) -> bool {
        match region {
            Region::TopBar => self.view_stops.iter().any(|h| h.is_focused(window)),
            Region::Banners => self.banners.read(cx).has_keyboard(window),
            Region::Toasts => self.toasts.read(cx).has_keyboard(window),
            Region::Rail => self
                .rail
                .read(cx)
                .focus_handle()
                .contains_focused(window, cx),
            Region::Stage => self.stage_has_keyboard(window, cx),
        }
    }

    /// Where F6 lands in `region`, if it has anywhere to land.
    fn region_landing(&self, region: Region, cx: &mut App) -> Option<FocusHandle> {
        match region {
            Region::TopBar => Some(self.view_stop(self.view(cx)).clone()),
            Region::Banners => self.banners.update(cx, |b, cx| b.landing(cx)),
            Region::Toasts => self.toasts.read(cx).landing(),
            Region::Rail => Some(self.rail.read(cx).region_stop(cx)),
            Region::Stage => Some(self.keyboard_owner(cx)),
        }
    }

    /// The TopBar button's keyboard stop for `view`.
    fn view_stop(&self, view: View) -> &FocusHandle {
        &self.view_stops[view.index()]
    }

    /// The TopBar's view buttons' keyboard stops, in [`VIEWS`] order.
    #[cfg(test)]
    pub fn view_stops(&self) -> &[FocusHandle; VIEWS.len()] {
        &self.view_stops
    }

    /// Whether the keyboard is in the stage: in whoever should have it there, or in any
    /// shown lane (the grid's other cells): its pane or its overlays (a transfer's Cancel).
    fn stage_has_keyboard(&self, window: &Window, cx: &App) -> bool {
        owner_has_keyboard(&self.keyboard_owner(cx), &self.focus, window, cx)
            || self.shown_panes().iter().any(|(lane, p)| {
                p.read(cx).focus_handle().contains_focused(window, cx)
                    || self
                        .overlay_on(lane)
                        .is_some_and(|o| o.read(cx).holds_focus(window, cx))
            })
    }

    /// Whether F6 is inert: the help, the settings drawer or the diff view holds the
    /// keyboard, or a keyboard reorder runs.
    fn region_cycling_blocked(&self, cx: &App) -> bool {
        self.overlays.help.is_some()
            || self.overlays.settings.is_some()
            || self.diff.is_some()
            || self.rail.read(cx).keyboard_drag_active(cx)
    }

    /// Whether `is` picks out any shown pane's handle.
    fn any_shown_pane(&self, cx: &App, is: impl Fn(&FocusHandle) -> bool) -> bool {
        self.shown_panes()
            .iter()
            .any(|(_, p)| is(p.read(cx).focus_handle()))
    }

    /// The stage's region name: the shown terminal's in focus view, "Terminals" in the grid.
    fn stage_name(&self, cx: &App) -> String {
        match (self.view(cx), self.target.worktree.as_deref()) {
            (View::Grid, _) => "Terminals".into(),
            (_, Some(wt)) => format!("Terminal: {wt}"),
            (_, None) => "Terminal".into(),
        }
    }

    /// Who should have the keyboard: the diff view while it is open, else the board in
    /// board view, else the shown pane, else the shell.
    fn keyboard_owner(&self, cx: &App) -> FocusHandle {
        if let Some(d) = &self.diff {
            gpui_kit::Focusable::focus_handle(d.view.read(cx), cx)
        } else if let (View::Board, Some(board)) = (self.view(cx), &self.board) {
            board.read(cx).focus_handle().clone()
        } else if let Some(handle) = self
            .target
            .lane
            .as_ref()
            .and_then(|l| self.overlay_on(&l.key))
            .and_then(|o| o.read(cx).transfer_focus().cloned())
        {
            // A transfer covers the pane: its Cancel (or the overlay) holds the keyboard.
            handle
        } else if let Some(pane) = self.visible_pane() {
            pane.read(cx).focus_handle().clone()
        } else {
            self.focus.clone()
        }
    }

    /// Show the board, the focus view or the grid, and remember it for the active
    /// project. Entering the board takes the keyboard from a pane.
    pub fn set_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.target.project.clone() {
            self.views.insert(p, view);
        }
        if view == self.view(cx) {
            return;
        }
        self.show_view(view, window, cx);
        self.refresh(window, cx);
    }

    /// Make `view` the one shown: the board learns whether it shows, and takes the
    /// keyboard when it does (from a pane, or from nothing at start).
    fn show_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        let active = window.is_window_active();
        self.model.update(cx, |m, cx| {
            m.set_window_active(active, cx);
            m.set_view(view, cx);
        });
        if view == View::Board {
            let board = self.ensure_board(cx);
            board.update(cx, |b, cx| b.set_shown(true, cx));
            let handle = self.keyboard_owner(cx);
            self.take_keyboard(&handle, window, cx);
        } else if let Some(board) = &self.board {
            board.update(cx, |b, cx| b.set_shown(false, cx));
        }
        self.sync_pane_overlay(window, cx);
    }

    /// Notify the worktrees that newly need input (`useAttention`'s `fire`): an OS
    /// notification, or in-app on a focused Mac and in runs that post none
    /// (`attention::route`). The store already decided which item the user is looking at
    /// (`suppressed`); a background project's shows only where OS notifications are on
    /// (`news_route`). A click selects the lane, which shows Focus (switching project for
    /// a background one).
    fn attention(&mut self, news: &[AttentionNews], cx: &mut Context<Self>) {
        let active = self.model.read(cx).app_focused();
        let (mac, os) = (cfg!(target_os = "macos"), self.os_notifications);
        for n in news {
            let Some(to) = news_route(n.background, n.suppressed, mac, active, os) else {
                continue;
            };
            match to {
                Route::Os => notify::post(cx, n),
                Route::InApp => AppModel::toast_attention(self.model.downgrade(), n, cx),
            }
        }
    }

    /// A rail lane was clicked: its project's view is Focus (now, when it is the active
    /// one; once switched to, otherwise).
    fn lane_selected(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.views.insert(key.to_string(), View::Focus);
        if self.target.project.as_deref() == Some(key) {
            self.set_view(View::Focus, window, cx);
        }
    }

    /// How a shown pane's output is drawn: `eager` when the window's paint is
    /// kicked, `vsync` otherwise (whatever `--present` asked for).
    #[cfg(any(test, feature = "perf"))]
    pub fn present_name(&self) -> &'static str {
        if self.eager.is_some() {
            PresentMode::Eager.name()
        } else {
            PresentMode::Vsync.name()
        }
    }

    /// The window closed: no pane may kick its handle again.
    fn stop_eager(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.eager.take() {
            e.close();
        }
        for held in &self.panes {
            held.pane.update(cx, |p, _| p.set_eager(None));
        }
    }

    /// The selected lane's pane, while it is shown: the pane that takes the keyboard.
    pub fn visible_pane(&self) -> Option<&Entity<TerminalPane>> {
        let lane = &self.target.lane.as_ref()?.key;
        self.shown.contains(lane).then(|| self.pane(lane))?
    }

    /// Every shown pane, in cell order.
    pub fn shown_panes(&self) -> Vec<(&str, &Entity<TerminalPane>)> {
        self.shown
            .iter()
            .filter_map(|l| Some((l.as_str(), self.pane(l)?)))
            .collect()
    }

    pub fn pane(&self, lane: &str) -> Option<&Entity<TerminalPane>> {
        self.panes.iter().find(|h| h.lane == lane).map(|h| &h.pane)
    }

    /// Whether every pane's stream has caught up with `mock`'s shell (see
    /// [`TerminalPane::caught_up`]): the mock the panes run on, whether the shell holds it
    /// as its mock or behind a live or isolated source.
    #[cfg(test)]
    pub fn streams_caught_up(&self, mock: &MockSource, cx: &gpui_kit::App) -> bool {
        self.panes.iter().all(|h| h.pane.read(cx).caught_up(mock))
    }

    #[cfg(any(test, feature = "perf"))]
    /// Open panes' lanes, least recently used first.
    pub fn lanes(&self) -> Vec<String> {
        self.panes.iter().map(|h| h.lane.clone()).collect()
    }

    /// Hook `observer` into every pane, open now or later.
    #[cfg(any(test, feature = "perf"))]
    pub fn observe_panes(&mut self, observer: Rc<dyn PaneObserver>, cx: &mut Context<Self>) {
        for h in &self.panes {
            let o = observer.clone();
            h.pane.update(cx, |p, _| p.observe(o));
        }
        self.pane_observers.push(observer);
    }

    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn target(&self) -> &FocusTarget {
        &self.target
    }

    /// Why the stage shows no pane, if it is in its error state.
    #[cfg(any(test, feature = "perf"))]
    pub fn stage_error(&self) -> Option<&str> {
        self.stage_error.as_deref()
    }

    /// The served terminals' start, while the panes run on a server.
    #[cfg(any(test, feature = "perf"))]
    pub fn server_start(&self) -> Option<serde_json::Value> {
        self.server.as_ref().map(|s| s.start_json().clone())
    }

    /// The served terminals' teardown, once it has run.
    #[cfg(any(test, feature = "perf"))]
    pub fn server_report(&self) -> Option<isolated::ServerReport> {
        self.server.as_ref().and_then(ServerHandle::report)
    }

    /// The server exited: unless it was torn down on purpose, show the
    /// error, close the panes and tear it down.
    fn server_exited(&mut self, cx: &mut Context<Self>) {
        let Some(server) = &self.server else {
            return;
        };
        if server.report().is_some() {
            return;
        }
        let e = server
            .check()
            .err()
            .unwrap_or_else(|| "the server exited".into());
        let label = server.label();
        eprintln!("keitora-app: the {label} failed: {e}");
        let mut text = format!("The {label} failed: {e}");
        if let Some(first) = text.get(..1) {
            text.replace_range(..1, &first.to_uppercase());
        }
        self.stage_error = Some(text);
        self.shutdown(cx);
        cx.notify();
    }

    /// The run's link opener (its recorder holds every request of a recording run).
    #[cfg(test)]
    pub fn link_openers(&self) -> &LinkOpeners {
        &self.links
    }

    #[cfg(test)]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// Whether F6 in a focused pane goes to its program ("Send F6 to terminal").
    #[cfg(test)]
    pub fn send_f6(&self) -> bool {
        self.send_f6
    }

    #[cfg(test)]
    pub fn hud(&self) -> Option<f32> {
        self.hud
    }

    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    /// The mock source, when the panes run on it.
    pub fn mock(&self) -> Option<&MockSource> {
        self.mock.as_ref()
    }

    #[cfg(any(test, feature = "screenshot"))]
    /// Settled for a screenshot: the shown pane (if any) is attached and sized, or the
    /// board has been read.
    pub fn settled(&self, cx: &App) -> bool {
        if let Some(d) = &self.diff {
            return d.view.read(cx).settled();
        }
        if self.view(cx) == View::Board {
            return self.board.as_ref().is_some_and(|b| b.read(cx).loaded());
        }
        self.shown_panes().iter().all(|(_, p)| p.read(cx).settled())
    }

    /// The rail's focus target or daemon state changed: show the selected lane's pane
    /// (creating it, and closing the least recently used past the cap), hide the rest,
    /// and pass on the daemon state and the lane's terminated state.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (target, daemon) = {
            let store = self.model.read(cx).store();
            (store.focus_target(), store.daemon_state())
        };
        // The diff view belongs to the active project: a switch away closes it (React).
        let diff_key = self
            .diff
            .as_ref()
            .map(|d| d.view.read(cx).key().to_string());
        if diff_key.is_some() && target.project != diff_key {
            self.close_diff(window, cx);
        }
        if let Some(key) = target
            .project
            .clone()
            .filter(|_| self.pending_diff.is_some())
        {
            if let Some(wt) = self.pending_diff.take() {
                self.open_diff(&key, &wt, window, cx);
            }
        }
        // A switch to another project keeps the old one's view and brings back the new
        // one's; a project seen for the first time (the first one included) starts in
        // the view on screen.
        if target.project != self.target.project {
            if let Some(old) = self.target.project.clone() {
                self.views.insert(old, self.view(cx));
            }
            if let Some(p) = target.project.clone() {
                let shown = self.view(cx);
                let v = *self.views.entry(p).or_insert(shown);
                if v != shown {
                    self.show_view(v, window, cx);
                }
            }
        }
        self.daemon = match daemon {
            Some(keitora_surfaces::DaemonState::Connected) => DaemonState::Connected,
            Some(keitora_surfaces::DaemonState::Disconnected) => DaemonState::Disconnected,
            Some(keitora_surfaces::DaemonState::NeverStarted) | None => DaemonState::NeverStarted,
        };
        // In the error state no pane opens: there is no server to open it on. In board
        // view none shows, and none takes the keyboard.
        let plan = if self.stage_error.is_none() {
            stage::plan(
                self.view(cx),
                target.worktree.as_deref(),
                &target.lanes,
                MAX_PANES,
            )
        } else {
            stage::StagePlan::default()
        };
        self.target = target;
        self.capped = plan.capped;
        let live = plan.live;
        // A pane that is leaving the stage with the keyboard gives it back.
        let lost_keyboard = self.shown.iter().any(|l| {
            !live.iter().any(|n| &n.key == l)
                && self
                    .pane(l)
                    .is_some_and(|p| p.read(cx).focus_handle().contains_focused(window, cx))
        });
        let before = self.visible_pane().map(|p| p.entity_id());
        let panes = self.acquire(&live, window, cx);
        for (lane, pane) in live.iter().zip(&panes) {
            pane.update(cx, |p, cx| p.set_terminated(lane.terminated, cx));
        }
        // Recovery first: a pane recovery holds stays quiet when the daemon drops.
        self.push_recovery(cx);
        self.push_daemon(cx);
        self.shown = live.iter().map(|l| l.key.clone()).collect();
        // Every shown pane is visible before any takes the keyboard (showing opens it).
        for h in &self.panes {
            let on = self.shown.contains(&h.lane);
            h.pane.update(cx, |p, cx| p.set_visible(on, cx));
        }
        self.push_active(cx);
        // The keyboard moves to the selected pane when it is newly shown or the view
        // changed (as the earlier TypeScript stage focused xterm), not when another lane comes or
        // goes; unless the diff view covers the stage (it keeps the keyboard until it
        // closes).
        let after = self.visible_pane().map(|p| p.entity_id());
        let view_changed = self.shown_view != self.view(cx);
        self.shown_view = self.view(cx);
        // Entering the grid brings the selected pane's row into view (the stage only
        // scrolls when it is too short for two rows).
        if view_changed && self.view(cx) == View::Grid {
            if let Some(i) = self
                .target
                .lane
                .as_ref()
                .and_then(|l| self.shown.iter().position(|k| *k == l.key))
            {
                self.grid_scroll.scroll_to_item(i / 2);
            }
        }
        // Composed for the lanes now shown, before the keyboard moves.
        self.sync_pane_overlay(window, cx);
        if after.is_some() && (after != before || view_changed || lost_keyboard) {
            let handle = self.keyboard_owner(cx);
            self.take_keyboard(&handle, window, cx);
        }
        cx.notify();
    }

    /// The panes for `live`, in order. Panes the stage already has are kept first; then the
    /// missing ones are created, each closing the least recently used pane that isn't
    /// shown while at the cap, so a shown pane is never closed to make room for another.
    /// (A grid pane the user clicks into, perhaps not the selected one, is touched as it
    /// is clicked.)
    fn acquire(
        &mut self,
        live: &[StageLane],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Entity<TerminalPane>> {
        for lane in live {
            self.touch(&lane.key);
        }
        for lane in live {
            if self.pane(&lane.key).is_none() {
                while self.panes.len() >= MAX_PANES {
                    let Some(i) = evictable(&self.panes, live) else {
                        break;
                    };
                    self.close_held(i, cx);
                }
                self.create_pane(lane, window, cx);
            }
        }
        // The selected lane's pane is the most recently used of all.
        if let Some(key) = self.target.lane.as_ref().map(|l| l.key.clone()) {
            self.touch(&key);
        }
        live.iter()
            .filter_map(|l| self.pane(&l.key).cloned())
            .collect()
    }

    /// Make `lane`'s pane, if it has one, the most recently used.
    fn touch(&mut self, lane: &str) {
        if let Some(i) = self.panes.iter().position(|h| h.lane == lane) {
            let held = self.panes.remove(i);
            self.panes.push(held);
            self.panes_added += 1;
        }
    }

    /// Close the pane at `i`, to stay under the cap; the mock keeps its output.
    fn close_held(&mut self, i: usize, cx: &mut Context<Self>) {
        // Its subscription goes with it.
        let old = self.panes.remove(i);
        old.pane.update(cx, |p, _| p.shutdown());
        if let Some(src) = &self.source {
            src.close(&old.lane);
        }
        Self::unmount(&old.session, cx);
        self.evicted.insert(old.lane);
    }

    /// Create the pane for `lane`, the most recently used.
    fn create_pane(&mut self, lane: &StageLane, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &self.mock {
            m.set_script(&lane.key, demo_script(&lane.project, &lane.worktree));
        }
        let weak = self.source.as_ref().map_or_else(
            || std::sync::Weak::<MockSource>::new() as std::sync::Weak<dyn TerminalSource>,
            Arc::downgrade,
        );
        let config = PaneConfig {
            font_size: self.font_size,
            theme: self.theme,
            metrics: self.metrics,
            // Only the mock keeps a lane's output across a close; a Scratch pane is
            // closed for good.
            reattach: self.mock.is_some() && self.evicted.contains(&lane.key),
            clip_dir: self.clip_dir.clone(),
            links: self.links.clone(),
            // Read as each pane opens: a change applies to panes opened after it.
            history_rows: self.state.load_snapshot_history_rows(),
        };
        let key = lane.key.clone();
        let pane = cx.new(|cx| TerminalPane::new(key.clone(), weak, config, cx));
        if let Some(eager) = self.eager.clone() {
            pane.update(cx, |p, _| p.set_eager(Some(eager)));
        }
        #[cfg(any(test, feature = "perf"))]
        for o in &self.pane_observers {
            let o = o.clone();
            pane.update(cx, |p, _| p.observe(o));
        }
        // A request acts on the lane of the pane that asked, which in the grid need not
        // be the selected one.
        // Its status goes to the overlay store under its own session (hidden panes change
        // status too).
        let resolved = self.resolved_of(lane, cx);
        let session = transfer_key(&resolved, &lane.worktree);
        let (project, worktree) = (lane.project.clone(), lane.worktree.clone());
        let (heard_lane, heard_session) = (key.clone(), session.clone());
        let heard_resolved = resolved.clone();
        let sub = cx.subscribe_in(
            &pane,
            window,
            move |this, _, req: &PaneRequest, window, cx| match *req {
                PaneRequest::RecoveryFocus | PaneRequest::RecoveryStartFresh => {
                    this.recovery_request(&heard_resolved, &worktree, *req, cx)
                }
                _ => this.pane_request(
                    &project,
                    &worktree,
                    (&heard_lane, &heard_session),
                    *req,
                    window,
                    cx,
                ),
            },
        );
        // Every new pane starts attaching; its own first status fires before this
        // subscription exists.
        if let Some(store) = crate::pane_overlay_store::store_opt(cx) {
            let s = session.clone();
            store.update(cx, |st, cx| st.mounted(&s, true, Status::Attaching, cx));
        }
        self.panes_added += 1;
        self.panes.push(Held {
            lane: key,
            session,
            resolved,
            worktree: lane.worktree.clone(),
            pane,
            _sub: sub,
        });
        // A new pane starts where recovery has its session.
        self.push_recovery(cx);
    }

    /// `lane`'s project, resolved (as the backend and recovery key its sessions).
    fn resolved_of(&self, lane: &StageLane, cx: &App) -> String {
        self.model
            .read(cx)
            .store()
            .resolved_of(lane)
            .unwrap_or_else(|| lane.project.clone())
    }

    /// `lane`'s session key, as the pane overlay store keys it.
    fn session_of(&self, lane: &StageLane, cx: &App) -> String {
        transfer_key(&self.resolved_of(lane, cx), &lane.worktree)
    }

    fn push_daemon(&mut self, cx: &mut Context<Self>) {
        let daemon = self.daemon;
        for h in &self.panes {
            h.pane.update(cx, |p, cx| p.set_daemon(daemon, cx));
        }
    }

    /// Give each pane where recovery has its session, from the rail's recovery snapshot:
    /// its state, what a recovering pane says, and whether recovery holds an entry for it.
    fn push_recovery(&mut self, cx: &mut Context<Self>) {
        let healthy;
        let model = self.model.read(cx);
        let info = match model.store().recovery() {
            Some(info) => info,
            None => {
                healthy = keitora_surfaces::DaemonRecovery::healthy();
                &healthy
            }
        };
        let per_pane: Vec<_> = self
            .panes
            .iter()
            .map(|h| {
                let item = recovery_item(info, &h.resolved, &h.worktree);
                let state = pane_recovery_state_of(info, item, &h.resolved, &h.worktree);
                (state, recovery_pane_message(info, item), item.is_some())
            })
            .collect();
        for (h, (state, message, has_item)) in self.panes.iter().zip(per_pane) {
            h.pane
                .update(cx, |p, cx| p.set_recovery(state, message, has_item, cx));
        }
    }

    /// Tell each pane whether it is the selected lane's shown pane (a suspended session
    /// resumes when its pane becomes it).
    fn push_active(&mut self, cx: &mut Context<Self>) {
        let selected = self.target.lane.as_ref().map(|l| l.key.clone());
        for h in &self.panes {
            let active = selected.as_ref() == Some(&h.lane) && self.shown.contains(&h.lane);
            h.pane.update(cx, |p, cx| p.set_active(active, cx));
        }
    }

    /// A pane's Resume (or a click on its suspended overlay, or its becoming active)
    /// resumes its session ahead of the queue; its Start fresh goes to the rail, which asks
    /// first.
    fn recovery_request(
        &mut self,
        resolved: &str,
        worktree: &str,
        req: PaneRequest,
        cx: &mut Context<Self>,
    ) {
        let (resolved, worktree) = (resolved.to_string(), worktree.to_string());
        match req {
            PaneRequest::RecoveryFocus => self
                .model
                .update(cx, |m, cx| m.recovery_focus(resolved, worktree, cx)),
            PaneRequest::RecoveryStartFresh => self
                .model
                .update(cx, |m, cx| m.recovery_start_fresh(resolved, worktree, cx)),
            _ => {}
        }
    }

    /// Tell the pane overlay store a session's pane closed.
    fn unmount(session: &str, cx: &mut Context<Self>) {
        if let Some(store) = crate::pane_overlay_store::store_opt(cx) {
            store.update(cx, |st, cx| {
                st.mounted(session, false, Status::Attaching, cx)
            });
        }
    }

    /// A pane's overlay asked for something only the rail can do, or its status changed.
    fn pane_request(
        &mut self,
        project: &str,
        worktree: &str,
        (lane, session): (&str, &str),
        req: PaneRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match req {
            PaneRequest::Status(status) => {
                #[cfg(test)]
                {
                    self.status_events += 1;
                }
                if let Some(store) = crate::pane_overlay_store::store_opt(cx) {
                    store.update(cx, |st, cx| st.status(session, status, cx));
                }
                if self.shown.iter().any(|l| l == lane) {
                    self.sync_pane_overlay(window, cx);
                }
            }
            PaneRequest::Launch { fresh } => {
                self.model.clone().update(cx, |m, cx| {
                    m.lane_action(project, Some(worktree), PendingAction::Launch { fresh }, cx)
                });
            }
            PaneRequest::Restart { fresh } => {
                self.model.clone().update(cx, |m, cx| {
                    m.lane_action(
                        project,
                        Some(worktree),
                        PendingAction::Restart { fresh },
                        cx,
                    )
                });
            }
            PaneRequest::Retry => self.model.clone().update(cx, |m, cx| m.refresh_daemon(cx)),
            PaneRequest::UpdateAgent(cli) => self.open_agent_update(cli, window, cx),
            // Routed to `recovery_request` by the pane's subscription.
            PaneRequest::RecoveryFocus | PaneRequest::RecoveryStartFresh => {}
        }
    }

    /// The app's look changed: the terminals take its palette unless a flag pinned one.
    fn follow_app_theme(&mut self, cx: &mut Context<Self>) {
        let Some(app) = cx.try_global::<AppTheme>().copied() else {
            return;
        };
        if !self.theme_pinned {
            self.set_terminal_theme(theme_or_default(app.key.terminal_key()), cx);
        }
    }

    /// Swap every pane's terminal palette (no re-attach); new panes open in it.
    pub fn set_terminal_theme(&mut self, theme: &'static TerminalTheme, cx: &mut Context<Self>) {
        if self.theme.key == theme.key {
            return;
        }
        self.theme = theme;
        for h in &self.panes {
            h.pane.update(cx, |p, cx| p.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// The terminal palette new panes open in.
    #[cfg(test)]
    pub fn terminal_theme(&self) -> &'static TerminalTheme {
        self.theme
    }

    /// Apply a zoom to every pane, show the readout, and save it.
    pub fn zoom(&mut self, zoom: FontZoom, cx: &mut Context<Self>) {
        self.set_font_size(zoom_font_size(self.font_size, zoom), cx);
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = clamp_font_size(size);
        self.font_size = size;
        for h in &self.panes {
            h.pane.update(cx, |p, cx| p.set_font_size(size, cx));
        }
        if let Err(e) = self.state.save_font_size(size) {
            eprintln!("keitora-app: could not save the font size: {e}");
        }
        if let Some((drawer, _)) = &self.overlays.settings {
            drawer.update(cx, |d, cx| d.set_font_size(size, cx));
        }
        self.hud = Some(size);
        self.hud_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HUD_TIME).await;
            let _ = this.update(cx, |s, cx| {
                s.hud = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Close every pane and drop the source (which closes its Scratch panes) before the
    /// window goes; then tear down the server, if the panes ran on one.
    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        for h in self.panes.drain(..).collect::<Vec<_>>() {
            h.pane.update(cx, |p, _| p.shutdown());
            if let Some(src) = &self.source {
                src.close(&h.lane);
            }
            Self::unmount(&h.session, cx);
        }
        // No window here: the overlays just go (the stage shows its error or nothing).
        self.pane_overlays.clear();
        self.overlay_focus.clear();
        self.shown.clear();
        self.capped.clear();
        self.source = None;
        self.watch = None;
        if let Some(server) = &self.server {
            server.teardown();
        }
    }

    fn modifiers_changed(&mut self, m: &Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        // The rail hears its own while it has focus; from a pane, pass them on so the
        // lane numbers show wherever the keyboard is.
        let rail_focused = self
            .rail
            .read(cx)
            .focus_handle()
            .contains_focused(window, cx);
        if !rail_focused {
            let m = *m;
            self.rail.update(cx, |r, cx| r.modifiers_changed(&m, cx));
        }
    }

    /// The banner stack (the keyboard demos, render-count tests).
    #[cfg(any(test, feature = "screenshot"))]
    pub fn banners(&self) -> &Entity<BannerStack> {
        &self.banners
    }

    /// The selected pane's overlays, while they show anything.
    #[cfg(test)]
    pub fn pane_overlays(&self) -> Option<&Entity<PaneOverlays>> {
        self.overlay_on(&self.target.lane.as_ref()?.key)
    }

    /// `lane`'s overlays, while it is shown and they show anything.
    #[cfg(test)]
    pub fn pane_overlays_on(&self, lane: &str) -> Option<&Entity<PaneOverlays>> {
        self.overlay_on(lane)
    }

    fn overlay_on(&self, lane: &str) -> Option<&Entity<PaneOverlays>> {
        self.pane_overlays
            .iter()
            .find(|o| o.lane == lane)
            .map(|o| &o.view)
    }

    /// `lane`'s overlays drawn cached over its pane (no child when there are none).
    fn overlay_child(&self, lane: &str) -> Option<gpui_kit::AnyElement> {
        self.overlay_on(lane)
            .map(|o| crate::a11y::cached_view(o.clone(), pane_overlays::cached_style(), self.a11y))
    }

    /// Renders so far (the zero-work tests' non-vacuity check).
    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    /// Status events heard from the panes so far.
    #[cfg(test)]
    pub fn status_events(&self) -> u64 {
        self.status_events
    }

    /// Compose what each shown pane draws over its terminal and mount, update or drop its
    /// overlay view. Runs on the store's notify, the rail's drive and focus changes, a
    /// shown pane's status changes and view switches: never per pane batch or frame.
    fn sync_pane_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hand_panes_their_launches(cx);
        // Read before a view can go: afterwards nothing could say the keyboard was on it.
        let was_on: Vec<String> = self
            .pane_overlays
            .iter()
            .filter(|o| o.view.read(cx).holds_focus(window, cx))
            .map(|o| o.lane.clone())
            .collect();
        self.compose_pane_overlays(window, cx);
        self.push_notices(cx);
        self.follow_transfer_focus(&was_on, window, cx);
    }

    /// Every held pane (shown or not) gets its session's last failed launch from the pane
    /// overlay store: only when those changed, or the set of panes did.
    fn hand_panes_their_launches(&mut self, cx: &mut Context<Self>) {
        let Some(store) = crate::pane_overlay_store::store_opt(cx) else {
            return;
        };
        let seen = (store.read(cx).launch_failures_gen(), self.panes_added);
        if self.launches_seen == Some(seen) {
            return;
        }
        self.launches_seen = Some(seen);
        let launches: Vec<_> = {
            let st = store.read(cx);
            self.panes
                .iter()
                .map(|h| (h.pane.clone(), st.launch_failure(&h.session).cloned()))
                .collect()
        };
        for (pane, launch) in launches {
            pane.update(cx, |p, cx| p.set_launch(launch, cx));
        }
    }

    /// Give each shown pane its session's resume notice line from the pane overlay store
    /// (read for the shown panes only); a hidden pane, or any pane under the board, holds
    /// none. The store takes a line down when it expires, is replaced or its session ends.
    fn push_notices(&mut self, cx: &mut Context<Self>) {
        let store = crate::pane_overlay_store::store_opt(cx);
        let stage = self.view(cx) != View::Board && self.stage_error.is_none();
        for h in &self.panes {
            let notice = match &store {
                Some(store) if stage && self.shown.contains(&h.lane) => store
                    .read(cx)
                    .resume_notice(&h.session)
                    .map(|l| gpui_kit::SharedString::from(l.to_string())),
                _ => None,
            };
            h.pane.update(cx, |p, cx| p.set_notice(notice, cx));
        }
    }

    /// The keyboard follows each shown transfer: when one appears, changes phase, gains or
    /// loses its Cancel, or goes, the keyboard moves to that lane's owner if it was on that
    /// lane's overlay or pane (or the transfer just appeared on the selected lane). The
    /// owner order keeps the diff view, the help and open dialogs in charge.
    fn follow_transfer_focus(
        &mut self,
        was_on: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now: HashMap<String, (EntryPhase, bool)> = self
            .pane_overlays
            .iter()
            .filter_map(|o| {
                let e = o.view.read(cx).spec().transfer.as_ref()?;
                let cancel = transfer_overlay_view(e, 0).cancel.is_some();
                Some((o.lane.clone(), (e.phase, cancel)))
            })
            .collect();
        if now == self.overlay_focus {
            return;
        }
        let selected = self.target.lane.as_ref().map(|l| l.key.clone());
        let lanes: Vec<String> = now
            .keys()
            .chain(self.overlay_focus.keys())
            .filter(|l| now.get(*l) != self.overlay_focus.get(*l))
            .cloned()
            .collect();
        let before = std::mem::replace(&mut self.overlay_focus, now);
        for lane in lanes {
            let appeared = !before.contains_key(&lane) && self.overlay_focus.contains_key(&lane);
            let on_pane = self
                .pane(&lane)
                .is_some_and(|p| p.read(cx).focus_handle().is_focused(window));
            let mine = was_on.contains(&lane) || on_pane;
            if mine || (appeared && selected.as_deref() == Some(lane.as_str())) {
                let handle = self.lane_owner(&lane, cx);
                self.take_keyboard(&handle, window, cx);
            }
        }
    }

    /// Who should have the keyboard for `lane`: the diff view while it is open, else the
    /// board in board view, else `lane`'s transfer overlay, else its pane.
    fn lane_owner(&self, lane: &str, cx: &App) -> FocusHandle {
        if self.diff.is_some() || self.view(cx) == View::Board {
            return self.keyboard_owner(cx);
        }
        if let Some(h) = self
            .overlay_on(lane)
            .and_then(|o| o.read(cx).transfer_focus().cloned())
        {
            return h;
        }
        match self.pane(lane) {
            Some(p) => p.read(cx).focus_handle().clone(),
            None => self.keyboard_owner(cx),
        }
    }

    /// Compose every shown pane's overlays and mount, update or drop their views.
    fn compose_pane_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::pane_overlay_store::store_opt(cx);
        let lanes: Vec<StageLane> = match &store {
            Some(_) if self.view(cx) != View::Board && self.stage_error.is_none() => self
                .target
                .lanes
                .iter()
                .filter(|l| self.shown.contains(&l.key))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let mut next = Vec::new();
        let mut old = std::mem::take(&mut self.pane_overlays);
        let mut changed = false;
        for lane in &lanes {
            let Some(store) = &store else { break };
            let session = self.session_of(lane, cx);
            let drive = self.model.read(cx).store().pane_drive(lane);
            let (spec, clock) = {
                let st = store.read(cx);
                let transfer = st.transfer(&session).cloned();
                let restart_mark = st.restart_mark(&session);
                let version = restart_mark
                    .and_then(|(cli, _)| st.version(cli))
                    .map(str::to_string);
                let spec = compose(&PaneOverlayInputs {
                    drive: drive.as_ref(),
                    transfer: transfer.as_ref(),
                    prompted: st.prompted(&session),
                    restart_mark,
                    version: version.as_deref(),
                    status: st.pane_status(&session),
                });
                (spec, st.clock())
            };
            if spec.is_empty() {
                continue;
            }
            match old.iter().position(|o| o.lane == lane.key) {
                Some(i) => {
                    let o = old.remove(i);
                    o.view.update(cx, |v, cx| v.set_spec(spec, cx));
                    next.push(o);
                }
                // One view per shown lane: each gets its own ids and state.
                None => {
                    let key = lane.key.clone();
                    let view = cx.new(|cx| PaneOverlays::new(key.clone(), spec, clock, cx));
                    let heard = key.clone();
                    let sub = cx.subscribe_in(
                        &view,
                        window,
                        move |this, _, ev: &PaneOverlaysEvent, window, cx| {
                            this.pane_overlay_event(&heard, *ev, window, cx)
                        },
                    );
                    next.push(LaneOverlays {
                        lane: key,
                        view,
                        _sub: sub,
                    });
                    changed = true;
                }
            }
        }
        changed |= !old.is_empty();
        self.pane_overlays = next;
        if changed {
            cx.notify();
        }
    }

    /// A click on `lane`'s overlays.
    fn pane_overlay_event(
        &mut self,
        lane: &str,
        ev: PaneOverlaysEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lane) = self.target.lanes.iter().find(|l| l.key == lane).cloned() else {
            return;
        };
        let resolved = self
            .model
            .read(cx)
            .store()
            .resolved_of(&lane)
            .unwrap_or_else(|| lane.project.clone());
        match ev {
            PaneOverlaysEvent::Drive(action) => {
                let driver = self
                    .model
                    .read(cx)
                    .store()
                    .pane_drive(&lane)
                    .map_or_else(|| "the driver".to_string(), |d| d.driver);
                self.model.clone().update(cx, |m, cx| {
                    m.drive_action(&resolved, &lane.worktree, action.menu_item(), driver, cx)
                });
            }
            PaneOverlaysEvent::UpdateNow(cli) => self.open_agent_update(cli, window, cx),
            PaneOverlaysEvent::DismissPrompt
            | PaneOverlaysEvent::RestartNow
            | PaneOverlaysEvent::DismissRestart
            | PaneOverlaysEvent::CancelTransfer => {
                let Some(store) = crate::pane_overlay_store::store_opt(cx) else {
                    return;
                };
                let session = self.session_of(&lane, cx);
                store.update(cx, |st, cx| match ev {
                    PaneOverlaysEvent::DismissPrompt => st.dismiss_prompt(&session, cx),
                    PaneOverlaysEvent::RestartNow => st.restart_now(&session, cx),
                    PaneOverlaysEvent::CancelTransfer => st.cancel(&session, cx),
                    _ => {
                        st.take_restart(&session, cx);
                    }
                });
            }
        }
    }

    /// The perf overlay, while open.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn perf_overlay(&self) -> Option<&Entity<PerfOverlay>> {
        self.overlays.perf.as_ref().map(|(p, _)| p)
    }

    /// The keybinding help, while open.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn help_overlay(&self) -> Option<&Entity<HelpOverlay>> {
        self.overlays.help.as_ref().map(|(h, _)| h)
    }

    #[cfg(test)]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Open the keybinding help (it takes the keyboard); nothing when it is open.
    pub fn open_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.help.is_some() {
            return;
        }
        let help = cx.new(|cx| HelpOverlay::new(window, cx));
        let sub = cx.subscribe_in(
            &help,
            window,
            |this, _, ev: &HelpEvent, window, cx| match ev {
                HelpEvent::Close => this.close_help(window, cx),
            },
        );
        self.overlays.help = Some((help, sub));
        cx.notify();
    }

    /// `?`: open the help, or close it.
    pub fn toggle_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlays.help.is_some() {
            self.close_help(window, cx);
        } else {
            self.open_help(window, cx);
        }
    }

    /// Close the help and give the keyboard back: to what had it, while that is still
    /// live and inside the shell (a pane closed meanwhile isn't), else to the shell.
    pub fn close_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((help, _)) = self.overlays.help.take() else {
            return;
        };
        let previous = help.read(cx).previous().and_then(|h| h.upgrade());
        match previous {
            Some(h) if self.focus.contains(&h, window) => window.focus(&h, cx),
            _ => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// The settings drawer, while open.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn settings_drawer(&self) -> Option<&Entity<SettingsDrawer>> {
        self.overlays.settings.as_ref().map(|(d, _)| d)
    }

    /// Open the settings drawer at `section` (it takes the keyboard); when it is open,
    /// only the section changes.
    pub fn open_settings(
        &mut self,
        section: keitora_surfaces::SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((drawer, _)) = &self.overlays.settings {
            drawer.update(cx, |d, cx| d.open_at(section, cx));
            return;
        }
        let src = crate::settings::Sources {
            model: self.model.clone(),
            deps: self.deps.clone(),
            banners: self.banners.clone(),
            keitora: self.keitora.clone(),
            state: self.state.clone(),
        };
        let (size, send_f6) = (self.font_size, self.send_f6);
        let drawer = cx.new(|cx| SettingsDrawer::new(src, section, size, send_f6, window, cx));
        let sub = cx.subscribe_in(
            &drawer,
            window,
            |this, _, ev: &SettingsEvent, window, cx| match ev {
                SettingsEvent::Close => this.close_settings(window, cx),
                SettingsEvent::Zoom(z) => this.zoom(*z, cx),
                SettingsEvent::SendF6(on) => this.send_f6 = *on,
            },
        );
        self.overlays.settings = Some((drawer, sub));
        cx.notify();
    }

    /// The agent update banner's `update`: the AgentUpdate dialog for `cli`, unless one is
    /// already open or waiting.
    pub fn open_agent_update(&mut self, cli: CliKind, window: &mut Window, cx: &mut Context<Self>) {
        let host = crate::dialog::Host::for_window(window, cx);
        if let Some((token, _)) = &self.agent_update {
            if host.holds(*token) {
                return;
            }
        }
        let (banners, agent_updates) = (
            self.banners.clone(),
            Arc::clone(&self.keitora.agent_updates),
        );
        self.agent_update = Some(crate::dialog::agent_update::open(
            &host,
            cli,
            &banners,
            agent_updates,
            self.agent_update_asks,
            cx,
        ));
    }

    /// The agent update dialog's flow, while it is up.
    #[cfg(test)]
    pub fn agent_update_dialog(&self, host: &crate::dialog::Host) -> Option<Entity<AgentUpdate>> {
        let (token, flow) = self.agent_update.as_ref()?;
        host.holds(*token).then(|| flow.clone())
    }

    /// Whether the agent update dialog asks to stop live sessions first.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn set_agent_update_asks(&mut self, asks: bool) {
        self.agent_update_asks = asks;
    }

    #[cfg(test)]
    pub(crate) fn agent_update_asks(&self) -> bool {
        self.agent_update_asks
    }

    /// Close the drawer and give the keyboard back: to what had it, while that is still
    /// live and inside the shell (a pane closed meanwhile isn't), else to the shell.
    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((drawer, _)) = self.overlays.settings.take() else {
            return;
        };
        let previous = drawer.read(cx).previous().and_then(|h| h.upgrade());
        match previous {
            Some(h) if self.focus.contains(&h, window) => window.focus(&h, cx),
            _ => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// Open the perf overlay, or close it (dropping it releases its lease). The rail's
    /// perf button follows.
    pub fn toggle_perf(&mut self, cx: &mut Context<Self>) {
        if self.overlays.perf.take().is_none() {
            let keitora = self.keitora.clone();
            let perf = cx.new(|cx| PerfOverlay::new(keitora, cx));
            let sub = cx.subscribe(&perf, |this, _, ev: &PerfOverlayEvent, cx| match ev {
                PerfOverlayEvent::Close => this.toggle_perf(cx),
                PerfOverlayEvent::FocusSession { project, worktree } => {
                    this.focus_session(project, worktree, cx)
                }
            });
            self.overlays.perf = Some((perf, sub));
        }
        let open = self.overlays.perf.is_some();
        self.rail.update(cx, |r, cx| r.set_perf_open(open, cx));
        cx.notify();
    }

    /// Focus a Session named by its resolved project (the earlier `App` component: the group whose resolved
    /// name matches, then `selectLane`, which switches project when needed). An unknown
    /// project does nothing.
    pub fn focus_session(&mut self, project: &str, worktree: &str, cx: &mut Context<Self>) {
        let Some(key) = self.model.read(cx).store().key_for_resolved(project) else {
            return;
        };
        self.model
            .clone()
            .update(cx, |m, cx| m.select_lane(&key, worktree, cx));
    }

    /// What the keymap's rules read now. `selected` and the lanes come from the ready
    /// project only: mid-switch the rail still names the old project's worktree.
    fn key_parts(&self, cx: &App) -> KeyParts {
        let rail = self.model.read(cx).store();
        KeyParts {
            view: self.view(cx),
            selected: rail.focus_target().worktree,
            available: rail.available_lanes(),
            has_selected_card: self
                .board
                .as_ref()
                .is_some_and(|b| b.read(cx).has_selected_card()),
            projects: rail.project_keys(),
            active_project: rail.active_key().unwrap_or_default(),
        }
    }

    /// Run a keymap command, as React's `useKeybindings` runs a matched binding: when its
    /// rule holds, apply what it asks for. The chord is consumed either way.
    pub fn run_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.rail.update(cx, |r, cx| r.other_key(cx));
        let parts = self.key_parts(cx);
        let ctx = parts.ctx();
        if !cmd.when(&ctx) {
            return;
        }
        let Some(effect) = cmd.run(&ctx) else {
            return;
        };
        match effect {
            Effect::Select(name) => self
                .model
                .update(cx, |m, cx| m.select_active_lane(&name, false, cx)),
            Effect::SelectAndFocus(name) => self
                .model
                .update(cx, |m, cx| m.select_active_lane(&name, true, cx)),
            Effect::OpenDiff(name) => {
                let open = self.diff.as_ref().is_some_and(|d| {
                    let v = d.view.read(cx);
                    v.key() == parts.active_project && v.worktree() == name
                });
                if !open {
                    self.open_diff(&parts.active_project, &name, window, cx);
                }
            }
            Effect::SwitchProject(key) => self
                .model
                .update(cx, |m, cx| m.switch_project(&key, false, cx)),
            Effect::FontIncrease => self.zoom(FontZoom::In, cx),
            Effect::FontDecrease => self.zoom(FontZoom::Out, cx),
            Effect::FontReset => self.zoom(FontZoom::Reset, cx),
            Effect::TogglePerf => self.toggle_perf(cx),
            Effect::ToggleHelp => self.toggle_help(window, cx),
            Effect::OpenCardMenu => {
                if let Some(board) = self.board.clone() {
                    board.update(cx, |b, cx| b.dispatch_selected(window, cx));
                }
            }
        }
    }

    /// The grid (`.stage.grid`): the shown panes two to a row, the rows sharing the
    /// stage's height but never under [`GRID_MIN_ROW`] (then the stage scrolls), an odd
    /// last pane alone in the left cell; and under them the lanes past the pane cap, each
    /// a chip that selects its lane (in Focus, as a rail click does).
    fn grid(&self, t: &RailTheme, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let shell = cx.weak_entity();
        let cell = |lane: &str, pane: &Entity<TerminalPane>| {
            // A click into a pane makes it the most recently used: the one the user is
            // typing in is the last to close when the cap needs room.
            let (shell, key) = (shell.clone(), lane.to_string());
            pane_frame(ids::grid_cell(lane), pane.clone(), t, self.a11y)
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = shell.update(cx, |s, _| s.touch(&key));
                })
                // Each grid pane draws its own overlays (none: no child).
                .children(self.overlay_child(lane))
                .test_support()
        };
        let shown = self.shown_panes();
        let rows = shown.chunks(2).map(|pair| {
            let spacer = (pair.len() == 1).then(|| div().flex_1().min_w_0());
            div()
                .flex()
                .flex_1()
                .min_h(px(GRID_MIN_ROW))
                .gap(px(GRID_GAP))
                .children(pair.iter().map(|(lane, pane)| cell(lane, pane)))
                .children(spacer)
        });
        let model = self.model.clone().downgrade();
        let chips = self.capped.iter().map(|lane| {
            let (project, worktree) = (lane.project.clone(), lane.worktree.clone());
            let model = model.clone();
            div()
                .id(ids::grid_capped(&lane.key))
                .px(px(8.))
                .py(px(2.))
                .rounded_full()
                .border_1()
                .border_color(hsla(t.line))
                .text_color(hsla(t.tx1))
                .cursor_pointer()
                .hover(|s| s.bg(hsla(t.bg2)))
                .child(lane.worktree.clone())
                .on_click(move |_, _, cx| {
                    let _ = model.update(cx, |m, cx| m.select_lane(&project, &worktree, cx));
                })
                .test_support()
                .test_text(lane.worktree.clone())
        });
        let capped = (!self.capped.is_empty()).then(|| {
            div()
                .id(ids::GRID_CAPPED)
                .flex()
                .flex_wrap()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .child(div().text_color(hsla(t.tx2)).child("past the pane cap"))
                .children(chips)
                .test_support()
        });
        div()
            .id(ids::GRID)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap(px(GRID_GAP))
            .overflow_y_scroll()
            .track_scroll(&self.grid_scroll)
            .children(rows)
            .children(capped)
            .test_support()
            .into_any_element()
    }
}

/// The frame around a stage pane (`.pane`): a 1px border, 8px radius and `bg-0`, with the
/// pane drawn cached so its output never re-renders anything else.
fn pane_frame(
    id: gpui_kit::SharedString,
    pane: Entity<TerminalPane>,
    t: &RailTheme,
    a11y: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .relative()
        .border_1()
        .border_color(hsla(t.line))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(hsla(t.bg0))
        .child(crate::a11y::cached_view(
            pane,
            StyleRefinement::default().size_full(),
            a11y,
        ))
}

/// Owned inputs for [`KeyCtx`].
struct KeyParts {
    view: View,
    selected: Option<String>,
    available: Vec<String>,
    has_selected_card: bool,
    projects: Vec<String>,
    active_project: String,
}

impl KeyParts {
    fn ctx(&self) -> KeyCtx<'_> {
        KeyCtx {
            view: self.view,
            selected: self.selected.as_deref(),
            available: &self.available,
            has_selected_card: self.has_selected_card,
            projects: &self.projects,
            active_project: &self.active_project,
        }
    }
}

/// One listener per keymap action, each running its command.
macro_rules! on_commands {
    ($el:expr, $cx:expr, $($action:ty => $cmd:expr),* $(,)?) => {
        $el$(.on_action($cx.listener(|this, _: &$action, window, cx| {
            this.run_command($cmd, window, cx)
        })))*
    };
}

impl Render for FocusShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        crate::startup_phases::stamp_first_root_render();
        self.a11y = crate::a11y::uncached(window, cx);
        let t = *RailTheme::of(cx);
        let shell = cx.weak_entity();
        let on_view: OnView = std::rc::Rc::new(move |v, window, cx| {
            let _ = shell.update(cx, |s, cx| s.set_view(v, window, cx));
        });
        let grid =
            (self.view(cx) == View::Grid && !self.shown.is_empty()).then(|| self.grid(&t, cx));
        let pane = self
            .visible_pane()
            .cloned()
            .filter(|_| grid.is_none())
            .map(|pane| {
                pane_frame(ids::STAGE_PANE.into(), pane, &t, self.a11y)
                    .min_h_0()
                    // Nothing to show: no child at all.
                    .children(
                        self.target
                            .lane
                            .as_ref()
                            .and_then(|l| self.overlay_child(&l.key)),
                    )
                    .test_support()
            });
        let hud = self.hud.map(|size| {
            div()
                .id(ids::ZOOM_HUD)
                .absolute()
                .top(px(20.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .rounded_full()
                        .bg(hsla(t.bg2))
                        .border_1()
                        .border_color(hsla(t.line))
                        .text_size(px(12.))
                        .text_color(hsla(t.tx1))
                        .child(format!("{} px", size as u32)),
                )
                .test_support()
        });
        let error = self.stage_error.clone().map(|e| {
            div()
                .id(ids::STAGE_ERROR)
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .text_color(hsla(t.tx1))
                .child(e.clone())
                .test_support()
                .test_text(e)
        });
        let stage = div()
            .id(ids::STAGE)
            .role(Role::Region)
            .aria_label(self.stage_name(cx))
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(8.))
            .bg(hsla(t.bg0))
            .children(error)
            .children(pane)
            .children(grid)
            .children(hud)
            .test_support();
        let root = div()
            .id(ids::FOCUS_SHELL)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseHelp, window, cx| this.close_help(window, cx)))
            .on_action(
                cx.listener(|this, _: &NextRegion, window, cx| this.cycle_region(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevRegion, window, cx| {
                    this.cycle_region(false, window, cx)
                }),
            )
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, window, cx| {
                this.modifiers_changed(&e.modifiers, window, cx)
            }));
        on_commands!(root, cx,
            ZoomIn => Command::FontIncrease,
            ZoomOut => Command::FontDecrease,
            ZoomReset => Command::FontReset,
            TogglePerf => Command::PerfToggle,
            ToggleHelp => Command::HelpToggle,
            PrevWorktree => Command::WorktreePrev,
            NextWorktree => Command::WorktreeNext,
            PrevProject => Command::ProjectPrev,
            NextProject => Command::ProjectNext,
            OpenDiffView => Command::DiffOpen,
            crate::board::DispatchSelected => Command::BoardDispatch,
            SelectLane1 => Command::WorktreeSelect(1),
            SelectLane2 => Command::WorktreeSelect(2),
            SelectLane3 => Command::WorktreeSelect(3),
            SelectLane4 => Command::WorktreeSelect(4),
            SelectLane5 => Command::WorktreeSelect(5),
            SelectLane6 => Command::WorktreeSelect(6),
            SelectLane7 => Command::WorktreeSelect(7),
            SelectLane8 => Command::WorktreeSelect(8),
            SelectLane9 => Command::WorktreeSelect(9),
        )
        .size_full()
        .flex()
        .flex_col()
        .bg(hsla(t.bg0))
        .font_family(UI_FONT)
        .text_size(px(13.))
        .text_color(hsla(t.tx1))
        .child(topbar(
            &t,
            self.target.project.as_deref(),
            self.target.worktree.as_deref(),
            self.view(cx),
            &self.view_stops,
            on_view,
        ))
        // Cached: typing and the rail's pulses never re-render the banners. A cached view
        // lays out at the style given here, not at its content, so the height is the
        // stack's measured one (zero while empty), which pushes the body down.
        .child({
            let height = self.banners.read(cx).height();
            crate::a11y::cached_view(
                self.banners.clone(),
                StyleRefinement::default().w_full().h(height),
                self.a11y,
            )
        })
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                // The rail and the board are drawn uncached: their groups, lanes and rows
                // are cached views, and GPUI re-renders every cached view inside a cached
                // view that re-renders.
                .child(
                    div()
                        .w(px(RAIL_WIDTH))
                        .h_full()
                        .flex_none()
                        .child(self.rail.clone()),
                )
                .child(match (self.view(cx), &self.board) {
                    (View::Board, Some(board)) => div()
                        .id(ids::BOARD_REGION)
                        .role(Role::Region)
                        .aria_label("Board")
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(board.clone())
                        .test_support()
                        .into_any_element(),
                    _ => stage.into_any_element(),
                })
                .children(self.diff.as_ref().map(|d| {
                    div()
                        .id(ids::DIFF_OVERLAY)
                        .absolute()
                        .inset_0()
                        .occlude()
                        .child(d.view.clone())
                        .test_support()
                }))
                // After the diff view, so the perf overlay paints over it (React z-50 over
                // z-40).
                .children(self.overlays.body_overlays(self.a11y)),
        )
        .children(self.overlays.window_overlays(self.a11y))
        .child(self.toasts.clone())
        .test_support()
    }
}

#[cfg(test)]
mod region_tests {
    use super::{next_region, Region};

    /// Only the top bar, the rail and the stage have stops (no banner, no toast).
    fn three(r: Region) -> bool {
        matches!(r, Region::TopBar | Region::Rail | Region::Stage)
    }

    /// Where F6 (`forward`) or Shift+F6 goes from `from`, with `lands` saying which regions
    /// have somewhere to land.
    fn go(from: Option<Region>, forward: bool, lands: impl Fn(Region) -> bool) -> Option<Region> {
        next_region(from, forward, |r| lands(r).then_some(r)).map(|(r, to)| {
            assert_eq!(r, to, "the landing comes from the region it names");
            r
        })
    }

    #[test]
    fn regions_go_in_reading_order_and_wrap_skipping_empty_ones() {
        use Region::*;
        assert_eq!(go(Some(TopBar), true, three), Some(Rail));
        assert_eq!(go(Some(Rail), true, three), Some(Stage));
        assert_eq!(go(Some(Stage), true, three), Some(TopBar));
        assert_eq!(go(Some(Stage), false, three), Some(Rail));
        assert_eq!(go(Some(TopBar), false, three), Some(Stage));
        let all = |_| true;
        assert_eq!(go(Some(Stage), true, all), Some(Toasts));
        assert_eq!(go(Some(TopBar), false, all), Some(Toasts));
        assert_eq!(go(Some(TopBar), true, all), Some(Banners));
    }

    #[test]
    fn from_outside_f6_goes_to_the_first_region_and_shift_f6_to_the_last() {
        use Region::*;
        assert_eq!(go(None, true, three), Some(TopBar));
        assert_eq!(go(None, false, three), Some(Stage));
        assert_eq!(go(None, false, |_| true), Some(Toasts));
        assert_eq!(go(None, true, |_| false), None);
    }

    #[test]
    fn a_lone_region_stays_put() {
        let rail = |r| r == Region::Rail;
        assert_eq!(go(Some(Region::Rail), true, rail), Some(Region::Rail));
        assert_eq!(go(Some(Region::Rail), false, rail), Some(Region::Rail));
    }
}
