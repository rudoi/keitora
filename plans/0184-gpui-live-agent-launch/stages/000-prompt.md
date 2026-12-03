# #184 implementation entry point

Proposal: `../proposal.md` (the source of truth; read it in full first).
Branch: `llm/andrew/keitora/0184-gpui-live-agent-launch` (from gpui-poc 2021d72e).

The stages are sequential, and each one is built and tested before the next:
1. `001-terminal-live-agents.md`: the signoff token reaches the terminal; live path check, grammar, PATH, recheck.
2. `002-real-launcher.md`: `RealCliLauncher`, the trait change, wiring, live `claude_projects`, `AgentArgs::launch`, autonomy,
   the hook-writer gap check.
3. `003-launch-errors.md`: "did not start", `AgentUpdatePrompt: codex`, `.cmd` seen, live fresh test.
4. `004-switch-default.md`: `default_live_agents()` follows `main-identity`; app contract test.
5. `005-real-cmd-check.md`: a real sandbox-server check that a typed `.cmd` line runs and exits.

## Rules for every stage
- Tests ship with the code (`#[cfg(test)]`); untested new logic is not done.
- Never run a real agent CLI. Never start, stop or attach to the live herdr.
- Git Bash env for every cargo run:
  - `for v in $(env | grep -o '^HERDR_[A-Za-z0-9_]*'); do unset "$v"; done; unset KEITORA_BIN KEITORA_PANE`
  - `KEITORA_CONFIG_HOME` and `KEITORA_HOME` point at fresh temp dirs.
  - Always pass `-j 4` to cargo.
- No task numbers or "Stage N" in source or commit messages. Use placeholder names only.
- End commits with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never `git stash`. Never use `--no-verify`. Never commit `claude/` or `src-tauri/binaries/keitora-ptyd-*.exe`.
- Validation per stage: the touched crates' tests, plus `cargo clippy -j 4 --workspace --all-targets -- -D warnings` and
  `cargo fmt --check`.
