//! The harness's command line, parsed with clap (`keitora-harness --help` lists it all):
//!
//! ```text
//! keitora-harness demo [--view focus|board|grid|rail] [--terminals mock|isolated-patched]
//!              [--herdr-patched-bin herdr.exe] [--diff WORKTREE] [LOOK] [TERM] [UPDATER]
//! keitora-harness screenshot OUT [--home DIR] [--view …] [--diff WT [--diff-demo …]]
//!              [--drag-demo] [--pane-demo …] [--board-demo …] [--dialog-demo …]
//!              [--toast-demo …] [--settings-demo …] [--demo surface:variant]
//!              [--pulse-pose peak|rest] [--marquee-pose 0.5 --marquee-lane group/lane]
//! keitora-harness perf startup [--all-surfaces] | live [--seconds 10] | drag | board | diff
//!              [--view …] [--perf-out f.json] [LOOK] [TERM]
//! keitora-harness perf live [--terminals mock] [--flood-panes 1] [--sample-secs 15]
//! keitora-harness perf typing [--terminals mock|isolated-patched] [--keys 500] [--runs 3]
//!              [--injector hires|gpui] [--load-panes 3] [--perf-out f.json]
//!              [--screen normal|dense|dense-stream] [--pointer-over-pane]
//!              [--pane-agent shell|fake-redraw] [--load-label LABEL]
//! keitora-harness perf switch --mode warm|cold [--switches 40] [--terminals mock] [LOOK]
//! keitora-harness perf rail-scroll [--view rail] [LOOK]
//! keitora-harness perf resize [--steps 30] [--load-panes 3] [--terminals mock] [LOOK]
//! keitora-harness smoke [--terminals mock|isolated-patched] [--perf-out f.json]
//! keitora-harness session-smoke --home DIR [--lane group/lane] [--perf-out f.json]
//! keitora-harness perf session-start --home DIR [--launches 5] [--lane group/lane]
//!              [--perf-out f.json]
//! keitora-harness perf resume --home DIR --phase seed|boot [--sessions 12] [--perf-out f.json]
//!
//! LOOK:    --scenario --theme --reduced-motion --tick-ms --expanded --hints --width --height
//! TERM:    --terminal-theme --font-size --present eager|vsync
//! UPDATER: --updater mock|release|off --update-url <url> --update-dry-run
//! ```
//!
//! `demo` (also the run with no command) is the app over the Demo world: nothing is saved
//! and no home is read. A screenshot shows the demo data too, or the home `--home DIR`
//! names (through the real backend, with the mock terminals); `session-smoke` runs on the
//! home `--home` names (a Test home with its fake agents: `scripts/test-home.ps1`), and an
//! uninstalled harness given no home for it is refused. `perf startup` and `perf live` run
//! on the home `--home` names when given one (else the demo data), `perf session-start` and
//! `perf resume` only on one; the other perf runs and the smoke show the demo data.
//!
//! clap parses into a [`Cli`] and checks every value (each choice is a `ValueEnum`, each
//! number a ranged parser); each group of flags then copies its values into the [`Options`]
//! the run takes, and [`check`] refuses the combinations the command tree can't keep apart
//! by itself. A command whose feature this build lacks still parses: `main` refuses it
//! ([`Options::missing_feature`]).
//!
//! `session-smoke` (a `--features perf` build) is the scripted end-to-end run of a real
//! session on a home's own server: it launches a lane's session, types and times an echo,
//! terminates, launches again, restarts, stops every session and stops the server, then
//! writes a report (`--perf-out`) and exits non-zero on any failed step
//! (`session_smoke`).
//!
//! Every command also takes the Run settings' flags (`keitora_core::run::RunArgs`): `--home
//! DIR` puts every path of the run under one folder, and `--keitora-home`, `--config-home`,
//! `--data-dir`, `--user-home`, `--herdr-home`, `--herdr-bin` (`--herdr-patched-bin`, the
//! perf fork's build, fills it too), `--agents machine|DIR` and `--pane-env stock|process`
//! name one each.

use std::path::PathBuf;

use clap::builder::{PossibleValuesParser, TypedValueParser};

use keitora_demo::SCENARIOS;
use keitora_surfaces::SettingsSection;
use keitora_terminal::font_size::{TERM_FONT_MAX, TERM_FONT_MIN};
#[cfg(test)]
#[cfg(test)]
use keitora_terminal::themes::ThemeKey;
use keitora_terminal::themes::THEMES;

use keitora_app::boot::Scenario;
use keitora_app::config::{AppConfig, Persist, PresentMode, ThemeMode, WindowPlan, THEME_MODES};
use keitora_app::config::{RunFlags, UpdaterChoice, ViewChoice, DEFAULT_TICK_MS};
use keitora_core::run::{ProcessEnv, RunError, RunSettings};

/// The live window of `perf live` by default.
pub const DEFAULT_SECONDS: f32 = 10.0;
/// `perf typing`'s keys per repeat and repeats by default (the spike's run).
#[cfg(feature = "perf")]
pub const DEFAULT_KEYS: usize = 500;
#[cfg(feature = "perf")]
pub const DEFAULT_RUNS: u32 = 3;
/// The most `--load-panes`: the panes besides the typed one under the pane cap.
pub const MAX_LOAD_PANES: usize = 3;
/// `perf switch`'s switches by default.
pub const DEFAULT_SWITCHES: usize = 40;
/// `perf resize`'s window resizes by default.
pub const DEFAULT_STEPS: usize = 30;
/// `perf live --flood-panes`'s memory sample interval by default, in seconds.
pub const DEFAULT_SAMPLE_SECS: u64 = 15;
/// `perf session-start`'s launches by default (the first cold, the rest warm), and the most.
pub const DEFAULT_LAUNCHES: usize = 5;
pub const MAX_LAUNCHES: usize = 10;
/// `perf resume`'s sessions by default, and the most.
pub const DEFAULT_SESSIONS: usize = 12;
pub const MAX_SESSIONS: usize = 24;

/// `perf resume`'s half of a measured reboot.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumePhase {
    /// Launch the sessions, then exit with them live (no stop): the server goes with the run.
    Seed,
    /// Boot again and time the recovery that resumes them.
    Boot,
}

/// What the typed pane shows while `perf typing` types (`--screen`, the mock only).
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenChoice {
    /// The prompt alone.
    #[default]
    Normal,
    /// The screen under the prompt rows filled with coloured words.
    Dense,
    /// The dense fill, its bottom rows repainted 30 times a second while keys echo.
    DenseStream,
}

/// What runs in the typed pane while `perf typing` types (`--pane-agent`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaneAgent {
    /// The pane's shell, at its prompt.
    #[default]
    Shell,
    /// The fake agent in its redraw mode, launched from the shell on a throwaway Test
    /// home: a four-row frame redrawn on every key (isolated-patched only).
    FakeRedraw,
}

/// The name clap gives `v` on the command line, which reports reuse.
#[cfg_attr(not(feature = "perf"), allow(dead_code))]
pub fn value_name<V: clap::ValueEnum>(v: V) -> String {
    v.to_possible_value()
        .map(|p| p.get_name().to_string())
        .unwrap_or_default()
}

/// The longest `--load-label`.
pub const MAX_LOAD_LABEL: usize = 40;

/// `--load-label`: 1 to 40 characters of `[a-z0-9:._-]` (a load profile's canonical name).
pub fn load_label(v: &str) -> Result<String, String> {
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || ":._-".contains(c);
    if v.is_empty() || v.len() > MAX_LOAD_LABEL || !v.chars().all(ok) {
        return Err(format!(
            "wants 1 to {MAX_LOAD_LABEL} characters of a-z, 0-9, ':', '.', '_' or '-'"
        ));
    }
    Ok(v.to_string())
}

/// Which lanes `perf switch` cycles (`--mode`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchMode {
    /// Four lanes whose panes are all held: no switch opens a pane.
    Warm,
    /// Eight lanes through the four pane slots: every switch opens a pane.
    Cold,
}

/// What times each typed key's release (`--injector`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectorChoice {
    /// A thread on a high-resolution waitable timer, keys on a jittered schedule.
    Hires,
    /// GPUI timers, a key every 50 ms.
    Gpui,
}

/// Why `--terminals scratch` (panes on the live server) is refused.
const SCRATCH_REMOVED: &str = "--terminals scratch was removed: panes need keitora-herdr's \
                               byte stream (use --terminals isolated-patched)";

/// Where the terminals come from (`--terminals`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalsChoice {
    /// Scripted mock content; nothing touches herdr.
    Mock,
    /// Scratch panes on a private keitora-herdr server the app starts and owns.
    /// (Live-server panes are gone: the pane speaks only keitora-herdr's byte
    /// stream, which a stock live server does not serve.)
    IsolatedPatched,
    /// Panes on the home's own keitora-herdr server, where the real backend's sessions run
    /// (`main` picks it for an interactive run on a home).
    Managed,
}

impl TerminalsChoice {
    /// Real herdr panes (on the private server), whose prompts show the temp folder.
    pub fn is_herdr(self) -> bool {
        self != TerminalsChoice::Mock
    }
}

/// `--terminals` on a plain run: a demo run's (a run on a home uses the home's server).
#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum AnyTerminals {
    /// Scripted mock content.
    Mock,
    /// A private keitora-herdr server this run starts and stops.
    IsolatedPatched,
    #[value(hide = true)]
    Scratch,
}

/// `--terminals` on a scripted run of the focus view.
#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum DrivenTerminals {
    /// Scripted mock content.
    Mock,
    /// A private keitora-herdr server this run starts and stops.
    IsolatedPatched,
    #[value(hide = true)]
    Scratch,
}

impl AnyTerminals {
    fn choice(self) -> Result<TerminalsChoice, String> {
        match self {
            AnyTerminals::Mock => Ok(TerminalsChoice::Mock),
            AnyTerminals::IsolatedPatched => Ok(TerminalsChoice::IsolatedPatched),
            AnyTerminals::Scratch => Err(SCRATCH_REMOVED.into()),
        }
    }
}

impl DrivenTerminals {
    fn choice(self) -> Result<TerminalsChoice, String> {
        match self {
            DrivenTerminals::Mock => Ok(TerminalsChoice::Mock),
            DrivenTerminals::IsolatedPatched => Ok(TerminalsChoice::IsolatedPatched),
            DrivenTerminals::Scratch => Err(SCRATCH_REMOVED.into()),
        }
    }
}

/// A scripted pane state for screenshots (`--pane-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneDemo {
    /// The shown pane's shell exits: the ended overlay.
    Ended,
    /// Zoom in three steps: the larger font and its size readout.
    Zoom,
    /// A drag selection over the demo output.
    Selection,
    /// The pointer over a printed web link: its underline and tooltip.
    Link,
    /// The search bar after a jump to a hit in history, the hit highlighted.
    Search,
}

/// A scripted board state for screenshots (`--board-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardDemo {
    /// An Open card held over an idle row: the lifted copy and every lane's chip.
    Drag,
    /// A card's "Dispatch to…" menu, open.
    Menu,
    /// The Open lane's tag filter, open with a tag selected.
    Filter,
    /// A task with dependencies and activity in the inspector.
    Inspector,
    /// The cards region with the keyboard, a card selected from it.
    Cards,
}

/// The diff view's state before a screenshot (`--diff-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffDemo {
    /// The inline mode.
    Inline,
    /// Side by side (the default mode).
    Sbs,
    /// The base picker's menu, open.
    Picker,
    /// A base that doesn't resolve: the error strip and an empty list.
    Error,
}

/// A dialog opened before a screenshot (`--dialog-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogDemo {
    /// Remove project's confirm.
    Confirm,
    /// The same, with the keyboard on its first footer button (Tab from the surface).
    ConfirmFocused,
    /// Restart's confirm.
    Restart,
    /// Quit's confirm.
    Quit,
    /// The new worktree form.
    CreateWorktree,
    /// The add-project form.
    AddProject,
    /// The add-project flow at its worktree picker.
    Picker,
    /// The board's New task form.
    TaskNew,
    /// The inspector's Edit task form.
    TaskEdit,
    /// The herdr upgrade dialog on a soft "too old" prompt with sessions running.
    DepsUpgrade,
    /// The agent CLI update dialog, its update run and reported.
    AgentUpdate,
}

/// The pose a screenshot holds the pulses at (`--pulse-pose`), so it is deterministic.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PulsePose {
    /// The peak: shapes faded, glows full.
    Peak,
    /// At rest: shapes full, no glow.
    Rest,
}

impl PulsePose {
    /// How far to the peak the pulses are held (`motion::HeldPulse`).
    #[cfg(any(test, feature = "screenshot"))]
    pub fn level(self) -> f32 {
        match self {
            PulsePose::Peak => 1.0,
            PulsePose::Rest => 0.0,
        }
    }
}

/// A toast raised before a screenshot (`--toast-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastDemo {
    /// An error.
    Error,
    /// A success.
    Success,
    /// An info toast.
    Info,
    /// An error with an action button.
    Action,
    /// An attention toast.
    Attention,
    /// An error bottom-right and an attention toast top-right.
    Both,
}

/// The settings drawer before a screenshot (`--settings-demo`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsDemo {
    /// General.
    General,
    /// General, scrolled to the providers.
    Providers,
    /// General, scrolled to the daemon.
    Daemon,
    /// Health.
    Health,
    /// Dependencies.
    Deps,
}

/// Where `--settings-demo` scrolls the drawer (the screenshot maps it to the app's
/// `SettingsScroll`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsScroll {
    /// The first provider group.
    Providers,
    /// The Daemon section.
    Daemon,
}

impl SettingsDemo {
    fn pose(self) -> (SettingsSection, Option<SettingsScroll>) {
        match self {
            SettingsDemo::General => (SettingsSection::General, None),
            SettingsDemo::Providers => (SettingsSection::General, Some(SettingsScroll::Providers)),
            SettingsDemo::Daemon => (SettingsSection::General, Some(SettingsScroll::Daemon)),
            SettingsDemo::Health => (SettingsSection::Health, None),
            SettingsDemo::Deps => (SettingsSection::Deps, None),
        }
    }
}

/// `--demo surface:variant`: a banner or overlay posed before a screenshot, by name. A
/// screenshot build checks it against the app's poses (`harness::demo::Demo`); a build
/// without the screenshot feature refuses the screenshot anyway.
fn demo_name(v: &str) -> Result<String, String> {
    #[cfg(feature = "screenshot")]
    {
        keitora_app::harness::demo::Demo::parse(v).map(|d| d.name())
    }
    #[cfg(not(feature = "screenshot"))]
    {
        Ok(v.to_string())
    }
}

/// What a run does: one subcommand's job.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Run {
    /// The app over the Demo world (`demo`, or no command).
    #[default]
    Demo,
    /// Render offscreen to this PNG and exit.
    Screenshot(PathBuf),
    /// Measure a scripted run, report its numbers, and exit (`perf`).
    Measure(Measure),
    /// Drive two lanes (type, paste, scroll), close, and account for every pane.
    Smoke,
    /// The scripted session run on a home (`focus::session_smoke`).
    SessionSmoke,
}

/// A `perf` run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// The time to the first rail frame and the memory then.
    Startup,
    /// Renders, CPU and the tick cost while live.
    Live,
    /// A scripted drag in the rail, with its frame times.
    Drag,
    /// The board (`board_perf`): its first frame and memory, a `TasksChanged` update, a card
    /// drag, the dispatch menu and the tag filter.
    Board,
    /// The diff view (`diff_perf`): opening it, selecting, scrolling, toggling.
    Diff,
    /// Type a seeded workload into the shown pane and time each key.
    Typing,
    /// Switch lanes from the rail, timed from the click to the target's first paint.
    Switch,
    /// Scroll the rail from top to bottom and back, timing each frame's draw.
    RailScroll,
    /// Resize the window through a cycle of sizes, timing each resize's draw.
    Resize,
    /// Launch a lane's session again and again on a home, timing each launch's stages
    /// (`session_start`).
    SessionStart,
    /// One half of a reboot on a home: seed live sessions, or boot and time their resume
    /// (`resume_perf`).
    Resume,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// What this run does.
    pub run: Run,
    /// `None` until given: the focus view, or the rail for the perf runs.
    pub view: Option<ViewChoice>,
    pub scenario: String,
    /// `--theme`: the mode for this run, never saved; `None` starts in the stored one (a
    /// run that keeps state) or Dark.
    pub theme: Option<ThemeMode>,
    pub terminals: TerminalsChoice,
    /// The patched herdr for `isolated-patched`; `None` is the default install path.
    pub herdr_patched_bin: Option<PathBuf>,
    /// Extra panes printing output while `perf typing` types or `perf resize` resizes.
    pub load_panes: usize,
    /// What the typed pane shows while `perf typing` types.
    pub screen: ScreenChoice,
    /// Park the pointer over the typed pane's dense screen before the first key.
    pub pointer_over_pane: bool,
    /// What runs in the typed pane while `perf typing` types.
    pub pane_agent: PaneAgent,
    /// `perf typing`'s `--load-label`: written to the report as `env.load_profile` (the
    /// load a runner keeps beside the run; the harness never starts load itself).
    pub load_label: Option<String>,
    /// `perf switch`'s lanes (`None` until given).
    pub switch_mode: Option<SwitchMode>,
    /// `perf switch`'s switches.
    pub switches: usize,
    /// `perf resize`'s window resizes.
    pub steps: usize,
    /// `perf live`'s hidden panes flooding one row each (the soak).
    pub flood_panes: usize,
    /// `perf live`'s memory sample interval when it floods, in seconds.
    pub sample_secs: u64,
    /// A terminal palette key; `None` follows the app theme.
    pub terminal_theme: Option<String>,
    /// The terminal font size; `None` is the stored one.
    pub font_size: Option<f32>,
    /// When a shown pane's new output is drawn: at once (eager) or at the next
    /// vsync tick.
    pub present: PresentMode,
    pub pane_demo: Option<PaneDemo>,
    pub board_demo: Option<BoardDemo>,
    pub toast_demo: Option<ToastDemo>,
    pub dialog_demo: Option<DialogDemo>,
    /// The settings drawer, open at this section, before the screenshot.
    pub settings_demo: Option<SettingsSection>,
    /// `--settings-demo providers|daemon`: the drawer at General, scrolled to that section.
    pub settings_scroll: Option<SettingsScroll>,
    /// Open this worktree's diff view in the active project at start (`--diff`).
    pub diff: Option<String>,
    pub diff_demo: Option<DiffDemo>,
    /// A banner or overlay set up before the screenshot (`surface:variant`).
    pub demo: Option<String>,
    /// Screenshot the pulses as sprites held at this pose, instead of the static look.
    pub pulse_pose: Option<PulsePose>,
    /// Screenshot a lane's title marquee held this far (0..=1) through its travel.
    pub marquee_pose: Option<f32>,
    /// The lane (`group/lane`, by registry key and name) `--marquee-pose` shows as hovered.
    pub marquee_lane: Option<(String, String)>,
    /// Open exactly these groups (registry keys; empty for none) instead of the stored
    /// ones.
    pub expanded: Option<Vec<String>>,
    /// Show the Ctrl-held lane numbers from the start.
    pub hints: bool,
    /// Screenshot a drag in progress (a scripted pointer drag, never released).
    pub drag_demo: bool,
    /// Turn the pulses off (also `KEITORA_REDUCED_MOTION` or the system setting).
    pub reduced_motion: bool,
    /// The mock's tick period; 0 for no ticks.
    pub tick_ms: u64,
    /// Whether `--scenario` and `--tick-ms` were given (a home has neither).
    pub scenario_given: bool,
    pub tick_ms_given: bool,
    /// `perf session-start`'s launches.
    pub launches: usize,
    /// `perf resume`'s phase (`None` until given) and its sessions.
    pub resume_phase: Option<ResumePhase>,
    pub sessions: usize,
    /// After the startup numbers, show every surface once (the board, focus again, a
    /// toast) and sample the memory with all of them loaded (`perf startup --view
    /// focus` only).
    pub all_surfaces: bool,
    /// The live window of `perf live`, in seconds.
    pub seconds: f32,
    /// Also write the perf report here, as JSON.
    pub perf_out: Option<PathBuf>,
    /// The window size; `None` is the view's default.
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub keys: Option<usize>,
    pub runs: Option<u32>,
    pub injector: Option<InjectorChoice>,
    /// The lane the session run drives, as `(registry key, worktree)`; `None` takes the
    /// active project's first available worktree.
    pub smoke_lane: Option<(String, String)>,
    /// The self-updater; `None` picks by the run (`updates::pick`).
    pub updater: Option<UpdaterChoice>,
    /// Read the release manifest here instead of the channel's.
    pub update_url: Option<String>,
    /// Print the install command instead of running it.
    pub update_dry_run: bool,
    /// The Run settings' flags (`--home`, `--data-dir`, ...); `main` adds whether the build
    /// is installed and the identity's folder names.
    pub home: keitora_core::run::RunArgs,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            run: Run::Demo,
            view: None,
            scenario: "normal".into(),
            theme: None,
            terminals: TerminalsChoice::Mock,
            herdr_patched_bin: None,
            load_panes: 0,
            screen: ScreenChoice::Normal,
            pointer_over_pane: false,
            pane_agent: PaneAgent::Shell,
            load_label: None,
            switch_mode: None,
            switches: DEFAULT_SWITCHES,
            steps: DEFAULT_STEPS,
            flood_panes: 0,
            sample_secs: DEFAULT_SAMPLE_SECS,
            terminal_theme: None,
            font_size: None,
            present: PresentMode::default(),
            pane_demo: None,
            board_demo: None,
            toast_demo: None,
            dialog_demo: None,
            settings_demo: None,
            settings_scroll: None,
            diff: None,
            diff_demo: None,
            demo: None,
            pulse_pose: None,
            marquee_pose: None,
            marquee_lane: None,
            expanded: None,
            hints: false,
            drag_demo: false,
            reduced_motion: false,
            tick_ms: DEFAULT_TICK_MS,
            scenario_given: false,
            tick_ms_given: false,
            launches: DEFAULT_LAUNCHES,
            resume_phase: None,
            sessions: DEFAULT_SESSIONS,
            all_surfaces: false,
            seconds: DEFAULT_SECONDS,
            perf_out: None,
            width: None,
            height: None,
            keys: None,
            runs: None,
            injector: None,
            smoke_lane: None,
            updater: None,
            update_url: None,
            update_dry_run: false,
            home: keitora_core::run::RunArgs::default(),
        }
    }
}

impl Measure {
    /// Why this run can't measure `view`, if it can't: the drag drags groups in the rail
    /// alone; the live and startup runs measure the rail alone or inside the focus view's
    /// shell (the live one also the grid); the board's run, the board; the diff view opens
    /// over the focus view or the board; the switch and resize runs measure the focus view,
    /// the rail scroll the rail alone; the session start and resume runs
    /// measure sessions in the focus view, where their panes attach.
    fn refuses(self, view: ViewChoice) -> Option<&'static str> {
        use ViewChoice::{Board, Focus, Grid, Rail};
        match (self, view) {
            (Measure::Drag, Focus | Board | Grid) => Some("perf drag measures the rail view"),
            (Measure::Live, Board) | (Measure::Startup, Board | Grid) => {
                Some("perf live and perf startup measure the rail or focus view")
            }
            (Measure::Board, Focus | Grid | Rail) => Some("perf board measures the board view"),
            (Measure::Diff, Rail | Grid) => Some("perf diff opens over the focus or board view"),
            (Measure::Switch | Measure::Resize, Rail | Board | Grid) => {
                Some("perf switch and perf resize measure the focus view")
            }
            (Measure::RailScroll, Focus | Board | Grid) => {
                Some("perf rail-scroll measures the rail view")
            }
            (Measure::SessionStart | Measure::Resume, Rail | Board | Grid) => {
                Some("perf session-start and perf resume measure the focus view")
            }
            _ => None,
        }
    }
}

impl Options {
    /// The PNG a screenshot run writes.
    pub fn screenshot(&self) -> Option<&PathBuf> {
        match &self.run {
            Run::Screenshot(out) => Some(out),
            _ => None,
        }
    }

    /// The `perf` run, if this is one.
    pub fn measure(&self) -> Option<Measure> {
        match self.run {
            Run::Measure(m) => Some(m),
            _ => None,
        }
    }

    /// Whether this is the `perf` run `m`.
    #[cfg(test)]
    pub fn measuring(&self, m: Measure) -> bool {
        self.measure() == Some(m)
    }

    /// The scripted session run.
    pub fn session_smoke(&self) -> bool {
        self.run == Run::SessionSmoke
    }

    /// Whether this run runs on a home: the session smoke, and a screenshot or a `perf
    /// startup`, `live`, `session-start` or `resume` run given `--home`. The demo, the
    /// other perf runs (a `--home` is ignored) and the smoke always show the demo data.
    pub fn takes_home(&self) -> bool {
        match self.run {
            Run::SessionSmoke => true,
            Run::Screenshot(_) => self.home.home_root.is_some(),
            Run::Measure(m) => {
                self.home.home_root.is_some()
                    && matches!(
                        m,
                        Measure::Startup | Measure::Live | Measure::SessionStart | Measure::Resume
                    )
            }
            Run::Demo | Run::Smoke => false,
        }
    }

    /// The feature a command needs that this build lacks, as `(command, feature)`:
    /// `screenshot` needs `screenshot`; `perf`, `smoke` and `session-smoke` need `perf`.
    pub fn missing_feature(&self) -> Option<(&'static str, &'static str)> {
        let (command, feature, built) = match self.run {
            Run::Demo => return None,
            Run::Screenshot(_) => ("screenshot", "screenshot", cfg!(feature = "screenshot")),
            Run::Measure(_) => ("perf", "perf", cfg!(feature = "perf")),
            Run::Smoke => ("smoke", "perf", cfg!(feature = "perf")),
            Run::SessionSmoke => ("session-smoke", "perf", cfg!(feature = "perf")),
        };
        (!built).then_some((command, feature))
    }

    /// The view this run shows: as asked, else the board for the board's perf run, focus
    /// for the diff's, the rail for another perf run, else focus.
    pub fn view(&self) -> ViewChoice {
        self.view.unwrap_or(match self.measure() {
            Some(Measure::Board) => ViewChoice::Board,
            Some(
                Measure::Diff
                | Measure::Typing
                | Measure::Switch
                | Measure::Resize
                | Measure::SessionStart
                | Measure::Resume,
            )
            | None => ViewChoice::Focus,
            Some(_) => ViewChoice::Rail,
        })
    }

    /// Any unattended measured run: the rail and board perf runs, the typing run and
    /// the smoke. Their windows must not be throttled when they lose focus.
    #[cfg(test)]
    pub fn measures(&self) -> bool {
        matches!(self.run, Run::Measure(_) | Run::Smoke | Run::SessionSmoke)
    }

    /// A scripted run of the focus view: the typing latency run or the smoke.
    #[cfg(test)]
    pub fn focus_drive(&self) -> bool {
        matches!(self.run, Run::Measure(Measure::Typing) | Run::Smoke)
    }

    /// The window's logical size.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn size(&self) -> (f32, f32) {
        self.config().size()
    }

    /// The terminal palette: as asked, else the one matching the app's look `key`.
    #[cfg(test)]
    pub fn terminal_theme_key(&self, key: ThemeKey) -> &str {
        match &self.terminal_theme {
            Some(k) => k,
            None => key.terminal_key(),
        }
    }

    /// Whether this run reads and writes the state file: never, from the harness. Every
    /// run keeps its state in memory, so it never overwrites (or depends on) what a real
    /// run stored.
    #[cfg(test)]
    pub fn persists(&self) -> bool {
        self.config().persists()
    }
}

impl Options {
    /// How the app runs these options.
    pub fn config(&self) -> AppConfig {
        AppConfig {
            view: self.view(),
            diff: self.diff.clone(),
            theme: self.theme,
            reduced_motion: self.reduced_motion,
            terminal_theme: self.terminal_theme.clone(),
            font_size: self.font_size,
            present: self.present,
            updater: self.updater,
            update_url: self.update_url.clone(),
            update_dry_run: self.update_dry_run,
            scenario: self.scenario.clone(),
            window: WindowPlan {
                width: self.width,
                height: self.height,
                expanded: self.expanded.clone(),
                hints: self.hints,
                tick_ms: self.tick_ms,
            },
            persist: Persist::None,
        }
    }

    /// The scripted run these options make: none for the demo (unless its terminals are a
    /// private patched server's), a runner for every other command. A command whose feature
    /// this build lacks has none (`main` refuses it first).
    pub fn scenario(&self) -> Option<Box<dyn Scenario>> {
        match &self.run {
            Run::Demo => (self.terminals == TerminalsChoice::IsolatedPatched).then(|| {
                Box::new(crate::patched::PatchedDemo {
                    pin: self.herdr_patched_bin.clone(),
                }) as Box<dyn Scenario>
            }),
            #[cfg(feature = "screenshot")]
            Run::Screenshot(path) => Some(Box::new(crate::screenshot::ScreenshotRun {
                path: path.clone(),
                logical: self.size(),
                drag_demo: self.drag_demo,
                pane_demo: self.pane_demo,
                board_demo: self.board_demo,
                toast_demo: self.toast_demo,
                diff_demo: self.diff_demo,
                dialog_demo: self.dialog_demo,
                settings_demo: self.settings_demo,
                settings_scroll: self.settings_scroll.map(|s| {
                    use keitora_app::harness::settings::SettingsScroll as To;
                    match s {
                        SettingsScroll::Providers => To::Providers,
                        SettingsScroll::Daemon => To::Daemon,
                    }
                }),
                demo: self
                    .demo
                    .as_deref()
                    .and_then(|d| keitora_app::harness::demo::Demo::parse(d).ok()),
                pulse_pose: self.pulse_pose,
                marquee_pose: self.marquee_pose,
                marquee_lane: self.marquee_lane.clone(),
            })),
            #[cfg(feature = "perf")]
            Run::Measure(m) => Some(self.measured(*m)),
            #[cfg(feature = "perf")]
            Run::Smoke => Some(Box::new(self.drive(false))),
            #[cfg(feature = "perf")]
            Run::SessionSmoke => Some(Box::new(crate::session_smoke::SessionSmoke::new(
                self.home.home_root.clone().unwrap_or_default(),
                self.smoke_lane.clone(),
                self.perf_out.clone(),
            ))),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// The `perf` run `m` as its runner.
    #[cfg(feature = "perf")]
    fn measured(&self, m: Measure) -> Box<dyn Scenario> {
        match m {
            Measure::Drag => Box::new(crate::perf::DragRun {
                out: self.perf_out.clone(),
            }),
            Measure::Board => Box::new(crate::board_perf::BoardPerfRun {
                scenario: self.scenario.clone(),
                reduced_motion: false,
                out: self.perf_out.clone(),
            }),
            Measure::Diff => Box::new(crate::diff_perf::DiffPerfRun {
                scenario: self.scenario.clone(),
                reduced_motion: false,
                out: self.perf_out.clone(),
            }),
            Measure::Live | Measure::Startup => Box::new(crate::live_perf::PerfRun {
                startup_only: m == Measure::Startup,
                home: self.takes_home(),
                seconds: self.seconds,
                tick_ms: self.tick_ms,
                reduced_motion: false,
                scenario: self.scenario.clone(),
                view: match self.view() {
                    ViewChoice::Rail => "rail",
                    ViewChoice::Grid => "grid",
                    _ => "focus",
                },
                all_surfaces: self.all_surfaces,
                flood_panes: self.flood_panes,
                sample_secs: self.sample_secs,
                out: self.perf_out.clone(),
            }),
            Measure::Typing => Box::new(self.drive(true)),
            Measure::Switch => Box::new(crate::scale_perf::SwitchRun {
                kind: crate::scale_perf::Switch {
                    mode: self.switch_mode.unwrap_or(SwitchMode::Warm),
                    switches: self.switches,
                },
                scenario: self.scenario.clone(),
                tick_ms: self.tick_ms,
                out: self.perf_out.clone(),
            }),
            Measure::RailScroll => Box::new(crate::scale_perf::RailScrollRun {
                kind: crate::scale_perf::RailScroll,
                scenario: self.scenario.clone(),
                tick_ms: self.tick_ms,
                out: self.perf_out.clone(),
            }),
            Measure::Resize => Box::new(crate::scale_perf::ResizeRun {
                kind: crate::scale_perf::Resize {
                    steps: self.steps,
                    load_panes: self.load_panes,
                },
                scenario: self.scenario.clone(),
                tick_ms: self.tick_ms,
                out: self.perf_out.clone(),
            }),
            Measure::SessionStart => Box::new(crate::session_start::SessionStart::new(
                self.home.home_root.clone().unwrap_or_default(),
                self.launches,
                self.smoke_lane.clone(),
                self.perf_out.clone(),
            )),
            Measure::Resume => Box::new(crate::resume_perf::ResumeRun::new(
                self.home.home_root.clone().unwrap_or_default(),
                self.resume_phase.unwrap_or(ResumePhase::Boot),
                self.sessions,
                self.perf_out.clone(),
            )),
        }
    }

    /// The typing run (`typing`) or the smoke.
    #[cfg(feature = "perf")]
    fn drive(&self, typing: bool) -> crate::drive::DriveRun {
        crate::drive::DriveRun {
            typing,
            opts: crate::drive::DriveOptions {
                keys: self.keys.unwrap_or(DEFAULT_KEYS),
                runs: self.runs.unwrap_or(DEFAULT_RUNS),
                injector: self.injector.unwrap_or(InjectorChoice::Hires),
                out: self.perf_out.clone(),
                terminals: self.terminals,
                load_panes: self.load_panes,
                screen: self.screen,
                pointer_over_pane: self.pointer_over_pane,
                scenario: self.scenario.clone(),
                pane_agent: self.pane_agent,
                load_label: self.load_label.clone(),
            },
            pin: self.herdr_patched_bin.clone(),
        }
    }
}

/// Resolve the Run settings for `opts` on this build (`installed`) over the environment
/// `env`. A run that takes no home (the demo, the perf runs, the smoke, a screenshot
/// without `--home`) has none; a run on a home that an uninstalled harness isn't given is
/// refused (`RunError::NeedsHome`).
pub fn run_settings(
    opts: &Options,
    installed: bool,
    env: &ProcessEnv,
) -> Result<RunSettings, RunError> {
    if !opts.takes_home() {
        return Ok(RunSettings::without_homes(env));
    }
    keitora_app::boot::resolve_settings(opts.home.clone(), installed, env)
}

// ---- Value parsers --------------------------------------------------------------------

/// A number from `lo` to `hi`, as a flag's value parser (clap names the flag and value).
fn ranged<T>(lo: T, hi: T) -> impl Fn(&str) -> Result<T, String> + Clone + Send + Sync + 'static
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display + Copy + Send + Sync + 'static,
{
    move |v| match v.parse::<T>() {
        Ok(n) if n >= lo && n <= hi => Ok(n),
        _ => Err(format!("wants {lo} to {hi}")),
    }
}

/// `--tick-ms`: 0 for no ticks, or 50 to 60000.
fn tick_ms(v: &str) -> Result<u64, String> {
    match v.parse::<u64>() {
        Ok(n) if n == 0 || (50..=60_000).contains(&n) => Ok(n),
        _ => Err("wants 0 or 50 to 60000".into()),
    }
}

/// `--theme`: a theme mode.
fn theme_mode() -> impl TypedValueParser<Value = ThemeMode> {
    PossibleValuesParser::new(THEME_MODES.map(ThemeMode::as_str))
        .map(|v| ThemeMode::parse(&v).expect("a listed theme mode parses"))
}

/// `group/lane`, split at the first `/` (`--marquee-lane`).
fn group_lane(v: &str) -> Result<(String, String), String> {
    v.split_once('/')
        .filter(|(g, l)| !g.is_empty() && !l.is_empty())
        .map(|(g, l)| (g.to_string(), l.to_string()))
        .ok_or_else(|| "takes group/lane".into())
}

/// `--lane group/lane` as `(registry key, worktree)`: a worktree name holds no `/`, so it
/// splits at the last one.
fn smoke_lane(v: &str) -> Result<(String, String), String> {
    v.rsplit_once('/')
        .filter(|(k, w)| !k.is_empty() && !w.is_empty())
        .map(|(k, w)| (k.to_string(), w.to_string()))
        .ok_or_else(|| "takes group/lane".into())
}

// ---- The command line (clap) ---------------------------------------------------------

/// The help's summary: a run is on the demo data, or on the home `--home` names.
const ABOUT: &str = "Keitora. The harness: the demo, screenshot, perf and smoke runs over the \
     app, on the demo data or the home --home names.";

/// The harness's command line: the demo (also the run with no command), or one subcommand.
#[derive(clap::Parser, Debug)]
#[command(
    name = "keitora-harness",
    version = keitora_app::boot::VERSION,
    about = ABOUT,
    args_conflicts_with_subcommands = true,
    args_override_self = true,
    color = clap::ColorChoice::Never
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    run: RunArgs,
    #[command(flatten)]
    home: RunFlags,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// The app over the Demo world (the run with no command).
    Demo(RunArgs),
    /// Render offscreen to a PNG and exit (the demos pose the app first).
    Screenshot(ScreenshotArgs),
    /// Measure a scripted run, report its numbers, and exit.
    #[command(subcommand)]
    Perf(PerfKind),
    /// Drive two lanes (type, paste, scroll), close, and account for every pane.
    Smoke(SmokeArgs),
    /// The scripted session run on the home `--home` names, on its own server.
    SessionSmoke(SessionSmokeArgs),
}

#[derive(clap::Subcommand, Debug)]
enum PerfKind {
    /// The time to the first rail frame and the memory then.
    Startup(PerfStartupArgs),
    /// Renders, CPU and the tick cost while live.
    Live(PerfLiveArgs),
    /// A scripted drag in the rail, with its frame times.
    Drag(PerfArgs),
    /// The board: first frame and memory, an update, a drag, the menu and the filter.
    Board(PerfArgs),
    /// The diff view: opening, selecting, scrolling, toggling.
    Diff(PerfArgs),
    /// Type a seeded workload into the shown pane and time each key.
    Typing(PerfTypingArgs),
    /// Switch lanes from the rail, timed from the click to the target's first paint.
    Switch(PerfSwitchArgs),
    /// Scroll the rail top to bottom and back, timing each frame's draw.
    RailScroll(PerfArgs),
    /// Resize the window through a cycle of sizes, timing each resize's draw.
    Resize(PerfResizeArgs),
    /// Launch a lane's session on the home again and again, timing each launch's stages.
    SessionStart(PerfSessionStartArgs),
    /// Seed live sessions on the home, or boot it and time their resume.
    Resume(PerfResumeArgs),
}

/// What every run takes: the data it shows and how the window looks.
#[derive(clap::Args, Debug, Default)]
struct LookArgs {
    /// The mock world's scenario.
    #[arg(long, value_parser = PossibleValuesParser::new(SCENARIOS))]
    scenario: Option<String>,
    /// The app's theme mode for this run (never saved).
    #[arg(long, value_parser = theme_mode())]
    theme: Option<ThemeMode>,
    /// Turn the pulses off.
    #[arg(long)]
    reduced_motion: bool,
    /// The mock's tick period in ms (0 for none).
    #[arg(long, value_parser = tick_ms)]
    tick_ms: Option<u64>,
    /// Open exactly these groups (comma-separated registry keys; empty for none).
    #[arg(long)]
    expanded: Option<String>,
    /// Show the Ctrl-held lane numbers from the start.
    #[arg(long)]
    hints: bool,
    /// The window's width.
    #[arg(long, value_parser = ranged(64.0f32, 4096.0))]
    width: Option<f32>,
    /// The window's height.
    #[arg(long, value_parser = ranged(64.0f32, 4096.0))]
    height: Option<f32>,
}

impl LookArgs {
    fn apply(self, o: &mut Options) {
        o.scenario_given = self.scenario.is_some();
        if let Some(s) = self.scenario {
            o.scenario = s;
        }
        o.theme = self.theme;
        o.reduced_motion = self.reduced_motion;
        o.tick_ms_given = self.tick_ms.is_some();
        if let Some(t) = self.tick_ms {
            o.tick_ms = t;
        }
        o.expanded = self.expanded.map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(str::to_string)
                .collect()
        });
        o.hints = self.hints;
        o.width = self.width;
        o.height = self.height;
    }
}

/// How the panes' terminals look.
#[derive(clap::Args, Debug, Default)]
struct TermArgs {
    /// A terminal palette (default: the app theme's).
    #[arg(long, value_parser = PossibleValuesParser::new(THEMES.iter().map(|t| t.key)), ignore_case = true)]
    terminal_theme: Option<String>,
    /// The terminal font size.
    #[arg(long, value_parser = ranged(TERM_FONT_MIN, TERM_FONT_MAX))]
    font_size: Option<f32>,
    /// When a pane's new output is drawn.
    #[arg(long)]
    present: Option<PresentMode>,
}

impl TermArgs {
    fn apply(self, o: &mut Options) {
        o.terminal_theme = self.terminal_theme;
        o.font_size = self.font_size;
        if let Some(p) = self.present {
            o.present = p;
        }
    }
}

/// The self-updater.
#[derive(clap::Args, Debug, Default)]
struct UpdaterArgs {
    /// The self-updater.
    #[arg(long)]
    updater: Option<UpdaterChoice>,
    /// Read the release manifest here.
    #[arg(long)]
    update_url: Option<String>,
    /// Print the install command instead of running it.
    #[arg(long)]
    update_dry_run: bool,
}

impl UpdaterArgs {
    fn apply(self, o: &mut Options) {
        o.updater = self.updater;
        o.update_url = self.update_url;
        o.update_dry_run = self.update_dry_run;
    }
}

/// What every run of the app itself takes.
#[derive(clap::Args, Debug, Default)]
struct AppArgs {
    /// The view.
    #[arg(long)]
    view: Option<ViewChoice>,
    /// Open this worktree's diff view at start.
    #[arg(long)]
    diff: Option<String>,
    #[command(flatten)]
    look: LookArgs,
    #[command(flatten)]
    term: TermArgs,
    #[command(flatten)]
    updater: UpdaterArgs,
}

impl AppArgs {
    fn apply(self, o: &mut Options) {
        o.view = self.view;
        o.diff = self.diff;
        self.look.apply(o);
        self.term.apply(o);
        self.updater.apply(o);
    }
}

/// A plain run of the app.
#[derive(clap::Args, Debug, Default)]
struct RunArgs {
    /// The terminals.
    #[arg(long)]
    terminals: Option<AnyTerminals>,
    /// A development keitora-herdr build for isolated-patched terminals, or the home's
    /// terminal server.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    app: AppArgs,
}

#[derive(clap::Args, Debug)]
struct ScreenshotArgs {
    /// The PNG to write.
    out: PathBuf,
    /// The view.
    #[arg(long)]
    view: Option<ViewChoice>,
    /// Open this worktree's diff view.
    #[arg(long)]
    diff: Option<String>,
    /// A drag in progress (the rail view).
    #[arg(long)]
    drag_demo: bool,
    /// A pane pose.
    #[arg(long)]
    pane_demo: Option<PaneDemo>,
    /// A board pose (the board view).
    #[arg(long)]
    board_demo: Option<BoardDemo>,
    /// A dialog, open.
    #[arg(long)]
    dialog_demo: Option<DialogDemo>,
    /// A toast.
    #[arg(long)]
    toast_demo: Option<ToastDemo>,
    /// The settings drawer at a section.
    #[arg(long)]
    settings_demo: Option<SettingsDemo>,
    /// A banner or overlay, as surface:variant (the focus view).
    #[arg(long, value_parser = demo_name)]
    demo: Option<String>,
    /// The diff view's pose (with --diff).
    #[arg(long, requires = "diff")]
    diff_demo: Option<DiffDemo>,
    /// Hold the pulses as sprites at this pose (needs the pulses).
    #[arg(long, conflicts_with = "reduced_motion")]
    pulse_pose: Option<PulsePose>,
    /// Hold a lane's title marquee this far (0 to 1) through its travel (needs the marquee).
    #[arg(long, value_parser = ranged(0.0f32, 1.0), requires = "marquee_lane",
          conflicts_with = "reduced_motion")]
    marquee_pose: Option<f32>,
    /// The lane (group/lane) --marquee-pose shows as hovered.
    #[arg(long, value_parser = group_lane, requires = "marquee_pose")]
    marquee_lane: Option<(String, String)>,
    #[command(flatten)]
    look: LookArgs,
    #[command(flatten)]
    term: TermArgs,
}

/// What every perf run takes.
#[derive(clap::Args, Debug)]
struct PerfArgs {
    /// The view to measure.
    #[arg(long)]
    view: Option<ViewChoice>,
    #[command(flatten)]
    driven: DrivenArgs,
}

impl PerfArgs {
    fn apply(self, o: &mut Options) {
        o.view = self.view;
        self.driven.apply(o);
    }
}

/// What every scripted run of the focus view takes: its report and look.
#[derive(clap::Args, Debug)]
struct DrivenArgs {
    /// Also write the report here, as JSON.
    #[arg(long)]
    perf_out: Option<PathBuf>,
    #[command(flatten)]
    look: LookArgs,
    #[command(flatten)]
    term: TermArgs,
}

impl DrivenArgs {
    fn apply(self, o: &mut Options) {
        o.perf_out = self.perf_out;
        self.look.apply(o);
        self.term.apply(o);
    }
}

#[derive(clap::Args, Debug)]
struct PerfStartupArgs {
    /// After the numbers, show every surface once and sample the memory (the focus view).
    #[arg(long)]
    all_surfaces: bool,
    /// A development keitora-herdr build for a home's server (with --home).
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    perf: PerfArgs,
}

/// It runs on the home `--home` names.
#[derive(clap::Args, Debug)]
struct PerfSessionStartArgs {
    /// Launches to time (the first is the cold one).
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=MAX_LAUNCHES as u64))]
    launches: Option<usize>,
    /// The lane, as group/lane.
    #[arg(long, value_parser = smoke_lane)]
    lane: Option<(String, String)>,
    /// A development keitora-herdr build for the server.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    perf: PerfArgs,
}

/// It runs on the home `--home` names.
#[derive(clap::Args, Debug)]
struct PerfResumeArgs {
    /// Which half of the reboot.
    #[arg(long, required = true)]
    phase: Option<ResumePhase>,
    /// Sessions to seed, and to resume.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=MAX_SESSIONS as u64))]
    sessions: Option<usize>,
    /// A development keitora-herdr build for the server.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    perf: PerfArgs,
}

#[derive(clap::Args, Debug)]
struct PerfLiveArgs {
    /// The live window, in seconds.
    #[arg(long, value_parser = ranged(0.5f32, 600.0))]
    seconds: Option<f32>,
    /// The terminals (the mock only).
    #[arg(long)]
    terminals: Option<DrivenTerminals>,
    /// A development keitora-herdr build for a home's server (with --home).
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    /// Hidden panes flooding one row 30 times a second while the memory is sampled (the
    /// focus view).
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(0..=MAX_LOAD_PANES as u64))]
    flood_panes: Option<usize>,
    /// Seconds between memory samples while flooding.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=60))]
    sample_secs: Option<u64>,
    #[command(flatten)]
    perf: PerfArgs,
}

#[derive(clap::Args, Debug)]
struct PerfSwitchArgs {
    /// The terminals (the mock only).
    #[arg(long)]
    terminals: Option<DrivenTerminals>,
    /// Which lanes to cycle.
    #[arg(long, required = true)]
    mode: Option<SwitchMode>,
    /// Switches to time.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=200))]
    switches: Option<usize>,
    #[command(flatten)]
    perf: PerfArgs,
}

#[derive(clap::Args, Debug)]
struct PerfResizeArgs {
    /// The terminals (the mock only).
    #[arg(long)]
    terminals: Option<DrivenTerminals>,
    /// Window resizes to time.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=200))]
    steps: Option<usize>,
    /// Hidden panes redrawing meanwhile.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(0..=MAX_LOAD_PANES as u64))]
    load_panes: Option<usize>,
    #[command(flatten)]
    perf: PerfArgs,
}

#[derive(clap::Args, Debug)]
struct PerfTypingArgs {
    /// The terminals.
    #[arg(long)]
    terminals: Option<DrivenTerminals>,
    /// A development keitora-herdr build for isolated-patched terminals.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    /// Keys to type.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=5_000))]
    keys: Option<usize>,
    /// Runs.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10))]
    runs: Option<u32>,
    /// How keys are sent.
    #[arg(long)]
    injector: Option<InjectorChoice>,
    /// Extra panes printing output meanwhile.
    #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(0..=MAX_LOAD_PANES as u64))]
    load_panes: Option<usize>,
    /// What the typed pane shows (the mock only).
    #[arg(long)]
    screen: Option<ScreenChoice>,
    /// Park the pointer over the dense screen before the first key.
    #[arg(long)]
    pointer_over_pane: bool,
    /// What runs in the typed pane (fake-redraw: isolated-patched only).
    #[arg(long)]
    pane_agent: Option<PaneAgent>,
    /// The load beside the run, written to the report as env.load_profile (1 to 40
    /// characters of a-z, 0-9, ':', '.', '_', '-').
    #[arg(long, value_parser = load_label)]
    load_label: Option<String>,
    #[command(flatten)]
    driven: DrivenArgs,
}

#[derive(clap::Args, Debug)]
struct SmokeArgs {
    /// The terminals.
    #[arg(long)]
    terminals: Option<DrivenTerminals>,
    /// A development keitora-herdr build for isolated-patched terminals.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    driven: DrivenArgs,
}

/// It runs on the home `--home` names.
#[derive(clap::Args, Debug)]
struct SessionSmokeArgs {
    /// The lane, as group/lane.
    #[arg(long, value_parser = smoke_lane)]
    lane: Option<(String, String)>,
    /// A development keitora-herdr build for the server.
    #[arg(long)]
    herdr_patched_bin: Option<PathBuf>,
    #[command(flatten)]
    driven: DrivenArgs,
}

impl Cli {
    /// The options this command line makes, before the rules between flags.
    fn into_options(self) -> Result<Options, String> {
        let mut o = Options {
            home: self.home.into_run_args(),
            ..Options::default()
        };
        match self.command {
            None | Some(Command::Demo(_)) => {
                let a = match self.command {
                    Some(Command::Demo(a)) => a,
                    _ => self.run,
                };
                if let Some(t) = a.terminals {
                    o.terminals = t.choice()?;
                }
                o.herdr_patched_bin = a.herdr_patched_bin;
                a.app.apply(&mut o);
            }
            Some(Command::Screenshot(a)) => {
                o.run = Run::Screenshot(a.out);
                o.view = a.view;
                o.diff = a.diff;
                o.drag_demo = a.drag_demo;
                o.pane_demo = a.pane_demo;
                o.board_demo = a.board_demo;
                o.dialog_demo = a.dialog_demo;
                o.toast_demo = a.toast_demo;
                if let Some(s) = a.settings_demo {
                    (o.settings_demo, o.settings_scroll) = {
                        let (section, scroll) = s.pose();
                        (Some(section), scroll)
                    };
                }
                o.demo = a.demo;
                o.diff_demo = a.diff_demo;
                o.pulse_pose = a.pulse_pose;
                o.marquee_pose = a.marquee_pose;
                o.marquee_lane = a.marquee_lane;
                a.look.apply(&mut o);
                a.term.apply(&mut o);
            }
            Some(Command::Perf(kind)) => match kind {
                PerfKind::Startup(a) => {
                    o.run = Run::Measure(Measure::Startup);
                    o.all_surfaces = a.all_surfaces;
                    o.herdr_patched_bin = a.herdr_patched_bin;
                    a.perf.apply(&mut o);
                }
                PerfKind::SessionStart(a) => {
                    o.run = Run::Measure(Measure::SessionStart);
                    o.terminals = TerminalsChoice::Managed;
                    o.launches = a.launches.unwrap_or(DEFAULT_LAUNCHES);
                    o.smoke_lane = a.lane;
                    o.herdr_patched_bin = a.herdr_patched_bin;
                    a.perf.apply(&mut o);
                }
                PerfKind::Resume(a) => {
                    o.run = Run::Measure(Measure::Resume);
                    o.terminals = TerminalsChoice::Managed;
                    o.resume_phase = a.phase;
                    o.sessions = a.sessions.unwrap_or(DEFAULT_SESSIONS);
                    o.herdr_patched_bin = a.herdr_patched_bin;
                    a.perf.apply(&mut o);
                }
                PerfKind::Live(a) => {
                    o.run = Run::Measure(Measure::Live);
                    if let Some(s) = a.seconds {
                        o.seconds = s;
                    }
                    if let Some(t) = a.terminals {
                        o.terminals = t.choice()?;
                    }
                    o.herdr_patched_bin = a.herdr_patched_bin;
                    o.flood_panes = a.flood_panes.unwrap_or(0);
                    if let Some(s) = a.sample_secs {
                        o.sample_secs = s;
                    }
                    a.perf.apply(&mut o);
                }
                PerfKind::Switch(a) => {
                    o.run = Run::Measure(Measure::Switch);
                    if let Some(t) = a.terminals {
                        o.terminals = t.choice()?;
                    }
                    o.switch_mode = a.mode;
                    if let Some(n) = a.switches {
                        o.switches = n;
                    }
                    a.perf.apply(&mut o);
                }
                PerfKind::RailScroll(a) => {
                    o.run = Run::Measure(Measure::RailScroll);
                    a.apply(&mut o);
                }
                PerfKind::Resize(a) => {
                    o.run = Run::Measure(Measure::Resize);
                    if let Some(t) = a.terminals {
                        o.terminals = t.choice()?;
                    }
                    if let Some(n) = a.steps {
                        o.steps = n;
                    }
                    o.load_panes = a.load_panes.unwrap_or(0);
                    a.perf.apply(&mut o);
                }
                PerfKind::Drag(a) => {
                    o.run = Run::Measure(Measure::Drag);
                    a.apply(&mut o);
                }
                PerfKind::Board(a) => {
                    o.run = Run::Measure(Measure::Board);
                    a.apply(&mut o);
                }
                PerfKind::Diff(a) => {
                    o.run = Run::Measure(Measure::Diff);
                    a.apply(&mut o);
                }
                PerfKind::Typing(a) => {
                    o.run = Run::Measure(Measure::Typing);
                    if let Some(t) = a.terminals {
                        o.terminals = t.choice()?;
                    }
                    o.herdr_patched_bin = a.herdr_patched_bin;
                    o.keys = a.keys;
                    o.runs = a.runs;
                    o.injector = a.injector;
                    o.load_panes = a.load_panes.unwrap_or(0);
                    o.screen = a.screen.unwrap_or_default();
                    o.pointer_over_pane = a.pointer_over_pane;
                    o.pane_agent = a.pane_agent.unwrap_or_default();
                    o.load_label = a.load_label;
                    a.driven.apply(&mut o);
                }
            },
            Some(Command::Smoke(a)) => {
                o.run = Run::Smoke;
                if let Some(t) = a.terminals {
                    o.terminals = t.choice()?;
                }
                o.herdr_patched_bin = a.herdr_patched_bin;
                a.driven.apply(&mut o);
            }
            Some(Command::SessionSmoke(a)) => {
                o.run = Run::SessionSmoke;
                o.terminals = TerminalsChoice::Managed;
                o.smoke_lane = a.lane;
                o.herdr_patched_bin = a.herdr_patched_bin;
                a.driven.apply(&mut o);
            }
        }
        // `--herdr-patched-bin` is `--herdr-bin`'s older spelling: either fills both.
        match (&o.herdr_patched_bin, &o.home.herdr_bin) {
            (Some(_), Some(_)) => {
                return Err("--herdr-bin and --herdr-patched-bin are the same flag".into())
            }
            (Some(b), None) => o.home.herdr_bin = Some(b.clone()),
            (None, Some(b)) => o.herdr_patched_bin = Some(b.clone()),
            (None, None) => {}
        }
        Ok(o)
    }
}

/// Why a command line doesn't run: clap's own answer (help and version included, with its
/// exit code), or a rule between flags.
#[derive(Debug)]
pub enum CliError {
    Clap(clap::Error),
    Invalid(String),
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CliError::Clap(e) => write!(f, "{e}"),
            CliError::Invalid(m) => f.write_str(m),
        }
    }
}

impl CliError {
    /// Print it as clap would (help and version to stdout) and give the exit code: 0 for
    /// help and version, 2 otherwise.
    pub fn report(&self) -> i32 {
        match self {
            CliError::Clap(e) => {
                let _ = e.print();
                e.exit_code()
            }
            CliError::Invalid(m) => {
                eprintln!("keitora-harness: {m}");
                2
            }
        }
    }
}

/// The options `args` (the command line without the program name) make.
pub fn parse_args(args: &[String]) -> Result<Options, CliError> {
    use clap::Parser as _;
    let argv = std::iter::once("keitora-harness".to_string()).chain(args.iter().cloned());
    let cli = Cli::try_parse_from(argv).map_err(CliError::Clap)?;
    let o = cli.into_options().map_err(CliError::Invalid)?;
    check(o).map_err(CliError::Invalid)
}

/// The rules between flags that the command tree doesn't already keep apart.
fn check(o: Options) -> Result<Options, String> {
    // A plain run may be on a home, whose terminal server the pin runs; so may a perf run on
    // a home.
    let home_perf = matches!(o.run, Run::Measure(_)) && o.takes_home();
    if o.herdr_patched_bin.is_some()
        && o.run != Run::Demo
        && !home_perf
        && !matches!(
            o.terminals,
            TerminalsChoice::IsolatedPatched | TerminalsChoice::Managed
        )
    {
        return Err(
            "--herdr-patched-bin goes with terminals the app runs (isolated-patched, or a \
             home's server)"
                .into(),
        );
    }
    // Extra panes print through the mock's own stream, or run a loop on the private server.
    if o.load_panes > 0
        && !matches!(
            o.terminals,
            TerminalsChoice::Mock | TerminalsChoice::IsolatedPatched
        )
    {
        return Err("--load-panes goes with --terminals mock or isolated-patched".into());
    }
    // The dense screens are pushed into the mock's stream.
    if o.screen != ScreenChoice::Normal && o.terminals != TerminalsChoice::Mock {
        return Err("--screen dense and dense-stream need --terminals mock".into());
    }
    // The fake agent is launched from the private server's shell pane.
    if o.pane_agent == PaneAgent::FakeRedraw && o.terminals != TerminalsChoice::IsolatedPatched {
        return Err("--pane-agent fake-redraw goes with --terminals isolated-patched".into());
    }
    if o.pointer_over_pane && o.screen == ScreenChoice::Normal {
        return Err("--pointer-over-pane needs --screen dense or dense-stream".into());
    }
    if matches!(
        o.measure(),
        Some(Measure::Live | Measure::Switch | Measure::RailScroll | Measure::Resize)
    ) && o.terminals != TerminalsChoice::Mock
    {
        return Err("perf live, switch, rail-scroll and resize run on the mock terminals".into());
    }
    if o.flood_panes > 0 && o.view() != ViewChoice::Focus {
        return Err("--flood-panes needs --view focus".into());
    }
    if o.all_surfaces && o.view != Some(ViewChoice::Focus) {
        return Err("--all-surfaces needs --view focus".into());
    }
    if let Some(why) = o.measure().and_then(|m| m.refuses(o.view())) {
        return Err(why.into());
    }
    if o.view() == ViewChoice::Rail {
        if o.pane_demo.is_some() || o.terminal_theme.is_some() || o.font_size.is_some() {
            return Err("the terminal flags need the focus view".into());
        }
        if o.terminals.is_herdr() {
            return Err("real terminals need the focus view".into());
        }
    }
    if o.drag_demo && o.view() != ViewChoice::Rail {
        return Err("--drag-demo screenshots the rail view (--view rail)".into());
    }
    if o.demo.is_some() && o.view() != ViewChoice::Focus {
        return Err("--demo screenshots the focus view (--view focus)".into());
    }
    if o.board_demo.is_some() && o.view() != ViewChoice::Board {
        return Err("--board-demo screenshots the board (--view board)".into());
    }
    // The diff view lives in the focus view's shell.
    if o.diff.is_some() && o.view() == ViewChoice::Rail {
        return Err("--diff needs the focus or board view".into());
    }
    if o.settings_demo.is_some() && o.view() == ViewChoice::Rail {
        return Err("--settings-demo screenshots the drawer over the focus view".into());
    }
    home_rules(&o)?;
    Ok(o)
}

/// What a run on a home takes: the demo takes none, the session smoke runs on the home
/// `--home` names, and a screenshot of a home poses no demo (the demos pose the demo data).
fn home_rules(o: &Options) -> Result<(), String> {
    if o.run == Run::Demo && o.home.home_root.is_some() {
        return Err(
            "the demo shows the demo data: --home goes with screenshot and session-smoke".into(),
        );
    }
    if o.session_smoke() && o.home.home_root.is_none() {
        return Err("session-smoke runs on a home: give it --home DIR".into());
    }
    match o.measure() {
        Some(Measure::SessionStart) if o.home.home_root.is_none() => {
            return Err("session-start runs on a home: give it --home DIR".into());
        }
        Some(Measure::Resume) if o.home.home_root.is_none() => {
            return Err("resume runs on a home: give it --home DIR".into());
        }
        Some(Measure::Startup | Measure::Live)
            if o.takes_home() && (o.scenario_given || o.tick_ms_given) =>
        {
            return Err(
                "a home has its own world and no ticker: --scenario and --tick-ms go without \
                 --home"
                    .into(),
            );
        }
        _ => {}
    }
    let demo = o.drag_demo
        || o.pane_demo.is_some()
        || o.board_demo.is_some()
        || o.toast_demo.is_some()
        || o.demo.is_some();
    if o.screenshot().is_some() && o.takes_home() && demo {
        return Err("the demos pose the demo data, not a home".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_names_are_the_command_line_spellings_reports_use() {
        assert_eq!(value_name(SwitchMode::Warm), "warm");
        assert_eq!(value_name(SwitchMode::Cold), "cold");
        assert_eq!(value_name(PaneAgent::Shell), "shell");
        assert_eq!(value_name(PaneAgent::FakeRedraw), "fake-redraw");
        assert_eq!(value_name(ScreenChoice::Normal), "normal");
        assert_eq!(value_name(ScreenChoice::Dense), "dense");
        assert_eq!(value_name(ScreenChoice::DenseStream), "dense-stream");
        assert_eq!(value_name(InjectorChoice::Hires), "hires");
        assert_eq!(value_name(InjectorChoice::Gpui), "gpui");
    }
    use keitora_core::run::{AgentDiscovery, PaneEnv};
    use keitora_terminal::opener::OpenerKind;

    /// `--help` names the app, never "preview".
    #[test]
    fn the_help_names_the_app() {
        use clap::CommandFactory;
        use keitora_surfaces::brand::{names_preview, APP_NAME};
        let about = Cli::command().get_about().unwrap().to_string();
        assert!(about.starts_with(&format!("{APP_NAME}. ")), "{about}");
        assert!(!names_preview(&about), "{about}");
        // The app's identity and the text's are one.
        assert_eq!(APP_NAME, keitora_app::boot::APP_NAME);
    }

    fn parse(a: &[&str]) -> Result<Options, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map_err(|e| e.to_string())
    }

    #[test]
    fn the_run_settings_flags_go_with_every_command() {
        let o = parse(&[
            "session-smoke",
            "--home",
            "D:/scratch/th",
            "--pane-env",
            "stock",
        ])
        .unwrap();
        assert_eq!(o.home.home_root, Some(PathBuf::from("D:/scratch/th")));
        assert_eq!(o.home.pane_env, Some(PaneEnv::Stock));
        let o = parse(&["--data-dir", "D:/scratch/data", "--agents", "machine"]).unwrap();
        assert_eq!(o.home.data_dir, Some(PathBuf::from("D:/scratch/data")));
        assert_eq!(o.home.agents, Some(AgentDiscovery::Machine));
        // After a command's name (before it, a flag is the plain run's).
        let o = parse(&[
            "screenshot",
            "a.png",
            "--user-home",
            "D:/u",
            "--agents",
            "D:/bin",
        ])
        .unwrap();
        assert_eq!(o.home.user_home, Some(PathBuf::from("D:/u")));
        assert_eq!(
            o.home.agents,
            Some(AgentDiscovery::Only(PathBuf::from("D:/bin")))
        );
        assert!(parse(&["--pane-env", "registry"]).is_err());
    }

    #[test]
    fn herdr_bin_and_its_older_spelling_are_one_flag() {
        let o = parse(&[
            "session-smoke",
            "--home",
            "D:/th",
            "--herdr-bin",
            "D:/x/h.exe",
        ])
        .unwrap();
        assert_eq!(o.herdr_patched_bin, Some(PathBuf::from("D:/x/h.exe")));
        assert_eq!(o.home.herdr_bin, Some(PathBuf::from("D:/x/h.exe")));
        let o = parse(&[
            "--terminals",
            "isolated-patched",
            "--herdr-patched-bin",
            "D:/x/h.exe",
        ])
        .unwrap();
        assert_eq!(o.home.herdr_bin, Some(PathBuf::from("D:/x/h.exe")));
        assert!(parse(&[
            "--terminals",
            "isolated-patched",
            "--herdr-bin",
            "D:/x/h.exe",
            "--herdr-patched-bin",
            "D:/x/h.exe"
        ])
        .is_err());
    }

    /// No command line names a mode: the old mode commands and flags are unknown, and the
    /// home is the Run settings' alone.
    #[test]
    fn no_command_line_names_a_mode() {
        for bad in [
            &["live"][..],
            &["--live"],
            &["sandbox", "D:/scratch/sb"],
            &["--sandbox", "sb"],
            &["--live-home"],
            &["--real-account"],
            &["--backend", "real"],
            &["--terminals", "managed"],
            &["screenshot", "a.png", "--sandbox", "sb"],
            &["session-smoke", "--home", "D:/th", "--sandbox", "sb"],
            &["session-smoke", "--home", "D:/th", "--real-account"],
            &["session-smoke", "--home", "D:/th", "--live-home"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    /// The session smoke and a screenshot given `--home` run on a home; the demo, the
    /// smoke and a screenshot without it show the demo data (the perf runs: below).
    #[test]
    fn only_the_app_the_session_smoke_and_a_home_screenshot_take_a_home() {
        let takes = |a: &[&str]| parse(a).unwrap().takes_home();
        assert!(!takes(&[]));
        assert!(!takes(&["demo"]));
        assert!(parse(&["--home", "D:/th"])
            .unwrap_err()
            .contains("the demo data"));
        assert!(parse(&["demo", "--home", "D:/th"]).is_err());
        assert!(takes(&["session-smoke", "--home", "D:/th"]));
        assert!(takes(&["screenshot", "a.png", "--home", "D:/th"]));
        assert!(!takes(&["screenshot", "a.png"]));
        assert!(!takes(&["smoke", "--home", "D:/th"]));
    }

    #[test]
    fn takes_home_true_for_startup_live_session_start_resume_with_home() {
        let takes = |a: &[&str]| parse(a).unwrap().takes_home();
        assert!(takes(&["perf", "startup", "--home", "D:/th"]));
        assert!(takes(&[
            "perf", "startup", "--view", "focus", "--home", "D:/th"
        ]));
        assert!(takes(&["perf", "live", "--home", "D:/th"]));
        assert!(takes(&["perf", "session-start", "--home", "D:/th"]));
        assert!(takes(&[
            "perf", "resume", "--phase", "seed", "--home", "D:/th"
        ]));
        assert!(takes(&[
            "perf", "resume", "--phase", "boot", "--home", "D:/th"
        ]));
        // After the subcommand's own flags, as keitora-perf passes it.
        assert!(takes(&[
            "perf",
            "live",
            "--view",
            "rail",
            "--seconds",
            "10",
            "--home",
            "D:/th"
        ]));
    }

    #[test]
    fn takes_home_false_without_home() {
        let takes = |a: &[&str]| parse(a).unwrap().takes_home();
        assert!(!takes(&["perf", "startup"]));
        assert!(!takes(&["perf", "live"]));
        assert!(!takes(&["perf", "startup", "--view", "focus"]));
    }

    /// Drag, board, diff and typing keep their Demo world: a `--home` is ignored, and the
    /// suites' scenario checks catch a run that meant a home.
    #[test]
    fn takes_home_false_for_drag_board_diff_typing() {
        let takes = |a: &[&str]| parse(a).unwrap().takes_home();
        assert!(!takes(&["perf", "drag", "--home", "D:/th"]));
        assert!(!takes(&["perf", "board", "--home", "D:/th"]));
        assert!(!takes(&["perf", "diff", "--home", "D:/th"]));
        assert!(!takes(&["perf", "typing", "--home", "D:/th"]));
    }

    #[test]
    fn home_refuses_scenario_and_tick_ms() {
        for bad in [
            &["perf", "startup", "--home", "D:/th", "--scenario", "large"][..],
            &["perf", "startup", "--home", "D:/th", "--tick-ms", "250"],
            &["perf", "live", "--home", "D:/th", "--scenario", "normal"],
            &["perf", "live", "--home", "D:/th", "--tick-ms", "0"],
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("own world and no ticker"), "{bad:?}: {e}");
        }
        // Without a home they stay the mock's; with one, --expanded is still allowed.
        assert!(parse(&["perf", "live", "--scenario", "large", "--tick-ms", "250"]).is_ok());
        let o = parse(&[
            "perf",
            "startup",
            "--home",
            "D:/th",
            "--expanded",
            "proj-01,proj-02",
        ])
        .unwrap();
        assert_eq!(
            o.expanded,
            Some(vec!["proj-01".to_string(), "proj-02".to_string()])
        );
        // The pin for a home's server goes with a home's perf run.
        let o = parse(&[
            "perf",
            "startup",
            "--view",
            "focus",
            "--home",
            "D:/th",
            "--herdr-patched-bin",
            "D:/x/h.exe",
        ])
        .unwrap();
        assert_eq!(o.home.herdr_bin, Some(PathBuf::from("D:/x/h.exe")));
        assert!(parse(&["perf", "startup", "--herdr-patched-bin", "D:/x/h.exe"]).is_err());
    }

    #[test]
    fn session_start_and_resume_without_home_refused() {
        let e = parse(&["perf", "session-start"]).unwrap_err();
        assert!(e.contains("session-start runs on a home"), "{e}");
        let e = parse(&["perf", "resume", "--phase", "boot"]).unwrap_err();
        assert!(e.contains("resume runs on a home"), "{e}");
    }

    #[test]
    fn session_start_and_resume_need_focus_view() {
        for view in ["rail", "board", "grid"] {
            for run in [
                &["perf", "session-start", "--home", "D:/th"][..],
                &["perf", "resume", "--phase", "seed", "--home", "D:/th"],
            ] {
                let mut a = run.to_vec();
                a.extend(["--view", view]);
                let e = parse(&a).unwrap_err();
                assert!(e.contains("measure the focus view"), "{a:?}: {e}");
            }
        }
        let o = parse(&["perf", "session-start", "--home", "D:/th"]).unwrap();
        assert!(o.measuring(Measure::SessionStart));
        assert_eq!(o.view(), ViewChoice::Focus);
        assert_eq!(o.terminals, TerminalsChoice::Managed);
        let o = parse(&["perf", "resume", "--phase", "boot", "--home", "D:/th"]).unwrap();
        assert!(o.measuring(Measure::Resume));
        assert_eq!(o.view(), ViewChoice::Focus);
        assert!(parse(&[
            "perf",
            "session-start",
            "--home",
            "D:/th",
            "--view",
            "focus"
        ])
        .is_ok());
    }

    #[test]
    fn resume_phase_is_required_and_sessions_range() {
        assert!(parse(&["perf", "resume", "--home", "D:/th"]).is_err());
        assert!(parse(&["perf", "resume", "--home", "D:/th", "--phase", "later"]).is_err());
        let o = parse(&["perf", "resume", "--home", "D:/th", "--phase", "seed"]).unwrap();
        assert_eq!(o.resume_phase, Some(ResumePhase::Seed));
        assert_eq!(o.sessions, DEFAULT_SESSIONS);
        assert_eq!(DEFAULT_SESSIONS, 12);
        for (n, ok) in [("0", false), ("1", true), ("24", true), ("25", false)] {
            let r = parse(&[
                "perf",
                "resume",
                "--home",
                "D:/th",
                "--phase",
                "boot",
                "--sessions",
                n,
            ]);
            assert_eq!(r.is_ok(), ok, "{n}");
        }
    }

    #[test]
    fn launches_range_1_to_10() {
        let o = parse(&["perf", "session-start", "--home", "D:/th"]).unwrap();
        assert_eq!(o.launches, DEFAULT_LAUNCHES);
        assert_eq!(DEFAULT_LAUNCHES, 5);
        for (n, ok) in [("0", false), ("1", true), ("10", true), ("11", false)] {
            let r = parse(&["perf", "session-start", "--home", "D:/th", "--launches", n]);
            assert_eq!(r.is_ok(), ok, "{n}");
        }
        let o = parse(&[
            "perf",
            "session-start",
            "--home",
            "D:/th",
            "--launches",
            "3",
            "--lane",
            "proj-01/wt-1",
        ])
        .unwrap();
        assert_eq!(o.launches, 3);
        assert_eq!(
            o.smoke_lane,
            Some(("proj-01".to_string(), "wt-1".to_string()))
        );
    }

    /// The scale-home suites' lines, as the perf runner sends them (its suite args, then
    /// `--home`, the fork binary and the report).
    #[test]
    fn the_scale_home_command_lines_parse() {
        let all = "proj-01,proj-02,proj-03,proj-04,proj-05,proj-06,proj-07,proj-08,proj-09,\
                   proj-10,proj-11";
        let runs: [&[&str]; 6] = [
            &["perf", "startup", "--view", "rail", "--expanded", all],
            &["perf", "startup", "--view", "focus", "--expanded", all],
            &[
                "perf",
                "live",
                "--view",
                "rail",
                "--expanded",
                all,
                "--seconds",
                "10",
            ],
            &["perf", "session-start", "--launches", "5"],
            &["perf", "resume", "--phase", "seed", "--sessions", "12"],
            &["perf", "resume", "--phase", "boot", "--sessions", "12"],
        ];
        for run in runs {
            let mut a = run.to_vec();
            a.extend([
                "--home",
                "D:/scratch/scale-home",
                "--herdr-patched-bin",
                "D:/x/keitora-herdr.exe",
                "--perf-out",
                "report.json",
            ]);
            let o = parse(&a).unwrap_or_else(|e| panic!("{run:?}: {e}"));
            assert!(o.takes_home(), "{run:?}");
            assert!(o.measures(), "{run:?}");
            assert_eq!(
                o.home.herdr_bin,
                Some(PathBuf::from("D:/x/keitora-herdr.exe"))
            );
        }
    }

    /// A screenshot of a home poses no demo: the demos pose the demo data.
    #[test]
    fn a_home_screenshot_poses_no_demo() {
        for bad in [
            &["--toast-demo", "error"][..],
            &["--demo", "banner:update"],
            &["--view", "board", "--board-demo", "drag"],
        ] {
            let mut a = vec!["screenshot", "a.png", "--home", "D:/th"];
            a.extend_from_slice(bad);
            let e = parse(&a).unwrap_err();
            assert!(e.contains("not a home"), "{bad:?}: {e}");
        }
        assert!(parse(&["screenshot", "a.png", "--home", "D:/th"]).is_ok());
        assert!(parse(&["screenshot", "a.png", "--toast-demo", "error"]).is_ok());
    }

    fn clap_answer(a: &[&str]) -> clap::Error {
        match parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
            Err(CliError::Clap(e)) => e,
            other => panic!("{a:?}: not clap's answer: {other:?}"),
        }
    }

    /// Help and the version are clap's answers, printed with exit code 0; an unknown flag
    /// exits 2, as a refused line always has.
    #[test]
    fn help_and_the_version_exit_zero_and_a_bad_line_two() {
        for a in [
            &["--help"][..],
            &["-h"],
            &["--version"],
            &["perf", "--help"],
        ] {
            assert_eq!(clap_answer(a).exit_code(), 0, "{a:?}");
        }
        assert!(clap_answer(&["--version"])
            .to_string()
            .contains(keitora_app::boot::VERSION));
        assert_eq!(clap_answer(&["--nope"]).exit_code(), 2);
        // A rule between flags is the app's own refusal, exit 2 too.
        let rule = parse_args(&[
            "perf".into(),
            "board".into(),
            "--view".into(),
            "rail".into(),
        ]);
        assert!(matches!(rule, Err(CliError::Invalid(_))));
    }

    /// The command lines the perf runner (`tools/keitora-perf/src/suites.rs`) starts the app with, each
    /// with the `--perf-out` it appends, parse as the runs they name.
    #[test]
    fn the_perf_runner_s_command_lines_parse() {
        let runs: [&[&str]; 14] = [
            &["perf", "startup", "--view", "rail", "--scenario", "large"],
            &[
                "perf",
                "startup",
                "--view",
                "focus",
                "--scenario",
                "large",
                "--all-surfaces",
            ],
            &[
                "perf",
                "live",
                "--view",
                "grid",
                "--scenario",
                "large",
                "--expanded",
                "a,b",
                "--tick-ms",
                "250",
                "--seconds",
                "10",
                "--reduced-motion",
            ],
            &[
                "perf",
                "typing",
                "--terminals",
                "mock",
                "--keys",
                "500",
                "--runs",
                "3",
            ],
            &[
                "perf",
                "typing",
                "--terminals",
                "isolated-patched",
                "--keys",
                "500",
                "--runs",
                "3",
                "--herdr-patched-bin",
                "D:/x/h.exe",
            ],
            &["perf", "board", "--view", "board", "--scenario", "large"],
            &["perf", "diff", "--scenario", "large"],
            &["perf", "drag", "--view", "rail", "--scenario", "large"],
            &["smoke", "--terminals", "mock"],
            &[
                "perf",
                "switch",
                "--view",
                "focus",
                "--terminals",
                "mock",
                "--scenario",
                "scale",
                "--mode",
                "cold",
                "--switches",
                "40",
            ],
            &[
                "perf",
                "rail-scroll",
                "--view",
                "rail",
                "--scenario",
                "scale",
            ],
            &[
                "perf",
                "resize",
                "--view",
                "focus",
                "--terminals",
                "mock",
                "--load-panes",
                "3",
                "--steps",
                "30",
            ],
            &[
                "perf",
                "typing",
                "--terminals",
                "mock",
                "--screen",
                "dense-stream",
                "--pointer-over-pane",
                "--font-size",
                "8",
            ],
            &[
                "perf",
                "live",
                "--view",
                "focus",
                "--terminals",
                "mock",
                "--flood-panes",
                "1",
                "--sample-secs",
                "15",
            ],
        ];
        for run in runs {
            let mut a = run.to_vec();
            a.extend(["--perf-out", "report.json"]);
            let o = parse(&a).unwrap_or_else(|e| panic!("{run:?}: {e}"));
            assert!(o.measures(), "{run:?}");
            assert_eq!(o.perf_out, Some(PathBuf::from("report.json")), "{run:?}");
        }
    }

    /// A flag given twice keeps its last value, as it always has.
    #[test]
    fn a_repeated_flag_keeps_its_last_value() {
        let o = parse(&["--view", "rail", "--view", "board"]).unwrap();
        assert_eq!(o.view, Some(ViewChoice::Board));
    }

    #[test]
    fn defaults_are_the_normal_scenario_in_dark() {
        let o = parse(&[]).unwrap();
        assert_eq!(o, Options::default());
        assert_eq!(o.view(), ViewChoice::Focus);
        assert_eq!(o.size(), (1280.0, 800.0));
        assert_eq!(o.terminals, TerminalsChoice::Mock);
        assert_eq!(o.terminal_theme_key(ThemeKey::Dark), "dark");
        assert_eq!(o.theme, None);
        let rail = parse(&["--view", "rail"]).unwrap();
        assert_eq!(rail.size(), (304.0, 900.0));
        let board = parse(&["--view", "board"]).unwrap();
        assert_eq!(board.view(), ViewChoice::Board);
        assert_eq!(board.size(), (1280.0, 800.0));
        assert!(parse(&["smoke", "--view", "board"]).is_err());
        assert!(parse(&["screenshot", "a.png", "--view", "board", "--drag-demo"]).is_err());
        assert_eq!(
            parse(&["--view", "rail", "--width", "320"]).unwrap().size(),
            (320.0, 900.0)
        );
    }

    #[test]
    fn a_report_goes_only_with_a_measured_run() {
        assert!(parse(&["--perf-out", "out.json"]).is_err());
        assert!(parse(&["screenshot", "a.png", "--perf-out", "out.json"]).is_err());
        let o = parse(&["perf", "drag", "--perf-out", "d.json"]).unwrap();
        assert_eq!(o.perf_out, Some(PathBuf::from("d.json")));
    }

    #[test]
    fn every_perf_run_and_drive_measures_and_a_plain_run_does_not() {
        for a in [
            &["perf", "drag"][..],
            &["perf", "live"],
            &["perf", "startup"],
            &["perf", "board", "--view", "board"],
            &["perf", "typing"],
            &["smoke"],
        ] {
            assert!(parse(a).unwrap().measures(), "{a:?}");
        }
        assert!(!parse(&[]).unwrap().measures());
        assert!(!parse(&["--view", "board"]).unwrap().measures());
    }

    /// The link opener a run gets, as the app picks it from its terminals and its
    /// scenario; `None` for a run this build lacks the feature for (`main` refuses it).
    fn links(o: &Options) -> Option<OpenerKind> {
        let real_terminals = o.terminals != TerminalsChoice::Mock;
        (o.missing_feature().is_none())
            .then(|| keitora_app::boot::link_opener(real_terminals, o.scenario().as_deref()))
    }

    #[test]
    fn the_link_opener_is_real_only_for_a_plain_run_on_real_terminals() {
        let kind = |a: &[&str]| links(&parse(a).unwrap());
        let t = "isolated-patched";
        assert_eq!(kind(&["--terminals", t]), Some(OpenerKind::Real), "{t}");
        for run in [&["smoke"][..], &["perf", "typing"]] {
            let args: Vec<&str> = run.iter().chain(&["--terminals", t]).copied().collect();
            assert_ne!(kind(&args), Some(OpenerKind::Real), "{args:?}");
        }
        for args in [
            &[][..],
            &["screenshot", "a.png"],
            &["screenshot", "a.png", "--pane-demo", "link"],
            &["perf", "drag"],
            &["perf", "live"],
            &["perf", "startup"],
        ] {
            assert_ne!(kind(args), Some(OpenerKind::Real), "{args:?}");
        }
    }

    /// The measured runs and the smoke are drawn at full rate in the background; the demo
    /// and a screenshot are not. (A run this build lacks the feature for is skipped: `main`
    /// refuses it.)
    #[test]
    fn only_the_measured_runs_and_the_smoke_are_unthrottled() {
        type Set = fn(&mut Options);
        let cases: [(bool, Set); 12] = [
            (false, |_| {}),
            (false, |o| o.terminals = TerminalsChoice::IsolatedPatched),
            (false, |o| o.run = Run::Screenshot("a.png".into())),
            (true, |o| o.run = Run::Smoke),
            (true, |o| o.run = Run::Measure(Measure::Drag)),
            (true, |o| o.run = Run::Measure(Measure::Live)),
            (true, |o| o.run = Run::Measure(Measure::Startup)),
            (true, |o| o.run = Run::Measure(Measure::Board)),
            (true, |o| o.run = Run::Measure(Measure::Typing)),
            (true, |o| o.run = Run::Measure(Measure::Switch)),
            (true, |o| o.run = Run::Measure(Measure::RailScroll)),
            (true, |o| o.run = Run::Measure(Measure::Resize)),
        ];
        for (want, set) in cases {
            let mut o = Options::default();
            set(&mut o);
            if o.missing_feature().is_some() {
                continue;
            }
            let got = o.scenario().is_some_and(|s| s.unthrottled());
            assert_eq!(got, want, "{:?}", o.run);
        }
    }

    #[test]
    fn the_diff_flags_need_the_shell_and_a_screenshot_for_demos() {
        let o = parse(&["--diff", "alpha"]).unwrap();
        assert_eq!(o.diff.as_deref(), Some("alpha"));
        assert!(!o.persists());
        assert!(parse(&["--view", "rail", "--diff", "alpha"]).is_err());
        assert!(parse(&["--diff-demo", "sbs"]).is_err());
        assert!(parse(&["--diff", "alpha", "--diff-demo", "sbs"]).is_err());
        let shot = parse(&[
            "screenshot",
            "x.png",
            "--diff",
            "alpha",
            "--diff-demo",
            "picker",
        ])
        .unwrap();
        assert_eq!(shot.diff_demo, Some(DiffDemo::Picker));
        assert!(parse(&["screenshot", "x.png", "--diff-demo", "nope", "--diff", "a"]).is_err());
        let perf = parse(&["perf", "diff"]).unwrap();
        assert!(perf.measures() && !perf.persists());
        assert!(parse(&["perf", "board", "perf", "diff"]).is_err());
        assert!(parse(&["perf", "diff", "--diff", "alpha"]).is_err());
    }

    #[test]
    fn a_marquee_pose_needs_its_lane_and_a_screenshot_with_motion() {
        let o = parse(&[
            "screenshot",
            "a.png",
            "--marquee-pose",
            "0.5",
            "--marquee-lane",
            "my-game/alpha",
        ])
        .unwrap();
        assert_eq!(o.marquee_pose, Some(0.5));
        assert_eq!(o.marquee_lane, Some(("my-game".into(), "alpha".into())));
        let lone = ["--marquee-pose", "0.5", "--screenshot", "a.png"];
        assert!(parse(&lone).is_err(), "needs its lane");
        for bad in ["1.5", "-0.1", "mid"] {
            let a = [
                "--marquee-pose",
                bad,
                "--marquee-lane",
                "g/l",
                "--screenshot",
                "a.png",
            ];
            assert!(parse(&a).is_err(), "{bad}");
        }
        assert!(parse(&["--marquee-pose", "0.5", "--marquee-lane", "g/l"]).is_err());
        assert!(parse(&[
            "screenshot",
            "a.png",
            "--marquee-pose",
            "0",
            "--marquee-lane",
            "nolane"
        ])
        .is_err());
        let reduced = [
            "--marquee-pose",
            "0.5",
            "--marquee-lane",
            "g/l",
            "--reduced-motion",
            "--screenshot",
            "a.png",
        ];
        assert!(parse(&reduced).is_err());
    }

    #[test]
    fn a_pulse_pose_needs_a_screenshot_with_motion() {
        let o = parse(&["screenshot", "a.png", "--pulse-pose", "peak"]).unwrap();
        assert_eq!(o.pulse_pose, Some(PulsePose::Peak));
        assert_eq!(PulsePose::Peak.level(), 1.0);
        let o = parse(&["screenshot", "a.png", "--pulse-pose", "rest"]).unwrap();
        assert_eq!(o.pulse_pose, Some(PulsePose::Rest));
        assert_eq!(PulsePose::Rest.level(), 0.0);
        assert_eq!(parse(&["screenshot", "a.png"]).unwrap().pulse_pose, None);
        assert!(parse(&["--pulse-pose", "peak"]).is_err());
        assert!(parse(&["screenshot", "a.png", "--pulse-pose", "mid"]).is_err());
        assert!(parse(&[
            "screenshot",
            "a.png",
            "--pulse-pose",
            "peak",
            "--reduced-motion"
        ])
        .is_err());
    }

    #[test]
    fn a_toast_demo_needs_a_screenshot() {
        let o = parse(&["screenshot", "a.png", "--toast-demo", "both"]).unwrap();
        assert_eq!(o.toast_demo, Some(ToastDemo::Both));
        assert!(!o.persists());
        for (v, want) in [
            ("error", ToastDemo::Error),
            ("success", ToastDemo::Success),
            ("info", ToastDemo::Info),
            ("action", ToastDemo::Action),
            ("attention", ToastDemo::Attention),
        ] {
            let o = parse(&["screenshot", "a.png", "--toast-demo", v, "--view", "board"]);
            assert_eq!(o.unwrap().toast_demo, Some(want));
        }
        assert!(parse(&["--toast-demo", "error"]).is_err());
        assert!(parse(&["screenshot", "a.png", "--toast-demo", "loud"]).is_err());
    }

    #[cfg(feature = "screenshot")]
    #[test]
    fn every_demo_name_parses_back_to_its_demo() {
        use keitora_app::harness::demo::Demo;
        let names: Vec<String> = Demo::ALL.iter().map(|d| d.name()).collect();
        assert_eq!(
            names,
            [
                "banner:update",
                "banner:update-busy",
                "banner:update-error",
                "banner:agent",
                "banner:agent-guidance",
                "banner:agent-outcome",
                "banner:recovery",
                "banner:recovery-paused",
                "banner:recovery-headroom",
                "banner:stack",
                "perf:open",
                "perf:expanded",
                "help:open",
                "overlay:drive",
                "overlay:drive-deciding",
                "overlay:drive-paused",
                "overlay:drive-escalated",
                "overlay:update-prompt",
                "overlay:update-restart",
                "overlay:transfer",
                "overlay:transfer-restarting",
                "overlay:switching",
                "overlay:stack",
                "keys:rail",
                "keys:transfer",
                "keys:update",
                "keys:toast",
            ]
        );
        for d in Demo::ALL {
            let o = parse(&["screenshot", "a.png", "--demo", &d.name()]).unwrap();
            assert_eq!(o.demo, Some(d.name()));
            assert!(!o.persists());
            assert!(matches!(o.run, Run::Screenshot(_)));
        }
    }

    #[test]
    fn a_demo_needs_a_focus_screenshot_and_a_known_pair() {
        assert!(parse(&["--demo", "banner:update"]).is_err());
        for view in ["board", "rail"] {
            let o = parse(&["screenshot", "a.png", "--demo", "help:open", "--view", view]);
            assert!(o.is_err(), "{view}");
        }
        // The poses are the app's: a screenshot build knows them.
        let unknown: &[&str] = if cfg!(feature = "screenshot") {
            &["banner", "perf:update", "help:expanded", "banner:nope", ""]
        } else {
            &[]
        };
        for &bad in unknown {
            let e = parse(&["screenshot", "a.png", "--demo", bad]).unwrap_err();
            assert!(
                e.contains("an unknown demo (one of banner:update"),
                "{bad}: {e}"
            );
        }
        assert!(parse(&["--demo"]).is_err());
    }

    #[test]
    fn a_board_demo_needs_a_board_screenshot() {
        let o = parse(&[
            "screenshot",
            "a.png",
            "--board-demo",
            "drag",
            "--view",
            "board",
        ])
        .unwrap();
        assert_eq!(o.board_demo, Some(BoardDemo::Drag));
        let o = parse(&[
            "screenshot",
            "a.png",
            "--board-demo",
            "inspector",
            "--view",
            "board",
        ])
        .unwrap();
        assert_eq!(o.board_demo, Some(BoardDemo::Inspector));
        assert!(!o.persists());
        for v in ["menu", "filter"] {
            assert!(parse(&["screenshot", "a.png", "--board-demo", v, "--view", "board"]).is_ok());
        }
        assert!(parse(&["--board-demo", "drag", "--view", "board"]).is_err());
        assert!(parse(&["screenshot", "a.png", "--board-demo", "drag"]).is_err());
        assert!(parse(&["--board-demo", "nope", "--view", "board"]).is_err());
    }

    #[test]
    fn the_perf_runs_default_to_the_rail_view() {
        assert_eq!(parse(&["perf", "drag"]).unwrap().view(), ViewChoice::Rail);
        assert!(parse(&["perf", "live", "--view", "board"]).is_err());
        assert_eq!(parse(&["perf", "live"]).unwrap().size(), (304.0, 900.0));
        assert!(parse(&["perf", "startup", "--view", "rail"]).is_ok());
        // The live and startup runs also measure the rail inside the focus view's shell.
        let o = parse(&["perf", "live", "--view", "focus"]).unwrap();
        assert_eq!((o.view(), o.size()), (ViewChoice::Focus, (1280.0, 800.0)));
        assert!(parse(&["perf", "startup", "--view", "focus"]).is_ok());
        assert!(parse(&["perf", "drag", "--view", "focus"]).is_err());
        assert!(parse(&["perf", "drag", "--view", "board"]).is_err());
    }

    #[test]
    fn the_board_perf_run_measures_the_board() {
        let o = parse(&[
            "perf",
            "board",
            "--scenario",
            "large",
            "--perf-out",
            "b.json",
        ])
        .unwrap();
        assert!(o.measuring(Measure::Board));
        assert_eq!(o.view(), ViewChoice::Board);
        assert_eq!(o.size(), (1280.0, 800.0));
        assert!(!o.persists());
        assert!(parse(&["perf", "board", "--view", "board"]).is_ok());
        assert!(parse(&["perf", "board", "--view", "focus"]).is_err());
        assert!(parse(&["perf", "board", "--view", "rail"]).is_err());
        assert!(parse(&["perf", "live", "perf", "board"]).is_err());
        assert!(parse(&["perf", "board", "screenshot", "a.png"]).is_err());
        assert!(parse(&["perf", "board", "--terminals", "isolated-patched"]).is_err());
    }

    #[test]
    fn the_terminal_flags_parse() {
        let o = parse(&[
            "--terminals",
            "isolated-patched",
            "--terminal-theme",
            "nord",
            "--font-size",
            "16",
        ])
        .unwrap();
        assert_eq!(o.terminals, TerminalsChoice::IsolatedPatched);
        assert_eq!(
            o.terminal_theme_key(ThemeKey::Light),
            "nord",
            "the flag pins it"
        );
        assert_eq!(o.font_size, Some(16.0));
        assert_eq!(o.present, PresentMode::default());
        let o = parse(&["--present", "vsync"]).unwrap();
        assert_eq!(o.present, PresentMode::Vsync);
        let o = parse(&["--present", "eager"]).unwrap();
        assert_eq!(o.present, PresentMode::Eager);
        assert!(parse(&["--present", "tearing"]).is_err());
        assert_eq!(
            parse(&[]).unwrap().terminal_theme_key(ThemeKey::Light),
            "light"
        );
        let o = parse(&["screenshot", "a.png", "--pane-demo", "ended"]).unwrap();
        assert_eq!(o.pane_demo, Some(PaneDemo::Ended));
        assert_eq!(
            parse(&["screenshot", "a.png", "--pane-demo", "search"])
                .unwrap()
                .pane_demo,
            Some(PaneDemo::Search)
        );
        assert_eq!(
            parse(&["screenshot", "a.png", "--pane-demo", "zoom"])
                .unwrap()
                .pane_demo,
            Some(PaneDemo::Zoom)
        );
        assert!(parse(&["--terminals", "herdr"]).is_err());
        assert!(parse(&["--terminal-theme", "nope"]).is_err());
        assert!(parse(&["--font-size", "7"]).is_err());
        assert!(parse(&["--font-size", "33"]).is_err());
        assert!(
            parse(&["--pane-demo", "ended"]).is_err(),
            "screenshots only"
        );
        assert!(parse(&["screenshot", "a.png", "--pane-demo", "nope"]).is_err());
        assert!(parse(&["--view", "nope"]).is_err());
    }

    #[test]
    fn the_grid_opens_and_screenshots_but_runs_no_single_pane_measurement() {
        let o = parse(&["--view", "grid"]).unwrap();
        assert_eq!((o.view(), o.size()), (ViewChoice::Grid, (1280.0, 800.0)));
        assert!(parse(&["screenshot", "a.png", "--view", "grid"]).is_ok());
        assert!(
            parse(&["perf", "live", "--view", "grid"]).is_ok(),
            "the live rail over the grid"
        );
        for refused in [
            &["perf", "typing", "--view", "grid"][..],
            &["smoke", "--view", "grid"],
            &["perf", "startup", "--view", "grid"],
            &["perf", "drag", "--view", "grid"],
            &["perf", "diff", "--view", "grid"],
        ] {
            assert!(parse(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_screenshot_shows_only_the_mock_terminals() {
        // A real pane's prompt shows its temp folder, and with it the username.
        let o = parse(&["screenshot", "a.png"]).unwrap();
        assert_eq!(o.terminals, TerminalsChoice::Mock);
        for t in ["mock", "isolated-patched"] {
            assert!(
                parse(&["screenshot", "a.png", "--terminals", t]).is_err(),
                "{t}"
            );
        }
    }

    #[test]
    fn live_server_scratch_terminals_are_gone_and_name_their_replacement() {
        assert_eq!(
            parse(&["--terminals", "scratch"]).unwrap_err(),
            "--terminals scratch was removed: panes need keitora-herdr's byte stream \
             (use --terminals isolated-patched)"
        );
        // clap names the flag, the value and the choices; scratch stays hidden.
        let e = parse(&["--terminals", "herdr"]).unwrap_err();
        assert!(e.contains("'herdr'") && e.contains("--terminals"), "{e}");
        assert!(
            e.contains("mock, isolated-patched")
                && !e.contains("scratch")
                && !e.contains("managed"),
            "{e}"
        );
    }

    #[test]
    fn every_choice_reaches_its_option() {
        let shot = |flag: &str, v: &str, view: &str| {
            parse(&["screenshot", "a.png", "--view", view, flag, v]).unwrap()
        };
        for (v, want) in [
            ("ended", PaneDemo::Ended),
            ("zoom", PaneDemo::Zoom),
            ("selection", PaneDemo::Selection),
            ("link", PaneDemo::Link),
            ("search", PaneDemo::Search),
        ] {
            assert_eq!(shot("--pane-demo", v, "focus").pane_demo, Some(want));
        }
        for (v, want) in [
            ("menu", BoardDemo::Menu),
            ("filter", BoardDemo::Filter),
            ("cards", BoardDemo::Cards),
        ] {
            assert_eq!(shot("--board-demo", v, "board").board_demo, Some(want));
        }
        for (v, want) in [("peak", PulsePose::Peak), ("rest", PulsePose::Rest)] {
            assert_eq!(shot("--pulse-pose", v, "focus").pulse_pose, Some(want));
        }
        for (v, want) in [
            ("inline", DiffDemo::Inline),
            ("sbs", DiffDemo::Sbs),
            ("picker", DiffDemo::Picker),
            ("error", DiffDemo::Error),
        ] {
            let o = parse(&["screenshot", "a.png", "--diff", "main", "--diff-demo", v]).unwrap();
            assert_eq!(o.diff_demo, Some(want));
        }
        for (v, want) in [
            ("focus", ViewChoice::Focus),
            ("board", ViewChoice::Board),
            ("grid", ViewChoice::Grid),
            ("rail", ViewChoice::Rail),
        ] {
            assert_eq!(parse(&["--view", v]).unwrap().view, Some(want));
        }
        for (v, want) in [
            ("hires", InjectorChoice::Hires),
            ("gpui", InjectorChoice::Gpui),
        ] {
            let o = parse(&["perf", "typing", "--injector", v]).unwrap();
            assert_eq!(o.injector, Some(want));
        }
        for (v, want) in [("eager", PresentMode::Eager), ("vsync", PresentMode::Vsync)] {
            assert_eq!(parse(&["--present", v]).unwrap().present, want);
        }
    }

    #[test]
    fn a_terminal_palette_is_named_in_any_case() {
        let o = parse(&["--terminal-theme", "NORD"]).unwrap();
        assert!(o
            .terminal_theme
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case("nord")));
        assert!(parse(&["--terminal-theme", "no-such-palette"]).is_err());
    }

    #[test]
    fn a_bad_number_says_once_what_the_flag_wants() {
        let e = parse(&["--font-size", "99"]).unwrap_err();
        assert!(e.contains("'99'") && e.contains("--font-size"), "{e}");
        assert!(e.contains("wants 8 to 32"), "{e}");
        assert_eq!(e.matches("font-size").count(), 1, "{e}");
        let e = parse(&["--tick-ms", "10"]).unwrap_err();
        assert!(e.contains("wants 0 or 50 to 60000"), "{e}");
    }

    #[test]
    fn the_patched_server_flags_parse_and_pair() {
        let o = parse(&["--terminals", "isolated-patched"]).unwrap();
        assert_eq!(o.terminals, TerminalsChoice::IsolatedPatched);
        assert!(o.terminals.is_herdr());
        assert!(!TerminalsChoice::Mock.is_herdr());
        assert_eq!((o.herdr_patched_bin, o.load_panes), (None, 0));
        let o = parse(&[
            "perf",
            "typing",
            "--terminals",
            "isolated-patched",
            "--herdr-patched-bin",
            r"D:\scratch\patched\herdr.exe",
            "--load-panes",
            "3",
        ])
        .unwrap();
        assert_eq!(
            o.herdr_patched_bin,
            Some(PathBuf::from(r"D:\scratch\patched\herdr.exe"))
        );
        assert_eq!(o.load_panes, 3);
        assert!(parse(&["smoke", "--terminals", "isolated-patched"]).is_ok());
        // A plain run may be on a home, whose server the pin runs.
        assert!(parse(&["--herdr-patched-bin", "herdr.exe"]).is_ok());
        for bad in [
            &["smoke", "--herdr-patched-bin", "herdr.exe"][..],
            &[
                "perf",
                "typing",
                "--terminals",
                "mock",
                "--herdr-patched-bin",
                "herdr.exe",
            ],
            &["screenshot", "a.png", "--herdr-patched-bin", "herdr.exe"],
            &["--terminals", "isolated-patched", "--load-panes", "1"],
            &[
                "perf",
                "typing",
                "--terminals",
                "isolated-patched",
                "--load-panes",
                "4",
            ],
            &["--terminals", "isolated-patched", "--view", "rail"],
            &["--terminals", "isolated-patched", "--herdr-patched-bin"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_terminal_flags_need_the_focus_view() {
        for flags in [
            &["--view", "rail", "--terminals", "isolated-patched"][..],
            &["--view", "rail", "--font-size", "14"],
            &["--view", "rail", "--terminal-theme", "nord"],
            &["perf", "drag", "--font-size", "14"],
        ] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
        assert!(parse(&["screenshot", "a.png", "--drag-demo"]).is_err());
    }

    #[test]
    fn every_flag_parses() {
        let o = parse(&[
            "screenshot",
            "out.png",
            "--scenario",
            "offline",
            "--theme",
            "light",
            "--width",
            "320",
            "--height",
            "640",
        ])
        .unwrap();
        assert_eq!(o.scenario, "offline");
        assert_eq!(o.theme, Some(ThemeMode::Light));
        assert_eq!(o.screenshot(), Some(&PathBuf::from("out.png")));
        assert_eq!(o.size(), (320.0, 640.0));
        assert_eq!(o.expanded, None);
        assert!(!o.hints);
    }

    #[test]
    fn expanded_takes_a_key_list_and_hints_is_a_switch() {
        let o = parse(&["--expanded", "my-game, proj", "--hints"]).unwrap();
        assert_eq!(o.expanded, Some(vec!["my-game".into(), "proj".into()]));
        assert!(o.hints);
        assert_eq!(parse(&["--expanded", ""]).unwrap().expanded, Some(vec![]));
        assert!(parse(&["--expanded"]).is_err());
    }

    #[test]
    fn the_drag_switches_pair_with_their_mode() {
        let o = parse(&["screenshot", "a.png", "--drag-demo", "--view", "rail"]).unwrap();
        assert!(o.drag_demo && o.measure().is_none());
        let o = parse(&["perf", "drag", "--scenario", "large"]).unwrap();
        assert!(o.measuring(Measure::Drag) && !o.drag_demo);
        assert!(parse(&["--drag-demo"]).is_err());
        assert!(parse(&["perf", "drag", "screenshot", "a.png"]).is_err());
    }

    #[test]
    fn the_live_switches_parse_and_pair() {
        let o = parse(&[
            "perf",
            "live",
            "--seconds",
            "20",
            "--tick-ms",
            "250",
            "--reduced-motion",
            "--perf-out",
            "p.json",
        ])
        .unwrap();
        assert!(o.measuring(Measure::Live) && o.reduced_motion);
        assert_eq!((o.seconds, o.tick_ms), (20.0, 250));
        assert_eq!(o.perf_out, Some(PathBuf::from("p.json")));
        assert_eq!(parse(&["--tick-ms", "0"]).unwrap().tick_ms, 0);
        assert!(parse(&["perf", "startup"])
            .unwrap()
            .measuring(Measure::Startup));
        assert!(parse(&["--tick-ms", "10"]).is_err());
        assert!(parse(&["--seconds", "0"]).is_err());
        assert!(parse(&["perf", "drag", "perf", "live"]).is_err());
        assert!(parse(&["perf", "live", "perf", "startup"]).is_err());
        assert!(parse(&["perf", "live", "screenshot", "a.png"]).is_err());
        assert!(parse(&["--perf-out", "p.json"]).is_err());
    }

    #[test]
    fn all_surfaces_goes_with_a_focus_startup_run() {
        let o = parse(&[
            "perf",
            "startup",
            "--view",
            "focus",
            "--scenario",
            "large",
            "--all-surfaces",
        ])
        .unwrap();
        assert!(o.all_surfaces && o.measuring(Measure::Startup));
        assert_eq!(o.view(), ViewChoice::Focus);
        assert!(
            !parse(&["perf", "startup", "--view", "focus"])
                .unwrap()
                .all_surfaces
        );
        // On perf startup, it needs the focus view.
        for bad in [
            &["perf", "startup", "--all-surfaces"][..],
            &["perf", "startup", "--view", "rail", "--all-surfaces"],
        ] {
            assert_eq!(
                parse(bad).unwrap_err(),
                "--all-surfaces needs --view focus",
                "{bad:?}"
            );
        }
        // Anywhere else it isn't a flag at all.
        for bad in [
            &["--all-surfaces"][..],
            &["perf", "live", "--view", "focus", "--all-surfaces"],
            &["perf", "board", "--all-surfaces"],
            &["--view", "focus", "--all-surfaces"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_focus_drives_parse_and_pair() {
        let o = parse(&[
            "perf",
            "typing",
            "--keys",
            "50",
            "--runs",
            "2",
            "--injector",
            "gpui",
            "--terminals",
            "isolated-patched",
            "--perf-out",
            "t.json",
        ])
        .unwrap();
        assert!(o.measuring(Measure::Typing) && o.focus_drive());
        assert_eq!(
            (o.keys, o.runs, o.injector),
            (Some(50), Some(2), Some(InjectorChoice::Gpui))
        );
        assert_eq!(o.view(), ViewChoice::Focus);
        assert!(!o.persists());
        let s = parse(&["smoke", "--terminals", "isolated-patched"]).unwrap();
        assert!(s.run == Run::Smoke && !s.persists());
        assert!(parse(&["smoke", "--perf-out", "s.json"]).is_ok());
        for bad in [
            &["--perf", "scroll"][..],
            &["--keys", "10"],
            &["perf", "typing", "--keys", "0"],
            &["perf", "typing", "--runs", "11"],
            &["perf", "typing", "--injector", "x"],
            &["smoke", "--perf", "typing"],
            &["perf", "typing", "--live-perf"],
            &["screenshot", "a.png", "--smoke"],
            &["smoke", "--view", "rail"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_theme_takes_every_mode_name() {
        for mode in THEME_MODES {
            assert_eq!(
                parse(&["--theme", mode.as_str()]).unwrap().theme,
                Some(mode)
            );
        }
        assert_eq!(
            parse(&["--theme", "nord"]).unwrap().theme,
            Some(ThemeMode::Palette(keitora_terminal::themes::Palette::Nord))
        );
        let err = parse(&["--theme", "solarised"]).unwrap_err();
        assert!(err.contains("system, dark, light, ayu"), "{err}");
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(parse(&["--scenario", "nope"]).is_err());
        assert!(parse(&["--theme", "blue"]).is_err());
        assert!(parse(&["--width", "10"]).is_err());
        assert!(parse(&["--height"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
    }

    #[test]
    fn a_settings_demo_is_a_screenshot_of_the_shell() {
        assert!(parse(&["--settings-demo", "general"]).is_err());
        assert!(parse(&["screenshot", "x.png", "--settings-demo", "nope"]).is_err());
        assert!(parse(&[
            "screenshot",
            "x.png",
            "--settings-demo",
            "health",
            "--view",
            "rail"
        ])
        .is_err());
        for (v, want, scroll) in [
            ("general", SettingsSection::General, None),
            (
                "providers",
                SettingsSection::General,
                Some(SettingsScroll::Providers),
            ),
            (
                "daemon",
                SettingsSection::General,
                Some(SettingsScroll::Daemon),
            ),
            ("health", SettingsSection::Health, None),
            ("deps", SettingsSection::Deps, None),
        ] {
            let o = parse(&["screenshot", "x.png", "--settings-demo", v]).unwrap();
            assert_eq!(o.settings_demo, Some(want), "{v}");
            assert_eq!(o.settings_scroll, scroll, "{v}");
            assert!(!o.persists());
        }
    }

    #[test]
    fn a_dialog_demo_is_a_screenshot() {
        assert!(parse(&["--dialog-demo", "quit"]).is_err());
        assert!(parse(&["screenshot", "x.png", "--dialog-demo", "nope"]).is_err());
        for (v, want) in [
            ("confirm", DialogDemo::Confirm),
            ("confirm-focused", DialogDemo::ConfirmFocused),
            ("restart", DialogDemo::Restart),
            ("quit", DialogDemo::Quit),
            ("create-worktree", DialogDemo::CreateWorktree),
            ("add-project", DialogDemo::AddProject),
            ("picker", DialogDemo::Picker),
            ("task-new", DialogDemo::TaskNew),
            ("task-edit", DialogDemo::TaskEdit),
            ("deps-upgrade", DialogDemo::DepsUpgrade),
            ("agent-update", DialogDemo::AgentUpdate),
        ] {
            let o = parse(&["screenshot", "x.png", "--dialog-demo", v]).unwrap();
            assert_eq!(o.dialog_demo, Some(want), "{v}");
            assert!(!o.persists());
        }
    }

    #[test]
    fn the_updater_flags_are_read() {
        let o = parse(&[]).unwrap();
        assert_eq!(
            (o.updater, &o.update_url, o.update_dry_run),
            (None, &None, false)
        );
        let o = parse(&[
            "--updater",
            "release",
            "--update-url",
            "http://127.0.0.1:9/latest.json",
            "--update-dry-run",
        ])
        .unwrap();
        assert_eq!(o.updater, Some(UpdaterChoice::Release));
        assert_eq!(
            o.update_url.as_deref(),
            Some("http://127.0.0.1:9/latest.json")
        );
        assert!(o.update_dry_run);
        assert_eq!(
            parse(&["--updater", "off"]).unwrap().updater,
            Some(UpdaterChoice::Off)
        );
        assert_eq!(
            parse(&["--updater", "mock"]).unwrap().updater,
            Some(UpdaterChoice::Mock)
        );
        assert!(parse(&["--updater", "github"]).is_err());
        // The harness's demo saves nothing, whatever its updater.
        assert!(!parse(&["--updater", "release"]).unwrap().persists());
    }

    #[test]
    fn the_session_smoke_runs_only_on_a_named_home_with_its_server() {
        let base = ["session-smoke", "--home", "D:/scratch/th"];
        let o = parse(&base).unwrap();
        assert!(o.session_smoke() && o.measures() && !o.persists());
        assert_eq!(o.run, Run::SessionSmoke);
        assert_eq!(o.terminals, TerminalsChoice::Managed);
        assert_eq!(o.home.home_root, Some(PathBuf::from("D:/scratch/th")));
        assert_eq!(o.smoke_lane, None);
        let with = |extra: &[&str]| {
            let mut v: Vec<&str> = base.to_vec();
            v.extend_from_slice(extra);
            parse(&v)
        };
        let o = with(&["--perf-out", "s.json"]).unwrap();
        assert_eq!(o.perf_out, Some(PathBuf::from("s.json")));
        // Refused: no home to run on, or flags it doesn't take.
        for bad in [
            &["session-smoke"][..],
            &["session-smoke", "--data-dir", "D:/scratch/data"],
            &[
                "session-smoke",
                "--home",
                "D:/th",
                "--terminals",
                "isolated-patched",
            ],
            &["session-smoke", "--home", "D:/th", "--view", "board"],
            &["session-smoke", "--home", "D:/th", "--diff", "alpha"],
            &["session-smoke", "--home", "D:/th", "--updater", "release"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        // A smoke may pick its lane, as group/lane split on its last `/`.
        let o = with(&["--lane", "group/proj/alpha"]).unwrap();
        assert_eq!(o.smoke_lane, Some(("group/proj".into(), "alpha".into())));
        assert!(parse(&["--lane", "proj/alpha"]).is_err());
        // The removed scratch terminals still say what replaced them.
        for run in [&["smoke"][..], &["perf", "typing"]] {
            let mut a = run.to_vec();
            a.extend(["--terminals", "scratch"]);
            assert!(
                parse(&a).unwrap_err().contains("isolated-patched"),
                "{run:?}"
            );
        }
    }

    /// A run on a home (the session smoke, a screenshot of a home) that an uninstalled
    /// harness is given no home for is refused, never pointed at the user's own.
    #[test]
    fn a_harness_run_over_a_home_without_a_home_is_refused() {
        let e = parse(&["session-smoke", "--lane", "proj/main"]).unwrap_err();
        assert!(e.contains("--home"), "{e}");
        let env = ProcessEnv::default();
        let smoke = Options {
            run: Run::SessionSmoke,
            terminals: TerminalsChoice::Managed,
            ..Options::default()
        };
        assert!(smoke.takes_home());
        assert!(matches!(
            run_settings(&smoke, false, &env),
            Err(RunError::NeedsHome { .. })
        ));
        // Given its home, each runs there, never on the user's own.
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("home");
        let home = root.to_str().unwrap();
        for a in [
            &["session-smoke", "--home", home][..],
            &["screenshot", "a.png", "--home", home],
        ] {
            let s = run_settings(&parse(a).unwrap(), false, &env).unwrap();
            let homes = s.homes.unwrap_or_else(|| panic!("{a:?}: no home"));
            assert!(homes.data_dir.starts_with(&root), "{a:?}");
            assert!(
                !homes.first_run_import && !homes.defer_attention && !homes.cli_notice,
                "{a:?}"
            );
            assert_eq!(homes.managed_cli_base, None, "{a:?}");
        }
    }

    /// The demo (with or without its command name) is the Demo world: no homes, and
    /// nothing saved.
    #[test]
    fn a_demo_run_resolves_demo_settings_and_persists_nothing() {
        let env = ProcessEnv::default();
        for a in [
            &[][..],
            &["demo"],
            &["demo", "--scenario", "large", "--hints"],
        ] {
            let o = parse(a).unwrap();
            assert_eq!(o.run, Run::Demo, "{a:?}");
            assert!(!o.takes_home(), "{a:?}");
            assert!(run_settings(&o, false, &env).unwrap().homes.is_none());
            assert!(run_settings(&o, true, &env).unwrap().homes.is_none());
            assert_eq!(o.config().persist, Persist::None, "{a:?}");
            assert!(!o.persists(), "{a:?}");
        }
        // The perf runs, the smoke and a screenshot without --home have none either.
        for a in [&["perf", "drag"][..], &["smoke"], &["screenshot", "a.png"]] {
            let o = parse(a).unwrap();
            assert!(
                run_settings(&o, true, &env).unwrap().homes.is_none(),
                "{a:?}"
            );
            assert!(!o.persists(), "{a:?}");
        }
    }

    /// `demo` takes every flag the old plain mock run (the app with no command) took, to
    /// the same options.
    #[test]
    fn the_harness_demo_run_matches_the_old_plain_mock_run_flags() {
        let lines: [&[&str]; 6] = [
            &[],
            &[
                "--scenario",
                "large",
                "--theme",
                "light",
                "--reduced-motion",
            ],
            &[
                "--view",
                "rail",
                "--tick-ms",
                "0",
                "--expanded",
                "a,b",
                "--hints",
            ],
            &["--view", "board", "--width", "900", "--height", "700"],
            &[
                "--diff",
                "alpha",
                "--terminal-theme",
                "dark",
                "--font-size",
                "14",
            ],
            &[
                "--terminals",
                "isolated-patched",
                "--herdr-patched-bin",
                "D:/x/h.exe",
                "--updater",
                "mock",
            ],
        ];
        for line in lines {
            let plain = parse(line).unwrap_or_else(|e| panic!("{line:?}: {e}"));
            let mut a = vec!["demo"];
            a.extend_from_slice(line);
            let demo = parse(&a).unwrap_or_else(|e| panic!("{a:?}: {e}"));
            assert_eq!(demo, plain, "{line:?}");
            assert_eq!(demo.run, Run::Demo);
        }
        let o = parse(&["demo", "--terminals", "isolated-patched"]).unwrap();
        assert_eq!(o.terminals, TerminalsChoice::IsolatedPatched);
    }

    /// Without the screenshot feature `screenshot` still parses, and `main` refuses it.
    #[test]
    fn a_harness_built_without_the_screenshot_feature_refuses_screenshot() {
        let o = parse(&["screenshot", "a.png"]).unwrap();
        let want = (!cfg!(feature = "screenshot")).then_some(("screenshot", "screenshot"));
        assert_eq!(o.missing_feature(), want);
        assert_eq!(parse(&["demo"]).unwrap().missing_feature(), None);
    }

    /// Without the perf feature `perf`, `smoke` and `session-smoke` still parse, and `main`
    /// refuses them.
    #[test]
    fn a_harness_built_without_the_perf_feature_refuses_perf_and_smoke() {
        let perf = cfg!(feature = "perf");
        for (a, command) in [
            (&["perf", "drag"][..], "perf"),
            (&["perf", "typing"], "perf"),
            (&["smoke"], "smoke"),
            (&["session-smoke", "--home", "D:/th"], "session-smoke"),
        ] {
            let o = parse(a).unwrap();
            let want = (!perf).then_some((command, "perf"));
            assert_eq!(o.missing_feature(), want, "{a:?}");
        }
    }

    #[test]
    fn pane_agent_requires_isolated_terminals() {
        let o = parse(&["perf", "typing"]).unwrap();
        assert_eq!(o.pane_agent, PaneAgent::Shell);
        let o = parse(&[
            "perf",
            "typing",
            "--terminals",
            "isolated-patched",
            "--pane-agent",
            "fake-redraw",
        ])
        .unwrap();
        assert_eq!(o.pane_agent, PaneAgent::FakeRedraw);
        // `shell` is the default and goes anywhere.
        assert!(parse(&["perf", "typing", "--pane-agent", "shell"]).is_ok());
        for a in [
            &["perf", "typing", "--pane-agent", "fake-redraw"][..],
            &[
                "perf",
                "typing",
                "--terminals",
                "mock",
                "--pane-agent",
                "fake-redraw",
            ],
        ] {
            let e = parse(a).unwrap_err();
            assert!(e.contains("--terminals isolated-patched"), "{e}");
        }
        assert!(parse(&["perf", "typing", "--pane-agent", "codex"]).is_err());
        // Only on the typing run.
        assert!(parse(&["smoke", "--pane-agent", "shell"]).is_err());
    }

    #[test]
    fn load_label_validation() {
        for good in ["cpu:16", "churn:100", "mem:1.5", "io", "mixed", "a_b-c.d"] {
            assert_eq!(load_label(good).as_deref(), Ok(good), "{good}");
        }
        assert!(load_label(&"a".repeat(MAX_LOAD_LABEL)).is_ok());
        for bad in [
            "",
            "CPU:16",
            "cpu 16",
            "cpu/16",
            "mém",
            &"a".repeat(MAX_LOAD_LABEL + 1),
        ] {
            assert!(load_label(bad).is_err(), "{bad:?}");
        }
        let o = parse(&["perf", "typing", "--load-label", "cpu:16"]).unwrap();
        assert_eq!(o.load_label.as_deref(), Some("cpu:16"));
        assert_eq!(parse(&["perf", "typing"]).unwrap().load_label, None);
        assert!(parse(&["perf", "typing", "--load-label", "Bad"]).is_err());
        assert!(parse(&["perf", "live", "--load-label", "io"]).is_err());
    }

    #[test]
    fn cli_load_panes_accepts_mock() {
        let o = parse(&["perf", "typing", "--terminals", "mock", "--load-panes", "1"]).unwrap();
        assert_eq!((o.terminals, o.load_panes), (TerminalsChoice::Mock, 1));
        // The mock is the default terminals.
        assert_eq!(
            parse(&["perf", "typing", "--load-panes", "3"])
                .unwrap()
                .load_panes,
            3
        );
        let o = parse(&["perf", "resize", "--load-panes", "2"]).unwrap();
        assert_eq!(o.load_panes, 2);
        assert!(parse(&["perf", "typing", "--load-panes", "4"]).is_err());
        assert!(parse(&["perf", "resize", "--load-panes", "4"]).is_err());
        // Still not on a plain run or the smoke.
        assert!(parse(&["--load-panes", "1"]).is_err());
        assert!(parse(&["smoke", "--load-panes", "1"]).is_err());
    }

    #[test]
    fn cli_screen_flags_and_pointer_rule() {
        let o = parse(&["perf", "typing"]).unwrap();
        assert_eq!(
            (o.screen, o.pointer_over_pane),
            (ScreenChoice::Normal, false)
        );
        let o = parse(&["perf", "typing", "--screen", "dense"]).unwrap();
        assert_eq!(o.screen, ScreenChoice::Dense);
        let o = parse(&[
            "perf",
            "typing",
            "--screen",
            "dense-stream",
            "--pointer-over-pane",
        ])
        .unwrap();
        assert_eq!(
            (o.screen, o.pointer_over_pane),
            (ScreenChoice::DenseStream, true)
        );
        assert!(parse(&["perf", "typing", "--screen", "dense", "--pointer-over-pane"]).is_ok());
        // The pointer needs a dense screen to rest on.
        let e = parse(&["perf", "typing", "--pointer-over-pane"]).unwrap_err();
        assert!(
            e.contains("--pointer-over-pane needs --screen dense"),
            "{e}"
        );
        let e = parse(&[
            "perf",
            "typing",
            "--screen",
            "normal",
            "--pointer-over-pane",
        ])
        .unwrap_err();
        assert!(e.contains("--screen dense"), "{e}");
        // The dense screens are the mock's.
        assert!(parse(&[
            "perf",
            "typing",
            "--terminals",
            "isolated-patched",
            "--screen",
            "dense"
        ])
        .is_err());
        assert!(parse(&["perf", "typing", "--screen", "sparse"]).is_err());
        assert!(parse(&["smoke", "--screen", "dense"]).is_err());
    }

    #[test]
    fn cli_measure_variants_and_refusals() {
        let o = parse(&["perf", "switch", "--mode", "warm"]).unwrap();
        assert!(o.measuring(Measure::Switch));
        assert_eq!(o.switch_mode, Some(SwitchMode::Warm));
        assert_eq!(
            (o.switches, o.view()),
            (DEFAULT_SWITCHES, ViewChoice::Focus)
        );
        let o = parse(&["perf", "switch", "--mode", "cold", "--switches", "8"]).unwrap();
        assert_eq!((o.switch_mode, o.switches), (Some(SwitchMode::Cold), 8));
        // The mode is required; the switches are bounded.
        assert!(parse(&["perf", "switch"]).is_err());
        assert!(parse(&["perf", "switch", "--mode", "hot"]).is_err());
        assert!(parse(&["perf", "switch", "--mode", "warm", "--switches", "0"]).is_err());
        assert!(parse(&["perf", "switch", "--mode", "warm", "--switches", "201"]).is_err());
        let o = parse(&["perf", "rail-scroll"]).unwrap();
        assert!(o.measuring(Measure::RailScroll));
        assert_eq!(o.view(), ViewChoice::Rail);
        let o = parse(&["perf", "resize"]).unwrap();
        assert!(o.measuring(Measure::Resize));
        assert_eq!((o.steps, o.view()), (DEFAULT_STEPS, ViewChoice::Focus));
        assert_eq!(parse(&["perf", "resize", "--steps", "5"]).unwrap().steps, 5);
        assert!(parse(&["perf", "resize", "--steps", "0"]).is_err());
        // The focus-only runs refuse another view; the rail scroll refuses all but the rail.
        for bad in [
            &["perf", "switch", "--mode", "warm", "--view", "rail"][..],
            &["perf", "switch", "--mode", "warm", "--view", "grid"],
            &["perf", "resize", "--view", "rail"],
            &["perf", "resize", "--view", "board"],
            &["perf", "rail-scroll", "--view", "focus"],
            &["perf", "rail-scroll", "--view", "grid"],
            &["perf", "rail-scroll", "--view", "board"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["perf", "rail-scroll", "--view", "rail"]).is_ok());
        // They, and the live run, run on the mock terminals only.
        for bad in [
            &[
                "perf",
                "switch",
                "--mode",
                "warm",
                "--terminals",
                "isolated-patched",
            ][..],
            &["perf", "resize", "--terminals", "isolated-patched"],
            &["perf", "live", "--terminals", "isolated-patched"],
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains("mock terminals"), "{bad:?}: {e}");
        }
        assert!(parse(&["perf", "rail-scroll", "--terminals", "mock"]).is_err());
        // The soak's flood: the focus view only, bounded, with its sample interval.
        let o = parse(&[
            "perf",
            "live",
            "--view",
            "focus",
            "--flood-panes",
            "1",
            "--sample-secs",
            "5",
        ])
        .unwrap();
        assert_eq!((o.flood_panes, o.sample_secs), (1, 5));
        assert_eq!(
            parse(&["perf", "live"]).unwrap().sample_secs,
            DEFAULT_SAMPLE_SECS
        );
        assert!(parse(&["perf", "live", "--flood-panes", "1"]).is_err());
        assert!(parse(&["perf", "live", "--view", "focus", "--flood-panes", "4"]).is_err());
        assert!(parse(&["perf", "live", "--sample-secs", "0"]).is_err());
        assert!(parse(&["perf", "live", "--sample-secs", "61"]).is_err());
    }

    /// Every flag the perf runner (`tools/keitora-perf/src/suites.rs`) forwards is one the
    /// harness takes, on the commands it forwards it to.
    #[test]
    fn the_perf_runner_flags_are_all_accepted() {
        let lines: [(&str, &[&str]); 24] = [
            (
                "--launches",
                &[
                    "perf",
                    "session-start",
                    "--home",
                    "D:/th",
                    "--launches",
                    "5",
                ],
            ),
            (
                "--phase",
                &["perf", "resume", "--home", "D:/th", "--phase", "seed"],
            ),
            (
                "--sessions",
                &[
                    "perf",
                    "resume",
                    "--home",
                    "D:/th",
                    "--phase",
                    "boot",
                    "--sessions",
                    "12",
                ],
            ),
            (
                "--home",
                &["perf", "live", "--view", "rail", "--home", "D:/th"],
            ),
            (
                "--all-surfaces",
                &["perf", "startup", "--view", "focus", "--all-surfaces"],
            ),
            ("--expanded", &["perf", "live", "--expanded", "a,b"]),
            ("--keys", &["perf", "typing", "--keys", "500"]),
            ("--reduced-motion", &["perf", "live", "--reduced-motion"]),
            ("--scenario", &["perf", "board", "--scenario", "large"]),
            ("--seconds", &["perf", "live", "--seconds", "10"]),
            ("--tick-ms", &["perf", "live", "--tick-ms", "250"]),
            ("--view", &["perf", "startup", "--view", "rail"]),
            ("--terminals", &["perf", "typing", "--terminals", "mock"]),
            (
                "--herdr-patched-bin",
                &[
                    "perf",
                    "typing",
                    "--terminals",
                    "isolated-patched",
                    "--herdr-patched-bin",
                    "D:/x/h.exe",
                ],
            ),
            ("--perf-out", &["smoke", "--perf-out", "report.json"]),
            ("--load-panes", &["perf", "typing", "--load-panes", "3"]),
            ("--screen", &["perf", "typing", "--screen", "dense"]),
            (
                "--pointer-over-pane",
                &[
                    "perf",
                    "typing",
                    "--screen",
                    "dense-stream",
                    "--pointer-over-pane",
                ],
            ),
            ("--mode", &["perf", "switch", "--mode", "cold"]),
            (
                "--switches",
                &["perf", "switch", "--mode", "warm", "--switches", "40"],
            ),
            ("--steps", &["perf", "resize", "--steps", "30"]),
            (
                "--flood-panes",
                &["perf", "live", "--view", "focus", "--flood-panes", "1"],
            ),
            ("--sample-secs", &["perf", "live", "--sample-secs", "15"]),
            ("--font-size", &["perf", "typing", "--font-size", "8"]),
        ];
        for (flag, line) in lines {
            assert!(line.contains(&flag), "{flag}");
            let o = parse(line).unwrap_or_else(|e| panic!("{flag}: {e}"));
            assert!(o.measures(), "{flag}");
        }
    }
}
