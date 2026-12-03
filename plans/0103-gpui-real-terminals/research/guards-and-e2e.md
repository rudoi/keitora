# Research: guards and sandbox E2E tooling for GPUI real terminals

Read-only survey of `gpui-poc@1c9d4516` (this worktree). Paths are repo-relative; `file:line`
references are to this tree. Nothing here was built or run.

## 0. Headline findings

1. **The E2E as specified cannot run today.** `--backend real` (the only way to get the
   sandbox's worktrees in the rail) is refused with any terminals but the mock:
   `gpui/app/src/cli.rs:1037` (`"--backend real runs with --terminals mock for now"`).
   `--terminals isolated-patched` runs on the *mock* backend, and its panes open in a temp
   scratch folder (no sandbox worktree, no agent). Lifting that rule (for `--sandbox` only,
   never `--live-home`) is a prerequisite of the plan, not something a lane can work around.
2. **Restart/resume needs the managed server, and the managed server has no Job.** The
   isolated server dies with the app (kill-on-close Job), so "restart the app, resume the
   session" is impossible on it. The managed server is spawned `DETACHED_PROCESS |
   CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB` (`gpui/terminal/src/managed.rs:417-419,
   455-471`) so it outlives the app on purpose. The "Job object teardown" guard does not
   apply to it; its teardown must be an explicit stop plus a process check.
3. **`--stop-managed-server` ignores `--herdr-patched-bin`.** `stop_installed()` calls
   `home_for(None)` (`gpui/app/src/focus/managed.rs:209-224`), which only finds a bundled
   build at `<exe dir>\herdr\keitora-herdr.exe` (`crates/keitora-core/src/herdr_bundle.rs:139-147,
   169-175`). With a pinned dev build and no bundled folder it prints "no terminal server to
   stop" and **exits 0** — a silent miss. Fix before a lane relies on it (honour the pin, or
   fail non-zero when a server answers the home's socket).
4. **The managed home defaults to the installed preview's home.** Without
   `KEITORA_GPUI_DATA_DIR`, the data folder is `%LOCALAPPDATA%\com.keitora.gpui-preview`
   (`gpui/app/src/shell/identity.rs:49-89`) and the managed server's home is `<that>\herdr`
   (`gpui/terminal/src/managed.rs:33, 98-136`). A lane must always set a temp
   `KEITORA_GPUI_DATA_DIR`, or it adopts/replaces/stops the human's preview server.
5. **Task DBs are only "listed", not failed, by the snapshot.** `gpui-live-snapshot.ps1`
   treats every `*.db`/`-wal`/`-shm` change in the Keitora home as live churn
   (`scripts/gpui-live-snapshot.ps1:44-51, 175-178`). A lane wanting proof that the live task
   DBs are untouched must also record them separately (see §4, step 2), or the script needs a
   stricter mode for a run where no live Keitora writes.
6. **Never set `KEITORA_HOME` to the sandbox in the launching shell.** The snapshot
   (`gpui-live-snapshot.ps1:55-59`) and the isolated guards (`gpui/terminal/src/herdr.rs:137-142`,
   `isolated/target.rs:48-49`) read it to find the *live* home and the live server's markers.
   The sandbox's `KEITORA_HOME`/`KEITORA_CONFIG_HOME` reach only shells the app opens
   (`gpui/backend-real/src/sandbox.rs:469-474`, `real.rs:87, 582`).

## 1. Scripts

| Script | What it does | Parameters | Output / proof |
|---|---|---|---|
| `scripts/gpui-sandbox.ps1` (1-35) | `cargo run -q -j 4 -p keitora-ui-backend-real --bin gpui-sandbox` | `-Reset`, `-Dir <path>` (default `%TEMP%\keitora-gpui-sandbox`) | prints sandbox home, registry, `KEITORA_HOME`, and the app command. Never deletes itself (the binary refuses unless marker present and clear of live homes) |
| `gpui/backend-real/src/bin/gpui-sandbox.rs` (1-73) | builds `World::standard().with_tasks()` into the folder (`Sandbox::create`), or reopens/`--reset`s | `[--reset] [DIR]` | exit 0/1/2; calls `allow_live_paths()` (`:15`) only to resolve live homes to *avoid* them |
| `scripts/gpui-live-snapshot.ps1` (1-228) | read-only before/after check | `-Out <json> [-HerdrFolders]`; `-Compare <before> <after>` | snapshot prints `servers=PID@start`, `registry_mtime=`, `keitora_home_files=`; compare exits 0 ok / 1 FAIL / 2 bad usage |
| `scripts/gpui-perf.ps1` (1-41) | refuses if any `keitora-gpui` runs (`:15-20`), then `cargo build --release -j 4 -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf` and runs `target/release/gpui-perf.exe` with the args | harness args (`--only`, `--runs`, `--live isolated-patched`, `--herdr-patched-bin`, `--update-baselines`, `--timeout`, `--list`) | exit 0 pass, 1 regression, 2 broken; results in `target/gpui-perf/latest/` |
| `scripts/gpui-bundle.ps1` | installer build; `-SidecarDir` ships keitora-herdr into the install's `herdr\` | — | not for E2E; relevant only because the bundled layout is what `--stop-managed-server` finds |
| `scripts/herdr-fork-build.py` | builds the pinned keitora-herdr fork into `target/keitora-herdr/<id>/sidecar/herdr/keitora-herdr.exe` (+ `conpty\`); starts no server (docstring `:1-24`) | `--fork`, `--out`, `--jobs` | a candidate pinned binary for `--terminals managed --herdr-patched-bin` |
| `scripts/dev-herdr.mjs` (`yarn dev:isolated`) | Tauri-app isolated launcher | — | **do not use**: on Windows it adopts and stops the real herdr (known leak, see memory notes) |

### What `gpui-live-snapshot.ps1` records and fails on

- Every `herdr.exe` / `keitora-herdr.exe`: PID, start time, path, `server` = cmdline ends in
  `server` (`:105-113`).
- Live registry `%APPDATA%\keitora\keitora.toml`: mtime and size (`:114-123`).
- Keitora home (`KEITORA_HOME` or `%USERPROFILE%\.keitora`): every top-level file, `herdr\`,
  `logs\`, each `<project>\shared\`; worktree checkouts counted, not walked (`:61-84`).
- `-HerdrFolders`: names/mtimes in `%USERPROFILE%\.herdr`, `%APPDATA%\herdr`, `%LOCALAPPDATA%\herdr` (`:86-102`).
- Compare FAILs (`:140-206`): no live server before; a live server gone or with another start
  time; **any herdr server that appeared** (so a managed server left running fails the run);
  any process still running from `\herdr-stock\` or `\herdr-build\`; a non-churn Keitora-home
  file changed/appeared/vanished; the registry vanished, shrank below half, or now holds a
  fixture (`proj`, `other-proj`, `shared-tools`, or a temp path, `:131-138`); herdr folders differ.
- It never writes outside `-Out` and never selects or stops a process (`:30-31`). Output holds
  real paths: keep it under `%TEMP%`, never commit it.

### How the sandbox home is built and used

Layout (`gpui/backend-real/src/sandbox.rs:4-13`): marker `keitora-gpui-sandbox.toml` (written
last), `config/keitora/keitora.toml` (the sandbox's `KEITORA_CONFIG_HOME`), `home/` (its
`KEITORA_HOME` and task DBs), `user/`, `bin/` (agent CLIs and herdr the sandbox sees; empty at
first), `repos/<project>/` real git repos, `repos/<project>-wt/<name>/` worktrees,
`gpui-state.json`.

The app is pointed at it with `keitora-gpui --backend real --sandbox <dir>` (or
`KEITORA_GPUI_SANDBOX=<dir>`), chosen in `gpui/backend-real/src/launch.rs:33-71`:
`Sandbox::open` (`sandbox.rs:444-459`) refuses a folder without the marker, one overlapping a
live home (`LiveHomes::from_env`, `:59-83`: `keitora_tasks::live_homes()`, `~/.herdr`,
`%LOCALAPPDATA%\keitora-gpui-poc`, plus any non-sandbox `KEITORA_HOME`/`KEITORA_CONFIG_HOME`/
`HERDR_HOME`), and a registry with a path outside the root. Every loaded registry is filtered
(`filter_registry`, `:492`). The app adds its own default data folder to the live list
(`gpui/app/src/main.rs:201-209`).

`--terminals` values (`cli.rs:629-641`): `mock`, `isolated-patched` (private server the run
owns), `managed` (the app's persistent server; interactive runs only, `cli.rs:899-901`).
`scratch` is removed (`cli.rs:104, 634`).

## 2. Code-level guards

### keitora-tasks live-path guard (`crates/keitora-tasks/src/live_guard.rs`)
- Armed in `cfg(test)` and builds with feature `live-path-guard` (`:36-38`). Resolvers of the
  registry (`config.rs:1059-1073`, `KEITORA_CONFIG_HOME`) and Keitora home (`home.rs:9-25`,
  `KEITORA_HOME`) call `enforce`; paths no env var moves call `forbid` (`config.rs:3297`).
- `check` (`:96-135`) refuses: var unset; value **inherited** from the shell that started the
  tests; outside the temp dir; inside a live home. A refusal **aborts** the process
  (`:83-91`), so a caught panic can't hide it.
- Binaries call `allow_live_paths()` first (`:32`; `gpui-sandbox.rs:15`; `main.rs` only on
  `--live-home`, `:255-259`). Tests use `keitora_tasks::test_env::EnvOverride`.
- `live_homes()` (`:144-151`): config dir `keitora`, local data dir `keitora`, `~/.keitora`.

### Real backend write rules
- `--live-home` needs `KEITORA_GPUI_LIVE_HOME=signed-off` too (`launch.rs:19-22, 39-53`);
  `--sandbox` and `--live-home` are exclusive; no screenshot of live data (`cli.rs:1029-1060`).
- Task writes are refused off a sandbox and the DB is checked against the root when opened
  (`gpui/backend-real/src/tasks.rs` header). Settings writes go only to a sandbox's registry;
  the live variant's file ops all return `refused()` (`settings.rs:320-360, 429, 531-538`).
  Nothing is ever installed (`real.rs:827`).
- `clippy.toml` bans the process-wide registry forms in this crate (`lib.rs:16-17`).

### Isolated server (`gpui/terminal/src/isolated/`, protocol in `mod.rs:1-45`)
1. argv shapes only from `crate::allow` (`herdr.rs:277-283`); `herdr server` built only by
   `server_command`.
2. `Guards::new` (`guards.rs:73`): binary must not be the installed herdr or under a live home
   and must have its `conpty\` (`session.rs:55-…`); home must be
   `<temp>\keitora-gpui-perf\<run>` with run id `kgp-` + ≥8 alnum (`guards.rs:122-125`,
   `rules.rs:8-22`); new ids from `new_run_id()` (`session.rs:233`). Home refused under
   `.keitora`, `.herdr`, `KEITORA_HOME` (`target.rs:28-60`).
3. `capture_live` (`guards.rs:203-249`): both live markers agree on a PID, PID alive, image
   `herdr.exe`, its start time, and a live `status` whose socket is the live one.
4. `shared_state` (`:271`): live marker contents, hash of live `config.toml`, mtimes under
   `~/.herdr\packages`.
5. Env (`isolated_env`/`server_command`); `prepare_home` writes update checks off (`:347`).
   Inherited `HERDR_*`/`KEITORA_PERF_*` are stripped from every call (`herdr.rs:144-157`); only
   `HERDR_RENDER_PROF`, `HERDR_LOG`, `HERDR_WINDOWS_CONPTY` and the fork's `KEITORA_PERF_*`
   switches go on the private server (`mod.rs:70`, `session.rs:20-26`).
6. `pre_checks` (`:380`): pipes probed with `WaitNamedPipeW(name,1)` never opened, names differ
   from live, nothing already runs the isolated binary, isolated status says no server.
7. `start` (`:430`): spawned **suspended**, assigned to a kill-on-close Job
   (`gpui/terminal/src/job.rs:1-37`), then resumed (`mod.rs:322`).
8. `verify_start` (`:608`): marker PID = child, not daemonised, live identity unchanged,
   positive evidence of writes in the isolated home, no trace in the live config dir.
9. `teardown` (`:676-822`): terminate the Job (never `server stop`), Job empty, kill by PID only
   what is this run's and wasn't running before, never the live PID; re-check live identity,
   shared state, live config dir. `Drop` runs it if nobody did (`:823`).
10. Any failure is a typed `IsolationError`; the app shows `Terminals::Failed`, never falls
    back to the live server (`gpui/app/src/focus/isolated.rs:1-18, 153-…`).

Live client limit: `HerdrTarget::client` wraps `LiveReadOnly` (`herdr.rs:287-313, 442-461`),
which passes only `StatusServer` and `PaneList` and returns `Refused` for anything else. The
isolated session reads only markers, the process, `status server --json`, `pane list`
(`session.rs:1-7`).

### Managed server (`gpui/terminal/src/managed.rs`, `gpui/app/src/focus/managed.rs`)
- Home `<data dir>\herdr` (`managed.rs:33`); `ManagedHome::new` (`:98-136`) runs the same
  live-home refusal as an isolated target, refuses a home overlapping the binary's folder, and
  sets `HERDR_CONFIG_PATH`/`HERDR_SOCKET_PATH` under `<home>\config\keitora-herdr\`; the user's
  XDG dirs go to panes via `KEITORA_PANE_XDG_*` (`:37-40`).
- `ensure` (`:278-297`): adopt ours+exact build, replace ours+other build, start if nothing
  answers; something else on the socket is never stopped (`NotOurs`).
- Binary: `--herdr-patched-bin` pin or `<exe dir>\herdr\keitora-herdr.exe`; `KEITORA_HERDR_BIN`
  is never read (`focus/managed.rs:20-32`).
- No Job, detached (finding 2). Stop: `--stop-managed-server` (`main.rs:221-225`) → finding 3.

### Env vars

| Var | Role |
|---|---|
| `KEITORA_HOME` | live Keitora home; read by guards and snapshot to find the *live* markers. Keep the real value (or unset) in the launching shell |
| `KEITORA_CONFIG_HOME` | registry dir; set fresh temp for live runs (perf README `:88-90`) |
| `KEITORA_GPUI_DATA_DIR` | app data folder (state, managed home); temp per run; refused inside live home (`identity.rs:56-77`) |
| `KEITORA_GPUI_SANDBOX` | sandbox dir if `--sandbox` absent |
| `KEITORA_GPUI_LIVE_HOME=signed-off` | human-only second key for `--live-home` |
| `KEITORA_HERDR_BIN` | user's own herdr; never put a stock copy there; managed ignores it |
| `KEITORA_PERF_*`, `HERDR_*` | stripped from every herdr call; server-only allowlist above |
| `HERDR_HOME` | treated as a live home by `LiveHomes::from_env` unless inside a sandbox |
| `KEITORA_GPUI_VSYNC`, `KEITORA_REDUCED_MOTION` | perf harness refuses/strips them |

## 3. Perf harness: focus typing

- Suite `focus-typing-isolated-patched` (`gpui/perf/src/suites.rs:549-574`): app args
  `--perf typing --terminals isolated-patched --keys 500 --runs 3 [--herdr-patched-bin …]`.
  Gated: `ui_read_to_presented.p50` (budget 3.0 ms, `suites.rs:100, 346`) and
  `stdin_to_echo_frame.p50`. Checks: `repeats_flagged == 0`, `repeats_pooled >= 1`,
  `env.present == default` (`:359-364`).
- Baselines (`gpui/results/baselines.json:378-…`): `ui_read_to_presented.p50` **1.41 ms**
  (p95 1.988), `frame_read_to_painted.p50` 2.494, `t0_to_painted.p50` 2.904. Mock typing
  `ui_read_to_presented.p50` 1.527 (`:283`). Machine fingerprint 32 logical CPUs, refresh
  4.167 ms = 240 Hz (`:430-431`); another machine is refused (exit 2).
- The P8 UI hop budget is **3 ms p50** for the UI's share of a keystroke (README `:48-51`);
  it is shown, never enforced; the 10% gate vs baseline is what fails.
- Run it (only that suite):
  `pwsh scripts/gpui-perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --runs 5`
  (`--update-baselines` only with `--only` naming it alone, README `:59-65`).
- Duration (estimate, not measured here): one build, then 1 warm-up + N runs, each 3 repeats ×
  500 keys at ~50 ms cadence ≈ 75-90 s plus startup/teardown; 5 runs ≈ 8-10 min, 10 runs
  ≈ 15-18 min, plus 2N more on a regression confirmation. Per-run timeout 180 s
  (`gpui/perf/src/cli.rs:23, 69`). The full mock set is ~12 min (README `:7`).
- Alongside other lanes' builds: **no** for live/latency runs. README `:73-75` requires no
  `cl.exe`, `link.exe` (every MSVC cargo link uses it) or `UnrealBuildTool`, ≥10 GB free RAM,
  and no `keitora-gpui` running (the script refuses one, and Windows can't replace a running
  exe, which also breaks another lane's `cargo build` of the same target dir). A running
  Keitora or a game is fine. Mock suites tolerate load but add noise.
- One-off reference run (no gate): `target/release/keitora-gpui.exe --perf typing --terminals
  isolated-patched --keys 500 --runs 3 --perf-out <tmp>\typing.json` (README `:106`).
- The live smoke (no metric): `target/release/keitora-gpui.exe --smoke --terminals
  isolated-patched --perf-out <tmp>\smoke.json`; pass = `steps_ok`, `clean`,
  `live_accounting.untouched` all true (README `:66-68`; `focus/drive.rs:1-25, 1130-1150`:
  live `pane list` before/after diff).

## 4. Safe E2E procedure (for a lane, in this worktree)

Preconditions: the plan's change lifting `cli.rs:1037` for `--sandbox` has landed (finding 1);
for restart/resume, finding 3 is fixed. Until then only steps 0-5 and 9 (mock-backend
isolated smoke + typing) are runnable.

0. **Gate.** Quiet machine: `Get-Process cl,link,UnrealBuildTool -ErrorAction SilentlyContinue`
   empty; ≥10 GB free RAM; no `keitora-gpui`; ≥150 GB free on D: (else delete only your own
   `target\debug\incremental`). Coordinate with other lanes so none links during the run.
   Confirm a live herdr server is up (the compare fails without one). Never kill anything by
   image name.
1. **Build once** (release, perf for the scripted runs):
   `cargo build --release -j 4 -p keitora-gpui --features perf` (or via `gpui-perf.ps1`).
2. **Run dir and env** (one PowerShell session; do *not* touch `KEITORA_HOME`):
   ```powershell
   $run = "e2e-" + -join ((48..57)+(97..122) | Get-Random -Count 12 | % {[char]$_})
   $t = Join-Path $env:TEMP "keitora-gpui-e2e\$run"; New-Item -ItemType Directory $t | Out-Null
   $env:KEITORA_CONFIG_HOME = "$t\cfg"; $env:KEITORA_GPUI_DATA_DIR = "$t\data"
   ```
   Extra task-DB proof (finding 5): record `Get-FileHash` + size + mtime of every `*.db` under
   the live Keitora home into `$t\taskdbs-before.json` (read-only; expect diffs only if the
   human's Keitora wrote them during the window).
3. **Sandbox:** `pwsh scripts/gpui-sandbox.ps1 -Dir "$t\sb"`; record its printed lines.
4. **Before snapshot:** `pwsh scripts/gpui-live-snapshot.ps1 -Out "$t\before.json" -HerdrFolders`;
   record `servers=` (live PID@start) — stop if no server or more than the expected one.
5. **Isolated smoke (runnable today):**
   `target\release\keitora-gpui.exe --smoke --terminals isolated-patched --perf-out "$t\smoke.json"`.
   Require `steps_ok`, `clean`, `live_accounting.untouched`, and the reported live PID equal
   to step 4's.
6. **Sandbox real terminals (after the CLI change):** interactive
   `target\release\keitora-gpui.exe --backend real --sandbox "$t\sb" --terminals isolated-patched`
   (or `managed --herdr-patched-bin <sidecar>\herdr\keitora-herdr.exe`). In a sandbox worktree
   (e.g. `proj` / `alpha`): launch the agent shell, type `echo e2e-<run>`, see the echo,
   terminate the pane, relaunch it, then "stop all"; record each step's time and the pane's
   state. Agent CLIs: only what is in `$t\sb\bin` (empty by default — use a plain shell or a
   stub agent; never the human's agent sessions).
7. **Restart/resume (managed only):** close the app, confirm the managed server PID (in
   `$t\data\herdr`) is still alive, relaunch with the same env, confirm the pane resumes with
   its scrollback. Then stop it (`--stop-managed-server` with the same `KEITORA_GPUI_DATA_DIR`,
   once it honours the pin) and confirm by PID that no `keitora-herdr.exe` from that bin runs.
8. **Latency:** `pwsh scripts/gpui-perf.ps1 --live isolated-patched --only
   focus-typing-isolated-patched --runs 5 --out "$t\perf"`; record
   `ui_read_to_presented.p50/p95`, `stdin_to_echo_frame.p50`, `t0_to_painted.p50`, verdicts.
   (`gpui-perf.ps1` refuses while any `keitora-gpui` runs, so run it after step 7's app is closed.)
9. **After snapshot + compare:** `-Out "$t\after.json" -HerdrFolders`, then
   `-Compare "$t\before.json" "$t\after.json"`; exit must be 0. Re-hash the task DBs and diff.
10. **Cleanup:** after a clean compare only, delete `$t` by its exact path (yours, under
    `%TEMP%`; `gpui-sandbox.ps1 -Reset` would rebuild, not just delete), plus this run's
    `%TEMP%\keitora-gpui-perf\kgp-*` homes named in the reports. Unset the two env vars.

**Evidence to record** (scrubbed of username/machine name before it enters `plans/`): run id;
commit; before/after `servers=` lines and the compare output (all `note:` and `FAIL:` lines);
task-DB hash diff; `smoke.json` verdict fields; per-step timings and screenshots-free notes for
step 6-7 (`--screenshot` refuses real terminals, `cli.rs:968-973`); isolated `start_json` and
teardown summary (`clean`, Job empty, evidence list); the managed server's PID across the
restart and its stop; the perf summary values; machine-quiet check output. Raw JSON stays under
`%TEMP%` or the gitignored `gpui/results/raw/`.

## 5. Human live sign-off checklist (`--live-home`)

What it touches (`real.rs:112-124`, `launch.rs:39-53`, `main.rs:255-259`):
- Reads the live registry `keitora_tasks::user_config_path()` (`%APPDATA%\keitora\keitora.toml`
  unless `KEITORA_CONFIG_HOME` moves it), the project task DBs (read-only), hook/session state,
  `%LOCALAPPDATA%\UnrealBuildTool\Log.txt`, and scans processes (`scan_processes: true`).
- Writes: no task writes, no settings/registry writes, no installs (§2). The rail state goes to
  the app's usual state file (`state_file: None`) in `KEITORA_GPUI_DATA_DIR` or
  `%LOCALAPPDATA%\com.keitora.gpui-preview\`.
- With `--terminals managed` (once allowed with the real backend) it starts or adopts the
  managed server in the data folder's `herdr\` — the preview's own, not the live herdr — and it
  outlives the app.

Checklist:
1. Human sets `KEITORA_GPUI_LIVE_HOME=signed-off` themselves, in that shell only.
2. Back up first: copy `%APPDATA%\keitora\keitora.toml` and the live task DBs (with
   `-wal`/`-shm`) to a dated folder; note the live herdr PID@start.
3. Before/after `gpui-live-snapshot.ps1 -HerdrFolders` + `-Compare`; a registry FAIL or a
   vanished/changed live server is a stop.
4. Check only read paths moved: registry mtime unchanged by the app (the human's Keitora may
   write it — compare content to the backup), task DBs unchanged except by the human's own app.
5. Managed server: note its PID, stop it with `--stop-managed-server` when done (after fix 3),
   confirm it is gone by PID.
6. Rollback: close the GPUI app; stop its managed server; restore `keitora.toml` and the task
   DBs from step 2 only if the compare/diff shows the GPUI app changed them (with the live
   Keitora closed first); delete the preview data folder's `state.json` to reset rail state.
   The live herdr is never stopped or restarted as part of rollback.
