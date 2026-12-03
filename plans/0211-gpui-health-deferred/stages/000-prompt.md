# #211 implementation entry point

Proposal: `../proposal.md` (the source of truth; read it in full, including its assumptions and any refinement log).
Plan branch: `llm/andrew/keitora/0211-gpui-health-deferred` (from gpui-poc 076a1c58).

**Build order (R1).** Stages 001–002 build now on gpui-poc. Stage 003 waits until #223 has landed, and 004–005 wait
until #224 has landed. Before each of those, rebase onto a gpui-poc that has it, and prove that with
`git merge-base --is-ancestor <head> HEAD`, not with a log range. Then re-check the proposal's assumptions against the
landed code. Where it differs, follow the landed code, record the difference in the refinement log, and keep the check
behaviour the proposal states.

The stages are sequential; build and test each before the next:
1. `001-version-skew.md`: the PATH CLI probe off the worker, `default_link_path` moved to core, `version_skew` report-only
   on the Main build's live homes.
2. `002-launch-records.md`: per-lane launch records on live launches, `HookFacts.last_launch`, `agent_start_refused`.
3. `003-turn-checks.md`: `TurnEngine::turn_health()` into the monitor; `completion_without_stop`, `turn_start_not_observed`.
4. `004-view-checks.md`: views, key health and hook evidence; `hooks_vs_herdr`, `herdr_unknown`.
5. `005-herdr-link-and-docs.md`: the link facts from `StatusLink`; `herdr_link`; module docs, packaging README, #178's table.

## Rules for every stage
- Tests ship with the code (`#[cfg(test)]`); untested new logic is not done.
- Never run a real agent CLI, and never run the `keitora` on PATH: the version probe is injected in every test. Never start,
  stop or attach to the live herdr; engine tests use `FakeHost`'s scripted `agent_list`.
- Never write under %USERPROFILE%\.keitora, %APPDATA%\keitora, the real ~/.claude or ~/.codex, or any real project. Real-
  projects tests run on a temp registry and a temp `status.db`.
- Git Bash env for every cargo run:
  - `for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done; unset KEITORA_BIN KEITORA_PANE`
  - `KEITORA_CONFIG_HOME` and `KEITORA_HOME` at fresh temp dirs.
  - Always pass `-j 4`. Wait for a quiet minute (no UBT, cl.exe or link.exe) before a build.
- The shared checks in `crates/keitora-core/src/health/mod.rs` keep their wording, thresholds and severities; Tauri's
  health tests must pass unchanged.
- No task numbers or "Stage N" in source or commit messages. Use placeholder names only (proj, alpha, C:/Users/x).
- End commits with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never `git stash`. Never use `--no-verify`. Never commit `claude/` or `src-tauri/binaries/keitora-ptyd-*.exe`.
- Validation per stage: the touched crates' tests (`keitora-core`, `keitora-gpui-backend-real`, and `keitora-app` when a
  core move touches src-tauri), `cargo clippy -j 4 --workspace --all-targets -- -D warnings`, and `cargo fmt --all --check`.
  The full suite runs once at land prep. After any rebase, run the touched crates and clippy `--all-targets` again.
- Known load-only flakes (they pass alone): `while_recovery_waits_a_terminate_cancels_and_closes_only_a_settled_pane` and
  `the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend`. Rerun them alone; don't change them.
- Keep `WORKFLOW_STATE.json` current at every stage transition and commit.
