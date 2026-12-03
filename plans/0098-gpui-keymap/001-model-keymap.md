# 001 — model keymap

**Goal:** `gpui/model/src/keymap.rs` gains the real table and React's rules (proposal "Model").
**Prerequisites:** none.

## Implementation (tests first)
1. Tests (red): TS 19–26 (`cycle_project_*`), 27/28 model checks, 29/30 (diff), 31–35 (selects),
   36–38 (no view rows), 41/43 model halves; `when`/`run` for worktree prev/next, project prev/next,
   board.dispatch, help/font/perf; `cycle` with `None`/unknown; `keys_to_keystrokes` for every row on
   both platforms; `help_entries` (24 entries, React order, Board row `d`).
2. Code: `Dir`, `cycle`, `cycle_project`, `Command`, `Binding`, `DEFAULT_BINDINGS`, `binding`, `KeyCtx`,
   `Effect`, `Command::when`/`run`, `keys_to_keystrokes`, `help_entries`.
3. Top up `gpui/terminal/src/pane_keys.rs`: bare `pagedown` in `other_page_keys_go_to_the_app`;
   Alt+End and Meta+End in `only_a_bare_end_returns_to_live` (TS 40, 42).

## Validation
`cargo test -j 4 -p keitora-ui-model -p keitora-terminal` (env rule); clippy on the model.

## Commit
`feat(model): add the full keymap table and its binding rules`
