# 0098 — GPUI full keymap: implementation entry point

Proposal: `plans/0098-gpui-keymap/proposal.md` (read it whole; "Implementation decisions" pins names).
Branch: `llm/andrew/keitora/0098-gpui-keymap`, stacked on `8963fb1` (#96). Local only: no push, no PR.

## Stages (sequential; each one focused commit, tests first)
1. `001-model-keymap.md` — model table, `when`/`run`, cycles, `keys_to_keystrokes`, `help_entries`.
2. `002-app-keymap.md` — `gpui_binding`, generated `bind_keys`, new actions, board `d` as a binding,
   help reads the model table; resolution and table tests; help tests rewritten.
3. `003-shell-dispatch.md` — `run_command`, rail/store/diff accessors, hosted rail, help focus;
   behaviour tests.
4. `004-docs.md` — FRICTION.md and module docs.

Testing adds help screenshots (dark + light, mock backend, `--demo help:open`), inspected by eye.

## Rules
- TDD: failing test first, then code. New logic ships with tests in the same commit.
- Interim rule until #122: `cargo test` only on `-p keitora-ui-model -p keitora-ui-backend -p
  keitora-gpui -p keitora-gpui-perf -p keitora-terminal -p keitora-stream`, with `KEITORA_CONFIG_HOME`
  and `KEITORA_HOME` set to a fresh temp dir in the same command; stat the live config's mtime after
  each run. Builds `-j 4` after the tasklist/RAM check. No herdr, no real backend.
- No `#NNNN`, "Stage N" or plan paths in source or commit messages; placeholder names only.
- Per stage: the stage's tests, then the touched crates' tests, then
  `cargo clippy -j 4 -p keitora-ui-model -p keitora-gpui --all-targets -- -D warnings`.
