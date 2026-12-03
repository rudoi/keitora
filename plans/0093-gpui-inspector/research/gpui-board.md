# Research: what the Inspector and the task form plug into (GPUI)

Scope: the GPUI port in `gpui/` (crates `app`, `backend`, `backend-real`, `model`) as of
`68502d22`. Paths are relative to `gpui/` unless they start with `src/` (the React app).

**Bottom line**

- There's no inspector or task editing yet. The only placeholder is "+ New", which calls
  `ui_stub(UiStub::NewTask)`.
- Selection already lives in the board store, and every way a task can go away already
  clears it.
- The board reloads on `TasksChanged` only. Nothing polls `tasks_revision`.
- The backend trait has **none** of the calls the Inspector and the form need:
  `task_get` (detail with deps and logs), `task_new`, `task_update`, `task_done`,
  `task_unclaim`, `task_delete` and `task_actor`. The model has no `TaskDetail`,
  `DepNode`, `LogEntry`, `DoneResult` or `TaskUpdatePatch` types either.
- On the real backend every task method is `not_yet`.
- The dialog framework is ready for a form dialog. `create_worktree.rs` is the template
  to copy.

---

## 1. The board (`app/src/board/`)

### Module layout

| File | Role |
|---|---|
| `mod.rs` | `BoardView` (the header, the layout, actions, drag, the dispatch menu, the keys), `card_hooks`, `dispatch_menu` |
| `store.rs` | `BoardStore`: plain data with no GPUI. Holds the inputs, tasks, reservations, selection, filter, drag and menu, and derives the lanes and the `RowProps` |
| `card.rs` | Card content and flags, `task_card`, `CardHooks`, `MenuSlot`, `priority_color` |
| `lane.rs` | `SideLaneView` (the Open and Done lanes, a cached entity), the tag filter popover, `side_lane_width` |
| `row.rs` | `RowView`: one worktree row, a cached entity 128 px high (`ROW_HEIGHT` at `row.rs:32`, name column `NAME_WIDTH` 118 at `:34`) |
| `drop.rs` | Drop geometry and target hit-testing |
| `tests.rs` | The `Rig` for the focus shell on the mock, plus the board tests |
| `interaction_tests.rs` | Drag, dispatch menu and tag filter tests. Adds helpers to `Rig` |
| `shell_rail_tests.rs` | Render-count tests for the rail inside the shell |

### `BoardView` (`mod.rs:114-153`)

- **Fields:**
  - `store: BoardStore`, `backend: Arc<dyn Backend>`, `state: StateFile`
  - `rows: HashMap<key, Entity<RowView>>`
  - `open` and `done: Entity<SideLaneView>`, with cached widths
  - `hooks: Rc<CardHooks>`, `focus`
  - `shown`, `load: Option<Task>` (latest read wins), `fly_task`
  - `inflight: HashSet<i64>` (blocks a double dispatch or release)
  - `geom`, `rows_scroll`, `menu_slot`, `menu_sub`, `menu_model`
  - `_rail_sub`, which subscribes to `RailEvent::Board` and feeds `store.set_inputs`
  - `_events`, the backend event pump
- **The board is uncached in the shell** (`mod.rs:12-15`). Rows and lanes are cached
  views. An inspector entity should be its own cached view, notified only when its props
  change. Otherwise every board update re-renders it.
- **Actions:**
  - `act()` (`mod.rs:358-380`) follows React's `act`: clear the error, call, `reload` on
    `Ok`, or put the message in the inline error. It doesn't toast. Reuse it for
    update, done, unclaim and delete.
  - `select(id)` is at `:383`. `claim` (`:389`) uses `store.inputs().actor`, which is the
    rail's selected worktree.
  - `release` (`:399`) and `dispatch` (`:421`) toast and also show the inline error, via
    `action_failed` (`:474`).
  - `toggle_show_done` (`:480`) persists through `StateFile::save_show_done`. A saved
    "inspector collapsed" preference would follow the same pattern
    (`app/src/state_file.rs:107-116`). React keeps it in the localStorage key
    `keitora:inspectorCollapsed`.

### Selection

- **State:** `BoardStore.selected: Option<i64>` (`store.rs:218`). Read it with
  `selected()` (`:267`) and set it with `select(Option<i64>)` (`:374`). Setting it
  patches only the flags of the old and the new card, with no rebuild.
- **Cleared when:**
  - the project switches (`set_inputs`, `store.rs:334`)
  - a snapshot no longer holds the task (`apply_snapshot`, `store.rs:360`)
- **Mouse:** a card's `on_click` calls `hooks.select` (`card.rs:796`), wired in
  `card_hooks` (`mod.rs:1030`). Buttons and the caret stop the press, so they don't
  select (`card.rs:542`, `:633`, `:889`).
- **Keyboard:** there's no arrow-key or Tab navigation. `key_down` (`mod.rs:633-648`)
  handles only:
  - Escape, which cancels a drag and nothing else. It does not deselect.
  - `d`, which toggles the selected card's "Dispatch to…" menu, and only while the board
    holds the focus.

  React's Inspector closes with `onClose → setSelectedTaskId(null)`. The store has no
  public deselect path today, so add one: `BoardView::deselect` or `select(None)`.
- **Looks:** `CardFlags.selected` (`card.rs:252`) gives an accent ring (`card.rs:568-579`)
  and keeps the caret visible (`:598`).
- **Tests:** `a_click_selects_one_card` (`tests.rs:303`). `interaction_tests.rs:601`
  calls `b.select(20, cx)` directly.

### What's rendered where (`render`, `mod.rs:1073-1294`)

- **Header** (`:1176-1194`): "Board", the inline error (`ids::BOARD_ERROR`), "show done"
  (`ids::BOARD_SHOW_DONE`, `ml_auto`), then "+ New" (`ids::BOARD_NEW`, `:1149-1170`).
- **Body** (`:1278-1291`): one flex row with `p(14) gap(14)`. In order: the Open lane
  (cached, `w-fit` 224–272 px, `lane.rs:48-49`), the rows area (`flex_1 min_w_0`, scrolls
  vertically, `ids::BOARD_ROWS`), and the Done lane while show done is on.
- The **tag filter** is a `Popover` in the Open lane's header (`lane.rs:12-19`). Its
  selection lives in the store (`toggle_tag` and `clear_filter`, `mod.rs:506-514`).
- The **dispatch menu** is a `PopupMenu` the board owns, drawn by its card from the
  `MenuSlot` (`mod.rs:521-628`, `card.rs:454`).

### Placeholders

- `BoardView::new_task` (`mod.rs:494-503`) calls `backend.ui_stub(UiStub::NewTask)` and
  only `eprintln!`s an error.
- `UiStub::NewTask` is at `backend/src/backend.rs:161-162`. Its doc at `:151-153` lists
  "the task form" as unported.
- The mock records it as `Action::Stub(UiStub::NewTask)`. Tests that pin it:
  `new_is_a_stub` (`tests.rs:437-444`) and `new_task_is_a_recorded_stub`
  (`mock_board_tests.rs:492`). Both change when the form lands.
- Nothing else exists: no inspector panel, no edit entry point, no task detail read. The
  only `Inspector*` hits are GPUI's `InspectorElementId` on custom elements.

### Where a side panel mounts

- The focus shell lays out `topbar`, then a row: the rail (`w(RAIL_WIDTH)` = 304,
  `cli.rs:29`), then the board or the stage (`focus/mod.rs:1048-1083`). The board is
  `flex_1 min_w_0 h_full` (`:1064-1071`).
- React mounts the Inspector **beside** the board, inside the board view
  (`src/App.tsx:1515-1545`). It's `w-[312px]` open and `w-9` (36 px) collapsed, with a
  left border on `bg-1` and a 200 ms width transition (`src/components/Inspector.tsx:84`,
  `:109`, `:147`).
- **Option A, mirror React:** add a sibling after `self.board` in that
  `View::Board` branch. The shell would then own the inspector entity and read the
  selection from the board.
- **Option B:** add a third child in `BoardView::render`'s root, after the body, laid out
  as a row (`header` + `body` becomes `column(header, row(body, inspector))`). That keeps
  the selection, `act` and reload together in one entity.

  Either way the panel must be a fixed width (`flex_none`) so the rows area (`flex_1
  min_w_0`) absorbs it.
- **Width budget:** the test window is 1280 wide (`tests.rs:44-56`). Minus the rail
  (304) and the inspector (312), 664 px is left for the lanes and the rows. Fine.
- `record_columns` (`mod.rs:772`) records the body's children for drop targeting. With
  Option B, keep the inspector out of that `on_children_prepainted` container, or extend
  `has_open`/`has_done` so it isn't mistaken for a lane.

### How the board reloads

- `reload()` (`mod.rs:258-279`) calls `backend.board_snapshot()`. It's skipped with no
  active project. When the read lands, `store.apply_snapshot`, or `read_failed` on an
  error, then `sync`.
- **Triggers:**
  - `set_shown(true)` (`:240`, on entering the board)
  - `TasksChanged` while shown (`:171-181`, `:251`)
  - a project change in `sync` (`:286`)
  - every successful `act`, dispatch or release
- `tasks_revision` **isn't polled anywhere in the app.** Its only callers are the mock
  and the contract test. React's Inspector refetches `task_get` on `[taskId, revision]`
  (`src/components/Inspector.tsx:53-75`). In GPUI, the equivalent is re-reading the
  detail from the same `TasksChanged` and `reload` path, keyed by the selected id.
- The rail separately routes `TasksChanged` to the active-tasks and overview reads
  (`app/src/store.rs:175`).
- `apply_snapshot_now` (`mod.rs:836-848`) is a test and perf hook.

### `BoardStore` (`store.rs`)

- **Fields** (`:208-232`): `inputs: BoardInputs` (project, worktree names, sessions,
  actor; `:50-59`), `tasks`, `reservations`, the per-project `cache`, `loaded_for`,
  `error`, `selected`, `show_done`, `done_collapsed`, `filter`, `fly_in`, `drag` and
  `menu`. Derived: `open`, `done`, `rows`.
- `task(id)` is at `:253`. The inspector's header can read the selected
  `TaskWithDeps` straight from the store. Logs and the dependency tree need a new
  detail read.
- **`BoardChanges`** (`:170-200`) has the flags `rows`, `list`, `board`, `open`, `done`
  and `project`. `sync` notifies exactly those (`mod.rs:282-354`). An inspector needs
  one of two things:
  - a new flag (for example `inspector: bool`, set on a selection change and on a
    snapshot that changes the selected task), or
  - the board could just push props to the inspector entity on every `sync`, and the
    entity compares them.
- **Unit tests** are in `store.rs:831+`, with the helpers `task(id, status, assigned)`,
  `inputs(project, actor)`, `snap` and `loaded` (`:842-882`). Selection tests are at
  `:1055-1073`.

### Test rig (`tests.rs`, `interaction_tests.rs`)

- `open(cx, View::Board)` and `open_sized(cx, view, state, height)` (`tests.rs:44-118`)
  build a 1280-wide window. The backend is `MockBackend::named("normal", ManualTimer)`,
  with a real `RailView` (attached, so it has a dialog host) inside a real `FocusShell`.
  The `Rig` exposes `shell`, `board`, `rail`, `mock` and `timer`.
- **`Rig` helpers** (`tests.rs:120-216`): `win`, `click(id)`, `exists(id)`, `texts`,
  `view`, `row_ids`, `open_ids`, `status(id)`, `row_renders`, `open_renders`, `draw`
  (only dirty views render) and `pane_focused`.
- **Added in `interaction_tests.rs:40-199`:** `input(PlatformInput)`, `actions()` (the
  mock's log without the knobs), `centre`, `lift`, `move_to`, `release_at`, `drag_drop`,
  `press(key)`, `type_text(text)` (calls `w.input`), `chip`, `menu_open`, `filter_open`,
  `query`, `open_count`, `settle`.
- **Patterns:**
  - `r.mock.clear_log()`, then act, then `assert_eq!(r.actions(), [Action::…])`
  - `r.mock.fail_next(ActionKind::TaskClaim)`, then assert `ids::BOARD_ERROR`
    (`tests.rs:361-374`)
  - set reduced motion (`cx.set_reduce_motion(true)`) before dialogs

### The `normal` fixture's board (`backend/fixtures/normal.json`, project `my-game`)

| Status | Tasks |
|---|---|
| done | #9 (main) |
| cancelled | #10 |
| active | #12 (main, high), #14 (alpha) |
| open, assigned | #15 (main), #16 (bravo, high, the **only one with a description**), #24 (bravo), #17 (alpha, reserved/sent) |
| open, unassigned | #18 (urgent), #19 (5 tags), #20, #21 (high, **blocked by #18**), #22 (no tags) |
| backlog | #23 |

`created_at` is set on all of them. No fixture has `branch`, `pr_url` or `created_by`,
and there are no logs.

---

## 2. The backend trait and the mock

### `Backend` task methods (`backend/src/backend.rs`)

| Method | Line | Notes |
|---|---|---|
| `active_tasks()` | 200 | The rail's claimed task per worktree |
| `board_snapshot() -> BoardSnapshot` | 206 | The whole board, with the deps edges and reservations |
| `tasks_revision() -> String` | 208 | Moves with every task change |
| `task_claim(id, actor) -> ClaimResult` | 298 | Makes the task active and assigned to the actor |
| `dispatch_apply(worktree, id) -> DispatchOutcome` | 302 | Reserve and inject, or queue |
| `task_release(id)` | 305 | A force-release back to open. Refused for done, cancelled and backlog |
| `ui_stub(UiStub)` | 308 | Defaults to `Ok(())` |
| `subscribe() -> EventReceiver` | 315 | |

- `Event::TasksChanged` is at `:99-101`. `load_board` (`:319`) is an alias for
  `board_snapshot`.
- **Missing compared with React's `src/lib/tasks.ts`:**
  - `task_get(id) -> TaskDetail | null` (`:181`)
  - `task_done(id, actor) -> DoneResult` (`:189`)
  - `task_unclaim(id, actor)` (`:193`). This is distinct from `task_release`.
  - `task_update(id, patch)` (`:197`), with `TaskUpdatePatch { title, description,
    priority, status, branch, pr_url }` (`:106-113`). It has **no tags field**, so the
    form edits tags only when creating.
  - `task_delete(id)` (`:203`). It's refused with a `Conflict` when other tasks depend on
    the task.
  - `task_new(title, description, priority, tags) -> Task` (`:207`)
  - `task_actor()` (`:118`)

  React's types to port are `DepNode { id, depth, title, status }`, `LogEntry {
  created_at, worktree, action, detail }`, `TaskDetail { task, deps, logs }` and
  `DoneResult { task, unblocked }` (`src/lib/tasks.ts:42-66`).
- **Contract suite:** `backend/src/contract.rs:315-327` loosely checks the reads
  (`ok_or_unavailable("board_snapshot")`, `"tasks_revision"`). New reads belong there
  too.

### Model types (`model/src/tasks.rs`)

- **`TaskStatus`** (`:16-44`): `Open`, `Active`, `Backlog`, `Done`, `Cancelled`.
  Serialised lowercase. It has `as_str()` and `is_terminal()` (done or cancelled).
- **`Priority`** (`:45-77`): `Low`, `Normal` (the default), `High`, `Urgent`. It has
  `as_str()` and `rank()` (urgent = 0).
- **`Task`** (`:79-102`): `id`, `title`, `description`, `status`, `priority`,
  `assigned_to`, `created_by`, `tags`, `branch`, `pr_url`, `created_at` and
  `updated_at`. The timestamps are `String`, in SQLite UTC or ISO format. Everything
  past `status` is `#[serde(default)]`. `Task::new(id, title, status)` is at `:106`.
- **`TaskWithDeps`** (`:127-151`): `#[serde(flatten)] task`, `blocked_by: Vec<i64>`,
  `blocks: Vec<i64>`, `is_blocked()`, and `Deref<Target = Task>`.
- **Others:**
  - `Reservation` (`:163`)
  - `BoardSnapshot { project, tasks, reservations }` (`:171`)
  - `ClaimOutcome`/`ClaimResult` (`:180-195`)
  - `DispatchOutcome { dispatched, reason }` (`:200`) and `ALREADY_DISPATCHED`
  - `tasks_for_project` (`:212`)
  - `TaskCache`
  - `resync_interval_for_backend` (`:245`, unused by the app)
- **There are no history, activity or log types** and no detail or dependency-tree type.

### The mock (`backend/src/mock.rs`)

- The task store lives on the scenario's `ProjectFixture.tasks: Option<Vec<TaskWithDeps>>`
  plus `reservations` (`scenario.rs:85-92`). `sync_tasks` (`scenario.rs:137`) derives the
  rail's active tasks from it. `validate_tasks` (`:165`) checks the deps mirror and that
  reservations sit only on open tasks.
- **State:** `board_reads` and `task_rev` (`mock.rs:287-289`).
- **Helpers** (`mock.rs:913-1157`):
  - `board_idx` (the ready active project, or `Unavailable` while loading)
  - `snapshot`
  - `task(i, id)` (`NotFound "task #id"`)
  - `edit_task(i, id, f)`, which stamps `updated_at` from the mock clock. This is the
    hook for `task_update`.
  - `forget_dispatch`
  - `tasks_changed(i)` (`:967-972`): `task_rev += 1`, `sync_tasks`, and pushes
    **`TasksChanged` + `SessionsChanged`**. Every new mutation should call it.
  - `assign_refusal` and `blocked_refusal`, which use the real backend's wording
  - `dispatch` (`:1012`), `claim` (`:1087`), `release` (`:1113`), `agent_claim`
    (`:1136`) and `tick_claims`
- **Action log:**
  - `enum Action` (`:107-200`) holds `TaskClaim{id,actor}`, `TaskRelease{id}`,
    `DispatchApply{worktree,task_id}` and `Stub(UiStub)`.
  - `enum ActionKind` (`:75-105`) is the parallel list. `Action::kind()` maps one to the
    other (`:204-233`).
  - `LoggedAction { action, failed, delay }`.
  - A new task action needs an `Action` variant, an `ActionKind` variant and a `kind()`
    arm.
- **`act(action, apply)`** (`:1655-1697`):
  1. logs the call
  2. consumes a `fail_next(kind)` if one is armed. The failure is
     `BackendError::Failed("injected failure: {kind:?}")` and leaves the state untouched.
  3. waits out any `delay(kind, d)` on the `Timer`
  4. runs `apply` inside `Inner::mutate`, which publishes the queued events afterwards and
     clears them if `apply` returned `Err`

  Use `read` or `try_read` (`:1640-1652`) for side-effect-free reads (`task_get` would be
  a `try_read`).
- **Public knobs:** `fail_next` (`:1472`), `delay`/`clear_delay`, `action_log`,
  `clear_log`, `now_ms`, `board_snapshot_reads` (`:1521`), `typed_prompts`, and
  `agent_claims(id)` (`:1534`).
- **Trait impls:** `mock.rs:1828-1862`, and `ui_stub` at `:2160`.
- **Tests:** `mock_board_tests.rs`
  - Helpers: `mock(name)`, `drain(rx)`, `board`, `task(m,id)`, `sent`, `state`,
    `rev(m)`, `refusal(r)`, and `assert_rail_matches_board` (`:14-95`).
  - Patterns: revision moves (`:160`), refusal wording (`:407`), fail_next (`:455`),
    delay (`:471`), and the rail following every change (`:504`). New mock methods
    should get tests in the same shape.

---

## 3. The real backend (`backend-real/src/real.rs`)

- All task methods are `not_yet(BOARD)` (`BOARD = "the task board"`, `:215`):
  - `active_tasks` (`:467`)
  - `board_snapshot` (`:471`)
  - `tasks_revision` (`:475`)
  - `task_claim` (`:560`)
  - `dispatch_apply` (`:564`, `not_yet("dispatch")`)
  - `task_release` (`:568`)

  `not_yet` (`:225`) returns `BackendError::Unavailable("… is not on the real backend
  yet")`.
- Already wired: `registry::TASKS_CHANGED → Event::TasksChanged` (`:158`).
- `ui_stub` uses the trait default, which does nothing.
- The crate already imports `keitora_tasks::{LocalStore, …}` (`:25`). Filling the reads
  in is a separate slice; the inspector should land on the mock plus `not_yet` stubs for
  the new methods.

---

## 4. The dialog framework (`app/src/dialog/`, see `gpui/dialogs.md`)

- **`Host`** (`mod.rs:82-160`):
  - `Host::for_window(window, cx)` makes the window's host on first use.
  - `open(opener)` opens one dialog per window and queues the rest FIFO.
  - `preempt` is used only by quit.
  - `is_open_in(window)` is the focus guard.
  - `on_idle`, `current`, `waiting`.
  - Opening and closing are deferred.
- **Who has a host:** the rail (`RailView.dialogs`, `rail.rs:227`, set in
  `host_dialogs`/`attach`, `rail.rs:360-374`). The **board has none**. Either add a
  `dialogs: Option<Host>` to `BoardView`, set from the shell (which has the window), or
  call `Host::for_window` from a `Window`-holding listener. The "+ New" click has the
  window (`cx.listener(|b, _, window, cx| …)`).
- **`Ctl`** (`mod.rs:288-330`): `is_current()`, `on_release`, `close(cx)` (close
  programmatically, then open the next), `closed(cx)` (gpui-component closed it), and
  `refresh(cx)` (rebuild the dialog layer after state changes outside a click).
- **`Reply<T>`** (`mod.rs:332-376`): `Reply::new() -> (reply, rx)`, `send`,
  `drop_sender`, `release_with(&ctl)` (preempted means cancelled) and
  `answer(&ctl, value)` (a click handler).
- **`frame.rs`:**
  - `Frame::new(title, width).description(..).busy(..).close(..)` (`:30-67`)
  - `frame(dialog, &f, &ctl, body, footer, cx) -> Dialog` (`:71-150`). It takes `&ctl`.
    **The snippet in `dialogs.md` is stale:** it omits `ctl`, and passes `cx` to
    `footer`.
  - `frame` defaults to `on_ok → false` (stay open), `on_cancel → true`, and
    `on_close → ctl.closed`.
  - `footer(buttons)` (`:153`) is a right-aligned row 8 px apart.
  - `heading(title, detail, cx)` (`:164`) is a centred heading.
  - `error_line(id, text, cx)` (`:191`) is mono, 11 px, urgent.
  - `on(&weak, f)` (`:204`) is a `Button` click that updates the form view.
  - `Button::new(id, label, Tone)` with `.bold`, `.disabled`, `.size(Size::Compact|Wide|Row)`,
    `.suffix` and `.on_click` (`:244-296`). Tones: `Ghost`, `Accent`, `Danger`, `Primary`,
    `Quiet`.
- **The form template is `create_worktree.rs`**:
  - `ask(host, backend, key, cx) -> impl Future<Output = Option<String>>` (`:35-68`) does
    the following:
    1. `reply.release_with(&ctl)`
    2. builds a `Form` entity holding the `InputState`, `busy`, `error`, `reply` and
       `ctl`
    3. `window.open_dialog`, with `frame(..)` around the form entity as the body
    4. sets `.on_ok` to submit and returns `false`
    5. focuses the input
  - `submit` (`:121-148`): `set_busy(true)` (which calls `ctl.refresh`), the backend call,
    then the result is ignored if `!ctl.is_current()`. `Ok` means `reply.send` and
    `ctl.close`. `Err` sets the inline `error` and clears busy.
  - The form draws its own footer (Cancel `Ghost`, Create `Primary`, disabled while busy
    or empty) inside its body (`:200-212`), so typing redraws only the form.
- **For the task form:**
  - It needs title (`Input`), description (multi-line), priority (4 values) and tags
    (create only; React's `TagInput.tsx`).
  - Multi-line description: a single-line `Input`'s Enter reaches `on_ok`. A multi-line
    `InputState` keeps Enter, so decide whether Enter submits there or Ctrl+Enter does.
  - `validate_worktree_name` (`model/src/dialogs.rs:81`) shows the pure-validation
    pattern to follow for the title.
  - Add ids to `app/src/ids.rs` (the dialog ids are at `:214-226`).
  - Add a `--dialog-demo` value (`cli.rs:138-145`, `:503-510`) for screenshots.
- **Tests:**
  - `dialog/tests.rs` is a bare-window rig (`open`, `Rig { handle, host, focus }`,
    `win`/`act`/`click`/`press`/`exists`/`texts`, `:36-131`) for the host's own
    behaviour.
  - Feature tests drive dialogs through the owning view's rig:
    - Rail: `rail_tests.rs:700-810`. `type_name` calls `self.act(|w, cx| w.input(text,
      cx))` (`:704-708`). Disabled buttons are detected by "click logs nothing"
      (`:710-715`). Painted texts come from `painted_texts`. Always
      `cx.set_reduce_motion(true)` first.
    - Add project: `FolderPicker::set(cx, || Some(path))` stubs the OS folder prompt
      (`rail_tests.rs:819-827`, `dialog/add_project.rs:44-80`). The task form needs no
      such seam.
  - The board's `Rig` already has `press` and `type_text` (`w.input`)
    (`interaction_tests.rs:149-158`).

---

## 5. Model code an inspector can reuse

- **Relative and absolute time** (`model/src/format.rs`):
  - `parse_utc(Option<&str>) -> Option<i64>` (`:251`) takes SQLite UTC or ISO.
  - `format_ago(utc, now_ms)` (`:262`) gives `now`/`5m`/`3h`/`2d`.
  - `format_utc(ms)` (`:294`).
  - The mock is a `Clock` (`mock.rs:1707`). The rail takes an `Arc<dyn Clock>`
    (`FixedClock` in tests, `tests.rs:59`). Pass the same clock to the inspector for
    deterministic "updated 3h ago".
- `plural(n, word)` (`format.rs:4`).
- **Status and priority:**
  - `TaskStatus::as_str` and `is_terminal`, `Priority::as_str` and `rank`
    (`tasks.rs:26-77`). These are wire spellings; there are no display-label helpers.
  - The card's priority dot colour is `priority_color(p, &BoardColors)` (`card.rs:433`).
    `BoardColors` is in `theme.rs:299`, reached through
    `RailTheme::of(cx).derived().board`.
- **Blocked state:** `TaskWithDeps::is_blocked`, plus `blocked_by` and `blocks`. The
  card's "blocked by #a, #b" pill is built in `card.rs` (`CardContent::new`, `:158`).
- **The dispatch menu model:** `board_dispatch::{dispatch_menu_targets, decide_lane,
  Decision, DispatchMenuModel}`, reached through `store.menu_model(id)` (`store.rs:602`).
  An inspector "Dispatch to…" can reuse it directly.
- **Tags:** `tag_filter::available_tags` (`model/src/tag_filter.rs:19`, all tags on the
  board, useful for tag suggestions in the form) and `filter_tags(tags, query)` (`:46`).
- **Lanes:** `board_lanes::lane_status_text` and `session_state`, if the inspector shows
  the assignee's session state.
