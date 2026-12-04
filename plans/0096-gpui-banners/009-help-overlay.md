# 009 — keybinding help overlay

**Sequential.** After 008 (shares the overlays module and rail events); before 010. Rules: `000-prompt.md`.

## Goal

The help modal over `help_rows()` and a provisional binding table of what the GPUI app handles today,
opened by `?` and the rail's `shortcuts` button, closed by Esc, `?`, the backdrop or the close button,
with focus restored.

## Prerequisites

- 003 and 008 committed. **#98 re-checked:** if the full keymap landed, consume its table (only add
  `perf.toggle` and `help.toggle` rows if it lacks them) and skip the table module below.

## Implementation

Proposal sections "Keybinding help" (Provisional table, Coverage tests, Actions, Overlay, Focus, Keys),
"Rail changes", "Shell changes", "Tests" (Help, Layers).
1. `gpui/app/src/keymap.rs`: `Handled`, `HelpBinding`, `help_bindings()`, `help_entries()` with the rows
   in the table (ids, keys and labels verbatim from `keybindings.ts:173-350`).
2. `focus/mod.rs`: `ToggleHelp`, `CloseHelp` actions; `?` bound as `"?"` in
   `FocusShell && !Terminal && !Input`; `escape` and `?` to `CloseHelp` in the `KeybindingHelp` context.
   `focus/app_overlays.rs`: the `help` field and `window_overlays()`.
3. `gpui/app/src/help.rs`: `HelpOverlay`, `HelpEvent`, `KEY_CONTEXT`; backdrop with `occlude` and a
   `deferred(..).with_priority(layers::MODAL)`; card, chips, `Chip::Dash` as `–`, footer; takes focus on
   open, `FocusShell` restores it on close (remembered handle if it is still inside the shell, else the
   shell).
4. `rail.rs`: `RailEvent::OpenHelp`; **remove `UiStub::OpenShortcuts`** from `backend.rs` and its
   callers; the `rail_tests.rs` event test covers both buttons.
5. Tests: every Help item in the proposal's list, `every_binding_row_is_bound_in_its_context`,
   `scroll_rows_work_by_key`, and `help_paints_above_perf_and_below_a_toast` (all three open; a click at a
   point covered by all three hits the toast, then, with the toast dismissed, the help card).

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: all pass; `question_mark_in_a_pane_reaches_the_pane` passes (the pane's mock terminal receives
`?`, no help opens).

## Commit

```
feat(gpui): add the keybinding help overlay over a provisional binding table

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
