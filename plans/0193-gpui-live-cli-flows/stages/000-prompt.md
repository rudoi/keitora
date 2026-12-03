# #193 implementation entry point

Proposal: `../proposal.md` (the source of truth; read it in full, including any refinement log).
Branch: `llm/andrew/keitora/0193-gpui-live-cli-flows` (from gpui-poc 574beb39).

The stages are sequential; build and test each before the next:
1. `001-live-switch-transfer.md`: the live flow gate, the live flow vet, the live transfer home, the narrow registry write,
   the handoff inject, the Codex child env, and the Antigravity refusal.
2. `002-live-update.md`: the live update pane (terminal), the live update-line vet, the target install, the Preview refusal
   while the user's app runs, and a real-server check of the update line with a neutral `npm.cmd` fake.

## Rules for every stage
- Tests ship with the code (`#[cfg(test)]`); untested new logic is not done.
- Never run a real agent CLI or npm. Never start, stop or attach to the live herdr.
- Git Bash env for every cargo run:
  - `for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done; unset KEITORA_BIN KEITORA_PANE`
  - `KEITORA_CONFIG_HOME` and `KEITORA_HOME` at fresh temp dirs.
  - Always pass `-j 4`.
- Never write under %USERPROFILE%\.keitora, %APPDATA%\keitora, the real ~/.claude or ~/.codex, or any real project.
- No task numbers or "Stage N" in source or commit messages. Use placeholder names only.
- End commits with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never `git stash`. Never use `--no-verify`. Never commit `claude/` or `src-tauri/binaries/keitora-ptyd-*.exe`.
- Validation per stage: the touched crates' tests, `cargo clippy -j 4 --workspace --all-targets -- -D warnings`, and
  `cargo fmt --all --check`. The full suite runs once at land prep.
- Known load-only flakes (they pass alone): `while_recovery_waits_a_terminate_cancels_and_closes_only_a_settled_pane` and
  `the_perf_overlay_samples_while_subscribed_and_stops_with_the_backend`. Rerun them alone; don't change them.
