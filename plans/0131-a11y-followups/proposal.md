# 0131 — Accessibility follow-ups

Branch `llm/andrew/keitora/0131-a11y-followups`, off gpui-poc `bedea7ee`. Task #131, the
follow-ups recorded by the accessibility work (`plans/0108-gpui-a11y/`: R1, the Tab-stop
departures, R5).

## Goal

Four follow-ups:
1. Cached views keep their accessibility nodes under a screen reader, so they can stay cached.
2. A keyboard user can move between the app's regions even when the terminal holds Tab.
3. The board's cards, the tag filter and the dialog footers are reachable from the keyboard.
4. Menus say which items are disabled and which rows are separators or headings.

## Patch order (agreed)

- **The other lanes:** none has a vendored GPUI patch in flight or planned (asked
  2026-11-29). This task takes `gpui-pre/0002` and `gpui-component/0004`.
- **`apply.ps1` order:** gpui-pre-windows, gpui-pre, gpui-base, gpui-component.
- **The series:** the new gpui-pre patch builds on `0001` (glyph animation, which
  also touches `window.rs`).

## 1. `gpui-pre/0002-a11y-cached-view-replay`

**Problem.**
- `Window::reuse_prepaint` replays a cached view's hitboxes, tooltips, dispatch subtree,
  element states, layouts and deferred draws, but not its accessibility nodes.
- So under a screen reader, a reused view's nodes vanish for that frame. Focus falls to the
  window root and live regions re-announce.
- The app works around it: `a11y::cached_view` draws every cached view uncached while a11y
  is active. That costs a full re-render per drawn frame for AT users (0108 R1).

**How nodes are built.**
- During prepaint, an element with an id and a role pushes a node (`element.rs`). Nodes are
  finished into `A11yNodeBuilder::all_nodes` in post-order as they pop, and each one's id is
  added to its parent's children.
- So everything a view produced in one prepaint is a contiguous slice of `all_nodes`, and its
  top-level nodes are the ones in that slice that no other node in it lists as a child (in
  sibling order, since post-order keeps sibling order).
- Bounds and focus ids are recorded in prepaint (`node_bounds`, `set_focusable` and
  `set_focus` in `div.rs`). Action listeners are recorded in paint (`on_a11y_action`). All
  three maps are cleared in `begin_frame`.

**Fix (`src/window.rs`, `src/window/a11y.rs`).**
- `PrepaintStateIndex` gains `a11y_nodes_index` (the length of `all_nodes`), so a view's
  `prepaint_range` also spans its nodes. `prepaint_index()` fills it, as zero while inactive.
- **Keeping the previous frame:**
  - `A11yNodeBuilder` keeps the previous frame's finished nodes: `finalize` clones the list
    into the `TreeUpdate`, and keeps it as `prev_nodes`.
  - `A11y::begin_frame` keeps the previous `node_bounds`, `focus_ids` and
    `action_listeners` in `prev_*` maps instead of clearing them. In debug builds, the
    previous frame's node info is kept too.
  - It also notes whether the previous frame was active.
- **Replay.** `reuse_prepaint` replays the range when a11y is active, the previous frame was
  active, and the range is within the previous nodes:
  - copy the slice's nodes, marking their ids as seen;
  - add the slice's top-level ids to the current parent node's children;
  - copy their bounds and focus ids, and move their action listeners (like mouse
    listeners, they are taken from the rendered frame);
  - set the a11y focus if the window's focus id belongs to a replayed node, and restore an
    active descendant that was inside the slice.
- **Otherwise nothing is replayed.** One frame drawn between activation and its
  `window.refresh()` can't replay, but the refresh re-renders everything straight after
  (`refreshing` defeats every view cache). A duplicate id is skipped as `can_push` does.
- **Stock behaviour.** Both of the earlier a11y patches read `KEITORA_GPUI_A11Y=stock` once.
  This one does too: stock means no replay (upstream's tree).

**App side.**
- `a11y::cached_view` caches while a11y is active, when the patch is active. Under
  `KEITORA_GPUI_A11Y=stock` it keeps drawing uncached, as today.
- `ForceA11y` keeps forcing the uncached path in tests that need every surface rendered.
- The `ForceA11y` render-count tests (0108 R1) change: with the patch, an output batch
  re-renders no rail group.

**Tests.**
- **gpui-pre unit tests on the builder:**
  - a view's slice replays to the same tree, with the parent's children in order;
  - nested and synthetic children come along;
  - bounds, focus ids and the focused node come along;
  - nothing is replayed after an inactive frame, and an out-of-range slice is ignored.
- **Window level:** if the crate's test window can turn a11y on, a cached view drawn twice
  keeps its nodes (`debug_a11y_tree_json`). Otherwise the builder tests carry it, and the
  Narrator smoke (owed to the user) checks the real client.

## 2. F6 region cycling

- **The problem.** Tab can't leave the terminal pane, which keeps Tab for the shell (0108
  R8). A keyboard user in the pane can reach the rail only by mouse or a shortcut.
- **New commands.** `NextRegion` and `PrevRegion` (F6 and Shift+F6) in the model's keymap,
  bound in the `FocusShell` context: an ancestor of the pane, the rail and the board.
  - The rail binds no F6 and the terminal context binds none, so the shell's binding
    resolves everywhere under it.
  - GPUI matches bindings before key-down listeners, so the pane never sends F6 to the shell
    program.
- **Departure, recorded:** F6 no longer reaches terminal programs, as in VS Code (its
  default skip-shell list includes focus-next-part on F6). A TUI that wants F6 loses it.
- **Regions, in order:**
  - **the rail:** its remembered stop, else the + button;
  - **the stage:** `keyboard_owner()`, which is the diff, the board, the transfer
    overlay's Cancel or the shown pane.
  - Shift+F6 goes backwards. With one region (a rail-less layout), F6 does nothing.
- **Inert while a trap is open:** the help, the settings drawer and dialogs hold the
  keyboard (`take_keyboard`).
- **The reserved-keys test.** `focus_navigation_keys_are_left_unbound` reserves `"f6"`. It
  moves F6 from reserved to bound, with a comment, and the resolve test checks F6 from the
  rail, the pane, the board and a text field.
- **Announcement.** The region's name ("Projects", "Terminal: {worktree}", "Board") is
  spoken through the existing announcer as focus moves.

## 3. Keyboard stops: board cards, the tag filter, dialog footers

### Board cards: roving selection

A Tab stop per card button would need a focus handle per card, against the card's cheap,
stateless design (`card.rs` header). So instead, the cards are one Tab stop.
- **The lanes' card region** is one focusable region, a Tab stop placed after + New in the
  board's order.
  - It is `Role::List`, named "Tasks", and reports the selected card as its
    active descendant (`aria_active_descendant`, the pattern GPUI's a11y builder already
    supports).
- **Keys inside it:**
  - Up and Down move the selection within a lane; Left and Right move to the nearest card in
    the next lane; Home and End go to the lane's first and last card.
  - The selection seeds on the first card when there is none.
  - The card scrolls into view, through the same reveal path a click uses.
- **Actions on the selected card:**
  - `d` dispatches, as today.
  - New: Enter claims an open card, or releases a claimed one (the card's own primary
    button), and Shift+F10 / the context-menu key opens "Dispatch to…".
  - These are bound in a `BoardCards` context, so they never fire elsewhere.
- **Test:** Tab reaches the cards, the arrows move the selection and the active descendant,
  and Enter claims, against the mock board.

### The tag filter

- The trigger becomes a Tab stop (`a11y::tab_stop`). Enter or Space opens the popover, and
  focus goes to its search field (Popover's own handle). Escape returns focus to the trigger.
- The board's Tab-order test adds it, after show done.

### Dialog footers

- **Footer buttons become Tab stops,** inside the trap. Focus still starts on the
  surface, so Enter keeps reaching `on_ok` (the original design, `frame.rs` header).
- **The two can't both fire.** A focused footer button binds Enter and Space in its own,
  deeper `DialogButton` context, to activate itself and stop propagation. So Enter on Cancel
  cancels; it never confirms.
- The ✕ stays unfocusable (Escape covers it).
- **Tests:**
  - Tab moves from the surface through the buttons and back.
  - Enter on the focused Cancel cancels, and on the focused OK confirms, once.
  - Enter on the surface confirms, as before.
- This reverses 0108's decision 3, which is recorded.

## 4. `gpui-component/0004-menu-item-semantics`

- **Today:** every popup-menu row is a `Role::MenuItem`, and `disabled` only changes the
  styling. Separators are unnamed `MenuItem`s, and headings are disabled `MenuItem`s.
- **The patch** (`src/menu/menu_item.rs`, `src/menu/popup_menu.rs`, `src/lib.rs`):
  - A disabled item writes `disabled` into its node, through a small wrapper element in
    gpui-component that writes the flag in `write_a11y_info` (gpui-base's `A11yDisabled` is
    crate-private).
  - A separator is `Role::Splitter`, which is UIA's Separator control type. It is
    unnamed and has no actions.
  - A label (heading) row is `Role::Heading` with its text.
  - Gated on `KEITORA_GPUI_A11Y` like 0002.
- **App side:** a disabled row's reason (today a tooltip) becomes its `aria_description`
  too, in `menu.rs` and the board's dispatch menu.
- **Tests:**
  - `menu_items_are_named` changes: separators are `Splitter`s, the heading is a `Heading`,
    and the disabled items report `disabled`.
  - A gpui-component test covers each kind's node.

## Decisions

- **D1. Replay in gpui-pre, not app-side.** It keeps caching under a screen reader; this is
  the follow-up 0108 R1 named.
- **D2. F6 takes precedence over the terminal,** as in VS Code (departure, recorded).
- **D3. Board cards use roving focus with an active descendant,** not a Tab stop per button.
- **D4. Dialog footer buttons become Tab stops,** with Enter scoped to the focused button.
- **D5. Menu semantics are patched in gpui-component,** as gpui-base's disabled wrapper isn't
  public.

## Tests and validation

- **Tests:** the per-part tests above, plus the existing a11y suites (rail, board, dialogs,
  shell, settings drawer, `ForceA11y` layout equality).
- **The full set:**
  - fmt, three clippy runs, workspace tests and the `--bins --features` run, `yarn test`;
  - every commit building;
  - `apply.ps1 -Check` for the two patched crates;
  - perf for touched suites (rail-live-large, board) if the harness starts;
  - screenshots, dark and light, of the board's focused card region and a dialog with a
    focused footer button (mock, with scratch homes).
- **Owed to the user:** a Narrator smoke, since a11y is never active in tests.

## Commits (planned)

1. `plan(gpui): propose the accessibility follow-ups`.
2. `feat(gpui-pre): replay a cached view's accessibility nodes on reuse`, with the patch file
   and `PATCHED.md`.
3. `feat(gpui): keep cached views cached under a screen reader`, plus the test changes.
4. `feat(gpui): cycle regions with F6`.
5. `feat(gpui): roving keyboard selection for board cards`.
6. `feat(gpui): the tag filter and dialog footer buttons as Tab stops`.
7. `feat(gpui-component): menu disabled, separator and heading semantics`, plus the app's
   disabled descriptions.

## Refine: binding revisions (fact-check: sonnet; adversarial review: opus)

These revisions win where they disagree with the text above.

- **S. Scope: #131 is now parts 1 and 4.**
  - Parts 2 and 3 (F6 region cycling, the board's roving selection, the tag filter and
    dialog footer Tab stops) are split out into their own tasks, with the design points
    below.
  - Reason: the replay patch is the risky piece. A bad replay crashes AccessKit's consumer
    for screen-reader users, and only a Narrator smoke proves it. It shouldn't ride with the
    board's open design.

### Part 1 (the replay)

- **V1. Deferred draws are in no view's slice.** They are replayed through the deferred
  draw's own `prepaint_range` (`window.rs`, the deferred phase), and their top-level nodes
  attach to the root. The same replay serves both: the top-level nodes attach to whatever
  is on top of the stack.
- **V2. A duplicate id skips its whole subtree, not only the node.** An orphaned
  descendant, or a duplicate child, panics `accesskit_consumer`. `repair_tree_update` also
  drops nodes unreachable from the root, as a backstop.
- **V3. `transact` rolls back a11y nodes,** since `PrepaintStateIndex` now spans them (the
  diff view's `List` retries layout). Roll back means:
  - truncate the node list;
  - trim the parent's children;
  - drop the ids from the seen set;
  - remove their bounds and focus ids.
- **V4. The previous-frame flag and data are set on every frame** in `draw_roots`, active or
  not. An inactive frame clears them, so active→inactive→active never replays stale data.
- **V5. Nodes are moved out of the previous frame's list, not cloned.** No range replays
  twice in one frame: a re-rendering cached view sets `refreshing`, so an inner cached view
  only comes back inside its outer view's slice. Each active frame still clones its whole
  list once in `finalize` (to keep it as the previous one); recorded as a known cost.
- **V6. Focus and the active descendant are re-gated at replay.**
  - Focus: the replayed node that owns the window's focus id is focused, unless a node has
    already claimed focus this frame.
  - Active descendant: kept only if the focused node is an ancestor on the live stack (the
    builder's own check), and a fresh claim wins silently over a replayed one.
- **V7. The patch's switch.** gpui-pre can't call gpui-base's switch, so it gets its own
  `OnceLock` reader of `KEITORA_GPUI_A11Y`.
  - `stock` means no replay.
  - It exports `keitora_a11y_replay()` and is listed in gpui-pre's `KEITORA_PATCHES`.
  - The app's patches-report test covers it.
- **V8. The tests are integration tests in gpui-pre's `tests/`**, as
  `keitora_glyph_animation.rs` already is. The crate's `cfg(test)` modules don't build
  vendored.
  - A test-support hook forces a window's a11y on (the test platform's `a11y_init` does
    nothing).
  - Required window-level test: a cached view drawn twice, then a third time after an
    unrelated change, keeps its nodes. Its `debug_a11y_tree_json` matches an uncached
    view's.
  - Further tests: a deferred draw replays; a duplicate id skips its subtree; nothing
    replays after an inactive frame; focus inside a replayed view is kept.
  - The vendor test command joins the validation list.
- **V9. App side.**
  - `cached_view` caches under a screen reader when `keitora_a11y_replay()` is on, and stays
    uncached otherwise.
  - `ForceA11y` keeps its meaning: render every surface uncached, which its
    layout-equality tests need.
  - The render-count claim is dropped. With the patch on, the cached branch is the inactive
    path, which the existing render-count tests already cover.
- **V10. The real-client check is owed to the user** (a Narrator smoke):
  - nodes persist across output batches;
  - focus doesn't drop to the window;
  - live regions don't re-announce.

### Part 4 (menus)

- **V11. The app's headings are element rows, not `PopupMenuItem::Label`** (`menu.rs`). The
  patch adds `PopupMenuItem::accessibility_role` for element rows (heading), and the app uses
  it.
- **V12. Descriptions need an API.** A row's child div has no node, so the patch adds
  `PopupMenuItem::accessibility_description`. The app puts the disabled reason there.
- **V13. Keyboard navigation is unaffected:** it skips rows by variant and `disabled`, not by
  role. Only `rail_tests.rs`'s `menu_items_are_named` queries `Role::MenuItem`.
  - `Heading` is UIA Text. A heading inside a menu is non-standard, so the Narrator smoke
    checks it.

## Split out (for new tasks)

### B. Keyboard reach: F6, the tag filter, dialog footers

- **F6 takes the key from terminal programs** (mc's rename/move, htop's sort). It needs a
  "send F6 to terminal" setting, where the handler propagates while a pane has focus.
- **F6 is inert while the help or the settings drawer is open** (they are under
  FocusShell), with an explicit early return. Dialogs are outside FocusShell, so they're
  inert on their own. Test all three.
- **The rail's remembered stop** must be an always-tracked handle (+, toggle, grip, ⋯, the
  dock), never a lane button.
- **Keyboard reorder:** decide whether F6 drops, cancels or does nothing, and test it.
- **No spoken region names through the drag announcer,** whose state belongs to the drag.
  Name the region containers instead.
- **Banners, toasts and the top bar** count as regions.
- **The model keymap's React parity:** an F6 row in `DEFAULT_BINDINGS` breaks it, so give it
  its own table or mark it as an addition.
- **The tag filter's handle** lives in `SideLaneView`. The Popover already binds Enter and
  Space, and restores focus on close.
- **Dialog footers:**
  - Handles are created once in each dialog's `open` and keyed by button id.
  - Disabled buttons aren't stops, and a focused button that disappears returns focus to
    the surface.
  - Tab cycles among the buttons only, since the surface isn't a Tab stop.
  - Enter on the surface follows each dialog's own default (Confirm: Cancel; Quit: Keep).
  - Quit's choices are body buttons.

### C. Board roving selection

- **A ListBox with Option children** over all lanes, with the selected card as the active
  descendant.
- **Card keys are gated on the region's handle being focused exactly,** so they don't fire
  on the tag filter or the Done toggle, which sit inside the region.
- **A 2-D navigation model,** since worktree rows wrap horizontally.
- **Scroll-into-view is new work:** the rows' scroll handle plus each side lane's body
  scroll.
- **Enter is non-destructive:** it claims, or does the visible primary action, and is aware
  of the Dispatch state. Held keys are ignored, and Release stays in the menu.
- **No selection is seeded on focus,** since selecting opens the inspector and triggers a
  backend read.
- **Focus returns to the region** after the "Dispatch to…" menu closes.
- **Tab order:** + New → Tasks → tag filter → Done toggle.

## Quality pass

- **`/code-review high`, all taken:**
  - **The first active frame after an inactive one renders every view** (it is drawn as a
    refresh). A frame drawn between activation and its refresh would otherwise reuse views
    with nothing to replay.
  - **A rolled-back transaction restores the focus and active descendant it found.**
  - **The previous frame is kept as repaired,** so a dropped orphan never replays.
  - **The stock switch is parsed as gpui-base's is** (trimmed, any case), in a pure
    function tested from the integration test (vendored `cfg(test)` modules don't build).
  - **The overlays' doc comments** were corrected.
- **`/simplify`:**
  - **Focus and the active descendant are resolved once in `end_frame`,** not claimed
    during replay. That removed both "replayed" flags, their mark fields and the
    `set_focus`/`set_active_descendant` edits.
  - **"Was the previous frame active"** is now whether a previous tree is kept.
  - **`transact` marks unconditionally,** and the two test hooks merged into one.
  - **`begin_frame` swaps the per-frame maps,** so both keep their capacity.
  - **Replay's redundant duplicate set** is gone.
  - **The orphan pass runs only on frames that replayed** (nothing else leaves one).
- **Skipped:**
  - **Dropping the orphan repair,** suggested for patch size. It is the review's backstop
    against an AccessKit panic for screen-reader users.
  - **A subtree-size walk** replacing replay's per-call maps and recursion, and **avoiding
    the per-frame clone of the kept tree.** Both are larger changes, for a cost paid only
    with a screen reader attached.
  - **A shared test helper** for collecting menu rows, and **consolidating the three stock
    checks** in gpui-component.
