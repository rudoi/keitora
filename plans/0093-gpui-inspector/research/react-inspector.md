# React inspector and task form: what the GPUI port has to match

Sources: `src/components/Inspector.tsx`, `src/components/TaskFormDialog.tsx`,
`src/components/TagInput.tsx`, `src/components/tagEntry.ts`, `src/lib/tasks.ts`,
`src/lib/taskStyles.ts`, `src/lib/layers.ts`, `src/App.tsx`, `src/components/Board.tsx`,
`src-tauri/src/tasks.rs`, `crates/keitora-tasks/src/{backend,sqlite_backend,model}.rs`.

Tailwind spacing: 1 unit = 4px (`px-3.5` = 14px, `py-1.5` = 6px, `gap-2.5` = 10px).
Tokens (dark default, `src/index.css`): bg-1 `#0f1413`, bg-3 `#1c2522`, line
`rgba(230,250,245,.07)`, tx-1 `#e9efed`, tx-2 `#9bb0aa`, tx-3 `#637872`, accent `#f0c665`,
accent-text `#f0c665`, on-accent `#151205`, idle `#46d18a`, offline `#76867f`, urgent
`#ff5d5d`, high `#f5a623`, normal `#56b6e0`, low `#6b7585`; radius-chip 8px, radius-card
11px. Light and the other themes redefine the same tokens.

---

## 1. Inspector (`src/components/Inspector.tsx`)

### Mount and props (App.tsx ~1514-1545)

Only mounted while `view === "board"`, as a sibling to the right of the board column
(`<div class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg-0"><Board/></div><Inspector/>`).

| prop | source |
|---|---|
| `taskId` | App `selectedTaskId` (set by Board `onSelect` on card click) |
| `revision` | App `taskRev`, incremented by an effect every time `useTasks().tasks` changes |
| `actor` | App `selected` (the rail-focused worktree name), may be `null` |
| `reload` | `useTasks().reload` (refetches `board_snapshot`) |
| `onClose` | `() => setSelectedTaskId(null)` |
| `collapsed` / `onToggleCollapsed` | see collapse rules below |

Collapse rules (App.tsx 194-210, 1536-1544):
- Saved preference: `useLocalStorageState("keitora:inspectorCollapsed", false)`.
- Effective state: when `selectedTaskId` becomes non-null, it is forced to expanded (the
  preference is not touched). When it becomes null, it reverts to the saved preference.
- Manual toggle: `next = !effective`; sets both the effective state and the preference.

### Data loading

- Effect on `[taskId, revision]`: if `taskId === null`, clear `detail` and `err`. Else clear
  `err`, call `getTask(taskId)` and set `detail` (and clear `err`) unless the request was
  superseded (a cancelled flag drops late answers). On rejection: `err = errorMessage(e)`.
- `detail` is NOT cleared when switching tasks, so the previous task stays on screen until
  the new one loads. `getTask` returning `null` (task gone) sets `detail = null`, which
  shows the empty state.
- Effect on `[taskId]`: `confirmDelete = false` (a primed delete never carries to another task).
- No loading indicator anywhere.

### States, in render order

1. **Collapsed** (wins whatever the selection): `<aside id="inspector-panel">`, width 36px
   (`w-9`), flex column, items centered, `border-l border-line bg-bg-1`, width transition
   200ms ease-out. Content: the collapse toggle as a full-width 44px-high (`h-11`) button
   (tx-3, hover tx-1), then the label **`Inspector`**: `mt-1` (4px), 10px, uppercase,
   `tracking-wider` (0.05em), tx-3, `select-none`, `writing-mode: vertical-rl`.
2. **Empty / error** (`taskId === null || detail === null`): aside 312px wide,
   `border-l border-line bg-bg-1`, overflow hidden. Inner fixed 312px column:
   - Header row: `border-b border-line px-3.5 py-3`, containing only the collapse toggle.
   - Body: centered (`m-auto`), `px-6` (24px), text-center, 12px, tx-3, text
     **`Select a task to inspect`**, or the `err` string instead when one is set (a failed
     first load shows the error here).
3. **Full** (task loaded): aside 312px, same chrome; the inner pane is a fixed 312px so
   text doesn't reflow while the width animates. Three parts: header, scroll body, footer.

### Header (full state)

`flex items-center gap-2.5 border-b border-line px-3.5 py-3`:
- Collapse toggle (default style: 20x20, `-ml-1` = -4px, tx-3, hover tx-1, color transition).
- `#{task.id}`: font-mono, 12px, tx-3.
- Priority pill, `ml-auto`: rounded-full, `px-2.5 py-0.5` (10px/2px), 10px, CSS
  `capitalize` (so it reads `Urgent`, `High`, `Normal`, `Low`), colors from `PRIORITY_PILL`:
  background = priority color at 15% alpha, text = priority color (urgent/high/normal/low tokens).

Collapse toggle (`CollapseToggle`): button, `aria-label` **`Expand inspector`** when
collapsed / **`Collapse inspector`** when expanded, `aria-expanded={!collapsed}`,
`aria-controls="inspector-panel"`. Icon (lucide, 16px): `ChevronLeft` when collapsed,
`ChevronRight` when expanded.

### Body (`min-h-0 flex-1 overflow-y-auto p-3.5`)

1. Title `<h2>`: 15px, semibold, `leading-snug` (1.375), tx-1, `mb-3` (12px). Wraps.
2. `Field` component used for every labelled section: wrapper `mb-3`; label 10.5px,
   uppercase, `tracking-wide` (0.025em), tx-3, `mb-1.5` (6px); value container 12.5px tx-1.
3. **Status** (always): an 8px round dot (`STATUS_DOT`: open `tx-3`, active `accent`,
   backlog `offline`, done `idle`, cancelled `offline`), gap 6px, then the text
   `{status} · @{assigned_to}` or `{status} · unassigned` (status raw lowercase; the
   separator is ` · `, U+00B7).
4. **Tags** (only if `task.tags.length > 0`): wrapped chips, gap 6px; each chip rounded-full,
   `border border-line bg-bg-3 px-2 py-px` (8px/1px), 10px, tx-2. Read-only.
5. **Dependencies** (only if `detail.deps.length > 0`): one row per `DepNode` (transitive tree,
   already ordered depth then id; depth is NOT shown/indented). Row: `flex items-center gap-2
   py-1`, 12px, tx-2:
   - marker `✓` if `d.status === "done"`, else `•`; colored idle if done, urgent if `d.id` is in
     `task.blocked_by`, else tx-3;
   - `#{d.id}` mono tx-3;
   - `d.title` truncated (single line, ellipsis);
   - `({d.status})` right-aligned (`ml-auto`), tx-3.
   Rows are not clickable.
6. **Branch** (only if `task.branch`): mono 12px tx-2.
7. **Description** (only if non-empty): `whitespace-pre-wrap`, 12px, `leading-relaxed`
   (1.625), tx-2.
8. **Activity** (only if `detail.logs.length > 0`; not a `Field`): `mt-1.5 border-t border-line
   pt-3`; heading **`Activity`** (10.5px uppercase tracking-wide tx-3, `mb-2`). Rows (backend
   order = newest first, max 50): `flex gap-2.5 py-1`, 11px, tx-2:
   - `shortTime(created_at)` mono tx-3, no shrink;
   - `action` in accent-text, no shrink (backend values: `created`, `claimed`, `unclaimed`,
     `status_changed`, `updated`, plus dep/dispatch actions);
   - `detail || "@" + worktree`, truncated.
9. Inline error (if `err`): `mt-3`, 11px, urgent.

Pr URL, created_by, created_at/updated_at and `blocks` are not shown. Nothing in the body is
editable inline.

### Footer actions (`flex flex-wrap gap-2 border-t border-line px-3.5 py-3`)

All buttons `flex-1 rounded-chip py-1.5 text-center text-[11.5px]` (8px radius, 6px vertical).
Primary style: `border-accent bg-accent font-semibold text-on-accent`. Secondary:
`border-line bg-bg-3 text-tx-1`. Rendered in this order:

| Button | Shown when | Style | Action |
|---|---|---|---|
| **`Claim`** | `status === "open" && blocked_by.length === 0 && actor !== null` | primary | `act(claimTask(id, actor))` |
| **`Done`** | `mine` = `status === "active" && assigned_to === actor` (and actor non-null) | primary | `act(doneTask(id, actor))` |
| **`Unclaim`** | same as Done | secondary | `act(unclaimTask(id, actor))` |
| **`Edit`** | always | secondary | opens `TaskFormDialog` in edit mode |
| **`Delete`** | `!confirmDelete` | secondary, text urgent | `confirmDelete = true` |
| **`Confirm delete?`** | `confirmDelete` | `border-urgent bg-urgent font-semibold text-white whitespace-nowrap` | `onDelete` |
| **`Cancel`** | `confirmDelete` | secondary, nowrap | `confirmDelete = false` |

- `act(fn)`: clear `err`; run `fn`; on success `reload()` (board refetch, which bumps
  `revision`, which refetches the inspector); on failure `err = errorMessage(e)`. No busy
  state; buttons never disable; no optimistic update.
- `onDelete`: clear `err`; `deleteTask(id)`; on success `confirmDelete = false`, `reload()`
  (not awaited), `onClose()` (clears selection, so the panel goes empty and the collapse state
  reverts to the preference). On failure (e.g. Conflict, dependents exist) `err =
  errorMessage(e)`, `confirmDelete = false`, selection kept so the error is visible.
- Edit dialog: `TaskFormDialog open={editOpen} mode="edit" initial={{title, priority,
  description}}`; `onSubmit` = `await updateTask(id, {title, priority, description})` then
  `await reload()`. All three fields are always sent, changed or not.

### Keyboard

The inspector has no key handling of its own (only native button Tab/Enter/Space). The
global keymap's `board.dispatch` (`d`, "Dispatch selected card") uses
`hasSelectedCard: selectedTaskId !== null` but targets the board card menu, not the inspector.

---

## 2. TaskFormDialog (`src/components/TaskFormDialog.tsx`)

Radix `Dialog`, kept mounted and reused. Props: `open`, `onOpenChange`, `mode: "new" | "edit"`,
`initial?: Partial<{title, priority, description, tags}>`, `tagOptions?: string[]` (default
`[]`), `onSubmit(values) => Promise<void>`.

### Opened from

- Board header **`New`** button (lucide `Plus` 13px + text `New`; `rounded-chip border
  border-accent/40 bg-accent-dim px-2.5 py-1 text-[11.5px] text-accent-text`, gap 6px), placed
  after the `show done` checkbox. `mode="new"`, `tagOptions = availableTags(tasks)` (sorted
  union of every tag on the project's board tasks). `onSubmit` = `await newTask(title,
  description, priority, tags)` then `await reload()`.
- Inspector **`Edit`** (above). No other call sites. No keyboard shortcut opens it.

### Copy (verbatim)

| | new | edit |
|---|---|---|
| Title | `New task` | `Edit task` |
| Description | `Create a task in the shared board.` | `Update this task. (Tags are set at creation.)` |
| Submit button | `Create` | `Save` |

Cancel button: `Cancel`. Field labels: `Title`, `Priority`, `Tags` + ` (comma-separated)`
(the parenthetical is `normal-case`, tx-3 at 70% opacity), `Description`.
Placeholders: Title `What needs doing?`; Tags `ui, backend`; Description
`Details, exit criteria…` (U+2026). Validation error: `Title is required.`

### Fields and defaults

Re-seeded from `initial` on every open transition (not on parent re-render): title `""`,
priority `"normal"`, description `""`, tags `initial.tags.join(", ")` (i.e. `""`), err cleared.

1. Title: text input, `autoFocus`.
2. Priority: native `<select>` with options `low`, `normal`, `high`, `urgent` (lowercase,
   that order).
3. Tags: new mode only. `TagInput` combobox (see 3). Edit mode cannot change tags (the
   store's `TaskUpdate` has no tags field).
4. Description: textarea, min-height 88px, vertically resizable.
5. Error line when `err`: 11px urgent.

### Submit

- `title.trim()` empty → `err = "Title is required."`, nothing sent. No other client checks.
- Else `busy = true`, clear err, `await onSubmit({title: title.trim(), priority,
  description: description.trim(), tags: parseTags(tags)})`; success → `onOpenChange(false)`;
  failure → `err = String(e)`; finally `busy = false`.
- Note: `String(e)` on a task-command rejection (a serialized `IpcError` object) renders
  `[object Object]`; the inspector uses `errorMessage(e)` instead. The port should probably
  use the message (decide explicitly).
- Busy: only the submit button is `disabled` (opacity 60%); its label does not change; Cancel,
  Escape and overlay click still close the dialog.

### Keys and dismissal

- No `<form>`, so Enter in Title does **not** submit. Enter in the textarea inserts a newline.
  Enter in Tags picks the highlighted suggestion (only when the list is shown and an option is
  highlighted).
- Escape closes the dialog (Radix), except when the Tags input has `data-suggest-open="true"`
  (suggestion list showing): then `onEscapeKeyDown` prevents the close and TagInput closes its
  list instead.
- Radix defaults: focus trapped in the dialog, click on the overlay closes, focus returns to
  the trigger on close. Cancel is a `Dialog.Close`.

### Layout

Overlay: fixed inset, black 55%, z `--z-modal` (1500). Content: fixed, centered (translate
-50%/-50%), z modal, width 460px, `max-w-[92vw]`, rounded-card (11px), `border border-line`,
bg-1, padding 20px (`p-5`), shadow `0 8px 30px rgba(0,0,0,.4)`.
- Title 15px semibold tx-1; description `mt-1` (4px) 11px tx-3.
- Fields block `mt-4` (16px), column gap 12px; each `label` is a column with gap 6px; label text
  10.5px uppercase tracking-wide tx-3.
- Input/select/textarea: full width, bg-3, `border border-line`, rounded-chip, `px-3 py-2`
  (12px/8px), 13px tx-1, no outline, focus border accent at 60%.
- Buttons row `mt-5` (20px), right-aligned, gap 8px; both `rounded-chip px-3.5 py-1.5`
  (14px/6px) 11.5px. Cancel = `border-line bg-bg-3 text-tx-1`; submit = `border-accent
  bg-accent font-semibold text-on-accent`.

---

## 3. Helpers

| Helper | File | Behaviour | Rust port |
|---|---|---|---|
| `errorMessage(e)` | `src/lib/tasks.ts` | if `e.message` is a string: `message`, + `" — " + remediation` (U+2014) if non-empty, + `" (retry in Ns)"` if `retry_after_secs` is a number; else `String(e)` | none. GPUI has `BackendError::message()` (`gpui/backend/src/backend.rs`), which strips the kind but has no remediation/retry. |
| `shortTime(ts)` | `src/lib/taskStyles.ts` | regex `^\d{4}-(\d{2}-\d{2}) (\d{2}:\d{2})` on SQLite `YYYY-MM-DD HH:MM:SS` → `MM-DD HH:MM`; no Date, no timezone conversion (shows UTC); non-matching input returned unchanged | none |
| `PRIORITY_PILL` | `taskStyles.ts` | priority → bg color/15 + text color | none (`priority_color` exists in `gpui/app/src/board/card.rs`) |
| `STATUS_DOT` | `taskStyles.ts` | open tx-3, active accent, backlog offline, done idle, cancelled offline | none |
| `parseTags(v)` | `src/components/tagEntry.ts` | split on `,`, trim, drop blanks | none |
| `currentToken(v)` | `tagEntry.ts` | trimmed text after the last comma | none |
| `tagSuggestions(tags, v)` | `tagEntry.ts` | `filterTags(tags, currentToken(v))` minus tags already entered before the last comma (case-insensitive); the token being typed doesn't count as entered; keeps `tags` order | none |
| `applyTag(v, tag)` | `tagEntry.ts` | `[...parseTags(before last comma), tag].join(", ") + ", "` | none |
| `availableTags(tasks)` | `src/components/board/tagFilter.ts` | sorted (case-insensitive, case-sensitive tiebreak) deduped union | ported: `gpui/model/src/tag_filter.rs::available_tags` |
| `filterTags(tags, q)` | `tagFilter.ts` | blank/whitespace q → all; else case-insensitive substring, order kept | ported: `tag_filter.rs::filter_tags` |
| Task/TaskWithDeps/Priority/TaskStatus/ClaimResult types | `src/lib/tasks.ts` | | ported: `gpui/model/src/tasks.rs` (`Task`, `TaskWithDeps`, `TaskStatus`, `Priority` with `as_str`/`rank`, `ClaimResult`, `ClaimOutcome`) |
| `DepNode`, `LogEntry`, `TaskDetail`, `TaskUpdatePatch`, `DoneResult`, `IpcError` | `src/lib/tasks.ts` | | not ported |

`TagInput` (`src/components/TagInput.tsx`) behaviour for the Tags field:
- List opens on focus, click and every edit; closes on blur (and Escape while shown).
  Shown only when open and suggestions are non-empty.
- Editing sets highlight to 0 if the current token is non-empty, else -1 (none).
- ArrowDown/ArrowUp (only when there are suggestions): open, move highlight with wrap; from
  none, Down → first, Up → last.
- Enter with a highlighted option → `applyTag`. Mouse: hover highlights, click picks (mousedown
  is prevented so focus stays in the input and the list stays open for the next tag).
- List: absolute below the input, `mt-1`, max-height 180px scroll, rounded-card, border line,
  bg-2, padding 4px, shadow `0 8px 24px rgba(0,0,0,.45)`; options rounded-chip `px-2 py-1.5`
  11.5px truncated; highlighted = bg-3 tx-1, others tx-2. `aria-label="Project tags"`.

---

## 4. Tests to port

No tests exist for `Inspector`, `TaskFormDialog`, `TagInput`, `taskStyles` (`shortTime`, maps)
or `errorMessage`.

`src/components/tagEntry.test.ts` (fixture `TAGS = ["backend", "Bug", "docs", "ui"]`):
- `parseTags` / "splits on commas, trims and drops blanks": `" ui ,backend,, "` → `["ui","backend"]`; `""` → `[]`.
- `currentToken` / "is the trimmed text after the last comma": `"ui, ba"`→`"ba"`, `"ui, "`→`""`, `"do"`→`"do"`, `""`→`""`.
- `tagSuggestions` / "lists every project tag for an empty field": `""` → TAGS.
- "narrows by the tag being typed, case-insensitively": `"B"` → `["backend","Bug"]`; `"ui, do"` → `["docs"]`.
- "hides tags already entered, whatever their case": `"UI, bug, "` → `["backend","docs"]`.
- "still offers the tag being typed even when it matches exactly": `"docs"` → `["docs"]`.
- "is empty when nothing matches": `"zzz"` → `[]`.
- `applyTag` / "replaces the tag being typed and leaves room for the next": `("ui, ba","backend")`→`"ui, backend, "`; `("","docs")`→`"docs, "`; `("ui,","docs")`→`"ui, docs, "`.
- "normalizes earlier entries": `(" ui ,, bug,d","docs")` → `"ui, bug, docs, "`.

`src/components/board/tagFilter.test.ts` `availableTags` / `filterTags` cases are already
ported (`gpui/model/src/tag_filter.rs` tests `available_tags_*`, `filter_tags_*`).

Worth adding in the port since React has none: `short_time` (match and passthrough),
`error_message` (remediation, retry, both, plain), button-visibility rules (claim/done/unclaim
by status/blocked/actor), dep marker color rule, delete two-click reset on task change,
form validation and trimming, re-seed on open.

---

## 5. IPC surface

Frontend wrappers in `src/lib/tasks.ts` (via `getTransport().invoke`). Handlers in
`src-tauri/src/tasks.rs`; each opens the active project's backend per call
(`open_backend()` → `keitora_tasks::resolve_active` + `open_backend`; a failure there is
`IpcError{kind:"internal"}`). Backend errors map via `to_ipc_error`: `kind` ∈ `not_found`,
`conflict`, `config`, `unauthorized`, `unavailable`, `rate_limited`, `timeout`, `transient`,
`permanent`, `serde`; `message` = the error's Display; `remediation` only for unauthorized;
`retry_after_secs` from `retry_after()`. Rejections are the serialized
`IpcError {kind, message, remediation, retry_after_secs}` object.

| TS fn | command, args | result | Rust handler | semantics (SQLite backend, `crates/keitora-tasks/src/sqlite_backend.rs`) |
|---|---|---|---|---|
| `getActor()` | `task_actor` | `string` | `task_actor` | `keitora_tasks::current_worktree()`: git toplevel dir name of the app's cwd, else `"unknown"`. (The inspector does not use it; App passes the rail selection as actor.) |
| `getTask(id)` | `task_get {id}` | `TaskDetail \| null` | `task_get` | `get(id)`; `None` → `null`. Else `deps_tree(id)` (recursive over `task_deps`, depth 1..10, ordered depth, id; root excluded) and `logs(id, 50)` (`ORDER BY created_at DESC LIMIT 50`). Returns `{task: TaskWithDeps (flat), deps: [{id, depth, title, status}], logs: [{created_at, worktree, action, detail}]}`. |
| `claimTask(id, actor)` | `task_claim {id, actor}` | `{outcome: "claimed"\|"already_yours"\|"unverified", task}` | `task_claim` | CAS: set `assigned_to=actor, status='active'` if unassigned or already actor's and no unfinished deps. Errors (Conflict): `task #{id} is already assigned to @{owner}`, `task #{id} is blocked by: #a, #b`, `task #{id} is already {done\|cancelled}`, `could not claim task #{id}`; NotFound `task #{id} not found`. Logs `claimed`. Re-claim by same actor → `already_yours`. |
| `doneTask(id, actor)` | `task_done {id, actor}` | `{task, unblocked: number[]}` | `task_done` | set `status='done'` where assigned to actor. Already done → Ok with `unblocked: []`. Else Conflict `task #{id} is not assigned to @{actor} (assigned to @{owner\|nobody})`. Logs `status_changed` / `done`. `unblocked` = open dependents whose other deps are all done. |
| `unclaimTask(id, actor)` | `task_unclaim {id, actor}` | `void` | `task_unclaim` | set unassigned + `open` where assigned to actor; else Conflict `task #{id} is not assigned to @{actor}` (or `could not unclaim task #{id}`). Logs `unclaimed`. (Trait doc says already-unassigned is Ok; the SQLite impl returns the Conflict since `assigned_to != actor`.) |
| `updateTask(id, patch)` | `task_update {id, patch: {title?, description?, priority?, status?, branch?, pr_url?}}` | `void` | `task_update` | actor = `current_worktree()` (not the UI actor). Empty patch → Conflict `nothing to update`; missing → NotFound. Writes the given fields; logs `updated` with detail = changed field names joined `", "` (from the inspector always `title, description, priority`). Priority constrained by SQL `CHECK(priority IN ('low','normal','high','urgent'))`. |
| `deleteTask(id)` | `task_delete {id}` | `void` | `task_delete` | one transaction: NotFound if absent; Conflict `task {id} is depended on by [a, b]` (Rust `{:?}` of the ids, no `#`) if other tasks depend on it; else deletes its `dispatch_log` rows and the task (deps/logs cascade). No audit record. GitHub backend tombstones instead. |
| `newTask(title, description, priority, tags)` | `task_new {title, description, priority, tags}` | `Task` | `task_new` | `create(current_worktree(), ...)`: INSERT (no title validation server-side; priority CHECK as above; tags stored as JSON); `created_by` = app's `current_worktree()`; logs `created` with detail = title. Returns the new task. |
| `loadBoard()` | `board_snapshot {filter: null}` | `{project, tasks, reservations}` | `board_snapshot` | what `reload()` calls. |

Events: `tasks://changed` (payload: a revision marker), emitted by the task-DB fs watcher in
`src-tauri/src/host.rs` (~2159-2231) when the DB or WAL changes (from the app, the CLI or
another worktree). `useTasks` reloads on it (plus a revision-gated poll, 30s sqlite / 5 min
github), which changes `tasks`, bumps `taskRev`, and refetches the open inspector. The
inspector and dialog never listen to events directly.

### GPUI backend status (`gpui/backend/src/backend.rs`)

Present: `board_snapshot`, `tasks_revision`, `task_claim` (mock implemented; real backend
returns `not_yet(BOARD)`), `task_release`, `ui_stub(UiStub::NewTask)` (the board's `New`
currently calls this stub in `gpui/app/src/board/mod.rs::new_task`). Board has
`select(id)`. Missing for parity: `task_get` (+ `TaskDetail`/`DepNode`/`LogEntry` model types),
`task_done`, `task_unclaim`, `task_update` (+ patch type), `task_delete`, `task_new`.
`BackendError` has no remediation / retry fields.
