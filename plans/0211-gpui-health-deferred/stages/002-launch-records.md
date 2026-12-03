# 002: launch records and agent_start_refused

## Goal
Every live-lane launch leaves a `LaunchRecord` the monitor reads, as Tauri's `note_launch` / `note_start_refused` do. That
feeds `agent_start_refused` and the launch-based hook facts. Inputs are on trunk (#184's launch path).

## Implementation (proposal: scope 2, design "Launch records", Q2)
- **The record store.** `Sessions` gains `launches: Mutex<HashMap<SessionKey, LaunchRecord>>`, with
  `note_launch(key, rec)`, `note_start_refused(key, code)` and `last_launch(key)`. It is in memory, so a restart forgets it.
- **Where it's written** (`be/sessions/mod.rs`, live lanes only: `SessionMode::LiveShell` with an agent):
  - in `launch_steps` (`:1197`), before each `run_agent` (`:1129`), a record with `at_ms = now_ms()`, `cli`,
    `trust_bypass` from the `AgentArgs::launch` words, `env_names` from `pane_env()`'s keys,
    `claude_settings: NotApplicable`, `hook_version: HOOK_VERSION`, `start_refused: None`;
  - on `Ran::NotSeen` → `never_ran`; on `Ran::Exited` with no fallback → `exited_at_once`; in `gave_up` (`:1178`) when the
    update screen is read → `update_prompt`; on `run_agent` `Err` → `run_refused`. Name the codes as constants beside
    `launch_error.rs`.
  - Nothing is written for a sandbox launch, for a refusal before `run_agent` (no exe, hooks not written), or for a live
    shell lane with no agent.
- **The monitor.**
  - `tick`/`evaluate` take a launch lookup (`&dyn Fn(&SessionKey) -> Option<LaunchRecord>`), which the `Poller` builds
    from `state.sessions()`.
  - `gather` passes the record to `hook_facts_in` (today `None`, `be/health.rs:341`) and sets `facts.last_launch` on the
    cached facts each evaluation, as Tauri's `worktree_facts` does (`src-tauri/src/health/driver.rs:242-273`).
  - `CachedFacts` gains `launch_at: Option<i64>`. A changed `at_ms` re-reads the facts.
- `agent_start_refused`'s presence clear needs `view` and `key`. Both stay `None` until stage 004, so here a later
  successful launch (a record with `start_refused: None`) is what clears it.

## Tests (`FakeLauncher`, `FakeHost`, temp registry; no real CLI)
- A live launch that comes up records `None`, the Codex bypass and `KEITORA_PANE` among `env_names`.
- Each give-up records its code. A hooks-not-written refusal, a sandbox launch and a plain live shell record nothing.
- The monitor raises `agent_start_refused` with core's wording for a recorded code. The next successful launch clears it
  (two-miss clear).
- Knock-on parity: a bypassed live Codex launch makes `codex_project_untrusted` info rather than warn, and
  `hooks_missing` stays quiet on a current `HOOK_VERSION`.
- A new record re-reads the cached facts before `facts_every`.
