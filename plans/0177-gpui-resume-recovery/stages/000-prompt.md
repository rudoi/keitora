# 0177 - Sequencing prompt: GPUI resume and recovery

You are implementing the plan in this folder's parent. Read these first, in full:

- `plans/0177-gpui-resume-recovery/proposal.md` (revision 5 and its Refinement log, which explains why things are as they are).
- The six design docs next to it: `01-shared-extractions.md`, `02-backend-surface-and-contract.md`,
  `03-gpui-resume.md`, `04-gpui-recovery.md`, `05-app-and-pane-ui.md`, `06-live-and-managed.md`.
  The docs are authoritative for design details. Where a stage file and a doc disagree, the doc wins,
  except for the sequencing decisions recorded below.

Branch: `llm/andrew/keitora/0177-gpui-resume-recovery`, based on `gpui-poc` at `a964a585` (the proposal's
header says `40a4ab91`; the docs were re-checked against `a964a585`, which is the base to use).

## Stages, in order

Series 1 - resume and recovery core
1. `001-core-resume-extraction.md` - `keitora_core::resume`; Tauri switches over, behaviour unchanged.
2. `002-core-recovery-driver-extraction.md` - `keitora_core::recovery::driver` (driver, handle, `Recorder`); Tauri adapts.
3. `003-backend-surface-and-mock.md` - `Event::ResumeNotice`, mock resume semantics, mock `crash_server`, the two new
   Backend calls, the new contract case functions (mock-only for now), `route_event` arm.
4. `004-gpui-resume.md` - store, Claude transcript observation, `fresh` threading, `AgentArgs` and the exact grammar,
   sandbox fake transcripts, `FakeHost` modelling, test-support gating; contract cases 1 and 2 join the shared macro.
5. `005-gpui-early-exit-and-quit.md` - `Seen::Gone`, early exit and fallback, agent quit, the `real_server.rs` gating tests.
6. `006-gpui-recovery.md` - executor and runner on the session worker, generation, gate, boot, user restart, shutdown,
   `SessionTuning`, `daemon_recovery`, `recovery_*`; contract cases 3 to 5, 7 and 8 join the shared macro, case 6 is a real test.
7. `007-app-resume-notice-and-banner.md` - the pane notice line and the banner over the real backend.

Series 2 - pane recovery UI, live, managed
8. `008-pane-recovery-ui.md` - per-pane recovering and suspended overlays, buttons, click, Start fresh confirm.
9. `009-live-agents.md` - the `live_agents` setting and toggle, `LiveAgentLauncher`, the reconcile live filter, the banner reason, gate-refusal tests.
10. `010-managed-server-restart.md` - the app-side executor over `managed::ensure` and the real-server verification test.

### Where the stages differ from the requested outline

- **Contract case 3 moves from stage 4 to stage 6.** It crashes the server and waits for recovery
  (`02` case 3: `crash(false)`, `until_recovery(Healthy)`), which only the real recovery of stage 6 can satisfy. Stage 4 enables cases 1 and 2.
- **Contract-case policy (the choice asked for in stage 3): add each case to the shared macro in the stage that makes
  the real backend pass it.** Stage 3 writes all case functions and runs them against the mock through a mock-only
  registration (a plain `#[test]` list in `gpui/backend/src/lib.rs`, not the macro), so each case is tested in the commit that defines it. Stages 4 and 6 move cases into the
  `backend_contract!` macro as the real backend starts passing them. No macro attribute is added and no case is skipped on the real
  backend. The real `Subject` keeps `crash_server: None` until stage 6.
- **`SessionTuning` is introduced in stage 6** (it is defined in `04`); stage 4 only applies the `test-support` gating to `sessions::fake`,
  `with_parts` and `with_flow_parts` (`03`, Design 8). The `live_launcher` field of `SessionTuning` is added in stage 9, where the launcher is defined.
- **The `reconcile` live filter is split:** stage 6 queues sandbox-home keys only; stage 9 adds the `live_agents` and `can_launch()` condition.
- **The pane notice rendering (`05` section 1) is stage 7, but the `route_event` arm is stage 3**, because `Event` matches are exhaustive and the app must compile.

## Rules (all stages)

- **Sequential.** Each stage builds, tests and commits before the next begins. Every commit is green.
- **Tests.** New logic ships with `#[cfg(test)]` coverage in the same commit; untested logic is not done. Write the named failing test
  first (TDD), watch it fail for the right reason, then implement. `cargo test --workspace` and `yarn test` must stay green.
- **No plan identifiers** in source or commit messages (AGENTS.md): no task numbers, no "Stage N", no `plans/...` paths. Check with
  `git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'` (both empty).
- **Placeholder names only** in fixtures, examples and commit text (AGENTS.md table: `proj`, `my-game`, `alpha`, `me`, `example.com`).
- **Environment for every validation command** (Git Bash). Run this preamble in the same shell invocation as the cargo command:

  ```bash
  for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done
  export KEITORA_CONFIG_HOME="$(mktemp -d)"
  export KEITORA_HOME="$(mktemp -d)"
  ```

  (Use a fresh temp dir per run.) Always `cargo ... -j 4`.
- **Never** start, stop or attach to the user's live herdr; never run real agent CLIs (claude, codex, agy); never write under
  `%USERPROFILE%\.keitora` or `%APPDATA%\keitora`. Tests use the sandbox, `FakeHost` and the sandbox fakes only.
- **Per stage validation:**
  - the touched crates' tests: `cargo test -j 4 -p <crate>`; for stages 1 and 2 also the full `cargo test -j 4 -p keitora` (src-tauri);
  - `cargo clippy -j 4 --workspace --all-targets -- -D warnings` (nothing excluded on Windows);
  - `pwsh scripts/cross-check.ps1 -Target linux -Clippy` for any stage touching `gpui/` or `crates/keitora-core`;
  - the backend contract tests run for both the mock (`-p keitora-ui-backend`) and the real backend (`-p keitora-ui-backend-real`).
  Crate names: `keitora-core`, `keitora-tasks`, `keitora` (src-tauri), `keitora-ui-model`, `keitora-ui-backend`, `keitora-ui-backend-real`,
  `keitora-terminal`, `keitora-gpui` (app), `keitora-sandbox-fake`.
- **Commits.** Conventional Commits, `type(scope): description`. End every message with the line
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. A pre-commit hook runs `cargo check`; let it run, and never use `--no-verify`.
  If the hook fails, fix the cause and make a new commit.
- **Disk.** Under 150 GB free on D:, delete your own `target/debug/incremental` before building. A running game does not block builds.
- **Workflow state.** Update `WORKFLOW_STATE.json` at every stage transition and commit; it is the only state file at the worktree root.

## Test-rigor expectations

- Every behaviour change has a test that failed before it. Prefer pure functions and unit tests; use `FakeHost`, the sandbox fake and the
  mock backend for integration. Pin edges the docs call out (the `/clear`-then-Fresh case, a leading `-` id, `cmd.exe` metacharacters, a stale
  generation, a failed `list()` read is never a quit, a plain Fresh emits no notice).
- Moved code moves with its tests; the Tauri wrappers keep their tests, unmodified except for imports. If a moved test needs changing to pass, stop and explain.
- Tests that need a real herdr (`crates/keitora-sandbox-fake/tests/real_server.rs`) run only when `KEITORA_TEST_HERDR_BIN` names a built fork.
  To run them locally: unset every `HERDR_*` var, point `KEITORA_TEST_HERDR_BIN` at the built fork binary, set `KEITORA_CONFIG_HOME` and `KEITORA_HOME` to fresh
  temp dirs (the test makes its own temp sandbox and stops its server), and run
  `cargo test -j 4 -p keitora-sandbox-fake --test real_server -- --nocapture`. Never point it at the user's herdr.
  Without the variable they skip; record in the commit body that they skipped.
- Contract tests must be run for both subjects; a case that early-returns on a subject must be named in the stage's notes.
- Do not add Tauri behaviour changes. Do not widen scope: out-of-scope items in the docs stay out, and are named in the final report.
