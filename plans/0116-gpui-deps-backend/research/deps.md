# Research: moving `src-tauri/src/deps/` into `keitora-core`

Read-only survey of the dependency-setup module (herdr install/upgrade, floor, preflight,
manifest, manual route, doctor, `DepsService`) as of `4f428843`. All paths are relative to
the worktree root. Line numbers are from that commit.

Module size: 8,082 lines across 12 files (service_tests.rs 1,686; service.rs 1,108;
mod.rs 932; tier2.rs 913; tier1.rs 863; manifest.rs 830; preflight.rs 452; floor.rs 414;
upgrade.rs 352; manual.rs 278; doctor.rs 175; commands.rs 79) plus
`fixtures/latest.json`.

Already Tauri-free in shape: `floor`, `manifest` (except `HttpNet`), `preflight`, `manual`,
`tier1`, `tier2`, `upgrade`, most of `doctor` and `service`. The Tauri surface is confined
to `commands.rs` and `startup` / `AppSink` / `UserHerdrConfig` in `mod.rs:150-238`.

---

## 1. Dependencies on the rest of src-tauri and on keitora-tasks

### 1a. `crate::backend` / `crate::engine` (the backend seam)

| Use | Where | Core equivalent? | Seam |
|---|---|---|---|
| `SharedBackend` (`Arc<dyn PtyBackend>`) held in `Inner.backend` | service.rs:15, 231; `new` 869 | No (PtyBackend is src-tauri) | New trait, see below |
| `backend.recovery_snapshot().reason_code != Some(NOT_FOUND_CODE)` | service.rs:381 (`read_view`) | `RecoveryPayload` is already core (`keitora_core::recovery::payload`, payload.rs:32) | trait method `herdr_missing() -> bool` (adapter compares the code) |
| `backend.recovery_snapshot().phase` -> `restart_takes_effect` | service.rs:256-264, 545, 613 | `Phase` is core (`recovery::machine::Phase`; src-tauri aliases it as `RecoveryPhase`, backend/herdr/recovery/mod.rs:32) | trait method `recovery_phase() -> Phase` |
| `backend.status_payload_snapshot().state == "Connected"` | service.rs:519-521 (`server_running`) | No (`StatusPayload` is src-tauri, backend/mod.rs:343) | trait method `server_running() -> bool` |
| `backend.restart()` (+ `PtyBackendError` -> `String`) | service.rs:567, 667 | No | trait method `restart() -> Result<(), String>` |
| `backend.refresh_integration()` | service.rs:568, 672 | No | trait method `refresh_integration()` |
| `backend.floor_slot()` | mod.rs:203 (startup only) | No, but `FloorSlot` itself moves to core | stays in src-tauri startup |
| `engine.running_count()` (`SharedEngine`) | service.rs:16, 229, 382 | No (`SessionEngine` is src-tauri, engine/mod.rs:852) | trait method `live_sessions() -> usize` |
| `NOT_FOUND_CODE` | service.rs:13, 381 (`backend/herdr/exe_missing.rs:19`) | No | stays in the adapter (or move the const to core next to `RecoveryPayload`) |
| `RecoveryPhase` | service.rs:14, 256 | Yes: `keitora_core::recovery::machine::Phase` | use directly |
| `ServerStatus` (for `FloorSlot::observe` / `judge`) | floor.rs:9, 55-57, 128-134 (`backend/herdr/cli.rs:101`, a 4-field plain struct) | No | Move `ServerStatus` to `keitora_core::server` and re-export from cli.rs (same pattern as `PaneProcessInfo`, cli.rs:120), or change `observe` to take `(version, protocol)` |
| `herdr_var_names` | mod.rs:34, 342 (`backend/herdr/env.rs:236`, pure) | No | Move to core (e.g. `keitora_core::server::herdr_var_names` or a new `deps::env`), re-export from env.rs |
| `configure_command` (CREATE_NO_WINDOW) | mod.rs:449 (`backend/herdr/mod.rs:200`) | No public one (`keitora_tasks::CommandNoWindow` is `pub(crate)`, config.rs:2413; gpui/terminal has its own const) | Inline a 6-line `no_window` in core's `RealProc` |
| `discover_exe`, `LoginSearch` | mod.rs:181-195 (`UserHerdrConfig::current_exe`) | No | Stays in src-tauri (behind `HerdrConfig`) |

All of the backend/engine uses collapse into one host trait (proposed name `DepsHost`, see
section 8). Every call already maps errors to `String` (service.rs:567, 667), so no error
type has to move.

### 1b. Other src-tauri modules

| Use | Where | Core equivalent? | Seam |
|---|---|---|---|
| `crate::agent_updates::probe::Prober` (trait) + `MachineProber` | service.rs:12, 172; mod.rs:211; doctor.rs:128-160, 165 | No. `Prober` (agent_updates/probe.rs:23-40) depends only on `keitora_tasks::{UserConfig, CliKind}` | Doctor uses only `config()`, `exe()`, `installed()`. Either move the `Prober` trait to core (it is pure) and re-export, or define a narrow `CliProbe` in core with a blanket adapter. `MachineProber` stays in src-tauri |
| `crate::agent_updates::model::install_hint` | doctor.rs:142 (model.rs:144-153, `cfg!`-only constants) | No | Add `fn install_hint(&self, cli) -> Option<String>` to the probe seam, or move the two AGY hint constants to core |
| `crate::updater::source::http_client()` | manifest.rs:388-389 (`HttpNet::get`) | No; core has no `reqwest` | Inject the client: `HttpNet::new(client: &'static reqwest::blocking::Client)` or keep `HttpNet` in src-tauri; the User-Agent is `Keitora/<src-tauri CARGO_PKG_VERSION>` (updater/source.rs:86), another reason to inject |
| `crate::paths::keitora_home()` | mod.rs:205, 229 | It is `keitora_tasks::keitora_home` re-exported (paths.rs:4) | Startup only; GPUI passes its sandbox home |
| `app.package_info().version` | mod.rs:210 | n/a | Startup only (`DepsContext.app_version` already injected) |

### 1c. `tauri::*`

Only in: `commands.rs` (whole file: `State`, `#[tauri::command]`,
`tauri::async_runtime::spawn_blocking`, commands.rs:6, 17, 23-79), and `mod.rs:152-162`
(`AppSink`, `tauri::Emitter`), `mod.rs:200-238` (`startup`: `tauri::Manager`,
`app.state`, `app.manage`). Nothing else in deps touches Tauri.

### 1d. `keitora_tasks`

| Use | Where | Live path? |
|---|---|---|
| `UserConfig::load()` | mod.rs:170, 182 | Yes, live registry (stays in src-tauri `UserHerdrConfig`) |
| `user_config_path()` + `UserConfig::set_herdr_bin_at` | mod.rs:176-177 | Yes (stays in src-tauri) |
| `CliKind`, `CliKind::ALL`, `UserConfig` (type) | doctor.rs:6, 127, 167 | No (types only) |
| `herdr_release_exes_in`, `herdr_releases_dir_with_home(home)` | tier1.rs:173-174 | No, explicit home |
| `sort_versions_desc` | tier2.rs:311 | No, pure |

core already depends on keitora-tasks (crates/keitora-core/Cargo.toml), with the
`live-path-guard` feature in dev-deps, so these are free.

### 1e. Crates the move adds to keitora-core

From src-tauri/Cargo.toml: `semver = "1"` (34), `sha2 = "0.10"` (52),
`zip = { version = "9.5", default-features = false, features = ["deflate-flate2"] }` (53),
`rand = "0.8"` (58, staging dir names, tier2.rs:182). `reqwest`/`rustls` (32-33) only if
`HttpNet` moves (consider a cargo feature, e.g. `http`, so GPUI crates that do not install
herdr avoid the TLS stack). `log` and `serde_json` are already there; `tempfile` is already
a dev-dep. `dirs` is NOT needed in core (only startup uses `dirs::home_dir`).

---

## 2. Sink / event surface

### Events

| Event | Const | Payload | Emitted from |
|---|---|---|---|
| `deps://status` | `STATUS_EVENT`, service.rs:26 | `DepsSnapshot` (service.rs:99-122) | `Inner::emit_after` (service.rs:362-376) via `publish` 414-421, `on_floor` 423-429, `set_tier` 713-729, `progress` (on stage change) 777, `start_install` 1000, `snooze_prompt` 1030 |
| `deps://progress` | `PROGRESS_EVENT`, service.rs:27 | `ProgressEvent` (service.rs:126-135) | `progress` 777, `finish` 860 (terminal event), `start_install` 1000 |

Payload types (all `Serialize`, wire contract asserted in
`service_tests.rs:1562 snapshot_and_event_json_shapes` and mirrored in `src/lib/ipc.ts:1496,
1514`): `DepsSnapshot` -> `FloorState` (floor.rs:18, `#[serde(tag="type")]`), `RunState`
(service.rs:62, tagged), `UpgradePrompt` / `PromptKind` (89-96), `UpgradeRoute`
(preflight), `ManualRoute` (manual.rs), `Tier`, `Stage` (mod.rs:45), `FailureKind`
(mod.rs:66, note `blocked_by_av` rename), `NextStep` (mod.rs:89). Command replies also
serialize `DoctorRow` (doctor.rs:33) and the `details_report` string.

### Existing sink trait and impls

- Trait: `DepsSink { emit_status(&DepsSnapshot); emit_progress(&ProgressEvent) }`,
  service.rs:141-144. Contract: called in state-change order; must not call back into the
  service. Ordering is guaranteed by the `emit` mutex taken before the state lock drops
  (service.rs:242-243, 362-376).
- Production impl: `AppSink(tauri::AppHandle)`, mod.rs:152-163 (a *second* `AppSink`
  name; the shared one is `backend/emit.rs:9`, which already implements `EmitSink`).
- Test impls: `RecSink` (service_tests.rs:256-328: records statuses/progress,
  `wait_finished`), and `Shared<T>` forwarding (service_tests.rs:96-103).

### Expressing it through `EmitSink`

`EmitSink::emit(&self, event: &str, payload: serde_json::Value)` (emit.rs:7-9).

- Replace `sink: Box<dyn DepsSink>` with `sink: Arc<dyn EmitSink>` and in `emit_after`
  call `sink.emit(STATUS_EVENT, serde_json::to_value(snap)?)` /
  `sink.emit(PROGRESS_EVENT, ...)`. Serialization cannot fail for these types; use
  `unwrap_or(Value::Null)` + `debug_assert` or a `log::warn` to stay panic-free.
- src-tauri then passes `Arc::new(crate::backend::emit::AppSink(app.clone()))` and deletes
  the local `AppSink` (mod.rs:152-163). Behaviour is identical: Tauri's `emit` serializes
  the payload to JSON anyway, so emitting a pre-built `Value` produces the same webview
  bytes.
- Keep `STATUS_EVENT` / `PROGRESS_EVENT` public consts in core (GPUI matches on them, like
  `registry::PROJECT_CHANGED` in gpui/backend-real/src/real.rs:237-250).
- GPUI side: its `EmitSink` can either deserialize the `Value` back into
  `DepsSnapshot`/`ProgressEvent` (would need `Deserialize` derives on the payload types,
  currently `Serialize` only) or, like the registry events, ignore the payload and re-pull
  `DepsService::snapshot()` on the worker. The second needs no derive changes; progress
  events do carry data not in the snapshot (`downloaded`, `total`, `line`), so for those
  either derive `Deserialize` or re-read. Recommend adding `Deserialize` to
  `ProgressEvent` and `Stage` only.
- Tests: `RecSink` becomes an `EmitSink` recorder that filters by event name and
  `serde_json::from_value`s (or keeps raw `Value`s; the shape test already compares JSON).

---

## 3. Process / IO side effects

### Existing seams (already injectable, used by tests)

| Seam | Defined | Real impl | Fakes |
|---|---|---|---|
| `Proc` (run with timeout + line callback) | mod.rs:298-307, `ProcSpec` 243-261, `ProcOutput` 263-275, `ProcError` 277-296 | `RealProc` mod.rs:388-479 (std::process, piped, poll+drain, `configure_command`) | `fakes::FakeProc` mod.rs:608-665; `ScriptProc` service_tests.rs:149-226 |
| `Fs` | mod.rs:519-538 | `RealFs` mod.rs:541-604 | `fakes::FakeFs` mod.rs:668-720 (RealFs on a temp dir + `fail_rename`) |
| `Net` | manifest.rs:151-161 | `HttpNet` manifest.rs:360-441 | `manifest::fake::FakeNet` manifest.rs:444-510 |
| `HerdrConfig` (pin + discovery) | service.rs:146-154 | `UserHerdrConfig` mod.rs:166-196 | `MemConfig` service_tests.rs:228-250 |
| `Prober` | agent_updates/probe.rs:23 | `MachineProber` | `FakeProber` service_tests.rs:329-350 |
| `DepsContext` (homes, env snapshot, release flag, app version) | service.rs:157-172 | built in `startup` mod.rs:204-212 | built in `Rig::over` service_tests.rs:393-411 |

### Process spawns (all through `Proc` unless noted)

- `<exe> --version`: `binary_version` mod.rs:366-385. Callers: `refresh_machine`
  service.rs:496-503 (every `recheck`, `finish`, `set_herdr_bin`, `restart_to_finish`,
  doctor `herdr_row` doctor.rs:61), `manual::validate_browse_path` manual.rs:82-95,
  tier1 post-install check (tier1.rs ~300-318), tier2 `verify_runs` tier2.rs:135-148,
  and outside deps `health/driver.rs:432` (with `RealProc`).
  **Hidden live read:** mod.rs:374 builds the env-removal list from `std::env::vars_os()`
  (names only) instead of `DepsContext.env`. Harmless but not injectable; make
  `binary_version` take the names (or `&DepsContext.env`) in core.
- `git --version`: doctor.rs:100-104.
- tier1: `curl` download of install.sh (`download_command` tier1.rs:41, run 218-250),
  vendor script `powershell ... install.ps1` / `sh <script>` (`script_command` tier1.rs:59,
  run 270-318, 10-min-class `SCRIPT_TIMEOUT`), script-host probe `powershell`
  (`probe_command` tier1.rs:340, `probe_script_host` 370; called from upgrade.rs:146-149
  only for release builds without `KEITORA_HOME` / `KEITORA_HERDR_BIN`).
- claude/codex/agy `--version` and discovery: through `Prober` (MachineProber), doctor.rs:128-160.
- Not via `Proc`: none in deps itself.

### Network

- `GET https://herdr.dev/latest.json` (`MANIFEST_URL` manifest.rs:15) in `Inner::select`
  upgrade.rs:85-117; asset download in tier2 `install_staged` (~tier2.rs:204). Host
  allowlist manifest.rs:18-23, 282-309 (checked before and after redirects).

### File writes / deletes

| What | Where | Through `Fs`? |
|---|---|---|
| `<keitora_home>/deps-installed.json` (record of Keitora-installed herdr paths) | service.rs:31, 433-470 | yes |
| staging dir `<keitora_home>/bin/herdr/.staging-<rand>`, asset, unpack, rename to `<version>/` | tier2.rs:155-268 | yes, except below |
| zip extraction (`unpack_zip`) | tier2.rs:48-110 uses `std::fs` directly; reached via `Fs::unpack_zip` (mod.rs:600-603) | the entry point is; FakeFs delegates to it |
| download body written to `dest` | manifest.rs:419-439 `std::fs::File::create` inside `HttpNet::download` | no (Net owns it) |
| leftover staging cleanup | `tier2::cleanup_staging` tier2.rs:273, called from startup mod.rs:229 with `RealFs` | yes |
| prune old managed versions | `tier2::prune` tier2.rs:300, upgrade.rs:238 | yes |
| `<keitora_home>/tmp/herdr-install.sh` (unix) written by curl, removed | tier1.rs:34-36, 260-268 (`std::fs::remove_file` at 267, bypasses `Fs`) | no (minor) |
| vendor script writes `~/.local/bin/herdr` (macOS) or `<home>/.herdr/packages/standalone/...` (Windows) | external process, tier1 | n/a |
| pin write to the user registry (`keitora.toml` `[pty] herdr_bin`) | `UserHerdrConfig::set_pinned` mod.rs:175-178; called from `swap` upgrade.rs:303, `restore` 342, `set_herdr_bin` service.rs:1056 | behind `HerdrConfig` |

### Every default / live path resolution

| Resolution | Where | Notes |
|---|---|---|
| `crate::paths::keitora_home()` (= `keitora_tasks::keitora_home`: `$KEITORA_HOME` else `%USERPROFILE%\.keitora` / `$HOME/.keitora`) | mod.rs:205, 229 | startup only; core code takes `ctx.keitora_home` |
| `dirs::home_dir()` | mod.rs:206 | startup only; `ctx.home` |
| `std::env::vars_os()` (full env snapshot) | mod.rs:207 | startup only; `ctx.env` |
| `std::env::vars_os()` (names) | mod.rs:374 | inside `binary_version`; fix in the move |
| `keitora_tasks::UserConfig::load()` (live registry) | mod.rs:170, 182 | `UserHerdrConfig` |
| `keitora_tasks::user_config_path()` | mod.rs:176 | `UserHerdrConfig` |
| `discover_exe` -> `KEITORA_HERDR_BIN`, `PATH`, well-known dirs, live standalone release dir, login shell (deferred) | mod.rs:181-195 -> backend/herdr/env.rs:474-498 | `UserHerdrConfig::current_exe` |
| `MachineProber` (loads `UserConfig`, searches PATH) | mod.rs:211 | `ctx.prober` |
| `Platform::current()` (`std::env::consts`) | manifest.rs:35-37; mod.rs:222 | compile-time consts, fine |
| `cfg!(debug_assertions)` | mod.rs:209 | `ctx.release_build` |

Paths derived inside core-bound code are all from injected roots: `managed_root(keitora_home)`
tier2.rs:21, `script_file(keitora_home)` tier1.rs:34, `installed_path(platform, home)`
tier1.rs:169, `classify_layout(path, keitora_home, home, ..)` preflight.rs:47,
`script_target` service.rs:473-486, `record_path` service.rs:432. `HerdrEnv::resolve` and
`config_path` are NOT used anywhere in deps.

So the GPUI side must supply: `keitora_home`, `home`, `env` snapshot, `release_build`,
`app_version`, a `HerdrConfig` over its own registry path (pin read/write via
`UserConfig::load_from(&home.registry)` + `set_herdr_bin_at(&home.registry, ..)`, and a
discovery that does not read the live release dir), a probe, and the startup
`cleanup_staging(&RealFs, &keitora_home)` call. gpui/backend-real/clippy.toml already bans
`keitora_home`, `user_config_path`, `UserConfig::load`, `dirs::home_dir`, which lines up
with keeping those in the adapters.

---

## 4. herdr server contact

Server contact happens only through the backend (`PtyBackend`); deps never opens a herdr
client or socket itself and never calls `shutdown` (documented at upgrade.rs:1-9, 290-295).

| Function | Reaches a live server? | How |
|---|---|---|
| `Inner::read_view` service.rs:379-384 (`snapshot`, `publish` -> `recheck`, every event) | No server call: `recovery_snapshot` is an in-memory copy; `running_count` is engine state | |
| `Inner::server_running` service.rs:519-521 | **Possibly**: `HerdrBackend::status_payload_snapshot` (backend/herdr/mod.rs:3119-3137) answers from the status-loop cache when fresh, otherwise makes one live probe | called by `start_install` 955, `set_herdr_bin` 1055, `defer_restart` 601, `retry_restart` 651 |
| `Inner::restart_backend` service.rs:559-575 | **Yes**: `backend.restart()` (re-discovers the exe, may make one status call; restarts server in background, backend/mod.rs:713-724) then `refresh_integration()` (agent hook install against the server) | called by `upgrade::swap` 312, `upgrade::restore` 346, `set_herdr_bin` (only when no server running) 1060, `restart_to_finish` 1075 |
| `Inner::defer_restart` / `retry_restart` service.rs:579-686 | **Yes**, on the `deps-restart` thread, after recovery settles | |
| `Inner::wait_restartable` service.rs:542-553 | Polls `recovery_snapshot().phase` (in-memory), up to `Timing.settle` (30 s) | |
| `DepsService::start_install` service.rs:943-1018 | **Yes**, on the `deps-install` thread via `swap` | also network + processes |
| `DepsService::set_herdr_bin` 1039-1061 | **Yes** when no server is running (restart), plus possible probe | |
| `DepsService::restart_to_finish` 1066-1075 | **Yes** | |
| `DepsService::recheck`, `doctor`, `snapshot`, `details_report`, `snooze_prompt` | No server call (doctor/recheck spawn `--version`) | |
| `FloorSlot` observer -> `Inner::on_floor` 423-429 | Called *from* the status loop (`status_loop.rs:569` `floor.observe(s)`); no call back into the backend (contract floor.rs:113-115) | |

`refresh_integration` and `restart` are the only server-mutating calls; both go through the
`DepsHost` seam proposed below, so a GPUI host can route them to its own server manager.

---

## 5. The version gate

### Today

- `HERDR_FLOOR = 0.9.5` (floor.rs:12), `HERDR_PROTOCOL = 22` (floor.rs:14).
- `judge_version(version, protocol)` floor.rs:63-80: protocol present and != 22 ->
  `ProtocolMismatch{found, want, newer: found > want}`; else version parsed by
  `parse_version` (floor.rs:47-53, first semver token, tolerates `v`/`herdr ` prefix);
  unparseable -> `Unknown`; `< FLOOR` -> `TooOld{found}`; else `Ok`.
- `FloorSlot` (floor.rs:86-180): written by the backend status loop
  (`observe(&ServerStatus)`, `reset()`), read by the service; one observer
  (`on_change`); `blocks_panes()` (floor.rs:163-179) refuses pane binding on protocol
  mismatch (used backend/herdr/mod.rs:2398).
- `RestartToFinish` is computed, never stored: `effective_floor` service.rs:304-331.

Every place the floor/protocol is a hard-coded decision (the full gate surface):

| Decision | Where |
|---|---|
| judge running server | floor.rs:63-80 (`judge`, `judge_version`) |
| select an installable release (protocol == 22, stable, >= floor, never downgrade) | manifest.rs:258-266 (`select_release`), 273-279 (`select_for`) |
| accept a freshly installed binary | tier1.rs:314-318, tier2.rs:142-146 |
| accept a browsed binary | manual.rs:95 (+ message manual.rs:74) |
| "binary acceptable, restart to finish" | service.rs:323 |
| doctor row status + `floor` display | doctor.rs:63, 84-86 |
| details report `floor:` line | manual.rs:137 |
| fake herdr reports floor/protocol | backend/herdr/fake.rs:435-436 (src-tauri tests) |

### Making it pluggable (design only)

The pinch points are "judge a server", "accept a binary", "pick a release", "describe the
requirement". Note `binary_version` already returns the raw `--version` text alongside the
semver (mod.rs:366-385), which an exact-build gate would need; most callers drop it with
`.map(|(v, _)| v)`.

Option A, trait (most flexible):

```rust
pub trait HerdrGate: Send + Sync {
    /// The running server, from `status server --json`.
    fn judge_server(&self, version: Option<&str>, protocol: Option<u64>) -> FloorState;
    /// A binary on disk, from its `--version` (parsed + raw).
    fn accepts_binary(&self, version: &semver::Version, raw: &str) -> bool;
    /// The release to install from a manifest, or None (also: none offered at all).
    fn select_release(&self, m: &Manifest, installed: Option<&semver::Version>, newer_protocol: bool) -> Option<Release>;
    /// Human text for the requirement ("0.9.5" today), for doctor/details/messages.
    fn requirement(&self) -> String;
}
pub struct VersionFloor { pub min: semver::Version, pub protocol: u64 } // today's behaviour
```

Option B, enum (simpler, `Copy`/`Clone`, easy to serialize into diagnostics):

```rust
pub enum HerdrGate {
    Floor { min: semver::Version, protocol: u64 },   // default: 0.9.5 / 22
    // later: ExactBuild { build_id: String, protocol: u64 }  -- not implemented now
}
impl Default for HerdrGate { fn default() -> Self { HerdrGate::Floor { min: HERDR_FLOOR, protocol: HERDR_PROTOCOL } } }
```

Recommendation: Option B with `impl HerdrGate { fn judge_server, fn accepts_binary,
fn select_release, fn requirement }`, owned by `FloorSlot` (`FloorSlot::with_gate(gate)`;
`FloorSlot::new()`/`Default` keep the 0.9.5/22 floor so the backend constructors at
backend/herdr/mod.rs:2096, status_loop.rs:933 are unchanged) and read by the service via
`self.floor.gate()`. tier1/tier2/manual take `&HerdrGate` in their `Request` / args instead
of importing `HERDR_FLOOR`. Keep `HERDR_FLOOR` / `HERDR_PROTOCOL` as the default's
constants (the floor test floor.rs:193-196 and fake.rs:435-436 keep compiling).

Things a later exact-build gate will additionally need (note, don't build now):
`FloorState` has no "wrong build" variant (`TooOld{found}` is semver-specific and is a UI
contract, src/lib/ipc.ts); `effective_floor` compares `binary >= FLOOR`; a bundled fork
probably means "installs not offered", i.e. `select_release` returns `None` and the
manual route text (manual.rs) would be wrong. tier1 already scrubs
`HERDR_EXPECTED_BUILD_ID` from the vendor script env (tier1.rs:30), so the vendor tooling
has a build-id notion.

---

## 6. Public API used by src-tauri outside `deps`

| Item | Users |
|---|---|
| `deps::startup(AppHandle)` | host.rs:2385 |
| `deps::commands::{deps_status, deps_recheck, deps_doctor, deps_install, deps_snooze_upgrade, deps_set_herdr_bin, deps_details, deps_restart_to_finish}` | host.rs:2536-2544 (`generate_handler!`) |
| `State<DepsService>` | only commands.rs (managed at mod.rs:224) |
| `deps::floor::FloorSlot` | backend/mod.rs:747 (`PtyBackend::floor_slot`), backend/fake.rs:125, 240, 520, backend/herdr/mod.rs:80, 321, 2096, 2330, 3153, status_loop.rs:22, 327, 569, 883, 933, 953, 971 |
| `deps::floor::FloorState` | backend/herdr/mod.rs tests 5808, 5860, 5898, 5931 |
| `deps::floor::{HERDR_FLOOR, HERDR_PROTOCOL}` | backend/herdr/fake.rs:435-436 |
| `deps::floor` (module, `judge`) | status_loop.rs:702 (tests) |
| `deps::floor::parse_version` | health/mod.rs:865 |
| `deps::binary_version` + `deps::RealProc` | health/driver.rs:432 |
| `deps::fakes`, `deps::manifest::fake` | only inside deps tests |

Re-export plan that keeps every path above compiling: make `src-tauri/src/deps/mod.rs`
a thin module:

```rust
pub use keitora_core::deps::*;                 // Stage, FailureKind, Proc, RealProc, binary_version, ...
pub use keitora_core::deps::{floor, manifest, manual, preflight, tier1, tier2, doctor, service};
pub mod commands;                              // Tauri commands, unchanged
// startup(), UserHerdrConfig, the DepsHost adapter over SharedBackend + SharedEngine
```

`crate::deps::floor::FloorSlot` etc. then resolve through the re-exported module. The
`PtyBackend::floor_slot` signature stays `Option<Arc<FloorSlot>>` with the core type.

---

## 7. Test inventory

| File | `#[test]` count | Needs | Live-path risk |
|---|---|---|---|
| floor.rs:182-414 | 11 | nothing (pure; observer counting with atomics); `judge_reads_server_status` builds `ServerStatus` | none |
| manifest.rs:443-830 | 21 (+ `fake` module 444-510, `FIXTURE` 511-512 = `include_str!("fixtures/latest.json")`) | `FakeNet`; fixture file must move with it | none (FakeNet refuses non-allowlisted hosts) |
| preflight.rs:197-452 | 6 | pure; placeholder paths `C:\Users\x`, `/Users/me`, `/tmp/dev-home` | none |
| manual.rs:148-278 | 6 | `tempfile` file, `FakeProc` (`crate::deps::fakes`, manual.rs:151) | none |
| mod.rs:607-932 | 8 (+ `fakes` 608-720) | `FakeProc`, `FakeFs` (RealFs on temp dirs), `tempfile` for `real_fs_sha256`; `utf8_env` builds non-UTF-8 OsStrings | none |
| tier1.rs:377-863 | 19 | `FakeProc`, temp home; `keitora_tasks::herdr_releases_dir_with_home(tmp)` | none (explicit home) |
| tier2.rs:340-913 | 22 | `FakeNet`, `FakeProc`, `FakeFs`/`RealFs` on temp dirs, `zip` writer, `sha2`; one `#[ignore]` loopback end-to-end (tier2.rs:828-913, binds 127.0.0.1, uses real `HttpNet` -> `http_client`) | none by default; the ignored test needs `HttpNet::with_policy` (manifest.rs:379-384, `#[cfg(test)]`) |
| service_tests.rs (1,686 lines) | 35 | `Rig` (service_tests.rs:355-475): tempdir `home` + `keitora` roots, `MemConfig`, `RecSink`, `ScriptProc`, `FakeNet`, `FakeFs`, `FakeProber`; **src-tauri-only fakes**: `crate::backend::fake::FakeBackend` (`set_recovery`, `set_floor_slot`, call log `Call`), `crate::engine::SessionEngine::new_for_test` + `engine::tests::FakeEvidence` (368-375); one test over the real `HerdrBackend::booted_over_fake` + `FakeHerdr` (1241-1345) | none: header (1-4) promises no process, network, real home or config; `DepsContext.env` is empty |
| service.rs, upgrade.rs, doctor.rs, commands.rs | 0 (covered by service_tests) | | |

No test sets env vars. No test calls `keitora_home()`, `dirs::*`, `UserConfig::load` or
`RealProc`. Core's dev-deps enable keitora-tasks `live-path-guard`, so any accidental live
resolution in a moved test panics instead of touching the user's files.

Test-only items that must become reachable across the crate boundary if src-tauri tests
keep using them: `deps::fakes::{FakeProc, FakeFs, ok}` (`pub(crate)`, mod.rs:608),
`manifest::fake::{FakeNet, Reply}` (`pub(crate)`, 444), `manifest::FIXTURE` (512),
`DepsService::set_timing` + `Timing` (`#[cfg(test)] pub(super)`, service.rs:39-49, 1083).
`#[cfg(test)]` items in core are invisible to src-tauri's tests; expose them behind a core
cargo feature (e.g. `test-support`) enabled from src-tauri's dev-deps, or keep the tests
that need them in core.

---

## 8. Recommended move plan

### 8a. Moves to `crates/keitora-core/src/deps/` as-is (path fixes only)

- `floor.rs` (+ tests), after `ServerStatus` moves to `keitora_core::server` (re-export
  from `backend/herdr/cli.rs`).
- `manifest.rs` (+ `fake`, tests, `fixtures/latest.json`). `HttpNet`: move with an injected
  client (`HttpNet::new(&'static reqwest::blocking::Client)`), behind a core feature if
  reqwest in core is unwanted; src-tauri passes `updater::source::http_client()?`.
  Alternative: keep `HttpNet` in src-tauri and let GPUI build its own `Net` (duplicates
  the allowlist/redirect logic; not recommended).
- `preflight.rs`, `manual.rs`, `tier1.rs`, `tier2.rs`, `upgrade.rs` (+ tests).
- `mod.rs` minus Tauri: `Stage`, `FailureKind`, `NextStep`, `after_failure`,
  `InstallFailure`, `Installed`, `Proc`/`ProcSpec`/`ProcOutput`/`ProcError`, `RealProc`
  (with a local `no_window`), `Fs`/`RealFs`/`UnpackError`, `binary_version`, `utf8_env`,
  `herdr_env_removals` (+ `herdr_var_names` moved from backend/herdr/env.rs:236),
  `fakes`, tests.
- `doctor.rs`, `service.rs` with the seams below; `service_tests.rs` ported to a fake
  `DepsHost`.

### 8b. Seams to add (in core)

```rust
/// What the dependency service needs from the herdr server owner.
pub trait DepsHost: Send + Sync {
    /// The backend reports herdr as not found (recovery reason_code == herdr_not_found).
    fn herdr_missing(&self) -> bool;
    /// Recovery's phase; a restart only takes effect in Healthy/Down/AwaitHeadroom/Paused.
    fn recovery_phase(&self) -> keitora_core::recovery::machine::Phase;
    /// The server answers now (may probe it once when the cached status is stale).
    fn server_running(&self) -> bool;
    /// Restart onto the pinned binary; never `shutdown`. Off the UI thread.
    fn restart(&self) -> Result<(), String>;
    /// Re-install the agent integration against the current server.
    fn refresh_integration(&self);
    /// Live sessions an upgrade would restart.
    fn live_sessions(&self) -> usize;
}
```

src-tauri adapter: `struct TauriDepsHost { backend: SharedBackend, engine: SharedEngine }`
mapping 1:1 to service.rs:381-382, 520, 545/613, 567/667, 568/672. Two separate
`recovery_snapshot()` reads become `herdr_missing()` + `recovery_phase()`; they were
already separate calls, so no atomicity is lost.

Sink: `DepsService::new(.., sink: Arc<dyn EmitSink>, ..)`; delete `DepsSink`
(service.rs:141-144) and deps' `AppSink` (mod.rs:152-163).

Probe: move `Prober` trait (agent_updates/probe.rs:23-40, depends only on keitora-tasks)
to core and `pub use` it back from `agent_updates::probe`, plus give the doctor the
install hint through a probe method or by moving the two AGY hint constants to core.
Narrower alternative: `trait CliProbe { fn exe(&self, CliKind) -> Option<String>;
fn version(&self, CliKind, &str) -> Option<String>; fn install_hint(&self, CliKind) ->
Option<String>; }` with an adapter over `MachineProber` (but then the per-doctor
`config()` load becomes per-row; keep a `config()` method to preserve "load once").

Gate: `HerdrGate` (section 5) owned by `FloorSlot`; default = today's floor.

Constructor: consider a `DepsParts { host, floor, net, proc_, fs, sink, platform, ctx }`
struct instead of the 9-arg `new` (service.rs:868-878, already `too_many_arguments`).

`binary_version`: take the env names from the caller (`ctx.env`) instead of
`std::env::vars_os()` (mod.rs:374); `health/driver.rs:432` passes the process env.

Startup split: core gets `DepsService::startup_check(&self, fs: &dyn Fs)` or a free fn
that runs `cleanup_staging(fs, &ctx.keitora_home)` then `recheck()` on a named thread
(mod.rs:226-237), so both hosts share it.

### 8c. Stays in src-tauri

- `commands.rs` (Tauri commands over `State<DepsService>`), unchanged.
- `startup(AppHandle)`: builds `DepsContext` from `keitora_tasks::keitora_home()`,
  `dirs::home_dir()`, `utf8_env(std::env::vars_os())`, `!cfg!(debug_assertions)`,
  `app.package_info().version`, `MachineProber`; `TauriDepsHost`; `AppSink` from
  backend/emit.rs; `HttpNet` over `updater::source::http_client`; `app.manage`.
- `UserHerdrConfig` (live registry + `discover_exe`).
- `NOT_FOUND_CODE` comparison inside the host adapter.
- The `HerdrBackend`-backed integration test (service_tests.rs:1241-1345) and any test
  that needs `FakeBackend`/`SessionEngine` (or rewrite them over a fake `DepsHost`; only
  1241 truly needs the real backend).

### 8d. Suggested order (each step compiles and keeps `cargo test --workspace` green)

1. Move `ServerStatus` + `herdr_var_names` to core, re-export. Move `floor.rs` to core;
   src-tauri `deps::floor` = `pub use keitora_core::deps::floor`.
2. Move pure modules: `preflight`, `manifest` (Net trait, parse/select, fake, fixture),
   `manual`, plus mod.rs vocabulary/Proc/Fs/fakes. Add deps (`semver`, `sha2`, `zip`,
   `rand`) to core.
3. Move `tier1`, `tier2`, `upgrade`; `HttpNet` with injected client.
4. Introduce `DepsHost` + `EmitSink` sink + probe seam while still in src-tauri; port
   `service_tests` Rig to a fake host; then move `service.rs`, `doctor.rs`, tests to core.
5. Add `HerdrGate` (default floor), thread it through the eight decision points; no
   behaviour change.
6. GPUI host: its own `DepsHost`, `HerdrConfig` over the sandbox registry, explicit
   homes.

### 8e. Risks

- **Event payload drift.** Moving from typed `emit(STATUS_EVENT, &DepsSnapshot)` to
  `serde_json::Value` must not change JSON; `snapshot_and_event_json_shapes`
  (service_tests.rs:1562) guards status; add a progress-event shape assertion if missing.
- **Emit ordering.** Keep the `emit` mutex + "lock before dropping state" pattern
  (service.rs:362-376); `EmitSink` impls must not call back into `DepsService` (GPUI's
  re-pull on event must happen on its worker, not inline in `emit`).
- **`server_running` can probe herdr** (backend/herdr/mod.rs:3119-3137); documenting it on
  the trait matters for the GPUI host, which must not do a blocking server call on the UI
  thread. Same for `restart` (exe search + one status call).
- **Live paths in tests.** Everything core-bound is injected except mod.rs:374 (env
  names, read-only). The `live-path-guard` dev-feature in core is a safety net. The GPUI
  `HerdrConfig` must not use `discover_exe`'s live release dir or `UserConfig::load`
  (clippy.toml in gpui/backend-real bans the latter).
- **Pin writes the user registry.** `set_pinned` through a host that points at the live
  `keitora.toml` would clobber it (cf. the earlier registry clobber incident). GPUI must
  pass a registry path explicitly; never default.
- **reqwest/rustls in core** enlarge every core consumer; feature-gate `HttpNet`.
  `http_client` installs the ring crypto provider (updater/source.rs:53-55, 80-95);
  whoever builds the client must still do that.
- **Test-support visibility.** `pub(crate)`/`#[cfg(test)]` fakes and `set_timing` vanish
  for src-tauri tests once in core; plan a `test-support` feature or keep those tests in
  core.
- **Two `AppSink` types** today (deps/mod.rs:152 vs backend/emit.rs:9); removing deps'
  one avoids a name clash after re-exports.
- **Placeholder hygiene.** Moved test fixtures already use placeholder paths
  (`C:\Users\x`, `/Users/me`, `proj`, `alpha`/`bravo`/`charlie`); keep it that way.
