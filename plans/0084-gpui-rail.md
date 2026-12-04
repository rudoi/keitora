# 0084 — GPUI port: the rail with project groups, on a mock backend

## Goal

Port Keitora's rail to the GPUI app, built and tested against a **mock backend**, and lay the foundation
the next two ports (focus/terminal view, board) build on. The rail is the left sidebar: project groups,
worktree lanes, status chips, the daemon dock, context menus and drag reorder.

The result should be close enough to the React rail to compare side by side (screenshots from the same
mock data), and it should measure how GPUI handles a real, state-heavy surface.

## Decisions

| # | Decision |
|---|---|
| R1 | **New root-workspace crates under `gpui/`** (this branch only):<br>- `keitora-ui-model`: view-model types plus the rail's pure logic, ported 1:1 with its TS tests.<br>- `keitora-ui-backend`: the `Backend` trait, events and `MockBackend`.<br>- `keitora-gpui`: the app.<br>The spike in `spikes/` stays as the perf harness. Its terminal core moves into `gpui/` in the focus-view work. |
| R2 | **The backend boundary is a Rust trait plus an event stream** that mirrors the Tauri commands and events the rail uses (list below). It reuses `keitora-tasks` types that are already Tauri-free (`WorktreeSession`, `ResolvedWorktree`, `WorktreeStatus`, `ActiveTask`, `CliKind`). Types that live in private `src-tauri` modules (activity, workflow, build progress, health, daemon info and stats, project summary and overview) are mirrored in `keitora-ui-model` with matching serde shapes, so a later real backend can feed the same structs. **Moving backend logic out of `src-tauri` is deferred** until the real backend is wired up; this work only defines the seam. |
| R3 | **`MockBackend`**:<br>- Loads scenario fixtures (JSON, placeholder names only), with a deterministic "tick" that moves activity, builds and sessions along so live updates get exercised.<br>- Actions (reorder, terminate, launch, remove and so on) change mock state and emit the matching events.<br>- An "offline" scenario covers the daemon states.<br>- It never touches herdr, the filesystem outside its fixtures, or `.keitora`. |
| R4 | **Port the logic 1:1 with its tests** into `keitora-ui-model`: `railGroups`, `railOrder`, `railDrop`, `railExpanded`, `railGroupView`, `projectHue` (FNV-1a), `format` (`parseUtc`, `formatAgo`, `shortPath`, `tailPath`, `formatUptime`, `formatBytes`, `formatCpu`), the parts of `laneState` the rail uses (block class precedence, worktree menu items, disabled reasons), `activity` (stage chip text and tone, ETA, actions), the `drive` pieces the rail shows (badges, menu items), `health` `glyphView`, and `providers` (switch targets, transfer pairs). The TS tests become `#[cfg(test)]` tests with the same cases. |
| R5 | **Attention is fed by the mock in this round.** The mock supplies a per-worktree attention value directly. The real latch rules (`attention.ts`, mirrored in `bg_notifier.rs`) depend on session history and are a documented gap, not ported here. |
| R6 | **The rail is built from GPUI primitives, not gpui-component's `Sidebar`.** `Sidebar` has no drag-and-drop and closed item types. We use `div` layout, `Collapsible`, `ContextMenuExt` + `PopupMenu`, tooltips, Lucide icons from the full asset set, and GPUI core drag (`on_drag` / `on_drag_move` / `on_drop`). The drop line is drawn from `(target, before/after)` state computed in `on_drag_move` (bounds check first). |
| R7 | **Interaction parity targets:**<br>- **Groups:** collapse and expand (persisted), Collapse others, Expand all; the active group opens on activation.<br>- **Reordering:** drag reorder of groups with a drop line and optimistic order that rolls back on failure (`latestWins` saves); keyboard reorder from the grip (Space picks up, arrows move, Space drops, Esc cancels).<br>- **Menus:** the project and worktree context menus with every item and their enabled/disabled rules.<br>- **Lanes:** hover actions; selecting a lane; Ctrl-held number hints; health glyph and stage chip; build bar; working dot and block pulse (`with_animation`, honouring reduced motion).<br>- **Daemon dock:** connected, offline and restarting states, plus the stats line.<br>- **Empty and loading states.**<br>Worktrees are **not** draggable, which matches the React rail. |
| R8 | **Stretch, with fallback:**<br>- Sticky project header while its group scrolls (fallback: not sticky).<br>- Marquee on hover for long task titles and branches (fallback: ellipsis).<br>- Animated group open (fallback: instant).<br>Each fallback is recorded in the parity checklist. |
| R9 | **Themes:** dark and light token sets from `App.css` (bg, text, accent and status colours) as one `RailTheme` struct keyed on the gpui-component theme mode. Project hues use `oklch(0.78 0.11 h)` in dark and `oklch(0.53 0.13 h)` in light, with an oklch→sRGB conversion in `keitora-ui-model` (unit-tested against reference values) and the same mix percentages as the CSS. The 8 named dark palettes are out of scope; only the default dark theme is ported. |
| R10 | **UI state lives in a local app state file**, `%LOCALAPPDATA%\keitora-gpui-poc\state.json`: expanded groups and the rail order override. It never goes under `.keitora` or the real Keitora config. |
| R11 | **Tests:** the ported logic tests, plus gpui-kit headless UI tests (`test-support`): collapse toggle, context menu contents and enablement, a menu action reaching the mock backend, drag reorder producing a reorder call, keyboard reorder, and the daemon dock states. |
| R12 | **Visual check:**<br>- Screenshot the GPUI rail (dark and light) from the same scenario that the local React mock harness (`.harness/`, untracked, mockIPC, headless Edge) renders, and compare side by side.<br>- Screenshots use placeholder data only and live under `gpui/results/screens/`; they're committed only if they're clean.<br>- If the React harness can't be fed the same data easily, compare against the CSS spec instead and say so. |
| R13 | **Perf note:** measure rail render and layout time, and memory, with a large scenario (12 projects × 8 worktrees, live ticks every 250 ms). Report frame time during a drag. |

## Backend seam (what the rail uses)

**Reads:**
- `list_projects`, `projects_overview`, `worktrees`, `sessions_list`, `worktree_activity`
- `daemon_status`, `daemon_stats`, `daemon_list_sessions` (live counts), `health_list`
- the active task per worktree, and the active project

**Actions:**
- `reorder_projects`, `set_active_project`, `remove_project`
- `open_worktree_folder`, `open_worktree_shell`, reveal the project root
- `session_terminate`, `session_launch` (and fresh), restart or start fresh
- `transfer_worktree`, `switch_worktree_cli`
- drive take over / pause / release
- `daemon_restart`, `deps_restart_to_finish`

In the mock, OS actions such as reveal or open a folder are recorded rather than performed.

**Events:**
- `projects://reordered`, `project://changed`, `worktrees://changed`, `sessions://changed`
- `health://changed`, `daemon://status`, `daemon://stats`
- an activity tick

## Architecture

```
gpui/
  model/     keitora-ui-model   types (mirrors + re-exports from keitora-tasks), ported logic + tests, oklch
  backend/   keitora-ui-backend Backend trait, Event enum, MockBackend + fixtures/*.json, tests
  app/       keitora-gpui       window shell (Root), Rail view + subviews, theme, actions/keymap, state file,
                                headless UI tests, screenshot mode (--scenario X --screenshot out.png)
```

**Data flow:**
1. A `RailStore` entity owns the latest backend snapshot plus UI state (expanded groups, order override,
   drag state, selection).
2. Backend events arrive through an async channel pump (the spike's pattern) and update the store.
3. `buildGroups` runs when the inputs change, and `shareGroups` keeps unchanged groups identical, so
   group views re-render only when their data changes.

## Scope

**In:** everything above.

**Out:**
- real backend wiring
- the attention latch rules
- the 8 named palettes
- dialogs opened from the rail (New worktree, Restart daemon confirm, Remove project confirm). These are
  stubbed as a confirmation the mock records, and the real dialogs come with surface 7.
- settings, perf, and the help actions from the dock (stubs)
- the focus/terminal view, which comes next

## Risks

- **Pulling `gpui-kit` into the root workspace** makes root `cargo test --workspace` heavier on this
  branch. Mitigation: `-j 4`, quiet-machine checks, and the branch never merges to `main`.
- **Feature unification:** GPUI turns on serde_json `preserve_order` workspace-wide, which can change the
  behaviour of other crates' tests (it already bit the spike). Run the root suite once early to catch it.
- **Sticky headers and marquee in GPUI** may need custom elements. Both are stretch goals with
  fallbacks.
- **`ContextMenu` state needs stable element ids** (see the research notes). Ids are derived from
  project and worktree keys.
- **The headless test harness is new to us.** If it can't simulate drag, the drag tests run at the
  store level (with the drop index computed from fake bounds) instead.

## Complexity

**Large:** new crates, a cross-cutting seam, and a big UI. Fracture is skipped because the backend,
model and app split is already explicit and each stage file stands on its own. Singletonize and the loss
check are kept.

## Revisions after the refine pass (binding; these replace the sections above where they conflict)

The refine pass was a reference and type check plus an adversarial review.

### Architecture
- **V1. Re-render granularity.** GPUI re-renders a notified view's whole subtree, so React-style
  memoisation (`shareGroups`) saves nothing on its own. Therefore:
  - The root `Rail` view only lays out the groups.
  - Each project group is its **own entity**, drawn with `.cached(style)` at a **height computed by a
    pure, unit-tested function** in the model crate. Header and lane rows have fixed heights.
  - `RailStore` is plain data. On each update it computes a **changed-group set**, and only those group
    entities get notified.
  - Pulses (block, work dot) use `Animation` with `max_fps(15)` and `repeat_synced()`.
  - Groups open instantly, because an animated reveal conflicts with cached fixed heights.
- **V2. Drop line.**
  - A single `on_drag_move` sits on the list container, not one per header.
  - Header bounds are recorded into the store during prepaint.
  - `insertionIndex` runs on the **overlay's centre**, using the drag start's cursor offset, the same
    as `RailProjects.tsx:140-157`.
  - Auto-scroll engages near the list's top and bottom edges while dragging.
- **V3. Order.** The order override is **transient** and lives only in the store until the backend
  reports the new order (`settleOverride`). `state.json` holds **only the expanded groups**. The mock
  backend owns the order.
- **V4. Async model.**
  - `Backend` methods return futures.
  - The mock runs on GPUI's executor timers plus an explicit `tick()`, so headless tests can use
    `advance_clock` and `run_until_parked`.
  - The mock has knobs for failure, delay and a cold project switch (`activeReady` stays false for N
    ticks).
  - `latestWins` is store state: an in-flight `Task` and an `Option<Vec<String>>` slot for the next
    save.
  - An injected `Clock` drives `formatAgo` and minute ticks. It is frozen in screenshots and tests.
- **V5. The full seam.** Added:
  - `current_project`
  - `drives_list` (lane drive badges and pending prompts)
  - `daemon_recovery` (restart UI)
  - `deps_status`; the deps line is a stub rendered from a minimal `cardModel`
  - the cold-switch `PendingAction` path (switch project, then act)
  - `available` providers
  - `transferBusyKeys` (stub: empty)
  - the home directory, for `~` paths
  - a `SessionHint` list, for live counts

  Activity is **polled every 2.5 s** (a mock timer), not pushed. The orchestration in `App.tsx` is ported
  only for the rail inputs: `buildGroups` inputs, selection, and attention from the mock.
- **V6. Types.**
  - `keitora-ui-model` owns the **view-input types, shaped like the normalised TS types**:
    `WorktreeInfo` with `terminated`, session state and agent as real enums, `DaemonInfo`, and so on.
  - The fixtures use those shapes, and a test deserialises every fixture.
  - A real backend later adds an adapter, the way `ipc.ts` does today.
  - The model doesn't depend on `keitora-tasks` types. `ResolvedWorktree` and `WorktreeStatus` are
    Serialize-only, and the frontend never consumes them directly.

### Workspace
- **V7.** `keitora-ui-model`, `keitora-ui-backend` and `keitora-gpui` are added to the root workspace
  `members`, as the user decided earlier. Run `cargo tree -e features -i serde_json` once early. Tauri
  already turns on `preserve_order`, so no new risk is expected. Commit the updated `Cargo.lock`.

### Tests
- **V8. Headless test setup:**
  - Dev-dependency: `gpui = { package = "gpui-pre", version = "=0.3.14", features = ["test-support"] }`,
    because the test macro expands to `gpui::` paths.
  - Every test calls `gpui_component::init`.
  - Use `VisualTestContext`, which is headless. Text is `NoopTextSystem`, so tests rely on the fixed row
    heights and `debug_bounds`, never on text widths.
  - Drag is simulated with a mouse-down plus moves beyond the threshold.
  - **Fallback:** if a drag test can't be made deterministic within about 2 hours of effort, test drag
    at the store level, computing the drop index from recorded fake bounds, and record that decision.
- **V9. Screenshot mode** is a cargo feature: `screenshot = ["gpui-kit/test-support"]`.
  - It uses `render_to_image` with a **bundled OFL font** (Inter, registered with `add_fonts`), scale
    factor 1.0 and a frozen clock.
  - Scenarios: dark/light × a normal, a large, an offline daemon and a cold-switch scenario.
  - Visual comparison is against the CSS spec (`App.css` tokens and sizes) by default.
  - A side-by-side with the React harness is optional, and only with a **new placeholder scenario**.
    The untracked rail harness data contains real names and must never be reused or committed.

### Scope cuts and clarifications
- **V10. Cut:**
  - all of R8: sticky header, marquee, animated open
  - keyboard reorder (a documented gap; GPUI has no screen reader for the announcements either)
  - the transfer and switch-agent actions: the menu items are shown, but the mock only records them
  - the deps line beyond a stub
  - the attention latch rules (R5 is unchanged)
- **V11. The project menu** opens from both right-click (`ContextMenuExt`) and the ⋯ hover button,
  anchored as a popup, with focus returning after it closes.
- **V12. `projectHue`** uses FNV-1a over UTF-16 code units (`encode_utf16()`). The monogram is the first
  Unicode letter or number, upper-cased, else "?".
- **V13. Functions to port** (R4 made explicit):
  - `railGroups`: `buildLane`, `buildGroups`, `summarize`, `attachDrivenSummaries`,
    `activeRegistryKey`, `sameData`/`shareGroups` (kept as data equality for the changed-group set)
  - `railOrder`: `moveToSlot`, `settleOverride`, `applyOrder` (with `latestWins` as store state)
  - `railDrop`: `insertionIndex`, `isNoopSlot`, `landingIndex`, `lineOffset`, `slotTargetY`
  - `railExpanded`: all of it
  - `railGroupView`: `headerView`, `lastActivityLabel`, `laneHintBadges`, `sentinelAbove` (kept for
    tests only)
  - `projectHue`: `projectHue`, `projectMonogram`
  - `format`: `parseUtc`, `formatAgo`, `shortPath`, `tailPath`, `formatUptime`, `formatBytes`,
    `formatCpu`
  - `laneState`: `blockStateCls`, `blockAnimates`, `worktreeMenuItems`, `laneMenuAction`, the disabled
    reasons
  - `activity`: `stageChipText`, `stageChipTone`, `formatEta`, `formatActions`
  - `drive`: `buildLaneDrive`, `isQuietWaiting`, `driveKind`, `driveTag`, `driveMenuItems`
  - `health`: `glyphView`, `scopeFindings`
  - `providers`: `switchTargets`, `TRANSFER_PAIRS`, `cliTitle`
  - `recovery`: `canRestartNow`, `showRailRestart`
  - `sessionCounts`: `countsByProject`

  Port each with its test cases (about 260).

### Stage order (for sequencing)
1. Model crate and ported logic, with tests.
2. Backend trait, mock and fixtures, with tests.
3. App shell: static rail render (groups, lanes, chips, dock) from scenarios, plus screenshot mode.
4. Interactions: collapse, persistence, selection, hover actions, the two menus with mock round-trips,
   number hints.
5. Pointer drag reorder: drop line, optimistic order and rollback, auto-scroll.
6. Live updates and perf: the changed-group set, the pulse budget, the large scenario, frame time during
   a drag.
