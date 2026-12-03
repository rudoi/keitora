# 004 - GPUI resume: store, observation, launch grammar, sandbox fake

## Goal

Make the real backend's `session_launch` and `session_restart` resume the worktree's conversation (`fresh=false`) or start a new one and forget the old (`fresh=true`) on the sandbox
home: a resume store, Claude ids observed from transcripts, transfers recorded, `fresh` threaded through, an exact per-CLI typed-line grammar, the sandbox Claude fake writing and
checking transcripts, and `FakeHost` modelling the same. Contract cases 1 and 2 run on the real backend.

## Design docs

`03-gpui-resume.md` sections 1, 2, 3, 4, 7, 8 (and the unit, terminal and fake tests); `02` cases 1 and 2; `proposal.md` sections 4 and 5 (first half).

## Prerequisites

Stages 1 and 3 (`resolve`, `resume_words`, `ResumeOutcome`, `Event::ResumeNotice`, the contract case functions). Not needed yet: early exit, quit (stage 5), recovery (stage 6).

## Implementation

Paths: `be/` = `gpui/backend-real/src/`, `term/` = `gpui/terminal/src/`, `app/` = `gpui/app/src/`.

Work in this order, each with its failing test first.

1. **Terminal grammar** (`term/sandbox_server/tests.rs`, then `term/sandbox_server.rs`). Failing test first: accepted `claude`, `claude --continue`, `claude --resume <id>`, `codex`, `codex resume --last`,
   `codex resume <id>`; refused: each with a wrong-CLI word, `--resume -x`, `--resume` with each `cmd.exe` metacharacter (`" % ^ & | < > ! ( )`), a control character, a space, a 65-byte id (64 accepted), an empty id,
   a leading `-` or `_` id, a doubled space, an unknown stem with a tail. Update the existing `:771-790` allowlist test and `run_agent_types_a_resume_id_after_the_path` (`:1189`) to `claude.exe` with `--resume`.
   Implement `fn tail_ok(stem: &str, rest: &[&str]) -> bool` (stem `claude`: `[]`, `["--continue"]`, `["--resume", id]`; `codex`: `[]`, `["resume","--last"]`, `["resume", id]`; other stems: `[]` only), keep `resume_id`
   as the local copy of `is_safe_session_id` plus the 64-byte cap (the crate has no `keitora-tasks` dependency), remove `RESUME_WORDS`, change `quoted()` to split on single spaces and call `tail_ok`, and make
   `SandboxServer::run_agent(&self, pane_id, exe, tail: &[&str])` validate with `tail_ok` before building `"<exe>" word.. & exit`.
2. **Sandbox fake** (`crates/keitora-sandbox-fake`). Failing tests first in `tests/roles.rs`: `claude` fresh writes exactly one `<uuid>.jsonl`; `claude --resume <existing>` runs; `claude --resume <missing>` exits 1 with
   `No conversation found with session ID: <id>`; `claude --continue` exits 1 on an empty dir and runs otherwise; `CLAUDE_CONFIG_DIR` unset or outside the sandbox root touches no file and the fake runs as today.
   Implement in `src/main.rs` `agent()` for the `claude` role only: `enum ClaudeStart { Fresh, Resume(String), Continue, Other }`, the five-line `encode_project_dir` copy, the transcript dir under
   `CLAUDE_CONFIG_DIR/projects/<encoded cwd>` used only when inside the sandbox root, UUID-shaped ids from `SystemTime` nanos and `process::id()` (std only), `EXIT_NO_CONVERSATION = 1`. Codex is unchanged.
3. **Host seam** (`be/sessions/host.rs`): replace `ResumeArg` with `AgentArgs { words }` (`none()`, `from_decision(cli, &ResumeDecision)` via `resume_words`, `words()`); `SessionHost::run_agent(&self, pane, exe, args: AgentArgs)`.
   `app/focus/sandbox.rs` (`SandboxHost::run_agent`, `:305-316`) passes `args.words()` as `&[&str]`. Update every existing caller and test (`be/sessions/tests.rs` `:288, :341, :435, :457, :469, :705, :897`; `be/flows/tests.rs` `:1448, :1536`).
4. **`FakeHost`** (`be/sessions/fake.rs`): `with_claude_projects(dir)`, per-pane cwd recorded at `create`, `run_agent` for a Claude exe with a projects dir: `[]` writes `<00000000-0000-4000-8000-{n:012}>.jsonl` (deterministic counter, mtime
   forced newer than the dir's newest), `--resume <id>` with a missing transcript or `--continue` with none removes the pane from `panes`, `agents`, `images` (the call still returns `Ok`), otherwise runs; `pub(crate) fn remove_pane(&self, &HostPane)`;
   each start reports a new pid (`PID + n`, first is 4242; replace `up()` with a stored pid). Gate `sessions::fake` (`be/sessions/mod.rs:55-56`), `RealBackend::with_parts` and `with_flow_parts` under
   `#[cfg(any(test, feature = "test-support"))]` and re-export `FakeHost` from `be/lib.rs` (`SessionTuning` comes in stage 6). Failing tests first for each FakeHost behaviour.
5. **Store** (`be/sessions/resume.rs`, new, `mod resume;`). Failing unit tests first: open creates `resume.db` in `herdr_home`; `observe_claude` picks the newest non-`agent-*` transcript; a newer transcript (`/clear`) replaces the id; an older
   transcript does not replace a transfer's `replace`d id; a cleared id is never re-accepted; a CLI change resets the row. Then implement `ResumeStore { db: Mutex<Option<LocalStore>>, now_ms }` with `open(herdr_home) -> (ResumeStore, Option<String>)`
   (the two `LocalStore::open` calls carry `#[allow(clippy::disallowed_methods)]` with a reason; fall back to `:memory:`, then `None`), `row`, `observe_claude(&SessionKey, cwd, projects)` (`encoded_cwd_dir_name`, `pick_jsonl`, `session_id_from_jsonl`,
   a second `metadata` for the mtime in ms, `resume_observe(.., CliKind::Claude, Some(&id), "transcript:claude", true, mtime_ms)`), `replace` (`"keitora:transfer"`), `clear`, `resolve(..) -> ResumeDecision` (builds `ResolveInput` with
   `antigravity_dir: None`). DB errors are swallowed with `eprintln!`. `Sessions` gains `resume: ResumeStore` and `resume_store()`. Key is `SessionKey { resolved project name, worktree }`.
6. **Paths**: `SessionPaths.claude_projects: Option<PathBuf>`; sandbox: `<sandbox user home>\.claude\projects`; live homes and `real_account`: `None` (sandbox folder, no transcript, so Restart reads `Fresh`). Set by the `Home` constructors in `be/real.rs`.
7. **Launch path** (`be/sessions/mod.rs`, `be/real.rs`). Failing tests first (`be/sessions/tests.rs`, Windows-gated like the launch tests): Restart of a launched Claude session resumes its transcript id; Fresh clears and launches `Fresh` and the next Restart (after the new transcript
   exists) resumes the new id; `/clear` then Fresh clears the newest id; Fresh before the new conversation wrote a transcript lands on `Continue` (pins the known edge); a stored id longer than 64 bytes degrades to `Continue`; transfer: a `ResumeRecord::Codex` writes the row,
   `Cleared` clears it, the next Codex launch resumes the thread id, `NoPanes` stays a no-op. Then: thread `fresh` (`real.rs` `session_launch`/`session_restart` pass it; `Sessions::launch(.., restart, fresh)` -> `launch_target` -> `agent_for`); new `Agent { vetted, exe, cli, decision, first }`;
   `agent_for` steps 1 to 6 of `03` section 3 (Claude: observe, then clear when `fresh`; Codex: clear when `fresh`; resolve; degrade an over-long id to `Continue`; vet as today; Antigravity keeps its refusal); `launch_steps`/`launch_target` return
   `LaunchResult { gen, outcome: ResumeOutcome, fell_back: false }` (single attempt for now) and send `Event::ResumeNotice` after `SessionsChanged` and `WorktreesChanged` when `fell_back || outcome != Fresh`, mapping core `ResumeOutcome` to the model type;
   `Sessions::resume` (boot) calls `launch_target(.., restart = false, fresh = false)`. `SessionPanes::set_resume_record` (`be/sessions/pane_io.rs:286-289`) writes `replace` / `clear` through `resume_store()`.
8. **Contract**: move cases 1 (`a_restart_resumes_the_launch_conversation`) and 2 (`fresh_starts_a_new_conversation_and_the_next_restart_resumes_it`) from the mock-only list into the `backend_contract!` macro with `$(#[$launch])?`, so the real backend runs them under
   `launches: #[cfg(windows)]` with the Claude `FakeHost` (give the real subject's `FakeHost` a projects dir). Case 2's real-side assertions use `sessions_for_test().resume_store().row(..)`.
9. Update the module doc of `be/sessions/mod.rs`.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-sandbox-fake
cargo test -j 4 -p keitora-ui-backend
cargo test -j 4 -p keitora-ui-backend-real
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): resume the worktree's conversation on restart and launch

Add a per-home resume store, observe Claude's conversation from its
transcripts at resolve time, record transfer ids, and thread fresh through
launch so Restart resumes and Fresh starts anew. The typed agent line now
follows an exact grammar per CLI, the sandbox Claude fake writes and checks
transcripts, and the test host models the same. The launch reports a resume
notice. Contract cases for resume and fresh now run on the real backend.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- Largest stage; if it grows past one reviewable commit, the grammar plus fake (steps 1 and 2) are independent and may be committed first, each green.
- Store writes happen in `agent_for`, before the pane exists (as in Tauri): a failed create leaves the observation and a Fresh's clear standing. Do not "fix" this.
- Never observe before a Codex resolve (it would reset a Codex row and its cleared id).
- `clippy.toml` bans `LocalStore::open` and `dirs::home_dir` in backend-real; use the documented `#[allow]` with a reason.
- Stage 5 changes `run_agent`'s return shape and `wait_seen`; do not pre-empt it here.
- Expect merge friction with later live-launch work in `be/sessions/mod.rs`, `real.rs` and `term/sandbox_server.rs`.
