//! Codex -> Claude: the headless summary handoff. Scratch files live under the
//! caller's `scratch` dir.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::app_server::{apply_codex_env, codex_command, run_bounded};
use super::codex_env::CodexEnv;
use super::transcript::encode_project_dir;
use super::{HandoffSummary, HANDOFF_PROMPT, HANDOFF_SCHEMA, SUMMARY_TIMEOUT};

/// Total attempts for the summarize call (initial + retries). The daemon's `Exit`
/// push (which clears the live-set) can very slightly precede the OS actually
/// dropping the thread-store lock, so a first `codex exec resume` may still see the
/// stale writer. Retry ONLY that transient condition.
const SUMMARY_WRITER_ATTEMPTS: u32 = 3;
/// Backoff between summarize retries when the thread-store writer is still held.
const SUMMARY_WRITER_BACKOFF: Duration = Duration::from_millis(500);

/// Run [`run_codex_handoff_summary`], retrying up to [`SUMMARY_WRITER_ATTEMPTS`]
/// times when the error is a lingering "active writer" / `-32600` / thread-store
/// conflict (see [`is_active_writer_error`]); any other error fails immediately.
pub fn summarize_with_writer_retry(
    scratch: &Path,
    env: &CodexEnv,
    cwd: &str,
    resume: Option<&str>,
) -> Result<HandoffSummary, String> {
    let command = |args: &[&str]| {
        let mut cmd = codex_command(&env.exe, args);
        apply_codex_env(&mut cmd, env);
        cmd
    };
    summarize_with(scratch, cwd, resume, &command, Path::new("taskkill"))
}

/// [`summarize_with_writer_retry`] over a caller-built command: `command(args)`
/// returns `codex <args>` with its environment applied; `taskkill` is the Windows
/// tree killer a timeout runs.
pub(crate) fn summarize_with(
    scratch: &Path,
    cwd: &str,
    resume: Option<&str>,
    command: &dyn Fn(&[&str]) -> Command,
    taskkill: &Path,
) -> Result<HandoffSummary, String> {
    let mut attempt = 1;
    loop {
        match run_codex_handoff_summary(scratch, cwd, resume, command, taskkill) {
            Ok(summary) => return Ok(summary),
            Err(e) if attempt < SUMMARY_WRITER_ATTEMPTS && is_active_writer_error(&e) => {
                attempt += 1;
                std::thread::sleep(SUMMARY_WRITER_BACKOFF);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Pure: whether a summarize error string reports that the Codex thread still has a
/// live writer — the transient race where the interactive PTY's thread-store lock
/// has not dropped yet. Matches any of Codex's markers for it: `active writer`, the
/// JSON-RPC `-32600` code, or `thread-store conflict` (case-insensitive). Only these
/// are retryable; every other failure is real and must surface.
fn is_active_writer_error(err: &str) -> bool {
    let s = err.to_ascii_lowercase();
    s.contains("active writer") || s.contains("-32600") || s.contains("thread-store conflict")
}

/// Pure: flatten a [`HandoffSummary`] into ONE line suitable for `write_line`.
/// Any embedded `\r`/`\n` in the model-generated fields is scrubbed to a space —
/// `write_line` appends a single trailing `\r` to submit, so an embedded newline
/// would submit the prompt early, mid-sentence, into Claude's input box.
pub fn format_handoff_prompt(summary: &HandoffSummary) -> String {
    fn oneline(s: &str) -> String {
        // `split_whitespace` also collapses any run of whitespace (not just a lone
        // `\r`/`\n`) to a single space and trims the ends, so "a\r\nb" doesn't come
        // out as "a  b" (double space).
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    let join = |items: &[String]| -> String {
        if items.is_empty() {
            "none".to_string()
        } else {
            items
                .iter()
                .map(|s| oneline(s))
                .collect::<Vec<_>>()
                .join("; ")
        }
    };
    let mut parts = vec![
        "Resuming from a Codex session handoff summary.".to_string(),
        format!("Goal: {}.", oneline(&summary.goal)),
        format!("Key decisions: {}.", join(&summary.key_decisions)),
        format!("Next steps: {}.", join(&summary.next_steps)),
        format!("Open files: {}.", join(&summary.open_files)),
    ];
    let notes = oneline(&summary.notes);
    if !notes.is_empty() {
        parts.push(format!("Notes: {notes}."));
    }
    parts.join(" ")
}

// ---------------------------------------------------------------------------
// Codex → Claude: the blocking summary core
// ---------------------------------------------------------------------------

/// Process-global sequence for handoff scratch-file names. The pid alone collides
/// across two concurrent Codex→Claude transfers (same process ⇒ same pid), so two
/// worktrees would share `handoff-out-{pid}.json` and race — one worktree reading
/// the other's summary, or a mid-read delete. Pairing the pid with a monotonic
/// counter makes each transfer's schema/out pair unique.
static HANDOFF_SCRATCH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Build the `codex exec resume …` argv for the handoff summary. `resume` selects
/// the resume target — `Some(id)` → `exec resume <id> …` (a persisted thread);
/// `None` → `exec resume --last …` (a native Codex worktree with no imported
/// thread; `--last` resolves to this cwd's most-recent rollout once the live
/// session is released). Both are a single token in the `SESSION_ID` slot of
/// `codex exec resume [OPTIONS] [SESSION_ID] [PROMPT]`. The startup update check is
/// switched off first, as for every codex launch. Pure + testable.
fn summary_args<'a>(
    resume: Option<&'a str>,
    prompt: &'a str,
    schema: &'a str,
    out: &'a str,
) -> [&'a str; 10] {
    let [flag, no_update_check] = crate::agent_updates::version::CODEX_NO_UPDATE_CHECK;
    [
        flag,
        no_update_check,
        "exec",
        "resume",
        resume.unwrap_or("--last"),
        prompt,
        "--output-schema",
        schema,
        "-o",
        out,
    ]
}

/// The summary `codex exec resume …` command: the resolved executable with the
/// resolved `PATH` / `CODEX_HOME` (see [`apply_codex_env`]), run in `cwd`. Stdio is
/// left to the caller. Pure + testable.
#[cfg(test)]
fn summary_command(
    env: &CodexEnv,
    cwd: &str,
    resume: Option<&str>,
    schema: &str,
    out: &str,
) -> Command {
    let args = summary_args(resume, HANDOFF_PROMPT, schema, out);
    let mut cmd = codex_command(&env.exe, &args);
    apply_codex_env(&mut cmd, env);
    cmd.current_dir(cwd);
    cmd
}

/// Run `codex exec resume {<thread_id> | --last} "<prompt>" --output-schema <file>
/// -o <out>` and parse the structured `<out>` into a [`HandoffSummary`]. Blocking.
fn run_codex_handoff_summary(
    scratch: &Path,
    cwd: &str,
    resume: Option<&str>,
    command: &dyn Fn(&[&str]) -> Command,
    taskkill: &Path,
) -> Result<HandoffSummary, String> {
    let dir = scratch;
    // Unique PER TRANSFER (pid + monotonic counter) so concurrent transfers never
    // collide on these scratch paths.
    let token = format!(
        "{}-{}",
        std::process::id(),
        HANDOFF_SCRATCH_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let schema_file = dir.join(format!("handoff-schema-{token}.json"));
    let out_file = dir.join(format!("handoff-out-{token}.json"));

    // Run inside a closure so the scratch files are cleaned up on EVERY exit path
    // (spawn failure, timeout, parse error), not just the success path.
    let run = || -> Result<HandoffSummary, String> {
        std::fs::write(&schema_file, HANDOFF_SCHEMA)
            .map_err(|e| format!("write schema {}: {e}", schema_file.display()))?;

        let schema_s = schema_file.to_string_lossy().into_owned();
        let out_s = out_file.to_string_lossy().into_owned();
        let mut cmd = command(&summary_args(resume, HANDOFF_PROMPT, &schema_s, &out_s));
        cmd.current_dir(cwd);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::procs::hide_window(&mut cmd);

        let (ok, _stdout, stderr) = run_bounded(cmd, SUMMARY_TIMEOUT, taskkill)?;
        if !ok {
            return Err(format!(
                "codex exec resume failed: {}",
                String::from_utf8_lossy(&stderr).trim()
            ));
        }

        // `-o` writes the model's final JSON directly (no envelope/event unwrapping).
        let raw = std::fs::read_to_string(&out_file)
            .map_err(|e| format!("read summary output {}: {e}", out_file.display()))?;
        serde_json::from_str(&raw).map_err(|e| format!("parse handoff summary JSON: {e}"))
    };

    let result = run();
    let _ = std::fs::remove_file(&schema_file);
    let _ = std::fs::remove_file(&out_file);
    result
}

/// Deterministic path where a Codex → Claude handoff summary is written for
/// [`inject_handoff_summary`] to read and inject. Keyed by project and worktree.
pub fn handoff_summary_path(
    scratch: &Path,
    project: &str,
    worktree: &str,
) -> Result<PathBuf, String> {
    let safe = |s: &str| -> String { encode_project_dir(s) };
    Ok(scratch.join(format!(
        "{}__{}__handoff.json",
        safe(project),
        safe(worktree)
    )))
}

/// Write the handoff summary to [`handoff_summary_path`].
pub fn write_handoff_summary(
    scratch: &Path,
    project: &str,
    worktree: &str,
    summary: &HandoffSummary,
) -> Result<(), String> {
    let path = handoff_summary_path(scratch, project, worktree)?;
    let text = serde_json::to_string_pretty(summary).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("write handoff {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::codex_env::CodexHomeSource;

    /// A Codex installed as a `.cmd` shim runs through std's own batch-file spawn, which
    /// refuses only an argument holding a line break (cmd would end the command there) and
    /// escapes the rest. No summary argument holds one, so the prompt goes on the command
    /// line and needs no file of its own.
    #[test]
    fn no_summary_argument_holds_a_line_break() {
        for resume in [Some("thread-1"), None] {
            let args = summary_args(
                resume,
                HANDOFF_PROMPT,
                r"D:\scratch\schema.json",
                r"D:\scratch\out.json",
            );
            for arg in args {
                assert!(!arg.contains(['\r', '\n']), "{arg:?}");
            }
        }
    }

    // --- Retry-on-active-writer predicate (Codex → Claude release race) -----

    #[test]
    fn is_active_writer_error_matches_all_markers_case_insensitively() {
        // The real failure string from a not-yet-released interactive writer.
        assert!(is_active_writer_error(
            "codex exec resume failed: thread-store conflict: thread abc already has an active writer … thread/resume: thread abc already has an active writer (code -32600)"
        ));
        // Each marker in isolation, and case-insensitively.
        assert!(is_active_writer_error("ACTIVE WRITER"));
        assert!(is_active_writer_error("error code -32600"));
        assert!(is_active_writer_error("Thread-Store Conflict"));
    }

    // --- Codex→Claude summary argv: by-id vs. --last ------------------------

    #[test]
    fn summary_command_uses_the_resolved_codex_env() {
        let env_of = |source: CodexHomeSource| CodexEnv {
            exe: "/opt/codex/bin/codex".into(),
            exe_source: crate::transfer::codex_env::ExeSource::Configured,
            path: Some("/opt/codex/bin:/usr/bin".into()),
            codex_home: PathBuf::from("/home/u/codex-home"),
            codex_home_source: source,
            version: None,
        };
        let envs = |cmd: &Command| -> Vec<(String, Option<String>)> {
            cmd.get_envs()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.map(|v| v.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };
        let cmd = summary_command(
            &env_of(CodexHomeSource::EnvVar),
            "/home/u/wt",
            Some("thread-a"),
            "s.json",
            "o.json",
        );
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        #[cfg(windows)]
        {
            assert_eq!(cmd.get_program(), "cmd");
            assert_eq!(args[0], "/C");
        }
        #[cfg(not(windows))]
        assert_eq!(cmd.get_program(), "/opt/codex/bin/codex");
        assert!(args.ends_with(&[
            "exec".into(),
            "resume".into(),
            "thread-a".into(),
            HANDOFF_PROMPT.into(),
            "--output-schema".into(),
            "s.json".into(),
            "-o".into(),
            "o.json".into(),
        ]));
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/home/u/wt")));
        let got = envs(&cmd);
        assert!(got.contains(&("PATH".into(), Some("/opt/codex/bin:/usr/bin".into()))));
        assert!(got.contains(&("CODEX_HOME".into(), Some("/home/u/codex-home".into()))));

        // A defaulted home is left to Codex itself.
        let cmd = summary_command(
            &env_of(CodexHomeSource::Default),
            "/home/u/wt",
            None,
            "s.json",
            "o.json",
        );
        assert!(!envs(&cmd).iter().any(|(k, _)| k == "CODEX_HOME"));
    }

    #[test]
    fn summary_args_by_id_shape() {
        // A persisted thread id lands in the SESSION_ID slot.
        assert_eq!(
            summary_args(Some("0199-abc"), "PROMPT", "/tmp/s.json", "/tmp/o.json"),
            [
                "-c",
                "check_for_update_on_startup=false",
                "exec",
                "resume",
                "0199-abc",
                "PROMPT",
                "--output-schema",
                "/tmp/s.json",
                "-o",
                "/tmp/o.json",
            ]
        );
    }

    #[test]
    fn summary_args_last_shape_for_native_codex_worktree() {
        // No persisted thread id → `--last` (native Codex worktree handoff).
        assert_eq!(
            summary_args(None, "PROMPT", "/tmp/s.json", "/tmp/o.json"),
            [
                "-c",
                "check_for_update_on_startup=false",
                "exec",
                "resume",
                "--last",
                "PROMPT",
                "--output-schema",
                "/tmp/s.json",
                "-o",
                "/tmp/o.json",
            ]
        );
    }

    #[test]
    fn is_active_writer_error_rejects_unrelated_failures() {
        // A genuine, non-retryable error must surface, not spin the retry loop.
        assert!(!is_active_writer_error(
            "codex exec resume failed: no such thread"
        ));
        assert!(!is_active_writer_error("codex timed out after 180s"));
        assert!(!is_active_writer_error("parse handoff summary JSON: eof"));
        // A different RPC code must NOT be treated as the writer conflict.
        assert!(!is_active_writer_error("app-server error -32601"));
    }

    // --- Handoff-summary flattening -------------------------------------------

    #[test]
    fn format_handoff_prompt_is_a_single_line() {
        let summary = HandoffSummary {
            goal: "Ship the transfer menu".to_string(),
            key_decisions: vec![
                "Use write_line".to_string(),
                "No new dialog lib".to_string(),
            ],
            next_steps: vec!["Wire tsc check".to_string()],
            open_files: vec!["Rail.rs".to_string(), "App.rs".to_string()],
            notes: String::new(),
        };
        let prompt = format_handoff_prompt(&summary);
        assert!(!prompt.contains('\n'));
        assert!(!prompt.contains('\r'));
        assert!(prompt.contains("Ship the transfer menu"));
        assert!(prompt.contains("Use write_line; No new dialog lib"));
        assert!(prompt.contains("Rail.rs; App.rs"));
        // Empty notes are omitted entirely, not rendered as "Notes: .".
        assert!(!prompt.contains("Notes:"));
    }

    #[test]
    fn format_handoff_prompt_scrubs_embedded_newlines_and_includes_notes() {
        let summary = HandoffSummary {
            goal: "Line one\nLine two".to_string(),
            key_decisions: vec![],
            next_steps: vec![],
            open_files: vec![],
            notes: "Careful:\r\nedge case".to_string(),
        };
        let prompt = format_handoff_prompt(&summary);
        assert!(!prompt.contains('\n'));
        assert!(!prompt.contains('\r'));
        assert!(prompt.contains("Line one Line two"));
        assert!(prompt.contains("Careful: edge case"));
        assert!(prompt.contains("Key decisions: none."));
    }

    #[test]
    fn handoff_summary_path_is_per_project() {
        let scratch = tempfile::tempdir().unwrap();
        let scratch = scratch.path();
        let a = handoff_summary_path(scratch, "proj-a", "alpha").unwrap();
        let b = handoff_summary_path(scratch, "proj-b", "alpha").unwrap();
        assert_ne!(a, b);
        assert_eq!(a, handoff_summary_path(scratch, "proj-a", "alpha").unwrap());
    }
}
