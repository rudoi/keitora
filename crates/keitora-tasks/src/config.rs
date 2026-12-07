//! Locating and loading the Keitora configuration.
//!
//! Two-tier TOML system:
//! - A per-user **registry** (`UserConfig`) at [`PathRoots::registry_path`]
//!   listing the known projects and the active one.
//! - A per-project **`ProjectConfig`** — a `keitora.toml` at the project root — that
//!   holds the `[project]` metadata and the `[tasks]` settings (shared DB path,
//!   worktrees, archive windows).
//!
//! [`resolve`] (the CLI's: `$KEITORA_PROJECT`, the registry, then the working directory)
//! and [`effective_config`] (the app's, per registry entry) locate a `ProjectConfig`, its
//! `~` paths under the [`PathRoots`] the run passes. A back-compat [`Config`] shim
//! preserves the old public surface so existing consumers keep compiling.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::model::{ResolvedWorktree, WorktreeStatus};
use crate::roots::PathRoots;
use crate::spawn::git_command;
#[cfg(test)]
use crate::spawn::CommandNoWindow;

/// `s` with a leading `~` expanded under `roots` ([`PathRoots::expand_tilde`]); with no
/// roots a `~` path is left as written (a relative path the caller joins to its root).
fn expand_with(roots: Option<&PathRoots>, s: &str) -> PathBuf {
    match roots {
        Some(roots) => roots.expand_tilde(s),
        None => PathBuf::from(s),
    }
}

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

pub(crate) fn default_archive_days() -> i64 {
    30
}
pub(crate) fn default_log_retention_days() -> i64 {
    90
}
fn default_backend() -> String {
    "sqlite".to_string()
}
pub(crate) fn default_worktrees_dir() -> String {
    "../keitora-worktrees".to_string()
}

// ---------------------------------------------------------------------------
// CliKind — which coding CLI drives a session
// ---------------------------------------------------------------------------

/// Which coding CLI a session runs. The single switch that selects binary
/// discovery, launch argv, autonomy flag, dispatch ritual, transfer strategy,
/// liveness source, and the rail glyph — everything currently hardcoded to
/// "claude" routes through it.
///
/// Serializes/deserializes as the bare TOML strings `"claude"` / `"codex"` /
/// `"antigravity"` (e.g.
/// `cli = "codex"` on a worktree table, `default_cli = "codex"` on `UserConfig`).
/// Mirrors [`crate::model::WorktreeStatus`]'s `rename_all = "snake_case"`
/// convention, extended to `Deserialize` since — unlike `WorktreeStatus` — this
/// type must round-trip through TOML.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CliKind {
    #[default]
    Claude,
    Codex,
    Antigravity,
}

/// Number of providers; the length of [`CliKind::ALL`].
pub const CLI_COUNT: usize = 3;

/// Static facts about one provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderSpec {
    pub cli: CliKind,
    /// Display name: "Claude" / "Codex" / "Antigravity".
    pub title: &'static str,
    /// Config/serde name: "claude" / "codex" / "antigravity". Names the TOML
    /// provider table, the `[dispatch] <key>_steps` key and the stored cli value.
    pub config_key: &'static str,
    /// Executable name: "claude" / "codex" / "agy".
    pub binary: &'static str,
    /// herdr `agent start --kind` value: "claude" / "codex" / "agy".
    pub herdr_kind: &'static str,
    /// herdr `integration install` target: "claude" / "codex" / "antigravity-cli".
    pub herdr_integration: &'static str,
    /// Agent names herdr may report in `agent_session.agent`.
    pub herdr_agent_names: &'static [&'static str],
    /// herdr's integration for it is installed only once the provider is found on
    /// this machine, so switching a worktree to it runs the install again (a
    /// provider installed after start-up is integrated without a restart).
    pub integration_on_switch: bool,
}

/// Indexed by `CliKind` discriminant (declaration order).
static SPECS: [ProviderSpec; CLI_COUNT] = [
    ProviderSpec {
        cli: CliKind::Claude,
        title: "Claude",
        config_key: "claude",
        binary: "claude",
        herdr_kind: "claude",
        herdr_integration: "claude",
        herdr_agent_names: &["claude"],
        integration_on_switch: false,
    },
    ProviderSpec {
        cli: CliKind::Codex,
        title: "Codex",
        config_key: "codex",
        binary: "codex",
        herdr_kind: "codex",
        herdr_integration: "codex",
        herdr_agent_names: &["codex"],
        integration_on_switch: false,
    },
    ProviderSpec {
        cli: CliKind::Antigravity,
        title: "Antigravity",
        config_key: "antigravity",
        binary: "agy",
        herdr_kind: "agy",
        herdr_integration: "antigravity-cli",
        herdr_agent_names: &["antigravity_cli", "antigravity-cli", "agy"],
        integration_on_switch: true,
    },
];

impl CliKind {
    /// Display order, used everywhere providers are listed.
    pub const ALL: [CliKind; CLI_COUNT] = [CliKind::Claude, CliKind::Codex, CliKind::Antigravity];

    pub fn spec(self) -> &'static ProviderSpec {
        &SPECS[self as usize]
    }

    /// Parse a provider from its config key (`"claude"`, `"codex"`, `"antigravity"`)
    /// or its executable name (`"agy"`). Case-sensitive, matching the stored form.
    pub fn from_name(name: &str) -> Option<CliKind> {
        CliKind::ALL.into_iter().find(|c| {
            let spec = c.spec();
            spec.config_key == name || spec.binary == name
        })
    }

    /// The provider whose agent herdr reports as `agent` (any of its
    /// [`ProviderSpec::herdr_agent_names`]).
    pub fn from_herdr_agent(agent: &str) -> Option<CliKind> {
        CliKind::ALL
            .into_iter()
            .find(|c| c.spec().herdr_agent_names.contains(&agent))
    }
}

/// Session ids are embedded as bare shell arguments on every platform.
pub fn is_safe_session_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// ---------------------------------------------------------------------------
// ProviderConfig — the optional per-CLI `[claude]` / `[codex]` table
// ---------------------------------------------------------------------------

/// The optional per-CLI table (`[claude]` / `[codex]`): where to find the CLI
/// executable and whether to launch it in autonomy mode.
///
/// Resolved hierarchically by [`resolve_provider_path`] — a project `keitora.toml`
/// override wins over the per-user registry, which is populated by one-time
/// auto-discovery ([`discover_cli`]) on first GUI launch. Stored so a
/// LaunchServices-spawned app (whose inherited `PATH` is minimal) can still find
/// the CLI.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProviderConfig {
    /// Absolute path to the CLI executable. `None` until discovered or set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// When `Some(true)`, interactive sessions launch in autonomy mode (claude:
    /// `--dangerously-skip-permissions`; codex:
    /// `--dangerously-bypass-approvals-and-sandbox`). `None` means "not
    /// configured", so a project override is distinguishable from an explicit
    /// false; resolved project-over-user by [`resolve_autonomy`], mirroring `path`.
    /// `#[serde(alias = "skip_permissions")]` keeps the legacy `[claude]
    /// skip_permissions = true` key deserializing unchanged.
    #[serde(
        default,
        alias = "skip_permissions",
        skip_serializing_if = "Option::is_none"
    )]
    pub autonomy: Option<bool>,
}

impl ProviderConfig {
    /// True when nothing is configured, so the whole table can be omitted from the
    /// serialized TOML rather than written empty.
    pub fn is_empty(&self) -> bool {
        self.path.is_none() && self.autonomy.is_none()
    }
}

// ---------------------------------------------------------------------------
// CliConfig — the optional `[cli]` table
// ---------------------------------------------------------------------------

/// The optional `[cli]` table: an override path to the `keitora` CLI binary.
///
/// Used by the session-hook installer: when set (project `keitora.toml` wins over the
/// per-user registry, via [`resolve_keitora_path`]) it points hooks at a specific
/// `keitora` build — e.g. while working on keitora itself. When unset, the installer falls
/// back to a worktree's own build and then `keitora` on PATH ([`keitora_on_path`]). Mirrors
/// [`ProviderConfig`].
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CliConfig {
    /// Path to the `keitora` executable (absolute or `~`-prefixed). `None` = use PATH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl CliConfig {
    /// True when nothing is configured, so the whole `[cli]` table can be omitted
    /// from the serialized TOML rather than written empty.
    pub fn is_empty(&self) -> bool {
        self.path.is_none()
    }
}

// ---------------------------------------------------------------------------
// DispatchConfig — the optional `[dispatch]` table
// ---------------------------------------------------------------------------

/// The optional `[dispatch]` table: a project's new-task ritual.
///
/// `steps` are ordered lines typed into the target worktree's prompt window when
/// a task is dispatched, each submitted as its own line. Each line supports the
/// fixed placeholder set rendered by [`crate::dispatch::interpolate`]
/// (`{task_number}`, `{task_id}`, `{task_title}`, `{task_description}`,
/// `{branch}`, `{worktree}`). When empty, Keitora falls back to its built-in
/// single-line "please pick up task …" prompt.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DispatchConfig {
    /// Ordered prompt lines for a Claude session, each followed by a submit
    /// (Enter). Empty → built-in. `steps` is a deserialize-only alias of the
    /// legacy key name (old files keep loading); freshly written TOML always
    /// uses `claude_steps`.
    #[serde(default, alias = "steps")]
    pub claude_steps: Vec<String>,
    /// Same, for a Codex session.
    #[serde(default)]
    pub codex_steps: Vec<String>,
    /// Same, for an Antigravity session.
    #[serde(default)]
    pub antigravity_steps: Vec<String>,
}

impl DispatchConfig {
    /// True when no steps are configured for either CLI, so the whole `[dispatch]`
    /// table can be omitted from the serialized TOML rather than written empty.
    pub fn is_empty(&self) -> bool {
        self.claude_steps.is_empty()
            && self.codex_steps.is_empty()
            && self.antigravity_steps.is_empty()
    }

    /// The configured ritual steps for `cli`.
    pub fn steps_for(&self, cli: CliKind) -> &[String] {
        match cli {
            CliKind::Claude => &self.claude_steps,
            CliKind::Codex => &self.codex_steps,
            CliKind::Antigravity => &self.antigravity_steps,
        }
    }
}

/// A commented `[dispatch]` example appended to a freshly scaffolded `keitora.toml`
/// (only while no steps are configured) so the feature is discoverable without
/// changing behavior. Comments are ignored on load.
const DISPATCH_SCAFFOLD_HINT: &str = "\n\
    # Custom dispatch ritual: ordered lines typed into the target worktree's\n\
    # prompt window when a task is dispatched, each submitted as its own line.\n\
    # Uncomment and edit to override Keitora's built-in dispatch prompt.\n\
    # Placeholders: {task_number} {task_id} {task_title} {task_description} {branch} {worktree}\n\
    # [dispatch]\n\
    # steps = [\n\
    #   \"/clear\",\n\
    #   \"/park\",\n\
    #   \"/workflow pick up task #{task_number}: {task_title}\",\n\
    # ]\n";

// ---------------------------------------------------------------------------
// ResolveError
// ---------------------------------------------------------------------------

/// Errors returned by the resolution functions. Kept separate from the crate's
/// [`crate::Error`] so resolution can express its three distinct outcomes.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    /// No `keitora.toml` found and no usable registry entry.
    /// CLI path: hard error; GUI path: unreachable (the app resolves registry entries).
    #[error("no keitora.toml found — run `keitora init` to create one, or set $KEITORA_PROJECT")]
    NotFound,

    /// The user registry (`keitora.toml`) exists but lists no projects and has no
    /// active entry. GUI path: show the onboarding wizard. CLI path: surfaced as
    /// `NotFound`.
    #[error("no project registered — open Keitora and complete the onboarding wizard")]
    NeedsOnboarding,

    /// I/O or TOML parse failure.
    #[error("config error: {0}")]
    Io(String),
}

// ---------------------------------------------------------------------------
// UserConfig — the per-user project registry
// ---------------------------------------------------------------------------

/// The per-user registry of known projects, persisted at
/// [`PathRoots::registry_path`].
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserConfig {
    /// Name of the active project, if any. Omitted from TOML when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// Display order of registered projects (registry keys). Keys missing from
    /// this list sort alphabetically after it; see [`UserConfig::ordered_project_names`].
    /// Declared before any table so TOML emits it as a plain value. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_order: Vec<String>,
    /// User-level `claude` location (the default across projects). Discovered
    /// once and persisted. Omitted from TOML when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub claude: ProviderConfig,
    /// User-level `codex` location + autonomy default. Omitted from TOML
    /// when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub codex: ProviderConfig,
    /// User-level `antigravity` location + autonomy default. Omitted from TOML
    /// when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub antigravity: ProviderConfig,
    /// User-level default CLI: the fallback for a worktree whose entry has
    /// no explicit `cli`. `None` (unconfigured) resolves to `CliKind::Claude` via
    /// [`resolve_cli`]. Omitted from TOML when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cli: Option<CliKind>,
    /// User-level `keitora` CLI override (the default across projects). Omitted from
    /// TOML when empty.
    #[serde(default, skip_serializing_if = "CliConfig::is_empty")]
    pub cli: CliConfig,
    /// Per-machine herdr location and settings.
    /// Omitted from TOML when at its default.
    #[serde(default, skip_serializing_if = "PtyConfig::is_empty")]
    pub pty: PtyConfig,
    /// Update-check settings. Omitted from TOML when unset.
    #[serde(default, skip_serializing_if = "UpdatesConfig::is_empty")]
    pub updates: UpdatesConfig,
    /// Registered projects, keyed by name.
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectRef>,
}

/// The optional `[updates]` table in the user registry: how the app checks for
/// new releases.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct UpdatesConfig {
    /// Whether the app checks for updates by itself at startup and periodically.
    /// `None` (unset) means on; only an explicit `false` turns it off. Omitted
    /// from TOML when unset.
    ///
    /// Example (user config `keitora.toml`):
    /// ```toml
    /// [updates]
    /// auto_check = false
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_check: Option<bool>,
    /// How often, in hours, the agent CLIs (Claude Code, Codex) are checked for
    /// a newer release. Unset means 6; `0` means only at app start; any other
    /// value is clamped to `1..=168`. Read through [`Self::agent_check_hours`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_check_hours: Option<u32>,
    /// A Codex version the user chose to skip. A newer release shows the update
    /// banner again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_skip_codex: Option<String>,
    /// A Claude Code version the user chose to skip. Same rule as
    /// `agent_skip_codex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_skip_claude: Option<String>,
    /// An Antigravity version the user chose to skip. Same rule as
    /// `agent_skip_codex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_skip_antigravity: Option<String>,
}

impl UpdatesConfig {
    /// Default agent CLI check interval, in hours.
    pub const DEFAULT_AGENT_CHECK_HOURS: u32 = 6;
    /// Longest allowed agent CLI check interval (one week), in hours.
    pub const MAX_AGENT_CHECK_HOURS: u32 = 168;

    /// True when nothing is configured, so the whole `[updates]` table can be
    /// omitted from serialized TOML.
    pub fn is_empty(&self) -> bool {
        self.auto_check.is_none()
            && self.agent_check_hours.is_none()
            && self.agent_skip_codex.is_none()
            && self.agent_skip_claude.is_none()
            && self.agent_skip_antigravity.is_none()
    }

    /// The effective agent CLI check interval in hours: unset → 6, `0` stays
    /// `0` (check at app start only), anything else clamped to `1..=168`.
    pub fn agent_check_hours(&self) -> u32 {
        match self.agent_check_hours {
            None => Self::DEFAULT_AGENT_CHECK_HOURS,
            Some(0) => 0,
            Some(h) => h.clamp(1, Self::MAX_AGENT_CHECK_HOURS),
        }
    }

    /// Whether automatic update checks are enabled (unset → true).
    pub fn auto_check(&self) -> bool {
        self.auto_check.unwrap_or(true)
    }

    /// The version of `cli` the user chose to skip, if any.
    pub fn skipped(&self, cli: CliKind) -> Option<&str> {
        match cli {
            CliKind::Claude => self.agent_skip_claude.as_deref(),
            CliKind::Codex => self.agent_skip_codex.as_deref(),
            CliKind::Antigravity => self.agent_skip_antigravity.as_deref(),
        }
    }

    /// Mutable access to the skipped version of `cli`.
    pub fn skipped_mut(&mut self, cli: CliKind) -> &mut Option<String> {
        match cli {
            CliKind::Claude => &mut self.agent_skip_claude,
            CliKind::Codex => &mut self.agent_skip_codex,
            CliKind::Antigravity => &mut self.agent_skip_antigravity,
        }
    }
}

/// herdr-specific settings under `[pty.herdr]`. Omitted from serialized TOML when
/// default.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct HerdrPtyConfig {
    /// Automatic restart/resume after the herdr server dies.
    #[serde(default, skip_serializing_if = "RecoveryConfig::is_default")]
    pub recovery: RecoveryConfig,
}

impl HerdrPtyConfig {
    pub fn is_empty(&self) -> bool {
        self.recovery.is_default()
    }
}

/// `[pty.herdr.recovery]` — automatic restart/resume after the herdr server dies.
/// Every field has a serde default so a partial table is valid. Durations are whole
/// seconds, sizes whole MiB. Read once at app start.
///
/// Example (user config `keitora.toml`):
/// ```toml
/// [pty.herdr.recovery]
/// headroom_base_mib = 4096
/// backoff_secs = [0, 60, 300]
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecoveryConfig {
    /// Free commit memory that must remain after the next session starts.
    pub headroom_base_mib: u64,
    /// Estimated memory cost of one more session (counted against both commit and
    /// physical memory).
    pub headroom_per_session_mib: u64,
    /// Headroom must stay sufficient continuously this long before recovering.
    pub headroom_sustain_secs: u64,
    /// Give up waiting for headroom after this long and pause recovery.
    pub headroom_cap_secs: u64,
    /// Delay between the end of one resume and the start of the next.
    pub stagger_secs: u64,
    /// How many sessions may resume at the same time.
    pub resume_concurrency: u32,
    /// Delay before restart attempt k (index `min(k-1, len-1)`), where k is the
    /// number of deaths inside the breaker window.
    pub backoff_secs: Vec<u64>,
    /// This many deaths inside `breaker_window_secs` pause recovery.
    pub breaker_deaths: u32,
    pub breaker_window_secs: u64,
    /// A server that dies sooner than this after starting is an early death.
    pub early_death_secs: u64,
    /// A death this soon after the user pressed "Resume now" pauses at once.
    pub resume_retrip_secs: u64,
    /// Continuous healthy time that clears the breaker and budget state.
    pub healthy_reset_secs: u64,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        RecoveryConfig {
            headroom_base_mib: 4096,
            headroom_per_session_mib: 600,
            headroom_sustain_secs: 60,
            headroom_cap_secs: 600,
            stagger_secs: 5,
            resume_concurrency: 6,
            backoff_secs: vec![0, 60, 300],
            breaker_deaths: 3,
            breaker_window_secs: 1800,
            early_death_secs: 30,
            resume_retrip_secs: 600,
            healthy_reset_secs: 1800,
        }
    }
}

const MIB_BYTES: u64 = 1024 * 1024;

impl RecoveryConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Clamp nonsense: an empty `backoff_secs` becomes `[0]`; `breaker_deaths` below 1
    /// becomes 1; `resume_concurrency` below 1 becomes 1; a sustain longer than the cap is cut to the cap. Everything else is
    /// taken as-is (0 is legal and means "no wait").
    pub fn normalized(&self) -> RecoveryConfig {
        let mut out = self.clone();
        if out.backoff_secs.is_empty() {
            out.backoff_secs = vec![0];
        }
        if out.breaker_deaths < 1 {
            out.breaker_deaths = 1;
        }
        if out.resume_concurrency < 1 {
            out.resume_concurrency = 1;
        }
        if out.headroom_sustain_secs > out.headroom_cap_secs {
            out.headroom_sustain_secs = out.headroom_cap_secs;
        }
        out
    }

    /// Resolved (normalized) commit margin in bytes. The one value other code reads
    /// for the commit margin; nothing re-parses the TOML or hard-codes it.
    pub fn base_margin_bytes(&self) -> u64 {
        self.normalized()
            .headroom_base_mib
            .saturating_mul(MIB_BYTES)
    }

    /// Resolved (normalized) per-session cost in bytes.
    pub fn per_session_bytes(&self) -> u64 {
        self.normalized()
            .headroom_per_session_mib
            .saturating_mul(MIB_BYTES)
    }
}

/// The optional `[pty]` table in the user registry: where the herdr executable
/// lives and how the herdr session server is configured.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PtyConfig {
    /// Explicit path to the herdr executable, so resolution does not depend on
    /// `PATH`. herdr self-updates into *versioned* directories
    /// (e.g. `~/.herdr/packages/standalone/releases/<ver>-<triple>/herdr.exe`),
    /// so a stored absolute path can go stale across updates — callers should
    /// re-validate it and fall back to discovery.
    /// `~` is expanded on read. Omitted from TOML when unset.
    ///
    /// Example (user config `keitora.toml`):
    /// ```toml
    /// [pty]
    /// herdr_bin = "~/.herdr/packages/standalone/releases/0.9.3-x86_64-pc-windows-msvc/herdr.exe"
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub herdr_bin: Option<PathBuf>,
    /// Per-pane scrollback herdr keeps, in bytes (herdr's
    /// `[advanced] scrollback_limit_bytes`). Unset means Keitora's default (4 MB);
    /// values outside 100 000 ..= 100 000 000 fall back to the default. It applies
    /// to panes created after the herdr server next starts: existing panes, and a
    /// server that is already running, keep their old limit. Omitted from TOML when
    /// unset.
    ///
    /// Example (user config `keitora.toml`):
    /// ```toml
    /// [pty]
    /// herdr_scrollback_limit_bytes = 2000000
    /// ```
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub herdr_scrollback_limit_bytes: Option<u64>,
    /// herdr-specific settings under `[pty.herdr]` (a table that coexists with the
    /// flat `herdr_bin` key). Omitted from TOML when default.
    #[serde(default, skip_serializing_if = "HerdrPtyConfig::is_empty")]
    pub herdr: HerdrPtyConfig,
}

impl PtyConfig {
    /// True when nothing is configured (no explicit herdr path, no scrollback override, default herdr settings), so the whole
    /// `[pty]` table can be omitted from serialized TOML.
    pub fn is_empty(&self) -> bool {
        self.herdr_bin.is_none()
            && self.herdr_scrollback_limit_bytes.is_none()
            && self.herdr.is_empty()
    }
}

/// One persisted worktree: its name and the path git reports for it.
/// `path == None` is a legacy/unmigrated entry (deserialized from a bare string,
/// or written before path-carrying entries); the repair pass backfills it from `git worktree list`.
///
/// De/serialization is **custom** (not derived) so the on-disk TOML stays
/// backward-compatible and clean:
/// - a `None` path serializes to a bare string (`"delta"`), preserving the legacy
///   form so existing configs round-trip unchanged;
/// - a `Some` path serializes to an inline table (`{ name = "delta", path = "…" }`).
///
/// Deserialization accepts either shape, via an `#[serde(untagged)]` helper enum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub name: String,
    pub path: Option<PathBuf>,
    /// Which CLI drives this worktree's session. `None` ⇒ fall back to
    /// `UserConfig.default_cli` (then `CliKind::Claude`) via [`resolve_cli`].
    /// Registry-only — never written to the committed `[tasks].worktrees` file.
    pub cli: Option<CliKind>,
    /// Last/imported Codex thread to resume on restart (contract C3).
    /// Registry-only — never written to the committed `[tasks].worktrees` file.
    pub codex_thread_id: Option<String>,
    /// Claude session to resume after a Claude→Codex→Claude round-trip.
    /// Registry-only — never written to the committed `[tasks].worktrees` file.
    pub claude_session_id: Option<String>,
    /// Last Antigravity conversation to resume on restart. Registry-only.
    pub antigravity_conversation_id: Option<String>,
    /// Per-worktree diff-view base override. `None` ⇒ fall back to the project default
    /// ([`ProjectMeta::diff_base`]), then [`DiffBase::Auto`].
    /// Registry-only — never written to the committed `[tasks].worktrees` file.
    pub diff_base: Option<DiffBase>,
}

/// What a writer should do with one optional registry field: leave it, set it, or clear it.
/// Unlike an `Option`, `Clear` is distinguishable from "not mentioned", so a clear survives
/// the carry-forward merge semantics of the other registry writers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldIntent<T> {
    Keep,
    Set(T),
    Clear,
}

impl<T> FieldIntent<T> {
    fn apply(self, slot: &mut Option<T>) {
        match self {
            FieldIntent::Keep => {}
            FieldIntent::Set(v) => *slot = Some(v),
            FieldIntent::Clear => *slot = None,
        }
    }
}

/// What a registry write does to each provider's stored conversation id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderIds {
    pub claude: FieldIntent<String>,
    pub codex: FieldIntent<String>,
    pub antigravity: FieldIntent<String>,
}

impl ProviderIds {
    /// Every id kept.
    pub fn keep() -> Self {
        ProviderIds {
            claude: FieldIntent::Keep,
            codex: FieldIntent::Keep,
            antigravity: FieldIntent::Keep,
        }
    }

    /// `self` with `cli`'s intent replaced.
    pub fn with(mut self, cli: CliKind, intent: FieldIntent<String>) -> Self {
        match cli {
            CliKind::Claude => self.claude = intent,
            CliKind::Codex => self.codex = intent,
            CliKind::Antigravity => self.antigravity = intent,
        }
        self
    }

    pub fn get(&self, cli: CliKind) -> &FieldIntent<String> {
        match cli {
            CliKind::Claude => &self.claude,
            CliKind::Codex => &self.codex,
            CliKind::Antigravity => &self.antigravity,
        }
    }
}

impl WorktreeEntry {
    /// A legacy / unmigrated entry: name only, path to be backfilled by repair.
    pub fn name_only(name: impl Into<String>) -> Self {
        WorktreeEntry {
            name: name.into(),
            path: None,
            cli: None,
            codex_thread_id: None,
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        }
    }

    /// A fully-resolved entry carrying the path git reports for `name`.
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        WorktreeEntry {
            name: name.into(),
            path: Some(path.into()),
            cli: None,
            codex_thread_id: None,
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        }
    }
}

/// Wire shape for [`WorktreeEntry`]: either a bare string (legacy, path-less) or
/// an inline `{ name, path }` table. `#[serde(untagged)]` tries each variant in
/// order, which lets a single TOML array mix both forms.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum WorktreeEntryRepr {
    /// Inline table: `{ name = "…", path = "…" }`. Listed first so a table is
    /// never mis-parsed as a string. `path` is optional so a hand-edited,
    /// path-less table (`{ name = "x" }`) still deserializes (path: None) instead
    /// of failing the whole config load.
    Table {
        name: String,
        #[serde(default)]
        path: Option<PathBuf>,
        #[serde(default)]
        cli: Option<CliKind>,
        #[serde(default)]
        codex_thread_id: Option<String>,
        #[serde(default)]
        claude_session_id: Option<String>,
        #[serde(default)]
        antigravity_conversation_id: Option<String>,
        #[serde(default)]
        diff_base: Option<DiffBase>,
    },
    /// Bare string: `"delta"` → legacy, path-less.
    Name(String),
}

impl Serialize for WorktreeEntry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        // Structured fields require the table form; a bare string would drop them.
        if self.path.is_some()
            || self.cli.is_some()
            || self.codex_thread_id.is_some()
            || self.claude_session_id.is_some()
            || self.antigravity_conversation_id.is_some()
            || self.diff_base.is_some()
        {
            WorktreeEntryRepr::Table {
                name: self.name.clone(),
                path: self.path.clone(),
                cli: self.cli,
                codex_thread_id: self.codex_thread_id.clone(),
                claude_session_id: self.claude_session_id.clone(),
                antigravity_conversation_id: self.antigravity_conversation_id.clone(),
                diff_base: self.diff_base.clone(),
            }
            .serialize(serializer)
        } else {
            WorktreeEntryRepr::Name(self.name.clone()).serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for WorktreeEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Ok(match WorktreeEntryRepr::deserialize(deserializer)? {
            WorktreeEntryRepr::Name(name) => WorktreeEntry {
                name,
                path: None,
                cli: None,
                codex_thread_id: None,
                claude_session_id: None,
                antigravity_conversation_id: None,
                diff_base: None,
            },
            WorktreeEntryRepr::Table {
                name,
                path,
                cli,
                codex_thread_id,
                claude_session_id,
                antigravity_conversation_id,
                diff_base,
            } => WorktreeEntry {
                name,
                path,
                cli,
                codex_thread_id,
                claude_session_id,
                antigravity_conversation_id,
                diff_base,
            },
        })
    }
}

/// Merge registry-only fields from existing entries by name (hazard I2).
/// Incoming values win; missing values are carried forward so `{name, path}`-only
/// settings updates cannot erase provider state.
fn merge_worktree_registry_fields(
    existing: Option<&[WorktreeEntry]>,
    incoming: &[WorktreeEntry],
) -> Vec<WorktreeEntry> {
    incoming
        .iter()
        .map(|inc| {
            let mut merged = inc.clone();
            if merged.cli.is_none()
                || merged.codex_thread_id.is_none()
                || merged.claude_session_id.is_none()
                || merged.antigravity_conversation_id.is_none()
                || merged.diff_base.is_none()
            {
                if let Some(old) =
                    existing.and_then(|list| list.iter().find(|e| e.name == inc.name))
                {
                    if merged.cli.is_none() {
                        merged.cli = old.cli;
                    }
                    if merged.codex_thread_id.is_none() {
                        merged.codex_thread_id = old.codex_thread_id.clone();
                    }
                    if merged.claude_session_id.is_none() {
                        merged.claude_session_id = old.claude_session_id.clone();
                    }
                    if merged.antigravity_conversation_id.is_none() {
                        merged.antigravity_conversation_id =
                            old.antigravity_conversation_id.clone();
                    }
                    if merged.diff_base.is_none() {
                        merged.diff_base = old.diff_base.clone();
                    }
                }
            }
            merged
        })
        .collect()
}

/// A registered project: a name (the map key) plus the absolute path to its root,
/// plus optional per-machine setting overrides. Each `Some(_)` is authoritative
/// over the committed `keitora.toml`; `None` falls back to the committed value, then
/// the scaffold default (see `effective_config`). Generalizes the `worktrees`
/// precedence to the rest of the editable project settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRef {
    pub path: PathBuf,
    /// Per-machine worktree list, each carrying a name and the path git reports for
    /// it ([`WorktreeEntry`]). `Some(list)` is authoritative (even `Some([])`,
    /// meaning "explicitly no worktrees"); `None` means "not set — fall back to the
    /// committed `[tasks].worktrees`". Omitted from TOML when `None`. Legacy bare
    /// strings deserialize to path-less entries (backfilled by the repair pass).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees: Option<Vec<WorktreeEntry>>,
    /// Per-machine `[tasks].db_path` override (raw; resolved against `path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_path: Option<PathBuf>,
    /// Per-machine `[project].worktrees_dir` override (raw; tilde preserved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees_dir: Option<String>,
    /// Per-machine `[tasks].archive_days` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_days: Option<i64>,
    /// Per-machine `[tasks].log_retention_days` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_retention_days: Option<i64>,
    /// Per-machine `[dispatch].claude_steps` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_steps: Option<Vec<String>>,
    /// Per-machine `[dispatch].codex_steps` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_dispatch_steps: Option<Vec<String>>,
    /// Per-machine `[dispatch].antigravity_steps` override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antigravity_dispatch_steps: Option<Vec<String>>,
    /// Per-machine `[project].diff_base` override (diff-view comparison base).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_base: Option<DiffBase>,
}

impl ProjectRef {
    /// A bare registry entry for `path` with no overrides set (all fall back to the
    /// committed file / scaffold defaults).
    pub fn new(path: PathBuf) -> Self {
        ProjectRef {
            path,
            worktrees: None,
            db_path: None,
            worktrees_dir: None,
            archive_days: None,
            log_retention_days: None,
            dispatch_steps: None,
            codex_dispatch_steps: None,
            antigravity_dispatch_steps: None,
            diff_base: None,
        }
    }
}

/// Per-project setting overrides to write to a [`ProjectRef`]. The nested
/// `Option` distinguishes three intents per field:
/// - `None` — leave the existing override unchanged,
/// - `Some(None)` — clear the override (revert to committed file / scaffold default),
/// - `Some(Some(x))` — set the override to `x`.
#[derive(Debug, Default, Clone)]
pub struct ProjectSettingsPatch {
    pub db_path: Option<Option<PathBuf>>,
    pub worktrees_dir: Option<Option<String>>,
    pub archive_days: Option<Option<i64>>,
    pub log_retention_days: Option<Option<i64>>,
    pub dispatch_steps: Option<Option<Vec<String>>>,
    pub codex_dispatch_steps: Option<Option<Vec<String>>>,
    pub antigravity_dispatch_steps: Option<Option<Vec<String>>>,
    pub diff_base: Option<Option<DiffBase>>,
}

impl ProjectSettingsPatch {
    /// Apply the patch in place: only fields that are `Some(_)` touch `pref`.
    fn apply_to(&self, pref: &mut ProjectRef) {
        if let Some(v) = &self.db_path {
            pref.db_path = v.clone();
        }
        if let Some(v) = &self.worktrees_dir {
            pref.worktrees_dir = v.clone();
        }
        if let Some(v) = &self.archive_days {
            pref.archive_days = *v;
        }
        if let Some(v) = &self.log_retention_days {
            pref.log_retention_days = *v;
        }
        if let Some(v) = &self.dispatch_steps {
            pref.dispatch_steps = v.clone();
        }
        if let Some(v) = &self.codex_dispatch_steps {
            pref.codex_dispatch_steps = v.clone();
        }
        if let Some(v) = &self.antigravity_dispatch_steps {
            pref.antigravity_dispatch_steps = v.clone();
        }
        if let Some(v) = &self.diff_base {
            pref.diff_base = v.clone();
        }
    }
}

/// Environment override for the OS config dir the user registry lives under.
pub const CONFIG_HOME_ENV: &str = "KEITORA_CONFIG_HOME";

/// Serializes in-process load-modify-save cycles of the user registry.
static REGISTRY_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl UserConfig {
    /// Hold for the whole of a load → modify → save of the user registry so
    /// concurrent writers in this process cannot drop each other's changes (a
    /// lost `active`, a stale `project_order`). Not reentrant: never call a
    /// registry writer that takes it (e.g. [`UserConfig::update_at`],
    /// [`UserConfig::set_skip_permissions_at`], `set_project_worktrees_at`) while holding
    /// it.
    pub fn write_lock() -> std::sync::MutexGuard<'static, ()> {
        // The guarded data is `()`: a panic mid-write leaves nothing to repair.
        REGISTRY_WRITE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Load the registry at `path`, change it with `f`, and save it back to `path`, all
    /// under [`Self::write_lock`]. Saves only when `f` returns `Some` (so a refused change
    /// leaves the file untouched) and returns what `f` returned. Not reentrant: `f` must
    /// not call another registry writer.
    ///
    /// Every registry write names its file: nothing in this crate re-resolves the
    /// process registry behind a caller's back.
    pub fn update_at<T>(
        path: &Path,
        f: impl FnOnce(&mut UserConfig) -> Option<T>,
    ) -> Result<Option<T>, ResolveError> {
        Self::try_update_at(path, |cfg| f(cfg).ok_or(())).map(Result::ok)
    }

    /// [`Self::update_at`] for a change that always applies: load the registry at
    /// `path`, change it with `f`, and save it.
    pub fn modify_at(path: &Path, f: impl FnOnce(&mut UserConfig)) -> Result<(), ResolveError> {
        Self::update_at(path, |cfg| {
            f(cfg);
            Some(())
        })
        .map(|_| ())
    }

    /// [`Self::update_at`] for a change that can be refused with a reason: saves only
    /// when `f` returns `Ok`, and hands back what `f` returned (the outer error is a
    /// registry read or write failure).
    pub fn try_update_at<T, E>(
        path: &Path,
        f: impl FnOnce(&mut UserConfig) -> std::result::Result<T, E>,
    ) -> Result<std::result::Result<T, E>, ResolveError> {
        let _registry = Self::write_lock();
        let mut cfg = Self::load_from(path)?;
        let out = f(&mut cfg);
        if out.is_ok() {
            cfg.save_to(path)?;
        }
        Ok(out)
    }

    /// Load the registry from an explicit path (used by tests). Returns the
    /// default (empty) registry if the file does not exist.
    pub fn load_from(path: &Path) -> Result<UserConfig, ResolveError> {
        if !path.exists() {
            return Ok(UserConfig::default());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| ResolveError::Io(format!("reading {}: {e}", path.display())))?;
        keitora_probe_counters::inc(keitora_probe_counters::Counter::TomlParse);
        toml::from_str(&text)
            .map_err(|e| ResolveError::Io(format!("parsing {}: {e}", path.display())))
    }

    /// Insert or update a project entry. Re-registering the *same* project (same
    /// canonical path) preserves its per-machine worktree list; reusing a name for
    /// a *different* path resets the list (the old project's worktrees must not
    /// leak onto an unrelated one).
    pub fn register(&mut self, name: &str, path: PathBuf) {
        match self.projects.get_mut(name) {
            Some(entry) => {
                if canonical_key(&entry.path) != canonical_key(&path) {
                    // Different project under the same name: the old project's
                    // per-machine overrides must not leak onto an unrelated one.
                    entry.worktrees = None;
                    entry.db_path = None;
                    entry.worktrees_dir = None;
                    entry.archive_days = None;
                    entry.log_retention_days = None;
                    entry.dispatch_steps = None;
                    entry.codex_dispatch_steps = None;
                    entry.antigravity_dispatch_steps = None;
                    entry.diff_base = None;
                }
                entry.path = path;
            }
            None => {
                self.projects
                    .insert(name.to_string(), ProjectRef::new(path));
            }
        }
    }

    /// Set the per-machine worktree list for the registered project(s) whose root
    /// matches `root` (canonicalized), carrying registry-only fields forward. Returns
    /// whether any registered project matched (if none did, the caller falls back to the
    /// committed-file write). Updates *every* matching entry so duplicate-root
    /// registrations can't diverge. Never saves: persist through [`Self::update_at`].
    pub fn set_project_worktrees_by_root(
        &mut self,
        root: &Path,
        entries: &[WorktreeEntry],
    ) -> bool {
        let target = canonical_key(root);
        let mut matched = false;
        for pref in self.projects.values_mut() {
            if canonical_key(&pref.path) == target {
                pref.worktrees = Some(merge_worktree_registry_fields(
                    pref.worktrees.as_deref(),
                    entries,
                ));
                matched = true;
            }
        }
        matched
    }

    /// Apply per-project setting overrides to the registered project(s) whose
    /// root matches `root` (canonicalized). Returns whether any entry matched (if none
    /// did, the caller falls back to the committed-file write). Updates *every* matching
    /// entry so duplicate-root registrations can't diverge. Never saves: persist through
    /// [`Self::update_at`].
    pub fn set_project_settings_by_root(
        &mut self,
        root: &Path,
        patch: ProjectSettingsPatch,
    ) -> bool {
        let target = canonical_key(root);
        let mut matched = false;
        for pref in self.projects.values_mut() {
            if canonical_key(&pref.path) == target {
                patch.apply_to(pref);
                matched = true;
            }
        }
        matched
    }

    /// Set (or clear, with `base: None`) one worktree's diff-base override for the registered
    /// project(s) whose root matches `root`. Unlike [`Self::set_project_worktrees_by_root`], this
    /// does not go through the registry-field carry-forward merge — so clearing the override
    /// actually clears it. `current` is the effective worktree list (so an override can be stamped
    /// even when the registry list was still falling back to the committed one). Returns whether
    /// a project matched. Never saves: persist through [`Self::update_at`].
    pub fn set_worktree_diff_base_by_root(
        &mut self,
        root: &Path,
        worktree: &str,
        base: Option<DiffBase>,
        current: &[WorktreeEntry],
    ) -> bool {
        let target = canonical_key(root);
        let mut matched = false;
        for pref in self.projects.values_mut() {
            if canonical_key(&pref.path) == target {
                let mut list = pref.worktrees.clone().unwrap_or_else(|| current.to_vec());
                match list.iter_mut().find(|e| e.name == worktree) {
                    Some(e) => e.diff_base = base.clone(),
                    None => {
                        let mut entry = current
                            .iter()
                            .find(|e| e.name == worktree)
                            .cloned()
                            .unwrap_or_else(|| WorktreeEntry::name_only(worktree));
                        entry.diff_base = base.clone();
                        list.push(entry);
                    }
                }
                pref.worktrees = Some(list);
                matched = true;
            }
        }
        matched
    }

    /// Set the CLI and the per-provider session ids of one worktree for the registered
    /// project(s) whose root matches `root`. Like [`Self::set_worktree_diff_base_by_root`] it
    /// bypasses the registry-field carry-forward merge, so [`FieldIntent::Clear`] persists.
    /// `current` is the effective worktree list (used when the registry list is still unset, or
    /// to materialize a missing entry). The entry's path and diff base are untouched. Returns
    /// whether a project matched. Never saves: persist through [`Self::update_at`].
    pub fn set_worktree_provider_state_by_root(
        &mut self,
        root: &Path,
        worktree: &str,
        cli: CliKind,
        ids: ProviderIds,
        current: &[WorktreeEntry],
    ) -> bool {
        let target = canonical_key(root);
        let mut matched = false;
        for pref in self.projects.values_mut() {
            if canonical_key(&pref.path) == target {
                let mut list = pref.worktrees.clone().unwrap_or_else(|| current.to_vec());
                let idx = match list.iter().position(|e| e.name == worktree) {
                    Some(i) => i,
                    None => {
                        let entry = current
                            .iter()
                            .find(|e| e.name == worktree)
                            .cloned()
                            .unwrap_or_else(|| WorktreeEntry::name_only(worktree));
                        list.push(entry);
                        list.len() - 1
                    }
                };
                let entry = &mut list[idx];
                entry.cli = Some(cli);
                ids.codex.clone().apply(&mut entry.codex_thread_id);
                ids.claude.clone().apply(&mut entry.claude_session_id);
                ids.antigravity
                    .clone()
                    .apply(&mut entry.antigravity_conversation_id);
                pref.worktrees = Some(list);
                matched = true;
            }
        }
        matched
    }

    /// The effective config of the registered project whose resolved `[project].name` is `name`.
    /// Registry map keys are not consulted: session keys and IPC carry the resolved name.
    /// Entries whose config fails to resolve are skipped (as `launch_for` does). If two registry
    /// entries resolve to the same name, the first in `BTreeMap` (registry-key) order wins.
    pub fn project_config_by_name(&self, name: &str, roots: &PathRoots) -> Option<ProjectConfig> {
        self.projects
            .values()
            .filter_map(|pref| effective_config(pref, roots).ok())
            .find(|pc| pc.project.name == name)
    }

    /// The registered project whose root matches `root` (canonical comparison), if
    /// any. Lets callers that hold only a path (e.g. the `discover_worktrees` host
    /// command) reach `effective_config` for a project that may have no `keitora.toml`.
    pub fn project_ref_by_root(&self, root: &Path) -> Option<&ProjectRef> {
        let key = canonical_key(root);
        self.projects
            .values()
            .find(|p| canonical_key(&p.path) == key)
    }

    /// Set the active project by name.
    pub fn set_active(&mut self, name: &str) {
        self.active = Some(name.to_string());
    }

    /// Registry keys in display order: `project_order` entries that are still
    /// registered (first occurrence wins), then every remaining key alphabetically.
    pub fn ordered_project_names(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<String> = self
            .project_order
            .iter()
            .filter(|k| self.projects.contains_key(*k) && seen.insert(k.as_str()))
            .cloned()
            .collect();
        out.extend(
            self.projects
                .keys()
                .filter(|k| !seen.contains(k.as_str()))
                .cloned(),
        );
        out
    }

    /// Replace the display order with `order`, tolerating a partial list (the UI
    /// only knows the projects it could load). Unknown keys and repeats are
    /// ignored; registered keys absent from `order` keep their current relative
    /// order and follow the given ones.
    pub fn set_project_order(&mut self, order: Vec<String>) {
        let mut seen = std::collections::HashSet::new();
        let mut next: Vec<String> = order
            .into_iter()
            .filter(|k| self.projects.contains_key(k) && seen.insert(k.clone()))
            .collect();
        let rest: Vec<String> = self
            .ordered_project_names()
            .into_iter()
            .filter(|k| !seen.contains(k))
            .collect();
        next.extend(rest);
        self.project_order = next;
    }

    /// Record the user-level `claude` path (from discovery or an explicit set).
    pub fn set_claude_path(&mut self, path: impl Into<String>) {
        self.claude.path = Some(path.into());
    }

    /// The user-level `[claude] skip_permissions` setting (`None` → unset → false).
    /// This is the raw user value (seeds the Settings toggle); the *effective*
    /// launch flag is [`resolve_skip_permissions`], which lets a project override.
    pub fn skip_permissions(&self) -> bool {
        self.claude.autonomy.unwrap_or(false)
    }

    /// Set the per-machine `[claude] skip_permissions` flag in the registry at
    /// `registry` and persist it, under [`Self::write_lock`].
    pub fn set_skip_permissions_at(registry: &Path, enabled: bool) -> Result<(), ResolveError> {
        Self::modify_at(registry, |cfg| cfg.claude.autonomy = Some(enabled))
    }

    /// Pin (`Some`) or clear (`None`) the global `[pty] herdr_bin` in the registry at
    /// `registry` and persist it, under [`Self::write_lock`]. The pin must be an absolute
    /// path: a relative or `~`-prefixed one is rejected rather than written, so the stored
    /// value never depends on the process's working directory or home.
    pub fn set_herdr_bin_at(registry: &Path, path: Option<PathBuf>) -> Result<(), ResolveError> {
        if let Some(p) = &path {
            if !p.is_absolute() {
                return Err(ResolveError::Io(format!(
                    "herdr_bin must be an absolute path, got {}",
                    p.display()
                )));
            }
        }
        Self::modify_at(registry, |cfg| cfg.pty.herdr_bin = path)
    }

    /// The active project `(name, ref)` if `active` names a registered project.
    pub fn active_project(&self) -> Option<(&str, &ProjectRef)> {
        let name = self.active.as_deref()?;
        self.projects.get(name).map(|r| (name, r))
    }

    /// Serialize to TOML and write to `path`, creating parent dirs. The only way a
    /// registry reaches disk: callers name the file (a run's registry is
    /// [`PathRoots::registry_path`]).
    ///
    /// The write is atomic: the text goes to a sibling temp file that is then renamed
    /// over `path`, so a concurrent reader (the app, the CLI, session hooks) sees either
    /// the old registry or the new one, never a truncated file that would resolve as
    /// "no active project".
    pub fn save_to(&self, path: &Path) -> Result<(), ResolveError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ResolveError::Io(format!("creating {}: {e}", parent.display())))?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|e| ResolveError::Io(format!("serializing user config: {e}")))?;
        write_atomic(path, text.as_bytes())
            .map_err(|e| ResolveError::Io(format!("writing {}: {e}", path.display())))
    }
}

/// Write `bytes` to `path` via a sibling temp file + rename, so a concurrent reader
/// sees the old file or the new one, never a partial write. (Not a durability
/// guarantee: there is no fsync.)
///
/// - A symlinked `path` is followed: the link's target is replaced, the link stays.
/// - An existing file's permissions carry over to the replacement.
/// - Writes within one process are serialized (on Windows, two renames racing over one
///   file both fail), and each gets its own temp name, so concurrent writers can't
///   share (and truncate) one temp file.
/// - If the rename keeps failing with `PermissionDenied` (Windows: another process
///   holds the file open without delete sharing), falls back to an in-place write,
///   which is what the registry always used before.
///
/// The temp file is removed when any step fails.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _serial = WRITE.lock().unwrap_or_else(|e| e.into_inner());

    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let file_name = target
        .file_name()
        .ok_or_else(|| std::io::Error::other("path has no file name"))?
        .to_string_lossy()
        .into_owned();
    let tmp = target.with_file_name(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        drop(f);
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        rename_replacing(&tmp, &target)
    })();
    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if e.kind() == std::io::ErrorKind::PermissionDenied && target.exists() {
                std::fs::write(&target, bytes)
            } else {
                Err(e)
            }
        }
    }
}

/// `std::fs::rename`, retried briefly on `PermissionDenied`: on Windows a rename over a
/// file another process has open fails, usually transiently.
fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..5 {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            other => return other,
        }
    }
    std::fs::rename(from, to)
}

// ---------------------------------------------------------------------------
// ProjectConfig — the per-project keitora.toml
// ---------------------------------------------------------------------------

/// A project's `keitora.toml`: `[project]` metadata plus `[tasks]` settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    /// Absolute path to the directory containing `keitora.toml`. Set on load, not
    /// stored in the TOML itself.
    #[serde(skip)]
    pub root: PathBuf,
    /// The effective worktree list, stamped at the resolution boundary from the
    /// user registry's `ProjectRef.worktrees` (with the committed list as fallback).
    /// `#[serde(skip)]` so it can never leak back into the committed `keitora.toml`
    /// through `write()`/`write_initial()`. `None` on paths with no registry match.
    /// Prefer the `worktrees()` accessor over reading this directly.
    #[serde(skip)]
    pub effective_worktrees: Option<Vec<WorktreeEntry>>,
    /// The roots `~` paths expand under (a file-less project's `~/.keitora/<name>`, the
    /// default sidecar folder), stamped at the resolution boundary
    /// ([`effective_config`], [`ProjectConfig::load`]). `#[serde(skip)]`, so it never
    /// reaches a written `keitora.toml`. `None` (a scaffold or [`ProjectConfig::load_raw`]):
    /// a `~` path is left as written.
    #[serde(skip)]
    pub roots: Option<PathRoots>,
    pub project: ProjectMeta,
    pub tasks: TaskConfig,
    /// Optional per-project `claude` override. Omitted from TOML when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub claude: ProviderConfig,
    /// Optional per-project `codex` override. Omitted from TOML when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub codex: ProviderConfig,
    /// Optional per-project `antigravity` override. Omitted from TOML when empty.
    #[serde(default, skip_serializing_if = "ProviderConfig::is_empty")]
    pub antigravity: ProviderConfig,
    /// Optional per-project `keitora` CLI override (for session hooks). Omitted from
    /// TOML when empty.
    #[serde(default, skip_serializing_if = "CliConfig::is_empty")]
    pub cli: CliConfig,
    /// Optional custom dispatch ritual. Omitted from TOML when empty.
    #[serde(default, skip_serializing_if = "DispatchConfig::is_empty")]
    pub dispatch: DispatchConfig,
}

/// What the diff view compares the working tree against. Distinct from
/// [`ProjectMeta::base_branch`] (which governs *worktree creation*): this is a richer
/// spec consumed only by the diff layer. Internally tagged so it round-trips cleanly in
/// both committed TOML (`kind = "ref"`, `name = "…"`) and camelCase JSON for the UI.
///
/// - `Auto` — the diff layer's historical behavior (origin/main → main → origin/HEAD),
///   compared via merge-base. The default when nothing is configured.
/// - `Ref { name }` — compare `HEAD` against the **tip** of `name` (no merge-base).
/// - `Upstream` — the worktree branch's `@{upstream}`, compared via merge-base.
/// - `ForkPoint { parent }` — merge-base of `parent` and `HEAD`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffBase {
    #[default]
    Auto,
    Ref {
        name: String,
    },
    Upstream,
    ForkPoint {
        parent: String,
    },
}

/// The `[project]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub name: String,
    /// Path from `root` to the worktrees parent directory. May be relative
    /// (resolved against `root`), absolute, or `~`-prefixed. When absent,
    /// `worktrees_root()` defaults to `~/.keitora/<project name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktrees_dir: Option<String>,
    /// Branch new worktrees are created from. When absent, the base branch is
    /// auto-detected: `origin/HEAD`, then `main`, then `master`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Project default for the diff view's comparison base. When absent, falls back to
    /// [`DiffBase::Auto`]. A per-worktree override ([`WorktreeEntry::diff_base`]) wins
    /// over this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_base: Option<DiffBase>,
}

/// GitHub-specific `[tasks.github]` settings.
///
/// All fields are optional; the factory resolves owner/repo from the git remote
/// when omitted. `sidecar_path` defaults to a per-project file under the user
/// registry dir when not set (see [`TaskConfig::resolve_sidecar_path`]).
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
pub struct GitHubTaskConfig {
    pub owner: Option<String>,
    pub repo: Option<String>,
    pub project_number: Option<u64>,
    /// Explicit path to the sidecar SQLite file. Relative paths are resolved
    /// against the project root (same convention as `db_path`). When absent the
    /// sidecar is placed under the user registry dir.
    #[serde(default)]
    pub sidecar_path: Option<PathBuf>,
    /// Maps keitora status names to GitHub project column names for non-standard boards.
    /// e.g. `active` → `"In progress"`.
    #[serde(default)]
    pub status_map: BTreeMap<String, String>,
}

/// The `[tasks]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskConfig {
    /// Stored as a relative path in TOML; canonicalized against `root` on read.
    pub db_path: PathBuf,
    /// Fallback worktree list, each carrying a name and (optionally) the path git
    /// reports for it ([`WorktreeEntry`]). The per-machine `ProjectRef.worktrees`
    /// (user registry) wins when present; this committed list is read-only and never
    /// written for registered projects. `#[serde(default)]` so the committed file
    /// may omit it once the registry is the norm everywhere. Legacy bare strings
    /// deserialize to path-less entries (resolved via `worktrees_dir`, the fallback).
    #[serde(default)]
    pub worktrees: Vec<WorktreeEntry>,
    #[serde(default = "default_archive_days")]
    pub archive_days: i64,
    #[serde(default = "default_log_retention_days")]
    pub log_retention_days: i64,
    /// Backend kind. `"sqlite"` today; `"github"` future. Defaults to `"sqlite"` so
    /// existing `keitora.toml` files without this key continue to parse unchanged.
    #[serde(default = "default_backend")]
    pub backend: String,
    /// Optional `[tasks.github]` block. `None` when the key is absent so existing
    /// `keitora.toml` files without the section parse unchanged.
    #[serde(default)]
    pub github: Option<GitHubTaskConfig>,
}

impl ProjectConfig {
    /// The effective worktree **names**: the per-machine override stamped at the
    /// resolution boundary, else the committed `[tasks].worktrees` fallback, with the
    /// name derived from each entry. Every reader that only needs names should go
    /// through this (it preserves the legacy `Vec<String>` shape), not
    /// `tasks.worktrees`. For the path-aware view use [`Self::worktree_entries`].
    pub fn worktrees(&self) -> Vec<String> {
        self.worktree_entries()
            .into_iter()
            .map(|e| e.name)
            .collect()
    }

    /// The effective worktree **entries** (name + optional path): the per-machine
    /// override stamped at the resolution boundary, else the committed
    /// `[tasks].worktrees` fallback. The path-aware view backing `worktree_path`
    /// and `resolved_worktrees` — readers that need a worktree's stored path go
    /// through this rather than reconstructing from `worktrees_dir`.
    pub fn worktree_entries(&self) -> Vec<WorktreeEntry> {
        self.effective_worktrees
            .clone()
            .unwrap_or_else(|| self.tasks.worktrees.clone())
    }

    /// The effective entry named `name`, if any (see [`Self::worktree_entries`]).
    pub fn worktree_entry(&self, name: &str) -> Option<WorktreeEntry> {
        self.effective_worktrees
            .as_deref()
            .unwrap_or(&self.tasks.worktrees)
            .iter()
            .find(|e| e.name == name)
            .cloned()
    }

    /// The effective diff-view base for `worktree_name`: the per-worktree override
    /// ([`WorktreeEntry::diff_base`]) if set, else the project default
    /// ([`ProjectMeta::diff_base`]), else [`DiffBase::Auto`]. Pass `None` for the
    /// project-level default (no specific worktree in view).
    pub fn diff_base(&self, worktree_name: Option<&str>) -> DiffBase {
        if let Some(name) = worktree_name {
            if let Some(b) = self
                .worktree_entries()
                .into_iter()
                .find(|e| e.name == name)
                .and_then(|e| e.diff_base)
            {
                return b;
            }
        }
        self.project.diff_base.clone().unwrap_or_default()
    }

    /// Stamp the effective worktree list from a known registry entry. For callers
    /// that load a `ProjectConfig` directly (outside `resolve`/`effective_config`)
    /// but hold the matching `ProjectRef` — e.g. the project switcher listing.
    pub fn apply_registry_worktrees(&mut self, pref: &ProjectRef) {
        self.effective_worktrees = Some(effective_worktrees(pref, self));
    }

    /// Load a `ProjectConfig` from a directory containing `keitora.toml`, or from
    /// an explicit path to a `keitora.toml` file.
    ///
    /// `db_path` is resolved against `root` and canonicalized when it already
    /// exists on disk (falling back to the joined-but-uncanonicalized path so a
    /// fresh DB can still be created). `~` paths expand under `roots`, which the config
    /// keeps for the paths it resolves later (the worktrees folder, the sidecar).
    pub fn load(path: &Path, roots: &PathRoots) -> Result<ProjectConfig, ResolveError> {
        let mut cfg = Self::load_raw(path)?.with_roots(roots);
        cfg.tasks.db_path = normalize_db_path(&cfg.tasks.db_path, &cfg.root, Some(roots));
        Ok(cfg)
    }

    /// This config with `roots` stamped: its `~` paths expand under them from now on.
    /// For a scaffold or a raw load that a caller resolves itself.
    pub fn with_roots(mut self, roots: &PathRoots) -> ProjectConfig {
        self.roots = Some(roots.clone());
        self
    }

    /// [`ProjectConfig::load`] without resolving `db_path` or stamping roots: the root is
    /// set and canonical, every path is as written. For a resolver that applies the registry's overrides before
    /// it expands any (see [`effective_config`]).
    pub fn load_raw(path: &Path) -> Result<ProjectConfig, ResolveError> {
        let toml_path = if path.is_dir() {
            path.join("keitora.toml")
        } else {
            path.to_path_buf()
        };
        let text = std::fs::read_to_string(&toml_path)
            .map_err(|e| ResolveError::Io(format!("reading {}: {e}", toml_path.display())))?;
        keitora_probe_counters::inc(keitora_probe_counters::Counter::TomlParse);
        let mut cfg: ProjectConfig = toml::from_str(&text)
            .map_err(|e| ResolveError::Io(format!("parsing {}: {e}", toml_path.display())))?;

        let root = toml_path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| ResolveError::Io("keitora.toml has no parent dir".to_string()))?;
        cfg.root = canonicalize_root(&root);
        if cfg.project.name == RESERVED_PROJECT_NAME {
            let name = unreserved_project_name(&cfg.project.name, &cfg.root);
            log::warn!(
                "{}: the project name \"{RESERVED_PROJECT_NAME}\" is reserved; using \"{name}\"",
                toml_path.display()
            );
            cfg.project.name = name;
        }

        Ok(cfg)
    }

    /// The directory that contains the worktrees: `root` joined with the
    /// configured `worktrees_dir`, normalized (canonicalized when on disk).
    pub fn worktrees_root(&self) -> PathBuf {
        let dir = self
            .project
            .worktrees_dir
            .clone()
            .unwrap_or_else(|| format!("~/.keitora/{}", self.project.name));
        let base = expand_with(self.roots.as_ref(), &dir);
        let joined = if base.is_absolute() {
            base
        } else {
            self.root.join(base)
        };
        // Strip the Windows `\\?\` prefix so the worktrees root is git-compatible
        // (`git worktree add` rejects it) and compares equal to non-canonicalized
        // joins of the same path. No-op on Unix.
        strip_extended_prefix(joined.canonicalize().unwrap_or_else(|_| normalize(&joined)))
    }

    /// Every filesystem path this project resolves to, labelled: its root, task DB,
    /// worktrees folder, any tool binary its config names, and each configured
    /// worktree (resolved against `user`). A host that must keep a project inside a
    /// boundary (a Test home) checks this one list, so a new path field is covered by
    /// adding it here.
    pub fn referenced_paths(&self, user: &UserConfig) -> Vec<(String, PathBuf)> {
        let mut out = vec![
            ("root".to_string(), self.root.clone()),
            ("task DB".to_string(), self.tasks.db_path.clone()),
            ("worktrees folder".to_string(), self.worktrees_root()),
        ];
        for (what, path) in [
            ("[claude] path", &self.claude.path),
            ("[codex] path", &self.codex.path),
            ("[antigravity] path", &self.antigravity.path),
            ("[cli] path", &self.cli.path),
        ] {
            if let Some(p) = path {
                out.push((what.to_string(), PathBuf::from(p)));
            }
        }
        if let Ok(worktrees) = Config::from_project(self.clone()).resolved_worktrees_with(user) {
            out.extend(
                worktrees
                    .into_iter()
                    .map(|w| (format!("worktree {}", w.name), w.path)),
            );
        }
        out
    }

    /// The name of the "main" worktree: the basename of the project root.
    pub fn main_worktree(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Resolve a worktree name to its directory. The main worktree (whose name is
    /// the project root's basename) is always the project root itself. For every
    /// other name, the matching effective entry's STORED path wins when present
    /// (the path git reports, which need not live under `worktrees_dir`);
    /// only a legacy/unmigrated entry (or a name not in the list) falls back to
    /// `worktrees_root().join(name)`, the legacy reconstruction.
    pub fn worktree_path(&self, name: &str) -> PathBuf {
        if name == self.main_worktree() {
            return self.root.clone();
        }
        if let Some(path) = self
            .worktree_entries()
            .into_iter()
            .find(|e| e.name == name)
            .and_then(|e| e.path)
        {
            return path;
        }
        self.worktrees_root().join(name)
    }

    /// Resolve the path to the GitHub sidecar SQLite file.
    ///
    /// Resolution order:
    /// 1. `[tasks.github] sidecar_path` if set — resolved against `root` when
    ///    relative (same convention as `db_path`).
    /// 2. Default: `<registry dir>/sidecars/<project-name>.db` under the stamped
    ///    [`PathRoots`] ([`PathRoots::sidecars_dir`]). This keeps the sidecar stable
    ///    even when the project working copy is not checked out locally (it lives next
    ///    to the user registry, not in the repo).
    ///
    /// Returns `None` only for the default when the config has no roots stamped.
    pub fn resolve_sidecar_path(&self) -> Option<PathBuf> {
        // Explicit override takes precedence.
        if let Some(gh) = &self.tasks.github {
            if let Some(explicit) = &gh.sidecar_path {
                let raw = expand_with(self.roots.as_ref(), &explicit.to_string_lossy());
                let joined = if raw.is_absolute() {
                    raw
                } else {
                    self.root.join(raw)
                };
                return Some(joined.canonicalize().unwrap_or(joined));
            }
        }

        // Default: place the sidecar next to the user registry under a
        // `sidecars/` subdirectory, keyed by project name.
        let roots = self.roots.as_ref()?;
        Some(
            roots
                .sidecars_dir()
                .join(format!("{}.db", self.project.name)),
        )
    }

    /// Build the default config for a fresh project rooted at `root` (name =
    /// `root`'s basename). The single source of truth for scaffolding, shared by
    /// the CLI's `config init` and the app's onboarding so they cannot drift: the task DB
    /// at `~/.keitora/<name>/shared/tasks.db` and the worktrees under `~/.keitora/<name>` (the
    /// user's home), the main
    /// worktree pre-listed, and the canonical retention defaults.
    pub fn scaffold(root: &Path) -> ProjectConfig {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project".to_string());
        let name = unreserved_project_name(&name, root);
        let worktrees_dir = format!("~/.keitora/{name}");
        let db_path = PathBuf::from(format!("~/.keitora/{name}/shared/tasks.db"));
        ProjectConfig {
            root: root.to_path_buf(),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: name.clone(),
                worktrees_dir: Some(worktrees_dir),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path,
                // The main worktree, name-only — its path is the project root, which
                // `worktree_path` maps directly (no stored path needed).
                worktrees: vec![WorktreeEntry::name_only(name)],
                archive_days: default_archive_days(),
                log_retention_days: default_log_retention_days(),
                backend: default_backend(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        }
    }

    /// Serialize to TOML and write `<root>/keitora.toml`. `root` is `#[serde(skip)]`,
    /// so the relative `db_path`/`worktrees_dir` are written as-is (not the
    /// canonicalized absolute form).
    pub fn write(&self) -> Result<(), ResolveError> {
        let path = self.root.join("keitora.toml");
        std::fs::write(&path, self.to_toml()?)
            .map_err(|e| ResolveError::Io(format!("writing {}: {e}", path.display())))
    }

    /// Serialize to TOML (relative paths preserved — see `write`).
    fn to_toml(&self) -> Result<String, ResolveError> {
        toml::to_string_pretty(self)
            .map_err(|e| ResolveError::Io(format!("serializing keitora.toml: {e}")))
    }

    /// Write a freshly scaffolded `keitora.toml`, appending a commented `[dispatch]`
    /// example so the feature is discoverable. Used ONLY at project creation
    /// (CLI `config init`, app onboarding) — never the generic `write`, which
    /// must not reintroduce a comment a user deleted nor clobber user comments on
    /// an ordinary rewrite. The hint is suppressed once real steps exist (they
    /// serialize as a real `[dispatch]` table instead).
    pub fn write_initial(&self) -> Result<(), ResolveError> {
        let path = self.root.join("keitora.toml");
        std::fs::write(&path, self.initial_text()?)
            .map_err(|e| ResolveError::Io(format!("writing {}: {e}", path.display())))
    }

    /// A new file's text: the config, and the `[dispatch]` hint while it has no steps.
    fn initial_text(&self) -> Result<String, ResolveError> {
        let mut text = self.to_toml()?;
        if self.dispatch.is_empty() {
            text.push_str(DISPATCH_SCAFFOLD_HINT);
        }
        Ok(text)
    }

    /// [`ProjectConfig::write_initial`]'s file, written only when `<root>/keitora.toml`
    /// doesn't exist yet; an existing file is never replaced. The text goes to a temporary
    /// file beside it first and a hard link gives it the real name (which fails if one
    /// appeared meanwhile), so the file is whole or absent. Where hard links aren't
    /// supported (FAT, some network shares) the file is created exclusively and written in
    /// place.
    pub fn write_initial_new(&self) -> Result<(), ResolveError> {
        use std::io::Write as _;
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = self.root.join("keitora.toml");
        let io = |e: std::io::Error| ResolveError::Io(format!("writing {}: {e}", path.display()));
        let text = self.initial_text()?;
        let tmp = self.root.join(format!(
            ".keitora.toml.new-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let linked = (|| {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::hard_link(&tmp, &path)
        })();
        let _ = std::fs::remove_file(&tmp);
        match linked {
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map_err(io)?;
                f.write_all(text.as_bytes()).map_err(io)
            }
            other => other.map_err(io),
        }
    }
}

/// Strip the Windows `\\?\` verbatim (extended-length) prefix that
/// `std::fs::canonicalize` adds. That prefix is rejected by `git` (e.g.
/// `git worktree add`) and makes a canonicalized path compare unequal to the
/// otherwise-identical non-canonicalized join. UNC verbatim paths (`\\?\UNC\…`)
/// are left intact. No-op on Unix / paths without the prefix.
pub fn strip_extended_prefix(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        let stripped = strip_extended_prefix_str(&s);
        if stripped.len() != s.len() {
            return PathBuf::from(stripped);
        }
    }
    p
}

/// Convert a path to its Windows 8.3 short form (no spaces), so it can be used
/// **bare** as the program in a `cmd.exe /C <path> …` line — cmd mishandles an
/// inner-quoted path, so a path containing a space (e.g. under
/// `C:\Users\First Last\…`) would otherwise be split by cmd. Falls back to the
/// input if the path doesn't exist or 8.3 is disabled on the volume. Identity on non-Windows.
#[cfg(windows)]
pub fn short_path(path: &str) -> String {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid null-terminated UTF-16 buffer for the duration of
    // both calls; the first sizes the output, the second fills it.
    let needed = unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), None) };
    if needed == 0 {
        return path.to_string();
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf)) };
    if written == 0 || written as usize >= buf.len() {
        return path.to_string();
    }
    String::from_utf16_lossy(&buf[..written as usize])
}

/// Identity on non-Windows (8.3 short paths are a Windows concept).
#[cfg(not(windows))]
pub fn short_path(path: &str) -> String {
    path.to_string()
}

/// String form of [`strip_extended_prefix`] — the **canonical** place for the
/// `\\?\`-strip rule. Other crates (the session cwd, the GUI's hook-command
/// builder) call this rather than re-deriving the surgery, so the UNC carve-out can
/// never silently drift. No-op off Windows / on a path without the prefix.
pub fn strip_extended_prefix_str(s: &str) -> String {
    #[cfg(windows)]
    {
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            if !stripped.starts_with("UNC\\") {
                return stripped.to_string();
            }
        }
    }
    s.to_string()
}

/// Lexically normalize a path (resolve `..`/`.` segments) without touching the
/// filesystem. Used when a path is not yet on disk so `canonicalize` would fail.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

/// Interpret `project_env` (`$KEITORA_PROJECT`, which the CLI reads: a path to a
/// `keitora.toml` or a directory containing one) and load it. Returns `Ok(None)` when it
/// is unset or empty, and an error (never a fall-through) when set but unloadable.
fn resolve_env_project(
    project_env: Option<&str>,
    roots: &PathRoots,
) -> Result<Option<ProjectConfig>, ResolveError> {
    match project_env {
        None | Some("") => Ok(None),
        Some(val) => ProjectConfig::load(Path::new(val), roots).map(Some),
    }
}

/// Walk up from `start`, at most 8 levels, returning the first directory that
/// contains a `keitora.toml`.
fn cwd_walk(start: &Path, roots: &PathRoots) -> Option<ProjectConfig> {
    let mut cur = start;
    for _ in 0..8 {
        let candidate = cur.join("keitora.toml");
        if candidate.exists() {
            if let Ok(cfg) = ProjectConfig::load(&candidate, roots) {
                return Some(cfg);
            }
        }
        match cur.parent() {
            Some(parent) => cur = parent,
            None => break,
        }
    }
    None
}

/// A comparison key for a filesystem path: canonicalized when possible (so
/// symlinks / trailing slashes don't cause false misses), falling back to the raw
/// path when canonicalization fails (e.g. the path no longer exists).
pub fn canonical_key(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Make a project `root` absolute and git-compatible: canonicalize (resolving
/// symlinks/`.`/`..`) and strip the Windows `\\?\` extended-length prefix that
/// `canonicalize` adds (`git` rejects it, and `worktrees_root`/`worktree_path`/
/// `db_path` + every `git -C <root>` call derive from this). No-op on Unix / paths
/// without the prefix. Shared by `load()` and `effective_config` so a scaffold-built
/// root equals a loaded one (canonical-key matching depends on it).
fn canonicalize_root(root: &Path) -> PathBuf {
    strip_extended_prefix(root.canonicalize().unwrap_or_else(|_| root.to_path_buf()))
}

/// Resolve a raw `db_path` against `root`: expand a leading `~`, resolve relative
/// paths against `root`, canonicalize when it already exists (else keep the joined
/// path so a fresh DB can still be created there), and strip the Windows
/// extended-length prefix. Shared by `load()` and `effective_config`/registry
/// overrides so a scaffold or registry `db_path` lands at the same absolute place
/// `load()` would produce.
fn normalize_db_path(raw: &Path, root: &Path, roots: Option<&PathRoots>) -> PathBuf {
    let expanded = expand_with(roots, &raw.to_string_lossy());
    // A relative path joins the canonical root, so a DB that doesn't exist yet resolves to the
    // same place it will once created (macOS `/var` is `/private/var`, for one).
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        canonicalize_root(root).join(expanded)
    };
    strip_extended_prefix(joined.canonicalize().unwrap_or(joined))
}

/// The effective worktree entries for a registered project: the per-machine
/// `ProjectRef.worktrees` wins when set (`Some`, even `Some([])`); otherwise the
/// committed `[tasks].worktrees` is the fallback. Carries name + path.
fn effective_worktrees(pref: &ProjectRef, pc: &ProjectConfig) -> Vec<WorktreeEntry> {
    pref.worktrees
        .clone()
        .unwrap_or_else(|| pc.tasks.worktrees.clone())
}

/// True when `cwd` is at or under `base`, comparing canonicalized keys so symlinks
/// / trailing slashes don't cause false misses (matches the write-path matching in
/// `set_project_worktrees_by_root`).
fn path_contains(base: &Path, cwd: &Path) -> bool {
    canonical_key(cwd).starts_with(canonical_key(base))
}

/// Stamp `cfg`'s effective worktree list from the registry when `cfg.root` matches
/// a registered project (canonical comparison). No-op otherwise — the `worktrees()`
/// accessor then falls back to the committed list. This is the single choke point
/// that keeps every resolution path (env, active, registry-match, cwd-walk) and the
/// direct-load call sites consistent.
pub fn stamp_from_registry(cfg: &mut ProjectConfig, registry: &UserConfig) {
    let key = canonical_key(&cfg.root);
    if let Some(pref) = registry
        .projects
        .values()
        .find(|p| canonical_key(&p.path) == key)
    {
        // Apply the FULL per-machine override set, not just worktrees — so
        // the resolution paths that load() + stamp (env `$KEITORA_PROJECT`, cwd-walk,
        // legacy migration) honor the same registry overrides `effective_config`
        // applies on the active-project / registry-match paths.
        apply_registry_overrides(cfg, pref);
        cfg.apply_registry_worktrees(pref);
    }
}

/// The project name Keitora reserves for its own utility sessions: no project may
/// resolve to it, so a project's sessions can never alias them.
pub const RESERVED_PROJECT_NAME: &str = "__keitora";

/// `name` as a project name: unchanged unless it is [`RESERVED_PROJECT_NAME`], which
/// becomes `root`'s folder name, or (when that is the reserved name too, or there is
/// none) the reserved name with a `-project` suffix.
pub fn unreserved_project_name(name: &str, root: &Path) -> String {
    if name != RESERVED_PROJECT_NAME {
        return name.to_string();
    }
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty() && n != RESERVED_PROJECT_NAME)
        .unwrap_or_else(|| format!("{RESERVED_PROJECT_NAME}-project"))
}

/// The name `pref` resolves to ([`effective_config`]'s `[project].name`), read cheaply:
/// its committed `keitora.toml`'s `[project].name` (a reserved one renamed as a load renames
/// it), else, with no file, the scaffold's name for its folder. Nothing else is resolved (no
/// worktrees, no paths), so a caller can pick the projects that may carry a name before
/// resolving those in full. `None` when it can't be told this way (a file that doesn't read
/// or names no project); never a name a full resolve wouldn't give.
pub fn quick_project_name(pref: &ProjectRef) -> Option<String> {
    #[derive(Deserialize)]
    struct File {
        project: Option<Meta>,
    }
    #[derive(Deserialize)]
    struct Meta {
        name: Option<String>,
    }
    let name = match std::fs::read_to_string(pref.path.join("keitora.toml")) {
        Ok(text) => {
            keitora_probe_counters::inc(keitora_probe_counters::Counter::TomlParse);
            toml::from_str::<File>(&text).ok()?.project?.name?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some(ProjectConfig::scaffold(&pref.path).project.name);
        }
        Err(_) => return None,
    };
    Some(unreserved_project_name(
        &name,
        &canonicalize_root(&pref.path),
    ))
}

/// Build the effective [`ProjectConfig`] for a registered project: load its
/// committed `keitora.toml` when present, else start from [`ProjectConfig::scaffold`];
/// then overlay each `Some(_)` per-machine override from the registry entry; then
/// stamp the effective worktree list. This is the single boundary that makes a
/// `keitora.toml` optional — every registry resolution path goes through it instead of
/// [`ProjectConfig::load`] directly.
///
/// The paths are taken as written, after the registry's overrides and before anything is
/// expanded: the scaffold's default task DB is only resolved when the registry names none.
/// `~` paths expand under `roots` (a file-less project's `~/.keitora/<name>` is under
/// their Keitora home), which the config keeps for the paths it resolves later.
pub fn effective_config(
    pref: &ProjectRef,
    roots: &PathRoots,
) -> Result<ProjectConfig, ResolveError> {
    let mut cfg = if pref.path.join("keitora.toml").exists() {
        ProjectConfig::load_raw(&pref.path)?
    } else {
        // File-less project: the scaffold's defaults, rooted as load() would root it.
        let mut c = ProjectConfig::scaffold(&pref.path);
        c.root = canonicalize_root(&pref.path);
        c
    };
    apply_raw_overrides(&mut cfg, pref);
    let worktrees = effective_worktrees(pref, &cfg);
    cfg.tasks.db_path = normalize_db_path(&cfg.tasks.db_path, &cfg.root, Some(roots));
    cfg.effective_worktrees = Some(worktrees);
    cfg.roots = Some(roots.clone());
    Ok(cfg)
}

/// [`effective_config`]'s worktree list alone: the registry entry's list when it has one,
/// else the committed list (the scaffold's for a file-less project). Needs no roots, since
/// no path in it is expanded.
pub(crate) fn effective_worktree_entries(
    pref: &ProjectRef,
) -> Result<Vec<WorktreeEntry>, ResolveError> {
    if let Some(list) = &pref.worktrees {
        return Ok(list.clone());
    }
    let cfg = if pref.path.join("keitora.toml").exists() {
        ProjectConfig::load_raw(&pref.path)?
    } else {
        ProjectConfig::scaffold(&pref.path)
    };
    Ok(effective_worktrees(pref, &cfg))
}

/// Overlay the registry entry's `Some(_)` setting overrides onto `cfg`, resolving a `db_path`
/// override as [`ProjectConfig::load`] would. Deliberately does NOT touch worktrees —
/// [`effective_worktrees`] owns that (preserving the `Some([])` "explicitly none" semantics).
fn apply_registry_overrides(cfg: &mut ProjectConfig, pref: &ProjectRef) {
    apply_raw_overrides(cfg, pref);
    if pref.db_path.is_some() {
        cfg.tasks.db_path = normalize_db_path(&cfg.tasks.db_path, &cfg.root, cfg.roots.as_ref());
    }
}

/// [`apply_registry_overrides`] with a `db_path` override left as written.
fn apply_raw_overrides(cfg: &mut ProjectConfig, pref: &ProjectRef) {
    if let Some(db) = &pref.db_path {
        cfg.tasks.db_path = db.clone();
    }
    if let Some(dir) = &pref.worktrees_dir {
        cfg.project.worktrees_dir = Some(dir.clone());
    }
    if let Some(d) = pref.archive_days {
        cfg.tasks.archive_days = d;
    }
    if let Some(d) = pref.log_retention_days {
        cfg.tasks.log_retention_days = d;
    }
    if let Some(steps) = &pref.dispatch_steps {
        cfg.dispatch.claude_steps = steps.clone();
    }
    if let Some(steps) = &pref.codex_dispatch_steps {
        cfg.dispatch.codex_steps = steps.clone();
    }
    if let Some(steps) = &pref.antigravity_dispatch_steps {
        cfg.dispatch.antigravity_steps = steps.clone();
    }
    if let Some(b) = &pref.diff_base {
        cfg.project.diff_base = Some(b.clone());
    }
}

/// Find a registered project whose root (or one of its worktrees) contains `cwd`.
fn registry_match(registry: &UserConfig, cwd: &Path, roots: &PathRoots) -> Option<ProjectConfig> {
    for pref in registry.projects.values() {
        // Build the effective config once per entry; a broken/unreadable committed
        // file is skipped, not fatal. A file-less entry resolves via scaffold
        // defaults (no longer skipped), so cwd-walk can match it too.
        let Ok(cfg) = effective_config(pref, roots) else {
            continue;
        };
        // Direct: cwd is inside the project root.
        if path_contains(&pref.path, cwd) {
            return Some(cfg);
        }
        // Worktrees: cwd is inside one of the project's linked worktrees.
        // Resolve each name through `worktree_path`, which prefers the entry's
        // STORED path and only falls back to the `worktrees_dir`
        // reconstruction for legacy/unmigrated entries — so a scattered worktree
        // whose real path is persisted is matched even when it lives nowhere near
        // `worktrees_dir`.
        if cfg
            .worktrees()
            .iter()
            .any(|wt| path_contains(&cfg.worktree_path(wt), cwd))
        {
            return Some(cfg);
        }
    }
    None
}

/// The directory to start a cwd walk from: the git toplevel, else `current_dir`.
fn cwd_start() -> PathBuf {
    git_toplevel().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// CLI entry point: registry-first resolution against the registry under `roots`.
///
/// Order: `project_env` (the CLI's `$KEITORA_PROJECT`) → registry-match → cwd-walk →
/// `NotFound`.
pub fn resolve(
    roots: &PathRoots,
    project_env: Option<&str>,
) -> Result<ProjectConfig, ResolveError> {
    resolve_in(roots, project_env, &cwd_start())
}

/// Registry-first resolution starting from an explicit dir. Takes `cwd` as a
/// parameter (instead of reading the process cwd) so tests are hermetic and
/// never mutate process-global state.
///
/// The registry is consulted *before* the cwd-walk so that when `cwd` is inside
/// a registered project's linked worktree, the config is rooted at the project's
/// *main* checkout — where the committed relative `db_path`/`worktrees_dir`
/// resolve correctly. A bare cwd-walk would instead root the config at the
/// worktree and resolve those relative paths against it, doubling the path (e.g.
/// `…/keitora-worktrees/keitora-worktrees/shared/tasks.db`). The cwd-walk remains as a
/// fallback for projects that are present on disk but not yet registered.
fn resolve_in(
    roots: &PathRoots,
    project_env: Option<&str>,
    cwd: &Path,
) -> Result<ProjectConfig, ResolveError> {
    let registry_path = roots.registry_path();
    let registry = UserConfig::load_from(&registry_path)?;

    if let Some(mut cfg) = resolve_env_project(project_env, roots)? {
        stamp_from_registry(&mut cfg, &registry);
        return Ok(cfg);
    }

    if let Some(cfg) = registry_match(&registry, cwd, roots) {
        return Ok(cfg); // already stamped inside registry_match
    }

    if let Some(mut cfg) = cwd_walk(cwd, roots) {
        stamp_from_registry(&mut cfg, &registry);
        return Ok(cfg);
    }

    // Legacy fallback (one-release window): no keitora.toml found anywhere, but a
    // legacy task-config.json exists → migrate it to a committed keitora.toml,
    // emit the deprecation warning, and return the new config. Idempotent: a
    // pre-existing keitora.toml short-circuits inside the migration.
    if let Some(legacy_path) = crate::migration::find_legacy_config_from(cwd) {
        if legacy_path.exists() {
            return crate::migration::migrate_legacy(&registry_path, &legacy_path, roots)
                .map(|(mut cfg, _wrote)| {
                    stamp_from_registry(&mut cfg, &registry);
                    cfg
                })
                .map_err(|e| ResolveError::Io(e.to_string()));
        }
    }

    Err(ResolveError::NotFound)
}

// ---------------------------------------------------------------------------
// CLI binary resolution + discovery
// ---------------------------------------------------------------------------

/// Select the per-CLI [`ProviderConfig`] on a [`ProjectConfig`] by [`CliKind`].
pub fn project_provider(project: &ProjectConfig, cli: CliKind) -> &ProviderConfig {
    match cli {
        CliKind::Claude => &project.claude,
        CliKind::Codex => &project.codex,
        CliKind::Antigravity => &project.antigravity,
    }
}

/// Mutable [`project_provider`].
pub fn project_provider_mut(project: &mut ProjectConfig, cli: CliKind) -> &mut ProviderConfig {
    match cli {
        CliKind::Claude => &mut project.claude,
        CliKind::Codex => &mut project.codex,
        CliKind::Antigravity => &mut project.antigravity,
    }
}

/// Select the per-CLI [`ProviderConfig`] on a [`UserConfig`] by [`CliKind`].
pub fn user_provider(user: &UserConfig, cli: CliKind) -> &ProviderConfig {
    match cli {
        CliKind::Claude => &user.claude,
        CliKind::Codex => &user.codex,
        CliKind::Antigravity => &user.antigravity,
    }
}

/// Mutable [`user_provider`].
pub fn user_provider_mut(user: &mut UserConfig, cli: CliKind) -> &mut ProviderConfig {
    match cli {
        CliKind::Claude => &mut user.claude,
        CliKind::Codex => &mut user.codex,
        CliKind::Antigravity => &mut user.antigravity,
    }
}

/// The effective CLI for a worktree: the worktree entry's explicit `cli`
/// wins, then the user-level `default_cli`, then the hardcoded [`CliKind::Claude`].
/// Takes no `project` argument — there is no project-level default in this design.
pub fn resolve_cli(worktree: Option<&WorktreeEntry>, user: &UserConfig) -> CliKind {
    worktree
        .and_then(|w| w.cli)
        .or(user.default_cli)
        .unwrap_or(CliKind::Claude)
}

/// The effective executable path for `cli`: a project override wins over
/// the user-level default. `None` means nothing is configured (the caller should
/// discover via [`discover_cli`]).
pub fn resolve_provider_path(
    cli: CliKind,
    project: Option<&ProjectConfig>,
    user: &UserConfig,
) -> Option<String> {
    project
        .and_then(|p| project_provider(p, cli).path.clone())
        .or_else(|| user_provider(user, cli).path.clone())
}

/// The effective autonomy flag for `cli`: a project `autonomy` override
/// (either `true` or an explicit `false`) wins over the user-level default. Unset
/// at both levels resolves to `false`. Generalizes `resolve_skip_permissions`.
pub fn resolve_autonomy(cli: CliKind, project: Option<&ProjectConfig>, user: &UserConfig) -> bool {
    project
        .and_then(|p| project_provider(p, cli).autonomy)
        .or(user_provider(user, cli).autonomy)
        .unwrap_or(false)
}

/// The effective `--dangerously-skip-permissions` flag: a project
/// `[claude] skip_permissions`/`autonomy` override (either `true` or an explicit
/// `false`) wins over the user-level default. Unset at both levels resolves to
/// `false`. Thin wrapper over [`resolve_autonomy`] for `CliKind::Claude`.
pub fn resolve_skip_permissions(project: Option<&ProjectConfig>, user: &UserConfig) -> bool {
    resolve_autonomy(CliKind::Claude, project, user)
}

/// The configured override path for the `keitora` CLI, if any: a project `[cli].path`
/// wins over the user-level default. `~` is expanded under `roots`. `None` means no
/// override is configured — the caller should fall back to a local build and then
/// the `keitora` on `PATH`. Override-only by design, as [`resolve_provider_path`] is (PATH
/// discovery is the Run settings' tool discovery's).
pub fn resolve_keitora_path(
    project: Option<&ProjectConfig>,
    user: &UserConfig,
    roots: &PathRoots,
) -> Option<String> {
    project
        .and_then(|p| p.cli.path.clone())
        .or_else(|| user.cli.path.clone())
        .map(|s| roots.expand_tilde(&s).to_string_lossy().into_owned())
}

// ---------------------------------------------------------------------------
// Back-compat shim — the legacy `Config` public API
// ---------------------------------------------------------------------------

/// Back-compat view over a [`ProjectConfig`], preserving the old `Config` API so
/// existing consumers keep compiling unchanged.
#[derive(Debug, Clone)]
pub struct Config {
    pub db_path: String,
    pub archive_days: i64,
    pub log_retention_days: i64,
    pub worktrees: Vec<String>,
    /// The underlying project config, used by the path accessors.
    project: ProjectConfig,
}

impl Config {
    /// Build a legacy `Config` view from a resolved `ProjectConfig`.
    pub fn from_project(pc: ProjectConfig) -> Config {
        Config {
            db_path: pc.tasks.db_path.to_string_lossy().into_owned(),
            archive_days: pc.tasks.archive_days,
            log_retention_days: pc.tasks.log_retention_days,
            worktrees: pc.worktrees(),
            project: pc,
        }
    }

    /// The underlying resolved [`ProjectConfig`]. Lets callers derive
    /// project-scoped values (e.g. the `[cli].path` override) that match the
    /// project this `Config` was resolved from.
    pub fn project_config(&self) -> &ProjectConfig {
        &self.project
    }

    /// The backend kind from `[tasks] backend`. Returns `"sqlite"` when the
    /// field is absent (the serde default), which is always the case for existing
    /// `keitora.toml` files that have not been explicitly set.
    pub fn backend(&self) -> String {
        self.project.tasks.backend.clone()
    }

    /// The directory that contains the worktrees. Returns `Result` for API
    /// compatibility with the previous shim (this no longer fails in practice).
    pub fn worktrees_root(&self) -> crate::Result<PathBuf> {
        Ok(self.project.worktrees_root())
    }

    /// Resolve a worktree name to its directory. The main worktree (the project
    /// root's basename) maps to the project root; others live under the
    /// worktrees root.
    pub fn worktree_path(&self, name: &str) -> crate::Result<PathBuf> {
        Ok(self.project.worktree_path(name))
    }

    /// The main worktree's path — the project root, where the committed
    /// `keitora.toml` and the built `task` binary live. Replaces the old
    /// `worktree_path(MAIN_WORKTREE)` call now that the constant is gone.
    pub fn main_worktree_path(&self) -> PathBuf {
        self.project.root.clone()
    }

    /// Each worktree with its path, on-disk status and agent CLI; `user` (the registry,
    /// already loaded) gives the `default_cli` fallback.
    pub fn resolved_worktrees_with(
        &self,
        user: &UserConfig,
    ) -> crate::Result<Vec<ResolvedWorktree>> {
        // Iterate the full `WorktreeEntry` list (not just names) so each entry's
        // registry-only `cli` is available for `resolve_cli`.
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for entry in self.project.worktree_entries() {
            if !seen.insert(entry.name.clone()) {
                continue; // duplicate name — keep first
            }
            let path = self.worktree_path(&entry.name)?;
            let status = classify_worktree(&path);
            let cli = resolve_cli(Some(&entry), user);
            out.push(ResolvedWorktree {
                name: entry.name,
                path,
                status,
                cli,
            });
        }
        Ok(out)
    }
}

/// Classify a worktree directory: exists? → is a dir? → is a git repo/worktree?
/// (Both a normal repo's `.git` dir and a linked worktree's `.git` file count.)
pub fn classify_worktree(path: &Path) -> WorktreeStatus {
    if !path.exists() {
        WorktreeStatus::Missing
    } else if !path.is_dir() {
        WorktreeStatus::NotDir
    } else if !path.join(".git").exists() {
        WorktreeStatus::NotGit
    } else {
        WorktreeStatus::Available
    }
}

/// Best-effort current worktree name: basename of the git toplevel, else
/// `"unknown"`. Used by the CLI to derive the acting worktree.
pub fn current_worktree() -> String {
    worktree_name_of(git_toplevel())
}

/// [`current_worktree`] as seen from `dir` instead of the process cwd.
pub fn current_worktree_in(dir: &Path) -> String {
    worktree_name_of(git_toplevel_in(Some(dir)))
}

fn worktree_name_of(toplevel: Option<PathBuf>) -> String {
    if let Some(root) = toplevel {
        if let Some(name) = root.file_name() {
            return name.to_string_lossy().into_owned();
        }
    }
    "unknown".to_string()
}

/// `git rev-parse --show-toplevel`, run in the current process cwd. Exported so
/// the CLI can resolve its own project root without re-implementing it.
pub fn git_toplevel() -> Option<PathBuf> {
    git_toplevel_in(None)
}

/// A branch-name-safe slug for the current git user: `git config user.name`'s
/// first whitespace word, lowercased, with spaces collapsed to hyphens. Falls
/// back to `"llm"` on an empty/missing name or a git failure. Used to derive the
/// `llm/<user>/<repo>/<name>` branch when creating a worktree.
pub fn git_user_slug() -> String {
    let slug = git_command()
        .args(["config", "user.name"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .and_then(|name| name.split_whitespace().next().map(str::to_string))
        .map(|word| word.to_lowercase().replace(' ', "-"))
        .unwrap_or_default();
    if slug.is_empty() {
        "llm".to_string()
    } else {
        slug
    }
}

/// `git rev-parse --show-toplevel`, run in `dir` (or the process cwd when `None`).
pub(crate) fn git_toplevel_in(dir: Option<&Path>) -> Option<PathBuf> {
    let mut cmd = git_command();
    cmd.args(["rev-parse", "--show-toplevel"]);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::EnvOverride;
    use crate::TempRoots;
    use tempfile::TempDir;

    #[test]
    fn diff_base_toml_roundtrip_all_variants() {
        for base in [
            DiffBase::Auto,
            DiffBase::Ref {
                name: "origin/release-5.2".into(),
            },
            DiffBase::Upstream,
            DiffBase::ForkPoint {
                parent: "develop".into(),
            },
        ] {
            let meta = ProjectMeta {
                name: "p".into(),
                worktrees_dir: None,
                base_branch: None,
                diff_base: Some(base.clone()),
            };
            let text = toml::to_string_pretty(&meta).unwrap();
            let back: ProjectMeta = toml::from_str(&text).unwrap();
            assert_eq!(back.diff_base, Some(base), "toml round-trip for {text}");
        }
    }

    #[test]
    fn diff_base_json_is_camelcase_internally_tagged() {
        let j = serde_json::to_value(DiffBase::ForkPoint {
            parent: "main".into(),
        })
        .unwrap();
        assert_eq!(j["kind"], "forkPoint");
        assert_eq!(j["parent"], "main");
        // and parses back
        let back: DiffBase = serde_json::from_value(j).unwrap();
        assert_eq!(
            back,
            DiffBase::ForkPoint {
                parent: "main".into()
            }
        );

        let r: DiffBase = serde_json::from_str(r#"{"kind":"ref","name":"x"}"#).unwrap();
        assert_eq!(r, DiffBase::Ref { name: "x".into() });
    }

    #[test]
    fn diff_base_defaults_to_auto_when_absent() {
        // A [project] table with no diff_base key parses to None → resolves to Auto.
        let meta: ProjectMeta = toml::from_str("name = \"p\"\n").unwrap();
        assert_eq!(meta.diff_base, None);
        assert_eq!(DiffBase::default(), DiffBase::Auto);
    }

    #[test]
    fn diff_base_precedence_worktree_over_project_over_auto() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("p");
        write_project(&project, "p", &["p", "feat"], "../wt");
        let mut pc = ProjectConfig::load(&project, &roots).unwrap();

        // No config anywhere → Auto.
        assert_eq!(pc.diff_base(Some("feat")), DiffBase::Auto);
        assert_eq!(pc.diff_base(None), DiffBase::Auto);

        // Project default set → applies to any worktree without an override.
        pc.project.diff_base = Some(DiffBase::Upstream);
        assert_eq!(pc.diff_base(Some("feat")), DiffBase::Upstream);
        assert_eq!(pc.diff_base(None), DiffBase::Upstream);

        // Per-worktree override wins over the project default.
        pc.effective_worktrees = Some(vec![
            WorktreeEntry::name_only("p"),
            WorktreeEntry {
                diff_base: Some(DiffBase::Ref {
                    name: "origin/x".into(),
                }),
                ..WorktreeEntry::name_only("feat")
            },
        ]);
        assert_eq!(
            pc.diff_base(Some("feat")),
            DiffBase::Ref {
                name: "origin/x".into()
            }
        );
        // A different worktree with no override still sees the project default.
        assert_eq!(pc.diff_base(Some("p")), DiffBase::Upstream);
    }

    #[test]
    fn worktree_entry_with_diff_base_roundtrips_as_table() {
        let entry = WorktreeEntry {
            diff_base: Some(DiffBase::ForkPoint {
                parent: "main".into(),
            }),
            ..WorktreeEntry::name_only("feat")
        };
        // diff_base alone forces the table form (not a bare string).
        let text = toml::to_string(&entry).unwrap();
        assert!(text.contains("diff_base"), "expected table form: {text}");
        let back: WorktreeEntry = toml::from_str(&text).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn merge_worktree_registry_fields_carries_forward_diff_base() {
        let old = vec![WorktreeEntry {
            diff_base: Some(DiffBase::Upstream),
            ..WorktreeEntry::new("feat", "/tmp/feat")
        }];
        // Incoming has the path but no diff_base (e.g. a plain worktree-list refresh).
        let incoming = vec![WorktreeEntry::new("feat", "/tmp/feat")];
        let merged = merge_worktree_registry_fields(Some(&old), &incoming);
        assert_eq!(merged[0].diff_base, Some(DiffBase::Upstream));
    }

    #[test]
    fn settings_patch_sets_and_clears_diff_base() {
        let mut pref = ProjectRef::new(PathBuf::from("/tmp/p"));
        // Set.
        ProjectSettingsPatch {
            diff_base: Some(Some(DiffBase::Upstream)),
            ..Default::default()
        }
        .apply_to(&mut pref);
        assert_eq!(pref.diff_base, Some(DiffBase::Upstream));
        // None → unchanged.
        ProjectSettingsPatch::default().apply_to(&mut pref);
        assert_eq!(pref.diff_base, Some(DiffBase::Upstream));
        // Some(None) → clear.
        ProjectSettingsPatch {
            diff_base: Some(None),
            ..Default::default()
        }
        .apply_to(&mut pref);
        assert_eq!(pref.diff_base, None);
    }

    #[test]
    fn set_worktree_diff_base_sets_clears_and_materializes() {
        let root = PathBuf::from("/code/acme");
        let mut reg = UserConfig::default();
        reg.register("acme", root.clone());
        // Registry list still None → effective list comes from `current` (committed fallback).
        let current = vec![
            WorktreeEntry::new("acme", "/code/acme"),
            WorktreeEntry::new("feat", "/code/acme-wt/feat"),
        ];

        // Set an override on `feat` → list materializes with the override stamped.
        let matched =
            reg.set_worktree_diff_base_by_root(&root, "feat", Some(DiffBase::Upstream), &current);
        assert!(matched);
        let list = reg.projects["acme"].worktrees.as_ref().unwrap();
        let feat = list.iter().find(|e| e.name == "feat").unwrap();
        assert_eq!(feat.diff_base, Some(DiffBase::Upstream));
        // The other entry is preserved, without an override.
        assert_eq!(
            list.iter().find(|e| e.name == "acme").unwrap().diff_base,
            None
        );

        // Clear it → back to None (the carry-forward merge would have kept it; this must not).
        reg.set_worktree_diff_base_by_root(&root, "feat", None, &current);
        let feat = reg.projects["acme"]
            .worktrees
            .as_ref()
            .unwrap()
            .iter()
            .find(|e| e.name == "feat")
            .unwrap()
            .clone();
        assert_eq!(
            feat.diff_base, None,
            "clearing must actually clear the override"
        );
    }

    /// The `_by_root` mutators only change the value: the registry reaches disk through
    /// `update_at` on a named file, and only when a project matched.
    #[test]
    fn a_by_root_write_persists_through_update_at_only_when_matched() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("keitora.toml");
        let root = PathBuf::from("/code/acme");
        let mut reg = UserConfig::default();
        reg.register("acme", root.clone());
        reg.save_to(&file).unwrap();
        let before = std::fs::read(&file).unwrap();
        let current = vec![WorktreeEntry::new("feat", "/code/acme-wt/feat")];

        let unmatched = UserConfig::update_at(&file, |u| {
            u.set_worktree_diff_base_by_root(Path::new("/code/other"), "feat", None, &current)
                .then_some(())
        })
        .unwrap();
        assert_eq!(unmatched, None);
        assert_eq!(std::fs::read(&file).unwrap(), before, "nothing saved");

        let matched = UserConfig::update_at(&file, |u| {
            u.set_worktree_diff_base_by_root(&root, "feat", Some(DiffBase::Upstream), &current)
                .then_some(())
        })
        .unwrap();
        assert_eq!(matched, Some(()));
        let saved = UserConfig::load_from(&file).unwrap();
        let feat = &saved.projects["acme"].worktrees.as_ref().unwrap()[0];
        assert_eq!(feat.diff_base, Some(DiffBase::Upstream));
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            leftovers,
            ["keitora.toml"],
            "only the named file was written"
        );
    }

    fn two_projects(tmp: &TempDir) -> (UserConfig, PathBuf, PathBuf) {
        let a = tmp.path().join("proj-a");
        let b = tmp.path().join("proj-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut reg = UserConfig::default();
        reg.register("key-one", a.clone());
        reg.register("key-two", b.clone());
        (reg, a, b)
    }

    #[test]
    fn project_config_by_name_matches_resolved_name_not_registry_key() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let (reg, _a, b) = two_projects(&tmp);
        let found = reg.project_config_by_name("proj-b", &roots).unwrap();
        assert_eq!(canonical_key(&found.root), canonical_key(&b));
        assert!(reg.project_config_by_name("key-two", &roots).is_none());
    }

    #[test]
    fn project_config_by_name_unknown_is_none() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let (reg, _, _) = two_projects(&tmp);
        assert!(reg.project_config_by_name("nope", &roots).is_none());
        assert!(UserConfig::default()
            .project_config_by_name("nope", &roots)
            .is_none());
    }

    #[test]
    fn project_config_by_name_skips_unresolvable_entries() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let (mut reg, _a, _b) = two_projects(&tmp);
        let bad = tmp.path().join("bad");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("keitora.toml"), "this is = not [valid toml").unwrap();
        reg.register("aaa-bad", bad);
        assert!(reg.project_config_by_name("proj-a", &roots).is_some());
    }

    /// Registry with one project at `/code/acme` and its effective worktree list.
    fn provider_fixture() -> (UserConfig, PathBuf, Vec<WorktreeEntry>) {
        let root = PathBuf::from("/code/acme");
        let mut reg = UserConfig::default();
        reg.register("acme", root.clone());
        let current = vec![
            WorktreeEntry::new("acme", "/code/acme"),
            WorktreeEntry::new("feat", "/code/acme-wt/feat"),
        ];
        (reg, root, current)
    }

    fn entry_of<'a>(reg: &'a UserConfig, project: &str, name: &str) -> &'a WorktreeEntry {
        reg.projects[project]
            .worktrees
            .as_ref()
            .unwrap()
            .iter()
            .find(|e| e.name == name)
            .unwrap()
    }

    /// `reg` as it reads back after being saved to a file in `dir`.
    fn round_trip(reg: &UserConfig, dir: &TempDir) -> UserConfig {
        let file = dir.path().join("keitora.toml");
        reg.save_to(&file).unwrap();
        UserConfig::load_from(&file).unwrap()
    }

    #[test]
    fn provider_state_set_writes_cli_and_thread() {
        let (mut reg, root, mut current) = provider_fixture();
        current[1].claude_session_id = Some("sess-1".into());
        let matched = reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        assert!(matched);
        let e = entry_of(&reg, "acme", "feat");
        assert_eq!(e.cli, Some(CliKind::Codex));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thr-1"));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn provider_state_clear_survives_the_merge() {
        let tmp = TempDir::new().unwrap();
        let (mut reg, root, mut current) = provider_fixture();
        current[1].codex_thread_id = Some("old".into());
        reg.projects.get_mut("acme").unwrap().worktrees = Some(current.clone());
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Clear),
            &current,
        );
        let reloaded = round_trip(&reg, &tmp);
        assert_eq!(entry_of(&reloaded, "acme", "feat").codex_thread_id, None);
    }

    #[test]
    fn provider_state_keep_leaves_both_ids() {
        let (mut reg, root, mut current) = provider_fixture();
        current[1].codex_thread_id = Some("thr-1".into());
        current[1].claude_session_id = Some("sess-1".into());
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Claude,
            ProviderIds::keep(),
            &current,
        );
        let e = entry_of(&reg, "acme", "feat");
        assert_eq!(e.cli, Some(CliKind::Claude));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thr-1"));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn provider_state_fresh_leaves_claude_session_id() {
        let (mut reg, root, mut current) = provider_fixture();
        current[1].codex_thread_id = Some("thr-1".into());
        current[1].claude_session_id = Some("sess-1".into());
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Clear),
            &current,
        );
        let e = entry_of(&reg, "acme", "feat");
        assert_eq!(e.codex_thread_id, None);
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn provider_state_creates_missing_entry_from_current() {
        let (mut reg, root, current) = provider_fixture();
        reg.projects.get_mut("acme").unwrap().worktrees =
            Some(vec![WorktreeEntry::new("acme", "/code/acme")]);
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        let e = entry_of(&reg, "acme", "feat");
        assert_eq!(e.path, Some(PathBuf::from("/code/acme-wt/feat")));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thr-1"));
    }

    #[test]
    fn provider_state_preserves_path_and_diff_base() {
        let (mut reg, root, mut current) = provider_fixture();
        current[1].diff_base = Some(DiffBase::Upstream);
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        let e = entry_of(&reg, "acme", "feat");
        assert_eq!(e.path, Some(PathBuf::from("/code/acme-wt/feat")));
        assert_eq!(e.diff_base, Some(DiffBase::Upstream));
    }

    #[test]
    fn provider_state_unknown_root_returns_false_and_changes_nothing() {
        let (mut reg, _root, current) = provider_fixture();
        let matched = reg.set_worktree_provider_state_by_root(
            Path::new("/code/other"),
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        assert!(!matched);
        assert!(reg.projects["acme"].worktrees.is_none());
    }

    #[test]
    fn provider_state_updates_only_the_named_worktree() {
        let (mut reg, root, current) = provider_fixture();
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        let other = entry_of(&reg, "acme", "acme");
        assert_eq!(other.cli, None);
        assert_eq!(other.codex_thread_id, None);
    }

    #[test]
    fn provider_state_non_active_project() {
        let mut reg = UserConfig::default();
        reg.register("a", PathBuf::from("/code/a"));
        reg.register("b", PathBuf::from("/code/b"));
        reg.set_active("a");
        let current = vec![WorktreeEntry::new("wt", "/code/b-wt/wt")];
        reg.set_worktree_provider_state_by_root(
            Path::new("/code/b"),
            "wt",
            CliKind::Codex,
            ProviderIds::keep().with(CliKind::Codex, FieldIntent::Set("thr-1".into())),
            &current,
        );
        assert_eq!(
            entry_of(&reg, "b", "wt").codex_thread_id.as_deref(),
            Some("thr-1")
        );
        assert!(reg.projects["a"].worktrees.is_none());
    }

    #[test]
    fn reregister_different_path_clears_diff_base_override() {
        let mut uc = UserConfig::default();
        uc.register("p", PathBuf::from("/tmp/a"));
        uc.projects.get_mut("p").unwrap().diff_base = Some(DiffBase::Upstream);
        // Same name, different path → overrides reset.
        uc.register("p", PathBuf::from("/tmp/b"));
        assert_eq!(uc.projects["p"].diff_base, None);
    }

    /// Write a minimal valid ProjectConfig TOML to `<dir>/keitora.toml`.
    fn write_project(dir: &Path, name: &str, worktrees: &[&str], worktrees_dir: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let wts = worktrees
            .iter()
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let text = format!(
            "[project]\nname = \"{name}\"\nworktrees_dir = \"{worktrees_dir}\"\n\n\
             [tasks]\ndb_path = \"shared/tasks.db\"\nworktrees = [{wts}]\n"
        );
        std::fs::write(dir.join("keitora.toml"), text).unwrap();
    }

    // --- Unit 1: Resolution order ($KEITORA_PROJECT > registry > cwd-walk) ---

    #[test]
    fn resolution_order_respects_priority() {
        let roots = crate::TempRoots::new();

        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let project_a = root.join("project_a");
        let project_b = root.join("project_b");
        write_project(&project_a, "project_a", &[], "../a-worktrees");
        write_project(&project_b, "project_b", &[], "../b-worktrees");
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        // Registry points only at project_b. The user registry is the roots', so the
        // test never reads real machine state (hermetic).
        let reg_path = roots.registry_path();
        let mut reg = UserConfig::default();
        reg.register("b", project_b.clone());
        reg.save_to(&reg_path).unwrap();

        // 1. The project env ($KEITORA_PROJECT) wins over everything (even a cwd inside
        // project_b).
        assert_eq!(
            resolve_in(&roots, project_a.to_str(), &project_b)
                .unwrap()
                .project
                .name,
            "project_a"
        );

        // 2. registry-match (now ahead of cwd-walk): a cwd inside the registered
        // project_b resolves via the registry.
        assert_eq!(
            resolve_in(&roots, None, &project_b).unwrap().project.name,
            "project_b"
        );

        // 3. cwd-walk fallback: project_a is NOT registered, so a cwd inside it
        // falls through past the registry to the cwd-walk, which finds
        // project_a's own keitora.toml.
        assert_eq!(
            resolve_in(&roots, None, &project_a).unwrap().project.name,
            "project_a"
        );

        // 4. no env, a cwd with no keitora.toml not inside any registered project →
        // NotFound. The hermetic registry only knows project_b, and `empty` is
        // outside it.
        let err = resolve_in(&roots, None, &empty).unwrap_err();
        assert!(matches!(err, ResolveError::NotFound), "got {err:?}");
    }

    // --- Unit 2: Registry round-trip ---

    #[test]
    fn registry_save_replaces_atomically_without_leftovers() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("keitora");
        let path = dir.join("keitora.toml");

        let mut first = UserConfig::default();
        first.register("proj", PathBuf::from("/Users/x/code/proj"));
        first.set_active("proj");
        first.save_to(&path).unwrap();

        // A second save replaces the first in place.
        let mut second = UserConfig::default();
        second.register("proj", PathBuf::from("/Users/x/code/proj"));
        second.register("other-proj", PathBuf::from("/Users/x/code/other-proj"));
        second.set_active("other-proj");
        second.save_to(&path).unwrap();

        let loaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(loaded.active.as_deref(), Some("other-proj"));
        assert_eq!(loaded.projects.len(), 2);

        // Only the registry itself is left: the temp file was renamed away.
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["keitora.toml".to_string()]);
    }

    #[test]
    fn write_initial_new_creates_the_file_once_and_never_replaces_one() {
        let tmp = TempDir::new().unwrap();
        let mut pc = ProjectConfig::scaffold(tmp.path());
        pc.claude.path = Some("/usr/bin/claude".into());
        pc.write_initial_new().unwrap();
        let path = tmp.path().join("keitora.toml");
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(first.contains("/usr/bin/claude"), "{first}");
        assert!(first.contains(DISPATCH_SCAFFOLD_HINT.trim()), "{first}");
        // A second write is refused and leaves the file as it was, with no temp file behind.
        pc.claude.path = Some("/elsewhere/claude".into());
        assert!(pc.write_initial_new().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        let left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("keitora.toml")]);
    }

    #[test]
    fn write_atomic_concurrent_writers_never_tear_the_file() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora.toml");
        let a = "a".repeat(64 * 1024);
        let b = "b".repeat(64 * 1024);
        std::thread::scope(|s| {
            for body in [&a, &b] {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, body.as_bytes()).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text == a || text == b, "torn write: {} bytes", text.len());
        let names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["keitora.toml".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_follows_a_symlink_and_keeps_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let real = tmp.path().join("dotfiles/keitora.toml");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.path().join("keitora.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        write_atomic(&link, b"new").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn write_atomic_cleans_up_when_the_rename_fails() {
        let tmp = TempDir::new().unwrap();
        // The target is a non-empty directory, so renaming a file over it fails.
        let target = tmp.path().join("occupied");
        std::fs::create_dir_all(target.join("child")).unwrap();

        assert!(write_atomic(&target, b"x").is_err());
        let names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["occupied".to_string()]);
    }

    #[test]
    fn registry_round_trips() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");

        let mut cfg = UserConfig::default();
        cfg.register("keitora", PathBuf::from("/Users/x/code/keitora"));
        cfg.register("myapp", PathBuf::from("/Users/x/code/myapp"));
        cfg.set_active("keitora");
        cfg.save_to(&path).unwrap();

        let loaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(loaded.active.as_deref(), Some("keitora"));
        assert_eq!(loaded.projects.len(), 2);
        assert_eq!(
            loaded.projects["keitora"].path,
            PathBuf::from("/Users/x/code/keitora")
        );

        // active = None round-trips as absent.
        let mut none_cfg = UserConfig::default();
        none_cfg.register("keitora", PathBuf::from("/Users/x/code/keitora"));
        let none_path = tmp.path().join("keitora/none.toml");
        none_cfg.save_to(&none_path).unwrap();
        let loaded = UserConfig::load_from(&none_path).unwrap();
        assert!(loaded.active.is_none());
    }

    // --- Project display order ---

    fn registry_of(keys: &[&str]) -> UserConfig {
        let mut cfg = UserConfig::default();
        for k in keys {
            cfg.register(k, PathBuf::from(format!("/code/{k}")));
        }
        cfg
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn project_order_empty_is_alphabetical() {
        let cfg = registry_of(&["zeta", "alpha", "mid"]);
        assert_eq!(
            cfg.ordered_project_names(),
            strings(&["alpha", "mid", "zeta"])
        );
    }

    #[test]
    fn project_order_ignores_stale_and_duplicate_entries() {
        let mut cfg = registry_of(&["a", "b", "c"]);
        cfg.project_order = strings(&["c", "gone", "a", "c"]);
        assert_eq!(cfg.ordered_project_names(), strings(&["c", "a", "b"]));
    }

    #[test]
    fn project_order_appends_newly_registered_projects() {
        let mut cfg = registry_of(&["b", "a"]);
        cfg.set_project_order(strings(&["b", "a"]));
        cfg.register("d", PathBuf::from("/code/d"));
        cfg.register("c", PathBuf::from("/code/c"));
        assert_eq!(cfg.ordered_project_names(), strings(&["b", "a", "c", "d"]));
    }

    #[test]
    fn set_project_order_accepts_a_permutation() {
        let mut cfg = registry_of(&["a", "b", "c"]);
        cfg.set_project_order(strings(&["c", "a", "b"]));
        assert_eq!(cfg.project_order, strings(&["c", "a", "b"]));
        assert_eq!(cfg.ordered_project_names(), strings(&["c", "a", "b"]));
    }

    #[test]
    fn set_project_order_ignores_unknown_and_duplicate_keys() {
        let mut cfg = registry_of(&["a", "b", "c"]);
        cfg.set_project_order(strings(&["c", "x", "a", "c", "b"]));
        assert_eq!(cfg.project_order, strings(&["c", "a", "b"]));
    }

    #[test]
    fn set_project_order_keeps_missing_keys_in_current_order_after_given_ones() {
        let mut cfg = registry_of(&["a", "b", "c", "d"]);
        cfg.set_project_order(strings(&["d", "c", "b", "a"]));
        // "c" and "a" are absent (e.g. their keitora.toml failed to load): they
        // keep their current relative order (c before a) after the given keys.
        cfg.set_project_order(strings(&["b", "d"]));
        assert_eq!(cfg.project_order, strings(&["b", "d", "c", "a"]));
        assert_eq!(cfg.ordered_project_names(), strings(&["b", "d", "c", "a"]));
    }

    #[test]
    fn set_project_order_with_nothing_known_keeps_the_current_order() {
        let mut cfg = registry_of(&["a", "b"]);
        cfg.set_project_order(strings(&["b", "a"]));
        cfg.set_project_order(strings(&["gone"]));
        assert_eq!(cfg.ordered_project_names(), strings(&["b", "a"]));
    }

    #[test]
    fn project_order_round_trips_through_toml() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");
        let mut cfg = registry_of(&["a", "b", "c"]);
        cfg.set_active("b");
        cfg.set_project_order(strings(&["c", "a", "b"]));
        cfg.save_to(&path).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let order_at = text.find("project_order").expect("order serialized");
        let projects_at = text.find("[projects").expect("projects serialized");
        assert!(order_at < projects_at, "order precedes tables: {text}");

        let loaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(loaded.project_order, strings(&["c", "a", "b"]));
        assert_eq!(loaded.ordered_project_names(), strings(&["c", "a", "b"]));
        assert_eq!(loaded.projects.len(), 3);
    }

    #[test]
    fn registry_write_lock_survives_a_panicking_holder() {
        let poisoned = std::thread::spawn(|| {
            let _held = UserConfig::write_lock();
            panic!("writer died mid-save");
        })
        .join();
        assert!(poisoned.is_err());
        // A later writer still gets the lock instead of panicking on the poison.
        drop(UserConfig::write_lock());
    }

    #[test]
    fn empty_project_order_is_not_serialized() {
        let cfg = registry_of(&["a"]);
        let toml = toml::to_string(&cfg).unwrap();
        assert!(!toml.contains("project_order"), "{toml}");
    }

    // --- [pty] herdr location ---

    #[test]
    fn pty_config_default_is_omitted_from_toml() {
        let cfg = UserConfig::default();
        assert!(cfg.pty.is_empty());
        let toml = toml::to_string(&cfg).unwrap();
        assert!(
            !toml.contains("[pty]"),
            "default [pty] should be omitted: {toml}"
        );
    }

    #[test]
    fn pty_config_round_trips() {
        let toml = r#"
[pty]
herdr_bin = "/opt/herdr/herdr"
"#;
        let cfg: UserConfig = toml::from_str(toml).unwrap();
        assert_eq!(cfg.pty.herdr_bin, Some(PathBuf::from("/opt/herdr/herdr")));
        assert!(!cfg.pty.is_empty());

        // Re-serializing keeps the table.
        let out = toml::to_string(&cfg).unwrap();
        assert!(out.contains("[pty]"));
        assert!(out.contains("herdr_bin"), "got: {out}");
    }

    #[test]
    fn legacy_pty_backend_key_is_ignored_and_dropped_on_save() {
        let toml = r#"
[pty]
backend = "ptyd"
herdr_bin = "/opt/herdr/herdr"

[projects.proj]
path = "/work/proj"
"#;
        // A config written while the backend selector existed loads through the
        // real file path; an unknown value there must not fail the whole registry.
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora.toml");
        std::fs::write(&path, toml).unwrap();
        let cfg = UserConfig::load_from(&path).unwrap();
        assert_eq!(cfg.pty.herdr_bin, Some(PathBuf::from("/opt/herdr/herdr")));

        cfg.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("backend"), "backend must be dropped: {text}");

        let reloaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(
            reloaded.pty.herdr_bin,
            Some(PathBuf::from("/opt/herdr/herdr"))
        );
        assert_eq!(
            reloaded.projects.get("proj").map(|p| p.path.clone()),
            Some(PathBuf::from("/work/proj"))
        );
    }

    // --- [pty.herdr.recovery] ---

    #[test]
    fn recovery_config_defaults_match_documented_values() {
        let c = RecoveryConfig::default();
        assert_eq!(c.headroom_base_mib, 4096);
        assert_eq!(c.headroom_per_session_mib, 600);
        assert_eq!(c.headroom_sustain_secs, 60);
        assert_eq!(c.headroom_cap_secs, 600);
        assert_eq!(c.stagger_secs, 5);
        assert_eq!(c.resume_concurrency, 6);
        assert_eq!(c.backoff_secs, vec![0, 60, 300]);
        assert_eq!(c.breaker_deaths, 3);
        assert_eq!(c.breaker_window_secs, 1800);
        assert_eq!(c.early_death_secs, 30);
        assert_eq!(c.resume_retrip_secs, 600);
        assert_eq!(c.healthy_reset_secs, 1800);
        assert!(c.is_default());
        assert_eq!(UserConfig::default().pty.herdr.recovery, c);
    }

    #[test]
    fn recovery_config_resume_concurrency_default_and_explicit() {
        let missing: UserConfig = toml::from_str(
            "[pty.herdr.recovery]
stagger_secs = 9
",
        )
        .unwrap();
        assert_eq!(missing.pty.herdr.recovery.resume_concurrency, 6);
        let explicit: UserConfig = toml::from_str(
            "[pty.herdr.recovery]
resume_concurrency = 3
",
        )
        .unwrap();
        assert_eq!(explicit.pty.herdr.recovery.resume_concurrency, 3);
        assert_eq!(
            explicit.pty.herdr.recovery.normalized().resume_concurrency,
            3
        );
    }

    #[test]
    fn recovery_config_partial_table_fills_defaults() {
        let cfg: UserConfig = toml::from_str("[pty.herdr.recovery]\nstagger_secs = 9\n").unwrap();
        let expected = RecoveryConfig {
            stagger_secs: 9,
            ..RecoveryConfig::default()
        };
        assert_eq!(cfg.pty.herdr.recovery, expected);
        assert!(cfg.pty.herdr_bin.is_none());
    }

    #[test]
    fn recovery_config_round_trips_and_is_omitted_when_default() {
        let out = toml::to_string(&UserConfig::default()).unwrap();
        assert!(
            !out.contains("recovery"),
            "default must omit recovery: {out}"
        );
        assert!(!out.contains("[pty"), "default must omit [pty]: {out}");

        let mut cfg = UserConfig::default();
        cfg.pty.herdr.recovery.backoff_secs = vec![0, 30];
        cfg.pty.herdr.recovery.headroom_base_mib = 2048;
        cfg.pty.herdr.recovery.resume_concurrency = 8;
        let out = toml::to_string(&cfg).unwrap();
        assert!(out.contains("[pty.herdr.recovery]"), "got: {out}");
        let back: UserConfig = toml::from_str(&out).unwrap();
        assert_eq!(back.pty.herdr.recovery, cfg.pty.herdr.recovery);
        assert_eq!(back.pty.herdr.recovery.resume_concurrency, 8);
    }

    #[test]
    fn pty_config_is_empty_false_when_recovery_customized() {
        let mut pty = PtyConfig::default();
        assert!(pty.is_empty());
        pty.herdr.recovery.breaker_deaths = 5;
        assert!(!pty.herdr.is_empty());
        assert!(!pty.is_empty());
    }

    #[test]
    fn recovery_config_normalized_clamps() {
        let c = RecoveryConfig {
            backoff_secs: vec![],
            breaker_deaths: 0,
            headroom_sustain_secs: 900,
            headroom_cap_secs: 300,
            stagger_secs: 0,
            resume_concurrency: 0,
            ..RecoveryConfig::default()
        };
        let n = c.normalized();
        assert_eq!(n.backoff_secs, vec![0]);
        assert_eq!(n.breaker_deaths, 1);
        assert_eq!(n.headroom_sustain_secs, 300);
        assert_eq!(n.headroom_cap_secs, 300);
        // Zero is legal and kept.
        assert_eq!(n.stagger_secs, 0);
        assert_eq!(n.resume_concurrency, 1);
        // Large values are not clamped from above.
        let big = RecoveryConfig {
            resume_concurrency: 64,
            ..RecoveryConfig::default()
        };
        assert_eq!(big.normalized().resume_concurrency, 64);
        // Sane values pass through unchanged.
        assert_eq!(
            RecoveryConfig::default().normalized(),
            RecoveryConfig::default()
        );
    }

    #[test]
    fn recovery_config_base_margin_bytes_is_normalized_mib_to_bytes() {
        let c = RecoveryConfig::default();
        assert_eq!(c.base_margin_bytes(), 4096 * 1024 * 1024);
        assert_eq!(c.per_session_bytes(), 600 * 1024 * 1024);
        let c = RecoveryConfig {
            headroom_base_mib: 1,
            headroom_per_session_mib: 2,
            ..RecoveryConfig::default()
        };
        assert_eq!(c.base_margin_bytes(), 1024 * 1024);
        assert_eq!(c.per_session_bytes(), 2 * 1024 * 1024);
    }

    #[test]
    fn pty_config_herdr_bin_and_recovery_table_coexist() {
        let toml_text = r#"
[pty]
herdr_bin = "/opt/herdr/herdr"

[pty.herdr.recovery]
headroom_cap_secs = 120
backoff_secs = [0, 10]
"#;
        let cfg: UserConfig = toml::from_str(toml_text).unwrap();
        assert_eq!(cfg.pty.herdr_bin, Some(PathBuf::from("/opt/herdr/herdr")));
        assert_eq!(cfg.pty.herdr.recovery.headroom_cap_secs, 120);
        assert_eq!(cfg.pty.herdr.recovery.backoff_secs, vec![0, 10]);
        assert_eq!(cfg.pty.herdr.recovery.stagger_secs, 5);
        let out = toml::to_string(&cfg).unwrap();
        let back: UserConfig = toml::from_str(&out).unwrap();
        assert_eq!(back.pty.herdr_bin, cfg.pty.herdr_bin);
        assert_eq!(back.pty.herdr.recovery, cfg.pty.herdr.recovery);
    }

    #[test]
    fn pty_config_scrollback_limit_round_trips() {
        let cfg: UserConfig =
            toml::from_str("[pty]\nherdr_scrollback_limit_bytes = 2000000\n").unwrap();
        assert_eq!(cfg.pty.herdr_scrollback_limit_bytes, Some(2_000_000));
        assert!(!cfg.pty.is_empty());
        let out = toml::to_string(&cfg).unwrap();
        assert!(
            out.contains("herdr_scrollback_limit_bytes = 2000000"),
            "{out}"
        );
        let back: UserConfig = toml::from_str(&out).unwrap();
        assert_eq!(back.pty.herdr_scrollback_limit_bytes, Some(2_000_000));
    }

    #[test]
    fn pty_config_scrollback_limit_unset_is_empty_and_omitted() {
        let cfg = PtyConfig::default();
        assert!(cfg.herdr_scrollback_limit_bytes.is_none());
        assert!(cfg.is_empty());
        let out = toml::to_string(&cfg).unwrap();
        assert!(!out.contains("herdr_scrollback_limit_bytes"), "{out}");
    }

    // --- ProjectRef setting overrides ---

    #[test]
    fn project_ref_overrides_round_trip_and_omit_when_none() {
        let tmp = TempDir::new().unwrap();

        // A bare entry omits every override key from the serialized TOML.
        let mut bare = UserConfig::default();
        bare.register("plain", PathBuf::from("/code/plain"));
        let toml = toml::to_string(&bare).unwrap();
        for key in [
            "db_path",
            "worktrees_dir",
            "archive_days",
            "log_retention_days",
            "dispatch_steps",
            "worktrees",
        ] {
            assert!(
                !toml.contains(key),
                "{key} must be omitted when None; got:\n{toml}"
            );
        }

        // A fully-populated entry round-trips through save/load.
        let mut cfg = UserConfig::default();
        cfg.register("acme", PathBuf::from("/code/acme"));
        {
            let e = cfg.projects.get_mut("acme").unwrap();
            e.db_path = Some(PathBuf::from("custom/tasks.db"));
            e.worktrees_dir = Some("~/wt/acme".to_string());
            e.archive_days = Some(14);
            e.log_retention_days = Some(45);
            e.dispatch_steps = Some(vec!["/clear".to_string(), "/park".to_string()]);
        }
        let path = tmp.path().join("keitora/keitora.toml");
        cfg.save_to(&path).unwrap();
        let loaded = UserConfig::load_from(&path).unwrap();
        let e = &loaded.projects["acme"];
        assert_eq!(e.db_path.as_deref(), Some(Path::new("custom/tasks.db")));
        assert_eq!(e.worktrees_dir.as_deref(), Some("~/wt/acme"));
        assert_eq!(e.archive_days, Some(14));
        assert_eq!(e.log_retention_days, Some(45));
        assert_eq!(
            e.dispatch_steps.as_deref(),
            Some(["/clear".to_string(), "/park".to_string()].as_slice())
        );
    }

    #[test]
    fn register_resets_all_overrides_on_path_change() {
        let mut cfg = UserConfig::default();
        cfg.register("p", PathBuf::from("/code/old"));
        {
            let e = cfg.projects.get_mut("p").unwrap();
            e.worktrees = Some(vec![WorktreeEntry::name_only("a")]);
            e.db_path = Some(PathBuf::from("x.db"));
            e.worktrees_dir = Some("~/wt".to_string());
            e.archive_days = Some(7);
            e.log_retention_days = Some(7);
            e.dispatch_steps = Some(vec!["/clear".to_string()]);
        }
        // Re-registering the SAME name at a DIFFERENT path must clear every override
        // so the old project's per-machine state can't leak onto the new one.
        cfg.register("p", PathBuf::from("/code/new"));
        let e = &cfg.projects["p"];
        assert_eq!(e.path, PathBuf::from("/code/new"));
        assert!(e.worktrees.is_none());
        assert!(e.db_path.is_none());
        assert!(e.worktrees_dir.is_none());
        assert!(e.archive_days.is_none());
        assert!(e.log_retention_days.is_none());
        assert!(e.dispatch_steps.is_none());
    }

    #[test]
    fn normalize_db_path_resolves_relative_tilde_and_absolute() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();

        // Relative → joined against root (canonicalized root for a fair compare).
        let got = normalize_db_path(Path::new("shared/tasks.db"), &root, Some(&roots));
        let want = canonicalize_root(&root).join("shared/tasks.db");
        assert_eq!(got, want, "relative db_path resolves against root");

        // Tilde → expands to the home dir (absolute, not under root).
        let got = normalize_db_path(Path::new("~/.keitora/proj/tasks.db"), &root, Some(&roots));
        assert!(got.is_absolute(), "tilde db_path is absolute: {got:?}");
        assert!(
            !got.starts_with(&root),
            "tilde db_path is not under root: {got:?}"
        );

        // Already-absolute → kept (modulo canonicalization of an existing path).
        let abs = tmp.path().join("elsewhere/tasks.db");
        let got = normalize_db_path(&abs, &root, Some(&roots));
        assert!(got.is_absolute());
        assert!(got.ends_with("elsewhere/tasks.db"));
    }

    // --- updates.auto_check ---

    #[test]
    fn updates_auto_check_defaults_on() {
        let cfg = UserConfig::default();
        assert!(cfg.updates.auto_check());
        assert!(cfg.updates.is_empty());
    }

    #[test]
    fn updates_auto_check_false_round_trips() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");

        let mut cfg = UserConfig::default();
        cfg.updates.auto_check = Some(false);
        cfg.save_to(&path).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[updates]"), "got: {text}");
        assert!(text.contains("auto_check = false"), "got: {text}");

        let loaded = UserConfig::load_from(&path).unwrap();
        assert!(!loaded.updates.auto_check());
        assert_eq!(loaded.updates.auto_check, Some(false));
    }

    #[test]
    fn agent_check_hours_effective_value() {
        let cases: &[(Option<u32>, u32)] = &[
            (None, 6),
            (Some(0), 0),
            (Some(1), 1),
            (Some(6), 6),
            (Some(24), 24),
            (Some(168), 168),
            (Some(169), 168),
            (Some(u32::MAX), 168),
        ];
        for (raw, want) in cases {
            let cfg = UpdatesConfig {
                agent_check_hours: *raw,
                ..Default::default()
            };
            assert_eq!(cfg.agent_check_hours(), *want, "raw {raw:?}");
        }
    }

    #[test]
    fn updates_is_empty_covers_agent_fields() {
        assert!(UpdatesConfig::default().is_empty());
        let with = |f: fn(&mut UpdatesConfig)| {
            let mut c = UpdatesConfig::default();
            f(&mut c);
            c
        };
        assert!(!with(|c| c.auto_check = Some(true)).is_empty());
        assert!(!with(|c| c.agent_check_hours = Some(0)).is_empty());
        assert!(!with(|c| c.agent_skip_codex = Some("0.163.0".into())).is_empty());
        assert!(!with(|c| c.agent_skip_claude = Some("2.1.328".into())).is_empty());
    }

    #[test]
    fn updates_agent_fields_round_trip() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");

        let mut cfg = UserConfig::default();
        cfg.updates.agent_check_hours = Some(0);
        cfg.updates.agent_skip_codex = Some("0.163.0".into());
        cfg.updates.agent_skip_claude = Some("2.1.328".into());
        cfg.save_to(&path).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[updates]"), "got: {text}");
        assert!(text.contains("agent_check_hours = 0"), "got: {text}");
        assert!(
            text.contains("agent_skip_codex = \"0.163.0\""),
            "got: {text}"
        );
        assert!(!text.contains("auto_check ="), "got: {text}");

        let loaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(loaded.updates, cfg.updates);
        assert_eq!(loaded.updates.agent_check_hours(), 0);
        assert!(loaded.updates.auto_check());
    }

    #[test]
    fn updates_table_omitted_when_unset() {
        let toml = toml::to_string(&UserConfig::default()).unwrap();
        assert!(!toml.contains("[updates]"), "got: {toml}");
        assert!(!toml.contains("auto_check"), "got: {toml}");
    }

    #[test]
    fn config_without_updates_table_still_loads() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora.toml");
        std::fs::write(&path, "[claude]\nautonomy = true\n").unwrap();

        let loaded = UserConfig::load_from(&path).unwrap();
        assert!(loaded.updates.is_empty());
        assert!(loaded.updates.auto_check());
        assert!(loaded.skip_permissions());
    }

    // --- skip_permissions ---

    #[test]
    fn skip_permissions_defaults_false_and_omits_table() {
        // Fresh config: flag is false and the [claude] table is omitted entirely.
        let cfg = UserConfig::default();
        assert!(!cfg.skip_permissions());
        assert!(cfg.claude.is_empty());
        let toml = toml::to_string(&cfg).unwrap();
        assert!(!toml.contains("skip_permissions"), "got: {toml}");
        assert!(!toml.contains("[claude]"), "got: {toml}");
    }

    #[test]
    fn skip_permissions_round_trips() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");

        let mut cfg = UserConfig::default();
        cfg.claude.autonomy = Some(true);
        cfg.save_to(&path).unwrap();

        // Even with no claude path, the table is written because the flag is set.
        // Freshly written TOML uses the `autonomy` key (the legacy
        // `skip_permissions` name is a deserialize-only alias).
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("autonomy = true"), "got: {text}");

        let loaded = UserConfig::load_from(&path).unwrap();
        assert!(loaded.skip_permissions());
    }

    #[test]
    fn referenced_paths_list_every_path_a_project_resolves_to() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]\nname = \"proj\"\nworktrees_dir = \"../wt\"\n\n\
             [tasks]\ndb_path = \"tasks.db\"\nworktrees = [\"proj\", \"alpha\"]\n\n\
             [claude]\npath = \"/opt/claude\"\n",
        )
        .unwrap();
        let pc = ProjectConfig::load(&root, &roots).unwrap();
        let got: Vec<String> = pc
            .referenced_paths(&UserConfig::default())
            .into_iter()
            .map(|(what, _)| what)
            .collect();
        assert_eq!(
            got,
            [
                "root",
                "task DB",
                "worktrees folder",
                "[claude] path",
                "worktree proj",
                "worktree alpha"
            ]
        );
        let paths = pc.referenced_paths(&UserConfig::default());
        assert!(paths[5].1.ends_with("alpha"), "{:?}", paths[5].1);
    }

    #[test]
    fn update_at_saves_only_an_accepted_change_and_returns_its_result() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");
        UserConfig::default().save_to(&path).unwrap();
        let before = std::fs::read(&path).unwrap();

        let refused = UserConfig::update_at(&path, |c| {
            c.active = Some("proj".into());
            None::<()>
        })
        .unwrap();
        assert_eq!(refused, None);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "a refused change is not saved"
        );

        let got = UserConfig::update_at(&path, |c| {
            c.active = Some("proj".into());
            Some(7)
        })
        .unwrap();
        assert_eq!(got, Some(7));
        assert_eq!(
            UserConfig::load_from(&path).unwrap().active.as_deref(),
            Some("proj")
        );
    }

    #[test]
    fn update_at_loads_mutates_and_saves() {
        let tmp = TempDir::new().unwrap();
        let reg = tmp.path().join("user_config/keitora/keitora.toml");

        UserConfig::update_at(&reg, |c| {
            c.updates.agent_check_hours = Some(12);
            Some(())
        })
        .unwrap();
        UserConfig::update_at(&reg, |c| {
            c.updates.agent_skip_codex = Some("0.163.0".into());
            Some(())
        })
        .unwrap();
        let loaded = UserConfig::load_from(&reg).unwrap();
        assert_eq!(
            loaded.updates.agent_check_hours,
            Some(12),
            "an earlier update survives a later one"
        );
        assert_eq!(loaded.updates.agent_skip_codex.as_deref(), Some("0.163.0"));
    }

    #[test]
    fn set_skip_permissions_persists() {
        let tmp = TempDir::new().unwrap();
        let reg = tmp.path().join("user_config/keitora/keitora.toml");

        assert!(!UserConfig::load_from(&reg).unwrap().skip_permissions());
        UserConfig::set_skip_permissions_at(&reg, true).unwrap();
        assert!(UserConfig::load_from(&reg).unwrap().skip_permissions());
        UserConfig::set_skip_permissions_at(&reg, false).unwrap();
        assert!(!UserConfig::load_from(&reg).unwrap().skip_permissions());
    }

    #[test]
    fn set_herdr_bin_writes_preserves_and_clears() {
        let tmp = TempDir::new().unwrap();
        let reg = tmp.path().join("user_config/keitora/keitora.toml");

        UserConfig::set_skip_permissions_at(&reg, true).unwrap();
        let bin = tmp.path().join("bin").join("herdr");
        UserConfig::set_herdr_bin_at(&reg, Some(bin.clone())).unwrap();
        let loaded = UserConfig::load_from(&reg).unwrap();
        assert_eq!(loaded.pty.herdr_bin, Some(bin));
        assert!(loaded.skip_permissions(), "unrelated keys survive");
        let text = std::fs::read_to_string(&reg).unwrap();
        assert!(text.contains("herdr_bin"), "got: {text}");

        UserConfig::set_herdr_bin_at(&reg, None).unwrap();
        let cleared = UserConfig::load_from(&reg).unwrap();
        assert!(cleared.pty.herdr_bin.is_none());
        assert!(cleared.skip_permissions());
        let text = std::fs::read_to_string(&reg).unwrap();
        assert!(!text.contains("herdr_bin"), "got: {text}");
    }

    #[test]
    fn set_herdr_bin_rejects_relative_and_tilde_paths() {
        let tmp = TempDir::new().unwrap();
        let reg = tmp.path().join("user_config/keitora/keitora.toml");

        for bad in ["herdr", "bin/herdr", "~/.herdr/herdr"] {
            let err = UserConfig::set_herdr_bin_at(&reg, Some(PathBuf::from(bad))).unwrap_err();
            assert!(matches!(err, ResolveError::Io(_)), "got {err:?}");
        }
        assert!(!reg.exists(), "nothing written");
    }

    // --- legacy [remote] table ---

    #[test]
    fn legacy_remote_table_still_loads_and_is_dropped_on_save() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "active = \"proj\"

[remote]
enabled = true
relay_url = \"https://relay.example\"
",
        )
        .unwrap();

        let cfg = UserConfig::load_from(&path).unwrap();
        assert_eq!(cfg.active.as_deref(), Some("proj"));

        cfg.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("[remote]"), "got: {text}");
        assert!(!text.contains("relay_url"), "got: {text}");
        assert!(text.contains("active = \"proj\""), "got: {text}");
    }

    #[test]
    fn resolve_skip_permissions_project_overrides_user() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        // Load a ProjectConfig whose [claude] table carries `body` (also exercises
        // deserialization of the new key). db file must exist for db_path canon.
        let load_proj = |dir: &str, claude_body: &str| {
            let p = tmp.path().join(dir);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("tasks.db"), b"").unwrap();
            std::fs::write(
                p.join("keitora.toml"),
                format!(
                    "[project]\nname = \"p\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n{claude_body}"
                ),
            )
            .unwrap();
            ProjectConfig::load(&p, &roots).unwrap()
        };

        let user_on = UserConfig {
            claude: ProviderConfig {
                path: None,
                autonomy: Some(true),
            },
            ..UserConfig::default()
        };
        let user_unset = UserConfig::default();
        let proj_true = load_proj("a", "\n[claude]\nskip_permissions = true\n");
        let proj_false = load_proj("b", "\n[claude]\nskip_permissions = false\n");
        let proj_unset = load_proj("c", "");

        // Unset everywhere → false.
        assert!(!resolve_skip_permissions(None, &user_unset));
        // User-only → user value.
        assert!(resolve_skip_permissions(None, &user_on));
        // Project-set wins over user, both directions.
        assert!(resolve_skip_permissions(Some(&proj_true), &user_unset));
        assert!(!resolve_skip_permissions(Some(&proj_false), &user_on));
        // Project unset falls through to user.
        assert!(resolve_skip_permissions(Some(&proj_unset), &user_on));
    }

    // --- Unit 3: Path canonicalization ---

    #[test]
    fn db_path_is_canonicalized_against_root() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("myproject");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(root.join("shared")).unwrap();
        std::fs::write(root.join("shared/tasks.db"), b"").unwrap();
        std::fs::write(
            project.join("keitora.toml"),
            "[project]\nname = \"myproject\"\n\n[tasks]\ndb_path = \"../shared/tasks.db\"\nworktrees = []\n",
        )
        .unwrap();

        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        // load() strips the Windows `\\?\` prefix from db_path; mirror it (no-op on unix).
        let expected = strip_extended_prefix(root.join("shared/tasks.db").canonicalize().unwrap());
        assert_eq!(cfg.tasks.db_path, expected);
        assert!(cfg.tasks.db_path.is_absolute());
    }

    // --- Unit 4: Worktree registry-match ---

    #[test]
    fn registry_match_resolves_from_worktree_cwd() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("myproject");
        write_project(
            &project,
            "myproject",
            &["myproject", "wt-a"],
            "../myproject-worktrees",
        );
        let wt_a = root.join("myproject-worktrees/wt-a");
        std::fs::create_dir_all(&wt_a).unwrap();

        let mut reg = UserConfig::default();
        reg.register("myproject", project.clone());

        // A cwd inside wt-a (no keitora.toml in that tree) resolves via the
        // registry's knowledge of the project's worktree paths. Passed
        // explicitly — no process-global cwd mutation.
        let matched = registry_match(&reg, &wt_a, &roots).expect("registry match should resolve");
        assert_eq!(matched.project.name, "myproject");
    }

    // --- Unit 4c: effective worktree list ---

    #[test]
    fn effective_worktrees_prefers_registry_then_committed() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("myproject");
        write_project(
            &project,
            "myproject",
            &["myproject", "committed-wt"],
            "../wt",
        );
        let pc = ProjectConfig::load(&project, &roots).unwrap();

        // Registry list set (Some) → wins.
        let pref_full = ProjectRef {
            worktrees: Some(vec![
                WorktreeEntry::name_only("myproject"),
                WorktreeEntry::name_only("registry-wt"),
            ]),
            ..ProjectRef::new(project.clone())
        };
        assert_eq!(
            effective_worktrees(&pref_full, &pc),
            vec![
                WorktreeEntry::name_only("myproject"),
                WorktreeEntry::name_only("registry-wt"),
            ]
        );

        // Registry list unset (None) → committed fallback.
        let pref_none = ProjectRef::new(project.clone());
        assert_eq!(
            effective_worktrees(&pref_none, &pc),
            vec![
                WorktreeEntry::name_only("myproject"),
                WorktreeEntry::name_only("committed-wt"),
            ]
        );

        // Registry list explicitly empty (Some([])) → authoritative, NOT fallback.
        let pref_empty = ProjectRef {
            worktrees: Some(vec![]),
            ..ProjectRef::new(project.clone())
        };
        assert!(effective_worktrees(&pref_empty, &pc).is_empty());
    }

    #[test]
    fn worktree_path_prefers_stored_entry_path_over_worktrees_dir() {
        // Regression seed: an entry carrying an explicit path resolves there,
        // even when it lives nowhere near `worktrees_dir`. A name-only entry (or an
        // unknown name) falls back to the worktrees-root reconstruction.
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("myproject");
        let mut pc = pc_with_worktrees_dir(&root, "myproject", Some("../myproject-worktrees"));
        let scattered = tmp.path().join("somewhere/else/feat");
        pc.effective_worktrees = Some(vec![
            WorktreeEntry::name_only("myproject"),
            WorktreeEntry::new("feat", scattered.clone()),
            WorktreeEntry::name_only("legacy"),
        ]);

        // Main worktree → root, regardless of the entry list.
        assert_eq!(pc.worktree_path("myproject"), root);
        // Entry with a stored path → that exact path (not under worktrees_dir).
        assert_eq!(pc.worktree_path("feat"), scattered);
        // Name-only entry → legacy reconstruction under the worktrees root.
        assert_eq!(
            pc.worktree_path("legacy"),
            pc.worktrees_root().join("legacy")
        );
        // Unknown name → legacy reconstruction too.
        assert_eq!(
            pc.worktree_path("unknown"),
            pc.worktrees_root().join("unknown")
        );
    }

    #[test]
    fn worktrees_accessor_falls_back_to_committed_when_unstamped() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("myproject");
        write_project(
            &project,
            "myproject",
            &["myproject", "committed-wt"],
            "../wt",
        );
        // Loaded directly (no resolver) → effective_worktrees is None → committed.
        let pc = ProjectConfig::load(&project, &roots).unwrap();
        assert_eq!(
            pc.worktrees(),
            vec!["myproject".to_string(), "committed-wt".to_string()]
        );
    }

    #[test]
    fn registry_match_resolves_worktree_listed_only_in_registry() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("myproject");
        // Committed list does NOT include reg-only-wt.
        write_project(
            &project,
            "myproject",
            &["myproject"],
            "../myproject-worktrees",
        );
        let reg_only = root.join("myproject-worktrees/reg-only-wt");
        std::fs::create_dir_all(&reg_only).unwrap();

        let mut reg = UserConfig::default();
        reg.register("myproject", project.clone());
        reg.projects.get_mut("myproject").unwrap().worktrees = Some(vec![
            WorktreeEntry::name_only("myproject"),
            WorktreeEntry::name_only("reg-only-wt"),
        ]);

        // cwd inside a worktree known only to the registry still resolves.
        let matched =
            registry_match(&reg, &reg_only, &roots).expect("registry-only worktree should resolve");
        assert_eq!(matched.project.name, "myproject");
        assert!(matched.worktrees().contains(&"reg-only-wt".to_string()));
    }

    #[test]
    fn stamp_from_registry_stamps_registered_else_falls_back() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().canonicalize().unwrap().join("myproject");
        write_project(&project, "myproject", &["committed"], "../wt");

        let mut reg = UserConfig::default();
        reg.register("myproject", project.clone());
        reg.projects.get_mut("myproject").unwrap().worktrees =
            Some(vec![WorktreeEntry::name_only("registry-wt")]);

        // Registered project (e.g. resolved via $KEITORA_PROJECT / cwd-walk) → stamped.
        let mut pc = ProjectConfig::load(&project, &roots).unwrap();
        stamp_from_registry(&mut pc, &reg);
        assert_eq!(pc.worktrees(), vec!["registry-wt".to_string()]);

        // Unregistered project → no-op, accessor falls back to committed.
        let other = tmp.path().canonicalize().unwrap().join("other");
        write_project(&other, "other", &["committed-other"], "../wt");
        let mut pc_other = ProjectConfig::load(&other, &roots).unwrap();
        stamp_from_registry(&mut pc_other, &reg);
        assert_eq!(pc_other.worktrees(), vec!["committed-other".to_string()]);
    }

    #[test]
    fn register_resets_worktrees_when_path_differs_keeps_when_same() {
        let mut reg = UserConfig::default();
        reg.register("proj", PathBuf::from("/a/proj"));
        reg.projects.get_mut("proj").unwrap().worktrees =
            Some(vec![WorktreeEntry::name_only("wt")]);

        // Re-register same name + same path → worktrees preserved.
        reg.register("proj", PathBuf::from("/a/proj"));
        assert_eq!(
            reg.projects["proj"].worktrees,
            Some(vec![WorktreeEntry::name_only("wt")])
        );

        // Re-register same name at a DIFFERENT path → stale worktrees reset.
        reg.register("proj", PathBuf::from("/b/proj"));
        assert_eq!(reg.projects["proj"].worktrees, None);
        assert_eq!(reg.projects["proj"].path, PathBuf::from("/b/proj"));
    }

    /// #46 regression: onboarding an UNRELATED new project must not drop another
    /// project's per-machine worktree list. Exercises the FULL on-disk
    /// load → mutate → save cycle the onboard command actually performs (not just
    /// an in-memory map insert), since the observed data-loss happened across a
    /// registry rewrite on disk.
    #[test]
    fn onboarding_a_new_project_preserves_other_projects_worktrees() {
        let tmp = TempDir::new().unwrap();
        let f = tmp.path().join("reg.toml");

        // Project A is persisted with a per-machine worktree list.
        let mut reg = UserConfig::default();
        reg.projects.insert(
            "a".into(),
            ProjectRef {
                worktrees: Some(vec![
                    WorktreeEntry::name_only("w1"),
                    WorktreeEntry::name_only("w2"),
                ]),
                ..ProjectRef::new("/p/a".into())
            },
        );
        reg.set_active("a");
        reg.save_to(&f).unwrap();

        // Onboard B exactly as the command does: load from disk, register +
        // activate B, save back to disk.
        let mut loaded = UserConfig::load_from(&f).unwrap();
        loaded.register("b", PathBuf::from("/p/b"));
        loaded.set_active("b");
        loaded.save_to(&f).unwrap();

        // Reload from disk — A's worktrees must have survived the rewrite.
        let back = UserConfig::load_from(&f).unwrap();
        assert_eq!(
            back.projects["a"].worktrees,
            Some(vec![
                WorktreeEntry::name_only("w1"),
                WorktreeEntry::name_only("w2"),
            ]),
            "onboarding B must not drop A's per-machine worktrees"
        );
        assert_eq!(back.active.as_deref(), Some("b"));
    }

    // --- Unit 4b: registry-first resolve fixes the worktree db_path doubling ---

    #[test]
    fn resolve_from_registered_worktree_uses_main_root_db_path() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();

        // Real-world layout: main checkout at <root>/keitora, linked worktrees under
        // <root>/keitora-worktrees/*, and the single shared DB at
        // <root>/keitora-worktrees/shared.
        let main = root.join("keitora");
        let sol = root.join("keitora-worktrees/sol");
        let shared_db = root.join("keitora-worktrees/shared/tasks.db");
        std::fs::create_dir_all(shared_db.parent().unwrap()).unwrap();
        std::fs::write(&shared_db, b"").unwrap();

        // The committed keitora.toml — identical in the main checkout and the
        // worktree — carries a relative db_path authored against the main
        // checkout. (`worktrees` lists "sol" so the registry knows it as a
        // worktree of the project.)
        let toml = "[project]\nname = \"keitora\"\nworktrees_dir = \"../keitora-worktrees\"\n\n\
                    [tasks]\ndb_path = \"../keitora-worktrees/shared/tasks.db\"\n\
                    worktrees = [\"keitora\", \"sol\"]\n";
        std::fs::create_dir_all(&main).unwrap();
        std::fs::write(main.join("keitora.toml"), toml).unwrap();
        std::fs::create_dir_all(&sol).unwrap();
        std::fs::write(sol.join("keitora.toml"), toml).unwrap();

        // Register the project's *main* root in the roots' registry.
        let reg_path = roots.registry_path();
        let mut reg = UserConfig::default();
        reg.register("keitora", main.clone());
        reg.save_to(&reg_path).unwrap();

        // Resolving from inside the sol worktree must root the config at the main
        // checkout, so the relative db_path resolves to the single shared DB —
        // NOT the doubled `…/keitora-worktrees/keitora-worktrees/shared/tasks.db` that a
        // bare cwd-walk against the worktree root would produce.
        let cfg = resolve_in(&roots, None, &sol).unwrap();
        // load() strips the Windows `\\?\` prefix from root/db_path; mirror it (no-op unix).
        assert_eq!(cfg.root, strip_extended_prefix(main.clone()));
        assert_eq!(
            cfg.tasks.db_path,
            strip_extended_prefix(shared_db.canonicalize().unwrap())
        );
    }

    // --- Unit 5: worktree_path() shim ---

    #[test]
    fn worktree_path_shim_maps_main_and_others() {
        let pc = ProjectConfig {
            root: PathBuf::from("/Users/x/code/keitora"),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: "keitora".into(),
                worktrees_dir: Some("../keitora-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/keitora-worktrees/shared/tasks.db"),
                worktrees: vec![],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };
        let cfg = Config::from_project(pc);
        assert_eq!(
            cfg.worktree_path("keitora").unwrap(),
            PathBuf::from("/Users/x/code/keitora")
        );
        assert_eq!(
            cfg.worktree_path("sayo").unwrap(),
            PathBuf::from("/Users/x/code/keitora-worktrees/sayo")
        );
        assert_eq!(
            cfg.worktrees_root().unwrap(),
            PathBuf::from("/Users/x/code/keitora-worktrees")
        );

        // Main worktree name is the root basename, not a hard-coded "keitora".
        let pc2 = ProjectConfig {
            root: PathBuf::from("/Users/x/code/myrepo"),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: "myrepo".into(),
                worktrees_dir: Some("../myrepo-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/myrepo-worktrees/shared/tasks.db"),
                worktrees: vec![],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };
        let cfg2 = Config::from_project(pc2);
        assert_eq!(
            cfg2.worktree_path("myrepo").unwrap(),
            PathBuf::from("/Users/x/code/myrepo")
        );
        assert_eq!(
            cfg2.worktree_path("keitora").unwrap(),
            PathBuf::from("/Users/x/code/myrepo-worktrees/keitora")
        );
    }

    #[test]
    fn resolved_worktrees_dedupes_names() {
        // `resolved_worktrees` loads the user registry (for the default CLI): on temp
        // homes, never through whatever another test or the shell has set.
        let _env = crate::test_env::EnvOverride::isolated();
        let pc = ProjectConfig {
            root: PathBuf::from("/Users/x/code/keitora"),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: "keitora".into(),
                worktrees_dir: Some("../keitora-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/keitora-worktrees/shared/tasks.db"),
                worktrees: vec![
                    WorktreeEntry::name_only("sayo"),
                    WorktreeEntry::name_only("sayo"),
                    WorktreeEntry::name_only("sol"),
                ],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };
        let cfg = Config::from_project(pc);
        let names: Vec<String> = cfg
            .resolved_worktrees_with(&UserConfig::default())
            .unwrap()
            .into_iter()
            .map(|w| w.name)
            .collect();
        assert_eq!(names, vec!["sayo".to_string(), "sol".to_string()]);
    }

    /// `resolved_worktrees` stamps each entry's resolved `cli`. An entry's
    /// explicit `cli` always wins over the loaded user default, so this stays
    /// deterministic regardless of the machine's `UserConfig` on disk.
    #[test]
    fn resolved_worktrees_populates_cli() {
        let codex_wt = WorktreeEntry {
            cli: Some(CliKind::Codex),
            ..WorktreeEntry::name_only("sayo")
        };
        let claude_wt = WorktreeEntry {
            cli: Some(CliKind::Claude),
            ..WorktreeEntry::name_only("sol")
        };
        let pc = ProjectConfig {
            root: PathBuf::from("/Users/x/code/keitora"),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: "keitora".into(),
                worktrees_dir: Some("../keitora-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/keitora-worktrees/shared/tasks.db"),
                worktrees: vec![codex_wt, claude_wt],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };
        let cfg = Config::from_project(pc);
        let resolved = cfg.resolved_worktrees_with(&UserConfig::default()).unwrap();
        let by_name: std::collections::HashMap<_, _> =
            resolved.into_iter().map(|w| (w.name, w.cli)).collect();
        assert_eq!(by_name.get("sayo"), Some(&CliKind::Codex));
        assert_eq!(by_name.get("sol"), Some(&CliKind::Claude));
    }

    /// `resolved_worktrees_with` takes the `default_cli` fallback from the
    /// config it is given, while an entry's explicit `cli` still wins.
    #[test]
    fn resolved_worktrees_with_uses_given_user_default() {
        let pinned = WorktreeEntry {
            cli: Some(CliKind::Claude),
            ..WorktreeEntry::name_only("sol")
        };
        let pc = ProjectConfig {
            root: PathBuf::from("/Users/x/code/keitora"),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: "keitora".into(),
                worktrees_dir: Some("../keitora-worktrees".into()),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("/Users/x/code/keitora-worktrees/shared/tasks.db"),
                worktrees: vec![WorktreeEntry::name_only("sayo"), pinned],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        };
        let user = UserConfig {
            default_cli: Some(CliKind::Codex),
            ..UserConfig::default()
        };
        let resolved = Config::from_project(pc)
            .resolved_worktrees_with(&user)
            .unwrap();
        let by_name: std::collections::HashMap<_, _> =
            resolved.into_iter().map(|w| (w.name, w.cli)).collect();
        assert_eq!(by_name.get("sayo"), Some(&CliKind::Codex), "user default");
        assert_eq!(by_name.get("sol"), Some(&CliKind::Claude), "entry wins");
    }

    #[test]
    fn scaffold_has_canonical_defaults_and_tilde_db_path() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("acme");
        std::fs::create_dir_all(&root).unwrap();

        let cfg = ProjectConfig::scaffold(&root);
        assert_eq!(cfg.project.name, "acme");
        assert_eq!(
            cfg.project.worktrees_dir.as_deref(),
            Some("~/.keitora/acme"),
            "per-name under ~/.keitora"
        );
        assert_eq!(
            cfg.tasks.db_path,
            PathBuf::from("~/.keitora/acme/shared/tasks.db"),
            "shared DB under ~/.keitora/<name>/shared"
        );
        assert_eq!(cfg.tasks.worktrees, vec![WorktreeEntry::name_only("acme")]);
        // Canonical retention defaults — NOT swapped (regression guard).
        assert_eq!(cfg.tasks.archive_days, 30);
        assert_eq!(cfg.tasks.log_retention_days, 90);

        // write() keeps the literal `~` db_path on disk (expanded on read).
        cfg.write().unwrap();
        let raw = std::fs::read_to_string(root.join("keitora.toml")).unwrap();
        assert!(
            raw.contains("db_path = \"~/.keitora/acme/shared/tasks.db\""),
            "db_path must be written with the literal tilde; got:\n{raw}"
        );
        assert!(
            raw.contains("worktrees_dir = \"~/.keitora/acme\""),
            "worktrees_dir must be written with the literal tilde; got:\n{raw}"
        );
    }

    // --- set_project_settings_by_root: registry writer ---

    #[test]
    fn set_project_settings_by_root_sets_clears_and_matches() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");
        let root = PathBuf::from("/code/acme");

        let mut reg = UserConfig::default();
        reg.register("acme", root.clone());
        // Pre-seed an override so we can prove Some(None) clears it.
        reg.projects.get_mut("acme").unwrap().archive_days = Some(99);
        reg.set_active("acme");
        reg.save_to(&path).unwrap();

        let patch = ProjectSettingsPatch {
            db_path: Some(Some(PathBuf::from("custom/db.sqlite"))),
            worktrees_dir: Some(Some("~/wt".to_string())),
            archive_days: Some(None), // clear the pre-seeded 99
            log_retention_days: Some(Some(14)),
            dispatch_steps: Some(Some(vec!["/clear".to_string()])),
            codex_dispatch_steps: None,
            antigravity_dispatch_steps: None,
            diff_base: None,
        };
        let matched = reg.set_project_settings_by_root(&root, patch);
        assert!(matched, "matching root must report matched");

        let e = &reg.projects["acme"];
        assert_eq!(e.db_path.as_deref(), Some(Path::new("custom/db.sqlite")));
        assert_eq!(e.worktrees_dir.as_deref(), Some("~/wt"));
        assert!(e.archive_days.is_none(), "Some(None) clears the override");
        assert_eq!(e.log_retention_days, Some(14));
        assert_eq!(
            e.dispatch_steps.as_deref(),
            Some(["/clear".to_string()].as_slice())
        );
    }

    #[test]
    fn set_project_settings_by_root_unmatched_returns_false_without_saving() {
        let mut reg = UserConfig::default();
        reg.register("acme", PathBuf::from("/code/acme"));
        // No KEITORA_CONFIG_HOME set: if this tried to save() it would error/write to a
        // real path. An unmatched root must short-circuit before save().
        let patch = ProjectSettingsPatch {
            archive_days: Some(Some(7)),
            ..Default::default()
        };
        let matched = reg.set_project_settings_by_root(Path::new("/code/other"), patch);
        assert!(!matched, "non-registered root must report unmatched");
        assert!(
            reg.projects["acme"].archive_days.is_none(),
            "no entry mutated"
        );
    }

    #[test]
    fn project_settings_patch_none_field_leaves_unchanged() {
        let mut pref = ProjectRef::new(PathBuf::from("/p"));
        pref.archive_days = Some(30);
        // A default patch (all fields None) must touch nothing.
        ProjectSettingsPatch::default().apply_to(&mut pref);
        assert_eq!(pref.archive_days, Some(30));
    }

    #[test]
    fn stamp_from_registry_applies_all_overrides_not_just_worktrees() {
        let roots = crate::TempRoots::new();
        // A loaded (committed-file) config + a registry entry with full overrides:
        // stamp_from_registry must overlay every override field, not only worktrees
        // (so the env/cwd-walk resolution paths match effective_config).
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"committed/tasks.db\"\n\
             worktrees = [\"committed\"]\narchive_days = 30\nlog_retention_days = 90\n",
        )
        .unwrap();
        let mut cfg = ProjectConfig::load(&root, &roots).unwrap();

        let mut reg = UserConfig::default();
        reg.register("proj", cfg.root.clone());
        {
            let e = reg.projects.get_mut("proj").unwrap();
            e.archive_days = Some(7);
            e.log_retention_days = Some(14);
            e.worktrees_dir = Some("~/wt/proj".to_string());
            e.dispatch_steps = Some(vec!["/clear".to_string()]);
            e.worktrees = Some(vec![WorktreeEntry::name_only("registry-wt")]);
        }

        stamp_from_registry(&mut cfg, &reg);
        assert_eq!(cfg.tasks.archive_days, 7, "archive_days override applied");
        assert_eq!(cfg.tasks.log_retention_days, 14);
        assert_eq!(cfg.project.worktrees_dir.as_deref(), Some("~/wt/proj"));
        assert_eq!(cfg.dispatch.claude_steps, vec!["/clear".to_string()]);
        assert_eq!(cfg.worktrees(), vec!["registry-wt".to_string()]);
    }

    #[test]
    fn project_ref_by_root_matches_canonically() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let mut reg = UserConfig::default();
        reg.register("proj", root.clone());

        assert!(reg.project_ref_by_root(&root).is_some());
        // A trailing-slash / non-canonical form of the same dir still matches.
        assert!(reg.project_ref_by_root(&root.join(".")).is_some());
        assert!(reg.project_ref_by_root(tmp.path()).is_none());
    }

    // --- effective_config: keitora.toml optional + registry overlay ---

    #[test]
    fn unreserved_project_name_falls_back_to_the_folder() {
        let root = Path::new("/repos/proj");
        assert_eq!(unreserved_project_name("proj", root), "proj");
        assert_eq!(unreserved_project_name("__keitora2", root), "__keitora2");
        assert_eq!(unreserved_project_name("__keitora", root), "proj");
        assert_eq!(
            unreserved_project_name("__keitora", Path::new("/repos/__keitora")),
            "__keitora-project"
        );
        assert_eq!(
            unreserved_project_name("__keitora", Path::new("/")),
            "__keitora-project"
        );
    }

    #[test]
    fn a_committed_reserved_name_resolves_to_the_folder_name() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]
name = \"__keitora\"

[tasks]
db_path = \"tasks.db\"
",
        )
        .unwrap();
        assert_eq!(
            ProjectConfig::load(&root, &roots).unwrap().project.name,
            "proj"
        );
        let pref = ProjectRef::new(root.clone());
        assert_eq!(
            effective_config(&pref, &roots).unwrap().project.name,
            "proj"
        );
    }

    #[test]
    fn a_fileless_reserved_folder_never_resolves_to_the_reserved_name() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("__keitora");
        std::fs::create_dir_all(&root).unwrap();
        let cfg = effective_config(&ProjectRef::new(root), &roots).unwrap();
        assert_eq!(cfg.project.name, "__keitora-project");
    }

    // --- resolution order --------------------------------------------------------

    fn toml_with(name: &str, worktrees_dir: Option<&str>, db_path: &str) -> String {
        let wt = worktrees_dir
            .map(|d| format!("worktrees_dir = \"{d}\"\n"))
            .unwrap_or_default();
        format!("[project]\nname = \"{name}\"\n{wt}\n[tasks]\ndb_path = \"{db_path}\"\n")
    }

    #[test]
    fn a_registry_db_override_is_applied_before_the_default_is_expanded() {
        let roots = TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let name = "ovr-order-5f3";
        let root = tmp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let mut pref = ProjectRef::new(root.clone());
        pref.db_path = Some(tmp.path().join("mine.db"));
        let cfg = effective_config(&pref, &roots).unwrap();
        assert_eq!(
            cfg.tasks.db_path,
            normalize_db_path(&tmp.path().join("mine.db"), &cfg.root, None)
        );
        // The scaffold's default DB folder was never made either.
        assert!(!roots.keitora_home().join(name).exists());
    }

    #[test]
    fn a_raw_load_keeps_the_paths_as_written() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("keitora.toml"),
            toml_with("rawload", Some("../wt"), "shared/tasks.db"),
        )
        .unwrap();
        let raw = ProjectConfig::load_raw(tmp.path()).unwrap();
        assert_eq!(raw.tasks.db_path, PathBuf::from("shared/tasks.db"));
        let loaded = ProjectConfig::load(tmp.path(), &roots).unwrap();
        assert_eq!(
            loaded.tasks.db_path,
            normalize_db_path(Path::new("shared/tasks.db"), &raw.root, Some(&roots))
        );
    }

    #[test]
    fn effective_config_fileless_uses_scaffold_defaults() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("acme");
        std::fs::create_dir_all(&root).unwrap();
        // No keitora.toml is written.
        assert!(!root.join("keitora.toml").exists());

        let pref = ProjectRef::new(root.clone());
        let cfg = effective_config(&pref, &roots).unwrap();

        assert_eq!(cfg.project.name, "acme", "name = root basename");
        assert_eq!(cfg.tasks.archive_days, 30);
        assert_eq!(cfg.tasks.log_retention_days, 90);
        // db_path is the scaffold default, normalized to an absolute path exactly as
        // load() would produce — the normalization-drift guard.
        let want = normalize_db_path(
            &PathBuf::from("~/.keitora/acme/shared/tasks.db"),
            &canonicalize_root(&root),
            Some(&roots),
        );
        assert_eq!(cfg.tasks.db_path, want);
        assert!(cfg.tasks.db_path.is_absolute());
        // The scaffold lists the main worktree; effective list falls through to it.
        assert_eq!(cfg.worktrees(), vec!["acme".to_string()]);
    }

    #[test]
    fn effective_config_registry_overrides_win_over_committed() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]\nname = \"proj\"\nworktrees_dir = \"~/.keitora/proj\"\n\n\
             [tasks]\ndb_path = \"shared/tasks.db\"\nworktrees = [\"proj\"]\n\
             archive_days = 30\nlog_retention_days = 90\n\n\
             [dispatch]\nsteps = [\"/committed\"]\n",
        )
        .unwrap();

        // No overrides → committed values used.
        let bare = ProjectRef::new(root.clone());
        let cfg = effective_config(&bare, &roots).unwrap();
        assert_eq!(cfg.tasks.archive_days, 30);
        assert_eq!(cfg.tasks.log_retention_days, 90);
        assert_eq!(cfg.dispatch.claude_steps, vec!["/committed".to_string()]);

        // Overrides set → registry wins per field.
        let over = ProjectRef {
            db_path: Some(PathBuf::from("custom/db.sqlite")),
            worktrees_dir: Some("~/wt/proj".to_string()),
            archive_days: Some(7),
            log_retention_days: Some(14),
            dispatch_steps: Some(vec!["/clear".to_string(), "/park".to_string()]),
            ..ProjectRef::new(root.clone())
        };
        let cfg = effective_config(&over, &roots).unwrap();
        assert_eq!(cfg.tasks.archive_days, 7);
        assert_eq!(cfg.tasks.log_retention_days, 14);
        assert_eq!(cfg.project.worktrees_dir.as_deref(), Some("~/wt/proj"));
        assert_eq!(
            cfg.dispatch.claude_steps,
            vec!["/clear".to_string(), "/park".to_string()]
        );
        assert!(cfg.tasks.db_path.ends_with("custom/db.sqlite"));
        assert!(cfg.tasks.db_path.is_absolute());
    }

    #[test]
    fn effective_config_worktrees_semantics() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"t.db\"\n\
             worktrees = [\"committed\"]\n",
        )
        .unwrap();

        // None → committed fallback.
        let cfg = effective_config(&ProjectRef::new(root.clone()), &roots).unwrap();
        assert_eq!(cfg.worktrees(), vec!["committed".to_string()]);

        // Some([]) → explicitly empty, NOT the committed fallback.
        let empty = ProjectRef {
            worktrees: Some(vec![]),
            ..ProjectRef::new(root.clone())
        };
        assert!(effective_config(&empty, &roots)
            .unwrap()
            .worktrees()
            .is_empty());
    }

    #[test]
    fn fileless_project_resolves_from_its_folder_under_the_roots() {
        let roots = TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let proj = tmp.path().join("fileless");
        std::fs::create_dir_all(&proj).unwrap();
        // No keitora.toml — registered file-less in the roots' registry.
        let mut reg = UserConfig::default();
        reg.register("fileless", proj.clone());
        reg.save_to(&roots.registry_path()).unwrap();

        let cfg = resolve_in(&roots, None, &proj).unwrap();
        assert_eq!(cfg.project.name, "fileless");
        assert_eq!(
            cfg.tasks.db_path,
            roots.keitora_home().join("fileless/shared/tasks.db")
        );
    }

    // --- Unit 5b: [dispatch] config section ---

    #[test]
    fn dispatch_config_is_empty_by_default_and_not_when_stepped() {
        assert!(DispatchConfig::default().is_empty());
        let cfg = DispatchConfig {
            claude_steps: vec!["/clear".to_string()],
            codex_steps: vec![],
            antigravity_steps: vec![],
        };
        assert!(!cfg.is_empty());
    }

    /// Writes a minimal valid project `keitora.toml` plus `extra` and returns its dir.
    fn minimal_project_toml(extra: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        let base =
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n";
        std::fs::write(project.join("keitora.toml"), format!("{base}{extra}")).unwrap();
        (tmp, project)
    }

    #[test]
    fn legacy_daemon_table_in_project_config_is_ignored() {
        let roots = crate::TempRoots::new();
        let (_tmp, project) = minimal_project_toml(
            "
[daemon]
scrollback_lines = 5000
idle_shutdown_secs = 60
",
        );
        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        assert_eq!(cfg.project.name, "proj");
        assert_eq!(cfg.tasks.backend, "sqlite");
        assert!(cfg.tasks.worktrees.is_empty());
    }

    #[test]
    fn dispatch_section_round_trips() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n\n\
             [dispatch]\nsteps = [\"/clear\", \"/park\", \"/workflow {task_number}\"]\n",
        )
        .unwrap();

        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        assert_eq!(
            cfg.dispatch.claude_steps,
            vec![
                "/clear".to_string(),
                "/park".to_string(),
                "/workflow {task_number}".to_string()
            ]
        );
        assert!(!cfg.dispatch.is_empty());
    }

    #[test]
    fn no_dispatch_section_loads_empty() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("proj");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n",
        )
        .unwrap();

        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        assert!(cfg.dispatch.is_empty());
    }

    #[test]
    fn write_initial_appends_commented_dispatch_hint_only_when_empty() {
        let roots = crate::TempRoots::new();
        let mut env = crate::test_env::EnvOverride::lock();
        env.temp_dir_for(crate::KEITORA_HOME_ENV);
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("acme");
        std::fs::create_dir_all(&root).unwrap();

        // Creation (write_initial) with empty dispatch → commented example present,
        // and the file still parses.
        let cfg = ProjectConfig::scaffold(&root);
        cfg.write_initial().unwrap();
        let raw = std::fs::read_to_string(root.join("keitora.toml")).unwrap();
        assert!(
            raw.contains("# [dispatch]"),
            "hint should be present:\n{raw}"
        );
        let reloaded = ProjectConfig::load(&root, &roots).unwrap();
        assert!(reloaded.dispatch.is_empty());

        // A plain write() of the same empty config must NOT (re)introduce the hint —
        // it would clobber user edits / resurrect a deleted comment on every rewrite.
        cfg.write().unwrap();
        let raw_rewrite = std::fs::read_to_string(root.join("keitora.toml")).unwrap();
        assert!(
            !raw_rewrite.contains("# [dispatch]"),
            "plain write() must not append the hint:\n{raw_rewrite}"
        );

        // Configured dispatch → real table, no commented hint (even via write_initial).
        let mut configured = ProjectConfig::scaffold(&root);
        configured.dispatch.claude_steps = vec!["/clear".to_string()];
        configured.write_initial().unwrap();
        let raw2 = std::fs::read_to_string(root.join("keitora.toml")).unwrap();
        assert!(
            !raw2.contains("# [dispatch]"),
            "no hint when configured:\n{raw2}"
        );
        assert!(raw2.contains("[dispatch]"), "real section written:\n{raw2}");
        let reloaded2 = ProjectConfig::load(&root, &roots).unwrap();
        assert_eq!(reloaded2.dispatch.claude_steps, vec!["/clear".to_string()]);
    }

    // --- Unit 6: No-config case ---

    #[test]
    fn no_config_yields_not_found() {
        let roots = TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        // No project env, no keitora.toml on the walk, no registry match → NotFound.
        assert!(matches!(
            resolve_in(&roots, None, &empty).unwrap_err(),
            ResolveError::NotFound
        ));
    }

    #[test]
    fn classify_worktree_covers_states() {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path();

        assert_eq!(
            classify_worktree(&base.join("missing")),
            WorktreeStatus::Missing
        );

        let file = base.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(classify_worktree(&file), WorktreeStatus::NotDir);

        let nogit = base.join("nogit");
        std::fs::create_dir_all(&nogit).unwrap();
        assert_eq!(classify_worktree(&nogit), WorktreeStatus::NotGit);

        let git = base.join("git");
        std::fs::create_dir_all(git.join(".git")).unwrap();
        assert_eq!(classify_worktree(&git), WorktreeStatus::Available);
    }

    // --- Claude path: parsing, which-search, resolution precedence ---

    /// The quick name is the one a full resolve gives: the committed name, a reserved one
    /// renamed, the scaffold's for a file-less project; `None` for a file naming none.
    #[test]
    fn quick_project_name_matches_the_resolved_name() {
        let roots = crate::TempRoots::new();
        let _env = crate::test_env::EnvOverride::isolated();
        let tmp = TempDir::new().unwrap();
        let named = tmp.path().join("proj");
        std::fs::create_dir_all(&named).unwrap();
        let mut committed = ProjectConfig::scaffold(&named);
        committed.project.name = "my-game".into();
        let text = toml::to_string(&committed).unwrap();
        std::fs::write(named.join("keitora.toml"), text).unwrap();
        let bare = tmp.path().join("other-proj");
        std::fs::create_dir_all(&bare).unwrap();
        for dir in [&named, &bare] {
            let pref = ProjectRef::new(dir.clone());
            assert_eq!(
                quick_project_name(&pref),
                Some(effective_config(&pref, &roots).unwrap().project.name),
                "{}",
                dir.display()
            );
        }
        let nameless = tmp.path().join("shared-tools");
        std::fs::create_dir_all(&nameless).unwrap();
        std::fs::write(nameless.join("keitora.toml"), "[tasks]\n").unwrap();
        assert_eq!(quick_project_name(&ProjectRef::new(nameless)), None);
    }

    #[test]
    fn cli_kind_from_name_accepts_config_key_and_binary() {
        for c in CliKind::ALL {
            assert_eq!(CliKind::from_name(c.spec().config_key), Some(c));
            assert_eq!(CliKind::from_name(c.spec().binary), Some(c));
        }
        assert_eq!(CliKind::from_name("agy"), Some(CliKind::Antigravity));
        assert_eq!(CliKind::from_name("Claude"), None, "case-sensitive");
        assert_eq!(CliKind::from_name(""), None);
        assert_eq!(CliKind::from_name("gemini"), None);
    }

    #[test]
    fn resolve_keitora_path_prefers_project_then_user_and_expands_tilde() {
        let roots = crate::TempRoots::new();
        let mut user = UserConfig::default();
        // Nothing configured anywhere → no override (caller falls back to PATH).
        assert_eq!(resolve_keitora_path(None, &user, &roots), None);

        // User-level only.
        user.cli.path = Some("/user/bin/keitora".to_string());
        assert_eq!(
            resolve_keitora_path(None, &user, &roots).as_deref(),
            Some("/user/bin/keitora")
        );

        // Project override wins over the user-level default.
        let mut pc = ProjectConfig::scaffold(Path::new("/tmp/acme"));
        pc.cli.path = Some("/project/bin/keitora".to_string());
        assert_eq!(
            resolve_keitora_path(Some(&pc), &user, &roots).as_deref(),
            Some("/project/bin/keitora")
        );

        // `~` is expanded to the roots' user profile.
        pc.cli.path = Some("~/bin/keitora".to_string());
        let home = roots.user_profile();
        assert_eq!(
            resolve_keitora_path(Some(&pc), &user, &roots).as_deref(),
            Some(home.join("bin/keitora").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn project_cli_table_round_trips_and_omits_when_empty() {
        // Empty `[cli]` table is omitted; a set path round-trips through TOML.
        let mut pc = ProjectConfig::scaffold(Path::new("/tmp/acme"));
        let toml_empty = toml::to_string(&pc).unwrap();
        assert!(
            !toml_empty.contains("[cli]"),
            "empty cli must be omitted; got:\n{toml_empty}"
        );

        pc.cli.path = Some("/abs/keitora".to_string());
        let toml_set = toml::to_string(&pc).unwrap();
        let back: ProjectConfig = toml::from_str(&toml_set).unwrap();
        assert_eq!(back.cli.path.as_deref(), Some("/abs/keitora"));
    }

    #[test]
    fn user_config_claude_round_trips_and_omits_when_empty() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("keitora/keitora.toml");

        // Empty claude table is omitted from the serialized TOML.
        let empty = UserConfig::default();
        empty.save_to(&path).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("[claude]"),
            "empty claude must be omitted; got:\n{raw}"
        );

        // A set path round-trips.
        let mut cfg = UserConfig::default();
        cfg.set_claude_path("/Users/x/.local/bin/claude");
        cfg.save_to(&path).unwrap();
        let loaded = UserConfig::load_from(&path).unwrap();
        assert_eq!(
            loaded.claude.path.as_deref(),
            Some("/Users/x/.local/bin/claude")
        );
    }

    // --- Tilde / absolute / default worktree path resolution ---

    /// Build a `ProjectConfig` with an explicit `worktrees_dir` for resolution tests.
    fn pc_with_worktrees_dir(root: &Path, name: &str, dir: Option<&str>) -> ProjectConfig {
        ProjectConfig {
            root: root.to_path_buf(),
            effective_worktrees: None,
            roots: None,
            project: ProjectMeta {
                name: name.to_string(),
                worktrees_dir: dir.map(str::to_string),
                base_branch: None,
                diff_base: None,
            },
            tasks: TaskConfig {
                db_path: PathBuf::from("shared/tasks.db"),
                worktrees: vec![],
                archive_days: 30,
                log_retention_days: 90,
                backend: "sqlite".to_string(),
                github: None,
            },
            claude: ProviderConfig::default(),
            codex: ProviderConfig::default(),
            antigravity: ProviderConfig::default(),
            cli: CliConfig::default(),
            dispatch: DispatchConfig::default(),
        }
    }

    #[test]
    fn worktrees_root_resolves_tilde_absolute_default_and_relative() {
        let roots = TempRoots::new();
        let keitora_home = roots.keitora_home();
        let root = PathBuf::from("/Users/x/code/keitora");
        let pc = |name: &str, dir: Option<&str>| {
            pc_with_worktrees_dir(&root, name, dir).with_roots(&roots)
        };

        // Some("~/.keitora/foo") → under the roots' Keitora home.
        let tilde = pc("keitora", Some("~/.keitora/foo")).worktrees_root();
        assert_eq!(tilde, keitora_home.join("foo"));

        // Some("/tmp/abs") → used verbatim (absolute replaces root).
        let abs = pc("keitora", Some("/tmp/abs")).worktrees_root();
        assert_eq!(abs, PathBuf::from("/tmp/abs"));

        // None → ~/.keitora/<project name>.
        let dflt = pc("myproj", None).worktrees_root();
        assert_eq!(dflt, keitora_home.join("myproj"));

        // Some("../rel") → joined under root, normalized (existing behavior).
        let rel = pc("keitora", Some("../rel")).worktrees_root();
        assert_eq!(rel, PathBuf::from("/Users/x/code/rel"));
    }

    /// Every path a file-less project resolves to by default: its worktrees folder, task DB
    /// and GitHub sidecar.
    fn fileless_paths(pc: &ProjectConfig) -> [PathBuf; 3] {
        [
            pc.worktrees_root(),
            pc.tasks.db_path.clone(),
            pc.resolve_sidecar_path()
                .expect("a stamped config has a sidecar"),
        ]
    }

    #[test]
    fn explicit_roots_ignore_the_environment() {
        let mut env = EnvOverride::lock();
        // Every variable that once moved these paths points somewhere else.
        let elsewhere: Vec<PathBuf> = [
            crate::KEITORA_HOME_ENV,
            CONFIG_HOME_ENV,
            "HOME",
            "USERPROFILE",
        ]
        .into_iter()
        .map(|var| env.temp_dir_for(var))
        .collect();
        let roots = TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();

        let pc = effective_config(&ProjectRef::new(root), &roots).unwrap();
        for path in fileless_paths(&pc) {
            assert!(
                path.starts_with(roots.dir()),
                "{} is outside the roots",
                path.display()
            );
            for dir in &elsewhere {
                assert!(!path.starts_with(dir), "{} follows the env", path.display());
            }
        }
        assert_eq!(pc.worktrees_root(), roots.keitora_home().join("proj"));
        assert_eq!(
            pc.tasks.db_path,
            roots.keitora_home().join("proj/shared/tasks.db")
        );
    }

    #[test]
    fn a_home_only_run_never_reaches_the_real_profile() {
        // The roots a run given only a home root builds: one folder, three subfolders.
        let tmp = TempDir::new().unwrap();
        let home_root = tmp.path().join("root");
        let roots = PathRoots::new(
            home_root.join("home"),
            home_root.join("config"),
            home_root.join("user"),
        );
        let project = tmp.path().join("proj");
        std::fs::create_dir_all(&project).unwrap();

        let pc = effective_config(&ProjectRef::new(project), &roots).unwrap();
        for path in fileless_paths(&pc) {
            assert!(path.starts_with(&home_root), "{}", path.display());
            for live in crate::live_homes() {
                assert!(
                    !path.starts_with(&live),
                    "{} is under {}",
                    path.display(),
                    live.display()
                );
            }
        }
    }

    #[test]
    fn an_unstamped_config_leaves_a_tilde_path_alone() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("proj");
        let pc = ProjectConfig::scaffold(&root);
        assert!(pc.roots.is_none());
        // No roots: `~` is not expanded (it joins the root as written), and the default
        // sidecar has no folder to live in.
        let wt = pc.worktrees_root();
        assert!(
            wt.to_string_lossy().contains('~'),
            "a tilde path stays as written: {}",
            wt.display()
        );
        assert!(wt.starts_with(strip_extended_prefix(normalize(&root))));
        assert_eq!(pc.resolve_sidecar_path(), None);
    }

    #[test]
    fn load_raw_expands_nothing_and_load_stamps_roots() {
        let roots = TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            toml_with("proj", Some("~/.keitora/proj"), "~/.keitora/proj/tasks.db"),
        )
        .unwrap();

        let raw = ProjectConfig::load_raw(&root).unwrap();
        assert!(raw.roots.is_none());
        assert_eq!(raw.tasks.db_path, PathBuf::from("~/.keitora/proj/tasks.db"));

        let loaded = ProjectConfig::load(&root, &roots).unwrap();
        assert_eq!(loaded.roots.as_ref(), Some(&*roots));
        assert_eq!(
            loaded.tasks.db_path,
            roots.keitora_home().join("proj/tasks.db")
        );
        assert_eq!(loaded.worktrees_root(), roots.keitora_home().join("proj"));
    }

    #[test]
    fn scaffold_round_trips_to_expanded_absolute_paths() {
        let roots = crate::TempRoots::new();
        let keitora_home = roots.keitora_home();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("acme");
        std::fs::create_dir_all(&root).unwrap();

        // scaffold() emits tilde literals; write() preserves them on disk.
        let cfg = ProjectConfig::scaffold(&root);
        cfg.write().unwrap();

        // Re-parse from disk: db_path and worktrees_root resolve to the expanded
        // absolute paths under Keitora's home (the on-disk DB doesn't exist, so the
        // joined path is kept rather than canonicalized).
        let loaded = ProjectConfig::load(&root, &roots).unwrap();
        assert_eq!(
            loaded.tasks.db_path,
            keitora_home.join("acme/shared/tasks.db")
        );
        assert_eq!(loaded.worktrees_root(), keitora_home.join("acme"));
    }

    #[test]
    fn existing_relative_worktrees_dir_still_resolves_under_root() {
        let roots = crate::TempRoots::new();
        // Regression: a committed toml with the repo's own legacy
        // `worktrees_dir = "../keitora-worktrees"` must keep resolving against root
        // (the repo's own config must be unaffected by the new default).
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("keitora");
        write_project(&project, "keitora", &["keitora"], "../keitora-worktrees");

        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        assert_eq!(
            cfg.worktrees_root(),
            // worktrees_root strips the Windows `\\?\` prefix; mirror that in the
            // expected so the comparison holds on Windows (no-op on Unix).
            strip_extended_prefix(normalize(&root.join("keitora-worktrees")))
        );
    }

    #[test]
    fn legacy_pathless_entries_resolve_under_worktrees_dir() {
        let roots = crate::TempRoots::new();
        // A committed config whose entries are bare names (path: None) + a
        // `worktrees_dir` resolves each non-main name under the worktrees root,
        // exactly as the legacy reconstruction did. Mirrors the keitora-repo case.
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let project = root.join("keitora");
        write_project(
            &project,
            "keitora",
            &["keitora", "sayo"],
            "../keitora-worktrees",
        );

        let cfg = ProjectConfig::load(&project, &roots).unwrap();
        // Entries deserialized from bare strings → path: None.
        assert_eq!(
            cfg.tasks.worktrees,
            vec![
                WorktreeEntry::name_only("keitora"),
                WorktreeEntry::name_only("sayo"),
            ]
        );
        // Main worktree → root; a path-less linked name → worktrees_root/<name>.
        assert_eq!(cfg.worktree_path("keitora"), cfg.root.clone());
        assert_eq!(cfg.worktree_path("sayo"), cfg.worktrees_root().join("sayo"));
    }

    /// Run a git command in `dir`, panicking with stderr on failure.
    #[cfg(test)]
    fn git_in(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .no_window()
            .output()
            .expect("running git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn fileless_project_resolves_scattered_worktree_paths_as_available() {
        let roots = TempRoots::new();
        // The path-resolution bug, as a regression test. A file-less project (no
        // `worktrees_dir`, so the legacy reconstruction would point at
        // `~/.keitora/<name>/<wt>`) whose worktrees live at SCATTERED, non-default
        // paths. Persisted as entries carrying their explicit paths,
        // `worktree_path()` / `resolved_worktrees()` must return the STORED paths
        // and classify them Available — NOT `~/.keitora/...` → Missing.
        let tmp = TempDir::new().unwrap();
        let base = strip_extended_prefix(tmp.path().canonicalize().unwrap());

        // A real git repo as the project root (the "main" worktree).
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        git_in(&root, &["init", "-q"]);
        git_in(&root, &["config", "user.name", "Tester"]);
        git_in(&root, &["config", "user.email", "t@example.com"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["checkout", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), b"hi\n").unwrap();
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-q", "-m", "init"]);

        // Two linked worktrees at DELIBERATELY scattered locations — they share no
        // common `worktrees_dir` parent (the shared worktrees_dir parent case).
        let delta = base.join("proj-worktrees").join("delta");
        let gamma = base.join("scattered").join(".wt").join("gamma");
        std::fs::create_dir_all(delta.parent().unwrap()).unwrap();
        std::fs::create_dir_all(gamma.parent().unwrap()).unwrap();
        git_in(
            &root,
            &["worktree", "add", "-b", "wt/delta", delta.to_str().unwrap()],
        );
        git_in(
            &root,
            &["worktree", "add", "-b", "wt/gamma", gamma.to_str().unwrap()],
        );

        // A file-less project config (scaffold defaults: NO `worktrees_dir`, so the
        // legacy fallback would point at `~/.keitora/proj/<name>`). The worktree
        // entries carry their real, scattered paths.
        let mut pc = ProjectConfig::scaffold(&root).with_roots(&roots);
        pc.root = canonicalize_root(&root);
        pc.effective_worktrees = Some(vec![
            WorktreeEntry::name_only("proj"), // main → root
            WorktreeEntry::new("delta", delta.clone()),
            WorktreeEntry::new("gamma", gamma.clone()),
        ]);

        // worktree_path returns the STORED scattered paths, not ~/.keitora/...
        assert_eq!(pc.worktree_path("delta"), delta);
        assert_eq!(pc.worktree_path("gamma"), gamma);
        let home_keitora = roots.expand_tilde("~/.keitora");
        assert!(
            !pc.worktree_path("delta").starts_with(&home_keitora),
            "must NOT reconstruct under ~/.keitora"
        );

        // resolved_worktrees() classifies them Available at the stored paths.
        let shim = Config::from_project(pc);
        let resolved = shim
            .resolved_worktrees_with(&UserConfig::default())
            .unwrap();
        let by_name = |n: &str| resolved.iter().find(|w| w.name == n).unwrap();
        assert_eq!(by_name("delta").path, delta);
        assert_eq!(by_name("delta").status, WorktreeStatus::Available);
        assert_eq!(by_name("gamma").path, gamma);
        assert_eq!(by_name("gamma").status, WorktreeStatus::Available);
        // The main worktree resolves to root and is Available.
        assert_eq!(by_name("proj").path, shim.main_worktree_path());
        assert_eq!(by_name("proj").status, WorktreeStatus::Available);
    }

    #[test]
    fn registry_match_resolves_cwd_inside_scattered_worktree_path() {
        let roots = crate::TempRoots::new();
        // Fix 1: a file-less project (no committed keitora.toml, so no
        // `worktrees_dir` to reconstruct from) whose registry worktree entry
        // carries an explicit, SCATTERED path that is a sibling of the project
        // root. Running from inside that scattered worktree must resolve the
        // project — `registry_match` has to honor the STORED path, not the legacy
        // `worktrees_dir`-based reconstruction (which would point at `~/.keitora/...`
        // and never contain the cwd).

        let tmp = TempDir::new().unwrap();
        let base = strip_extended_prefix(tmp.path().canonicalize().unwrap());

        // Real git repo as the project root (the "main" worktree); no keitora.toml.
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        git_in(&root, &["init", "-q"]);
        git_in(&root, &["config", "user.name", "Tester"]);
        git_in(&root, &["config", "user.email", "t@example.com"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["checkout", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), b"hi\n").unwrap();
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-q", "-m", "init"]);

        // A linked worktree at a scattered location — a SIBLING of the project
        // root, sharing no `worktrees_dir` parent with it.
        let delta = base.join("proj-worktrees").join("delta");
        std::fs::create_dir_all(delta.parent().unwrap()).unwrap();
        git_in(
            &root,
            &["worktree", "add", "-b", "wt/delta", delta.to_str().unwrap()],
        );

        // Register the file-less project and pin the worktree list (registry
        // authority) with the explicit scattered path.
        let reg_path = roots.registry_path();
        let mut reg = UserConfig::default();
        reg.register("proj", root.clone());
        reg.projects.get_mut("proj").unwrap().worktrees = Some(vec![
            WorktreeEntry::name_only("proj"), // main → root
            WorktreeEntry::new("delta", delta.clone()),
        ]);
        reg.save_to(&reg_path).unwrap();

        // Sanity: the legacy reconstruction does NOT contain the scattered cwd,
        // so resolution succeeds only because the stored path is honored.
        let cfg = effective_config(reg.projects.get("proj").unwrap(), &roots).unwrap();
        assert!(
            !cfg.worktrees_root().join("delta").starts_with(&delta),
            "the worktrees_dir reconstruction must not point at the scattered path"
        );

        // Resolving with cwd inside the scattered worktree returns the project.
        let resolved = resolve_in(&roots, None, &delta).unwrap();
        assert_eq!(resolved.project.name, "proj");
        assert_eq!(resolved.root, strip_extended_prefix(root.clone()));
    }

    // -------------------------------------------------------------------------
    // [tasks.github] config
    // -------------------------------------------------------------------------

    /// A `[tasks]` block with no `[tasks.github]` section parses with `github == None`.
    /// Existing keitora.toml files are unaffected.
    #[test]
    fn tasks_without_github_section_parses_github_none() {
        let toml_str = r#"
[project]
name = "rpg-game"
worktrees_dir = "~/.keitora/rpg-game"

[tasks]
db_path = "~/.keitora/rpg-game/shared/tasks.db"
"#;
        let pc: ProjectConfig = toml::from_str(toml_str).unwrap();
        assert!(
            pc.tasks.github.is_none(),
            "expected github to be None when [tasks.github] is absent"
        );
        // Pre-existing fields are unaffected.
        assert_eq!(pc.tasks.archive_days, 30); // default
        assert_eq!(pc.tasks.backend, "sqlite"); // default
    }

    /// A full `[tasks.github]` block with owner/repo/project_number/status_map
    /// round-trips through TOML serialisation unchanged.
    #[test]
    fn github_task_config_round_trips() {
        use std::collections::BTreeMap;
        let toml_str = r#"
[project]
name = "rpg"
worktrees_dir = "~/.keitora/rpg"

[tasks]
db_path = "~/.keitora/rpg/shared/tasks.db"
backend = "github"

[tasks.github]
owner = "acme"
repo = "rpg-game"
project_number = 3
sidecar_path = "github-dispatch.db"

[tasks.github.status_map]
active = "In progress"
open = "Todo"
"#;
        let pc: ProjectConfig = toml::from_str(toml_str).unwrap();
        let gh = pc
            .tasks
            .github
            .as_ref()
            .expect("[tasks.github] should be Some");
        assert_eq!(gh.owner.as_deref(), Some("acme"));
        assert_eq!(gh.repo.as_deref(), Some("rpg-game"));
        assert_eq!(gh.project_number, Some(3));
        assert_eq!(gh.sidecar_path, Some(PathBuf::from("github-dispatch.db")));
        let mut expected_map = BTreeMap::new();
        expected_map.insert("active".to_string(), "In progress".to_string());
        expected_map.insert("open".to_string(), "Todo".to_string());
        assert_eq!(gh.status_map, expected_map);

        // Round-trip: serialize then re-parse; fields survive.
        let serialized = toml::to_string_pretty(&pc).unwrap();
        assert!(
            serialized.contains("owner = \"acme\""),
            "serialized toml missing owner: {serialized}"
        );
        assert!(
            serialized.contains("project_number = 3"),
            "serialized toml missing project_number: {serialized}"
        );
        assert!(
            serialized.contains("active = \"In progress\""),
            "serialized toml missing status_map entry: {serialized}"
        );

        let pc2: ProjectConfig = toml::from_str(&serialized).unwrap();
        assert_eq!(pc.tasks.github, pc2.tasks.github);
    }

    /// Adding a `[tasks.github]` block does not disturb `db_path` or `worktrees`.
    #[test]
    fn github_section_does_not_affect_db_path_and_worktrees() {
        let toml_str = r#"
[project]
name = "acme"
worktrees_dir = "~/.keitora/acme"

[tasks]
db_path = "~/.keitora/acme/shared/tasks.db"
worktrees = ["acme", "feature"]

[tasks.github]
owner = "acme-corp"
"#;
        let pc: ProjectConfig = toml::from_str(toml_str).unwrap();
        // The db_path and worktrees are preserved exactly.
        assert!(
            pc.tasks.db_path.ends_with("acme/shared/tasks.db"),
            "db_path changed: {:?}",
            pc.tasks.db_path
        );
        assert_eq!(
            pc.tasks.worktrees,
            vec![
                WorktreeEntry::name_only("acme"),
                WorktreeEntry::name_only("feature"),
            ]
        );
        // github field is populated.
        assert!(pc.tasks.github.is_some());
    }

    /// `GitHubTaskConfig::default()` produces all-None/empty fields (required for
    /// `#[serde(default)]` to work correctly).
    #[test]
    fn github_task_config_default_is_all_none() {
        let gh = GitHubTaskConfig::default();
        assert!(gh.owner.is_none());
        assert!(gh.repo.is_none());
        assert!(gh.project_number.is_none());
        assert!(gh.sidecar_path.is_none());
        assert!(gh.status_map.is_empty());
    }

    // -------------------------------------------------------------------------
    // sidecar_path resolution
    // -------------------------------------------------------------------------

    /// When `[tasks.github] sidecar_path` is set, `resolve_sidecar_path` returns
    /// it resolved against the project root (for relative paths).
    #[test]
    fn resolve_sidecar_path_uses_explicit_when_set() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();

        let mut pc = ProjectConfig::scaffold(&root);
        pc.root = root.clone();
        pc.tasks.github = Some(GitHubTaskConfig {
            sidecar_path: Some(PathBuf::from("dispatch.db")),
            ..Default::default()
        });

        let path = pc.resolve_sidecar_path().unwrap();
        // Relative "dispatch.db" resolves against root.
        assert_eq!(path, root.join("dispatch.db"));
    }

    /// When `sidecar_path` is absent, the default path is under the user config
    /// dir at `keitora/sidecars/<project-name>.db`.
    #[test]
    fn resolve_sidecar_path_default_uses_registry_dir() {
        let roots = TempRoots::new();
        let tmp2 = TempDir::new().unwrap();
        let root = tmp2.path().canonicalize().unwrap();
        let mut pc = ProjectConfig::scaffold(&root).with_roots(&roots);
        pc.project.name = "my-project".to_string();
        // No explicit sidecar_path.
        pc.tasks.github = Some(GitHubTaskConfig::default());

        let path = pc.resolve_sidecar_path().unwrap();
        assert_eq!(
            path,
            roots
                .config_home()
                .join("keitora")
                .join("sidecars")
                .join("my-project.db")
        );
    }

    /// When `[tasks.github]` is entirely absent, `resolve_sidecar_path` still
    /// returns the default path (falling through to the registry dir branch).
    #[test]
    fn resolve_sidecar_path_works_without_github_section() {
        let roots = TempRoots::new();
        let tmp2 = TempDir::new().unwrap();
        let root = tmp2.path().canonicalize().unwrap();
        let mut pc = ProjectConfig::scaffold(&root).with_roots(&roots);
        pc.project.name = "no-github".to_string();
        // github field is None (default for scaffold).
        assert!(pc.tasks.github.is_none());

        let path = pc.resolve_sidecar_path().unwrap();
        assert_eq!(path, roots.sidecars_dir().join("no-github.db"));
    }

    // --- WorktreeEntry serde ---

    /// (a) A TOML array mixing a bare string and a `{name,path}` table
    /// deserializes to the two expected entries.
    #[test]
    fn worktree_entry_deserialize_mixed_array() {
        #[derive(Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let toml = r#"
            list = ["delta", { name = "gamma", path = "D:\\repos\\keitora-worktrees\\gamma" }]
        "#;
        let wrap: Wrap = toml::from_str(toml).unwrap();
        assert_eq!(
            wrap.list,
            vec![
                WorktreeEntry::name_only("delta"),
                WorktreeEntry::new("gamma", "D:\\repos\\keitora-worktrees\\gamma"),
            ]
        );
    }

    /// (a2) Fix 5: a hand-edited path-less inline table
    /// (`{ name = "x" }`) deserializes to `{name: "x", path: None}` rather than
    /// failing the whole config load (the `Table.path` field is optional).
    #[test]
    fn worktree_entry_deserialize_pathless_table() {
        #[derive(Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let toml = r#"
            list = [{ name = "x" }]
        "#;
        let wrap: Wrap = toml::from_str(toml).unwrap();
        assert_eq!(wrap.list, vec![WorktreeEntry::name_only("x")]);
        assert_eq!(wrap.list[0].path, None);
    }

    /// (b) Round-trip a MIXED vec (a name-only + a name+path) via
    /// serialize → deserialize and assert equality. This is the linchpin risk.
    #[test]
    fn worktree_entry_roundtrip_mixed_vec() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let input = vec![
            WorktreeEntry::name_only("a"),
            WorktreeEntry::new("b", "/p/b"),
        ];
        let serialized = toml::to_string(&Wrap {
            list: input.clone(),
        })
        .unwrap();
        let back: Wrap = toml::from_str(&serialized).unwrap();
        assert_eq!(back.list, input, "serialized form was:\n{serialized}");
    }

    /// (c) Round-trip an all-`Some` vec → all inline tables → deserialize equal.
    #[test]
    fn worktree_entry_roundtrip_all_some() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let input = vec![
            WorktreeEntry::new("a", "/p/a"),
            WorktreeEntry::new("b", "D:\\repos\\b"),
        ];
        let serialized = toml::to_string(&Wrap {
            list: input.clone(),
        })
        .unwrap();
        let back: Wrap = toml::from_str(&serialized).unwrap();
        assert_eq!(back.list, input, "serialized form was:\n{serialized}");
    }

    /// (d) Round-trip a vec INSIDE a struct field with `#[serde(default)]`
    /// (mimics the real `ProjectRef`/registry serialization path) via
    /// `toml::to_string` + `toml::from_str`.
    #[test]
    fn worktree_entry_roundtrip_in_struct_field() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct ProjectRefLike {
            path: PathBuf,
            #[serde(default)]
            worktrees: Vec<WorktreeEntry>,
        }
        let input = ProjectRefLike {
            path: PathBuf::from("D:\\repos\\proj"),
            worktrees: vec![
                WorktreeEntry::name_only("delta"),
                WorktreeEntry::new("gamma", "D:\\repos\\proj-worktrees\\gamma"),
            ],
        };
        let serialized = toml::to_string(&input).unwrap();
        let back: ProjectRefLike = toml::from_str(&serialized).unwrap();
        assert_eq!(back, input, "serialized form was:\n{serialized}");

        // The `#[serde(default)]` key may also be omitted entirely.
        let omitted: ProjectRefLike = toml::from_str("path = \"D:\\\\repos\\\\x\"\n").unwrap();
        assert!(omitted.worktrees.is_empty());
    }

    // --- CliKind, ProviderConfig, per-CLI dispatch, resolvers ---

    /// I1 regression: a path-less entry carrying `cli`/`codex_thread_id` must
    /// serialize through the inline-table form (not collapse to a bare string and
    /// silently drop those fields) and round-trip equal.
    #[test]
    fn worktree_entry_pathless_with_cli_serializes_as_table() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let entry = WorktreeEntry {
            name: "delta".to_string(),
            path: None,
            cli: Some(CliKind::Codex),
            codex_thread_id: Some("thread-abc".to_string()),
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        };
        let serialized = toml::to_string(&Wrap {
            list: vec![entry.clone()],
        })
        .unwrap();
        // Must be the table form, not a bare `"delta"` string.
        assert!(
            serialized.contains("name = \"delta\""),
            "path-less entry with cli must serialize as a table:\n{serialized}"
        );
        assert!(serialized.contains("cli = \"codex\""), "got:\n{serialized}");
        assert!(
            serialized.contains("codex_thread_id = \"thread-abc\""),
            "got:\n{serialized}"
        );
        let back: Wrap = toml::from_str(&serialized).unwrap();
        assert_eq!(
            back.list,
            vec![entry],
            "round-trip must preserve all fields"
        );
    }

    #[test]
    fn worktree_entry_pathless_with_claude_session_id_serializes_as_table() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            list: Vec<WorktreeEntry>,
        }
        let mut entry = WorktreeEntry::name_only("delta");
        entry.claude_session_id = Some("sess-uuid-1".to_string());
        let serialized = toml::to_string(&Wrap {
            list: vec![entry.clone()],
        })
        .unwrap();
        assert!(
            serialized.contains("name = \"delta\""),
            "path-less entry with claude_session_id must serialize as a table:\n{serialized}"
        );
        assert!(
            serialized.contains("claude_session_id = \"sess-uuid-1\""),
            "got:\n{serialized}"
        );
        let back: Wrap = toml::from_str(&serialized).unwrap();
        assert_eq!(
            back.list,
            vec![entry],
            "round-trip must preserve claude_session_id"
        );
    }

    /// I2: `set_project_worktrees_by_root` must preserve an existing entry's
    /// `cli`/`codex_thread_id` when the incoming entry of the same name omits them
    /// (the `host::set_worktrees` `{name, path}`-only scenario).
    #[test]
    fn set_project_worktrees_by_root_merges_registry_only_fields() {
        let root = PathBuf::from("/code/acme");

        let mut reg = UserConfig::default();
        reg.register("acme", root.clone());
        // Seed an existing worktree carrying registry-only CLI fields.
        reg.projects.get_mut("acme").unwrap().worktrees = Some(vec![WorktreeEntry {
            name: "gamma".to_string(),
            path: Some(PathBuf::from("/code/acme-wt/gamma")),
            cli: Some(CliKind::Codex),
            codex_thread_id: Some("keep-me".to_string()),
            claude_session_id: Some("sid-keep".to_string()),
            antigravity_conversation_id: None,
            diff_base: None,
        }]);

        // Incoming edit carries only {name, path} — as the Settings UI would send.
        let incoming = vec![WorktreeEntry::new("gamma", "/code/acme-wt/gamma")];
        let matched = reg.set_project_worktrees_by_root(&root, &incoming);
        assert!(matched, "matching root must report matched");

        let merged = &reg.projects["acme"].worktrees.as_ref().unwrap()[0];
        assert_eq!(merged.cli, Some(CliKind::Codex), "cli must survive rewrite");
        assert_eq!(
            merged.codex_thread_id.as_deref(),
            Some("keep-me"),
            "codex_thread_id must survive rewrite"
        );
        assert_eq!(
            merged.claude_session_id.as_deref(),
            Some("sid-keep"),
            "claude_session_id must survive rewrite"
        );
    }

    /// Incoming values win over the existing ones when both are present.
    #[test]
    fn set_project_worktrees_by_root_incoming_cli_wins() {
        let root = PathBuf::from("/code/acme2");

        let mut reg = UserConfig::default();
        reg.register("acme2", root.clone());
        reg.projects.get_mut("acme2").unwrap().worktrees = Some(vec![WorktreeEntry {
            name: "gamma".to_string(),
            path: None,
            cli: Some(CliKind::Claude),
            codex_thread_id: None,
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        }]);

        let incoming = vec![WorktreeEntry {
            name: "gamma".to_string(),
            path: None,
            cli: Some(CliKind::Codex),
            codex_thread_id: None,
            claude_session_id: None,
            antigravity_conversation_id: None,
            diff_base: None,
        }];
        reg.set_project_worktrees_by_root(&root, &incoming);

        let merged = &reg.projects["acme2"].worktrees.as_ref().unwrap()[0];
        assert_eq!(merged.cli, Some(CliKind::Codex), "incoming cli must win");
    }

    /// Alias coverage: an existing `[claude] skip_permissions` + `[dispatch] steps`
    /// still deserialize (into `autonomy` / `claude_steps`) and the config
    /// re-serializes with the new key names, round-tripping unchanged values.
    #[test]
    fn legacy_claude_and_dispatch_aliases_deserialize() {
        let toml_text = "\
            [project]\nname = \"p\"\n\n\
            [tasks]\ndb_path = \"tasks.db\"\nworktrees = []\n\n\
            [claude]\nskip_permissions = true\n\n\
            [dispatch]\nsteps = [\"/clear\", \"/park\"]\n";
        let pc: ProjectConfig = toml::from_str(toml_text).unwrap();
        assert_eq!(pc.claude.autonomy, Some(true), "skip_permissions alias");
        assert_eq!(
            pc.dispatch.claude_steps,
            vec!["/clear".to_string(), "/park".to_string()],
            "steps alias"
        );
        // Re-serialize: values preserved, new key names emitted.
        let out = toml::to_string(&pc).unwrap();
        let back: ProjectConfig = toml::from_str(&out).unwrap();
        assert_eq!(back.claude.autonomy, Some(true));
        assert_eq!(
            back.dispatch.claude_steps,
            vec!["/clear".to_string(), "/park".to_string()]
        );
    }

    /// A fully-populated `[claude]` + `[codex]` config round-trips; an unconfigured
    /// `[codex]` table is omitted from freshly-written TOML (mirrors `[claude]`).
    #[test]
    fn codex_table_roundtrips_and_omits_when_empty() {
        let mut pc = ProjectConfig::scaffold(Path::new("/tmp/p"));
        // Unconfigured codex → omitted.
        let out_empty = toml::to_string(&pc).unwrap();
        assert!(
            !out_empty.contains("[codex]"),
            "empty [codex] must be omitted:\n{out_empty}"
        );

        pc.claude.path = Some("/bin/claude".to_string());
        pc.codex.path = Some("/bin/codex".to_string());
        pc.codex.autonomy = Some(true);
        let out = toml::to_string(&pc).unwrap();
        assert!(out.contains("[codex]"), "populated [codex] written:\n{out}");
        let back: ProjectConfig = toml::from_str(&out).unwrap();
        assert_eq!(back.codex.path.as_deref(), Some("/bin/codex"));
        assert_eq!(back.codex.autonomy, Some(true));
        assert_eq!(back.claude.path.as_deref(), Some("/bin/claude"));
    }

    /// `CliKind` serializes to the bare snake_case strings.
    #[test]
    fn cli_kind_serializes_snake_case() {
        assert_eq!(
            toml::Value::try_from(CliKind::Claude).unwrap().as_str(),
            Some("claude")
        );
        assert_eq!(
            toml::Value::try_from(CliKind::Codex).unwrap().as_str(),
            Some("codex")
        );
        assert_eq!(CliKind::default(), CliKind::Claude);
    }

    #[test]
    fn claude_session_id_accepts_only_safe_shell_tokens() {
        assert!(is_safe_session_id("1b4f1234-5678-90ab-cdef-1234567890ab"));
        assert!(is_safe_session_id("agent_session-1"));
        assert!(is_safe_session_id("0b9e6c3e-1f2a-4c5d-8e7f-a1b2c3d4e5f6"));

        for invalid in [
            "",
            " ",
            " session-id",
            "session id",
            "--continue",
            "session;whoami",
            "session|whoami",
            "session&whoami",
            "session/id",
            "session.id",
        ] {
            assert!(!is_safe_session_id(invalid), "accepted {invalid:?}");
        }
        assert!(!is_safe_session_id(&"a".repeat(129)));
    }

    /// `resolve_cli` precedence: worktree entry `cli` → user `default_cli` → Claude.
    #[test]
    fn resolve_cli_precedence() {
        let user_default_codex = UserConfig {
            default_cli: Some(CliKind::Codex),
            ..UserConfig::default()
        };
        let user_unset = UserConfig::default();

        // Unset everywhere → Claude.
        assert_eq!(resolve_cli(None, &user_unset), CliKind::Claude);
        // User default only → user value.
        assert_eq!(resolve_cli(None, &user_default_codex), CliKind::Codex);
        // Worktree entry wins over the user default (both directions).
        let wt_codex = WorktreeEntry {
            cli: Some(CliKind::Codex),
            ..WorktreeEntry::name_only("w")
        };
        let wt_claude = WorktreeEntry {
            cli: Some(CliKind::Claude),
            ..WorktreeEntry::name_only("w")
        };
        assert_eq!(resolve_cli(Some(&wt_codex), &user_unset), CliKind::Codex);
        assert_eq!(
            resolve_cli(Some(&wt_claude), &user_default_codex),
            CliKind::Claude
        );
        // Worktree entry with no cli falls through to the user default.
        let wt_none = WorktreeEntry::name_only("w");
        assert_eq!(
            resolve_cli(Some(&wt_none), &user_default_codex),
            CliKind::Codex
        );
    }

    /// `resolve_provider_path`/`resolve_autonomy` fall through project → user →
    /// hardcoded default, indexed per-CLI.
    #[test]
    fn resolve_provider_path_and_autonomy_precedence() {
        let user = UserConfig {
            claude: ProviderConfig {
                path: Some("/user/claude".to_string()),
                autonomy: Some(false),
            },
            codex: ProviderConfig {
                path: Some("/user/codex".to_string()),
                autonomy: Some(true),
            },
            ..UserConfig::default()
        };

        // User-only: each CLI resolves to its own user value.
        assert_eq!(
            resolve_provider_path(CliKind::Claude, None, &user).as_deref(),
            Some("/user/claude")
        );
        assert_eq!(
            resolve_provider_path(CliKind::Codex, None, &user).as_deref(),
            Some("/user/codex")
        );
        assert!(!resolve_autonomy(CliKind::Claude, None, &user));
        assert!(resolve_autonomy(CliKind::Codex, None, &user));

        // Project override wins per-CLI.
        let mut proj = ProjectConfig::scaffold(Path::new("/tmp/p"));
        proj.codex.path = Some("/proj/codex".to_string());
        proj.codex.autonomy = Some(false);
        assert_eq!(
            resolve_provider_path(CliKind::Codex, Some(&proj), &user).as_deref(),
            Some("/proj/codex"),
            "project codex path wins"
        );
        assert!(
            !resolve_autonomy(CliKind::Codex, Some(&proj), &user),
            "project codex autonomy (explicit false) wins over user true"
        );
        // A project that doesn't set claude falls through to the user's claude.
        assert_eq!(
            resolve_provider_path(CliKind::Claude, Some(&proj), &user).as_deref(),
            Some("/user/claude")
        );

        // Nothing configured anywhere → None / false.
        let empty = UserConfig::default();
        assert_eq!(resolve_provider_path(CliKind::Codex, None, &empty), None);
        assert!(!resolve_autonomy(CliKind::Codex, None, &empty));
    }

    /// Per-CLI dispatch overrides on `ProjectRef` stamp onto the right field.
    #[test]
    fn codex_dispatch_override_applies() {
        let mut cfg = ProjectConfig::scaffold(Path::new("/tmp/p"));
        cfg.root = PathBuf::from("/tmp/p");
        let over = ProjectRef {
            dispatch_steps: Some(vec!["/claude-step".to_string()]),
            codex_dispatch_steps: Some(vec!["/codex-step".to_string()]),
            ..ProjectRef::new(PathBuf::from("/tmp/p"))
        };
        apply_registry_overrides(&mut cfg, &over);
        assert_eq!(cfg.dispatch.claude_steps, vec!["/claude-step".to_string()]);
        assert_eq!(cfg.dispatch.codex_steps, vec!["/codex-step".to_string()]);
    }

    // --- provider model ---

    #[test]
    fn cli_kind_serde_round_trips_all_variants() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct W {
            cli: CliKind,
        }
        for (cli, name) in [
            (CliKind::Claude, "claude"),
            (CliKind::Codex, "codex"),
            (CliKind::Antigravity, "antigravity"),
        ] {
            let text = toml::to_string(&W { cli }).unwrap();
            assert_eq!(text.trim(), format!("cli = \"{name}\""));
            assert_eq!(toml::from_str::<W>(&text).unwrap(), W { cli });
        }
        assert!(toml::from_str::<W>("cli = \"gemini\"").is_err());
    }

    #[test]
    fn cli_kind_all_is_display_order() {
        assert_eq!(
            CliKind::ALL,
            [CliKind::Claude, CliKind::Codex, CliKind::Antigravity]
        );
        assert_eq!(CliKind::ALL.len(), CLI_COUNT);
    }

    #[test]
    fn spec_config_key_is_the_serde_name() {
        for c in CliKind::ALL {
            assert_eq!(
                serde_json::to_value(c).unwrap(),
                serde_json::Value::String(c.spec().config_key.to_string())
            );
        }
    }

    #[test]
    fn provider_specs_match_the_table() {
        for c in CliKind::ALL {
            assert_eq!(c.spec().cli, c);
        }
        let s = CliKind::Claude.spec();
        assert_eq!(
            (s.title, s.binary, s.herdr_kind, s.herdr_integration),
            ("Claude", "claude", "claude", "claude")
        );
        assert_eq!(s.herdr_agent_names, ["claude"]);
        let s = CliKind::Codex.spec();
        assert_eq!(
            (s.title, s.binary, s.herdr_kind, s.herdr_integration),
            ("Codex", "codex", "codex", "codex")
        );
        assert_eq!(s.herdr_agent_names, ["codex"]);
        let s = CliKind::Antigravity.spec();
        assert_eq!(
            (s.title, s.binary, s.herdr_kind, s.herdr_integration),
            ("Antigravity", "agy", "agy", "antigravity-cli")
        );
        assert_eq!(
            s.herdr_agent_names,
            ["antigravity_cli", "antigravity-cli", "agy"]
        );
        let on_switch: Vec<CliKind> = CliKind::ALL
            .into_iter()
            .filter(|c| c.spec().integration_on_switch)
            .collect();
        assert_eq!(on_switch, [CliKind::Antigravity]);
    }

    #[test]
    fn cli_kind_orders_by_declaration() {
        assert!(CliKind::Claude < CliKind::Codex);
        assert!(CliKind::Codex < CliKind::Antigravity);
    }

    #[test]
    fn antigravity_table_round_trips() {
        let user = UserConfig {
            antigravity: ProviderConfig {
                path: Some("/x/agy".to_string()),
                autonomy: Some(true),
            },
            ..UserConfig::default()
        };
        let text = toml::to_string(&user).unwrap();
        assert!(text.contains("[antigravity]"), "{text}");
        let back = toml::from_str::<UserConfig>(&text).unwrap();
        assert_eq!(back.antigravity.path.as_deref(), Some("/x/agy"));
        assert_eq!(back.antigravity.autonomy, Some(true));
        let empty = toml::to_string(&UserConfig::default()).unwrap();
        assert!(!empty.contains("antigravity"), "{empty}");
    }

    #[test]
    fn dispatch_is_empty_counts_antigravity_steps() {
        let cfg = DispatchConfig {
            antigravity_steps: vec!["a".into()],
            ..Default::default()
        };
        assert!(!cfg.is_empty());
    }

    #[test]
    fn updates_is_empty_counts_agent_skip_antigravity() {
        let cfg = UpdatesConfig {
            agent_skip_antigravity: Some("1.5.18".into()),
            ..Default::default()
        };
        assert!(!cfg.is_empty());
    }

    #[test]
    fn provider_selectors_cover_antigravity() {
        let user = UserConfig {
            antigravity: ProviderConfig {
                path: Some("/user/agy".to_string()),
                autonomy: Some(false),
            },
            ..UserConfig::default()
        };
        let mut proj = ProjectConfig::scaffold(Path::new("/tmp/p"));
        proj.antigravity.path = Some("/proj/agy".to_string());
        proj.antigravity.autonomy = Some(true);
        assert_eq!(
            resolve_provider_path(CliKind::Antigravity, None, &user).as_deref(),
            Some("/user/agy")
        );
        assert_eq!(
            resolve_provider_path(CliKind::Antigravity, Some(&proj), &user).as_deref(),
            Some("/proj/agy")
        );
        assert!(!resolve_autonomy(CliKind::Antigravity, None, &user));
        assert!(resolve_autonomy(CliKind::Antigravity, Some(&proj), &user));
    }

    // --- per-provider persistence ---

    #[test]
    fn project_antigravity_table_round_trips() {
        let mut proj = ProjectConfig::scaffold(Path::new("/tmp/p"));
        let without = toml::to_string(&proj).unwrap();
        assert!(!without.contains("antigravity"), "{without}");
        proj.antigravity.path = Some("/x/agy".to_string());
        proj.dispatch.antigravity_steps = vec!["/a".to_string()];
        let text = toml::to_string(&proj).unwrap();
        assert!(text.contains("[antigravity]"), "{text}");
        assert!(text.contains("antigravity_steps"), "{text}");
        let back: ProjectConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.antigravity.path.as_deref(), Some("/x/agy"));
        assert_eq!(back.dispatch.antigravity_steps, vec!["/a".to_string()]);
    }

    #[test]
    fn worktree_entry_round_trips_antigravity_conversation_id() {
        #[derive(Serialize, Deserialize)]
        struct W {
            wt: Vec<WorktreeEntry>,
        }
        let mut entry = WorktreeEntry::name_only("alpha");
        entry.antigravity_conversation_id = Some("conv-1".to_string());
        let text = toml::to_string(&W {
            wt: vec![entry.clone()],
        })
        .unwrap();
        assert!(
            text.contains("antigravity_conversation_id = \"conv-1\""),
            "path-less entry with an id must serialize as a table:\n{text}"
        );
        let back: W = toml::from_str(&text).unwrap();
        assert_eq!(back.wt, vec![entry]);

        let bare: W = toml::from_str("wt = [\"alpha\"]").unwrap();
        assert_eq!(bare.wt[0].antigravity_conversation_id, None);
    }

    #[test]
    fn merge_carries_forward_antigravity_conversation_id() {
        let mut old = WorktreeEntry::new("alpha", "/code/alpha");
        old.antigravity_conversation_id = Some("conv-1".to_string());
        let incoming = vec![WorktreeEntry::new("alpha", "/code/alpha")];
        let merged = merge_worktree_registry_fields(Some(&[old]), &incoming);
        assert_eq!(
            merged[0].antigravity_conversation_id.as_deref(),
            Some("conv-1")
        );
    }

    #[test]
    fn provider_ids_with_and_get() {
        let ids = ProviderIds::keep();
        for cli in CliKind::ALL {
            assert_eq!(ids.get(cli), &FieldIntent::Keep);
        }
        let ids = ProviderIds::keep().with(CliKind::Antigravity, FieldIntent::Set("c".into()));
        assert_eq!(ids.get(CliKind::Antigravity), &FieldIntent::Set("c".into()));
        assert_eq!(ids.get(CliKind::Claude), &FieldIntent::Keep);
        assert_eq!(ids.get(CliKind::Codex), &FieldIntent::Keep);
        let ids = ids.with(CliKind::Claude, FieldIntent::Clear);
        assert_eq!(ids.claude, FieldIntent::Clear);
        assert_eq!(ids.antigravity, FieldIntent::Set("c".into()));
    }

    #[test]
    fn provider_state_set_and_clear_antigravity_id() {
        let tmp = TempDir::new().unwrap();
        let (mut reg, root, mut current) = provider_fixture();
        current[1].codex_thread_id = Some("thr-1".into());
        current[1].claude_session_id = Some("sess-1".into());
        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Antigravity,
            ProviderIds::keep().with(CliKind::Antigravity, FieldIntent::Set("c1".into())),
            &current,
        );
        let reloaded = round_trip(&reg, &tmp);
        let e = entry_of(&reloaded, "acme", "feat");
        assert_eq!(e.cli, Some(CliKind::Antigravity));
        assert_eq!(e.antigravity_conversation_id.as_deref(), Some("c1"));
        assert_eq!(e.codex_thread_id.as_deref(), Some("thr-1"));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));

        reg.set_worktree_provider_state_by_root(
            &root,
            "feat",
            CliKind::Antigravity,
            ProviderIds::keep().with(CliKind::Antigravity, FieldIntent::Clear),
            &current,
        );
        let reloaded = round_trip(&reg, &tmp);
        let e = entry_of(&reloaded, "acme", "feat");
        assert_eq!(e.antigravity_conversation_id, None);
        assert_eq!(e.codex_thread_id.as_deref(), Some("thr-1"));
        assert_eq!(e.claude_session_id.as_deref(), Some("sess-1"));
    }

    #[test]
    fn antigravity_dispatch_override_flows_through_effective_config() {
        let roots = crate::TempRoots::new();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("keitora.toml"),
            "[project]\nname = \"proj\"\n\n[tasks]\ndb_path = \"tasks.db\"\n\n\
             [dispatch]\nantigravity_steps = [\"/committed\"]\n",
        )
        .unwrap();

        let mut pref = ProjectRef::new(root.clone());
        assert_eq!(
            effective_config(&pref, &roots)
                .unwrap()
                .dispatch
                .antigravity_steps,
            vec!["/committed".to_string()]
        );

        ProjectSettingsPatch {
            antigravity_dispatch_steps: Some(Some(vec!["s".to_string()])),
            ..Default::default()
        }
        .apply_to(&mut pref);
        assert_eq!(
            effective_config(&pref, &roots)
                .unwrap()
                .dispatch
                .antigravity_steps,
            vec!["s".to_string()]
        );

        ProjectSettingsPatch {
            antigravity_dispatch_steps: Some(None),
            ..Default::default()
        }
        .apply_to(&mut pref);
        assert_eq!(pref.antigravity_dispatch_steps, None);

        let mut cfg = UserConfig::default();
        cfg.register("p", PathBuf::from("/code/old"));
        cfg.projects
            .get_mut("p")
            .unwrap()
            .antigravity_dispatch_steps = Some(vec!["s".to_string()]);
        cfg.register("p", PathBuf::from("/code/old"));
        assert!(cfg.projects["p"].antigravity_dispatch_steps.is_some());
        cfg.register("p", PathBuf::from("/code/new"));
        assert!(cfg.projects["p"].antigravity_dispatch_steps.is_none());
    }
}
