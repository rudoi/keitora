# 03 — Scale Test home (live-shaped) and real-backend suites

## Purpose

Let `perf startup`, `perf live` and a new `perf session-start` run against the real backend on a
live-shaped Test home (real git repos and worktrees, Unreal-like trees, its own isolated
keitora-herdr server) without ever touching the live home or live herdr.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (section "4. Scale Test home (live-shaped)"; Risks; Grilling decisions).
- Index and global decisions: [00-index.md](00-index.md).
- Counters and phase metrics consumed by the suites: [04-counters-and-tracing.md](04-counters-and-tracing.md).
- Loaded variant of the isolated suite: [05-load-track.md](05-load-track.md).
- `perf.ps1`, `live-snapshot.ps1`, cross-check: [06-platform-and-scripts.md](06-platform-and-scripts.md).
- Baseline fingerprint rules: [01-baseline-ab.md](01-baseline-ab.md).
- Mock counterpart of the world: [02-scale-mock.md](02-scale-mock.md) (same project and worktree counts, see "World").
- Isolation precedent: `plans/0118-gpui-isolated-perf/proposal.md` D10 (env of an isolated run) and D12 (snapshot helper).

## Facts verified in the code (read before implementing)

These differ from what the earlier wording of this plan assumed. The design below accounts for each.

1. `keitora-test-home` takes the root as a **positional `DIR`** (`tools/keitora-test-home/src/main.rs`,
   `Opts.dir`), not a `--dir` flag; the default root is `<temp dir>/keitora-test-home`
   (`layout::default_root`), and the temp dir is on C:, which is nearly full. `--world` takes
   `standard|tasks|bare` today; `Opts`/`WorldKind` are private to `main.rs`.
2. The seeder is **World-driven**: `TestHome::build` (`seed.rs`) walks a `keitora_surfaces::World`
   (`crates/keitora-surfaces/src/world.rs`). A project's main worktree is named after its folder
   (`repos/<main>`), other worktrees are `git worktree add -b <name> ../<main>-wt/<name>`.
   `write_workflows` writes `{"stage", "branch"}` with `branch = World::branch_of(..)` (always the
   worktree's own branch), so a branch-mismatched file is not expressible today.
3. `Run::Measure(_)` returns `takes_home() == false`, so `cli::run_settings` returns
   `RunSettings::without_homes` and every perf boot shows Demo data
   (`tools/keitora-harness/src/cli.rs` `takes_home`, `run_settings`, `home_rules`). `run_app`
   (`crates/keitora-app/src/boot.rs`) already boots the real backend whenever `settings.homes` is
   `Some` (`shell::home::open` then `Live::open(home, opener, host)`, `keitora-live/src/real/mod.rs`),
   and `ScenarioCtx.live` is `Some` on a home. So no new boot path is needed in `boot.rs`: the work
   is in `cli.rs` and in the perf scenario.
4. `perf live` ends with `tick_cost(.., &mock, ..)` (`live_perf.rs`), which needs the Demo world's
   `tick()`. It cannot run on a home.
5. `session-smoke`'s in-process live-server guard (`read_live_server` in `session_smoke.rs`, via
   `RealLiveReads::new(place.home.home(), ..)`) reads the live markers under **the Test home's own**
   `KEITORA_HOME` (`SocketPaths::live(keitora_home)`). On a Test home it finds none and returns
   `Ok(None)`, so `live_server_unchanged` is `None == None`: it does not look at the user's real
   herdr. 0118 D10's "real `KEITORA_HOME` read-only" applies to the older isolated path
   (`Guards::for_process`, which reads the process env), not to a Test-home run. The Test-home
   launch env (`TestHome::launch_env`) names no real home, and `scripts/test-home.ps1` clears the
   child's environment. The real protection for a scale-home run is therefore the env contract
   below plus the external `scripts/live-snapshot.ps1` bracket (D12), which does read the real home
   and real herdr processes. See "Isolation".
6. The default fork binary path (`keitora_harness::isolated::default_fork_bin`) is resolved from
   `LOCALAPPDATA` **in the run's own environment**. A run on a Test home has `LOCALAPPDATA` under the
   Test home, so the default would point inside it. `keitora-perf` must resolve the default itself,
   from its own environment, and pass it explicitly. `home_host` (keitora-live `host.rs`) has no
   default: without a pin it fails with "no bundled keitora-herdr beside the app".
7. `startup_phases::stamp` keeps the **first** stamp per name and uses the process-age clock
   (`proc_stats::since_start`), which is Windows-only (`None` elsewhere: the stamp is skipped).
   `keitora-live` does not depend on `keitora-app`; `keitora-stream` depends on no Keitora crate.
8. `scripts/live-snapshot.ps1` `Test-Fixture` matches a path component exactly equal to `proj`,
   `other-proj` or `shared-tools` (the closing delimiter must follow), or a path under the temp
   folder. `proj-01` does **not** match, and the scale root is under D:/scratch, not temp. So today
   a scale registry that leaked into the live registry would not be flagged. It also fails when the
   before snapshot holds no live herdr server.
9. Workflow discovery (`keitora-core/src/activity/workflow.rs` `discover`) is a depth-first walk:
   depth ≤ 4 below the worktree root, ≤ 2,000 directories read, skipping `node_modules`, `target`,
   `.git`, `Saved`, `Intermediate` and dot-dirs. It does not stop at the first match. A worktree
   with no matching file re-walks every 30 s; one with a match every 300 s. So absent and
   branch-mismatched worktrees with a wide tree are the expensive case.

## Design

### World

`keitora-test-home create --world scale [DIR]` builds the scale world. It is defined as data in
`keitora-surfaces` (`World::scale()`). The worktree counts are one constant, defined once in
`keitora-surfaces` and read by both consumers (see below).

**Projects and worktrees.** 11 projects, keys `proj-01` .. `proj-11`, `resolved_name` equal to the
key, main worktree named after the key, `active = Some("proj-01")`. Worktree counts (main
included), as `pub const SCALE_WORKTREE_COUNTS: [usize; 11] = [4, 5, 6, 7, 4, 5, 6, 7, 5, 6, 7];`
in `crates/keitora-surfaces/src/world.rs` (4+5+6+7 = 22, twice is 44, plus 5+6+7 = 18, so **62**
worktrees). It lives in `keitora-surfaces` because both consumers already depend on that crate
(`keitora-demo` and `tools/keitora-test-home` list it in their `Cargo.toml`). The mock `scale`
scenario in [02-scale-mock.md](02-scale-mock.md) reads this constant (and doubles it for
`scale-2x`) instead of restating it; neither document defines it a second time. Non-main worktrees are named `wt-1`, `wt-2`, ...
(placeholder names; the branch of each is its own name, `main` for the main one). All are
`Available`; none are `Missing`.

**Worktree ordinal `k`:** 0..=61 (62 values) across projects in order, then worktrees in order (main first).
Offsets of each project's first `k`: 0, 4, 9, 15, 22, 26, 31, 37, 44, 49, 55.

**`WORKFLOW_STATE.json` mix by `k % 4`:**

| `k % 4` | file | count |
|---|---|---|
| 0 | absent (no `WorldWorkflow`) | 16 |
| 1 or 2 | present, `branch` = the worktree's branch, `stage = ["plan","implementing","testing","review_gate"][(k/4) % 4]` | 31 |
| 3 | present, `stage = "implementing"`, `branch = "old-work"` (never equals the worktree's branch) | 15 |

Derivation: 62 = 15 x 4 + 2, so `k % 4` is 0 or 1 sixteen times each and 2 or 3 fifteen times each.
Absent = 16, matching = 16 (`k % 4 == 1`) + 15 (`k % 4 == 2`) = 31, mismatched = 15; total 62.

To express the mismatch, `WorldWorkflow` gains `pub branch: Option<String>` (`None` = the
worktree's own branch via `World::branch_of`); `seed.rs::write_workflows` writes it when `Some`.
Update the `workflow()` helper and every `WorldWorkflow` literal.

**Wide synthetic tree.** `WorldWorktree` gains `pub wide: bool` (doc: a Test home fills it with
the wide synthetic tree; the mock ignores it), `false` in `wt()` and `changed()`. A worktree is wide
iff its project index `p` (0-based) is even and its worktree index `w` (0-based, main = 0) is 0 or 3.
That is 12 wide worktrees: `k` = 0, 3, 9, 12, 22, 25, 31, 34, 44, 47, 55, 58, of which `k % 4` gives
3 absent (0, 12, 44), 4 mismatched (3, 31, 47, 55) and 5 matching (9, 22, 25, 34, 58): the
expensive absent and mismatched cases are covered. Generation rule, exact, written by a new
`TestHome::fill_wide_tree(dir)` in `seed.rs`, run after the worktree exists, empty directories only
(no files, so `git status` and the diff scan see nothing to track):

- Top level (depth 1): `Content`, `Plugins`, `DerivedDataCache`.
- Under each top directory: `g00` .. `g09` (depth 2), each holding `s00` .. `s09` (depth 3), each
  holding `a0` .. `a8` (depth 4). Nothing deeper.
- Directories per top: 1 + 10 + 100 + 900 = 1,011; per wide worktree 3 × 1,011 = **3,033**; total
  12 × 3,033 = 36,396. This is over the 2,000-directory discovery cap, so the cap path is exercised.
  Create each depth-4 path with `create_dir_all` (ancestors come with it).
- None of these names is a dot-dir or in the excluded list, so discovery walks them.

**Changes.** `changes = true` for every project's worktree `w == 1` (11 worktrees with the
placeholder diff `make_changes` already writes), so the diff scan has real input.

**Tasks and sessions.** Each project gets the six-task store `World::with_tasks` seeds for `proj`
(same ids, statuses, dependency 2 on 1), with `alpha` replaced by `wt-1` and `proj` replaced by the
project's main worktree name; task id 1 therefore exists in every project (the churn generator
renames it). No session rows are seeded: a launch run starts from none. Build this as a helper that
takes the key and the two worktree names, generalising the `proj`-only `with_tasks`.

**Root and size.**

- The root is the positional `DIR`. With `--world scale` and no `DIR`, the root is the value of
  the `KEITORA_SCALE_HOME_DIR` environment variable; with neither, `create` refuses (exit 1: "give
  a DIR or set KEITORA_SCALE_HOME_DIR"). It never defaults under the temp dir. Use a path such as
  `D:/scratch/scale-home` (placeholder).
- The existing rails apply unchanged (`LiveHomes::check`, `check_root`, `MARKER` written last).
- Free-space check before anything is created: the volume holding the root (longest mount-point
  prefix, via `sysinfo::Disks`; add `sysinfo = { version = "0.37", default-features = false,
  features = ["disk"] }` to `tools/keitora-test-home/Cargo.toml`, the version `keitora-core`
  already uses) must have at least `SCALE_MIN_FREE_BYTES = 2 GiB` free, else exit 1 naming the
  volume and both numbers. Expected use is well under 1 GB (36k empty directories plus 62 tiny
  checkouts).
- Seeding prints its elapsed time. Expect tens of seconds to a few minutes (antivirus scanning
  dominates); it is a one-time cost, `create` without `--reset` refreshes an existing scale home
  instead of rebuilding it.
- After building, `create` verifies and prints: 11 projects, 62 worktrees, 12 wide worktrees,
  and the workflow mix (16 absent / 31 matching / 15 mismatched). A mismatch is exit 1.
- The home is deleted only by `keitora-test-home reset DIR` (exact path, marker + rails), as today.
- `scripts/test-home.ps1` gets `[ValidateSet('','standard','tasks','bare','scale')] [string]$World`,
  passed as `--world`.

### Hook-churn generator

`keitora-test-home churn [--per-sec N] [--seconds S] [DIR]` (a new command in `main.rs`; `Cmd::Churn`;
`--per-sec` and `--seconds` go only with `churn`, like the `create`-only flags today). It opens
the Test home (rails run; any non-Test-home folder is refused) and writes only under
`<root>/home/<key>/tasks.db`:

- `--per-sec N`: total writes per second across all projects, 1..=50, default 4.
- `--seconds S`: how long, default 60; `0` runs until killed (kill it by PID only).
- Tick `i` (0-based) is scheduled at `start + i / N` seconds from a fixed `Instant` (never
  backdated; a slow write does not make later ticks catch up). Project = `i % 11`, worktree =
  `(i / 11) % count` of that project, state = `[Busy, Idle, Waiting][(i / 62) % 3]`. Tick `i` with
  `i % 5 == 4` is instead `rename_task(key, 1, "Write the parser <i>")`. The others call
  `TestHome::write_hook(key, worktree, state)`. These are the same writes a hook or `keitora task`
  makes, so the poll's session and task revisions move.
- On exit it prints one JSON line `{"writes": n, "renames": m}` and exits 0.
- Library entry: `TestHome::churn_tick(i)` (pure schedule to action mapping, unit-tested without
  a clock) so the CLI loop is thin.

`keitora-perf --churn <PER_SEC>` (only with `--live scale-home`, 1..=50) spawns this command as a
child next to each app run (found beside the `keitora-perf` executable; `scripts/perf.ps1` builds
`keitora-test-home` when `--churn` is among its arguments, see [06-platform-and-scripts.md](06-platform-and-scripts.md)),
`--seconds` = the per-run timeout, and kills that child by its own handle when the run ends. A run
with `--churn` is never a baseline: `--churn` with `--update-baselines` is refused (exit 2).

### Perf on a home (data-source path)

`boot.rs` needs no change (fact 3). The change is in `tools/keitora-harness/src/cli.rs`:

- `Measure` gains `SessionStart` (subcommand `perf session-start`, see below).
- `takes_home()`: `Run::Measure(m)` returns `self.home.home_root.is_some() &&
  matches!(m, Measure::Startup | Measure::Live | Measure::SessionStart)`. Drag, Board, Diff and
  Typing keep today's behaviour (a `--home` is ignored and the Demo world shows), which the suites'
  `Check::Eq("scenario", ..)` catches if a home suite ever lands on Demo.
- `home_rules`: `session-start` without `--home` is refused ("session-start runs on a home: give
  it --home DIR"); `perf startup|live` with a home refuses `--scenario` and `--tick-ms` ("a home
  has its own world and no ticker"); `--expanded <keys>` stays allowed (the suites expand all 11).
- `Measure::refuses`: `SessionStart` needs the focus view (refuses rail, board, grid);
  `Options::view()` returns focus for it.
- `run_settings` needs no edit: when `takes_home()` is true it already calls
  `keitora_app::boot::resolve_settings(opts.home.clone(), installed, env)`.
- `measured()` passes `home: bool` into `PerfRun`; on a home its report says `"scenario": "home"`.
- `live_perf.rs`: on a home (`ctx.live.is_some()`) the live run keeps its window measurements
  (renders/s, CPU, memory) and **skips `tick_cost`**, reporting `"tick_cost": null`; the Demo run is
  unchanged. Rationale: fact 4.
- `perf startup --view focus` on a home starts the home's kill-on-close server (`managed` in
  `run_app`), so its startup includes server ensure and the panes; `--view rail` starts no server
  (cheap, no herdr).
- Confirm in the same change that a perf run on a home makes no update check (the run has
  `Persist::None` and no `--updater`, so `updates::pick` is `Off`); add a test that pins it if one
  doesn't exist.

### Isolation

**Env contract for a scale-home run.** `keitora-perf` spawns the harness with
`Command::env_clear()`, then:

- `envs(TestHome::open(root)?.launch_env()?)`: exactly `PATH` (`<root>/bin` first, then system
  dirs), `TEMP`, `TMP` (both `<root>/tmp`), `HOME`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA` (all
  under `<root>/user`), `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `KEITORA_DATA_DIR`,
  `KEITORA_USER_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `KEITORA_PANE_ENV=process`, plus the host
  system variables `SystemRoot`, `PATHEXT`, `ComSpec`, `SystemDrive`, `windir` when set. This is the
  output of `keitora-test-home env`.
- plus `KEITORA_SERVER_LIFE=kill-on-close` (as `scripts/test-home.ps1` sets for a harness launch).
- Arguments: the suite's args, then `--home <root>` (`TestHome::launch_args`), then
  `--herdr-patched-bin <bin>`, then `--perf-out <file>`. The harness's command comes first.
- Nothing else of `keitora-perf`'s environment passes: `HERDR_*`, `XDG_*`, `KEITORA_REDUCED_MOTION`,
  the real `KEITORA_HOME` and the rest are all gone by construction. `keitora-perf` adds
  `keitora-test-home` as a dependency for this (a path dependency; its own lib API only).
- The scale root's spelling is added to `keitora-perf`'s scrubbers so logs and reports never carry it.

**What guards the real home.** Per fact 5, the harness's in-process check does not read the real
home on a Test home, so it is not relied on. The guard is:

1. the env contract above (no real path reaches the run); the rails refuse a Test home that overlaps
   a real home (`LiveHomes::from_env`) and `TestHome::open` re-runs them before the env is built;
2. the external bracket: `scripts/perf.ps1` (see [06-platform-and-scripts.md](06-platform-and-scripts.md))
   takes `live-snapshot.ps1 -Out before.json`, runs `keitora-perf`, takes `after.json`, and
   `-Compare`s them; a non-zero compare fails the invocation. On Windows `perf.ps1` brackets
   **every** `--live` run (`--live scale-home`, `--live isolated-patched`, and the loaded isolated
   redraw suite that needs it), not only scale-home. The bracket reads the real home and the
   real herdr processes, which is what 0118 D10/D12 want. One bracket per `keitora-perf` invocation.
3. `keitora-perf --live scale-home` on Windows refuses to start (exit 2) unless the environment
   variable `KEITORA_PERF_BRACKETED=1`, which only `perf.ps1` sets after its before-snapshot. On
   macOS and Linux there is no bracket (the snapshot script is Windows-only), so a scale-home run
   there is **refused** (exit 2) unless the user passes the explicit flag `--allow-unguarded-live`,
   which states that nothing external checks the live home or live herdr afterwards. An agent never
   passes it on its own; it asks the user first.

To be plain about it: the in-process guard on a Test home cannot see the live server (it reads the
Test home's own markers, fact 5), so `live_server_unchanged` stays in the reports (it is
`None == None` here) but is not a gate. On Windows the external snapshot bracket is the real guard;
on macOS and Linux the env contract is the only protection, which is why the run needs the explicit
flag.

### Server binary

The keitora-herdr fork. `keitora-perf` resolves the path, in this order: `--herdr-patched-bin`;
on Windows, `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release\keitora-herdr.exe`
from **`keitora-perf`'s own environment** (fact 6: constants `FORK_BUILD_DIR`/`FORK_IMAGE`, copied into
`tools/keitora-perf/src/scale_home.rs` with a comment, and pinned by a test in `keitora-harness` that
`include_str!`s that file and asserts it contains `isolated::FORK_BUILD_DIR`); elsewhere no default.
It then requires the file and the `conpty/` set beside it on Windows (`keitora_core::herdr_bundle::CONPTY_FILES`
is the list to copy; keep the list in `scale_home.rs` with the same pinning test). Any miss is a broken
run, exit 2, with a message naming the path tried. The resolved path is passed to the harness as
`--herdr-patched-bin`. The fork binary is a dependency for the scale-home suites and the isolated suite.

### `perf session-start`

Harness: `keitora-harness perf session-start --home DIR [--launches N] [--lane group/lane]
--perf-out FILE` (`--launches` 1..=10, default 5; lane default as `session-smoke`: the active
project's first available worktree, i.e. `proj-01/proj-01`). New file
`tools/keitora-harness/src/session_start.rs` builds a plan for `session_smoke::run` (the
`plan: &[(&'static str, Op)]` parameter is already a slice) and reuses `AppDriver`:

`server_ready`, then N times (`launch`, `first_snapshot`, `terminate`, `pane_ended`), then
`stop_all`, `all_offline`, `server_stop`. The fake agent only: the home's `bin` holds the fakes, no
real `claude`/`codex` runs. Launch 1 is the cold launch, 2..N are warm. The app's `session_launch`,
`session_terminate` and the stop steps are the production calls. `SessionSmokeRun` gains
`window: AnyWindowHandle` (from `ctx.window`) for the painted-frame stamp. `Op` gains `Painted`
(runs after `Attached`; the fake driver in the unit tests implements it as a no-op).

**Stamps.** A stamp is the moment its step completed, except `session_launch`. They go through the
`stamps` module of the leaf crate `keitora-probe-counters` ([04-counters-and-tracing.md](04-counters-and-tracing.md)),
which `keitora-stream`, `keitora-live` and `keitora-app` can all reach (it is not in `keitora-core`,
which the stream crate cannot reach). It is a no-op unless the crate's `enabled` feature is on
(`keitora-app`'s `perf` feature turns it on): `stamps::set_sink(Option<fn(&'static str)>)` (replaces any
earlier sink) and `stamps::stamp(&'static str)`. The harness installs its own sink in
`SessionStart::init` (through a `keitora_app::harness::stamps` re-export, so the feature set stays
single-sourced) that appends `(name, Instant::now())` to a `Mutex<Vec<_>>`; the driver clears it
before each launch and reads it after `first_painted`. A session-start run reports no
`startup.phases`, so replacing the app's phase sink there loses nothing.

| # | Stamp | Taken at |
|---|---|---|
| 1 | `session_launch` | `AppDriver::launch`, immediately before `sessions.session_launch(..)` (harness) |
| 2 | `host_create` | `crates/keitora-live/src/sessions/mod.rs` `launch`, right after `self.host.create(..)` returns (~line 1335) |
| 3 | `run_agent` | same file, `run_agent`, right after `self.host.run_agent(..)` returns, before `wait_seen` |
| 4 | `wait_seen` | same function, right after `pane_io::wait_seen(..)` returns `Seen::Runs` |
| 5 | `bind_as` | same file, `launch`, right after `self.map.bind_as(..)` returns (~line 1387) |
| 6 | `pipe_open` | `crates/keitora-live/src/server/scratch_source.rs` `OwnedPort::open`, right after `self.inner.open(..)` returns Ok (covers the home server's pane stream; `keitora-stream` itself is not touched) |
| 7 | `first_snapshot` | harness, when `AppDriver::attached`'s predicate first holds (the shown pane is the lane, `Status::Running`, the fake agent banner on screen, at the prompt), the same wait session-smoke uses |
| 8 | `first_painted` | harness, `AppDriver::painted`: two `window.on_next_frame` hops after #7, as `perf startup` takes `first_frame` |

**Herdr CLI calls per launch** are read as the delta of the `herdr_spawns` counter of
[04-counters-and-tracing.md](04-counters-and-tracing.md) (`keitora_app::harness::counters` snapshot) before and
after each launch.

**Report** (`--perf-out`, scrubbed like the other perf reports): `run: "session-start"`,
`scenario: "home"`, `launches`, `lane`, `launch_ms: [..]` (stamp 1 to stamp 8, per launch),
`cold_total_ms` (launch 1), `warm_total_ms: {p50, max, min}` (launches 2..N),
`stages: { launch_to_create, create_to_run_agent, run_agent_to_seen, seen_to_bound,
bound_to_pipe_open, pipe_open_to_snapshot, snapshot_to_painted: {p50_ms, max_ms} }` (deltas between
consecutive stamps over the warm launches), `herdr_calls: {per_launch: [..], p50}`, plus the fields
`session_smoke::run` already writes (`steps`, `failed_step`, `home_server`, `home_server_stop`,
`live_server_*`, `ok`).

**Suite** (`session-start-scale-home` in `keitora-perf/src/suites.rs`): args
`perf session-start --launches 5`. Gated: `warm_total_ms.p50` (ms). Info: `cold_total_ms`, each
`stages.*.p50_ms`, `herdr_calls.p50`. Checks: `Eq("run","session-start")`, `Eq("scenario","home")`,
`Eq("launches",5)`, `Eq("ok",true)`, `Eq("home_server_stop.pid_gone",true)`,
`Eq("home_server_stop.job_empty",true)`. A failed step exits non-zero (a broken run).

### `perf resume` (reboot resume)

Measures what a reboot costs a user with many sessions: the home's own kill-on-close server dies,
the app starts again, and boot recovery resumes every live session. Code read for this
(2026-12-03): `Sessions::boot` (`crates/keitora-live/src/sessions/mod.rs`, about line 513) starts
the server and hands the boot to recovery with `r.handle.boot_recovery(..)`; the driver
(`crates/keitora-core/src/recovery/driver.rs`) turns the machine's `Command::Resume` into
`GpuiRunner::resume` (`crates/keitora-live/src/sessions/recovery.rs`), which runs
`Sessions::resume_one` as a job on the single session worker thread (`SESSION_WORKER`), so resumes
run one after another although `resume_concurrency` is 3 (`crates/keitora-tasks/src/config.rs`,
default). A user launch is admitted only while the gate's phase is `Healthy`
(`admit_user`, `crates/keitora-live/src/sessions/recovery.rs`; the refusal text is
`"the session server is recovering"`). After a server death `server_gone` keeps each lane's flags,
which is what lets recovery resume them.

Harness: `keitora-harness perf resume --home DIR --phase seed|boot [--sessions N] --perf-out FILE`
(`--sessions` 1..=24, default 12; `--phase` required). It needs a scale Test home and the fake
agents only (no real `claude`/`codex`); new file `tools/keitora-harness/src/resume_perf.rs`, reusing
`AppDriver` and the session-start plan machinery above. Two processes per measured run, because
the app must really restart:

1. `--phase seed`: boots the home (focus view, kill-on-close server), launches N fake-agent
   sessions through `session_launch` on the first N available lanes in rail order across projects,
   waits for each lane's `first_snapshot` condition, then exits **without** `stop_all` and without
   a server stop (the harness process is killed by `keitora-perf` by its own handle; the closed
   Job kills the server). Every lane's live flag is left set. An implementation check (a unit
   test over the fake host in `sessions/fake.rs`): live flags survive the process ending; if they
   do not, seed kills the server by its pid instead, which takes the `server_gone` path.
2. `--phase boot`: boots again on the same home and measures the recovery that follows, then runs
   `stop_all`, `all_offline` and `server_stop` as `session-start` does.

`keitora-perf` runs phase 1 as the suite's new `Suite.prepare: Option<Vec<String>>` (extra harness
arguments run to completion first under the identical env contract, `--perf-out` omitted; a
non-zero exit is a broken run), then phase 2 as the measured run. The seed run is not timed.

**Stamps** (through the `stamps` sink, as for `session-start`; the harness sink records every
occurrence, not only the first):

| Stamp | Taken at |
|---|---|
| `recovery_boot` | `Sessions::boot`, right before `r.handle.boot_recovery(..)`: the server is up and recovery takes over |
| `recovery_resuming` | `driver.rs` `execute`, the `Command::Record` arm, when `to` is the `Resuming` phase, first occurrence: the first resume may start |
| `resume_one_start` / `resume_one_done` | `Sessions::resume_one` (`crates/keitora-live/src/sessions/mod.rs`, about line 715): `start` right after the generation check passes, `done` on every return after it (the body moves into an inner function so one wrapper stamps both ends) |
| `recovery_healthy` | `driver.rs` `execute`, the `Command::Record` arm, when `to` is `Healthy`, last occurrence after `recovery_resuming`: the episode is over |

Because resumes run on the one session worker, the stamps alternate start, done, start, done; the
k-th pair is the k-th lane (stamps carry no lane key). The report's `resume.alternates` says
whether they did; a run where they do not is broken, which is the signal that the worker became
concurrent and the stamps need a lane tag (the fix task of [07](07-improvement-map-and-results.md)
item 7 must add it).

**User-launch probe.** From the first moment the recovery snapshot's phase is not `Healthy`
(read through the backend's recovery snapshot, so the first probe cannot race the phase change),
the harness tries a user launch of a spare lane (an available lane not among the N, in `proj-01`)
every 250 ms through `session_launch`, the production call. A refusal must carry the recovering
text (any other error is a broken run); the first admitted launch starts the fake agent there and
ends the probe, and the harness terminates it. `resume.user_launch_blocked_ms` is that admission
time minus the `recovery_boot` stamp (resolution 250 ms; the number of refused attempts is
`resume.probe_attempts`).

**Report** (scrubbed, `--perf-out`): `run: "resume"`, `scenario: "home"`, and
`resume: { sessions, lanes_started, alternates, all_resumed_ms, headroom_wait_ms, per_lane_ms:
{n, p50, p95, max}, user_launch_blocked_ms, probe_attempts, failed, suspended }`, where
`all_resumed_ms` = `recovery_healthy` - `recovery_boot`, `headroom_wait_ms` = `recovery_resuming`
- `recovery_boot` (the memory-headroom wait and reconcile), `per_lane_ms` = `resume_one_done` -
`resume_one_start` per pair (milliseconds), `failed` and `suspended` read from the final recovery
snapshot (suspended items are sessions the memory gate parked), plus the fields `session_smoke::run`
writes (`steps`, `home_server*`, `ok`). The report's `counters` are since process start (the boot
is the measurement).

**Suite** `scale-home-resume` (`Source::ScaleHome`, `opt_in: true`: part of `--live scale-home`
only when named with `--only`, because it restarts the app and takes minutes): args
`perf resume --phase boot --sessions 12`, `prepare` = `perf resume --phase seed --sessions 12`.
All metrics are `info` until stable (the 10-run spread rule of
[02-scale-mock.md](02-scale-mock.md), applied to a 10-run seeding); `resume.all_resumed_ms` and
`resume.per_lane_ms.p50` are then promoted to gated, and `resume.user_launch_blocked_ms` stays info.
Info metrics: `resume.all_resumed_ms`, `resume.per_lane_ms.p50`, `resume.per_lane_ms.p95`,
`resume.user_launch_blocked_ms`, `resume.headroom_wait_ms`, `counters.herdr_spawns`,
`counters.hist.worker_queue_wait_us.p95`. Checks: `Eq("run","resume")`, `Eq("scenario","home")`,
`Eq("resume.sessions",12)`, `Eq("resume.lanes_started",12)`, `Eq("resume.alternates",true)`,
`Eq("resume.failed",0)`, `Eq("resume.suspended",0)`, `Eq("ok",true)`,
`Eq("home_server_stop.pid_gone",true)`, `Eq("home_server_stop.job_empty",true)`. Like every
scale-home run it is an isolated herdr run: the consent rule and the quiet-machine rule apply
(it also wants the 10 GB free-RAM preflight, since the memory gate can park sessions), and
on Windows `perf.ps1` brackets it with `live-snapshot.ps1`. It judges
[07](07-improvement-map-and-results.md) item 7.

### Startup phase stamps

All through `keitora_probe_counters::stamps::stamp` (above) so the lower crates can stamp. `keitora-app` installs
`startup_phases::stamp` as the sink in `run_app` before anything runs (perf builds); it keeps the first
stamp per name and skips on non-Windows (fact 7). New phase names, all reported under `startup.phases`:

| Phase | Where |
|---|---|
| `home_open` | `crates/keitora-app/src/shell/home.rs` `open`, after `Home::new` returns Ok |
| `live_open` | `boot.rs`, right after `Live::open(..)` returns (before the existing `backend` stamp) |
| `status_publisher_open_start` / `status_publisher_open` | `StatusPublisher::open`, `crates/keitora-core/src/status/publisher.rs` (about line 85): `status_publisher_open_start` is the first statement, `status_publisher_open` is stamped right after `p.beat(now_ms)` (the `status.db` lease attempt, 1 s busy timeout) and before the `Arc` is returned. The reported `startup.phases.status_publisher_open` minus `startup.phases.status_publisher_open_start` is the open's cost on the calling thread; the report also writes it as `startup.status_publisher_open_ms` (a number, derived when both stamps exist). `keitora-core` reaches the stamp sink through its `keitora-probe-counters` dependency ([04](04-counters-and-tracing.md)). Judges [07](07-improvement-map-and-results.md) item 10 |
| `status_link_started` | `crates/keitora-live/src/real/exec.rs`, right after `StatusLink::start(t)` (~line 159) |
| `server_adopted` or `server_started` | `crates/keitora-live/src/host.rs` `LiveHost::start`, right after `self.server.ensure()`; the name follows the `Ensured` variant (only one appears) |
| `first_poll_tick` | `crates/keitora-live/src/poll.rs` `run_once`, right after `tick(..)` returns, first time |
| `read_<name>` | `crates/keitora-app/src/store.rs` `load_all`, inside each read's future right after `load(..)` returns; names from a new `Read::phase()` (`read_projects`, `read_current`, `read_overview`, `read_worktrees`, `read_sessions`, ... one per variant of the `reads!` list, `read_drives` for `Drives`); a unit test asserts every `initial_reads()` variant gives a distinct `read_` name |
| `first_rail_apply` | `crates/keitora-app/src/rail/mod.rs` where the initial load sets `loaded = true` (~line 451) |
| `activity_compute_start` / `activity_compute_done` | `crates/keitora-core/src/activity/mod.rs` `ActivityEngine::compute`, first entry and first return |

Per-worktree `discover` cost is not a phase. Each `read_dir` in `workflow::discover` increments
04's `dir_reads` counter (so it counts the directories visited), and `discover` increments 04's
`discover_walks` counter once per call, so the startup report's counters (`counters.dir_reads`,
`counters.discover_walks`) show walks and directories visited for the first compute and after.

### `--live scale-home` in `keitora-perf`

- `Live` gains `ScaleHome` (`--live scale-home`), `Source` gains `ScaleHome`. New flag
  `--scale-home <DIR>` (default: the `KEITORA_SCALE_HOME_DIR` variable; required with
  `--live scale-home`, refused without it) naming a scale Test home: `TestHome::open(DIR)` must pass
  its rails and the registry must hold exactly `proj-01` .. `proj-11` (else exit 2, "build it with
  `keitora-test-home create --world scale <DIR>`"). `--churn` is described above. The flag
  `--allow-unguarded-live` (accepted only with `--live scale-home`, and only meaningful on macOS and
  Linux; see "What guards the real home") lets a run proceed where no snapshot bracket exists.
  `keitora-perf` does not seed or reset it.
- `live_suite` becomes `live_suites(source, patched_bin, scale_home) -> Vec<Suite>`; `scale-home`
  adds, in this order: `startup-scale-home-rail` (`perf startup --view rail --expanded <all 11>`),
  `startup-scale-home-focus` (`perf startup --view focus --expanded <all 11>`),
  `live-scale-home-rail` (`perf live --view rail --expanded <all 11> --seconds 10`),
  `session-start-scale-home`, and the opt-in `scale-home-resume` (see "`perf resume`"; selected only with `--only scale-home-resume`). Metrics: startup suites gate `startup.first_frame_ms`,
  `startup.loaded_ms` and `memory_after_load.memory_mib` and list each new
  `startup.phases.*`, `startup.status_publisher_open_ms`, `counters.dir_reads` and `counters.discover_walks` as info; `live-scale-home-rail` gates
  `live.cpu_percent_of_one_core` and `memory_after_live.memory_mib` and lists
  `live.group_renders_per_s`, `counters.herdr_spawns`, `counters.sqlite_opens`, `counters.toml_parses`,
  `counters.dir_reads`, `counters.discover_walks`, `counters.events_per_subscriber` and
  `counters.hist.worker_queue_wait_us.p50`/`.p95` ([04-counters-and-tracing.md](04-counters-and-tracing.md)) as info. Checks:
  `Eq("scenario","home")`, `Eq("view",..)`, `Eq("expanded_groups",11)`, `Eq("groups",11)`.
- **Memory comes from the cross-platform probe.** `memory_mib` is the `ProcessProbe` reading of [04-counters-and-tracing.md](04-counters-and-tracing.md): private working set on Windows, `phys_footprint` (RSS if unavailable) on macOS, `Pss` from `/proc/self/smaps_rollup` (RSS if unavailable) on Linux. The report records which as `memory_source`; baselines are per machine, so the differing definitions are fine. A run where the probe returns `Unsupported` reports `memory_mib: null`, which the suite's check treats as missing-only-on-that-OS (`n/a`, info, not broken); a path absent from the report is still a broken run. The metric is built `os_optional` (see 04). The old `...private_working_set_mib` paths are not used by the scale-home suites.
- Every scale-home run, rail-only ones included, counts as an isolated herdr run for the consent
  rule below (the health monitor and the poll run on the home).
- `select`'s baseline rule generalises: `--update-baselines` with any live source and any chosen
  suite whose `source == Mock` is refused; the message becomes "--live with --update-baselines must
  name only live suites with --only". With `--live scale-home` the `--only` names are the four default
  scale-home suites (`scale-home-resume` has no gated metric until stable, so there is nothing to baseline until then); with `--only` omitted the update is refused, as for isolated-patched. One
  `--live` value per invocation: the isolated suite and the scale-home suites are separate
  invocations.
- `scale-home` is opt-in, gated at the 10% regression threshold, per-machine baselines (fingerprint
  rules in [01-baseline-ab.md](01-baseline-ab.md)), and needs a quiet machine.

### Live-snapshot interplay

Decision: extend `Test-Fixture` in `scripts/live-snapshot.ps1` so the scale fixtures are caught as a
leak. Change the first regex to
`'(?im)["''/\\](proj|other-proj|shared-tools|proj-\d{2})["''/\\]'` and keep the temp-path rule.
`proj-NN` as a whole path component is a Test-home fixture; nothing in the real registry is expected
to use it. The scale root itself is not temp and is not matched by path. A scale fixture cannot be
mistaken for a legitimate change (the live Keitora never writes `proj-NN`), and a leaked scale
registry now fails the compare. Add the case to whatever tests cover the script (06 owns the script's
test arrangement). Windows-only.

## Decisions that apply

- Never measure on the real home. A second Keitora on the user's home could adopt the live
  herdr; the scale home is the stand-in. Real-home numbers come only from the user's own app, if
  ever, not from the harness.
- Session start uses the fake agent only.
- **Consent:** the implementer must stop and ask the user before the first isolated herdr run in a
  session (the first `--live scale-home` or `--live isolated-patched` run, any suite). One go-ahead
  per session at the start of Testing, re-confirmed if the machine is busy at that point.
  (User, 2026-12-03.) Seeding, `check`, unit tests and `--list` start no herdr and need no consent.
- Quiet-machine runs pause for a user-picked window. (User, 2026-12-03.)
- Isolation follows `session-smoke` / 0118 D10 in spirit: Test-home paths via the `KEITORA_*`
  overrides, the real home reached only through the external snapshot bracket.
- Scale home: ~3k dirs per heavy worktree is representative enough (3,033).
- Cross-platform hard rule: world seeding and perf-on-home build on all three OSes. `read_live_server`
  stays Windows-only (it already compiles to an error elsewhere); the bracket is Windows-only.
- Risk: touching the live home or live herdr, mitigated by Test-home-only paths, the env contract,
  stripped `HERDR_*`/`XDG_*`, kill-on-close servers, and the live-snapshot bracket.

## Tests (the same change ships them)

- `world.rs`: `World::scale()` has 11 projects, counts match `SCALE_WORKTREE_COUNTS`, the three
  workflow classes have 16/31/15 entries, 12 wide worktrees, `wt-N` names.
- `seed.rs`: a wide worktree holds exactly 3,033 directories at depth ≤ 4 and none deeper (build into
  a temp folder with a reduced world, or the full one behind `#[ignore]`); a mismatched file's branch
  differs from the worktree's; `write_workflows` writes `Some(branch)`.
- `main.rs` (test-home): `--world scale` parses; `scale` with no `DIR` and no env refuses; the
  free-space check refuses with a fake free-space function; `churn` flags go only with `churn`.
- `churn_tick`: schedule and action mapping, rename every 5th tick.
- `cli.rs` (harness): `takes_home()` true for startup/live/session-start with `--home` and false
  without; false for drag/board/diff/typing; `--scenario`/`--tick-ms` with a home refused;
  `session-start` without `--home` refused.
- `resume`: the report's derived numbers from a known stamp sequence (`all_resumed_ms`, `per_lane_ms`, `headroom_wait_ms`), `alternates` false for an out-of-order sequence, the user-launch probe's refusal-text check, and the live flags surviving the end of the seed process over the fake host; `Suite.prepare` runs first and a failing prepare is a broken run.
- `keitora-perf`: `--live scale-home` selects four suites (the opt-in `scale-home-resume` only with `--only`); `--update-baselines` without `--only` is
  refused, with the four names accepted; `--churn` with `--update-baselines` refused; missing fork
  binary, missing `--scale-home`, and a missing `KEITORA_PERF_BRACKETED` on Windows are exit-2 errors; on macOS/Linux `--live scale-home`
  without `--allow-unguarded-live` is an exit-2 error and with it the run proceeds (the rule is a pure
  function over `(os, bracketed, flag)`, tested on every OS);
  the env built for a run holds no `HERDR_*`/`XDG_*` and every name in the contract.
- Stamps: `StatusPublisher::open` emits `status_publisher_open_start` then `status_publisher_open` (sink test); `Read::phase()` distinct names; `keitora_probe_counters::stamps` is a no-op without `enabled`.

## Acceptance criteria

- `keitora-test-home create --world scale DIR` seeds 11 repos with the exact worktree counts (62 in all), 12 wide
  worktrees of 3,033 directories, the 16/31/15 `WORKFLOW_STATE.json` mix and the per-project task
  stores under `DIR` (or `KEITORA_SCALE_HOME_DIR`), refusing with under 2 GiB free or with no root, and
  `reset` removes it by exact path.
- `keitora-test-home churn` writes only inside the Test home at the requested rate.
- `perf startup` and `perf live` run on a home through `takes_home()` for Measure with `--home`
  (report `scenario: "home"`, live report `tick_cost: null`), with Demo remaining the default without a
  home.
- A scale-home run's environment is exactly the Test-home env plus `KEITORA_SERVER_LIFE`; the fork
  binary default is resolved from `keitora-perf`'s own environment; a missing fork binary or `conpty/`
  exits 2; on Windows an unbracketed run exits 2, and on macOS/Linux a run without `--allow-unguarded-live` exits 2.
- `perf session-start` reports all eight stamps for each launch, the stage deltas, cold and warm totals
  and herdr CLI calls per launch.
- The startup phases in the table are reported under `startup.phases` (Windows), including `status_publisher_open_start`/`status_publisher_open` and the derived `startup.status_publisher_open_ms`.
- `perf resume` reports `all_resumed_ms`, `per_lane_ms` (p50/p95/max), `user_launch_blocked_ms` and the checks above for 12 sessions by default, through the seed-then-boot arrangement, on a scale home only.
- The scale-home suites gate memory through `memory_mib` with a recorded `memory_source`; `null` is `n/a`, not broken.
- `keitora-perf --live scale-home` runs the four default suites (and `scale-home-resume` when named); `--update-baselines` with it requires `--only`.
- `live-snapshot.ps1` flags a registry holding a `proj-NN` fixture.
- Builds on Windows, macOS and Linux (`scripts/cross-check.ps1`, with the three feature sets of [06-platform-and-scripts.md](06-platform-and-scripts.md): plain, `keitora-harness/perf,keitora-harness/screenshot`, `keitora-harness/perf,keitora-harness/tracy`).

## Out of scope

- Real-agent (`claude`/`codex`) startup cost.
- Any run against the real home or live herdr.
- Fixing startup or session-start findings (see [07-improvement-map-and-results.md](07-improvement-map-and-results.md)).
- Load profiles ([05-load-track.md](05-load-track.md)); `--churn` is the only load-like input here.
- macOS/Linux numbers.
- Typing on the scale home (that is 05's isolated suite).
