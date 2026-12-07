//! Claude <-> Codex transfers, free of any host.
//!
//! - [`registry`]: the in-flight registry and its trail.
//! - [`codex_env`]: the Codex executable, `PATH` and `CODEX_HOME` a transfer runs.
//! - [`app_server`]: the JSON-RPC client for `codex app-server`.
//! - [`import`]: the Claude -> Codex live import, its judgement and the ledger fallback.
//! - [`transcript`]: finding and previewing a worktree's Claude transcript.
//! - [`handoff`]: the Codex -> Claude summary handoff.
//! - [`persist`]: writing a worktree's provider state to the registry file.
//! - [`switch`]: the pure rules of a switch (no conversation carried over).
//! - [`seams`]: what a transfer needs from its host (paths, child env, the vetted
//!   executable, the Codex launcher, the pane).
//! - [`steps`]: the transfer as sync steps both hosts compose.
//! - [`flow`]: the whole transfer and switch composed from the steps, for a host
//!   that runs it on its own thread.
//!
//! Everything machine-specific (the user's home, Claude's projects dir, the scratch dir,
//! the registry file) is a parameter; the host resolves it.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use keitora_tasks::{CliKind, FieldIntent};

use self::codex_env::{CodexEnv, ExeSource};
use self::import::{codex_home_from, ImportResult};
use self::registry::TransferRegistry;
use self::transcript::truncate_chars;

pub mod app_server;
pub mod codex_env;
#[cfg(any(test, feature = "test-support"))]
pub mod fake_app_server;
pub mod flow;
pub mod handoff;
pub mod import;
pub mod persist;
pub mod registry;
pub mod seams;
pub mod steps;
pub mod switch;
pub mod transcript;

pub use self::app_server::SystemLauncher;
pub use self::seams::{
    ChildEnv, CodexLauncher, ContainFn, PaneControl, PaneError, RegistryWrite, TransferHome,
    VersionProbe, VettedExe,
};
pub use self::steps::{HANDOFF_SUBMIT_DELAY_MS, WRITER_RELEASE_POLL, WRITER_RELEASE_TIMEOUT};

/// The resume-store row a transfer leaves behind for a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeRecord {
    /// The worktree now resumes this Codex thread.
    Codex { thread_id: String },
    /// The stored session is cleared: no conversation is owed.
    Cleared,
}

/// The advisory progress event a transfer emits ([`TransferProgress`]).
pub const TRANSFER_PROGRESS: &str = "transfer://progress";

/// The event a changed persisted worktree state emits, so the frontend refetches.
pub const WORKTREES_CHANGED: &str = "worktrees://changed";

// ---------------------------------------------------------------------------
// Protocol constants (verbatim from codex-cli 0.149.0 + the reference plugin)
// ---------------------------------------------------------------------------

/// The completion notification method (`codex.mjs:51`
/// `EXTERNAL_AGENT_IMPORT_COMPLETED`). The `externalAgentConfig/import` request
/// response alone does NOT imply the import finished — the completion is signalled
/// out-of-band by this notification.
const EXTERNAL_AGENT_IMPORT_COMPLETED: &str = "externalAgentConfig/import/completed";

/// Progress notifications Codex may emit while an import runs.
const EXTERNAL_AGENT_IMPORT_PROGRESS: &str = "externalAgentConfig/import/progress";

/// One budget for the whole import: spawn + initialize + import + completion.
const IMPORT_DEADLINE: Duration = Duration::from_secs(150);

/// The receive slice: bounds how long a cancel takes to be noticed.
const POLL_SLICE: Duration = Duration::from_millis(250);

/// How long a normal teardown waits for app-server to exit on stdin EOF before
/// killing it.
const TEARDOWN_GRACE: Duration = Duration::from_secs(3);

/// How long to keep re-reading the import ledger for a late flush. Runs outside
/// the import deadline.
const LEDGER_WINDOW: Duration = Duration::from_secs(3);

/// Ledger re-read interval inside [`LEDGER_WINDOW`].
const LEDGER_POLL: Duration = Duration::from_millis(250);

/// Codex's import ledger, under the Codex home.
const LEDGER_FILE: &str = "external_agent_session_imports.json";

/// Stderr ring caps: at most this many lines, this many bytes in total, and this
/// many bytes per line.
const STDERR_RING_MAX_LINES: usize = 200;
const STDERR_RING_MAX_BYTES: usize = 16 * 1024;
const STDERR_LINE_MAX_BYTES: usize = 2 * 1024;

/// A bounded ceiling on the headless `codex exec resume` summary run so a wedged
/// child can't hang the blocking thread forever.
const SUMMARY_TIMEOUT: Duration = Duration::from_secs(180);

/// The exact `-32601` upgrade message (`codex.mjs:1072-1076`). `npm install -g`,
/// not the abbreviated `npm i -g`.
const UPGRADE_MSG: &str = "This Codex version does not support Claude session transfer. Update Codex with `npm install -g @openai/codex@latest`, then retry.";

/// The explicit summarize instruction for the Codex → Claude handoff.
const HANDOFF_PROMPT: &str = "Summarize this conversation for a handoff to a new session: goal, key decisions, next steps, open files, and any other notes.";

/// The `--output-schema` file contents for the Codex → Claude handoff. All five
/// fields required, `additionalProperties: false`.
const HANDOFF_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "goal": {"type": "string"},
    "key_decisions": {"type": "array", "items": {"type": "string"}},
    "next_steps": {"type": "array", "items": {"type": "string"}},
    "open_files": {"type": "array", "items": {"type": "string"}},
    "notes": {"type": "string"}
  },
  "required": ["goal", "key_decisions", "next_steps", "open_files", "notes"],
  "additionalProperties": false
}"#;

// ---------------------------------------------------------------------------
// IPC payloads
// ---------------------------------------------------------------------------

/// Confirm-preview payload shown before a Claude → Codex transfer. The
/// mtime-newest lookup is the weakest link; this lets the rail show the user which
/// JSONL was selected before the irreversible import fires.
#[derive(Debug, Clone, Serialize)]
pub struct ConfirmPreview {
    /// Full JSONL path (post-normalization, containment-guard-checked).
    pub path: String,
    /// Basename only, i.e. `<uuid>.jsonl`.
    pub filename: String,
    /// Last-modified time, RFC 3339 (the value used to pick "newest").
    pub mtime: String,
    /// The first real user line (`type=user`, not `isMeta`), truncated for display.
    pub first_user_line: String,
}

/// The Codex → Claude handoff summary shape (matches [`HANDOFF_SCHEMA`]). Written
/// to [`handoff_summary_path`] for [`inject_handoff_summary`] to inject as the
/// fresh session's opening prompt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandoffSummary {
    pub goal: String,
    #[serde(default)]
    pub key_decisions: Vec<String>,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub open_files: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

impl HandoffSummary {
    /// Fallback used when the headless `codex exec resume` summarize can't run (e.g.
    /// Codex usage limit or auth). The Codex→Claude switch still completes; this note
    /// is injected into the fresh Claude session so it's clear why no prior context
    /// carried over. `reason` is truncated — a raw `codex` failure can be very long.
    pub fn unavailable(reason: &str) -> Self {
        HandoffSummary {
            goal: "Handed off from a Codex session; continuing on Claude.".to_string(),
            key_decisions: Vec::new(),
            next_steps: Vec::new(),
            open_files: Vec::new(),
            notes: format!(
                "An automatic Codex handoff summary could not be generated ({}). No prior context was carried over.",
                truncate_chars(reason.trim(), 200)
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// Transfer outcome and progress contract
// ---------------------------------------------------------------------------
//
// Wire convention: internally tagged with `kind`, snake_case variant tags,
// camelCase field names. Serialize only; nothing comes back from the webview.

/// The structured result of a transfer. `Fresh` and `Imported` are returned only
/// after the worktree was persisted as Codex; `Cancelled` only before anything
/// was changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TransferOutcome {
    /// Claude → Codex: resume the imported thread.
    Imported { thread_id: String },
    /// Claude → Codex: the import failed; the worktree is Codex, start fresh.
    Fresh {
        reason: TransferFailure,
        reason_text: String,
    },
    /// Codex → Claude: the summary handoff is complete.
    Done,
    /// The user cancelled during the import; nothing changed, still Claude.
    Cancelled,
    /// A switch (not a transfer): the worktree now runs `to`, started fresh;
    /// the `from` conversation was not carried over.
    Switched { from: CliKind, to: CliKind },
}

/// Why a Claude → Codex import did not produce a thread. `message` and
/// `stderr_tail` are diagnostics only; user-facing copy is [`TransferFailure::user_copy`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TransferFailure {
    CodexNotFound {
        message: String,
        stderr_tail: String,
    },
    CodexTooOld {
        version: Option<String>,
        message: String,
        stderr_tail: String,
    },
    SessionNotDetected {
        message: String,
        stderr_tail: String,
    },
    Skipped {
        reason: SkipReason,
        message: String,
        stderr_tail: String,
    },
    Timeout {
        phase: TransferPhase,
        message: String,
        stderr_tail: String,
    },
    ProtocolError {
        message: String,
        stderr_tail: String,
    },
    Other {
        message: String,
        stderr_tail: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    NoOp,
    Deferred,
    ContinuedIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferPhase {
    Initialize,
    Import,
    Completion,
}

impl TransferFailure {
    /// The one place plain-language failure copy lives; it becomes
    /// `TransferOutcome::Fresh.reason_text`. One sentence, no trailing period (the
    /// frontend embeds it verbatim).
    pub fn user_copy(&self) -> String {
        match self {
            TransferFailure::CodexNotFound { .. } => "Codex could not be found",
            TransferFailure::CodexTooOld { .. } => {
                "This version of Codex cannot import Claude sessions"
            }
            TransferFailure::SessionNotDetected { .. } => {
                "Codex did not recognise the Claude session"
            }
            TransferFailure::Skipped { reason, .. } => match reason {
                SkipReason::NoOp => "Codex found nothing new to import",
                SkipReason::Deferred => {
                    "Codex postponed the import because the session is still in use"
                }
                SkipReason::ContinuedIn => {
                    "This Claude conversation was continued in another session"
                }
            },
            TransferFailure::Timeout { phase, .. } => match phase {
                TransferPhase::Initialize => "Codex did not start in time",
                TransferPhase::Import => "Codex did not accept the import in time",
                TransferPhase::Completion => "Codex did not finish the import in time",
            },
            TransferFailure::ProtocolError { .. } => "Codex returned an unexpected response",
            TransferFailure::Other { .. } => "The import did not complete",
        }
        .to_string()
    }

    /// Codex's own message and the captured stderr tail (diagnostics only).
    fn details(&self) -> (&str, &str) {
        match self {
            TransferFailure::CodexNotFound {
                message,
                stderr_tail,
            }
            | TransferFailure::CodexTooOld {
                message,
                stderr_tail,
                ..
            }
            | TransferFailure::SessionNotDetected {
                message,
                stderr_tail,
            }
            | TransferFailure::Skipped {
                message,
                stderr_tail,
                ..
            }
            | TransferFailure::Timeout {
                message,
                stderr_tail,
                ..
            }
            | TransferFailure::ProtocolError {
                message,
                stderr_tail,
            }
            | TransferFailure::Other {
                message,
                stderr_tail,
            } => (message, stderr_tail),
        }
    }
}

impl TransferPhase {
    fn as_str(self) -> &'static str {
        match self {
            TransferPhase::Initialize => "initialize",
            TransferPhase::Import => "import",
            TransferPhase::Completion => "completion",
        }
    }
}

/// Payload of the advisory `transfer://progress` event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub project: String,
    pub worktree: String,
    pub phase: ProgressPhase,
    /// Human-readable detail (e.g. Codex's progress text); `null` when none.
    pub message: Option<String>,
    /// Since the transfer began.
    pub elapsed_ms: u64,
    /// The overall import deadline.
    pub deadline_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressPhase {
    Preflight,
    StartingCodex,
    Initializing,
    Importing,
    AwaitingCompletion,
    ReadingLedger,
    Persisting,
    Cancelling,
}

/// A transfer preview reads a Claude transcript: refuse any other source.
pub fn preview_source_check(source: CliKind) -> Result<(), String> {
    if source != CliKind::Claude {
        return Err(format!(
            "a transfer preview needs a Claude session; this worktree runs {}",
            source.spec().title
        ));
    }
    Ok(())
}

/// The worktree's effective provider: its registry entry's `cli`, else the user
/// default, else Claude.
pub fn source_cli(
    user: &keitora_tasks::UserConfig,
    config: &keitora_tasks::ProjectConfig,
    worktree: &str,
) -> CliKind {
    let entry = config.worktree_entry(worktree);
    keitora_tasks::resolve_cli(entry.as_ref(), user)
}

/// Only (Claude -> Codex) and (Codex -> Claude) are transfer pairs.
/// Keep in sync with `TRANSFER_PAIRS` in src/lib/providers.ts.
pub fn is_transfer_pair(from: CliKind, to: CliKind) -> bool {
    matches!(
        (from, to),
        (CliKind::Claude, CliKind::Codex) | (CliKind::Codex, CliKind::Claude)
    )
}

/// Refuse a transfer between providers that are not a transfer pair; such a
/// change is a switch.
pub fn check_transfer_pair(from: CliKind, to: CliKind) -> Result<(), String> {
    if is_transfer_pair(from, to) {
        return Ok(());
    }
    Err(format!(
        "transfer isn't supported between {} and {}; use Switch",
        from.spec().title,
        to.spec().title
    ))
}

/// Resolve a project by its resolved `[project].name`. Never falls back to the
/// app's current project: a transfer acts on the project the user clicked.
pub fn resolve_project(
    user: &keitora_tasks::UserConfig,
    name: &str,
    roots: &keitora_tasks::PathRoots,
) -> Result<keitora_tasks::ProjectConfig, String> {
    user.project_config_by_name(name, roots)
        .ok_or_else(|| format!("project `{name}` not found"))
}

/// Whether a transfer result changed the persisted worktree state (so the
/// frontend must refetch). A cancel or an error changed nothing.
pub fn changes_worktrees(result: &Result<TransferOutcome, String>) -> bool {
    matches!(result, Ok(outcome) if *outcome != TransferOutcome::Cancelled)
}

/// The outcome a Claude → Codex import result becomes once it is persisted.
pub fn outcome_for(result: ImportResult) -> TransferOutcome {
    match result {
        ImportResult::Imported { thread_id } => TransferOutcome::Imported { thread_id },
        ImportResult::Failed(reason) => TransferOutcome::Fresh {
            reason_text: reason.user_copy(),
            reason,
        },
        ImportResult::Cancelled => TransferOutcome::Cancelled,
    }
}

/// The resume-store row matching a persist plan: a set thread is what the
/// worktree resumes, a cleared one leaves no usable stored session.
pub fn resume_record_for(plan: &PersistPlan) -> Option<ResumeRecord> {
    match &plan.codex_thread_id {
        FieldIntent::Set(thread_id) => Some(ResumeRecord::Codex {
            thread_id: thread_id.clone(),
        }),
        FieldIntent::Clear => Some(ResumeRecord::Cleared),
        FieldIntent::Keep => None,
    }
}

pub fn intent_label<T>(intent: &FieldIntent<T>) -> &'static str {
    match intent {
        FieldIntent::Keep => "keep",
        FieldIntent::Set(_) => "set",
        FieldIntent::Clear => "clear",
    }
}

/// The `classify` trail entry for the decided outcome: the failure's kind,
/// Codex's own message and the stderr tail, which the user-facing copy omits.
pub fn outcome_trail(result: &ImportResult) -> Value {
    match result {
        ImportResult::Imported { .. } => json!({ "outcome": "imported" }),
        ImportResult::Cancelled => json!({ "outcome": "cancelled" }),
        ImportResult::Failed(failure) => {
            let (message, stderr_tail) = failure.details();
            let kind = serde_json::to_value(failure)
                .ok()
                .and_then(|v| v.get("kind").cloned())
                .unwrap_or(Value::Null);
            json!({
                "outcome": if keeps_claude(failure) { "kept_claude" } else { "fresh" },
                "failure": kind,
                "message": message,
                "stderr_tail": stderr_tail,
            })
        }
    }
}

/// The `env` trail entry for the resolved Codex environment (paths are
/// home-scrubbed when the diagnostics are rendered).
pub fn env_trail(env: &CodexEnv) -> Value {
    json!({
        "exe": env.exe,
        "exe_source": match env.exe_source {
            ExeSource::Configured => "configured",
            ExeSource::Discovered => "discovered",
            ExeSource::BareName => "bare_name",
        },
        "version": env.version,
        "codex_home_source": codex_home_from(env.codex_home_source),
        "path_set": env.path.is_some(),
    })
}

/// Pure: the `transfer://progress` payload.
pub fn progress_payload(
    project: &str,
    worktree: &str,
    phase: ProgressPhase,
    message: Option<String>,
    elapsed_ms: u64,
) -> TransferProgress {
    TransferProgress {
        project: project.to_string(),
        worktree: worktree.to_string(),
        phase,
        message,
        elapsed_ms,
        deadline_ms: IMPORT_DEADLINE.as_millis() as u64,
    }
}

/// Whether the commit step honours a pending cancel.
pub enum CommitCancel {
    /// Claude → Codex: a cancel requested before the commit wins.
    Honour,
    /// Codex → Claude: cancel is never observed; persist always runs.
    Ignore,
}

pub enum Committed<T> {
    Cancelled,
    Done(Result<T, String>),
}

/// The commit step, run inside [`persist_under_gate`]: mark the transfer
/// committed (atomically with the cancel check) BEFORE persisting, and settle
/// the marker if persisting then fails so an error never leaves it set.
pub fn commit_then_persist<T>(
    registry: &TransferRegistry,
    project: &str,
    worktree: &str,
    cancel: CommitCancel,
    persist: impl FnOnce() -> Result<T, String>,
) -> Committed<T> {
    let committed = registry.mark_committed(project, worktree);
    if !committed && matches!(cancel, CommitCancel::Honour) {
        return Committed::Cancelled;
    }
    let r = persist();
    if r.is_err() {
        registry.settle(project, worktree);
    }
    Committed::Done(r)
}

/// What to persist for an import result: the worktree becomes Codex; the thread id
/// is set on success and cleared on failure; a cancel persists nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistPlan {
    pub cli: CliKind,
    pub codex_thread_id: FieldIntent<String>,
    pub claude_session_id: FieldIntent<String>,
}

/// Whether a failure leaves the worktree on Claude instead of switching it to a
/// fresh Codex: when Codex cannot be found, a fresh Codex could not start either.
fn keeps_claude(failure: &TransferFailure) -> bool {
    matches!(failure, TransferFailure::CodexNotFound { .. })
}

/// Pure. `claude_session_id` is the selected transcript's id, or `None` (then the
/// persisted one is kept). `Ok(None)` = cancelled; `Err` = nothing is persisted and
/// the worktree stays on Claude (the error is the user-facing reason).
pub fn persist_plan(
    result: &ImportResult,
    claude_session_id: Option<String>,
) -> Result<Option<PersistPlan>, String> {
    let codex_thread_id = match result {
        ImportResult::Imported { thread_id } => FieldIntent::Set(thread_id.clone()),
        ImportResult::Failed(failure) if keeps_claude(failure) => return Err(failure.user_copy()),
        ImportResult::Failed(_) => FieldIntent::Clear,
        ImportResult::Cancelled => return Ok(None),
    };
    Ok(Some(PersistPlan {
        cli: CliKind::Codex,
        codex_thread_id,
        claude_session_id: claude_session_id.map_or(FieldIntent::Keep, FieldIntent::Set),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::codex_env::CodexHomeSource;
    use crate::transfer::persist::persist_worktree_cli_at;
    use keitora_tasks::ProviderIds;
    use std::path::{Path, PathBuf};

    /// Exhaustive (no wildcard) so a new failure variant fails to compile here
    /// until its copy row is added below.
    fn expected_user_copy(f: &TransferFailure) -> &'static str {
        match f {
            TransferFailure::CodexNotFound { .. } => "Codex could not be found",
            TransferFailure::CodexTooOld { .. } => {
                "This version of Codex cannot import Claude sessions"
            }
            TransferFailure::SessionNotDetected { .. } => {
                "Codex did not recognise the Claude session"
            }
            TransferFailure::Skipped {
                reason: SkipReason::NoOp,
                ..
            } => "Codex found nothing new to import",
            TransferFailure::Skipped {
                reason: SkipReason::Deferred,
                ..
            } => "Codex postponed the import because the session is still in use",
            TransferFailure::Skipped {
                reason: SkipReason::ContinuedIn,
                ..
            } => "This Claude conversation was continued in another session",
            TransferFailure::Timeout {
                phase: TransferPhase::Initialize,
                ..
            } => "Codex did not start in time",
            TransferFailure::Timeout {
                phase: TransferPhase::Import,
                ..
            } => "Codex did not accept the import in time",
            TransferFailure::Timeout {
                phase: TransferPhase::Completion,
                ..
            } => "Codex did not finish the import in time",
            TransferFailure::ProtocolError { .. } => "Codex returned an unexpected response",
            TransferFailure::Other { .. } => "The import did not complete",
        }
    }

    #[test]
    fn transfer_failure_user_copy_is_exact_for_every_variant() {
        let m = || "m".to_string();
        let t = String::new;
        let all = vec![
            TransferFailure::CodexNotFound {
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::CodexTooOld {
                version: Some("0.1.0".into()),
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::SessionNotDetected {
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Skipped {
                reason: SkipReason::NoOp,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Skipped {
                reason: SkipReason::Deferred,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Skipped {
                reason: SkipReason::ContinuedIn,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Timeout {
                phase: TransferPhase::Initialize,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Timeout {
                phase: TransferPhase::Import,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Timeout {
                phase: TransferPhase::Completion,
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::ProtocolError {
                message: m(),
                stderr_tail: t(),
            },
            TransferFailure::Other {
                message: m(),
                stderr_tail: t(),
            },
        ];
        assert_eq!(all.len(), 11, "one row per copy-table entry");
        for f in &all {
            let copy = f.user_copy();
            assert_eq!(copy, expected_user_copy(f), "copy for {f:?}");
            assert!(
                !copy.ends_with('.'),
                "copy must not end with a period: {copy}"
            );
        }
        let distinct: std::collections::HashSet<String> =
            all.iter().map(TransferFailure::user_copy).collect();
        assert_eq!(distinct.len(), all.len(), "every row has its own copy");
    }

    #[test]
    fn transfer_outcome_wire_shape() {
        let v = |o: &TransferOutcome| serde_json::to_value(o).unwrap();
        assert_eq!(
            v(&TransferOutcome::Imported {
                thread_id: "t1".into()
            }),
            json!({"kind":"imported","threadId":"t1"})
        );
        assert_eq!(v(&TransferOutcome::Done), json!({"kind":"done"}));
        assert_eq!(v(&TransferOutcome::Cancelled), json!({"kind":"cancelled"}));
        assert_eq!(
            v(&TransferOutcome::Fresh {
                reason: TransferFailure::Skipped {
                    reason: SkipReason::ContinuedIn,
                    message: "m".into(),
                    stderr_tail: String::new(),
                },
                reason_text: "x".into(),
            }),
            json!({
                "kind":"fresh",
                "reason":{"kind":"skipped","reason":"continued_in","message":"m","stderrTail":""},
                "reasonText":"x"
            })
        );

        let too_old = serde_json::to_value(TransferFailure::CodexTooOld {
            version: None,
            message: "m".into(),
            stderr_tail: "e".into(),
        })
        .unwrap();
        assert_eq!(
            too_old,
            json!({"kind":"codex_too_old","version":null,"message":"m","stderrTail":"e"})
        );

        let timeout = serde_json::to_value(TransferFailure::Timeout {
            phase: TransferPhase::Completion,
            message: "m".into(),
            stderr_tail: String::new(),
        })
        .unwrap();
        assert_eq!(
            timeout,
            json!({"kind":"timeout","phase":"completion","message":"m","stderrTail":""})
        );

        let progress = serde_json::to_value(TransferProgress {
            project: "proj-a".into(),
            worktree: "alpha".into(),
            phase: ProgressPhase::AwaitingCompletion,
            message: None,
            elapsed_ms: 5,
            deadline_ms: 150_000,
        })
        .unwrap();
        assert_eq!(
            progress,
            json!({
                "project":"proj-a","worktree":"alpha","phase":"awaiting_completion",
                "message":null,"elapsedMs":5,"deadlineMs":150_000
            })
        );
    }

    #[test]
    fn is_transfer_pair_is_exactly_the_two_pairs() {
        for from in CliKind::ALL {
            for to in CliKind::ALL {
                let expected = matches!(
                    (from, to),
                    (CliKind::Claude, CliKind::Codex) | (CliKind::Codex, CliKind::Claude)
                );
                assert_eq!(is_transfer_pair(from, to), expected, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn check_transfer_pair_refuses_antigravity_source() {
        assert_eq!(
            check_transfer_pair(CliKind::Antigravity, CliKind::Codex),
            Err("transfer isn't supported between Antigravity and Codex; use Switch".to_string())
        );
        assert_eq!(
            check_transfer_pair(CliKind::Claude, CliKind::Antigravity),
            Err("transfer isn't supported between Claude and Antigravity; use Switch".to_string())
        );
        assert_eq!(check_transfer_pair(CliKind::Claude, CliKind::Codex), Ok(()));
        assert_eq!(check_transfer_pair(CliKind::Codex, CliKind::Claude), Ok(()));
    }

    #[test]
    fn preview_refuses_a_non_claude_source() {
        assert_eq!(preview_source_check(CliKind::Claude), Ok(()));
        assert_eq!(
            preview_source_check(CliKind::Antigravity),
            Err(
                "a transfer preview needs a Claude session; this worktree runs Antigravity"
                    .to_string()
            )
        );
        assert_eq!(
            preview_source_check(CliKind::Codex),
            Err("a transfer preview needs a Claude session; this worktree runs Codex".to_string())
        );
    }

    #[test]
    fn persist_plan_maps_each_import_result() {
        let imported = ImportResult::Imported {
            thread_id: "thread-a".into(),
        };
        assert_eq!(
            persist_plan(&imported, Some("sess-1".into())),
            Ok(Some(PersistPlan {
                cli: CliKind::Codex,
                codex_thread_id: FieldIntent::Set("thread-a".into()),
                claude_session_id: FieldIntent::Set("sess-1".into()),
            }))
        );
        let failed = ImportResult::Failed(TransferFailure::Other {
            message: "m".into(),
            stderr_tail: String::new(),
        });
        assert_eq!(
            persist_plan(&failed, None),
            Ok(Some(PersistPlan {
                cli: CliKind::Codex,
                codex_thread_id: FieldIntent::Clear,
                claude_session_id: FieldIntent::Keep,
            }))
        );
        assert_eq!(
            persist_plan(&ImportResult::Cancelled, Some("sess-1".into())),
            Ok(None)
        );
    }

    #[test]
    fn persist_plan_codex_not_found_keeps_claude() {
        let not_found = TransferFailure::CodexNotFound {
            message: "codex could not be started".into(),
            stderr_tail: String::new(),
        };
        assert_eq!(
            persist_plan(
                &ImportResult::Failed(not_found.clone()),
                Some("sess-1".into())
            ),
            Err(not_found.user_copy()),
            "no cli=codex is persisted"
        );
        assert_eq!(
            outcome_trail(&ImportResult::Failed(not_found))["outcome"],
            json!("kept_claude")
        );
        // Every other failure still switches to a fresh Codex.
        for failure in [
            TransferFailure::SessionNotDetected {
                message: String::new(),
                stderr_tail: String::new(),
            },
            TransferFailure::ProtocolError {
                message: String::new(),
                stderr_tail: String::new(),
            },
            TransferFailure::CodexTooOld {
                version: None,
                message: String::new(),
                stderr_tail: String::new(),
            },
        ] {
            let plan = persist_plan(&ImportResult::Failed(failure.clone()), None);
            assert!(
                matches!(&plan, Ok(Some(p)) if p.cli == CliKind::Codex && p.codex_thread_id == FieldIntent::Clear),
                "{failure:?} -> {plan:?}"
            );
        }
    }

    // --- Project scoping, gate placement and the commit step ------------------

    /// A registry with `proj-a` (active) and `proj-b` under registry keys that
    /// differ from their resolved names (the dir basenames).
    pub(super) fn two_projects(root: &Path) -> keitora_tasks::UserConfig {
        let a = root.join("proj-a");
        let b = root.join("proj-b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut user = keitora_tasks::UserConfig::default();
        user.register("key-one", a);
        user.register("key-two", b);
        user.set_active("key-one");
        user
    }

    #[test]
    fn resolve_project_finds_non_active_project() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let user = two_projects(tmp.path());
        let config = resolve_project(&user, "proj-b", &roots).unwrap();
        assert_eq!(config.project.name, "proj-b");
        assert!(config.root.ends_with("proj-b"));
    }

    #[test]
    fn resolve_project_unknown_errors_without_fallback() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let user = two_projects(tmp.path());
        assert_eq!(
            resolve_project(&user, "nope", &roots).map(|c| c.project.name),
            Err("project `nope` not found".to_string())
        );
        // Registry keys are not names.
        assert!(resolve_project(&user, "key-two", &roots).is_err());
    }

    /// The production half of a source file: everything before its test module.
    fn production_half(source: &str) -> Option<&str> {
        [
            "#[cfg(test)]\nmod tests",
            "#[cfg(test)]\r\nmod tests",
            "#[cfg(test)]\npub(crate) mod tests",
            "#[cfg(test)]\r\npub(crate) mod tests",
        ]
        .iter()
        .filter_map(|marker| source.find(marker))
        .min()
        .map(|at| &source[..at])
    }

    #[test]
    fn transfer_code_never_resolves_the_active_project() {
        // Every file of this module, so a new one is scanned too.
        let files = [
            ("app_server.rs", include_str!("app_server.rs")),
            ("codex_env.rs", include_str!("codex_env.rs")),
            ("fake_app_server.rs", include_str!("fake_app_server.rs")),
            ("flow.rs", include_str!("flow.rs")),
            ("handoff.rs", include_str!("handoff.rs")),
            ("import.rs", include_str!("import.rs")),
            ("mod.rs", include_str!("mod.rs")),
            ("persist.rs", include_str!("persist.rs")),
            ("registry.rs", include_str!("registry.rs")),
            ("seams.rs", include_str!("seams.rs")),
            ("steps.rs", include_str!("steps.rs")),
            ("switch.rs", include_str!("switch.rs")),
            ("transcript.rs", include_str!("transcript.rs")),
        ];
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/transfer");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".rs"))
            .collect();
        on_disk.sort();
        let listed: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
        assert_eq!(on_disk, listed, "every transfer file is scanned");

        // The active project and the machine's homes, config and temp dirs are
        // the host's to resolve; core takes them as parameters.
        let forbidden = [
            concat!("resolve", "_active"),
            concat!("dirs", "::"),
            concat!("temp", "_dir("),
            concat!("env", "::var"),
            concat!("user", "_config_path"),
            concat!("global", "()"),
        ];
        for (name, source) in files {
            // The test double has no test module of its own.
            let production = match production_half(source) {
                Some(p) => p,
                None if name == "fake_app_server.rs" => source,
                None => panic!("{name}: test module marker not found"),
            };
            // Comments may name what the code must not call.
            let code: Vec<&str> = production
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect();
            let code = code.join("\n");
            for word in forbidden {
                assert!(!code.contains(word), "{name} contains `{word}`");
            }
        }
    }

    #[test]
    fn commit_then_persist_cancelled_does_not_persist() {
        let r = TransferRegistry::new();
        {
            let _guard = r.begin("proj-a", "alpha").unwrap();
            assert!(r.request_cancel("proj-a", "alpha"));
            let mut ran = false;
            let out = commit_then_persist(&r, "proj-a", "alpha", CommitCancel::Honour, || {
                ran = true;
                Ok(())
            });
            assert!(matches!(out, Committed::Cancelled));
            assert!(!ran, "persist never runs after a cancel");
        }
        assert!(
            !r.is_transferring("proj-a", "alpha"),
            "guard drop released it"
        );
    }

    #[test]
    fn commit_then_persist_failure_settles_the_marker() {
        let r = TransferRegistry::new();
        {
            let _guard = r.begin("proj-a", "alpha").unwrap();
            let out: Committed<()> =
                commit_then_persist(&r, "proj-a", "alpha", CommitCancel::Honour, || {
                    Err("disk full".to_string())
                });
            assert!(matches!(out, Committed::Done(Err(ref e)) if e == "disk full"));
            assert!(!r.is_transferring("proj-a", "alpha"));
        }
        assert!(!r.is_transferring("proj-a", "alpha"));
        assert!(r.begin("proj-a", "alpha").is_ok());
    }

    #[test]
    fn commit_then_persist_success_keeps_the_marker_until_settle() {
        let r = TransferRegistry::new();
        {
            let _guard = r.begin("proj-a", "alpha").unwrap();
            let out = commit_then_persist(&r, "proj-a", "alpha", CommitCancel::Honour, || Ok(7));
            assert!(matches!(out, Committed::Done(Ok(7))));
        }
        assert!(r.is_transferring("proj-a", "alpha"), "held until settled");
        assert!(
            !r.request_cancel("proj-a", "alpha"),
            "cancel is a no-op now"
        );
        r.settle("proj-a", "alpha");
        assert!(!r.is_transferring("proj-a", "alpha"));
    }

    #[test]
    fn commit_then_persist_ignore_runs_persist_even_if_cancelled() {
        let r = TransferRegistry::new();
        let _guard = r.begin("proj-a", "alpha").unwrap();
        assert!(r.request_cancel("proj-a", "alpha"));
        let mut ran = false;
        let out = commit_then_persist(&r, "proj-a", "alpha", CommitCancel::Ignore, || {
            ran = true;
            Ok(())
        });
        assert!(matches!(out, Committed::Done(Ok(()))));
        assert!(ran);
    }

    // --- Outcome construction ---------------------------------------------------

    #[test]
    fn outcome_for_maps_each_import_result() {
        assert_eq!(
            outcome_for(ImportResult::Imported {
                thread_id: "thread-a".into()
            }),
            TransferOutcome::Imported {
                thread_id: "thread-a".into()
            }
        );
        let failure = TransferFailure::Skipped {
            reason: SkipReason::ContinuedIn,
            message: "m".into(),
            stderr_tail: String::new(),
        };
        assert_eq!(
            outcome_for(ImportResult::Failed(failure.clone())),
            TransferOutcome::Fresh {
                reason_text: failure.user_copy(),
                reason: failure,
            }
        );
        assert_eq!(
            outcome_for(ImportResult::Cancelled),
            TransferOutcome::Cancelled
        );
    }

    #[test]
    fn changes_worktrees_for_every_persisted_outcome_only() {
        let fresh = TransferOutcome::Fresh {
            reason: TransferFailure::Other {
                message: String::new(),
                stderr_tail: String::new(),
            },
            reason_text: "x".into(),
        };
        assert!(changes_worktrees(&Ok(TransferOutcome::Imported {
            thread_id: "thread-a".into()
        })));
        assert!(changes_worktrees(&Ok(fresh)));
        assert!(changes_worktrees(&Ok(TransferOutcome::Done)));
        assert!(changes_worktrees(&Ok(TransferOutcome::Switched {
            from: CliKind::Claude,
            to: CliKind::Antigravity,
        })));
        assert!(!changes_worktrees(&Ok(TransferOutcome::Cancelled)));
        assert!(!changes_worktrees(&Err("nope".into())));
    }

    #[test]
    fn resume_record_follows_the_thread_intent() {
        let imported = persist_plan(
            &ImportResult::Imported {
                thread_id: "thread-a".into(),
            },
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            resume_record_for(&imported),
            Some(ResumeRecord::Codex {
                thread_id: "thread-a".into()
            })
        );
        let failed = persist_plan(
            &ImportResult::Failed(TransferFailure::Other {
                message: String::new(),
                stderr_tail: String::new(),
            }),
            Some("sess-1".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(resume_record_for(&failed), Some(ResumeRecord::Cleared));
        let keep = PersistPlan {
            cli: CliKind::Codex,
            codex_thread_id: FieldIntent::Keep,
            claude_session_id: FieldIntent::Keep,
        };
        assert_eq!(resume_record_for(&keep), None);
    }

    #[test]
    fn outcome_trail_carries_the_failure_details() {
        let failed = ImportResult::Failed(TransferFailure::Timeout {
            phase: TransferPhase::Completion,
            message: "no completion".into(),
            stderr_tail: "last words".into(),
        });
        assert_eq!(
            outcome_trail(&failed),
            json!({
                "outcome": "fresh",
                "failure": "timeout",
                "message": "no completion",
                "stderr_tail": "last words",
            })
        );
        assert_eq!(
            outcome_trail(&ImportResult::Imported {
                thread_id: "thread-a".into()
            }),
            json!({ "outcome": "imported" })
        );
        assert_eq!(
            outcome_trail(&ImportResult::Cancelled),
            json!({ "outcome": "cancelled" })
        );
    }

    #[test]
    fn progress_payload_counts_from_begin_against_the_import_deadline() {
        let p = progress_payload("proj-a", "alpha", ProgressPhase::Persisting, None, 1234);
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({
                "project": "proj-a",
                "worktree": "alpha",
                "phase": "persisting",
                "message": null,
                "elapsedMs": 1234,
                "deadlineMs": 150_000,
            })
        );
    }

    #[test]
    fn env_trail_records_sources_not_secrets() {
        let env = CodexEnv {
            exe: "/home/u/.local/bin/codex".into(),
            exe_source: ExeSource::Discovered,
            path: Some("/home/u/.local/bin:/usr/bin".into()),
            codex_home: PathBuf::from("/home/u/.codex"),
            codex_home_source: CodexHomeSource::Default,
            version: Some("0.166.0".into()),
        };
        assert_eq!(
            env_trail(&env),
            json!({
                "exe": "/home/u/.local/bin/codex",
                "exe_source": "discovered",
                "version": "0.166.0",
                "codex_home_source": "default",
                "path_set": true,
            })
        );
    }

    pub(super) fn registry_in(dir: &Path) -> PathBuf {
        dir.join("config").join("keitora").join("keitora.toml")
    }

    #[test]
    fn source_cli_follows_entry_then_default() {
        let roots = keitora_tasks::TempRoots::new();
        let _env = keitora_tasks::test_env::EnvOverride::isolated();
        let tmp = tempfile::tempdir().unwrap();
        let reg = registry_in(tmp.path());
        two_projects(tmp.path()).save_to(&reg).unwrap();

        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        // No entry, no default: Claude.
        assert_eq!(source_cli(&user, &config_b, "alpha"), CliKind::Claude);
        // No entry: the user default.
        let mut with_default = user.clone();
        with_default.default_cli = Some(CliKind::Codex);
        assert_eq!(
            source_cli(&with_default, &config_b, "alpha"),
            CliKind::Codex
        );
        // The entry's `cli` wins over the default.
        persist_worktree_cli_at(
            &reg,
            &config_b,
            "alpha",
            CliKind::Antigravity,
            ProviderIds::keep(),
        )
        .unwrap();
        let user = keitora_tasks::UserConfig::load_from(&reg).unwrap();
        let config_b = resolve_project(&user, "proj-b", &roots).unwrap();
        let mut with_default = user.clone();
        with_default.default_cli = Some(CliKind::Codex);
        assert_eq!(
            source_cli(&with_default, &config_b, "alpha"),
            CliKind::Antigravity
        );
    }
}
