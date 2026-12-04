# 0116 — dependency setup and agent CLI update tracking on the real backend

**Task:** #116, P4 slice "deps and agent updates (settings)". **Branch:**
`llm/andrew/keitora/0116-gpui-deps-backend` from `gpui-poc@4f428843`.
**Research:** `research/deps.md`, `research/agent-updates.md`, `research/consumers.md`
(cited below as *deps §n*, *au §n*, *cons §n*).

## Goal

The settings drawer's **deps** and **providers** sections, and the **DepsUpgrade** and
**AgentUpdate** dialogs, work on `--backend real` against the sandbox. They show:

- the pinned herdr and its version gate;
- the doctor rows;
- the copy-details report;
- each provider CLI: installed, installed version, latest version, skip.

To get there, the dependency service (`src-tauri/src/deps/`) and agent CLI update
*tracking* (`src-tauri/src/agent_updates/`) move into `keitora-core` behind `EmitSink`, using
#101's pattern (P4, ADR 0001). src-tauri re-exports them and behaves identically (P2). The
contract suite covers every new call on both adapters (P5).

## Published call shapes (first commit; #95 codes against these)

The settings drawer (#95) is being built in parallel and uses `not_yet` for anything missing.
The first commit of this branch is these shapes, with:

- the model types;
- mock implementations;
- RealBackend `not_yet`;

so the orchestrator can land it ahead of the rest. Names mirror the Tauri commands
(cons §5).

```rust
// ── existing, made real by this slice ──
fn deps_status(&self) -> BackendFuture<DepsStatus>;
fn available_providers(&self) -> BackendFuture<ByCli<bool>>;          // Tauri `cli_availability`
fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus>;        // Unavailable on real (no server)
fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot>;
fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot>;
fn agent_update_skip(&self, cli: CliKind, version: &str) -> BackendFuture<AgentUpdatesSnapshot>;
fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;

// ── new, real in this slice ──
/// `deps_recheck`: re-read the pinned herdr and its version; also emits `Event::DepsStatus`.
fn deps_recheck(&self) -> BackendFuture<DepsStatus>;
/// `deps_doctor`: herdr, git and one row per provider CLI.
fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>>;
/// `deps_details`: the plain-text "Copy details" report.
fn deps_details(&self) -> BackendFuture<String>;
/// `deps_install`: start (or attach to) an install/upgrade; resolves once started. Progress
/// arrives as `Event::DepsProgress`, the end as `Event::DepsStatus`.
fn deps_install(&self, tier: Option<DepsTier>, confirm_overwrite: bool) -> BackendFuture<()>;
/// `deps_snooze_upgrade`: "Later" on a soft upgrade prompt (in memory).
fn deps_snooze_upgrade(&self) -> BackendFuture<()>;
/// `deps_set_herdr_bin`: pin the herdr at `path` (validated first) or clear the pin (`None`).
fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus>;
/// `set_agent_update_check_hours`: persist the check interval (0 = off, else 1..=168).
fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()>;

// ── new, shapes only (mock-backed; real `not_yet` until the pane flows slice) ──
fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan>;
fn agent_update_close(&self) -> BackendFuture<()>;
fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;
fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>>;

// ── events ──
Event::DepsStatus(DepsStatus)            // deps://status: the whole snapshot, replaces
Event::DepsProgress(DepsProgressEvent)   // deps://progress
Event::AgentUpdateStop(AgentSessionsEvent)     // agent-updates://stop     (shape only)
Event::AgentUpdateRestart(AgentSessionsEvent)  // agent-updates://restart
```

What changes from #95's draft D4 (cons §5, coordination notes):

- `deps_details` is added, because #95's own dialog has "Copy details".
- `agent_update_stop` returns `Vec<UpdateSession>`, as Tauri does, not `()`.
- There is no `browse_for_herdr`: the file picker belongs to the app, which then calls
  `deps_set_herdr_bin`.
- These settings calls stay with #95: `get_settings`, `save_*`, `set_skip_permissions`,
  `commit_settings_to_project`, `daemon_shutdown` and `reveal_daemon_log`.

**Model additions (`gpui/model`).** All are serde, and each gets a JSON round-trip test
against a literal copied from the Tauri serializer.

- `DepsStatus` gains `pinned_bin`, `prompt`, `live_sessions`, `route`, `overwrite_target`
  and `manual`, all `#[serde(default)]`.
- New types:
  - `DepsTier`;
  - `DepsProgressEvent`;
  - `DoctorRow`, `DoctorStatus`, `DoctorAction`;
  - `UpgradePrompt`, `PromptKind`;
  - `UpgradeRoute`;
  - `ManualRoute`, `ManualCommand`, `ManualReason`;
  - `RunPlan`;
  - `AgentSessionsEvent`.

## Scope

### In

1. **keitora-core `agent_updates`** (au §8). It moves before deps, because the deps doctor
   uses `Prober`.
   - What moves:
     - all of `model.rs`;
     - the `AgentUpdates` state with its tracking and pane-free run bookkeeping
       (`begin_run`/`watch`/`finish_run`/`close`/`stop`/`restart`);
     - the `Prober` trait, the URL constants, `latest_with`, the manifest helpers.
   - Also moving: the version probes out of `codex_env` (`VersionCache`,
     `cached_version_with`, `probe_cli_version`, `codex_version`, `CODEX_VERSION_CACHE`,
     …). It must stay **one** process-wide static each, so src-tauri re-exports them
     (au risk 1).
   - `MachineProber` becomes host-neutral:
     - `ProberConfig::{Process, Registry(PathBuf)}`;
     - an injected `Fetch`;
     - an explicit `home`;
     - injected discovery for tests.
   - New explicit-path APIs: `skip_at(registry, ..)`, `set_check_hours_at(registry, ..)`,
     `run_schedule(..)`.
   - `start_run`, `pane_shell_family`, `spawn_watcher` and `live_sessions` stay in
     src-tauri (option A, au §8). This widens a few `AgentUpdates` methods to `pub` instead
     of inventing the pane trait now; the pane flows slice (#104) chooses that seam.
2. **keitora-core `deps`** (deps §8). It moves in the order deps §8d gives:
   1. `ServerStatus`, `herdr_var_names`, `floor`;
   2. the pure modules: `preflight`, `manifest` (the `Net` trait), `manual`, the
      vocabulary, `Proc`/`Fs` and the fakes;
   3. `tier1`, `tier2`, `upgrade`;
   4. `doctor`, `service` with:
      - **`DepsHost`** (deps §8b), which carries what deps needs from whoever owns the
        herdr server;
      - `sink: Arc<dyn EmitSink>`. deps' own `DepsSink` and `AppSink` are deleted (#101
        note);
      - a `DepsParts` constructor in place of the 9-argument `new`.
   - `binary_version` takes its environment-variable names from the caller.
3. **Pluggable version gate.** `HerdrGate`, owned by `FloorSlot`, is threaded through the
   eight decision points (deps §5). Its default is today's floor (0.9.5 / protocol 22).
   #126's exact build-id gate for the bundled keitora-herdr plugs in later. This slice
   adds only the seam and the floor variant.
4. **The shared HTTP client.** `keitora_core::http`, behind a core cargo feature `http`, is
   the one `reqwest::blocking` client with the rustls ring provider. It moves from
   `src-tauri/src/updater/source.rs`, which re-exports it. The deps `HttpNet` moves with it
   and uses it, and so does the npm/manifest `Fetch`. Both hosts then fetch the same way,
   and the GPUI updater slice can reuse it.
5. **Provider availability.** The pure rule `cli_availability_with` moves to core (a
   configured path resolves, or discovery finds it; Claude is always available).
   src-tauri's `cli_availability` calls it, and so does the GPUI `available_providers`.
6. **RealBackend wiring.**
   - The worker owns the `AgentUpdates` and the `DepsService`, built from the `Home`:
     - `ProberConfig::Registry(home.registry)`;
     - `HerdrConfig` over the same explicit registry;
     - `DepsContext` with `keitora_home` = the home's own dir (the sandbox's on a sandbox);
     - `EmitSink` → `Event::{DepsStatus, DepsProgress, AgentUpdatesStatus, AgentUpdateRun}`.
   - **GpuiDepsHost** stands for the herdr server's owner. No herdr server runs on this
     backend yet (#103 brings one), so:
     - `server_running` is `false`;
     - `restart` errors with "no herdr server runs here yet";
     - `live_sessions` is 0;
     - `recovery_phase` is `Down`.
   - The agent update check schedule runs on its own thread, with `settled = || true`.
7. **Contract suite.**
   - Reads on both adapters: `deps_status`, `deps_doctor`, `deps_details`,
     `available_providers`, `agent_updates_status`, `agent_updates_check`.
   - Writes: `agent_update_skip`, `set_agent_update_check_hours` and `deps_set_herdr_bin`
     land in the subject's own registry; `deps_snooze_upgrade` clears the soft prompt.
   - Install: with an injected fake installer, a fresh install emits progress then status.
   - Refusals: `deps_restart_to_finish` and an upgrade that needs a restart answer
     `Unavailable` on real.

### Out

- The pane-driving agent update flows (`agent_update_run`/`close`/`live_sessions`/`stop`
  for real). That is #104; this slice ships only their shapes and the mock.
- #126's bundled keitora-herdr and its build-id gate.
- The settings drawer UI (#95).
- `get_settings` and the other settings writes.
- Any real herdr server.

## Decisions (proposed)

- **D1 — Slice boundary.** Tracking and settings are real; the pane flows are shapes
  only. The pane flows type into a herdr pane, which needs a real server (#103/#104).
  (P4, ADR 0001)
- **D2 — No real installs, here or anywhere on this machine.**
  - The RealBackend's install path needs an injected installer (`DepsParts`: `Net`, `Proc`,
    `Fs`). Production `RealBackend::new` gets none, so `deps_install` answers `Unavailable`
    ("installing herdr is the bundled app's job").
  - Tests, the contract suite and the sandbox inject a fake manifest, fake `Net` and fake
    binaries in a temp dir.
  - Why: the brief's hard rule. In addition, under #126 the GPUI app's herdr is bundled,
    so an in-app download install of stock herdr may not survive into the GPUI app at
    all; building it for real now would be speculative.
- **D3 — Writes go only to the subject's own registry.**
  - Skip, check-hours and pin write through an explicit `registry` path (`modify_at`).
  - On a live (non-sandbox) home they are refused with `Unavailable`, the same rule as
    #114's task writes: the user's own config is never changed without sign-off (P6,
    #122).
  - The prober reads back from that same registry, so a skip takes effect (au risk 2).
- **D4 — Probes are allowed; the network is allowed in production only.**
  - Doctor and version probes read the PATH and run `--version` (brief).
  - Latest-version lookups GET npm and the agy manifest (read-only, no user data).
  - Every test injects a fake `Prober`/`Fetch`/`Net`, and backend-real tests never use
    `MachineProber` with the network.
- **D5 — `HerdrGate` is an enum, not a trait object.** Today there is one variant,
  `Floor { version, protocol }`; #126 adds `ExactBuild { .. }`. An enum keeps
  `DepsSnapshot` serialisable and the decision points exhaustive, so a new variant can't
  be silently ignored.
- **D6 — Option A for `start_run`.** A few `AgentUpdates` internals become `pub`; the pane
  trait is #104's design choice, and choosing it here would be scope creep.
- **D7 — Clippy bans in `gpui/backend-real/clippy.toml`.** Ban `ProberConfig::Process`
  (constructor or `MachineProber::process`), `UserHerdrConfig` and `dirs::home_dir`
  outside `Home::live`. The two default-path resolvers already banned there stay banned.

## Risks

- **Event JSON drift.** Moving from typed `emit` to `serde_json::Value` must not change the
  JSON. The `snapshot_and_event_json_shapes` test guards it; a progress-event shape test is
  added (deps §8e).
- **Shared caches.** There must be exactly one static each; core owns them and src-tauri
  re-exports.
- **A probe that blocks.** `server_running` can probe herdr in Tauri. The GPUI host never
  blocks on a server, and every call runs on the worker.
- **Test fakes across the crate boundary.** A `test-support` feature on core exposes
  `fakes`/`FakeProber` to src-tauri's remaining tests.
- **Size.** About 12k lines move. Each stage is one green commit; renames are kept
  `git mv` clean, so history follows.

## Complexity

Large: two module moves, three seams, the RealBackend wiring and the contract.


## Refine cycle 1: binding revisions

These come from `research/refine-1.md` (23 findings: 2 blockers, 13 majors, 8 minors).
They supersede everything above where the two conflict. Numbers are the review's.

**The shapes landed first.** The call shapes went out on their own branch and are on trunk
(`21bee998`), so #95 builds against them. They include the model's `UpgradePromptKind`
(R17).

### Safety (the blockers)

- **R1. Installing is a separate, optional part.**
  - `DepsParts { probe_proc, installer: Option<Installer { net, proc_, fs }>, .. }`.
  - `DepsService::start_install` refuses with a typed `InstallRefused` when `installer` is
    `None`. It checks this before any state change or thread spawn.
  - RealBackend maps `InstallRefused` to `Unavailable`.
  - `RealBackend::new` always passes `None`, on the sandbox too: the `gpui-sandbox` binary
    is production. Only a `test-support` constructor injects a fake installer (core fakes:
    fake `Net`, `Proc`, `Fs`).
  - A backend-real test checks that `RealBackend::new` answers `deps_install` with
    `Unavailable` and runs no process.
- **R2. The deps service exists only on a sandbox home.**
  - `Home` gains `deps: Option<DepsHome { keitora_home, user_home }>`. `Home::sandbox`
    fills it with the sandbox's own dirs; `Home::live` and `Home::unsandboxed` leave it
    `None`.
  - With `None`, every deps call answers `Unavailable` ("before sign-off the dependency
    setup runs on a sandbox only", P6).
  - The GPUI side never calls `cleanup_staging`, `prune` or `record_installed` outside the
    installer, and there is no startup cleanup on GPUI.
  - A test runs every deps call on `Home::unsandboxed(tmp)`: each answers `Unavailable`, and
    the temp dir stays empty.
  - Agent update reads (status and check) work on any home. Their writes (skip and check
    hours) are sandbox-only, as D3 says.

### Behaviour on GPUI with no herdr server

- **R3, R4. `GpuiDepsHost`.** All six `DepsHost` methods:
  - `herdr_missing` = `config.current_exe().is_none()`;
  - `recovery_phase` = `Down`;
  - `server_running` = `false`;
  - `restart` = `Ok(())`: the pin is the source of truth, and #103's server reads it when it
    starts;
  - `refresh_integration` = a no-op;
  - `live_sessions` = 0.

  RealBackend refuses `deps_restart_to_finish` with `Unavailable` before it reaches the
  service. A pin answers `Ok`. A fake install ends `Done { restart_pending: false }`.
- **R5. Discovering herdr on the sandbox is hermetic.** `GpuiHerdrConfig::current_exe` is
  the pin when it is a file, else `<sandbox>/bin/herdr[.exe]`. It never reads `PATH`, the
  environment or a live release dir. A core test covers a temp layout.
- **R14. Discovering agent CLIs on the sandbox is hermetic too.**
  - `MachineProber` takes an injected `discover: Fn(CliKind) -> Option<String>`. On the
    sandbox it searches `<sandbox>/bin` only, with `home` = the sandbox user home.
  - Live discovery (`discover_cli_cached`, the real home) belongs to `Home::live`, and the
    process prober is used only there and in Tauri.

### Threads and events

- **R6. A dedicated thread for the settings calls.** Deps and agent update calls run on
  their own `settings` worker thread, the same `Worker` type with a separate instance, and
  never on the rail's worker. A slow `--version` (5 s) or fetch (10 s) can't stall the poll
  or the registry reads.
- **R7. The sink only decodes.** The deps and agent update arms of the `EmitSink` only
  decode the payload into the model type and push it to subscribers. They never load or
  call back into a service, and they are safe from any thread. The map is:
  - `deps://status` → `DepsStatus`;
  - `deps://progress` → `DepsProgress`;
  - `agent-updates://status` → `AgentUpdatesStatus`;
  - `agent-updates://run` → `AgentUpdateRun`;
  - `agent-updates://stop` → `AgentUpdateStop`;
  - `agent-updates://restart` → `AgentUpdateRestart`.
- **R15. The schedule stops.**
  `run_schedule(updates: Weak<AgentUpdates>, settled, sleep, stop: Receiver<()>)` returns
  when `stop` disconnects or the `Weak` dies. RealBackend holds the stop sender, as it
  does `_stop_poll`. Tests inject `sleep`.

### Building and moving

- **R8. The shared HTTP client keeps each host's identity.**
  - It is `keitora_core::http::client(user_agent: &'static str) -> Result<&'static Client,
    HttpError>`: a `OnceLock`, first caller wins.
  - src-tauri's `http_client()` wraps it, passing its own `concat!("Keitora/", ...)` and
    mapping `HttpError` to `SourceError`. So src-tauri's User-Agent is unchanged, and a test
    pins it.
  - `install_crypto_provider` moves too and is re-exported.
- **R9. Stage order: `http` comes first.**
  - `HttpNet`, `request_error` and the loopback test are gated on `#[cfg(feature = "http")]`.
  - `cargo test -p keitora-core` without the feature still builds, and CI's workspace build
    turns the feature on through src-tauri.
- **R10. Where the tests go.**
  - The deps stage moves the 34 pure service tests into core, over a `FakeDepsHost`.
  - The `booted_over_fake` test stays in src-tauri over `TauriDepsHost`.
  - `Timing`/`set_timing`, `fakes` and `manifest::fake` become `pub` under
    `feature = "test-support"`, which only dev-deps enable.
- **R12. `MachineProber` takes every IO as a part.** It takes `version: Fn(CliKind, &str,
  Option<&str>) -> Option<String>`, along with `fetch`, `discover` and `home`. Production
  uses the cached core probes.
- **R13. The prober reads the filtered registry.**
  - Its config source is `ProberConfig::Loader(Arc<dyn Fn() -> UserConfig + Send + Sync>)`,
    given `State::load` (the sandbox-filtered registry).
  - Writes still go to `home.registry` through `modify_at`.
  - `ProberConfig` is private. The constructors are `MachineProber::process(..)` (Tauri
    only, banned in backend-real) and `MachineProber::with_loader(..)` (R16).
- **R18. The gate's reach.** `HerdrGate` covers every site that hard-codes the floor:
  - floor.rs;
  - manifest's selection;
  - tier1 and tier2;
  - manual;
  - `effective_floor`;
  - the doctor's comparison and its `floor` text, through `HerdrGate::requirement()`.

  `Machine` keeps `current_raw` (the raw `--version` line) for an exact-build judge. The
  GPUI model's `HERDR_FLOOR` const stays for now (#95's card).

  **Agreed with #126 (stella, lane C):**
  - core `herdr_bundle` has `BundledBuild { version: &'static str, protocol: u64 }`,
    `EXPECTED`, and `judge_bundled(raw_version: &str, protocol: u64) -> BundledVerdict
    { Ok, ProtocolMismatch, BuildMismatch }`;
  - the gate gains `Bundled(BundledBuild)`, wired by whoever lands second;
  - `FloorState::BundledMismatch` is added to core then. Tauri never produces it, so its
    JSON is unchanged.
- **R21. The codex version probes move whole.** `probe_cli_version`, `codex_command`
  (`cmd /C short_path`) and `configure_command` move to core. transfer.rs, hooks.rs and
  transcript.rs use the re-exports, so there is one copy, and the codex_env tests move with
  them.
- **R22. Dependency weight is accepted.** `zip`, `sha2` and `rand` join core. They are
  small, and dead code in GPUI; P8's budgets are runtime ones.
- **R23. Environment names come from the context.** `binary_version` takes them from
  `ctx.env`, a startup snapshot. That is equivalent, because nothing in src-tauri sets
  `HERDR_*` at run time; health/driver.rs keeps passing the live process environment.

### Contract and wire semantics

- **R11. The contract cases.**
  - `Subject` gains `saved: Box<dyn Fn() -> Saved>`, where
    `Saved { check_hours: Option<u32>, skipped: ByCli<Option<String>>, herdr_bin:
    Option<String> }`. On the mock it comes from its state; on real, from parsing
    `home.registry`.
  - Writes are asserted through `saved` on both adapters.
  - Dropped from the contract: the snooze case and the "upgrade needs a restart" case. The
    real backend can't raise either of their premises without a herdr server. Core service
    tests and the mock tests cover both.
- **R19. Check hours.** The value is persisted raw, unvalidated, as Tauri does. `0` means
  "check at app start only", not "off". The published trait doc gets fixed in the first
  code stage.
- **R20. Provider availability.**
  - src-tauri passes its own `discover_for_launch` closure into core's
    `cli_availability_with`, so host tests never probe the machine.
  - On GPUI, a malformed registry answers `Failed`.
  - `available_providers` first calls `invalidate_discovery_misses()`, as `get_settings`
    does, so a fresh install shows at once.

### Sequencing (replaces the earlier list)

1. `keitora_core::http` (feature `http`), with src-tauri's updater wrapper; the trait doc
   fix.
2. `keitora_core::agent_updates`: model, state, the `Prober` trait, version probes,
   `MachineProber` with its injected parts, the stoppable schedule,
   `cli_availability_with`; src-tauri re-exports.
3. `keitora_core::deps`, in two commits:
   - 3a: `ServerStatus`, floor and `HerdrGate`, preflight, manifest, manual, tier1, tier2,
     upgrade;
   - 3b: doctor, service, `DepsHost`, `DepsParts`/`Installer`, the `EmitSink` sink, the
     tests; `TauriDepsHost` in src-tauri.
4. RealBackend wiring:
   - `Home.deps`;
   - `GpuiDepsHost` and `GpuiHerdrConfig`;
   - the settings worker;
   - the sink arms;
   - every call;
   - the clippy bans;
   - the contract's `saved` hook and its cases.


## Refine cycle 2: binding revisions

These come from `research/refine-2.md` (1 blocker, 6 majors, 10 minors). They also record
two decisions I took while building stage 1. They supersede R1–R23 where the two conflict;
the S numbers are cycle 2's.

**Confirmed by the review:**
- R3 holds end to end: a pin answers `Ok`, and an install ends
  `Done { restart_pending: false }` with the floor still `unknown`.
- The R18 site list and the R20 discovery call check out.
- Stage 2 needs nothing from deps.

### S1. Core stays HTTP-free

This supersedes R8, R9 and the `http` stage.
- The GPUI updater already ships `ureq` (refine-2 #9), so a reqwest feature in core would
  put two HTTP stacks in the GPUI app.
- Core defines the deps `Net` trait and the agent update `fetch`. Each host brings its own:
  - src-tauri keeps `HttpNet` and `npm_fetch` over its reqwest client, so its User-Agent
    and behaviour can't drift;
  - backend-real builds a `Fetch` (and, later, a `Net`) on `ureq`, with the same features
    as `gpui/updater`.
- So `HttpNet` stays in src-tauri as `deps/http_net.rs` when `manifest` moves.

### S2. `MachineProber` stays in src-tauri; GPUI gets its own prober

This supersedes R12, R13, R14 and refine-2 #3, #4, #10, #11.
- The Tauri prober is unchanged, still on `resolve_active`, the process registry,
  `CODEX_HOME` and the shared codex cache (stage 1, `6e6f47dc`).
- Core holds the `Prober` trait, `latest_with`, and the generic version probes
  (`agent_updates::version`: `cli_command`, `probe_cli_version`, `cached_version_with`,
  `path_for_exe`, `base_spawn_path`, `parse_codex_version_output`).
- backend-real writes `GpuiProber`, which gets every machine read from the `Home`:
  - `config` = the filtered registry (`State::load`). On a read error it logs and reuses
    the last good config, so a skip never vanishes. It captures `(registry, sandbox root)`,
    never `Arc<State>`.
  - `exe` = the configured path from `active_config(filtered)` (the project part), else
    the home's `discover`.
  - `installed` = `probe_cli_version` with its own `VersionCache` per CLI.
  - `latest` = `latest_with`, over the injected fetch and `version.json` under the home's
    `user_home`. It never reads `CODEX_HOME` from the process.
- There is no `MachineProber::process` ban, because the type isn't reachable from
  backend-real.

### S3. `Home.agents` on every home; `Home.deps` on a sandbox only

This refines R2 and answers refine-2 #4 and #5.
- `Home.agents: AgentsHome { user_home: Option<PathBuf>, discover: Discover }`:
  - **Sandbox:** `user_home = <root>/user` and `discover = <root>/bin`. `Sandbox` gains
    `user_home()` and `bin()`, and `build` creates both. Older sandboxes stay valid,
    because discovery only checks `is_file`.
  - **Live:** `dirs::home_dir()` and `discover_cli_cached`, under `Home::live`'s existing
    `#[allow]`.
  - **Unsandboxed (tests):** no user home, and `discover` answers none.
- `Home.deps` stays sandbox-only (R2).

### S4. The deps parts split reads from installs

This refines R1 (refine-2 #2).
- `DepsParts { probe_proc, read_fs, installer: Option<Installer { net, proc_, fs }> }`.
  The service's own reads go through `read_fs` only.
- GPUI's `read_fs` is a `ReadOnlyFs` whose writes return `Err`, so "the temp dir stays
  empty" holds by construction.
- `start_install` checks for an installer first and returns a typed error. Tauri's command
  maps it back to the same strings.

### S5. Stage 3a carries the vocabulary; `upgrade` goes with the service

This fixes the refine-2 #1 blocker.
- 3a moves:
  - the deps `mod.rs` vocabulary: `Stage`, `FailureKind`, `NextStep`, `after_failure`,
    `InstallFailure`, `Installed`, `Proc*`, `VersionError`, `utf8_env`,
    `herdr_env_removals`, `binary_version`, `RealProc`, `Fs`/`RealFs`, `fakes`;
  - `herdr_var_names`, `ServerStatus`, floor with `HerdrGate`, preflight, manifest (minus
    `HttpNet`), manual, tier1, tier2.
- `upgrade.rs` moves in 3b with `service.rs`.
- src-tauri's `deps/mod.rs` re-exports the moved modules by name, so `super::floor::…`
  keeps resolving.
- Core also gains `url`, `zip` (with `deflate-flate2`), `sha2` and `rand` (refine-2 #17).

### S6. The pin and the contract

This covers refine-2 #6 and #7.
- RealBackend refuses `deps_set_herdr_bin(Some(p))` with `Invalid` unless
  `sandbox::inside(root, p)`, before anything runs.
- The real contract `Subject` comes from a `#[cfg(test)]` constructor. It is never
  feature-gated, because workspace feature unification would leak it into
  `gpui-sandbox`. The constructor injects:
  - a fake probe `Proc` (`herdr 0.9.5`, `git version 2.43.0`, the CLIs);
  - the GPUI prober's parts (fake fetch, fake version);
  - a fake installer;
  - no schedule.
- `Subject` gains `herdr_fixture: Box<dyn Fn() -> String>`: on real it writes
  `<sandbox>/bin/herdr[.exe]` and returns that path; on the mock it is any path.

### S7. The settings worker

This refines R6 (refine-2 #8).
- `Worker::spawn(name)`: the deps and agent update calls that probe, check or write run on
  a `keitora-settings` worker.
- The pure snapshot reads (`deps_status`, `agent_updates_status`, `deps_details`,
  `deps_snooze_upgrade`) answer inline.
- The sinks hold `Weak<State>`-free closures. They only decode and push to the
  subscribers' list, which the backend shares with them.
- The schedule's sleep is `stop.recv_timeout(d)`, so a dropped backend ends within a tick.

### S8. The gate as a parameter

This covers refine-2 #13 and #14.
- Free functions that judge a version take `&HerdrGate`: `judge_version`, `select_for`,
  `validate_browse_path`, the details report, `tier1::run` and `tier2::install`.
  `BrowseError::TooOld` carries the requirement text.
- `binary_version(proc_, exe, names)` takes the env names explicitly. `tier2::Request` and
  `validate_browse_path` carry them.

### S9. Clippy bans in backend-real

From refine-2 #16:
- `keitora_tasks::{discover_cli_cached, discover_cli}`, allowed only in `Home::live`;
- `keitora_core::deps::tier2::{cleanup_staging, prune}`;
- `keitora_core::deps::RealFs` (use `ReadOnlyFs`).

R1's test asserts that the run stays `Idle` and no `DepsProgress` arrives.

### Sequencing (final)

1. ~~http~~ (dropped, S1).
2. `agent_updates` and `providers` into core. **Done:** `6e6f47dc`.
3. 3a, then 3b, as S5.
4. RealBackend wiring, as S2, S3, S4, S6, S7, S9.


## Implementation notes

- **Stage 1 (http) was dropped (S1).** Core stays HTTP-free. src-tauri keeps `HttpNet`
  (`deps/http_net.rs`) and `npm_fetch`; backend-real fetches over `ureq`, the GPUI
  updater's stack.
- **The service tests stay in src-tauri** (R10 adjusted). They run over `TauriDepsHost`
  with the real `FakeBackend`, so they also cover the adapter's mapping. Core has its own
  `service_host_tests` over `FakeDepsHost` with no server: install unavailable, a pin
  answering Ok, the host's view, a fake install ending Done, a quiet refresh.
- **The gate covers every judgement:** the slot's `observe`, `effective_floor`, the
  doctor's herdr row, browse validation and the details report. Installing (release
  selection, the post-install floor checks) stays on the floor constants, because a
  bundled herdr is never installed (D2). The shape is agreed with #126 (stella), who adds
  `Bundled(BundledBuild)`.
- **The settings contract** (`gpui/backend/src/settings_contract.rs`, 10 cases) runs on
  the mock and on the real backend. The real one runs on a sandbox with a fake installer,
  probe, fetch and versions, never the network.
- **The real backend starts quietly.** The deps service reads the pin and the herdr in use
  on startup, as Tauri's `startup()` does, without an event.

## Quality pass: outcomes

`/code-review high` found 7 issues; `/simplify` ran four reviewers.

**Fixed:**
- The GPUI deps service never ran a first read, so a saved pin, the route and the
  overwrite target started out empty. It now does a quiet `DepsService::refresh()` on the
  settings worker; a test covers a pin saved before start.
- `deps_status` read the registry on the caller's thread; it now runs on the settings
  worker.
- The manual tier is refused before the installer check, so the production backend
  answers `Invalid`, as the mock does; tests in core and backend-real cover it.
- The live home's Codex `version.json` honours `CODEX_HOME`.
- The off-sandbox deps message no longer tells a signed-off user to sign off.
- The version caches are sized by `CLI_COUNT`.
- Blanket `Arc` impls for `Prober` and `HerdrConfig` in core replace the two forwarding
  wrappers.
- `with_deps` replaces four copies of the same match.
- `available_providers` no longer does a JSON round trip.
- The tests reuse `tasks_cli` and `updates_contract::drain`.
- A stale `PtyBackend` doc is fixed.
- src-tauri's `configure_command` calls core's `hide_window`.

**Skipped, with reasons:**
- Emitting the Done status at the terminal transition would change Tauri's event order
  (P2, behaviour identical).
- Moving `start_run` into core over an `UpdatePane` trait (and dropping
  `run_gen`/`run_serial`) is #104's seam decision (D6).
- Making `HerdrGate` a struct: the enum is the agreed seam for #126's arm (D5).
- One shared version cache for both hosts: Tauri's codex cache is shared with transfer
  (S2).
- Exact re-exports instead of globs: the globs keep every src-tauri call site unchanged.
- Repeated registry loads per call (a small TOML read, on the worker), the
  `invalidate_discovery_misses` rate (live home only), typed model conversions (the crate
  maps by serde throughout), the extra worker and schedule threads per backend (hermetic
  on a sandbox), the app version in the details report (the crates are versioned
  together), duplicate test fakes in src-tauri (richer than core's), `Registry::load` vs
  `State::load` (sharing it would tie the sink to `State`), and `in_bin` vs
  `find_in_path` (that one searches `PATH`).
