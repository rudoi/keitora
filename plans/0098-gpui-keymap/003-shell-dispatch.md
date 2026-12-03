# 003 — shell dispatcher and the new commands

**Goal:** every shell chord goes through `run_command` (proposal "Shell dispatcher", "Rail and store
additions", focus while the help is open, hosted rail).
**Prerequisites:** 002.

## Implementation (tests first)
1. Tests (red) in new `gpui/app/src/focus/tests/keymap.rs` (`mod keymap;` in `focus/tests.rs`):
   Ctrl+Down/Up cycle and keep the view; Ctrl+Right/Left switch project (mock `SetActiveProject`,
   wrapping); Ctrl+Shift+D opens the selected lane's diff, not in Board, not mid-switch, no reopen;
   Ctrl+2 → second lane + Focus (also from Board, also with the rail focused); Ctrl+5 with three
   lanes → nothing, no bytes; chords over a pane fire once, no `Input`/`Bytes`; `d` toggles the
   selected card's menu once, `d` with the menu focused closes it, `d` in the tag field is typed; with
   the help open, Ctrl+Down / Ctrl+2 / Ctrl+Shift+D keep the help focused and closing lands on the new
   owner.
2. Code: `RailStore::{available_lanes, project_keys}`, pub `active_key`, `hint_lane` over
   `available_lanes`; `RailView::{set_hosted, select_active_lane, switch_to_project, other_key}`, the
   hosted listener propagates; `DiffView::worktree`; `HelpOverlay::set_previous`; `KeyParts`,
   `run_command`, effect application; `keyboard_owner` returns the help while open; all shell
   listeners route through `run_command`.

## Validation
`cargo test -j 4 -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui` (env rule); clippy incl.
`--features keitora-gpui/perf,keitora-gpui/screenshot`.

## Commit
`feat(gpui): run every shell chord through one keymap dispatcher`
