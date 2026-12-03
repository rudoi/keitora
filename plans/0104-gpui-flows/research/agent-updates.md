# Research: the agent CLI update flow, end to end

Read-only survey for the GPUI agent-update flows slice. Paths are repo-relative; `file:line`
are from the tree at `330225a9`.

## 0. Headline findings

- **Tracking is already core, and so is the run bookkeeping.** The pane half is still Tauri-only:
  open the pane, find its shell, type the line, watch it, find the live sessions, kill them.
  #0116 left this on purpose: "`start_run`, `pane_shell_family`, `spawn_watcher` and
  `live_sessions` stay in src-tauri … the pane flows slice (#104) chooses that seam"
  (`plans/0116-gpui-deps-backend/proposal.md:121-123`).
- **The real GPUI backend has no herdr server.** Its doc comment says so
  (`gpui/backend-real/src/real.rs:6-8`), and so does the section comment at `real.rs:918`
  ("running an update in a pane needs a herdr server"). `session_launch` and `session_restart`
  are `not_yet` too (`real.rs:780-786`). The GPUI terminal crate's herdr client only allows
  a short list of argv shapes (`gpui/terminal/src/allow.rs:73-101`). That list has
  `workspace create`, `pane read`, `pane close` and `control`, but no `pane process-info`
  (needed to detect the shell) and no "type a line" call. So nothing on the GPUI side can
  run an update for real yet.
- **The update-prompt event can't be emitted by the real backend until it launches agents.**
  Tauri detects the prompt inside its herdr launch path (§2). GPUI never runs
  `agent start` anywhere (grep for `AgentStart` and `agent start` under `gpui/` finds nothing).
- **Nothing in the GPUI app calls run/close/live/stop yet.** The update dialog isn't ported.
  The banner's `update` button and the pane hint's `update {cli}` button only record
  `UiStub::AgentUpdate(cli)` (`gpui/app/src/banners.rs:208-216`, `gpui/app/src/focus/mod.rs:1480`).

## 1. Tauri: run, close, live sessions, stop, restart

### Run (`agent_update_run`, `src-tauri/src/agent_updates/commands.rs:79-93`)
1. If nothing has been checked yet, it runs `check(false)` first (`commands.rs:83-85`).
2. It calls `StartRun::start_run(&*backend, cli, cfg!(windows))` (`agent_updates/mod.rs:41-87`):
   - It holds `run_serial()` (core `mod.rs:489`) for the whole start.
   - `begin_run(cli)` (core `mod.rs:360-386`) refuses when the entry has no `run` command,
     with the message "…run the suggested command in your own terminal". It also refuses
     when there is no home. Otherwise it bumps `run_gen`, sets `running = Some(cli)` (which
     emits `agent-updates://status`), and returns a `RunTicket { plan: RunPlan { command:
     display, cwd: home } }`.
   - `backend.kill_live(&SessionKey::agent_update(), None)` closes any leftover update pane
     (`mod.rs:53-55`). `kill_live` looks up the gen from the cached sessions
     (`src-tauri/src/backend/mod.rs:672-685`).
   - `backend.spawn(key, plan.cwd, "", None, None)` opens a plain shell on the reserved key
     (`mod.rs:56-65`).
   - **Shell detection** is `pane_shell_family` (`mod.rs:91-116`). It calls
     `backend.pane_shell(key)`, which in herdr is `pane_process_info(pane).shell_pid` →
     `process_name` (`src-tauri/src/backend/herdr/mod.rs:2953-2961`). Then
     `ShellFamily::classify` (core `model.rs:366-380`) maps pwsh/powershell → PowerShell,
     bash/zsh/sh/… → Posix, and fish → Fish.
     - A shell with a known name but an unknown family (e.g. `cmd.exe`, `nu`) is refused.
     - An unreadable shell falls back to `ShellFamily::fallback(windows)`
       (`model.rs:383-389`): PowerShell on Windows, Posix elsewhere.
   - `model::render_run_line(cmd, family, windows)` (`model.rs:517-549`) builds the line: the
     command, then `echo "__KEITORA_AGENT_UPDATE_DONE:<exit>"`. On PowerShell it adds the
     `$LASTEXITCODE = 1; & ` prefix and swaps `npm` → `npm.cmd` on Windows. Paths are quoted
     per shell.
   - If the run was closed while the pane was opening (`!is_current`), it refuses.
     Otherwise it calls `backend.run_line(key, gen, line)` (`mod.rs:68-78`; herdr `mod.rs:2977`).
   - On any failure after the spawn: `backend.kill(key, gen)`, then `abandon(cli, e)`, which
     logs, bumps the gen and clears `running` (`mod.rs:79-84`, core `mod.rs:503-516`).
3. `spawn_watcher` (`mod.rs:131-148`) runs a thread that calls core `watch(ticket, read, wait,
   WATCH_MAX)` (core `mod.rs:411-450`):
   - `read` is `backend.read_history(key, WATCH_LINES=50)`; `wait` is
     `wait_unless_superseded`.
   - It polls with `model::watch_delay` until `parse_sentinel` finds the exit code
     (`model.rs:554-561`). Then `finish_run` (core `mod.rs:453-486`) invalidates and
     re-probes the version, computes `run_outcome`, emits `agent-updates://run`
     `RunEvent{cli,outcome}`, re-assesses, and clears `running`.
   - After 15 min it emits `RUN_EVENT` with `TimedOut`. A gen bump returns `Cancelled`.
4. What actually runs is **typed into the pane's shell**. Keitora never spawns npm, brew or
   the CLI itself. `UpdateCommand { program, program_is_path, args }` (`model.rs:218-252`)
   comes from `update_commands(cli, kind, npm, exe)` (`model.rs:280+`):
   - Npm → `<npm beside the install> install -g <pkg>@latest`;
   - Brew → the brew line;
   - Native → the CLI's own updater, only if `native_update_runs`;
   - Unknown → guidance only.

### Close (`commands.rs:96-105`)
Core `close()` (`mod.rs:494-500`) waits out a start in progress (`run_lock`), then `end_run`
bumps the gen and clears `running`. Then `backend.kill_live(agent_update, None)`. This is
safe to call when there is no pane.

### Live sessions (`commands.rs:108-120` → `agent_updates/mod.rs:121-128`)
- `engine.running_keys_or_all_live()` (`src-tauri/src/engine/mod.rs:863-875`) returns the keys
  whose status view `is_running()` (present or starting). While the engine has no fresh
  snapshot it also includes **every** live herdr pane from `list_sessions()`
  (`running_agent_keys`, `engine/mod.rs:139-156`). Reserved keys are dropped, then the list
  is sorted and deduped.
- Each key's CLI comes from `host::launch_for(user, key)` (`src-tauri/src/host.rs:1346`), i.e.
  the launch a spawn would use from the user/project config. It is filtered by
  `model::sessions_of(keys, cli, cli_of)` (core `model.rs:624-632`), which excludes reserved
  keys and keys it can't place.

### Stop (`commands.rs:125-139`)
`live_sessions` → core `stop(cli, &keys)` (`mod.rs:519-537`). That emits
`agent-updates://stop` `SessionsEvent` **before** the kills and records `StoppedSession`s in
the snapshot (status emit). Then `backend.kill_live(key, None)` runs for each key; a
failure is logged, not returned. It returns the keys.

### Restart (`commands.rs:144-154`)
`live_sessions` → core `restart(cli, &live)` (`mod.rs:540-566`). That takes this CLI's
stopped list plus `live` (deduped) and emits `agent-updates://restart`. **The backend never
restarts anything**: the frontend's panes do. On GPUI, `Settings::agent_update_restart`
passes `&[]` for live (`gpui/backend-real/src/settings.rs:690-695`).

### Tauri-only vs core

| Piece | Where |
|---|---|
| Snapshot, check, skip, schedule, `begin_run`/`watch`/`finish_run`/`close`/`abandon`/`stop`/`restart`, events | core `agent_updates/mod.rs` |
| `ShellFamily`, `render_run_line`, `parse_sentinel`, `run_outcome`, `sessions_of`, `update_commands` | core `model.rs` |
| `Prober` seam + `FakeProber`/`Recorder`/`checked()` | core `probe.rs`, `fakes.rs` |
| `StartRun::start_run`, `pane_shell_family` (open/type into the pane) | **Tauri** `agent_updates/mod.rs:27-116` |
| `live_sessions` (engine + `launch_for`) | **Tauri** `mod.rs:121-128` |
| `spawn_watcher` (thread + `read_history`) | **Tauri** `mod.rs:131-148` |
| kill loop in stop, `kill_live` in close | **Tauri** `commands.rs` |
| `MachineProber` | Tauri `probe.rs` (GPUI has `GpuiProber`, `settings.rs:190-250`) |

The ten pane tests (`agent_updates/mod.rs:193-476`) are written over `crate::backend::fake::FakeBackend`.

## 2. The update prompt

**Detection (Tauri, herdr launch path):**
- `UPDATE_PROMPT_EVENT = "agent-updates://prompt"` (`src-tauri/src/backend/herdr/mod.rs:120`).
- The detector is `agent::is_codex_update_screen`, which looks for `"Update available"` +
  `"Skip until next version"` + `"Update now"` (`herdr/agent.rs:141-145`).
  `codex_update_prompt` reads the visible screen, for codex only (`herdr/mod.rs:836-839`).
- There are three outcomes inside the spawn-agent loop:
  1. `agent start` answered `NotReady` and the screen shows the prompt. The pane is
     **kept**, and the code emits `{project, worktree, cli}` (cli as herdr kind, e.g. `"codex"`)
     (`herdr/mod.rs:1046-1058`).
  2. Early exit on the update screen. The pane is closed and the spawn fails with
     `PtyBackendError::AgentUpdatePrompt(cli)` (`herdr/mod.rs:1077-1083`).
  3. A herdr startup timeout (`start_error_may_show_update_screen`, `agent.rs:151-157`) with
     the screen showing. The pane is closed and the same error is returned
     (`herdr/mod.rs:1103-1112`).
  - The strict transfer launch has its own `StepError::UpdatePrompt`
    (`herdr/strict.rs:113,587-619,697`).
  - The error's Display is `AgentUpdatePrompt: <cli>` (`src-tauri/src/backend/mod.rs:449,474-475`).

**React:**
- `onAgentUpdatePrompt` listens to the event (`src/lib/ipc.ts:1738-1740`). The provider puts
  the session into `prompted` and runs `checkQuietly()`
  (`src/components/AgentUpdatesProvider.tsx:181-186`). `clearPrompt` is at `:258-260`.
- `TerminalPane.tsx`:
  - The hint only shows while `running` (`:2019`), drawn as `.pane-update-hint` with
    `update {cli}` → `openDialog(cli)` and a `×` that clears the prompt (`:2059-2080`).
  - The mark is cleared when the status leaves running/attaching (`:1099-1103`).
  - The error variant: a spawn-failed pane parses `AgentUpdatePrompt: <cli>` with
    `updatePromptCliOf` (`src/lib/agentUpdates.ts:28-36`; `TerminalPane.tsx:2016-2017`) and
    offers the updater next to a retry. A quiet check runs on that error (`:664`).

**GPUI (from #97):**
- `Event::AgentUpdatePrompt { project, worktree, cli }` (`gpui/backend/src/backend.rs:129-134`).
- Mock emitter: `MockBackend::agent_update_prompt` (`gpui/backend/src/mock.rs:3243-3251`).
- `pane_overlay_store.rs:147-159` inserts into `prompted` and runs the quiet
  `agent_updates_check(false)`. `store.rs:292` ignores the event.
- Model copy: `update_prompt_hint` (`gpui/model/src/agent_updates.rs:281-286`), plus
  `restart_notice_copy` and `pending_restart_action` (`:289-330`).
- Compose rules (prompt only while Running, notice never with prompt):
  `plans/0097-gpui-pane-overlays/004-model-hint-compose.md:6-15`, proposal §3/§4
  (`proposal.md:84-96,379-427`).
- 008 wires `UpdateNow` → `UiStub::AgentUpdate` (`008-update-hint.md:6-7`; proposal `:839`).
- Parity row: `parity.md:17`.
- **Gap:** the real backend's `SettingsSink` has no arm for `agent-updates://prompt`
  (`settings.rs:379-395`). It could not fire anyway, because no launch exists. The
  `AgentUpdatePrompt: <cli>` spawn-error token is not modelled in GPUI either: no
  `update_prompt_cli_of` exists in `gpui/model`.

## 3. GPUI Backend trait, mock and the contract harness

**Trait** (`gpui/backend/src/backend.rs`):
- `agent_updates_status`, `agent_updates_check`, `agent_update_skip`, `agent_update_restart`,
  `set_agent_update_check_hours` (`:391-404`) are already real.
- `agent_update_run -> RunPlan` (`:405-408`), `agent_update_close` (`:409-411`),
  `agent_update_live_sessions` (`:412-414`) and `agent_update_stop` (`:415-418`) are the
  four still `not_yet` (`gpui/backend-real/src/real.rs:946-960`).

**Events:** `AgentUpdatesStatus`, `AgentUpdateRun(AgentRunEvent)`,
`AgentUpdateStop(AgentSessionsEvent)`, `AgentUpdateRestart(AgentSessionsEvent)`
(`backend.rs:112-120`), and `AgentUpdatePrompt` (`:129-134`). The real sink maps the first
four from core JSON (`settings.rs:386-389`).

**Mock** (`gpui/backend/src/mock.rs:4041-4060`, state helpers `:2286-2390`):
- `run_agent` refuses with `Invalid` unless the entry is `Available{command:Some}`. It sets
  `running` and emits status, and returns `RunPlan{command, cwd: home}`. It **emits no
  RUN event**: tests call `finish_agent_run(cli, outcome)` (`:3230-3235`).
- `close_agent_run` clears `running`.
- `live_sessions_of` returns non-offline sessions whose *worktree's* `cli` matches
  (`:2311-2329`). This is an approximation of Tauri's `launch_for` rule.
- `stop_agent` emits `AgentUpdateStop` first, records the stopped sessions, and marks them
  Offline.
- `restart_agent` takes the stopped plus the live sessions and emits `AgentUpdateRestart`.

**Differences from core to settle in a contract:**
- The mock refuses with `Invalid`; core refuses with a plain `String`. GPUI's `Settings` would
  map that to `Failed` unless it's typed.
- On a repeated close, the mock emits nothing; core bumps the gen and emits status only if
  `running`. The two match on the wire.
- The mock's run never ends by itself.

**Contract harness:**
- `settings_contract!` (`gpui/backend/src/settings_contract.rs:192-247`) expands one `#[test]`
  per `pub fn x(make: MakeSettings)`. A subject is `SettingsSubject { backend, keep, saved,
  herdr_fixture }` (`:31-40`).
- To add a case, write `pub fn …(make)` in that file and add a `#[test] fn …() {
  c::…(&make); }` arm in the macro.
- It runs against the mock in `gpui/backend/src/lib.rs:98-117` (`MockBackend::named("normal",
  ManualTimer)`) and against the real backend in `gpui/backend-real/src/real_tests.rs:803-814`.
  The real side uses `real_settings()` → `sandboxed(parts(..))` → `RealBackend::with_settings(
  Home::sandbox(&sb), opener, SettingsParts{..})` (`real_tests.rs:763-780`), with faked
  `probe_proc`, `fetch` (always `{"version":"1.1.0"}`) and `versions` (`FixedVersions("1.0.0")`),
  and `schedule:false`.
- The same pattern is used by `backend_contract!` (`contract.rs:1006`, real
  `real_tests.rs:74`, mock `lib.rs:70`) and `updates_contract!` (`lib.rs:94`).
  `contract.rs::every_read_resolves` (`:496`) accepts `Unavailable`.
- The existing real-only test `the_update_pane_flows_are_unavailable`
  (`real_tests.rs:108-130`) pins the four stubs. It changes with this slice.

## 4. An injectable runner that never updates this machine

**What "executes" an update:** only the line typed into a herdr pane. The version probes
(`--version`) and the registry/manifest fetch are already faked in the real-backend tests
through `SettingsParts.versions` and `.fetch`. So the seam to inject is the **pane**, not a
process runner:

```rust
// keitora-core::agent_updates (new, ~40 lines)
pub trait UpdatePane: Send + Sync {
    fn close_existing(&self) -> Result<(), String>;          // kill_live(agent_update, None)
    fn open(&self, cwd: &str) -> Result<u64, String>;        // spawn plain shell → gen
    fn shell(&self) -> Result<Option<String>, String>;       // pane_shell
    fn type_line(&self, gen: u64, line: &str) -> Result<(), String>; // run_line
    fn kill(&self, gen: u64) -> Result<(), String>;
    fn history(&self, lines: u32) -> Option<String>;          // read_history(..).ok()
}
```

- Move `start_run` and `pane_shell_family` into core as
  `AgentUpdates::start_run(&self, pane: &dyn UpdatePane, cli, windows)`. Keep the exact error
  strings: "couldn't open the update pane: {e}", "couldn't start the update: {e}", "the update
  was closed before it started", and the unknown-shell text. Also move a
  `watch_pane(&ticket, &dyn UpdatePane)` helper that wraps `watch` with
  `history(WATCH_LINES)` + `wait_unless_superseded`.
- **Tauri adapter** (~35 lines): `struct HerdrUpdatePane<'a>(&'a dyn PtyBackend)` maps each
  method onto `SessionKey::agent_update()` and `PtyBackendError::to_string()`. Error texts
  stay identical because the core formats them as `"{prefix}: {e}"` with Display, as today.
  - `StartRun` becomes a thin call; `spawn_watcher` keeps its thread and calls `watch_pane`.
  - Keep **one** Tauri test asserting the full `FakeBackend` call sequence
    (`ListSessions, Spawn, PaneShell, RunLine`; today's `mod.rs:217-251`). That proves the
    adapter preserves behaviour.
  - Move the other nine tests to core over a `FakePane` added to `fakes.rs` (records calls,
    scripted results, scripted history).
- **Live-session seam:** core gets `live_sessions(keys, cli, cli_of)`. That is
  `sessions_of`, so nothing new is needed. Tauri keeps the engine/`launch_for` inputs. A
  `stop_with(cli, keys, kill: impl Fn(&SessionKey) -> Result<(), String>)` helper would
  dedupe the stop-then-kill loop for both hosts (~15 lines).
- **GPUI injection:**
  - Add `pane: Option<Arc<dyn UpdatePane>>` to `SettingsParts`. `production()` sets it to
    `None`, so `run` and `stop` answer `Unavailable("…needs a herdr server")`. That matches
    `no_private_server` (`real.rs:340-347`) and #0116 R1's "optional part" rule.
  - Tests inject a `FakePane` whose `history` returns `"…\n__KEITORA_AGENT_UPDATE_DONE:0\n"`
    once a line has been typed. No process is spawned and no herdr is touched.
  - This also satisfies "never touch the running herdr" (memory: no heavy local runs).
- **Making the entry `Available{command}` on the sandbox (fake binaries):**
  - Install kind comes from the path (`model.rs:168-212`, any `/npm/` or `/node_modules/`
    segment → Npm).
  - So a test writes `<sb>/npm/codex[.exe]` and `<sb>/npm/npm.cmd` (or `npm`) as dummy
    files, and points the provider at it: either `[providers]` in the sandbox registry, or
    by extending `Tools::Sandbox` discovery (`settings.rs:92-105`, `in_bin`).
  - `FixedVersions("1.0.0")` + fetch `1.1.0` → Available with
    `"<sb>/npm/npm.cmd" install -g @openai/codex@latest`.
  - That command is only ever typed into the fake pane.
  - The mock gets the same state from `set_agent_update`.
- **Contract cases** to add to `settings_contract.rs`. Each subject needs a new field, e.g.
  `finish_run: Box<dyn Fn(CliKind, i32)>`: the mock calls `finish_agent_run`, and the real
  one sets the fake pane's sentinel. The cases:
  1. `a_run_needs_a_command`: run on an entry with no command → refused, no `running`.
  2. `a_run_reports_running_then_its_outcome`: status `running=Some`, a `RunPlan` whose
     command names the CLI, then `AgentUpdateRun` and `running=None`.
  3. `close_ends_the_run_and_is_idempotent`.
  4. `stop_emits_first_then_restart_hands_back_the_stopped`. Because GPUI has no live
     sessions, use mock data with zero live sessions, or add `sessions` to the subject.
  - Mock alignment: on `finish_agent_run` the mock should also clear `running` and emit
    status, as core `finish_run` does.

## 5. Recommended minimal move and wiring

1. **Core** (`crates/keitora-core/src/agent_updates/`):
   - Add the `UpdatePane` trait; move `start_run` and `pane_shell_family` in as
     methods/free fns; add `watch_pane` and `stop_with`.
   - Add `FakePane` in `fakes.rs`; port the nine pane tests.
   - Roughly +170 / -0 lines of code, plus about 250 lines of tests moved from Tauri.
2. **Tauri** (`src-tauri/src/agent_updates/`):
   - Add the `HerdrUpdatePane` adapter. `StartRun` becomes a one-liner (or is removed from
     `commands.rs`); `spawn_watcher` calls `watch_pane`; `agent_update_stop` uses `stop_with`.
   - Keep one call-sequence test.
   - Net about -230 lines. No wire or event change (P2).
3. **GPUI real** (`gpui/backend-real/src/settings.rs`, `real.rs`):
   - `SettingsParts.pane`; `Settings::{agent_update_run, close, live_sessions, stop}` on
     the settings worker (run spawns the watch on its own thread, as Tauri does).
   - `live_sessions` = `Ok(vec![])` (no server confirms sessions; consistent with
     `restart(cli, &[])` at `settings.rs:690-695` and `sessions_list` being stale).
   - `close` = core `close()` + `pane.close_existing()` when there is a pane.
   - `run` and `stop` are `Unavailable` without a pane.
   - Replace the four `not_yet` stubs (`real.rs:946-960`) and update
     `the_update_pane_flows_are_unavailable` (`real_tests.rs:108-130`).
   - About 90 lines, plus about 120 lines of tests.
4. **Prompt event:**
   - Add the `au::PROMPT_EVENT` constant to core and move `UPDATE_PROMPT_EVENT` there, so
     both hosts name it once.
   - Add an arm in `SettingsSink` decoding `{project, worktree, cli}` →
     `Event::AgentUpdatePrompt`.
   - Optionally move `is_codex_update_screen` to core `model.rs` (pure, 5 lines) so a future
     GPUI launch path can reuse it.
   - Emission on GPUI waits for a real launch (`session_launch` is `not_yet`), so this slice
     can only wire the decode path plus a sink test.
   - About 30 lines.
5. **Contract:** four cases + subject hooks (~150 lines across `settings_contract.rs`,
   `lib.rs`, `real_tests.rs`), plus the mock fix to clear `running` on finish (~5 lines).
6. **App:** the update dialog is still `UiStub::AgentUpdate`. Porting the dialog
   (ask-to-stop on Windows → stop → run → attach pane → outcome → restart, as in
   `src/components/AgentUpdateDialog.tsx:79-130`) is separate UI work. It would also need a
   GPUI terminal that can attach to the reserved pane.

**Total:** about 600 lines changed (about 350 production, the rest tests), with about 250
lines moving rather than being written fresh.

### Risks
- **No herdr on GPUI.** The end-to-end flow can't actually run on the real backend in this
  slice. It ends at "Unavailable without a pane" plus a fake-pane contract. Production
  wiring needs a herdr-backed `UpdatePane`. That means either #103's private server or the
  terminal crate's allowlist gaining `pane process-info` and a send-line shape. Each of
  those is a safety review of its own (ownership allowlist, `allow.rs`), and it must never
  target the user's live herdr.
- **Behaviour drift in Tauri.** The tests that will catch it are the error strings, the
  "kill before spawn" order, and the "closed while opening" check. Keep the
  `FakeBackend` sequence test, and run the core tests with the exact strings copied over.
- **Error type mapping.** Core returns `String`. GPUI must map "no command" to `Invalid`, as
  the mock does, or the contract has to accept either. A typed `RunRefused` enum in core is
  cleaner but changes the Tauri signature (the string reaches the frontend unchanged).
- **Watcher thread lifetime on GPUI.** Hold `Weak<AgentUpdates>` as `spawn_schedule` does
  (`settings.rs:700-724`), so a dropped backend ends the watch. `wait_unless_superseded`
  only wakes on a gen bump, so a drop needs a `close()` in `Settings`' `Drop`.
- **Live sessions are always empty on GPUI.** On Windows the stop-first prompt never shows,
  so an update could fail on a locked exe. That is acceptable until sessions are confirmed
  live, but it should be noted in the dialog port.
- **Prompt detection is codex-only, and its strings are English.** A CLI copy change breaks
  it silently in both hosts. Keep the detector in one place (core).
