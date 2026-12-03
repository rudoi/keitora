//! What a run of the app is given beside its Run settings: the window's sizes, the views
//! and updaters it can pick, and the flags both command lines take: the Run settings'
//! ([`RunFlags`]) and the app's own ([`AppFlags`]).

use std::path::PathBuf;

use clap::builder::{PossibleValuesParser, TypedValueParser};
use keitora_core::run::{AgentDiscovery, PaneEnv};
use keitora_terminal::font_size::{TERM_FONT_MAX, TERM_FONT_MIN};
use keitora_terminal::themes::{ThemeKey, THEMES};

pub use crate::present::PresentMode;
pub use crate::theme::mode::{ThemeMode, THEME_MODES};

/// The rail's width (`--rail-width`).
pub const RAIL_WIDTH: f32 = 304.0;
pub const DEFAULT_HEIGHT: f32 = 900.0;
/// The focus view's window by default.
pub const FOCUS_WIDTH: f32 = 1280.0;
pub const FOCUS_HEIGHT: f32 = 800.0;
/// The Demo world's tick period by default: the activity poll's.
pub const DEFAULT_TICK_MS: u64 = 2_500;

/// What the window shows (`--view`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewChoice {
    /// The TopBar, the rail and the selected lane's terminal.
    Focus,
    /// The focus view's window, opened on the board.
    Board,
    /// The focus view's window, opened on the grid of the active project's panes.
    Grid,
    /// The rail alone (its screenshots and the perf runs).
    Rail,
}

/// The app's self-updater (`--updater`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdaterChoice {
    /// The mock backend's simulation.
    Mock,
    /// The release channel.
    Release,
    /// No updates.
    Off,
}

/// `--agents`: `machine`, or the folder that holds the agent CLIs.
fn agents(v: &str) -> Result<AgentDiscovery, String> {
    match v {
        "" => Err("takes machine or a folder".into()),
        "machine" => Ok(AgentDiscovery::Machine),
        dir => Ok(AgentDiscovery::Only(PathBuf::from(dir))),
    }
}

/// `--pane-env`: `stock` or `process`.
fn pane_env(v: &str) -> Result<PaneEnv, String> {
    PaneEnv::parse(v).ok_or_else(|| "takes stock or process".into())
}

/// The Run settings' flags, taken by every command.
#[derive(clap::Args, Debug, Default)]
pub struct RunFlags {
    /// Every path of this run under DIR: DIR/{home,config,data,user,bin,herdr}.
    #[arg(long, global = true, value_name = "DIR")]
    pub home: Option<PathBuf>,
    /// Keitora's home (status.db, the hook log).
    #[arg(long, global = true, value_name = "DIR")]
    pub keitora_home: Option<PathBuf>,
    /// The config home the registry lives under.
    #[arg(long, global = true, value_name = "DIR")]
    pub config_home: Option<PathBuf>,
    /// The app's data folder.
    #[arg(long, global = true, value_name = "DIR")]
    pub data_dir: Option<PathBuf>,
    /// The user's profile folder (the agent CLIs' folders follow it).
    #[arg(long, global = true, value_name = "DIR")]
    pub user_home: Option<PathBuf>,
    /// The terminal server's home.
    #[arg(long, global = true, value_name = "DIR")]
    pub herdr_home: Option<PathBuf>,
    /// The keitora-herdr build the app's terminal server runs.
    #[arg(long, global = true, value_name = "EXE")]
    pub herdr_bin: Option<PathBuf>,
    /// Where the agent CLIs are found: `machine`, or a folder that holds them.
    #[arg(long, global = true, value_name = "machine|DIR", value_parser = agents)]
    pub agents: Option<AgentDiscovery>,
    /// Where a pane's environment comes from.
    #[arg(long, global = true, value_name = "stock|process", value_parser = pane_env)]
    pub pane_env: Option<PaneEnv>,
}

impl RunFlags {
    /// The Run settings' arguments these flags name (the rest default).
    pub fn into_run_args(self) -> keitora_core::run::RunArgs {
        keitora_core::run::RunArgs {
            home_root: self.home,
            keitora_home: self.keitora_home,
            config_home: self.config_home,
            data_dir: self.data_dir,
            user_home: self.user_home,
            herdr_home: self.herdr_home,
            herdr_bin: self.herdr_bin,
            agents: self.agents,
            pane_env: self.pane_env,
            ..keitora_core::run::RunArgs::default()
        }
    }
}

/// A number from `lo` to `hi`, as a flag's value parser (clap names the flag and value).
pub fn ranged<T>(lo: T, hi: T) -> impl Fn(&str) -> Result<T, String> + Clone + Send + Sync + 'static
where
    T: std::str::FromStr + PartialOrd + std::fmt::Display + Copy + Send + Sync + 'static,
{
    move |v| match v.parse::<T>() {
        Ok(n) if n >= lo && n <= hi => Ok(n),
        _ => Err(format!("wants {lo} to {hi}")),
    }
}

/// `--theme`: a theme mode.
pub fn theme_mode() -> impl TypedValueParser<Value = ThemeMode> {
    PossibleValuesParser::new(THEME_MODES.map(ThemeMode::as_str))
        .map(|v| ThemeMode::parse(&v).expect("a listed theme mode parses"))
}

/// The app's own flags: its view, look, terminals' look and updater.
#[derive(clap::Args, Debug, Default)]
pub struct AppFlags {
    /// The view.
    #[arg(long)]
    pub view: Option<ViewChoice>,
    /// Open this worktree's diff view at start.
    #[arg(long)]
    pub diff: Option<String>,
    /// The app's theme mode for this run (never saved).
    #[arg(long, value_parser = theme_mode())]
    pub theme: Option<ThemeMode>,
    /// Turn the pulses off.
    #[arg(long)]
    pub reduced_motion: bool,
    /// A terminal palette (default: the app theme's).
    #[arg(long, value_parser = PossibleValuesParser::new(THEMES.iter().map(|t| t.key)), ignore_case = true)]
    pub terminal_theme: Option<String>,
    /// The terminal font size.
    #[arg(long, value_parser = ranged(TERM_FONT_MIN, TERM_FONT_MAX))]
    pub font_size: Option<f32>,
    /// When a pane's new output is drawn.
    #[arg(long)]
    pub present: Option<PresentMode>,
    /// The self-updater.
    #[arg(long)]
    pub updater: Option<UpdaterChoice>,
    /// Read the release manifest here.
    #[arg(long)]
    pub update_url: Option<String>,
    /// Print the install command instead of running it.
    #[arg(long)]
    pub update_dry_run: bool,
}

impl AppFlags {
    /// The app's run with these flags: the focus view unless asked, the state kept.
    pub fn config(self) -> AppConfig {
        AppConfig {
            view: self.view.unwrap_or(ViewChoice::Focus),
            diff: self.diff,
            theme: self.theme,
            reduced_motion: self.reduced_motion,
            terminal_theme: self.terminal_theme,
            font_size: self.font_size,
            present: self.present.unwrap_or_default(),
            updater: self.updater,
            update_url: self.update_url,
            update_dry_run: self.update_dry_run,
            ..AppConfig::default()
        }
    }
}

/// How the app runs: its view, look, terminals' look and updater, the Demo world's scenario
/// (a run with no homes shows it), the window and whether the run keeps state. Each bin builds
/// one from its own command line.
#[derive(Clone, Debug, PartialEq)]
pub struct AppConfig {
    /// What the window shows.
    pub view: ViewChoice,
    /// Open this worktree's diff view in the active project at start (`--diff`).
    pub diff: Option<String>,
    /// `--theme`: the mode for this run, never saved; `None` starts in the stored one (a run
    /// that keeps state) or Dark.
    pub theme: Option<ThemeMode>,
    /// Turn the pulses off (also `KEITORA_REDUCED_MOTION` or the system setting).
    pub reduced_motion: bool,
    /// A terminal palette key; `None` follows the app theme.
    pub terminal_theme: Option<String>,
    /// The terminal font size; `None` is the stored one.
    pub font_size: Option<f32>,
    /// When a shown pane's new output is drawn.
    pub present: PresentMode,
    /// The self-updater; `None` picks by the run (`updates::pick`).
    pub updater: Option<UpdaterChoice>,
    /// Read the release manifest here instead of the channel's.
    pub update_url: Option<String>,
    /// Print the install command instead of running it.
    pub update_dry_run: bool,
    /// The Demo world's scenario, for a run with no homes.
    pub scenario: String,
    pub window: WindowPlan,
    pub persist: Persist,
}

/// The window and the rail's start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowPlan {
    /// The window's size; `None` is the view's default.
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Open exactly these groups (registry keys; empty for none) instead of the stored ones.
    pub expanded: Option<Vec<String>>,
    /// Show the Ctrl-held lane numbers from the start.
    pub hints: bool,
    /// The Demo world's tick period; 0 for no ticks.
    pub tick_ms: u64,
}

/// Whether the run keeps state (the state file, the single-instance lock, the saved
/// placement).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Persist {
    /// The app's own run: it keeps state unless a flag seeds what it would read.
    #[default]
    Normal,
    /// Nothing is read or written (the harness's runs).
    None,
}

impl Default for AppConfig {
    fn default() -> Self {
        AppConfig {
            view: ViewChoice::Focus,
            diff: None,
            theme: None,
            reduced_motion: false,
            terminal_theme: None,
            font_size: None,
            present: PresentMode::default(),
            updater: None,
            update_url: None,
            update_dry_run: false,
            scenario: "normal".into(),
            window: WindowPlan {
                tick_ms: DEFAULT_TICK_MS,
                ..WindowPlan::default()
            },
            persist: Persist::Normal,
        }
    }
}

impl AppConfig {
    /// The window's logical size.
    pub fn size(&self) -> (f32, f32) {
        let (w, h) = match self.view {
            ViewChoice::Focus | ViewChoice::Board | ViewChoice::Grid => (FOCUS_WIDTH, FOCUS_HEIGHT),
            ViewChoice::Rail => (RAIL_WIDTH, DEFAULT_HEIGHT),
        };
        (
            self.window.width.unwrap_or(w),
            self.window.height.unwrap_or(h),
        )
    }

    /// The terminal palette: as asked, else the one matching the app's look `key`.
    pub fn terminal_theme_key(&self, key: ThemeKey) -> &str {
        match &self.terminal_theme {
            Some(k) => k,
            None => key.terminal_key(),
        }
    }

    /// Whether this run reads and writes the state file: only the app's own run, and not when
    /// a seeded expansion, hint state or font size would overwrite (or depend on) what a
    /// real run stored.
    pub fn persists(&self) -> bool {
        self.persist == Persist::Normal
            && self.window.expanded.is_none()
            && !self.window.hints
            && self.font_size.is_none()
    }
}
