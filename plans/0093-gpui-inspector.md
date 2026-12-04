# 0093 — GPUI task Inspector and TaskForm

Branch `llm/andrew/keitora/0093-gpui-inspector` off `gpui-poc` (`68502d22`). Row #93 in
`plans/gpui-poc-completion.md`: "The board's Inspector panel (view and edit a task, deps, log)
and the New/Edit task dialog, against new mock task methods." Builds on #92's dialog framework.
Research: `plans/0093-gpui-inspector/research/{react-inspector,gpui-board}.md`.

## Goal

Port React's `Inspector.tsx` (the board's right-hand task panel) and `TaskFormDialog.tsx`
(New / Edit task, with `TagInput`'s tag suggestions) to the GPUI board at parity, with the
task calls they need on the `Backend` seam: the mock first, `not_yet` on the real backend
(its task writes belong to #114).

## What exists

- **React**: the Inspector mounts beside the board in board view, 312 px (36 px collapsed,
  a saved preference that a selection overrides). It shows `#id` + priority pill, title,
  Status, Tags, Dependencies (transitive, markers ✓/•), Branch, Description, Activity (≤ 50,
  `MM-DD HH:MM`), an inline error, and Claim / Done / Unclaim / Edit / Delete (two-click)
  by rule. It refetches `task_get` on selection and on every board reload. The form: 460 px,
  Title (focus) / Priority (select, default normal) / Tags (new only, comma list with a
  suggestion list) / Description; `Title is required.`; no Enter submit; Escape closes unless
  the tag list is open. No component tests; only `tagEntry.test.ts` (9 cases).
- **GPUI**: selection lives in `BoardStore`; the board reloads on `TasksChanged`, entering the
  view, a project switch and after each action (`BoardView::act`). "+ New" is
  `ui_stub(UiStub::NewTask)`. The backend has `board_snapshot`, `task_claim`, `task_release`,
  `dispatch_apply`; none of `task_get/new/update/done/unclaim/delete`. The model has `Task`,
  `TaskWithDeps`, `TaskStatus`, `Priority`, `available_tags`, `filter_tags`, `format_ago`.
  The dialog framework (`gpui/dialogs.md`) is ready; the board has no dialog host yet.

## Scope

**In:** six backend calls (mock, real `not_yet`, contract); the model types and helpers; the
Inspector panel; the task form (new + edit) with tag suggestions; "+ New" and "Edit" wired;
the `UiStub::NewTask` stub removed; screenshots (dark + light); tests; docs.

**Out:** RealBackend task reads/writes (#114); keyboard navigation between cards (React has
none); dispatch from the inspector (React has none); `task_actor` (React's inspector doesn't
use it); editing tags after creation (React can't either).

## Design

### D1. Model (`gpui/model/src`)

- `tasks.rs`: `DepNode { id, depth, title, status }`, `LogEntry { created_at, worktree,
  action, detail }`, `TaskDetail { task: TaskWithDeps, deps: Vec<DepNode>, logs: Vec<LogEntry> }`,
  `DoneResult { task, unblocked }`, `TaskUpdate { title, description, priority, status, branch,
  pr_url }` (all `Option`; `is_empty`).
- `task_form.rs` (new): `parse_tags`, `current_token`, `tag_suggestions`, `apply_tag` (the 9
  React cases ported), `validate_title(&str) -> Result<String, &'static str>` (trimmed;
  `Title is required.`), `FormCopy::{new, edit}` (title, description, submit label).
- `inspector.rs` (new): `short_time(ts)` (`MM-DD HH:MM`, passthrough otherwise),
  `InspectorActions { claim, done_unclaim }` from (task, actor) with React's rules,
  `dep_marker(dep, blocked_by) -> (glyph, Tone{Done, Blocking, Other})`,
  `status_line(task)` (`{status} · @{who}` / `· unassigned`), `priority_label` (capitalised).
  Delete's two-click state lives in the view.

### D2. Backend (`gpui/backend`)

Six methods mirroring the Tauri commands:
`task_get(id) -> Option<TaskDetail>`, `task_new(title, description, priority, tags) -> Task`,
`task_update(id, TaskUpdate)`, `task_done(id, actor) -> DoneResult`,
`task_unclaim(id, actor)`, `task_delete(id)`.

**Mock**: on the ready project's task store; reads via `try_read`, writes via `act` (log,
`fail_next`, `delay`) ending in `tasks_changed`. Wording from the SQLite backend:
`nothing to update`; `task #{id} is not assigned to @{actor} (assigned to @{owner|nobody})`;
`task #{id} is not assigned to @{actor}`; `task {id} is depended on by [a, b]`;
`task #{id} not found`. Semantics: done → `unblocked` = open dependents now fully unblocked;
unclaim → open + unassigned; delete drops its reservation and its deps edges are refused when
it has dependents; new → next id, status open, `created_by` the placeholder writer
`keitora`; update writes the given fields, stamps `updated_at`. **Activity**: the mock keeps
a per-task log (newest first, capped at 50) and appends `created`, `claimed`, `unclaimed`,
`status_changed` (detail `done`), `updated` (detail = changed fields `, `-joined); claim
(existing) logs too. Fixture: give a few `normal` tasks logs, one a branch, one a dependency
chain of depth 2.
**Real**: `not_yet(BOARD)` for all six. **Contract**: `task_get` in `every_read_resolves`; the
five writes in their own Ok-or-Unavailable test.

### D3. Inspector panel (`gpui/app/src/board/inspector.rs`)

A cached `InspectorView` entity, a fixed-width third column of `BoardView` (outside the
container whose children are recorded for drop targeting), so the rows absorb the width.
- **Props from the board**: selected id, the selected `TaskWithDeps` (header, status, tags,
  branch, description come from the snapshot at once), actor, board revision. The board pushes
  them on `sync`; the view notifies only when they change.
- **Detail read**: `task_get(id)` on a selection change and on each revision; latest wins
  (a stored task is replaced); the previous detail stays until the new one lands (React);
  `None` → empty state.
- **Layout and copy**: React's, section for section (widths 312 / 36; header `#id` + pill;
  Status dot colours; tags chips; deps rows; Branch; Description; Activity; error line;
  footer buttons with React's rules). Ids for every control.
- **Collapse**: saved in the state file (`inspector_collapsed`, like `show_done`); a
  selection forces it open without touching the preference; deselection returns to it; the
  toggle sets both. Collapse toggle has React's aria labels.
- **Actions**: through the board (`BoardView::act`-style: clear error, call, reload on Ok,
  inline error on failure, no busy state). Delete: two clicks (`Delete` → `Confirm delete?` /
  `Cancel`), reset on a task change; success deselects. A close (✕? React has none beyond
  collapse) — React's `onClose` is only used by delete; no extra control.
- **Errors** show the backend message (`BackendError::message`).

### D4. Task form (`gpui/app/src/dialog/task_form.rs`)

On the #92 framework (template `create_worktree.rs`): a form view (own entity) inside
`frame`, 460 px, React's copy per mode.
- Fields: Title (`Input`, initial focus), Priority (four segmented chips `low`/`normal`/
  `high`/`urgent`, default normal — a departure from the native select, keyboard: Left/Right
  when focused is out of scope), Tags (new only: `Input` + a suggestion list under it from
  `tag_suggestions`; ArrowUp/Down move the highlight with wrap, Enter applies it, a click
  applies it; Escape with the list shown closes the list, not the dialog), Description
  (multi-line `Input`, Enter inserts a newline).
- Enter: does not submit anywhere (React has no `<form>`); `on_ok` returns false and does
  nothing (V4 of #92 already allows "nothing").
- Submit: `validate_title`; busy disables only the submit button (React); Escape, the backdrop
  and Cancel still close (the late result is dropped through the token). Errors show the
  backend's message (React shows `[object Object]`: departure, recorded).
- Re-seeded on every open (a fresh form view per open).
- `ask_new(host, backend, tag_options, cx)` / `ask_edit(host, backend, task, cx)` →
  `Future<Output = bool>` (saved); the board reloads on true.

### D5. Wiring

- `BoardView` gets a dialog host (`FocusShell::new` sets it, as for the rail).
- "+ New" opens the form in new mode with `available_tags(tasks)`; `UiStub::NewTask` goes
  (its two pinning tests change).
- Inspector "Edit" opens edit mode with the task's title, priority, description.

### D6. Screenshots, docs

`--board-demo inspector` (a selected task with deps and activity) and `--dialog-demo
task-new|task-edit`, dark + light, inspected. `gpui/dialogs.md` (fix its stale snippet; add
the task form); FRICTION notes.

## Tests

Model: the 9 tagEntry cases; `validate_title`; `short_time`; inspector action rules; dep
marker; status line. Backend: each mock method's success, refusal wording, events, log
entries, `fail_next`; contract. Headless GPUI: the inspector's states (collapsed, empty,
full), sections shown/hidden by data, button visibility by status/actor/blocked, claim/done/
unclaim/delete (two-click, reset on change, failure inline), detail refetch on revision and
on selection, collapse preference persistence; the form: copy per mode, validation, trimming,
Enter does nothing, tags suggestions (filter, arrows, apply, Escape closes list first), submit
→ action + reload, failure inline, busy, cancel; "+ New" and "Edit" end to end.

## Risks

- `InputState` multi-line and key handling for the tag list (Escape/Enter capture) may need
  a prototype (`/prototype`) to confirm the dialog's key context doesn't eat them first.
- The board is uncached in the shell: an uncached inspector would re-render on every board
  update (perf); hence a cached entity with prop comparison.

## Sequence

1. Model types and helpers (+ the 9 tag cases).
2. Backend: six methods, mock activity log + fixtures, real `not_yet`, contract.
3. Inspector panel (read-only: states, sections, collapse + preference, detail refetch).
4. Inspector actions (claim/done/unclaim/delete).
5. Task form (new + edit, tag suggestions) and wiring ("+ New", "Edit"); stub removed.
6. Demos, screenshots, docs.

## Revisions after the refine pass (binding; these replace D1–D6 where they conflict)

Cycle 1: an adversarial read-only review against the source (2 blockers, 13 should-fix, 9
nits) and a key-handling prototype (`research/prototype-keys.md`, branch
`prototype/task-form-keys`, 10 headless tests).

- **V1. Dependency edges in the mock (blocker B1).** `ProjectFixture` gets an explicit edge
  list `deps: Vec<(i64 task, i64 depends_on)>`; `blocked_by` (unfinished deps only) and
  `blocks` (all dependents) are derived from it on load and on every `tasks_changed`, as the
  SQLite backend derives them. `validate_tasks` checks edges name existing tasks (and the
  derived lists, not hand-written ones). `deps_tree` (transitive, depth ≤ 10, ordered depth
  then id, root excluded), `task_done`'s `unblocked`, and delete's refusal are computed from
  the edges. Fixture files keep their `blocked_by` lists as the source when `deps` is absent
  (loaded into edges) so existing pins hold.
- **V2. The inspector owns its error (blocker B2).** `InspectorView.err`: cleared when an
  action starts, on a selection change and on each revision; set by an action failure or a
  `task_get` failure (shown as the empty-state text when no detail has loaded, as React).
  Actions run in the inspector (backend call → on Ok ask the board to reload → on Err set
  `err`); they never touch the board header's error. Test: a failure shows in the panel, not
  in `BOARD_ERROR`, and survives the next `TasksChanged` until the next revision clears it
  (React's effect clears it on revision too).
- **V3. Revision is explicit (S1).** `BoardView.revision: u64`, bumped on every applied
  snapshot (identical or not); inspector props are pushed before `sync`'s early return.
- **V4. The panel renders from `detail` only (S2).** Header, status, tags, branch,
  description, deps and activity all come from the loaded `TaskDetail`; until the first load
  for the selection, the previous detail stays (React); none loaded → empty state.
- **V5. Stale reads are dropped (S3, S10).** A `task_get` is tagged with (project, id) when
  issued and dropped if either changed; deselect / project switch drops the in-flight read.
  The mock's `task_get` goes through a read helper with `fail_next`/`delay` knobs
  (`ActionKind::TaskGet`, logged like the diff reads' holds) so latest-wins, keep-previous and
  read-failure are testable.
- **V6. Mock semantics (S4, S5).** All refusals are `BackendError::Invalid` with the SQLite
  wording; NotFound reads `task #{id} not found` for the new calls. done: already-done →
  `Ok{unblocked: []}` for anyone; otherwise assignee check; status done, `assigned_to` kept;
  `forget_dispatch`. unclaim: `forget_dispatch`, open + unassigned, refused when not the
  actor's. delete: refused with `task {id} is depended on by [a, b]` when it has dependents;
  drops its reservation and its edges. update: `nothing to update` on an empty patch; log
  detail = the given field names `, `-joined. new: a per-project id high-water mark (never
  reused); on a project with no task store, a store is created. Activity log: `created`
  (detail title, worktree = writer `keitora`), `claimed`/`unclaimed` (detail empty, worktree =
  actor), `status_changed` (detail `done`), `updated`, `assigned` (dispatch, detail `to @wt`),
  `released` (release); claim, dispatch, release and the mock agent's tick claim log too.
- **V7. Collapse lives in the board (S6).** `BoardView` owns `collapsed` and the saved
  preference (state key `inspectorCollapsed`, documented in `state_file.rs`'s header); the
  board sets the cached wrapper's width (312 / 36); the toggle emits an event the board
  handles. The 200 ms width transition is not ported (departure; reduced motion parity is
  moot).
- **V8. Form controls (S7, prototype).** Description: `Textarea` (Enter = newline).
  Priority: gpui-component `Select` (low/normal/high/urgent, default normal; works in the
  dialog, its Escape closes only the popup) — the chips departure is dropped. Tags (new only):
  a single-line `Input` plus our own suggestion list, keys taken with `capture_action` on a
  wrapper for `Enter`/`Escape`/`MoveUp`/`MoveDown` while the list shows (stop propagation),
  passing through when hidden; React's rules: opens on focus/click/edit, highlight 0 when the
  token is non-empty else none, wrap, Down from none → first, Up → last, Enter applies the
  highlighted, a click applies and keeps focus and the list open; Escape closes the list
  first. Enter never submits anywhere (`on_ok` is a no-op), as React has no `<form>`.
- **V9. Form busy and copy (nits).** Submit is not disabled when the title is empty (React
  shows `Title is required.`); busy disables only the submit button and does not set
  `Frame.busy` (Escape/backdrop/Cancel still close; the write still lands and `TasksChanged`
  reloads the board). Title and description are trimmed. Errors show the backend's message.
- **V10. Contract (S9).** `task_get` joins `every_read_resolves` (Ok(None) or Unavailable on
  the standard world). The writes run in their own test that asserts each resolves and that
  the result is Ok, Unavailable, or (the world has no tasks) NotFound — never a hang.
- **V11. Fixtures (S11).** Logs, a branch, a description and a done dependency are added to
  tasks without changing lane membership (#21's chain goes through the done #9: #21 → #18,
  #18 → #9; #18 stays open, unblocked). Board, interaction and perf pins are rerun in slice 2.
- **V12. Width and screenshots (S12).** The panel is always present in board view (React);
  with show done on at 1280 px the rows narrow to ~100–150 px, as in React. Board screenshots
  and drop-geometry tests are refreshed in the inspector slice. A card dropped over the panel
  is a no-op (tested).
- **V13. Delete (S13).** `BoardView::deselect`; delete failure resets the confirm and keeps
  the selection; success deselects.
- **V14. Focus.** The inspector has no focus handle; clicking its buttons leaves the board's
  focus, so `d` still works (tested).
- **V15. Type names.** `TaskUpdatePatch` (not `TaskUpdate`, which `keitora_tasks` has);
  `DepNode.status: TaskStatus`; `TaskUpdatePatch.priority: Option<Priority>`,
  `status: Option<TaskStatus>`.
- **V16. Every slice stands alone.** The inspector's Edit button lands with the form (slice 5).

### Cycle 2 (feasibility of V1–V16; binding)

- **V17 (V1).** Edges come from `deps` when a fixture has it (its `blocked_by`/`blocks` are
  then ignored); otherwise from `blocked_by` only (never `blocks`). The `large` scenario
  builds its edges in code. `validate_tasks` checks edges name existing tasks and rejects
  self-edges and cycles; the old "blocked by finished" and mirror checks go (the lists are
  derived). The `scenario.rs` test that cleared `blocks` is rewritten to corrupt an edge.
  `recovering.json` gets the same `deps` as `normal.json`.
- **V18 (V5).** `task_get` gets its own hold/fail knobs (parallel to the diff reads, not
  reusing `DiffRead`): the value is computed at call time and delivered on release. Reads are
  not written to the action log.
- **V19 (V6).** Activity timestamps come from the mock clock (`format_utc(now_ms)`). The tick
  agent's claim logs with the task's assignee as the worktree.
- **V20 (V8).** Description is `TextareaState`/`Textarea`; priority is a `Select` over a
  `SearchableVec` of the four wire names (default index 1, `normal`), read with
  `selected_value()`. The frame's default `on_ok` (returns false) already makes Enter a no-op.
- **V21 (V3).** `revision` is bumped wherever a snapshot is applied (`reload` and
  `apply_snapshot_now`), before `sync`; the inspector is a cached child appended after the
  lanes, not recorded by `record_columns`.

## Sequence (replaces the one above)

1. Model types and helpers (+ the 9 tagEntry cases, short_time, action rules, validation).
2. Backend: edge-list mock (V1), six methods + activity log + read knobs (V5/V6), fixtures
   (V11), real `not_yet`, contract (V10); board/interaction pins rerun.
3. Inspector panel, read-only (V2–V5, V7, V12, V14): states, sections, collapse + preference,
   detail refetch; board screenshots refreshed.
4. Inspector actions: claim / done / unclaim / delete (V13), errors in the panel.
5. Task form (V8, V9) new + edit, tag suggestions; "+ New" and "Edit" wired; the stub goes.
6. Demos, screenshots (dark + light), `gpui/dialogs.md`, FRICTION.
