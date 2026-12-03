# 0132 refine 1: adversarial review of the live-home design

This is a static read of `proposal.md` (its last section wins), `research/live-home.md` and the code they
touch, at `fb4276fa`. Nothing was built or run, and nothing under the live Keitora or herdr homes was
read. Names are placeholders (`proj`, `main`, `C:\Users\x`).

Severities:
- **Blocker:** the live smoke must not run until it is fixed.
- **Major:** fix it in #132 before the smoke.
- **Minor:** cheap hardening, or a gap in the evidence.

---

## Blockers

### B1. The existing `--session-smoke` plan writes a live task DB and runs far more than one lane

`gpui/app/src/focus/session_smoke.rs:228-247` (`PLAN`) runs, in order:
- launch, terminate, **launch again**, **restart**;
- **`background_attention`** (`:620-680`). This step launches a lane in another, non-active project
  and then calls `self.run.sandbox.write_hook_at(db, wt, Waiting)`. That is a direct
  `worktree_sessions` write into that project's task DB. It also turns OS notifications on.

D6 says only that `--session-smoke --live-home` "runs in shell mode". If it reuses this plan, it
breaks rules 2 and 6: a live DB write, a second project, and three launches.

The live run also can't pass as written:
- `attached` waits for `FAKE_AGENT_BANNER` (`:516-537`), which a plain cmd never prints;
- `terminated_on_disk`/`all_offline` read `run.sandbox.herdr_home()` (`:575-596`);
- `SessionSmokeRun.sandbox: Sandbox` (`:413`) has no live meaning.

So the implementer will be tempted to make `sandbox` optional and "skip what doesn't apply". That is
exactly how a background write slips back in.

**Fix:**
- Add a separate `LIVE_PLAN` with these steps, and nothing else:
  1. `server_ready`;
  2. `exclusive` (the app's check, B3);
  3. `launch`;
  4. `first_prompt`;
  5. `echo`;
  6. `terminate`;
  7. `pane_ended`;
  8. `terminated_flag_on_disk`;
  9. `stop_all`;
  10. `all_offline`;
  11. `server_stop`.
- Give it its own run type, `LiveSmokeRun { flags_home: <data>\live-herdr, lane, out }`, with no
  `Sandbox` in it, so `write_hook_at` is unreachable by type.
- `attached` for live waits for `Status::Running` plus `at_prompt` only.
- Add a unit test with the fake `Driver` asserting the live plan's call list exactly, and that no
  `background*` or `restart` call is ever made.

### B2. "cmd.exe, so no profile scripts" is false: AutoRun runs

`sandbox_config` (`gpui/terminal/src/sandbox_server.rs:81-87`) sets `default_shell = '<SystemRoot>\System32\cmd.exe'`
and calls that "no profile scripts". D3 and research §6.4 rely on it.

But `cmd.exe` started without `/D` runs `HKCU\Software\Microsoft\Command Processor\AutoRun`, and the
HKLM one, on every start:
- clink injection writes its history and log under `%LOCALAPPDATA%\clink`;
- conda init, doskey macro files, or any user script can run too;
- a macro can even redefine `echo`.

These writes all land outside the scoped hashes. And it runs in a live worktree, as the user's
medium-IL token, inside the Job.

**Fix:**
1. Make the live pane's shell `cmd.exe /D`, if the fork's config can carry arguments (verify
   `default_shell` parsing or a `default_shell_args` key in the fork). Prove it in a sandbox run by
   setting a throwaway HKCU AutoRun that writes a marker file into the sandbox. With `/D` the
   marker must not appear.
2. Either way, `live-smoke.ps1` pre-flight reads both AutoRun values with
   `Get-ItemProperty -ErrorAction SilentlyContinue`, read-only. It refuses the run if either is
   non-empty, unless the human clears it for the run or `/D` is proven. Record the values in the
   run folder.
3. Correct the doc comment at `sandbox_server.rs:79-80`, which repeats the same false claim.

### B3. The exclusivity check can start the live herdr, or pass on a bad answer

D3 says a launch is refused where the live herdr "already has a pane, checked with a read-only
`pane list`". The design is silent on what happens when:
- **the live herdr is down.** `LiveReadOnly` (`gpui/terminal/src/herdr.rs:474-485`) only limits the
  argv. Nothing proves that stock herdr's `pane list` (or `status`), run with Tauri's
  `XDG_CONFIG_HOME` and no server, never spawns a server. A multiplexer CLI that auto-starts its
  daemon would start a herdr in the live home, which breaks rule 3 outright.
- **the client's version differs from the server's.** `discover_exe` (`herdr.rs:421`) picks
  `KEITORA_HERDR_BIN`, then PATH, then the newest `~\.herdr` release. That need not be the binary
  Tauri pins. A protocol mismatch can produce an error, or an empty or partial list.
- **the list is empty or scoped.** If herdr scopes `pane list` to a default session, or returns
  `[]` on mismatch, the check fails open: no panes means "free".
- **`cwd` is `None` or differs.** `PaneInfo.cwd` is `Option` (`herdr.rs:569-585`). A Tauri agent
  that `cd`'d into a subfolder doesn't equal the worktree path.

**Fix: the order is fixed and fails closed.**
1. Read the live markers and the PID's liveness, as `read_live_server` does
   (`session_smoke.rs:368-399`). Probe the live API pipe with `WaitNamedPipeW(name, 1)`, never
   opening it. If the markers are missing, the PID is dead or the pipe is absent, **refuse the
   launch, and never run any herdr command against the live home.**
2. Run `status server --json`. It must say `running`, its `socket` must equal the live API socket,
   and its `protocol` must equal the one the client binary reports. Otherwise refuse.
3. Run `pane list`, then:
   - an unparsable result refuses;
   - a pane with `cwd: None` counts as a conflict;
   - a pane whose cwd is the worktree, under it, or above it (normalised: case, slashes,
     `\\?\`, trailing `\`) is a conflict.
4. Add a positive control. The report records the live pane count, and the script makes the human
   confirm it against what Tauri shows (`> 0` while Tauri runs sessions). An empty list from a
   busy Tauri is a refusal, not a pass.
5. Verify, before the live run, against a stock herdr in a scratch home (no server): `status` and
   `pane list` exit non-zero and no server process appears. Record that as a sandbox test or a
   script step.
6. Keep the check app-side only. The proposal's final section says "the script checks the worktree
   has no live herdr pane". Change that to "the script reads the app's `exclusive` step from the
   report". The script must never run herdr: research §6.1 already explains why.

---

## Majors

### M1. `LiveSignoff` can't be "minted only by `launch::choose`" across these crates

D2: `ServerScope::PreviewLive` is "constructed only from a `LiveSignoff` token", which exists only
after the env check in `cli.rs` and `launch::choose`.

The problem:
- `launch::choose` is in `keitora-ui-backend-real` (`gpui/backend-real/src/launch.rs:36-57`).
- The server and its home are in `keitora-terminal` (`sandbox_server.rs`), which does **not** depend
  on backend-real (`gpui/terminal/Cargo.toml`).
- So a backend-real token can't be required by a terminal-side constructor.
- And a token defined in `keitora-terminal` with a `pub` constructor can be minted by any caller.
  The type rule the design claims doesn't exist.

The existing `SandboxServer` rule is also easy to bypass the same way, by adding a second
`SandboxHome` constructor:
- if it skips `check_shell_env`, the marker or `is_under(cwd, root)` (`:918-927`), the sandbox
  checks are loosened;
- if it reuses `root` as "the allowed cwd root", every live cwd under it becomes launchable.

**Fix:**
- Define `LiveSignoff` in `keitora-terminal`, the lowest crate both sides use. Give it:
  - a private field;
  - no `Default`, `Clone` or `Deserialize`;
  - one constructor, `LiveSignoff::check(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Self, String>`,
    which **itself** reads `KEITORA_GPUI_LIVE_HOME == "signed-off"`. Every mint then re-checks
    the sign-off, whoever calls it.
- Add it to `disallowed-methods` in the app's and backend-real's `clippy.toml`, allowed only at
  `launch::choose` and `main.rs`.
- Make the live home a **separate type** (`LiveServerHome`), not a `SandboxHome` constructor:
  - its `create` checks an `AllowedCwds` set (exact normalised match);
  - its `run_agent` is a `Refused` that doesn't even reach `classify_sandbox`;
  - `check_pane_env` takes the live key set.
  - `SandboxServer` becomes generic over a sealed `ServerHome` trait, or takes an enum it matches
    exhaustively.
- `focus::sandbox::plan` (`gpui/app/src/focus/sandbox.rs:48-60`) takes the token from `Launch`,
  never from `opts`.
- **Don't put the live scope in `Home.sandbox`.** `is_live()` (`real.rs:137`),
  `writable_registry()` (`:129`), the settings' `writable()` and the tasks' `writable_store()` all
  key off `sandbox.is_none()`. Setting `sandbox: Some(<data>\live-herdr)` to "keep a host" would
  re-enable every live write. Instead, add a `live_signoff` field and change `with_parts`
  (`real.rs:621`) to `(home.sandbox.is_some() || home.live_sessions.is_some(), …)`.
- Add a test: a live home **with** a host still has `is_live()` true, and still refuses registry,
  settings and task writes, with the registry bytes unchanged.

### M2. The pane and server env inherit the app's whole env; the inert set covers 3 keys

`HerdrEnv::base` (`herdr.rs:216-258`) strips only `HERDR_*` and `KEITORA_PERF_*`. The live server,
and so every pane, inherits everything else the GPUI process has:
- `KEITORA_GPUI_LIVE_HOME=signed-off` and `KEITORA_GPUI_DATA_DIR`. The sign-off reaches anything
  started from the pane.
- When the human runs the script from a terminal inside the Tauri app (a live herdr pane), the
  pane also gets:
  - `KEITORA_PANE=1`, the marker that arms the global Antigravity hook
    (`src-tauri/src/hooks.rs:353-356`);
  - `KEITORA_BIN`;
  - `KEITORA_LAUNCH_HOOKS`;
  - any `KEITORA_PROJECT`.
- Any `GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`/`GIT_CONFIG_*` in the parent.

D3's inert env sets only `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and maybe `KEITORA_PROJECT`.

**Fix:**
- The live server's env removes every inherited `KEITORA_*` and `GIT_*` (case-insensitive), then
  sets:
  - the inert `KEITORA_HOME`, `KEITORA_CONFIG_HOME` **and** `KEITORA_PROJECT` unconditionally,
    without waiting on Q8;
  - the XDG carriers.
- The live pane env check allows exactly those keys, plus `PATH` (System32 and SystemRoot) and
  optionally `PROMPT` (see m8).
- Add a test on the built server `Command`: no `KEITORA_GPUI_*`, `KEITORA_PANE`, `KEITORA_BIN`,
  `KEITORA_LAUNCH_HOOKS` or `GIT_*` survive.
- The script refuses to run when `HERDR_PANE_ID`, `KEITORA_PANE` or `HERDR_SOCKET_PATH` is in its
  env (it's inside a Keitora pane). Or it starts the app with a scrubbed env.

### M3. Resume bypasses `launch()`; persisted flags relaunch live shells unprompted

`Sessions::resume` (`gpui/backend-real/src/sessions/mod.rs:217-227`) runs on every server start. It
relaunches every flag that is `live && !terminated` through `target_key` → `launch_target`, not
`launch`.

If the exclusivity check and the cwd allowlist are added in `launch()` (where `target()` is, `:394-407`),
a resume skips them.

With any persistent data dir, these all relaunch shells into live worktrees with no user action:
- an interactive live run that quits without Stop all;
- a crash, or a Job kill;
- a daemon restart.

**Fix:**
- Put the allowlist and the exclusivity check inside `launch_target` (or `launch_steps`), the one
  path both reach. Test that a resume into a conflicting worktree is refused.
- On `PreviewLive`, don't resume at all: a plain shell has nothing to resume. Either `boot` skips
  `resume`, or `launch_steps` never sets `live: true` on live.

### M4. D6 opens interactive live managed runs beyond the sign-off

D6 allows `--live-home --terminals managed` whenever the env var is set. A plain interactive run is
not quiet:
- OS notifications are on;
- the agent-update schedule runs `claude/codex/agy --version` plus an HTTP check, which is agent
  CLI execution;
- the UBT process scan runs;
- every user click is a live launch.

None of this goes through the guard script. The human signed off **one guarded smoke**.

**Fix:** in #132:
- `--live-home --terminals managed` is accepted **only with `--session-smoke`**, which forces quiet
  mode and shell mode;
- interactive live managed stays refused (`cli.rs:1157-1162` keeps its arm for the non-smoke case)
  until the evidence is reviewed and the human signs off that separately.

If interactive is kept, quiet mode must be forced on every live managed run, not just the smoke.

### M5. The attribution rule fails every run, or gets loosened until it passes nothing

D7: "a change fails the run when … its holder is a preview PID". But the preview holds **every**
registered project's task DB:
- `ReadStores` keeps long-lived handles (`real.rs:177`);
- the 2.5 s poll opens each DB in turn (`poll.rs:48-80`).

So any Tauri write to any task DB during the run shows `keitora-gpui` among its holders and fails.
Research §6.3 notes this, and the proposal's rule contradicts it.

**Fix:**
- A change fails when any of these holds:
  1. its path is outside the noise list;
  2. it is the lane DB's semantic change (the row dump);
  3. across all samples, the changed file's holders were **only** preview PIDs (no `keitora-app`,
     no `keitora` CLI).
- In quiet mode, the preview opens only the lane's project DB, so it holds exactly one live DB
  (see M6).

### M6. Read-only SQLite opens can create `-wal`/`-shm` and wake Tauri's DB watchers

`open_ro_conn` (`crates/keitora-tasks/src/local_store.rs:87-115`) is plain
`SQLITE_OPEN_READ_ONLY`, not `immutable`:
- On a WAL database, a read-only connection creates `-wal` and `-shm` when they're missing and the
  folder is writable.
- It also writes read marks into `-shm`.
- It never checkpoints or deletes them on close.

The preview opens every project's DB every 2.5 s (`poll.rs:23`, `:72-77`), plus `ReadStores`. So it
can:
- leave new files beside Tauri's DBs;
- fire Tauri's debounced fs watchers on `-wal`/`-shm` for every project. Their handler runs
  `pipeline::on_db_event`, which runs any pending `drive_requests`/`dispatch_requests` (research
  §1.3).

The noise list tolerates every `-wal`/`-shm`, so none of this would show up.

**Fix:**
- Quiet mode restricts the poll, `ReadStores`, the overview and the activity reads to the smoke
  lane's project. Other projects are listed from the registry only, with no DB open.
- `live-smoke.ps1` records which `-wal`/`-shm` files exist at T0. A `-wal`/`-shm` that **appears**
  for a project other than the lane's fails the run. One for the lane's project is reported as
  preview-attributable, for the human.

### M7. The leftover-server and live-server detection in the snapshot script can't see what matters

**Leftovers.** The preview's server runs the `--herdr-patched-bin` image, not anything under
`live-herdr`. Q7's "lists `<data>\live-herdr` as a known isolated leftover folder" adds a path
pattern that never matches a process:
- `gpui-live-snapshot.ps1:164-168` matches `ExecutablePath`;
- the home appears only in env and pipes.

**The live server.** It is "any `herdr.exe`/`keitora-herdr.exe` whose command line ends in `server`"
(`:110-119`, `:150-163`). The user's mock-managed preview server (`<default data>\herdr`, detached)
satisfies "a live server exists" even when Tauri's herdr is down.

**Fix:**
- **Live server:** the PID from the live API marker (`<KEITORA_HOME>\herdr\config\herdr\herdr.sock`,
  a read-only file read), with its start time.
- **Leftovers:** any process whose `ExecutablePath` equals the resolved `$HerdrBin` and wasn't
  present at T0, plus any `\\.\pipe\` name containing the run's data dir (listing only, never
  opening). Also check the report's `server_stop.pid_gone && job_empty`.
- A mock-managed preview server present at T0 is recorded by PID and start time, and must be
  unchanged at T1.

### M8. The worktree, git state and other likely write targets aren't compared

The hash scope is "files the preview could write". That begs the question: it misses everything not
predicted. Uncovered:
- **The lane worktree itself:** the pane's cwd, AutoRun side effects, anything typed;
- **its git state:**
  - the worktree's gitdir (`<main>\.git\worktrees\<wt>\index`, `HEAD`, `logs\HEAD`);
  - untracked or ignored files;
  - the main repo's `.git\config`;
- `.claude\settings.local.json` and `.codex\hooks.json` in that worktree;
- the **default** preview data dir (`%LOCALAPPDATA%\com.keitora.gpui-preview`), which a temp-data-dir
  run must not touch at all;
- `HKCU\Software\Classes\AppUserModelId\com.keitora.gpui-preview` (the vendored notifier writes
  `DisplayName` on first use, `gpui/vendor/gpui-pre-windows/src/system_notifications.rs:191-197`);
- both AutoRun values (B2);
- `%LOCALAPPDATA%\CrashDumps`.

**Fix:** at T0 and T1, read-only:
- `git --no-optional-locks -C <wt> status --porcelain=v2 -z --untracked-files=all --ignored=matching`.
  `--no-optional-locks` is required: plain `git status` rewrites the index itself.
- `git -C <wt> rev-parse HEAD`;
- the size and mtime of the worktree gitdir's `index`, `HEAD` and `logs\HEAD`;
- a size/mtime listing of the worktree's top level, `.claude\` and `.codex\`;
- a recursive listing of the default data dir;
- the AUMID key's values and both AutoRun values.

Any difference fails. The worktree has no Tauri session (B3), so nothing else should write there.

### M9. The live report and the "evidence" carry real project and worktree names

`write_report` (`session_smoke.rs:729-748`) scrubs only the sandbox root, the user name and the host.
On live, the report holds:
- the registry key, the resolved name and the worktree (`"lane": "<key>/<wt>"`);
- error strings with real paths.

It also prints to stdout. Sequencing step 6 says "record the evidence", and the repo is public
(AGENTS.md).

**Fix:**
- The live report writes the lane as `proj/main`, and scrubs:
  - the project root and worktree path;
  - the registry key and resolved name;
  - the user name and host.
- Anything committed under `plans/` is that scrubbed form, checked against the local denylist hook.
- The raw run folder stays in `%TEMP%`.

### M10. Nothing bounds the app's exit; a hung app keeps the live-home server alive

The Job is kill-on-close (`gpui/terminal/src/isolated/win.rs:360-392`, `job.rs`). Its handle has no
breakaway, so the server and its cmd/ConPTY children die exactly when the GPUI process exits.

But if the app hangs on quit, the server lives on:
- `TEARDOWN_WAIT` is only 200 ms (`focus/sandbox.rs:126`, `:328`);
- a stuck UI thread or worker keeps the process alive.

The script "never kills anything" and waits on `& $Exe` with no timeout.

**Fix:**
- The script starts the app with `Start-Process -PassThru` and waits with a timeout (180 s). On
  timeout, it terminates **only that PID**, by its handle, never by name. That closes the Job. It
  then records the failure and stops.
- This is the one kill allowed. It is the script's own child, in line with "kill by PID only".

---

## Minors

1. **The data dir must be validated, and enforced for the smoke.**
   - `identity::data_dir` can return `DataDir::None` (an invalid or relative value, or one inside
     the Keitora home). `PreviewLive` must refuse then, never fall back.
   - It must also refuse a data dir that overlaps a registered project root, a worktree or a task
     DB folder. `LiveHomes::from_env` (`gpui/backend-real/src/sandbox.rs:75-97`) doesn't list those.
   - Enforce Q3 in code: `--session-smoke --live-home` is refused unless `KEITORA_GPUI_DATA_DIR` is
     set.
2. **The pipe check needs both managed homes.** It should compare against the managed home of the
   **default** data dir (the installed preview's server) as well as `<data>\herdr`. With a temp
   data dir, those are different folders.
3. **A marker written on first use proves nothing.** Research §2.4's
   `keitora-gpui-live-home.toml` is created by the code that then checks it, so it's circular. Use
   a structural check: the home must equal `<validated data dir>\live-herdr` exactly.
4. **The overlay on live (D4).** Besides un-staling, `known` sets other lanes `offline`/`absent`
   (`gpui/backend-real/src/sessions/overlay.rs:106-110`), and `terminated_keys` (`:156-158`) comes
   from the preview's flags. A worktree the preview once used, and Tauri now runs, would then read
   offline or terminated in the preview. On live:
   - apply `known` and `terminated` only to lanes in `live` (a running preview pane);
   - leave every other row exactly as the DB has it, stale.
5. **Single instance and AUMID (g).**
   - The lock (`keitora-gpui-preview-<fnv(state path, exe)>`) can't meet an installed preview:
     different state path with the temp data dir, and a different exe.
   - But two different builds on the default data dir both target `<default>\live-herdr`.
     `start`'s pipe probe refuses the second, but they share `sessions.json`. Add a named mutex
     keyed on the live-herdr home path.
   - The AUMID is the installed preview's string by design. In quiet mode, never create the
     notifier: no post **and no dismiss**, because `dismiss_system_notification` also writes the
     AUMID key.
6. **The updater.** Pass `--updater off` on the live smoke and refuse a release exe. A release
   build's `Pick::Release` (`gpui/app/src/updates.rs:100-115`) can stage an installer. That
   installer's `--stop-managed-server` stops the user's installed preview's server.
7. **Script env hygiene.** Like `e2e.ps1:49-50`, setting `$env:` vars persists in the human's shell
   when the script is invoked with `&`.
   - Pass `KEITORA_GPUI_DATA_DIR` to the child process only.
   - Tell the human to set `KEITORA_GPUI_LIVE_HOME` for the one command, then clear it.
   - The script prints whether it is still set at the end.
8. **The prompt.** `at_prompt` on a cmd that inherits a custom `PROMPT` can miss. Set
   `PROMPT=$P$G` in the live pane env, and allow that key in the live env check.
9. **Processes outside the Job.**
   - Any git the preview runs (worktree enumeration, the diff engine) can start
     `git fsmonitor--daemon` when `core.fsmonitor=true`, and that outlives the app.
   - The preview's own herdr CLI calls are bounded but not in the Job.
   - The after-check should list `git.exe` and `herdr*.exe` processes started during the run whose
     parent was a preview PID. Quiet mode should never open a diff view: refuse `diff_*` on a live
     smoke.
10. **`open_worktree_shell` on live** passes an empty `shell_env` (`real.rs:799-812`). The shell it
    opens inherits the sign-off env. Strip `KEITORA_GPUI_*` there too, as M2 does.
11. **The echo (h).** It is harmless with B2 fixed.
    - The lane comes from `--smoke-lane <registry key>/<worktree>`. The key is
      `ProjectSummary.name`, the registry key, not the resolved name (`session_smoke.rs:104-122`).
    - Without `--smoke-lane`, the run falls back to the active project's first available worktree,
      so keep `--smoke-lane` mandatory on live (D6 already says so).
    - `echo e2e-<hex>-1` is a cmd builtin and writes nothing, once AutoRun can't load doskey
      macros.
    - The script passes `-Project` as the registry key, and says so in its help text.
12. **The log check.** Only `ERROR`/panic lines fail. Tauri errors caused by watcher wake-ups (M6)
    would show here, so keep the stop-and-report behaviour; don't tolerate them.

---

## Answers to the specific checks

- **(a)** Yes, as designed `PreviewLive` can be built without the sign-off, by any crate that
  constructs the terminal-side scope (M1). The existing `SandboxServer` rule holds only while
  `SandboxHome::new` stays its sole constructor. A second constructor bypasses it.
- **(b)** Shell mode does skip `run_agent` and `reset_hook`. But:
  - cmd's AutoRun runs arbitrary user code (B2);
  - the inert env misses inherited `KEITORA_*` and `GIT_*` (M2);
  - `HERDR_*` is stripped already (`herdr.rs:174-181`);
  - git reads go through `GIT_OPTIONAL_LOCKS=0` (`crates/keitora-tasks/src/git.rs:23-28`).
- **(c)** It is racy in both directions. That's harmless only because shell mode writes no row.
  What matters is the down case and fail-open results (B3).
- **(d)** The overlay writes nothing, but it misreports other lanes (minor 4). The poll writes
  nothing itself, but its read-only opens can create and touch `-wal`/`-shm` (M6).
- **(e)** None of them writes:
  - the activity engine is read-only;
  - the diff engine runs only while a diff is open;
  - the perf sampler runs only while its lease is held.

  None holds a long lock: read transactions only, with a 200 ms busy timeout. They do hold handles
  (M5, M6).
- **(f)** No: the scope is circular and misses the worktree and git state. Yes, compare
  `git status --porcelain` before and after, with `--no-optional-locks` (M8). The attribution rule
  needs fixing (M5), and so does leftover detection (M7).
- **(g)** There's no lock collision with an installed preview. The AUMID string is shared on
  purpose, and the notifier's registry write must be avoided (minor 5).
- **(h)** See minor 11. Above all, the plan itself must change (B1).
- **(i)** Two ways:
  - a hung app (M10);
  - processes outside the Job, such as the git fsmonitor daemon (minor 9).

  Otherwise the kill-on-close Job without breakaway (`gpui/terminal/src/job.rs`) bounds the server
  to the app's life, and `verify_start` refuses a detached daemon (`sandbox_server.rs:754-759`).

## Verdict

**Yes, the design changes materially**, though its shape holds:
- its own scope;
- shell mode and no hook rows;
- a Job-bound server;
- quiet mode;
- a guarded script.

What must change before the live smoke:
1. **A separate live smoke plan and run type**, with no background, no relaunch and no restart
   (B1).
2. **AutoRun handled**, with `/D` or a refusal (B2).
3. **A fail-closed exclusivity protocol** that never runs a herdr command against a live home
   that isn't up, and never passes on an empty or unknown answer (B3).
4. **The sign-off token in `keitora-terminal`**, re-checking the env on every mint, with the live
   home as a separate type (M1). An inherited-env scrub on the live server (M2).
5. **Checks in `launch_target`**, and no resume on live (M3).
6. **Live managed only with the smoke** in #132 (M4).
7. **The guard script reworked:**
   - the attribution rule (M5);
   - `-wal`/`-shm` creation tracking and single-project reads in quiet mode (M6);
   - marker-based live and leftover detection (M7);
   - worktree and git state (M8);
   - a scrubbed report (M9);
   - a bounded exit (M10).
