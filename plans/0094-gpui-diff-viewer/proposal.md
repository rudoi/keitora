# 0094 — GPUI port: the diff viewer

## Goal

Give the GPUI app (`gpui/app`) the React app's full-window diff view for one worktree
(`src/components/DiffView.tsx`), at parity, against `MockBackend`:
- a nested, sorted changed-file tree with compact folders (a port of `src/lib/diffRows.ts` and
  its tests)
- virtualised diff rows, inline and side by side
- tree-sitter highlight spans, in exactly the shape `src-tauri/src/diff/highlight.rs` produces
- a configurable diff base (the header's picker)

The view reaches the diff engine only through the `Backend` seam (ADR 0001), shaped so the later
real-backend slice (#117) is a thin adapter over `src-tauri/src/diff`'s functions. The diff view's
render cost gets its own perf-harness suite, seeded in this branch.

## What React does (the parity target)

`App.tsx` keeps `diffTarget` (a bare worktree name in the **active** project). The lane's diff button
(`rail/Lane.tsx:287-293`) opens it, switching project first when the lane's group isn't active
(`openLaneDiff`, `App.tsx:1175-1183`). The view is an opaque overlay, `absolute inset-0` over `.body`:
it covers the rail and the stage, and the TopBar stays (`App.tsx:1607-1615`). It closes on Esc, on its ×
button, and whenever the active project changes (`App.tsx:399-404`). It is keyed on the worktree, so a
new target starts fresh.

`DiffView.tsx`:

| Part | Behaviour |
|---|---|
| Header (`bg-2`, bottom border, `px-3 py-2`) | worktree name (semibold, 14 px), the base picker `vs {label} ▾` (`tx3`, `urgent` on a base error), totals `N files · +A −D` (add/del edge colours, mono), then on the right an **Inline / Side-by-side** segmented toggle, a **Hide whitespace** checkbox, and a 28 px × close button (title "Close (Esc)"). |
| Activity bar | a 2 px strip under the header showing an indeterminate accent bar while the summary or a file diff is loading. |
| Base error | a strip "Diff base unavailable: {error}. Pick another base above." in `urgent` text. |
| Tree panel (288 px, right border) | a header "CHANGED FILES" (11 px uppercase `tx3`) with `scanning…` while the full scan runs behind the committed list, the file count, and collapse-all / expand-all buttons when the first top-level row is a folder; then the rows: `error` / "Loading changes…" / "No changes vs {label}." states. |
| Folder row | indented `6 + 12·depth` px, a chevron (right when collapsed), `name/` (mono 11 px `tx2`), then file count `tx3`, `+A` / `−D` (only when > 0). Title `{path}/ — N file(s)`. Click toggles. |
| File row | indented one chevron (15 px) further, a 16 px status badge (A idle, M busy, D urgent, R waiting, U accent-2; dark text), the name (mono 12.5 px; `accent_text` when selected), for renames the struck-through old label then `→`, then `+A` / `−D`. Selected: `accent_dim` background. Title `old → new` or the path. |
| Diff pane header | the selected path (`old → ` prefix for renames) and `+A −D`; `—` with nothing selected. |
| Truncated banner | "Large file — diff truncated for performance." (11 px `busy`), outside the scroll area. |
| Body states | "Select a file to view its diff." · the error · "Loading diff…" (only while there's no diff yet) · "Binary file — not shown." · "No textual changes." |
| Rows | virtualised (`@tanstack/react-virtual`, estimate 20 px, overscan 24, measured heights rounded to whole px). Mono 12.5 px, line-height 1.5. A hunk header row (`bg-2`, border top and bottom, 11.5 px `tx3`, the header or `@@`). **Inline:** old number, new number (48 px gutters, right-aligned `tx3`), then a sign column (`+`, `−`, space) and the highlighted text, wrapped (`whitespace-pre-wrap break-words`). **Side by side:** two halves, each with one gutter (old number left, new number right) and its text; a border between them; an empty side has no background. Add/del lines take `dln-*` (background, text colour and a 2 px inset left edge) and their gutters `dgut-*`. |
| Data flow | on open: start the worktree's watcher; read the **committed** rows (fast, no working-tree scan) and the **full summary** (liveness: `useLiveResource` on `worktrees://changed`, polled every 2 s but re-read only when `worktree_diff_revision` changes); read the resolved base. The committed list shows until the full summary arrives, after which the full summary stays authoritative. On close: stop the watcher. |
| Selection | the first file in tree order when none (or a vanished one) is selected, with its ancestors expanded; stale collapse keys are pruned. The file diff is re-read when the selection, the row's shape (`status:added:deleted`, old path, untracked), whitespace or the base changes; older responses are dropped. |
| Base picker | a menu: Project default (`null`), Auto (origin/main → main), Upstream (@{upstream}), Compare to a ref's tip…, Fork point of…; the last two open a text step (placeholder, Back, Apply; Enter applies, Esc goes back). Applying writes `set_worktree_diff_base`, then re-reads the base, the summary and the committed rows, and forces the open diff to reload. A `project://changed` event (for example Settings changing the project default) does the same. |
| Persistence | `keitora:diffSbs` (default **true**) and `keitora:diffHideWs` (default **true**) in localStorage. |

## Scope

**In:**
- Model (`keitora-ui-model`): the diff wire types, the tree port (`diff_tree.rs`), the row and span
  port (`diff_rows.rs`), all with the TS tests ported.
- Backend seam (`keitora-ui-backend`): the diff methods and an event on `Backend`; a `MockBackend`
  diff world with real tree-sitter spans from a fixture; tests.
- The app (`gpui/app`): a `DiffView` overlay opened from the rail's diff button; tree, header,
  base picker, virtualised rows; the two toggles persisted; Esc and close; closing on a project
  change; headless GPUI tests; screenshots in both themes.
- A `diff` perf suite (`--diff-perf`) and its seeded baseline.
- A contract check that the mock fixture's spans are exactly what `src-tauri`'s highlighter
  produces, so the GPUI types and the engine can't drift apart.
- `parity.md`, FRICTION notes, a GLOSSARY entry for **Diff base**.

**Out:**
- `RealBackend`'s diff methods and moving `src-tauri/src/diff` into a core crate (#117, after
  #101/#102).
- The Settings drawer's project-default diff base field (`SettingsDrawer.diffBase.test.ts`) — the
  settings task (#95).
- Text selection and copy inside the diff body: React has the browser's native selection; GPUI
  has none built in. Recorded as a gap for the accessibility/keymap tasks.
- Keyboard navigation of the tree (React has none beyond Tab focus): the keymap task.

## Decisions

| # | Decision |
|---|---|
| D1 | **Model.** `keitora_ui_model::diff`: `DiffStatus`, `DiffFileSummary`, `Span`, `DiffLineKind`, `DiffLine`, `DiffHunk`, `FileDiff`, `DiffBase`, `Compare`, `DiffBaseInfo` (+ `label()`), `base_label`, `FileDiffQuery`, `TOKEN_CLASSES`. They (de)serialize exactly like the Tauri JSON (camelCase, optional fields skipped, `DiffBase` tagged on `kind`), so #117 hands `src-tauri` values over through serde or a field-for-field copy. `diff_tree`: `build_file_tree`, `flatten_tree`, `tree_files`, `tree_dir_keys`, `tree_ancestor_keys`, `compare_names` (natural, case-insensitive), `rename_label`, `basename`, and `TreeState` (selection plus collapse with the effect rules as `reconcile`, `toggle`, `collapse_all`, `expand_all`). Nodes refer to files by summary index, so nothing is cloned per refresh. `diff_rows`: `inline_rows`, `side_by_side_rows` (rows refer to `(hunk, line)` indices), `split_by_spans` (byte ranges plus an optional class id, slicing by code points; an out-of-range class is plain). |
| D2 | **Backend methods** (each takes the project's **resolved name** and the worktree, like the session calls; the real adapter resolves the project's worktree path itself, never assuming the active one): `diff_summary(p, w, ignore_ws) -> Vec<DiffFileSummary>`, `diff_committed(p, w, ignore_ws)`, `file_diff(p, w, FileDiffQuery) -> FileDiff`, `diff_revision(p, w) -> String`, `diff_base(p, w) -> DiffBaseInfo`, `set_diff_base(p, w, Option<DiffBase>)`, `diff_watch_start(p, w)`, `diff_watch_stop(p, w)`. Each maps to one Tauri command, so #117 is a 1:1 adapter. New event `Event::DiffBaseChanged { project }`: a project's diff-base setting changed (a per-worktree override or the project default; `project://changed` in Tauri); the open view re-reads its base and diffs. The summary's liveness reuses `Event::WorktreesChanged` (React's `worktrees://changed`) plus the revision poll. `UiStub::OpenDiff` goes: the diff view is a real surface now. |
| D3 | **Mock diff world** (`gpui/backend/src/mock_diff.rs`, state in `MockBackend`). Every worktree of every project gets a deterministic change set, seeded from `(project, worktree, base variant)`, built from a **fixture of real source files with their tree-sitter spans** (`gpui/backend/fixtures/diff_sources.json`: Rust, TypeScript, C++, C and an unhighlighted Markdown file, placeholder content). Change sets mix every status (A, M, D, R with same- and cross-folder renames, U), a binary file, nested and compactable folders, context runs, uneven del/add runs, multi-hunk files, a non-ASCII line and a long line. The committed list is the summary minus untracked and uncommitted rows. **Scale:** in the `large` scenario, `proj-01/main` has 400 files, one of them a 20 000-line diff that is **not** truncated (the virtualisation case), and one file reports `truncated`. **Base:** a per-worktree override map; `diff_base` resolves Auto → `origin/main` (merge-base), Ref → the name (tip), Upstream → `origin/{worktree}` (merge-base; `main` has no upstream and gets Tauri's error text), ForkPoint → the parent (merge-base). Refs are checked against a known list (`main`, `origin/main`, `develop`, `origin/develop`, and every worktree's branch); unknown ones get Tauri's exact error strings and an **empty** summary (Tauri short-circuits), and a base change re-seeds the change set so the switch is visible. `set_diff_base` records the action, stores the override, bumps the revision and emits `DiffBaseChanged`. Watch start/stop keep a refcount that tests read. Test hooks: `touch_diff(p, w)` (bump the revision and alter the set, then emit `WorktreesChanged`), `hold_diff_summary(bool)` (the full summary waits until released, so tests can see the committed-first state), and the existing `fail_next` for the new actions. The ticker never touches diffs, so the existing perf suites are unchanged. |
| D4 | **Spans are the engine's, checked both ways.** The fixture holds each file's lines with spans generated by `src-tauri`'s `diff::highlight::highlight`. A `src-tauri` test (`highlight::tests::gpui_mock_fixture_matches_the_engine`) re-highlights every fixture file and asserts the spans are identical (`KEITORA_BLESS_DIFF_FIXTURE=1` rewrites the file instead). A model test deserializes the same fixture into the GPUI types. The class order, code-point lengths and wire shape therefore can't drift between the engine and the GPUI app. |
| D5 | **The view** (`gpui/app/src/diff/`: `mod.rs` the `DiffView` entity and data flow, `tree.rs` the panel, `body.rs` rows, `picker.rs` the base picker). `DiffView::new(backend, project, worktree, prefs)` starts the watcher, issues the committed, summary and base reads, and subscribes to backend events. It holds `committed`, `summary`, `base`, `tree: DirNode`, `TreeState`, `file: Option<FileDiff>`, `file_error`, `loading` flags and the toggles. Reads follow the board's latest-wins pattern (storing the `Task` drops the old one), plus a key check on the file diff (`(FileDiffQuery, base_nonce)`), so a stale response can't land. A 2 s liveness loop re-reads the revision and, only if it moved, the summary; `WorktreesChanged` triggers the same check at once. `Drop`/close stops the watcher. The key context is `DiffView`; Esc closes (raw `on_key_down` on the root, as the rail and board do), and the picker's text input binds its own Escape (back to the menu) in `"DiffBasePicker > Input"`. |
| D6 | **Mounting.** `RailEvent::OpenDiff { project, worktree }` replaces the stub call in the rail's `PendingAction::Diff` (which already switches project first for an inactive group, as React does). `FocusShell` holds `diff: Option<Entity<DiffView>>` and draws it as an absolute, opaque overlay over the rail-and-stage row, below the TopBar, in Focus and Board alike. It closes on Esc, ×, and a change of active project (React), giving focus back to what had it. A new target replaces the view (fresh state, React's `key`). `--view rail` (the rail alone) has no shell: there the diff button does nothing beyond what it did (recorded). |
| D7 | **Virtualised rows: GPUI `list` with a `ListState`, rows wrapping.** React measures each row and wraps long lines; `list` measures items lazily (only visible + overdraw) and keeps a height sum-tree, which is the GPUI equivalent of a measuring virtualizer. `uniform_list` would force one row height, so no wrapping (a visible departure). The state is `reset` when the rows change (new diff, mode switch) and keeps the offset otherwise. Overdraw ≈ 24 rows (React's overscan). Each row is a cheap `RenderOnce` built from the model row: a `StyledText` with `TextRun`s from `split_by_spans` (token colours; comment italic is skipped because only JetBrains Mono Regular is bundled, a FRICTION item). Row text is wrapped by GPUI's line layout. gpui-component's `diff` module (0.11) was considered and rejected: it parses unified patch text rather than structured hunks with spans, carries its own look, folding and selection layer (~10k lines), and would make React parity a restyle of someone else's component. |
| D8 | **Tree rows: `uniform_list`.** Tree rows have one height (React's folder rows add a 2 px top margin; folded into a uniform 24 px row: a 1-2 px departure noted in parity). 400 files stay cheap either way, but a large repo's change set can be thousands. |
| D9 | **Theme.** A `DiffColors` set on the theme (dark and light, the React `--diff-*` values: add/del background, text, edge, gutter) and a `token_colors: [Hsla; 12]` per mode (the `.tok-*` values), indexed by class id. The badge colours reuse `idle`, `busy`, `urgent`, `waiting`, `accent2` with `bg0` text. |
| D10 | **Base picker.** A gpui-component `Popover` anchored on the `vs {label} ▾` trigger (the board tag filter's pattern: a `Selectable` trigger, controlled open state). The menu has the five React items; the two text steps use a gpui-component `Input` with React's placeholders (`origin/release-5.2`, `develop`), Back and Apply, Enter applying, Esc going back. Apply calls `set_diff_base`, then re-reads base, summary and committed, and bumps the base nonce. |
| D11 | **Persistence.** `diff_sbs` and `diff_hide_ws` (both default `true`) join the GPUI state file (`state_file.rs`), read and written only on a plain run (`Options::persists`), like the board's "show done". |
| D12 | **Activity bar** is drawn static (a 40 % accent bar while loading), with no slide animation, which keeps it free under reduced motion and off the frame clock. A small departure. |
| D13 | **CLI.** `--view diff [--diff-worktree NAME]` opens the shell with the diff view on the active project's worktree (default: its first). `--diff-demo inline|sbs|picker|error` (screenshot only) sets the mode, opens the picker or selects a broken base before the capture. `--diff-perf` runs the perf suite. |
| D14 | **Perf suite `diff`** (`gpui/app/src/diff_perf.rs`, `large` scenario, `proj-01/main`): `open.first_frame_ms` (open to the first frame showing the tree; startup unit, gated), `open.file_painted_ms` (open to the first file's rows painted; gated), `select.draw_p50_ms` (select another file → its rows drawn; gated), `scroll.draw_p50_ms` (scroll the 20 000-line diff a page at a time; gated), `toggle.draw_p50_ms` (inline ↔ side by side; gated), `redraw.whole_window_p50_ms` (gated), `memory.private_mib` (gated, budget 60), p95s as info. Checks: scenario `large`, the row count of the big file, the file count 400. Baseline seeded with `--update-baselines --only diff --runs 10` on this branch (the one baseline this task may add); every existing baseline untouched. |
| D15 | **Tests.** Model: every TS test in `diffRows.test.ts` (inline 1, sbs 4, tree 11, spans 4, classes 1) plus the `TreeState` rules, natural-order ties and the wire round trips. Backend: the mock's diff methods (determinism, statuses, committed ⊂ summary, base resolution and errors, overrides, revision and events, watch refcount, `hold_diff_summary`, `fail_next`), the fixture deserialising. App (headless, `MockBackend`): opening from the rail event shows the overlay; committed rows first, then the full list with `scanning…` cleared; first file auto-selected and its diff drawn; clicking a file switches; a stale file response is dropped; collapse/expand and collapse-all; the toggles re-row and persist; the base picker applies Ref/ForkPoint/Default and the label changes; a bad ref shows the error strip and an empty list; `touch_diff` refreshes through the revision; Esc and × close and stop the watcher; a project change closes the view; empty, binary, truncated and no-textual-changes states. |
| D16 | **Glossary.** Add **Diff base** (what a worktree's diff compares its working tree against: the per-worktree override, else the project default, else Auto). It is easily confused with the project's *base branch* (where new worktrees start), which is exactly the bar for an entry. |

## Architecture

```
keitora-ui-model
  diff.rs         wire types, TOKEN_CLASSES, base label, FileDiffQuery
  diff_tree.rs    file tree port + TreeState (selection/collapse rules)
  diff_rows.rs    inline / side-by-side rows, split_by_spans
keitora-ui-backend
  backend.rs      8 diff methods + Event::DiffBaseChanged; UiStub::OpenDiff removed
  mock_diff.rs    deterministic change sets from the span fixture; base resolution
  mock.rs         diff state, hooks, Backend impl
  fixtures/diff_sources.json   real tree-sitter spans (checked by a src-tauri test)
gpui/app
  diff/{mod,tree,body,picker}.rs   DiffView overlay
  rail.rs         RailEvent::OpenDiff
  focus/mod.rs    overlay mount, close rules
  theme.rs        DiffColors + token colours
  state_file.rs   diff_sbs, diff_hide_ws
  cli.rs, main.rs, screenshot.rs, diff_perf.rs
gpui/perf/src/suites.rs   the diff suite
src-tauri/src/diff/highlight.rs   the fixture check (test only)
```

## Dependencies

None blocking. Touches files other lanes may also touch (`focus/mod.rs`, `cli.rs`, `main.rs`,
`state_file.rs`, `theme.rs`, `suites.rs`); conflicts are resolved at the land-prep rebase.

## Risks

- **`list` cost with wrapped rows.** Measuring wrapped `StyledText` per row could be slower than a
  fixed-height list when scrolling fast. The perf suite measures scroll draws; if it misses the
  budget, rows switch to `uniform_list` with no wrap (and the parity file records it).
- **Popover + Input inside an overlay.** The board's tag filter shows the pattern works in a panel;
  an overlay drawn above the rail must keep popover paint priority right.
- **Mock fixture size.** A 20 000-line generated diff in the mock is built once per open, from
  repeated fixture lines; generation must stay well under the first-frame budget.
- **Other lanes.** `RailEvent`, the shell and the state file are shared surfaces; small, additive
  edits keep rebases cheap.

## Open questions (settled with the recommendation)

1. *Project in the backend calls, or the active project like Tauri?* The resolved project name
   (D2): the GPUI seam already takes it for sessions and drives, and it lets the view stay
   correct mid-switch. The view still closes on a project change, as React's does.
2. *`list` or `uniform_list` for the rows?* `list` with wrapping (D7), for parity; the risk above
   names the fallback.
3. *gpui-component's diff component?* No (D7).
4. *Move `highlight.rs` into a shared crate now?* No: extraction is #117's slice (P4). The fixture
   check (D4) gives the same guarantee without moving code.

## Revisions after the refine pass (binding; these replace D1–D16 where they conflict)

Two read-only reviews ran against the proposal and the code: a fact check (about 45 claims, 11
corrected) and an adversarial design review (12 findings). Every real finding is folded in below.
The cycle changed the seam (watch guard, registry key, `Arc` diffs) and the data-flow rules, so the
revisions were re-checked by hand against `useLiveResource.ts`, `watch.rs`, `rail.rs`/`store.rs`
(`ReadyAction` carries both the key and the resolved name) and `gpui-pre`'s `list.rs`; nothing
further changed.

- **V1. React's liveness, corrected** (`useLiveResource.ts:117-201`). `worktrees://changed`
  re-reads the summary **unconditionally**; only the 2 s tick is gated on the revision. A failed
  revision probe falls back to a blind re-read; the first tick always re-reads (no baseline yet);
  ticks never overlap (`tickBusy`); the revision is recorded only after a successful load. The
  Tauri diff watcher emits no event; liveness there is the poll. The GPUI view does exactly this:
  one tick in flight (a tick that finds one running is skipped, never replacing it),
  `WorktreesChanged` re-reads directly, and `last_revision: Option<String>` is set after a
  successful summary.
- **V2. Every read is tagged.** Summary and committed results carry the generation they were asked
  under, `(ignore_ws, base_nonce)`, and are dropped on a mismatch, so a result from before a base or
  whitespace change can't land. File diffs carry a monotonically increasing request id, as React's
  `reqId`; only the latest request's result (or error) is applied.
- **V3. React keeps the previous file's rows on screen** while the next file loads ("Loading
  diff…" only when there is no diff at all, `DiffView.tsx:250-275, 617`). Ported as is.
- **V4. The activity bar** shows only while `summaryLoading || fileLoading`, where `summaryLoading`
  is "neither the committed list nor the full summary yet, and no error" (`DiffView.tsx:177, 359`):
  not during the scan behind the committed list and not on background refreshes.
- **V5. Base picker details.** Trigger title "Change the diff base"; text-step prompts "Ref to diff
  against (tip)" and "Parent branch (fork point)"; an empty entry does nothing on Enter or Apply.
  React's Esc in the text step also bubbles to the view and **closes it** (no `stopPropagation`,
  `DiffView.tsx:834-836`), which is a React bug. In GPUI, Esc in the text step goes back to the
  menu, Esc on the open menu closes the menu, and only a further Esc closes the view (the root
  ignores Escape while the picker is open). React leaves a failed `set_worktree_diff_base`
  unhandled; GPUI shows an `Error` toast and keeps the old base. Both are recorded in `parity.md`
  as deliberate departures.
- **V6. Badge text is `bg0`** (light in the light theme), not "dark text".
- **V7. The seam is keyed on the registry key, and #117 is a thin adapter *plus* a refactor it
  owns.** Two registry entries can share a resolved name, so the diff calls take the **registry
  key** (like `open_worktree_folder`), and `RailEvent::OpenDiff { key, worktree }` carries it
  (`ReadyAction` has it). The Tauri engine resolves the active project in `worktree_dir`,
  `effective_base_spec` and `set_worktree_diff_base` (`host.rs:911`), and keys `DiffCache` and
  `DiffJobs` by the bare worktree name. #117 must make those take the worktree path and project
  config (`UserConfig::project_config_by_name`, or by key), key caches and jobs by
  `(project, worktree)` or the path, and move `set_worktree_diff_base` out of `host.rs`. After that,
  each seam method is one engine call. Recorded here for #117, not done now.
- **V8. Watching is a synchronous guard.** `diff_watch(key, wt) -> DiffWatch`, where `DiffWatch`
  releases on `Drop`. It replaces `diff_watch_start/stop`: an async stop created in `Drop` would
  never be polled, and an async start racing a stop leaks an owned watcher (`watch.rs:93-117`). The
  real `DiffWatchers::acquire/release` are already synchronous. The view holds the guard and starts
  the liveness loop after it. Tests: replacing view A with B, open and close in one frame, and
  window close each bring the mock's refcount back to 0.
- **V9. Diffs cross the seam as `Arc<FileDiff>`.** The mock caches each built change set (an
  `Arc<ChangeSet>` per key, worktree, base and whitespace setting) and returns `Arc` clones, so
  selecting or polling never copies a 20 000-line diff. #117 wraps the engine's value in `Arc::new`.
  `DiffBase` is the model's own copy of `keitora_tasks::DiffBase`, mapped field for field at #117,
  never through a serde round trip.
- **V10. Events.** `Event::DiffBaseChanged { key }`. Producers: the seam's `set_diff_base`, and (for
  #95 and #102) the settings save and the toml watcher. Tauri's `project://changed` is ambiguous (a
  unit payload, emitted by several writes), so the #102 bridge maps it to `DiffBaseChanged` for the
  active project as well as to its existing meaning. The view never closes on a backend event.
- **V11. Close rule.** The shell closes the overlay on `RailEvent::Focus` when the rail store's
  active project key no longer equals the view's key, never on a backend event. `RailEvent::Focus`
  is emitted before a pending action runs (`rail.rs:417-425`), so a diff opened after a switch is
  not closed by that switch; a test pins it.
- **V12. Overlay input.** The overlay sits in a `relative` wrapper around the rail-and-stage row
  and `.occlude()`s, so hovers, clicks and the wheel never reach the rail or stage beneath. The view
  takes focus, so typing never reaches the pane. Shell-level actions (lane chords, view switches)
  keep working underneath, as React's global keybindings do. Tests: typing doesn't reach the pane;
  a click over the rail area doesn't select a lane.
- **V13. Mock read hooks.** Mock reads compute under the lock and resolve at once, so races can't be
  tested. Added: `hold_diff_reads(DiffRead)` / `release_diff_reads(DiffRead)` (results computed at
  call time, delivered on release, in order) and `fail_next_diff_read(DiffRead)`, for
  `DiffRead::{Summary, Committed, File, Base, Revision}`. These replace `hold_diff_summary`.
  `set_diff_base` goes through `act`, so `fail_next` and `delay` apply.
- **V14. Mock realism.** Lines are reused exactly as stored in the fixture (text and spans
  together); a synthesised whitespace edit drops its spans. As in the engine, files whose new side
  is over 512 KiB, and truncated files, get **no spans**. The large set therefore has two long
  files: `src/generated/bindings.rs` (20 000 lines, over the cap, plain) and
  `src/generated/schema.rs` (8 000 lines, highlighted). The large set is built once per scenario and
  cached.
- **V15. A wire golden from the engine, as well as spans.** The span-only check misses the wire
  shape and the engine's attach rule (deleted lines take the old side's spans; context lines take
  the new side's, then the old side's; `mod.rs:485-496`). The attach loop in `apply_highlight`
  becomes a pure `attach_spans(diff, new_side, old_side)` (behaviour unchanged, tested). A second
  `src-tauri` test builds `gpui/backend/fixtures/diff_wire.json` (a small unified diff parsed with
  `parse_unified_diff`, spans attached with `attach_spans`, plus a summary row and a `DiffBaseInfo`)
  and compares it, or blesses it with the same variable. A backend test deserialises it into the
  model types. Bless mode fails outright when a fixture file's language is known but highlighting
  returns nothing. The fixture is read at run time (not `include_str!`), so `src-tauri` builds even
  where `gpui/` is absent. Moving `highlight.rs` into a crate now was considered and left to #117
  (P4: the diff slice), since it would also put tree-sitter's C builds into every GPUI build.
- **V16. Rows: `list`, with the offset kept on refresh.** `ListState::reset` and a full `splice`
  drop the scroll anchor (`list.rs:354-364, 489-545`). A new file or a mode switch resets to the top
  (React does too, by remounting the rows); a same-file refresh saves `logical_scroll_top()` and
  restores it with `scroll_to` after the reset. Overdraw is in pixels: 24 rows ≈ 456 px. The tree is
  rebuilt only when the summary rows actually change (compared by value), so polls don't churn the
  list or the selection.
- **V17. Perf suite, defined.** "Draw" is the CPU time of `window.draw` (render, layout, prepaint
  and paint), as `board_perf` measures it, never frame deltas. The unit is `Ms` (floor 0.05), not
  `StartupMs`. The mock is warmed (the change set built) before any timing, so its cost isn't
  counted. Metrics:
  - `open.first_frame_ms`: open → tree drawn (`Ms`, gated)
  - `open.file_painted_ms` (gated)
  - `select.draw.p50_ms`: 12 files in a fixed order (gated)
  - `scroll.inline.draw.p50_ms` and `scroll.sbs.draw.p50_ms`: a fixed 40-step sequence of page
    scrolls over unseen rows of `schema.rs` (gated)
  - `toggle.draw.p50_ms`: 10 alternations (gated)
  - `redraw.whole_window.p50_ms` (gated)
  - `memory_after_settle.private_working_set_mib` (gated, budget 60)
  - info only: `jump_end.draw_ms` on the 20 000-line file, `resize.draw_ms` (re-measure after a
    width change), and the p95s

  Checks: scenario `large`, 400 files, 20 000 long rows. Seeding uses `--only diff`, which keeps the
  file's machine fingerprint (and is refused on another machine, by design).
- **V18. Tests added to D15:**
  - the whitespace toggle re-reads the committed list, the summary and the file with the new flag
  - an external `DiffBaseChanged` refreshes the view
  - collapse-all followed by a vanished selection re-selects a file and reveals it
  - stale collapse keys are pruned
  - the committed→summary swap keeps the selection, and re-fetches when the row's counts changed
  - a base change while a file read is held drops the stale result
  - an unchanged revision makes no summary read (reads are counted)
  - the tick never overlaps
  - Upstream on `main` shows its error
  - Escape layering in the picker
  - the existing `rail_tests.rs` lane-button test asserts the event instead of the `OpenDiff` stub
- **V19. Fixture content** is written fresh for this repo with placeholder names (AGENTS.md).

## Implementation notes (what changed against the plan while building)

- **CLI.** `--diff WORKTREE` (open the view on the active project's worktree once it is known)
  replaced `--view diff [--diff-worktree]`: the diff view is an overlay in the shell, not a view
  of its own, so a flag that opens it in Focus or Board avoids threading a new `ViewChoice`
  through every view match. `--diff-demo inline|sbs|picker|error` and `--diff-perf` are as
  planned; the mode demos select `src/engine/tick.rs` so the screenshot shows token colours.
- **The picker** is the view's own anchored menu (`deferred` + `on_mouse_down_out`, React's
  click-away backdrop) with a gpui-component `Input` for the text step, rather than the board
  tag filter's `Popover`: it keeps the open state in one place and needs no `Selectable` trigger.
- **Perf suite.** "Open" is measured over 8 open/close cycles and gated on the median
  (`open.to_file_painted.p50_ms`; `open.to_tree.p50_ms` is reported), because a single open is
  too noisy for a 10 % gate. V17's "resize" became `remeasure.draw_ms` (every row re-measured,
  which is what a width change does), reported only. The long plain file is
  `Source/MyGame/Generated/Bindings.gen.cpp` (C++ lines put 20 000 of them over the 512 KiB
  highlight cap; the `.rs` version stayed under it).
- **The diff seam baseline.** The `diff` suite's baseline was seeded on this branch with
  `pwsh scripts/gpui-perf.ps1 --update-baselines --only diff --runs 10`. `--only` keeps the
  file's machine fingerprint and every other suite's values; the diff shows only `diff` entries
  added.
