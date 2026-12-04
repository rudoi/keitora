# 0104 drive: the DriveBanner's three actions, the rail refresh, and the CLI contract

Binding design after refine cycles 1 and 2. Shared types and the guard are in `seams-and-guard.md`
(**SG**); transfer is `transfer.md`; updates are `agent-updates.md`. Paths are repo-relative; line numbers
are at HEAD (`b571ba86`). "0103:" marks a path on the unmerged branch
`llm/andrew/keitora/0103-gpui-real-terminals`.

## 0. What is and isn't served
- **Served on the real backend (sandbox only for writes):** `drives_list`, `drive_take_over`,
  `drive_pause`, `drive_release`, `DrivesChanged{project}` on every change (action or CLI), and the CLI's
  pane verb **`read`**. The other four pane verbs are **refused quickly** with an exact reason (§4).
- **Not served, and why (R-M6):** `send` needs the session engine's gate (`status.db` publisher, herdr agent
  snapshots, `dr §1.4`); a weaker GPUI-only gate could type into a busy agent. `reset`, `wake` and `swap`
  need the window's confirm events (`drive://restart`, `drive://swap`), which the `Backend` trait lacks
  (`dr §3`). `wait` needs the engine's `drive_turns` rows, so it does **not** work without an app (the
  earlier claim is withdrawn). `drive`, `release`, `drives`, `prompts` and `answer` need no app and work
  in a sandbox pane. Every item above that isn't served is listed for the human at `review_gate`, with the
  note that a `send` filed without `--wait` exits 0 and its refusal shows only in `keitora wait`.
- `drives_list` is a **read** and, like every other read on the real backend, doesn't require a sandbox.
  Everything that writes, and the request serving, starts at `FlowGuard::require_sandbox` (SG §3).

## 1. Core: `keitora_core::drive` (stage 3)

`crates/keitora-core/src/drive.rs` becomes a directory: `drive/mod.rs` and `drive/request.rs` (add
`pub mod drive;` to `crates/keitora-core/src/lib.rs`).

`drive/mod.rs` receives, from `src-tauri/src/drive.rs`: `PendingPromptView` (`:2546`), `DriveView`
(`:2557`), `drive_views(&LocalStore) -> Result<Vec<DriveView>, String>` (`:2570`), and the three DB
actions renamed from `release_in`, `take_over_in`, `pause_in` (`:2618-2640`):
```rust
pub fn release(local: &LocalStore, driven: &str) -> Result<(), String>;        // drive_end
pub fn take_over(local: &LocalStore, driven: &str) -> Result<u32, String>;     // drive_take_over
pub fn pause(local: &LocalStore, driven: &str, paused: bool) -> Result<(), String>; // drive_set_paused
```
Bodies are verbatim. They take a `&LocalStore`, never a path: there is no registry lookup and no `drives_at`
in core (R-fc12). Serde derives and field names are unchanged (snake_case keys, no rename).

`drive/request.rs` (R-M6: the gate-free helpers `read` needs; moved verbatim from `src-tauri/src/drive.rs`):
`RestartMode` (`:673`, `pub`, with its `verb`/`label` made `pub`), `Outcome` with `applied`, `refused`,
`deferred` (`:813`), `Parsed` (`:850`), `SendPayload`, `ReadPayload`, `ResetPayload`, `WakePayload`,
`SwapPayload`, `bad_payload`, `parse_request` (`:917`), `clamp_lines` (`:959`), `TRUNCATED_MARKER` (`:84`),
`tail_cap` (`:1121`), `GateFacts`, `common_refusal` (`:988-1035`, uses
`keitora_tasks::dispatch::unknown_worktree_refusal`), and a new
`pub fn resolve_row(local: &LocalStore, req: &DriveRequest, project: &str, outcome: &Outcome)` that is
`drive.rs:1508`'s `resolve` free function (same log line, same `drive_request_resolve` call). The
`impl DriveEnv`'s own `resolve` method (`:1603`) keeps calling it. `DriveRequest` is
`keitora_tasks::DriveRequest`. Nothing else of the runner moves: `Timeouts`, `DriveRuntime`,
`DriveHost`, `run_pass` and the events (`DriveRestartEvent`, `DriveSwapEvent`) stay.

`src-tauri/src/drive.rs` keeps: `project_config`, `project_store`, the creating fallback inside
`drives_list`, the four `#[tauri::command]`s (now calling `keitora_core::drive::*`), and re-exports
`pub use keitora_core::drive::{DriveView, PendingPromptView, drive_views};` and
`pub(crate) use keitora_core::drive::request::*;` so `crate::drive::...` users compile.

**Tests that move (7):**
- from `src-tauri/src/drive_tests.rs`, over a bare temp `LocalStore` (`LocalStore::open(tmp/db)`, with
  `drive_bind`, `drive_prompt_insert` helpers written in the test module instead of `fixture()`):
  `drive_views_carry_pending_prompts` (`:2502`), `take_over_counts_and_marks_prompts_for_the_human`
  (`:2533`), `release_and_pause_escalate_pending_prompts` (`:2551`);
- pure helper tests (names unchanged): `payloads_parse_per_kind_and_bad_json_is_refused` (`:342`),
  `read_lines_default_and_clamp` (`:416`), `read_results_keep_the_tail_on_a_char_boundary` (`:839`),
  `common_gates_refuse_in_order_with_exact_reasons` (`:905`, with its `drive_row` helper at `:893`).
- `event_payloads_use_snake_case_keys` (`:2572`) **stays** (it serialises `DriveSwapEvent` and
  `DriveRestartEvent`, which stay).
- Count proof, as in `transfer.md` §1.3: record `cargo test -p keitora --lib -- --list` and
  `cargo test -p keitora-core --lib -- --list` counts before the stage; afterwards `keitora` is 7 lower
  and `keitora-core` 7 higher, plus nothing else.
- The wire-parity test is not in core (R-fc13): see §5.

## 2. `drives_revision` (`crates/keitora-tasks/src/drive_store.rs`, stage 3)

Additive; Tauri doesn't call it. Next to `data_version` (`:1434`):
```rust
/// "0" when the DB has no drive tables. One read transaction.
pub fn drives_revision(&self) -> Result<String>
```
- `if !self.drive_tables_exist()? { return Ok("0".into()) }`.
- `let tx = self.conn.unchecked_transaction()?;` then three reads and `format!("{d}#{pc}:{pp}:{pm}#{rm}:{rp}")`:
  - `d` = `SELECT group_concat(driven||'|'||driver||'|'||paused||'|'||COALESCE(forced_from,'')||'|'||
    COALESCE(awaiting_turn,'')||'|'||escalate_after_s, ';') FROM (SELECT * FROM drives ORDER BY driven)`,
    `COALESCE(.., '')`;
  - `pc`, `pp`, `pm` = `SELECT COUNT(*), COALESCE(SUM(status='pending'),0), COALESCE(MAX(id),0) FROM
    drive_prompts` (`pp` is mine: without it a prompt leaving `pending` wouldn't move the revision, and the
    banner would keep showing it);
  - `rm`, `rp` = `SELECT COALESCE(MAX(id),0), COALESCE(SUM(status='pending'),0) FROM drive_requests` (N9).
- Tests (in `drive_store.rs`'s test module, temp DB): a DB with no drive tables reads `"0"`; bind, pause,
  `escalate_after_s` change, release then re-bind of another driver (the ABA case: `drives` has no
  AUTOINCREMENT), a new prompt, a prompt leaving `pending`, and a new request row each change the string;
  reading twice with no write is stable.

## 3. Poll changes (`gpui/backend-real/src/poll.rs`, `real.rs`, stage 6)

- `State::task_dbs()` (`real.rs:192`) returns `Result<Vec<(String, PathBuf)>, BackendError>`: the resolved
  name `pc.project.name` and the DB path. Its other caller(s) are updated (grep `task_dbs()`).
- `DbRevisions` gains `drives: String`; `revisions(db)` returns a third value from
  `local.drives_revision().ok()` (`"0"` for a DB that doesn't exist yet). `Revisions` keys by `PathBuf` and
  remembers the resolved name per DB. `Moved` becomes `{ sessions: bool, tasks: bool, drives:
  BTreeSet<String> }`: the resolved names of the DBs whose drives revision moved (none on the baseline tick;
  a DB that appears or disappears counts as moved).
- `Poller::run_once` sends `Event::DrivesChanged { project }` for each name in `moved.drives`, beside the
  existing two events. It then calls `state.serve_requests(&names, first_tick)`, where `names` are the
  moved names plus, on the baseline tick, every name (so rows filed before the app started are served).
- Tests (`poll.rs` test module): a CLI-style `bind_drive` into a sandbox DB moves only that project's
  name; a pause moves it; no write moves nothing; the baseline tick emits nothing.

## 4. Real backend (`gpui/backend-real/src/flows/drive.rs`, new; stage 6, panes stage 7)

### 4.1 The opener (R-fc12)
`State::drive_db_by_name(resolved) -> Result<PathBuf, BackendError>`: `State::load()` (the filtered
registry), find the entries whose `keitora_tasks::effective_config(pref).project.name == resolved`; none ->
`NotFound("project <resolved>")`; more than one -> `Invalid("two registered projects resolve to <resolved>")`
(as 0103's `Sessions::target_in`); the DB path is `config.tasks.db_path`.
- Reads: `open_task_db(&db)` (`real.rs:421`, read-only, never creates); `None` -> `Ok(vec![])`; else
  `drive_views(&local)` mapped to `keitora_ui_model::DriveView` through `map_rows` (a row that doesn't map
  is dropped with a log, e.g. an unknown prompt kind). `drives_list` currently answers `empty()`
  (`real.rs:748`).
- Writes: `FlowGuard::drive_db(&db)` = `require_sandbox` then `inside(root, canonical db)`, returning the
  canonical path; then one `#[allow(clippy::disallowed_methods)] LocalStore::open(&canonical.to_string_lossy())`
  (the single opener, in `flows/drive.rs::open_drive_writable(&Path)`). A DB outside the sandbox answers
  `Unavailable("the task store <p> lies outside the sandbox")`.

### 4.2 The three actions
`drive_take_over(project, driven) -> u32`, `drive_pause(project, driven, paused)`,
`drive_release(project, driven)`: run on the rail worker (`self.job`), open writable (§4.1), call
`keitora_core::drive::{take_over, pause, release}`, map a core `String` error to `BackendError::Failed(e)`
(`take_over` of an undriven worktree is `Ok(0)`; release or pause of one is `Err("@<x> isn't driven")`),
then `state.send(Event::DrivesChanged { project })` and `state.send(Event::SessionsChanged)` once the
write succeeded. They work for any registered project, not only the active one (`drives.ts:121`). The
three `not_yet(DRIVING)` stubs (`real.rs:788-797`) and the `DRIVING` const go; so does the `empty()` of
`drives_list`.

### 4.3 Request serving (N9, N10) — `State::serve_requests(names, first_tick)`
Runs only when `guard` has a sandbox. One short-lived thread named `keitora-real-drive-serve` per call,
holding `Weak<State>`, with `State.serving: AtomicBool` allowing one in flight (a tick that finds it set
skips; the next tick retries because pending rows stay pending). For each name: `drive_db_by_name`, then
`guard.drive_db`, `open_drive_writable`, then for each row of `local.drive_requests_pending()` (oldest first):
1. `if !local.drive_request_begin(req.id)? { continue }` (claim; skip on `false`).
2. `outcome = decide(..)`; `resolve_row(&local, &req, name, &outcome)`. No event is sent for the serving
   itself (the rows' CLI poller sees them).
`decide(state, name, local, req)`:
- `parse_request(&req.kind, &req.payload)`: `Err(e)` -> `Outcome::refused(e)`.
- `Parsed::Send` -> `refused("the GPUI app can't send yet: it needs the session engine's send gate")`.
- `Parsed::Restart` with `mode == Reset` -> `refused("the GPUI app can't reset yet: it needs the window's restart confirm")`;
  with `mode == Wake` -> `refused("the GPUI app can't wake yet: it needs the window's restart confirm")`.
- `Parsed::Swap` -> `refused("the GPUI app can't swap yet: it needs the window's confirm events")`.
- `Parsed::Read { lines }`:
  1. Re-check Tauri's gates with `common_refusal("read", name, &req.worktree, &req.requested_by,
     &GateFacts { open: &{name}, configured: &config.worktrees(), drive: local.drive_get(&req.worktree)?
     .as_ref(), transfer: None, terminated })`. `open` is the set holding `name` (a registered project is
     "open" on GPUI: there is no window open set). `terminated` is the sessions flag (`false` with no
     sessions). A paused drive still allows `read` (core's rule). A refusal -> `refused(that text)`.
  2. `PaneReader::read(registry_key, &req.worktree, lines)`: `Err(e)` -> `refused(format!("could not read
     @{wt}: {e}"))`; `Ok(text)` -> `Outcome::applied(tail_cap(&text, DRIVE_READ_RESULT_MAX))`: plain text, at
     most 64 KiB, as Tauri's `deliver_read` (`drive.rs:2255`). The CLI prints it (`keitora-cli/src/drive.rs:1169`).
  `trait PaneReader { fn read(&self, key: &str, worktree: &str, lines: u32) -> Result<String, String>; }`
  in `flows/drive.rs`. Stage 6 impl `NoPaneReader` answers `Err("the sandbox's herdr server is not running")`;
  stage 7 impl `SessionReader` looks up `SessionMap::get(key, wt)`, `Err("no pane is running")` without a
  binding, else `PaneIo::read(&binding.pane(), lines)` (SG §2.1; the argv arm allows `1..=2000`,
  `DRIVE_READ_LINES_MAX`).
- Refused rows make the CLI exit 5 and print `Refused read of @<wt> (<reason>)` / `Refused send to @<wt>
  (<reason>)` (`keitora-cli/src/drive.rs:940-948`, `:1181-1202`).

### 4.4 Tests (`flows/tests.rs`, over temp sandbox DBs and `NoPaneReader`/a fake `PaneReader`)
- `drives_list_maps_the_store_rows` (bind + two prompts via `Sandbox::bind_drive`), `take_over_keeps_the_binding_and_counts`,
  `pause_and_resume_flip_the_flag`, `release_removes_the_binding`, `an_undriven_worktree_errors_as_the_store_does`
  (take over `Ok(0)`; release, pause -> `Failed("@x isn't driven")`).
- `drive_actions_refuse_without_a_sandbox` (`Home::unsandboxed`/`live`-shaped: `Unavailable`), and
  `drive_actions_refuse_a_db_outside_the_sandbox` (registry whose project DB path is outside; the registry
  filter normally drops it, so the test calls `FlowGuard::drive_db` directly), plus a junction case on
  Windows (`cmd /C mklink /J`).
- `a_read_row_is_served_with_the_pane_text` (fake `PaneReader` returning 70 KiB: result is capped at 65536
  bytes and starts with `TRUNCATED_MARKER`), `a_read_error_is_refused_with_its_reason`,
  `a_read_by_a_non_driver_is_refused` (`@<wt> is not driven by @<x>`), `a_read_of_a_terminated_worktree_is_refused`,
  `a_paused_drive_still_serves_read`, `send_reset_wake_swap_are_refused_with_their_reasons` (each exact text
  above), `a_lost_claim_skips_the_row` (a second `begin` returns false), `rows_filed_before_the_first_tick_are_served`,
  `serving_is_off_without_a_sandbox`.
- Poll: see §3. `real_tests.rs:98`'s `drives_list("proj-core")` empty assertion is replaced by the shape tests
  (the seeded standard world has no drives, so it still answers an empty list).

## 5. Wire parity and sandbox seeding
- `gpui/backend-real/src/flows/tests.rs::drive_view_wire_parity`: serialise a core `DriveView` with two
  `PendingPromptView`s (`kind` `permission` and `question`) and `serde_json::from_value` it as
  `keitora_ui_model::DriveView` (`gpui/model/src/types.rs:350`); assert every field. `kind: String` becomes
  `PromptKind` and `escalate_after_s: i64` becomes `u64` (both safe by DB `CHECK`s). Also assert the key set
  against what `src/lib/ipc.ts:480-502` reads.
- `Sandbox::bind_drive(&self, key: &str, driver: &str, driven: &str, pending: u32) -> Result<(), String>`
  (new, `gpui/backend-real/src/sandbox.rs`, beside `write_hook`; `#[allow(clippy::disallowed_methods)]`
  as `write_session` does): `LocalStore::open(task_db)`, `drive_bind(driver, driven, None, false)`, then
  `pending` x `drive_prompt_insert(&NewDrivePrompt { driven, provider: "claude", kind: "permission",
  tool_name: "Bash", tool_input: "{}", summary: "run a command", hook_pid: None })`. It stands in for a CLI
  `keitora drive` and for a hook.
- `Sandbox::file_request(&self, key, kind, worktree, requested_by, payload: &serde_json::Value) -> Result<i64, String>`
  (new): `LocalStore::drive_request_add(kind, worktree, requested_by, payload, false)` (it needs the binding
  and the driver to match, as the CLI's path does) and returns the row's `id`. For the serving tests.

## 6. Mock fixes (`gpui/backend/src/mock.rs`, stage 6)
- `drive_take_over` no longer calls `end_drive`: new `State::take_over_drive(resolved, driven) -> BackendResult<u32>`
  returns 0 for an undriven worktree (no `NotFound`), else the number of pending prompts, empties that list,
  sets the session's `brokered = false`, keeps the binding, and emits `DrivesChanged` and `SessionsChanged`.
- `drive_release` and `drive_pause` of an undriven worktree answer
  `BackendError::Failed(format!("@{driven} isn't driven"))` instead of `NotFound` (`drive_index`'s error
  stays for other callers; these two methods map it).
- New hook `MockBackend::add_drive(&self, key: &str, driver: &str, driven: &str, pending: u32) -> Result<(), BackendError>`
  (beside `update_drive`, `:3294`): pushes a `DriveView` with `pending` prompt rows of kind `permission`,
  sets the driven session's `driven_by`, emits `DrivesChanged` and `SessionsChanged`.
- Tests to update: `mock_tests.rs:571`, `:610` (`:613` asserted the binding ended), `mock_overlay_tests.rs:308`.
  (Divergence 4, release clearing `brokered`, is left: the real hook row does it later.)

## 7. Contract cases (`gpui/backend/src/contract_flows.rs`; `FlowsSubject` is in `transfer.md` §7)
`FlowsSubject` carries `seed_drive: Box<dyn Fn(&str, &str, &str, u32)>` (registry key, driver, driven,
pending prompts): the mock calls `add_drive`, the real subject calls `Sandbox::bind_drive`. The contract
finds the resolved name with `list_projects()` (`ProjectSummary.resolved_name` for the entry whose `name` is
the key). Cases, each on the mock and the real backend:
`drives_list_has_the_binding_and_its_prompts` (driver, driven, `paused == false`, N pending),
`take_over_keeps_the_binding_and_counts_the_pending`, `take_over_of_an_undriven_worktree_is_zero`,
`pause_then_resume_flips_the_flag`, `release_removes_the_binding_and_tells`,
`release_or_pause_of_an_undriven_worktree_fails_with_the_store_text` (compare `message()`),
`a_drive_change_tells_the_rail` (`DrivesChanged{project}` and `SessionsChanged` arrive). Real-only (in
`flows/tests.rs`, not the macro): the poll sees a CLI bind (§3) and the request cases (§4.4).

## Assumptions
1. `drive_tables_exist` covers all four drive tables including `drive_requests` (it checks
   `DRIVE_TABLES`, four names); so `drives_revision` may read `drive_requests` once it passes.
2. A GPUI project is "open" when it resolves in the filtered registry; there is no window set.
3. Exact `refused` texts for `send`, `reset`, `wake`, `swap` in §4.3 are decided here.
4. `drive_request_add` (`drive_store.rs:1033`) is the only supported way to file a row, so
   `Sandbox::file_request` needs a bound drive first.
5. `State::task_dbs` has no caller besides `poll.rs` and the filtered-DB prune in `real.rs`.
6. One serve thread at a time is enough: a sandbox has a handful of rows.

## Open issues for the orchestrator
1. **`pp` in `drives_revision`.** R-fc10 names `COUNT` and `MAX(id)` of `drive_prompts` only; a prompt that
   leaves `pending` (answered, escalated) changes neither, so the banner would keep a stale prompt until
   something else moved. I added the pending count. Confirm.
2. **Reads of a live home.** `drives_list` stays a read on `--live-home` (read-only, never creating). If the
   sign-off rule means no live-DB read at all, `drives_list` must `require_sandbox` too (then the standard
   no-sandbox answer would be `Unavailable`, not `empty()`, and `real_tests.rs:98` changes accordingly).
3. **Serve thread vs session worker.** I used a dedicated short-lived thread rather than 0103's session
   worker so a slow `PaneIo::read` never delays a launch; the proposal said only "the poll serves or refuses".
4. **`Parsed::Restart` for a `reset` row with `mode: wake`.** Treated as a wake (its `mode` decides the
   text), matching how Tauri's `parse_request` maps it.

### Orchestrator decisions (binding)
1. Accepted: the pending count of `drive_prompts` is in `drives_revision`.
2. `drives_list` stays read-only on `--live-home`, as #102's board reads tasks read-only there (R1 permits reads only after the explicit sign-off env). Writes and request serving need a sandbox.
3. Accepted: a dedicated short-lived serve thread holding `Weak<State>`.
4. Accepted: Tauri's mapping.
