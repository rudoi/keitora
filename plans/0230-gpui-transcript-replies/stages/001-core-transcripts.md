# 001: the transcript reader in core

## Goal
One transcript reader, in `keitora_core::status::transcripts`, used by the desktop app unchanged and ready for the
preview. No behaviour change.

## Implementation (proposal: scope 1–2, "The core module", "The time budget", Q3, Q4)
- **Move** the body of `src-tauri/src/transcript.rs:22-555` to `crates/keitora-core/src/status/transcripts.rs`, and add
  `pub mod transcripts;` to `crates/keitora-core/src/status/mod.rs`. Path edits only:
  - `crate::transfer::{encoded_cwd_dir_name, pick_jsonl, claude_jsonl_contained, validate_jsonl_in_dir,
    claude_session_file_exists}` → `crate::transfer::transcript::…`;
  - `crate::backend::SessionKey` → `crate::session::SessionKey`;
  - `crate::engine::turns::{ReplyQuery, TranscriptSource, TurnReply}` → `super::turns::…`.
  - The module docs move too, minus the `from_env` wording, plus one line that the hosts inject the dirs and the
    worktree lookup.
- **Tauri keeps** (`src-tauri/src/transcript.rs`): `pub use keitora_core::status::transcripts::*;`, plus
  `transcript_dirs_from_env()` and `agent_transcripts_from_env()` (the old `from_env` bodies, `:61-70`, `:203-212`).
  `src-tauri/src/host.rs:2168` calls `agent_transcripts_from_env()`.
- **Tests move**: `src-tauri/src/transcript_tests.rs` → `crates/keitora-core/src/status/transcripts_tests.rs`
  (`#[path]` as today), the same path edits, no other change. `tempfile` is already a core dev-dependency.
- **Budget**: `pub const LOOKUP_BUDGET: Duration = Duration::from_secs(1);`, its docs naming what bounds a lookup, and a
  `const _: () = assert!(…)` that it is under `REPLY_WAIT - TRANSCRIPT_AFTER` (in millis). A `#[cfg(test)]` count of
  `read_dir` calls in `walk_codex_days` (thread-local, so parallel tests don't share it).

## Tests
- The 19 moved tests pass in `cargo test -p keitora-core status::transcripts`.
- New: a worst-case Codex tree (more than `CODEX_WALK_MAX` dated dirs, an unknown id, no fallback match) misses with
  `not_found`, makes at most `2 × CODEX_WALK_MAX` `read_dir` calls, and finishes within `LOOKUP_BUDGET`. A Claude
  project dir with many `.jsonl` files and a 2 MiB transcript also finishes within it.
- `cargo test -p keitora-app engine::` and every other src-tauri test pass unchanged (the engine tests at
  `src-tauri/src/engine/tests.rs:1185`, `:1451` build `AgentTranscripts::new(TranscriptDirs { … }, …)` through the
  re-export).

## Commit
`refactor(core): share the agent transcript reader with the preview` (and `test(core): …` for the budget if it is kept
separate).
