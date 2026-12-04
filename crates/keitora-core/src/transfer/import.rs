//! Claude -> Codex: the blocking live import over `codex app-server`, the completion
//! judgement and the path-only ledger fallback.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::app_server::{AppServer, ReqErr};
use super::codex_env::{CodexEnv, CodexHomeSource};
use super::registry::TrailStage;
use super::{
    ProgressPhase, SkipReason, TransferFailure, TransferPhase, EXTERNAL_AGENT_IMPORT_COMPLETED,
    EXTERNAL_AGENT_IMPORT_PROGRESS, IMPORT_DEADLINE, LEDGER_FILE, LEDGER_POLL, LEDGER_WINDOW,
    UPGRADE_MSG,
};

// ---------------------------------------------------------------------------
// Claude → Codex: the blocking import core
// ---------------------------------------------------------------------------

/// What the blocking import produced. The transfer command turns it into a
/// [`PersistPlan`] and a [`TransferOutcome`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportResult {
    Imported { thread_id: String },
    Failed(TransferFailure),
    Cancelled,
}

/// Progress emitter for the blocking import (`transfer://progress` in production).
pub type ProgressFn<'a> = dyn Fn(ProgressPhase, Option<String>) + Send + Sync + 'a;

/// Trail emitter for the blocking import (log line plus registry trail).
pub type TrailFn<'a> = dyn Fn(TrailStage, Value) + Send + Sync + 'a;

/// Everything [`import_over`] needs besides the server.
struct ImportCtx<'a> {
    cwd: &'a str,
    jsonl: &'a Path,
    /// Resolved before spawn; its `codex_home` is the ledger home unless
    /// `initialize` reports another one, and its `version` goes into `CodexTooOld`.
    env: &'a CodexEnv,
    ledger_window: Duration,
    ledger_poll: Duration,
    progress: &'a ProgressFn<'a>,
    /// Stages `Import` and `Classify` only.
    trail: &'a TrailFn<'a>,
}

/// [`import_over_contained`] without containment.
#[cfg(test)]
fn import_over<W: Write>(server: &mut AppServer<W>, ctx: &ImportCtx) -> ImportResult {
    import_over_contained(server, ctx, &|_| Ok(()))
}

/// Handshake, one import request, the completion wait, judgement and the ledger
/// fallback. Pure protocol logic over any [`AppServer`], so the in-process fake
/// drives it. Does not spawn and does not preflight; never reads the live JSONL's
/// content, so the file growing during the import cannot change the result.
///
/// Right after the handshake, the Codex home the ledger will be read from (the one
/// `initialize` reported, else the resolved one) is checked with `contain`; a
/// refusal aborts the server before any ledger read.
///
/// Every cancel and every timeout calls [`AppServer::abort`] before returning, so
/// the drop that follows kills immediately; only a normal finish or failure leaves
/// the server for the graceful teardown.
fn import_over_contained<W: Write>(
    server: &mut AppServer<W>,
    ctx: &ImportCtx,
    contain: &dyn Fn(&Path) -> Result<(), String>,
) -> ImportResult {
    let progress = ctx.progress;
    let trail = ctx.trail;

    progress(ProgressPhase::Initializing, None);
    let info = match server.handshake() {
        Ok(info) => info,
        Err(e) => return fail_with(server, ctx, e, TransferPhase::Initialize),
    };
    // The `initialize` home only redirects the ledger lookup; the child keeps the
    // environment it was spawned with.
    let ledger_env = ctx
        .env
        .clone()
        .with_initialize_home(info.codex_home.as_deref().and_then(Path::to_str));
    if let Err(message) = contain(&ledger_env.codex_home) {
        server.abort();
        return ImportResult::Failed(TransferFailure::ProtocolError {
            message,
            stderr_tail: String::new(),
        });
    }
    trail(
        TrailStage::Import,
        json!({
            "user_agent_present": info.user_agent.is_some(),
            "codex_home_from": codex_home_from(ledger_env.codex_home_source),
        }),
    );

    // The session path is the raw lookup path — Codex canonicalizes it on its own
    // end (as it also does when writing `source_path` to the ledger).
    let source_path = ctx.jsonl.to_string_lossy().into_owned();
    // What the ledger already says about this transcript, before the request: a
    // record from an earlier import must not pass for this import's answer.
    let ledger_paths = ledger_source_paths(ctx.jsonl);
    let ledger_before = ledger_snapshot(&ledger_env.codex_home, &ledger_paths);
    let payload = match serde_json::to_value(migration_payload(&source_path, ctx.cwd)) {
        Ok(v) => v,
        Err(e) => {
            return ImportResult::Failed(TransferFailure::ProtocolError {
                message: format!("encode the import request: {e}"),
                stderr_tail: String::new(),
            })
        }
    };

    progress(ProgressPhase::Importing, None);
    let response = match server.request("externalAgentConfig/import", payload) {
        Ok(v) => v,
        Err(e) => return fail_with(server, ctx, e, TransferPhase::Import),
    };
    let import_id = response
        .get("importId")
        .and_then(Value::as_str)
        .map(str::to_string);
    trail(
        TrailStage::Import,
        json!({
            "import_id_present": import_id.is_some(),
            "response_keys": sorted_keys(&response),
        }),
    );

    // The response alone does not mean the import finished: await the completion
    // for our import (any completion when the server gave no id).
    progress(ProgressPhase::AwaitingCompletion, None);
    let completed = server.wait_notification(
        EXTERNAL_AGENT_IMPORT_COMPLETED,
        |p| match &import_id {
            None => true,
            Some(id) => p
                .get("importId")
                .and_then(Value::as_str)
                .is_none_or(|x| x == id),
        },
        |m, p| {
            if m == EXTERNAL_AGENT_IMPORT_PROGRESS {
                progress(
                    ProgressPhase::AwaitingCompletion,
                    p.get("message").and_then(Value::as_str).map(str::to_string),
                );
            }
        },
    );
    let params = match completed {
        Ok(v) => v,
        Err(e) => return fail_with(server, ctx, e, TransferPhase::Completion),
    };
    let item = select_item(&params);
    let count = |key: &str| {
        item.and_then(|i| i.get(key))
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    trail(
        TrailStage::Import,
        json!({
            "completion_keys": sorted_keys(&params),
            "successes": count("successes"),
            "failures": count("failures"),
        }),
    );

    let mut verdict = judge_completion(&params);
    // A server that gives no import id predates structured results: only a
    // recognised failure is trusted, anything else goes to the ledger.
    if import_id.is_none()
        && matches!(
            verdict,
            CompletionVerdict::Failed {
                kind: FailureKind::Other,
                ..
            }
        )
    {
        verdict = CompletionVerdict::LedgerFallback { noop: false };
    }
    trail(
        TrailStage::Classify,
        json!({
            "verdict": verdict.label(),
            "noop": matches!(verdict, CompletionVerdict::LedgerFallback { noop: true }),
        }),
    );

    match verdict {
        CompletionVerdict::Thread(thread_id) => ImportResult::Imported { thread_id },
        CompletionVerdict::Failed { kind, message } => {
            ImportResult::Failed(kind.into_failure(message, server.stderr_tail()))
        }
        CompletionVerdict::LedgerFallback { noop } => {
            progress(ProgressPhase::ReadingLedger, None);
            let cancel = server.cancel.clone();
            // Only a no-op verdict ("already imported") may answer with a record
            // that predates this import.
            match ledger_lookup(
                &ledger_env.codex_home,
                &ledger_paths,
                &ledger_before,
                noop,
                ctx.ledger_window,
                ctx.ledger_poll,
                &cancel,
            ) {
                LedgerOutcome::Found(thread_id) => ImportResult::Imported { thread_id },
                LedgerOutcome::Cancelled => {
                    progress(ProgressPhase::Cancelling, None);
                    server.abort();
                    ImportResult::Cancelled
                }
                LedgerOutcome::NotFound => {
                    let stderr_tail = server.stderr_tail();
                    ImportResult::Failed(if noop {
                        TransferFailure::Skipped {
                            reason: SkipReason::NoOp,
                            message: "Codex found nothing new to import and recorded no thread"
                                .to_string(),
                            stderr_tail,
                        }
                    } else {
                        TransferFailure::Other {
                            message: "Codex completed the import without recording a thread"
                                .to_string(),
                            stderr_tail,
                        }
                    })
                }
            }
        }
    }
}

/// Map a transport error in `phase` to the result, picking the stderr tail the
/// failure carries and aborting the server on cancel and timeout.
fn fail_with<W: Write>(
    server: &mut AppServer<W>,
    ctx: &ImportCtx,
    err: ReqErr,
    phase: TransferPhase,
) -> ImportResult {
    let stderr_tail = match err {
        // The process is gone or going: give its last words a moment to land.
        ReqErr::Closed | ReqErr::Transport(_) => server.stderr_tail_settled(),
        _ => server.stderr_tail(),
    };
    match err {
        ReqErr::Cancelled => {
            (ctx.progress)(ProgressPhase::Cancelling, None);
            server.abort();
        }
        ReqErr::TimedOut => server.abort(),
        _ => {}
    }
    result_from_req_err(err, phase, ctx.env.version.as_deref(), stderr_tail)
}

/// Stderr wording that means the shell could not find `codex` at all.
const NOT_FOUND_MARKERS: [&str; 4] = [
    "is not recognized as an internal or external command",
    "command not found",
    "no such file or directory",
    "cannot find the file",
];

fn looks_like_codex_not_found(stderr_tail: &str) -> bool {
    let tail = stderr_tail.to_lowercase();
    NOT_FOUND_MARKERS.iter().any(|m| tail.contains(m))
}

/// Pure mapping of a transport error to the import result. `-32601` on the import
/// method means this Codex cannot import at all, so the ledger is never consulted
/// (a record there could only be a stale earlier snapshot).
fn result_from_req_err(
    err: ReqErr,
    phase: TransferPhase,
    version: Option<&str>,
    stderr_tail: String,
) -> ImportResult {
    let not_started = |stderr_tail: String| TransferFailure::CodexNotFound {
        message: "codex could not be started".to_string(),
        stderr_tail,
    };
    let failure = match err {
        ReqErr::Cancelled => return ImportResult::Cancelled,
        ReqErr::TimedOut => TransferFailure::Timeout {
            phase,
            message: format!(
                "timed out in {} after {}s",
                phase.as_str(),
                IMPORT_DEADLINE.as_secs()
            ),
            stderr_tail,
        },
        ReqErr::Rpc { code: -32601, .. } if phase == TransferPhase::Import => {
            TransferFailure::CodexTooOld {
                version: version.map(str::to_string),
                message: UPGRADE_MSG.to_string(),
                stderr_tail,
            }
        }
        err @ ReqErr::Rpc { .. } => TransferFailure::ProtocolError {
            message: err.to_string(),
            stderr_tail,
        },
        // A write into a child that already died (Windows: `cmd.exe` exits as soon
        // as it fails to find `codex`) is the same story as an early stdout EOF.
        ReqErr::Transport(_) if looks_like_codex_not_found(&stderr_tail) => {
            not_started(stderr_tail)
        }
        ReqErr::Transport(message) => TransferFailure::ProtocolError {
            message,
            stderr_tail,
        },
        ReqErr::Closed if looks_like_codex_not_found(&stderr_tail) => not_started(stderr_tail),
        ReqErr::Closed => TransferFailure::ProtocolError {
            message: format!("codex app-server exited during {}", phase.as_str()),
            stderr_tail,
        },
    };
    ImportResult::Failed(failure)
}

/// The `codex_home_from` trail value.
pub(crate) fn codex_home_from(source: CodexHomeSource) -> &'static str {
    match source {
        CodexHomeSource::Initialize => "initialize",
        CodexHomeSource::EnvVar => "env_var",
        CodexHomeSource::Default => "default",
    }
}

/// Sorted key names of a JSON object (empty for anything else). The trail records
/// only key names, never values that could contain transcript text.
fn sorted_keys(v: &Value) -> Vec<String> {
    let mut keys: Vec<String> = v
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

// ---------------------------------------------------------------------------
// Completion judgement
// ---------------------------------------------------------------------------

/// What a completion notification says about the import.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CompletionVerdict {
    Thread(String),
    /// A classified failure; never consults the ledger.
    Failed {
        kind: FailureKind,
        message: String,
    },
    /// No answer in the notification: look the thread up by path in the ledger.
    LedgerFallback {
        noop: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    SessionNotDetected,
    ContinuedIn,
    Deferred,
    Other,
}

impl FailureKind {
    fn as_str(self) -> &'static str {
        match self {
            FailureKind::SessionNotDetected => "session_not_detected",
            FailureKind::ContinuedIn => "continued_in",
            FailureKind::Deferred => "deferred",
            FailureKind::Other => "other",
        }
    }

    fn into_failure(self, message: String, stderr_tail: String) -> TransferFailure {
        match self {
            FailureKind::SessionNotDetected => TransferFailure::SessionNotDetected {
                message,
                stderr_tail,
            },
            FailureKind::ContinuedIn => TransferFailure::Skipped {
                reason: SkipReason::ContinuedIn,
                message,
                stderr_tail,
            },
            FailureKind::Deferred => TransferFailure::Skipped {
                reason: SkipReason::Deferred,
                message,
                stderr_tail,
            },
            FailureKind::Other => TransferFailure::Other {
                message,
                stderr_tail,
            },
        }
    }
}

impl CompletionVerdict {
    /// The `verdict` trail value.
    fn label(&self) -> String {
        match self {
            CompletionVerdict::Thread(_) => "thread".to_string(),
            CompletionVerdict::Failed { kind, .. } => format!("failed:{}", kind.as_str()),
            CompletionVerdict::LedgerFallback { .. } => "ledger_fallback".to_string(),
        }
    }
}

// Marker words, each matched as a substring of a normalized string. The deferred
// and no-op lists are guesses at upstream wording; a miss degrades to `Other` or
// to the ledger fallback, never to a wrong thread.
const SESSION_NOT_DETECTED: &[&str] = &["session_not_detected"];
const CONTINUED_IN: &[&str] = &["continued_in"];
const DEFERRED: &[&str] = &["deferred", "diverged", "thread_open", "thread_is_open"];
const NOOP: &[&str] = &["no_op", "noop", "unchanged", "already_imported"];

/// camelCase → snake (an `_` between a lowercase letter and a following uppercase
/// one), lowercased, every non-alphanumeric character → `_`. So `continued-in`,
/// `continuedIn` and `CONTINUED_IN` all become `continued_in`.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut prev_lower = false;
    for c in s.chars() {
        if prev_lower && c.is_uppercase() {
            out.push('_');
        }
        prev_lower = c.is_lowercase();
        for l in c.to_lowercase() {
            out.push(if l.is_alphanumeric() { l } else { '_' });
        }
    }
    out
}

fn contains_any(hay: &str, markers: &[&str]) -> bool {
    markers.iter().any(|m| hay.contains(m))
}

/// The `itemTypeResults` entry for sessions; else the only entry; else none.
fn select_item(params: &Value) -> Option<&Value> {
    let items = params.get("itemTypeResults")?.as_array()?;
    items
        .iter()
        .find(|i| i.get("itemType").and_then(Value::as_str) == Some("SESSIONS"))
        .or_else(|| {
            if items.len() == 1 {
                items.first()
            } else {
                None
            }
        })
}

/// Judge a completion notification's params. Pure; every field is optional.
fn judge_completion(params: &Value) -> CompletionVerdict {
    let Some(item) = select_item(params) else {
        return CompletionVerdict::LedgerFallback { noop: false };
    };
    let target = item
        .get("successes")
        .and_then(Value::as_array)
        .and_then(|s| {
            s.iter().rev().find_map(|e| {
                e.get("target")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty())
            })
        });
    if let Some(target) = target {
        return CompletionVerdict::Thread(target.to_string());
    }
    let failures = item
        .get("failures")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !failures.is_empty() {
        return judge_failures(failures);
    }
    let blob = normalize(&item.to_string());
    let generic = |kind| CompletionVerdict::Failed {
        kind,
        message: "import failed".to_string(),
    };
    if contains_any(&blob, CONTINUED_IN) {
        generic(FailureKind::ContinuedIn)
    } else if contains_any(&blob, DEFERRED) {
        generic(FailureKind::Deferred)
    } else {
        CompletionVerdict::LedgerFallback {
            noop: contains_any(&blob, NOOP),
        }
    }
}

/// Classify a non-empty `failures[]`: the structured fields first, then the
/// messages, each by kind priority over all failures.
fn judge_failures(failures: &[Value]) -> CompletionVerdict {
    const KINDS: [(&[&str], FailureKind); 3] = [
        (SESSION_NOT_DETECTED, FailureKind::SessionNotDetected),
        (CONTINUED_IN, FailureKind::ContinuedIn),
        (DEFERRED, FailureKind::Deferred),
    ];
    fn field<'v>(f: &'v Value, key: &str) -> &'v str {
        f.get(key).and_then(Value::as_str).unwrap_or("")
    }
    let structured: Vec<String> = failures
        .iter()
        .map(|f| {
            normalize(&format!(
                "{} {} {}",
                field(f, "failureStage"),
                field(f, "errorType"),
                field(f, "subErrorType")
            ))
        })
        .collect();
    let messages: Vec<String> = failures
        .iter()
        .map(|f| normalize(field(f, "message")))
        .collect();
    let pick = |texts: &[String]| {
        KINDS.iter().find_map(|(markers, kind)| {
            texts
                .iter()
                .position(|t| contains_any(t, markers))
                .map(|i| (*kind, i))
        })
    };
    let (kind, idx) = pick(&structured)
        .or_else(|| pick(&messages))
        .unwrap_or((FailureKind::Other, 0));
    let f = &failures[idx];
    let (stage, error_type) = (field(f, "failureStage"), field(f, "errorType"));
    let message = if !field(f, "message").is_empty() {
        field(f, "message").to_string()
    } else if !stage.is_empty() || !error_type.is_empty() {
        format!("{stage}/{error_type}")
    } else {
        "import failed".to_string()
    };
    CompletionVerdict::Failed { kind, message }
}

// ---------------------------------------------------------------------------
// Spawn, teardown hand-off and persistence plan
// ---------------------------------------------------------------------------

/// Preflight, spawn, then [`import_over`]. Tears the server down inline when it
/// was aborted (cancel, timeout), otherwise on a detached thread after the result
/// is ready, so a graceful teardown never delays the outcome. Blocking; runs
/// inside `spawn_blocking`.
///
/// `home` is the user's home (Codex only imports transcripts under
/// `<home>/.claude/projects`); `client_version` is the host's version, sent in the
/// handshake.
#[allow(clippy::too_many_arguments)]
pub fn run_claude_import(
    env: &CodexEnv,
    cwd: &str,
    jsonl: &Path,
    home: Option<PathBuf>,
    client_version: &'static str,
    cancel: Arc<AtomicBool>,
    progress: &ProgressFn<'_>,
    trail: &TrailFn<'_>,
) -> ImportResult {
    let deadline = Instant::now() + IMPORT_DEADLINE;
    run_claude_import_with(
        env,
        cwd,
        jsonl,
        cancel,
        progress,
        trail,
        ImportKnobs {
            home,
            deadline,
            ledger_window: LEDGER_WINDOW,
            ledger_poll: LEDGER_POLL,
            client_version,
        },
    )
}

/// The machine- and time-dependent inputs of [`run_claude_import`], separate so
/// tests pass a temp home and short windows.
pub(crate) struct ImportKnobs {
    pub(crate) home: Option<PathBuf>,
    pub(crate) deadline: Instant,
    pub(crate) ledger_window: Duration,
    pub(crate) ledger_poll: Duration,
    /// The handshake's `clientInfo.version`.
    pub(crate) client_version: &'static str,
}

fn run_claude_import_with(
    env: &CodexEnv,
    cwd: &str,
    jsonl: &Path,
    cancel: Arc<AtomicBool>,
    progress: &ProgressFn<'_>,
    trail: &TrailFn<'_>,
    knobs: ImportKnobs,
) -> ImportResult {
    let deadline = knobs.deadline;
    run_import_spawned(env, cwd, jsonl, progress, trail, knobs, &|_| Ok(()), || {
        AppServer::spawn(env, cwd, cancel, deadline)
    })
}

/// The preflight, `spawn`, the contained import and the teardown hand-off: the
/// body of [`run_claude_import`] over any way of starting the server.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_import_spawned<W: Write + Send + 'static>(
    env: &CodexEnv,
    cwd: &str,
    jsonl: &Path,
    progress: &ProgressFn<'_>,
    trail: &TrailFn<'_>,
    knobs: ImportKnobs,
    contain: &dyn Fn(&Path) -> Result<(), String>,
    spawn: impl FnOnce() -> Result<AppServer<W>, super::app_server::SpawnError>,
) -> ImportResult {
    progress(ProgressPhase::Preflight, None);
    if !jsonl_under_home_projects(jsonl, knobs.home.as_deref()) {
        return ImportResult::Failed(TransferFailure::SessionNotDetected {
            message:
                "the Claude transcript is outside ~/.claude/projects (CLAUDE_CONFIG_DIR is set?)"
                    .to_string(),
            stderr_tail: String::new(),
        });
    }
    progress(ProgressPhase::StartingCodex, None);
    let mut server = match spawn() {
        Ok(server) => server,
        Err(e) => return e.into_result(),
    };
    server.client_version = knobs.client_version;
    let ctx = ImportCtx {
        cwd,
        jsonl,
        env,
        ledger_window: knobs.ledger_window,
        ledger_poll: knobs.ledger_poll,
        progress,
        trail,
    };
    let result = import_over_contained(&mut server, &ctx, contain);
    release_server(server);
    result
}

/// Drop an aborted server inline (immediate kill); hand any other to a detached
/// thread that closes stdin, waits out the grace period and then kills. If that
/// thread cannot be started the closure, and the server with it, is dropped
/// inline: correct, just slower.
fn release_server<W: Write + Send + 'static>(server: AppServer<W>) {
    if server.aborted {
        drop(server);
        return;
    }
    let _ = std::thread::Builder::new()
        .name("codex-teardown".into())
        .spawn(move || drop(server));
}

/// Codex only recognises transcripts under `$HOME/.claude/projects` (it ignores
/// `CLAUDE_CONFIG_DIR`). False when either side cannot be canonicalized or there is
/// no home.
fn jsonl_under_home_projects(jsonl: &Path, home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return false;
    };
    let (Ok(file), Ok(projects)) = (
        std::fs::canonicalize(jsonl),
        std::fs::canonicalize(home.join(".claude").join("projects")),
    ) else {
        return false;
    };
    file.starts_with(projects)
}

/// The `externalAgentConfig/import` migration literal (`codex.mjs:681-699`),
/// reproduced verbatim. The field ORDER matters (serde serializes struct fields in
/// declaration order): outer `cwd: null`, inner `details.sessions[0].cwd` = the
/// worktree cwd, and the five empty sibling arrays in the exact order
/// `plugins, sessions, mcpServers, hooks, subagents, commands`.
fn migration_payload(source_path: &str, cwd: &str) -> Migration {
    let basename = Path::new(source_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Migration {
        migration_items: vec![MigrationItem {
            item_type: "SESSIONS",
            description: format!("Transfer Claude session {basename}"),
            cwd: Value::Null,
            details: MigrationDetails {
                plugins: vec![],
                sessions: vec![SessionEntry {
                    path: source_path.to_string(),
                    cwd: cwd.to_string(),
                    title: Value::Null,
                }],
                mcp_servers: vec![],
                hooks: vec![],
                subagents: vec![],
                commands: vec![],
            },
        }],
    }
}

#[derive(Serialize)]
struct Migration {
    #[serde(rename = "migrationItems")]
    migration_items: Vec<MigrationItem>,
}

#[derive(Serialize)]
struct MigrationItem {
    #[serde(rename = "itemType")]
    item_type: &'static str,
    description: String,
    /// Always `null` — only the inner session entry carries the real cwd.
    cwd: Value,
    details: MigrationDetails,
}

#[derive(Serialize)]
struct MigrationDetails {
    plugins: Vec<Value>,
    sessions: Vec<SessionEntry>,
    #[serde(rename = "mcpServers")]
    mcp_servers: Vec<Value>,
    hooks: Vec<Value>,
    subagents: Vec<Value>,
    commands: Vec<Value>,
}

#[derive(Serialize)]
struct SessionEntry {
    path: String,
    cwd: String,
    /// Always `null`.
    title: Value,
}

// ---------------------------------------------------------------------------
// Ledger fallback (path-only)
// ---------------------------------------------------------------------------

/// The `source_path` forms a ledger record for `jsonl` may carry: the raw string
/// we sent, the `fs::canonicalize` form (Windows keeps the `\\?\` prefix, which is
/// what Codex writes), and that form with the prefix stripped. Deduped, in that
/// order; a canonicalize error just omits the last two.
fn ledger_source_paths(jsonl: &Path) -> Vec<String> {
    let mut out = vec![jsonl.to_string_lossy().into_owned()];
    if let Ok(canonical) = std::fs::canonicalize(jsonl) {
        let canonical = canonical.to_string_lossy().into_owned();
        let stripped = keitora_tasks::strip_extended_prefix_str(&canonical);
        out.push(canonical);
        out.push(stripped);
    }
    let mut deduped: Vec<String> = Vec::with_capacity(out.len());
    for p in out {
        if !deduped.contains(&p) {
            deduped.push(p);
        }
    }
    deduped
}

/// One ledger record for our transcript, reduced to what tells two records apart:
/// a record written by this import differs from every record that predates it in
/// at least one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LedgerMark {
    thread_id: String,
    sha: Option<String>,
    /// The raw JSON of `imported_at` (its type is not pinned).
    imported_at: Option<String>,
}

/// Pure: parse the ledger (non-strict — unknown keys and per-record fields are
/// tolerated) and return, in ledger order, every record whose `source_path` is any
/// of `source_paths` and that carries a thread id. Unparseable text has no records.
fn ledger_marks_for_paths(text: &str, source_paths: &[String]) -> Vec<LedgerMark> {
    let Ok(ledger) = serde_json::from_str::<Ledger>(text) else {
        return Vec::new();
    };
    ledger
        .records
        .into_iter()
        .filter(|r| {
            r.source_path
                .as_ref()
                .is_some_and(|p| source_paths.contains(p))
        })
        .filter_map(|r| {
            Some(LedgerMark {
                thread_id: r.imported_thread_id?,
                sha: r.content_sha256,
                imported_at: r.imported_at.map(|v| v.to_string()),
            })
        })
        .collect()
}

/// Pure: the thread id of the LAST record for any of `source_paths`. Content
/// hashes are not consulted: the live transcript keeps growing while Claude runs.
#[cfg(test)]
fn ledger_thread_for_paths(text: &str, source_paths: &[String]) -> Option<String> {
    ledger_marks_for_paths(text, source_paths)
        .pop()
        .map(|m| m.thread_id)
}

/// Pure: which thread the current ledger records answer with. A record that is not
/// in `snapshot` (taken before the import request) was written by this import and
/// wins, the last such first. A record that predates the import is accepted only
/// when `accept_existing` (Codex said it already has this source).
fn ledger_pick(
    current: &[LedgerMark],
    snapshot: &[LedgerMark],
    accept_existing: bool,
) -> Option<String> {
    if let Some(fresh) = current.iter().rev().find(|m| !snapshot.contains(m)) {
        return Some(fresh.thread_id.clone());
    }
    if accept_existing {
        return current.last().map(|m| m.thread_id.clone());
    }
    None
}

/// The ledger records for `source_paths` right now (none when the file is missing
/// or unreadable). Taken before the import request so the fallback can tell a
/// record this import wrote from one an earlier import left behind.
fn ledger_snapshot(codex_home: &Path, source_paths: &[String]) -> Vec<LedgerMark> {
    std::fs::read_to_string(codex_home.join(LEDGER_FILE))
        .map(|text| ledger_marks_for_paths(&text, source_paths))
        .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
enum LedgerOutcome {
    Found(String),
    NotFound,
    Cancelled,
}

/// Read `<codex_home>/external_agent_session_imports.json` at least once, then
/// every `poll` until `window` has elapsed, for a late flush. A missing file is
/// just "no records yet". `cancel` is checked before every read. Which record
/// counts is [`ledger_pick`]'s rule over `snapshot` and `accept_existing`.
fn ledger_lookup(
    codex_home: &Path,
    source_paths: &[String],
    snapshot: &[LedgerMark],
    accept_existing: bool,
    window: Duration,
    poll: Duration,
    cancel: &AtomicBool,
) -> LedgerOutcome {
    let path = codex_home.join(LEDGER_FILE);
    let until = Instant::now() + window;
    // The (len, mtime) of the last ledger read: an unchanged file is not re-read.
    let mut last_read: Option<(u64, Option<SystemTime>)> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            return LedgerOutcome::Cancelled;
        }
        let stamp = std::fs::metadata(&path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        if stamp.is_some() && stamp != last_read {
            last_read = stamp;
            if let Some(id) = std::fs::read_to_string(&path).ok().and_then(|text| {
                ledger_pick(
                    &ledger_marks_for_paths(&text, source_paths),
                    snapshot,
                    accept_existing,
                )
            }) {
                return LedgerOutcome::Found(id);
            }
        }
        let now = Instant::now();
        if now >= until {
            return LedgerOutcome::NotFound;
        }
        std::thread::sleep(poll.min(until - now));
    }
}

/// The ledger's top-level shape. `detected_connector_records` (and any other key)
/// is tolerated and ignored — serde skips unknown fields by default.
#[derive(Deserialize)]
struct Ledger {
    #[serde(default)]
    records: Vec<LedgerRecord>,
}

/// One ledger record. Only the fields we match or compare on are declared; the
/// rest (`connector_names`, `title`, …) are tolerated as unknown fields.
#[derive(Deserialize)]
struct LedgerRecord {
    #[serde(default)]
    source_path: Option<String>,
    #[serde(default)]
    imported_thread_id: Option<String>,
    #[serde(default)]
    content_sha256: Option<String>,
    #[serde(default)]
    imported_at: Option<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::app_server::tests::client_over;
    use crate::transfer::app_server::HandshakeInfo;
    use crate::transfer::fake_app_server::{FakeHandle, FakeServer, Reply, Script};
    use crate::transfer::TEARDOWN_GRACE;
    #[cfg(windows)]
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    // --- Ledger parse vs. a captured (scrubbed) sample ----------------------

    /// A redacted capture of `external_agent_session_imports.json`: the real
    /// top-level `{records, detected_connector_records}` shape, records carrying
    /// extra fields beyond what we consume (plus an intentionally-unknown
    /// `experimental_flag` to prove non-strict deserialization), and TWO records
    /// with the same source_path (different thread ids) to prove last-wins.
    /// All paths/ids are synthetic.
    const LEDGER_SAMPLE: &str = r#"{
      "records": [
        {
          "source_path": "\\\\?\\C:\\Users\\dev\\.claude\\projects\\D--repos-demo\\aaaaaaaa-1111.jsonl",
          "content_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
          "imported_thread_id": "01900000-0000-7000-8000-000000000001",
          "imported_at": 1787500000,
          "source_modified_at": 1787460000000000000,
          "connector_names": [],
          "title": "First import",
          "experimental_flag": true
        },
        {
          "source_path": "\\\\?\\C:\\Users\\dev\\.claude\\projects\\D--repos-demo\\bbbbbbbb-2222.jsonl",
          "content_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
          "imported_thread_id": "01900000-0000-7000-8000-000000000002",
          "imported_at": 1787500500,
          "source_modified_at": 1787460500000000000,
          "connector_names": ["codex"],
          "title": "Other worktree"
        },
        {
          "source_path": "\\\\?\\C:\\Users\\dev\\.claude\\projects\\D--repos-demo\\aaaaaaaa-1111.jsonl",
          "content_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
          "imported_thread_id": "01900000-0000-7000-8000-000000000003",
          "imported_at": 1787501000,
          "source_modified_at": 1787461000000000000,
          "connector_names": [],
          "title": "Re-import (newer)"
        }
      ],
      "detected_connector_records": [
        { "connector_name": "codex", "detected_at": 1787499000 }
      ]
    }"#;

    const SAMPLE_SOURCE: &str =
        r"\\?\C:\Users\dev\.claude\projects\D--repos-demo\aaaaaaaa-1111.jsonl";

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn ledger_text(records: Value) -> String {
        json!({ "records": records, "detected_connector_records": [] }).to_string()
    }

    #[test]
    fn ledger_thread_for_paths_takes_last_and_tolerates_extra_fields() {
        // Two records match the path; the LAST (thread ...0003) wins.
        let got = ledger_thread_for_paths(LEDGER_SAMPLE, &paths(&[SAMPLE_SOURCE]));
        assert_eq!(got.as_deref(), Some("01900000-0000-7000-8000-000000000003"));
    }

    #[test]
    fn ledger_thread_for_paths_matches_any_candidate_path() {
        let raw = r"C:\Users\x\.claude\projects\enc\s-1.jsonl";
        let canonical = r"\\?\C:\Users\x\.claude\projects\enc\s-1.jsonl";
        let candidates = paths(&[raw, canonical, raw]);
        for recorded in [raw, canonical] {
            let text = ledger_text(json!([
                { "source_path": recorded, "imported_thread_id": "thread-a" }
            ]));
            assert_eq!(
                ledger_thread_for_paths(&text, &candidates).as_deref(),
                Some("thread-a"),
                "recorded as {recorded}"
            );
        }
    }

    #[test]
    fn ledger_thread_for_paths_ignores_records_without_a_thread_id() {
        let text = ledger_text(json!([
            { "source_path": "/home/u/s.jsonl", "imported_thread_id": "thread-a" },
            { "source_path": "/home/u/s.jsonl" },
            { "source_path": "/home/u/s.jsonl", "imported_thread_id": null }
        ]));
        assert_eq!(
            ledger_thread_for_paths(&text, &paths(&["/home/u/s.jsonl"])).as_deref(),
            Some("thread-a")
        );
    }

    #[test]
    fn ledger_thread_for_paths_ignores_other_paths() {
        assert_eq!(
            ledger_thread_for_paths(LEDGER_SAMPLE, &paths(&[r"\\?\C:\nope.jsonl"])),
            None
        );
        assert_eq!(ledger_thread_for_paths(LEDGER_SAMPLE, &[]), None);
    }

    #[test]
    fn ledger_thread_for_paths_tolerates_missing_records_key() {
        // A ledger with only detected_connector_records must not error out.
        let text = r#"{ "detected_connector_records": [] }"#;
        assert_eq!(
            ledger_thread_for_paths(text, &paths(&[SAMPLE_SOURCE])),
            None
        );
        assert_eq!(
            ledger_thread_for_paths("not json", &paths(&[SAMPLE_SOURCE])),
            None
        );
    }

    #[test]
    fn ledger_thread_for_paths_needs_no_sha() {
        // No hash, or a hash of different content: the path alone decides.
        let text = ledger_text(json!([
            { "source_path": "/home/u/s.jsonl", "imported_thread_id": "thread-a" },
            { "source_path": "/home/u/s.jsonl", "content_sha256": "ffff", "imported_thread_id": "thread-b" }
        ]));
        assert_eq!(
            ledger_thread_for_paths(&text, &paths(&["/home/u/s.jsonl"])).as_deref(),
            Some("thread-b")
        );
    }

    #[test]
    fn ledger_source_paths_orders_raw_then_canonical_and_dedupes() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("s-1.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        let got = ledger_source_paths(&file);
        let raw = file.to_string_lossy().into_owned();
        let canonical = std::fs::canonicalize(&file)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(got[0], raw, "the exact string we sent comes first");
        assert!(got.contains(&canonical));
        let mut unique = got.clone();
        unique.dedup();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), got.len(), "no duplicates: {got:?}");
        #[cfg(windows)]
        {
            // The stripped form often equals the raw path, so it may be deduped away.
            let stripped = keitora_tasks::strip_extended_prefix_str(&canonical);
            assert!(
                got[1].starts_with(r"\\?\"),
                "canonical keeps the prefix: {got:?}"
            );
            assert!(got.contains(&stripped), "{got:?}");
            assert!(!stripped.starts_with(r"\\?\"), "stripped form drops it");
        }
        // A file that cannot be canonicalized yields just the raw path.
        let missing = tmp.path().join("missing.jsonl");
        assert_eq!(
            ledger_source_paths(&missing),
            vec![missing.to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn ledger_lookup_returns_not_found_after_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let got = ledger_lookup(
            tmp.path(),
            &paths(&["/home/u/s.jsonl"]),
            &[],
            false,
            Duration::from_millis(100),
            Duration::from_millis(20),
            &cancel,
        );
        assert_eq!(got, LedgerOutcome::NotFound);
        assert!(start.elapsed() >= Duration::from_millis(100));
        // A record for another path does not count either.
        std::fs::write(
            tmp.path().join(LEDGER_FILE),
            ledger_text(
                json!([{ "source_path": "/home/u/other.jsonl", "imported_thread_id": "t" }]),
            ),
        )
        .unwrap();
        let got = ledger_lookup(
            tmp.path(),
            &paths(&["/home/u/s.jsonl"]),
            &[],
            false,
            Duration::from_millis(40),
            Duration::from_millis(20),
            &cancel,
        );
        assert_eq!(got, LedgerOutcome::NotFound);
    }

    #[test]
    fn ledger_lookup_rereads_the_ledger_once_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let ledger = tmp.path().join(LEDGER_FILE);
        std::fs::write(
            &ledger,
            ledger_text(
                json!([{ "source_path": "/home/u/other.jsonl", "imported_thread_id": "t0" }]),
            ),
        )
        .unwrap();
        let writer = {
            let ledger = ledger.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                std::fs::write(
                    &ledger,
                    ledger_text(json!([
                        { "source_path": "/home/u/other.jsonl", "imported_thread_id": "t0" },
                        { "source_path": "/home/u/s.jsonl", "imported_thread_id": "t1" },
                    ])),
                )
                .unwrap();
            })
        };
        let cancel = AtomicBool::new(false);
        let got = ledger_lookup(
            tmp.path(),
            &paths(&["/home/u/s.jsonl"]),
            &[],
            false,
            Duration::from_secs(5),
            Duration::from_millis(20),
            &cancel,
        );
        writer.join().unwrap();
        assert_eq!(got, LedgerOutcome::Found("t1".into()));
    }

    #[test]
    fn ledger_lookup_stops_on_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            flag.store(true, Ordering::Release);
        });
        let start = Instant::now();
        let got = ledger_lookup(
            tmp.path(),
            &paths(&["/home/u/s.jsonl"]),
            &[],
            false,
            Duration::from_secs(10),
            Duration::from_millis(20),
            &cancel,
        );
        setter.join().unwrap();
        assert_eq!(got, LedgerOutcome::Cancelled);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    // --- Migration payload serializes to the exact expected JSON -------------

    #[test]
    fn migration_payload_serializes_verbatim() {
        let payload = migration_payload("/home/dev/.claude/projects/x/foo.jsonl", "/work/tree");
        let got = serde_json::to_string(&payload).unwrap();
        // Exact key order (declaration order): itemType, description, cwd, details
        // { plugins, sessions, mcpServers, hooks, subagents, commands }; inner
        // session { path, cwd, title }; outer cwd null, inner session cwd real.
        let expected = concat!(
            r#"{"migrationItems":[{"itemType":"SESSIONS","#,
            r#""description":"Transfer Claude session foo.jsonl","#,
            r#""cwd":null,"#,
            r#""details":{"plugins":[],"#,
            r#""sessions":[{"path":"/home/dev/.claude/projects/x/foo.jsonl","cwd":"/work/tree","title":null}],"#,
            r#""mcpServers":[],"hooks":[],"subagents":[],"commands":[]}}]}"#
        );
        assert_eq!(got, expected);
    }

    // --- Upstream shapes ------------------------------------------------------
    //
    // Every upstream shape the import relies on lives in one fixture, so a field
    // rename upstream is a one-line, reviewable fixture edit.

    const INITIALIZE_RESULT: &str =
        r#"{"codexHome":"/home/u/.codex","userAgent":"codex-fake/0.149.0"}"#;
    const IMPORT_RESPONSE: &str = r#"{"importId":"imp-1"}"#;
    const PROGRESS_PARAMS: &str = r#"{"importId":"imp-1","message":"step 1"}"#;
    const COMPLETION_SUCCESS: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[{"target":"thread-a"}],"failures":[]}]}"#;
    const COMPLETION_SESSION_NOT_DETECTED: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[],"failures":[
            {"failureStage":"detect","errorType":"session_not_detected","subErrorType":"","message":"m"}]}]}"#;
    const COMPLETION_CONTINUED_IN: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[],"failures":[
            {"failureStage":"import","errorType":"continued-in","subErrorType":"","message":"continued elsewhere"}]}]}"#;
    const COMPLETION_DEFERRED: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[],"failures":[
            {"failureStage":"import","errorType":"deferred","subErrorType":"thread_open","message":"the thread is open"}]}]}"#;
    const COMPLETION_NOOP: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[],"failures":[],"status":"noop"}]}"#;
    const COMPLETION_EMPTY: &str = r#"{"importId":"imp-1","itemTypeResults":[
        {"itemType":"SESSIONS","successes":[],"failures":[]}]}"#;

    fn fx(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn upstream_shape_fixtures_pin_field_names() {
        let is_str = |v: &Value, ptr: &str| {
            assert!(
                v.pointer(ptr).and_then(Value::as_str).is_some(),
                "{ptr} must be a string in {v}"
            )
        };
        let is_arr = |v: &Value, ptr: &str| {
            assert!(
                v.pointer(ptr).and_then(Value::as_array).is_some(),
                "{ptr} must be an array in {v}"
            )
        };
        // The import response carries the import id.
        is_str(&fx(IMPORT_RESPONSE), "/importId");
        // The completion carries the import id and per-item results; the session
        // item's success target is the thread id.
        let success = fx(COMPLETION_SUCCESS);
        is_str(&success, "/importId");
        is_arr(&success, "/itemTypeResults");
        assert_eq!(
            success.pointer("/itemTypeResults/0/itemType"),
            Some(&json!("SESSIONS"))
        );
        is_str(&success, "/itemTypeResults/0/successes/0/target");
        // Failures carry four string fields.
        let failed = fx(COMPLETION_SESSION_NOT_DETECTED);
        for key in ["failureStage", "errorType", "subErrorType", "message"] {
            is_str(&failed, &format!("/itemTypeResults/0/failures/0/{key}"));
        }
        for text in [
            COMPLETION_SUCCESS,
            COMPLETION_SESSION_NOT_DETECTED,
            COMPLETION_CONTINUED_IN,
            COMPLETION_DEFERRED,
            COMPLETION_NOOP,
            COMPLETION_EMPTY,
        ] {
            let v = fx(text);
            is_str(&v, "/importId");
            is_str(&v, "/itemTypeResults/0/itemType");
            is_arr(&v, "/itemTypeResults/0/successes");
            is_arr(&v, "/itemTypeResults/0/failures");
        }
        // `initialize` reports the Codex home and user agent.
        let init = fx(INITIALIZE_RESULT);
        is_str(&init, "/codexHome");
        is_str(&init, "/userAgent");
        assert!(HandshakeInfo::from_initialize(&init).codex_home.is_some() || cfg!(windows));
        // Progress notifications: the method and an optional message.
        assert_eq!(
            EXTERNAL_AGENT_IMPORT_PROGRESS,
            "externalAgentConfig/import/progress"
        );
        is_str(&fx(PROGRESS_PARAMS), "/message");
    }

    // --- Completion judgement -------------------------------------------------

    fn failed(kind: FailureKind, message: &str) -> CompletionVerdict {
        CompletionVerdict::Failed {
            kind,
            message: message.to_string(),
        }
    }

    fn sessions(successes: Value, failures: Value) -> Value {
        json!({ "itemTypeResults": [{ "itemType": "SESSIONS", "successes": successes, "failures": failures }] })
    }

    fn failure(stage: &str, error_type: &str, sub: &str, message: Option<&str>) -> Value {
        let mut f = json!({ "failureStage": stage, "errorType": error_type, "subErrorType": sub });
        if let Some(m) = message {
            f["message"] = json!(m);
        }
        f
    }

    #[test]
    fn judge_completion_table() {
        use CompletionVerdict::{LedgerFallback, Thread};
        use FailureKind::*;
        let rows: Vec<(&str, Value, CompletionVerdict)> = vec![
            ("success", fx(COMPLETION_SUCCESS), Thread("thread-a".into())),
            (
                "last non-empty success wins",
                sessions(
                    json!([{ "target": "thread-1" }, { "target": "thread-2" }, { "target": "" }]),
                    json!([]),
                ),
                Thread("thread-2".into()),
            ),
            (
                "non-string target",
                sessions(json!([{ "target": 7 }]), json!([])),
                LedgerFallback { noop: false },
            ),
            (
                "session_not_detected in errorType",
                fx(COMPLETION_SESSION_NOT_DETECTED),
                failed(SessionNotDetected, "m"),
            ),
            (
                "continuedIn in subErrorType",
                sessions(
                    json!([]),
                    json!([failure("import", "skipped", "continuedIn", Some("c"))]),
                ),
                failed(ContinuedIn, "c"),
            ),
            (
                "kebab continued-in",
                fx(COMPLETION_CONTINUED_IN),
                failed(ContinuedIn, "continued elsewhere"),
            ),
            (
                "thread_open",
                fx(COMPLETION_DEFERRED),
                failed(Deferred, "the thread is open"),
            ),
            (
                "marker only in the message",
                sessions(
                    json!([]),
                    json!([failure(
                        "import",
                        "skipped",
                        "",
                        Some("session was continued-in elsewhere")
                    )]),
                ),
                failed(ContinuedIn, "session was continued-in elsewhere"),
            ),
            (
                "priority across failures",
                sessions(
                    json!([]),
                    json!([
                        failure("import", "io", "", Some("first")),
                        failure("detect", "session_not_detected", "", Some("second"))
                    ]),
                ),
                failed(SessionNotDetected, "second"),
            ),
            (
                "unknown failure with a message",
                sessions(json!([]), json!([failure("import", "io", "", Some("m"))])),
                failed(Other, "m"),
            ),
            (
                "unknown failure without a message",
                sessions(json!([]), json!([failure("import", "io", "", None)])),
                failed(Other, "import/io"),
            ),
            (
                "no-op marker",
                fx(COMPLETION_NOOP),
                LedgerFallback { noop: true },
            ),
            (
                "empty item",
                fx(COMPLETION_EMPTY),
                LedgerFallback { noop: false },
            ),
            (
                "no itemTypeResults",
                json!({ "importId": "imp-1" }),
                LedgerFallback { noop: false },
            ),
            (
                "only the SESSIONS item counts",
                json!({ "itemTypeResults": [
                    { "itemType": "PLUGINS", "successes": [], "failures": [] },
                    { "itemType": "SESSIONS", "successes": [{ "target": "thread-a" }], "failures": [] }
                ]}),
                Thread("thread-a".into()),
            ),
            (
                "markers in a different item are ignored",
                json!({ "itemTypeResults": [
                    { "itemType": "SESSIONS", "successes": [], "failures": [] },
                    { "itemType": "PLUGINS", "status": "continued_in deferred noop" }
                ]}),
                LedgerFallback { noop: false },
            ),
            (
                "two items, none SESSIONS",
                json!({ "itemTypeResults": [
                    { "itemType": "A", "successes": [{ "target": "x" }] },
                    { "itemType": "B" }
                ]}),
                LedgerFallback { noop: false },
            ),
            (
                "continued-in marker without failures",
                json!({ "itemTypeResults": [
                    { "itemType": "SESSIONS", "successes": [], "failures": [], "note": "continuedIn" }
                ]}),
                failed(ContinuedIn, "import failed"),
            ),
        ];
        for (name, params, want) in rows {
            assert_eq!(judge_completion(&params), want, "row: {name}");
        }
    }

    #[test]
    fn normalize_handles_kebab_camel_and_screaming_case() {
        for s in [
            "continued-in",
            "continuedIn",
            "CONTINUED_IN",
            "Continued In",
        ] {
            assert_eq!(normalize(s), "continued_in", "{s}");
        }
        assert_eq!(normalize("sessionNotDetected"), "session_not_detected");
        assert_eq!(normalize("thread.is.open"), "thread_is_open");
        assert_eq!(normalize(""), "");
    }

    #[test]
    fn result_from_req_err_maps_every_row() {
        use TransferPhase::*;
        let tail = || "tail".to_string();
        let map = |e: ReqErr, p: TransferPhase, t: &str| {
            result_from_req_err(e, p, Some("0.1.0"), t.to_string())
        };
        // Cancelled, in any phase.
        for p in [Initialize, Import, Completion] {
            assert_eq!(map(ReqErr::Cancelled, p, "x"), ImportResult::Cancelled);
        }
        // Timed out names the phase.
        for p in [Initialize, Import, Completion] {
            assert_eq!(
                map(ReqErr::TimedOut, p, "tail"),
                ImportResult::Failed(TransferFailure::Timeout {
                    phase: p,
                    message: format!("timed out in {} after 150s", p.as_str()),
                    stderr_tail: tail(),
                })
            );
        }
        // -32601 on the import method: too old, with the upgrade message.
        assert_eq!(
            map(
                ReqErr::Rpc {
                    code: -32601,
                    message: "Method not found".into()
                },
                Import,
                "tail"
            ),
            ImportResult::Failed(TransferFailure::CodexTooOld {
                version: Some("0.1.0".into()),
                message: UPGRADE_MSG.into(),
                stderr_tail: tail(),
            })
        );
        // -32601 on initialize is a protocol error, not "too old".
        assert_eq!(
            map(
                ReqErr::Rpc {
                    code: -32601,
                    message: "Method not found".into()
                },
                Initialize,
                "tail"
            ),
            ImportResult::Failed(TransferFailure::ProtocolError {
                message: "codex app-server error -32601: Method not found".into(),
                stderr_tail: tail(),
            })
        );
        // Any other RPC error keeps its code and message.
        let other = map(
            ReqErr::Rpc {
                code: -32000,
                message: "boom".into(),
            },
            Import,
            "tail",
        );
        assert_eq!(
            other,
            ImportResult::Failed(TransferFailure::ProtocolError {
                message: "codex app-server error -32000: boom".into(),
                stderr_tail: tail(),
            })
        );
        // Transport errors carry their own text.
        assert_eq!(
            map(ReqErr::Transport("closed".into()), Import, "tail"),
            ImportResult::Failed(TransferFailure::ProtocolError {
                message: "closed".into(),
                stderr_tail: tail(),
            })
        );
        // Closed: the not-found wording means codex never started.
        for t in [
            "'codex' is not recognized as an internal or external command,",
            "sh: 1: codex: command not found",
            "exec: codex: No such file or directory",
            "The system cannot find the file specified.",
        ] {
            assert_eq!(
                map(ReqErr::Closed, Initialize, t),
                ImportResult::Failed(TransferFailure::CodexNotFound {
                    message: "codex could not be started".into(),
                    stderr_tail: t.into(),
                }),
                "{t}"
            );
            // A write into the dead child reads the same way.
            assert!(matches!(
                map(ReqErr::Transport("broken pipe".into()), Initialize, t),
                ImportResult::Failed(TransferFailure::CodexNotFound { .. })
            ));
        }
        assert_eq!(
            map(ReqErr::Closed, Completion, "panic: unrelated"),
            ImportResult::Failed(TransferFailure::ProtocolError {
                message: "codex app-server exited during completion".into(),
                stderr_tail: "panic: unrelated".into(),
            })
        );
    }

    #[test]
    fn jsonl_under_home_projects_accepts_a_file_under_home_claude_projects() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".claude").join("projects").join("enc");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sess-1.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        assert!(jsonl_under_home_projects(&file, Some(tmp.path())));
    }

    #[test]
    fn jsonl_under_home_projects_rejects_a_file_under_another_config_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(home.join(".claude").join("projects")).unwrap();
        let other = tmp.path().join("cfg").join("projects").join("enc");
        std::fs::create_dir_all(&other).unwrap();
        let file = other.join("sess-1.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        assert!(!jsonl_under_home_projects(&file, Some(&home)));
    }

    #[test]
    fn jsonl_under_home_projects_rejects_when_home_is_none_or_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("sess-1.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        assert!(!jsonl_under_home_projects(&file, None));
        // No `.claude/projects` under this home at all.
        assert!(!jsonl_under_home_projects(&file, Some(tmp.path())));
        assert!(!jsonl_under_home_projects(
            &tmp.path().join("missing.jsonl"),
            Some(&tmp.path().join("nowhere"))
        ));
    }

    // --- Protocol-driven import over the fake ---------------------------------

    /// Records every progress and trail call the import makes.
    #[derive(Default)]
    struct Recorder {
        progress: Mutex<Vec<(ProgressPhase, Option<String>, Instant)>>,
        trail: Mutex<Vec<(TrailStage, Value)>>,
    }

    impl Recorder {
        fn phases(&self) -> Vec<ProgressPhase> {
            let mut out: Vec<ProgressPhase> = Vec::new();
            for (p, _, _) in self.progress.lock().unwrap().iter() {
                if out.last() != Some(p) {
                    out.push(*p);
                }
            }
            out
        }

        fn saw(&self, phase: ProgressPhase) -> bool {
            self.phases().contains(&phase)
        }

        fn at(&self, phase: ProgressPhase) -> Option<Instant> {
            self.progress
                .lock()
                .unwrap()
                .iter()
                .find(|(p, _, _)| *p == phase)
                .map(|(_, _, t)| *t)
        }

        fn trail_has(&self, stage: TrailStage, key: &str, value: Value) -> bool {
            self.trail
                .lock()
                .unwrap()
                .iter()
                .any(|(s, d)| *s == stage && d.get(key) == Some(&value))
        }
    }

    /// A temp Codex home (A) and a transcript, plus the env pointing at them.
    struct ImportEnv {
        tmp: tempfile::TempDir,
        home: PathBuf,
        jsonl: PathBuf,
        env: CodexEnv,
    }

    fn import_env() -> ImportEnv {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("codex-a");
        std::fs::create_dir_all(&home).unwrap();
        let dir = tmp.path().join("projects").join("enc");
        std::fs::create_dir_all(&dir).unwrap();
        let jsonl = dir.join("sess-1.jsonl");
        std::fs::write(&jsonl, "{}\n").unwrap();
        let env = CodexEnv {
            exe: "codex".into(),
            exe_source: crate::transfer::codex_env::ExeSource::BareName,
            path: None,
            codex_home: home.clone(),
            codex_home_source: CodexHomeSource::Default,
            version: Some("0.149.0".into()),
        };
        ImportEnv {
            tmp,
            home,
            jsonl,
            env,
        }
    }

    impl ImportEnv {
        fn raw_path(&self) -> String {
            self.jsonl.to_string_lossy().into_owned()
        }

        /// Make `script` record `thread` for `source_path` in `home`'s ledger when
        /// the import request arrives (as Codex does), replacing the ledger.
        fn ledger_on_import(script: &mut Script, home: &Path, source_path: &str, thread: &str) {
            let (home, source_path, thread) = (
                home.to_path_buf(),
                source_path.to_string(),
                thread.to_string(),
            );
            script.on_import = Some(Box::new(move || {
                Self::write_ledger_in(&home, &source_path, &thread);
            }));
        }

        fn write_ledger_in(home: &Path, source_path: &str, thread: &str) {
            std::fs::write(
                home.join(LEDGER_FILE),
                ledger_text(json!([{
                    "source_path": source_path,
                    "content_sha256": "0000",
                    "imported_thread_id": thread
                }])),
            )
            .unwrap();
        }

        fn write_ledger(&self, thread: &str) {
            Self::write_ledger_in(&self.home, &self.raw_path(), thread);
        }
    }

    struct Opts {
        deadline: Duration,
        window: Duration,
        cancel_after: Option<Duration>,
    }

    impl Default for Opts {
        fn default() -> Self {
            Opts {
                deadline: Duration::from_secs(10),
                window: Duration::from_millis(500),
                cancel_after: None,
            }
        }
    }

    struct Run {
        result: ImportResult,
        handle: FakeHandle,
        elapsed: Duration,
        finished: Instant,
    }

    /// Drive `import_over` against `f`, then drop the server (so the handle has
    /// seen the teardown).
    fn import_with(f: FakeServer, ie: &ImportEnv, rec: &Recorder, o: Opts) -> Run {
        let (mut server, handle, cancel) = client_over(f, o.deadline);
        let setter = o.cancel_after.map(|d| {
            let flag = cancel.clone();
            std::thread::spawn(move || {
                std::thread::sleep(d);
                flag.store(true, Ordering::Release);
            })
        });
        let progress = |p: ProgressPhase, m: Option<String>| {
            rec.progress.lock().unwrap().push((p, m, Instant::now()))
        };
        let trail = |s: TrailStage, d: Value| rec.trail.lock().unwrap().push((s, d));
        let ctx = ImportCtx {
            cwd: "/home/u/wt",
            jsonl: &ie.jsonl,
            env: &ie.env,
            ledger_window: o.window,
            ledger_poll: Duration::from_millis(20),
            progress: &progress,
            trail: &trail,
        };
        let start = Instant::now();
        let result = import_over(&mut server, &ctx);
        let finished = Instant::now();
        drop(server);
        if let Some(s) = setter {
            s.join().unwrap();
        }
        Run {
            result,
            handle,
            elapsed: finished - start,
            finished,
        }
    }

    fn run_script(script: Script, ie: &ImportEnv, rec: &Recorder) -> Run {
        import_with(FakeServer::scripted(script), ie, rec, Opts::default())
    }

    /// The default script with the completion replaced by `completion`.
    fn script_with(completion: &str) -> Script {
        let mut s = Script::default_success("imp-1", "thread-a");
        s.after_import_response =
            vec![(EXTERNAL_AGENT_IMPORT_COMPLETED.to_string(), fx(completion))];
        s
    }

    fn imported(id: &str) -> ImportResult {
        ImportResult::Imported {
            thread_id: id.to_string(),
        }
    }

    fn methods(handle: &FakeHandle) -> Vec<String> {
        handle
            .received()
            .iter()
            .filter_map(|v| v.get("method").and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    #[test]
    fn import_over_success_with_target_returns_imported() {
        let ie = import_env();
        let rec = Recorder::default();
        let run = run_script(Script::default_success("imp-1", "thread-a"), &ie, &rec);
        assert_eq!(run.result, imported("thread-a"));
        assert_eq!(
            methods(&run.handle),
            ["initialize", "initialized", "externalAgentConfig/import"]
        );
        assert!(
            !ie.home.join(LEDGER_FILE).exists(),
            "the ledger is never needed"
        );
        assert!(!rec.saw(ProgressPhase::ReadingLedger));
        assert!(rec.trail_has(TrailStage::Classify, "verdict", json!("thread")));
        assert!(rec.trail_has(TrailStage::Import, "import_id_present", json!(true)));
        assert!(rec.trail_has(TrailStage::Import, "successes", json!(1)));
        assert_eq!(
            run.handle.teardown_grace(),
            Some(TEARDOWN_GRACE),
            "graceful"
        );
    }

    #[test]
    fn import_over_matches_completion_that_arrives_before_response() {
        let ie = import_env();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.before_import_response = std::mem::take(&mut script.after_import_response);
        let run = run_script(script, &ie, &Recorder::default());
        assert_eq!(run.result, imported("thread-a"));
    }

    #[test]
    fn import_over_ignores_completion_for_a_different_import_id() {
        let ie = import_env();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.insert(
            0,
            (
                EXTERNAL_AGENT_IMPORT_COMPLETED.to_string(),
                json!({
                    "importId": "imp-other",
                    "itemTypeResults": [{ "itemType": "SESSIONS", "successes": [{ "target": "thread-other" }], "failures": [] }]
                }),
            ),
        );
        let run = run_script(script, &ie, &Recorder::default());
        assert_eq!(run.result, imported("thread-a"));
    }

    #[test]
    fn import_over_session_not_detected_failure_is_classified() {
        let ie = import_env();
        ie.write_ledger("thread-stale");
        let rec = Recorder::default();
        let run = run_script(script_with(COMPLETION_SESSION_NOT_DETECTED), &ie, &rec);
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::SessionNotDetected { message, .. }) if message == "m"),
            "{:?}",
            run.result
        );
        assert!(
            !rec.saw(ProgressPhase::ReadingLedger),
            "the ledger is not read"
        );
        assert!(rec.trail_has(
            TrailStage::Classify,
            "verdict",
            json!("failed:session_not_detected")
        ));
    }

    #[test]
    fn import_over_continued_in_failure_is_skipped() {
        let ie = import_env();
        let run = run_script(
            script_with(COMPLETION_CONTINUED_IN),
            &ie,
            &Recorder::default(),
        );
        assert!(
            matches!(
                run.result,
                ImportResult::Failed(TransferFailure::Skipped {
                    reason: SkipReason::ContinuedIn,
                    ..
                })
            ),
            "{:?}",
            run.result
        );
    }

    #[test]
    fn import_over_deferred_failure_does_not_consult_the_ledger() {
        let ie = import_env();
        ie.write_ledger("thread-stale");
        let rec = Recorder::default();
        let run = run_script(script_with(COMPLETION_DEFERRED), &ie, &rec);
        assert!(
            matches!(
                run.result,
                ImportResult::Failed(TransferFailure::Skipped {
                    reason: SkipReason::Deferred,
                    ..
                })
            ),
            "{:?}",
            run.result
        );
        assert!(!rec.saw(ProgressPhase::ReadingLedger));
    }

    #[test]
    fn import_over_empty_successes_fall_back_to_ledger_by_path() {
        let ie = import_env();
        let mut script = script_with(COMPLETION_EMPTY);
        ImportEnv::ledger_on_import(&mut script, &ie.home, &ie.raw_path(), "thread-ledger");
        let rec = Recorder::default();
        let run = run_script(script, &ie, &rec);
        assert_eq!(run.result, imported("thread-ledger"));
        assert!(rec.saw(ProgressPhase::ReadingLedger));
        assert!(rec.trail_has(TrailStage::Classify, "verdict", json!("ledger_fallback")));
    }

    /// The ledger record an earlier import of this transcript left behind.
    fn old_ledger_record(ie: &ImportEnv) -> Value {
        json!({
            "source_path": ie.raw_path(),
            "content_sha256": "0000",
            "imported_thread_id": "thread-old",
            "imported_at": 1787500000
        })
    }

    #[test]
    fn import_over_stale_ledger_record_is_not_this_imports_thread() {
        let ie = import_env();
        std::fs::write(
            ie.home.join(LEDGER_FILE),
            ledger_text(json!([old_ledger_record(&ie)])),
        )
        .unwrap();
        let run = run_script(script_with(COMPLETION_EMPTY), &ie, &Recorder::default());
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::Other { message, .. }) if message.contains("without recording a thread")),
            "the pre-existing thread must not be reused: {:?}",
            run.result
        );
    }

    #[test]
    fn import_over_late_new_ledger_record_wins_over_the_old_one() {
        let ie = import_env();
        let ledger = ie.home.join(LEDGER_FILE);
        let old = old_ledger_record(&ie);
        std::fs::write(&ledger, ledger_text(json!([old.clone()]))).unwrap();
        let raw = ie.raw_path();
        let mut script = script_with(COMPLETION_EMPTY);
        script.on_import = Some(Box::new(move || {
            let (ledger, old, raw) = (ledger.clone(), old.clone(), raw.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                let new = json!({
                    "source_path": raw,
                    "content_sha256": "1111",
                    "imported_thread_id": "thread-new",
                    "imported_at": 1787600000
                });
                std::fs::write(&ledger, ledger_text(json!([old, new]))).unwrap();
            });
        }));
        let run = import_with(
            FakeServer::scripted(script),
            &ie,
            &Recorder::default(),
            Opts {
                window: Duration::from_secs(1),
                ..Opts::default()
            },
        );
        assert_eq!(run.result, imported("thread-new"));
    }

    #[test]
    fn import_over_noop_accepts_the_pre_existing_ledger_record() {
        let ie = import_env();
        std::fs::write(
            ie.home.join(LEDGER_FILE),
            ledger_text(json!([old_ledger_record(&ie)])),
        )
        .unwrap();
        let run = run_script(script_with(COMPLETION_NOOP), &ie, &Recorder::default());
        assert_eq!(run.result, imported("thread-old"));
    }

    #[test]
    fn ledger_pick_prefers_records_written_after_the_snapshot() {
        let mark = |t: &str, sha: &str, at: &str| LedgerMark {
            thread_id: t.into(),
            sha: Some(sha.into()),
            imported_at: Some(at.into()),
        };
        let old = mark("thread-old", "0", "1");
        let snapshot = vec![old.clone()];
        // Nothing new: only an accepted no-op reuses the old record.
        assert_eq!(ledger_pick(&snapshot, &snapshot, false), None);
        assert_eq!(
            ledger_pick(&snapshot, &snapshot, true).as_deref(),
            Some("thread-old")
        );
        assert_eq!(ledger_pick(&[], &snapshot, true), None);
        // A new thread, a new hash or a new timestamp each mark a fresh record.
        for fresh in [
            mark("thread-new", "0", "1"),
            mark("thread-old", "9", "1"),
            mark("thread-old", "0", "2"),
        ] {
            let current = vec![fresh.clone(), old.clone()];
            assert_eq!(
                ledger_pick(&current, &snapshot, false),
                Some(fresh.thread_id.clone()),
                "{fresh:?}"
            );
        }
        // No snapshot (no ledger before the import): the last record wins.
        let current = vec![old.clone(), mark("thread-b", "1", "3")];
        assert_eq!(
            ledger_pick(&current, &[], false).as_deref(),
            Some("thread-b")
        );
    }

    #[test]
    fn import_over_noop_marker_without_ledger_record_is_skipped_noop() {
        let ie = import_env();
        let rec = Recorder::default();
        let run = run_script(script_with(COMPLETION_NOOP), &ie, &rec);
        assert!(
            matches!(
                run.result,
                ImportResult::Failed(TransferFailure::Skipped {
                    reason: SkipReason::NoOp,
                    ..
                })
            ),
            "{:?}",
            run.result
        );
        assert!(rec.trail_has(TrailStage::Classify, "noop", json!(true)));
    }

    #[test]
    fn import_over_empty_completion_without_ledger_record_is_other() {
        let ie = import_env();
        let run = run_script(script_with(COMPLETION_EMPTY), &ie, &Recorder::default());
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::Other { message, .. }) if message.contains("without recording a thread")),
            "{:?}",
            run.result
        );
    }

    #[test]
    fn import_over_legacy_response_without_import_id_uses_ledger() {
        for completion in [json!({}), json!({ "importId": "imp-unrelated" })] {
            let ie = import_env();
            // Recorded under the canonical form while we sent the raw path.
            let canonical = std::fs::canonicalize(&ie.jsonl)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut script = Script::default_success("imp-1", "thread-a");
            ImportEnv::ledger_on_import(&mut script, &ie.home, &canonical, "thread-legacy");
            script.import = Reply::Result(json!({}));
            script.after_import_response = vec![(
                EXTERNAL_AGENT_IMPORT_COMPLETED.to_string(),
                completion.clone(),
            )];
            let rec = Recorder::default();
            let run = run_script(script, &ie, &rec);
            assert_eq!(
                run.result,
                imported("thread-legacy"),
                "completion {completion}"
            );
            assert!(rec.trail_has(TrailStage::Import, "import_id_present", json!(false)));
        }
    }

    #[test]
    fn import_over_late_ledger_flush_is_found() {
        let ie = import_env();
        let home = ie.home.clone();
        let raw = ie.raw_path();
        let mut script = script_with(COMPLETION_EMPTY);
        script.on_import = Some(Box::new(move || {
            let (home, raw) = (home.clone(), raw.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                ImportEnv::write_ledger_in(&home, &raw, "thread-late");
            });
        }));
        let rec = Recorder::default();
        let run = import_with(
            FakeServer::scripted(script),
            &ie,
            &rec,
            Opts {
                window: Duration::from_secs(1),
                ..Opts::default()
            },
        );
        assert_eq!(run.result, imported("thread-late"));
        let lookup = run.finished - rec.at(ProgressPhase::ReadingLedger).unwrap();
        assert!(
            lookup >= Duration::from_millis(100),
            "lookup took {lookup:?}"
        );
    }

    fn assert_import_times_out_in(script: Script, phase: TransferPhase) {
        let ie = import_env();
        let run = import_with(
            FakeServer::scripted(script),
            &ie,
            &Recorder::default(),
            Opts {
                deadline: Duration::from_millis(300),
                ..Opts::default()
            },
        );
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::Timeout { phase: p, .. }) if *p == phase),
            "expected a timeout in {phase:?}, got {:?}",
            run.result
        );
        assert!(
            run.elapsed < Duration::from_millis(1500),
            "took {:?}",
            run.elapsed
        );
        assert_eq!(
            run.handle.teardown_grace(),
            Some(Duration::ZERO),
            "a timeout kills immediately"
        );
    }

    #[test]
    fn import_over_deadline_in_initialize_is_timeout_initialize() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.initialize = Reply::Silent;
        assert_import_times_out_in(script, TransferPhase::Initialize);
    }

    #[test]
    fn import_over_deadline_in_import_is_timeout_import() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.import = Reply::Silent;
        assert_import_times_out_in(script, TransferPhase::Import);
    }

    #[test]
    fn import_over_deadline_in_completion_is_timeout_completion() {
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.clear();
        assert_import_times_out_in(script, TransferPhase::Completion);
    }

    #[test]
    fn import_over_stderr_written_while_alive_is_in_the_failure_tail() {
        let ie = import_env();
        let f = FakeServer::new(|msg, out| {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            match msg.get("method").and_then(Value::as_str) {
                Some("initialize") => {
                    out.stderr("boom: bad auth");
                    out.respond(&id, json!({}));
                }
                Some("externalAgentConfig/import") => {
                    // Let the stderr pump catch up before the failure is judged.
                    std::thread::sleep(Duration::from_millis(100));
                    out.respond_error(&id, -32000, "denied");
                }
                _ => {}
            }
        });
        let run = import_with(f, &ie, &Recorder::default(), Opts::default());
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::ProtocolError { stderr_tail, .. }) if stderr_tail.contains("boom: bad auth")),
            "{:?}",
            run.result
        );
    }

    #[test]
    fn import_over_string_id_server_request_gets_a_32601_reply() {
        let ie = import_env();
        let f = FakeServer::new(|msg, out| {
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            match msg.get("method").and_then(Value::as_str) {
                Some("initialize") => out.respond(&id, json!({})),
                Some("externalAgentConfig/import") => {
                    out.server_request(json!("srv-1"), "item/approval");
                    out.respond(&id, fx(IMPORT_RESPONSE));
                    out.notify(EXTERNAL_AGENT_IMPORT_COMPLETED, fx(COMPLETION_SUCCESS));
                }
                _ => {}
            }
        });
        let run = import_with(f, &ie, &Recorder::default(), Opts::default());
        assert_eq!(run.result, imported("thread-a"));
        let until = Instant::now() + Duration::from_secs(2);
        let reply = loop {
            let found = run
                .handle
                .received()
                .into_iter()
                .find(|v| v.get("id") == Some(&json!("srv-1")));
            match found {
                Some(v) => break v,
                None if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
                None => panic!("no reply to the string-id server request"),
            }
        };
        assert_eq!(reply["error"]["code"], json!(-32601));
    }

    #[test]
    fn import_over_appended_jsonl_mid_import_still_imports() {
        let ie = import_env();
        let jsonl = ie.jsonl.clone();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.on_import = Some(Box::new(move || {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&jsonl)
                .unwrap();
            writeln!(
                f,
                r#"{{"type":"user","message":{{"content":"still typing"}}}}"#
            )
            .unwrap();
        }));
        let run = run_script(script, &ie, &Recorder::default());
        assert_eq!(run.result, imported("thread-a"));
        assert!(std::fs::read_to_string(&ie.jsonl)
            .unwrap()
            .contains("still typing"));
    }

    #[test]
    fn import_over_cancel_while_waiting_returns_cancelled_and_tears_down() {
        let ie = import_env();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.clear();
        let rec = Recorder::default();
        let run = import_with(
            FakeServer::scripted(script),
            &ie,
            &rec,
            Opts {
                cancel_after: Some(Duration::from_millis(100)),
                ..Opts::default()
            },
        );
        assert_eq!(run.result, ImportResult::Cancelled);
        assert!(
            run.elapsed < Duration::from_secs(1),
            "took {:?}",
            run.elapsed
        );
        assert!(rec.saw(ProgressPhase::Cancelling));
        assert_eq!(run.handle.teardown_grace(), Some(Duration::ZERO));
    }

    #[test]
    fn import_over_cancel_during_ledger_poll_returns_cancelled() {
        let ie = import_env();
        let rec = Recorder::default();
        let run = import_with(
            FakeServer::scripted(script_with(COMPLETION_EMPTY)),
            &ie,
            &rec,
            Opts {
                window: Duration::from_secs(10),
                cancel_after: Some(Duration::from_millis(100)),
                ..Opts::default()
            },
        );
        assert_eq!(run.result, ImportResult::Cancelled);
        assert!(
            run.elapsed < Duration::from_millis(1500),
            "took {:?}",
            run.elapsed
        );
        assert!(rec.saw(ProgressPhase::ReadingLedger));
        assert!(rec.saw(ProgressPhase::Cancelling));
        assert_eq!(run.handle.teardown_grace(), Some(Duration::ZERO));
    }

    #[test]
    fn import_over_import_method_not_found_is_codex_too_old() {
        let ie = import_env();
        ie.write_ledger("thread-stale");
        let mut script = Script::default_success("imp-1", "thread-a");
        script.import = Reply::Error(-32601, "Method not found");
        let rec = Recorder::default();
        let run = run_script(script, &ie, &rec);
        assert_eq!(
            run.result,
            ImportResult::Failed(TransferFailure::CodexTooOld {
                version: Some("0.149.0".into()),
                message: UPGRADE_MSG.into(),
                stderr_tail: String::new(),
            })
        );
        assert!(!rec.saw(ProgressPhase::ReadingLedger));
    }

    #[test]
    fn import_over_other_rpc_error_is_protocol_error() {
        let ie = import_env();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.import = Reply::Error(-32000, "boom");
        let run = run_script(script, &ie, &Recorder::default());
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::ProtocolError { message, .. }) if message.contains("-32000") && message.contains("boom")),
            "{:?}",
            run.result
        );
    }

    #[test]
    fn import_over_stdout_eof_with_not_recognized_stderr_is_codex_not_found() {
        let exits_with = |text: &'static str| {
            FakeServer::new(move |msg, out| {
                if msg.get("method").and_then(Value::as_str) == Some("initialize") {
                    out.stderr(text);
                    out.close();
                }
            })
        };
        let ie = import_env();
        let text = "'codex' is not recognized as an internal or external command,";
        let run = import_with(exits_with(text), &ie, &Recorder::default(), Opts::default());
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::CodexNotFound { stderr_tail, .. }) if stderr_tail.contains(text)),
            "{:?}",
            run.result
        );
        let run = import_with(
            exits_with("panic: something else"),
            &ie,
            &Recorder::default(),
            Opts::default(),
        );
        assert!(
            matches!(&run.result, ImportResult::Failed(TransferFailure::ProtocolError { stderr_tail, .. }) if stderr_tail.contains("something else")),
            "{:?}",
            run.result
        );
    }

    #[test]
    fn import_over_initialize_codex_home_is_used_for_the_ledger() {
        // An absolute `codexHome` from `initialize` redirects the ledger lookup.
        let ie = import_env();
        let home_b = ie.tmp.path().join("codex-b");
        std::fs::create_dir_all(&home_b).unwrap();
        let mut script = script_with(COMPLETION_EMPTY);
        ImportEnv::ledger_on_import(&mut script, &home_b, &ie.raw_path(), "thread-b");
        script.initialize =
            Reply::Result(json!({ "codexHome": home_b, "userAgent": "codex-fake" }));
        let rec = Recorder::default();
        let run = run_script(script, &ie, &rec);
        assert_eq!(run.result, imported("thread-b"));
        assert!(rec.trail_has(TrailStage::Import, "codex_home_from", json!("initialize")));
        assert!(rec.trail_has(TrailStage::Import, "user_agent_present", json!(true)));

        // A relative one is ignored: the pre-spawn home is used.
        let ie = import_env();
        let mut script = script_with(COMPLETION_EMPTY);
        ImportEnv::ledger_on_import(&mut script, &ie.home, &ie.raw_path(), "thread-a-home");
        script.initialize = Reply::Result(json!({ "codexHome": "relative/home" }));
        let rec = Recorder::default();
        let run = run_script(script, &ie, &rec);
        assert_eq!(run.result, imported("thread-a-home"));
        assert!(rec.trail_has(TrailStage::Import, "codex_home_from", json!("default")));
        assert!(rec.trail_has(TrailStage::Import, "user_agent_present", json!(false)));
    }

    #[test]
    fn import_over_forwards_progress_notifications() {
        let ie = import_env();
        let mut script = Script::default_success("imp-1", "thread-a");
        script.after_import_response.insert(
            0,
            (
                EXTERNAL_AGENT_IMPORT_PROGRESS.to_string(),
                fx(PROGRESS_PARAMS),
            ),
        );
        let rec = Recorder::default();
        let run = run_script(script, &ie, &rec);
        assert_eq!(run.result, imported("thread-a"));
        assert_eq!(
            rec.phases(),
            [
                ProgressPhase::Initializing,
                ProgressPhase::Importing,
                ProgressPhase::AwaitingCompletion
            ]
        );
        assert!(rec
            .progress
            .lock()
            .unwrap()
            .iter()
            .any(|(p, m, _)| *p == ProgressPhase::AwaitingCompletion
                && m.as_deref() == Some("step 1")));
    }

    // --- Real spawn of a fake `codex` script ----------------------------------
    //
    // These spawn only a script the test wrote into a temp dir, never Codex, and
    // kill only by the pids they spawned.

    /// A `CodexEnv` for the fake script in `dir`: an explicit `CODEX_HOME` and the
    /// temp dir prepended to `PATH`.
    #[allow(clippy::disallowed_methods)] // a test reads its own environment
    fn smoke_env(dir: &Path, exe: &Path) -> CodexEnv {
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let sep = if cfg!(windows) { ';' } else { ':' };
        let base = std::env::var("PATH").unwrap_or_default();
        CodexEnv {
            exe: exe.to_string_lossy().into_owned(),
            exe_source: crate::transfer::codex_env::ExeSource::Configured,
            path: Some(format!("{}{sep}{base}", dir.display())),
            codex_home: home,
            codex_home_source: CodexHomeSource::EnvVar,
            version: None,
        }
    }

    /// The three protocol lines the fake script answers with.
    fn smoke_lines(home: &Path) -> (String, String, String) {
        let init =
            json!({ "id": 1, "result": { "codexHome": home, "userAgent": "codex-smoke/0.0" } });
        let resp = json!({ "id": 2, "result": { "importId": "imp-1" } });
        let done = json!({
            "method": EXTERNAL_AGENT_IMPORT_COMPLETED,
            "params": {
                "importId": "imp-1",
                "itemTypeResults": [{ "itemType": "SESSIONS", "successes": [{ "target": "thread-smoke" }], "failures": [] }]
            }
        });
        (init.to_string(), resp.to_string(), done.to_string())
    }

    /// Spawn the fake, import over it, and check the result, the child's
    /// environment and a quick teardown.
    fn assert_smoke_import(dir: &Path, env: &CodexEnv) {
        let jsonl = dir.join("sess-1.jsonl");
        std::fs::write(&jsonl, "{}\n").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let mut server = AppServer::spawn(
            env,
            &cwd,
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(60),
        )
        .expect("spawn the fake codex");
        let noop_progress = |_: ProgressPhase, _: Option<String>| {};
        let noop_trail = |_: TrailStage, _: Value| {};
        let ctx = ImportCtx {
            cwd: &cwd,
            jsonl: &jsonl,
            env,
            ledger_window: Duration::from_millis(100),
            ledger_poll: Duration::from_millis(20),
            progress: &noop_progress,
            trail: &noop_trail,
        };
        let result = import_over(&mut server, &ctx);
        assert_eq!(
            result,
            imported("thread-smoke"),
            "tail: {}",
            server.stderr_tail()
        );
        let want_home = format!("CODEX_HOME={}", env.codex_home.display());
        let want_path = format!("PATH={}", dir.display());
        let until = Instant::now() + Duration::from_secs(5);
        while !(server.stderr_tail().contains(&want_home)
            && server.stderr_tail().contains(&want_path))
            && Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let tail = server.stderr_tail();
        assert!(tail.contains(&want_home), "tail: {tail}");
        assert!(tail.contains(&want_path), "tail: {tail}");
        let start = Instant::now();
        drop(server);
        assert!(
            start.elapsed() < TEARDOWN_GRACE,
            "the fake exits on stdin EOF; teardown took {:?}",
            start.elapsed()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "spawns a CLI-named fake through cmd and powershell; opt-in only"]
    fn real_spawn_smoke_windows() {
        let has_powershell = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !has_powershell {
            eprintln!("skipping real_spawn_smoke_windows: powershell is not on PATH");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = PathBuf::from(keitora_tasks::strip_extended_prefix_str(
            &dir.to_string_lossy(),
        ));
        let cmd_path = dir.join("fake_codex.cmd");
        let env = smoke_env(&dir, &cmd_path);
        let (init, resp, done) = smoke_lines(&env.codex_home);
        std::fs::write(
            &cmd_path,
            "@echo off\r\npowershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"%~dp0fake_codex.ps1\" %*\r\n",
        )
        .unwrap();
        let ps1 = r#"$out = [Console]::OpenStandardOutput()
$err = [Console]::OpenStandardError()
function Emit($stream, [string]$text) {
  $bytes = [System.Text.Encoding]::UTF8.GetBytes($text + "`n")
  $stream.Write($bytes, 0, $bytes.Length)
  $stream.Flush()
}
Emit $err ("env CODEX_HOME=" + $env:CODEX_HOME)
Emit $err ("env PATH=" + $env:PATH)
while ($true) {
  $line = [Console]::In.ReadLine()
  if ($null -eq $line) { break }
  if ($line.Contains('"method":"initialize"')) { Emit $out '<INIT>' }
  elseif ($line.Contains('"method":"externalAgentConfig/import"')) { Emit $out '<RESP>'; Emit $out '<DONE>' }
}
"#
        .replace("<INIT>", &init)
        .replace("<RESP>", &resp)
        .replace("<DONE>", &done);
        std::fs::write(dir.join("fake_codex.ps1"), ps1).unwrap();
        assert_smoke_import(&dir, &env);
    }

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A `/bin/sh` fake that answers the protocol, then runs `after_eof`.
    #[cfg(unix)]
    fn protocol_script(home: &Path, prelude: &str, after_eof: &str) -> String {
        let (init, resp, done) = smoke_lines(home);
        format!(
            "#!/bin/sh\n{prelude}\nwhile IFS= read -r line; do\n  case \"$line\" in\n    *'\"method\":\"initialize\"'*) printf '%s\\n' '{init}' ;;\n    *'\"method\":\"externalAgentConfig/import\"'*) printf '%s\\n' '{resp}' '{done}' ;;\n  esac\ndone\n{after_eof}\n"
        )
    }

    /// Read a pid the script wrote to `path`, waiting up to 5 s for it.
    #[cfg(unix)]
    fn read_pid(path: &Path) -> u32 {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(pid) = std::fs::read_to_string(path)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
            {
                return pid;
            }
            assert!(Instant::now() < until, "no pid in {}", path.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait up to `within` for `pid` to be gone.
    #[cfg(unix)]
    fn gone_within(pid: u32, within: Duration) -> bool {
        let until = Instant::now() + within;
        while crate::platform::process_is_alive(pid) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    #[cfg(unix)]
    #[test]
    fn real_spawn_smoke_unix() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = dir.join("fake_codex");
        let env = smoke_env(&dir, &exe);
        write_script(
            &exe,
            &protocol_script(
                &env.codex_home,
                "echo \"env CODEX_HOME=$CODEX_HOME\" >&2\necho \"env PATH=$PATH\" >&2",
                "exit 0",
            ),
        );
        assert_smoke_import(&dir, &env);
    }

    #[cfg(unix)]
    #[test]
    fn real_spawn_normal_finish_returns_before_teardown_unix() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = dir.join("fake_codex");
        let env = smoke_env(&dir, &exe);
        let pid_file = dir.join("pid");
        // Answers the protocol, then ignores stdin EOF.
        write_script(
            &exe,
            &protocol_script(
                &env.codex_home,
                &format!("echo $$ > '{}'", pid_file.display()),
                "sleep 60",
            ),
        );
        let home = dir.join("user-home");
        let projects = home.join(".claude").join("projects").join("enc");
        std::fs::create_dir_all(&projects).unwrap();
        let jsonl = projects.join("sess-1.jsonl");
        std::fs::write(&jsonl, "{}\n").unwrap();
        let start = Instant::now();
        let result = run_claude_import_with(
            &env,
            &dir.to_string_lossy(),
            &jsonl,
            Arc::new(AtomicBool::new(false)),
            &|_, _| {},
            &|_, _| {},
            ImportKnobs {
                home: Some(home),
                deadline: Instant::now() + Duration::from_secs(30),
                ledger_window: Duration::from_millis(100),
                ledger_poll: Duration::from_millis(20),
                client_version: env!("CARGO_PKG_VERSION"),
            },
        );
        let elapsed = start.elapsed();
        assert_eq!(result, imported("thread-smoke"));
        assert!(
            elapsed < Duration::from_secs(2),
            "the grace period runs after the result; took {elapsed:?}"
        );
        let pid = read_pid(&pid_file);
        assert!(
            gone_within(pid, Duration::from_secs(8)),
            "the detached teardown kills the child after the grace period"
        );
    }

    #[cfg(unix)]
    #[test]
    fn real_spawn_teardown_kills_a_hung_child_unix() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = dir.join("fake_codex");
        let env = smoke_env(&dir, &exe);
        let pid_file = dir.join("pid");
        let child_file = dir.join("grandchild");
        write_script(
            &exe,
            &format!(
                "#!/bin/sh\necho $$ > '{}'\nsleep 60 &\necho $! > '{}'\nsleep 60\n",
                pid_file.display(),
                child_file.display()
            ),
        );
        let server = AppServer::spawn(
            &env,
            &dir.to_string_lossy(),
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(30),
        )
        .expect("spawn the fake codex");
        let pid = read_pid(&pid_file);
        let grandchild = read_pid(&child_file);
        let mut server = server;
        server.abort();
        let start = Instant::now();
        drop(server);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "took {:?}",
            start.elapsed()
        );
        assert!(
            gone_within(pid, Duration::from_secs(2)),
            "child {pid} survived"
        );
        assert!(
            gone_within(grandchild, Duration::from_secs(2)),
            "grandchild {grandchild} survived the group kill"
        );
    }
}
