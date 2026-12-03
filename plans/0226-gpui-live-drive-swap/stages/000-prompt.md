# #226 implementation entry point

Proposal: `../proposal.md` (the source of truth; read it in full, including any refinement log).
Branch: `llm/andrew/keitora/0226-gpui-live-drive-swap` (from gpui-poc bcc50465).

Background to read first: `plans/0200-gpui-drive-swap/proposal.md` (the swap waiter and the confirm),
`plans/0199-gpui-live-drive/proposal.md` (live drive serving, `Claims`, the `status.db` writer gate) and
`plans/0193-gpui-live-cli-flows/proposal.md` (live transfer, the narrow write, the handoff inject, the Antigravity refusal).

One stage:
1. `001-live-swap.md`: the live judge admits a swap, `serve_live_project` starts it, the waiter gets a live store and owns
   the claim, the Antigravity refusal, the vet before asking, the writer gate at OK, the leftover sweep, and `NO_SWAP`'s wording.

## Rules for every stage
- Tests ship with the code (`#[cfg(test)]`); untested new logic is not done.
- Never run a real agent CLI. Never start, stop or attach to the live herdr. Every test runs on the `FakeHost`, the lane
  launcher fake and the scripted Codex (`flows/fakes.rs`).
- Git Bash env for every cargo run:
  - `for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done; unset KEITORA_BIN KEITORA_PANE`
  - `KEITORA_CONFIG_HOME` and `KEITORA_HOME` at fresh temp dirs.
  - Always pass `-j 4`.
- Never write under %USERPROFILE%\.keitora, %APPDATA%\keitora, the real ~/.claude or ~/.codex, the user's real `status.db`,
  or any real project. Live-shaped tests use a test sandbox's registry and a temp `status.db` path.
- No task numbers or "Stage N" in source or commit messages. Use placeholder names only.
- End commits with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never `git stash`. Never use `--no-verify`. Never commit `claude/` or `src-tauri/binaries/keitora-ptyd-*.exe`.
- Validation per stage: the touched crates' tests (`keitora-ui-backend-real`, and the app's if touched),
  `cargo clippy -j 4 --workspace --all-targets -- -D warnings`, clippy on the main-identity build, and `cargo fmt --all --check`.
  The full suite runs once at land prep.
- Known load-only flakes (they pass alone): `while_recovery_waits_a_terminate_cancels_and_closes_only_a_settled_pane`,
  `the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend`, `an_ordinary_fresh_launch_waits_no_window` and
  `a_leftover_this_preview_claimed_is_refused_at_its_next_start`. Rerun them alone; don't change them, except where this
  task changes the behaviour they pin.
