# Research: who consumes deps and agent updates, and what the GPUI seam has today

Read-only survey at `4f428843`. Paths are repo-relative. "Tauri" means `src-tauri`; "model" means
`gpui/model` (`keitora_ui_model`).

## 1. React consumers (src/)

All wrappers live in `src/lib/ipc.ts:1424-1745`. No React test touches `invoke`/`listen` for these
commands: coverage is on the pure rules only (`src/lib/deps.test.ts` for `depsReducer`,
`settingsModel`, `dialogModel`, `depsStepVisible`; `src/lib/agentUpdates.test.ts` for the banner,
status-line and dialog rules; `src/lib/settings.test.ts:38` and `settingsForm.test.ts:41` only seed
`agent_update_check_hours`).

### Dependencies

| Command / event | Wrapper | Args | Reply | Callers and when |
|---|---|---|---|---|
| `deps_status` | `depsStatus` ipc.ts:1540 | none | `DepsSnapshot` | `DepsProvider` mount (DepsProvider.tsx:71, after subscribing) and `refresh()` (:58), re-run when recovery's `HERDR_NOT_FOUND` flips (:80-90) |
| `deps_recheck` | `depsRecheck` :1545 | none | `DepsSnapshot` (also emits `deps://status`) | Settings DepsSection "Re-check" (DepsSection.tsx:66, then reloads doctor rows); DepsUpgradeDialog "Re-check" (DepsUpgradeDialog.tsx:122) |
| `deps_doctor` | `depsDoctor` :1549 | none | `DoctorRow[]` | DepsSection `loadRows` (:48) on mount and whenever `run.type`, `pinned_bin` or `floor.type` change (:60), and after a re-check |
| `deps_install` | `depsInstall` :1555 | `{ tier: DepsTier \| null, confirmOverwrite: bool }` | `void`; progress via events | Only through `useDepsInstall` (DepsProvider.tsx:120-150), which first asks "Replace existing herdr?" when `overwrite_target` is set and `tier !== "direct"`. Used by Rail deps card (Rail.tsx:277-292), DepsSection install action (:90), DepsUpgradeDialog (:52), onboarding DepsStep (DepsStep.tsx:84) |
| `deps_snooze_upgrade` | `depsSnoozeUpgrade` :1560 | none | `void` | DepsUpgradeDialog "Later" on a soft prompt (DepsUpgradeDialog.tsx:46) |
| `deps_set_herdr_bin` | `depsSetHerdrBin` :1565 | `{ path: string \| null }` | `DepsSnapshot` | `browseForHerdr` (DepsStep.tsx:21-29: native file dialog, then set) from DepsSection Browse… and DepsStep; DepsSection "clear pin" passes `null` (:75) |
| `deps_restart_to_finish` | `depsRestartToFinish` :1571 | none | `DepsSnapshot` (also emits `deps://status`) | DepsSection restart_to_finish action (:83), behind a confirm when `daemon.session_count > 0` |
| `deps_details` | `depsDetails` :1576 | none | `string` | `copyDepsDetails` (DepsStep.tsx:32) → clipboard; buttons in DepsSection (:165), DepsUpgradeDialog (:114), DepsStep (:155) |
| `deps://status` | `onDepsStatus` :1580 | — | `DepsSnapshot` (replaces, never merges) | DepsProvider (:68) → reducer `status` |
| `deps://progress` | `onDepsProgress` :1584 | — | `DepsProgressEvent {run_id, stage, downloaded, total, line}` | DepsProvider (:69) → reducer `progress` (dropped unless `run_id` matches the running run) |

State fan-out: `DepsProvider` (App.tsx:1643) → `useDeps()` in Rail (deps card), SettingsDrawer
`DepsSection` (SettingsDrawer.tsx:1044), `DepsUpgradeDialog` (App.tsx:1474; opens on the snapshot's
`prompt` or `setUpgradeOpen(true)`, closes itself when no longer below floor, DepsProvider.tsx:92-97),
Onboarding/DepsStep.

### Agent CLI updates

| Command / event | Wrapper | Args | Reply | Callers and when |
|---|---|---|---|---|
| `agent_updates_status` | `agentUpdatesStatus` :1678 | none | `AgentUpdatesSnapshot` | `AgentUpdatesProvider` mount (AgentUpdatesProvider.tsx:188), after subscribing; seeds `stopped` |
| `agent_updates_check` | `agentUpdatesCheck` :1684 | `{ force: bool }` | `AgentUpdatesSnapshot` (probing check also emits status) | `check()` force=true from Settings AgentUpdatesSection "check now" (:207; SettingsDrawer.tsx:362); `checkQuietly()` force=false on every `agent-updates://prompt` (:152, :182) |
| `agent_update_skip` | `agentUpdateSkip` :1689 | `{ cli, version }` | `AgentUpdatesSnapshot` | Banner "skip this version" (:223); persisted to user config |
| `agent_update_run` | `agentUpdateRun` :1696 | `{ cli }` | `RunPlan {command, cwd}` | AgentUpdateDialog `run()` (AgentUpdateDialog.tsx:85) |
| `agent_update_close` | `agentUpdateClose` :1701 | none | `void` | AgentUpdateDialog unmount if a run started (:117) |
| `agent_update_live_sessions` | `agentUpdateLiveSessions` :1706 | `{ cli }` | `UpdateSession[]` | AgentUpdateDialog first step, Windows only (:100) |
| `agent_update_stop` | `agentUpdateStop` :1711 | `{ cli }` | `UpdateSession[]` (emits `stop` first) | AgentUpdateDialog "stop and update" (:125) |
| `agent_update_restart` | `agentUpdateRestart` :1717 | `{ cli }` | `UpdateSession[]` | Banner/dialog outcome "restart {cli} sessions" (:230) |
| `set_agent_update_check_hours` | `setAgentUpdateCheckHours` settings.ts:136 | `{ hours }` | `void` | Settings AgentUpdatesSection interval field (SettingsDrawer.tsx:379); host.rs:798, persist-only |
| `agent-updates://status` | :1721 | — | `AgentUpdatesSnapshot` | Provider (:163) replaces snapshot |
| `agent-updates://run` | :1725 | — | `AgentRunEvent {cli, outcome}` | Provider (:165) → `runResult` seq, read by dialog + banner |
| `agent-updates://stop` | :1729 | — | `AgentSessionsEvent {cli, keys}` | Provider (:172) → `stopped` map (panes show "stopped for update") |
| `agent-updates://restart` | :1733 | — | `AgentSessionsEvent` | Provider (:177) → `pendingRestart`; TerminalPane restarts (TerminalPane.tsx:1077) |
| `agent-updates://prompt` | :1737 | — | `AgentPromptEvent {project, worktree, cli}` | Provider (:182); emitted by the herdr backend (src-tauri/src/backend/herdr/mod.rs:120,1061) |

### Providers

There is no `available_providers` Tauri command. React uses `cli_availability`
(`cliAvailability`, ipc.ts:1743 → `Record<CliKind, bool>`), called by App.tsx:411 on mount
(`withClaudeAvailable`). Tauri side: host.rs:360 `cli_availability()` (active project's overrides
when there is one) and `get_settings` (host.rs:347) which embeds the same map and first calls
`invalidate_discovery_misses()`.

## 2. The GPUI Backend trait today (gpui/backend/src/backend.rs)

Present (exact signatures):

```rust
fn deps_status(&self) -> BackendFuture<DepsStatus>;                         // :212
fn available_providers(&self) -> BackendFuture<ByCli<bool>>;                 // :216 (≙ cli_availability)
fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus>;              // :293
fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;      // :375
fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>; // :377
fn agent_update_skip(&self, cli: CliKind, version: &str)
    -> BackendFuture<AgentUpdatesSnapshot>;                                  // :379
fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>; // :384
fn ui_stub(&self, _stub: UiStub) -> BackendFuture<()>  // default Ok; UiStub::Deps(String) :176, UiStub::AgentUpdate(CliKind) :178
// Event (:88-123):
Event::AgentUpdatesStatus(AgentUpdatesSnapshot),   // agent-updates://status
Event::AgentUpdateRun(AgentRunEvent),              // agent-updates://run
```

Missing: `deps_recheck`, `deps_doctor`, `deps_install`, `deps_snooze_upgrade`, `deps_set_herdr_bin`,
`deps_details`, `set_agent_update_check_hours`, `agent_update_run`, `agent_update_close`,
`agent_update_live_sessions`, `agent_update_stop`; events `deps://status`, `deps://progress`,
`agent-updates://stop`, `agent-updates://restart`, `agent-updates://prompt`.

### Model types vs Tauri serde types

Mapping is `map_one` (real.rs:365): `serde_json::to_value(core)` → `from_value::<Model>`. Model
structs have no `deny_unknown_fields`, so extra Tauri fields are dropped silently; a missing
non-`default` field or a renamed variant drops the whole value (logged, read fails).

**`DepsStatus`** (model types.rs:654) vs Tauri `DepsSnapshot` (deps/service.rs:104):

| Field | Tauri | Model | Note |
|---|---|---|---|
| herdr_installed | bool | bool | ok |
| floor | `FloorState` (floor.rs:19) | `FloorState` (types.rs:582) | same tags; `ProtocolMismatch.found/want` u64 vs **u32** (fine for protocol 22) |
| pinned_bin | Option<String> | — | **missing** |
| platform | Option<String> | Option<String> `#[serde(default)]` | ok |
| run | `RunState` (service.rs:64) | `DepsRunState` (types.rs:630) | ok; `tier: Tier` serializes `"script"/"direct"/"manual"`, model keeps `String`; `Stage`/`FailureKind` (`blocked_by_av` explicit rename) / `NextStep` match model snake_case enums |
| prompt | Option<UpgradePrompt{kind: too_old\|protocol_mismatch, found, hard}> | — | **missing** |
| live_sessions | usize | — | **missing** |
| route | Option<UpgradeRoute> (tag `type`: direct, script_then_direct, external{instruction}) | — | **missing** |
| overwrite_target | Option<String> | — | **missing** |
| manual | ManualRoute{reason: Option<ManualReason>, commands: [{shell, command}], link} | — | **missing** |

The model comment (types.rs:651) says this is "the part the rail's deps line reads". The settings
worktree's proposal (0095 D4) plans to grow `DepsStatus` with these fields under `#[serde(default)]`.
Both worktrees must add them identically or one of them adds them first; recommend this slice owns
the wire types (below).

**Missing model types:** `DepsTier` (Tauri `Tier`, preflight.rs:81, Serialize+Deserialize),
`DepsProgressEvent` (Tauri `ProgressEvent` service.rs:129: `run_id u64, stage, downloaded u64,
total Option<u64>, line Option<String>`), `DoctorRow` (doctor.rs:34: `tool String` — "herdr", "git",
"claude", "codex", "antigravity"; `path, version, floor, hint: Option<String>`;
`status: ok|missing|too_old|unknown`; `action: Option<install|upgrade|browse>`), `UpgradePrompt`,
`PromptKind`, `UpgradeRoute`, `ManualRoute`, `ManualCommand`, `ManualReason`.
React types `tool` as `"herdr" | "git" | CliKind` — the model can keep `String` (parse with
`parse_cli_kind` for titles) to avoid dropping a row over a new tool.

**Agent updates** (model agent_updates.rs vs Tauri agent_updates/mod.rs + model.rs): field-for-field
equal. `InstallKind` (npm/brew/native/unknown), `AgentUpdateState` (tag `type`: unchecked,
not_installed, unknown, up_to_date, available{installed, latest, command}, skipped{latest}),
`AgentUpdateEntry` (Tauri has `#[serde(skip)] run`, absent from the wire), `UpdateSession`,
`StoppedSession` (`#[serde(flatten)] session` on both), `AgentUpdatesSnapshot{agents:
BTreeMap<CliKind,_>, checked_at, stopped, running}`, `RunOutcome` (updated{from,to},
unchanged{version}, failed{code i32, hint}, timed_out), `AgentRunEvent` ≙ Tauri `RunEvent`. Note the
Tauri side has `WatchEnd::Cancelled` (mod.rs:198) which is internal, never on the wire.
**Missing model types:** `RunPlan{command, cwd}` (mod.rs:165), `AgentSessionsEvent{cli, keys}`
(≙ `SessionsEvent` mod.rs:191), `AgentPromptEvent{project, worktree, cli}`.

**Providers:** `ByCli<bool>` (providers.rs:14) has no serde; the Tauri reply is
`BTreeMap<keitora_tasks::CliKind, bool>`. The real adapter needs an explicit conversion (missing key
→ false) and should apply `with_claude_available` the way App.tsx does, or leave that to the app
(store.rs:115 reads it raw today).

## 3. What MockBackend and RealBackend answer today

| Call | MockBackend (gpui/backend/src/mock.rs) | RealBackend (gpui/backend-real/src/real.rs) |
|---|---|---|
| `deps_status` | `read(st.deps)` :2860; seeded from `scenario.rs:463` (installed, Ok, windows-x86_64, Idle) | `not_yet("the dependency check")` :728 |
| `available_providers` | `read(st.providers)` :2868 (from scenario `Providers`) | `not_yet("the provider check")` :732 |
| `deps_restart_to_finish` | `act(Action::DepsRestartToFinish)` :3060 → `State::deps_restart_to_finish` :1134: `Invalid` unless floor is `RestartToFinish`, else floor Ok + run Idle, returns snapshot; **emits no event** (Tauri emits `deps://status`) | `not_yet("the dependency setup")` :801 |
| `agent_updates_status` | `read(st.agent)` :3344; `default_agent_updates` :462 = all UpToDate | `not_yet(AGENT_UPDATES)` :901 |
| `agent_updates_check` | records `Action::AgentUpdatesCheck{force}`, returns snapshot :3348 (no probing, no event) | `not_yet` :905 |
| `agent_update_skip` | records action, `skip_agent` :1942 (Available→Skipped if version matches), emits `AgentUpdatesStatus` | `not_yet` :909 |
| `agent_update_restart` | records action, `restart_agent` :1958 (stopped for cli, then live sessions) | `not_yet` :917 |
| `ui_stub(Deps/AgentUpdate)` | recorded | default `Ok(())` |
| Test setters | `set_agent_update` :2656, `set_agent_stopped`, `finish_agent_run` :2672 (emits `AgentUpdateRun`); no deps setter beyond scenario | — |

Contract suite (gpui/backend/src/contract.rs): `ok_or_unavailable("deps_status")` :507 and
`("available_providers")` :509 only — accepts Ok or `Unavailable`. No contract case covers the
agent-update calls or `deps_restart_to_finish`. Mock tests: mock_tests.rs:737
(`deps_restart_to_finish_settles_the_floor`), :1640, :1661 (agent updates); :620 records provider
actions.

**Big structural fact for the plan:** the services are still in `src-tauri`, not `keitora-core`:
`src-tauri/src/deps/` (service depends on `crate::backend::SharedBackend`, `crate::engine`,
`herdr::recovery::RecoveryPhase`, `herdr::env::discover_exe`, `agent_updates::probe::Prober`,
`crate::paths::keitora_home`) and `src-tauri/src/agent_updates/` (depends on `PtyBackend`,
`SessionEngine`, `SessionKey`, `host::launch_for`, `codex_env`, `updater::source::http_client`).
`crates/keitora-core/src/lib.rs:21-31` has no `deps` or `agent_updates` module. The slice is an
extraction (P4/R2) before it is a wiring. Existing seams that help: `HerdrConfig` (service.rs:148,
pin read/write; impl `UserHerdrConfig` mod.rs:166 writes the **user registry**),
`DepsContext{keitora_home, home, env, …, config, prober}` (service.rs:160), `Prober`
(probe.rs:23: config/exe/resolve/is_file/installed/invalidate/latest — `latest` hits the network),
`AgentUpdates::new(prober, sink: Arc<dyn EmitSink>, home)` (mod.rs:221).
Real backend has no herdr server (real.rs:7-9), so the restart/upgrade path and
`live_sessions` have nothing to drive yet.

Config writes to guard (R1 + live-config-guard memory): `deps_set_herdr_bin` (`[pty] herdr_bin`),
`agent_update_skip` (`[updates] agent_skip_*`, commands.rs:61 via `user_config_path()`),
`set_agent_update_check_hours` (host.rs:798, same). All use the process-wide
`keitora_tasks::user_config_path()`; the real backend must route them to `Home::registry`
(the sandbox), never the global path. `deps_snooze_upgrade` is in-memory.

## 4. GPUI app consumers and plan docs

App today:
- `store.rs:113` `Read::Deps => deps_status`, `:115 Read::Providers => available_providers`,
  `Update::Deps(DepsStatus)` :138, `deps: Option<DepsStatus>` :321. No event re-reads `Deps`
  (there is no deps event yet); `AgentUpdatesStatus/AgentUpdateRun` are ignored by the store (:283).
- `rail.rs:1118` calls `deps_restart_to_finish` (restart-to-finish, with confirm when sessions);
  `rail.rs:1144-1158` `deps_action`: Install/TryDirect/Upgrade → `ui_stub(UiStub::Deps("install"|
  "try_direct"|"upgrade"))`. Deps line rendered by `deps_line` :1484 from `deps::card_model`.
- `banners.rs:90` seeds from `agent_updates_status`; listens to `AgentUpdatesStatus`/`AgentUpdateRun`
  (:118, :171); `skip` → `agent_update_skip` (:221); `restart` → `agent_update_restart` (:257);
  `update` → `ui_stub(UiStub::AgentUpdate(cli))` (:210). Never calls `agent_updates_check` (doc
  says it is the settings section's seam).
- `demo.rs:101-134` uses `MockBackend::set_agent_update`.

Plans:
- `plans/gpui-poc-completion.md`: #95 settings drawer includes "providers, deps (install, upgrade,
  doctor; DepsUpgrade and AgentUpdate dialogs)"; #101 lists deps and agent updates for extraction;
  #102 lists deps in RealBackend scope; #104 "Transfer, drive and agent-update flows" [RealBackend,
  pane overlays] owns agent-update runs end to end. P4 names the slice "deps and agent updates
  (settings)" separate from "drive, transfer and agent-update flows (#104)". P5: contract suite runs
  both adapters. P6/R1: sandbox home only. P2: src-tauri stays green.
- `docs/adr/0001-gpui-backend-seam-and-slices.md`: expand, then one slice per surface moving only
  what that surface needs; src-tauri keeps building.
- `plans/gpui-poc-roadmap.md:67,73`: settings drawer and the AgentUpdate / DepsUpgrade dialogs are
  parity surfaces; nothing call-level.
- **Settings worktree proposal** (branch `llm/andrew/keitora/0095-gpui-settings`, commit `e2a8f4a4`,
  `plans/0095-gpui-settings/proposal.md` D4 lines 213-252) already plans these trait additions,
  mock-backed, with every new real call `not_yet`:
  `deps_doctor() -> Vec<DoctorRow>`, `deps_recheck() -> DepsStatus`,
  `deps_set_herdr_bin(Option<String>) -> DepsStatus`,
  `deps_install(Option<DepsTier>, confirm_overwrite) -> ()`, `deps_snooze_upgrade() -> ()`,
  `browse_for_herdr() -> Option<String>`, `set_agent_update_check_hours(u32) -> ()`,
  `agent_update_live_sessions(cli) -> Vec<UpdateSession>`, `agent_update_run(cli) -> RunPlan`,
  `agent_update_stop(cli) -> ()`, `agent_update_close() -> ()`; events `Event::DepsStatus(DepsStatus)`
  and `Event::DepsProgress(DepsProgressEvent)`; `DepsStatus` grows the full snapshot with
  `#[serde(default)]`. It also replaces `UiStub::Deps("upgrade")` and `UiStub::AgentUpdate`.
  Discrepancies with Tauri to settle now:
  - **`deps_details` is missing** from 0095's table, yet its DepsUpgrade dialog has "Copy details".
  - **`agent_update_stop` returns `()`** in 0095; Tauri returns `Vec<UpdateSession>`.
  - `browse_for_herdr` is not a Tauri command (React does the file dialog then `deps_set_herdr_bin`).
    A file picker is UI, not backend; keep it in the app (GPUI `prompt_for_paths`) and keep the seam
    at `deps_set_herdr_bin`, or the real backend grows an opener-like dialog dependency.
  - No `Event::AgentUpdateStop/Restart/Prompt` in 0095 (fine: they belong to the flows slice).

## 5. Proposed Backend call list

Naming: mirror the Tauri command names exactly (as the existing trait does), with one existing
exception kept: `available_providers` ≙ `cli_availability` (rename not worth the churn; document it
on the method). Model types named after the React `ipc.ts` names (`DepsTier`, `DepsProgressEvent`,
`DoctorRow`, `RunPlan`, `AgentSessionsEvent`, `AgentPromptEvent`), keeping `DepsStatus` (= Tauri
`DepsSnapshot`) since the app already uses that name.

### A. Tracking and settings (this slice: real implementations)

```rust
// existing, now real
fn deps_status(&self) -> BackendFuture<DepsStatus>;
fn available_providers(&self) -> BackendFuture<ByCli<bool>>;            // `cli_availability`
fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;
fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>;
fn agent_update_skip(&self, cli: CliKind, version: &str) -> BackendFuture<AgentUpdatesSnapshot>;

// new
/// `deps_recheck`: re-read the pinned herdr and its version; also emits `Event::DepsStatus`.
fn deps_recheck(&self) -> BackendFuture<DepsStatus>;
/// `deps_doctor`: herdr, git and one row per provider CLI.
fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>>;
/// `deps_install`: start (or attach to) an install/upgrade; resolves once started, progress
/// arrives as `Event::DepsProgress`, the end as `Event::DepsStatus`.
fn deps_install(&self, tier: Option<DepsTier>, confirm_overwrite: bool) -> BackendFuture<()>;
/// `deps_snooze_upgrade`: "Later" on a soft upgrade prompt (in memory).
fn deps_snooze_upgrade(&self) -> BackendFuture<()>;
/// `deps_set_herdr_bin`: pin the herdr at `path` (validated) or clear the pin with `None`.
fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus>;
/// `deps_details`: the plain-text "Copy details" report.
fn deps_details(&self) -> BackendFuture<String>;
/// `set_agent_update_check_hours`: persist the check interval (0 = off).
fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()>;

// Event additions
Event::DepsStatus(DepsStatus),             // deps://status (whole snapshot, replaces)
Event::DepsProgress(DepsProgressEvent),    // deps://progress
```

Also existing: `deps_restart_to_finish(&self) -> BackendFuture<DepsStatus>` should emit
`Event::DepsStatus` (mock today doesn't). On the real backend it needs a herdr server; until the
real-terminals task it answers `Unavailable` (as should the restart stage of `deps_install` upgrades;
a fresh install with no server can run end to end in the sandbox, but must never touch the live herdr
or the live `%LOCALAPPDATA%` managed dir — `keitora_home` comes from `Home`).

Model additions (gpui/model): `DepsStatus` += `pinned_bin, prompt, live_sessions, route,
overwrite_target, manual` all `#[serde(default)]` (manual needs a `Default`); new `DepsTier`,
`DepsProgressEvent`, `DoctorRow`/`DoctorStatus`/`DoctorAction`, `UpgradePrompt`/`PromptKind`,
`UpgradeRoute`, `ManualRoute`/`ManualCommand`/`ManualReason`. Each gets a JSON round-trip test
against a literal copied from the Tauri serializer (as agent_updates tests do at
src-tauri/src/agent_updates/model.rs:1116-1138).

Store: `Event::DepsStatus(s)` → `Update::Deps(s)`; `DepsProgress` ignored by the store (the dialog /
section reads it).

### B. Pane-driving agent-update run (later slice, #104 flows; mock-backed now, real `not_yet`)

```rust
/// `agent_update_run`: open the update pane and type the update; returns what runs where.
fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan>;
/// `agent_update_close`: close the update pane; safe when there is none.
fn agent_update_close(&self) -> BackendFuture<()>;
/// `agent_update_live_sessions`: live sessions running `cli`.
fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
/// `agent_update_stop`: stop every live session running `cli`; emits `AgentUpdateStop` first.
fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;  // not `()`
fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>; // exists

Event::AgentUpdateStop(AgentSessionsEvent),     // agent-updates://stop
Event::AgentUpdateRestart(AgentSessionsEvent),  // agent-updates://restart
Event::AgentUpdatePrompt(AgentPromptEvent),     // agent-updates://prompt (from the herdr backend)
```

These need `PtyBackend`/`SessionEngine` on the real side (the update pane `__keitora/agent-update`,
host.rs:3990-4032) and so wait for real terminals. Recommend adding the trait methods (mock +
`not_yet`) in the 0095 worktree or here early, so the dialog compiles against final shapes.

### Coordination notes for the plan

1. Publish section A's signatures and the model types first (one small commit), so the settings
   worktree codes against them; agree who adds them to avoid a double add of `DepsStatus` fields.
2. Fix 0095's `agent_update_stop -> ()` to `Vec<UpdateSession>` and add `deps_details`.
3. Keep `browse_for_herdr` out of the trait (app-side picker + `deps_set_herdr_bin`).
4. Contract suite: add `ok_or_unavailable` reads for `deps_doctor`, `deps_details`,
   `agent_updates_status`; action cases for skip/set-hours that assert the write lands in the
   sandbox registry (mirrors the live-config guard), never the process-wide path.
5. Network: `agent_updates_check` and `deps_install` hit the network via `Prober::latest` and the
   manifest; real-adapter tests must inject a fake `Prober` / manifest source.
