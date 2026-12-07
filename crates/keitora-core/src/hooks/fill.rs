//! Gap-fill: the hook writer for an app that shares the hook files with another one.
//!
//! A Keitora that owns the files (an older install) replaces its own entries on every pass ([`super::claude`],
//! [`super::codex`], [`super::antigravity`]). A second app running beside it must never
//! undo those passes, or the two would rewrite each other's entries on every trigger.
//! So this writer only fills gaps:
//! - an event with a live Keitora entry, or one it can't read (a newer shape, the
//!   `$KEITORA_BIN` form), is left as it is, apart from dropping dead duplicates;
//! - an event with no Keitora entry gets one;
//! - an event whose Keitora entries all name a binary that is gone gets a fresh one,
//!   but only when the caller says the gone state has lasted (`replace_gone`), so a
//!   brief gap during an update never forces a rewrite.
//!
//! The binary a fill writes is the live one already in the file when there is one, so
//! entries in one file never disagree; otherwise the caller's own.
//!
//! Gaps are judged by event name only, never by matcher: a matcher difference between
//! two app versions must not read as a gap, or they would loop.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use keitora_tasks::CliKind;
use serde_json::{json, Value};

use super::claude::{self, FileWrite, KeitoraBinSources};

/// What a hook command's binary looks like now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    /// It names an absolute path to a file that exists.
    Live,
    /// It names an absolute path that is not a file: the binary is gone.
    Gone,
    /// No absolute path could be read from it (a variable form, a newer shape): never
    /// treated as gone, so it is never rewritten.
    Unknown,
}

/// The binary a hook command runs: its first quoted string that is not a variable,
/// else (the legacy bare forms) its first word when that is a path.
pub fn command_bin(command: &str) -> Option<&str> {
    if command.contains('"') {
        return claude::agy_command_path(command);
    }
    let first = command.split_whitespace().next()?;
    (first.contains('/') || first.contains('\\')).then_some(first)
}

/// [`Liveness`] of `command`'s binary.
pub fn liveness(command: &str) -> Liveness {
    match command_bin(command).map(Path::new) {
        Some(bin) if bin.is_absolute() => {
            if crate::run::tools::is_executable_file(bin) {
                Liveness::Live
            } else {
                Liveness::Gone
            }
        }
        _ => Liveness::Unknown,
    }
}

/// The events of the Claude settings file this writer fills, state hooks then gates.
pub fn claude_events() -> Vec<&'static str> {
    claude::HOOK_MAP
        .iter()
        .map(|(e, _, _)| *e)
        .chain(claude::CLAUDE_GATE_MAP.iter().map(|(e, _)| *e))
        .collect()
}

/// The events of the Codex hooks file this writer fills.
pub fn codex_events() -> Vec<&'static str> {
    super::codex::CODEX_HOOK_MAP
        .iter()
        .map(|(e, _)| *e)
        .collect()
}

/// The commands of one hook-group entry (`{"hooks":[{"command":…}]}`).
fn entry_commands(entry: &Value) -> impl Iterator<Item = &str> {
    entry["hooks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["command"].as_str())
}

/// Whether every command of a Keitora entry names a binary that is gone.
fn entry_gone(entry: &Value) -> bool {
    let mut commands = entry_commands(entry).peekable();
    commands.peek().is_some() && commands.all(|c| liveness(c) == Liveness::Gone)
}

/// The first live binary among the Keitora entries of `existing["hooks"]`, looked at
/// in `events` order.
pub fn adopted_bin<'a>(
    existing: &Value,
    events: impl IntoIterator<Item = &'a str>,
    is_ours: fn(&Value) -> bool,
) -> Option<String> {
    events.into_iter().find_map(|event| {
        existing["hooks"][event]
            .as_array()?
            .iter()
            .filter(|e| is_ours(e))
            .flat_map(entry_commands)
            .find(|c| liveness(c) == Liveness::Live)
            .and_then(command_bin)
            .map(str::to_string)
    })
}

/// Whether any Keitora entry of `existing["hooks"]` names a gone binary on an event
/// that has no live one (a fill with `replace_gone` would rewrite it).
pub fn has_gone_gap(existing: &Value, desired: &Value, is_ours: fn(&Value) -> bool) -> bool {
    desired["hooks"]
        .as_object()
        .into_iter()
        .flatten()
        .any(|(event, _)| {
            let ours: Vec<&Value> = existing["hooks"][event]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| is_ours(e))
                .collect();
            !ours.is_empty() && ours.iter().all(|e| entry_gone(e))
        })
}

/// `existing` with the gaps of a hooks-map file (`{"hooks":{"<Event>":[entry…]}}`)
/// filled from `desired`, a full set built by the writer's merge (for example
/// [`claude::merged_hooks_settings`] of `{}`). Every key and entry that is not ours is
/// kept as it is; a `hooks` value that is not an object, or an event that is not an
/// array, is a shape this writer doesn't know, so it is left alone too.
pub fn fill_hook_events(
    existing: Value,
    desired: &Value,
    is_ours: fn(&Value) -> bool,
    replace_gone: bool,
) -> Value {
    let mut root = match existing {
        Value::Object(m) => Value::Object(m),
        other => return other,
    };
    let Some(wanted) = desired["hooks"].as_object() else {
        return root;
    };
    let obj = root.as_object_mut().expect("an object");
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else {
        return root;
    };
    for (event, entries) in wanted {
        let arr = hooks.entry(event.clone()).or_insert_with(|| json!([]));
        let Some(arr) = arr.as_array_mut() else {
            continue;
        };
        let ours = arr.iter().filter(|e| is_ours(e)).count();
        let gone = arr.iter().filter(|e| is_ours(e) && entry_gone(e)).count();
        if ours > gone {
            // A live (or unreadable) entry holds the event: only dead duplicates go.
            arr.retain(|e| !(is_ours(e) && entry_gone(e)));
        } else if ours == 0 || replace_gone {
            arr.retain(|e| !is_ours(e));
            arr.extend(entries.as_array().into_iter().flatten().cloned());
        }
    }
    root
}

/// `existing` (the global Antigravity hooks file) with the Keitora key filled: written
/// whole when absent, or when every handler under it names a gone binary and
/// `replace_gone`; otherwise left as it is (it belongs to whoever wrote it, whatever
/// events or shape it has). `None` when `existing` is not a JSON object.
pub fn fill_antigravity(
    existing: Value,
    windows: bool,
    own_bin: Option<&str>,
    replace_gone: bool,
) -> Option<Value> {
    let Value::Object(mut obj) = existing else {
        return None;
    };
    let present = obj.contains_key(super::antigravity::HOOK_NAME);
    if present && !(replace_gone && agy_key_gone(&obj)) {
        return Some(Value::Object(obj));
    }
    obj.insert(
        super::antigravity::HOOK_NAME.to_string(),
        super::antigravity::keitora_hook(windows, own_bin),
    );
    Some(Value::Object(obj))
}

/// Whether every handler under the Keitora key of the Antigravity hooks file names a gone
/// binary (a fill with `replace_gone` rewrites the key).
fn agy_key_gone(doc: &serde_json::Map<String, Value>) -> bool {
    let commands: Vec<&str> = doc
        .get(super::antigravity::HOOK_NAME)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|events| events.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|h| h["command"].as_str())
        .collect();
    !commands.is_empty() && commands.iter().all(|c| liveness(c) == Liveness::Gone)
}

/// Write `filled` to `file` atomically unless it equals what was read there.
fn write_if_changed(file: &Path, what: &str, read: Option<&Value>, filled: &Value) -> FileWrite {
    if read == Some(filled) {
        return FileWrite::Unchanged;
    }
    match super::json::write_json_atomic(file, filled) {
        Ok(()) => FileWrite::Written,
        Err(e) => {
            log::warn!("{what}: write {} failed: {e}", file.display());
            FileWrite::Failed
        }
    }
}

/// The global Antigravity files a fill may write; absent, it writes none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyTargets {
    /// `~/.gemini/config/hooks.json` (or the config-dir override's).
    pub hooks_file: PathBuf,
    /// `~/.gemini/antigravity-cli/settings.json`.
    pub trust_file: PathBuf,
}

/// Everything a fill needs besides the worktree: no field is looked up behind the
/// caller's back.
#[derive(Debug, Clone, Default)]
pub struct HookEnv {
    /// The binaries the hooks may run.
    pub sources: KeitoraBinSources,
    /// The global Antigravity files, or `None` to write none.
    pub agy: Option<AgyTargets>,
    /// Whether a Keitora entry whose binary is gone may be replaced (the caller has
    /// seen it gone for long enough).
    pub replace_gone: bool,
    /// Command shapes for Windows (cmd.exe / PowerShell) rather than POSIX shells.
    pub windows: bool,
}

/// What [`fill_worktree_hooks`] did, file by file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Filled {
    pub claude_file: FileWrite,
    pub codex_file: FileWrite,
    pub agy_hooks: FileWrite,
    pub agy_trust: FileWrite,
    /// A file holds a gone entry this fill left alone (`replace_gone` was false).
    pub gone_pending: bool,
}

/// One hooks-map file kind: where it lives, its events, how to tell our entries, and
/// the full set its writer builds for a binary.
struct MapFile<'a> {
    file: PathBuf,
    what: &'a str,
    events: Vec<&'a str>,
    is_ours: fn(&Value) -> bool,
    desired_for: fn(&str) -> Value,
}

/// Fill one hooks-map file: adopt its live binary or resolve `own`, then fill gaps.
fn fill_map_file(
    kind: &MapFile<'_>,
    own: Option<String>,
    replace_gone: bool,
    gone_pending: &mut bool,
) -> FileWrite {
    let MapFile {
        file,
        what,
        events,
        is_ours,
        desired_for,
    } = kind;
    let (is_ours, desired_for) = (*is_ours, *desired_for);
    // Read, fill, and replace atomically: another Keitora (and Claude Code) read and
    // write the same files, so none may ever see a half-written one.
    let Some(read) = super::json::read_json_or_skip(file, what) else {
        return FileWrite::Failed;
    };
    let existing = read.clone().unwrap_or_else(|| json!({}));
    let Some(bin) = adopted_bin(&existing, events.iter().copied(), is_ours).or(own) else {
        return FileWrite::Skipped;
    };
    let desired = desired_for(&bin);
    if !replace_gone && has_gone_gap(&existing, &desired, is_ours) {
        *gone_pending = true;
    }
    let filled = fill_hook_events(existing.clone(), &desired, is_ours, replace_gone);
    write_if_changed(file, what, Some(&existing), &filled)
}

/// Fill the session hooks for the worktree at `wt` running `cli`: the Claude file
/// (Claude and Codex worktrees), `.codex/hooks.json` (Codex), and for Antigravity the
/// global hooks key plus the worktree's trust, when `env.agy` names those files. A
/// worktree folder that doesn't exist is never created.
pub fn fill_worktree_hooks(wt: &Path, cli: CliKind, env: &HookEnv) -> Filled {
    let mut out = Filled::default();
    if !wt.is_dir() {
        return out;
    }
    let sources = env.sources.runnable();
    let own = claude::resolve_keitora_bin(wt, &sources);
    if matches!(cli, CliKind::Claude | CliKind::Codex) {
        let kind = MapFile {
            file: wt.join(".claude").join("settings.local.json"),
            what: "session hooks",
            events: claude_events(),
            is_ours: claude::is_ours,
            desired_for: |bin| claude::merged_hooks_settings(json!({}), bin),
        };
        out.claude_file =
            fill_map_file(&kind, own.clone(), env.replace_gone, &mut out.gone_pending);
    }
    if cli == CliKind::Codex {
        let kind = MapFile {
            file: wt.join(".codex").join("hooks.json"),
            what: "codex session hooks",
            events: codex_events(),
            is_ours: super::codex::is_ours,
            desired_for: |bin| super::codex::merged_codex_hooks(json!({}), bin),
        };
        out.codex_file = fill_map_file(&kind, own, env.replace_gone, &mut out.gone_pending);
    }
    if cli == CliKind::Antigravity {
        if let Some(agy) = &env.agy {
            let global = claude::resolve_global_keitora_bin(&sources);
            out.agy_hooks = fill_agy_file(&agy.hooks_file, env, global.as_deref(), &mut out);
            out.agy_trust = match super::trust::apply_trust_all_at(
                &agy.trust_file,
                &[wt.to_path_buf()],
                env.windows,
                true,
            ) {
                Ok(true) => FileWrite::Written,
                Ok(false) => FileWrite::Unchanged,
                Err(e) => {
                    log::warn!(
                        "antigravity trust: {} failed: {e}",
                        agy.trust_file.display()
                    );
                    FileWrite::Failed
                }
            };
        }
    }
    out
}

/// Fill the global Antigravity hooks file at `file` alone, outside a worktree's fill: the
/// same read, fill and atomic write as [`fill_worktree_hooks`] does for an Antigravity
/// worktree, with `bin` for a missing or (with `replace_gone`) gone Keitora key.
pub fn fill_antigravity_file(
    file: &Path,
    windows: bool,
    bin: Option<&str>,
    replace_gone: bool,
) -> FileWrite {
    let env = HookEnv {
        sources: KeitoraBinSources::default(),
        agy: None,
        replace_gone,
        windows,
    };
    fill_agy_file(file, &env, bin, &mut Filled::default())
}

/// Serialises every read-merge-write of the global Antigravity trust and hooks files within
/// this process, so concurrent launches cannot overwrite each other's entries. Each writer
/// takes it separately around only its own read-merge-write, never nested, through
/// [`crate::locks::lock`]: a writer that panicked while holding it left the files either
/// untouched or atomically replaced, so a poisoned lock is taken over as is.
pub(super) static AGY_FILES: Mutex<()> = Mutex::new(());

/// Fill the global Antigravity hooks file (read, fill, atomic write when changed).
fn fill_agy_file(file: &Path, env: &HookEnv, bin: Option<&str>, out: &mut Filled) -> FileWrite {
    let _files = crate::locks::lock(&AGY_FILES);
    let Some(existing) = super::json::read_json_or_skip(file, "antigravity hooks") else {
        return FileWrite::Failed;
    };
    let base = existing.clone().unwrap_or_else(|| json!({}));
    let Some(filled) = fill_antigravity(base.clone(), env.windows, bin, env.replace_gone) else {
        log::warn!(
            "antigravity hooks: {} is not a JSON object; leaving it alone",
            file.display()
        );
        return FileWrite::Failed;
    };
    if !env.replace_gone && base.as_object().is_some_and(agy_key_gone) {
        out.gone_pending = true;
    }
    write_if_changed(file, "antigravity hooks", existing.as_ref(), &filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_global_antigravity_file_fills_alone_and_replaces_a_gone_key() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("hooks.json");
        let gone = tmp.path().join("gone").join("keitora.exe");
        let gone = gone.to_string_lossy().into_owned();
        assert_eq!(
            fill_antigravity_file(&file, false, Some(&gone), true),
            FileWrite::Written
        );
        let bin = bin_in(tmp.path(), "keitora");
        // Without replace_gone the gone key stays; with it, it is rewritten once.
        assert_eq!(
            fill_antigravity_file(&file, false, Some(&bin), false),
            FileWrite::Unchanged
        );
        assert_eq!(
            fill_antigravity_file(&file, false, Some(&bin), true),
            FileWrite::Written
        );
        assert_eq!(
            fill_antigravity_file(&file, false, Some(&bin), true),
            FileWrite::Unchanged
        );
        assert!(std::fs::read_to_string(&file).unwrap().contains(&bin));
    }

    /// An Antigravity-only fill environment over `dir`'s global files.
    fn agy_env(dir: &Path) -> HookEnv {
        HookEnv {
            sources: KeitoraBinSources::default(),
            agy: Some(AgyTargets {
                hooks_file: dir.join("hooks.json"),
                trust_file: dir.join("settings.json"),
            }),
            replace_gone: false,
            windows: false,
        }
    }

    fn trusted(file: &Path) -> Vec<String> {
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        doc["trustedWorkspaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn concurrent_fills_for_different_worktrees_keep_both_entries() {
        for round in 0..300 {
            let tmp = tempfile::tempdir().unwrap();
            let env = agy_env(tmp.path());
            let wts: Vec<PathBuf> = ["alpha", "bravo"]
                .iter()
                .map(|n| {
                    let p = tmp.path().join(n);
                    std::fs::create_dir_all(&p).unwrap();
                    p
                })
                .collect();
            let barrier = std::sync::Barrier::new(wts.len());
            std::thread::scope(|s| {
                for wt in &wts {
                    s.spawn(|| {
                        barrier.wait();
                        fill_worktree_hooks(wt, CliKind::Antigravity, &env);
                    });
                }
            });
            let got = trusted(&tmp.path().join("settings.json"));
            for wt in &wts {
                let want = wt.to_string_lossy();
                assert!(
                    got.iter().any(|g| g == want.as_ref()),
                    "round {round}: {want} lost from {got:?}"
                );
            }
            let hooks = std::fs::read_to_string(tmp.path().join("hooks.json")).unwrap();
            assert!(hooks.contains("keitora"), "round {round}: hooks entry lost");
        }
    }

    #[test]
    fn a_panic_in_a_writer_does_not_wedge_the_lock() {
        let died = std::thread::spawn(|| {
            let _files = crate::locks::lock(&AGY_FILES);
            panic!("writer died holding the lock");
        })
        .join();
        assert!(died.is_err());
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("alpha");
        std::fs::create_dir_all(&wt).unwrap();
        let out = fill_worktree_hooks(&wt, CliKind::Antigravity, &agy_env(tmp.path()));
        assert_eq!(out.agy_trust, FileWrite::Written);
        assert_eq!(out.agy_hooks, FileWrite::Written);
    }

    fn bin_in(dir: &Path, name: &str) -> String {
        let p = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        claude::write_executable(&p, "#!/bin/sh\n");
        keitora_tasks::strip_extended_prefix_str(&p.to_string_lossy()).replace('\\', "/")
    }

    fn gone_bin(dir: &Path) -> String {
        dir.join("gone")
            .join("keitora")
            .to_string_lossy()
            .replace('\\', "/")
    }

    fn claude_full(bin: &str) -> Value {
        claude::merged_hooks_settings(json!({}), bin)
    }

    fn fill(existing: Value, bin: &str, replace_gone: bool) -> Value {
        fill_hook_events(existing, &claude_full(bin), claude::is_ours, replace_gone)
    }

    #[test]
    fn liveness_reads_each_command_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let live = bin_in(tmp.path(), "keitora");
        let gone = gone_bin(tmp.path());
        let posix = |b: &str| {
            format!(r#"[ -x "{b}" ] && "{b}" session busy || true # keitora:session-hook"#)
        };
        let pwsh = |b: &str| {
            format!(r#"if (Test-Path -LiteralPath "{b}") {{ & "{b}" session idle }}; exit 0"#)
        };
        let cmd = |b: &str| {
            format!(
                r#"(if not defined KEITORA_PANE exit /b 0) & ("{b}" session idle >nul 2>&1) & exit /b 0"#
            )
        };
        for shape in [posix, pwsh, cmd] {
            assert_eq!(liveness(&shape(&live)), Liveness::Live);
            assert_eq!(liveness(&shape(&gone)), Liveness::Gone);
        }
        assert_eq!(
            liveness(&format!("{live} session busy")),
            Liveness::Live,
            "legacy bare form"
        );
        assert_eq!(liveness(&format!("{gone} session busy")), Liveness::Gone);
        assert_eq!(
            liveness(r#"[ -n "$KEITORA_PANE" ] && "$KEITORA_BIN" session idle || true"#),
            Liveness::Unknown,
            "the variable form is never gone"
        );
        assert_eq!(
            liveness(r#"(if defined KEITORA_BIN "%KEITORA_BIN%" session idle) & exit /b 0"#),
            Liveness::Unknown
        );
        assert_eq!(
            liveness("keitora session busy"),
            Liveness::Unknown,
            "not a path"
        );
        assert_eq!(
            liveness(r#"run "relative/keitora" x"#),
            Liveness::Unknown,
            "not absolute"
        );
    }

    #[test]
    fn an_empty_file_gets_every_event() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "keitora");
        assert_eq!(fill(json!({}), &mine, false), claude_full(&mine));
    }

    #[test]
    fn a_live_set_from_another_app_is_never_touched() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mine = bin_in(tmp.path(), "mine");
        let file = claude_full(&theirs);
        assert_eq!(fill(file.clone(), &mine, false), file);
        assert_eq!(
            fill(file.clone(), &mine, true),
            file,
            "replace_gone changes nothing live"
        );
    }

    #[test]
    fn an_older_set_missing_events_keeps_its_entries_and_gains_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mut older = claude_full(&theirs);
        older["hooks"]
            .as_object_mut()
            .unwrap()
            .remove("PermissionRequest");
        let filled = fill(older.clone(), &theirs, false);
        assert_eq!(
            filled["hooks"]["Stop"], older["hooks"]["Stop"],
            "theirs kept as written"
        );
        assert_eq!(
            filled["hooks"]["PermissionRequest"],
            claude_full(&theirs)["hooks"]["PermissionRequest"]
        );
        // The older app's next pass replaces only its own events; the fill then holds.
        let after_theirs = claude::merged_hooks_settings(filled.clone(), &theirs);
        assert_eq!(
            fill(after_theirs.clone(), &theirs, false),
            after_theirs,
            "stable"
        );
    }

    #[test]
    fn a_newer_shape_the_fill_cannot_read_is_kept() {
        let mut file = json!({"hooks": {}});
        for event in claude_events() {
            file["hooks"][event] = json!([{"hooks": [{
                "type": "command",
                "command": "keitora-next hook --event x # keitora:session-hook"
            }]}]);
        }
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        assert_eq!(fill(file.clone(), &mine, true), file);
    }

    #[test]
    fn a_gone_set_waits_for_replace_gone_then_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let dead = claude_full(&gone_bin(tmp.path()));
        assert!(has_gone_gap(&dead, &claude_full(&mine), claude::is_ours));
        assert_eq!(fill(dead.clone(), &mine, false), dead, "not yet");
        assert_eq!(fill(dead, &mine, true), claude_full(&mine));
    }

    #[test]
    fn dead_duplicates_beside_a_live_entry_are_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mut file = claude_full(&theirs);
        let dead = claude_full(&gone_bin(tmp.path()))["hooks"]["Stop"][0].clone();
        file["hooks"]["Stop"].as_array_mut().unwrap().push(dead);
        assert_eq!(fill(file, &theirs, false), claude_full(&theirs));
    }

    #[test]
    fn matchers_never_read_as_gaps() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mut file = claude_full(&theirs);
        file["hooks"]["Notification"][0]["matcher"] = json!("idle_prompt");
        assert_eq!(fill(file.clone(), &theirs, true), file);
    }

    #[test]
    fn unknown_shapes_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let odd_hooks = json!({"hooks": ["not", "a", "map"]});
        assert_eq!(fill(odd_hooks.clone(), &mine, true), odd_hooks);
        let odd_event = json!({"hooks": {"Stop": {"newer": true}}});
        let filled = fill(odd_event, &mine, true);
        assert_eq!(
            filled["hooks"]["Stop"],
            json!({"newer": true}),
            "that event is left"
        );
        assert!(
            filled["hooks"]["SessionStart"].is_array(),
            "the others are filled"
        );
        assert_eq!(fill(json!([1]), &mine, true), json!([1]));
    }

    #[test]
    fn a_binary_gone_from_path_is_never_written_back() {
        let tmp = tempfile::tempdir().unwrap();
        let app = bin_in(tmp.path(), "app-cli");
        let wt = tmp.path().join("wt");
        std::fs::create_dir(&wt).unwrap();
        let mut e = env(&app, None);
        e.sources.override_path = None;
        e.sources.app_cli = Some(app.clone());
        e.sources.on_path = Some(gone_bin(tmp.path()));
        let f = fill_worktree_hooks(&wt, CliKind::Claude, &e);
        assert_eq!(f.claude_file, FileWrite::Written);
        let text = std::fs::read_to_string(wt.join(".claude").join("settings.local.json")).unwrap();
        assert!(text.contains(&app) && !text.contains("gone"), "{text}");
    }

    #[test]
    fn other_entries_and_keys_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let user = json!({"hooks": [{"type": "command", "command": "echo mine"}]});
        let file = json!({"permissions": {"allow": ["Bash"]}, "hooks": {"Stop": [user.clone()]}});
        let filled = fill(file, &mine, false);
        assert_eq!(filled["permissions"], json!({"allow": ["Bash"]}));
        assert_eq!(filled["hooks"]["Stop"][0], user);
        assert_eq!(filled["hooks"]["Stop"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_live_binary_in_a_file_is_adopted_in_event_order() {
        let tmp = tempfile::tempdir().unwrap();
        let first = bin_in(tmp.path(), "first");
        let second = bin_in(tmp.path(), "second");
        let mut file = json!({"hooks": {}});
        file["hooks"]["SessionStart"] = claude_full(&second)["hooks"]["SessionStart"].clone();
        file["hooks"]["UserPromptSubmit"] =
            claude_full(&first)["hooks"]["UserPromptSubmit"].clone();
        let order = claude_events();
        let adopted = adopted_bin(&file, order.iter().copied(), claude::is_ours).unwrap();
        let expected = order
            .iter()
            .find(|e| *e == &"UserPromptSubmit" || *e == &"SessionStart")
            .map(|e| {
                if *e == "UserPromptSubmit" {
                    &first
                } else {
                    &second
                }
            })
            .unwrap();
        assert_eq!(&adopted, expected);
        let none = adopted_bin(&claude_full(&gone_bin(tmp.path())), order, claude::is_ours);
        assert_eq!(none, None, "a gone binary is never adopted");
    }

    #[test]
    fn two_apps_converge_after_one_pass_each() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mine = bin_in(tmp.path(), "mine");
        // Mine fills first, then theirs replaces as it always does; then mine is a no-op.
        let after_mine = fill(json!({}), &mine, false);
        let after_theirs = claude::merged_hooks_settings(after_mine, &theirs);
        assert_eq!(fill(after_theirs.clone(), &mine, false), after_theirs);
        assert_eq!(
            claude::merged_hooks_settings(after_theirs.clone(), &theirs),
            after_theirs
        );
    }

    #[test]
    fn the_antigravity_key_is_one_unit() {
        let tmp = tempfile::tempdir().unwrap();
        let theirs = bin_in(tmp.path(), "theirs");
        let mine = bin_in(tmp.path(), "mine");
        let base = json!({"herdr": {"Stop": []}});
        let empty = fill_antigravity(base.clone(), false, Some(&mine), false).unwrap();
        assert_eq!(
            empty,
            super::super::antigravity::merged_antigravity_hooks(base.clone(), false, Some(&mine))
                .unwrap()
        );
        // Their live key (even with fewer events) stays whole.
        let mut live =
            super::super::antigravity::merged_antigravity_hooks(base.clone(), false, Some(&theirs))
                .unwrap();
        live["keitora"].as_object_mut().unwrap().remove("Stop");
        assert_eq!(
            fill_antigravity(live.clone(), false, Some(&mine), true),
            Some(live)
        );
        // The variable form is kept.
        let var =
            super::super::antigravity::merged_antigravity_hooks(base.clone(), false, None).unwrap();
        assert_eq!(
            fill_antigravity(var.clone(), false, Some(&mine), true),
            Some(var)
        );
        // A gone key waits, then is written whole.
        let dead = super::super::antigravity::merged_antigravity_hooks(
            base.clone(),
            false,
            Some(&gone_bin(tmp.path())),
        )
        .unwrap();
        assert_eq!(
            fill_antigravity(dead.clone(), false, Some(&mine), false),
            Some(dead.clone())
        );
        assert_eq!(
            fill_antigravity(dead, false, Some(&mine), true),
            Some(empty)
        );
        assert_eq!(fill_antigravity(json!([1]), false, Some(&mine), true), None);
    }

    fn env(own: &str, agy: Option<AgyTargets>) -> HookEnv {
        HookEnv {
            sources: KeitoraBinSources {
                override_path: Some(own.to_string()),
                app_cli: None,
                on_path: None,
            },
            agy,
            replace_gone: false,
            windows: cfg!(windows),
        }
    }

    #[test]
    fn a_worktree_fill_writes_the_files_its_agent_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let wt = tmp.path().join("wt");
        std::fs::create_dir(&wt).unwrap();
        let claude_only = fill_worktree_hooks(&wt, CliKind::Claude, &env(&mine, None));
        assert_eq!(claude_only.claude_file, FileWrite::Written);
        assert_eq!(claude_only.codex_file, FileWrite::NotApplicable);
        let codex = fill_worktree_hooks(&wt, CliKind::Codex, &env(&mine, None));
        assert_eq!(codex.claude_file, FileWrite::Unchanged);
        assert_eq!(codex.codex_file, FileWrite::Written);
        assert!(wt.join(".codex").join("hooks.json").is_file());
        let again = fill_worktree_hooks(&wt, CliKind::Codex, &env(&mine, None));
        assert_eq!(
            (again.claude_file, again.codex_file),
            (FileWrite::Unchanged, FileWrite::Unchanged)
        );
    }

    #[test]
    fn antigravity_writes_nothing_global_without_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let wt = tmp.path().join("wt");
        std::fs::create_dir(&wt).unwrap();
        let f = fill_worktree_hooks(&wt, CliKind::Antigravity, &env(&mine, None));
        assert_eq!(f, Filled::default());
        assert_eq!(
            std::fs::read_dir(&wt).unwrap().count(),
            0,
            "no project files"
        );
        let agy = AgyTargets {
            hooks_file: tmp.path().join("gemini").join("config").join("hooks.json"),
            trust_file: tmp
                .path()
                .join("gemini")
                .join("antigravity-cli")
                .join("settings.json"),
        };
        let f = fill_worktree_hooks(&wt, CliKind::Antigravity, &env(&mine, Some(agy.clone())));
        assert_eq!(
            (f.agy_hooks, f.agy_trust),
            (FileWrite::Written, FileWrite::Written)
        );
        let again = fill_worktree_hooks(&wt, CliKind::Antigravity, &env(&mine, Some(agy)));
        assert_eq!(
            (again.agy_hooks, again.agy_trust),
            (FileWrite::Unchanged, FileWrite::Unchanged)
        );
    }

    #[test]
    fn a_missing_worktree_is_never_created_and_no_bin_skips() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("gone");
        let mine = bin_in(tmp.path(), "mine");
        assert_eq!(
            fill_worktree_hooks(&wt, CliKind::Claude, &env(&mine, None)),
            Filled::default()
        );
        assert!(!wt.exists());
        let here = tmp.path().join("wt");
        std::fs::create_dir(&here).unwrap();
        let none = HookEnv::default();
        assert_eq!(
            fill_worktree_hooks(&here, CliKind::Claude, &none).claude_file,
            FileWrite::Skipped
        );
        assert!(!here.join(".claude").exists());
    }

    #[test]
    fn a_gone_entry_is_reported_pending_until_replace_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = bin_in(tmp.path(), "mine");
        let wt = tmp.path().join("wt");
        std::fs::create_dir(&wt).unwrap();
        claude::install_hooks_for(&wt, &gone_bin(tmp.path()));
        let first = fill_worktree_hooks(&wt, CliKind::Claude, &env(&mine, None));
        assert!(first.gone_pending);
        assert_eq!(first.claude_file, FileWrite::Unchanged);
        let mut later = env(&mine, None);
        later.replace_gone = true;
        let second = fill_worktree_hooks(&wt, CliKind::Claude, &later);
        assert_eq!(second.claude_file, FileWrite::Written);
        assert!(!second.gone_pending);
    }
}
