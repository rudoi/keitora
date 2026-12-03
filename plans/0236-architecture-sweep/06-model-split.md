# 06 Model split (W7)

## Goal

Make the `gpui/model` crate (`keitora-ui-model`) disappear: types the Surfaces speak go to `keitora-surfaces`, `Palette` and `ThemeKey` go to `keitora-terminal` (and `PaneStatus` merges into the terminal's own `Status`), and view logic goes into `keitora-app`. This is the first of the deepening group (D11: split the model crate).

## Context

| # | Question | Decision |
|---|---|---|
| D7 | Preview identity | Retire it fully: one (main) identity, no `gpui-preview` channel or promote workflow. `KEITORA_GPUI_*` becomes `KEITORA_*`, with no aliases. |
| D9 | Crate names | Domain names under `crates/`. No `gpui` or `ui-backend` in any name. |
| D11 | Extra depth in this PR | Split the model crate. Split `Backend` by Surface. Turn view orchestration into intents on the store. Move harness modes out of the shipping CLI. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R10 | **Surfaces shape: one trait per Surface, plus a concrete `Keitora` handle struct** (`Clone`, with `Arc<dyn Sessions>`, `Arc<dyn Tasks>`, ... fields). There is one event stream on the handle. Views take only the Surfaces they use. | The `Updates` trait (`backend-api/src/updates.rs`) is already this shape, with its own contract macro. Events cross Surfaces; `store.rs` `route_event` folds them all. An accessor trait over the bundle would be shallow, with two implementations that are only bundles. |
| R12 | **Shared rules.** Store-owned refusals go into a pure `keitora_tasks::rules` module, which `sqlite_backend.rs` and the Demo both call. Seam-level rules go in `keitora-surfaces`. | `keitora-tasks` is shared with the CLI, so it cannot depend on the seam crate. `validate_worktree_name` is the one W7 item that is a store rule: its only caller outside the model is the mock, and the real check is in `keitora-tasks/src/discovery.rs`. |

Related: R10 (Surfaces shape, the destination of the wire types) and R12. D7: the preview identity retires, hence `brand` has a single identity. D9: domain crate names.

## Conventions used in this doc

- **Paths.** Everything below uses the post-W10a layout: `app:` is `crates/keitora-app/src/`, `live:` is `crates/keitora-live/src/` (today `gpui/backend/src/`), `demo:` is `crates/keitora-demo/src/` (today `gpui/backend-mock/src/`), `surf:` is `crates/keitora-surfaces/src/` (today `gpui/backend-api/src/`), `updater:` is `crates/keitora-updater/src/`, `terminal:` is `crates/keitora-terminal/src/`. `gpui/model` itself is not moved by W10a and is not renamed by W10b: it stays at `gpui/model` as package `keitora-ui-model` until this stage deletes it.
- **Crate names.** The overview's numbered order runs W10b (package renames) before this stage, so the receiving crate is already called `keitora-surfaces` (`keitora_surfaces::`). The overview's constraint list says the opposite ("package renames after W7"). If the order is changed to match that line, read `keitora_surfaces` as `keitora_ui_backend_api` for this stage; every other statement here still holds.
- **Importer check.** `git grep keitora_ui_model` must return nothing outside `gpui/model` when the stage ends. It finds about 735 lines today (outside `plans/` and `vendor/`), in `app`, `backend`, `backend-mock`, `backend-api`, `terminal` and `updater`. One stale mention in `gpui/packaging/README.md:35` is fixed by [11-docs.md](11-docs.md).
- **`main-identity` feature and `signoff`.** The preview retirement (W10) and the sandbox removal (W2) run before this stage. `model/Cargo.toml`'s `main-identity` feature and `signoff.rs` are already gone. If either still exists, stop and report; do not move it.

## Design

### Model split (W7, first of the deepening group)

The `gpui/model` crate disappears. It has 55 modules. Every one has a row in the move table below; the importers listed are the files the grep above finds, with the crate prefixes of the conventions.

**Types the Surfaces speak go to `keitora-surfaces`:**
- whole modules: `types` (kept as `keitora_surfaces::types`, with the crate-root `pub use types::*;`, so the 81 files that import `keitora_ui_model::CliKind` and friends at the root become `keitora_surfaces::CliKind`), `diff`, `providers`, `brand`, `format`, `clock`
- `tasks` minus the project-stamp guards (they go to the app)
- the wire halves of `settings`, `agent_updates`, `updates`, `transfer`, `drive`, `perf`
- `rail_groups::activity_key` and `transfer::transfer_key` (which only calls `activity_key`), in a new tiny module `keitora_surfaces::keys`
- the seam half of `launch_failure` (`spawn_failed_copy`, `update_prompt_cli_of`, `UPDATE_PROMPT_TOKEN`), in a new module `keitora_surfaces::launch_error`. They read the backend's own error wording (`live:sessions/launch_error.rs` and `live:sessions/tests.rs` assert against them), so they are a seam rule, and `keitora-live` cannot import the app.

**`deps::HERDR_FLOOR` is deleted, not moved** (the proposal says to move it). Its only users are the Demo (`demo:mock.rs`, `mock_tests.rs`), and `keitora_core::deps::floor::HERDR_FLOOR` (a `semver::Version`) already holds the real floor. The Demo uses `HERDR_FLOOR.to_string()` from core, so the floor has one source.

**`Palette` and `ThemeKey` go to `keitora-terminal`** (`terminal:themes.rs`, which today only reads `ThemeKey::ALL` in a test). `PaneStatus` is not moved: it is a field-for-field mirror of `keitora_terminal::pane_status::Status` (same 11 variants, with a `From<Status>` impl in `terminal:pane_status.rs`). It is deleted, and `focus/pane_overlays.rs`, `pane_overlay_store.rs` and `focus/mod.rs` use `Status`. `keitora-terminal` then no longer depends on the model crate. Its third use of the model, `format_bytes` in `terminal_paste.rs`, is handled next.

**Terminal paste wording moves to the app.** `terminal:terminal_paste.rs` formats two banner lines with `keitora_ui_model::format::format_bytes`, and the terminal crate cannot depend on `keitora-surfaces` (the pane source types in W4 make surfaces depend on the terminal, so the reverse edge would be a cycle). Change `PasteHooks::refused(&mut self, message: String)` to `refused(&mut self, refusal: PasteRefusal)`, and move `paste_refused_message` and `fallback_paste_refused_message` (with their tests) to `app:focus/pane.rs`, the only `PasteHooks` impl (`PasteOutcome`). Both use `keitora_surfaces::format::format_bytes`.

**View logic goes into `keitora-app`**, named by what it does. The proposal's short names (`settings_form`, `agent_update_banner`, `update_banner`, `transfer_phase`, `drive_badge`, `perf_view`) are the six files named in the table; everything else merges into an existing module, or into a directory that replaces a single file of the same name.

**`validate_worktree_name` moves to `keitora_tasks::rules`** (R12) in this stage, not in W6: this stage creates `crates/keitora-tasks/src/rules.rs` holding only that function (see "Shared rule created here"). `signoff` is deleted (W2).

### Directory conversions in `keitora-app`

These pure moves come first (one commit, no edits), so later commits only add files:
- `rail.rs` -> `rail/mod.rs`; `rail_tests.rs` -> `rail/tests.rs`
- `banners.rs` -> `banners/mod.rs`; `banners_tests.rs` -> `banners/tests.rs`
- `theme.rs` -> `theme/mod.rs`
- `a11y.rs` -> `a11y/mod.rs`
- `perf_overlay.rs` -> `perf_overlay/mod.rs`; `perf_overlay_tests.rs` -> `perf_overlay/tests.rs`

Fix each moved file's `#[path = "..._tests.rs"]` attribute. `main.rs`'s `mod` lines stay unchanged (`foo/mod.rs` satisfies `mod foo;`).

### Move table (54 rows; the 55th module, `signoff`, is deleted by the sandbox removal)

| Module | Destination | Importers (files that name `keitora_ui_model::<module>`) | Note |
|---|---|---|---|
| `a11y_labels` | `app a11y/labels.rs` | app: `board/inspector.rs`, `board/lane.rs`, `board/tests.rs`, `focus/pane.rs`, `focus/tests/a11y.rs`, `group.rs`, `rail_tests.rs` |  |
| `activity` | `app rail/activity.rs` | app: `group.rs` |  |
| `agent_updates` | split | app: `banners.rs`, `banners_tests.rs`, `demo.rs`, `dialog/agent_update.rs`, `focus/pane_overlays.rs`, `focus/tests/daemon_updates.rs`, `focus/tests/pane_overlays.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `screenshot.rs`, `settings/agents.rs`, `store.rs`; demo: `lib.rs`, `mock.rs`, `mock_tests.rs`; live: `flows/tests.rs`, `real.rs`, `real_tests.rs`, `sessions/live_flow_tests.rs`, `settings.rs`; surf: `backend.rs`, `contract_flows.rs`, `settings_contract.rs` | wire to `surfaces::agent_updates`; banner half to `app banners/agent_update.rs` |
| `attention` | `app rail/attention.rs` | app: `focus/mod.rs`, `focus/session_smoke.rs`, `focus/tests/shell.rs`, `focus/topbar.rs`, `rail.rs`, `shell/notify.rs`, `store.rs`; demo: `mock_tests.rs` |  |
| `badge` | `app rail/badges.rs` | app: `shell/badge.rs` |  |
| `board_dispatch` | `app board/dispatch_menu.rs` | app: `board/card.rs`, `board/interaction_tests.rs`, `board/lane.rs`, `board/mod.rs`, `board/store.rs` |  |
| `board_lanes` | `app board/lanes.rs` | app: `board/card.rs`, `board/lane.rs`, `board/mod.rs`, `board/store.rs` |  |
| `brand` | `keitora-surfaces` `brand` | app: `board/inspector.rs`, `board/inspector_tests.rs`, `cli.rs`, `pane_overlay_store.rs`; live: `cli_notice.rs`, `flows/drive_live.rs`, `flows/drive_serve.rs`, `flows/drive_swap.rs`, `health.rs`, `health_tests.rs`, `hooks.rs`, `launch.rs`, `managed_cli.rs`, `real.rs`, `sessions/live_flow_tests.rs`, `sessions/pane_io.rs`, `sessions/tests.rs`, `setup.rs`, `status.rs`, `tasks.rs`, `tasks_tests.rs`, `wording_tests.rs`; surf: `backend.rs`; updater: `install.rs`, `lib.rs` | whole (single identity, see Design) |
| `card_nav` | `app board/card_nav.rs` | app: `board/mod.rs` |  |
| `clock` | `keitora-surfaces` `clock` | app: `board/tests.rs`, `focus/pane_overlays.rs`, `focus/tests.rs`, `group.rs`, `live_perf.rs`, `main.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `rail.rs`, `rail_tests.rs`, `store.rs`; demo: `mock.rs`, `mock_tests.rs` | whole |
| `color` | `app theme/color.rs` | app: `board/mod.rs`, `dialog/frame.rs`, `focus/pane.rs`, `focus/pane_overlays.rs`, `group.rs`, `rail.rs`, `settings/deps.rs`, `settings/health.rs`, `settings/mod.rs`, `theme.rs` |  |
| `deps` | `app settings/deps_copy.rs` | app: `deps_ctl.rs`, `dialog/deps_upgrade.rs`, `focus/tests/deps.rs`, `rail.rs`, `rail_tests.rs`, `settings/deps.rs`, `store.rs`; demo: `mock.rs` | whole except `HERDR_FLOOR`, which is deleted |
| `dialogs` | `app dialog/copy.rs` | app: `deps_ctl.rs`, `dialog/add_project.rs`, `dialog/confirm.rs`, `dialog/worktree_picker.rs`, `rail.rs`, `rail_tests.rs`, `screenshot.rs`; demo: `mock.rs` | whole except `validate_worktree_name`, which goes to `keitora_tasks::rules` |
| `diff` | `keitora-surfaces` `diff` | app: `diff/mod.rs`, `diff/picker.rs`, `diff/render.rs`, `diff/tests.rs`, `diff_perf.rs`, `focus/tests/settings_form.rs`, `screenshot.rs`; demo: `mock.rs`, `mock_diff.rs`, `mock_diff_tests.rs`, `mock_settings.rs`, `mock_tests.rs`; live-tests: `live_canary.rs`; live: `diff.rs`, `drawer_tests.rs`, `real.rs`, `real_tests.rs`; surf: `backend.rs`, `contract.rs` | whole |
| `diff_rows` | `app diff/rows.rs` | app: `diff/mod.rs`, `diff/render.rs` |  |
| `diff_tree` | `app diff/tree.rs` | app: `diff/mod.rs`, `diff/render.rs`, `diff/tests.rs` |  |
| `dispatch_steps` | `app settings/dispatch.rs` (merge) | app: `settings/dispatch.rs`, `settings/provider.rs` | the proposal says `board/dispatch_steps`; both importers are settings files |
| `drive` | split | app: `focus/pane_overlays.rs`, `group.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `rail.rs`, `rail_tests.rs`, `store.rs`; demo: `mock.rs`; live: `flows/drive_swap.rs`, `real.rs`, `sessions/tests.rs`; surf: `backend.rs`, `contract.rs` | wire to `surfaces::drive`; badge/chip/menu/banner half to `app rail/drive_badge.rs` |
| `format` | `keitora-surfaces` `format` | app: `perf_overlay.rs`, `settings/agents.rs`, `store.rs`; demo: `mock.rs`, `scenario.rs`; terminal: `terminal_paste.rs`; updater: `manifest.rs` | whole |
| `health` | `app settings/health_rows.rs` | app: `focus/tests/settings.rs`, `group.rs`, `rail_tests.rs`, `settings/health.rs`, `store.rs` |  |
| `inspector` | `app board/inspector_rows.rs` | app: `board/inspector.rs`, `board/inspector_tests.rs` |  |
| `keymap` | `app keymap.rs` (merge) | app: `focus/mod.rs`, `focus/tests/help.rs`, `help.rs`, `keymap.rs`, `keymap_tests.rs` |  |
| `lane_state` | `app board/lane_state.rs` | app: `focus/mod.rs`, `focus/tests/diff.rs`, `focus/tests/launch_failure.rs`, `focus/tests/shell.rs`, `group.rs`, `motion.rs`, `rail.rs`, `rail_tests.rs`, `store.rs` |  |
| `launch_failure` | split | app: `focus/overlay.rs`, `focus/pane.rs`, `focus/tests/launch_failure.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `rail.rs`; live: `sessions/launch_error.rs`, `sessions/tests.rs` | seam copy to `surfaces::launch_error`; view half to `app focus/launch_failure.rs` |
| `layout` | `app rail/layout.rs` | app: `group.rs`, `store.rs` |  |
| `marquee` | `app marquee.rs` (merge) | app: `marquee.rs` |  |
| `modifier_hint` | `app rail/modifier_hint.rs` | app: `rail.rs` |  |
| `pane_overlays` | `app focus/pane_overlays.rs` (merge) | app: `focus/mod.rs`, `focus/pane_overlays.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`; terminal: `pane_status.rs` | whole except `PaneStatus`, which is deleted in favour of `keitora_terminal::pane_status::Status` |
| `perf` | split | app: `demo.rs`, `focus/tests/demos.rs`, `perf_overlay.rs`, `perf_overlay_tests.rs`; demo: `mock.rs`, `mock_tests.rs`; live: `real.rs`; surf: `backend.rs` | wire to `surfaces::perf`; view half to `app perf_overlay/view.rs` |
| `project_hue` | `app theme/project_hue.rs` | app: `group.rs`, `theme.rs` |  |
| `providers` | `keitora-surfaces` `providers` | app: `banners.rs`, `dialog/agent_update.rs`, `focus/tests/settings_form.rs`, `pane_overlay_store.rs`, `settings/agents.rs`, `settings/deps.rs`, `settings/form.rs`, `settings/mod.rs`, `settings/provider.rs`, `settings/user.rs`, `store.rs`; demo: `mock.rs`, `mock_settings.rs`, `scenario.rs`; live: `drawer.rs`, `drawer_tests.rs`, `real.rs`, `real_tests.rs`, `settings.rs`; surf: `backend.rs`, `contract.rs`, `settings_contract.rs` | whole |
| `quit` | `app shell/close.rs` (merge) | app: `dialog/quit.rs`, `dialog/tests.rs`, `focus/tests/shell.rs`, `shell/close.rs` |  |
| `rail_announce` | `app rail/announce.rs` | app: `store.rs` |  |
| `rail_drop` | `app rail/drop.rs` | app: `board/drop.rs`, `board/mod.rs`, `board_perf.rs`, `drag.rs`, `perf.rs`, `rail.rs`, `rail_tests.rs`, `store.rs` |  |
| `rail_expanded` | `app rail/expand.rs` | app: `rail.rs`, `shell/first_run.rs`, `state_file.rs`, `store.rs` |  |
| `rail_group_view` | `app rail/group_view.rs` | app: `group.rs`, `motion.rs`, `rail.rs`, `rail_tests.rs`, `store.rs` | not named in the proposal; follows the other `rail_*` |
| `rail_groups` | split | app: `group.rs`, `motion.rs`, `store.rs`; demo: `mock.rs` | `activity_key` to `surfaces::keys`; the rest to `app rail/groups.rs` |
| `rail_menus` | `app rail/menus.rs` | app: `focus/pane/pointer.rs`, `group.rs`, `menu.rs`, `perf.rs`, `rail.rs`, `rail_tests.rs`, `store.rs` |  |
| `rail_order` | `app rail/order.rs` | app: `rail.rs`, `store.rs` |  |
| `rail_titles` | `app rail/titles.rs` | app: `group.rs`, `rail.rs`, `rail_tests.rs` |  |
| `recovery` | `app banners/recovery.rs` | app: `banners.rs`, `banners_tests.rs`, `focus/mod.rs`, `focus/pane.rs`, `focus/tests/daemon_updates.rs`, `focus/tests/managed_panes.rs`, `focus/tests/recovery_panes.rs`, `rail.rs`, `rail_tests.rs`, `store.rs`; live: `sessions/recovery.rs`, `sessions/tests.rs` |  |
| `resume_notice` | `app banners/resume.rs` | app: `pane_overlay_store.rs` |  |
| `session_counts` | `app rail/counts.rs` | app: `store.rs` |  |
| `settings` | split | app: `focus/tests/settings_form.rs`, `settings/form.rs`, `settings/mod.rs`, `settings/project.rs`, `settings/provider.rs`, `settings/user.rs`; demo: `mock.rs`, `mock_settings.rs`, `mock_settings_tests.rs`; live: `drawer.rs`, `drawer_tests.rs`, `real.rs`; surf: `backend.rs`, `contract.rs`, `settings_contract.rs` | wire to `surfaces::settings`; form half to `app settings/form.rs` |
| `signoff` | deleted by the sandbox removal | app: `board/inspector_tests.rs`, `focus/session_smoke.rs`, `shell/first_run.rs`; live: `flows/guard.rs`, `health_tests.rs`, `launch.rs`, `live_dispatch_gated.rs`, `real.rs`, `real_tests.rs`, `sessions/live_flow_tests.rs`, `sessions/tests.rs`, `setup.rs`, `setup_tests.rs`, `tasks_tests.rs`, `wording_tests.rs`; terminal: `sandbox_server.rs`, `sandbox_server/tests.rs`, `sandbox_server/tests/live_agents.rs` | if it still exists when this stage starts, stop and report |
| `stage` | `app rail/stage.rs` | app: `focus/mod.rs`, `store.rs` |  |
| `tag_filter` | `app board/tag_filter.rs` | app: `board/lane.rs`, `board/mod.rs`, `board/store.rs` |  |
| `task_form` | `app dialog/task_form.rs` (merge) | app: `dialog/task_form.rs` |  |
| `tasks` | `keitora-surfaces` `tasks` | app: `board/card.rs`, `board/inspector.rs`, `board/inspector_tests.rs`, `board/interaction_tests.rs`, `board/mod.rs`, `board/row.rs`, `board/store.rs`, `board/task_form_tests.rs`, `board/tests.rs`, `board_perf.rs`, `dialog/task_form.rs`; demo: `mock.rs`, `mock_board_tests.rs`, `scenario.rs`; live-tests: `sandbox_dispatch.rs`; live: `live_dispatch_gated.rs`, `real.rs`, `real_tests.rs`, `sandbox.rs`, `sessions/tests.rs`, `tasks.rs`, `tasks_tests.rs`; surf: `backend.rs`, `contract.rs`, `world.rs` | split (below) |
| `theme_mode` | split | app: `cli.rs`, `focus/tests.rs`, `focus/tests/settings.rs`, `group.rs`, `settings/appearance.rs`, `shell/first_run.rs`, `state_file.rs`, `theme.rs`; terminal: `themes.rs` | `Palette`, `ThemeKey` to `keitora_terminal::themes`; `ThemeMode`, `PALETTES`, `THEME_MODES`, `resolve_key` to `app theme/mod.rs` |
| `toast` | `app toast.rs` (merge) | app: `focus/tests.rs`, `store.rs`, `toast.rs`, `toast_tests.rs` |  |
| `transfer` | split | app: `demo.rs`, `focus/mod.rs`, `focus/pane_overlays.rs`, `focus/tests/pane_overlays.rs`, `pane_overlay_store.rs`, `pane_overlay_store_tests.rs`, `rail.rs`; demo: `lib.rs`, `mock.rs`, `mock_overlay_tests.rs`; live: `flows/tests.rs`, `flows/transfer.rs`, `real.rs`, `sessions/live_flow_tests.rs`; surf: `backend.rs`, `contract_flows.rs` | wire to `surfaces::transfer`; phase machine to `app focus/transfer_phase.rs` |
| `types` | `keitora-surfaces` `types` (root re-export kept) | app: `rail_tests.rs` | whole; 81 files also import its items at the crate root (`keitora_ui_model::CliKind` etc.): app 46, live 24, demo 6, surfaces 5 |
| `updates` | split | app: `banners.rs`, `banners_tests.rs`, `demo.rs`, `dialog/agent_update.rs`, `focus/tests/shell.rs`, `settings/updates.rs`, `updates.rs`; demo: `mock.rs`, `mock_tests.rs`; surf: `updates.rs`, `updates_contract.rs`; updater: `release.rs` | wire to `surfaces::updates` (beside the `Updates` trait); banner half to `app banners/update.rs` |
| `window_state` | `app shell/window_state.rs` (merge) | app: `shell/window_state.rs`, `state_file.rs` |  |

### Split modules: exactly which items go where

Private helpers follow their only caller. Each half keeps the tests of its items.

**`tasks`**
- To `surfaces::tasks`: `TaskStatus`, `Priority`, `Task`, `TaskWithDeps`, `DepNode`, `LogEntry`, `TaskDetail`, `DoneResult`, `TaskUpdatePatch`, `Reservation`, `BoardSnapshot`, `ClaimOutcome`, `ClaimResult`, `DispatchOutcome`, `ALREADY_DISPATCHED`.
- To `app:board/store.rs` (the only user), as private items with their tests: `tasks_for_project`, `TaskCache`.
- Deleted: `resync_interval_for_backend` and its tests. Nothing calls it.

**`settings`**
- To `surfaces::settings`: `SettingsProjectProvider`, `SettingsUserProvider`, `SettingsProject` (with `to_save`), `SettingsUserProject`, `SettingsUser`, `SettingsSnapshot`, `ProjectProviderSave`, `ProjectSettingsSave`, `UserSettingsSave`.
- To `app:settings/form.rs` (merged): `ProviderForm`, `ProviderForms`, `seed_project_forms`, `seed_user_forms`, `nz`, `ProviderSaves`, `build_provider_saves`, `DefaultCliButton`, `default_cli_buttons`, `default_cli_unavailable_title`, `DiffBaseKind`, `diff_base_seed`, `build_diff_base`, `POS_INT_TOAST`, `pos_int`, `ProviderCopy`, `PROVIDER_COPY`, `not_found_copy`, `project_forces_copy`, `ProviderGroupState`, `provider_group_state`.
- Fix-up: `demo:mock_settings_tests.rs` imports `build_diff_base` and `DiffBaseKind` (one test, `a_project_save_that_moves_the_diff_base_tells_the_diff_view`). It builds `DiffBase::ForkPoint { parent: "develop".into() }` directly instead.

**`agent_updates`**
- To `surfaces::agent_updates`: `InstallKind`, `AgentUpdateState`, `AgentUpdateEntry` (with `unchecked`), `UpdateSession`, `StoppedSession`, `AgentUpdatesSnapshot` (with its `Default`), `RunOutcome`, `AgentRunEvent`, `RunPlan`, `AgentSessionsEvent`.
- To `app:banners/agent_update.rs`: `LaterMap`, `AgentBannerRow`, `banner_rows`, `update_disabled_reason`, `OutcomeCopy`, `run_outcome_copy`, `update_prompt_hint`, `entry_status_line`, `install_kind_label`, `versions_line`, `last_checked_line`, `parse_check_hours`, `should_ask_to_stop`, `ask_to_stop_copy`, `stop_sessions_label`, `AgentUpdateStep`, `close_interrupts_run`, `interrupt_run_copy`, `restart_notice_copy`, `PendingRestartAction`, `pending_restart_action`, and the private `guidance_note`.

**`updates`**
- To `surfaces::updates` (the module that already holds the `Updates` trait; it gains these types): `UpdateStatus`, `UpdatePhase`, `UpdateProgress`, `UpdateSnapshot`, `UpdateStatusEvent`, `UpdateProgressEvent` (with `of`).
- To `app:banners/update.rs`: `UpdatesState` (with its `Default`), `UpdatesAction`, `reduce`, `check_allowed`, `is_busy`, `BannerTone`, `UpdateBanner`, `banner_of`, `install_label`, `format_progress`, `status_line`, `toast_for`, `install_update`.

**`transfer`** (plus `transfer/tests.rs`)
- To `surfaces::transfer`: `TransferPhase`, `TransferProgress`, `TransferOutcome`, `TransferMode`. `TransferMode` becomes a wire type: the Sessions Surface's `transfer` call takes it ([05-surfaces-and-demo.md](05-surfaces-and-demo.md)). It keeps `Clone, Copy, Debug, PartialEq, Eq, Hash`.
- To `surfaces::keys`: `transfer_key`.
- To `app:focus/transfer_phase.rs` (its 953-line test file moves with it as `focus/transfer_phase_tests.rs`): `RESTARTING_BACKSTOP`, `INJECT_FIRST_DELAY`, `INJECT_POLL`, `INJECT_CAP`, `EntryPhase`, `TransferResult`, `TransferEntry`, `TransferMap`, `SpawnResult`, `TransferEvent`, `TransferEffect`, `TransferStep`, `transfer_reduce`, `same_visible_entry`, `result_toast`, `fresh_toast_message`, `backstop_message`, `progress_label`, `format_elapsed`, `can_cancel`, `blocks_input`, `already_in_flight_message`, `TransferOverlayView`, `transfer_overlay_view`.

**`drive`** (the view half keeps the file's 800 lines of tests)
- To `surfaces::drive`: `DriveSwapAsk`, `SwapReport`, `swap_in_progress`. (`DriveAction` is new and is added by [05-surfaces-and-demo.md](05-surfaces-and-demo.md).)
- To `app:rail/drive_badge.rs`: everything else: `DrivenVisual`, `DrivenSummary`, `LaneDrive`, `build_lane_drive`, `with_drive_view`, `is_quiet_waiting`, `DriveKind`, `drive_kind`, the badge and chip text fns, `DriveTagStyle`, `DriveTag`, `drive_tag`, `DriveMenuItem`, `DRIVE_MENU_ITEMS`, the menu fns, `drive_action_toast`, `driven_count`, `PaneDrive`, `pane_drive`, `DriveBannerAction`, `DriveBannerButton`, `PendingLine`, `BANNER_SUMMARY_MAX`, `DriveBannerView`, `drive_banner_view`.

**`perf`**
- To `surfaces::perf`: `PerfSnapshot`, `PerfMachine`, `PerfRowKind`, `PerfRow`, `PerfHistory`, `PerfProc`, `HISTORY_LEN` (the Demo reads `HISTORY_LEN`).
- To `app:perf_overlay/view.rs`: everything else: `PerfSortKey`, `PerfSortDir`, `PerfSort`, `DEFAULT_PERF_SORT`, `next_sort`, `io_of`, `name_of`, `name_cmp`, `mem_fraction`, `PerfGroup`, `PerfPinned`, `PerfView`, `build_perf_view`, `toggle_in_set`, `sparkline_points`.

**`rail_groups`**: `activity_key` to `surfaces::keys`; everything else to `app:rail/groups.rs` (which then imports `activity_key` from surfaces).

**`launch_failure`**: `UPDATE_PROMPT_TOKEN`, `update_prompt_cli_of`, `spawn_failed_copy` to `surfaces::launch_error`; `LaunchFailure`, `RestartChoice`, `restart_after_failure` to `app:focus/launch_failure.rs`.

**`theme_mode`**: `Palette` (with its methods) and `ThemeKey` (with `ALL`, `is_dark`, `terminal_key`) to `keitora_terminal::themes`; `ThemeMode`, `PALETTES`, `THEME_MODES`, `resolve_key` to `app:theme/mod.rs`. The files that name `Palette` or `ThemeKey` (`app:cli.rs`, `focus/tests.rs`, `focus/tests/settings.rs`, `group.rs`, `theme/mod.rs`) import them from `keitora_terminal::themes`.

**`pane_overlays`**: `PaneStatus` is deleted. `UpdateHint`, `PaneOverlaySpec`, `PaneOverlayInputs` and `compose` merge into `app:focus/pane_overlays.rs`, which already imports the module. `compose` takes `keitora_terminal::pane_status::Status`. `app:pane_overlay_store.rs`, its tests and `focus/mod.rs` change `PaneStatus::X` to `Status::X`.

**`brand`** (single identity; the preview retirement has already removed `pick`, `IS_MAIN` and the `PREVIEW` table, so what moves is `BRAND`, `APP_NAME` and `THE_APP`): define `pub const APP_NAME: &str = "Keitora";` and `THE_APP` directly in `surfaces::brand`. The model's `#[path = "../../app/src/shell/brand.rs"] mod tables;` include (a lower crate reading app source) is not carried over. `app:shell/brand.rs` stays (`build.rs` and the bundle tool include it by path) and gets a test asserting `MAIN.app_name == keitora_surfaces::brand::APP_NAME`.

### Shared rule created here: `keitora_tasks::rules::validate_worktree_name`

Create `crates/keitora-tasks/src/rules.rs` (declared `pub mod rules;` in `lib.rs`) with:

```rust
/// A new worktree's name, or why it is refused: blank, a path separator, `..`, a leading `.`,
/// or a name the project already has. Does not trim.
pub fn validate_worktree_name(name: &str, existing: &[String]) -> Result<(), String>;
```

Words are exactly those in `keitora-tasks/src/discovery.rs:244-256` (`"worktree name must not be empty"`, `"invalid worktree name {name:?}: must not contain '/', '\\', '..', or start with '.'"`, `"worktree {name:?} is already configured"`). Only the blank test changes: `name.trim().is_empty()` (the model's copy refused a blank name; the real one did not). `create_worktree_in` in `discovery.rs` calls it (mapping `Err(m)` to `Error::Config(m)`); `demo:mock.rs` `create` calls it and pushes the name unchanged (the model's copy trimmed; the real path does not, and the two now agree). The model's `validate_worktree_name` tests move here, rewritten for the no-trim semantics, as `a_blank_name_is_refused`, `a_separator_or_dotted_name_is_refused`, `an_existing_name_is_refused` and `a_clean_name_is_accepted`. [05-surfaces-and-demo.md](05-surfaces-and-demo.md) adds the other rules to this file.

## Interfaces with other docs

- Needs [09-layout-tauri-preview.md](09-layout-tauri-preview.md): W10a path moves first (the model crate does not move as a unit); the preview retirement removes `pick`, the `main-identity` feature and `Identity::Preview` before this stage.
- Needs [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): `signoff` and `recovery::LIVE_LANES_NEED_RELAUNCH*` are deleted there (the move table assumes both gone).
- Needs [04-server-and-sessions.md](04-server-and-sessions.md) only for the edge direction: `keitora-surfaces` depends on `keitora-terminal` (the pane source), so `keitora-terminal` must never depend on `keitora-surfaces`. This doc keeps that true (paste wording, `Palette`/`ThemeKey`, `PaneStatus`).
- Provides to [07-view-intents.md](07-view-intents.md) and [05-surfaces-and-demo.md](05-surfaces-and-demo.md): the new homes of the types and view logic (W7 -> W8 -> W6), and `keitora_tasks::rules` with its first function. 05 adds `keitora_surfaces::{DriveAction, PerfLease}`, the other `keitora_tasks::rules` functions and `keitora_surfaces::rules` on top of this layout.
- Provides to [08-harness.md](08-harness.md): nothing new; the harness imports the `keitora_surfaces`/`keitora_app` paths from this stage.
- [11-docs.md](11-docs.md): `docs/architecture.md` loses its `model` row; `gpui/packaging/README.md:35` names `keitora_ui_model::brand`.

## Commit plan

Every commit builds and runs the touched crates' tests. Moves (`git mv`) are separate from edits. No task IDs in any message.

1. `refactor(app): turn rail, banners, theme, a11y and perf_overlay into directories` (the pure conversions above).
2. `refactor(model): drop the unused resync interval` (`resync_interval_for_backend` and its tests).
3. `refactor(tasks): own the worktree-name check in a rules module` (creates `rules.rs`; `discovery.rs` and the Demo call it; deletes the model's copy and its tests, which moved).
4. `refactor(model): split each wire half from its view half in place`. Create `settings_wire`, `agent_updates_wire`, `updates_wire`, `transfer_wire`, `drive_wire`, `perf_wire`, `tasks_wire`, `launch_error_wire` and `keys_wire` modules in the model crate holding the items listed above, with `pub use` from the old modules so no importer changes. Delete `HERDR_FLOOR` here and switch the Demo to core's.
5. `refactor(surfaces): move the whole modules and the wire modules out of the model crate`. `git mv` the whole modules and the `*_wire` files into `crates/keitora-surfaces/src/` under their final names; rewrite every `keitora_ui_model::X` import for them (the grep lists them). This is the one commit that edits the Demo's and live's imports. Add `keitora-surfaces`'s new dependencies (none beyond `serde`, `serde_json`, `futures`).
6. `refactor(terminal): own the theme keys and drop the pane status mirror`. Move `Palette`/`ThemeKey` into `terminal:themes.rs`; delete `PaneStatus` and the `From<Status>` impl; change `PasteHooks::refused` to take the refusal; move the two paste messages to `app:focus/pane.rs`; drop `keitora-ui-model` (and its `test-support` dev-dependency) from `terminal/Cargo.toml`.
7. `refactor(app): move the rail view logic next to the rail`: `rail_*`, `attention`, `badge`, `session_counts`, `activity`, `stage`, `layout`, `modifier_hint`.
8. `refactor(app): move the board view logic next to the board`: `board_lanes`, `board_dispatch`, `lane_state`, `card_nav`, `tag_filter`, `inspector`, and `tasks_for_project`/`TaskCache` into `board/store.rs`.
9. `refactor(app): move the diff, settings and health view logic next to their views`: `diff_rows`, `diff_tree`, `deps`, `health`, the settings form half, `dispatch_steps`.
10. `refactor(app): move the banner, overlay and focus view logic next to their views`: `recovery`, `resume_notice`, the agent-update and update banner halves, `pane_overlays`, the transfer phase machine, the drive view half, `launch_failure`, the perf view half.
11. `refactor(app): move the dialog, shell and theme view logic next to their modules`: `dialogs`, `task_form`, `quit`, `toast`, `window_state`, `keymap`, `marquee`, `a11y_labels`, `color`, `project_hue`, `ThemeMode`.
12. `chore: remove the model crate`: delete `gpui/model`, its workspace member entry, every `keitora-ui-model` dependency and the `Cargo.lock` entry. `git grep keitora_ui_model` is empty.

Commits 7-11 may merge when the diff is small; the rule is that no commit mixes a `git mv` with a rewrite of unrelated lines. If a view module's importers are rewritten in a separate commit from its `git mv`, the move commit may leave a `pub use` bridge in the model crate; the bridge is deleted in the rewrite commit.

## Validation

- `git grep keitora_ui_model` is empty at the end; the count of `keitora_ui_model::` lines outside `gpui/model` falls with every commit.
- The tests move with their code. The model crate's `#[cfg(test)]` blocks and `transfer/tests.rs` are re-homed, not rewritten; the number of `#[test]` fns in the moved files is unchanged (compare `git grep -c '#\[test\]'` before and after each move commit). Test names that mention the React app are untouched.
- New tests (behaviour-named):
  - `crates/keitora-tasks/src/rules.rs`: `a_blank_name_is_refused`, `a_separator_or_dotted_name_is_refused`, `an_existing_name_is_refused`, `a_clean_name_is_accepted` (the model's tests, re-homed for the no-trim rule).
  - `app:shell/brand.rs`: `the_app_table_matches_the_surfaces_brand_name`.
  - `app:focus/pane.rs`: `a_local_size_refusal_reads_in_the_view_s_words` and `a_fallback_refusal_marks_its_size_as_an_estimate` (the two moved messages, now reached through `PasteHooks::refused(PasteRefusal)`).
  - `terminal:terminal_paste.rs`: `a_refusal_reaches_the_hook_unformatted`.
  - `terminal:themes.rs`: `every_theme_key_has_a_terminal_palette` (the existing `ThemeKey::ALL` loop over the local type).
- Test fix-ups, each in the commit that moves the item: `demo:mock_settings_tests.rs` (no `build_diff_base`), `demo:mock_tests.rs:2398` (it uses `attention::latch_state`; move that one test to `app:rail/attention.rs`, where the Demo is a dev-dependency), `live:sessions/launch_error.rs` and `live:sessions/tests.rs` (import from `keitora_surfaces::launch_error`).
- Before staging, these must all pass:
  - `cargo test --workspace`
  - `cargo clippy --workspace --all-targets -D warnings`
  - the main-identity CI configuration
  - the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md).

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering

Implementation order as given in the proposal (R19):

10. **W7**: model split.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 -> W8 -> W6.
- R16 before src-tauri is deleted.

## Singletonize notes

| Call | Source checked | Choice |
|---|---|---|
| Move table is complete | `gpui/model/src/lib.rs` (55 `pub mod`), `git grep keitora_ui_model` (about 735 lines) | Every module has a row. The proposal gave no target for `rail_group_view`, `modifier_hint`, `layout`, and `signoff` is deleted by W2. Placed: `rail/group_view.rs`, `rail/modifier_hint.rs`, `rail/layout.rs`. |
| `PaneStatus` | `model/src/pane_overlays.rs:14`, `terminal/src/pane_status.rs:8,186` | Merge into `Status` (identical 11 variants and derives) instead of moving a second copy. Delete the `From` impl. |
| `format` cannot reach `keitora-terminal` | `terminal/src/terminal_paste.rs:8,112-127`; 04's pane source puts surfaces above terminal | The terminal keeps no model or surfaces dependency: its two paste messages move to the app's only `PasteHooks` impl. The alternative (moving `format` into `keitora-core`, below terminal) would have changed 40+ imports. |
| `HERDR_FLOOR` | `keitora-core/src/deps/floor.rs:17`; only `demo:mock.rs` and its tests use the model's string | Deleted from the model; the Demo uses core's. The proposal listed it as a move to surfaces. |
| `validate_worktree_name` | `model/src/dialogs.rs:81`, `keitora-tasks/src/discovery.rs:244-256`; only the mock calls the model's copy | Moved here (W7) into a new `keitora_tasks::rules`, with `discovery.rs` calling it, so the Demo never needs a private copy. No-trim semantics, blank check uses `trim()`; this tightens the live path by refusing a blank name. |
| `dispatch_steps` destination | importers are `settings/dispatch.rs` and `settings/provider.rs` only | `app:settings/dispatch.rs` instead of the proposal's `board/dispatch_steps`. |
| `launch_failure` split | `live:sessions/launch_error.rs:84`, `sessions/tests.rs:1266,3437,3923` call `spawn_failed_copy`/`update_prompt_cli_of` | Seam half to `surfaces::launch_error` so `keitora-live` tests keep asserting the wording; the view half goes to the app. The proposal moved the whole module to the app, which would force live tests to import the app. |
| `resync_interval_for_backend` | `git grep` (only its own tests) | Deleted as dead code. |
| `brand` tables | `model/src/brand.rs:9` includes `app/src/shell/brand.rs` by `#[path]` | Surfaces defines its own `APP_NAME`; an app test pins equality. A lower crate must not include app source. |
| Six new view file names | proposal text vs "merge into existing modules" | Placed as `settings/form.rs` (merge), `banners/agent_update.rs`, `banners/update.rs`, `focus/transfer_phase.rs`, `rail/drive_badge.rs`, `perf_overlay/view.rs`. |
| Order conflict (cross-doc) | overview "Dependencies" numbered list (W10b is 9, W7 is 10) vs its constraint line "Package renames after W7" | This doc follows the numbered list and says how to read it if the other line wins. Whoever sequences the stages must pick one. |
| Open risks | | (a) `app:group.rs` (2706 lines), `store.rs` (3582) and `rail/mod.rs` (2922) import 10+ model modules each; the rewrite commits are large but mechanical. (b) `rail_tests.rs` and `focus/tests/*` use the model modules heavily; keep their assertions unchanged. (c) `theme.rs` has path-joining tests that W10a touches; rebase before converting it to a directory. (d) The Demo test that uses `attention::latch_state` moves to the app; the app must dev-depend on `keitora-demo` (it already does through `MockBackend` in its tests). |

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
