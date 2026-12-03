# 002 — app keymap and generated bindings

**Goal:** the GPUI side of the table (proposal "App keymap", "Actions", "Board", "Help").
**Prerequisites:** 001.

## Implementation (tests first)
1. Tests (red) in `gpui/app/src/keymap.rs`: TS 1–18, 41/43 app halves, 44–46 via `win_key` + `resolve`;
   `every_binding_row_is_bound_in_its_context` widened to all rows and keystrokes; keystrokes ==
   `keys_to_keystrokes(keys)`; global rows == `FocusShell` rows; printable rows under `!Input` and
   outside `Terminal`; reserved #108 keys unbound; Tab/Shift+Tab/Ctrl+C in rail/board/help/Input/
   terminal stacks; `ctrl-left` in an Input stack is the Input's; AltGr `?`; all nine
   `SELECT_ACTIONS` resolve.
2. Code: actions `PrevWorktree, NextWorktree, PrevProject, NextProject, OpenDiffView` (focus),
   `DispatchSelected` (board); `GpuiBinding`, `gpui_binding`, `SELECT_ACTIONS`, `bind_keys`;
   `focus::bind_keys` calls it (search keeps its own binding); board `key_down` loses `d`.
3. `help.rs` reads `keitora_ui_model::keymap::help_entries()`; rewrite `help_tests.rs` (full Global list
   + Board row) and `focus/tests/help.rs` (model table + `gpui_binding`).
4. So `d` keeps working at this commit, the shell gets a `DispatchSelected` listener that toggles the
   selected card's menu; 003 folds it into `run_command`.

## Validation
`cargo test -j 4 -p keitora-ui-model -p keitora-gpui` (env rule); clippy `-p keitora-gpui --all-targets`.

## Commit
`feat(gpui): generate the key bindings and the help from the full keymap`
