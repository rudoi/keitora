# 0141 — Keyboard roving selection on the board

Branch `llm/andrew/keitora/0141-a11y-board-roving`, off gpui-poc `511e2af0`. Task #141, split
out of the accessibility follow-ups (`plans/0131-a11y-followups/proposal.md`, "Split out",
C).

## Goal

A keyboard user can reach the board's cards, move between them, and act on one, without a
Tab stop per card button. That would need a focus handle per card, against the card's cheap,
stateless design: no per-card entity, and content in a shared `Rc<CardContent>`.

## What exists

- **Cards** are `Role::Button` divs named by their title, with `aria_selected`, and no focus
  handle (`board/card.rs`). Clicking one selects it.
- **Selection is `BoardStore.selected`.**
  - `select` patches only the old and new cards' flags, so only their lanes re-render.
  - Selecting expands the inspector and reads the task (`task_get`).
  - `d` opens the selected card's "Dispatch to…" menu.
- **The lanes:** Open (vertical, left), then one row per worktree (cards wrap horizontally in
  a 128 px band that scrolls on its own), then Done (vertical, right; only with show done).
  Each is a cached entity.
  - The rows area scrolls with a `ScrollHandle` whose only child is an inner column, so it
    can't scroll to an item.
  - The side lanes and the rows' card boxes scroll with no handle.
- **No board key** moves anything; the keymap leaves plain arrows, Home and Enter unbound.
- **React had no roving selection either:** every card was its own Tab stop through dnd-kit.
  This is new behaviour.

## Design

### The region

- The board body (the lanes container) becomes one Tab stop.
  - It gets a new `cards_focus` handle and `crate::a11y::tab_stop`.
  - It is `Role::ListBox`, named "Tasks", with key context `BoardCards`.
- **Tab order:** show done → + New → **Tasks** → (the Done lane's toggle, inside the region)
  → the inspector toggle.
- **Exact focus.** The region contains other controls: the Done toggle, and the tag filter's
  trigger (a Tab stop once #140 lands). So every card key acts only while `cards_focus`
  itself is focused (`is_focused`, not `contains_focused`), and otherwise does nothing and
  propagates.
- **Cards become `Role::ListBoxOption`,** keeping their name and `aria_selected`.
- **The active descendant.** The selected card claims it (`aria_active_descendant`) only
  while the region has focus.
  - The store carries "the region is focused" as a card flag, patched on the selected card
    only, so a focus change re-renders one lane.
  - Only one node claims per frame (the builder panics on two in debug), and only under the
    focused region node (a focused ancestor is required).

### Keys (one `on_key_down` on the region, gated on exact focus)

They are handled in the element, not the help table. They are local navigation, like the
rail's reorder keys.

- **The lanes are a model, `card_nav` in `keitora_ui_model`.** It is an ordered list of
  lanes, each vertical (Open, Done) or wrapping-horizontal (a worktree row), with their
  visible card ids.
- **Moves, from the current card:**
  - **In a vertical lane:** Up/Down within it. Left/Right go to the neighbouring lane: from
    Open, Right goes to the first row; from Done, Left goes to the last row. The target is
    the card at the nearest position.
  - **In a row:** Left/Right step through its cards, crossing into Open at the start and
    Done at the end. Up/Down go to the previous or next row at the same position (clamped),
    and past the first or last row into Open or Done.
  - **Home/End:** the first and last card of the current lane.
- **No selection:** any move selects the first visible card (Open's first, else the first
  row's, else Done's). Nothing is selected just by focusing the region.
- **Hidden cards:** a selection hidden by the tag filter, or a collapsed or hidden Done lane,
  restarts from the first visible card.
- **Each move selects through `BoardView::select`** (the inspector follows, as with a
  click), then reveals the card.
- **Enter is non-destructive, and a held key is ignored** (`is_held`).
  - It does what the card's visible primary action does: Dispatch when the card is
    `ready`, matching its "Dispatch ↵" badge, else Claim when Claim shows.
  - Otherwise nothing. Release is never on Enter; it stays in the menu ("Release to
    Open").
- **The menu key:** Shift+F10 or the context-menu key opens the "Dispatch to…" menu, as `d`
  does. When that menu closes (pick, Escape or dismiss), focus returns to the region if it
  was opened from there.

### Reveal

- **Rows:** the rows area scrolls the card's row into view by offset. Rows are a fixed 128 px
  plus the gap, so the row's top is computable. Each `RowView` also gets a `ScrollHandle` on
  its card box and scrolls to the card's index.
- **Side lanes:** each `SideLaneView` gets a `ScrollHandle` on its body and scrolls to the
  card's index.
- A click never scrolls (the card is already visible). Reveal runs only for key moves.

### Inspector reads

Each key step reads one task (`task_get`, latest wins), as each click does. These are local
SQLite reads, so this is accepted rather than debounced. It is recorded as a known cost of
holding an arrow key.

## Tests

- **Model (`card_nav`):** every move in vertical lanes, rows, the crossings, Home/End, the
  no-selection start and a hidden selection.
- **Board:**
  - **Focus and Tab:** Tab reaches the region after + New; focusing it selects nothing;
    Down selects the first card; the arrows follow the model; the region is a named
    ListBox; cards are options with `selected`.
  - **Exact focus:** an arrow with focus on the Done toggle moves nothing.
  - **Enter:** dispatches a ready card, claims a claimable one, does nothing on a
    reserved, not-ready card, and does nothing when held.
  - **The menu:** Shift+F10 opens it; Escape returns focus to the region.
  - **Reveal:** moving to a card in a scrolled-off row scrolls the rows area.
- **The existing tests,** updated: the Tab order, card roles in
  `board_controls_have_roles_names_and_states`, and anything counting `Role::Button` on the
  board.

## Overlap with #140

#140 (keyboard reach, in flight elsewhere) makes the tag filter trigger a Tab stop (in the
Open lane's header, inside this region) and edits the board's Tab-order test. Coordination,
through the orchestrator:
- this task touches the Tab-order test and `lane.rs` (the scroll handle);
- whichever lands second rebases the order test to show done → + New → Tasks → tag filter →
  Done toggle → inspector toggle.

## Validation

- **The full set:** fmt, three clippy runs, workspace tests and the `--bins --features` run,
  `yarn test`, and every commit building.
- **Perf:** the board suite, if the harness starts.
- **Screenshots:** the focused region and a selected card, dark and light, on mock with
  scratch homes.
- **Narrator:** a short addition to the owed smoke (the region's name, card options and
  their selection read as the arrows move).

## Commits (planned)

1. `plan(gpui): propose roving card selection on the board`.
2. `feat(gpui-model): card navigation across the board's lanes`.
3. `feat(gpui): the board's cards as one keyboard stop with roving selection`.
4. `feat(gpui): reveal a card selected from the keyboard`.
5. `feat(gpui): Enter and the menu key on the selected card`.

## Refine: binding revisions (fact-check: sonnet; adversarial review: opus)

These revisions win where they disagree with the text above.

- **V1. Fix gpui-pre's active-descendant carry-over first (a #131 regression).**
  - What it does today: `end_frame` re-applies the previous active descendant whenever any
    node has focus and the old card is still in the tree.
  - The bug: tab from the region to the Done toggle, and the card is re-asserted, so
    Narrator stays on it.
  - The fix: carry it over only if the card was replayed this frame and focus is the same
    node as the previous frame's.
  - Vendor tests:
    - a replayed card is kept;
    - a card drawn fresh without a claim is dropped;
    - a focus move drops it.
  - It is its own commit, regenerating `gpui-pre/0002`.
- **V2. No region-focused card flag.**
  - `task_card` takes the region's focus handle (in `CardHooks`) and the window, and
    claims `aria_active_descendant` only when the card is selected and the region itself is
    focused.
  - The board root is also an ancestor of every card, so gpui's own ancestor check isn't
    enough. A focus change re-renders every cached view, so a render-time check is never
    stale.
- **V3. Structure (replaces one ListBox):**
  - **The region:** `Role::Group` named "Tasks", a Tab stop with id `BOARD_CARDS`. It can
    contain the Done toggle and the tag filter trigger.
  - **Each lane's card container:** a `Role::ListBox` named after its lane ("Open", "@alpha,
    idle", "Done"), with `aria_orientation` vertical (Open, Done) or horizontal (rows).
  - **Cards:** `ListBoxOption`s with `aria_position_in_set` and `aria_size_of_set` within
    their lane, keeping their name and `aria_selected`.
- **V4. The option says what Enter does,** in its `aria_description`:
  - a ready card: "Enter dispatches to @wt";
  - a claimable one: "Enter claims as @actor";
  - otherwise its state: "queued", "sent", "blocked".
  - **Enter's guards:** no modifiers, not held, no drag in progress, and the selected card
    visible.
  - **Claim** gets an in-flight guard, as release and dispatch have.
- **V5. The menu key and `d` open the menu only for a visible card with a caret,** that is,
  non-terminal. Otherwise a focused but undrawn menu loses the keyboard. This is an existing
  `d` bug, fixed here and tested on a Done card.
- **V6. Focus returns to where the menu was opened from (the region or the board root) on
  all four close paths:**
  - the dismiss `action_context`;
  - `toggle_menu`'s close branch;
  - the store dropping the menu (`refocus`);
  - `rebuild_menu`.
- **V7. Reveal uses the recorded row spans** (`geom.rows`, recorded every frame for drag
  targeting), not `index × 128`. The rows column has no gap, and its scroll box has a
  border.
  - It scrolls the minimum, clamped to the maximum offset.
  - After a `scroll_to_item` or `set_offset` request, it notifies the cached `RowView` or
    `SideLaneView` (and the board for the rows area), or the request waits for an unrelated
    render.
- **V8. Navigation, precisely:**
  - **Model:** `card_nav` takes lanes with optional per-card x centres (from the rows' card
    scroll handles' `bounds_for_item`).
  - **Up/Down from a row** go to the adjacent row that has cards, to the nearest x centre
    (by index, clamped, without geometry), and clamp at the first and last rows.
  - **Left/Right:**
    - inside a row, they step through its cards;
    - at a row's start or end, they cross to Open or Done when shown;
    - from Open, Right lands on the topmost row visible in the viewport; from Done, Left
      does the same.
  - **Empty lanes are skipped.** On an empty board the keys do nothing. Collapsed or hidden
    Done cards and filtered Open cards aren't in the model. Keys are ignored during a drag.
- **V9. Tests, added:**
  - Left/Right with the menu focused move nothing (the menu propagates them, so exact
    focus is what holds).
  - Tab away from the region and the card is no longer the active descendant, checked in a
    gpui-pre test, since app tests force a11y uncached and never replay.
  - Shift+F10 / `d` on a Done card opens no menu.
  - The held-Enter test dispatches a `KeyDown` with `is_held: true` itself (the test press
    helpers never set it).
- **V10. Clicks and focus.**
  - A click on a card also focuses the region (`tab_stop` alone prevents mouse focus), so
    the arrows work after a click.
  - Entering the board still focuses the board root, as today: no change to
    `keyboard_owner`.
  - A keyboard move closes an open menu.
- **V11. Narrator smoke addition:** check the arrows still reach the app with scan mode on
  (Caps+Space); lane names and "n of m" read; the Enter description reads.

## Quality pass

- **`/code-review high`, all taken:**
  - **A press in the cards region gives it the keyboard,** unless a control inside took
    it. `tab_stop` alone suppressed mouse focus, so a press that became a drag left
    Escape unable to cancel it.
  - **A row taller than the rows area reveals from its top,** where it used to swing.
  - **Rows reveal only while their recorded spans match the store's rows.**
  - **`d` and the menu key always close an open menu.**
  - **A second menu keeps the first one's return target.** This is defensive: a click on
    another caret dismisses the open menu first, so the review's scenario has no real path
    today, and its test was dropped as unable to fail.
- **`/simplify`:**
  - **Fixed a stale return target.** It now lives only while a menu does: each close path
    takes it first, and close clears it.
  - **One lane lookup** is shared by the shown-card check, the reveal and the menu redraw.
  - **`CardState::primary()`** is now read by both Enter and the card's description.
  - **The menu key** goes through `d`'s gated path.
  - **Press-to-focus regions** are one `a11y::tab_stop_region` helper.
  - **The card's duplicate focus-on-click** is gone.
- **Skipped:**
  - **The keys in the keymap seam:** deliberate, matching the rail's reorder keys. They stay
    out of the help table.
  - **Dropping claim's in-flight guard:** the adversarial review asked for it.
  - **Lazy row centres per keypress:** an O(cards) cost per key.
  - **Shared test helpers** for row and Done card ids.
