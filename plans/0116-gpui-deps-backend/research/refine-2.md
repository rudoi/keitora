# Refine 2: verification of the binding revisions (R1-R23)

Read-only check of `proposal.md` § "Refine cycle 1" against the code at `b2049ae8` (HEAD).
Line numbers are HEAD's. Note: the worktree carries uncommitted WIP that already starts
stage 2 (`crates/keitora-core/src/agent_updates/{mod,probe,version,fakes}.rs`, a
`test-support` feature) ahead of stage 1's `http`; the findings below cite HEAD, not the WIP.

Severity: **blocker** = can't be built as sequenced; **major** = ships wrong or leaves a gap
the implementer must invent; **minor** = small hole or wording.

## Confirmed (no action)

- R3 end to end. With `recovery_phase = Down` and `restart = Ok`, `restart_backend` passes
  `wait_restartable` at once (service.rs:257-265, 549-560). It returns `Ok(false)`, so
  `set_herdr_bin` answers `Ok(snap)` (1055-1065), and an install's `swap` ends
  `Done { restart_pending: false }` (upgrade.rs:312-316). The GPUI `FloorSlot` is never
  observed, so it stays `Unknown`, and `effective_floor` returns it unchanged
  (service.rs:316): there is no `RestartToFinish`. `defer_restart`/`retry_restart` can't be
  reached. Add to the install case: `floor` stays `unknown`.
- R1's refusal point. `start_install`'s first statements are pure checks
  (service.rs:944-955), so an `installer.is_none()` check can go first, before the lock,
  `Running`, or the spawn at 1004.
- R8. `http_client` is at updater/source.rs:80-96. Its callers are agent_updates/probe.rs:107,
  deps/manifest.rs:389 and source.rs:115. `install_crypto_provider` is at source.rs:53, used
  at updater/mod.rs:490. `ring` is the provider (source.rs:54).
- R20. `invalidate_discovery_misses` is `pub` (keitora-tasks config.rs:3023) and re-exported
  (lib.rs:47).
- R13 cost. `config()` runs once per check, skip, `finish_run` and doctor, and once per
  schedule tick (60 s, agent_updates/mod.rs:42). `State::load` (real.rs:162-177) is one TOML
  parse plus `filter_registry`, so a Loader closure is cheap enough.
- R18 list is complete for production code: floor.rs:12-14, 63-80; manifest.rs:258-264;
  tier1.rs:314-317; tier2.rs:142-145; manual.rs:72-75, 95, 137; service.rs:323;
  doctor.rs:63, 84. `blocks_panes` (floor.rs:163-178) reads `want` from the state. Only tests
  use the constants elsewhere (backend/herdr/fake.rs:435-436, gpui mock.rs:1294, 1306).
- Stage 2 needs nothing from deps. agent_updates' only crate deps are `SessionKey` (already
  core, backend/mod.rs:70), `herdr_kind` (= `cli.spec().herdr_kind`, herdr/agent.rs:19-20),
  `Phase` (core recovery/machine.rs:35) and `lock` (core locks).

## Findings

1. **blocker — 3a can't move `upgrade`, and it leaves out what tier1/tier2/manual import.**
   - `upgrade.rs` is `impl Inner` over `service::Inner` (upgrade.rs:17, 69). It can't leave
     src-tauri before `service.rs` does.
   - tier1/tier2/manual import the deps `mod.rs` vocabulary: `Proc`, `ProcSpec`,
     `ProcError`, `Fs`, `binary_version`, `Installed`, `InstallFailure`, `FailureKind` and
     `Stage` (tier1.rs:8-12, tier2.rs:8-11, manual.rs:11).
   - They also need `herdr_env_removals` → `herdr_var_names` (mod.rs:34, 341-358, from
     backend/herdr/env.rs:236), and their tests need `fakes`/`manifest::fake` (mod.rs:608,
     manifest.rs:444).
   - 3a's list in the proposal has none of these.

   **Fix:** 3a moves the deps `mod.rs` vocabulary: `Stage`, `FailureKind`, `NextStep`, `after_failure`, `InstallFailure`, `Installed`, `Proc*`, `VersionError`, `utf8_env`, `herdr_env_removals`, `binary_version`, `RealProc`, `Fs`, `RealFs` and `fakes`. 3a also moves `herdr_var_names`, `ServerStatus`, floor/`HerdrGate`, preflight, manifest, manual, tier1 and tier2. `upgrade.rs` moves in 3b with `service.rs`. `RealProc` needs core's `configure_command` (R21, stage 2).

2. **major — R1: the reads need an `Fs`, but R1 puts `Fs` only inside the optional
   installer.**
   - `refresh_machine` reads through `self.fs` (service.rs:519), as do `installed_record`
     (438-442) and `layout`→`keitora_installed` (499). `recheck`, `doctor`, `set_herdr_bin`
     and `finish` all call it.
   - Only the installer writes or uses the network: `Net` (upgrade.rs:86, 221), `prune`
     (238), `record_installed` (289) and tier2's writes.

   **Fix:** `DepsParts { probe_proc, read_fs, installer: Option<Installer { net, proc_, fs }> }`. The service's own reads use only `read_fs` (`read_to_string`, `exists`). Give GPUI a `ReadOnlyFs` whose writes return `Err`. Then R2's "temp dir stays empty" is structural. `start_install` returns a typed error enum. Tauri's command maps it back to the same `String`s.

3. **major — R13/R14 miss `exe()`'s live project lookup.**
   - `MachineProber::exe` calls `keitora_tasks::resolve_active()` (HEAD probe.rs:130). That
     reads the process registry, the env project and a cwd git fallback (config.rs:2270-2292).
   - On the sandbox, the live active project's `[codex]`/`[claude]` path override wins. The
     doctor and the check then run and report the user's real CLI.
   - The Loader replaces only `config()`.
   - `latest()` also reads `CODEX_HOME` and `dirs::home_dir()` (probe.rs:183-186).

   **Fix:** Add a prober part, `project: Fn(&UserConfig) -> Option<ProjectConfig>`. Tauri passes `|_| resolve_active().ok()`; GPUI passes `real::active_config` (real.rs:392) over the filtered config. `version.json` is read under the injected `home`. `CODEX_HOME` is honoured only by the Tauri parts. `available_providers` uses the same `project` and `discover` parts.

4. **major — R2/R14: agent updates have no user home on `Home::live`, and R14 contradicts
   the ban.**
   - `user_home` lives only in `Home.deps`, which is `None` on live. But
     `AgentUpdates::new(.., home)` drives `install_kind` (HEAD agent_updates/mod.rs:223, 268),
     so live gets `Unknown` kind and no update command.
   - R14 says live uses "the process prober". R13/D7 ban `MachineProber::process`, and its
     `config()` is `UserConfig::load()`, also banned (clippy.toml:7).

   **Fix:** Add `Home.agents: AgentsHome { user_home: Option<PathBuf>, discover: Discover }`, set on every home. Sandbox: `sb.user_home()` and a `<sandbox>/bin` search. Live: `dirs::home_dir()` under `Home::live`'s existing `#[allow]` (real.rs:105), and `discover_cli_cached`. Both use `with_loader(State::load)`. `process()` stays Tauri-only.

5. **major — R2/R5/R14: the sandbox has no user home and no `bin` dir.**
   - `Sandbox` exposes `root`, `config_home`, `registry`, `keitora_home` (= `root/home`),
     `ubt_log` and `state_file` (sandbox.rs:117-145).
   - `build` creates only `home/`, `repos/` and `ubt/` (167-173).
   - `home/` already holds every task DB (sandbox.rs:377-378), so it must not double as the
     user home: `classify_layout` and `script_target` would treat it as `~`.

   **Fix:** Add `Sandbox::user_home()` = `<root>/user` and `Sandbox::bin()` = `<root>/bin`. `build` creates both. Opened older sandboxes stay valid: discovery only uses `is_file`. Update the layout doc (sandbox.rs:4-12).

6. **major — R5: a pin outside the sandbox runs a live binary, then silently doesn't take.**
   - `set_herdr_bin` runs `validate_browse_path`, which spawns `<path> --version`
     (manual.rs:82-98), before `set_pinned` (service.rs:1052-1056).
   - `filter_registry` clears an outside `[pty] herdr_bin` on every load (sandbox.rs:501-504).
   - The call answers `Ok`, and the pin then reads back as unset.

   **Fix:** RealBackend refuses `deps_set_herdr_bin(Some(p))` with `Invalid` unless `sandbox::inside(root, p)` (sandbox.rs:536). It checks this before the service runs anything. `GpuiHerdrConfig::pinned` reads the filtered registry.

7. **major — R11: the pin contract case can't be expressed with `RealBackend::new`.**
   - `validate_browse_path` checks `path.is_file()` on the real disk and parses `--version`
     through `probe_proc`.
   - `RealBackend::new` has `RealProc`. The mock accepts any non-blank string
     (mock.rs:1269-1274).

   **Fix:** The real contract `Subject` comes from a `#[cfg(test)]` constructor. It injects: a fake probe `Proc` answering `herdr 0.9.5`; the R12 prober parts; the fake installer; no schedule. Add `Subject.herdr_fixture: Box<dyn Fn() -> String>`. On real it writes `<sandbox>/bin/herdr[.exe]` and returns that path; on the mock it returns any path.

8. **minor — R6: `Worker` is reusable, but the thread name is hard-coded and the queue is
   serial.**
   - The name is fixed at real.rs:278.
   - herdr's `--version` bound is **15 s** (deps/mod.rs:310), not 5 s, and git's is 5 s
     (doctor.rs:14). A doctor or check queues `deps_status`/`agent_updates_status` behind it.

   **Fix:** Add `Worker::spawn(name)`. Answer the pure snapshot reads (`deps_status`, `agent_updates_status`, `deps_details`, `deps_snooze_upgrade`) inline as `future::ready`: they take a lock and run one `is_file`. Probes, checks, writes and `available_providers` go on the settings worker.

9. **minor — R8/Scope 4: a second HTTP stack in the GPUI app.**
   - The GPUI updater already ships `ureq` (gpui/updater/Cargo.toml:23). Turning on core
     `http` in backend-real adds reqwest+rustls, and "the GPUI updater slice can reuse it" is
     stale.
   - `HttpError` must be `Clone`, because `OnceLock<Result<..>>` hands out clones
     (source.rs:94-95).

   **Fix:** state backend-real's choice in its `Cargo.toml`. Either:
   - enable `keitora-core/http` and pass a GPUI UA, accepting the weight (P8); or
   - inject a `Fetch` built on the app's `ureq`.

10. **minor — R9/R12: stage 2's production parts.**
    - `npm_fetch` needs the `http` client. Without the feature, `MachineProber::process(..)`
      has no fetch: gate `process` on `feature = "http"`, or take `fetch` as an argument.
    - `installed()` computes `probe_path` → `base_spawn_path` before the version probe. That
      runs the unix login shell and reads the process `PATH` (codex_env.rs:129-141).
    - Make the part `version: Fn(CliKind, &str) -> Option<String>`, with the `PATH` built
      inside the production closure.

11. **minor — R13: ownership cycles and swallowed errors.**
    - A Loader that captures `Arc<State>`, while `State` owns the services, is a cycle.
    - `Fn() -> UserConfig` turns a malformed registry into the default. Skips then vanish,
      and a skipped version shows `Available`.

    **Fix:** Keep `AgentUpdates`/`DepsService` on `RealBackend`. Sinks hold `Weak<State>`, as `PerfSink` does (real.rs:341-351). The Loader captures `(registry, sandbox_root)` and calls `filter_registry`. On a read error, log and reuse the last good config.

12. **minor — R15: the schedule's internals.**
    - Tauri reads the hours through `UserConfig::load()` (HEAD agent_updates/mod.rs:698).
      Core must read `prober.config()`.
    - Use `stop.recv_timeout(d)` as the default sleep, so a dropped backend ends within one
      tick, not after 10 s/60 s.
    - Upgrade the `Weak` only around `check`.

13. **minor — R18: the free functions need the gate passed in.**
    The `FloorSlot` can't reach these: `judge_version`, `select_release`/`select_for`,
    `validate_browse_path`, `BrowseError`'s `Display`, `details_report`, `tier1::run` and
    `tier2::install`.

    **Fix:** Pass `&HerdrGate` through their params, `Request` and `DetailsInput`. `BrowseError::TooOld` carries `requirement: String`.

14. **minor — R23: not every caller of `binary_version` has a `ctx`.**
    The callers are manual.rs:86, tier1.rs:308 (has `req.env`), tier2.rs:136 (its `Request`
    has no env), service.rs:512 and health/driver.rs:432.

    **Fix:** Add the names to `tier2::Request` and a `names` param to `validate_browse_path`. Make `binary_version(proc_, exe, names)` explicit.

15. **minor — R20: name GPUI's discovery explicitly.**
    On the sandbox, `invalidate_discovery_misses` is harmless but does nothing, because
    discovery there is the hermetic `bin/` search. Bind `available_providers` to the home's
    `discover` and `active_config(filtered)` (finding 3).

16. **minor — R1/R10: enforcement.**
    - `resolver = "2"` (Cargo.toml:4) unifies features across one `cargo test --workspace`.
      src-tauri's dev-dep turns on `test-support` (WIP) in the `gpui-sandbox` build too.
      Keep backend-real's injecting constructor `#[cfg(test)]`, not feature-gated.
    - R1's "runs no process" can't be observed under `RealProc`. Assert instead that the run
      stays `Idle` and no `DepsProgress` arrives.
    - Add these to backend-real's clippy bans:
      - `keitora_core::deps::manifest::HttpNet::new`;
      - `keitora_core::deps::tier2::{cleanup_staging, prune}`;
      - `keitora_tasks::{discover_cli_cached, discover_cli}`, allowed in `Home::live`.

17. **minor — R22: the dependency list is short.**
    Core also needs `semver` (32 uses), `url` (manifest `host_allowed`) and `flate2` (zip's
    `deflate-flate2`, src-tauri Cargo.toml:53-54), besides `zip`, `sha2` and `rand`.

## Sequencing verdict

1 (http) → 2 (agent_updates) → 3a → 3b → 4 builds green, given these changes:

- 3a carries the vocabulary from finding 1, and `upgrade` moves to 3b.
- src-tauri `deps/mod.rs` re-exports the moved modules, so `super::floor::…` in `service`,
  `doctor` and `upgrade` still resolves through 3a. The moved items they use are already
  `pub` (only the fakes are `pub(crate)`, which becomes `test-support`).
- 3b's `service_tests` port needs a `FakeDepsHost` that records restart/refresh calls. The 35
  tests assert `FakeBackend` `Call`s (service_tests.rs:23); 34 move and 1 stays.
