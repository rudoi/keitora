# Refine 1: adversarial review of the 0116 proposal

Read-only check of `proposal.md` (at `e4d59313`) against the code at `4f428843`. Line
numbers are from that tree. Severity: **blocker** = the plan as written breaks a hard
constraint or can't be built as described; **major** = it ships with wrong behaviour or a
gap the implementer has to invent; **minor** = wording, naming or a small hole.

Note: while this review ran, the worktree was switched to `llm/andrew/keitora/0116a-deps-shapes`
(off `gpui-poc`), with the first commit's shapes uncommitted. `plans/0116-*` does not exist on
that branch, so this file is untracked there. Commit it to the 0116 branch, not to 0116a.

## Confirmed claims (no action)

- agent_updates imports nothing from deps; deps imports `Prober`, `MachineProber` and
  `install_hint` from agent_updates (deps/service.rs:12, mod.rs:211, doctor.rs:142). So
  "agent_updates first" works.
- keitora-tasks does not depend on keitora-core (tasks Cargo.toml has only `dirs` etc.), so
  no cycle.
- `CODEX_VERSION_CACHE` (codex_env.rs:220) is shared with transfer.rs (via `codex_version`,
  transfer.rs uses `codex_env::codex_version`). If core owns it and codex_env re-exports it,
  there is still one static. `codex_home_dir` is also used by hooks.rs and transcript.rs, so it
  has to be re-exported too.
- deps' events are the same JSON whether emitted as a typed value or as a `Value`: the shared
  `AppSink` (backend/emit.rs:11-14) forwards the `Value` to the same `Emitter::emit`.
- `skip_changed` reads back through `prober.config()` (agent_updates/mod.rs:331-335). The
  schedule's `UserConfig::load().map(..).unwrap_or(DEFAULT)` (mod.rs:697-699) is the same as
  `prober.config().updates.agent_check_hours()` for `MachineProber` (probe.rs:125-127).

## Findings

1. **blocker: D2's "no installer in production" can't be built that way.**
   `Proc` is one seam used both for probes and for installs:
   - probes: `refresh_machine` → `binary_version(&*self.proc_)` (service.rs:512), doctor
     `git --version` (doctor.rs:102), and `deps_set_herdr_bin` validation (service.rs:1053);
   - installs: tier1 curl and the vendor script (tier1.rs:218-318), and tier2 (upgrade.rs:221).

   `deps_recheck`, `deps_doctor` and pinning need a real `Proc` (D4 allows probes). Production
   therefore can't "get no `Proc`", and with `RealProc` + `HttpNet` + `RealFs`, `start_install`
   would really run the installer.

   **Fix:** make install capability a separate, explicit part:
   `DepsParts { installer: Option<Installer { net, proc_, fs }>, probe_proc: Box<dyn Proc>, .. }`.
   Have `DepsService::start_install` return `Err(InstallRefused)` when `installer` is `None`,
   checked before the run thread is spawned. RealBackend maps `InstallRefused` to
   `Unavailable`.
   - `RealBackend::new` always passes `None`, sandbox included. The proposal says both
     "production gets none" and "the sandbox injects fakes"; choose one. The `gpui-sandbox`
     binary is production.
   - A fake installer only comes through a `#[cfg(test)]`/`test-support` constructor.
   - Add a backend-real test asserting that `RealBackend::new` → `deps_install` is
     `Unavailable` and that no process ran.

2. **blocker: on a live `Home`, deps writes under the live `%USERPROFILE%\.keitora`.**
   - `Home` (gpui/backend-real/src/real.rs:68-77) has no `keitora_home` or user-home field.
     "keitora_home = the home's own dir" has no source on `Home::live`, and
     `keitora_tasks::keitora_home` is banned (clippy.toml).
   - The Tauri startup runs `tier2::cleanup_staging(&RealFs, keitora_home)`, which *deletes*
     under that dir (deps/mod.rs:229). The service writes `deps-installed.json` there
     (service.rs:433-470), and `swap`/`prune` write the pin and managed dirs (upgrade.rs:238,
     303).
   - The plan's suggested shared "startup_check" (deps §8b) would run that cleanup against the
     live home.

   **Fix:**
   - Add `Home.deps: Option<DepsHome { keitora_home, user_home }>`. `Home::sandbox` gets
     `sb.keitora_home()` and a sandbox user-home dir. `Home::live` gets `None` until sign-off.
   - With `None`, deps reads answer from a read-only service (`DepsContext` with an `Fs` that
     refuses writes) or `Unavailable`.
   - Never call `cleanup_staging`/`prune`/`record_installed` unless `home.sandbox.is_some()`.
   - Test: `Home::unsandboxed(tmp)` and then every deps write call → `Unavailable` and no file
     under the temp keitora home.

3. **major: `GpuiDepsHost::restart` erroring makes every pin and install end in failure.**
   - `set_herdr_bin` restarts whenever no server runs (service.rs:1055-1062). With
     `server_running == false` it always calls `restart_backend` → `host.restart()` → `Err`.
     The pin is written first, and then the call returns `Err("herdr is pinned but did not
     start: ..")`.
   - Likewise, every install's `swap` (upgrade.rs:298-330) returns
     `Failed{Incomplete, "installed but did not start"}`.
   - The contract cases "pin lands in the registry" and "a fresh install emits progress then
     status" then disagree with the mock (Ok vs Err/Failed).

   **Fix:**
   - With no server, `GpuiDepsHost::restart` is `Ok(())`: the pin is the source of truth, and
     #103's server reads it when it starts. `refresh_integration` is a no-op.
   - Refuse `deps_restart_to_finish` in RealBackend before it reaches the service.
   - State this in D1, and assert `Done{restart_pending:false}` in the install contract case.

4. **major: `DepsHost` as written in the proposal is incomplete.**
   - Scope 6 lists `server_running`, `restart`, `live_sessions` and `recovery_phase`.
     `herdr_missing` and `refresh_integration` (deps §8b) are missing.
   - `herdr_missing` drives `DepsSnapshot.herdr_installed` (service.rs:381). With no server
     on GPUI it has no defined meaning.

   **Fix:** bind `herdr_missing = config.current_exe().is_none()` on GPUI, and
   `refresh_integration = no-op`. List all six methods in the proposal.

5. **major: GPUI `HerdrConfig::current_exe` discovery is unspecified.**
   - Tauri's uses `backend::herdr::env::discover_exe` (deps/mod.rs:180-195, src-tauri only),
     which includes the live standalone release dir.
   - backend-real doesn't depend on keitora-terminal, whose `discover_exe` reads
     `USERPROFILE\.herdr\..\releases` (gpui/terminal/src/herdr.rs:370-410).
   - Whatever is chosen decides whether `route`/`overwrite_target` point at the user's live
     herdr install.

   **Fix:** on the sandbox, `current_exe` = the pin, else `KEITORA_HERDR_BIN`/`PATH` only
   (injected `DiscoveryInputs`), never a live release dir. Add a core test with a temp PATH.

6. **major: probes and checks on the single worker thread stall the rail.**
   The Risks bullet says "every call runs on the worker". But:
   - `Worker` is one thread (real.rs:270-291) that also runs the session poll and every
     registry read;
   - `agent_updates_check` can block up to 5 s per `--version` (codex_env.rs:266) plus a 10 s
     fetch (probe.rs:20);
   - `deps_doctor` runs herdr, git (5 s) and three CLI probes;
   - first-time discovery may run a login shell (unix).

   **Fix:** run deps and agent-update calls on a dedicated `diff::Pool`-style pool (as the
   diff surface does, real.rs:425-431), never on `worker`.

7. **major: the GPUI emit sink is assumed to run on the worker.**
   - The `EmitSink for State` doc and code (real.rs:236-260) assume worker context and
     re-read inline.
   - deps emits from the `deps-install`/`deps-restart` threads while holding its `emit`
     mutex (service.rs:362-376). AgentUpdates emits from the schedule thread.

   **Fix:** the deps/agent arms only decode the payload (`serde_json::from_value` into the
   model) and push to subscribers. No `self.load()`, nothing that calls back into the
   service. Map `RESTART_EVENT` → `Event::AgentUpdateRestart` as well: Scope 6's list omits
   it, but `agent_update_restart` is "made real" and emits it (mod.rs:587).

8. **major: `keitora_core::http` changes src-tauri's User-Agent.**
   - `http_client` sets `concat!("Keitora/", env!("CARGO_PKG_VERSION"))` (updater/source.rs:86).
     Moved into core, that becomes keitora-core's `0.1.0`, so npm, herdr.dev and GitHub see a
     different UA (breaks P2 "identical").
   - Its error type is the updater's `SourceError` (source.rs:80), and `GithubSource` uses
     `http_client()?` (source.rs:115).

   **Fix:** `keitora_core::http::client(user_agent: &'static str)`, with a `OnceLock`
   initialised by the first caller. src-tauri passes its own `concat!`, and GPUI passes its
   identity (P7).
   - Return a core `HttpError`. src-tauri keeps `http_client()` as a wrapper mapping it to
     `SourceError`.
   - Keep `install_crypto_provider` re-exported (used at updater/mod.rs:490).
   - Add a test that the UA string the src-tauri wrapper passes is unchanged.

9. **major: commit order doesn't build — manifest.rs can't move before `http`.**
   - Scope 2.2 moves `manifest` (the `Net` trait) as a pure module, but `HttpNet` lives in the
     same file and calls `crate::updater::source::http_client` (manifest.rs:360-441).
   - Scope 4 (`http`) comes after deps.

   **Fix:** land `keitora_core::http` (feature `http`) before the deps moves. Alternatively,
   split `HttpNet` into `src-tauri/deps/http_net.rs` for stages 2-3 and move it with stage 4.
   Gate `HttpNet`, `request_error` and the `#[ignore]` loopback test (tier2.rs:828-913) on
   `#[cfg(feature = "http")]`, so that `cargo test -p keitora-core` without the feature
   builds.

10. **major: the deps test move is unplanned.**
    `service_tests.rs` (35 tests) needs:
    - `FakeBackend`, `SessionEngine::new_for_test` and `engine::tests::FakeEvidence`
      (service_tests.rs:23, 369, 438);
    - one `HerdrBackend::booted_over_fake` test (1263);
    - `#[cfg(test)] pub(super) Timing`/`set_timing` (service.rs:39-49, 1083).

    The proposal only mentions a `test-support` feature for fakes/`FakeProber`.

    **Fix:** stage 4 ports the Rig to a `FakeDepsHost` and moves the 34 pure tests into core
    with `service.rs`, in the same commit. The `booted_over_fake` test stays in src-tauri over
    `TauriDepsHost`. `Timing`/`set_timing` and `fakes`/`manifest::fake` become `pub` under
    `feature = "test-support"`, enabled only from src-tauri's dev-deps.

11. **major: contract cases that can't be expressed on both adapters.**
    - "`deps_snooze_upgrade` clears the soft prompt": on real, a soft prompt only comes from
      `FloorSlot::observe` by a status loop (service.rs:423-429), and GPUI has none. There is
      no Backend call that raises one.
    - "an upgrade that needs a restart answers `Unavailable`": `upgrade = server_running()`
      (service.rs:955) is always false on GPUI, so that path is unreachable.
    - "`set_agent_update_check_hours` lands in the registry": `Subject` (contract.rs:58-69)
      exposes no registry, and no Backend read returns the hours (`get_settings` is #95's).

    **Fix:**
    - Add `Subject.set_floor: Box<dyn Fn(FloorState)>` (real: the backend's `FloorSlot`; mock:
      its state) and `Subject.registry_text: Box<dyn Fn() -> Option<String>>` (real: read
      `home.registry`; mock: a rendered `[updates]`/`[pty]` table).
    - Drop the "upgrade needs restart" case until #103.

12. **major: a real `MachineProber` in contract tests can't make a CLI "available".**
    - Proposal injects `Fetch`, `home` and discovery, but not the version probe.
      `installed()` still spawns `cmd /C <exe> --version` (codex_env.rs:274-306) through the
      process-wide caches. A fake exe path gives `installed=None` → `Unknown`, so the
      skip/re-assess path (au risk 2) is never exercised.
    - A `FakeProber` with a fixed `config()` would ignore the registry, so the skip "doesn't
      take".

    **Fix:** `MachineProber` also takes `version: Arc<dyn Fn(CliKind,&str,Option<&str>) -> Option<String>>`
    (production = the cached core probes). The real contract Subject builds
    `MachineProber::at_registry(sandbox registry, fake fetch, fake discovery, fake version)`.

13. **major: the `Registry` prober bypasses the sandbox filter.**
    - `UserConfig::load_from(home.registry)` skips `filter_registry` (real.rs:162-176). An
      entry outside the sandbox root can be the active one, and `exe()` then reads that
      project's `keitora.toml` overrides.

    **Fix:** `ProberConfig::Loader(Arc<dyn Fn() -> UserConfig + Send + Sync>)`, given
    `State::load` (filtered). Writes still go to `home.registry`.

14. **major: the sandbox home and live discovery disagree.**
    - `install_kind` classifies native/npm installs relative to `home` (model.rs:169-215).
    - On the sandbox, discovery (`discover_cli_cached`, tasks config.rs:3006) finds the
      user's real `~/.local/bin/claude`, but `home` is the sandbox's. The result is `Unknown`
      kind, no update command, and `Available{command:None}`.
    - The same mismatch applies to `version.json` (probe.rs:183-186), and `CODEX_HOME` from
      the process is still honoured.

    **Fix:** decide which one it is:
    - (a) the sandbox discovery only searches a sandbox `bin/`, which is consistent and
      hermetic; or
    - (b) user_home = the real home, read-only (needs `dirs::home_dir` allowed in
      `Home::sandbox`).

    Recommend (a) for the sandbox, and live discovery only on `Home::live`.

15. **major: the schedule thread never stops.**
    - `run_schedule(..)` "never returns" (au §8). In backend-real, each `RealBackend`
      (including every contract test) would leak a thread that calls `check(false)` after
      10 s, outliving its TempDir.
    - The existing pattern is the poller's `_stop_poll` (real.rs:425).

    **Fix:** `run_schedule(updates: Weak<AgentUpdates>, settled, sleep, stop: &Receiver<()>)`
    returns when the stop channel closes or the Weak is dead. Tests inject `sleep`, and
    backend-real tests don't start the schedule.

16. **minor: D7 bans can't be expressed as written.**
    - `disallowed-methods` can't ban an enum variant (`ProberConfig::Process`).
    - `UserHerdrConfig` is src-tauri-private, and backend-real doesn't depend on keitora_lib,
      so a ban on it is inert.
    - `dirs::home_dir` is already banned.

    **Fix:** make `ProberConfig` private and expose `MachineProber::process(..)` and
    `MachineProber::at(..)`, then ban `keitora_core::agent_updates::probe::MachineProber::process`.
    Also ban any core convenience that resolves process paths, if one is added (e.g. a
    `DepsContext::from_process`). Check clippy's output for "does not refer to".

17. **minor: model type names collide or already exist.**
    - `gpui/model/src/types.rs:343` already has `PromptKind`, used by drive prompts. Use
      `UpgradePromptKind`; the 0116a WIP already does.
    - Proposal text: `DepsTier`, `UpgradeRoute`, `ManualReason`, `ManualRoute` and
      `ManualCommand` now exist in the WIP. Make sure #95 doesn't add them a second time.
    - New payloads must derive `Clone + PartialEq`, because `Event` derives both
      (backend.rs:87).

18. **minor: the "eight decision points" miss two places, and D5's rationale is off.**
    - `effective_floor` (service.rs:323) is counted, but the doctor's `>= HERDR_FLOOR` and
      `floor` text (doctor.rs:63, 84) and the GPUI-side literal
      `gpui/model/src/deps.rs:10,151` ("0.9.5") are hard-coded too.
    - An exact-build gate also needs the raw `--version` text, which `refresh_machine` drops
      (`.map(|(v, _)| v)`, service.rs:513). `Machine.current_version` is semver only.
    - `DepsSnapshot` doesn't carry the gate, so "an enum keeps DepsSnapshot serialisable" is
      not a reason. Adding the gate to the wire would change Tauri JSON (P2).

    **Fix:**
    - List every site (floor.rs:63-80, manifest.rs:258-279, tier1.rs:314, tier2.rs:142,
      manual.rs:74/95/137, service.rs:323, doctor.rs:63/84, gpui model deps.rs).
    - Keep `Machine.current_raw: Option<String>`.
    - The GPUI card takes the requirement text from the doctor row's `floor`, not a const.

19. **minor: `set_agent_update_check_hours` semantics.**
    - The proposal says "0 = off, else 1..=168". In Tauri, 0 means "check at app start only"
      (config.rs:451, model.rs:619-621).
    - Tauri persists any `u32` raw and clamps on read (host.rs:798-804).

    **Fix:** persist the raw value without validation (same as Tauri), and document 0
    correctly.

20. **minor: `cli_availability` details.**
    - Keep src-tauri passing its `discover_for_launch` closure (host.rs:1297-1307, `None`
      under `cfg(test)`) into core `cli_availability_with`. Never let core default to
      `discover_cli_cached`, or src-tauri's host tests (3580-3655) start probing the machine.
    - Tauri's `cli_availability` is `Err` on a malformed registry (host.rs:361). GPUI should
      map that to `Failed`, not to all-false.
    - `get_settings` calls `invalidate_discovery_misses()` first (host.rs:349). GPUI's
      settings drawer refresh needs the same, or a fresh install stays "missing" for 30 s.

21. **minor: codex_env move details.**
    - `probe_cli_version` needs `transfer::codex_command` (`cmd /C short_path`,
      transfer.rs:3150-3162) and `configure_command`. Move `codex_command` to core with it,
      and have transfer.rs (2424, 3038) use the core one, so the two can't drift.
    - The `pub(crate)` items (codex_env.rs:129, 145, 155, 204, 217, 225, 251, 274) become
      `pub` in core.
    - The codex_env tests covering them move too.

22. **minor: feature and dependency weight.**
    - `zip`, `sha2` and `rand` land in every core consumer, including the GPUI app (P8 memory
      budget). Put them behind a core `install` feature with tier1/tier2/upgrade, or accept
      the weight explicitly.
    - The `rustls` provider is first-install-wins (source.rs:53-55). If GPUI's vendored HTTP
      stack installs another provider first, reqwest uses that one. Log which one is in use.

23. **minor: `binary_version` env names.**
    Taking names "from the caller" means the core service will use `ctx.env` (a startup
    snapshot), not `std::env::vars_os()` at call time (deps/mod.rs:374). No `HERDR_*`
    `set_var` exists in src-tauri today, so the result is equivalent. Say so, and have
    health/driver.rs:432 keep passing the live process env.
