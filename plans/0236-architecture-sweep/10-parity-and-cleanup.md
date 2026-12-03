# 10 Parity ports, newly enabled operations, dead code (W11)

## Goal

Port the Tauri-only behaviour that matters (triaged under D8), test every operation newly enabled on the user's home, delete dead code, and fix stale wording that still describes the desktop app, the user's own Keitora, the preview or Tauri as present.

## Context

| # | Question | Decision |
|---|---|---|
| D8 | Tauri-only behaviour | Triage it, port what matters, and delete the rest with a note (W11). |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R14 | **Polling stays (2.5 s). The same tick also checks the registry and `keitora.toml` mtimes**, emits a projects event, and refreshes lanes. No watcher thread. | The CLI polls requests every 200 ms with 30–300 s timeouts (`keitora-cli/src/drive.rs:72-161,641`), so nothing assumes near-instant serving. The real loss from dropping Tauri's `db_watch` was registry changes: a project added from the CLI doesn't appear until restart. |
| R21 | **The transfer confirm preview (M) stays in scope.** | It is the one irreversible flow that lost a safety confirm in the port. The core helper is ready (`keitora-core/src/transfer/transcript.rs`, `build_preview`). |

Related decision: D8 (triage Tauri-only behaviour, port what matters, delete the rest with a note). Risk quoted: real-data safety is mitigated by "a test per newly enabled operation (W11)".

**Where W11 sits.** W11 runs after W2 (modes), W6 (Surfaces) and W8 (view intents), and after W10 has deleted `src-tauri`. Paths are given as on `02a51945` (`gpui/...`, `crates/...`); after W10a the app is `crates/keitora-app`, after W6 the backend trait is the Surfaces (the two new methods below go on the **Sessions** Surface; if W6 has not landed they go on `Backend` with the same signatures). Because `src-tauri` is gone by then, anything W11 ports from it is read from git history: `git show <C5>^:src-tauri/src/transfer_registry.rs` where `<C5>` is the commit of 09's `refactor!: remove the Tauri and React app`. The first W11 commit (core move, section 2) only adds code to `keitora-core` and may be cut ahead of that deletion so the source is still in the tree (see Singletonize notes).

## Design

### 1. Triage of src-tauri (D8)

- Already covered: status.db publishing (`publish_views`), notifications, clipboard images, Antigravity trust, open folder/shell, quit, CLI install, and every Backend-shaped command.
- Ported here: transfer confirm with preview (`preview_claude_transfer`), transfer diagnostics (`transfer_diagnostics`), the registry part of `db_watch` (R14).
- Obsolete, deleted with W10 and not ported: `latency_probe`, the PTY bridge, the XDG leak notice, `drive_set_open_projects`, and the rest of `db_watch` (the poll covers the task DBs).
- Not ported, by decision (recorded so nobody re-triages): the React confirms for Codex to Claude (the lossy summary handoff), for Switch (starts a new conversation) and the "mid-turn" note. R21 scopes the preview to the irreversible Claude to Codex import. The Codex to Claude and Switch confirms are a one-function addition later (`transfer_confirm` below takes the target and can grow a second arm).

### 2. Port: transfer diagnostics (S). Core move first

Move the two functions and their tests from the deleted `src-tauri/src/transfer_registry.rs` (git history, see above) into `crates/keitora-core/src/transfer/registry.rs`, next to `home_candidates`, `scrub_with` and `TransferRegistry::last_trail` (the pieces they already use). New signatures:

```rust
/// The user-copyable diagnostics text for one worktree's trail. `home` is replaced with `~`
/// in every detail string and in the header; sensitive keys are redacted again.
pub fn render_diagnostics(project: &str, worktree: &str, snap: &TrailSnapshot,
                          home: Option<&str>, app_version: &str) -> String;
pub fn diagnostics_text(registry: &TransferRegistry, project: &str, worktree: &str,
                        home: Option<&str>, app_version: &str) -> Option<String>;
```

The only change to the body: the header line `app: keitora {version} ({os}/{arch})` takes `app_version` instead of `env!("CARGO_PKG_VERSION")` (core's version is not the app's). Tests move with the functions (the `snap`/`entry` helpers and every `render_diagnostics` test in the old `mod tests`); add `the_header_names_the_version_it_is_given`.

Surface method (Sessions):

```rust
/// The home-scrubbed diagnostics text of `worktree`'s last transfer trail in `project`
/// (resolved name), `None` when it has none.
fn transfer_diagnostics(&self, project: &str, worktree: &str) -> BackendFuture<Option<String>>;
```

Live (`keitora-live`, the Sessions module that holds `flows/transfer.rs`): `state.transfers` is the `TransferRegistry` (`State.transfers`); the impl calls `keitora_core::transfer::registry::diagnostics_text(&state.transfers, project, worktree, home, env!("CARGO_PKG_VERSION"))` where `home` is the Run settings' user home (the same value `live_claude_projects` is built from; never an env read, W1 rule). Mock and Demo: return a scripted `Option<String>` (`MockBackend::set_transfer_diagnostics`), default `None`.

**Toast action ("Copy diagnostics").** Today `pane_overlay_store.rs` handles `TransferEffect::Toast { message, tone, .. }` and drops the `diagnostics` flag, and the model's flag is a bare `bool`. Changes:

1. Model (`TransferEffect::Toast` in the transfer phase module that W7 left in the app crate): replace `diagnostics: bool` by `diagnostics: Option<(String, String)>` (project, worktree). `finish(...)` fills it from the removed entry `e` when its `diagnostics` argument is true. Update the model tests that assert `diagnostics: true` to `Some((project, worktree))`.
2. `toast.rs`: remove the `#[cfg(any(test, feature = "screenshot"))]` gate on `Handlers::on_action` (production needs it now).
3. `PaneOverlayStore::run_effect`, arm `TransferEffect::Toast`: build `Toast::new(tone, message)`; when `diagnostics` is `Some((project, worktree))`, call `.action("Copy diagnostics")` and `toast::show_with(cx, toast, Handlers::on_action(move |_, cx| copy_diagnostics(backend.clone(), project.clone(), worktree.clone(), cx)))`; otherwise `toast::show` as today.
4. New `fn copy_diagnostics(backend: Arc<dyn Backend>, project: String, worktree: String, cx: &mut App)` in `pane_overlay_store.rs`: awaits `transfer_diagnostics`; `Ok(Some(text))` -> `cx.write_to_clipboard(ClipboardItem::new_string(text))` then `Toast::info("Diagnostics copied.")`; `Ok(None)` -> `Toast::info("No diagnostics available.")`; `Err(e)` -> `toast::failure(cx, Some("Could not copy diagnostics"), &e)`. The three strings are the React app's (`copyTransferDiagnostics`).

### 3. Port: transfer confirm with preview (M)

**Core.** No change: `keitora_core::transfer::transcript::build_preview(&Path) -> Result<ConfirmPreview, String>` and `find_live_claude_jsonl(projects: &Path, worktree_cwd: &Path)` stay as they are. `ConfirmPreview` (core) is `Serialize` only, so the Surface type is a mirror.

**Surface type** (`keitora-surfaces`, `transfer` module, next to `TransferOutcome`):

```rust
#[derive(Clone, Debug, PartialEq)]
pub struct TransferPreview { pub path: String, pub filename: String, pub mtime: String, pub first_user_line: String }
```

**Surface method** (Sessions):

```rust
/// Lock-free read, no side effects: the live Claude transcript of `worktree` in `project`
/// (resolved name), as the transfer confirm shows it. Refuses a worktree that does not run Claude.
fn transfer_preview(&self, project: &str, worktree: &str) -> BackendFuture<TransferPreview>;
```

**Live impl** (`keitora-live`, `flows/transfer.rs`, new `pub(crate) fn preview(state: &State, project: &str, worktree: &str) -> Result<TransferPreview, BackendError>`, run on the worker with the other blocking reads): resolve the project and worktree path with the same helper `flows::transfer::spawn` uses (no second resolution), then `keitora_core::transfer::preview_source_check(keitora_core::transfer::source_cli(&user, &config, worktree))` (an error maps to `BackendError::Invalid(msg)`), then `find_live_claude_jsonl(&home.claude_projects, &cwd)` where `home.claude_projects` is the `TransferHome` field the import itself uses, so preview and import can never disagree about where transcripts live (a `None` maps to `BackendError::Unavailable("Claude's projects folder is not known")`), then `build_preview(&path)`; map the core `String` error to `BackendError::Failed`. Convert `ConfirmPreview` to `TransferPreview` field by field.

**Mock and Demo:** `MockBackend::set_transfer_preview(Result<TransferPreview, BackendError>)`; default `Ok` with `filename: "00000000-0000-4000-8000-000000000000.jsonl"`, `mtime: "2026-01-01T00:00:00+00:00"`, `first_user_line: "Fix the failing build"`, `path: "C:/Users/x/.claude/projects/proj/00000000-0000-4000-8000-000000000000.jsonl"`. The mock records `Action::TransferPreview { project, worktree }`.

**Passing the confirmed path.** `jsonl` already exists on `transfer_worktree(project, worktree, to, jsonl: Option<String>)` and in `flows/transfer.rs` `Mode::Transfer { to, jsonl }`; the import validates it (`confirmed_claude_jsonl`). Plumb it:

- `pane_overlay_store::start(backend, resolved, worktree, to, mode, jsonl: Option<String>)`; the `Transfer` arm passes `jsonl` to `transfer_worktree`, the `Switch` arm ignores it.
- `PaneOverlayStore::begin(resolved, worktree, to, mode, jsonl: Option<String>, cx)`; `begin_drive_swap` passes `None` (a driver's swap has its own confirm, `drive_swap_confirm`, and is unchanged).
- `RailIntent::TransferDirect` (07) gains `jsonl: Option<String>`.

**Rail flow** (`rail.rs`, `RailView::transfer`, which today calls `PaneOverlayStore::begin` straight away). For `mode == TransferMode::Transfer` and `to == CliKind::Codex`, with a dialog host:

1. `select_lane` as today, then spawn: `let preview = controller.run(RailIntent::TransferPreview { resolved, worktree }).await` (new intent in 07's enum; `Done::Preview(Result<TransferPreview, BackendError>)`).
2. `Err(e)`: `toast::failure(cx, None, &e)` and stop (React toasted `String(e)`; nothing has happened yet).
3. `Ok(p)`: `let ask = dialog::confirm::confirm(&host, transfer_confirm(worktree, &p), cx)`; anything but `Choice::Confirm` stops, with no side effect.
4. On confirm, `PaneOverlayStore::begin(resolved, worktree, Codex, Transfer, Some(p.path), cx)`. Without a dialog host it never starts unasked (same rule as `kill_session`).

`transfer_confirm(worktree: &str, p: &TransferPreview) -> ConfirmOptions` lives beside `kill_confirm`/`remove_confirm` in `rail.rs` (pub(crate), pure, unit-tested):

- title: `Transfer {worktree} to Codex?`
- body: `Codex will import this Claude session and it cannot be undone:\n• {filename} (modified {mtime})\n“{first_user_line}”\n\nIf this isn't the session you expect, cancel and check the worktree first.`
- confirm label `Transfer to Codex`, `.danger()`, cancel label `Cancel` (the React copy, without the mid-turn paragraph, see triage).

Every other transfer (`Switch`, Codex to Claude, a driver's swap) starts exactly as today.

### 4. Port: registry refresh on the poll tick (R14)

Source: `gpui/backend/src/poll.rs` (`Poller::run_once`, `Revisions::tick`, `Moved`, `PERIOD` = 2500 ms) and `State.home.registry` (`real.rs`, the registry file path).

**What is stamped.** Each tick reads, with `std::fs::metadata` only (never opens for write, never reads the content):

- the registry file, `state.home.registry`;
- for every project the registry lists, `<project root>/keitora.toml`, the root from `state.read_configs(&state.load()?)` (each `ProjectConfig.root`). When `load()` fails (an unreadable registry) only the registry file is stamped, and the tick keeps its existing "skip, keep the last view" behaviour for the DB halves.

A stamp is `Option<(SystemTime, u64)>`: the modified time and the length (`None`: missing). Both are compared because two writes inside one timestamp tick can leave the mtime equal.

```rust
#[derive(Default, PartialEq, Clone)]
struct RegistryStamp { registry: FileStamp, projects: BTreeMap<PathBuf, FileStamp> }
type FileStamp = Option<(std::time::SystemTime, u64)>;
```

`Revisions` gains `registry: Option<RegistryStamp>` (`None` until the first tick sets the baseline, exactly like the DB halves) and `Moved` gains `projects: bool`. `Revisions::tick` sets `moved.projects = true` when the new stamp differs from the last, never on the baseline tick.

**What is emitted.** A new event, `Event::ProjectsChanged` (`keitora-surfaces`, next to `ProjectsReordered`, doc: "the registry or a project's `keitora.toml` changed on disk: re-read the project list, the active project and every lane"). In `run_once`, before `SessionsChanged`:

```rust
if moved.projects {
    state.send(Event::ProjectsChanged);
    for name in &moved.names { state.send(Event::DrivesChanged { project: name.clone() }); }
}
```

(`moved.names` is already every project's resolved name read this tick; a project added or removed is in it or gone from it.)

**What the app does with it.** `route_event` (`store.rs`):

```rust
Event::ProjectsChanged => (vec![], vec![Read::Projects, Read::Current, Read::Overview,
                                        Read::Worktrees, Read::Sessions, Read::Hints, Read::ActiveTasks]),
```

That is the lane refresh: the project list, the active project, the overview tiles, the active project's worktrees (lanes), sessions and tasks. Drives follow through the `DrivesChanged` events. `settings/form.rs` (the match on `Event::ProjectChanged(_) | Event::ProjectsReordered(_)`) adds `Event::ProjectsChanged` so an open settings form re-reads. `MockBackend` and the Demo world never emit it on their own; the mock gets `MockBackend::registry_changed()` which pushes it, for app tests.

**Self-writes.** The app's own registry writes (reorder, set active, remove, onboard) also move the mtime, so the next tick emits `ProjectsChanged` once after each. Decision: accepted. The reads are idempotent (`RailStore::apply` returns an empty change set for equal data), so it costs one extra read per write and no redraw. The existing test `an_unreadable_registry_skips_a_tick_and_keeps_the_last_view` rewrites the registry with its own bytes; it counts only `SessionsChanged`, so it still passes.

**Cost.** One `metadata` call plus one per registered project per 2.5 s tick, on the worker thread the tick already runs on.

### 5. Newly enabled operations: one test each, on a Test home

W2 enables these on the user's home and adds a test in the commit that enables it ("Each newly enabled operation gets a test ... in the commit that enables it", 02). W11 owns the **checklist**: a table that names each test and where it lives, and a scan test that keeps it true. First W11 step for each row: `git grep -n "<name>" -- gpui crates` (excluding `plans`). If the test exists under another name, put that name in the table and add nothing; if it does not exist, add the test below. All run through the Surface on `keitora-test-home`, with a `MockBackend`-free live subject.

| Operation | Surface method | Test (file) | Asserts |
|---|---|---|---|
| set active | Projects `set_active_project` | `set_active_switches_and_tells` (contract, run by `keitora-live`) plus `set_active_writes_the_registry_of_the_test_home` (`keitora-live` `real_tests.rs`) | the Test home's registry file names the new active project, the event fires once, an unknown key is refused |
| reorder | Projects `reorder_projects` | `reorder_persists_a_permutation` (contract) plus `reorder_rewrites_the_test_homes_registry_order` | the registry file's order equals the request; a non-permutation is refused and leaves the file |
| remove project | Projects `remove_project` | `remove_project_drops_the_registry_entry_and_leaves_the_folder` (`real_tests.rs`) | the entry is gone from the Test home registry, the project folder and its `keitora.toml` are untouched, the active project falls back |
| diff base | Diff `set_diff_base` | `set_diff_base_tells_once_and_keeps_the_worktrees` (contract) plus `a_diff_base_is_saved_in_the_test_homes_registry` | the registry entry carries the base; the worktree list is unchanged |
| legacy import | Projects `detect_legacy`, `migrate_legacy` | `migrate_legacy_imports_the_old_projects_into_the_test_home` | detect names the legacy file, migrate returns the new active project, running it twice imports nothing the second time |
| worktree removal (confirm) | Projects `set_worktrees` with an entry dropped | `set_worktrees_drops_an_entry_without_touching_its_folder` plus the existing window test of the picker's confirm in `dialog/worktree_picker.rs` | the registry loses the entry, the folder remains; the confirm stays in the dialog (no Surface change) |
| task DB create | Tasks `task_new` on a project with no DB yet | `the_first_task_creates_the_projects_task_db_under_the_test_home` | the DB file appears under the Test home's task dir and holds one task |
| task DB migrate (schema rule) | Tasks (any read after opening an older DB) | `an_older_task_db_is_migrated_and_a_newer_one_keeps_tasks_off` | an old-schema DB opens and reads; a DB with a newer schema refuses writes with the existing "task changes stay off until Keitora runs the same version" error (`keitora-tasks` `existing.rs`) |
| `RequestPass` | Sessions (health remedy `Remedy::RequestPass`, `health.rs`) | `a_request_pass_remedy_serves_the_pending_requests_of_its_project` (`health_tests.rs`) | a filed drive request in the Test home is served by the remedy, and only for the named project |
| deps install | Settings `deps_install` | `an_install_runs_to_done_and_tells` (settings contract) | the install reaches `Done` on the Test home's tools with `DepsProgress` events |
| deps upgrade (confirm) | Settings `deps_install` after the upgrade prompt | `the_upgrade_confirm_gates_the_install` (`dialog/deps_upgrade.rs` window test) plus `an_upgrade_restarts_herdr_only_after_the_confirm` | a declined confirm calls nothing; a confirmed one calls the install once |
| settings writes | Settings `save_project_settings`, `save_user_settings`, `set_skip_permissions`, `commit_settings_to_project` | `the_project_form_saves_and_reads_back`, `the_user_form_and_skip_permissions_read_back`, `every_settings_write_resolves` (settings and main contracts) plus `settings_writes_land_in_the_test_homes_files` | the Test home's `keitora.toml` and project file change; no path outside the Test home is written |

Checklist guard: `every_newly_enabled_operation_has_a_test` in `keitora-live` `real_tests.rs` reads the names in a `const NEWLY_ENABLED: &[(&str, &str)]` (operation, test name) and asserts, with `include_str!` over the test sources of `keitora-live` and `keitora-surfaces`, that each name appears as `fn <name>`. It fails the moment someone deletes or renames one.

New W11 tests for the ports (behaviour-named, no task IDs):

| Test | Where |
|---|---|
| `the_header_names_the_version_it_is_given`, plus the moved `render_diagnostics` tests | `keitora-core` `transfer/registry.rs` |
| `a_transfer_preview_names_the_live_claude_transcript`, `a_transfer_preview_refuses_a_codex_worktree`, `a_transfer_preview_refuses_a_transcript_outside_the_claude_projects_folder`, `a_transfer_confirmed_with_a_path_imports_exactly_that_transcript` (the import half already covered by `flows/tests.rs`; assert the `jsonl` reaches `Mode::Transfer`) | `keitora-live` `flows/tests.rs` |
| `transfer_diagnostics_is_none_without_a_trail_and_scrubs_the_home_with_one` | `keitora-live` `real_tests.rs` |
| `a_preview_failure_toasts_and_starts_nothing`, `a_declined_transfer_confirm_starts_nothing`, `a_confirmed_transfer_hands_the_previewed_path_to_the_backend`, `the_transfer_confirm_names_the_file_its_time_and_its_first_line` (the last is a pure test on `transfer_confirm`) | `rail_tests.rs` (window half) and `rail_controller_tests.rs` (call half, per 07) |
| `a_failed_transfer_toast_offers_to_copy_diagnostics`, `copying_diagnostics_writes_the_clipboard_and_says_so`, `copying_missing_diagnostics_says_none_is_available`, `a_transfer_toast_without_a_trail_has_no_action` | `pane_overlay_store` tests |
| `the_baseline_tick_and_a_quiet_tick_tell_no_projects_changed`, `a_rewritten_registry_tells_projects_changed_once`, `a_changed_project_keitora_toml_tells_projects_changed`, `projects_changed_also_tells_drives_changed_for_every_project`, `an_unreadable_registry_still_tells_projects_changed_when_its_file_changed_and_never_panics` | `keitora-live` `real_tests.rs` (use `poll_sessions_once()` as the neighbouring poll tests do) |
| `projects_changed_rereads_the_list_the_active_project_and_the_lanes` | `store.rs` tests (beside the other `route_event` tests) |

### 6. Dead code

Re-verified with `git grep -n -w <name> -- . ':!src-tauri' ':!plans' ':!docs'` on `02a51945`, and re-run after W10 (no `src-tauri` left, so the exclusion is a no-op). Each decision is final unless the re-run shows a new caller.

**Delete (no caller left once `src-tauri` is gone; tests that only exercise them go too):**

| Item | File | Notes |
|---|---|---|
| `resolve_claude_path` and its three tests (`config.rs` around 7643-7656), the `lib.rs` re-export entry | `keitora-tasks` `config.rs`, `lib.rs` | also drop the doc sentences naming it: "Generalizes the legacy `resolve_claude_path`" (`resolve_cli` doc) and "mirroring [`resolve_claude_path`]" (`resolve_keitora_path` doc) |
| `windows_keitora_bin_dir`, `ensure_windows_keitora_alias`, `refresh_alias`, `prepend_path` (all `#[cfg(windows)]`), the `BIN_DIR` once-cell they use, their tests (the `prepend_path_*` and `refresh_alias_*` tests, around 7566-7635), and the `lib.rs` line `pub use config::{prepend_path, windows_keitora_bin_dir};` | `keitora-tasks` `config.rs`, `lib.rs` | the four were one chain used only by `src-tauri` (`herdr/env.rs`, `cli_install.rs`, `host.rs`). The earlier draft of this doc listed only `windows_keitora_bin_dir`; the chain would have left three unused functions under `-D warnings` |
| `keitora_core::platform::process_is_alive` (both `imp` arms and the `pub use`) | `keitora-core` `platform.rs` | **Not deleted: gated.** Its own unit tests (`pid 0`, the running pid, an unused pid) still use it and the header already says "tests only". Put `#[cfg(test)]` on both `imp` fns and on `pub use imp::process_is_alive`; keep the tests. The earlier draft said delete; that would delete passing tests of live behaviour |

**Keep, with the reason (do not narrow or delete):**

- `keitora_tasks::managed_keitora_bin_dir`: after the chain above it has no code caller, but `gpui/backend/clippy.toml` names it as a disallowed method; clippy fails on a disallowed path that does not resolve. Keep it. Condition: if W2/W5 removed that clippy entry, `git grep -w managed_keitora_bin_dir -- ':!plans'` shows only the definition and `lib.rs`; then delete it and its re-export.
- `keitora_tasks::unix_spawn_path`: used by `keitora-core` (`agent_updates/version.rs`, doc in `transfer/codex_env.rs`). Cross-crate, stays `pub`. (The earlier draft listed it for narrowing.)
- `keitora_tasks::ProviderSpec`: the return type of the public `CliKind::spec()`; narrowing it is a private-type-in-public-API error. Stays `pub`. (Same.)

**Narrow `pub` to `pub(crate)`** (callers only inside the defining crate once `src-tauri` is gone; for a re-exported item, delete the `pub use` entry in the same commit; compile after each crate):

| Item | Crate and file | Remaining callers (inside the crate) |
|---|---|---|
| `kill_group_kill` | `keitora-core` `platform.rs` (both arms and the `pub use`) | `transfer/app_server.rs` |
| `procs::cmd_of`, `procs::hide_window`, `procs::truncate_at_char_boundary` | `keitora-core` `procs.rs` | `activity/progress/procs.rs`, `perf/sampler.rs`, `agent_updates/version.rs`, `deps/mod.rs`, `transfer/{app_server,handoff}.rs` |
| `session::normalize_cpu` | `keitora-core` `session.rs` | `perf/sampler.rs` |
| `launch_error::sanitize_ui_tokens` | `keitora-core` `launch_error.rs` | the same file |
| `deps::herdr_var_names` | `keitora-core` `deps/mod.rs` | the same file |
| `projects::project_overview` (and its `pub use` in `projects/mod.rs`) | `keitora-core` `projects/overview.rs` | the same file; `project_overviews` stays `pub` |
| `registry::resolved_project_name` | `keitora-core` `projects/registry.rs` | the same file (and any `pub use`) |
| `codex_env::codex_home_dir` | `keitora-core` `transfer/codex_env.rs` | the same file |
| `cached_login_path` (and its `lib.rs` entry) | `keitora-tasks` `config.rs` | the same file |
| `discover_claude` (both `cfg` arms, and its `lib.rs` entry) | `keitora-tasks` `config.rs` | `discover_cli` |

If any re-run grep shows a caller in `gpui/`, `tools/` or another crate, that item stays `pub` and the row is struck with the caller named in the commit body (not an ID).

### 7. Stale wording

**Scope.** Comments, doc comments and strings that are not user-facing, plus fixture strings, that describe the desktop (Tauri) app, "the user's own Keitora" or "the preview" as present. User-facing refusal and toast strings that say "the preview", "sandbox", "sign-off", "permission" or "Settings switch" belong to W2 (02, wording rule and `brand::pick` sites); "Keitora Preview" and `keitora-gpui` names belong to 09 (C7, W10b). W11 does not redo those; it runs the sweep below at the end and fixes whatever is left.

**Exempt (they legitimately describe the app being migrated, or a frozen fixture):** `gpui/backend/src/first_run/*` (`TauriPrefs`, the `tauri.localhost` origins, the WebKit and WebView2 readers and the "desktop app's" resume DB and herdr server wording: the first-run migration from the Tauri app stays, 09), `tools/keitora-bundle`'s Tauri-updater oracle fixtures (R16), `crates/keitora-core/src/hooks/claude.rs:297` ("only on a build that has adopted the rename ..."; leave unless 09's rename touches it), `crates/keitora-core/src/transfer/handoff.rs:413,421` (the `App.tsx` there is test data for a file-name list, not wording; change both to `Rail.rs` / `App.rs` in the same test so no `.tsx` remains), the `gpui/backend/src/cli_notice.rs:9,13` lines that describe the *installed older Tauri app's* managed CLI copy are exempt only while that copy can exist; see row below.

**Sweep command** (run at the start and the end of the W11 wording commit; the end result is zero hits outside the exempt list):

```
git grep -n -i -E "desktop app|desktop \(Tauri\)|tauri|App\.tsx|the React|React app|user's own keitora|the preview|keitora preview" \
  -- crates gpui tools ':!gpui/vendor' ':!gpui/backend/src/first_run' ':!tools/keitora-bundle' ':!*.md' ':!*.lock'
```

W2 and 09 rewrite many of these lines; where the grep no longer hits, skip the row. The grep, not the table, is the source of truth for what is left.

**Replacement rules (apply to any hit not in the table):**

1. A sentence that contrasts this app with "the desktop app" ("as the desktop app does", "the desktop app's way", "unlike the desktop app"): delete the contrast and keep the behaviour ("as the app does" becomes the plain statement).
2. "the preview" as the name of this app: "the app" (comments) or delete (strings are W2's).
3. "Tauri-free" / "shared by the Tauri app and the GPUI app": "shared by the app, the CLI and the harness" (the actual consumers).
4. A `(#NNN)` or "Stage N" in a comment or string: delete it and state the behaviour (AGENTS.md).

**Table.** Current text is quoted from `02a51945`; the replacement is the exact new text (comment markers unchanged).

| File and location | Replace | With |
|---|---|---|
| `gpui/backend/src/poll.rs` module doc, lines 7-8 | `The desktop app watches the active project's DB file instead; polling every project read-only keeps the overview's lanes current too, with no file watcher.` | `Every project's DB is polled read-only, so the overview's lanes stay current with no file watcher. Each tick also stamps the registry file and every project's keitora.toml; when one changed it tells ProjectsChanged and DrivesChanged for every project.` |
| `poll.rs` ~206-208 (the comment above `serve_dispatch_requests`) | `Served on a sandbox, or for real projects' lanes whose preview pane runs an agent with the user's permission to change tasks while no Keitora app holds their status.db (the serve checks);` | `Served for lanes whose pane runs an agent allowed to change tasks (the serve checks);` |
| `gpui/backend/src/status.rs` lines 1-12 (module doc) | the whole paragraph naming a sandbox's lease, "the installed Keitora's own build", "never deleting it: the file is shared with every Keitora build", "It never reports a herdr snapshot or session rows", and "The preview never writes the user's own `status.db`" | `The app's status.db: it holds the lease of the status file and reports each project's presence, the session rows the poll read and the health findings, so the keitora CLI sees a live app that serves its requests. The file is recreated when no live writer holds it (keitora_tasks::no_live_writer says who does).` (this is R15's fix; W2 writes it, W11 only checks it is gone) |
| `status.rs:33` | `tells it from the desktop app; the installed Keitora's version as it is.` | `the app's version as it is.` (the whole doc line of `writer_version` becomes: `The version the writer row carries.`) |
| `gpui/backend/src/cli_notice.rs` 9-13 | `Nothing is copied: the desktop app's managed copy under %LOCALAPPDATA%\keitora\bin is its own, and a second writer would leave it stale (a build with the installed Keitora's identity owns that copy instead, and its health monitor refreshes it when PATH resolves it: crate::managed_cli);` and `a toast offers to link ~/.local/bin/keitora to it, as the desktop app does, but never over a link that already points at a CLI.` | `Nothing is copied: the managed copy under %LOCALAPPDATA%\keitora\bin is owned by the health monitor, which refreshes it when PATH resolves it (crate::managed_cli);` and `a toast offers to link ~/.local/bin/keitora to it, but never over a link that already points at a CLI.` |
| `gpui/backend/src/flows/drive_serve.rs:1` | `The CLI's drive send, reset and wake on a sandbox, the desktop app's way.` | `The CLI's drive send, reset and wake, served from the poll.` |
| `drive_serve.rs:189` | `The desktop app's wait texts the CLI shows, for what the preview can see.` | `The wait texts the CLI shows, for what the app can see.` |
| `drive_serve.rs:217` | `terminated lane, as the desktop app's does.` | `terminated lane.` |
| `drive_serve.rs:824` | `expire rows past the desktop app's age,` | `expire rows past the drive age,` |
| `gpui/backend/src/tasks.rs:11-14` | `Dispatch is the desktop app's (src-tauri/src/dispatch.rs, board mode): it always reserves the task on the lane, and types the task's dispatch steps into the lane's session only when that session runs on the preview's own server (the sandbox's, or a signed-off real project's shell lane) and can take input now (see dispatch_gate);` | `Dispatch always reserves the task on the lane, and types the task's dispatch steps into the lane's session only when that session runs on the app's own server and can take input now (see dispatch_gate);` |
| `crates/keitora-core/src/lib.rs:1-4` | `Keitora's Tauri-free backend core. The backend is moving out of the Tauri app (src-tauri) one module at a time, so both the Tauri app and the GPUI app can run it. What lives here so far:` | `Keitora's backend core, with no UI dependency. The app, the CLI and the harness share it. What lives here:` and line 30 `Nothing here depends on Tauri or GPUI.` becomes `Nothing here depends on a UI toolkit.` |
| `crates/keitora-core/Cargo.toml:6` | `Keitora's Tauri-free backend core: ...` | `Keitora's backend core: ...` (keep the rest of the sentence) |
| `crates/keitora-core/src/emit.rs:2,5` | `The Tauri app forwards events to the webview; tests record them.` and `(the Tauri app wraps its AppHandle)` | `The app forwards events to its views; tests record them.` and delete the parenthesis |
| `crates/keitora-core/src/diff/mod.rs:1-2` | `shared by the Tauri app and the GPUI app.` | `shared by the app and the harness.` |
| `crates/keitora-core/src/diff/watch.rs:12` | `the Tauri app's background notifier, specialised to one keyed, refcounted entry per worktree.` | `a background notifier, specialised to one keyed, refcounted entry per worktree.` (the sentence starts `The registry mirrors the N-sender stop pattern in`; keep it grammatical) |
| `crates/keitora-core/src/providers.rs:3-4` | `Discovery is the host's (the Tauri app's cached machine discovery, or a sandbox's own bin), so this never probes the machine.` | `Discovery is the host's (the app's cached machine discovery), so this never probes the machine.` |
| `crates/keitora-core/src/deps/service.rs:1151` | `(a test deleting its sandbox)` | `(a test deleting its Test home)` |
| `crates/keitora-core/src/transfer/flow.rs:485,495` | `isn't the sandbox fake` and `lies outside the sandbox` | `isn't the fake agent` and `lies outside the Test home` |
| `crates/keitora-core/src/agent_updates/version.rs:3` | `Shared by the Tauri app (whose caches live beside the transfer code) and` | `Shared by the transfer code and` (finish the sentence with its real second consumer) |
| `crates/keitora-core/src/drive/prompt.rs:2` | `shared by the desktop app and the preview, so both refuse and type the same way.` | `shared by every host, so all refuse and type the same way.` |
| `crates/keitora-core/src/herdr_agents.rs:2`, `settings.rs:1`, `server.rs:1`, `health/inputs.rs:3`, `health/mod.rs:9`, `hooks/{mod,fill,cli_install}.rs`, `projects/{open,sessions,overview,summary}.rs`, `status/turns.rs:289,1109`, `transfer/{seams,steps,handoff}.rs` | each "desktop app" / "Tauri" / "React app" phrase | rules 1-3 above; `projects/overview.rs:238` and `summary.rs:197` (`The JSON keys the React app and the GPUI model read ...`) become `The JSON keys the model reads ...` |
| `crates/keitora-tasks/Cargo.toml:6` | `shared task-DB library used by the CLI and the Tauri app.` | `shared task-DB library used by the app and the CLI.` |
| `crates/keitora-tasks/src/lib.rs:2` | `(from Phase 2) the Tauri app.` | `the app.` (the sentence lists the CLI and the app) |
| `keitora-tasks` `factory.rs:4` | `both the GUI (src-tauri) and the CLI (keitora-cli) should call open_backend` | `both the app and the CLI (keitora-cli) should call open_backend` |
| `keitora-tasks` `git.rs:2` | `(notably the Tauri app's diff subsystem)` | `(notably the diff engine)` |
| `keitora-tasks` `backend.rs:22,92` | `so the Tauri command can return it directly (a JSON object` and `a Tauri command that returns BoardSnapshot` | `so a host can return it as JSON (a JSON object` and `a host that returns BoardSnapshot as JSON` |
| `keitora-tasks` `existing.rs:39` | `stay off until the preview and Keitora run the same version` | `stay off until this build and the one that wrote the DB are the same version` |
| `keitora-tasks` `config.rs:49-50` | `as a sandbox pane's CLI and hooks do (the sandbox gives them KEITORA_HOME and KEITORA_CONFIG_HOME, not HOME, so they stay in the sandbox), and in a guarded test build ... where it lands in the test's own Keitora home or is refused.` | `as a pane's CLI and hooks do when the app gives them KEITORA_HOME and KEITORA_CONFIG_HOME (not HOME), and in a guarded test build ..., where it lands in the test's own Keitora home or is refused.` |
| `config.rs:2299` | `everything else, the Tauri app and the CLI among them,` | `everything else, the app and the CLI among them,` |
| `config.rs:2447-2449` | `as in a sandbox pane's process or an isolated development instance. A KEITORA_HOME alone (a user's own) leaves ~ the user's home.` | `as in a pane's process or an isolated development instance. A KEITORA_HOME alone leaves ~ the user's home.` |
| `config.rs:3689` | `existing consumers (CLI, Tauri) keep compiling unchanged.` | `existing consumers keep compiling unchanged.` |
| `config.rs:6739-6744` (test comments) | `A production build with no KEITORA_HOME (the Tauri app, the CLI on the live home): ~/.keitora is the user's own, as always.` and `A KEITORA_HOME of the user's own, alone, leaves ~ alone.` and `A sandbox pane's CLI and hooks have both: ~/.keitora is the sandbox's.` | `A process with no KEITORA_HOME (the app or the CLI on the home): ~/.keitora is the user's, as always.` and `A KEITORA_HOME alone leaves ~ alone.` and `A pane's CLI and hooks have both: ~/.keitora is the app's.` |
| `keitora-tasks` `dispatch.rs:12` | `each app (the desktop app, the GPUI app) supplies the writer` | `the app supplies the writer` |
| `keitora-tasks` `drive.rs:370` | `when the app that delivered names it (the preview does; the desktop app doesn't).` | `when the app that delivered names it (rows written by older builds don't).` |
| `keitora-tasks` `live_guard.rs:31` | `the binaries (the CLI, the desktop app)` | `the binaries (the app, the CLI)` |
| `keitora-tasks` `registry_lossless.rs:5` | `Another Keitora build writing the same file (the installed Tauri app beside a preview) may know keys this one doesn't,` | `Another Keitora build writing the same file (an older install beside a newer one) may know keys this one doesn't,` |
| `keitora-tasks` `discovery.rs:115` | `(a writer that may touch the registry alone, such as the preview on the user's real projects)` | `(a writer that may touch the registry alone)` |
| `keitora-tasks` `sqlite_backend.rs:15` | `all its current consumers — CLI, Tauri` | `all its current consumers — the app and the CLI` |
| `gpui/backend-api/src/backend.rs:4,89,257,314,376` | `Methods mirror the Tauri commands the React rail invokes`, `match the Tauri events`, `Each mirrors one Tauri diff command`, `the Tauri app's` (stop-all), `Mirrors of the Tauri task commands` | `Methods are the calls the rail and the board make.`, `are the events the views fold`, delete the sentence at 257, delete `the Tauri app's` at 314, `The task calls, on the active project's task store.` |
| `gpui/backend-api/src/contract.rs:1022` | `(as the Tauri app does)` | delete the parenthesis |
| `gpui/backend-mock` `mock.rs:1666`, `mock_tests.rs:1437,1861`, `mock_diff.rs:2,495`, `mock_diff_tests.rs:187`, `fixtures/diff_sources.json:2` | `The desktop app's refusals hold:`, `The desktop app's refusals:`, `with Tauri's messages`, `the spans exactly what the Tauri ...`, `the way the Tauri backend does`, test name `bases_resolve_like_the_tauri_backend`, `src-tauri's diff highlighter` | `The refusals hold:`, `The refusals:`, `with the backend's messages`, `the spans the diff highlighter produces`, `the way the live backend does`, test name `bases_resolve_like_the_live_backend`, `the diff highlighter` |
| `gpui/backend/src/flows/*.rs` (`agent_update.rs:2`, `drive.rs:93,219`, `drive_live.rs` multiple, `drive_swap.rs:1,41,43,53,90,96,426,432,503,523`, `guard.rs:609`, `tests.rs:693`, `transfer.rs:244,434`, `turns.rs:1,2,13,185`), `health.rs` (`1,26,28,121,147,151,156,162`), `drawer.rs:5-8` | "the preview" / "the desktop app" in comments | rules 1-2. The user-visible strings in this list (`"live lanes need the preview's own sessions"`, `"the preview leaves real projects as they are"`, `"the preview serves drive requests only in a sandbox"`, `"the preview never changes the keitora on PATH"`, `"the swap is no longer waiting for Keitora Preview"`) are W2's and 09's; they must be gone before W11 starts |
| `crates/keitora-core/src/herdr_bundle.rs:286,303` (test fixtures) | `"keitora-gpui.exe"` / `"keitora-gpui"` and `C:/x/Keitora Preview` | `"keitora-app.exe"` / `"keitora-app"` and `C:/x/Keitora` (the R1 rename; 09 renames these with the package, W11 only confirms) |
| `.github/workflows/*`, `tools/*` | `Tauri` in workflow comments | 09 (C6) owns them; W11 does not touch workflows |

After the wording commit the sweep command is clean, and `git grep -nE '#[0-9]{3,4}' -- <changed files>` is empty (AGENTS.md).

### 8. Commit boundaries (Conventional Commits, no IDs; each builds and runs the touched crates' tests)

1. `refactor(core): move the transfer diagnostics text into the transfer registry` : section 2's core move and tests. May land before 09's deletion; otherwise read the source from git history.
2. `feat(live): preview a transfer's transcript and report its diagnostics through the Sessions surface` : `TransferPreview`, `transfer_preview`, `transfer_diagnostics` on the Surface, live impl, Mock and Demo impls, contract cases (`a_transfer_preview_names_the_live_claude_transcript` etc.), `Handlers::on_action` ungated.
3. `feat(app): ask before an irreversible transfer and offer the failure's diagnostics` : `transfer_confirm`, `RailIntent::TransferPreview`, `jsonl` plumbing, the toast action, `copy_diagnostics`, the model change, tests.
4. `feat(live): refresh the project list and lanes when the registry or a project file changes` : `RegistryStamp`, `Event::ProjectsChanged`, `route_event`, the settings form match, poll tests, `MockBackend::registry_changed`.
5. `test(live): check every newly enabled operation has a test through its surface` : the table's missing tests, `NEWLY_ENABLED`, `every_newly_enabled_operation_has_a_test`.
6. `refactor(core): delete the code only the old app used` : section 6's deletes, the `process_is_alive` gate and the narrowing, one crate at a time within the commit.
7. `docs: describe the app as it is, not the desktop app or the preview` : section 7's table and the sweep.

## Interfaces with other docs

- Needs [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): W2's table defines the newly enabled operations and its commits add their first tests; W2 owns the user-facing wording rule and the `brand::pick` sites (section 7 scope).
- Needs [03-test-home.md](03-test-home.md): each newly enabled operation gets a test through its Surface on a Test home.
- Needs [05-surfaces-and-demo.md](05-surfaces-and-demo.md) and [04-server-and-sessions.md](04-server-and-sessions.md): the Sessions Surface carries `transfer_preview` and `transfer_diagnostics`; the Sessions module that holds `flows/transfer.rs` after W4 hosts the live impl; the poll lives in `keitora-live` after W4 (`poll.rs` keeps its name).
- Needs [07-view-intents.md](07-view-intents.md): `RailIntent::TransferPreview` and `TransferDirect.jsonl` are added to the rail's intents; the preview confirm is a view-side dialog await like `kill_session`'s.
- Needs [09-layout-tauri-preview.md](09-layout-tauri-preview.md): Tauri deletion happens before the src-tauri-only `pub` exports are narrowed; the first-run migration from the Tauri app stays (its `first_run/*` wording is exempt); 09 owns "Keitora Preview" and `keitora-gpui` renames and the workflows.
- Provides to [11-docs.md](11-docs.md): finished behaviour and wording the docs describe (registry refresh, transfer confirm and diagnostics).

## Validation

- `#[cfg(test)]` coverage for registry refresh (R14), transfer diagnostics and preview (R21): the test names in section 5.
- A test per newly enabled operation, through its Surface on a Test home: the table in section 5 and its scan test.
- Narrowed `pub` exports are each re-verified with `git grep` at implementation time (the table's rule: a caller outside the crate keeps the item `pub`).
- Rewrites state the behaviour without task IDs (for example `(#189)` in a comment is dropped).
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration (a no-op once 09 deletes the feature)
- the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path (a Claude to Codex transfer on a Test home shows the preview confirm with the Test home's transcript; a failed transfer offers "Copy diagnostics"). Nothing is launched against the user's live home without asking.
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

The registry refresh only calls `metadata` on that file; no test or smoke may write to the user's registry.

## Ordering

Implementation order as given in the proposal (R19):

14. **W11**: ports, newly enabled operation tests, dead code, wording.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

## Singletonize notes

| # | Call | Source checked | Choice |
|---|---|---|---|
| 1 | Dead-code list correctness | `git grep -w` on each name (excluding `src-tauri`, `plans`, `docs`) at `02a51945` | Corrected three items: `process_is_alive` is used by `keitora-core`'s own tests (gated `#[cfg(test)]`, not deleted); `unix_spawn_path` (used by `keitora-core` `agent_updates/version.rs`) and `ProviderSpec` (return type of `CliKind::spec()`) cannot be narrowed. Added the Windows alias chain (`ensure_windows_keitora_alias`, `refresh_alias`, `prepend_path`) that dies with `windows_keitora_bin_dir`. |
| 2 | `managed_keitora_bin_dir` | `gpui/backend/clippy.toml` names it | Kept; a clippy path that does not resolve fails `-D warnings`. Delete only if the clippy entry is already gone. |
| 3 | Where the diagnostics code comes from | `src-tauri/src/transfer_registry.rs`; 09 deletes `src-tauri` in C5, before W11 | **Cross-doc conflict with 09/00 ordering** (W10 before W11): the functions to port live in a file that no longer exists. Choice: commit 1 is pure `keitora-core` addition and may be pulled forward ahead of 09's C5; otherwise port from `git show <C5>^:...`. Recommend 09 or the stage plan pull it forward. |
| 4 | Which project string the Surface takes | `State.transfers` is keyed by the resolved name; `transfer_worktree` takes the same | `project` = resolved name in both new methods. |
| 5 | Diagnostics header version | `render_diagnostics` used `env!("CARGO_PKG_VERSION")` of the Tauri crate | Takes `app_version: &str`; live passes its own `CARGO_PKG_VERSION` (as `client_version` already does in `flows/transfer.rs`). |
| 6 | Toast action | `toast.rs` `Handlers::on_action` is `cfg(test/screenshot)`; model `TransferEffect::Toast.diagnostics` is a `bool` with no target | Ungate the constructor; change the flag to `Option<(project, worktree)>` filled in `finish`. |
| 7 | Preview scope | React `App.tsx` confirms for Claude to Codex (irreversible), Codex to Claude (lossy) and Switch | R21 scopes the irreversible one only. The other two and the mid-turn note are recorded as not ported. No GPUI confirm exists for any of them today (`git grep` of the React copy in `gpui/` finds nothing). |
| 8 | Registry stamp | `Revisions::tick`, `State.home.registry`, `ProjectConfig.root`, the `keitora.toml` join in `keitora-tasks` | `(modified, len)` of the registry and of each project's `<root>/keitora.toml`; `metadata` only; baseline tick silent; one new `Event::ProjectsChanged` plus a `DrivesChanged` per project. `ProjectsReordered` was not reused (it means "the display order changed" and carries the order). |
| 9 | Self-writes also trigger the event | the app's registry writes (`reorder_projects`, set active) | Accepted: one idempotent re-read per write. Alternative (record the stamp after each write) rejected as extra state for no visible gain. |
| 10 | Newly enabled operations | `02` table, contract test names in `backend-api/src/{contract,settings_contract}.rs`, `health_tests.rs` | W2 owns the first tests; W11 owns the checklist (table plus a scan test). "Worktree removal" has no Surface method of its own: it is `set_worktrees` with an entry dropped (registry only, the folder stays); the confirm is the picker dialog's. |
| 11 | Stale wording volume | `git grep` shows about 585 hits for the sweep terms across `crates` and `gpui` (most are W2/09 strings, `first_run/*`, and tests) | Table covers the named sites and every `crates/` comment hit; the rest follow four rules, and the end state is a zero-hit grep outside the exempt list. W11 does not redo W2's user-facing strings or 09's renames. |
| 12 | `store.rs` line refs | `route_event` is at `store.rs:265` | Referenced by symbol throughout. |

Open risks:
- The first-run migration (`first_run/*`) keeps the "desktop app" vocabulary by design; if a later task retires the migration, its wording goes with it.
- `RegistryStamp` reads `read_configs` each tick; on a registry with an unresolvable project that project simply has no stamp (it is left out), so a change to its `keitora.toml` is only seen through the registry stamp. Accepted.
- The transfer confirm needs a dialog host; a rail that is the window's root (no host) never starts a transfer. This matches `kill_session` and is deliberate.
- `Event::ProjectsChanged` is a wire change to the Surfaces; the Demo world does not emit it and the contract suite has no case for it (the poll is live-only). Covered by the `keitora-live` poll tests.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
