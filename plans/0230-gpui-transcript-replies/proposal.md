# #230 — GPUI turns: read reply text from agent transcripts when the Stop hook has none

Plan branch `llm/andrew/keitora/0230-gpui-transcript-replies`, from gpui-poc 8027b4f5, fast-forwarded to 57ffac37,
where #223 (drive turns) has landed. The build can start right after the plan; see `stages/000-prompt.md`.

Paths: `be/` = `gpui/backend-real/src/`, `core/` = `crates/keitora-core/src/`, `tauri/` = `src-tauri/src/`,
`tasks/` = `crates/keitora-tasks/src/`. Line numbers are at gpui-poc 57ffac37 (with #223 landed) unless a branch is named. `#211:` refs are on
`llm/andrew/keitora/0211-gpui-health-deferred` (f929e47b).

## Goal

#223 records drive turns on the Main build's real-projects home with a `TurnEngine` (`be/flows/turns.rs`) that
runs `NoTranscript` (`core/status/turns.rs:201`). So a turn whose Stop hook wrote no reply is recorded with
`reply_source: "none"` and `transcript_miss: "no_provider_support"`, and `keitora wait` / `read --last` show no text.
The desktop app falls back to the agent's own transcript (`tauri/transcript.rs`, `AgentTranscripts`). #230 gives the
preview the same reader, through the seam #223 left: `TurnEngine::with_transcripts(Arc<dyn TranscriptSource>)`
(`be/flows/turns.rs:143`).

Tauri parity: the same locator, the same bounded scans and index, the same miss reasons, the same reply windows
(`TRANSCRIPT_AFTER` 1 s, `REPLY_WAIT` 3 s, `core/status/turns.rs:30-32`). One implementation, in core.

## Scope

In:
1. **Move the reader into core.** `AgentTranscripts`, `TranscriptDirs`, `TranscriptIndex`, `SessionRef`,
   `WorktreeLookup`, `locate_claude`, `locate_codex`, `locate_agy`, the Codex day walk and the constants
   (`FRESH_SLACK_MS`, `CODEX_WALK_MAX`, `INDEX_MAX`, `INDEX_MISS_TTL`, `SESSION_META_MAX`) move from `tauri/transcript.rs`
   to `keitora_core::status::transcripts` (B2), beside `status::turns`. Its tests (`tauri/transcript_tests.rs`) move with
   it. Tauri re-exports.
2. **A stated time budget** for one lookup (B3): `LOOKUP_BUDGET`, with a test on a worst-case temp tree.
3. **The preview builds it** on the real-projects home: the live dirs (B5), a worktree resolver over `Weak<State>` (B4),
   passed to `with_transcripts` at the one construction line (`be/real.rs:2027`, B1). Sandbox and tests keep
   `NoTranscript`.
4. **#211's cap.** Lift `completion_without_stop`'s info cap (#211 R1 Q3), in whichever order the two land (see
   "#211's cap").
5. **Docs.** `gpui/packaging/README.md`'s turns paragraph (`gpui/packaging/README.md:231-235`).

Out:
- Any change to how a reply is chosen or when it is looked up: `TurnMemory::collect_reply` / `flush_pending`
  (`core/status/turns.rs:722`, `:752`) are unchanged, and so is `be/flows/turns.rs` (B1).
- Transcript parsing (`tasks/transcript.rs`, `read_turn_reply` at `:412`): unchanged.
- A cap on in-flight lookups, or anything on a lease change (B3: the engine already drops late results).
- Transcripts on the sandbox or the Preview build: neither has a `TurnEngine` (`be/real.rs:2020-2028`). A sandbox
  keeps the Stop hook fallback.
- `ANTIGRAVITY_CLI_CONFIG_DIR`: not applied, as in Tauri (`plans/0080-live-pane-not-offline/06-reply-fallbacks.md`).

## Design notes

### The core module

- **`keitora_core::status::transcripts`** (new file `core/status/transcripts.rs`, plus `transcripts_tests.rs`). The
  body of `tauri/transcript.rs:22-555` moves verbatim, with these path changes:
  - `crate::transfer::{encoded_cwd_dir_name, pick_jsonl, claude_jsonl_contained, validate_jsonl_in_dir,
    claude_session_file_exists}` become `crate::transfer::transcript::…` (already in core,
    `core/transfer/transcript.rs:29`, `:61`, `:89`, `:136`, `:156`).
  - `crate::backend::SessionKey` becomes `crate::session::SessionKey` (Tauri's is a re-export of it,
    `tauri/backend/mod.rs:70`).
  - `crate::engine::turns::{ReplyQuery, TranscriptSource, TurnReply}` become `super::turns::…`.
  - `chrono`, `log` and `serde_json` are already core dependencies (`crates/keitora-core/Cargo.toml`).
- **What stays in Tauri.** Core resolves no per-user folder from the process environment, and has no `dirs` dependency.
  So the two `from_env` constructors (`tauri/transcript.rs:61-70`, `:203-212`) stay in Tauri as free functions:
  - `transcript_dirs_from_env() -> TranscriptDirs` (over `claude_projects_dir()`, `tauri/transfer.rs:691`, and
    `codex_home_dir`, `core/transfer/codex_env.rs:110`);
  - `agent_transcripts_from_env() -> AgentTranscripts`, with the `project_stores::registry()` lookup.

  `tauri/transcript.rs` becomes a re-export (`pub use keitora_core::status::transcripts::*;`) plus those two functions,
  as `tauri/engine/turns.rs` is on #223. Its one production caller changes from `AgentTranscripts::from_env()` to
  `agent_transcripts_from_env()` (`tauri/host.rs:2168`). The engine tests that build `AgentTranscripts::new(TranscriptDirs
  { … }, …)` (`tauri/engine/tests.rs:1185`, `:1451`) compile unchanged through the re-export.
- **Tests move with the code.** `tauri/transcript_tests.rs` reads private items (`IndexHit`, `TranscriptIndex.codex`,
  `walk_codex_days`), so it can't stay behind a re-export. It moves to `core/status/transcripts_tests.rs` unchanged except
  for the same path edits. Its 19 tests run under `cargo test -p keitora-core`. Tauri's engine tests that use the
  reader (`tauri/engine/tests.rs`) stay and pass unchanged.
- **Read-only.** Every lookup opens a file, reads its tail or first line and closes it. Antigravity's conversation
  `.db` is opened read-only by `tasks/transcript.rs`. No write, no lock held across a directory walk (the index's lock
  is held only to read or write an entry, `tauri/transcript.rs:99-102`).

### The time budget (B3)

The engine starts a lookup at `TRANSCRIPT_AFTER` (1 s) and writes the turn at `REPLY_WAIT` (3 s) with whatever it has.
A result after that is dropped, and the turn reads `reply_source: none`. Each lookup runs on its own
`keitora-real-turn-reply` thread with only the `ReplyQuery` and the source, under no engine lock
(`be/flows/turns.rs:318-331`).

- **`LOOKUP_BUDGET: Duration = 1 s`**, a documented const in `status::transcripts`: half the 2 s window between the two.
  A compile-time check pins `LOOKUP_BUDGET < REPLY_WAIT - TRANSCRIPT_AFTER` (via `as_millis`).
- **What bounds a lookup** (unchanged code, now stated):
  - Claude: at most three candidates in one project dir (herdr's path or id, the newest fresh `.jsonl` via `pick_jsonl`,
    herdr's stale file), one `read_dir` of that dir, and per candidate a tail read of `TRANSCRIPT_TAIL` (256 KiB), then
    once `TRANSCRIPT_TAIL_RETRY` (2 MiB) (`tasks/transcript.rs:37-41`).
  - Codex: by id, at most `CODEX_WALK_MAX` (400) `read_dir` calls, cached in the index (64 ids, misses for 10 s). The
    fallback walk has the same 400-call cap, and reads at most `SESSION_META_MAX` (1 MiB) of the first line of each fresh
    rollout it meets. Then one tail read.
  - Antigravity: one file join, one read-only open, the last 500 steps.
- **No deadline in the walk.** The budget is met by the counts above, not by a clock check in the code, so Tauri's
  behaviour is unchanged (Q3).
- **Test.** A worst-case temp tree: `sessions/` with more than `CODEX_WALK_MAX` dated dirs (e.g. 3 years × 12 months ×
  28 days), each holding a few non-matching rollouts, and an unknown thread id with no fallback match. The lookup
  misses with `not_found`, makes at most `2 × CODEX_WALK_MAX` `read_dir` calls (counted through a `#[cfg(test)]` counter
  in `walk_codex_days`), and finishes within `LOOKUP_BUDGET`. A Claude dir with many `.jsonl` files and a 2 MiB
  transcript also finishes within it. The wall-clock assert is the budget itself; if it flakes under load, the count
  asserts stay and the clock assert is loosened to `REPLY_WAIT - TRANSCRIPT_AFTER`, recorded in the refinement log.

### The preview's source

- **One construction line (B1).** `be/real.rs:2027` becomes
  `poller.track_turns(Arc::new(TurnEngine::with_transcripts(source)))`, where `source` comes from a new
  `real::transcript_source(home, &state, &app_env) -> Arc<dyn TranscriptSource>`. It returns `AgentTranscripts` on a
  real-projects home and `NoTranscript` otherwise. It is the only caller-side change; `be/flows/turns.rs` is not
  edited, and `TurnEngine::new()` stays `NoTranscript` for tests.
- **The live dirs (B5)**, the same ones the rest of the main-identity real-projects path uses:
  - `claude_projects`: `live_claude_projects(&dirs)` (`be/real.rs:593`): `<CLAUDE_CONFIG_DIR>\projects`, else
    `<user home>\.claude\projects`. `LiveDirs.claude_config_dir` is the real-projects launch's own value
    (`be/launch.rs:499`).
  - `codex_home`: `home.tools.codex_home_with(env_value(&app_env, "CODEX_HOME"))`, as `Home::live_flows` resolves it
    (`be/real.rs:471-480`; `Tools::codex_home_with`, `be/settings.rs:87`), from the same `app_env` `State::new`
    hands `live_flows` (`flows.app_env`, else `live_app_env()`, `be/real.rs:801`). This honours `CODEX_HOME`.
  - `agy_conversations`: `keitora_tasks::agy_state_dir(user_home).join("conversations")`, as Tauri's
    (`tauri/transcript.rs:68`). Not `live_agy_brain` (`be/real.rs:603`): that is the resume folder.
- **Without the live-agents permission.** `Home::live_projects` keeps the Claude folder in `SessionPaths.claude_projects`
  only with `permissions.agents` (`be/real.rs:308-312`). The `TurnEngine` exists with the tasks or drive
  permission alone (`types_into_live_shells`, `be/real.rs:419`). So the home keeps the transcript dirs in a field
  of its own, set in `live_projects` whatever the agents permission: `Home::transcript_dirs(&self, app_env) ->
  Option<TranscriptDirs>`, `None` unless `real_projects()`. Reading the user's transcripts needs no further permission
  (Q2).
- **The worktree resolver (B4).** `AgentTranscripts::new(dirs, Box::new(move |key| …))` over a `Weak<State>`:
  - upgrade, else `None` (the lookup misses with `not_found`);
  - a new `State::worktree_dir(&self, resolved: &str, wt: &str) -> Option<PathBuf>` that resolves the project as
    `State::project_by_name` does (`be/real.rs:1029`: `quick_project_name` filter, then `resolve_unique`) and returns
    `config.worktree_path(wt)` (`tasks/config.rs:3754`). It shares `project_by_name`'s candidate code, so one registry
    load per lookup, and a name two projects share resolves to none, as the engine's keys do
    (`be/flows/turns.rs:175-178`).
  - The resolver reads the registry through `State::load` and nothing else: never the task stores, the sessions map or
    the engine. That is how B3's "never touch State or the stores" and B4 are read together (Q1).
- **Where it runs.** Only where a `TurnEngine` exists: the Main build's real-projects home with the tasks or drive
  permission. The sandbox (no engine), the Preview build (no status target), and every test that calls
  `TurnEngine::new()` keep `NoTranscript`. `transcript_source` returns `NoTranscript` on any other home, so a later
  caller can't wire the user's folders by mistake.

### #211's cap

#211 R1 Q3 caps `completion_without_stop` at info while the engine runs `NoTranscript`, and lifts the cap with #230.
#211's stage 003 (`#211:plans/0211-gpui-health-deferred/stages/003-turn-checks.md`) has not been built. Either order
works:

- **Order A: #211 stage 003 lands first, with the cap.** #230's stage 003 removes the cap from `be/health.rs` (found by
  `git grep -n completion_without_stop -- gpui/backend-real/src/health.rs` on the rebased base). It turns #211's capped
  test around: an engine whose latest herdr-only completion has no reply warns, as core says, and one whose reply came
  from the transcript is info (`reply_source: transcript`). Recorded in #230's refinement log; the orchestrator tells
  #211's owner.
- **Order B: #230 lands first.** #230 has no cap to remove. #211's stage 003 builds without the cap: R1 Q3's condition
  ("until #230 lands") is already met, and #211's `000-prompt.md` says to follow the landed code. #211 records it in its
  refinement log. #230's stage 003 still adds the parity test below, so the uncapped behaviour is pinned whichever lands
  second.
- **Both:** the stage 003 check is made on the rebased base at the time, not assumed. If #211 stage 003 is in flight on
  its branch but not landed, Order B applies to #230, and the orchestrator relays to #211.

## Dependencies and assumptions

**#223** (ren; landed on gpui-poc, 57ffac37). Read from the landed code:
- `TurnEngine::with_transcripts(Arc<dyn TranscriptSource>)` (`be/flows/turns.rs:143`) is the seam; `new()` is
  `NoTranscript` (`:139-141`).
- `ReplyQuery { key, agent, agent_session, agent_session_kind, delivered_at_ms, detected_at_ms }`, `TurnReply { text }`,
  `TranscriptSource::reply -> Result<TurnReply, &'static str>` and `NoTranscript` are in `keitora_core::status::turns`
  (`core/status/turns.rs:174-207`) with the shapes Tauri's reader already implements. So the reader moves without a
  signature change.
- `tauri/engine/turns.rs` is a re-export of core's, so `tauri/transcript.rs`'s
  `crate::engine::turns::…` imports resolve to core's types today.
- The engine is built only when the status target is `RealProjects` (`be/real.rs:2020-2028`).

R1 answers from ren (#223's owner), which bind the design above:
- **B1.** The seam is `TurnEngine::with_transcripts(Arc<dyn TranscriptSource>)`, and nothing will be renamed. `new()`
  stays `NoTranscript` for tests. The production line is `be/real.rs:2027`,
  `poller.track_turns(Arc::new(crate::flows::turns::TurnEngine::new()))`; changing that one constructor call is the only
  turn-engine edit allowed, and `be/flows/turns.rs` itself is not edited.
- **B2.** The reader goes in `keitora_core::status::transcripts`, beside `status::turns`.
- **B3.** Each lookup runs on its own spawned thread (`keitora-real-turn-reply`) with only the `ReplyQuery` and the
  source, under no engine lock. Tokens never reset, and late results are dropped. The window is `TRANSCRIPT_AFTER`
  (1 s), then `REPLY_WAIT` (3 s), then the turn is written with `reply_source: none`. So a lookup must stay well under
  `REPLY_WAIT` and must never touch `State` or the stores (see Q1). There is no cap on in-flight lookups, and a lease
  change needs nothing from #230. The bounded scans are a stated time budget, with a test (`LOOKUP_BUDGET`).
- **B4.** The engine has no key-to-path resolver. `AgentTranscripts` gets a closure over `Weak<State>`: the project by
  name, then that project's worktree path from its config, mirroring Tauri's `from_env`. A cleaner resolver in
  `be/real.rs` is used if one exists: none returns a path today (`State::project_by_name`, `be/real.rs:1029`, returns
  worktree names), so stage 002 adds `State::worktree_dir` beside it.
- **B5.** The live dirs match those the rest of the main-identity real-projects path uses.

Not confirmable from the code, assumed:
- **A1.** Retired: #223 has landed, and `be/real.rs:2027` and `be/flows/turns.rs:139-149` are as cited.
- **A2.** Nothing else in the preview builds a `TurnEngine` by the time #230 builds (only `track_turns` at
  `be/real.rs:2027`, and tests). If #224 adds a second construction, it takes the same `transcript_source`.
- **A3.** The fake agent's `agent list` entries (`sessions::fake::fake_agent`, `be/sessions/fake.rs:651`, `agent_session: None` at
  `:669`; used by `be/tasks_tests.rs:1342`) carry no `agent_session` (confirmed). The end-to-end preview test therefore relies on Claude's fallback (the newest fresh `.jsonl`
  in the worktree's project dir). If the fake gains a session id, the test may use it instead.

## Tests (no real CLI, no live herdr, no real user folders)

- **Core (moved, unchanged):** all of `tauri/transcript_tests.rs` in `core/status/transcripts_tests.rs`, on temp dirs.
- **Core (new):** the budget test above, and the `LOOKUP_BUDGET` compile-time check.
- **Tauri:** `cargo test -p keitora-app` `engine::` and the reader's callers pass unchanged through the re-export.
- **Backend-real engine** (beside `be/tasks_tests.rs:1398`, same `drive_rig` / `turn_pass` rig):
  - a hook-less driver turn with `TurnEngine::with_transcripts(fake)`, where the fake answers `Ok(TurnReply { text })`,
    records `reply_source: "transcript"`, that text, and no `transcript_miss`; the fake saw the delivery's
    `delivered_at_ms` and the lane's key;
  - the same with the fake answering `Err("not_this_turn")` records `none` with that miss;
  - a fake that sleeps past `REPLY_WAIT` records `none`, and its late answer is dropped (no second row);
  - a Stop hook reply still wins over a transcript answer (`hook`).
- **Wiring:**
  - `transcript_source` on a real-projects home (temp registry, temp user home with `.claude/projects`, `.codex`,
    `.gemini/antigravity-cli/conversations`) is an `AgentTranscripts`. A lookup through it, for a key the temp registry
    resolves, reads a temp Claude transcript's reply. `CODEX_HOME` given in `app_env` wins over the temp home's `.codex`;
  - on a sandbox and on a plain live home it is `NoTranscript` (`Err("no_provider_support")`);
  - `Home::transcript_dirs` is `Some` on a real-projects home without the agents permission, `None` on the sandbox;
  - `State::worktree_dir`: the main worktree is the root, another is its stored path, a duplicate name is `None`, a
    dropped `State` is `None`.
- **Health (stage 003):** an engine with a transcript reply makes `completion_without_stop` info; an engine whose
  latest herdr-only completion has no reply warns. In Order A this replaces #211's capped test.
- No test reads the real `~/.claude`, `~/.codex`, `~/.gemini`, `%APPDATA%\keitora` or `%USERPROFILE%\.keitora`: every
  dir is a temp dir, and `LiveDirs` / `app_env` are given, never `LiveDirs::of_user()` or `live_app_env()`.

## Open questions (each with a default, so work proceeds)

- **Q1. The resolver and `State` (B3 vs B4).** B3 says a lookup must never touch `State` or the stores; B4 asks for a
  closure over `Weak<State>`. Default: follow B4, and read B3 as "no task store, no sessions map, no engine": the
  resolver does one registry load through `State::load` (as the engine's own pass does every poll) and nothing else.
  `State::load` can tell the rail a forgotten pick (`be/real.rs:1212-1221`), which any reader already does.
  Alternative: resolve against a snapshot of the registry taken when the source is built (no `State` at all, but stale
  after a registry change).
- **Q2. Transcripts without the live-agents permission.** The engine records turns with the tasks or drive permission
  alone, and the user's agents write the transcripts. Default: read them whenever the engine runs (read-only, the user's
  own folders, as Tauri always does). Alternative: only with `permissions.agents`, leaving tasks/drive-only users with
  `none` replies.
- **Q3. A clock in the walk.** Default: no deadline in the code; the budget is met by the existing counts and is tested.
  Alternative: pass a deadline into `walk_codex_days` and stop at `LOOKUP_BUDGET` (changes Tauri's walk; would need
  Tauri's tests re-checked).
- **Q4. Tauri's `from_env`.** Default: free functions in `tauri/transcript.rs` and a one-line change in
  `tauri/host.rs:2168`. Alternative: a local extension trait so `AgentTranscripts::from_env()` keeps its spelling.

## Complexity

Small to medium.
- Stage 001 is a move plus one test; the risk is a missed path edit, which the moved tests catch.
- Stage 002 is one construction line, one `Home` field, one `State` resolver, and tests.
- Stage 003 depends on the order with #211; either way it is a few lines and a test, plus the README.
- About 3–4 commits; roughly 300–500 changed lines outside the moved code.

## Stages

1. `stages/001-core-transcripts.md`: the reader into `keitora_core::status::transcripts`, its tests moved, Tauri
   re-exports; `LOOKUP_BUDGET` and its test.
2. `stages/002-preview-wiring.md`: the live dirs, the worktree resolver, `transcript_source`, the construction line;
   engine and wiring tests.
3. `stages/003-health-cap-and-docs.md`: #211's cap (either order), the parity test, the packaging README.

## Refinement log

### R1 (orchestrator, 2026-12-02)

- **Q1–Q4:** all defaults approved.
- **Q5, the order of the cap:** #211's info cap on `completion_without_stop` stays in #211. Once #230 lands, #211 drops
  it and flips its test to warn, so each task can land independently. #230's stage 003 therefore follows **Order B**:
  #211 has not landed, so #230 removes no cap. Stage 003 keeps only the parity test (a transcript reply makes the check
  info, no reply makes it warn, through the shared core check) and the docs.

### R2 (implementer, 2026-12-02): differences from the plan in the build

- **`transcript_source` returns `Option<Arc<dyn TranscriptSource>>`** (stage 002), not `Arc<dyn …>` with a
  `NoTranscript` fallback. The construction line is
  `transcript_source(…).map_or_else(TurnEngine::new, TurnEngine::with_transcripts)`. The engine is built only on a
  real-projects home, where the source is always `Some`, so the plan's shape left `TurnEngine::new()` unused outside
  tests (a `dead_code` error under clippy `-D warnings`), and `be/flows/turns.rs` may not be edited (B1). Behaviour is
  as planned: every other home's engine keeps `NoTranscript`. The wiring tests assert `None` there, and core's
  `NoTranscript` answers `no_provider_support`.
- **Where `app_env` is captured.** The construction line is in `RealBackend::build`, which hands `flows` to
  `State::with_sessions`; `build` clones `flows.app_env` before that and resolves it the same way
  (`unwrap_or_else(live_app_env)`).
- **Tauri's `transfer.rs`** dropped its `pub(crate)` re-exports of the five Claude transcript helpers, which only
  `transcript.rs` used. `encoded_cwd_dir_name` stays re-exported under `#[cfg(test)]` for the herdr tests.
- **The walk counter** counts each `read_dir` a Codex day walk makes (every visit and every `numeric_dirs_desc`), in
  a thread-local. The worst-case test asserts more than `CODEX_WALK_MAX` (both walks ran) and at most
  `2 × CODEX_WALK_MAX`. The wall-clock asserts stayed at `LOOKUP_BUDGET` and passed under load, so they were not loosened.
- **Stage 003 is Order B**, as R1 says. The monitor doesn't read `TurnEngine::turn_health()` on the base. So the
  parity test (`tasks_tests.rs`) runs two hook-less turns through a real engine with a fake transcript reader, and
  feeds that engine's `turn_health()` to the shared `keitora_core::health::completion_without_stop`: info when the
  replies came from the transcript, warn when there were none. No cap was removed.

### R3 (quality pass, 2026-12-01)

Reviewed `57ffac37...HEAD` (plans/ as context only). Fixed:

- **One app env for flows and turns** (`daff5b08`). `RealBackend::build` cloned `flows.app_env` and re-resolved
  `live_app_env` separately for the turn engine, so the flows and the transcript reader could take two env snapshots.
  It now fills `flows.app_env` once before `State` takes it and hands the same env to `transcript_source`.
  `Home::codex_home_in` replaces the duplicated `codex_home_with(env_value(.., "CODEX_HOME"))` in `live_flows` and
  `transcript_dirs`.
- **Tauri re-exports** (`ca2b7c88`). `pub use keitora_core::status::transcripts::*` exposed the whole module. Only
  `AgentTranscripts` and `TranscriptDirs` are used (by `host.rs` and `engine/tests.rs`), so those two are re-exported and
  `transcript_dirs_from_env` is private.
- **Codex worst-case budget test** (`de3294d3`). The lookup takes 210–335 ms with nothing else running (about 800
  `session_meta` reads), so the 1 s `LOOKUP_BUDGET` wall-clock assert could fail on a loaded machine. The capped
  `read_dir` count still bounds the work. The wall time is now held to the engine's reply window
  (`REPLY_WAIT - TRANSCRIPT_AFTER`). The Claude budget test (about 20 ms) keeps `LOOKUP_BUDGET`.
- **Turn tests' handover wait** (`8be03188`). `FakeTranscripts::wait_answered` slept a fixed 100 ms after the fake
  answered, hoping the engine's lookup thread had stored the answer by then. It now waits until that thread has dropped
  its `Arc` on the reader, which happens only after the store. `turns.rs` is untouched.

Checked, no change:

- **The moved reader's path containment** is the same as the original `src-tauri/src/transcript.rs`, apart from the
  module paths. The changes are the `LOOKUP_BUDGET` const, a test-only walk counter (an empty fn in non-test builds),
  and the removal of the env constructors to the hosts.
- **The worktree resolver** holds a `Weak<State>`, upgraded only for the lookup. It calls
  `project_config_by_name`, which does a registry load and a project config read, as `project_by_name` does. It
  doesn't touch stores or sessions. `State::load` can announce a forgotten-pick reseed, the same as every other
  `project_by_name` caller does.
- **Off the poll thread:** `TurnEngine::run_io` runs every lookup on its own `keitora-real-turn-reply` thread.
- **KEITORA_* overrides:** the transcript dirs come from `LiveDirs`, as `live_claude_projects` already did. A test
  only reaches the engine with an explicit `user_home`. `RealProjects` status needs `IS_MAIN` and a `status_db`.
- **Tauri behaviour:** `agent_transcripts_from_env` builds the same dirs and registry lookup as the old
  `from_env`. `engine/tests.rs` is unchanged and passes.
- **No test touches the real `~/.claude` or `~/.codex`:** core uses a tempdir `Rig`, and `real_tests` uses a tempdir
  `user_home` and no `CLAUDE_CONFIG_DIR`.

Validation: keitora-core 1131 passed (1 ignored). keitora-ui-backend-real 760 passed (692 + 62 + 6). keitora (src-tauri)
1272 passed (12 ignored). `clippy -j 4 --workspace --all-targets -D warnings` and `fmt --check` are clean.
- R4 (land prep, 2026-12-02): rebased onto gpui-poc 804df451. The full suite's first run failed
  `a_transcript_miss_records_no_reply_and_its_reason` under load: the pass loop advanced while the engine's lookup thread
  had not yet run, so the reply wait expired first. `pass_until_rows` now waits for every in-flight lookup before each
  pass (`FakeTranscripts::wait_settled`: the engine clones its reader handle before spawning and drops it after storing).
  Two other load-only failures in untouched code passed alone: `a_fresh_launch_whose_pane_is_gone_fails_at_once` (a
  timing assert) and `a_leftover_this_preview_claimed_is_refused_at_its_next_start`.
