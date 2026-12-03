# #167: the installed Preview on the user's real projects (opt-in)

Base: gpui-poc 21df1d71. #176 (confirm before Restart, Fresh or Terminate) lands first; this
branch rebases onto it and stays out of `rail.rs` `run_action`. Testing is sandbox and fakes
only: no live run, and nothing touches the live herdr. The human runs it after install.

## Today
- The installed app defaults to the mock backend.
- `--backend real --live-home` (signed off with `KEITORA_GPUI_LIVE_HOME=signed-off`) shows live
  data. Its registry is read only (#139: the active project is preview-local; reorder, remove and
  diff-base are refused), and the #122 guard is on. It has no terminals: `cli.rs`
  `real_backend_rules` refuses `--terminals managed` on the live home unless it is a
  `--session-smoke`.
- #132's live shell server (`SandboxHome::live_shell`, at `<data>\live-herdr`) is the bundled
  keitora-herdr:
  - kept in a kill-on-close Job;
  - inert `KEITORA_*` homes;
  - no agent;
  - every pane create passes the live gate (cmd's AutoRun unset, and no stock-herdr pane in or
    above the folder).
  It serves exactly one lane (`SessionMode::LiveShell { lane }`, one allowed folder), and only for
  the smoke.
- The #126 managed server (`<data>\herdr`) has scratch panes for the mock. It has no
  `SessionHost`, no ownership checks and no gate, so it is not reused here.

## Design

### D1. The opt-in
There are two ways in. Both need the sign-off env var, which the user sets once as a user
environment variable. A shortcut can't set env vars.
- **`--live` flag.** Short for `--backend real --live-home --terminals managed`, and it marks the
  run as real-projects mode. It works in any build.
- **Persisted setting `preview.real_projects`.**
  - It is stored in the mock state file in the app's own data folder.
  - It is read before the backend is chosen, and only for a plain launch: a release build given
    no backend, terminals, sandbox, live-home, smoke, perf or demo argument. That is the
    Start-menu shortcut and the updater's relaunch, which carries no arguments. A dev `cargo run`
    is a debug build, so it never flips.
  - A Settings toggle, "Use my real projects (restart to apply)", writes it from either mode.
  - A shortcut argument alone would not work: the NSIS update relaunch starts the exe with no
    arguments, so the mode would drop after every update.
- **Without the sign-off,** either way refuses with the existing message (exit 2, nothing
  started).
- **Without the opt-in,** the default stays mock.

### D2. What it runs
- The real backend on a new `Home::live_projects`. This is `Home::live()` (the full live registry
  view, read only, with #139's preview-local active project, process scan and UBT tail) plus
  sessions.
- The sessions are plain shells on #132's live shell server, at `<run data>\live-herdr`.
- The lanes are every registered project's worktrees that are on disk. They are resolved read-only
  from the live registry at start, and the server's allowed set is their folders
  (`HomeScope::LiveShell { allowed }` already takes a list). A worktree added while the app runs
  needs a restart; this is noted in the docs.

### D3. Plain shells only, no agents
- A launch creates a shell in the worktree. It is never relaunched on its own, restarted or
  resumed, never resets a hook row, and runs no agent. The user types `claude` or `codex`
  themselves.
- The Keitora hooks those CLIs run are the user's own, exactly as from any terminal.
- Agents launched by the Preview on live data would write the live hook rows, so they are a later
  task (backlog).

### D4. The live gate on real projects
- The smoke keeps the strict gate.
- Real-projects mode uses a "shared" policy (`LiveGate::shared`):
  - AutoRun must be unset, as before.
  - A worktree where stock herdr has a pane, in the folder or above it, is still refused: never two
    sessions in one worktree.
  - Stock herdr that is provably down counts as clear. `live_server` already answers `None` when
    there are no markers or the marker's PID isn't alive.
  - A verified running server with an empty pane list also counts as clear.
  - Every doubtful answer still refuses: bad markers, a reused PID, a missing pipe, a bad status,
    or a pane list that doesn't parse.
  - Contact with the live machine is still only `status` and `pane list`, through the user's
    pinned herdr.
- I've asked the orchestrator to confirm this policy.

### D5. Task DB writes
- Board edits write the real task DB in real-projects mode only. It is the same DB the CLI writes:
  `writable_store` opens `config.tasks.db_path` for writing when the home is real-projects.
- The live smoke and plain `--live-home` stay read-only.
- Registry writes stay refused (#139), and the #122 guard stays.

### D6. The data folder
- The live shell server lives in `<run data>\live-herdr`.
- The installed app's default data folder is on the live-homes list. It is there so that sandboxes
  and dev runs stay clear of it, and `assemble` refuses any overlap with that list.
- In real-projects mode the run's own data folder is carved out of that list and replaced by
  `<data>\herdr`, the mock's managed server home, so that home stays refused. The carve-out
  removes only the run's data folder.
- The overlap checks against registered projects and worktrees stay, shared with the smoke.

### D7. Non-Windows
The live shell server is Windows-only, so the mode refuses on other OSes with a clear message.

## Changes (commits)
1. `feat(gpui-terminal)`: the live gate's shared policy.
   - `live_gate::clear_of_live_panes` returns `Option<ExclusiveFacts>` (`None`: stock herdr down).
   - `LiveGate::shared`. The report keeps the last facts.
2. `feat(gpui-backend-real)`: real-projects sessions.
   - `SessionMode::LiveShell { lanes: Vec<LiveLane>, scope: Option<LaneScope> }`. The smoke has
     one lane and a scope; real projects have every lane and no scope.
   - `Home::live_projects`; `writable_store` allows task writes there.
   - `launch::choose_live_projects` resolves the lanes and shares the data-folder overlap checks
     with the smoke.
3. `feat(gpui)`: the opt-in.
   - The `--live` flag and `real_projects`; the `real_backend_rules` rule is relaxed for this mode
     only.
   - The state file pre-read in `main`, the carve-out, and wiring `real_live_host` to every lane
     with the shared gate.
   - The Settings toggle.
4. `docs(gpui)`: how to turn it on and off, and what it does and doesn't do
   (`gpui/packaging/README.md`).

## Tests (red first where behaviour changes)
- **Gate:** down counts as clear, empty counts as clear, a pane in the folder refuses, a doubtful
  answer refuses. Strict is unchanged.
- **Sessions:** a launch in any lane creates a shell with no agent; a folder outside the lanes is
  refused; restart is refused.
- **Board:** a task edit writes a temp DB on a real-projects home, and is refused on plain live and
  on the smoke.
- **Launch:**
  - lanes come from a temp registry;
  - missing worktrees are skipped;
  - a data folder overlapping a project or worktree is refused;
  - the carve-out keeps `<data>\herdr` refused.
- **CLI:** `--live` expands; the relaxed rule applies to this mode only; the plain-launch rule for
  the persisted setting.
- **Settings:** the toggle writes the key to the mock state file.

## Out of scope (backlog)
- Agents launched by the Preview on live data.
- Picking up worktrees added while the app runs.
- A macOS or Linux live server.

## Refine (one adversarial pass) and revision, approved by the orchestrator

The review found five problems, and the design changed with them:

1. **D4: a down live herdr isn't provable.**
   - A wrong `KEITORA_HOME`, an unreadable marker, access denied, or a herdr still starting all
     read as "down".
   - The shared gate is therefore the strict one, except that a verified running server's empty
     pane list counts as clear. A live herdr that reads as down still refuses.
2. **D5: board writes are deferred to their own task.**
   - In the release app, `SqliteBackend::open` creates missing DBs (also under
     `~/.keitora/<name>/shared`) and runs the schema init and the WAL pragmas on the live DB.
   - The #122 guard only arms in test builds.
   - The board stays read-only in this mode.
3. **D1: a user-wide sign-off env var would reach every agent lane.**
   - The installed app's Settings toggle, behind a confirm, is the sign-off there
     (`LiveSignoff::from_opt_in`, minted only in `launch.rs`, as the scan pins).
   - It is stored in its own `preview.json`, apart from the rail's state files (two instances
     could race on those).
   - It is read only for a plain launch of the installed build: a release build with the bundled
     keitora-herdr beside it, on Windows.
   - A failed start falls back to the demo data, so Settings stays reachable.
   - `--live` keeps the env var.
4. **D3: the smoke's inert pane env would break typed agents.**
   - Real-projects panes carry exactly `KEITORA_PANE=1`, plus `KEITORA_BIN` when found and the
     user's own `KEITORA_HOME` / `KEITORA_CONFIG_HOME` when set. The server checks each create
     for exactly those (`LivePanes::Real`).
   - Panes keep the app's `PATH` and get the user's own XDG dirs. The server sets no inert home,
     and inherited `KEITORA_*` (`KEITORA_LAUNCH_HOOKS` included) is dropped.
5. **The overlay would rewrite the user's own agents' rows.**
   - Under live shells the rows stay as written, and no lane is hidden.
   - Only a lane with a preview shell and no row of its own gets a "starting" row.

Smaller fixes:
- Lanes come only from projects with a `keitora.toml`, the same rule the sessions apply.
- The agent-update schedule is off for every live shell home.
- The live folders a live home reads (UBT log, user home) are passed in, so tests name none.

Added from the cutover audit:
- On the live home, OS notifications and the taskbar badge are left to the user's Keitora, which
  posts them for the same rows (`Options::os_attention` / `taskbar_badge`).
- One app per worktree is the gate's pane check, and the guide says so.
- Live panes set `KEITORA_PANE` and `KEITORA_BIN`.
- The guide (`gpui/packaging/README.md`, "Using your real projects") says an update or a
  server restart closes the shells.

Coordination:
- #175 gates hook writes on a token only a real-projects home gives. For now that token is
  `Home::real_projects_signoff`; #175's `HookGrant` replaces it.
- #177 owns lifting the live Restart/Fresh refusals.

## Commits as landed
1. `feat(gpui-terminal)`: the shared live gate. A verified running server with no panes is clear.
2. `feat(gpui-backend-real)`: plain shells in every real worktree (lanes, `Home::live_projects`,
   `choose_live_projects`).
3. `fix(gpui-backend-real)`: the overlay leaves the user's own rows as written.
4. `feat(gpui)`: real-projects shells get the user's Keitora variables, `PATH` and XDG.
5. `feat(gpui)`: `--live` and the installed app's Settings opt-in.
6. `fix(gpui)`: OS notifications and the badge are left to the user's Keitora on the live home.
7. `docs(gpui)`: the guide, and this plan.

## Quality pass (`/code-review high` and `/simplify`)

**Fixed:**
- **The carve-out always refused** (code review, important). It added `<data>\herdr` back to the
  live homes, and that folder lies inside the data folder. Now only the run's data folder is left
  out (`LiveHomes::without`). A test runs the carve-out through the data folder's own check.
- **Any caller could pass `opted_in: true`** (code review, important). The sign-off scan now pins
  `choose_live_projects(` to `app/src/main.rs`.
- **The sign-off refusal suggested an account-wide variable** (code review, important). It now
  points at the Settings opt-in or a one-shell variable.
- **A development build's `--live`** needs a throwaway `KEITORA_GPUI_DATA_DIR`. It never uses the
  installed app's folder (`real_projects::data_folder`).
- **One walk of the registry** (`worktree_dirs`) serves both the data folder's checks and the
  lanes, reading each config once.
- **PATH decision:** `SessionPaths.bin: Option`. `None` means the pane keeps the server's `PATH`,
  in place of reading `scope: None`.
- **`KEITORA_BIN`** honours the registry's `[cli].path` override, then `PATH`. The env names use
  `keitora_tasks` constants.
- **XDG hand-off:** the managed and live servers share `managed::hand_user_xdg`.
- **Start-up:** the opt-in is read lazily, only for a plain launch of the installed build. The
  carve-out is built once, and the launch is taken without an `expect`.
- **Smaller:** `Home::live` uses `LiveDirs::of_user`; the Settings toggle no longer flips twice;
  the stale "board edits write" doc is fixed.

**Skipped:**
- **Empty pane list counts as clear** (code review, nit): the orchestrator approved this policy.
- **`allow_live_paths` before a fallback to the demo data** (nit): resolving the live registry needs
  it, and the demo data resolves no live path.
- **One `LiveShellKind` enum across three crates** (simplify): about 100 lines, so backlog. The
  riskiest of its four encodings, the PATH decision, is now explicit.
- **`check_fixed_pane_env` as a set compare:** kept for its per-case refusals.
- **Shared constant for the four pane-variable names:** low value.

## Seam for live agent launch (#184)
- `Sessions::launch_target`'s `SessionMode::LiveShell` arm gives `agent = None`, so a launch only
  creates the pane. Live agents replace that with an `Agent` built from the user's real CLI, and
  lift the restart refusal in the same arm.
- The pane env is `Home::live_projects`' `panes`, which the server takes exactly
  (`LivePanes::Real`).
- The server's `run_agent` refusal on live shells is the other gate.
