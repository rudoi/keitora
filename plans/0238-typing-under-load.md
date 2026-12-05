# 0238 — Typing under CPU load

Task #238 (239 folded in). Branch `llm/andrew/keitora/0238-typing-under-load`.
Findings this builds on: `plans/0237-perf-baseline-at-scale/results.md`.

Reading convention for this document: **Decision** lines are binding. **Assumption** lines state
something the design relies on that was checked in the source (or could not be checked) and name
where. **Open** lines are the few things this document cannot decide. Code (not this document)
never carries task numbers or stage names (`AGENTS.md`).

## Scope change (2026-12-04, after implementation): no scheduling changes

**Decision (binding, overrides everything below that mentions mitigations):** the person does not
want Keitora to take precedence over builds, so the change makes **no scheduling changes at all**.

- **Removed:** the `keitora-sched` crate, `no-ecoqos` / `proc-class` / `hot-threads` / `mmcss`,
  perf `--mitigations`, `Knobs.scheduling` / `KEITORA_SCHEDULING`, the Settings "Performance"
  toggle and its `performance.prioritize_typing` key, `KEITORA_SCHED` on server spawns, the
  injector boost, the fork's `sched` module and its pin bump.
  - The pin is back on the original fork commit.
  - The fork branch `sched-typing-priority` is unused.
- **Kept:** the isolated guard over two optional live servers (Section 1), the pinned-sidecar
  default fork bin (Section 2), and the attribution counters, zones, `injector_late` metrics and
  fork trace copy (Section 3).
- **Measurement:** stage 007 measures attribution only (no off/on). The p99 ≤ 16.7 ms target
  under `cpu:2xcores` is **not** expected from this change; it moves to the follow-ups the
  attribution points at: 252 (lock split), 256 (present-on-input), 251 (hidden-pane parsing), or
  hop reduction.
- **Agent boost:** refine decision 1 (pulling the agent-boost follow-up forward) is void. The
  agent boost was also a priority raise, and it is not wanted.
- **Build demotion:** off the table (also a priority change).

The sections below are kept as the design record of what was built and then removed.

## Goal

Keep typing snappy while agents and builds saturate the machine. Under `--load cpu:2xcores`
key-to-painted is p99 40–45 ms (max 67–71 ms), against p99 6–8 ms under every other load profile
(quiet p50 2.9 ms), while the UI's own share
(`ui_read_to_presented`) is only 2.3–2.7 ms. The whole gap is threads on the key-to-echo path
waiting for a core.

**Target:** under `cpu:2xcores`, `hops.t0_to_painted` p99 ≤ 16.7 ms and max < 33 ms on
`focus-typing-mock-loaded` and `focus-typing-scale-loaded`, mitigations on. Stretch: p99 10 ms.
Plus first numbers for the real-agent path (`stdin_to_echo_frame`), which have never been taken.

## Scope

**In**
1. **Isolated-run guard fix.** `perf --live isolated-patched` works again against the
   post-cutover world (managed `keitora-herdr` server), while still refusing anything that
   touches a real home.
2. **Retire the "poc" fork-server path.** Perf/harness default to the pinned sidecar build, not
   `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\…`.
3. **Attribution.** One loaded run with zones/stamps on every hop, so we know which thread waits
   before tuning, recorded in the findings doc.
4. **`SchedulingPolicy`.** One cross-platform interface with Windows, macOS and Linux backends,
   applied to the app's UI and stream threads and to the fork server. Never realtime.
5. **Rollout:** on by default; a Settings switch and an env var turn it off.
6. **Perf `--mitigations`** switch so suites compare off vs on in paired runs, per named mitigation.
7. **MMCSS experiment** (Windows) behind its own mitigation name; shipped only if it clearly beats
   plain priorities with no side effects.

**Out (follow-ups)**
- Boosting the focused pane's **agent process tree**. Needs a cheap pid source (herdr
  `process-info` is ~350 ms a call, live wires `NoSource`). File as a new task.
- **Build demotion.** Stays undecided; this task only measures `--load mixed` with mitigations on
  so the decision has numbers.
- The ByteStream send/reader **lock split** (task 252). It's blocked on this task. If attribution
  shows priority inversion on that mutex, that result goes into 252.

## Architecture

```
            keitora-sched (new leaf crate: no keitora deps; windows-sys / libc)
            ├── Mitigation, Policy, Role, Status, Outcome, Level
            ├── plan_process / plan_thread  (pure tables, testable on any host)
            ├── boost_current_thread(Role) -> Outcome
            ├── apply_to_process() -> Outcome
            └── os/{windows,macos,linux}.rs   (#[cfg] backend behind `trait Os`, quiet degrade)
                 ▲              ▲                 ▲                ▲
   keitora-app (UI thread,   keitora-stream   keitora-live      keitora-herdr fork
   process, at boot)         (reader/writer/  (server_command   (own copy; server applies
                             pipe threads)     passes the set)    the same names at init)
         keitora-probe (injector thread)   keitora-perf (parses --mitigations)
```

- **Why a new crate:** the policy is needed by `keitora-app`, `keitora-stream`, `keitora-live`,
  the probe and the harness. `keitora-stream` only takes leaf crates (today just
  `crates/keitora-probe-counters`, its precedent), so `keitora-core` can't host it. The crate map
  in `docs/architecture.md` lists `keitora-stream` (line 28) but neither `keitora-probe-counters`
  nor `keitora-loadgen`, so this task adds `keitora-sched` and `keitora-probe-counters` to it
  (one line each, under `crates/`). The pattern follows `tools/keitora-loadgen/src/os/mod.rs`
  (a trait plus `#[cfg] use … as Os`) and `crates/keitora-app/src/process_metrics.rs`
  (unsupported → `None`, never an error).
- **Each process sets its own priority.** The app boosts itself; the fork server boosts itself at
  init when told to by an env var the app passes at spawn. On macOS and Linux one process can't
  raise another's QoS or nice, and the managed server is detached and adopted across app runs.
  Self-application is the only path that works on all three OSes. The fork has an env-gated
  startup hook to hang it on: `perf_flags::init_server` (`keitora-herdr/src/perf_flags.rs:69`),
  called first thing in `run_server` (`src/server/headless/bootstrap.rs:6`). Today it only calls
  `raise_timer_resolution` (`perf_flags.rs:200-231`, under `KEITORA_PERF_TIMER`: it turns off the
  *ignore-timer-resolution* throttle, which is not the execution-speed (EcoQoS) throttle). The
  EcoQoS opt-out and the priorities are new fork work.
- **The fork carries its own copy, not a dependency.** `herdr-fork-build.py` builds the pinned
  fork commit hermetically, so a path dep into this repo won't exist there, and a git dep would make
  the two repos pin each other. The fork gets a small `sched` module (it already has `windows-sys`
  with `Win32_System_Threading` and `libc`) implementing the same named mitigations. The name
  contract (the mitigation names and the `KEITORA_SCHED` format) is pinned by a test on each side.
- **Assumption:** the fork binary is a single crate with `mod` lines in `src/main.rs` (checked:
  `mod perf_flags;` at `main.rs:38`, `mod platform;` at :41), and its `AGENTS.md` wants OS code
  in `src/platform/<os>.rs`. `perf_flags.rs` already carries `#[cfg(windows)]` blocks of its own,
  so `sched` follows that precedent (cfg blocks inside `src/sched.rs`) rather than adding
  platform files.

## Technical design

### 1. Isolated guard (`tools/keitora-harness/src/isolated/`)

**Today (checked in source).** `PatchedSession::start` (`session.rs:222-286`, `#[cfg(windows)]`)
does, in order:
1. `live_herdr_env(&vars)` (`isolated/mod.rs:79`): discovers the installed **stock** `herdr.exe`;
   fails with `Live("no herdr binary found")` when there is none.
2. `check_patched_bin(&bin, Some(&live_env.exe), …)` (`session.rs:57`; it already takes the live
   exe as an `Option`).
3. `Guards::for_process(bin, home, fork_server_vars())` (`guards.rs:854`), which calls
   `Guards::new` (:73) with a `LiveReadOnly::over(live_env)` runner and `LivePaths { profile,
   keitora_home, live_exe, perf_root }`. `Guards::new` builds `live_sockets =
   SocketPaths::live(&keitora_home)` = `<keitora home>\herdr\config\herdr\herdr{,-client}.sock`
   (`crates/keitora-live/src/server/isolation/rules.rs:32`), the **stock** location.
4. `LiveReadOnly::pane_list()` on the stock server (`session.rs:236`), failing with
   `server_not_running`. This is the reported failure.
5. `Arc<Guards>::start()` (`guards.rs:~680`): `capture_live()` → `shared_state()` →
   `check_leaks(None)` → `prepare_home()` → `pre_checks(&live)` → spawn → `verify_start()` (which
   re-runs `capture_live` and compares with `identity_changes`) and, at the end,
   `IsolatedServer::teardown()` (which re-runs `capture_live`, `shared_state`, `check_leaks`).
   `capture_live` (`guards.rs:203-248`) fails unless both stock markers exist, name one PID, that
   PID is a live `herdr.exe` (`is_herdr_image`), and `status server --json` through the live
   runner reports the live socket.

After the cutover (the app manages a `keitora-herdr` server in `<data>\live-herdr\herdr`, see
`DataLayout`, `crates/keitora-core/src/run/layout.rs`) a stock herdr usually isn't running or
installed, so steps 1, 4 and the stock half of `capture_live` fail.

**New flow, step by step.** Decision: the guard protects **two optional live servers** (stock
and managed). Either may be absent. Neither is ever started, stopped, attached to or sent a
herdr call by this code except the stock server's existing read-only `status`/`pane list`; the
managed server gets **no herdr call at all** (markers plus process facts only).

*New types* (in `isolated/rules.rs`, next to `LiveIdentity`, which is reused unchanged):
- `pub struct LiveServers { pub stock: Option<LiveIdentity>, pub managed: Option<LiveIdentity> }`.
  For the managed one `LiveIdentity.version` is always `None`.
- `pub fn servers_changes(before: &LiveServers, after: &LiveServers) -> Vec<String>`: for each of
  the two slots: `None → None` no change; `None → Some` pushes `"<slot>: appeared during the run"`;
  `Some → None` pushes `"<slot>: gone"`; `Some → Some` reuses `identity_changes`, each line
  prefixed `"<slot>: "`. `identity_changes` itself is unchanged.
- `pub struct ManagedLive { pub paths: ServerPaths }` (`keitora_live::server::paths::ServerPaths`),
  held by `Guards` as `managed: Option<ManagedLive>`.
- `pub fn is_fork_image(image: &str) -> bool` in `keitora-live/src/server/isolation/rules.rs`
  beside `is_herdr_image`: `image_file_name(image).eq_ignore_ascii_case(FORK_IMAGE)`. `FORK_IMAGE`
  is the const `"keitora-herdr.exe"` (`isolation/mod.rs:33`).
- `filetime_unix_nanos` (`isolation/mod.rs:44`) goes from `pub(crate)` to `pub` so the harness
  crate can use the same reused-PID rule as the gate.

*Changes to existing types:*
- `LivePaths.live_exe: PathBuf` → `Option<PathBuf>` (`None`: no stock herdr installed).
- `Guards.live_runner: Arc<dyn Runner>` → `Option<Arc<dyn Runner>>`; `Guards::new` takes it as
  `Option`, plus a new final parameter `managed: Option<ManagedLive>`.
- `Guards::capture_live(&self) -> Result<LiveServers, IsolationError>` (was `LiveIdentity`).
- `IsolatedServer.live: LiveIdentity` → `LiveServers`; `StartReport` and `TeardownReport` keep
  their `live_changes: usize` (now the length of `servers_changes`).
- `PatchedSession.live: HerdrClient` → `Option<HerdrClient>`; `live_before: Vec<PaneInfo>` →
  `Option<Vec<PaneInfo>>` (`Some` only when a stock server was present at start).
- `SessionStart.live_pid / live_start_time / live_panes` → `Option<_>`, and two new fields
  `managed_pid: Option<u32>`, `managed_start_time: Option<u64>`. `SessionReport.live_before` →
  `Option<usize>`. `patched.rs:100-145` (the JSON for these) already writes them through
  `json!`, so `None` becomes `null`; `PatchedRun::teardown`'s summary string prints `none` for a
  missing live pane list.

*`capture_live`, stock slot* (reads through `IsolationOs`, as today, so the fake OS in the tests
keeps working):
1. Read both stock markers at `live_sockets.{api,client}` with `os.read_file`.
2. Both `NotFound` → `stock = None` (no further call).
3. Exactly one present, or any other read error, or unparsable → `Err(Live)` (fails closed,
   same as the gate's "only one live herdr marker is there").
4. Markers name different PIDs → `Err(Live)`.
5. `os.process(pid)`: absent or not alive → `stock = None` (a stale marker, the gate's rule).
6. Alive but `!is_herdr_image(image)` → `Err(Live)` (a non-stock process holds the stock marker;
   the fork image is refused here exactly as today).
7. `filetime_unix_nanos(start_time) > api.nanos` → `Err(Live)` (reused PID).
8. `live_runner` is `None` while markers show a live stock server → `Err(Live("a live stock herdr
   is running but no herdr binary was found to read it"))`.
9. Otherwise run `status server --json` through `live_runner`; its socket must equal the stock
   API socket (today's check); record `LiveIdentity { api, client, pid, image, start_time,
   version }`.

*`capture_live`, managed slot* (only when `managed` is `Some`):
1. Read `paths.api_socket` and `paths.client_socket` as markers (the fork writes the same
   `<pid>:<nanos>` markers; `verify_start` already reads them for the private fork).
2. Both `NotFound` → `managed = None`. One missing, unreadable, unparsable or differing PIDs →
   `Err(Live)`.
3. `os.process(pid)` absent/not alive → `None` (stale). Alive but `!is_fork_image(image)` →
   `Err(Live)`. Start time later than the marker (same rule as stock step 7) → `Err(Live)`.
4. Record `LiveIdentity { api, client, pid, image, start_time, version: None }`. No pipe probe and
   no `status` call.

*How `Guards::for_process` finds the managed paths* (new, Windows and Unix alike in code, only
called on Windows today): `keitora_core::run::resolve_with(&RunArgs { installed: true,
..RunArgs::default() }, &|k| env.get(k), &OsDirs::current(), &[], Guard::Off)` over
`ProcessEnv::capture()` gives `RunSettings.homes`; then
`ServerPaths::new(&ServerSettings::from_homes(homes, Path::new("")))` (`paths.rs:29`). Decision:
use `from_homes` with an empty bin, **not** `installed_server` (`server/installed.rs:29-46`),
because `installed_server` errors with "no bundled keitora-herdr beside the app" when run from
the harness, and the guard only needs the home and the sockets. `Guard::Off` is right here:
`Guard::Armed` is the *test build's* refusal of real homes, and this code wants to *read* the
real managed home, never use it. If `resolve_with` fails (`RunError`), the managed slot is
`None` and the failure is logged once to stderr (nothing to protect that can be named).
**Assumption:** `RunArgs` derives `Default` (checked, `run/mod.rs:~225`, it is built that way in
`cli.rs` tests) and `installed: true` makes defaulted homes legal (`resolve.rs:40`).

*Overlap refusals added to `Guards::new`* (all `IsolationError::Refused`):
- The private `bin` equal to, or under, the managed home or the managed build's folder; the
  private `home` equal to, under, or holding the managed home (`paths.home`), alongside the three
  existing `live_homes` loops.
- `iso_sockets.pipes()` equal (`same_pipe`) to the managed `SocketPaths { api, client }.pipes()`
  (build a `SocketPaths` from `paths.api_socket`/`client_socket`), beside the stock loop at
  `guards.rs:~145`.
- `pre_checks` also refuses `--herdr-bin` whose normalised path equals the managed server's
  recorded image path, not only the stock one.

*Where the other methods change:*
- `shared_state` stays stock-only (markers' contents, stock `config.toml` hash, `.herdr\packages`
  snapshot). `read_opt` already treats `NotFound` as `None`, and `take_snapshot` already records a
  missing root in `missing_roots`, so both survive an absent stock install. Added: the managed
  server's two marker files' contents are included (`SharedState` gains `managed_api_marker`,
  `managed_client_marker`: `Option<String>`), so a marker rewrite during the run is a
  shared-state change.
- `check_leaks` runs `live_leaks` over **each** live config dir that exists: the stock one
  (`live_config_dir()`) and the managed app dir (`ServerPaths::app_dir()`,
  `<home>\config\keitora-herdr`). `live_leaks` (`isolated/rules.rs:368`) today errors when the
  root `list_dir` fails; Decision: a `NotFound` on the **root** is "nothing to leak into" and
  returns no leaks, other errors still fail. (Subdirectory read failures stay errors.)
- `teardown`'s straggler loop refuses to kill `self.live.stock.pid` **and** `self.live.managed.pid`
  (message `"live pid {pid} runs the isolated binary; not killed"`, as today).
- `verify_start` and `teardown` call `capture_live()` and compare with `servers_changes`.

*`PatchedSession::start` after the change:*
1. `vars` as before. `live_env = live_herdr_env(&vars).ok()` — the stock herdr is **optional**
   now; an `Err` here is a debug-level note, not a failure.
2. `check_patched_bin(&bin, live_env.as_ref().map(|e| e.exe.as_path()), …)`.
3. `Guards::for_process` as above (stock runner `None` when `live_env` is `None`).
4. The stock pane list is taken only if the stock server is present: use the gate itself,
   `keitora_live::server::gate::live_server(&RealLiveReads::new(&keitora_home, None, &vars)?)`
   (the same call `session_smoke.rs:405-417` `read_live_server` makes; `Ok(None)` = absent). On
   `Ok(Some(_))` take `LiveReadOnly::pane_list` as today and keep it as `live_before: Some(..)`;
   on `Ok(None)` skip it (`live`/`live_before` are `None`). An `Err` from the gate fails the start
   with `IsolationError::Live` (fail closed). The gate is the reference semantics for "is a stock
   server running"; `capture_live`'s stock slot mirrors its first two steps over `IsolationOs`
   because `Guards` is tested through that seam.
5. `guards.start()` (the flow above), server vars as in the next paragraph.
6. `teardown`: the stock pane diff runs only when `live_before` is `Some`.

*Server vars.* `PatchedSession::start` builds the server vars list as `fork_server_vars()` plus,
when the resolved scheduling policy is non-empty, `("KEITORA_SCHED", policy.csv())`, plus, when
the harness's own environment has `KEITORA_PERF_TRACE=1`, `("KEITORA_PERF_TRACE",
<isolated home>\perf-trace.txt)`. Decision on trace: `FORK_SERVER_VARS` (three switches, test at
`session.rs:~404` asserts `len() == 3` and `== "1"`) stays as is. `KEITORA_PERF_TRACE` is
opt-in and **takes a path** in the fork (`perf_flags.rs:12-13`: "`KEITORA_PERF_TRACE=<path>`"), so
the harness builds the path itself under the private home and never accepts an operator path.
`check_server_vars` (`isolation/rules.rs:146`) already allows any `KEITORA_PERF_*` name. For
`KEITORA_SCHED` add a `SCHED_VAR: &str = "KEITORA_SCHED"` const next to `PERF_VAR_PREFIX` and
allow it by exact name. `PatchedRun::teardown` (`patched.rs`) copies
`<home>\perf-trace.txt` to `<perf-out report stem>.fork-trace.txt` before the home is dropped,
when it exists.

*Same fix at the other call sites:*
- `tools/keitora-harness/src/drive.rs:230-239` (`pane_list`) and `:1096-1104` (the accounting):
  `pane_list` becomes `async fn pane_list(cx) -> Result<Option<Vec<PaneInfo>>, String>`, `None`
  when the gate says no stock server runs (same `live_server` call). The `before` read at
  `:1035-1045` keeps its `FAILED` on `Err` but accepts `Ok(None)`. The `live_accounting` JSON
  gets `"live_panes_before": null` etc. when both sides are `None`, and `"stock_absent": true`.
- `tools/keitora-harness/tests/separation.rs:137` (`live_target(&vars).expect(..).client()
  .pane_list()`): the `#[ignore]` test keeps its stock requirement (it starts an isolated stock
  herdr, so it needs one installed); only the doc line changes to say it needs a stock herdr.
  Decision: do **not** convert it.
- The test `the_live_server_must_stay_stock_herdr_with_a_fork_isolated` (`isolated/tests.rs:1384`)
  is rewritten (see tests).
- `isolated/mod.rs` header doc steps 3 and 8 describe `capture_live` as stock-only: rewrite them
  for the two optional servers.

**Real-home refusals stay as they are:** `.keitora`, `.herdr`, `KEITORA_HOME` and `real_homes`
(`crates/keitora-core/src/run/guard.rs`); `keitora-gpui-poc` stays in `APP_IDS`.

**Tests (unit, `isolated/tests.rs`, Windows-gated as the file already is).** `World` gains
managed marker files, a `managed_paths()` fixture and a `with_managed` switch; `paths()` takes
`live_exe: Some(LIVE_EXE.into())`.
- *Changed:* `capture_live_reads_markers_process_and_status` now asserts `stock: Some`, `managed:
  None` for the default world. `capture_live_refuses_bad_markers_processes_and_status`: the
  one-marker, mismatched-PID, non-herdr-image, reused-PID and wrong-socket cases still error; the
  "pid has exited" case now asserts `stock: None` (stale marker). `guards_refuse_the_installed_
  binary_and_live_homes` builds `LivePaths` with `Some`. `a_live_restart_during_start_aborts` and
  `teardown_reports_a_stuck_job_shared_state_changes_and_spares_the_live_pid` assert through
  `LiveServers`. `the_live_server_must_stay_stock_herdr_with_a_fork_isolated` is replaced by
  `a_stock_marker_must_name_stock_herdr_and_a_managed_marker_the_fork` (a stock marker whose
  process runs the fork image → `Err(Live)`; a managed marker whose process runs `herdr.exe` →
  `Err(Live)`).
- *New:*
  - `a_world_with_no_stock_herdr_captures_no_stock_server` (both stock markers absent, no live
    runner: `stock: None`, no runner call; `start()` completes and tears down clean).
  - `stock_markers_with_no_herdr_binary_fail_closed` (markers + live process, `live_runner =
    None` → `Err(Live)`).
  - `a_managed_server_is_recorded_from_markers_and_process_only` (managed markers + fork-image
    process → `managed: Some`, and the fake live runner saw no call for it).
  - `a_managed_server_that_restarts_or_appears_or_goes_fails_verify_and_teardown` (three cases
    through `servers_changes`: pid change, `None → Some`, `Some → None`).
  - `servers_changes_names_the_slot` (pure).
  - `an_isolated_pipe_equal_to_the_managed_pipe_is_refused`, `a_private_home_or_bin_under_the_
    managed_home_is_refused`, `a_private_home_holding_the_managed_home_is_refused`.
  - `teardown_never_kills_the_managed_pid` (fake process list shows the managed pid running the
    isolated binary name: message, not killed).
  - `live_leaks_tolerate_a_missing_live_config_dir` (root `NotFound` → empty) and
    `live_leaks_check_the_managed_app_dir` (a file naming the run id there → leak).
  - `shared_state_includes_the_managed_markers`.
  - `the_sched_var_is_a_server_var_and_other_keitora_vars_are_not` (`check_server_vars` accepts
    `KEITORA_SCHED`, still refuses `KEITORA_HOME`).
  - `the_trace_var_is_added_only_when_asked_and_points_into_the_private_home` (pure helper
    `fork_server_vars_with(sched: Option<&str>, trace_home: Option<&Path>)`).

**Assumption:** the fork writes the managed server's markers at `ServerPaths.api_socket` /
`client_socket` exactly as the stock one does (`<pid>:<unix nanos>`). `verify_start` already
relies on it for the private fork; the app's own adopt logic reads the same files
(`start_record.rs` is a *second* record and is not used here).

### 2. Retire the poc fork path

- **The default perf fork bin becomes** the pinned sidecar that `scripts/herdr-fork-build.py`
  writes (`<out>/sidecar/herdr/keitora-herdr[.exe]` with `conpty/` beside it, `out` defaulting to
  `<repo>/target/keitora-herdr/<build id>`, `herdr-fork-build.py:301`). That is the same binary the
  installer ships. New function in `tools/keitora-probe/src/lib.rs`, replacing `FORK_BUILD_DIR`:
  `pub fn sidecar_fork_bin() -> PathBuf` = repo root (two parents of `CARGO_MANIFEST_DIR`) `/
  target/keitora-herdr/<build_id>/sidecar/herdr/<BUNDLED_EXE_NAME>`.
  - `build_id` comes from the pin the app already compiles in: add
    `BundledBuild::build_id(&self) -> &str` in `crates/keitora-core/src/herdr_bundle.rs` (the text
    after the last `.` of `version`, since `version = "<base>-keitora.<build_id>"`), with a test
    that it equals the first 12 characters of the pin's commit. `keitora-probe` gains a
    `keitora-core` path dependency for this. `BUNDLED_EXE_NAME` (`herdr_bundle.rs`) is the cfg-aware
    file name.
  - **Override:** the flag is `--herdr-patched-bin` (harness `cli.rs`, perf `cli.rs`), **not**
    `--fork-bin`, and there is no env override (`KEITORA_HERDR_BIN` is the app's Run-settings
    knob, not read by perf). The flag still wins. A missing default says
    `no pinned keitora-herdr at <path>: run python scripts/herdr-fork-build.py`.
- **Sites that change:**
  - `tools/keitora-probe/src/lib.rs:20` (`FORK_BUILD_DIR` removed, `sidecar_fork_bin` added);
    `isolated/mod.rs:64` re-exports it instead of `FORK_BUILD_DIR`;
  - `tools/keitora-harness/src/isolated/session.rs:34-37` `default_fork_bin(vars)` →
    `default_fork_bin() -> PathBuf` (no env input); `tools/keitora-harness/src/patched.rs:24-27`
    (`patched_terminals`: `pin.unwrap_or_else(default_fork_bin)`; the "No LOCALAPPDATA" failure
    arm goes away) and its test at `session.rs:~392`;
  - `tools/keitora-perf/src/scale_home.rs:60-85` `resolve_fork_bin(flag, windows, localappdata,
    is_file)` → `resolve_fork_bin(flag, is_file)` using `sidecar_fork_bin()` on both Windows and
    Unix (it was Windows-only); the caller in `tools/keitora-perf/src/main.rs` `open_scale_home`
    stops passing `LOCALAPPDATA`; test assertion at `scale_home.rs:250` now expects the error to
    contain `target` and `herdr-fork-build.py`;
  - `tools/keitora-perf/README.md` (:98 and :262: the default-binary sentences).
- **`keitora-gpui-poc` stays in the protected lists:** `APP_IDS` (`run/guard.rs:24`),
  `keitora-test-home/src/rails.rs:41` and `herdr-fork-build.py`'s `refuse_live_home` (:107). It's
  a folder the old app left on disk, and it stays protected for as long as it exists. Only its use
  as a *source* goes away.
- **Tests:** `the_default_fork_bin_is_the_pinned_sidecar` (path ends with
  `target/keitora-herdr/<build_id>/sidecar/herdr/<BUNDLED_EXE_NAME>`, where the id is the pin's
  first 12 hex characters), `a_missing_default_names_the_build_script`,
  `the_flag_wins_over_the_default` (scale-home resolver), and the `BundledBuild::build_id` test.

### 3. Attribution

Before any tuning, add the missing zones and counters, then take loaded runs, both off and with
everything on.

**Zones** (names follow `keitora.<name>`, macro `keitora_probe_counters::zone!("…")`, which
covers the rest of its enclosing *block*; no-op unless built with `tracy`):
- `keitora.stream_reader_msg` in `keitora-stream/src/stream.rs` `Reader::run_link`
  (`:727`), as the first statement after `let msg = match link.recv() {..};` (`:739` area), so it
  covers lock acquisition plus apply for each received message, not the idle wait in `recv`.
- `keitora.input_handoff` in `tools/keitora-harness/src/drive.rs`, in the `release` closure
  (`:740-745`) as its first statement: covers one key's pane update on the UI side.
  (`inject::spawn`'s closure at `:757` just forwards over the channel; the zone belongs on the
  receiving side where the UI thread starts work.)

**Injector wake lateness: already exists.** `tools/keitora-probe/src/inject.rs:94` stamps
`Injected.late_ms`; `focus/probe.rs:229` passes it into `KeyRecord.inject_late_ms`
(`typing.rs:103`), and `typing.rs:460` emits it as the hop `injector_late` (ms) with p50/p95/p99/
max like any hop. No new stamp is added. Decision: the attribution tables read `injector_late`
and the `ui_read_to_presented` hop from the same reports.

**Lock-wait histograms** (new `Hist` slots in `crates/keitora-probe-counters/src/lib.rs`, declared
in the `slots!` block at `:111` alongside `WorkerQueueWait`):
- `StreamSendLockWait => "stream_send_lock_wait_us"`: time spent acquiring `Shared::state` in
  `ByteStream::send` (`stream.rs:1035`, the line `let mut st = self.shared.lock();`).
- `StreamReaderLockWait => "stream_reader_lock_wait_us"`: the same around the reader's lock in
  `run_link` (`:739`).
Each site reads the clock only when `keitora_probe_counters::ENABLED` is true (the crate's own
rule, `lib.rs:344`) and calls `keitora_probe_counters::record_us(Hist::…, micros)`.
`keitora-app/src/counters.rs` `snapshot_json` already iterates `Hist::ALL`, so the new keys appear
under `counters.hist.<name>.{n,mean,p50,p95,max}` with no further change. Tests that list names
change: `keitora-probe-counters/src/lib.rs:~675` (the `hists` array) and
`keitora-app/src/counters.rs:~174`. Add a stream test with a local `Registry` through the
`Probe` trait: `send_records_its_lock_wait_when_probing` and
`the_reader_records_its_lock_wait_per_message` (using the stream's existing fake `Link`).
The loaded suites gain info metrics `counters.hist.stream_send_lock_wait_us.p95` and
`counters.hist.stream_reader_lock_wait_us.p95` (`suites.rs:~1354`, next to the existing
`counters.hist.pump_visible_us.p95`).

**Fork-side evidence** (isolated redraw run only): `KEITORA_PERF_TRACE=1` in the harness's
environment (Section 1) gives the fork's own QPC-stamped input/pty/render events. They line up
with the harness `t0` because both read `QueryPerformanceCounter`.

**The runs** (all on a quiet machine, `--confirm-quiet` statement by a person, Windows, release
builds). Build: `ZTRACING=1 cargo build --release -p keitora-harness --features perf,tracy` (per
`tools/keitora-perf/README.md` "Tracy zones"; the perf runner takes the app from `--app`).
1. (no herdr, no agent: pure app scheduling) `keitora-perf --load cpu:2xcores --confirm-quiet --only focus-typing-mock-loaded --runs 5
   --warmup 1 --mitigations off`, then the same with `--mitigations on` (before the sched crate
   exists this is just the baseline; after it, run both). With Tracy connected for one run of each.
2. (adds the fork server + agent) `keitora-perf --live isolated-patched --load cpu:2xcores --confirm-quiet --only
   focus-typing-isolated-redraw-loaded --runs 5 --warmup 1 --mitigations off`, then `on`, with
   `KEITORA_PERF_TRACE=1` set for one run of each.
3. Both again under `--load mixed --load-scratch <empty folder>` (reported only; informs build
   demotion).
Attribution runs happen **before** the policy is written for the first pass (`--mitigations`
does not exist yet; use the harness unmodified plus the new zones/counters), and the same two
commands are repeated at the end with `--mitigations compare`.

**Output:** `plans/0238-typing-under-load/attribution.md`, with exactly these sections:
1. *Method*: commit, machine (CPU model, logical cores), commands run, build features.
2. *Hops table*, one row per (profile, mitigations, suite, hop) in the shape of
   `plans/0237-perf-baseline-at-scale/results.md` "Loaded results":
   `| Profile | Mitigations | Suite | Hop | p50 | p95 | p99 | max | over 16.7 ms | over 33 ms | over 100 ms |`
   for hops `t0_to_painted`, `ui_read_to_presented`, `injector_late`, and for the isolated suite
   `stdin_to_echo_frame`.
3. *Waits table*: `| Mitigations | stream_send_lock_wait p95/max | stream_reader_lock_wait p95/max |
   injector_late p99 | Tracy: longest runnable-but-not-running gap per thread |`. (Tracy cells come
   from the GUI; see Assumption.)
4. *Verdict*: one line per thread (UI, stream reader, stream writer, stream pipe, fork server,
   injector) saying `waits`/`does not wait`, naming the evidence row, and a final line
   `default set: <names>` and `UI level: ABOVE_NORMAL|HIGHEST`.
**Decision rule** for section 4: a mitigation stays in the default set only if its `on` row
beats `off` on `t0_to_painted` p99 by ≥ 10% in a pair with no new over-100 ms samples. The UI
thread goes to `HIGHEST` only if the UI thread is the one with the longest wait **and**
`ABOVE_NORMAL` alone misses the 16.7 ms target. `mmcss` enters the default set only if it beats
the plain default set by ≥ 10% p99 with `injector_late` and `ui_read_to_presented` unchanged.

**The injector thread is boosted under both off and on** (it's harness, not product), so the
comparison measures only the app. It is **not** boosted today (checked: no `SetThreadPriority`
anywhere in `tools/` or `crates/`). Decision: `keitora_probe::inject::spawn`
(`inject.rs:330`) calls `keitora_sched::boost_injector()` first thing in its thread closure; the
function ignores the global policy (Section 4). `keitora-probe` gains a `keitora-sched` path dep.

- **Assumption:** the Tracy GUI (0.11.x, `README.md` "Tracy zones") needs a person; the
  `attribution.md` verdict must be derivable from the counters, `injector_late` and the fork trace
  alone when the Tracy cells are left `n/a`.

### 4. `SchedulingPolicy` (`crates/keitora-sched`)

New workspace member `crates/keitora-sched` (add to the root `Cargo.toml` `members`, after
`keitora-probe-counters`). `[dependencies]`: `[target.'cfg(windows)'.dependencies] windows-sys =
{ version = "0.61", features = ["Win32_Foundation", "Win32_System_Threading"] }`;
`[target.'cfg(unix)'.dependencies] libc = "0.2"`. `[lints] workspace = true`. No other deps.

**Public API (all in `lib.rs`; Decision: exactly these items):**

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Mitigation { NoEcoQos, ProcClass, HotThreads, Mmcss }
impl Mitigation {
    pub const ALL: [Mitigation; 4];                 // declaration order = canonical order
    pub const fn name(self) -> &'static str;        // "no-ecoqos" "proc-class" "hot-threads" "mmcss"
    pub fn parse(s: &str) -> Option<Mitigation>;    // exact, lowercase
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy(u8);                              // bit i = Mitigation::ALL[i]
impl Policy {
    pub const fn off() -> Policy;                   // no bits
    pub const fn default_on() -> Policy;            // NoEcoQos | ProcClass | HotThreads
    pub fn with(self, m: Mitigation) -> Policy;
    pub fn contains(self, m: Mitigation) -> bool;
    pub fn is_off(self) -> bool;
    pub fn names(self) -> Vec<&'static str>;        // canonical order
    pub fn csv(self) -> String;                     // names joined by "," ("" when off)
    pub fn label(self) -> String;                   // "off" when off, else csv()
    pub fn parse_list(s: &str) -> Result<Policy, ParseError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError { Empty, UnknownName(String), EmptyItem, ReservedWord(String) }

pub enum Setting { On, Off, Names(Policy) }         // the parsed KEITORA_SCHEDULING knob
pub fn parse_knob(s: &str) -> Result<Setting, ParseError>;
pub fn resolve(knob: Option<&str>, setting: Option<bool>, default: Policy)
    -> (Policy, Option<ParseError>);                // precedence knob > setting > default

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role { Ui, StreamIo, Server, Injector }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why { Denied, Failed(i32) }                // Denied: EPERM/EACCES/ERROR_ACCESS_DENIED
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status { Applied, NotApplicable, Unsupported(Why) }
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Outcome(pub Vec<(Mitigation, Status)>);  // one entry per mitigation in the policy

pub fn set_policy(p: Policy) -> bool;               // OnceLock; false when already set (first wins)
pub fn policy() -> Policy;                          // Policy::off() until set_policy ran
pub fn apply_to_process() -> Outcome;               // process-level steps of policy()
pub fn boost_current_thread(role: Role) -> Outcome; // thread-level steps of policy() for role
pub fn boost_injector() -> Outcome;                 // harness only; ignores policy()
pub fn server_env() -> Option<(&'static str, String)>; // Some(("KEITORA_SCHED", csv)) unless off
pub fn applied() -> Vec<String>;                    // "name=applied|n/a|denied|failed(<code>)", all calls so far
```

**Strings (Decision).**
- `KEITORA_SCHEDULING` (app, `parse_knob`): trimmed, ASCII case-insensitive. `on`, `1`, `true`,
  `yes` → `Setting::On` (default set); `off`, `0`, `false`, `no` → `Setting::Off`; otherwise a
  comma list of mitigation names → `Setting::Names`. In a list, items are trimmed; duplicates are
  merged; an empty item (`a,,b`, trailing comma) → `EmptyItem`; an unknown name → `UnknownName`;
  `on`/`off`/… inside a list → `ReservedWord`; an all-blank string → `Empty`. An **unset** or
  empty variable means "no knob". An invalid knob is **ignored with one `eprintln!`**
  (`keitora-app: KEITORA_SCHEDULING=… ignored: …`) and resolution continues with the setting,
  then the default.
- `KEITORA_SCHED` (server, `Policy::parse_list`): comma list only (no `on`/`off` words). Unset or
  blank = off. Invalid → whole value ignored, server logs one `warn` and stays off. The app only
  ever writes `Policy::csv()`, which is canonical and valid.
- **Precedence:** `resolve` = knob (if present and valid) > the stored setting (`Some(true)` →
  `default`, `Some(false)` → `off`) > `default`. The app passes `Policy::default_on()` as
  `default` for a run with homes and `Policy::off()` for a run without (the demo, screenshots and
  perf runs), so existing baselines never change by accident. `--mitigations` (Section 6)
  overrides the knob by setting it.
- `Policy::label()` is what reports and the perf check compare (`off`, or `a,b,c`).

**Per-OS calls (Decision; the table is a pure function so it is testable on any host).**
Internal `enum Step` and two planners:
`plan_process(policy, TargetOs) -> Vec<(Mitigation, Step)>` and
`plan_thread(policy, role, TargetOs) -> Vec<(Mitigation, Step)>`, `TargetOs ∈ {Windows, Macos,
Linux}`. Real code calls them with the compile-time OS; tests call them with all three.
`trait Os { fn run(&self, step: Step) -> Status; }`: the real impl per `#[cfg]` in
`os/{windows,macos,linux}.rs`, a recording fake in tests. A planned step that is not applicable
on the OS or role is **not planned**; its mitigation reports `Status::NotApplicable`.

Named mitigations, each its own switch so perf can split the gain:

| Mitigation | Windows (kernel32 via `windows-sys`) | macOS (`libc`) | Linux (`libc`) |
|---|---|---|---|
| `no-ecoqos` process | `SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 }, size_of)` | n/a | n/a |
| `no-ecoqos` thread (roles Ui, StreamIo, Server, Injector) | `SetThreadInformation(GetCurrentThread(), ThreadPowerThrottling, &THREAD_POWER_THROTTLING_STATE { Version: THREAD_POWER_THROTTLING_CURRENT_VERSION, ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 }, size_of)` | n/a | n/a |
| `proc-class` | `SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS)` | role Server only: `pthread_set_qos_class_self_np(QOS_CLASS_USER_INITIATED, 0)` on the server's init thread (threads it creates afterwards inherit the QoS) | `setpriority(PRIO_PROCESS, 0, -5)` on the calling thread during `apply_to_process` (Linux applies `who = 0` to the calling thread only, so it covers the threads created afterwards; threads that already exist are untouched) |
| `hot-threads` | roles Ui, StreamIo, Server: `SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL)`; Ui uses `UI_LEVEL` (`ABOVE_NORMAL`, flipped to `HIGHEST` only by the attribution verdict); Injector: `THREAD_PRIORITY_HIGHEST` | roles StreamIo and Injector: `pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0)`; Ui n/a (main thread is already user-interactive); Server n/a (covered by `proc-class`) | roles Ui, StreamIo, Server, Injector: `setpriority(PRIO_PROCESS, gettid() as id_t, -5)` |
| `mmcss` (experiment, off by default) | roles Ui, StreamIo, Server (the input/echo threads; the echo path crosses the server): `AvSetMmThreadCharacteristicsW(w!("Games"), &mut task_index)` (UTF-16 `"Games\0"`, a local `u32` index); the returned handle must be non-null; never reverted (the thread's end ends it) | n/a | n/a |

- `apply_to_process()` plans `no-ecoqos` process and `proc-class` for the current OS. The app
  and the fork call it **once, before any other thread exists** (see boot below), so Linux's
  per-thread nice and macOS's thread QoS reach the threads created later.
- `boost_current_thread(role)` plans the thread-level steps for `role`. It never changes the
  process. `boost_injector()` plans, ignoring the policy, `no-ecoqos` thread + `hot-threads` for
  `Role::Injector` only (Windows: HIGHEST + execution-speed throttle off; macOS:
  USER_INTERACTIVE; Linux: nice −5 if permitted).
- **What "if permitted" means (Decision).** Any call that fails is `Status::Unsupported(Why)`,
  never an error and never a panic. On unix `Why::Denied` is `errno` `EPERM` or `EACCES` (a
  non-root Linux user can't lower nice because `RLIMIT_NICE` is 0, so on a stock Linux box
  `proc-class` and `hot-threads` report `Denied`); on Windows `Denied` is
  `ERROR_ACCESS_DENIED`; anything else is `Why::Failed(code)` (errno / `GetLastError`). Each
  distinct `(Mitigation, Why-kind)` is `eprintln!`-ed **once per process**
  (`keitora-sched: <name> unsupported: <why>`), guarded by a static bitset. A Linux errno read
  clears `errno` first (`getpriority` can return −1 legitimately); the `which` argument is cast
  with `as _` (its type differs between glibc and musl).
- **Off means untouched.** With `Policy::off()` the planners return no steps, so nothing is set
  and nothing is restored; the OS defaults stand. `policy()` before `set_policy` is `off()`, so a
  binary that never sets a policy (a test, the CLI) never changes priorities.
- **Roles use (Decision):** `Role::Ui` (the GPUI main thread), `Role::StreamIo` (the three stream
  threads named below), `Role::Server` (fork only), `Role::Injector` (harness only).

**Where it is called:**
- **Boot** (`crates/keitora-app/src/boot.rs`, `run_app` at :322). Decision: at the very top of
  `run_app`, right after `let Launch { .. } = launch;` (:333-338) and before `first_run::at_start`
  (:347) and `shell::home::start` (:358), because the home start may spawn the managed server and
  must already see the policy. Steps: (1) read the setting: when `settings.homes` is `Some`, a
  `StateFile::at(data_dir.dir()/state_file::LIVE_FILE_NAME).load_prioritize_typing_stored()`
  (`Option<bool>`; `None` = key absent) — the state file the shell uses for a run on a home
  (`shell/mod.rs:127-128`); (2) `let (policy, err) = keitora_sched::resolve(settings.knobs.
  scheduling.as_deref(), stored, if homes { Policy::default_on() } else { Policy::off() })`;
  (3) `keitora_sched::set_policy(policy)`; (4) `apply_to_process()`; (5)
  `boost_current_thread(Role::Ui)`; (6) log `keitora-app: scheduling: <label> [<applied()>]`
  once to stderr. `run_start_failure` (:927) needs no boost (it returns before this runs only on
  the failure path; the policy is set already, harmless). The harness enters through `run_app`
  too (`tools/keitora-harness/src/main.rs:77`), so perf runs get the same path.
- **Stream threads:** `keitora-stream` gains the dependency `keitora-sched = { path =
  "../keitora-sched" }` (a leaf, like `keitora-probe-counters`) and nothing else new. Each of
  `keitora-stream-writer` and `keitora-stream-reader` (`stream.rs:924-937`), and the
  `keitora-stream-pipe` runtime thread (`pipe/windows.rs:46`, the closure at :48), calls
  `keitora_sched::boost_current_thread(Role::StreamIo)` as the first statement of its closure
  (the result is dropped; the once-per-process log covers failures).
  **Assumption:** no other thread on the key-to-echo path exists in the app (checked the three
  named spawn sites; the harness `injector` is separate).
- **The fork server** gets `KEITORA_SCHED=<csv>` at spawn: `Server::server_command`
  (`keitora-live/src/server/lifecycle.rs:652`) passes
  `server_command(&self.env, &extra)` where `extra` is
  `keitora_sched::server_env().into_iter().map(|(k, v)| (k.to_string(), OsString::from(v)))`.
  `keitora-live` gains the `keitora-sched` dependency. The shared `server_command`
  (`isolation/rules.rs:164`) already applies server vars after `HerdrEnv::apply`, and
  `check_server_vars` (:146) now allows `KEITORA_SCHED` (Section 1), so the managed path (passes
  `&[]` today) and the private path (`PatchedSession::start`) both work. The managed server's
  env drops inherited `KEITORA_*` variables (`is_scrubbed`, `lifecycle.rs:~305`), so an app-level
  `KEITORA_SCHEDULING` or a stale `KEITORA_SCHED` never leaks to it: **off really sends nothing**.
- **Fork module** `src/sched.rs` in `D:/repos/keitora-herdr` (Section 7).

**Tests (`keitora-sched`, `#[cfg(test)]`):**
- `mitigation_names_and_order_are_the_contract` (the literal four names in order; this literal is
  duplicated in the fork's test).
- `parse_list_accepts_names_merges_duplicates_and_orders_canonically` (`"hot-threads, no-ecoqos,
  hot-threads"` → csv `no-ecoqos,hot-threads`), `parse_list_rejects_unknown_empty_item_and_
  reserved_words`, `csv_and_label_of_off_and_default`.
- `knob_words_map_to_on_off_and_lists_case_insensitively`, `an_invalid_knob_falls_back_to_the_
  setting_then_the_default` (through `resolve`), `the_knob_beats_the_setting_which_beats_the_
  default` (table of the eight combinations), `an_empty_knob_is_no_knob`.
- `off_plans_no_steps_on_any_os` and `off_calls_nothing_on_the_fake_os`.
- `plan_process_per_os` and `plan_thread_per_role_per_os` (each cell of the table above, for all
  three `TargetOs`, plus the n/a cells yielding `NotApplicable`), `ui_level_is_above_normal_by_
  default`.
- `an_os_refusal_is_unsupported_never_an_error` (fake returns `Denied`/`Failed(5)`: `Outcome`
  carries them, no panic) and `denied_is_logged_once_per_kind` (the once-bitset).
- `policy_is_off_until_set_and_first_set_wins`.
- `boost_injector_ignores_the_policy`.
- `server_env_is_none_for_off_and_canonical_csv_otherwise`.
- Real-call smoke (`#[test]`, current OS only, **thread-level only**): spawn a thread, record its
  priority/QoS/nice (`GetThreadPriority` / `pthread_get_qos_class_np` / `getpriority`), call
  `boost_current_thread(Role::StreamIo)` under a locally constructed policy through the `Os`
  seam (not the global), assert `Applied` (or, on Linux/macOS, `Unsupported(Denied)`), read it
  back, restore the original value, join. It never touches the process class.

**Tests elsewhere in this unit:** `keitora-stream`: `stream_threads_ask_for_a_boost_with_their_
role` is **not** added (it would need a seam in the stream for no gain); the real-call smoke and
the perf runs cover it. `keitora-live`: `a_managed_server_command_carries_the_sched_set_when_on`
and `…_carries_nothing_when_off` (build the command, read its env; `keitora_sched::set_policy`
is a `OnceLock`, so these tests call a `server_command_with(extra)` helper instead of the
global).

### 5. Rollout switch

- **The setting:** key `PRIORITIZE_TYPING_KEY: &str = "performance.prioritize_typing"` in
  `crates/keitora-app/src/state_file.rs` (beside `AUTO_CHECK_KEY` at :41, same dotted style as
  `"updates.auto_check"` and `"terminal.send_f6"`), with
  `load_prioritize_typing(&self) -> bool` (default `true`; via `load_bool`, :153 pattern) and
  `load_prioritize_typing_stored(&self) -> Option<bool>` (reads `read_value()` and returns `None`
  when the key is absent or not a bool; used by boot) and
  `save_prioritize_typing(&self, on: bool) -> io::Result<()>` (`save_key`, :158 pattern). The
  module doc comment at the top lists the keys: add this one. It is per machine, so it stays in
  the local state file, not in the backend's user settings.
- **The drawer row:** a new `PerformanceSection` in a new file
  `crates/keitora-app/src/settings/performance.rs`, a direct copy of `UpdatesSection`'s pattern
  (`settings/updates.rs`): struct with `state: StateFile`, `value: bool`, `stops: Stops`;
  `new(state, cx)` reads `load_prioritize_typing()`; `toggle` calls
  `flip_switch(&mut self.value, |on| state.save_prioritize_typing(on), cx)`; `render` builds
  `section(ids::SETTINGS_PERFORMANCE)` with `section_title(.., "Performance", &t)`, then
  `labeled_row("Prioritize typing responsiveness", switch(ids::SETTINGS_PERFORMANCE_PRIORITIZE,
  "Prioritize typing responsiveness", self.value, &mut self.stops, cx).on_click(on(&me, |s, cx|
  s.toggle(cx))), &t)`, then the note line (11 px, `t.tx2`, `ids::SETTINGS_PERFORMANCE_NOTE`):
  **`Takes effect the next time Keitora starts. The terminal server applies it when it next
  restarts.`** Constants `TITLE = "Performance"`, `PRIORITIZE = "Prioritize typing
  responsiveness"`, `NOTE`.
  Wiring in `settings/mod.rs`: `mod performance; use performance::PerformanceSection;`, a field
  `performance: Entity<PerformanceSection>` (after `updates`, :186), built in `SettingsDrawer::new`
  at :237 as `cx.new(|cx| PerformanceSection::new(state.clone(), cx))` **before** `state` is moved
  into `UpdatesSection` (so `state.clone()` for both), and pushed at :644 as
  `sections.push(divided(false, self.performance.clone(), &t).into_any_element());` between
  `updates` and `agents`. New ids in `crates/keitora-app/src/ids.rs` after `SETTINGS_UPDATES_STATUS`
  (:496): `SETTINGS_PERFORMANCE = "settings-performance"`, `SETTINGS_PERFORMANCE_PRIORITIZE =
  "settings-performance-prioritize"`, `SETTINGS_PERFORMANCE_NOTE = "settings-performance-note"`.
  **Assumption:** `flip_switch`, `switch`, `labeled_row`, `line`, `panel`, `section`,
  `section_title` and `Stops` are the helpers re-exported from `settings/mod.rs` that
  `updates.rs` imports (checked: `use super::{flip_switch, labeled_row, line, panel, section,
  section_title, switch, Stops}`).
- **The env var:** `KEITORA_SCHEDULING`. Add `pub const SCHEDULING: &str = "KEITORA_SCHEDULING";`
  to `crates/keitora-core/src/run/env_names.rs` (beside `A11Y` etc.), a field `pub scheduling:
  Option<String>` to `Knobs` (`run/mod.rs:190`, the other knobs are raw strings the same way) and
  `scheduling: text(env_names::SCHEDULING)` in `Knobs::from_env`. It wins over the setting, for
  triage and for perf.
- **One mapping from switch to names** is `keitora_sched::resolve` (Section 4): `on` = the
  default set (`no-ecoqos`, `proc-class`, `hot-threads`; `mmcss` only if attribution adds it), `off`
  = none, a list = exactly those names. The Settings boolean maps to `on`/`off`. The app resolves
  once at boot and `keitora_sched::server_env()` hands the same csv to the server, so app and
  server always match.
- The app logs the applied set at boot (`Applied`/`NotApplicable`/`Unsupported` per mitigation,
  `keitora_sched::applied()`).

**Tests:**
- `state_file.rs`: `the_prioritize_typing_key_defaults_on_and_reads_a_bool_only` (no file, `false`,
  `"no"` string → default `true`), `the_stored_reader_distinguishes_absent_from_false`,
  `the_prioritize_typing_toggle_writes_its_key_and_keeps_the_rest` (mirrors the auto-check tests
  at :389-411).
- `focus/tests/` (next to `daemon_updates.rs`): `the_performance_toggle_writes_the_state_file`
  (mirror of `the_auto_check_toggle_writes_the_state_file`, :322: opens the drawer on
  `StateFile::at(file)`, shows the row on, clicks `ids::SETTINGS_PERFORMANCE_PRIORITIZE`,
  asserts `v["performance.prioritize_typing"] == false` and `r.actions().is_empty()`) and
  `the_performance_note_says_when_it_takes_effect` (text present). `settings_a11y.rs:166`'s
  list of switches named by their rows gains the new switch.
- `keitora-core`: `knobs_read_the_scheduling_variable` (a raw string, absent when unset).
- `boot.rs`: the resolve step is `keitora_sched::resolve`, already covered; add
  `a_run_without_homes_resolves_off_unless_the_knob_says_otherwise` as a pure helper test
  (`fn boot_policy(homes: bool, knob: Option<&str>, stored: Option<bool>) -> Policy`).

### 6. Perf `--mitigations`

**Keitora-perf CLI grammar** (`tools/keitora-perf/src/cli.rs`, a new clap field next to `load`
at :89-92):
```
--mitigations <SPEC>      SPEC := off | on | compare | compare-each | NAME(,NAME)*
                          NAME := no-ecoqos | proc-class | hot-threads | mmcss
```
- Parsed into `Options.mitigations: Option<MitigationSpec>` with `enum MitigationSpec { Off, On,
  Names(Policy), Compare }` (`keitora-perf` gains a `keitora-sched` dep for the names and
  `Policy::parse_list`). Case-insensitive for `off`/`on`/`compare`; names exact.
- **Valid only with `--load`**: without it, `invalid("--mitigations goes with --load")` (the same
  shape as the existing `--loadgen goes with --load` refusal at :260-267; add to that list). It
  is refused for `--live scale-home` (already refused by `--load`). An invalid SPEC is a clap
  value error (exit 2) naming the bad token.
- **Default when absent:** the runner passes nothing to the harness; the app resolves `off` (no
  homes ⇒ default `off`, Section 4), so every existing loaded suite and number is unchanged.

**How `compare` pairs runs** (`tools/keitora-perf/src/main.rs`; no change to the round-robin
loop at `measure`, :270-290). Decision: `compare` is an **expansion of the suite list**, done in
`run()` right after `select(opts)`: each selected loaded suite `S` becomes two suites,
`S@off` then `S@on`, adjacent in the list. Because `measure` loops `for round { for s in suites
}`, each round runs `S@off` immediately followed by `S@on`, so the pair shares the same drift
window. Repeats of both are interleaved with other suites exactly as today.
- **`compare-each`** (per-named-mitigation pairing, so the gain can be split): each selected
  loaded suite `S` becomes `S@off` followed by one `S@<name>` per mitigation (`no-ecoqos`,
  `proc-class`, `hot-threads`, `mmcss`), each run with exactly that one name. Same adjacency
  rule as `compare`. Like `compare`, it is a runner-only value the harness parser refuses.
  Test: `compare_each_expands_off_plus_one_suite_per_name`.
- New function `suites::with_mitigations(suite: &Suite, label: &str, rename: bool) -> Suite`,
  modelled on `with_load_label` (`suites.rs:1415`): appends `--mitigations <spec>` to `args`
  (where `<spec>` is `off`, `on`, or the csv; the harness takes the spec, Section below), pushes
  `Check::Eq("env.mitigations", json!(label))`, and when `rename` is true sets `name` to the
  `&'static str` produced by `Box::leak(format!("{}@{label}", suite.name).into_boxed_str())`
  (the runner is a short-lived process; a handful of leaked names is fine, and `Reports` and the
  output folder `out/<suite.name>` key on the name). `label` is `Policy::label()` of the spec, so
  `on` → `no-ecoqos,proc-class,hot-threads` (the default set). For a single spec
  (`off`/`on`/names) `rename` is false: the name is unchanged and only the arg and check are added.
- Any code that matches suite names against `LOADED_SUITES` (`suites.rs:1981` test,
  `cli.rs:833` test) is on the base list, before expansion; the expanded list is only used by
  `measure`/`judge_all`. Add `fn base_name(&str) -> &str` (strips a trailing `@…`) and use it where
  `load::needs_machine_check`/`load::baselined` look at names (check each: they take `&[Suite]`
  and use `class`, not names, today).
- `run_one` (:66) is unchanged: it calls `with_load_label(suite, profile)` on top of the already
  mitigated suite.

**The harness side.**
- `perf typing` gains `--mitigations <SPEC>` (`tools/keitora-harness/src/cli.rs`, next to
  `--load-label` at :1403-1406; add `mitigations: Option<String>` to `Options` near :462 and a
  value parser `mitigations_spec` that accepts exactly `off|on|NAME(,NAME)*`, **not** `compare`).
  `cli::run_settings` (`cli.rs:~925`) copies it into `RunSettings.knobs.scheduling` (so it beats
  the environment's `KEITORA_SCHEDULING`) before `run_app`. **This is the "env var handed to the
  app":** the harness *is* the app process, so no env var crosses a process boundary; the flag
  sets the same `Knobs.scheduling` the env var feeds. Decision: no other env var is introduced.
- The private fork server gets `KEITORA_SCHED` through `PatchedSession::start`'s server vars
  (Section 1) from the same resolved `keitora_sched::server_env()`.
- **`typing_env`** (`drive.rs:841`) records `env.mitigations = keitora_sched::policy().label()`
  and `env.mitigations_applied = keitora_sched::applied()` (array of strings). Both always,
  also when no flag was given (`"off"`).
- **Rows** are keyed per mitigation label through the renamed suite (`S@off`, `S@on`) and the
  `env.mitigations` check; `render()` prints the suite name, so the pair appears as two rows.
- **Loaded rows stay report-only.** The budgets (`LOADED_P99_BUDGET_MS = 50` / `MAX = 150`,
  `suites.rs:~1320`) are unchanged; the achieved numbers are recorded in the findings doc.

**Tests:**
- `cli.rs`: `mitigations_parse_off_on_compare_and_name_lists`, `mitigations_refuse_an_unknown_name_
  and_empty_items`, `mitigations_without_load_are_refused` (error ends with `goes with --load`),
  `mitigations_compare_is_not_a_harness_value` (harness parser).
- `suites.rs`: `with_mitigations_adds_the_arg_and_the_env_check`, `compare_expands_each_loaded_
  suite_into_an_adjacent_off_on_pair` (names `S@off`, `S@on`, order), `a_single_spec_keeps_the_
  suite_name`, `the_on_label_is_the_default_set_csv`.
- `drive.rs`: `typing_env_records_the_mitigations_label_and_applied` (pure helper over a
  `Policy` and an `applied` list).
- `main.rs`: `compare_runs_off_then_on_in_every_round` (over the fake runner the existing
  `measure` tests use, if one exists; otherwise assert on the expanded suite list order only).

### 7. Fork side (`D:/repos/keitora-herdr`, a separate repo, its own commit)

- **Module:** `src/sched.rs`, `mod sched;` added in `src/main.rs` after `mod platform;`. File
  header comment `// Modified by Keitora (keitora-herdr, a fork of herdr v0.9.5): scheduling
  mitigations for the latency path.` like the other modified files. It contains `Mitigation`
  (same four names), `Policy::parse_list` (same grammar as Section 4: comma list, trimmed,
  deduped, canonical order, unknown/empty-item → whole value rejected), and
  `pub(crate) fn init_server()` which reads `KEITORA_SCHED` once, and on `Ok(policy)` applies
  `proc-class` and the process-level `no-ecoqos` (same Windows calls as Section 4; macOS/Linux
  per the table) and then boosts the **calling thread** as `Role::Server`; it stores the policy
  in a `OnceLock` for `on_worker_thread_start`.
- **Where it is called:** `src/server/headless/bootstrap.rs:6`, directly after
  `crate::perf_flags::init_server();`, add `crate::sched::init_server();` (both run before any
  runtime thread exists). The two runtime builders (`bootstrap.rs:56` and `:157`,
  `tokio::runtime::Builder::new_multi_thread().enable_all()`) each add
  `.on_thread_start(crate::sched::on_worker_thread_start)`, which calls the thread-level steps
  for `Role::Server` (Windows priorities are per thread and not inherited; the hook also covers
  tokio's blocking pool). Logging uses the fork's existing `tracing` (`info!` for the applied set,
  `warn!` for an invalid value or a denied step, once each).
- **Assumption:** the pty reader/writer threads (`src/pty/actor.rs`, `actor/unix.rs:433`) are
  spawned from tokio workers or the init thread, so macOS QoS and Linux nice (which new threads
  inherit) reach them; on Windows ConPTY I/O runs on tokio's pool, which `on_thread_start`
  covers. If a trace shows an unboosted Windows pty thread, boost it explicitly with
  `crate::sched::boost_current_thread` at its spawn.
- **Contract test** in `src/sched.rs` `#[cfg(test)]`: `mitigation_names_and_env_format_are_the_
  contract` asserts `["no-ecoqos","proc-class","hot-threads","mmcss"]` in that order and that
  `parse_list("hot-threads,no-ecoqos")` has csv `no-ecoqos,hot-threads` and that `"on"`, `"off"`,
  `"a,,b"` and `"bogus"` are rejected. Further fork tests: `blank_or_unset_is_off`,
  `a_planned_step_is_listed_per_os_and_role` (same table as the keitora side, in miniature: the
  Windows `proc-class` and `no-ecoqos` rows and the Linux `proc-class` row), `a_real_thread_boost_
  applies_or_is_denied_and_restores` (thread-level smoke like Section 4). Run the **full fork
  suite** with `NoDefaultCurrentDirectoryInExePath=1`, HERDR_* stripped (memory notes: fork test
  env), never against a live server.
- **Commit and pin bump procedure** (the fork repo's `AGENTS.md`: lowercase conventional commit,
  no emojis, **no AI co-author trailer**): (1) commit in the fork, e.g. `feat(sched): opt-in
  scheduling mitigations for the server latency path`; the person pushes it to
  `https://github.com/rudoi/keitora-herdr.git` (the pin's `repo`). (2) In this repo edit
  `scripts/herdr-fork.json`: `commit` = the new full 40-character lowercase hex hash;
  `build_id` = its first 12 characters; `version` = `0.9.5-keitora.<build_id>` (`base_version`
  `0.9.5` and `build_channel` `keitora` unchanged); `protocol` unchanged (22; the change adds no
  protocol messages; if the fork's protocol constant changed for another reason, copy it).
  Validators that must pass: `load_pin` in `scripts/herdr-fork-build.py:87-96` (hash is 40 lower
  hex; `build_id == commit[:12]`; `version == f"{base_version}-{build_channel}.{build_id}"`);
  `parse_pin` in `crates/keitora-core/src/herdr_bundle.rs` (the same three checks, run at compile
  time of every crate that calls `expected()` and by its tests); the pin-reading tests in
  `tools/keitora-bundle/src/plan/tests.rs:555,659,671`. (3) Rebuild the sidecar:
  `python scripts/herdr-fork-build.py` (add `--fork D:/repos/keitora-herdr` to use the local
  checkout, which must contain the pinned commit); it runs `check_version(exe, pin["version"])`
  against the built exe. (4) The new default perf bin (Section 2) now resolves to
  `target/keitora-herdr/<new build id>/sidecar/herdr/keitora-herdr.exe`.
  **Land the fork commit first**; a pin pointing at an unpushed commit breaks
  `herdr-fork-build.py` for everyone.

## Dependencies

- `scripts/herdr-fork-build.py` output exists locally for the **pinned build** (after the bump),
  for the isolated suites and the new default bin.
- **A keitora-herdr fork change:** `src/sched.rs` plus the `init_server` hook and the runtime
  `on_thread_start` hooks (no dependency on this repo). It is committed in the fork per its own
  AGENTS.md (no AI co-author trailer), and the pin in `scripts/herdr-fork.json` gets bumped.
- Tracy build (`keitora-harness/tracy`, `ZTRACING=1`) and the Tracy 0.11.x GUI for attribution.
- New workspace crate `keitora-sched`; new path deps: `keitora-stream`, `keitora-live`,
  `keitora-app`, `keitora-probe`, `keitora-perf` → `keitora-sched`; `keitora-probe` →
  `keitora-core`. `docs/architecture.md` crate map: add `keitora-sched` and
  `keitora-probe-counters`.
- **Cross-OS compile check:** `scripts/cross-check` (the existing macOS/Linux cross-check)
  compiles the macOS and Linux backends; run it before landing.

## Risks

- **ABOVE_NORMAL starving the machine.** The bounded classes are chosen to avoid it, and there's
  never realtime/TIME_CRITICAL. The UI goes to HIGHEST only if attribution shows the UI thread
  itself is the waiter (Section 3's rule).
- **Priority inversion** on the shared `ByteStream` mutex can cap the gain. Attribution measures
  it (the two lock-wait histograms); the fix is task 252.
- **The mock loaded suite's 2× spinners are normal priority.** Real build tools sometimes run
  below normal, so gains may differ in the field. The mixed-load run is reported, not gated.
- **Children don't inherit ABOVE_NORMAL on Windows** (only IDLE/BELOW_NORMAL inherit), so agents
  are unaffected. That's intended for this task, since the agent boost is a follow-up.
- **A detached managed server keeps its boosted class after the app exits.** That's acceptable: it
  is Keitora's terminal server. Turning the setting off takes effect on its next restart.
- **Fork pin bump** couples this branch to a fork commit; land the fork change first.
- **Two copies of the mitigation code** (keitora-sched and the fork's module) can drift. The
  name-contract tests on both sides catch name drift; perf runs catch behaviour drift.
- **The guard now protects a server it never calls.** The managed identity is read from markers
  and process facts only. A server that is up but has deleted its markers looks `None`; that is
  the same blind spot the stock gate accepts, and `shared_state` now also compares the managed
  marker files so a rewrite is caught.
- **A new live-server slot widens `Guards`' API.** Mitigated by the type change being mechanical
  (`LiveServers`) and every existing guard test keeping its assertion.
- **On Linux without `CAP_SYS_NICE` the policy does nothing.** `Denied` is reported once; this is
  intended (quiet degrade), and it means Linux gains nothing unless `RLIMIT_NICE` is raised.

## Decisions (refine)

1. If attribution shows the agent's wait dominates the real-agent suite, the agent-boost
   follow-up is pulled forward to start right after this lands (file it with high priority).
2. Loaded rows with mitigations on stay **report-only** for now; no new gated row. The
   `LOADED_P99_BUDGET_MS`/`MAX` budgets are left as they are; the achieved numbers go in the
   findings doc.

### Decisions (singletonize)

3. The guard protects two optional live servers (stock, managed); only the stock one is ever
   read through herdr (`status`, `pane list`), and only when present.
4. `Guards` mirrors the gate's first two steps for the stock slot over `IsolationOs`
   (the seam its tests fake); the production `PatchedSession::start` and `drive.rs` use the real
   `gate::live_server` to decide whether a stock pane list is taken.
5. `compare` is a suite-list expansion (`S@off`, `S@on`), not a runtime branch.
6. There is no env var from the perf runner to the harness: `--mitigations` sets
   `Knobs.scheduling`, the same field `KEITORA_SCHEDULING` feeds, and wins over it.
7. A run without homes (demo, screenshots, mock perf suites) defaults to `off`; a run with homes
   (every real user run) defaults to `on`. This keeps the user-facing "on by default" decision
   while existing mock baselines do not move; perf runs always pass `--mitigations` explicitly.
11. The `KEITORA_SCHEDULING` knob accepts a name list (widened from "perf only") for triage;
    the Settings drawer offers only on/off.
12. `mmcss` (experiment, off by default) targets the same hot roles as `hot-threads`, including
    the server's threads, because the echo path crosses the server.
8. `keitora_sched::policy()` is `off` until `set_policy` runs, so no binary changes priorities by
   accident.
9. The injector thread is boosted unconditionally (`boost_injector`), in `keitora-probe`.
10. The setting lives in the live state file at key `performance.prioritize_typing`; the drawer
    gets a new "Performance" section.

### Corrections to the earlier text (checked against the source)

- `docs/architecture.md` already lists `keitora-stream`; the crates it lacks are
  `keitora-probe-counters` (and `keitora-loadgen`), so `keitora-sched` and `keitora-probe-counters`
  are the lines added.
- The injector wake lateness stamp already exists (`Injected.late_ms`, hop `injector_late`).
- The override flag is `--herdr-patched-bin`, not `--fork-bin`; no env override exists.
- `KEITORA_PERF_TRACE` takes a file path, not `1`.
- `installed_server` can't be used by the harness (it needs a bundled build beside the app); the
  guard uses `ServerSettings::from_homes` with an empty bin.
- `KEITORA_SCHEDULING` is a raw-string `Knobs` field, and boot must resolve it before the home is
  started (`boot.rs:358`), earlier than `Application::new_inaccessible` (:527).

## Open

- **Open:** macOS and Linux backends cannot be measured here (no such hardware in this task).
  They ship with the fake-`Os` table tests, the thread-level real-call smoke (run on whichever OS
  CI has) and `scripts/cross-check`; their real effect is unmeasured until someone runs
  `--mitigations compare` on those machines. The doc's Linux claim that stock users get `Denied`
  is from the `RLIMIT_NICE` default and is unverified.
- **Open:** whether `PatchedRun::teardown` may write the fork trace file next to the report when
  the report folder is outside the repo (the copy is best-effort and logged). If the perf output
  is scrubbed by `scrub_logs`, the trace file also needs a scrubber entry; the implementer checks
  `scrubbers()` in `tools/keitora-perf/src/main.rs` and adds the file extension if so.

## Complexity

**Medium-to-large:** about 30 files across a new crate plus app, stream, live, harness, perf, probe, and
the fork; several design decisions.
- Keep Singletonize.
- Skip Fracture: one document is enough.
- Do a light Loss check.
