//! Read-only hook facts: what is installed for a worktree and how its last launch went.
//! Pure reads (never a write): the remedies are each host's own hook writers. Read by
//! the health checks ([`crate::health`]).
//!
//! Every path read is an argument ([`FactsPaths`]) and the last launch is the host's
//! record, so nothing here resolves the user's home.

use std::path::Path;

use serde_json::Value;

use super::claude::{
    agy_command_path, every_event_has, exe_is_untrusted_for_bundled_cli, resolve_keitora_bin,
    KeitoraBinSources, CLAUDE_GATE_MAP, HOOK_MAP, HOOK_MARKER, HOOK_VERSION, PANE_MARKER_ENV,
};

/// Whether a Claude launch passes its hooks in a per-launch settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeSettings {
    /// Passed: the `--settings` argument.
    Applied(String),
    /// Why not (e.g. the project file holds the hooks, or the path would need
    /// shell quoting).
    Skipped(String),
    NotApplicable,
}

/// How the last launch of a session went, for the hook diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRecord {
    pub at_ms: i64,
    pub cli: keitora_tasks::CliKind,
    /// The args carried [`TRUST_BYPASS_FLAG`](super::claude::TRUST_BYPASS_FLAG).
    pub trust_bypass: bool,
    /// The env names the launch set.
    pub env_names: Vec<String>,
    pub claude_settings: ClaudeSettings,
    pub hook_version: u32,
    /// Why herdr refused to start the agent when it did, e.g. `agent_not_ready`
    /// while Claude's folder-trust dialog is up in a new worktree.
    pub start_refused: Option<String>,
}

/// Codex's side of a worktree's hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexFacts {
    /// `.codex/hooks.json` has our entry on every event we register.
    pub hooks_json_ok: bool,
    /// What Codex's own config says about the project (report only).
    pub project_trust: keitora_tasks::ProjectTrust,
}

/// Claude's side (Claude and Codex worktrees both get the project file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeFacts {
    /// `.claude/settings.local.json` has our entry on every event we register.
    pub hooks_installed: bool,
}

/// Antigravity's global hook entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyFacts {
    /// The global hooks file has the `keitora` key.
    pub key_present: bool,
    /// Every command of that key runs an absolute path to an existing file.
    pub path_ok: bool,
    /// The running app is translocated (or a cargo build): it offers no CLI.
    pub translocated: bool,
}

/// Everything [`hook_facts`] reports for one worktree. What the last launch did is
/// read from [`Self::last_launch`] through the methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookFacts {
    /// The `keitora` the worktree's hooks would run; `None`: no CLI resolvable.
    pub bin: Option<std::path::PathBuf>,
    /// `Some` for a Codex worktree.
    pub codex: Option<CodexFacts>,
    /// `Some` for Claude and Codex worktrees.
    pub claude: Option<ClaudeFacts>,
    /// `Some` for an Antigravity worktree.
    pub agy: Option<AgyFacts>,
    pub last_launch: Option<LaunchRecord>,
    /// The newest `ERROR` line of the hook log from inside this worktree, in the
    /// last 24 h.
    pub last_hook_error: Option<keitora_tasks::HookLogLine>,
}

impl HookFacts {
    /// The last launch used the current [`HOOK_VERSION`]; `true` with no launch.
    pub fn hook_version_ok(&self) -> bool {
        self.last_launch
            .as_ref()
            .is_none_or(|r| r.hook_version == HOOK_VERSION)
    }

    /// Whether the last Codex launch carried the hook-trust bypass; `None` without
    /// a Codex launch in this process (another provider's launch says nothing).
    pub fn trust_bypass_last_launch(&self) -> Option<bool> {
        self.last_launch
            .as_ref()
            .filter(|r| r.cli == keitora_tasks::CliKind::Codex)
            .map(|r| r.trust_bypass)
    }

    /// How the last launch passed Claude's hooks; `NotApplicable` without a launch.
    pub fn per_launch_settings(&self) -> ClaudeSettings {
        self.last_launch
            .as_ref()
            .map_or(ClaudeSettings::NotApplicable, |r| r.claude_settings.clone())
    }

    /// Whether the last launch set the pane marker; `None` without a launch.
    pub fn marker_env_ok(&self) -> Option<bool> {
        self.last_launch
            .as_ref()
            .map(|r| r.env_names.iter().any(|n| n == PANE_MARKER_ENV))
    }
}

/// Where [`hook_facts_in`] reads, injected so tests never touch a real home.
#[derive(Debug, Clone)]
pub struct FactsPaths {
    /// The hook log (`<keitora home>/logs/hooks.log`).
    pub hook_log: std::path::PathBuf,
    /// The global agy hooks file (`None`: no home).
    pub agy_hooks_file: Option<std::path::PathBuf>,
    /// Codex's `config.toml` (`None`: no Codex home).
    pub codex_config: Option<std::path::PathBuf>,
    /// The running app's executable.
    pub exe: Option<std::path::PathBuf>,
    /// Now, in unix seconds.
    pub now_s: i64,
}

/// Bytes of the hook log's tail [`hook_facts`] reads.
const HOOK_LOG_TAIL: u64 = 64 * 1024;
/// How far back [`HookFacts::last_hook_error`] looks.
const HOOK_ERROR_WINDOW_S: i64 = 24 * 60 * 60;

/// A JSON file's value; `None` when missing or unparsable.
pub fn read_json(file: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// Whether a `.claude/settings.local.json` value carries our hooks on every event.
fn claude_hooks_installed(v: &Value) -> bool {
    let events = HOOK_MAP
        .iter()
        .map(|(e, _, _)| *e)
        .chain(CLAUDE_GATE_MAP.iter().map(|(e, _)| *e));
    every_event_has(v, events, HOOK_MARKER)
}

/// The agy facts from the global hooks file's value (`None`: missing/unreadable).
fn agy_facts(doc: Option<&Value>, translocated: bool) -> AgyFacts {
    let key = doc
        .and_then(|d| d.get(super::antigravity::HOOK_NAME))
        .and_then(Value::as_object);
    let commands: Vec<&str> = key
        .into_iter()
        .flat_map(|k| k.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|h| h["command"].as_str())
        .collect();
    let path_ok = !commands.is_empty()
        && commands.iter().all(|c| {
            agy_command_path(c).is_some_and(|p| {
                let p = Path::new(p);
                p.is_absolute() && p.is_file()
            })
        });
    AgyFacts {
        key_present: key.is_some(),
        path_ok,
        translocated,
    }
}

/// The `ERROR` lines in the last [`HOOK_LOG_TAIL`] bytes of `log`, each with its
/// normalized `cwd` (empty when the log is missing or unreadable).
fn hook_log_errors(log: &Path) -> Vec<(String, keitora_tasks::HookLogLine)> {
    use keitora_tasks::path_key::{normalize_path, FOLD_CASE};
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> Option<String> {
        let mut f = std::fs::File::open(log).ok()?;
        let len = f.metadata().ok()?.len();
        let cut = len > HOOK_LOG_TAIL;
        if cut {
            f.seek(SeekFrom::Start(len - HOOK_LOG_TAIL)).ok()?;
        }
        let mut buf = Vec::new();
        f.take(HOOK_LOG_TAIL).read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        // A cut tail starts mid-line: drop it.
        Some(match (cut, text.split_once('\n')) {
            (true, Some((_, rest))) => rest.to_string(),
            (true, None) => String::new(),
            (false, _) => text.into_owned(),
        })
    };
    let Some(text) = read() else {
        return Vec::new();
    };
    text.lines()
        .filter_map(keitora_tasks::hook_log::parse_line)
        .filter(|l| l.level == keitora_tasks::HookLogLevel::Error)
        .map(|l| (normalize_path(&l.cwd, true, FOLD_CASE), l))
        .collect()
}

/// The newest of `errors` written from inside `wt`, no older than
/// [`HOOK_ERROR_WINDOW_S`] before `now_s`.
fn last_hook_error_of(
    errors: &[(String, keitora_tasks::HookLogLine)],
    wt: &Path,
    now_s: i64,
) -> Option<keitora_tasks::HookLogLine> {
    use keitora_tasks::path_key::{is_within, normalize_path, FOLD_CASE};
    let want = normalize_path(&wt.to_string_lossy(), true, FOLD_CASE);
    errors
        .iter()
        .filter(|(_, l)| l.unix_s >= now_s - HOOK_ERROR_WINDOW_S)
        .filter(|(cwd, _)| is_within(cwd, &want))
        .max_by_key(|(_, l)| l.unix_s)
        .map(|(_, l)| l.clone())
}

/// Codex's `config.toml` text: `Ok(None)` when missing, `Err` on any other read error.
fn read_codex_config(config: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(config) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("reading {} failed: {e}", config.display())),
    }
}

/// One shared file's parsed content, re-read only when its path, size or mtime moves.
struct Stamped<T> {
    stamp: Option<(std::path::PathBuf, u64, std::time::SystemTime)>,
    value: Option<T>,
}

impl<T> Default for Stamped<T> {
    fn default() -> Self {
        Stamped {
            stamp: None,
            value: None,
        }
    }
}

/// `path`'s value from `slot`, read with `read` when the slot holds none for the
/// file as it is now; then `with` it. A file without an mtime is read every time.
fn stamped<T, R>(
    slot: &std::sync::Mutex<Stamped<T>>,
    path: &Path,
    read: impl FnOnce(&Path) -> T,
    with: impl FnOnce(&T) -> R,
) -> R {
    let now = std::fs::metadata(path)
        .ok()
        .and_then(|m| Some((path.to_path_buf(), m.len(), m.modified().ok()?)));
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if now.is_none() || slot.stamp != now || slot.value.is_none() {
        slot.value = Some(read(path));
        slot.stamp = now;
    }
    with(slot.value.as_ref().expect("just filled"))
}

/// The files every worktree's hook facts share (the hook log, the agy hooks file and
/// Codex's config), read once and re-read when they change. One per monitor.
#[derive(Default)]
pub struct SharedFactsFiles {
    hook_log: std::sync::Mutex<Stamped<Vec<(String, keitora_tasks::HookLogLine)>>>,
    agy_hooks: std::sync::Mutex<Stamped<Option<Value>>>,
    codex_config: std::sync::Mutex<Stamped<Result<Option<String>, String>>>,
}

/// What Keitora installed for the worktree at `wt` and how its last launch went
/// (`last_launch`, the host's record of it), with every input explicit; the shared files
/// are read through `files`.
pub fn hook_facts_in(
    wt: &Path,
    cli: keitora_tasks::CliKind,
    sources: &KeitoraBinSources,
    last_launch: Option<LaunchRecord>,
    paths: &FactsPaths,
    files: &SharedFactsFiles,
) -> HookFacts {
    use keitora_tasks::CliKind;
    let claude = matches!(cli, CliKind::Claude | CliKind::Codex).then(|| ClaudeFacts {
        hooks_installed: read_json(&wt.join(".claude").join("settings.local.json"))
            .is_some_and(|v| claude_hooks_installed(&v)),
    });
    let codex = (cli == CliKind::Codex).then(|| CodexFacts {
        hooks_json_ok: read_json(&wt.join(".codex").join("hooks.json"))
            .is_some_and(|v| super::codex::hooks_installed(&v)),
        project_trust: match &paths.codex_config {
            Some(cfg) => stamped(
                &files.codex_config,
                cfg,
                read_codex_config,
                |text| match text {
                    Ok(text) => keitora_tasks::codex_project_trust(text.as_deref(), wt),
                    Err(e) => keitora_tasks::ProjectTrust::Unreadable(e.clone()),
                },
            ),
            None => keitora_tasks::ProjectTrust::Unreadable("no Codex home".into()),
        },
    });
    let agy = (cli == CliKind::Antigravity).then(|| {
        let translocated = paths
            .exe
            .as_deref()
            .is_some_and(exe_is_untrusted_for_bundled_cli);
        match paths.agy_hooks_file.as_deref() {
            Some(file) => stamped(&files.agy_hooks, file, read_json, |doc| {
                agy_facts(doc.as_ref(), translocated)
            }),
            None => agy_facts(None, translocated),
        }
    });
    HookFacts {
        bin: resolve_keitora_bin(wt, sources).map(std::path::PathBuf::from),
        codex,
        claude,
        agy,
        last_launch,
        last_hook_error: stamped(
            &files.hook_log,
            &paths.hook_log,
            hook_log_errors,
            |errors| last_hook_error_of(errors, wt, paths.now_s),
        ),
    }
}
