# 0099 — GPUI grid view

Branch `llm/andrew/keitora/0099-gpui-grid`, off gpui-poc `fc7876e`. Task #99, row #99 of
`plans/gpui-poc-completion.md`.

## Goal

The GPUI stage gets the React app's grid view: every available worktree of the active project
as a terminal pane, two to a row. It honours the shell's owned-pane cap (`MAX_PANES`) and sizes
each pane lazily, as Focus does now. Behaviour matches the React grid, and its tests are ported.

## What React does (the reference)

- **Entering and leaving.** The TopBar's view switch is the only way in. No keybinding enters
  grid (`keybindings.test.ts:261-273`). A rail lane click, Cmd+1..9, restart, terminate,
  launch, transfer and creating a worktree all go to Focus. Cmd+Up/Down changes the selection
  and keeps the view.
- **Per-project memory.** Each project remembers its view (`warmProjects.ts`). GPUI already does
  this with `FocusShell::views`.
- **Which panes show.** `isPaneVisible(view, selected, wt)` is
  `view == grid || (view == focus && selected == wt)`. Grid shows the active project's
  `available` worktrees in backend order. A missing worktree gets no cell. A terminated one
  keeps its cell with the Launch overlay.
- **Layout** (`App.css:793-836`):
  - the stage has 8px padding;
  - `repeat(2, minmax(0, 1fr))` columns with an 8px gap, filled row by row;
  - an odd last pane sits alone in the left cell, and nothing spans;
  - rows split the height evenly but never shrink below 200px; past that the stage scrolls
    vertically;
  - each pane has a 1px border, 8px radius and the `bg-0` background;
  - the selected pane has no special mark.
- **Sizing.** Only a shown pane measures or resizes. A new pane sends no size until it has been
  measured (the unmeasured 80×24). A refit takes the size once two frames agree. A hidden pane's
  output is buffered.
- **Keyboard.** Clicking a pane focuses its terminal without changing the selection. On entering
  grid, React's keyboard ends up on the last pane to become active. That's a quirk, not
  behaviour to copy (D7).
- **Tests.** React has no tests for the grid, `isPaneVisible`, `App` or `TerminalPane`. The
  neighbouring suites are already ported (`term_fit.rs`, `attention.rs`). The parts of
  `warmProjects.test.ts` about restoring a view port as shell tests (T4). The rest of the
  coverage is new tests derived from the behaviour above.

## What GPUI has

- `View::Grid` exists but is not live (`focus/topbar.rs:62`), and `set_view` ignores it.
  `--view` accepts only focus, board and rail.
- `FocusShell` assumes one shown pane in eight places:
  - `visible: Option<String>`, `visible_pane`, `keyboard_owner`, `settled`;
  - the stage render;
  - `refresh`'s single `pane_for` call and its `set_terminated` and `set_visible` loop.
- `MAX_PANES = 4`: an LRU of panes keyed `project/worktree`. `pane_for` evicts `panes[0]` past
  the cap, which closes it on the source. The mock reattaches on reopen.
- **Lazy sizing.** Each `TerminalElement` measures in prepaint, and `FitStabilizer` commits a
  size once two frames agree. A pane that isn't in the element tree never measures.
- **Eager present** (`present.rs`). One `EagerPresent` per window, with one throttle shared by
  every pane:
  - a pane's render calls `eager.drawn`;
  - `kick_eager` calls `eager.output` once per changed pump batch, and only while that pane is
    visible.

## Decisions

- **D1. Grid is a live view.** `View::Grid.live()` becomes true, so the TopBar switch shows it.
  `set_view(Grid)` is remembered per project like the other views. `--view grid` is accepted by
  the app and by `--screenshot` on mock terminals. Every existing way to Focus is unchanged
  (`lane_selected` already forces Focus).

- **D2. A pure stage plan in `keitora-ui-model` (new `stage.rs`).** It is testable without GPUI:
  - `StageLane` moves to the model as is. It is plain data: key, project, worktree, terminated.
  - `plan(view, selected, lanes, cap) -> StagePlan { live: Vec<StageLane>, capped: Vec<StageLane> }`;
  - Board shows nothing;
  - Focus shows the selected lane, if it is available;
  - Grid shows every available lane in order, where `live` holds the selected lane plus the
    others in order up to `cap`, and the rest go to `capped`;
  - `live` keeps backend order (the cell order), with the selected lane always included.

  The store gives the active group's available lanes in order (`stage_lanes()`). The existing
  `focus_target()` stays, since it is the selection.

- **D3. The cap.**
  - Grid never shows more live panes than `MAX_PANES`.
  - Each lane past the cap gets a quiet placeholder tile in its cell, with the worktree's name
    and "past the pane cap". Clicking it selects that lane, which goes to Focus as a rail click
    does.
  - So the stage never asks `pane_for` for more lanes than the cap, and a shown pane is never
    evicted.
  - `refresh` gets the panes for the non-selected live lanes first and the selected lane last,
    so the selected pane is the most recently used.

  React has no cap, but the GPUI cap is an existing, deliberate limit. The `normal` mock project
  has exactly 4 available worktrees, so the placeholder only shows on `large`.

- **D4. The shell tracks shown lanes, not one shown lane.**
  - `visible: Option<String>` becomes `shown: Vec<String>` (live lanes in cell order).
  - `visible_pane()` becomes `selected_pane()`: the selected lane's pane if it is shown. Every
    caller that means "the pane with the keyboard" uses it.
  - `refresh` calls `set_terminated` and `set_visible(true)` on every shown lane and
    `set_visible(false)` on the rest. It marks all shown panes visible before focusing anything,
    because `set_visible` triggers `try_open`.
  - `settled` requires every shown pane to be settled.

- **D5. Pane requests carry their lane.** `pane_request` acts on the lane of the pane that asked.
  The subscription captures the lane key, which is looked up in the store, instead of using
  `self.target.lane`. Without this, Launch on a terminated non-selected grid pane launches the
  selected worktree. This is a real bug the grid would expose.

- **D6. Layout** (a new `focus/grid.rs`, with pure geometry and the element):
  - two equal columns, an 8px gap and 8px stage padding (the existing stage padding);
  - `rows = ceil(n / 2)`, and `row_h = max(200, (stage_h - 2*pad - (rows-1)*gap) / rows)`;
  - an odd last cell takes the left column, and the right one stays empty;
  - when the rows overflow, the grid scrolls vertically in an `overflow_y_scroll` container
    with an id;
  - each cell is the existing pane chrome (border, radius, `bg0`), with the pane drawn
    `.cached(size_full)` so one pane's output never re-renders the others or the rail;
  - a pure `grid_geometry(stage, n) -> (cols, rows, row_h, overflow)` is unit-tested, and the
    element follows it.

- **D7. Keyboard.**
  - Entering grid gives the keyboard to the selected pane, not to whichever opened last.
  - Clicking a pane in grid focuses that pane's terminal and leaves the selection alone, matching
    React. `refresh` re-focuses `keyboard_owner` only when the shown set changes, so a click
    isn't undone by the next rail update.

- **D8. Sizing is unchanged.** Every live grid pane is in the element tree and measures its own
  cell, and `FitStabilizer` commits each one separately. Entering grid from Focus resizes the
  selected pane from its focus size to the cell size through the normal path, and leaving
  resizes it back. A pane past the cap or hidden isn't in the tree and never resizes. The pane
  runs no new code: no feed, pump or render change (#91 and #86 own those).

- **D9. Eager present holds for every visible pane.**
  - Every shown pane keeps the shared window `EagerPresent`, which `pane_for` already sets.
  - Every shown pane is `visible`, so its changed batches kick.
  - No pane gets its own `EagerPresent`. One throttle per window paces N panes to about one draw
    per refresh, because any pane's render counts as the window's draw.
  - A test drives output into two grid panes and asserts that each one's batches kick while
    shown and stop when hidden.

- **D10. Screenshots and perf.**
  - Mock screenshots: `grid-dark.png` and `grid-light.png` from the `normal` world (4 panes,
    `charlie` terminated with its Launch overlay). Also a `large` capture showing the placeholder
    tiles, for review only, not committed.
  - Perf: this task changes no hot path in the pane. The existing focus and rail suites gate
    regressions.
  - A `grid-live-large` suite is proposed as a follow-up for the orchestrator to seed on a quiet
    machine, because this run can't seed baselines (`--update-baselines` is off limits).
  - Under the interim rule, perf runs wait for the orchestrator's go, as do any `--backend real`
    runs.

- **D11. Out of scope:**
  - the attention banner's "board → grid" click (the GPUI toast goes to Focus, an existing
    parity gap);
  - keybindings (#98);
  - a warm-project registry;
  - any backend or seam change (grid is pure UI state);
  - React's "last pane wins the keyboard" quirk;
  - placeholder tiles that keep output.

## Tests

- **T1. `stage::plan`, in the model.**
  - Board is empty.
  - Focus is the selected lane only.
  - Focus on a missing or absent lane is empty.
  - Grid has all available lanes in order, with missing lanes excluded and terminated lanes
    included.
  - The cap keeps the selected lane even when it comes past the cap in order.
  - `capped` holds the rest in order.
  - No selection gives the first lanes up to the cap.
  - A cap of 0 or 1.
- **T2. `grid_geometry`.**
  - One pane gives one half-width cell.
  - Two panes give one row.
  - Three panes leave the left cell alone in the last row.
  - Four panes give two rows sharing the height.
  - Many panes give a 200px minimum and overflow.
  - A tiny stage.
- **T3. Shell, in grid.**
  - Every available lane of the active project gets a visible pane, and missing lanes get none.
  - Each pane measures and commits its own cell size, which is smaller than the focus size.
  - Leaving for Focus hides the others and gives the selected pane its focus size back.
  - Entering grid never evicts a shown pane.
  - On `large`, placeholders show past the cap, and clicking one selects that lane in Focus.
  - Switching projects keeps each project's view: A in grid, B in focus, then back to A gives
    grid.
- **T4. View memory.** A port of `warmProjects.test.ts`'s restore-semantics and
  registry-update cases, as shell tests over Grid, Focus and Board.
- **T5. Pane requests.** Launch on terminated `charlie` in grid launches `charlie`, not the
  selected lane (D5).
- **T6. Eager.** Each shown grid pane's changed batch kicks, a hidden pane's doesn't, and pacing
  stays at one throttle per window (D9).
- **T7. Keyboard.** Entering grid focuses the selected pane. Clicking another pane focuses it
  without changing the selection, and a rail refresh doesn't take the keyboard back.
- **T8. Screenshots.** `settled` waits for every shown pane. `--view grid` is accepted, and the
  `cli.rs` test that asserted it was rejected flips.
- **T9. Flipped tests.** `board/tests.rs` ("Grid is inert") becomes a test that Grid shows the
  grid.

## Commits (each builds on its own)

1. `plan(gpui): propose the grid view` (this document).
2. `feat(gpui-model): a stage plan for the focus and grid views`. Moves `StageLane`; adds T1.
3. `refactor(gpui): the shell tracks its shown lanes`. Adds `shown`, `selected_pane`, `settled`
   over all shown panes, and D5 with T5. No behaviour change for Focus.
4. `feat(gpui): the grid view`. Grid goes live; adds the layout, the placeholders, `--view grid`
   and T2–T4, T6–T9.
5. `docs(gpui): grid screenshots`. Adds `gpui/results/screens/grid-{dark,light}.png` and parity
   notes.

## Risks

- **Opening order.** Opening 4 Scratch panes queues serially behind the source's create queue,
  so the grid fills in over time. That is acceptable and matches React. Tests use the mock.
- **Overlap with #91.** #91 changes redraw and present pacing. This task leaves `present.rs` and
  the pane's render, pump and feed alone, so the rebase stays in `focus/mod.rs`.
- **Fit loops.** Fit stability with several panes measuring in one frame: each pane's
  prepaint requests its own animation frame while fitting, so a slow pane delays nobody. T3
  covers commits per pane.
- **Test geometry.** Tests need their own grid arithmetic. They use `grid_geometry`, not
  duplicated constants.

## Interim rule (registry guard pending)

Mock and scratch terminal sources only. The only tests run are for `keitora-gpui`,
`keitora-ui-model`, `keitora-ui-backend`, `keitora-gpui-perf`, `keitora-terminal` and the stream
crate, with `KEITORA_CONFIG_HOME` and `KEITORA_HOME` pointed at a fresh temp dir. There are no
backend-real, core, tasks, src-tauri or workspace test runs, no ci-local, no perf and no
`--backend real`. The run stops at staging and reports to the orchestrator.

## Refine: binding revisions (fact-check + adversarial review)

Where these conflict with the decisions above, they win.

- **V1. Acquire panes in two passes (replaces D3's ordering).**
  1. Every shown lane that already has a pane moves to the MRU end.
  2. Missing panes are created. Eviction closes the least recently used pane whose lane is *not*
     shown.

  `pane_for`'s blind `panes[0]` eviction could otherwise close a shown pane within one `refresh`.
  That happens when a worktree is added ahead of others in a capped project, or when the
  selection moves on a project past the cap. T3 covers both cases, and the case where another
  project's panes are already held.
- **V2. A lane selection that leaves grid reaches the shell's view first.** `RailView::select_lane`
  emits `RailEvent::Focus` (through `sync`) before `LaneSelected`. So `refresh` would run once
  in grid with the new selection, creating and evicting panes for a view that is about to go.
  The rail emits `LaneSelected` before the store syncs. Test: clicking a capped lane on `large`
  in grid goes straight to Focus, and evicts only the LRU pane that isn't shown.
- **V3. Placeholders are a compact strip, not cells (replaces D3's tiles).** Lanes past the cap
  show as one row of chips under the grid ("past the pane cap" plus one chip per worktree).
  Clicking a chip selects that lane in Focus. So the grid holds at most `MAX_PANES` cells (two
  rows), and it only overflows on a stage under about 424px. In that case:
  - the stage scrolls vertically, as React's does;
  - entering grid scrolls the selected cell into view (a scroll handle);
  - the wheel over a pane stays the terminal's own scrollback (the pane stops propagation), so
    the grid scrolls from the gutters and the chip strip. This is accepted and documented.
- **V4. A resize costs the pane's view state (corrects D8's "unchanged").** Each Focus↔Grid switch
  resizes the selected pane once each way. The server reflows and renumbers, and the stream
  re-snapshots. That resets the archive view to the bottom and clears any selection. This is
  accepted: it is what any window resize does today. A test asserts exactly one resize each way
  per switch, with no churn. A zoom or window resize in grid resizes every shown pane, also
  accepted.
- **V5. Layout by flex, not computed heights (replaces D6's `grid_geometry`).**
  - Rows are flex children that grow to share the height, each with a 200px minimum, inside the
    scroll container.
  - Cells are `flex_1` with an 8px gap, and an odd last row gets an empty right spacer.
  - This avoids a one-frame lag from reading last frame's bounds.
  - Tests read the laid-out bounds instead of mirroring the arithmetic.
- **V6. Keyboard focus moves only on a view change, or when the focused pane leaves (replaces D7's
  trigger).** The shell does not re-focus `keyboard_owner` when the shown set changes from the
  backend side (a worktree added, removed or going missing). That would pull the keyboard away
  from a pane the user clicked. Entering grid from Focus counts as a change even when the
  selected lane is the same.
- **V7. Parity gaps, stated.** These follow React or are left for later:
  - **Diff and search.** Cmd+Shift+D and Cmd+F act on the *selected* lane, not on a clicked pane
    with the keyboard, as in React.
  - **Rail menu actions.** Restart, terminate, launch, transfer and agent switch from the rail
    menu, and creating a worktree, go to Focus in React. In GPUI they go through `lane_action`
    and keep the view. That is a rail gap for #100, noted there, and out of scope here.
  - **Selection memory.** React also remembers each project's selected worktree. GPUI resets it
    to the first available lane, so T4 ports only the view-memory cases.
  - **New-project view.** A project seen for the first time starts in the view on screen (GPUI's
    existing rule). In practice React's write-back effect gives the same result, so React's
    `"grid"` seed is not ported.
- **V8. One grid uses the whole cap.** Four live grid panes are all of `MAX_PANES`. Entering grid
  closes other projects' panes (the mock reattaches them; Scratch starts them fresh). Accepted:
  the cap is the deliberate limit.
- **V9. One element id per cell.** Each cell gets its own id derived from the lane key, not the
  shared `ids::STAGE_PANE`. Tests that used `STAGE_PANE` move to the cell ids.
- **V10. Runs that assume one pane refuse grid.** `--perf typing`, `--smoke` and the live perf
  runs (`main.rs` labels every non-rail run "focus") reject `--view grid` with a clear error.
  `--view grid` is accepted for plain runs and `--screenshot`. This needs a `ViewChoice::Grid`
  variant, a mapping in `main.rs`, window sizing, and the flag checks in `cli.rs`. The settle
  message stops saying "focus view".
- **V11. Fixes to the commit plan.**
  - `plan()` takes the model's `ShellView`.
  - `StageLane` moves to the model, with a `pub use` in `store.rs`, and `stage_lane()` stays in
    the store.
  - `visible_pane`'s other callers move to `selected_pane` or the new `shown_panes`: the stage
    render, `board/shell_rail_tests.rs`, `focus/drive.rs` and `screenshot.rs`.
  - T5 moves to commit 4, because a non-selected pane's overlay can only be clicked once grid
    is live.
  - Every commit is also checked with `--features perf,screenshot`.
  - The other "Grid is inert" assertions also flip, along with the docs that call Grid
    unported: `focus/tests.rs` (the view button), `focus/topbar.rs` (`live == [true, true,
    false]`), the doc comments in `topbar.rs` and `set_view`, `board/tests.rs` and `cli.rs`.
- **V12. A pane request carries its lane (refines D5).** The subscription captures the lane's
  project and worktree when the pane is created, rather than splitting the key later.
- **V13. The eager test injects a detached `EagerPresent`,** as the existing kicker test does.
  It asserts that output calls come from each shown grid pane and from none of the hidden ones.
  Pacing itself stays covered by `present.rs`'s throttle tests. A pane scrolled out of view
  still kicks, as React still draws it.
- **V14. The caps can't drift apart.** A compile-time assert keeps
  `MAX_PANES <= keitora_terminal::SCRATCH_CAP` (or the source's equivalent), so a full grid
  can't hit the source's `AtCapacity`.

## Implementation notes (where the build departs from the plan)

- **`visible_pane()` keeps its name.** It means the selected lane's pane while it is shown.
  That is identical in Focus, so its callers didn't change. `shown_panes()` lists every shown
  pane. This overrides V11's rename.
- **Pane order:**
  - The selected pane is always the most recently used at the end of `acquire`.
  - A click on a grid cell marks that pane most recently used too, so the pane the user is
    typing in is among the last to close. This came from the code review.
  - GPUI's `on_focus_in` never fired for the panes, and reading focus at refresh time misses it,
    because a chip or rail click moves focus first. So the click on the cell is the signal.
- **Closing the diff view** gives the keyboard back to the grid pane that had it.
- **Perf:** `grid-live-large` is defined without a baseline, for the orchestrator to seed.
  `--live-perf` takes `--view grid`. `--startup-perf`, `--diff-perf`, `--drag-perf`, `--smoke`
  and `--perf typing` refuse it.
- **Seen in the screenshots, out of scope:** in a narrow pane where long lines wrapped, the mock
  pane draws the cursor one row below the prompt. Focus at full width is fine. This is cursor
  handling on reflow in the mock or terminal model, owned by the feed and present work, not by
  the grid.
- **Skipped from `/simplify`, with reasons:**
  - **Removing the event-order swap in `select_lane`, or a shell-side flag.** Both reviews
    confirmed the current order is correct, and a flag adds state.
  - **Reading the typing pane from focus in `refresh`.** It doesn't work, as described above.
  - **Dropping the touch pass on existing panes.** It keeps recently shown panes ahead of panes
    held from other projects for later evictions.
  - **Restoring a generic focus handle on diff close.** That would change behaviour for the rail
    and the board.
  - **`card::pill` and `LruLanes` reuse.** Both are private to other modules, with different
    styling or storage.
  - **A per-tick `FocusTarget` signature.** Twelve lanes at 4 Hz is small, and the
    `grid-live-large` suite will show it if it matters.
