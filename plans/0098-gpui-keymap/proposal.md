# 0098 — GPUI full keymap and generated help

Task #98, row "Full keymap" of `plans/gpui-poc-completion.md`; roadmap item 8 of
`plans/gpui-poc-roadmap.md`. Branch `llm/andrew/keitora/0098-gpui-keymap`, stacked on the #96 head
`8963fb1` (see "Stacking").

## Goal

Every binding in `src/lib/keybindings.ts` works in the GPUI app as a GPUI action in a key context, with
React's `when`/`run` rules, and the keybinding help draws **the real table** instead of #96's
provisional one. All 46 tests of `src/lib/keybindings.test.ts` are ported to Rust and mapped one to one
(see "Test mapping").

## Scope

**In:**
- The whole `DEFAULT_BINDINGS` table (24 rows: 15 named rows plus `worktree.select.1..9`) as one
  model table: ids, keys, labels, groups and the `global` flag verbatim.
- React's `when`/`run` rules as pure model functions (`cycle`, `cycleProject`, and the per-binding
  rules), applied by the shell through one dispatcher.
- The bindings not handled by GPUI today: `worktree.prev`/`next` (Ctrl+Up/Down), `diff.open`
  (Ctrl+Shift+D), `project.prev`/`next` (Ctrl+Left/Right), and `board.dispatch` (`d`), moved from a
  key-down handler to a binding.
- `bind_keys` generated from the table. The provisional `HelpBinding` table in
  `gpui/app/src/keymap.rs` is replaced.
- The help overlay's rows generated from the real table: both groups, Global and Board.
- Tests: the 46 ports, keymap coverage and sync tests, Windows double-delivery tests, and the focus
  keys reserved for accessibility (#108).

**Out:**
- User-configurable keymaps and a JSON keymap: React has none either.
- New bindings that React doesn't have. "View switching" in the completion row means Cmd+N switching
  to the Focus view (`worktree.select.N` runs `setView("focus")`). React removed `view.*`, and 3 tests
  pin that absence.
- Accessibility work (#108): this task only reserves keys and records what #108 inherits.
- Help overlay visuals: #96 owns them. This task only changes the rows.
- `src/` (React) is not touched.

## Architecture

```
keitora_ui_model::keymap   (pure; cheap tests)
  Command, Binding, DEFAULT_BINDINGS, binding(id)
  KeyCtx, Effect, Command::when / Command::run
  cycle, cycle_project, keys_to_keystrokes
  help_entries()  ──► help_rows()  (existing)
             │
             ▼
keitora_gpui::keymap       (GPUI side)
  gpui_binding(Command) -> GpuiBinding { keystrokes, context, action | Directly }
                                         (exhaustive match: no command without a GPUI form)
  bind_keys(cx)  generated from DEFAULT_BINDINGS × gpui_binding, plus the help's own Esc/?
             │
             ▼
FocusShell (focus/mod.rs)  one on_action per action ──► run_command(Command)
  builds KeyCtx from the rail store, the board store and the view
  ──► Command::run ──► apply(Effect): rail select/switch, open_diff, zoom, perf, help, card menu
```

### Model (`gpui/model/src/keymap.rs`, extended)

- `pub enum Command`: `WorktreePrev, WorktreeNext, DiffOpen, SearchOpen, TerminalScrollUp,
  TerminalScrollDown, TerminalScrollToLive, FontIncrease, FontDecrease, FontReset, PerfToggle,
  HelpToggle, BoardDispatch, WorktreeSelect(u8), ProjectPrev, ProjectNext`. `WorktreeSelect(n)` holds
  1..=9; the app maps it through a 9-entry `SELECT_ACTIONS` array (a test checks all nine resolve), so
  the one non-exhaustive spot is covered by a test rather than the compiler.
- `pub struct Binding { id, keys, label, group: HelpGroup, global: bool, command: Command }`, and
  `pub const DEFAULT_BINDINGS: &[Binding]`, in React's order, with ids, keys and labels verbatim from
  `keybindings.ts:173-359`. `pub fn binding(id) -> Option<&'static Binding>`.
- `pub struct KeyCtx<'a> { view: ShellView, selected: Option<&'a str>, available: &'a [String],
  has_selected_card: bool, projects: &'a [String], active_project: &'a str }`. It mirrors React's
  `KeyCtx` data fields; the callbacks become `Effect`s. `ShellView` is the existing
  `attention::ShellView` (Focus, Grid, Board).
- `pub enum Effect { Select(String), SelectAndFocus(String), OpenDiff(String), SwitchProject(String),
  FontIncrease, FontDecrease, FontReset, TogglePerf, ToggleHelp, OpenCardMenu }`.
- `Command::when(self, &KeyCtx) -> bool` and `Command::run(self, &KeyCtx) -> Option<Effect>`, rule for
  rule from React. `run` returns `None` when React's `run` would do nothing; the pane-handled
  commands (`SearchOpen` and the three scroll keys) always return `None`, and the three scroll rows'
  `when` is false in every view (React's `when: () => false`). The dispatcher calls `run`
  only when `when` holds, as `useKeybindings` does.
- `pub fn cycle(list, current: Option<&str>, dir) -> Option<&str>` (React's private `cycle`) and
  `pub fn cycle_project(names, active, dir) -> Option<&str>`. `dir` is `pub enum Dir { Prev, Next }`.
- `pub fn keys_to_keystrokes(keys: &str, mac: bool) -> Vec<String>`: React's notation in GPUI's
  spelling, used by the sync test. `Cmd` becomes `ctrl-` (or `cmd-` on a Mac); Up/Down/Left/Right
  become `up`/`down`/`left`/`right`; `PageUp` becomes `pageup` and `End` becomes `end`; a letter is
  lowercased; `?` stays `?`; `Minus` becomes `-`; `Plus` becomes **both** `=` and `+`, for React's
  "+ or =" rule. Example: `Cmd+Plus` gives `["ctrl-=", "ctrl-+"]`.
- `pub fn help_entries() -> Vec<HelpEntry>`: `DEFAULT_BINDINGS` mapped to the existing `HelpEntry`.
  `help_rows`/`key_chips` are unchanged.

### App keymap (`gpui/app/src/keymap.rs`, rewritten)

- `pub enum Handled { Binding, Directly }` stays.
- `pub struct GpuiBinding { keystrokes: &'static [&'static str], context: &'static str, action:
  Option<fn() -> Box<dyn Action>>, handled: Handled }`.
- `pub fn gpui_binding(cmd: Command) -> GpuiBinding`, an exhaustive `match`, so adding a `Command`
  without a GPUI form doesn't compile. Keystroke lists are `const` slices built with `chord!` (a const
  `if cfg!`), since `KeyBinding::new` wants `&'static str` (FRICTION "KeyBinding::new wants a
  &'static str").
- Contexts:

  | rows | context | why |
  |---|---|---|
  | `global: true` rows (worktree.prev/next, diff.open, font.*, perf.toggle, worktree.select.N, project.prev/next) | `FocusShell` | Matches over a focused pane and over Inputs (React's `global` bypasses the input guard and `isGlobalAppChord`), **except** where an Input binds the same chord deeper: gpui_base's `Input` binds `ctrl-left`/`ctrl-right` (word movement; all four `cmd-arrows` on macOS), which win inside text fields (departure 7) |
  | `help.toggle` | `FocusShell && !Terminal && !Input` | Unchanged from #96: `?` types into panes and fields |
  | `board.dispatch` | `Board && !Input` | `d` types into the tag filter's field |
  | `search.open` | `Terminal` → `OpenSearch` | The pane's own binding (`focus/pane/search.rs`), unchanged |
  | `terminal.scrollUp`/`Down`/`ToLive` | Directly, in `TerminalPane::on_key_down` | Unchanged; React lists them for the help only |

- `pub fn bind_keys(cx)` emits one `KeyBinding` per keystroke of every `Handled::Binding` row,
  except `search.open`, whose binding stays in `search::bind_keys` next to the search field's own keys.
  The coverage test still checks it. It also emits the help's internal `escape`/`?` → `CloseHelp` in
  `help::KEY_CONTEXT`. `focus::bind_keys` calls it in place of its hand-written list.
  `rail::bind_keys` keeps its `Rail`-context Ctrl+1..9 for the rail-as-root run (`--view rail`), where
  there is no shell.
- `HELP_CONTEXT` stays public (the `help.toggle` context).

### Actions

Extend the existing action lists; don't fork them.
- `focus`: add `PrevWorktree, NextWorktree, PrevProject, NextProject, OpenDiffView` to
  `gpui_kit::actions!(focus, [...])`. The existing `ZoomIn, ZoomOut, ZoomReset, TogglePerf, ToggleHelp,
  CloseHelp` stay. (`OpenDiffView` because `RailEvent::OpenDiff` and `DiffEvent` already exist.)
- `rail`: `SelectLane1..9` stay.
- `board`: add `DispatchSelected`, an action in `board/mod.rs`, bound in `Board && !Input` and handled
  by the **shell** (actions bubble from the board to the shell root), so `has_selected_card` goes
  through the same `KeyCtx`.

### Shell dispatcher (`gpui/app/src/focus/mod.rs`)

- `fn key_ctx_parts(&self, cx) -> KeyParts` collects owned data: the view (`ShellView::from(self.view)`);
  `selected` (the **ready-filtered** `focus_target().worktree`: React's `selected` never names another
  project's worktree, while GPUI's raw `ui.selected` still does until a switch settles, so the raw value
  would open `open_diff(new_key, stale_name)`); `available` (the available lanes, in rail order, of the
  group whose key is `active_key()`, the same rule as `lane_hint_badges`; **empty while the active
  project isn't ready**, so Ctrl+N/Ctrl+arrows do nothing mid-switch instead of parking a pending
  select on the already-active project); `has_selected_card`
  (`board.store().selected().is_some()`); `projects` (registry keys in registry order, `snap.projects`,
  React's `registryProjects`); and `active_project` (the active registry key, `""` when none).
- `fn run_command(&mut self, cmd, window, cx)`: build the `KeyCtx`, tell the rail a non-modifier key
  came (the hint reducer's `OtherKey`, as React's `useModifierHint` hides the numbers on any key), and
  if `cmd.when(ctx)`, apply `cmd.run(ctx)`:
  - `Select(name)` → the rail selects `name` in the active project **without** emitting
    `LaneSelected`, so the view doesn't change (React's `setSelected` alone).
  - `SelectAndFocus(name)` → the existing lane select, which emits `LaneSelected` → Focus view.
  - `OpenDiff(name)` → nothing if the diff is already open on `name` (needs a new
    `DiffView::worktree()` accessor; only `key()` exists today); otherwise
    `open_diff(active_project, name)`.
  - `SwitchProject(key)` → the rail's project switch (`backend.set_active_project`).
  - Font effects go to `zoom(FontZoom::..)`, and `TogglePerf`/`ToggleHelp` to the existing
    `toggle_perf`/`toggle_help`.
  - `OpenCardMenu` → `board.toggle_menu(selected_id, window, cx)`.
- **Focus while the help is open** (review M1). `keyboard_owner` (`focus/mod.rs`) ignores the help
  today, so a global chord that shows a new pane (Ctrl+arrows, Ctrl+N) or opens the diff would hand
  the keyboard to the pane/diff and leave the help drawn without focus (Esc and `?` then reach the
  terminal). Fix: while the help is open, `keyboard_owner` returns the help's handle, and whatever would
  have taken focus becomes the help's `previous` (a new `HelpOverlay::set_previous`), so closing the
  help lands there. Tested for Ctrl+Down, Ctrl+2 and Ctrl+Shift+D with the help open.
- Every shell action listener calls `run_command`, the existing zoom/perf/help/select ones included.
  `CloseHelp` is not a table command, so its listener stays as it is. The `on_select!` macro maps
  `SelectLaneN` to `Command::WorktreeSelect(N)`.
- **The rail's own Ctrl+1..9** (review M3). With the rail focused, the deeper `Rail`-context binding
  dispatches `SelectLaneN` at the rail, whose `on_select_lane!` listener handles it before the shell.
  Fix: `RailView` gets `hosted: bool` (`RailView::set_hosted`, called by `FocusShell::new`); hosted, its
  listener calls `cx.propagate()` so the shell's dispatcher runs. Standalone (`--view rail`) is
  unchanged. Tested with the rail focused.
- A `when` that is false still consumes the chord. React does the same over a terminal
  (`isGlobalAppChord` stops the PTY seeing it), and outside one nothing else in the app binds these
  chords.

### Rail and store additions (`gpui/app/src/rail.rs`, `gpui/app/src/store.rs`)

- `RailStore`: `pub fn available_lanes(&self) -> Vec<String>` (empty unless the active project is ready;
  else the `lane_hint_badges` names of the group keyed `active_key()`), `pub fn project_keys(&self) ->
  Vec<String>` (`snap.projects` names, registry order), and `active_key` made `pub`. `hint_lane` is
  rewritten over `available_lanes` so Ctrl+N and the drawn numbers keep one rule.
- `RailView`: `pub fn select_active_lane(&mut self, name, focus: bool, cx)`. It selects in the active
  project (the `select_lane` path) and emits `LaneSelected` only when `focus`. `select_by_number` is
  rewritten over it. Also `pub fn switch_to_project(&mut self, key, cx)`, a public wrapper of
  `switch_project`, and `pub fn other_key(&mut self, cx)` for the hint reducer's `OtherKey`.

### Board (`gpui/app/src/board/mod.rs`)

- The `d` branch of `key_down` goes away (Escape-cancels-drag stays). `DispatchSelected` is bound to
  `d` in `Board && !Input`. `!Input` holds on every prefix of the context stack
  (`gpui-pre-0.3.14/src/keymap/context.rs`), so `d` typed in the tag filter's field (`BoardTagFilter >
  Input`) stays text. FRICTION's "`d` is a key-down handler, not a binding" entry is rewritten: the
  `!Input` predicate solves what the handler worked around.

### Help (`gpui/app/src/help.rs`)

- `HelpOverlay::new` reads `keitora_ui_model::keymap::help_entries()`, and the module doc drops
  "provisional". The help now draws two sections. **Global:** Ctrl ↑, Ctrl ↓, Ctrl Shift D, Ctrl F,
  Shift PageUp, Shift PageDown, End, Ctrl +, Ctrl −, Ctrl 0, Ctrl Shift P, ?, Ctrl 1 – 9, Ctrl ←,
  Ctrl →. **Board:** d.

## Keys, contexts and Windows

- **The root's Tab, Shift+Tab and Ctrl+C.** `gpui_base::Root` binds `tab`/`shift-tab` (focus
  traversal) and `ctrl-c` (Copy) in its context. The pane already binds them again in `Terminal`
  (`focus/pane.rs` `bind_keys`), so the terminal still receives Tab, Shift+Tab and Ctrl+C. **Decision:**
  the rail, board and help do **not** rebind Tab or Shift+Tab. The root's focus traversal is exactly
  the mechanism #108 needs, and shadowing it in the rail would take it away. `ctrl-c` in the rail is
  the root's harmless Copy. A test pins it: in the Rail, Board and help stacks `tab`/`shift-tab`
  resolve to the root's `Tab`/`TabPrev`; in the Terminal stack they resolve to the pane's `SendKey`,
  and `ctrl-c` to `ClipboardChord`.
- **Keys reserved for #108.** No table binding may use `tab`, `shift-tab`, `enter`, `space`,
  `escape`, plain arrows, `home`, `pageup`/`pagedown` without Shift, or `f6`. The table test enforces
  it. The only exceptions are the help's internal `escape` → `CloseHelp` and the pane's direct keys
  (Shift+PageUp/Down and End while the live pill shows).
- **Ctrl+arrows are taken.** The four Ctrl+arrow chords are global, as in React, so they never reach a
  shell in a pane. That matches React; #108 must not use Ctrl+arrows for navigation.
- **Windows double delivery.** The risk is a printable key acting twice: once as a binding on
  `WM_KEYDOWN` and once as text on `WM_CHAR`. GPUI's Windows loop calls `translate_accelerator` first,
  which runs `handle_keydown_msg`; **only when that keydown is not handled** does it call
  `TranslateMessage`, the call that generates `WM_CHAR` (`gpui-pre-windows-0.3.14/src/platform.rs`
  `run` and `translate_accelerator`; `events.rs` `handle_char_msg`). So a key a binding consumes never
  produces a `WM_CHAR`, the same rule the test platform's `Window::dispatch_keystroke` follows (it
  drops `key_char` once the keydown is handled). The remaining holes, each tested:
  - **A listener that acts and then propagates** would let the `WM_CHAR` through. The dispatcher
    never propagates: a `when` that is false still consumes (Ctrl+5 with three lanes over a pane sends
    the terminal no bytes).
  - **Chords over a pane** fire their action exactly once, and the mock terminal records no `Input`
    and no `Bytes` (Ctrl+=, Ctrl+Shift+P, Ctrl+Down, Ctrl+2, Ctrl+Shift+D).
  - **Printable bindings** (`?`, `d`) are bound only under `!Input` and outside `Terminal`, so the
    key reaches a text field or pane as text, once (`?` in a pane: one `Input("?")`; `d` in the tag
    filter's field: typed once, no menu).
  - **`?` then `?`**: open then close, never toggling twice per press; **`d` with the menu focused**
    closes it (React toggles).
  - **Windows-shaped keystrokes.** A helper builds keystrokes as Windows delivers them:
    `get_keystroke_key` folds Shift into OEM **and digit** keys (`need_to_convert_to_shifted_key`
    includes `VK_0`..`VK_9`), so Ctrl+Shift+= is `ctrl-+`, Ctrl+Shift+- is `ctrl-_`, Ctrl+Shift+1 is
    `ctrl-!`, `?` is key `?` with no Shift; letters stay lowercase with Shift kept (`ctrl-shift-d`);
    Ctrl+letter carries no `key_char` (control characters are dropped). `ctrl-_` must not zoom out and
    `ctrl-!` must not select a lane.
  - **AltGr** (`should_match` on Windows matches an unmodified binding by `key_char` whatever the
    modifiers): an AltGr chord typing `?` would open the help outside text fields; under `!Input` /
    `!Terminal` it stays text. Pinned by a resolution test.

## Parity departures

1. **Main modifier.** React's `Cmd` matches Meta **or** Ctrl on every platform. GPUI binds Ctrl on
   Windows/Linux and Cmd on macOS (`chord!`). The Win key is the OS's, and on a Mac Ctrl+1..9 stays
   free for terminals.
2. **No `matchesKey` / `isGlobalAppChord` / `isFindChord` functions.** GPUI's own keystroke matcher and
   key contexts do their job. "Global" means bound in `FocusShell`. The tests check what the real
   keymap resolves for Windows-shaped keystrokes in a given context stack.
3. **`d` fires from anything non-editable inside the board**, as in React (not only when the board root
   has focus, as the old key-down handler did).
4. **The help takes focus** (from #96, unchanged).
5. **Ctrl+F outside a terminal** does nothing. React only `preventDefault`s it to keep the webview's
   find bar shut, and GPUI has no such bar.
6. **Pane scroll keys and End** stay directly handled by the pane. React's rows for them are
   `when: () => false` help entries, so they map to `Handled::Directly`.
7. **Ctrl+Left/Right inside text fields move by word** (gpui_base's `Input` binds them deeper; on macOS
   all four Cmd+arrows). React's global chords fire even in inputs. Kept: standard text editing wins
   in a field, and the chords work everywhere else (rail, board, help, panes).
8. **Mid-switch**: while a project switch hasn't settled, Ctrl+N, Ctrl+arrows and Ctrl+Shift+D do
   nothing (the project chords too, found in the code review: a fast double Ctrl+Right would cycle
   from the project being left) (React reads already-switched state, so it never sees a stale selection).

## Stacking

**Decision (refine): stay stacked on #96 (`8963fb1`).** The review pointed out that review fixes to #96's
`keymap.rs`/`help.rs` will conflict with this branch; accepted: the rebase resolves them once, and
waiting for #96 would block the task. #98 replaces #96's seam: `keymap.rs`'s provisional table, `help.rs`'s
row source and the `?`/`CloseHelp` bindings. Without #96 there's no help overlay to feed. After #96
lands: `git rebase --onto gpui-poc 8963fb1`. Every commit here touches only #98's own changes; there
are no fixups of #96 commits.

## Decisions #108 inherits

- Focus traversal is the window root's Tab/Shift+Tab, in every non-terminal context. The keymap
  doesn't shadow it, and a test pins it. Inside text fields gpui_base's `Input` binds `tab` itself
  (`IndentInline`), so Tab doesn't leave a field; #108 decides whether single-line fields should let it.
- The reserved keys above stay unbound by the keymap.
- Ctrl+arrows are app chords everywhere.
- The help takes focus in `KeybindingHelp` but doesn't trap Tab. A modal focus trap is #108's
  (`gpui_base` already has a trap walker in `root.rs`).
- Actions are named per command (`focus::PrevWorktree`, …), so an accessibility layer can list them
  with their keystrokes via `Window::bindings_for_action`.

## Test mapping (TS → Rust)

Model tests are in `gpui/model/src/keymap.rs`. App resolution tests are in `gpui/app/src/keymap.rs`
(`#[cfg(test)]`, against a keymap built by `focus::bind_keys` and resolved with
`KeyBindingContextPredicate`/context stacks). Behaviour tests are in
`gpui/app/src/focus/tests/keymap.rs`. "Ctrl" means the platform's main modifier (`chord!`).

| # | TS test (describe → it) | Rust test |
|---|---|---|
| 1 | Plus → matches Cmd+Plus typed as Cmd+Shift+= (key '+') | app `zoom_in_matches_shift_equals_as_windows_delivers_it` (`ctrl-+`, Shift folded) |
| 2 | Plus → matches Cmd+Plus typed as bare Cmd+= | app `zoom_in_matches_bare_ctrl_equals` |
| 3 | Plus → matches the Windows/Linux Ctrl path | app `zoom_in_matches_on_ctrl_not_the_windows_key` (Ctrl resolves; Win+= does not, departure 1) |
| 4 | Plus → does not match a bare '+' | app `bare_plus_does_not_zoom` |
| 5 | Shift → matches Cmd+Shift+D (meta path) | app `diff_chord_matches_ctrl_shift_d` |
| 6 | Shift → matches the Windows/Linux Ctrl+Shift+D path | app `diff_chord_matches_the_windows_shape` (lowercase key, Shift kept, no `key_char`, as Windows sends it; plus a `D` key_char shape as macOS sends it) |
| 7 | Shift → does NOT match plain Ctrl+D | app `plain_ctrl_d_is_not_the_diff_chord_and_reaches_the_pane` |
| 8 | Shift → requires Shift when the binding names it | app `diff_chord_requires_shift` |
| 9 | Minus → matches Cmd+Minus | app `zoom_out_matches_ctrl_minus` |
| 10 | Minus → does not match a bare '-' | app `bare_minus_does_not_zoom` |
| 11 | Minus → does not match Cmd+Shift+- (key '_') | app `ctrl_underscore_does_not_zoom_out` |
| 12 | Cmd+0 → matches Cmd+0 | app `zoom_reset_matches_ctrl_zero` |
| 13 | Cmd+0 → does not match a bare '0' | app `bare_zero_does_not_reset` |
| 14 | regressions → still matches existing Cmd+1 | app `ctrl_one_selects_lane_one` |
| 15 | regressions → rejects when Alt is also held | app `alt_blocks_a_chord` |
| 16 | regressions → rejects a stray Shift (Shift+Cmd+1) | app `stray_shift_blocks_a_digit_chord` (`ctrl-!` as Windows sends it, and `ctrl-shift-1`) |
| 17 | isGlobalAppChord → treats Cmd+Plus/Minus/0 as global | app `font_chords_are_global_over_a_pane` (resolve in the `Terminal` stack) |
| 18 | isGlobalAppChord → does not treat a plain key as global | app `a_plain_key_is_not_global_over_a_pane` |
| 19–26 | cycleProject × 8 | model `cycle_project_forward_wraps_last_to_first`, `…_backward_wraps_first_to_last`, `…_forward_from_middle`, `…_backward_from_middle`, `…_single_is_none`, `…_empty_is_none`, `…_unknown_forward_is_first`, `…_unknown_backward_is_last` |
| 27 | perf.toggle → is a global Cmd+Shift+P chord | **already ported by #96**: `focus/tests/perf.rs` `perf_toggle_is_bound_to_ctrl_shift_p_in_the_shell`. #98 adds the model check `perf_toggle_is_a_global_ctrl_shift_p_row` |
| 28 | perf.toggle → run toggles the overlay | **already ported by #96**: `perf_toggle_toggles_the_overlay`. #98 adds model `perf_toggle_runs_toggle_perf` |
| 29 | diff.open → opens the diff for the selected worktree | model `diff_open_opens_the_selected_worktree` + behaviour `ctrl_shift_d_opens_the_selected_worktrees_diff` |
| 30 | diff.open → disabled with no selection or outside focus/grid | model `diff_open_needs_a_selection_and_a_terminal_view` |
| 31 | worktree jump → Cmd+2 sets selected index 1 and view focus | model `select_two_selects_the_second_and_focuses` + behaviour `ctrl_two_selects_the_second_lane_and_shows_focus` |
| 32 | worktree jump → Cmd+1 sets selected index 0 | model `select_one_selects_the_first_and_focuses` |
| 33 | worktree jump → Cmd+4 when false with 3 worktrees | model `select_four_is_off_with_three_worktrees` |
| 34 | worktree jump → Cmd+3 when true with 3 worktrees | model `select_three_is_on_with_three_worktrees` |
| 35 | worktree jump → all 9 bindings exist | model `all_nine_select_rows_exist` |
| 36–38 | view.board / view.focus / view.grid no longer exist | model `no_view_board_row`, `no_view_focus_row`, `no_view_grid_row` |
| 39 | pane scroll → Shift+PageUp/PageDown map to up/down | **already ported**: `gpui/terminal/src/pane_keys.rs` `shift_page_keys_page_through_history` |
| 40 | pane scroll → bare or otherwise-modified left for the app | **already ported**: `pane_keys.rs` `other_page_keys_go_to_the_app` (checked case for case at implementation; missing cases added there) |
| 41 | pane scroll → listed bindings the keymap never claims | model `page_rows_are_listed_not_global_and_never_on` (when false in Focus/Grid/Board) + app `page_keys_resolve_to_nothing_in_any_stack` |
| 42 | isScrollToLiveKey → matches bare End only | **already ported**: `pane_keys.rs` `only_a_bare_end_returns_to_live` (checked case for case) |
| 43 | isScrollToLiveKey → listed binding the keymap never claims | model `end_row_is_listed_not_global_and_never_on` + app `end_resolves_to_nothing_in_any_stack` |
| 44 | isFindChord → matches plain Ctrl/Cmd+F, either case | app `find_chord_matches_ctrl_f_either_case` (Windows shape: key `f`, no key_char, CapsLock or not; plus a `F` key_char shape) |
| 45 | isFindChord → leaves Shift, Alt and unmodified F alone | app `find_chord_leaves_shift_alt_and_bare_f_alone` |
| 46 | isFindChord → is the search.open binding's chord | app `find_chord_is_the_search_open_row` |

41 new Rust ports, 2 from #96 and 3 already in `pane_keys.rs`: all 46 mapped.

**Beyond the ports:**
- **Model:** `when`/`run` for worktree.prev/next (cycle, `>1` rule), project.prev/next (`>1` rule),
  board.dispatch (`Board` view and a selected card), help/font rules; `cycle` (null and unknown
  positions); `keys_to_keystrokes`; `help_entries` order, with both groups drawn.
- **App table:** every `Binding` row resolves to its action in its context
  (`every_binding_row_is_bound_in_its_context`, kept and widened); `gpui_binding` keystrokes equal
  `keys_to_keystrokes(keys)` (help can't drift from the bindings); global rows are exactly the
  `FocusShell` ones; printable rows carry `!Input` and exclude `Terminal`; reserved #108 keys are
  unbound; the root's Tab/Shift+Tab/Ctrl+C resolve as described.
- **Behaviour** (`focus/tests/keymap.rs`, mock backend):
  - Ctrl+Down/Up cycle lanes and keep the view (Board stays Board).
  - Ctrl+Right/Left switch the active project (mock `set_active_project` is called with the next or
    previous registry key, wrapping).
  - Ctrl+Shift+D opens the diff for the selected lane, does nothing in Board or with no selection,
    and doesn't reopen an open diff.
  - `d` on the board toggles the selected card's menu once; `d` in the tag filter's field is typed and
    opens no menu.
  - Global chords over a focused pane fire once and send the terminal nothing.
  - `?` from the rail opens the help (focused, not a text sink).
  - Ctrl+Down while the help is open still cycles (it is global, as in React).
  - With the help open, Ctrl+Down / Ctrl+2 / Ctrl+Shift+D keep focus in the help; closing it lands
    on the newly shown pane / diff.
  - Ctrl+2 with the rail focused goes through the shell's dispatcher (the hosted rail propagates).
  - Mid-switch (active project not ready): Ctrl+Shift+D and Ctrl+Down do nothing.
  - Ctrl+5 with three lanes over a pane: no action, no bytes.
  - `d` with the card menu focused closes it.
- **Resolution extras:** `ctrl-left` in a `FocusShell > ... > Input` stack resolves to the Input's word
  movement (departure 7); the Tab test includes the Input stack; the AltGr `?` shape.
- **Kept from #96:** `question_mark_in_a_pane_reaches_the_pane`, the perf tests. **Rewritten:**
  `focus/tests/help.rs` (imports `help_bindings`/`Handled` from the provisional table: switch to the
  model table + `gpui_binding`) and `help_tests.rs` (asserts the 10 provisional rows and no Board
  section: now the full Global list and the Board `d` row). Behaviour tests live in a new
  `focus/tests/keymap.rs` (`mod keymap;` in `focus/tests.rs`).

## Dependencies

- #96's help seam (stacked). No backend, task-store or herdr changes. The mock backend's
  `set_active_project` and the board/diff mocks already exist.

## Risks

- **Ctrl+Left/Right steal word movement from shells in panes.** That's parity: React's `global` does
  the same. Recorded for #108 and the parity notes.
- **Rail standalone (`--view rail`) keeps only Ctrl+1..9.** It has no shell, as today.
- **Non-US layouts:** `?` and `+` rely on GPUI's `key_char` match, and on AZERTY Ctrl+digit arrives
  as `ctrl-&` etc. (Windows folds the layout's char into digit keys), so Ctrl+N doesn't fire there;
  React has the same problem with `e.key`. Live smoke owed.
- **Routing every shell action through `run_command`** changes working handlers (zoom, perf, help,
  select). The existing tests for them stay and must pass unchanged.

## Open questions (resolved in refine)

- Rebind Tab in the rail? → No (see "Keys, contexts and Windows").
- Stacking → stay stacked.

## Implementation decisions (singletonized)

Pinned here so each stage has nothing left to decide.

- **Existing ports to top up** (`gpui/terminal/src/pane_keys.rs`): `other_page_keys_go_to_the_app`
  lacks TS 40's bare `pagedown`; `only_a_bare_end_returns_to_live` lacks TS 42's Alt+End and
  Meta+End. Add those asserts (keitora-terminal tests are allowed under the interim rule).
- **Model names:** `Dir { Prev, Next }`; `cycle(list: &[String], current: Option<&str>, dir: Dir) ->
  Option<&str>`; `cycle_project(names: &[String], active: &str, dir: Dir) -> Option<&str>`;
  `DEFAULT_BINDINGS` is a `pub static` slice of 24 `Binding`s (ids for the nine selects written out).
  `Command` derives `Clone, Copy, Debug, PartialEq, Eq`. `Effect` derives `Clone, Debug, PartialEq, Eq`.
- **App names:** `keymap::GpuiBinding`, `keymap::gpui_binding`, `keymap::bind_keys`,
  `keymap::SELECT_ACTIONS: [fn() -> Box<dyn Action>; 9]`, `keymap::HELP_CONTEXT` (kept),
  `keymap::BOARD_CONTEXT = "Board && !Input"`. Actions `focus::{PrevWorktree, NextWorktree,
  PrevProject, NextProject, OpenDiffView}`, `board::DispatchSelected`.
- **Shell:** `FocusShell::run_command(&mut self, cmd: Command, window, cx)`; `KeyParts { view,
  selected: Option<String>, available: Vec<String>, has_selected_card: bool, projects: Vec<String>,
  active_project: String }` with `fn ctx(&self) -> KeyCtx<'_>`.
- **Rail:** `RailView::{set_hosted, select_active_lane(name, focus, cx), switch_to_project(key, cx),
  other_key(cx)}`; `RailStore::{available_lanes, project_keys}`, `active_key` pub.
- **Help:** `HelpOverlay::set_previous(&mut self, handle: WeakFocusHandle)`; `DiffView::worktree(&self)
  -> &str`.
- **Test helper:** `win_key(mods: &str, key: &str, key_char: Option<&str>) -> Keystroke` in the app
  keymap tests (Windows shapes), and `resolve(cx, stack: &[&str], ks) -> Option<String>` returning the
  action name the real keymap picks for a context stack (deepest match first, as GPUI dispatches),
  built with `KeyContext::parse` per stack entry and `Keymap::bindings_for_input`.
- **Stacks used:** rail `["Root", "FocusShell", "Rail"]`; pane `["Root", "FocusShell", "Terminal"]`;
  board `["Root", "FocusShell", "Board"]`; tag field `["Root", "FocusShell", "Board",
  "BoardTagFilter", "Input"]`; help `["Root", "FocusShell", "KeybindingHelp"]`; search field
  `["Root", "FocusShell", "Terminal", "TerminalSearch", "Input"]`. (Exact context names checked at
  implementation against `root.rs`, `search.rs` and the Input's context.)
- **Files touched:** `gpui/model/src/keymap.rs`; `gpui/terminal/src/pane_keys.rs` (test asserts);
  `gpui/app/src/keymap.rs`; `gpui/app/src/focus/mod.rs`; `gpui/app/src/rail.rs`;
  `gpui/app/src/store.rs`; `gpui/app/src/board/mod.rs`; `gpui/app/src/help.rs`;
  `gpui/app/src/help_tests.rs`; `gpui/app/src/diff/mod.rs`; `gpui/app/src/focus/tests.rs`;
  `gpui/app/src/focus/tests/help.rs`; new `gpui/app/src/focus/tests/keymap.rs`; `gpui/FRICTION.md`.
