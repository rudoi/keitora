# 0087 — GPUI port: the board, on the mock backend

## Goal

Port Keitora's board to the GPUI app on `gpui-poc`, against the mock backend, and make the TopBar's
Board switch live. This is the last item in the gpui-poc queue. The board shows:
- an Open lane
- one row per worktree
- a Done lane
- task cards that dispatch, queue or release when dragged
- a tag filter
- the keyboard dispatch menu

## Decisions

| # | Decision |
|---|---|
| D1 | **Model.** `keitora-ui-model` gains TS-shaped board types: `Task`, `TaskWithDeps` (with `blocked_by` and `blocks`), `Reservation`, `BoardSnapshot`, and `TaskStatus` and `Priority` as real enums. The mock's fixtures use these types.<br>**Ported with their tests:**<br>- `buildLanes` (21)<br>- `tagFilter` (19)<br>- `laneStatusText` (8)<br>- `classifyDispatch` (5)<br>- `tasksForProject` / `TaskCache` (13)<br>**Given new tests** (they have none in TS):<br>- `decideLane`<br>- `frontReservedByWorktree`<br>- `cardDecorators`<br>- the DispatchMenu target order and tiers |
| D2 | **Backend seam.** Add `board_snapshot`, `tasks_revision`, `task_claim(id, actor)`, `dispatch_apply(worktree, task_id)` (returns dispatched or queued with a reason), `task_release(id)`, and an `Event::TasksChanged`. "New task" uses the existing `ui_stub` (a `NewTask` variant); dialogs are out of scope.<br>**The mock implements dispatch semantics:**<br>- An idle worktree: the task is injected, becomes `active`, and is assigned to that worktree.<br>- A busy or waiting worktree: the task is queued (a reservation; it stays `open` and assigned).<br>- Release: unassigned and back to `open`.<br>- `fail_next` and `delay` knobs, as in the rail.<br>**Fixtures** cover priorities, tags, a blocked task, done and cancelled tasks, a queued reservation, and an offline worktree. Placeholder names only. |
| D3 | **Layout.**<br>- The TopBar's Board/Focus switch is live (Grid stays inert). The view is remembered per project, as in React, and saved through `Options::persists`.<br>- The board view is the rail plus the board, which has a header row ("Board", an inline error, a "show done" toggle saved to `state.json`, and a "+ New" stub), then the Open lane, the worktree rows (scrolling), and the Done lane (only when show done is on, and collapsible).<br>- Selecting a card highlights it (`selectedTaskId`).<br>- **The Inspector panel is out of scope** and recorded as a gap: it's 348 lines of task editing and belongs with the dialogs and settings surfaces.<br>- The rail's focused worktree is the actor for Claim, as in React. |
| D4 | **Cards.**<br>- All states: terminal, reserved, ready (front-reserved on an idle lane and not yet dispatched), emphasized, selected, and blocked (a "blocked by #a, #b" pill).<br>- The badges "Dispatch ↵", "sent ✓" and "queued".<br>- The priority bar or dashed rail, up to 3 tags plus "+N", and the Claim or Release buttons, which don't start a drag.<br>- A compact variant for worktree rows (188–260 wide, stretched to the 128 px row height).<br>- The ready pulse (600 ms, once) and the fly-in fade (0.22 s, cleared after 4 s) respect reduced motion and the rail's pulse budget.<br>- Each worktree row is its own cached entity, like the rail's groups, so a change to one task re-renders only its lane. |
| D5 | **Drag.**<br>- GPUI `on_drag` with a mini-card overlay (rotated 1.5°, scaled 1.02, shadowed). The original card stays in place at 40% opacity.<br>- Drop targets are the Open lane and the worktree rows; Done is not a target.<br>- While dragging, each lane shows its `decideLane` decision chip (Dispatch ↵, Queue, Release, or —) and `decisionClasses` styling, plus a hover state.<br>- On drop: dispatch or queue calls `dispatch_apply`; release calls `task_release`; an invalid drop snaps back. A second dispatch of the same task while one is in flight is ignored.<br>- Fly-in only on a fresh inject.<br>- Activation: GPUI's fixed 2 px threshold against React's 6 px, recorded in parity. |
| D6 | **The keyboard and the filter.**<br>- **DispatchMenu:** a gpui-component `PopupMenu` labelled "Dispatch to…". Targets are sorted idle, busy/waiting, offline, with a separator between those groups. It shows "→ dispatch" or "→ queue", disables offline targets, says "Blocked — resolve deps first" for a blocked card, and offers "Release to Open" for an assigned card. It opens from the card's caret or with `d` on the selected card in board view.<br>- **Tag filter** (Open lane only): a Filter icon with a count badge, a popup with a search `InputState` and checkbox items scrolling up to 240 px, "No tags match", and "Clear filter". Selected tags stay visible while searching, and the selection is pruned when its tags disappear. When a filter is active, the count chip shows the filtered count. |
| D7 | **Tests and checks.**<br>- The ported logic tests, and backend tests for the dispatch semantics.<br>- Headless GPUI tests:<br>&nbsp;&nbsp;- the view switch<br>&nbsp;&nbsp;- lanes rendering from fixtures<br>&nbsp;&nbsp;- selection<br>&nbsp;&nbsp;- Claim and Release round-trips<br>&nbsp;&nbsp;- a drag to an idle row dispatches, to a busy row queues, to Open releases; a blocked card or a drop on the current assignee does nothing<br>&nbsp;&nbsp;- the decision chips during a drag<br>&nbsp;&nbsp;- the DispatchMenu's contents, order and actions, and the `d` key<br>&nbsp;&nbsp;- the tag filter: search, select, count, prune<br>&nbsp;&nbsp;- show done<br>- Screenshots, dark and light: the board, a drag in progress, and the filter open. |
| D8 | **Performance** (release): first board frame and memory with a large fixture (200 tasks across 12 worktrees), frame time during a card drag, and the cost of a `TasksChanged` update (only the changed rows re-render). |

## Revisions after the refine pass (binding; these replace D1–D8 where they conflict)

- **E1. Dispatch semantics** (replaces D2's mock rules):
  - **Idle worktree:** `dispatch_apply` *reserves* the task. It gets `assigned_to` set and **stays
    `open`**, gets a reservation (the "dispatched, still reserved" set, i.e. "sent ✓"), and the prompt is
    recorded as typed. It returns `{dispatched: true}`.
  - **Busy or waiting worktree:** the task is assigned (queued). It gets **no** reservation, and returns
    `{dispatched: false, reason: queued}`.
  - **The agent's claim:** the task becomes `active` only through the mock hook `agent_claims(task)`,
    which a tick or a test triggers. That claim clears the fly-in.
  - **Refusals:** dispatching a card reserved on worktree A to worktree B, and dispatching an `active`
    card. The ported `decide_lane` marks both **invalid**, which is stricter than the TS (recorded in
    parity).
  - **Fixtures** cover four distinct cases: queued on a busy row; queued and front-reserved on an idle row
    ("ready"); sent ✓; and active.
  - **One source of truth:** the mock derives the rail's `active_tasks` and `current_task_id` from its
    task store, and emits `SessionsChanged` together with `TasksChanged`.
- **E2. Counts and behaviour.**
  - `tasksForProject` and `TaskCache` have 9 TS tests. The other 4 are `loadBoard` (1) and
    `resyncIntervalForBackend` (3), and they're ported too.
  - The view lives only for the session, per project, as in React; it is **not** saved to
    `state.json`.
  - **A rail click in board view switches to Focus**, as in React.
- **E3. Architecture.**
  - **A separate `BoardStore`** holds tasks, reservations, the error and notice, the selection, show done
    and the filter. It reads sessions, worktree names and the actor (the selected worktree) from
    `RailStore` through an observer.
  - **The board is hosted in `FocusShell`,** as a cached sibling of the stage, with a working TopBar
    switch and a `--view board` option on `ViewChoice` for screenshots.
  - **No focus theft:** in board view, the shell doesn't show or focus panes. They stay alive as
    entities.
  - **Project switches:** the board drops snapshots stamped with a different project, and seeds a
    switch-back from a per-project cache.
  - **"Queued #id — @wt busy"** goes into an inline header notice line, because there's no toast system.
  - **D4 additions:** the row's header flash, and dimming for empty offline rows (60%).
- **E4. Drag** (amends D5):
  - **Repainting cached rows:** notify every row once when a drag starts and once when it ends. Hover is
    worked out in the board from a single `on_drag_move` and row bounds recorded at prepaint, and only
    the old and new hovered rows are notified.
  - **Cancelling:** use the rail's pattern (`on_drop` on the board root, plus "drag state but
    `!has_active_drag`", plus Escape).
  - **Auto-scroll** the worktree rows area near its edges, reusing the rail's approach.
  - **Buttons** ("Dispatch ↵", Claim, Release, the caret) stop the press from starting a drag.
  - **Gap:** React's keyboard drag sensor isn't ported; the DispatchMenu covers keyboard dispatch.
- **E5. Menus** (amends D6):
  - **DispatchMenu** is an owned `PopupMenu` drawn as `deferred(anchored())`, as the rail's ⋯ menu is,
    with `PopupMenuItem::element` items. It opens by clicking the card's caret or with `d`.
  - **`d`** is ignored while a text field (the filter search) has focus.
  - **Tag filter** uses gpui-component **`Popover`**, not `PopupMenu`: a `PopupMenu` closes on every
    click, so multi-select wouldn't work. Inside it are an `InputState` search and `Checkbox` rows. Keys
    are rebound in a `"… > Input"` context, as in search. The filter is hidden when the Open lane has no
    tags.
  - **Cut if stage 3 runs long:** the filter search. Checkboxes plus "Clear filter" remain.
- **E6. Tests and measurement.**
  - Render counts use `window.draw` (not `render_frame`), and count rows that **neither changed nor
    moved**. Rows that move re-render; that's the GPUI view cache.
  - Added tests:
    - re-dispatch A→B refused
    - active card refused
    - the agent's claim clears the fly-in
    - `d` ignored while the filter field has focus
    - a rail click from board view switches to Focus
    - the four card cases from the fixtures
    - the per-project snapshot stamp
  - Pulses: one animation driver per row, as in the rail.

## Scope

**In:** D1–D8.

**Out:**
- the Inspector
- the New / Edit task dialogs (stub)
- grid view
- backlog tasks, which are dropped from lanes as in React
- a real task store (mock only)

## Stages

1. `model-backend`: D1 and D2, with tests.
2. `layout-cards`: D3 and D4, with headless tests and screenshots.
3. `drag-menu-filter`: D5 and D6, with headless tests and screenshots.
4. `perf-parity`: D8 and the parity checklist.
