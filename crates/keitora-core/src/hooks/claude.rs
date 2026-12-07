//! The Claude Code session hooks Keitora writes into each worktree's
//! `.claude/settings.local.json`, and the pieces every hook writer shares: the `keitora`
//! binary resolution, the JSON file merge, and the command builders.
//!
//! We write `settings.local.json` (not `settings.json`) because it is gitignored: our
//! machine-specific absolute hook paths must not dirty every worktree's `git status`.
//! Claude Code merges both and hot-reloads, so a running session picks the hooks up
//! without a restart.
//!
//! The merge is idempotent and additive: it preserves unrelated keys (permissions, other
//! hooks) and replaces only our own entries (so a rebuilt binary path updates cleanly
//! instead of duplicating).
//!
//! Everything here takes its paths and binary sources as arguments: nothing resolves the
//! user's home, registry or PATH, so each host decides what it may write.

use std::path::Path;

use serde_json::{json, Value};

/// True if `p` is an existing regular file with any execute bit set.
#[cfg(unix)]
fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Windows has no execute bit; a file is "runnable" if it exists and carries an
/// executable extension (`.exe`/`.cmd`/`.bat`) — the forms a hook `command` can
/// invoke directly.
#[cfg(windows)]
fn is_exec(p: &Path) -> bool {
    if !std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false) {
        return false;
    }
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("exe" | "cmd" | "bat")
    )
}

/// (event, matcher, state). `Notification` is filtered to ONLY `permission_prompt`
/// — i.e. Claude is actually blocked asking permission. We deliberately exclude
/// `idle_prompt` (the "you've been idle" nudge): the session is idle/ready there,
/// not waiting mid-task, and mapping it to `waiting` would wrongly flip a fresh
/// idle session. `StopFailure` mirrors `Stop` so an errored turn doesn't stick at
/// `busy`. `SubagentStop` is intentionally absent — it fires mid-turn and would
/// wrongly flip the main session to idle.
///
/// `Stop`/`StopFailure` also capture the turn's reply for a driver (`--stdin` /
/// `--failed`), still ending in the same `idle` state.
pub const HOOK_MAP: [(&str, &str, HookCmd); 6] = [
    ("UserPromptSubmit", "", HookCmd::State("busy")),
    (
        "Notification",
        "permission_prompt",
        HookCmd::State("waiting"),
    ),
    ("Stop", "", HookCmd::Stop),
    ("StopFailure", "", HookCmd::StopFailure),
    ("SessionStart", "", HookCmd::State("idle")),
    ("SessionEnd", "", HookCmd::State("offline")),
];

/// (event, matcher) pairs that run the permission/question gate. `PermissionRequest`
/// covers every tool; `PreToolUse` is limited to `AskUserQuestion` so a driver can
/// answer questions. Both carry [`keitora_tasks::DRIVE_HOOK_TIMEOUT_S`].
pub const CLAUDE_GATE_MAP: [(&str, &str); 2] =
    [("PermissionRequest", ""), ("PreToolUse", "AskUserQuestion")];

/// Which command a hook entry runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookCmd {
    /// `session <state>`, all streams silenced.
    State(&'static str),
    /// Turn end: capture the reply from stdin, then record idle.
    Stop,
    /// Errored turn end: record the failure, then idle.
    StopFailure,
    /// Permission/question gate; stdout reaches Claude, stderr is discarded.
    Gate,
}

/// Marker embedded in every command we write, so we can recognize (and replace)
/// our own entries regardless of the surrounding shell guard.
/// Detectable substring identifying a hook entry as ours (so a refresh replaces
/// rather than duplicates it). Carried as a trailing `# …` (sh) or `rem …` (cmd)
/// comment depending on platform; [`is_ours`] matches the bare token.
pub const HOOK_MARKER: &str = "keitora:session-hook";

/// POSIX guard that runs `session <primary>` with only stderr discarded (so stdout
/// reaches the agent) and falls back to a plain silenced `session <fallback>` when an
/// older installed CLI rejects the primary form; exit 0 is forced.
pub fn posix_fallback_command(bin: &str, primary: &str, fallback: &str, marker: &str) -> String {
    format!(
        "[ -x \"{bin}\" ] && {{ \"{bin}\" session {primary} 2>/dev/null || \"{bin}\" session {fallback} >/dev/null 2>&1; }} || true # {marker}"
    )
}

/// The resilient command we install for one (binary, state).
///
/// Claude Code runs hooks through a **POSIX shell on every platform** — `/bin/sh`
/// on unix and Git Bash on Windows (verified: the hook runner is `/usr/bin/bash`,
/// which is why a `cmd.exe`-syntax command fails with `rem: command not found` and
/// `>nul` leaks stray files). So this is POSIX everywhere: the `[ -x ]` test
/// short-circuits a missing/not-yet-built binary, output is silenced, and `|| true`
/// guarantees exit 0 so Claude never sees a hook failure.
///
/// The only Windows-specific need is stripping the `\\?\` extended-length prefix the
/// resolved build path can carry (Git Bash's `[ -x ]` and execution both handle a
/// plain `C:\…\keitora.exe`, but not a `\\?\…` one). The strip is UNC-safe and a no-op
/// on unix.
///
/// `launch` picks the copy: `true` for the per-launch settings file a Keitora launch
/// passes with `--settings`; `false` for the project file, whose commands start
/// with the [`LAUNCH_HOOKS_ENV`] guard. Claude runs both files' hooks, so the guard
/// makes a Keitora-launched Claude (which has the variable set) run only the
/// launch copy, and a hand-started one run only the project copy.
pub fn hook_command(task_bin: &str, cmd: HookCmd, launch: bool) -> String {
    let command = hook_command_unguarded(task_bin, cmd);
    if launch {
        command
    } else {
        format!("[ -z \"${LAUNCH_HOOKS_ENV}\" ] && {command}")
    }
}

/// [`hook_command`] without the launch guard.
fn hook_command_unguarded(task_bin: &str, cmd: HookCmd) -> String {
    let bin = keitora_tasks::strip_extended_prefix_str(task_bin);
    // Git Bash (which Claude Code uses to run hooks on Windows) resolves a
    // forward-slashed drive path (`D:/…/keitora.exe`) unambiguously; convert
    // backslashes so `[ -x ]`/exec never depend on bash's backslash-in-quotes
    // handling. No-op on unix (no backslashes there).
    #[cfg(windows)]
    let bin = bin.replace('\\', "/");
    let m = HOOK_MARKER;
    match cmd {
        // The primary records the payload's session id (and prints nothing); an
        // older CLI that rejects the flag still records the state.
        HookCmd::State(state) => {
            posix_fallback_command(&bin, &format!("{state} --payload-session"), state, m)
        }
        // Only fd 2 is redirected so stdout (the decision) reaches Claude; `|| true`
        // forces exit 0 whatever the child did.
        HookCmd::Gate => format!(
            "[ -x \"{bin}\" ] && \"{bin}\" session gate --provider claude 2>/dev/null || true # {m}"
        ),
        // Fall back to a plain `session idle` so an older installed CLI still records
        // idle and a session can never stick at `busy`.
        HookCmd::Stop => posix_fallback_command(&bin, "idle --stdin", "idle", m),
        HookCmd::StopFailure => posix_fallback_command(&bin, "idle --failed", "idle", m),
    }
}

/// True if a hook-group entry is one we manage. Matches the current marker and the
/// bare `…/keitora session …` / legacy `…/task session …` forms, so `task`-era
/// installs are recognized and replaced — not duplicated — on the next refresh.
/// Hooks left under the previous app name are intentionally NOT matched (the
/// hard cut): they are left in place for the user to clear.
pub fn is_ours(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .is_some_and(|arr| {
            arr.iter().any(|h| {
                h.get("command").and_then(|c| c.as_str()).is_some_and(|c| {
                    c.contains(HOOK_MARKER)
                        || c.contains("/keitora session ")
                        || c.contains("/task session ")
                })
            })
        })
}

/// Pure merge: return `existing` with our session hooks ensured, in their
/// project-file form (see [`hook_command`]). Idempotent; preserves unrelated keys and
/// any non-ours hook entries on shared events.
pub fn merged_hooks_settings(existing: Value, task_bin: &str) -> Value {
    merged_hooks_settings_for(existing, task_bin, false)
}

/// The per-launch settings file's content: our hooks only, without the guard.
pub fn launch_hooks_settings(task_bin: &str) -> Value {
    merged_hooks_settings_for(json!({}), task_bin, true)
}

/// [`merged_hooks_settings`] for either copy (`launch`, see [`hook_command`]).
fn merged_hooks_settings_for(existing: Value, task_bin: &str, launch: bool) -> Value {
    let mut root = match existing {
        Value::Object(m) => Value::Object(m),
        _ => json!({}),
    };
    let obj = root.as_object_mut().unwrap();

    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        *hooks = json!({});
    }
    let hooks = hooks.as_object_mut().unwrap();

    let mut install = |event: &str, entry: Value| {
        let arr = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
        if !arr.is_array() {
            *arr = json!([]);
        }
        let arr = arr.as_array_mut().unwrap();
        // Drop our prior entries (every command we write carries the marker) →
        // idempotent + path-change safe; a user's own hooks on the event stay.
        arr.retain(|e| !is_ours(e));
        arr.push(entry);
    };

    for (event, matcher, cmd) in HOOK_MAP {
        install(
            event,
            json!({
                "matcher": matcher,
                "hooks": [ { "type": "command", "command": hook_command(task_bin, cmd, launch) } ],
            }),
        );
    }
    for (event, matcher) in CLAUDE_GATE_MAP {
        install(
            event,
            json!({
                "matcher": matcher,
                "hooks": [ {
                    "type": "command",
                    "command": hook_command(task_bin, HookCmd::Gate, launch),
                    "timeout": keitora_tasks::DRIVE_HOOK_TIMEOUT_S,
                } ],
            }),
        );
    }
    root
}

/// Whether `bin` keeps its meaning inside the double quotes a hook's command puts it in: on
/// Unix a shell reads `"`, `$`, a backtick and `\` there. Windows paths all pass.
pub fn bin_is_quotable(bin: &str) -> bool {
    cfg!(windows)
        || !bin
            .chars()
            .any(|c| matches!(c, '"' | '$' | '`' | '\\') || c.is_control())
}

/// The candidate `keitora` binaries other than a worktree's own build, gathered once and
/// handed to [`resolve_keitora_bin`]. Named fields keep the three same-typed paths from
/// being swapped at a call site.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeitoraBinSources {
    /// The `keitora.toml [cli].path` override (project over user).
    pub override_path: Option<String>,
    /// The CLI bundled next to the running app.
    pub app_cli: Option<String>,
    /// `keitora` on the user's login PATH.
    pub on_path: Option<String>,
}

impl KeitoraBinSources {
    /// These sources without any that names an absolute path to something that can't run
    /// now. For a writer beside another app ([`super::fill`]): a `keitora` gone from PATH
    /// must not be written back over a gone entry. A writer that owns the files resolves its sources
    /// as they are ([`resolve_keitora_bin`] trusts `on_path`, which its live lookup
    /// found).
    pub fn runnable(&self) -> KeitoraBinSources {
        let keep = |p: &Option<String>| {
            p.clone().filter(|p| {
                bin_is_quotable(p)
                    && (!Path::new(p).is_absolute()
                        || crate::run::tools::is_executable_file(Path::new(p)))
            })
        };
        KeitoraBinSources {
            override_path: keep(&self.override_path),
            app_cli: keep(&self.app_cli),
            on_path: keep(&self.on_path),
        }
    }
}

/// Resolve the absolute `keitora` binary to embed in `wt_path`'s session hooks.
///
/// Order: `keitora` on the user's login PATH (`sources.on_path`, precomputed by the caller so
/// we don't re-scan PATH per worktree) → the `keitora.toml [cli].path` override
/// (`sources.override_path`) → the CLI bundled next to the running app (`sources.app_cli`)
/// → the worktree's own fresh build.
/// A path a hook's command can't quote ([`bin_is_quotable`]) is passed over.
/// `None` → the caller skips install for this worktree (clean no-op). The hooks must
/// not go through the `./keitora` wrapper's `cargo run` fallback — far too slow per turn.
///
/// The bundled CLI outranks the worktree build because the installed app's process
/// PATH often lacks the installer's bin dir: without it, every worktree fell back to
/// its own build, which can be months old and miss newer subcommands the hooks call.
///
/// PATH wins by design: the installed CLI is unambiguous and can never be the GUI app,
/// so the per-turn session hooks always run the real CLI. The worktree build is only a
/// last resort — automatic dogfooding for a dev with neither an installed `keitora` nor an
/// override — because resolving it FIRST kept biting: a stale build, or the GUI app on
/// a pre-rename branch, would get run by every hook.
///
/// CRITICAL: even as a last resort, a worktree's `target/<profile>/keitora` is the CLI
/// only on a build that has adopted the rename (where the Tauri app builds as
/// `keitora-app`). On an older branch the SAME path may be the GUI app, and embedding
/// it would make every per-turn hook run `<gui> session <state>` — which launches a
/// window. So the build candidate is trusted ONLY when a sibling `keitora-app` is
/// present (the unambiguous marker that `keitora` here is the CLI).
pub fn resolve_keitora_bin(wt_path: &Path, sources: &KeitoraBinSources) -> Option<String> {
    // PATH first: the installed CLI is the safe, unsurprising choice and can never be
    // the GUI app. It wins even over an explicit `[cli].path` override.
    if let Some(p) = sources.on_path.as_ref().filter(|p| bin_is_quotable(p)) {
        return Some(p.clone());
    }
    if let Some(o) = &sources.override_path {
        if bin_is_quotable(o) && is_exec(Path::new(o)) {
            return Some(o.clone());
        }
    }
    // The CLI shipped with the running app: always as new as the app itself.
    if let Some(s) = &sources.app_cli {
        if bin_is_quotable(s) && is_exec(Path::new(s)) {
            return Some(s.clone());
        }
    }
    // The worktree build is the LAST resort (e.g. a dev with no installed `keitora` on
    // PATH and no override) — and only when the sibling `keitora-app` marker proves this
    // build renamed the app, so `keitora` here is the CLI and not the GUI.
    for prof in ["release", "debug"] {
        // `EXE_SUFFIX` is "" on Unix and ".exe" on Windows, so the build artifacts
        // are `keitora`/`keitora-app` or `keitora.exe`/`keitora-app.exe` respectively. Join
        // component-by-component so the resulting path uses native separators (a
        // forward-slash `format!` would emit a mixed-separator path on Windows that
        // could confuse the hook `command`).
        let exe = std::env::consts::EXE_SUFFIX;
        let dir = wt_path.join("target").join(prof);
        let cli = dir.join(format!("keitora{exe}"));
        let app = dir.join(format!("keitora-app{exe}"));
        // `is_file()` (not `exists()`) so a directory named `keitora-app` can't satisfy it.
        if bin_is_quotable(&cli.to_string_lossy()) && is_exec(&cli) && app.is_file() {
            return Some(cli.to_string_lossy().into_owned());
        }
    }
    None
}

/// The `keitora` CLI to embed in a file every worktree shares (the global agy
/// hooks): on PATH, then the `[cli].path` override, then the app-bundled CLI. Never
/// a worktree build. Only an absolute path to a runnable file counts, and one a hook's
/// command can quote ([`bin_is_quotable`]).
pub fn resolve_global_keitora_bin(sources: &KeitoraBinSources) -> Option<String> {
    [&sources.on_path, &sources.override_path, &sources.app_cli]
        .into_iter()
        .flatten()
        .find(|p| {
            let path = Path::new(p.as_str());
            bin_is_quotable(p) && path.is_absolute() && is_exec(path)
        })
        .cloned()
}

/// Pure: the pane env pair list for an already-resolved `keitora` binary.
pub fn keitora_bin_pair(bin: Option<String>) -> Vec<(String, String)> {
    bin.map(|b| vec![("KEITORA_BIN".to_string(), b)])
        .unwrap_or_default()
}

/// The pane marker every Keitora agent pane carries: the global Antigravity hook
/// does nothing in a shell without it.
pub const PANE_MARKER_ENV: &str = "KEITORA_PANE";

/// The codex flag that lets its project hooks (and herdr's session hook) run
/// without an interactive trust prompt.
pub const TRUST_BYPASS_FLAG: &str = "--dangerously-bypass-hook-trust";

/// Set in the pane of a Claude launched with the per-launch settings file; the
/// project file's hooks do nothing while it is set (see [`hook_command`]).
pub const LAUNCH_HOOKS_ENV: &str = "KEITORA_LAUNCH_HOOKS";

/// The per-launch Claude settings file, under the Keitora home. One file serves
/// every worktree: its commands take the worktree from the hook's cwd.
pub const CLAUDE_LAUNCH_SETTINGS: &str = "claude-launch-settings.json";

/// Bump whenever any generated hook command text changes, so a launch made with
/// older hooks can be told apart.
pub const HOOK_VERSION: u32 = 3;

/// What one hook-file install did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileWrite {
    /// The file changed on disk.
    Written,
    /// The file already held our hooks.
    Unchanged,
    /// The file applies but no `keitora` binary resolved, so nothing was written.
    Skipped,
    /// Reading, parsing or writing the file failed (logged).
    Failed,
    /// The provider does not use this file.
    #[default]
    NotApplicable,
}

/// The path text to pass as Claude's `--settings` argument, or why not. The argv
/// reaches an interactive shell prompt through herdr, so only a path that needs
/// no quoting in any shell is passed: after dropping a `\\?\` prefix and turning
/// backslashes into `/`, it must match `^[A-Za-z0-9_./:@+-]+$`.
pub fn claude_settings_arg(path: &Path) -> Result<String, String> {
    let text = keitora_tasks::strip_extended_prefix_str(&path.to_string_lossy()).replace('\\', "/");
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:@+-".contains(c));
    if plain {
        Ok(text)
    } else {
        Err("path needs quoting".to_string())
    }
}

/// Whether `v["hooks"][event]` holds an entry with a command containing `marker`,
/// for every one of `events`.
pub fn every_event_has<'a>(
    v: &Value,
    mut events: impl Iterator<Item = &'a str>,
    marker: &str,
) -> bool {
    events.all(|event| {
        v["hooks"][event].as_array().is_some_and(|arr| {
            arr.iter().any(|e| {
                e["hooks"].as_array().is_some_and(|hs| {
                    hs.iter()
                        .any(|h| h["command"].as_str().is_some_and(|c| c.contains(marker)))
                })
            })
        })
    })
}

/// The executable an agy hook command runs: its first quoted string that is not a
/// variable (`"$KEITORA_PANE"`, `"%KEITORA_BIN%"`).
pub fn agy_command_path(command: &str) -> Option<&str> {
    command
        .split('"')
        .skip(1)
        .step_by(2)
        .find(|s| !s.starts_with('$') && !s.starts_with('%'))
}

/// Pure: whether the app at `exe` must not offer its sibling CLI for hooks or install —
/// a cargo build (`…/target/{debug,release}/…`, or `…/target/<triple>/{debug,release}/…`)
/// or a macOS translocated copy (`…/AppTranslocation/…`, a randomized read-only path
/// that vanishes when the app quits).
pub fn exe_is_untrusted_for_bundled_cli(exe: &Path) -> bool {
    let parts: Vec<String> = exe
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    let is_profile = |s: &str| s == "debug" || s == "release";
    parts.iter().any(|p| p == "apptranslocation")
        || parts.iter().enumerate().any(|(i, p)| {
            p == "target"
                && (parts.get(i + 1).is_some_and(|n| is_profile(n))
                    || parts.get(i + 2).is_some_and(|n| is_profile(n)))
        })
}

/// Test support: write `body` to `path` as a runnable file (mode 755 on unix).
#[cfg(any(test, feature = "test-support"))]
pub fn write_executable(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Install/refresh the session hooks for a single worktree at `wt_path`.
///
/// Reads `.claude/settings.local.json`, merges our hooks in, and writes back only
/// if the content actually changed (preserving a clean `git status` for unchanged
/// worktrees).
pub fn install_hooks_for(wt_path: &Path, task_bin: &str) -> FileWrite {
    let file = wt_path.join(".claude").join("settings.local.json");
    merge_json_file(&file, "session hooks", |v| {
        merged_hooks_settings(v, task_bin)
    })
}

/// Read the JSON object at `file` (absent: `{}`), apply `merge`, and write the result
/// back pretty-printed only when it differs. A file that is not valid JSON is left
/// alone. Failures are logged under `what`.
pub fn merge_json_file(file: &Path, what: &str, merge: impl FnOnce(Value) -> Value) -> FileWrite {
    let existing: Value = match std::fs::read_to_string(file) {
        Ok(s) => match serde_json::from_str(&s) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("{what}: skip {} (parse error: {e})", file.display());
                return FileWrite::Failed;
            }
        },
        Err(_) => json!({}), // file absent → start fresh
    };
    let merged = merge(existing.clone());
    if merged == existing {
        return FileWrite::Unchanged; // already installed → no write (keep git status clean)
    }
    if let Some(dir) = file.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            log::warn!("{what}: mkdir {} failed: {e}", dir.display());
            return FileWrite::Failed;
        }
    }
    let pretty = serde_json::to_string_pretty(&merged).unwrap_or_default();
    match std::fs::write(file, format!("{pretty}\n")) {
        Ok(()) => FileWrite::Written,
        Err(e) => {
            log::warn!("{what}: write {} failed: {e}", file.display());
            FileWrite::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_and_translocated_apps_offer_no_bundled_cli() {
        let untrusted = [
            "D:/repos/proj/target/debug/keitora-app.exe",
            "D:/repos/proj/target/release/keitora-app.exe",
            "/Users/me/src/keitora/target/debug/keitora-app",
            "/Users/me/src/keitora/target/aarch64-apple-darwin/release/keitora-app",
            "D:/repos/proj/Target/Debug/keitora-app.exe",
            "/private/var/folders/x/AppTranslocation/ABC/d/Keitora.app/Contents/MacOS/keitora-app",
        ];
        for p in untrusted {
            assert!(exe_is_untrusted_for_bundled_cli(Path::new(p)), "{p}");
        }
        let installed = [
            "C:/Users/x/AppData/Local/Keitora/keitora-app.exe",
            "C:/Program Files/Keitora/keitora-app.exe",
            "/Applications/Keitora.app/Contents/MacOS/keitora-app",
            // a "target" dir that isn't a cargo profile dir
            "/opt/target/bin/keitora-app",
        ];
        for p in installed {
            assert!(!exe_is_untrusted_for_bundled_cli(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn keitora_bin_pair_sets_the_variable() {
        assert_eq!(
            keitora_bin_pair(Some("/x/keitora".into())),
            vec![("KEITORA_BIN".to_string(), "/x/keitora".to_string())]
        );
        assert!(keitora_bin_pair(None).is_empty());
    }

    #[test]
    fn resolve_global_keitora_bin_never_uses_a_worktree_build() {
        let tmp = tempfile::tempdir().unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let path_bin = s(&mk_runnable(tmp.path(), "path-keitora"));
        let override_bin = s(&mk_runnable(tmp.path(), "override-keitora"));
        let app_dir = tmp.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let app_cli = s(&mk_runnable(&app_dir, "keitora-cli"));
        let all = KeitoraBinSources {
            override_path: Some(override_bin.clone()),
            app_cli: Some(app_cli.clone()),
            on_path: Some(path_bin.clone()),
        };
        assert_eq!(resolve_global_keitora_bin(&all), Some(path_bin));
        let no_path = KeitoraBinSources {
            on_path: None,
            ..all.clone()
        };
        assert_eq!(resolve_global_keitora_bin(&no_path), Some(override_bin));
        let app_only = KeitoraBinSources {
            app_cli: Some(app_cli.clone()),
            ..Default::default()
        };
        assert_eq!(resolve_global_keitora_bin(&app_only), Some(app_cli));
        // A worktree build that `resolve_keitora_bin` would take is never used.
        let wt = tmp.path().join("wt");
        let dbg = wt.join("target").join("debug");
        std::fs::create_dir_all(&dbg).unwrap();
        mk_runnable(&dbg, "keitora");
        mk_runnable(&dbg, "keitora-app");
        assert!(resolve_keitora_bin(&wt, &KeitoraBinSources::default()).is_some());
        assert_eq!(
            resolve_global_keitora_bin(&KeitoraBinSources::default()),
            None
        );
        // Missing, relative or not runnable paths do not count.
        let bad = KeitoraBinSources {
            override_path: Some("keitora".into()),
            app_cli: Some(s(&tmp.path().join("gone"))),
            on_path: None,
        };
        assert_eq!(resolve_global_keitora_bin(&bad), None);
    }

    #[test]
    fn agy_command_path_skips_variables() {
        assert_eq!(
            agy_command_path(
                "(if not defined KEITORA_PANE if not defined KEITORA_BIN exit /b 0) & (\"C:\\x\\k.exe\" session idle >nul 2>&1) & exit /b 0"
            ),
            Some("C:\\x\\k.exe")
        );
        assert_eq!(
            agy_command_path(
                "[ -n \"$KEITORA_PANE$KEITORA_BIN\" ] && [ -x \"/x/k\" ] && \"/x/k\" session idle"
            ),
            Some("/x/k")
        );
        assert_eq!(
            agy_command_path("(if defined KEITORA_BIN \"%KEITORA_BIN%\" session idle) & exit /b 0"),
            None
        );
    }

    fn commands_for(v: &Value, event: &str) -> Vec<String> {
        v["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|e| e["hooks"].as_array().unwrap().iter())
            .map(|h| h["command"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn empty_input_gets_all_six_events() {
        let out = merged_hooks_settings(json!({}), "/abs/keitora");
        for (event, _m, cmd) in HOOK_MAP {
            assert_eq!(
                commands_for(&out, event),
                vec![hook_command("/abs/keitora", cmd, false)],
                "event {event}"
            );
        }
        // The installed command (POSIX on every platform — Claude Code runs hooks via
        // a POSIX shell, incl. Git Bash on Windows) is guarded + silenced + never fails.
        for (event, _m, cmd) in HOOK_MAP {
            if let HookCmd::State(state) = cmd {
                let c = &commands_for(&out, event)[0];
                assert!(
                    c.contains(&format!("session {state} --payload-session 2>/dev/null ||")),
                    "{event} records the payload session: {c}"
                );
            }
        }
        let cmd = &commands_for(&out, "Stop")[0];
        assert!(
            cmd.starts_with("[ -z \"$KEITORA_LAUNCH_HOOKS\" ] && [ -x \"/abs/keitora\" ]"),
            "guarded: {cmd}"
        );
        assert!(cmd.contains("|| true"), "never errors: {cmd}");
        assert!(cmd.contains(HOOK_MARKER), "carries marker: {cmd}");
        // matcher carried through (Notification filtered to permission prompts only).
        assert_eq!(
            out["hooks"]["Notification"][0]["matcher"],
            "permission_prompt"
        );
        assert_eq!(out["hooks"]["Stop"][0]["matcher"], "");
    }

    #[test]
    fn is_idempotent() {
        let once = merged_hooks_settings(json!({}), "/abs/keitora");
        let twice = merged_hooks_settings(once.clone(), "/abs/keitora");
        assert_eq!(once, twice, "applying twice must not change anything");
    }

    #[test]
    fn preserves_unrelated_keys_and_hooks() {
        let existing = json!({
            "permissions": { "allow": ["Bash(ls)"] },
            "hooks": {
                "Stop": [ { "matcher": "", "hooks": [ { "type": "command", "command": "/usr/bin/mine.sh" } ] } ]
            }
        });
        let out = merged_hooks_settings(existing, "/abs/keitora");
        // permissions untouched
        assert_eq!(out["permissions"]["allow"][0], "Bash(ls)");
        // the user's Stop hook is kept, ours appended
        let stop = commands_for(&out, "Stop");
        assert!(stop.contains(&"/usr/bin/mine.sh".to_string()));
        assert!(stop.contains(&hook_command("/abs/keitora", HookCmd::Stop, false)));
        assert_eq!(stop.len(), 2);
    }

    #[test]
    fn legacy_bare_command_is_replaced_not_duplicated() {
        // A worktree still carrying the old unguarded format must be recognized
        // as ours and upgraded to the guarded form — not left alongside a dupe.
        let legacy = json!({
            "hooks": {
                "Stop": [ {
                    "matcher": "",
                    "hooks": [ { "type": "command", "command": "/abs/keitora session idle" } ]
                } ]
            }
        });
        let out = merged_hooks_settings(legacy, "/abs/keitora");
        assert_eq!(
            commands_for(&out, "Stop"),
            vec![hook_command("/abs/keitora", HookCmd::Stop, false)]
        );
    }

    #[test]
    fn updates_changed_binary_path_without_duplicating() {
        let first = merged_hooks_settings(json!({}), "/old/keitora");
        let second = merged_hooks_settings(first, "/new/keitora");
        // only the new path remains for each event (no stale /old entry)
        assert_eq!(
            commands_for(&second, "Stop"),
            vec![hook_command("/new/keitora", HookCmd::Stop, false)]
        );
        assert_eq!(
            commands_for(&second, "UserPromptSubmit"),
            vec![hook_command("/new/keitora", HookCmd::State("busy"), false)]
        );
    }

    #[test]
    fn migrates_pre_rename_task_command_to_keitora() {
        // A worktree carrying the pre-rename `…/task session …` command must be
        // recognized as ours and upgraded to the `keitora` command — not duplicated.
        let pre_rename = json!({
            "hooks": {
                "Stop": [ {
                    "matcher": "",
                    "hooks": [ { "type": "command", "command": "/main/target/debug/task session idle" } ]
                } ]
            }
        });
        let out = merged_hooks_settings(pre_rename, "/main/target/debug/keitora");
        assert_eq!(
            commands_for(&out, "Stop"),
            vec![hook_command(
                "/main/target/debug/keitora",
                HookCmd::Stop,
                false
            )],
            "pre-rename task command upgraded to keitora, no duplicate"
        );
    }

    #[test]
    fn exact_command_strings() {
        let b = "/abs/keitora";
        assert_eq!(
            hook_command(b, HookCmd::State("busy"), true),
            "[ -x \"/abs/keitora\" ] && { \"/abs/keitora\" session busy --payload-session 2>/dev/null || \"/abs/keitora\" session busy >/dev/null 2>&1; } || true # keitora:session-hook"
        );
        let gate = "[ -x \"/abs/keitora\" ] && \"/abs/keitora\" session gate --provider claude 2>/dev/null || true # keitora:session-hook";
        assert_eq!(hook_command(b, HookCmd::Gate, true), gate);
        assert_eq!(
            hook_command(b, HookCmd::Stop, true),
            "[ -x \"/abs/keitora\" ] && { \"/abs/keitora\" session idle --stdin 2>/dev/null || \"/abs/keitora\" session idle >/dev/null 2>&1; } || true # keitora:session-hook"
        );
        assert_eq!(
            hook_command(b, HookCmd::StopFailure, true),
            "[ -x \"/abs/keitora\" ] && { \"/abs/keitora\" session idle --failed 2>/dev/null || \"/abs/keitora\" session idle >/dev/null 2>&1; } || true # keitora:session-hook"
        );
        // The project copy is the same command behind the launch guard.
        for cmd in [
            HookCmd::State("busy"),
            HookCmd::Gate,
            HookCmd::Stop,
            HookCmd::StopFailure,
        ] {
            assert_eq!(
                hook_command(b, cmd, false),
                format!(
                    "[ -z \"$KEITORA_LAUNCH_HOOKS\" ] && {}",
                    hook_command(b, cmd, true)
                )
            );
        }
        // The CLI's install check keys off this literal.
        assert!(gate.contains("session gate"));
    }

    /// Every command a settings value installs.
    fn all_commands(v: &Value) -> Vec<String> {
        v["hooks"]
            .as_object()
            .unwrap()
            .keys()
            .flat_map(|e| commands_for(v, e))
            .collect()
    }

    #[test]
    fn project_file_hook_commands_carry_the_launch_guard() {
        let out = merged_hooks_settings(json!({}), "/abs/keitora");
        let cmds = all_commands(&out);
        assert_eq!(cmds.len(), HOOK_MAP.len() + CLAUDE_GATE_MAP.len());
        for c in cmds {
            assert!(c.starts_with("[ -z \"$KEITORA_LAUNCH_HOOKS\" ] && "), "{c}");
            assert!(c.ends_with(&format!("|| true # {HOOK_MARKER}")), "{c}");
        }
    }

    #[test]
    fn launch_settings_commands_do_not_carry_the_launch_guard() {
        let out = launch_hooks_settings("/abs/keitora");
        let cmds = all_commands(&out);
        assert_eq!(cmds.len(), HOOK_MAP.len() + CLAUDE_GATE_MAP.len());
        for c in &cmds {
            assert!(!c.contains("KEITORA_LAUNCH_HOOKS"), "{c}");
            assert!(c.starts_with("[ -x \"/abs/keitora\" ]"), "{c}");
        }
        // Same events, matchers and timeouts as the project copy.
        let project = merged_hooks_settings(json!({}), "/abs/keitora");
        assert_eq!(
            out["hooks"].as_object().unwrap().keys().collect::<Vec<_>>(),
            project["hooks"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            out["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"],
            600
        );
        // Both copies are ours: a project merge over the launch copy replaces it.
        let merged = merged_hooks_settings(out, "/abs/keitora");
        assert_eq!(merged, project);
    }

    #[cfg(unix)]
    #[test]
    fn launch_guard_makes_the_project_command_a_noop_when_the_env_is_set() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("ran");
        let bin = tmp.path().join("fake-keitora");
        write_executable(
            &bin,
            &format!("#!/bin/sh\necho \"$@\" >> '{}'\n", out.display()),
        );
        let project = hook_command(&bin.to_string_lossy(), HookCmd::State("busy"), false);
        let run = |env: Option<&str>| {
            let mut c = std::process::Command::new("sh");
            c.arg("-c").arg(&project).env_remove("KEITORA_LAUNCH_HOOKS");
            if let Some(v) = env {
                c.env("KEITORA_LAUNCH_HOOKS", v);
            }
            assert!(c
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap()
                .success());
        };
        run(Some("1"));
        assert!(!out.exists(), "a Keitora launch runs only the launch copy");
        run(None);
        assert!(out.exists(), "a hand-started claude runs the project copy");
    }

    #[test]
    fn state_hook_commands_fall_back_when_the_flag_is_rejected() {
        for launch in [false, true] {
            for (event, _m, cmd) in HOOK_MAP {
                let HookCmd::State(state) = cmd else {
                    continue;
                };
                let c = hook_command("/abs/keitora", cmd, launch);
                assert!(
                    c.contains(&format!(
                        "{{ \"/abs/keitora\" session {state} --payload-session 2>/dev/null || \"/abs/keitora\" session {state} >/dev/null 2>&1; }}"
                    )),
                    "{event}: {c}"
                );
            }
        }
    }

    #[test]
    fn claude_settings_args_pass_a_plain_path_only() {
        let ok = |p: &str| claude_settings_arg(Path::new(p));
        assert_eq!(
            ok("/Users/me/.keitora/hooks/claude-launch-settings.json").as_deref(),
            Ok("/Users/me/.keitora/hooks/claude-launch-settings.json")
        );
        assert_eq!(
            ok(r"C:\Users\x\.keitora\hooks\claude-launch-settings.json").as_deref(),
            Ok("C:/Users/x/.keitora/hooks/claude-launch-settings.json"),
            "backslashes become /"
        );
        // The verbatim prefix only exists (and is only stripped) on Windows.
        #[cfg(windows)]
        assert_eq!(
            ok(r"\\?\C:\Users\x\.keitora\hooks\s.json").as_deref(),
            Ok("C:/Users/x/.keitora/hooks/s.json")
        );
        for bad in [
            "/Users/John Doe/.keitora/hooks/s.json",
            "/Users/me/it's/s.json",
            "/Users/me/\"q\"/s.json",
            "/Users/me/$HOME/s.json",
            "/Users/me/a;b/s.json",
            "/Users/me/é/s.json",
            "",
        ] {
            assert_eq!(ok(bad), Err("path needs quoting".to_string()), "{bad:?}");
        }
    }

    #[test]
    fn gate_entries_installed_with_timeout_only_there() {
        let out = merged_hooks_settings(json!({}), "/abs/keitora");
        let gate = hook_command("/abs/keitora", HookCmd::Gate, false);
        for (event, matcher) in CLAUDE_GATE_MAP {
            let arr = out["hooks"][event].as_array().unwrap();
            assert_eq!(arr.len(), 1, "{event}");
            assert_eq!(arr[0]["matcher"], matcher);
            assert_eq!(arr[0]["hooks"][0]["command"], gate);
            assert_eq!(arr[0]["hooks"][0]["timeout"], 600);
        }
        assert_eq!(out["hooks"]["PermissionRequest"][0]["matcher"], "");
        assert_eq!(out["hooks"]["PreToolUse"][0]["matcher"], "AskUserQuestion");
        for (event, _m, _c) in HOOK_MAP {
            for e in out["hooks"][event].as_array().unwrap() {
                assert!(e["hooks"][0].get("timeout").is_none(), "{event}");
            }
        }
    }

    #[test]
    fn is_ours_matches_every_new_command() {
        for cmd in [
            HookCmd::State("idle"),
            HookCmd::Stop,
            HookCmd::StopFailure,
            HookCmd::Gate,
        ] {
            let entry = json!({ "hooks": [ { "type": "command", "command": hook_command("/abs/keitora", cmd, false) } ] });
            assert!(is_ours(&entry), "{cmd:?}");
        }
    }

    #[test]
    fn user_hooks_on_gate_events_are_preserved() {
        let existing = json!({
            "hooks": {
                "PermissionRequest": [ { "matcher": "Bash", "hooks": [ { "type": "command", "command": "/usr/bin/mine.sh" } ] } ],
                "PreToolUse": [ { "matcher": "Write", "hooks": [ { "type": "command", "command": "/usr/bin/lint.sh" } ] } ]
            }
        });
        let out = merged_hooks_settings(existing, "/abs/keitora");
        let gate = hook_command("/abs/keitora", HookCmd::Gate, false);
        assert_eq!(
            commands_for(&out, "PermissionRequest"),
            vec!["/usr/bin/mine.sh".to_string(), gate.clone()]
        );
        assert_eq!(
            commands_for(&out, "PreToolUse"),
            vec!["/usr/bin/lint.sh".to_string(), gate]
        );
    }

    #[test]
    fn gate_path_change_replaces_and_second_install_is_noop() {
        let first = merged_hooks_settings(json!({}), "/old/keitora");
        let second = merged_hooks_settings(first, "/new/keitora");
        assert_eq!(
            commands_for(&second, "PermissionRequest"),
            vec![hook_command("/new/keitora", HookCmd::Gate, false)]
        );
        assert_eq!(
            commands_for(&second, "PreToolUse"),
            vec![hook_command("/new/keitora", HookCmd::Gate, false)]
        );
        assert_eq!(
            second,
            merged_hooks_settings(second.clone(), "/new/keitora")
        );
    }

    #[test]
    fn install_hooks_for_writes_once_in_temp_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        install_hooks_for(tmp.path(), "/abs/keitora");
        let file = tmp.path().join(".claude/settings.local.json");
        let first = std::fs::read_to_string(&file).unwrap();
        assert!(first.contains("session gate --provider claude"));
        install_hooks_for(tmp.path(), "/abs/keitora");
        assert_eq!(first, std::fs::read_to_string(&file).unwrap());
    }

    /// A path the hooks' shell would expand is never embedded: the next source is used.
    #[cfg(unix)]
    #[test]
    fn a_bin_a_hook_cannot_quote_is_passed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let good = s(&mk_runnable(tmp.path(), "keitora"));
        assert!(bin_is_quotable(
            "/Applications/Keitora.app/Contents/MacOS/keitora-cli"
        ));
        assert!(bin_is_quotable("/Users/me/my tools/it's é/keitora"));
        for name in ["a$b", "a\"b", "a`b", "a\\b", "a\nb"] {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let bad = s(&mk_runnable(&dir, "keitora"));
            assert!(!bin_is_quotable(&bad), "{bad}");
            let all = |good: Option<String>| {
                [
                    KeitoraBinSources {
                        on_path: Some(bad.clone()),
                        app_cli: good.clone(),
                        ..Default::default()
                    },
                    KeitoraBinSources {
                        override_path: Some(bad.clone()),
                        app_cli: good,
                        ..Default::default()
                    },
                ]
            };
            for sources in all(Some(good.clone())) {
                assert_eq!(
                    resolve_keitora_bin(tmp.path(), &sources),
                    Some(good.clone())
                );
                assert_eq!(resolve_global_keitora_bin(&sources), Some(good.clone()));
                let kept = sources.runnable();
                assert_eq!((kept.on_path, kept.override_path), (None, None));
            }
            for sources in all(None) {
                assert_eq!(resolve_keitora_bin(tmp.path(), &sources), None);
                assert_eq!(resolve_global_keitora_bin(&sources), None);
            }
            let app = KeitoraBinSources {
                app_cli: Some(bad.clone()),
                ..Default::default()
            };
            assert_eq!(resolve_keitora_bin(tmp.path(), &app), None);
            // A worktree's own build in such a folder.
            let dbg = dir.join("target").join("debug");
            std::fs::create_dir_all(&dbg).unwrap();
            mk_runnable(&dbg, "keitora");
            mk_runnable(&dbg, "keitora-app");
            assert_eq!(
                resolve_keitora_bin(&dir, &KeitoraBinSources::default()),
                None
            );
        }
    }

    // resolve_keitora_bin's runnability gate is exec-bit-based on unix; the Windows
    // extension check has its own test below.
    #[cfg(unix)]
    #[test]
    fn resolve_keitora_bin_prefers_path_then_override_then_build() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("wt");
        let dbg = wt.join("target/debug");
        std::fs::create_dir_all(&dbg).unwrap();

        let mk_exec = |p: &Path| {
            std::fs::write(p, b"#!/bin/sh\n").unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let override_bin = tmp.path().join("override-keitora");
        let path_bin = tmp.path().join("path-keitora");
        mk_exec(&override_bin);
        mk_exec(&path_bin);
        let override_s = override_bin.to_string_lossy().into_owned();
        let path_s = path_bin.to_string_lossy().into_owned();

        // PATH wins even over an explicit override — the installed CLI is always
        // preferred so a stale/GUI build can never be embedded in the hooks.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    override_path: Some(override_s.clone()),
                    on_path: Some(path_s.clone()),
                    ..Default::default()
                }
            )
            .as_deref(),
            Some(path_s.as_str()),
            "PATH must win even when an override is set"
        );
        // No PATH → the override is the fallback.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    override_path: Some(override_s.clone()),
                    ..Default::default()
                }
            )
            .as_deref(),
            Some(override_s.as_str())
        );
        // Only PATH available → PATH.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    on_path: Some(path_s.clone()),
                    ..Default::default()
                }
            )
            .as_deref(),
            Some(path_s.as_str())
        );
        // Nothing available → None (caller skips install).
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()),
            None
        );

        // A renamed worktree build (`keitora` + sibling `keitora-app`) is used ONLY as a last
        // resort, when there is neither a PATH `keitora` nor an override.
        let build = dbg.join("keitora");
        mk_exec(&build);
        mk_exec(&dbg.join("keitora-app"));
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()).as_deref(),
            Some(build.to_string_lossy().as_ref()),
            "build is the last-resort fallback when nothing else resolves"
        );
        // ...but PATH and the override still outrank it.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    override_path: Some(override_s.clone()),
                    on_path: Some(path_s.clone()),
                    ..Default::default()
                }
            )
            .as_deref(),
            Some(path_s.as_str())
        );
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    override_path: Some(override_s.clone()),
                    ..Default::default()
                }
            )
            .as_deref(),
            Some(override_s.as_str())
        );

        // A non-executable build file is ignored even with the sibling present —
        // `is_exec(&cli)` must gate the build candidate, not just `keitora-app.is_file()`.
        std::fs::remove_file(&build).unwrap();
        std::fs::write(&build, b"not exec\n").unwrap();
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()),
            None,
            "a non-executable build must not be used even with a sibling keitora-app"
        );
        mk_exec(&build); // restore for the next case

        // CRITICAL: a build `target/debug/keitora` WITHOUT a sibling `keitora-app` is the
        // pre-rename GUI app — it must NOT be trusted (else hooks launch a window),
        // even as a last resort.
        std::fs::remove_file(dbg.join("keitora-app")).unwrap();
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()),
            None,
            "keitora without sibling keitora-app must be treated as the GUI app, not the CLI"
        );
    }

    /// A runnable `name` (an `.exe` on Windows, an exec-bit file on unix) in `dir`.
    fn mk_runnable(dir: &Path, name: &str) -> std::path::PathBuf {
        let p = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        write_executable(&p, "#!/bin/sh\n");
        p
    }

    /// The app-bundled CLI sits after PATH and the override but ahead of the
    /// worktree's own build, so a stale worktree build is never embedded when the
    /// running app ships a CLI.
    #[test]
    fn resolve_keitora_bin_prefers_app_cli_over_worktree_build() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("wt");
        let dbg = wt.join("target").join("debug");
        std::fs::create_dir_all(&dbg).unwrap();
        let build = mk_runnable(&dbg, "keitora");
        mk_runnable(&dbg, "keitora-app");
        let app_dir = tmp.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        let app_cli = mk_runnable(&app_dir, "keitora-cli");
        let override_bin = mk_runnable(tmp.path(), "override-keitora");
        let path_bin = mk_runnable(tmp.path(), "path-keitora");
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let (app_s, override_s, path_s) = (s(&app_cli), s(&override_bin), s(&path_bin));

        // The bundled CLI beats the worktree build.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    app_cli: Some(app_s.clone()),
                    ..Default::default()
                }
            ),
            Some(app_s.clone())
        );
        // PATH and the override still outrank it.
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    app_cli: Some(app_s.clone()),
                    on_path: Some(path_s.clone()),
                    ..Default::default()
                }
            ),
            Some(path_s.clone())
        );
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    override_path: Some(override_s.clone()),
                    app_cli: Some(app_s.clone()),
                    ..Default::default()
                }
            ),
            Some(override_s.clone())
        );
        // A bundled path that is not runnable falls through to the build.
        let missing = s(&app_dir.join("gone"));
        assert_eq!(
            resolve_keitora_bin(
                &wt,
                &KeitoraBinSources {
                    app_cli: Some(missing.clone()),
                    ..Default::default()
                }
            )
            .map(std::path::PathBuf::from),
            Some(build)
        );
    }

    /// Windows: `is_exec` is extension-based, and `resolve_keitora_bin` probes the
    /// `.exe` build artifacts (`keitora.exe` + sibling `keitora-app.exe`).
    #[cfg(windows)]
    #[test]
    fn resolve_keitora_bin_windows_probes_exe() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("wt");
        let dbg = wt.join("target/debug");
        std::fs::create_dir_all(&dbg).unwrap();

        // Extension gate.
        let exe = dbg.join("keitora.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(is_exec(&exe), ".exe must be runnable");
        let txt = dbg.join("notes.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert!(!is_exec(&txt), ".txt must not be runnable");
        let cmd = dbg.join("claude.cmd");
        std::fs::write(&cmd, b"@echo off").unwrap();
        assert!(is_exec(&cmd), ".cmd must be runnable");

        // Build candidate needs the sibling keitora-app.exe marker.
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()),
            None,
            "keitora.exe without sibling keitora-app.exe is the GUI app, not the CLI"
        );
        std::fs::write(dbg.join("keitora-app.exe"), b"MZ").unwrap();
        // Compare as PathBuf so separator style (native vs the test's join) doesn't
        // matter — only that it resolves to the same file.
        assert_eq!(
            resolve_keitora_bin(&wt, &KeitoraBinSources::default()).map(std::path::PathBuf::from),
            Some(exe.clone()),
            "keitora.exe + sibling keitora-app.exe resolves as the CLI build"
        );
    }
}
