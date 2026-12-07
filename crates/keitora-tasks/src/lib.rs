//! Keitora task store — the canonical task-DB library shared by the `keitora` CLI and
//! the app. Backed by SQLite via rusqlite (bundled).
//!
//! The store implements a small, proven task-tracking model: atomic `claim`
//! (TOCTOU-safe), dependency gating with cycle detection, and `done` reporting
//! newly-unblocked tasks.

mod backend;
pub mod codex_trust;
mod config;
pub mod config_edit;
pub mod digest;
mod discovery;
pub mod dispatch;
mod drive;
mod drive_store;
pub mod existing;
mod factory;
pub mod git;
mod github;
mod home;
mod hook_event;
pub mod hook_log;
// the guard compares the test's environment and the OS folders with the roots it is given
#[allow(clippy::disallowed_methods)]
mod live_guard;
mod local_store;
mod migration;
mod model;
pub mod path_key;
mod registration;
mod registry_lossless;
mod roots;
pub mod rules;
mod spawn;
mod sqlite_backend;
pub mod status_store;
#[cfg(any(test, feature = "live-path-guard"))]
#[allow(clippy::disallowed_methods)] // a test-only helper that sets and restores variables
pub mod test_env;
pub mod transcript;

#[cfg(test)]
pub(crate) mod backend_tests;

pub use backend::{
    BackendError, BackendResult, BoardSnapshot, ClaimOutcome, Consistency, DoneOutcome,
    Reservation, ReserveOutcome, TaskBackend,
};
pub use codex_trust::{codex_project_trust, read_codex_project_trust, ProjectTrust};
pub use config::{
    canonical_key, classify_worktree, current_worktree, current_worktree_in, effective_config,
    git_toplevel, is_safe_session_id, project_provider, project_provider_mut, quick_project_name,
    resolve, resolve_autonomy, resolve_cli, resolve_keitora_path, resolve_provider_path,
    resolve_skip_permissions, short_path, stamp_from_registry, strip_extended_prefix_str,
    unreserved_project_name, user_provider, user_provider_mut, write_atomic, CliConfig, CliKind,
    Config, DiffBase, DispatchConfig, FieldIntent, HerdrPtyConfig, ProjectConfig, ProjectMeta,
    ProjectRef, ProjectSettingsPatch, ProviderConfig, ProviderIds, ProviderSpec, PtyConfig,
    RecoveryConfig, ResolveError, TaskConfig, UpdatesConfig, UserConfig, WorktreeEntry, CLI_COUNT,
    CONFIG_HOME_ENV, RESERVED_PROJECT_NAME,
};
pub use config_edit::{
    check_days, clean_dispatch_steps, normalize_worktrees_dir, remove_project_from_registry_at,
    set_archive_days, set_dispatch_steps, set_dispatch_steps_codex, set_log_retention_days,
    set_project_claude_path, set_project_codex_path, set_project_dispatch_steps,
    set_project_provider_path, set_user_claude_path_at, set_user_codex_path_at,
    set_user_provider_path_at, set_worktrees_dir, write_project_settings, ProviderWrite,
};
pub use discovery::{
    create_registered_worktree, create_worktree, discover_worktrees, repair_project_worktree_paths,
    set_project_worktrees_at, set_registered_worktrees_at,
};
pub use drive::{
    truncate_bytes, truncate_chars, Baseline, Delivery, Drive, DriveBind, DrivePrompt,
    DriveRequest, DriveTurn, NewDrivePrompt, NewDriveTurn, PromptDecision, SessionReply,
    DRIVE_CONFIRM_MAX_AGE_SECS, DRIVE_DDL, DRIVE_DEFAULT_ESCALATE_AFTER_S,
    DRIVE_ESCALATE_AFTER_MAX_S, DRIVE_ESCALATE_AFTER_MIN_S, DRIVE_HOOK_TIMEOUT_S,
    DRIVE_PERMISSION_INPUT_MAX, DRIVE_PROMPT_KINDS, DRIVE_PROMPT_STALE_SLACK_S,
    DRIVE_PROMPT_STATUSES, DRIVE_QUESTION_INPUT_MAX, DRIVE_READ_LINES_DEFAULT,
    DRIVE_READ_LINES_MAX, DRIVE_READ_RESULT_MAX, DRIVE_REQUEST_KINDS, DRIVE_REQUEST_MAX_AGE_SECS,
    DRIVE_REQUEST_OUTCOMES, DRIVE_REQUEST_STATUSES, DRIVE_RETENTION_SECS, DRIVE_SEND_TEXT_MAX,
    DRIVE_STALL_NO_ACTIVITY_S, DRIVE_SUMMARY_MAX, DRIVE_TURNS_DDL, DRIVE_TURNS_KEEP_PER_WORKTREE,
    DRIVE_TURNS_RETENTION_DAYS, DRIVE_TURN_CLAUSES, DRIVE_TURN_KINDS, DRIVE_TURN_OUTCOMES,
    DRIVE_TURN_REPLY_SOURCES, DRIVE_TURN_SIGNALS, SESSION_REPLY_MAX,
};
pub use factory::open_backend;
pub use home::{is_blank, unusable_reason, usable_override, KEITORA_HOME_ENV};
pub use hook_event::{HookEvent, HookReply};
pub use hook_log::{HookLogLevel, HookLogLine};
pub use live_guard::{
    allow_live_paths, enforce as enforce_override, guard_armed, live_homes, os_profile,
};
pub use local_store::{LocalStore, ResumeRow};
pub use migration::{find_legacy_config, legacy_migration_paths, migrate_legacy};
pub use model::{
    ActiveTask, DepNode, DispatchLogEntry, DispatchRequest, ListFilter, LogEntry, ResolvedWorktree,
    Task, TaskUpdate, TaskWithDeps, WorktreeCandidate, WorktreeSession, WorktreeStatus,
    DISPATCH_REQUEST_OUTCOMES, DISPATCH_REQUEST_STATUSES, PRIORITIES, SESSION_STATES, STATUSES,
    TASK_DETAIL_LOG_LIMIT,
};
pub use registration::{register_checked, registered_name, registration_for, Registration};
pub use registry_lossless::{
    registry_round_trips_at, try_update_shared_at, try_update_shared_at_with, REGISTRY_CHANGED,
};
pub use roots::PathRoots;
#[cfg(any(test, feature = "live-path-guard"))]
pub use roots::TempRoots;
pub use spawn::{extra_path_dirs, prepend_path_dirs, SpawnPathSlot, USUAL_TOOL_DIRS};
#[cfg(unix)]
pub use spawn::{set_unix_spawn_path, unix_spawn_path_slot};
pub use sqlite_backend::SqliteBackend;
pub use status_store::{
    age_text, clock_text, freshness, no_live_writer, now_ms, overlay_sessions, sqlite_utc_to_ms,
    AppProject, AppProjectTouch, Beat, EngineRead, FindingKey, FindingRow, FindingWrite, Freshness,
    LeaseOutcome, ProjectStatus, StatusReader, StatusSession, StatusWriter, WriterIdentity,
    WriterOpen, WriterRow, HERDR_LINKS, LEASE_STALE_MS, PRESENCE_TOUCH_LAG_MS, STATUS_DDL,
    STATUS_FRESH_MS, STATUS_SCHEMA_VERSION,
};

use rusqlite::Row;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Config(String),
    #[error("task #{0} not found")]
    NotFound(i64),
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn row_to_dispatch_log_entry(row: &Row) -> rusqlite::Result<DispatchLogEntry> {
    Ok(DispatchLogEntry {
        id: row.get(0)?,
        task_id: row.get(1)?,
        worktree: row.get(2)?,
        decision: row.get(3)?,
        rationale: row.get(4)?,
        created_at: row.get(5)?,
    })
}

pub(crate) fn row_to_task(row: &Row) -> rusqlite::Result<Task> {
    let tags_str: String = row.get("tags")?;
    let tags: Vec<String> = serde_json::from_str(&tags_str).unwrap_or_default();
    Ok(Task {
        id: row.get("id")?,
        title: row.get("title")?,
        description: row.get("description")?,
        status: row.get("status")?,
        priority: row.get("priority")?,
        assigned_to: row.get("assigned_to")?,
        created_by: row.get("created_by")?,
        tags,
        branch: row.get("branch")?,
        pr_url: row.get("pr_url")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

#[cfg(test)]
mod no_environment_reads {
    use std::path::{Path, PathBuf};

    /// Calls that read the process environment or the OS folders. The library takes all
    /// of them from the [`PathRoots`](crate::PathRoots) and values its caller passes.
    const FORBIDDEN: &[&str] = &[
        "env::var",
        "var_os",
        "env::vars",
        "home_dir",
        "config_dir",
        "data_local_dir",
        "data_dir",
    ];

    /// Files allowed to read the environment: the live-path guard compares a test's
    /// environment with the roots it is given, and the test-env helper sets variables.
    fn exempt(path: &Path) -> bool {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        name == "live_guard.rs" || name == "test_env.rs" || name.ends_with("tests.rs")
    }

    /// The library part of a source file: everything before its inline test module, with
    /// `//` comments dropped.
    fn library_lines(src: &str) -> Vec<(usize, &str)> {
        let lines: Vec<&str> = src.lines().collect();
        let mut end = lines.len();
        for (i, line) in lines.iter().enumerate() {
            if line.trim() != "#[cfg(test)]" {
                continue;
            }
            let item = lines[i + 1..]
                .iter()
                .find(|l| !l.trim_start().starts_with("#["))
                .map(|l| l.trim())
                .unwrap_or("");
            let inline_mod = item.ends_with('{')
                && (item.starts_with("mod ") || item.contains(" mod "))
                && !item.contains("fn ");
            if inline_mod {
                end = i;
                break;
            }
        }
        lines[..end]
            .iter()
            .enumerate()
            .map(|(i, l)| (i + 1, l.split("//").next().unwrap_or("")))
            .collect()
    }

    fn violations(src: &str) -> Vec<(usize, &'static str)> {
        library_lines(src)
            .into_iter()
            .flat_map(|(n, line)| {
                FORBIDDEN
                    .iter()
                    .filter(move |call| line.contains(**call))
                    .map(move |call| (n, *call))
            })
            .collect()
    }

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn no_library_code_reads_the_environment() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 20, "the scan found the crate's sources");
        let found: Vec<String> = files
            .iter()
            .filter(|p| !exempt(p))
            .flat_map(|p| {
                let text = std::fs::read_to_string(p).unwrap();
                violations(&text)
                    .into_iter()
                    .map(|(n, call)| format!("{}:{n}: {call}", p.display()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(
            found.is_empty(),
            "library code reads the environment:\n{}",
            found.join("\n")
        );
    }

    #[test]
    fn the_scan_flags_a_read_before_the_tests_and_ignores_comments_and_tests() {
        let planted = concat!(
            "fn a() { let _ = std::env::",
            "var_os(\"X\"); }\n",
            "// dirs::config_",
            "dir() in a comment\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    fn b() { dirs::home_",
            "dir(); }\n",
            "}\n",
        );
        assert_eq!(violations(planted), vec![(1, "env::var"), (1, "var_os")]);
        let gated_fn = concat!(
            "#[cfg(test)]\n",
            "fn helper() {}\n",
            "fn c() { dirs::data_",
            "dir(); }\n"
        );
        assert_eq!(
            violations(gated_fn),
            vec![(3, "data_dir")],
            "a gated fn does not end the scan"
        );
    }
}
