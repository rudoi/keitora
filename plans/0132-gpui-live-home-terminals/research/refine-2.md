# 0132 refine 2: adversarial review of the revised live-home design

This is a static read of `proposal.md` ("Refine cycle 1: binding revisions" wins), `research/refine-1.md`,
`research/live-home.md` and the code at `016c3795`. Nothing was built or run. Nothing under the live
Keitora or herdr homes, `%APPDATA%\keitora` or the registry hives was read. Names are placeholders (`proj`,
`main`, `C:\Users\x`).

Severities are as in refine 1:
- **Blocker:** the live smoke must not run until it is fixed.
- **Major:** fix it in #132 before the smoke.
- **Minor:** cheap hardening, or a gap in the evidence.

---

## Blockers

### B4. Read-only SQLite opens write `-shm` under `%USERPROFILE%\.keitora`, and M6 now tolerates it

M6 (binding) keeps the 2.5 s poll on the lane's project DB. The answer to Q5 has the script read that DB
with `py -I` sqlite3 `file:…?mode=ro`. Both are writes under the live Keitora home:
- A project's DB defaults to `~/.keitora/<name>/shared/tasks.db` (`crates/keitora-tasks/src/config.rs:1860`).
- `open_ro_conn` is plain `SQLITE_OPEN_READ_ONLY`, without `immutable` (`crates/keitora-tasks/src/local_store.rs:87-115`).
  On a WAL database, such a connection creates `-wal`/`-shm` when they are missing. It also always writes
  its read marks into the mmapped `-shm`.
- Python's `mode=ro` does the same.

So the design breaks the hard rule "never write under `%USERPROFILE%\.keitora`" twice. M6 even plans to
report the lane's `-wal`/`-shm` as "preview-attributable" instead of preventing it.

These paths open task DBs on live:
- `poll.rs:88-94`;
- `real.rs:279` (`session_rows`);
- `real.rs:537-546` (`hook_sessions`);
- `tasks.rs:77` and `:133-146` (`ReadStores`);
- the activity engine (`crates/keitora-core/src/activity/mod.rs:102`).

Two side effects follow:
- A Tauri DB watcher can wake on the `-shm` touch. That runs `pipeline::on_db_event`, as refine-1 M6 notes.
- Restricting reads to one project, as M6 does, only shrinks the footprint. It does not remove it.

**Fix: a zero-DB quiet mode, replacing M6.**
1. Add `Home.db_access: DbAccess { ReadOnly, None }` (`gpui/backend-real/src/real.rs:69-84`). Only the
   live-smoke home sets `None`.
2. With `None`:
   - `State::session_rows` goes straight to `overlay.sessions_without_db` (`real.rs:269-283`);
   - `hook_sessions` answers empty;
   - `activity_now` answers empty (`real.rs:343-347`);
   - the task board's reads answer `Unavailable` (`tasks.rs:77`, `:133-146`);
   - the poller is created quiet (`poll.rs:118-120`, `Poller::quiet` already exists).

   No step in the live plan needs a DB. The lane's row comes from the overlay, its state from the
   session map and the server.
3. The script never opens a live DB with SQLite:
   - It copies `db`, `-wal` and `-shm` with a plain shared read into the run folder, as `e2e.ps1:63-64`
     already does (`[IO.File]::Open(…, 'Read', 'ReadWrite, Delete')`).
   - It repeats the copy until two consecutive copies hash equal. Other worktrees of the same project
     may have Tauri agents writing.
   - It runs `py -I` sqlite3 on the **copy** only.
   - This replaces the Q5 answer.
4. The invariant becomes simple. No preview PID ever holds a live task DB, `-wal` or `-shm` in any
   Restart Manager sample, and any change to those files is Tauri's. This also simplifies M5: rule 3 of
   its attribution becomes "a preview PID held it at all".
5. **Test** (`gpui/backend-real/src/real_tests.rs`, temp-homed): build a WAL-mode DB fixture in a temp
   project and close it cleanly, so no `-wal`/`-shm` remains. On the live-smoke home with a fake host:
   - run `poll_sessions_once` ×3, `projects_overview`, `worktrees`, `worktree_activity`, a launch, a
     terminate and stop all;
   - assert that no `-wal` or `-shm` exists afterwards;
   - assert that the DB's bytes and mtime are unchanged.

---

## Majors

### M11. `LiveSignoff` in `keitora-terminal` can't be minted in `launch.rs`, and its "re-check" can be faked

The binding M1 puts the token in `keitora-terminal`, minted in `launch.rs` and `main.rs`. That doesn't
work as written:
- `keitora-ui-backend-real` does not depend on `keitora-terminal` (`gpui/backend-real/Cargo.toml:22-30`).
  Its `clippy.toml:72-78` even notes that the terminal entries are inert "unless the crate becomes a
  dependency". So `launch::choose` (`launch.rs:36-57`) can't name the type.
- Refine-1's constructor `LiveSignoff::check(env: &dyn Fn(&str) -> Option<OsString>)` takes an injected
  env. Any caller can pass `|_| Some("signed-off".into())`, so the "re-reads it itself" guarantee is void.
- **Clippy can't scope a ban to files.** `disallowed-methods` is per crate: the nearest `clippy.toml` to
  the crate's manifest applies. Exceptions are `#[allow(clippy::disallowed_methods)]` attributes, which any
  file can add. There is no `clippy.toml` at the repo root, in `gpui/` or in `gpui/app/`, so today the app
  has no bans at all. A ban in a crate also doesn't cover the crate that defines the method.

**Fix:**
1. **Where the token lives.** Put it in `keitora-ui-model` (`gpui/model/src/signoff.rs`). The app, the
   backend and the terminal crate all depend on the model already, so no edge is added and there is no
   cycle. Move `LIVE_ENV` and `LIVE_SIGNOFF` there, and keep `launch.rs`'s `pub use`.

   The alternative is a backend-real → keitora-terminal edge. It is acyclic, but it pulls
   `alacritty_terminal` and windows-sys into backend-real and its `gpui-sandbox` bin.
2. **The token:**
   ```rust
   pub struct LiveSignoff(());            // no Clone, Default, Debug-derive of a constructor, or serde
   impl LiveSignoff {
       /// Reads the process env itself; nothing can inject it.
       pub fn from_process_env() -> Result<Self, String> { check(std::env::var_os(LIVE_ENV).as_deref()) }
       #[cfg(any(test, feature = "test-support"))]
       pub fn for_tests() -> Self { LiveSignoff(()) }
   }
   fn check(v: Option<&OsStr>) -> Result<LiveSignoff, String> { /* == "signed-off" */ }
   ```
   `test-support` is enabled only in `[dev-dependencies]`. That is the same pattern as backend-real's
   `test-support` and keitora-tasks' `live-path-guard`.
3. **Enforcement.** Replace the clippy ban with a `#[test]` that `cargo test` runs:
   `gpui/app/src/signoff_sites_tests.rs` walks `gpui/{app,backend-real,terminal,model}/src/**/*.rs` from
   `env!("CARGO_MANIFEST_DIR")`. It asserts that `LiveSignoff::from_process_env` appears only in
   `backend-real/src/launch.rs`, `app/src/main.rs` and `model/src/signoff.rs`, and that `for_tests` never
   appears outside `#[cfg(test)]` files or modules.

   A clippy entry can be added too, as documentation. It is not the enforcement.
4. **What needs the token:**
   - `LiveShellHome::new` (terminal; M12);
   - `LiveShellPaths::new` (backend-real; M13);
   - `launch::choose` (see M15).

   Each one takes `&LiveSignoff` by reference, so one mint in `choose` covers the run. `main.rs`
   re-mints before building the server, as a second check.
5. **Tests** (`gpui/model/src/signoff.rs`): `check(None)`, `check(Some("yes"))` and `check(Some(""))`
   refuse; `check(Some("signed-off"))` passes. No test sets the process env.

### M12. The live server home: how to keep it out of `SandboxHome` and still reuse the server

The binding M1 says "its own type". The code makes this easy to get wrong:
- `SandboxServer` holds a `SandboxHome` (`sandbox_server.rs:592-609`).
- `create` checks `is_under(cwd, home.root)` (`:918-927`).
- `check_pane_env` keys off `home.shell_env` and `agent_bin` (`:452-505`).
- `run_agent` types into the pane (`:948-957`).

A `root` set to a drive root, the profile or the data dir would pass every live cwd. The same `root`
would also satisfy `require_inside(root, db)` in `reset_hook` (`sessions/mod.rs:482-494`), which is a
live DB write (see M13).

**Fix** (`gpui/terminal/src/sandbox_server.rs`, plus a new `gpui/terminal/src/live_shell.rs`):
1. Make `SandboxServer.home` an `enum ServerHome { Sandbox(SandboxHome), LiveShell(LiveShellHome) }`.
   - The lifecycle uses a shared `fn core(&self) -> (&HerdrEnv, &SocketPaths, &Path /*cmd*/)`. That covers
     `start`, `spawn_and_verify`, `verify_start`, `check_ours`, `stop` and `status`, which never look at
     the cwd or the agent rules.
   - `create`, `run_agent` and the classifier `match` the enum exhaustively.
   - `SandboxServer::home()` (`:612`) becomes `server_home() -> &ServerHome`.
   - `focus/sandbox.rs:306` reads the home's path from it.
2. `LiveShellHome::new(&LiveSignoff, bin, data_dir, allowed: AllowedCwds, gate: LiveGate, forbidden: &[PathBuf], vars)`
   checks the following:
   - The home is exactly `<data_dir>\live-herdr`. This is structural; no marker file is written
     (refine-1 minor 3).
   - `data_dir` is an absolute drive path and doesn't overlap `forbidden`. `forbidden` holds:
     - `%USERPROFILE%\.keitora` and `%USERPROFILE%\.herdr`;
     - `%KEITORA_HOME%`;
     - the default data dir and its `herdr`;
     - `<data_dir>\herdr`;
     - every registered project root, worktree and DB folder. The caller reads these from the registry,
       read-only.
   - The bin folder doesn't overlap the home.
   - The pipe names are at most `PIPE_MAX`. They differ from the live pipes and from **both** managed
     homes' pipes (refine-1 minor 2).
   - `AllowedCwds` holds exactly one path for the smoke: the lane's worktree, canonicalised.
3. `create` on `LiveShell`, before any process is built:
   1. The cwd must equal the allowed path exactly: normalised and canonicalised, with no `.` or `..`.
   2. AutoRun is clear (B2, via `gate.autorun()`).
   3. `gate.exclusive(cwd)` (M14) passes.
   4. `check_live_pane_env` passes. The keys are exactly `KEITORA_HOME`, `KEITORA_CONFIG_HOME`,
      `KEITORA_PROJECT`, `PATH` and `PROMPT`:
      - the three `KEITORA_*` must equal the inert values;
      - `PATH` must be exactly `%SystemRoot%\System32;%SystemRoot%`;
      - `PROMPT` must be exactly `$P$G`.

   Because the check lives in `create`, launch and resume both pass through it. That closes M3 without
   backend-real needing the terminal crate.
4. `run_agent` on `LiveShell` returns `Refused` before `check_agent_path` or `classify_sandbox` runs.
5. The live classifier is `classify_live_shell`: `classify_sandbox` without the `pane run` arm.
6. **Tests** (`gpui/terminal/src/sandbox_server/tests.rs`, with `Counting` fake ops and `FakeRunner`):
   - Each overlap and pipe collision refuses `new`.
   - `create` with a cwd that is a sibling, a parent, a child or a `..` spelling of the allowed path
     refuses, with `ops.run` never called.
   - `run_agent` refuses with zero ops calls.
   - `classify_live_shell(["pane","run",…])` refuses.
   - `check_live_pane_env` refuses an extra key, a missing key, a `HERDR_*`, a `KEITORA_PERF_*` and an
     `XDG_*`.

### M13. Backend side: a session mode enum, not a `root` that "passes"

`Sessions` assumes a sandbox in every step:
- `SessionPaths { root, bin, agent, shell_env }` (`sessions/mod.rs:55-67`);
- `target_in` (`:337`) uses `inside(&paths.root, &dir)`;
- `launch_target` (`:426`) requires `paths.agent.is_file()`;
- `launch_steps` (`:456-462`) calls `reset_hook` and then `run_agent`;
- `boot` (`:163`) always resumes;
- `with_parts` (`real.rs:621`) only builds sessions when `home.sandbox.is_some()`.

**Fix** (`gpui/backend-real/src/sessions/mod.rs`, `real.rs`):
1. Add `pub enum SessionMode { Sandbox(SandboxPaths), LiveShell(LiveShellPaths) }`.
   - `LiveShellPaths::new(&LiveSignoff, herdr_home, inert, lane: (key, wt, dir))` has no `root`, `bin`
     or `agent` field.
   - `reset_hook` takes `&SandboxPaths`, so it can't be called on live.
2. `launch_steps` on `LiveShell` writes the flag, closes any old pane, calls `host.create(dir, live env)`
   and binds. There is no `reset_hook` and no `run_agent`.
3. `target_in` on `LiveShell` accepts only the exact `(key, wt)` the paths were built for. Its dir must
   equal `lane.dir`.
4. `boot` skips `resume` on `LiveShell`, which covers `restart_daemon` (`:557`) too. `restart` (a session
   restart) answers `Unavailable` on live.
5. `Home` gets `sessions: Option<SessionMode>`, with `sandbox` left `None` on live. `with_parts` builds
   sessions on `(Some(mode), Some(host))`, whatever `sandbox` is. `is_live()`, `writable_registry()`, the
   settings' `writable()` and `writable_store()` stay keyed off `sandbox`.
6. `Home::live_smoke(&LiveSignoff, …)` sets:
   - `scan_processes: false` and `ubt_log: None`;
   - `scope: Some(key)` (M16);
   - `db_access: None` (B4);
   - `sessions: Some(LiveShell)`.
7. **Tests** (`sessions/tests.rs` and `real_tests.rs`, temp registry, fake host):
   - A live home with a host still has `is_live()` true, and still refuses registry, settings and
     task-store writes. The registry bytes are unchanged.
   - A launch's host calls are exactly `[create]`. There is never a `run_agent`, and no task DB is
     opened (B4's fixture).
   - With `live:true` flags on disk, `boot` makes no `create` call.
   - `session_restart` refuses.
   - A launch for another worktree of the same project refuses with no host call.

### M14. The exclusivity gate (B3) as written can't be implemented, and fails open in two places

1. **"Its socket and protocol must match the markers" is impossible.** A marker is `pid:nanos`
   (`isolated/rules.rs:131-145`) and carries no protocol. Refine-1 compared the protocol with "the one
   the client binary reports", but the only live calls allowed are `status` and `pane list`.

   **Fix:**
   - Run the client as **Tauri's own pinned herdr**: the registry's `herdr_bin`
     (`crates/keitora-tasks/src/config.rs:609-618`), read-only through `UserConfig::load_from(&home.registry)`.
     Fall back to `discover_exe` (`herdr.rs:421-447`) only when it is unset.
   - Then require `status.running`, `status.socket` equal to the live API socket (normalised), and
     `status.protocol.is_some()`. Record the version and protocol in the report.
2. **Never confirm the pipe with `pipe_server_pid`.** It opens the pipe with `CreateFileW`
   (`isolated/win.rs:43-90`), which is a client connection to the live herdr. That is outside
   markers + `status` + `pane list`.

   The only allowed probe is `RealOs::pipe_probe`, `WaitNamedPipeW(name, 1)` (`win.rs:311-322`). It
   doesn't open or connect. `PipeProbe::Other(_)` is a refusal. The PID can't be tied to the pipe without
   opening it, so the tie is the `status.socket` check.

   Also add the following (refine-1 found no PID-reuse guard):
   - both markers name the same PID;
   - that PID is alive, and its image's file name is `herdr.exe`;
   - its creation time is no later than the markers' `nanos` timestamp.
3. **`pane_list` drops entries silently.** `HerdrClient::pane_list` is `filter_map(parse_pane)`
   (`herdr.rs:730-737`), so a pane entry missing an id disappears. B3 says "an unknown answer counts as a
   conflict", and this fails open.

   **Fix:** add a strict `pane_list_strict() -> Result<(usize /*raw*/, Vec<PaneInfo>)>`, and refuse when
   the raw count differs from the parsed count.
4. **Path matching.** Use `std::fs::canonicalize` (a metadata read) on the worktree and on each pane cwd
   before `is_under` in both directions. A failure to canonicalise is a conflict. A pane reached through
   a junction, a `subst` drive or an 8.3 spelling otherwise misses.
5. **`read_live_server` runs `status` with no pipe probe** (`focus/session_smoke.rs:368-399`). It also
   uses `HerdrTarget::live()` (discovery, not Tauri's pin). The live plan reads it before and after, so it
   must use the gate's steps 1-2 too.
6. **Refine-1 B3.5 was dropped.** The binding text checks `pane list` alone (herdr `api/client.rs:123`).
   Nothing yet proves that stock `status server --json` starts no server, or that either call writes
   nothing (see M17).
7. **The script must not run herdr.** B3's "the script also records the live pane count" contradicts
   refine-1 B3.6. The count comes from the report's `exclusive` step.

**Where:** `gpui/terminal/src/live_gate.rs`.
- `LiveGate` sits over a `LiveReads` trait: markers, process, `pipe_probe`, `status`, `pane_list_strict`
  and `autorun`. The real implementation uses `RealOs` and `LiveReadOnly` with the pinned exe.
- `exclusive(cwd) -> Result<ExclusiveFacts { pane_count, status_version, protocol }, String>`.
- `last_exclusive()` on the host feeds the report.

**Tests** (fake `LiveReads`):
- Markers missing or disagreeing, the PID dead, a PID start later than the marker, or the pipe `Absent`
  or `Other`: each refuses, and `FakeRunner.calls()` is empty.
- A socket mismatch, `running:false` or no protocol refuses, with no `pane list` call.
- These `pane list` answers refuse:
  - unparsable;
  - `[]`;
  - a raw/parsed count mismatch;
  - `cwd: None`;
  - a cwd equal to the worktree, under it or above it, with `\\?\`, case, `/` and a trailing `\`
    spellings.
- A clean answer passes with its count.

### M15. CLI and launch: where the gate checks go, and what `choose` must return

`cli.rs` has no env access: `parse_args` is pure. So "checked in both `cli.rs` and `launch::choose`"
means the CLI rules plus the env check in `choose`, with `main.rs` re-minting.

Today's code refuses the live path in two places:
- `session_smoke_rules` (`cli.rs:1114-1141`) refuses `live_home`;
- `real_backend_rules` (`:1156-1162`) refuses managed terminals on live.

The lane must also be known **before** the backend is built, because the allowlist, the scope and the
server home need it. Today it is picked after the backend starts (`session_smoke.rs:785-790`).

**Fix:**
1. **`cli.rs`:** allow live managed terminals only as
   `--backend real --live-home --terminals managed --session-smoke --smoke-lane k/w`.
   - Refuse with it: `--sandbox`, `--diff`, `--screenshot` and `--updater release`. Force the updater
     off.
   - Keep the non-smoke `Managed if live_home` refusal.
   - Tests: the full accept/refuse matrix.
2. **`launch::choose`:** add `live_smoke: Option<(String, String)>` and a validated `data_dir`.
   - `main.rs` passes `shell::identity::data_dir` when it is `DataDir::Local` **and**
     `KEITORA_GPUI_DATA_DIR` was set. Otherwise the run is refused (Q3 enforced).
   - On live with a smoke, `choose`:
     - mints the signoff;
     - resolves the lane read-only (`UserConfig::load_from(&registry)`, then `resolve_worktree_dir_in`,
       then canonicalise);
     - reads `herdr_bin`;
     - collects the registered roots for `forbidden`.
   - It returns `Launch { live_shell: Some(LiveShellLaunch { signoff, lane, herdr_bin, forbidden }) }`.
   - `focus::sandbox::plan` (`focus/sandbox.rs:48-60`) gets a `Plan::LiveShell(&LiveShellLaunch)` arm,
     built **only** from `Launch`, never from `opts`.
3. **Tests** (`launch.rs`, `EnvOverride::isolated()`, temp registry):
   - These are refused: no env, no data dir, an unknown key, an unknown worktree, a worktree missing on
     disk, and a data dir overlapping a registered root.
   - The registry bytes are unchanged after each refusal.

### M16. "Quiet mode polls only the lane's project" is narrower than the finding

Binding M6 limits the poll only. The overview, the worktree list, the activity engine and the board also
load every project (`real.rs:316-339`). With B4's zero-DB mode they open no DB, but they still run git
and read every project's `keitora.toml`.

**Fix:** add a `Home.scope: Option<String>` filter inside `State::load` (`real.rs:291-312`). It keeps
only the lane's registry key, so every reader (`task_dbs`, `worktrees_now`, `target`, overview, board,
diff) sees one project by construction. `LiveActive` is pinned to that key.

**Test:** on a live-smoke home whose temp registry has two projects, `list_projects`, `projects_overview`
and `worktrees` show only the lane's project.

### M17. The allowed live calls may themselves write under the live home

The snapshot script treats `herdr\config\herdr\herdr-(server|client).log` and `herdr\keymap.json` as live
churn (`scripts/gpui-live-snapshot.ps1:44-51`). If stock herdr's CLI appends `herdr-client.log`, or
touches its state dir, on `status server --json` or `pane list`, then every gate run and every
before/after read writes under `%USERPROFILE%\.keitora\herdr\`. The noise list would hide it.

**Fix:**
1. Before the smoke, run one recorded verification step outside `cargo test`:
   - stock herdr (the pinned build), in a **scratch** `KEITORA_HOME` with no server;
   - run `status server --json` and `pane list` once each, then the same against a scratch server the
     step starts and stops;
   - record the exit codes, whether a server process appeared, and every file created or modified under
     the scratch home.
2. If either call writes, tell the orchestrator that the sanctioned calls write herdr's log, and get
   that accepted explicitly.
3. Keep the live calls to the minimum: before, gate and after (three `status` calls, one `pane list`).
4. The script attributes those writes by the call window the report records.

---

## Minors

1. **The live plan's steps** (`session_smoke.rs:228-247`). The binding B1 list drops `exclusive` and
   `terminated_flag_on_disk`, which refine-1 had. Restore both.
   - `exclusive` reports `pane_count`, for the human's positive control.
   - Split `Driver` (`:180-210`) into the core methods and a `SandboxExtras` trait (`restart`,
     `background`, `background_off`). `LiveDriver` doesn't implement the extras.
   - `LiveSmokeRun { backend, source, host, flags_home, lane, scrub, out }` has no `Sandbox`.
   - `attached` waits for `Status::Running` and `at_prompt` only, with no `FAKE_AGENT_BANNER`
     (`:516-537`).
   - Test: the fake driver's call list equals `LIVE_PLAN` exactly. A failure at `echo` still runs
     `stop_all` and `server_stop`.
2. **Scrubbing (M9).** `Scrubber::new(root, user, host)` takes one root (`terminal/src/perf/scrub.rs:41`).
   - Add `with_literal(text, replacement)` and scrub the project root, the worktree dir, the key, the
     resolved name and the worktree name.
   - Test that a report naming them prints only `proj/main`.
3. **Pane XDG carriers.** The sandbox points them into the sandbox (`sandbox_server.rs:231-235`). The
   binding M2 doesn't say where live ones go. Set both to `<data>\live-herdr\inert\…`, never the user's
   XDG.
   - "`HERDR_*` (except the bin path)" is ambiguous: the binary is the program path, not a variable.
   - State it as: strip every inherited `KEITORA_*` (including `KEITORA_HERDR_BIN`), `HERDR_*` and
     `GIT_*`, then set `HERDR_CONFIG_PATH` and `HERDR_SOCKET_PATH`.
   - The env test inspects `Command::get_envs()` on `server_command`'s output (`isolated/rules.rs:297-311`).
4. **AutoRun read.** `keitora-terminal`'s windows-sys features lack `Win32_System_Registry`
   (`gpui/terminal/Cargo.toml:28-38`). Add it, behind an `AutoRunProbe` trait so tests never read the
   real hives.
   - Read `HKCU` and `HKLM\Software\Microsoft\Command Processor\AutoRun` with `KEY_READ | KEY_WOW64_64KEY`.
   - Any value, even empty, refuses. Any read error other than not-found also refuses.
   - Fix the "no profile scripts" comments at `sandbox_server.rs:79-80` and `:10-12`.
5. **Two concurrent smokes.** A non-persisting run takes no single-instance lock (`shell/mod.rs:118-133`).
   Keep `e2e.ps1:37-41`'s gate in `live-smoke.ps1`: refuse if any `keitora-gpui` runs.
6. **The script's own git** (M8). `git status` can start `git fsmonitor--daemon`, a leftover process,
   when `core.fsmonitor` is set. Use
   `git --no-optional-locks -c core.fsmonitor=false -c core.untrackedCache=false …`.
   - Quiet mode should skip the activity engine's git, which B4's empty `activity_now` already does.
7. **Env leaks into the live run.**
   - `Home::live()` resolves the registry through `user_config_path()`, which honours
     `KEITORA_CONFIG_HOME` (`config.rs:1060-1070`).
   - `e2e.ps1:49-50` sets that var in the session, and `Stop-Run` exits before clearing it (`:30-34`,
     `:102`).
   - `live-smoke.ps1` must refuse when `KEITORA_CONFIG_HOME`, `KEITORA_HOME` or any
     `KEITORA_GPUI_SANDBOX` is set in its env. Otherwise the "live" run silently uses another registry.
8. **Backend-boundary quiet.** D5's switches are app-side.
   - Also refuse `perf_subscribe` and the agent-CLI version and update calls in `RealBackend` when the
     home is the live smoke's, so no UI path can start them.
   - Test that each answers `Unavailable` with no process spawned.
9. **(g) holds by construction.** A smoke doesn't persist, so `Features` stays default: no OS
   notifications, no lock and no `updates_dir` (`shell/mod.rs:118-133`).
   - Add a test that `--session-smoke --live-home` plans `os_notifications: false` and `updates_dir: None`.
10. **Snapshot script (M7).**
    - List pipes with `[IO.Directory]::GetFiles('\\.\pipe\')`, which only enumerates names.
    - Match names containing the run's data dir.
    - Leftovers are processes whose `ExecutablePath` equals `$HerdrBin` and that are new since T0.
    - The live server is identified by the marker PID and its start time, not by `\sserver\s*$`
      (`gpui-live-snapshot.ps1:110-119`, `:150-168`).

---

## Answers

### 1. Does each revision close its finding?

| Finding | Closed? | What's left |
|---|---|---|
| B1 | Yes, with minor 1 | The two missing steps and the split `Driver`. |
| B2 | Yes, with minor 4 | The registry feature, fail-closed reads, and the doc comments. |
| B3 | No | M14: the protocol check is impossible, `pane_list` fails open, `read_live_server` is unguarded, the auto-start proof was dropped, and the script pane count contradicts B3.6. |
| M1 | No | M11 and M12: the crate placement, the faked re-check, and file-scoped clippy. |
| M2 | Mostly | Minor 3: the carriers and the exact live pane-env set. |
| M3 | Yes, if moved | The check goes into the live server's `create` (M12), which backend-real can't skip, and `boot` skips resume (M13). |
| M4 | Yes | The CLI matrix is in M15. |
| M5 | Yes | Simpler with B4. |
| M6 | No | B4 (zero DB) and M16 (scope). |
| M7, M8, M10 | Yes | Minors 6 and 10. |
| M9 | Yes, with minor 2 | The scrubber extension. |
| (g) | Yes | Minor 9. |

**Can anything still:**
- **write a live file?** Yes, until B4 is fixed: the `-shm`/`-wal` from the app's and the script's
  read-only SQLite opens. Also possibly herdr's client log from the allowed calls (M17). Nothing writes
  the registry (#139's bans). No hook row is written once M13's enum keeps `reset_hook` out of reach.
- **reach the live herdr beyond markers + `status` + `pane list`?** Only if an implementer confirms the
  pipe with `pipe_server_pid`, which is a `CreateFileW` connect (M14.2). Otherwise no: `LiveReadOnly`
  holds (`herdr.rs:474-485`), and `uses_preview_server` keeps the real backend off any managed server
  (`focus/sandbox.rs:65-67`).
- **leave a process running?**
  - The server, its cmd and its conhosts are Job-bound.
  - The CLI calls are bounded and killed by handle (`herdr.rs:500`).
  - The app's exit is bounded by M10.
  - Remaining: a git fsmonitor daemon from the script's or the app's git (minor 6).
- **collide on pipes or folders?**
  - Two concurrent smokes (minor 5).
  - A data dir overlapping a registered root (M12.2's `forbidden`).
  - The managed pipes of both data dirs (M12.2).
  - Otherwise the temp `<data>\live-herdr` and `start`'s pipe probe (`sandbox_server.rs:663-669`)
    separate them.

### 2. Is it implementable without circular dependencies?

| Piece | Implementable? | How |
|---|---|---|
| `LiveSignoff` | Not as written | Put it in `keitora-ui-model` and enforce it with a source-scan test, because clippy can't scope a ban to files (M11). |
| A separate live server home | Yes | `ServerHome` enum in keitora-terminal (M12) plus `SessionMode` in backend-real (M13). No new crate edge. |
| The scrubbed env | Yes | Inside `LiveShellHome::new` over `HerdrEnv::base`, which is crate-visible (`herdr.rs:216`). |
| Quiet mode, lane's project only | Yes | The lane must be resolved in `choose`, before the backend exists (M15). Filter in `State::load` (M16) plus zero-DB (B4). |
| B3 probe without opening the pipe | Yes | `WaitNamedPipeW(name, 1)` via `RealOs::pipe_probe`, already in the tree. Never `pipe_server_pid`. The pipe-to-PID tie is `status.socket` (M14). |

### 3. Implementation sequence

Each step is one commit, and `cargo test --workspace` stays green. All tests are temp-homed, use fakes for
every OS and herdr call, and run under `EnvOverride::isolated()` where they touch keitora-tasks.

1. **`keitora-ui-model`: `signoff.rs`.** `LiveSignoff` and the moved consts. Tests: the pure `check`.
   The app gets `signoff_sites_tests.rs`, the source scan (M11).
2. **`keitora-terminal`: `live_gate.rs`.** `LiveReads`, `pane_list_strict`, `AutoRunProbe` and the
   Registry feature. Tests: every refusal in M14 and minor 4, each with zero runner calls before the
   failing step.
3. **`keitora-terminal`: `live_shell.rs` and the `ServerHome` enum in `sandbox_server.rs`.** Tests: M12.6,
   and the env test of minor 3.
4. **`keitora-ui-backend-real`: `SessionMode`, `LiveShellPaths`, `Home::live_smoke`, scope, `DbAccess`,
   quiet refusals.** Files: `sessions/mod.rs`, `real.rs`, `poll.rs`, `tasks.rs`. Tests: M13.7, B4.5, the
   M16 test and minor 8.
5. **`launch.rs` and the app's `cli.rs`, `main.rs`, `focus/sandbox.rs`.** `choose` with the lane,
   `Plan::LiveShell`, and the host built from `LiveShellHome`. Tests: M15, and minor 9's features test.
6. **`focus/session_smoke.rs`.** `LIVE_PLAN`, `LiveSmokeRun`, `LiveDriver`, `read_live_server` over the
   gate, and the scrubbed report. Tests: minors 1 and 2.
7. **Scripts.** `plans/0132-…/live-smoke.ps1`: the pre-flight checks (env, AutoRun, quiet machine), the
   copy-then-read DB dump, Restart Manager samples, git with `-c core.fsmonitor=false`, the timeout, and
   the scrubbed report. Also update `gpui-live-snapshot.ps1` (minor 10). Dry-run against a sandbox laid
   out like the live home.
8. **The scratch verification (M17).** Record it, and message the orchestrator with the result.
9. **D8's sign-off text**, then the orchestrator's go, then the one live smoke.

### 4. Rules check

- **Live herdr only via markers, `status` and `pane list`.** It holds with M14.2 (no `pipe_server_pid`)
  and M14.5 (gate `read_live_server`). Each gate is one `status` and one `pane list`, and the plan has
  three `status` calls in total.
- **No writes under `%USERPROFILE%\.keitora` or `%APPDATA%\keitora`.** This fails today, through B4 (the
  app's and the script's SQLite opens) and possibly M17. The registry side holds (#139).
- **No keitora-tasks method that saves internally or resolves a default path.**
  - The new code uses only `UserConfig::load_from(&home.registry)`, `resolve_worktree_dir_in` and
    `effective_config` (read-only).
  - No `LocalStore::open` is reachable on live once M13's `reset_hook(&SandboxPaths)` lands.
  - `Home::live()`'s `user_config_path()` is the existing single allowed site.
  - `FlagStore` writes only `<data>\live-herdr`.
- **Tests are temp-homed and quiet.**
  - Every test in step 3 above uses temp registries, fake `SandboxOps`, `LiveReads`, `AutoRunProbe` and
    `FakeRunner`, with no herdr spawned and no real hive read.
  - The only real-herdr step is M17's scratch verification, kept out of `cargo test`.

## Verdict

**The design does not change materially.** Its shape holds:
- a sign-off-gated, Job-bound server of its own;
- shell mode with no hook rows;
- a fail-closed exclusivity gate;
- a separate live plan;
- a guarded, timed script.

Three binding points must be rewritten before implementation:
- **M6 becomes zero-DB (B4).** This is the one real tightening: the preview opens no live task DB at all,
  and the script reads only copies.
- **M1 moves the token to `keitora-ui-model`** and enforces it with a source-scan test, not file-scoped
  clippy (M11). The live home is an enum arm (M12, M13).
- **B3 drops the marker-protocol check**, pins Tauri's herdr, parses `pane list` strictly and never opens
  the pipe (M14).

With these, plus the M17 verification, no third refine cycle is needed. A focused code review at
`review_gate` should check that M11-M16 landed as written.
