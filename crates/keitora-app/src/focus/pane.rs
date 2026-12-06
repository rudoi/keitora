//! One lane's terminal pane (`TerminalPane.tsx`): its terminal model, the event pump,
//! sizing, the status machine and its overlays, and the basic key path.
//!
//! - **Attach.** Nothing is opened until the pane has been laid out and its size has
//!   held for two frames (`termFit`: no size is sent while unmeasured, `MIN_PTY` is the
//!   floor). Once the source hands back the pane, the pane connects its byte stream
//!   ([`ByteStream`]) at the size committed by then: the hello takes control, and the
//!   Snapshot is the first paint.
//! - **Pump.** The stream's reader wakes the pane, which pumps on the foreground
//!   executor ([`ByteStream::pump`] into the model, at most one budget per wake; left
//!   over work asks for another wake). A hidden pane keeps pumping into its model but
//!   never notifies; it is drawn fresh when shown. Hidden panes aren't laid out, so
//!   they resize lazily. The source's own events (ready, evicted) are read before any
//!   stream end, so an eviction is never taken for an ended session.
//! - **Status.** `paneStatus` drives it: attaching (a spinner after 500 ms), running,
//!   ended or failed (Kill & Restart / Start fresh recreate the pane; the overlay says
//!   how the stream ended), terminated from the backend's state (Launch / Launch
//!   fresh), daemon-down (Retry). Input only goes through while running, and a pane only
//!   runs once its shell is ready: the source says so, or the pane runs the cmd ready
//!   gate on its own model ([`ReadyGate`]). A daemon that comes back never skips that.
//! - **Input.** Keys that type no text go through the key encoder on key-down; text
//!   (and the IME's commits) only through the input handler, so nothing types twice.
//!   Tab, Shift+Tab and Ctrl+C are bound in the pane's own context, which shadows the
//!   window root's bindings. Ctrl+V / Ctrl+Shift+V paste, and Ctrl+C copies a selection
//!   or else sends SIGINT (`terminalClipboard`). App chords (Ctrl+1..9, the zoom) are
//!   the shell's bindings and never reach the terminal. Every key path only reaches
//!   the terminal while the terminal itself has focus, never while the search field
//!   (or anything else inside the pane) does.
//! - **Input and resizes** go down the stream. A paste is composed here (the stream
//!   writes input verbatim): `terminalPaste`'s newline normalisation, markers and NULs
//!   stripped, bracketed only while the model reports bracketed-paste mode, and the
//!   1 MiB cap; a refusal or a failed write toasts. A resize is a request; the grid
//!   follows the server's resize event.
//! - **Paste sources.** Text wins; else a clipboard image is saved
//!   in its own format under the clip dir and its quoted path pasted; else copied files
//!   paste as quoted paths. A file dropped on a running pane pastes the same way (`terminalFileDrop`).
//! - **Scrolling.** The pane owns its history (the model's) and its view. The wheel
//!   adds up with `termFit`'s helpers and goes where the terminal's modes say
//!   ([`route_wheel`]): mouse reports or arrow keys to the app, or a scroll of the
//!   view. Shift+PgUp/PgDn page the view (or, on the alternate screen, send Page
//!   Up/Down to the app). The "↓ live" pill shows while the view is scrolled back;
//!   it, End while it shows, and any input return the view to the live tail.
//! - **History.** The stream connects with the pane's history window (the setting
//!   `terminal.snapshot_history_rows`, read when the pane is made); the rows of it a
//!   Snapshot cannot carry arrive as chunks into the model's archive. Scrolling to
//!   the top of the archive (or a search stepping past its oldest hit) fetches the
//!   next older chunk, one at a time.
//! - **Cursor hold** (Windows): the model holds ConPTY's repair-cell parks back;
//!   after each pump the pane sets one timer for the hold's deadline and repaints
//!   then.
//! - **Selection and links** live in [`pointer`]: a drag, double- or triple-click or
//!   Alt+drag selects; Ctrl+C or the context menu copies; links under the pointer are
//!   underlined with a tooltip, and a plain click opens one through the run's opener.
//! - **Search** lives in [`search`]: Ctrl+F opens a find-in-history bar that jumps
//!   the pane's view to a hit and selects it.
//! - **The model feed.** The model is fed only by the pane's stream: every pump that
//!   changed it bumps the version and makes the search bar's lines stale. The
//!   selection is in absolute rows, so output and scrolls leave it on its text; older
//!   rows put above move it down with them, and a reset (renumbered rows) clears it.
//! - **Observers.** A measurement run hooks in through [`PaneObserver`] (frames read
//!   and applied, paints, any change), so the pane carries no measurement code.

use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use std::time::Instant;

use gpui_kit::base::TestTextExt;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, font, px, svg, Action, App, ClipboardEntry, ClipboardItem, Context, EntityInputHandler,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, Font, FontFallbacks, FontWeight,
    KeyBinding, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, Pixels, Point, Render, Role,
    ScrollDelta, ScrollEvent, ShapedLine, SharedString, Task, TestSupportExt, Transformation,
    UTF16Selection, Window,
};
use keitora_probe_counters::{Counter, Global, Hist, Probe};
use keitora_stream::{ByteStream, EndReason, Out, Pump, SendError};
use keitora_terminal::clip_image::{paste_plan, save_clip_image, ClipboardContent, PastePlan};
use keitora_terminal::clipboard_keys::{
    clipboard_action_for_key, ctrl_c_outcome, ChordInput, ClipboardKeyOutcome,
};
use keitora_terminal::file_drop::injection_text_for_paths;
use keitora_terminal::keys::KeyInput;
use keitora_terminal::model::{GridSnapshot, Palette, RowShift, TermModel};
use keitora_terminal::pane_keys::{
    is_scroll_to_live_key, page_scroll_direction, page_scroll_lines, wheel_scroll,
};
use keitora_terminal::pane_status::{
    next_pane_status, stream_end, DaemonState, PaneRecovery, Status,
};
use keitora_terminal::paste::paste_input;
use keitora_terminal::ready_gate::{GateStep, ReadyGate};
use keitora_terminal::render::{route_key, KeyRoute};
use keitora_terminal::selection::SelectionModel;
use keitora_terminal::source::{
    PaneEvent, PaneHandle, PaneSize, Readiness, SourceError, TerminalSource,
};
use keitora_terminal::term_fit::{
    size_to_send, wheel_cell, Dims, FitStabilizer, FitStep, WheelDeltaMode,
};
use keitora_terminal::terminal_paste::{
    deliver_paste, prepare_paste_text, PasteHooks, PasteRefusal,
};
use keitora_terminal::themes::{ResolvedTheme, TerminalTheme};
use keitora_terminal::wheel::{
    page_key_bytes, route_wheel, ScrollDirection, WheelMods, WheelRoute,
};

use super::element::{self, LineCache, PaneColors, TerminalElement};
#[cfg(any(test, feature = "perf"))]
use super::frame_trace::{dwm_clock, DrawStamps};
use super::links::LinkOpeners;
use super::metrics::{cell_at, Metrics, MetricsSource};
use super::overlay::{session_overlay_spec, OverlayButton, REATTACHED_PILL, SPINNER_DELAY};
use crate::a11y::A11yFlagsExt as _;
use crate::assets::{icon, MONO_FONT};
use crate::banners::recovery::{recovery_pane_message, PaneRecoveryState};
use crate::focus::launch_failure::{restart_after_failure, LaunchFailure, RestartChoice};
use crate::ids;
use crate::present::EagerPresent;
use crate::theme::{hsla, mix, RailTheme};
use crate::toast;
use keitora_surfaces::format::format_bytes;
use keitora_surfaces::DaemonRecovery;

mod pointer;
pub mod search;

pub use pointer::MenuItem;

/// Count one wake of a pane's service step.
#[inline(always)]
fn count_wake(probe: impl Probe) {
    probe.inc(Counter::PaneWake);
}

/// Record one stream pump that took `took`, as the shown pane's or a hidden one's.
fn record_pump(probe: impl Probe, shown: bool, took: std::time::Duration) {
    let hist = if shown {
        Hist::PumpVisible
    } else {
        Hist::PumpHidden
    };
    probe.record_us(hist, u64::try_from(took.as_micros()).unwrap_or(u64::MAX));
}

/// The pane's key context.
pub const CONTEXT: &str = "Terminal";

/// The size the model starts at, before the pane is measured.
const START: (u16, u16) = (80, 24);

/// The link tooltip's background (React's `#14201d`).
const LINK_TIP_BG: u32 = 0x14201d;

/// Send a keystroke (in GPUI's `ctrl-c` spelling) through the pane's key path.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = terminal, no_json)]
pub struct SendKey {
    pub keystroke: &'static str,
}

/// A clipboard chord: what it does is `terminalClipboard`'s call.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = terminal, no_json)]
pub struct ClipboardChord {
    pub keystroke: &'static str,
}

/// The pane's key bindings. The window root binds Tab and Shift+Tab (focus traversal)
/// and Ctrl+C (copy) in its own context; a terminal needs them for the shell, so they
/// are bound again in the pane's context, which is deeper and wins. Ctrl+V and
/// Ctrl+Shift+V are bound so the clipboard decision sees them before the encoder.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    let send = |keystroke: &'static str| KeyBinding::new(keystroke, SendKey { keystroke }, ctx);
    let chord =
        |keystroke: &'static str| KeyBinding::new(keystroke, ClipboardChord { keystroke }, ctx);
    cx.bind_keys([
        send("tab"),
        send("shift-tab"),
        chord("ctrl-c"),
        chord("ctrl-v"),
        chord("ctrl-shift-v"),
    ]);
    // On a Mac, Cmd+C and Cmd+V are the menu's Copy and Paste, which a terminal handles
    // itself (never as keys for the shell: Ctrl+C stays the interrupt).
    if cfg!(target_os = "macos") {
        use gpui_kit::component::input::{Copy, Paste};
        cx.bind_keys([
            KeyBinding::new("cmd-c", Copy, ctx),
            KeyBinding::new("cmd-v", Paste, ctx),
        ]);
    }
    search::bind_keys(cx);
}

/// The "↓ live" pill's tooltip (`TerminalPane.tsx`).
pub const LIVE_PILL_TITLE: &str = "Back to the live output (End)";

/// What a pane asks of the view around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneRequest {
    /// Terminated: launch the lane again (the backend clears the terminated state).
    Launch { fresh: bool },
    /// Kill & Restart or Start fresh on a session-backed pane: the backend restarts the
    /// session, and the pane attaches to the new one.
    Restart { fresh: bool },
    /// Daemon down: read the daemon's state again.
    Retry,
    /// A launch stopped by `cli`'s update screen: open its update.
    UpdateAgent(keitora_surfaces::CliKind),
    /// Suspended after a crash: resume the session now (its Resume button, a click on its
    /// overlay, or the pane becoming the active one).
    RecoveryFocus,
    /// Recovering or suspended: start the session fresh (the rail asks first).
    RecoveryStartFresh,
    /// The pane's status changed (only on a change, never per batch): the pane overlays
    /// follow it.
    Status(Status),
}

/// How a pane is created.
#[derive(Clone, Debug)]
pub struct PaneConfig {
    pub font_size: f32,
    pub theme: &'static TerminalTheme,
    pub metrics: MetricsSource,
    /// The lane was opened before in this run and the source keeps content across a
    /// close (the mock): an attach that brings output back shows "↩ reattached".
    pub reattach: bool,
    /// Where pasted clipboard images are saved.
    pub clip_dir: PathBuf,
    /// What opens a clicked link (records, unless the run is plain and interactive).
    pub links: LinkOpeners,
    /// The history window the stream asks for (`terminal.snapshot_history_rows`).
    pub history_rows: u16,
}

/// A theme with its colours resolved.
fn resolve(theme: &'static TerminalTheme) -> ResolvedTheme {
    theme.resolve().unwrap_or_else(|| {
        keitora_terminal::themes::theme_or_default(keitora_terminal::themes::DEFAULT_THEME)
            .resolve()
            .expect("the default theme resolves")
    })
}

fn key_input(ks: &Keystroke) -> KeyInput {
    KeyInput {
        key: ks.key.clone(),
        key_char: ks.key_char.clone(),
        ctrl: ks.modifiers.control,
        alt: ks.modifiers.alt,
        shift: ks.modifiers.shift,
    }
}

fn chord_input(ks: &Keystroke) -> ChordInput {
    ChordInput {
        key: ks.key.clone(),
        ctrl: ks.modifiers.control,
        shift: ks.modifiers.shift,
        alt: ks.modifiers.alt,
        meta: ks.modifiers.platform,
    }
}

/// What a paste can take from a clipboard item: its text, first image and file paths.
fn clipboard_content(item: &ClipboardItem) -> ClipboardContent {
    let mut c = ClipboardContent::default();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::String(s) => c.text.push_str(s.text()),
            ClipboardEntry::Image(img) => {
                if c.image.is_none() {
                    c.image = Some((img.format.extension().to_string(), img.bytes.clone()));
                }
            }
            ClipboardEntry::ExternalPaths(p) => c
                .paths
                .extend(p.paths().iter().map(|p| p.to_string_lossy().into_owned())),
        }
    }
    c
}

/// Why the stream refused input or a resize, for the pane's last write error.
fn send_error_text(e: SendError) -> String {
    match e {
        SendError::Ended => "the pane's stream has ended".into(),
        SendError::QueueFull => "too much input while the pane connects".into(),
        SendError::TooLarge => "one input over 1 MiB".into(),
    }
}

/// A paste delivery's outcome.
#[derive(Default)]
struct PasteOutcome {
    accepted: bool,
    refused: Option<String>,
}

/// Hooks a measurement run (the typing latency probe, a drive's waits) installs on
/// a pane. Every hook defaults to nothing.
pub trait PaneObserver {
    /// A pump that changes the model starts (the stream already holds the output).
    fn frame_read(&self, _read_at: Instant) {}
    /// Output was applied: the model is at `version`.
    fn model_applied(&self, _model: &TermModel, _at: Instant, _version: u64) {}
    /// Whether this render's paint is stamped (see [`PaneObserver::painted`]).
    fn stamps_paints(&self) -> bool {
        false
    }
    /// Model `version` reached the screen at `t` (the frame after its paint).
    fn painted(&self, _version: u64, _t: Instant) {}
    /// The pump woke at `at` for a batch of events.
    #[cfg(any(test, feature = "perf"))]
    fn pump_woke(&self, _at: Instant) {}
    /// A stamped paint's draw, through its `Present` (the frame trace).
    #[cfg(any(test, feature = "perf"))]
    fn drawn(&self, _stamps: &DrawStamps) {}
    /// Typed input was just written to the terminal.
    fn input_written(&self) {}
    /// Something changed (output, status, a pill), whether or not the pane is shown.
    fn changed(&self) {}
}

/// Where the pane's session is.
enum Session {
    /// Nothing open: waiting for a size, or the pane is down.
    Closed,
    /// The source is opening a pane (its stream connects at the size committed
    /// once it lands).
    Opening { _task: Task<()> },
    /// Attached: the pane's byte stream feeds the model.
    Live(Box<Live>),
}

/// An attached pane: its handle, its byte stream and what runs them.
struct Live {
    handle: PaneHandle,
    stream: ByteStream,
    /// The shell is ready (the source said so, or the gate saw its marker).
    ready: bool,
    /// The cmd ready gate, while it runs.
    gate: Option<ReadyGate>,
    gate_timer: Option<Task<()>>,
    /// No output has arrived since the attach.
    first_paint: bool,
    _pump: Task<()>,
    _events: Task<()>,
}

impl Session {
    fn handle(&self) -> Option<&PaneHandle> {
        self.live().map(|l| &l.handle)
    }

    fn live(&self) -> Option<&Live> {
        match self {
            Session::Live(live) => Some(live),
            _ => None,
        }
    }

    fn live_mut(&mut self) -> Option<&mut Live> {
        match self {
            Session::Live(live) => Some(live),
            _ => None,
        }
    }
}

/// The pane's timers and in-flight requests besides the session's own.
#[derive(Default)]
struct Tasks {
    spinner: Option<Task<()>>,
    pill: Option<Task<()>>,
    clip: Option<Task<()>>,
    /// Repaints when the held cursor's deadline passes (one at a time).
    /// The held cursor's repaint timer and the deadline it fires at.
    cursor_hold: Option<(Instant, Task<()>)>,
}

impl Tasks {
    /// Drop what belongs to a session: a clip being saved and the cursor hold's
    /// wake. The spinner and the pill run their course.
    fn clear(&mut self) {
        self.clip = None;
        self.cursor_hold = None;
    }
}

impl PasteHooks for PasteOutcome {
    fn accepted(&mut self) {
        self.accepted = true;
    }
    fn refused(&mut self, refusal: PasteRefusal) {
        self.refused = Some(paste_refused_message(refusal));
    }
}

/// The banner line for a size refusal, naming its size and the limit.
fn paste_refused_message(r: PasteRefusal) -> String {
    format!(
        "Paste refused: {} is over the {} limit.",
        format_bytes(r.bytes as f64),
        format_bytes(r.limit as f64)
    )
}

/// The banner line for a refusal while the bridge is down; its size is an
/// estimate, hence the "~". No paste is sent around a down bridge yet; the wording
/// is kept with its tests for when one is.
#[cfg(test)]
fn fallback_paste_refused_message(r: PasteRefusal) -> String {
    format!(
        "Paste too large to send while reconnecting (~{}, limit {}).",
        format_bytes(r.bytes as f64),
        format_bytes(r.limit as f64)
    )
}

pub struct TerminalPane {
    lane: String,
    source: Weak<dyn TerminalSource>,
    session: Session,
    status: Status,
    daemon: DaemonState,
    /// Where recovery has the lane's session, what a recovering pane says about it, and
    /// whether recovery holds a queue entry for it.
    recovery: Option<PaneRecoveryState>,
    recovery_message: &'static str,
    recovery_has_item: bool,
    /// The selected lane, shown: a suspended session resumes when its pane becomes it.
    active: bool,
    terminated: bool,
    /// A failed start's error text.
    failure: Option<String>,
    /// The session's last failed launch (the pane overlay store's): what the spawn-failed
    /// screen says, and how its restart buttons restart.
    launch: Option<LaunchFailure>,
    model: TermModel,
    /// Bumped on every change to the model.
    version: u64,
    snap: Option<(u64, Rc<GridSnapshot>)>,
    visible: bool,
    /// Output arrived while hidden: draw it when shown.
    stale: bool,
    font: Font,
    font_size: f32,
    theme: &'static TerminalTheme,
    resolved: ResolvedTheme,
    metrics_source: MetricsSource,
    /// The metrics and grid origin from the last layout.
    metrics: Option<(Metrics, Point<Pixels>)>,
    /// The size the source has (the clamped commit) and the grid it was measured as.
    committed: Option<(PaneSize, (u16, u16))>,
    fit: Option<FitStabilizer>,
    spinner_due: bool,
    reattach: bool,
    pill: bool,
    /// How the session's launch came back, as the shell pushes it from the pane overlay
    /// store: a dim line at the top edge while it lasts.
    notice: Option<SharedString>,
    focus: FocusHandle,
    /// The pane's accessible name ("{worktree} terminal, {project}"), made once.
    a11y_name: SharedString,
    lines: Rc<RefCell<LineCache<Option<ShapedLine>>>>,
    /// IME composition in progress.
    marked: Option<String>,
    /// The last failed write (input, resize).
    write_error: Option<String>,
    /// Inputs the stream took (keys, text, pastes, the gate's commands).
    inputs_sent: u64,
    /// Times the pane was recreated (Kill & Restart, Start fresh, Launch).
    relaunches: u32,
    clip_dir: PathBuf,
    /// The wheel's sub-line remainder.
    wheel_carry: f64,
    /// What a measurement run hooked in.
    observers: Vec<Rc<dyn PaneObserver>>,
    /// Kicks the window's paint when a batch applied output while the pane is
    /// shown, paced by the pane's draws (see [`EagerPresent`]).
    eager: Option<Rc<EagerPresent>>,
    /// The last version a stamped draw showed: DWM's clock is read only on the
    /// first draw of each version.
    #[cfg(any(test, feature = "perf"))]
    traced_version: Option<u64>,
    /// The selection, in absolute rows of the model's rows.
    selection: SelectionModel,
    /// The history window the stream asks for.
    history_rows: u16,
    pointer: pointer::PointerState,
    links: LinkOpeners,
    /// The directory the pane's shell started in, when the source has a real one.
    cwd: Option<PathBuf>,
    /// The find-in-history bar, while open.
    search: Option<search::SearchBar>,
    #[cfg(test)]
    renders: u64,
    #[cfg(test)]
    painted: Vec<(usize, String)>,
    tasks: Tasks,
    /// Hears the lane's session change, on a session-backed source.
    _session_watch: Option<Task<()>>,
}

impl EventEmitter<PaneRequest> for TerminalPane {}

impl Focusable for TerminalPane {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The fonts a terminal falls back to for a character its own font lacks, in order. On a
/// Mac the system adds its own list after these.
pub fn terminal_fallbacks(mac: bool) -> &'static [&'static str] {
    if mac {
        &[
            "SF Mono",
            "Menlo",
            "Monaco",
            "PingFang SC",
            "Hiragino Sans",
            "Apple SD Gothic Neo",
            "Apple Color Emoji",
        ]
    } else {
        &["Cascadia Mono", "Consolas"]
    }
}

impl TerminalPane {
    pub fn new(
        lane: impl Into<String>,
        source: Weak<dyn TerminalSource>,
        config: PaneConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut font = font(MONO_FONT);
        font.fallbacks = Some(FontFallbacks::from_fonts(
            terminal_fallbacks(cfg!(target_os = "macos"))
                .iter()
                .map(|n| n.to_string())
                .collect(),
        ));
        let lane: String = lane.into();
        let session_watch =
            source
                .upgrade()
                .and_then(|s| s.session_changes(&lane))
                .map(|mut changes| {
                    cx.spawn(async move |this, cx| {
                        while futures::StreamExt::next(&mut changes).await.is_some() {
                            if this.update(cx, |p, cx| p.session_changed(cx)).is_err() {
                                break;
                            }
                        }
                    })
                });
        let mut pane = TerminalPane {
            a11y_name: crate::a11y::labels::pane(&lane).into(),
            lane,
            source,
            session: Session::Closed,
            status: Status::Running,
            daemon: DaemonState::NeverStarted,
            recovery: None,
            recovery_message: recovery_pane_message(&DaemonRecovery::healthy(), None),
            recovery_has_item: false,
            active: false,
            terminated: false,
            failure: None,
            launch: None,
            model: TermModel::new(START.0, START.1),
            version: 0,
            snap: None,
            visible: false,
            stale: false,
            font,
            font_size: config.font_size,
            theme: config.theme,
            resolved: resolve(config.theme),
            metrics_source: config.metrics,
            metrics: None,
            committed: None,
            fit: None,
            spinner_due: false,
            reattach: config.reattach,
            pill: false,
            notice: None,
            // A Tab stop: Tab from the rail's last stop reaches the terminal, which then
            // keeps Tab for the shell (as xterm.js does in React).
            focus: cx.focus_handle().tab_stop(true),
            lines: Rc::default(),
            marked: None,
            write_error: None,
            inputs_sent: 0,
            relaunches: 0,
            clip_dir: config.clip_dir,
            wheel_carry: 0.0,
            observers: Vec::new(),
            eager: None,
            #[cfg(any(test, feature = "perf"))]
            traced_version: None,
            selection: SelectionModel::new(usize::from(START.0), usize::from(START.1)),
            history_rows: config.history_rows,
            pointer: pointer::PointerState::default(),
            links: config.links,
            cwd: None,
            search: None,
            #[cfg(test)]
            renders: 0,
            #[cfg(test)]
            painted: Vec::new(),
            tasks: Tasks::default(),
            _session_watch: session_watch,
        };
        pane.set_status(Status::Attaching, cx);
        pane
    }

    // ── Reads ────────────────────────────────────────────────────────────────

    #[cfg(any(test, feature = "perf"))]
    pub fn lane(&self) -> &str {
        &self.lane
    }

    #[cfg(test)]
    pub fn source_weak(&self) -> Weak<dyn TerminalSource> {
        self.source.clone()
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Whether keys and text reach the terminal: only while running.
    pub fn input_allowed(&self) -> bool {
        self.status == Status::Running && self.session.handle().is_some() && !self.launch_pending()
    }

    /// Whether this lane's launch is still under way: its pane shows as soon as the agent
    /// is seen, but may yet exit and be replaced by a fallback, so it takes no input (a
    /// quit typed into it would read as the agent failing to come back).
    fn launch_pending(&self) -> bool {
        self.source
            .upgrade()
            .is_some_and(|s| s.launch_pending(&self.lane))
    }

    #[cfg(any(test, feature = "screenshot"))]
    /// Settled for a screenshot: not attaching, opening or fitting.
    pub fn settled(&self) -> bool {
        self.status != Status::Attaching
            && !matches!(self.session, Session::Opening { .. })
            && self.fit.is_none()
    }

    /// Hook a measurement run in (see [`PaneObserver`]).
    #[cfg(any(test, feature = "perf"))]
    pub fn observe(&mut self, observer: Rc<dyn PaneObserver>) {
        self.observers.push(observer);
    }

    /// Kick `eager` whenever a batch applied output while the pane is shown;
    /// `None` leaves drawing to the vsync tick.
    pub fn set_eager(&mut self, eager: Option<Rc<EagerPresent>>) {
        self.eager = eager;
    }

    /// Unhook an observer [`TerminalPane::observe`] installed.
    #[cfg(any(test, feature = "perf"))]
    pub fn unobserve(&mut self, observer: &Rc<dyn PaneObserver>) {
        self.observers.retain(|o| !Rc::ptr_eq(o, observer));
    }

    #[cfg(test)]
    pub fn write_error(&self) -> Option<&str> {
        self.write_error.as_deref()
    }

    /// Whether the pane's stream has ended (it refuses input) even if the pane
    /// has not pumped the end yet.
    #[cfg(test)]
    pub fn stream_refuses_input(&self) -> bool {
        self.session
            .live()
            .is_some_and(|l| l.stream.send(Out::Input(Vec::new())) == Err(SendError::Ended))
    }

    /// Whether everything the pane sent reached the mock's shell and the model
    /// holds every byte the shell wrote, at the size the pane committed (a
    /// pane without a stream has nothing to wait for).
    #[cfg(test)]
    pub fn caught_up(&self, mock: &keitora_terminal::source::mock::MockSource) -> bool {
        if self.session.live().is_none() {
            return true;
        }
        let sized = self.committed.is_none_or(|(s, _)| {
            let (cols, rows) = self.model.size();
            (cols, rows) == (s.cols, s.rows)
        });
        mock.inputs(&self.lane) >= self.inputs_sent
            && mock.stream_offset(&self.lane) == Some(self.model.stream_offset())
            && sized
    }

    #[cfg(test)]
    pub fn metrics(&self) -> Option<Metrics> {
        self.metrics.map(|(m, _)| m)
    }

    #[cfg(test)]
    /// The size the source has, once committed.
    pub fn size(&self) -> Option<PaneSize> {
        self.committed.map(|(s, _)| s)
    }

    #[cfg(test)]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// The snapshot the next draw shows, and one built from nothing in the current
    /// palette.
    #[cfg(test)]
    pub fn snapshots_for_test(&mut self) -> (Rc<GridSnapshot>, GridSnapshot) {
        let shown = self.snapshot();
        let pal = self.palette();
        let fresh = self.model.snapshot_update(None, &pal);
        (shown, fresh)
    }

    #[cfg(test)]
    pub fn version_for_test(&self) -> u64 {
        self.version
    }

    #[cfg(any(test, feature = "perf", feature = "screenshot"))]
    pub fn model(&self) -> &TermModel {
        &self.model
    }

    #[cfg(test)]
    pub fn spinner_due(&self) -> bool {
        self.spinner_due
    }

    #[cfg(test)]
    pub fn pill(&self) -> bool {
        self.pill
    }

    #[cfg(test)]
    pub fn relaunches(&self) -> u32 {
        self.relaunches
    }

    /// Whether the "↓ live" pill shows: the view is scrolled back into history.
    pub fn live_pill(&self) -> bool {
        self.model.scrolled_back()
    }

    /// The cursor the next paint shows, as `(row, col)` (the held one while the
    /// cursor hold holds it).
    #[cfg(all(test, windows))]
    pub fn shown_cursor(&mut self) -> (usize, usize) {
        let c = self.snapshot().cursor;
        (c.row, c.col)
    }

    #[cfg(test)]
    pub fn painted(&self) -> &[(usize, String)] {
        &self.painted
    }

    #[cfg(test)]
    pub fn record_painted(&mut self, rows: Vec<(usize, String)>) {
        self.painted = rows;
    }

    #[cfg(test)]
    pub fn line_cache_stats(&self) -> (u64, u64) {
        self.lines.borrow().stats()
    }

    /// This pane's renders (the global count is `counters::pane_rendered`).
    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    // ── What the shell tells it ──────────────────────────────────────────────

    /// Shown or hidden. A shown pane is drawn fresh (it skipped notifies while hidden)
    /// and, if its pane went away while hidden, opens again.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            if let Some(src) = self.source.upgrade() {
                src.touch(&self.lane);
            }
            self.stale = false;
            self.try_open(cx);
            cx.notify();
        }
    }

    /// The resume notice line to show (`None`: none). A hidden pane is drawn fresh when
    /// shown, so only a shown one re-renders.
    pub fn set_notice(&mut self, notice: Option<SharedString>, cx: &mut Context<Self>) {
        if self.notice == notice {
            return;
        }
        self.notice = notice;
        if self.visible {
            cx.notify();
        }
    }

    /// The resume notice line the pane holds.
    #[cfg(test)]
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn set_daemon(&mut self, daemon: DaemonState, cx: &mut Context<Self>) {
        if self.daemon == daemon {
            return;
        }
        self.daemon = daemon;
        self.react(cx);
    }

    /// Where recovery has the lane's session (`None`: nowhere), what a recovering pane
    /// says, and whether recovery holds a queue entry for it (only then does a recovering
    /// pane offer Start fresh).
    pub fn set_recovery(
        &mut self,
        state: Option<PaneRecoveryState>,
        message: &'static str,
        has_item: bool,
        cx: &mut Context<Self>,
    ) {
        if (self.recovery, self.recovery_message, self.recovery_has_item)
            == (state, message, has_item)
        {
            return;
        }
        let moved = self.recovery != state;
        self.recovery = state;
        self.recovery_message = message;
        self.recovery_has_item = has_item;
        if moved {
            self.react(cx);
        }
        // The overlay's copy and buttons.
        self.changed(cx);
    }

    /// Whether this is the selected lane's shown pane. A suspended session resumes when
    /// its pane becomes it (React's resume-on-focus).
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.resume_on_focus(cx);
    }

    /// The active pane of a suspended session asks recovery to resume it.
    fn resume_on_focus(&mut self, cx: &mut Context<Self>) {
        if self.active && self.status == Status::Suspended {
            cx.emit(PaneRequest::RecoveryFocus);
        }
    }

    /// The recovery state the pane holds.
    #[cfg(test)]
    pub fn recovery(&self) -> Option<PaneRecoveryState> {
        self.recovery
    }

    /// The backend says the lane's session is (or is no longer) terminated.
    pub fn set_terminated(&mut self, terminated: bool, cx: &mut Context<Self>) {
        if self.terminated == terminated {
            return;
        }
        self.terminated = terminated;
        if terminated {
            self.drop_session(true);
            self.set_status(Status::Terminated, cx);
        } else if self.status == Status::Terminated {
            // Launched: a new Scratch pane (never an agent CLI typed into one).
            self.relaunch(cx);
        }
    }

    /// Swap the terminal palette live: every row is rebuilt in the new colours on the next
    /// draw (the reused snapshot is dropped), with no re-attach.
    pub fn set_theme(&mut self, theme: &'static TerminalTheme, cx: &mut Context<Self>) {
        if self.theme.key == theme.key {
            return;
        }
        self.theme = theme;
        self.resolved = resolve(theme);
        self.snap = None;
        self.version += 1;
        self.changed(cx);
    }

    /// The terminal palette in use.
    #[cfg(test)]
    pub fn theme(&self) -> &'static TerminalTheme {
        self.theme
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        if self.font_size == size {
            return;
        }
        self.font_size = size;
        self.changed(cx);
    }

    /// Stop the pump and forget the session; the caller closes the source's pane.
    pub fn shutdown(&mut self) {
        if let Session::Live(live) = std::mem::replace(&mut self.session, Session::Closed) {
            live.handle.detach();
            // Dropping the stream closes its link; the pump and event tasks stop.
            drop(live);
        }
        self.tasks.clear();
        self.wheel_carry = 0.0;
    }

    // ── Status ───────────────────────────────────────────────────────────────

    fn set_status(&mut self, status: Status, cx: &mut Context<Self>) {
        let was = self.status;
        self.status = status;
        if status == Status::Attaching && was != Status::Attaching {
            self.spinner_due = false;
            self.tasks.spinner = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SPINNER_DELAY).await;
                let _ = this.update(cx, |p, cx| {
                    if p.status == Status::Attaching {
                        p.spinner_due = true;
                        p.changed(cx);
                    }
                });
            }));
        } else if status != Status::Attaching {
            self.tasks.spinner = None;
            self.spinner_due = false;
        }
        if was != status {
            self.changed(cx);
            cx.emit(PaneRequest::Status(status));
            if status == Status::Suspended {
                self.resume_on_focus(cx);
            }
        }
    }

    /// React to the daemon's state and the session's recovery state (`paneStatus`).
    fn react(&mut self, cx: &mut Context<Self>) {
        let rec = match self.recovery {
            None => PaneRecovery::Idle,
            Some(PaneRecoveryState::Recovering) => PaneRecovery::Recovering,
            Some(PaneRecoveryState::Suspended) => PaneRecovery::Suspended,
        };
        let r = next_pane_status(self.status, self.daemon, rec);
        self.set_status(r.status, cx);
        if r.attach {
            self.reattach_now(cx);
        }
    }

    /// The daemon is back: a pane that still has its session repaints, and runs if
    /// its shell had reported ready (else it waits for that, attaching); one being
    /// opened waits for the open; one without a session opens again.
    fn reattach_now(&mut self, cx: &mut Context<Self>) {
        match &self.session {
            // The stream recovers on its own; nothing to repaint.
            Session::Live(live) => {
                let status = if live.ready {
                    Status::Running
                } else {
                    Status::Attaching
                };
                self.set_status(status, cx);
            }
            Session::Opening { .. } => self.set_status(Status::Attaching, cx),
            Session::Closed => {
                self.set_status(Status::Attaching, cx);
                self.try_open(cx);
            }
        }
    }

    /// What the snapshot shows changed without output (the view moved, the
    /// held cursor settled, a fresh model): a new version, then [`Self::changed`].
    /// The snapshot is cached per version, so the next draw builds a new one.
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.version += 1;
        self.changed(cx);
    }

    /// Notify when shown; remember to draw when hidden. Observers hear either way.
    fn changed(&mut self, cx: &mut Context<Self>) {
        for o in &self.observers {
            o.changed();
        }
        if self.visible {
            cx.notify();
        } else {
            self.stale = true;
        }
    }

    /// Forget the session: the pump, the handle and, with `close`, the source's pane.
    fn drop_session(&mut self, close: bool) {
        self.shutdown();
        if close {
            if let Some(src) = self.source.upgrade() {
                src.close(&self.lane);
            }
        }
    }

    /// Kill & Restart, Start fresh, or a launch: recreate the pane and attach again.
    pub fn relaunch(&mut self, cx: &mut Context<Self>) {
        self.relaunches += 1;
        self.open_again(true, cx);
    }

    /// The lane's session changed (a launch or restart from the rail, a daemon restart's
    /// resume): open again when the source has a newer session than the one this pane
    /// shows, or one at all for a pane that had none. A terminated pane waits for its
    /// launch (which relaunches it).
    fn session_changed(&mut self, cx: &mut Context<Self>) {
        if self.status == Status::Terminated {
            return;
        }
        if self
            .source
            .upgrade()
            .is_some_and(|s| s.wants_reopen(&self.lane))
        {
            self.open_again(false, cx);
        }
    }

    /// Drop the session and open the source's pane again; with `restart`, the source's
    /// next pane is a new one, else it is whatever the source has now.
    fn open_again(&mut self, restart: bool, cx: &mut Context<Self>) {
        self.shutdown();
        if let Some(src) = self.source.upgrade() {
            if restart {
                src.restart(&self.lane);
            } else {
                src.close(&self.lane);
            }
        }
        let (cols, rows) = self.model.size();
        self.reset_model(cols, rows, cx);
        self.failure = None;
        self.set_status(Status::Attaching, cx);
        self.try_open(cx);
    }

    /// The session's last failed launch, or none: what a session-backed pane's spawn-failed
    /// or terminated screen says. It never changes the pane's status: the pane's own open
    /// decides that (a failed restart may still attach to the session that runs).
    pub fn set_launch(&mut self, launch: Option<LaunchFailure>, cx: &mut Context<Self>) {
        let launch = launch.filter(|_| self.session_backed());
        if self.launch != launch {
            self.launch = launch;
            cx.notify();
        }
    }

    fn session_backed(&self) -> bool {
        self.source.upgrade().is_some_and(|s| s.session_backed())
    }

    /// An overlay button.
    pub fn press(&mut self, button: OverlayButton, cx: &mut Context<Self>) {
        match button {
            // A terminated lane's failed launch is tried again as a launch.
            OverlayButton::RetryLaunch if self.status == Status::Terminated => {
                cx.emit(PaneRequest::Launch { fresh: false })
            }
            OverlayButton::KillRestart | OverlayButton::StartFresh | OverlayButton::RetryLaunch => {
                if self.session_backed() {
                    // After a failed launch the buttons repeat its flavour.
                    let choice = if button == OverlayButton::StartFresh {
                        RestartChoice::StartFresh
                    } else {
                        RestartChoice::KillRestart
                    };
                    let failed = (self.status == Status::SpawnFailed)
                        .then_some(self.launch.as_ref())
                        .flatten();
                    let fresh = restart_after_failure(failed, choice);
                    cx.emit(PaneRequest::Restart { fresh });
                }
                self.relaunch(cx)
            }
            OverlayButton::UpdateAgent(cli) => cx.emit(PaneRequest::UpdateAgent(cli)),
            OverlayButton::Launch => cx.emit(PaneRequest::Launch { fresh: false }),
            OverlayButton::LaunchFresh => cx.emit(PaneRequest::Launch { fresh: true }),
            OverlayButton::Retry => {
                cx.emit(PaneRequest::Retry);
                self.react(cx);
            }
            OverlayButton::RecoveryResume => cx.emit(PaneRequest::RecoveryFocus),
            OverlayButton::RecoveryStartFresh => cx.emit(PaneRequest::RecoveryStartFresh),
        }
    }

    // ── Opening ──────────────────────────────────────────────────────────────

    /// Open the source's pane once there is a measured size, if attaching.
    fn try_open(&mut self, cx: &mut Context<Self>) {
        if self.status != Status::Attaching || !matches!(self.session, Session::Closed) {
            return;
        }
        let Some((size, _)) = self.committed else {
            return;
        };
        let Some(src) = self.source.upgrade() else {
            self.fail("the terminal source has shut down".into(), cx);
            return;
        };
        let open = src.open(&self.lane, size);
        let task = cx.spawn(async move |this, cx| {
            let result = open.await;
            let _ = this.update(cx, |p, cx| p.opened(result, cx));
        });
        self.session = Session::Opening { _task: task };
    }

    fn opened(&mut self, result: Result<PaneHandle, SourceError>, cx: &mut Context<Self>) {
        self.session = Session::Closed;
        match result {
            Ok(h) if self.status == Status::Terminated => {
                // Terminated while the open ran: it stays down.
                drop(h);
                if let Some(src) = self.source.upgrade() {
                    src.close(&self.lane);
                }
            }
            Ok(h) => self.attach(h, cx),
            Err(SourceError::Herdr(e))
                if matches!(
                    keitora_terminal::attach_errors::AttachError::from(&e),
                    keitora_terminal::attach_errors::AttachError::NotConnected
                ) =>
            {
                self.set_status(Status::DaemonDown, cx)
            }
            Err(e) => self.fail(e.to_string(), cx),
        }
    }

    fn fail(&mut self, reason: String, cx: &mut Context<Self>) {
        self.failure = Some(reason);
        self.set_status(Status::SpawnFailed, cx);
    }

    /// Connect the pane's byte stream at the size committed by now (one committed
    /// while the open ran included) and start pumping it and the source's events.
    /// The status turns running once the shell is ready.
    fn attach(&mut self, h: PaneHandle, cx: &mut Context<Self>) {
        let size = self
            .committed
            .map_or(PaneSize::new(START.0, START.1), |(s, _)| s);
        self.reset_model(size.cols, size.rows, cx);
        self.cwd = h.cwd().map(PathBuf::from);
        // The reader thread only signals (and a pump that left work over
        // re-arms the same wake); the pump runs here, on the foreground.
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        let wake: keitora_stream::Wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let target = h.stream().clone();
        let stream = ByteStream::connect(target.port, target.pane, size, self.history_rows, wake);
        let pump = cx.spawn(async move |this, cx| {
            while wake_rx.recv().await.is_ok() {
                if this.update(cx, |p, cx| p.service(cx)).is_err() {
                    break;
                }
            }
        });
        let source_events = h.events().clone();
        let events = cx.spawn(async move |this, cx| {
            while let Ok(ev) = source_events.recv().await {
                if this.update(cx, |p, cx| p.on_source_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        let gate = match h.readiness() {
            Readiness::Gate { n, timing } => {
                Some(ReadyGate::new(n, timing, cx.background_executor().now()))
            }
            Readiness::Reported => None,
        };
        let first = gate.as_ref().map(ReadyGate::first_input);
        self.session = Session::Live(Box::new(Live {
            handle: h,
            stream,
            ready: false,
            gate,
            gate_timer: None,
            first_paint: true,
            _pump: pump,
            _events: events,
        }));
        // Typed at once: the stream holds it until its first Snapshot.
        if let Some(first) = first {
            self.gate_send(first);
        }
        self.check_gate(cx);
        self.changed(cx);
    }

    /// One wake: the source's events first (an eviction ends the session before
    /// its stream's end is read), then one pump into the model.
    fn service(&mut self, cx: &mut Context<Self>) {
        keitora_probe_counters::zone!("keitora.service");
        count_wake(Global);
        self.drain_source_events(cx);
        let read_at = Instant::now();
        let shown = self.visible;
        let Some(live) = self.session.live_mut() else {
            return;
        };
        #[cfg(any(test, feature = "perf"))]
        for o in &self.observers {
            o.pump_woke(read_at);
        }
        let pump_at = keitora_probe_counters::ENABLED.then(Instant::now);
        let pumped = live.stream.pump(&mut self.model);
        if let Some(at) = pump_at {
            record_pump(Global, shown, at.elapsed());
        }
        match pumped {
            Pump::Idle => {}
            // With work left over the stream re-armed its wake: the rest comes
            // on the next one, never in a loop here.
            Pump::Changed { .. } => {
                for o in &self.observers {
                    o.frame_read(read_at);
                }
                self.model_changed(cx);
                self.check_gate(cx);
                self.kick_eager(cx);
            }
            Pump::Ended(reason) => self.stream_ended(&reason, cx),
        }
    }

    /// A pump batch changed the shown pane's output: kick the window's paint once
    /// for the whole batch (after its `changed`), instead of waiting for vsync.
    fn kick_eager(&self, cx: &mut Context<Self>) {
        if self.visible {
            if let Some(e) = &self.eager {
                e.output(cx);
            }
        }
    }

    /// Whatever the source said about the pane and has not been read yet.
    fn drain_source_events(&mut self, cx: &mut Context<Self>) {
        while let Some(ev) = self
            .session
            .handle()
            .and_then(|h| h.events().try_recv().ok())
        {
            self.on_source_event(ev, cx);
        }
    }

    fn on_source_event(&mut self, ev: PaneEvent, cx: &mut Context<Self>) {
        match ev {
            PaneEvent::Ready => self.mark_ready(cx),
            PaneEvent::Evicted => {
                // The source closed it to stay under its cap: open again when shown.
                self.drop_session(false);
                if self.status != Status::Terminated {
                    self.set_status(Status::Attaching, cx);
                    if self.visible {
                        self.try_open(cx);
                    }
                }
            }
        }
    }

    /// The shell is ready: the pane runs (unless it is in another state).
    fn mark_ready(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = self.session.live_mut() {
            live.ready = true;
        }
        if self.status == Status::Attaching {
            self.set_status(Status::Running, cx);
        }
    }

    /// The stream is over: the session goes, and the overlay says why. While recovery holds
    /// the pane, the end is its server going: the pane stays recovering and opens again when
    /// recovery lets go.
    fn stream_ended(&mut self, reason: &EndReason, cx: &mut Context<Self>) {
        self.drop_session(false);
        if self.status == Status::Terminated || self.recovery == Some(PaneRecoveryState::Recovering)
        {
            return;
        }
        // The launch is still under way: its fallback rebinds this lane, so wait for that
        // pane rather than show an ended session.
        if self.launch_pending() {
            self.open_again(true, cx);
            return;
        }
        let end = stream_end(reason);
        self.failure = Some(end.text);
        self.set_status(end.status, cx);
    }

    /// Type `text` for the ready gate: straight down the stream, whatever the
    /// status (the pane is still attaching).
    fn gate_send(&mut self, text: &str) {
        let sent = self
            .session
            .live()
            .map(|l| l.stream.send(Out::Input(text.as_bytes().to_vec())));
        match sent {
            Some(Ok(())) => self.inputs_sent += 1,
            Some(Err(e)) => self.write_error = Some(send_error_text(e)),
            None => {}
        }
    }

    /// Run the ready gate, if it is still running: type what is due, and either
    /// wait for the next mark (one timer), run, or fail.
    fn check_gate(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let step = match self.session.live_mut().and_then(|l| l.gate.as_mut()) {
            Some(gate) => gate.check(&self.model, now),
            None => return,
        };
        match step {
            GateStep::Wait { send, next } => {
                for text in &send {
                    self.gate_send(text);
                }
                let wait = next.saturating_duration_since(now);
                let timer = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |p, cx| p.check_gate(cx));
                });
                if let Some(live) = self.session.live_mut() {
                    live.gate_timer = Some(timer);
                }
            }
            GateStep::Ready { send } => {
                self.gate_send(send);
                if let Some(live) = self.session.live_mut() {
                    live.gate = None;
                    live.gate_timer = None;
                }
                self.mark_ready(cx);
            }
            GateStep::Failed { reason } => {
                self.drop_session(false);
                self.fail(reason, cx);
            }
        }
    }

    // ── The model feed ───────────────────────────────────────────────────────

    /// A pump changed the model (the only way output reaches it): bump the
    /// version, carry the selection along (rows put above move it down; renumbered
    /// rows or a new grid size clear it) and make the search bar's lines stale. A
    /// held cursor gets its repaint timer.
    fn model_changed(&mut self, cx: &mut Context<Self>) {
        self.version += 1;
        match self.model.take_row_shift() {
            RowShift::None => {}
            RowShift::Down(rows) => self.selection.shift(rows),
            RowShift::Up(rows) => self.selection.shift_up(rows),
            RowShift::Renumbered => self.selection.clear(),
        }
        self.sync_selection();
        self.search_saw_output();
        self.after_output();
        for o in &self.observers {
            o.model_applied(&self.model, Instant::now(), self.version);
        }
        self.first_paint(cx);
        self.arm_cursor_hold(cx);
        self.changed(cx);
    }

    /// The held cursor shows by itself at its deadline: one timer repaints
    /// then, replaced only when the deadline moves. No polling.
    fn arm_cursor_hold(&mut self, cx: &mut Context<Self>) {
        let Some(due) = self.model.cursor_hold_deadline() else {
            self.tasks.cursor_hold = None;
            return;
        };
        if self
            .tasks
            .cursor_hold
            .as_ref()
            .is_some_and(|(at, _)| *at == due)
        {
            return;
        }
        let wait = due.saturating_duration_since(cx.background_executor().now());
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |p, cx| {
                p.tasks.cursor_hold = None;
                p.invalidate(cx);
            });
        });
        self.tasks.cursor_hold = Some((due, task));
    }

    /// The first output after an attach: a lane opened before in this run whose
    /// output came back shows "↩ reattached".
    fn first_paint(&mut self, cx: &mut Context<Self>) {
        match self.session.live_mut() {
            Some(live) if live.first_paint => live.first_paint = false,
            _ => return,
        }
        let (_, rows) = self.model.size();
        let brought_back = (0..usize::from(rows)).any(|r| !self.model.row_text(r).is_empty());
        if std::mem::take(&mut self.reattach) && brought_back {
            self.pill = true;
            self.tasks.pill = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REATTACHED_PILL).await;
                let _ = this.update(cx, |p, cx| {
                    p.pill = false;
                    p.changed(cx);
                });
            }));
        }
    }

    /// A fresh model at `cols` × `rows` (a new session): nothing is selected.
    fn reset_model(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        self.model = TermModel::new(cols, rows).with_history_window(self.history_rows);
        let clock = cx.background_executor().clone();
        self.model.enable_cursor_hold(Arc::new(move || clock.now()));
        self.tasks.cursor_hold = None;
        self.snap = None;
        self.selection = SelectionModel::new(usize::from(cols), usize::from(rows));
        self.pointer.clear_hover();
        self.invalidate(cx);
    }

    // ── Sizing ───────────────────────────────────────────────────────────────

    /// Layout measured the grid that fits (`shown` is false for a zero-sized host).
    /// A size is committed once the same one is measured on two frames in a row
    /// (`termFit`'s stabiliser); returns whether another frame is needed.
    pub fn layout_measured(
        &mut self,
        metrics: Metrics,
        grid: (u16, u16),
        shown: bool,
        origin: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.metrics = Some((metrics, origin));
        if self.fit.is_none() && self.committed.is_some_and(|(_, g)| g == grid) {
            return false;
        }
        let fit = self.fit.get_or_insert_with(FitStabilizer::new);
        let proposed = Dims::new(f64::from(grid.1), f64::from(grid.0));
        match fit.tick(shown, Some(proposed)) {
            FitStep::Wait => true,
            FitStep::Commit(Some(d)) => {
                self.fit = None;
                match size_to_send(true, d) {
                    Some(s) => {
                        self.commit(PaneSize::new(s.cols, s.rows), grid, cx);
                        true
                    }
                    None => false,
                }
            }
            FitStep::Commit(None) | FitStep::Abandon | FitStep::Idle => {
                self.fit = None;
                false
            }
        }
    }

    fn commit(&mut self, size: PaneSize, grid: (u16, u16), cx: &mut Context<Self>) {
        let resized = self.committed.is_none_or(|(s, _)| s != size);
        self.committed = Some((size, grid));
        if !resized {
            return;
        }
        self.pointer.clear_hover();
        self.snap = None;
        // A live grid changes only when the server confirms the size (its resize
        // event); without a stream the model follows at once.
        if let Some(live) = self.session.live() {
            if let Err(e) = live.stream.send(Out::Resize(size)) {
                self.write_error = Some(send_error_text(e));
            }
            return;
        }
        self.model.resize(size.cols, size.rows);
        self.sync_selection();
        match &self.session {
            // The stream connects at the size committed when the open lands.
            Session::Opening { .. } | Session::Live(_) => {}
            Session::Closed => self.try_open(cx),
        }
    }

    // ── Input ────────────────────────────────────────────────────────────────

    /// Send finished input down the stream (dropped unless running); whether the
    /// stream took it. Observers hear right after it went.
    fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) -> bool {
        keitora_probe_counters::zone!("keitora.send_input");
        if !self.input_allowed() || bytes.is_empty() {
            return false;
        }
        let Some(live) = self.session.live() else {
            return false;
        };
        match live.stream.send(Out::Input(bytes)) {
            Ok(()) => {
                self.inputs_sent += 1;
                for o in &self.observers {
                    o.input_written();
                }
                self.input_sent(cx);
                true
            }
            Err(e) => {
                self.write_error = Some(send_error_text(e));
                false
            }
        }
    }

    /// Input went out: typing clears the selection and the view returns to the
    /// live tail.
    fn input_sent(&mut self, cx: &mut Context<Self>) {
        self.typed();
        self.scroll_to_live(cx);
    }

    /// Type `text` into the terminal (dropped unless running); whether it was
    /// written.
    pub fn send_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        self.send_input(text.as_bytes().to_vec(), cx)
    }

    /// Send `bytes` (dropped unless running); whether they were written.
    pub fn send_bytes(&mut self, bytes: &[u8], cx: &mut Context<Self>) -> bool {
        self.send_input(bytes.to_vec(), cx)
    }

    /// Route a keystroke and send it when it encodes to bytes; whether it did.
    fn send_key(&mut self, ks: &Keystroke, prefer_text: bool, cx: &mut Context<Self>) -> bool {
        match route_key(&key_input(ks), prefer_text, self.model.app_cursor()) {
            KeyRoute::Encoded(bytes) => {
                self.send_bytes(&bytes, cx);
                true
            }
            KeyRoute::Text | KeyRoute::Unhandled => false,
        }
    }

    /// Whether the terminal itself holds the keyboard. Every key path checks this
    /// and fails closed: while anything inside the pane has focus instead (the
    /// search field, or whatever comes next), nothing it is typed reaches the
    /// terminal.
    fn terminal_has_keys(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        keitora_probe_counters::zone!("keitora.key_down");
        let ks = &ev.keystroke;
        if ks.modifiers.platform || !self.terminal_has_keys(window) {
            return;
        }
        let chord = chord_input(ks);
        // End returns to the live tail while the pill shows (and is not sent).
        if self.live_pill() && is_scroll_to_live_key(&chord) {
            self.jump_to_live(window, cx);
            cx.stop_propagation();
            return;
        }
        // Shift+PageUp/PageDown page through the history; on the alternate screen,
        // which has none, the app gets Page Up/Down instead.
        if let Some(dir) = page_scroll_direction(&chord) {
            self.page_scroll(dir, cx);
            cx.stop_propagation();
            return;
        }
        if self.send_key(ks, ev.prefer_character_input, cx) {
            cx.stop_propagation();
        }
    }

    fn on_send_key(&mut self, action: &SendKey, window: &mut Window, cx: &mut Context<Self>) {
        // Bound in the pane's context, so it fires in the search field too.
        if !self.terminal_has_keys(window) {
            cx.propagate();
            return;
        }
        if let Ok(ks) = Keystroke::parse(action.keystroke) {
            self.send_key(&ks, false, cx);
        }
    }

    /// Ctrl+C, Ctrl+V or Ctrl+Shift+V: paste, copy the selection, or send the key.
    fn on_clipboard_chord(
        &mut self,
        action: &ClipboardChord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Bound in the pane's context, so it fires in the search field too: a paste
        // or SIGINT there must never reach the terminal.
        if !self.terminal_has_keys(window) {
            cx.propagate();
            return;
        }
        let Ok(ks) = Keystroke::parse(action.keystroke) else {
            return;
        };
        let chord = clipboard_action_for_key(&chord_input(&ks), cfg!(windows));
        match ctrl_c_outcome(chord, self.has_selection()) {
            ClipboardKeyOutcome::Paste => self.paste_clipboard(cx),
            ClipboardKeyOutcome::CopySelection => {
                self.copy_selection(cx);
            }
            ClipboardKeyOutcome::SendKey => {
                self.send_key(&ks, false, cx);
            }
        }
    }

    /// The menu's Copy (Cmd+C on a Mac): the selection, if there is one. Never a key for
    /// the shell. Anything else inside the pane (the search field) copies for itself.
    fn on_menu_copy(
        &mut self,
        _: &gpui_kit::component::input::Copy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_has_keys(window) {
            cx.propagate();
            return;
        }
        self.copy_selection(cx);
    }

    /// The menu's Paste (Cmd+V on a Mac): the clipboard, as Ctrl+V pastes on Windows.
    fn on_menu_paste(
        &mut self,
        _: &gpui_kit::component::input::Paste,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminal_has_keys(window) {
            cx.propagate();
            return;
        }
        self.paste_clipboard(cx);
    }

    // ── Paste and drop ───────────────────────────────────────────────────────

    /// Paste what the clipboard holds: text, else an image saved as a clip file (its
    /// quoted path is pasted), else copied files as quoted paths.
    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if !self.input_allowed() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        match paste_plan(clipboard_content(&item)) {
            PastePlan::Text(text) => self.paste_text(&text, cx),
            PastePlan::SaveImage { ext, bytes } => {
                let dir = self.clip_dir.clone();
                let save = cx
                    .background_executor()
                    .spawn(async move { save_clip_image(&dir, &bytes, &ext) });
                self.tasks.clip = Some(cx.spawn(async move |this, cx| {
                    let saved = save.await;
                    let _ = this.update(cx, |p, cx| match saved {
                        Ok(path) => {
                            let text = injection_text_for_paths(&[path.to_string_lossy()]);
                            p.paste_text(&text, cx);
                        }
                        Err(e) => {
                            toast::error(cx, format!("Could not save the pasted image: {e}"));
                        }
                    });
                }));
            }
            PastePlan::Nothing => {}
        }
    }

    /// Paste `text`: newlines become `\r`, markers and NULs are stripped, and it is
    /// bracketed only while the model reports bracketed-paste mode (the stream
    /// writes input verbatim). One over the cap is refused with a toast instead of
    /// being sent. A write that fails for any other reason is recorded and toasted
    /// too.
    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.input_allowed() {
            return;
        }
        let prepared = prepare_paste_text(text);
        if prepared.is_empty() {
            return;
        }
        let bracketed = self.model.bracketed_paste();
        let Some(live) = self.session.live() else {
            return;
        };
        let mut outcome = PasteOutcome::default();
        let mut failed = None;
        deliver_paste(
            &prepared,
            |t| {
                // A size refusal reads as `PasteTooLarge: …`, which becomes the toast.
                let input = paste_input(t, bracketed).map_err(|e| e.to_string())?;
                live.stream
                    .send(Out::Input(input.into_bytes()))
                    .map_err(|e| {
                        let msg = send_error_text(e);
                        failed = Some(msg.clone());
                        msg
                    })
            },
            &mut outcome,
        );
        if outcome.accepted {
            self.inputs_sent += 1;
            self.input_sent(cx);
        }
        if let Some(message) = outcome.refused {
            toast::error(cx, message);
        } else if let Some(e) = failed {
            self.write_error = Some(e.clone());
            toast::error(cx, format!("Paste failed: {e}"));
        }
    }

    /// Files dropped from the OS paste as quoted paths, only into a running pane.
    pub fn drop_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input_allowed() {
            return;
        }
        let list: Vec<String> = paths
            .paths()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let text = injection_text_for_paths(&list);
        if !text.is_empty() {
            self.paste_text(&text, cx);
            window.focus(&self.focus, cx);
        }
    }

    // ── Scrolling and the live tail ──────────────────────────────────────────

    fn on_scroll(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        // Ctrl+wheel is not the terminal's (the zoom stays on Ctrl+= / Ctrl+-).
        if ev.modifiers.control {
            return;
        }
        if !self.input_allowed() {
            self.wheel_carry = 0.0;
            return;
        }
        let Some((m, origin)) = self.metrics else {
            return;
        };
        let (delta, mode) = match ev.delta {
            ScrollDelta::Pixels(p) => (f64::from(f32::from(p.y)), WheelDeltaMode::Pixel),
            ScrollDelta::Lines(p) => (f64::from(p.y), WheelDeltaMode::Line),
        };
        // Horizontal-only movement has nothing to scroll.
        if delta == 0.0 {
            return;
        }
        let (cols, rows) = self.model.size();
        let (col, row) = cell_at(ev.position, origin, m, cols, rows).unwrap_or_else(|| {
            let c = wheel_cell(
                f64::from(f32::from(ev.position.x - origin.x)),
                f64::from(f32::from(ev.position.y - origin.y)),
                f64::from(m.cell_w),
                f64::from(m.line_h),
                usize::from(cols),
                usize::from(rows),
            );
            (c.column as u16, c.row as u16)
        });
        let Some((dir, lines)) = wheel_scroll(
            delta,
            mode,
            f64::from(m.line_h),
            f64::from(rows),
            &mut self.wheel_carry,
        ) else {
            return;
        };
        let mods = WheelMods {
            shift: ev.modifiers.shift,
            alt: ev.modifiers.alt,
        };
        match route_wheel(*self.model.term().mode(), dir, lines, col, row, mods) {
            WheelRoute::Pty(bytes) => self.send_wheel(bytes),
            WheelRoute::Local(n) => {
                self.scroll_view(n, cx);
            }
            WheelRoute::None => {}
        }
    }

    /// Mouse reports or arrow keys from the wheel, straight to the app: not
    /// typing, so the selection and the view stay as they are.
    fn send_wheel(&mut self, bytes: Vec<u8>) {
        let Some(live) = self.session.live() else {
            return;
        };
        match live.stream.send(Out::Input(bytes)) {
            Ok(()) => self.inputs_sent += 1,
            Err(e) => self.write_error = Some(send_error_text(e)),
        }
    }

    /// Move the view `lines` rows (positive: into history), clamped to what the
    /// archive and history hold. The selection stays on its text, the link under
    /// the pointer is read again, and the pane redraws. A view that reached the top
    /// asks for older history. Returns how far the view moved.
    fn scroll_view(&mut self, lines: i32, cx: &mut Context<Self>) -> i32 {
        if lines == 0 {
            return 0;
        }
        let moved = self.model.scroll_display(lines);
        self.view_moved(moved, cx);
        if lines > 0 && self.model.at_top() {
            self.fetch_older_history();
        }
        moved
    }

    /// Ask the stream for the chunk of history above the archive, when the
    /// archive has room for it. The stream sends it only when one is due (the
    /// window filled, none in flight, older rows exist), so asking again while
    /// one is in flight is harmless. It lands above the archive with the view
    /// staying where it is.
    fn fetch_older_history(&mut self) {
        if !self.model.wants_older_history() {
            return;
        }
        let Some(live) = self.session.live() else {
            return;
        };
        if let Err(e) = live.stream.send(Out::FetchOlder) {
            self.write_error = Some(send_error_text(e));
        }
    }

    /// Whether [`Self::fetch_older_history`] would ask for rows now.
    fn can_fetch_older_history(&self) -> bool {
        self.model.wants_older_history()
            && self
                .session
                .live()
                .is_some_and(|live| live.stream.diagnostics().can_fetch_older)
    }

    /// Fit the selection to the grid and tell it which row the view's top shows.
    fn sync_selection(&mut self) {
        let (cols, rows) = self.model.size();
        self.selection.resize(usize::from(cols), usize::from(rows));
        self.selection.set_view_top(self.model.view_top());
    }

    /// The view moved `moved` rows: the selection (in absolute rows) stays on its
    /// text, a held drag's head follows the pointer, and the new rows are drawn.
    fn view_moved(&mut self, moved: i32, cx: &mut Context<Self>) {
        if moved == 0 {
            return;
        }
        self.sync_selection();
        self.after_view_moved();
        self.invalidate(cx);
    }

    /// A page of history up or down (a screen less one row). On the alternate
    /// screen, which keeps no history, the app gets Page Up or Page Down.
    pub fn page_scroll(&mut self, dir: ScrollDirection, cx: &mut Context<Self>) {
        if !self.input_allowed() {
            return;
        }
        if self.model.alt_screen() {
            self.send_bytes(&page_key_bytes(dir), cx);
            return;
        }
        let lines = i32::try_from(page_scroll_lines(self.model.size().1)).unwrap_or(i32::MAX);
        self.scroll_view(
            match dir {
                ScrollDirection::Up => lines,
                ScrollDirection::Down => -lines,
            },
            cx,
        );
    }

    /// The pill (or End): back to the live tail, with the keyboard on the pane.
    pub fn jump_to_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to_live(cx);
        window.focus(&self.focus, cx);
    }

    /// Back to the live tail; whether the view moved.
    fn scroll_to_live(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.model.scrolled_back() {
            return false;
        }
        let moved = self.model.scroll_to_live();
        self.view_moved(moved, cx);
        true
    }

    // ── Paint stamps ─────────────────────────────────────────────────────────

    /// The paint of this render is stamped while an observer asks for it.
    fn paint_stamp(&self) -> Option<u64> {
        self.observers
            .iter()
            .any(|o| o.stamps_paints())
            .then_some(self.version)
    }

    /// Model `version` reached the screen at `t` (the frame after its paint).
    pub fn on_painted(&mut self, version: u64, t: Instant) {
        for o in &self.observers {
            o.painted(version, t);
        }
    }

    /// A stamped paint ended at `paint_end` and its draw went through `Present` at
    /// `presented`: hand observers its stamps, with DWM's clock on the first draw
    /// of its version.
    #[cfg(any(test, feature = "perf"))]
    pub fn on_drawn(
        &mut self,
        drawn: super::element::PaintTrace,
        paint_end: Instant,
        presented: Instant,
    ) {
        let first = self.traced_version.is_none_or(|v| drawn.version > v);
        self.traced_version = Some(drawn.version);
        let stamps = DrawStamps {
            version: drawn.version,
            render: drawn.render,
            prepaint_start: drawn.prepaint_start,
            prepaint_end: drawn.prepaint_end,
            paint_end,
            presented: Some(presented),
            dwm: if first { dwm_clock() } else { None },
            line_misses: drawn.shaped,
        };
        for o in &self.observers {
            o.drawn(&stamps);
        }
    }

    // ── Drawing ──────────────────────────────────────────────────────────────

    /// The model's snapshot at this version. A new one rebuilds only the rows that
    /// changed since the last (which lends it the rest).
    fn snapshot(&mut self) -> Rc<GridSnapshot> {
        match &self.snap {
            Some((v, s)) if *v == self.version => s.clone(),
            _ => {
                let prev = self.snap.take().map(|(_, s)| s);
                let pal = self.palette();
                let s = Rc::new(self.model.snapshot_update(prev.as_deref(), &pal));
                self.snap = Some((self.version, s.clone()));
                s
            }
        }
    }

    fn palette(&self) -> Palette {
        self.resolved.palette()
    }

    fn colors(&self) -> PaneColors {
        let r = &self.resolved;
        PaneColors {
            background: r.background,
            foreground: r.foreground,
            cursor: r.cursor,
            cursor_accent: r.cursor_accent,
            selection: r.selection,
        }
    }

    fn overlay(&self, t: &RailTheme, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        let spec = session_overlay_spec(
            self.status,
            self.spinner_due,
            self.failure.as_deref(),
            self.launch.as_ref(),
            self.recovery_message,
            self.recovery_has_item,
        )?;
        let suspended = self.status == Status::Suspended;
        let lane = self.lane.clone();
        // What a screen reader hears: the message (a polite live region), the spinner
        // named by it too (React's "Connecting"/"Recovering" spinner labels).
        // Named only once it shows a message: the brief dimmed overlay of a fast attach
        // (before the spinner's delay) says nothing, as it shows nothing.
        let status_name: Option<SharedString> = spec.message.clone().map(Into::into);
        let spinner = spec.spinner.then(|| {
            // Turned in the scene, so the pane doesn't re-render for it; GPUI draws it
            // still under reduced motion.
            let spin = std::time::Duration::from_millis(900);
            svg()
                .path(icon("loader-circle"))
                .size(px(22.))
                .text_color(hsla(t.accent))
                .with_timed_transformation(
                    gpui_kit::TimedTransformation::rotation(spin, Transformation::default())
                        .with_max_fps(30.0),
                )
                .id("pane-spinner")
                .role(Role::ProgressIndicator)
                .when_some(status_name.clone(), |d, n| d.aria_label(n))
                .test_support()
                .into_any_element()
        });
        let message = spec.message.map(|m| {
            div()
                .text_size(px(13.))
                .child(SharedString::from(m.clone()))
                .test_text(m)
        });
        let detail = spec.detail.map(|d| {
            div()
                .max_w(px(420.))
                .text_size(px(12.))
                .text_color(hsla(t.tx3))
                .child(SharedString::from(d.clone()))
                .test_text(d)
        });
        let buttons = (!spec.buttons.is_empty()).then(|| {
            div().flex().gap(px(10.)).justify_center().children(
                spec.buttons
                    .iter()
                    .map(|&b| overlay_button(&lane, b, t, cx)),
            )
        });
        Some(
            div()
                .id(ids::pane_overlay(&self.lane))
                .role(Role::Status)
                .when_some(status_name, |d, n| d.aria_label(n))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .bg(hsla(mix(t.bg0, 82.0, crate::theme::color::TRANSPARENT)))
                .text_color(hsla(t.tx2))
                // The overlay is the hit-test target, not the terminal beneath.
                .occlude()
                // A suspended session resumes on a click anywhere on it; its Resume button
                // is the keyboard path.
                .when(suspended, |d| {
                    d.on_click(cx.listener(|_, _, _, cx| cx.emit(PaneRequest::RecoveryFocus)))
                })
                .children(spinner)
                .children(message)
                .children(detail)
                .children(buttons)
                .a11y_live()
                .test_support()
                .into_any_element(),
        )
    }
}

fn overlay_button(
    lane: &str,
    b: OverlayButton,
    t: &RailTheme,
    cx: &mut Context<TerminalPane>,
) -> impl IntoElement {
    let base = div()
        .id(ids::pane_button(lane, b.id()))
        .role(Role::Button)
        .aria_label(b.label())
        .px(px(14.))
        .py(px(6.))
        .rounded(px(6.))
        .border_1()
        .text_size(px(12.))
        .font_weight(FontWeight(650.))
        .cursor_pointer()
        .on_click(cx.listener(move |p, _, _, cx| {
            // A button's press is not also a click on the overlay under it.
            cx.stop_propagation();
            p.press(b, cx)
        }));
    let styled = if b.primary() {
        base.bg(hsla(t.accent))
            .border_color(hsla(t.accent))
            .text_color(hsla(t.on_accent))
            .hover(|s| s.opacity(0.92))
    } else {
        base.border_color(hsla(t.line))
            .text_color(hsla(t.tx2))
            .hover(|s| s.bg(hsla(t.bg1)))
    };
    styled.child(b.label()).test_support()
}

impl Render for TerminalPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if let Some(e) = &self.eager {
            e.drawn(now);
        }
        let stamp = self.paint_stamp();
        #[cfg(test)]
        {
            self.renders += 1;
        }
        crate::counters::pane_rendered();
        // Frames since the last render only marked the hover stale: read it once.
        if self.hover_stale() {
            self.resolve_hover();
        }
        let t = *RailTheme::of(cx);
        let element = TerminalElement {
            view: cx.entity(),
            snap: self.snapshot(),
            focus: self.focus.clone(),
            font: self.font.clone(),
            font_size: self.font_size,
            metrics: self.metrics_source,
            colors: self.colors(),
            theme: self.theme.key,
            lines: self.lines.clone(),
            marked: self.marked.clone(),
            stamp,
            #[cfg(any(test, feature = "perf"))]
            rendered_at: stamp.map(|_| now),
            selection: self.selection_cells(),
            link: self.pointer.hover().map(|l| l.range),
        };
        // The hovered link's text (or URI), bottom left, as React shows it.
        let tip = self.pointer.hover().map(|l| {
            div()
                .absolute()
                .bottom(px(12.))
                .left(px(12.))
                .max_w(px(640.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(4.))
                .bg(gpui_kit::rgb(LINK_TIP_BG))
                .text_color(gpui_kit::rgb(0xffffff))
                .text_size(px(12.))
                .child(SharedString::from(l.text.clone()))
                .test_text(format!("link: {}", l.text))
        });
        let menu_pane = cx.entity().downgrade();
        let overlay = self.overlay(&t, cx);
        let search = self.search_bar(&t, cx);
        let pill = self.pill.then(|| {
            div()
                .id(ids::pane_pill(&self.lane))
                .absolute()
                .top(px(10.))
                .right(px(16.))
                .px(px(10.))
                .py(px(3.))
                .rounded_full()
                .bg(hsla(t.bg2))
                .border_1()
                .border_color(hsla(t.line))
                .text_size(px(11.5))
                .text_color(hsla(t.tx2))
                .child("↩ reattached")
                .test_support()
        });
        // How the launch came back: one dim line at the top edge, in the pane's font at 0.9
        // of its size. It takes no pointer events: a press on it reaches the terminal.
        let notice = self.notice.clone().map(|line| {
            div()
                .id(ids::pane_notice(&self.lane))
                .absolute()
                .top(px(6.))
                .left(px(8.))
                .right(px(8.))
                .whitespace_nowrap()
                .overflow_hidden()
                .font(self.font.clone())
                .text_size(px(self.font_size * 0.9))
                .text_color(element::color(self.resolved.foreground.dimmed()))
                .test_text(line.clone())
                .child(line)
                .test_support()
        });
        // "↓ live": a click jumps back to the live tail; the pane keeps the keyboard.
        let live = self.live_pill().then(|| {
            div()
                .id(ids::pane_live(&self.lane))
                .absolute()
                .bottom(px(12.))
                .right(px(18.))
                .px(px(10.))
                .py(px(3.))
                .rounded_full()
                .bg(hsla(t.accent))
                .text_color(hsla(t.on_accent))
                .text_size(px(11.5))
                .font_weight(FontWeight(650.))
                .cursor_pointer()
                .on_click(cx.listener(|p, _, window, cx| p.jump_to_live(window, cx)))
                .tooltip(crate::banners::tip(LIVE_PILL_TITLE.into()))
                // A click on the pill is the pill's, not the grid's.
                .occlude()
                .child("↓ live")
                .test_support()
        });
        // A file dragged over a running pane: an accent outline over the whole pane.
        let accent = hsla(t.accent);
        let drop_target = self.input_allowed().then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(px(6.))
                .drag_over::<ExternalPaths>(move |s, _, _, _| {
                    s.border_2().border_color(accent).bg(accent.opacity(0.08))
                })
        });
        div()
            .id(ids::pane(&self.lane))
            .role(Role::Terminal)
            .aria_label(self.a11y_name.clone())
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::on_send_key))
            .on_action(cx.listener(Self::on_clipboard_chord))
            .on_action(cx.listener(Self::on_open_search))
            .on_action(cx.listener(Self::on_find_older))
            .on_action(cx.listener(Self::on_find_newer))
            .on_action(cx.listener(Self::on_close_search))
            .on_action(cx.listener(Self::on_copy_hit))
            .when(cfg!(target_os = "macos"), |d| {
                d.on_action(cx.listener(Self::on_menu_copy))
                    .on_action(cx.listener(Self::on_menu_paste))
            })
            .on_scroll(cx.listener(Self::on_scroll))
            .on_drop(
                cx.listener(|p, paths: &ExternalPaths, window, cx| p.drop_paths(paths, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            )
            // `.term-host`: the terminal inset by 6px 8px.
            .child(div().size_full().px(px(8.)).py(px(6.)).child(element))
            .children(drop_target)
            .children(tip)
            .children(notice)
            .children(pill)
            .children(live)
            .children(search)
            .children(overlay)
            .test_support()
            // Copy and Paste, as the webview's menu offers them over xterm.
            .context_menu(move |menu, window, cx| {
                let Some(pane) = menu_pane.upgrade() else {
                    return menu;
                };
                let rows = pane.update(cx, |p, _| p.menu_opened());
                let pick: crate::menu::OnPick<MenuItem> = Rc::new(move |item, window, cx| {
                    pane.update(cx, |p, cx| p.menu_pick(item, window, cx));
                });
                let _ = window;
                crate::menu::fill(menu, &rows, pick)
            })
    }
}

impl EntityInputHandler for TerminalPane {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    /// Committed text (a typed character, or the IME's result) goes to the shell.
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.send_text(text, cx);
        cx.notify();
    }

    /// An IME composition: shown at the cursor, not sent.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    /// The cursor cell, so the IME window opens next to it.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: gpui_kit::Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui_kit::Bounds<Pixels>> {
        let (m, origin) = self.metrics?;
        let (row, col) = self.model.cursor();
        Some(gpui_kit::Bounds::new(
            gpui_kit::point(
                origin.x + px(m.cell_w) * col as f32,
                origin.y + px(m.line_h) * row as f32,
            ),
            gpui_kit::size(px(m.cell_w), px(m.line_h)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_system_has_its_own_fallback_fonts() {
        assert_eq!(
            super::terminal_fallbacks(false),
            ["Cascadia Mono", "Consolas"]
        );
        let mac = super::terminal_fallbacks(true);
        assert_eq!(mac.first(), Some(&"SF Mono"));
        for name in [
            "Menlo",
            "PingFang SC",
            "Hiragino Sans",
            "Apple SD Gothic Neo",
        ] {
            assert!(mac.contains(&name), "{name}");
        }
        assert_eq!(mac.last(), Some(&"Apple Color Emoji"));
    }

    use super::*;

    #[test]
    fn pane_wake_and_pump_split_by_shown() {
        let reg = keitora_probe_counters::Registry::new();
        count_wake(&reg);
        count_wake(&reg);
        record_pump(&reg, true, std::time::Duration::from_micros(40));
        record_pump(&reg, false, std::time::Duration::from_micros(7));
        record_pump(&reg, false, std::time::Duration::from_micros(9));
        assert_eq!(reg.counter(Counter::PaneWake), 2);
        let (shown, hidden) = (reg.hist(Hist::PumpVisible), reg.hist(Hist::PumpHidden));
        assert_eq!((shown.n, shown.max_us), (1, 40));
        assert_eq!((hidden.n, hidden.max_us), (2, 9));
    }

    #[test]
    fn a_local_size_refusal_reads_in_the_view_s_words() {
        let msg = paste_refused_message(PasteRefusal {
            bytes: (2.4 * 1024.0 * 1024.0) as u64,
            limit: 1_048_576,
        });
        assert_eq!(msg, "Paste refused: 2.4 MB is over the 1.0 MB limit.");
    }

    #[test]
    fn a_fallback_refusal_marks_its_size_as_an_estimate() {
        let msg = fallback_paste_refused_message(PasteRefusal {
            bytes: 30 * 1024,
            limit: 24576,
        });
        assert_eq!(
            msg,
            "Paste too large to send while reconnecting (~30 KB, limit 24 KB)."
        );
    }

    #[test]
    fn the_paste_refusal_lines_have_no_em_dashes() {
        let r = PasteRefusal { bytes: 5, limit: 1 };
        assert!(!paste_refused_message(r).contains('\u{2014}'));
        assert!(!fallback_paste_refused_message(r).contains('\u{2014}'));
    }
}
