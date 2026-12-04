//! The transfer as steps. Each step is sync, takes everything it touches as a
//! parameter and reads nothing ambient, so every host's flow ([`super::flow`])
//! composes the same steps.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::codex_env::{resolve_codex_env, CodexEnv, CodexEnvProbe};
use super::handoff::{format_handoff_prompt, handoff_summary_path, write_handoff_summary};
use super::import::{run_import_spawned, ImportKnobs, ImportResult, ProgressFn, TrailFn};
use super::seams::{CodexLauncher, PaneControl, PaneError, TransferHome, VettedExe};
use super::transcript::{confirmed_claude_jsonl, find_live_claude_jsonl};
use super::{
    progress_payload, HandoffSummary, ProgressPhase, TransferFailure, IMPORT_DEADLINE, LEDGER_POLL,
    LEDGER_WINDOW, TRANSFER_PROGRESS,
};
use crate::session::SessionKey;
use crate::EmitSink;

/// How long to wait for a killed Codex session to actually exit (dropping its
/// thread-store writer lock) before giving up.
pub const WRITER_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
/// Poll cadence while waiting for the killed session to drop out of the live-set.
pub const WRITER_RELEASE_POLL: Duration = Duration::from_millis(100);
/// Submit delay for the handoff injection: the text is written, then this pause,
/// then the terminating `\r` (dispatch's own delay).
pub const HANDOFF_SUBMIT_DELAY_MS: u32 = 60;

/// Resolve the Codex executable, `PATH` and `CODEX_HOME`; never probes the version.
pub fn resolve_env(probe: &CodexEnvProbe<'_>) -> Result<CodexEnv, String> {
    resolve_codex_env(probe)
}

/// The import result when no Codex environment resolved.
pub fn not_found(message: String) -> ImportResult {
    ImportResult::Failed(TransferFailure::CodexNotFound {
        message,
        stderr_tail: String::new(),
    })
}

/// `env` with the launcher's `codex --version` filled in.
pub fn probe_version(
    l: &dyn CodexLauncher,
    exe: &VettedExe,
    env: CodexEnv,
    home: &TransferHome,
) -> CodexEnv {
    let version = l.version(exe, &env, home);
    env.with_version(version)
}

/// The transcript the user confirmed, validated as this worktree's.
pub fn confirm_transcript(home: &TransferHome, cwd: &Path, jsonl: &str) -> Result<PathBuf, String> {
    confirmed_claude_jsonl(&home.claude_projects, cwd, Path::new(jsonl))
}

/// The confirmed transcript, else the worktree's live one; none found is the
/// import's `SessionNotDetected`.
pub fn pick_transcript(
    home: &TransferHome,
    cwd: &Path,
    confirmed: Option<PathBuf>,
) -> Result<PathBuf, ImportResult> {
    match confirmed {
        Some(path) => Ok(path),
        None => find_live_claude_jsonl(&home.claude_projects, cwd).map_err(|message| {
            ImportResult::Failed(TransferFailure::SessionNotDetected {
                message,
                stderr_tail: String::new(),
            })
        }),
    }
}

/// The live Claude -> Codex import: preflight, spawn through `l`, handshake (the
/// reported Codex home checked by `home.contain`), import, judgement. Blocking.
/// `client_version` is the host's version, sent in the handshake.
#[allow(clippy::too_many_arguments)]
pub fn run_import(
    l: &dyn CodexLauncher,
    exe: &VettedExe,
    home: &TransferHome,
    env: &CodexEnv,
    cwd: &str,
    jsonl: &Path,
    client_version: &'static str,
    cancel: Arc<AtomicBool>,
    progress: &ProgressFn<'_>,
    trail: &TrailFn<'_>,
) -> ImportResult {
    let deadline = Instant::now() + IMPORT_DEADLINE;
    let knobs = ImportKnobs {
        home: home.user_home.clone(),
        deadline,
        ledger_window: LEDGER_WINDOW,
        ledger_poll: LEDGER_POLL,
        client_version,
    };
    run_import_spawned(
        env,
        cwd,
        jsonl,
        progress,
        trail,
        knobs,
        &|reported| home.contain(reported),
        || l.spawn_app_server(exe, env, home, cwd, cancel, deadline),
    )
}

/// Kill the worktree's live session and wait until it is gone. The kill is
/// generation-gated, so the live generation is read first; nothing live means
/// nothing holds the thread. Bounded by `timeout`, polled every `poll`.
pub fn release_session(
    panes: &dyn PaneControl,
    key: &SessionKey,
    timeout: Duration,
    poll: Duration,
) -> Result<(), String> {
    let gen = panes
        .live_gen(key)
        .map_err(|e| format!("list daemon sessions before Codex handoff: {e}"))?;
    let Some(gen) = gen else {
        // Nothing live for this key — no interactive writer to release.
        return Ok(());
    };
    panes
        .kill(key, gen)
        .map_err(|e| format!("kill live Codex session on `{}`: {e}", key.worktree))?;

    let deadline = Instant::now() + timeout;
    while panes.is_live(key) {
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for the live Codex session on `{}` to exit before summarizing",
                key.worktree
            ));
        }
        std::thread::sleep(poll);
    }
    Ok(())
}

/// The scratch dir, created when missing.
fn ensure_scratch(home: &TransferHome) -> Result<&Path, String> {
    let dir = home.scratch.as_path();
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    Ok(dir)
}

/// The Codex -> Claude handoff summary. Best effort: once the session is released
/// the move is committed, so a summary Codex can't produce (usage limit, auth)
/// becomes [`HandoffSummary::unavailable`].
pub fn summarize(
    l: &dyn CodexLauncher,
    exe: &VettedExe,
    home: &TransferHome,
    env: &CodexEnv,
    cwd: &str,
    resume: Option<&str>,
) -> HandoffSummary {
    let summary = ensure_scratch(home).and_then(|_| l.run_summary(exe, env, home, cwd, resume));
    summary.unwrap_or_else(|e| {
        log::warn!("codex→claude handoff summary unavailable: {e}");
        HandoffSummary::unavailable(&e)
    })
}

/// Write the handoff summary where [`inject`] reads it.
pub fn write_handoff(
    home: &TransferHome,
    project: &str,
    worktree: &str,
    s: &HandoffSummary,
) -> Result<(), String> {
    write_handoff_summary(ensure_scratch(home)?, project, worktree, s)
}

/// Why [`inject`] typed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectError {
    /// The prompt is over the caller's limit; the handoff file is kept.
    TooLong,
    /// The pane refused or failed the write; the handoff file is kept.
    Pane(PaneError),
    /// Reading or parsing the handoff file.
    Other(String),
}

impl std::fmt::Display for InjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InjectError::TooLong => f.write_str("the handoff summary is too long to type"),
            InjectError::Pane(e) => write!(f, "{e}"),
            InjectError::Other(m) => f.write_str(m),
        }
    }
}

/// Type the pending handoff summary into the worktree's session as one line, then
/// remove the file (best effort) so a retry can't type it twice. `Ok(false)`: no
/// handoff is pending. `max_len` caps the prompt's length in bytes; `None` types
/// any length.
pub fn inject(
    home: &TransferHome,
    panes: &dyn PaneControl,
    key: &SessionKey,
    max_len: Option<usize>,
) -> Result<bool, InjectError> {
    let scratch = ensure_scratch(home).map_err(InjectError::Other)?;
    let path =
        handoff_summary_path(scratch, &key.project, &key.worktree).map_err(InjectError::Other)?;
    if !path.exists() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| InjectError::Other(format!("read handoff {}: {e}", path.display())))?;
    let summary: HandoffSummary = serde_json::from_str(&text)
        .map_err(|e| InjectError::Other(format!("parse handoff {}: {e}", path.display())))?;
    let prompt = format_handoff_prompt(&summary);
    if max_len.is_some_and(|max| prompt.len() > max) {
        return Err(InjectError::TooLong);
    }
    panes
        .write_line(key, &prompt, HANDOFF_SUBMIT_DELAY_MS)
        .map_err(InjectError::Pane)?;
    // Best-effort cleanup: if this fails, the file just survives for a retry to
    // pick up (a manual re-inject is a mild annoyance, not silent data loss).
    let _ = std::fs::remove_file(&path);
    Ok(true)
}

/// Emits `transfer://progress` for one transfer through an [`EmitSink`].
/// `elapsed_ms` counts from the registry's begin: `base_ms` (the guard's elapsed
/// time when this was made) plus the time since.
#[derive(Clone)]
pub struct SinkProgress {
    sink: Arc<dyn EmitSink>,
    project: String,
    worktree: String,
    base_ms: u64,
    since: Instant,
}

impl SinkProgress {
    pub fn new(sink: Arc<dyn EmitSink>, project: &str, worktree: &str, base_ms: u64) -> Self {
        SinkProgress {
            sink,
            project: project.to_string(),
            worktree: worktree.to_string(),
            base_ms,
            since: Instant::now(),
        }
    }

    pub fn emit(&self, phase: ProgressPhase, message: Option<String>) {
        let payload = progress_payload(
            &self.project,
            &self.worktree,
            phase,
            message,
            self.base_ms + self.since.elapsed().as_millis() as u64,
        );
        if let Ok(v) = serde_json::to_value(&payload) {
            self.sink.emit(TRANSFER_PROGRESS, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::seams::ChildEnv;
    use crate::transfer::ResumeRecord;
    use std::sync::Mutex;

    /// Records every call; `live` is the session's generation while it runs.
    #[derive(Default)]
    struct Panes {
        calls: Mutex<Vec<String>>,
        live: Mutex<Option<u64>>,
        list_err: Option<PaneError>,
        write_err: Option<PaneError>,
        /// `is_live` keeps answering true (a session that never exits).
        stuck: bool,
    }

    impl Panes {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn record(&self, c: impl Into<String>) {
            self.calls.lock().unwrap().push(c.into());
        }
    }

    impl PaneControl for Panes {
        fn is_terminated(&self, _: &SessionKey) -> bool {
            self.record("is_terminated");
            false
        }
        fn live_gen(&self, _: &SessionKey) -> Result<Option<u64>, PaneError> {
            self.record("live_gen");
            match &self.list_err {
                Some(e) => Err(e.clone()),
                None => Ok(*self.live.lock().unwrap()),
            }
        }
        fn kill(&self, _: &SessionKey, gen: u64) -> Result<(), PaneError> {
            self.record(format!("kill {gen}"));
            if !self.stuck {
                *self.live.lock().unwrap() = None;
            }
            Ok(())
        }
        fn is_live(&self, _: &SessionKey) -> bool {
            self.record("is_live");
            self.live.lock().unwrap().is_some()
        }
        fn write_line(&self, _: &SessionKey, text: &str, delay: u32) -> Result<(), PaneError> {
            self.record(format!("write_line {delay} {text}"));
            match &self.write_err {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn set_resume_record(&self, _: &SessionKey, rec: ResumeRecord) -> Result<(), PaneError> {
            self.record(format!("resume {rec:?}"));
            Ok(())
        }
    }

    fn key() -> SessionKey {
        SessionKey {
            project: "proj".into(),
            worktree: "alpha".into(),
        }
    }

    fn home(dir: &Path) -> TransferHome {
        TransferHome::new(
            dir.join("keitora.toml"),
            dir.join("user").join(".claude").join("projects"),
            Some(dir.join("user")),
            dir.join("scratch"),
            ChildEnv::Inherit,
        )
    }

    fn summary(goal: &str) -> HandoffSummary {
        HandoffSummary {
            goal: goal.into(),
            key_decisions: vec![],
            next_steps: vec![],
            open_files: vec![],
            notes: String::new(),
        }
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn release_reads_the_generation_kills_it_then_waits() {
        let panes = Panes::default();
        *panes.live.lock().unwrap() = Some(9);
        release_session(&panes, &key(), 50 * MS, MS).unwrap();
        assert_eq!(panes.calls(), vec!["live_gen", "kill 9", "is_live"]);
    }

    #[test]
    fn release_without_a_live_session_kills_nothing() {
        let panes = Panes::default();
        release_session(&panes, &key(), 50 * MS, MS).unwrap();
        assert_eq!(panes.calls(), vec!["live_gen"]);
    }

    #[test]
    fn release_errors_keep_their_text() {
        let panes = Panes {
            list_err: Some(PaneError::Failed("not connected".into())),
            ..Panes::default()
        };
        assert_eq!(
            release_session(&panes, &key(), 50 * MS, MS),
            Err("list daemon sessions before Codex handoff: not connected".to_string())
        );
        let panes = Panes {
            stuck: true,
            ..Panes::default()
        };
        *panes.live.lock().unwrap() = Some(1);
        assert_eq!(
            release_session(&panes, &key(), 20 * MS, MS),
            Err("timed out waiting for the live Codex session on `alpha` to exit before summarizing"
                .to_string())
        );
    }

    #[test]
    fn pick_without_a_transcript_is_session_not_detected() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home(tmp.path());
        let confirmed = tmp.path().join("x.jsonl");
        assert_eq!(
            pick_transcript(&h, tmp.path(), Some(confirmed.clone())),
            Ok(confirmed)
        );
        match pick_transcript(&h, tmp.path(), None) {
            Err(ImportResult::Failed(TransferFailure::SessionNotDetected { message, .. })) => {
                assert!(message.contains("no Claude sessions found"), "{message}")
            }
            other => panic!("expected SessionNotDetected, got {other:?}"),
        }
    }

    #[test]
    fn inject_removes_the_file_after_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home(tmp.path());
        let k = key();
        write_handoff(&h, &k.project, &k.worktree, &summary("ship it")).unwrap();
        let panes = Panes::default();
        assert_eq!(inject(&h, &panes, &k, None), Ok(true));
        let calls = panes.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].starts_with(
            "write_line 60 Resuming from a Codex session handoff summary. Goal: ship it."
        ));
        let path = handoff_summary_path(&h.scratch, &k.project, &k.worktree).unwrap();
        assert!(!path.exists());
        // Nothing left to type.
        assert_eq!(inject(&h, &panes, &k, None), Ok(false));
    }

    #[test]
    fn inject_without_a_file_is_false() {
        let tmp = tempfile::tempdir().unwrap();
        let panes = Panes::default();
        assert_eq!(inject(&home(tmp.path()), &panes, &key(), None), Ok(false));
        assert!(panes.calls().is_empty());
    }

    #[test]
    fn inject_keeps_the_file_when_too_long() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home(tmp.path());
        let k = key();
        write_handoff(&h, &k.project, &k.worktree, &summary(&"x".repeat(100))).unwrap();
        let panes = Panes::default();
        assert_eq!(inject(&h, &panes, &k, Some(64)), Err(InjectError::TooLong));
        assert!(panes.calls().is_empty());
        let path = handoff_summary_path(&h.scratch, &k.project, &k.worktree).unwrap();
        assert!(path.exists());
        // Under the limit it types.
        assert_eq!(inject(&h, &panes, &k, Some(8 * 1024)), Ok(true));
    }

    #[test]
    fn inject_keeps_the_file_when_the_pane_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home(tmp.path());
        let k = key();
        write_handoff(&h, &k.project, &k.worktree, &summary("g")).unwrap();
        let refused = PaneError::Refused("the agent in @alpha isn't running".into());
        let panes = Panes {
            write_err: Some(refused.clone()),
            ..Panes::default()
        };
        assert_eq!(
            inject(&h, &panes, &k, None),
            Err(InjectError::Pane(refused))
        );
        let path = handoff_summary_path(&h.scratch, &k.project, &k.worktree).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn inject_reports_an_unreadable_handoff_with_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let h = home(tmp.path());
        let k = key();
        std::fs::create_dir_all(&h.scratch).unwrap();
        let path = handoff_summary_path(&h.scratch, &k.project, &k.worktree).unwrap();
        std::fs::write(&path, "not json").unwrap();
        match inject(&h, &Panes::default(), &k, None) {
            Err(InjectError::Other(m)) => {
                assert!(
                    m.starts_with(&format!("parse handoff {}: ", path.display())),
                    "{m}"
                )
            }
            other => panic!("expected a parse error, got {other:?}"),
        }
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, serde_json::Value)>>);
    impl EmitSink for Recorder {
        fn emit(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_string(), payload));
        }
    }

    #[test]
    fn sink_progress_emits_the_progress_payload() {
        let rec = Arc::new(Recorder::default());
        let p = SinkProgress::new(rec.clone(), "proj", "alpha", 1000);
        p.emit(ProgressPhase::Persisting, Some("m".into()));
        let got = rec.0.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        let (event, payload) = &got[0];
        assert_eq!(event, TRANSFER_PROGRESS);
        assert_eq!(payload["project"], "proj");
        assert_eq!(payload["worktree"], "alpha");
        assert_eq!(payload["phase"], "persisting");
        assert_eq!(payload["message"], "m");
        assert!(payload["elapsedMs"].as_u64().unwrap() >= 1000);
        assert_eq!(payload["deadlineMs"], IMPORT_DEADLINE.as_millis() as u64);
    }
}
