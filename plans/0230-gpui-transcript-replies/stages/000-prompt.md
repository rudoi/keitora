# #230 implementation entry point

Proposal: `../proposal.md` (the source of truth; read it in full, including ren's B1–B5, its assumptions and any
refinement log).
Plan branch: `llm/andrew/keitora/0230-gpui-transcript-replies` (from gpui-poc 8027b4f5, fast-forwarded to 57ffac37).

**Build order.** #223 (drive turns) has landed on gpui-poc (57ffac37), and the plan branch already contains it, so the
build can start right after the plan. Before each stage, if gpui-poc has moved, rebase onto it and prove the base with
`git merge-base --is-ancestor <gpui-poc head> HEAD`, not with a log range. Re-check the proposal's line references
against the code. Where it differs, follow the landed code, record the difference in the refinement log, and keep the
behaviour the proposal states.

Stage 003 depends on where #211's stage 003 stands at the time: check the rebased base for #211's cap
(`git grep -n completion_without_stop -- gpui/backend-real/src/health.rs`) and follow Order A or Order B in the
proposal's "#211's cap".

The stages are sequential; build and test each before the next:
1. `001-core-transcripts.md`: `AgentTranscripts` and its parts into `keitora_core::status::transcripts`, its tests
   moved, Tauri re-exporting; `LOOKUP_BUDGET` and its test.
2. `002-preview-wiring.md`: the live transcript dirs on the real-projects home, `State::worktree_dir`,
   `transcript_source`, the one construction line; engine and wiring tests.
3. `003-health-cap-and-docs.md`: #211's `completion_without_stop` cap in either order, the parity test, the packaging
   README.

## Rules for every stage
- Tests ship with the code (`#[cfg(test)]`); untested new logic is not done.
- Never run a real agent CLI, and never run the `keitora` on PATH. Never start, stop or attach to the live herdr; engine
  tests use `FakeHost`'s scripted `agent_list`.
- Never read or write the real ~/.claude, ~/.codex or ~/.gemini, %USERPROFILE%\.keitora, %APPDATA%\keitora, or any real
  project. Every transcript test runs on temp dirs; preview tests pass `LiveDirs` and `app_env` explicitly, never
  `LiveDirs::of_user()` or `live_app_env()`. Real-projects tests run on a temp registry and a temp `status.db`.
- Git Bash env for every cargo run:
  - `for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done; unset KEITORA_BIN KEITORA_PANE`
  - `KEITORA_CONFIG_HOME` and `KEITORA_HOME` at fresh temp dirs.
  - `export TMP=D:/repos/keitora-worktrees/stella/target/tmp TEMP=D:/repos/keitora-worktrees/stella/target/tmp`
    (create the directory first).
  - Always pass `-j 4`. Wait for a quiet minute (no UBT, cl.exe or link.exe) before a build.
- `gpui/backend-real/src/flows/turns.rs` is not edited (B1); the only turn-engine change is the construction call in
  `gpui/backend-real/src/real.rs`. `collect_reply` / `flush_pending` in `crates/keitora-core/src/status/turns.rs` are
  unchanged.
- The shared checks in `crates/keitora-core/src/health/mod.rs` keep their wording, thresholds and severities; Tauri's
  health and engine tests must pass unchanged.
- No task numbers or "Stage N" in source or commit messages. Use placeholder names only (proj, alpha, C:/Users/x).
- End commits with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Stage whole files explicitly with `git add <paths>`. Never `git stash`. Never use `--no-verify`. Never commit `claude/`
  or `src-tauri/binaries/keitora-ptyd-*.exe`.
- Validation per stage: the touched crates' tests (`keitora-core`, `keitora-gpui-backend-real`, and `keitora-app` when a
  core move touches src-tauri), `cargo clippy -j 4 --workspace --all-targets -- -D warnings`, and `cargo fmt --all --check`.
  The full suite runs once at land prep. After any rebase, run the touched crates and clippy `--all-targets` again.
- Known load-only flakes (they pass alone): `while_recovery_waits_a_terminate_cancels_and_closes_only_a_settled_pane` and
  `the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend`. Rerun them alone; don't change them.
- Keep `WORKFLOW_STATE.json` current at every stage transition and commit.
