# 002: the preview reads transcripts on real projects

## Goal
On the Main build's real-projects home, a hook-less finished turn is recorded with the agent transcript's reply
(`reply_source: transcript`), as in the desktop app. Every other home and every test keeps `NoTranscript`.

## Implementation (proposal: scope 3, "The preview's source", B1, B4, B5, Q1, Q2)
All in `gpui/backend-real/src/real.rs` (lines at gpui-poc 57ffac37).
- **`Home`:**
  - a field holding the real-projects home's Claude projects folder, set in `Home::live_projects` (`:298`) to
    `live_claude_projects(&dirs)` (`:593`) whatever `permissions.agents` says. `:308-312` stays as it is for
    `SessionPaths`.
  - `Home::transcript_dirs(&self, app_env: &[(String, OsString)]) -> Option<TranscriptDirs>`: `None` unless
    `real_projects()` (`:399`). `codex_home` = `self.tools.codex_home_with(env_value(app_env, "CODEX_HOME"))`, as
    `live_flows` resolves it (`:471-480`). `agy_conversations` = `agy_state_dir(user_home).join("conversations")`.
- **`State::worktree_dir(&self, resolved: &str, wt: &str) -> Option<PathBuf>`**, beside `project_by_name` (`:1029`) and
  sharing its candidate code: one `State::load`, the `quick_project_name` filter, `resolve_unique`, then
  `ProjectConfig::worktree_path(wt)`. It reads the registry only.
- **`transcript_source(home: &Home, state: &Arc<State>, app_env: &[(String, OsString)]) -> Arc<dyn TranscriptSource>`**:
  `AgentTranscripts::new(dirs, Box::new(move |key| weak.upgrade()?.worktree_dir(&key.project, &key.worktree)))` when
  `home.transcript_dirs(app_env)` is `Some`, else `Arc::new(NoTranscript)`.
- **The construction line** (`:2027`): `TurnEngine::with_transcripts(transcript_source(…))` in place of
  `TurnEngine::new()`. `app_env` is the one `State::new` resolves (`flows.app_env`, else `live_app_env()`, `:801`),
  captured before `flows` moves. No other change to the engine.

## Tests
- **Engine** (beside `a_live_send_s_turn_is_recorded_once_it_settles`, `gpui/backend-real/src/tasks_tests.rs:1398`, with
  the same `drive_rig` / `agent_says` / `turn_pass` rig):
  - a hook-less driver turn with `TurnEngine::with_transcripts(fake)` answering `Ok` records `reply_source:
    "transcript"` with the text and no miss; the fake saw the lane's key and the delivery's `delivered_at_ms`;
  - a fake answering `Err("not_this_turn")` records `none` with that miss;
  - a fake that answers after `REPLY_WAIT` gives `none`, and no second row appears;
  - a Stop hook reply wins over a transcript answer.
- **Wiring:**
  - `transcript_source` on a real-projects home, over a temp registry and a temp user home, reads a temp Claude
    transcript's reply for a key the registry resolves. It uses Claude's newest-fresh fallback, since the fake agent has
    no `agent_session`;
  - `CODEX_HOME` in `app_env` wins over the temp home's `.codex`;
  - a sandbox and a plain live home give `NoTranscript` (`Err("no_provider_support")`);
  - `Home::transcript_dirs` is `Some` on a real-projects home without the agents permission, and `None` on a sandbox;
  - `State::worktree_dir`: the main worktree is the root, another is its stored path, and a name two projects share is
    `None`; the source misses with `not_found` once its `State` is dropped.

## Commit
`feat(gpui-backend-real): read turn replies from agent transcripts on real projects`
