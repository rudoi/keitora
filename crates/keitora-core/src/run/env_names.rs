//! The names of every environment variable the Run settings read, in one place, so a
//! rename is one edit here.

/// The app's data folder.
pub const DATA_DIR: &str = "KEITORA_DATA_DIR";
/// The app log's filter.
pub const LOG: &str = "KEITORA_LOG";
/// The app log's colour choice.
pub const LOG_STYLE: &str = "KEITORA_LOG_STYLE";
/// The updater's release feed (the `--update-url` flag wins over it).
pub const UPDATE_URL: &str = "KEITORA_UPDATE_URL";
/// Reduce motion, whatever the system says.
pub const REDUCED_MOTION: &str = "KEITORA_REDUCED_MOTION";
/// The marquee's switch.
pub const MARQUEE: &str = "KEITORA_MARQUEE";
/// The accessibility kill switch.
pub const A11Y: &str = "KEITORA_A11Y";
/// The copy a relaunched app waits out; dropped from the process when it is captured.
pub const AFTER_PID: &str = "KEITORA_AFTER_PID";
/// Set: no agent integration (hooks) is written.
pub const NO_AGENT_INTEGRATION: &str = "KEITORA_HERDR_NO_INTEGRATION";
/// Keitora's home (status.db, the hook log).
pub const KEITORA_HOME: &str = "KEITORA_HOME";
/// The OS-config base the registry lives under.
pub const CONFIG_HOME: &str = "KEITORA_CONFIG_HOME";
/// The user's profile folder, for a run that must not use the real one.
pub const USER_HOME: &str = "KEITORA_USER_HOME";
/// Claude's config folder.
pub const CLAUDE_CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";
/// Codex's home.
pub const CODEX_HOME: &str = "CODEX_HOME";
/// Antigravity's config folder.
pub const ANTIGRAVITY_CONFIG_DIR: &str = "ANTIGRAVITY_CLI_CONFIG_DIR";
/// The user's own stock herdr.
pub const HERDR_BIN: &str = "KEITORA_HERDR_BIN";
/// Where the panes' environment comes from: `stock` or `process`.
pub const PANE_ENV: &str = "KEITORA_PANE_ENV";
/// How long the terminal server lives: `detached` (the default) or `kill-on-close`.
pub const SERVER_LIFE: &str = "KEITORA_SERVER_LIFE";

/// The profile folder on Windows.
pub const USERPROFILE: &str = "USERPROFILE";
/// The profile folder elsewhere.
pub const HOME: &str = "HOME";
/// The local app-data base on Windows.
pub const LOCALAPPDATA: &str = "LOCALAPPDATA";
/// The state base elsewhere.
pub const XDG_STATE_HOME: &str = "XDG_STATE_HOME";
/// The executable search path.
pub const PATH: &str = "PATH";
/// The host's system variables a child process needs to start (`cmd.exe` and a CLI): what a
/// run's spawns, its flows and a Test home's launch keep from the host, in this order.
pub const SYSTEM_VARS: [&str; 5] = ["SystemRoot", "PATHEXT", "ComSpec", "SystemDrive", "windir"];
