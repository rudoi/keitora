# 0132 research — the GPUI real backend on the live home with managed terminals

Static reading of the branch at `ce949b0b` (cut from #129). Nothing was built or run, and nothing
under `%USERPROFILE%\.keitora` or `%APPDATA%\keitora` was read. Paths in examples use placeholders
(`C:\Users\x`, `proj`, `alpha`).

The Tauri-side facts in §1.3 come from a read of `src-tauri/src` and `crates/keitora-cli`. They are
cited as found there and were not re-run.

## TL;DR

1. **The sign-off's Part 2 is wrong in three places.** It has to be corrected before the gate is
   lifted:
   - **"No registry or settings writes" is false on the live home.**
     - `set_active_project`, `reorder_projects`, `remove_project` and `set_diff_base` write the
       live `keitora.toml` with no sandbox guard (`gpui/backend-real/src/real.rs:791-836`,
       `:1278-1291`).
     - Clicking a lane in a project that isn't the active one calls `set_active_project`
       (`gpui/app/src/rail.rs:1101-1113`, `:1146-1151`, `:1164-1177`).
     - Tauri's registry watcher then **switches the user's Keitora to that project**
       (`src-tauri/src/host.rs:2070-2131`), and its activation rewrites the hook files in every
       worktree (`hooks.rs:1184-1243`).
   - **The server home `%LOCALAPPDATA%\com.keitora.gpui-preview\herdr` is already taken.**
     - It is the mock backend's managed server home (`gpui/terminal/src/managed.rs:36`,
       `gpui/app/src/focus/managed.rs:23-36`).
     - That server is detached and adopted, outlives the app, and is what the installer's
       `--stop-managed-server` stops.
     - The live-home server needs its own folder. This note proposes `<data>\live-herdr`.
   - **"The hook rows your agents write … as your Keitora's sessions do."**
     - For the #132 smoke there should be **no** hook writes at all: a plain shell and no
       `reset_hook`.
     - Real agents on live need a namespace decision first (§1.4).
2. **The #129 overlay marks every row non-stale while a host runs** (`overlay.rs:97`).
   - On live, that would show Tauri's sessions as confirmed in the preview.
   - It would also make the preview post its own OS toasts for them.
   - On live, only the preview's own lanes may be un-staled.
3. **The `SandboxServer` guards don't depend on the home and can be reused unchanged.** These are
   the Job, the pipe-server PID, the image, the detached-daemon check, never-adopt and the
   Job-scoped stop.
   - Its **home** (`SandboxHome`) is sandbox-shaped throughout: a marker file, cwd under the
     root, a sandbox env, `pane run` from `<sandbox>\bin`.
   - It needs a second, separately checked scope, not a loosened one (§2.4).
4. **The live herdr is reached only by `status server --json` and `pane list`**, through
   `HerdrTarget`/`LiveReadOnly`. Nothing in the live-home path can start, stop or attach to it
   (§3).
5. **Identity and single instance stay the preview's** (§4).
6. **On live the footprint is a 2.5 s read-only poll of every project's task DB.** On top of
   that:
   - a full process-list scan every ≤ 2.5 s;
   - an agent-CLI `--version` probe and a network check 10 s after start;
   - the perf sampler only while its overlay is open.

   A smoke-only quiet mode should switch off the last three (§5).
7. **`live-smoke.ps1` is designed in §6.** Restart Manager attribution works without admin, but it
   tells you who **holds** a file, not who **wrote** it. The design relies mainly on the preview
   making zero live writes, checked semantically on the smoke lane's row.

---

## 1. Shared-state audit

### 1.1 What the real backend reads and writes on the live home today

`Home::live()` (`gpui/backend-real/src/real.rs:127-140`):
- registry = `keitora_tasks::user_config_path()`, which honours `KEITORA_CONFIG_HOME`;
- `sandbox: None`, `scan_processes: true`;
- UBT log = `%LOCALAPPDATA%\UnrealBuildTool\Log.txt`;
- `Tools::Live`, `sessions: None`.

| State | Path | Read | Write on live today | Cite |
|---|---|---|---|---|
| Registry | `%APPDATA%\keitora\keitora.toml` (or `$KEITORA_CONFIG_HOME\keitora\keitora.toml`) | every job (`State::load`) | **yes, unguarded**: `reorder_projects_at`, `set_active_at`, `remove_project_at`, `diff::write_base` | `real.rs:229-245`, `:791-836`, `:1278-1291` |
| Registry (settings writes) | same | — | refused off a sandbox (`writable()`) | `settings.rs:552-557`, `:678-705` |
| Project `keitora.toml` | `<project root>\keitora.toml` | via `effective_config` | no | `real.rs:248-257` |
| Task DBs | `~\.keitora\<name>\shared\tasks.db` by default (`config.rs:1860`) | `open_read_only` (`SQLITE_OPEN_READ_ONLY`, no create), poll every 2.5 s, plus `ReadStores` long-lived handles | **none without a host.** Task writes are sandbox-only (`tasks.rs`). With a host, `reset_hook` would write (§1.2) | `real.rs:477-487`, `poll.rs:23`, `local_store.rs:84-115`, `projects/stores.rs:179` |
| Task DB `-shm` | beside the DB | — | a read-only WAL reader still updates read marks in `-shm`, so expect mtime churn from the preview's own reads | SQLite WAL semantics |
| Hook rows (`worktree_sessions`) | in the task DB | `reconciled_sessions_in` / overlay | only via `reset_hook` with a host | `real.rs:466-475`, `sessions/mod.rs:482-493` |
| Rail state | `<data>\state-live.json` (`StateChoice::Live`) | yes | yes (preview-owned) | `shell/mod.rs:108-113`, `state_file.rs:26`, `main.rs:285-292` |
| Instance lock | `Local\keitora-gpui-preview-<hash>` mutex and pipe | — | preview-owned | `shell/mod.rs:118-124`, `instance.rs:248-256` |
| Worktree folders | the registry's worktrees | branch (TTL 30 s), workflow probe (30 s / 300 s), diff `git` (with `GIT_OPTIONAL_LOCKS=0`, so no index writes) | no | `activity/branch.rs:16`, `activity/workflow.rs:267-270`, `keitora-tasks/src/git.rs:23-28` |
| Diff watchers | fs-notify on an open diff's worktree | only while a diff view is open | no | `real.rs:1295-1312` |
| UBT log | `%LOCALAPPDATA%\UnrealBuildTool\Log.txt` | tail | no | `real.rs:131-134` |
| Process list | sysinfo | full refresh, cached 2 s (`procs.rs:18`) | no | `real.rs:179-183` |
| Agent CLIs | `claude`/`codex`/`agy` on PATH | `--version` probe plus HTTP latest-version fetch, 10 s after start | no (skips and the interval are sandbox-only) | `settings.rs:415-423`, `:717-740`, `agent_updates/mod.rs:37`, `:570-593` |
| Perf sampler | sysinfo | 2 s tick (5 s when headroom is low), only while the perf overlay's lease is held (10 s lease) | no | `keitora-core/src/perf/mod.rs:41-47`, `real.rs:1151-1173` |
| status.db, resume.db, `~\.keitora\logs` | Tauri's | **never read or written by the preview** | — | — |
| Opener | `reveal_project_root` / open folder / open shell | spawns Explorer or a shell on user action | no file writes | `real.rs:721-737`, `opener.rs:31` |

### 1.2 What the #129 session code would write once a host exists on live

These are the session actions in `gpui/backend-real/src/sessions/mod.rs`.

- **launch** (`launch_steps`, `:438-476`), in order:
  1. a flags write (terminated=false);
  2. `close` of an old pane;
  3. **`reset_hook`**, which writes `worktree_sessions(wt) = offline`, keeps its task, and
     **creates the task DB if missing** (`:482-493`);
  4. `host.create`;
  5. `host.run_agent` (`pane run "<sandbox>\bin\agent" & exit`);
  6. `map.bind`;
  7. a flags write (live=true).

  Today `reset_hook` refuses a DB outside the sandbox root (`require_inside`, `:483`), so on live
  it would fail the launch.
- **terminate** (`:496-518`): a flags write first (terminated), then `pane close`. It makes **no
  task-DB write.**
- **restart**: launch with `restart=true`. It is refused when terminated (`:421-425`).
- **stop_all** (`:521-541`): closes the map's panes only and clears every live flag. **No DB
  write.**
- **shutdown / restart_daemon** (`:544-566`): the host's stop. No DB write.
- **resume at boot** (`:217-227`): relaunches the keys that are live and not terminated in
  `sessions.json`, through the same launch path, so it inherits `reset_hook`.
- **FlagStore** (`flags.rs:13`, `:97-160`):
  - it is `<herdr_home>\sessions.json`, written atomically;
  - a broken file is renamed `sessions.json.broken-<secs>`;
  - it is keyed `(registry key, worktree)`;
  - on live it lives under the preview's server home, so it is preview-owned and never read by
    Tauri;
  - Tauri's terminated flags are separate: `resume.db`'s `session_flags(project, worktree,
    terminated)` under `<KEITORA_HOME>\herdr` (audit, `sqlite_backend.rs:184-190`, `:269-281`).

  The two can disagree: a lane terminated in one app is not terminated in the other. That's
  harmless as long as they never share a worktree (§1.4).
- **Layered guards that keep all of this off live today:**
  - `cli.rs:1156-1160`, the refusal;
  - `focus/sandbox.rs:48-60`: `plan` refuses real + managed without a sandbox;
  - `real.rs:549-552`: a host is dropped unless `home.sandbox.is_some()`;
  - `Home::live().sessions = None` (`real.rs:138`);
  - `target_in`'s `inside(root, dir)` (`sessions/mod.rs:337-342`);
  - `reset_hook`'s `require_inside`.

### 1.3 How the Tauri app reacts to those writes

From the audit of `src-tauri/src` and `crates/keitora-cli`:

- **The `worktree_sessions` table:** `(worktree PK, state, current_task_id, pid, last_heartbeat,
  session_id)`. There is **no project or owner column** (`keitora-tasks/src/sqlite_backend.rs:171-179`,
  `:212`). One row per worktree, so two writers for the same worktree overwrite each other.
- **Tauri never writes, repairs or sweeps hook rows in production.**
  - `session_set_offline` (`local_store.rs:264`) has no production caller.
  - The herdr backend ignores its `db_path` (`backend/herdr/mod.rs:2572`, `:2639`).
  - There is no boot or shutdown offline-marking and no stale sweep. `pid` is never checked.
  - Tauri's only task-DB writes are `drive_turns` (`engine/mod.rs:599-616`).
- **Reads.** The engine reads rows only in `SessionEngine::ingest`, on its herdr poll (HOT 1 s /
  WARM 5 s / COLD 15 s; `engine/mod.rs:52-62`, `:449-500`). It reads them only for worktrees in its
  **own** keymap (`backend/herdr/status_loop.rs:260-284`).
  - A row whose `session_id` differs from the herdr agent's session is dropped
    (`engine/derive.rs:55-57`).
  - No Tauri agent means `offline`.
  - A row can only veto `idle` with `busy`/`waiting` (`derive.rs:95-117`).
  - Once the engine is ready, a row with no Tauri view reads `offline`/`absent`
    (`status_store.rs:1210-1222`).
- **Watchers.**
  - Debounced fs-notify watchers (300 ms) on `tasks.db`/`-wal`/`-shm` for the active project and
    for every project (`db_watch.rs`, `host.rs:2158-2229`, `bg_notifier.rs:455-506`) fire on any
    write. Writes that only change the heartbeat are filtered.
  - `pipeline::on_db_event` (`bg_notifier.rs:476`) **runs any pending
    `drive_requests`/`dispatch_requests` it finds.** The preview writes none on live: task writes
    are sandbox-only.
  - The registry watcher (200 ms) **switches Tauri's active project** when `active` changes
    (`host.rs:2070-2131`).
- **Toasts.** A Tauri toast fires on a move to `waiting`, or from `busy`/`waiting` to `idle`
  (`bg_notifier.rs:45-86`, `:180-230`). Stale rows are skipped.
  - A preview-written row on a worktree Tauri isn't running causes **no** Tauri toast.
  - The exception: Tauri has a live agent on the **same** worktree, and the preview's row is
    newer with no `session_id` or a matching one. It can then veto idle and toast.
- **Hooks.**
  - The hook CLI is `keitora session <state>` (`keitora-cli/src/main.rs:45`, `:545-612`).
  - The row key is the folder name of the cwd's git top level (`main.rs:322`,
    `config.rs:3447-3463`).
  - The DB is resolved by `$KEITORA_PROJECT`, then the registry
    (`$KEITORA_CONFIG_HOME\keitora\keitora.toml`, else the OS config dir), then the cwd
    (`config.rs:1051-1083`, `:2215-2217`). `KEITORA_HOME` only moves `hooks.log`, status.db and
    the herdr home.
  - **Tauri writes project-file hooks into every worktree** (`.claude/settings.local.json`,
    `.codex/hooks.json`; `hooks.rs:1131`, `:1184-1243`), guarded by `[ -z "$KEITORA_LAUNCH_HOOKS" ]`
    (`hooks.rs:98-104`).
  - So **any** Claude or Codex started in a live worktree without `KEITORA_LAUNCH_HOOKS`
    (including one in a preview pane) writes that worktree's live row.
  - Hook entries marked `keitora:session-hook` are replaced on Tauri's rewrite (`hooks.rs:76`).
- **Log:** `<KEITORA_HOME>\logs\keitora.log`, by default `%USERPROFILE%\.keitora\logs\keitora.log`.
  - Lines look like `{ts} {LEVEL:<5} [{target}] {msg}` (`src-tauri/src/logging.rs:6`, `:31-40`).
  - It rotates at 5 MB into `.1`…`.4`. The hook log is `<KEITORA_HOME>\logs\hooks.log`.
  - The Tauri process image is `keitora-app.exe` (`tauri.conf.json` `mainBinaryName`).

### 1.4 The collision and how to keep preview sessions out of Tauri's view

**The collision, concretely.**
- A preview session in live worktree `alpha` of `proj` has two ways to write row `alpha` of
  `proj`'s live task DB:
  - (a) its own `reset_hook` → `offline`;
  - (b) an agent CLI started in the pane, whose project-file hooks call `keitora session busy|waiting|idle`.
- If Tauri has no agent on `alpha`, Tauri ignores the row: it reads offline or absent, with no
  toast. The only effect is a watcher wake-up.
- If Tauri **does** have an agent on `alpha`, both agents write one row:
  - the preview's `offline` reset, or its agent's states, overwrite Tauri's agent's evidence;
  - the `session_id` mismatch makes Tauri drop the row, so it falls back to herdr-only state;
  - in the narrow case of a missing or matching `session_id`, it can veto idle and raise a
    spurious Tauri toast.
- There is no data loss in the strict sense, but it degrades Tauri's view and can toast. The
  reverse also holds: the preview would show Tauri's agent's states as its own lane's.

**Options:**

| Option | What | For | Against |
|---|---|---|---|
| **A. No hook or reset writes on live** (plain shells only) | Skip `reset_hook` on live; launch a shell, not an agent; the pane env points `KEITORA_HOME`/`KEITORA_CONFIG_HOME` at inert preview folders | Zero live writes, so the guard script can demand "the preview wrote nothing live". Enough for the #132 smoke. Small change | Not useful for real agents. A user typing `claude` in the pane still fires project-file hooks (the registry resolves through `KEITORA_CONFIG_HOME`: inert, so the DB isn't found and nothing is written. Verify the CLI fails closed, not falling back to the cwd walk at `config.rs:2215-2217`) |
| **B. Own store under the preview data dir** | Launch agents with `KEITORA_LAUNCH_HOOKS=1` plus a preview-owned launch-settings file whose hooks run `keitora session` with `KEITORA_CONFIG_HOME` = a preview registry and `KEITORA_PROJECT` = a preview copy of the project config pointing `db_path` at `<data>\live-herdr\tasks\<name>.db`. The preview overlays its own DB for its own lanes | Tauri never sees preview rows. No schema change | Agents' **task** commands (`keitora task claim/done`) would also hit the shadow DB: the board diverges from Tauri's. Needs a launch-settings writer (Tauri's `hooks.rs:356-368` shape) and per-provider settings (Codex and agy differ) |
| **C. A namespace in the shared DB** | Add an owner column (or a `preview_sessions` table) and an env (`KEITORA_SESSION_OWNER=gpui-preview`) the CLI writes under | Task commands stay shared and only session rows split | A schema migration on the user's live DBs, written by a preview build, and a CLI change shipped to the Tauri install. The highest risk to live data; must land on the Tauri side first |
| **D. Exclusive worktrees (pairs with any of the above)** | Refuse a preview launch where Tauri has a live agent, judged read-only from the live herdr's `pane list` cwd (allowed: `LiveReadOnly`) and optionally Tauri's keymap | Removes the two-writers case | Racy the other way: Tauri may later launch on the preview's worktree. Tauri's `session_id` drop limits the harm |

**Recommendation.**
- **#132: A + D.** No `reset_hook`, no agent, an inert pane env, and the smoke lane picked where
  the live herdr shows no pane in that cwd.
- **The real-agent follow-up:** B for session rows only, if `KEITORA_PROJECT` can scope just the
  `session` subcommand. Otherwise C, landed first in the Tauri app and the CLI. Either is the
  human's call (open question Q1).

**Also required on live (independent of hooks):**
- **Overlay staleness.** `SessionOverlay::apply` sets `r.stale = false` on every row while
  connected (`overlay.rs:97`). On live, only rows in `live`/`known` (the preview's own lanes) may
  be un-staled. Every other row stays stale: Tauri owns it, and the preview can't confirm it.
  Otherwise:
  - background attention (`counters`/`notify::post`) posts "Keitora Preview" toasts for Tauri's
    sessions;
  - the rail shows them as confirmed.
- **Registry writes.**
  - `set_active_project`, `reorder_projects`, `remove_project` and `set_diff_base` must refuse,
    or stay local, on live.
  - Suggested: the active project lives in `state-live.json` on live, and a lane click in
    another group switches the preview's view only.
  - Until then the smoke lane **must be in the project that is already active** and the smoke
    must not reorder, remove or change a diff base.

## 2. The server home and pipes

### 2.1 Where the live-home server should live

- **Not** `%LOCALAPPDATA%\com.keitora.gpui-preview\herdr`. That is `ManagedHome`'s home
  (`managed.rs:36`, `:101-138`; `focus/managed.rs:23-36`).
  - The mock backend's `--terminals managed` **adopts** a server there, detached and outliving
    the app (`managed.rs` doc `:10-14`).
  - `--stop-managed-server` (`focus/managed.rs:223-236`) stops it for the installer.
  - A live-home `SandboxServer`-style start there would hit `AlreadyRunning` whenever the user's
    preview had a managed server up (`sandbox_server.rs:665-669`).
  - Worse, the installer's stop would hit our Job server through its socket.
- **Proposed home:** `<data>\live-herdr`, with `<data>` = `identity::data_dir` (the default
  `%LOCALAPPDATA%\com.keitora.gpui-preview`, or `KEITORA_GPUI_DATA_DIR`).
- For the smoke, recommend `KEITORA_GPUI_DATA_DIR` = a dated temp folder. Everything the run
  creates (`state-live.json`, the server home, `sessions.json`, logs) is then disposable, and the
  instance lock can't meet an installed preview's.
- `live_homes()` still adds the **default** data dir to the forbidden list (`main.rs:202-216`), so
  the scope check (§2.4) must treat "inside the chosen data dir's `live-herdr`" as the one allowed
  place.

### 2.2 Pipe and socket derivation

- `pipe_name(socket) = \\.\pipe\` + the socket path's text (`isolated/rules.rs:74-76`). Herdr
  derives the client socket as `<stem>-client.sock` beside it (`rules.rs:80-84`).
- Comparison is case-insensitive (`same_pipe`, `rules.rs:125-127`).

| Server | API socket (pipe = `\\.\pipe\` + this) |
|---|---|
| Live herdr (Tauri's) | `C:\Users\x\.keitora\herdr\config\herdr\herdr.sock` (+ `herdr-client.sock`). `SocketPaths::live` (`rules.rs:95-101`), from `keitora_home` (`herdr.rs:160-165`) |
| Preview managed (mock) | `C:\Users\x\AppData\Local\com.keitora.gpui-preview\herdr\config\keitora-herdr\herdr.sock` (`managed.rs:126`) |
| Sandbox | `<sandbox>\herdr\config\keitora-herdr\herdr.sock` (`sandbox_server.rs:219-225`) |
| **Proposed live-home** | `C:\Users\x\AppData\Local\com.keitora.gpui-preview\live-herdr\config\keitora-herdr\herdr.sock` |

**Proof they can't collide.**
- A pipe name is an injective function of the socket path's text, up to case.
- The four socket paths have different parent folders: `.keitora\herdr\config\herdr`, `…\herdr\…`,
  `…\live-herdr\…`, and the sandbox.
- So two of them name the same pipe only if two of those folders are the same path. The home
  checks refuse that statically: overlap with `%USERPROFILE%\.keitora`, `.herdr`,
  `%KEITORA_HOME%` and the live list (`sandbox_server.rs:176-194`), and the explicit live-pipe
  compare (`:241-251`).
- The live-home scope should **add the managed home's two pipes** to that compare. An explicit
  check means a future `HOME_DIR` rename can't silently collide.
- At runtime, `start` probes both pipes with `WaitNamedPipeW(name, 1)` and refuses if anything
  answers (never adopt). `verify_start` then requires:
  - both markers to name the child;
  - `status.socket` to equal our API socket;
  - `detached_server_daemon == false` (`:705-765`).

  A server that somehow answered our name couldn't pass all of those.

### 2.3 How `SandboxServer` checks ownership

All of this is independent of the home:
- `spawn_in_job`: created suspended, assigned to a kill-on-close Job, then resumed (`isolated/mod.rs:319-335`).
- Before **every** call, `check_ours` (`sandbox_server.rs:769-799`) checks:
  - the child is alive;
  - `pipe_server_pid(api pipe) == child pid`;
  - the pid is in the Job (`job_pids`);
  - `image == home.bin()`, normalised.
- Calls pass a shape allowlist (`classify_sandbox`, `:419-447`).
- Panes are owned-set-checked (`OwnedPanes`, `:950-962`).
- Streams go only to owned terminals (`stream_port`, `:975-978`).
- `stop` (`:839-882`): `server stop` only after `check_ours`, then `TerminateJobObject`, then a
  check that the Job is empty. It never kills by image or path.

### 2.4 Reuse or generalise?

- **Reusable as is:** `SandboxServer`'s start, ownership, stop and exit watch, `SandboxOps` /
  `RealSandboxOps`, and the app's `SandboxHost` / `SandboxRun` wrappers (`focus/sandbox.rs:128-330`).
- **Sandbox-specific, needing a second scope:**
  - `SandboxHome::new` (`sandbox_server.rs:163-267`) requires:
    - a drive-path root holding `keitora-gpui-sandbox.toml`;
    - a root and home clear of **every** live home (the app passes the preview data dir as live,
      `main.rs:202-216`);
    - `shell_env` = exactly the sandbox's `KEITORA_HOME`/`KEITORA_CONFIG_HOME` **inside the root**
      (`check_shell_env`, `:344-370`);
    - `agent_bin = <root>\bin`.
  - `create` requires the cwd **under the root** (`:918-927`). Live worktrees are at
    `D:\repos\proj\…`.
  - `check_pane_env` requires `KEITORA_HOME`/`CONFIG_HOME` equal to the sandbox's and `PATH`
    starting with `<sandbox>\bin` (`:452-497`).
  - `run_agent` requires an agent under `<sandbox>\bin` (`:507-531`).
  - The backend side has the same sandbox shape:
    - `SessionPaths.root`, the `inside` checks (`sessions/mod.rs:337-342`, `:483`);
    - `paths.agent.is_file()` (`:426-431`);
    - `Home::live().sessions = None`;
    - a host kept only with a sandbox (`real.rs:549-552`).
- **Proposal: keep the type-level rule** ("a server is built only from a checked home") by
  splitting the home into a scope enum. Don't loosen the sandbox one:
  - `ServerScope::Sandbox(&Sandbox)` is today's path, unchanged.
  - `ServerScope::PreviewLive(LiveSignoff, DataDir)` is new.
    - **`LiveSignoff`** is a zero-size token that only `launch::choose` can mint, after its
      `KEITORA_GPUI_LIVE_HOME=signed-off` check (`launch.rs:42-57`).
    - **Its home** is `<data>\live-herdr`. It must lie under the chosen data dir and be clear
      of:
      - every live Keitora or herdr home;
      - `<data>\herdr` (the managed home), in both directions;
      - the bundled build's folder.
    - **Its pipes** must differ from the live **and** managed pipes.
    - **Its marker** is a `live-herdr\keitora-gpui-live-home.toml` the app writes on first use,
      and its root must not be a sandbox.
    - **The pane env** is a fixed set: `KEITORA_HOME` = `<data>\live-herdr\inert\home` and
      `KEITORA_CONFIG_HOME` = `<data>\live-herdr\inert\config` (empty, so a `keitora` typed in
      the pane resolves nothing live), and `PATH` = System32 and SystemRoot only. No `HERDR_*`,
      `XDG_*` or `KEITORA_PANE_XDG_*`, as today. The XDG carriers point at
      `<data>\live-herdr\user\…`.
    - **The cwd allowlist** is an explicit `AllowedCwds` set built from the registry targets the
      backend resolved (exact normalised match, no `..`). It replaces "under the root".
    - **The call allowlist** is the sandbox's minus `pane run`: a live launch is a shell
      (§6.4).

  `SessionPaths` gets the same split. On `PreviewLive`:
  - `root` → `None` with an `AllowedCwds`;
  - `agent` → `Launcher::Shell`;
  - `reset_hook` → skipped (option A).
- **Also generalise:**
  - `real.rs:549-552`: keep a host when `home.sandbox.is_some() || home.live_signoff.is_some()`.
  - `focus/sandbox.rs:48-60` `plan`: a `PreviewLive` arm.
  - `cli.rs:1156-1160`: allow `--live-home × managed` only when `KEITORA_GPUI_LIVE_HOME=signed-off`
    is present at parse time too, with defence in depth beside `launch::choose`.
  - `session_smoke_rules` (`cli.rs:1114-1137`): allow `--live-home` with a mandatory
    `--smoke-lane`.

## 3. The live herdr

**Every live client call the app can make:**
- `HerdrTarget::live().client()` → `LiveReadOnly` (`gpui/terminal/src/herdr.rs:315-338`,
  `:465-485`). It runs only `status server --json` and `pane list` and refuses every other shape
  before spawning. It has an `OwnedPanes::new()` with nothing owned.
- **Callers:**
  - `focus/drive.rs:410-420`: `pane_list` for the focus drive's perf and smoke runs.
    `real_backend_rules` refuses those on `--backend real` (`cli.rs:1167-1169`).
  - `focus/session_smoke.rs:366-399`: `read_live_server`, which reads both marker files, the
    pid's creation time and `server_up()` (`status`).
  - Inside the isolated guards: `isolated/session.rs:230-237` and `isolated/guards.rs:893`, for
    `--terminals isolated-patched` only (refused on the real backend).
- **The backend-real crate builds no herdr client at all.** Its only process spawns are the opener
  (`opener.rs:31`) and `git` inside sandbox creation (`sandbox.rs:468`, `:731`).

**Nothing in the live-home path can start, stop or attach to the live herdr:**
- `managed` is `None` on the real backend (`focus/sandbox.rs:65-67`, `main.rs:237-244`). The
  preview's own managed server isn't touched either.
- The session server is built only from a scope (§2.4). Its every call runs `check_ours` against
  its own Job child, and `stop` is Job-scoped.
- Streams open only to owned terminals on our client pipe (`stream_port`).
- `UpdateQuit` gets `NoManagedServer` on the real backend (`main.rs:470-478`).
- The settings' deps service, which could install or upgrade herdr, is sandbox-only
  (`settings.rs:545-549`). `deps_install` has no installer in production (`settings.rs:415-418`).
- **New for #132:** option D's exclusivity check adds one more `pane list` on the live server per
  launch. It is still `LiveReadOnly`.

## 4. Single instance and identity on live

- **AUMID / taskbar / toasts:** `cx.set_app_identity(APP_ID, APP_NAME)` = `com.keitora.gpui-preview`
  / "Keitora Preview" (`main.rs:435-438`, `shell/brand.rs:7`). Tauri's is
  `com.keitora.dispatch`.
- **Lock:**
  - the name is `keitora-gpui-preview-<fnv64(state path, exe)>` (`identity.rs:162-169`);
  - the state path on live is `<data>\state-live.json` (`shell/mod.rs:112`), so a live run never
    hands off to a mock or sandbox run of the same build (`shell/mod.rs:118-124`);
  - it is a `Local\…` mutex plus `\\.\pipe\keitora-gpui-preview-<hash>` (`instance.rs:244-256`).
- **Tray:** the GPUI app has none. A grep for "tray" only finds the word "stray".
- **Updater:** `pick()` is off for debug builds. A release build's channel is `gpui-preview` (ADR
  0002) and never touches Tauri's.
- **Conclusion:** all of it stays the preview's. The one addition: with `KEITORA_GPUI_DATA_DIR`
  pointing at a temp folder for the smoke, the lock hash differs from an installed preview's
  live run. That's intended.

## 5. Footprint on the live home and how to cap it

| Load | Rate | Cite | Cap for the smoke |
|---|---|---|---|
| Session/task revision poll | every 2.5 s, O(projects): open each task DB read-only and read two revisions | `poll.rs:23`, `:48-80` | keep (cheap, read-only) |
| Rail activity | every 2.5 s (`ACTIVITY_POLL`); worktree enumeration TTL 5 s, branch TTL 30 s, workflow probe 30 s / 300 s | `backend/src/mock.rs:84`, `rail.rs:421`, `activity/mod.rs:44`, `branch.rs:16`, `workflow.rs:267-270` | keep |
| UBT process scan | sysinfo full refresh, cached 2 s, so ~every 2.5 s on live (`scan_processes: true`) | `real.rs:131-136`, `:179-183`, `procs.rs:18` | **off**: `scan_processes=false`, `ubt_log=None` |
| Agent CLI checks | `claude/codex/agy --version` plus HTTP, 10 s after start, then hourly per the user's interval | `settings.rs:415-423`, `:717-740`, `agent_updates/mod.rs:37-41` | **off**: `SettingsParts.schedule=false`. Also keeps "never an agent CLI" literally true |
| Perf sampler | 2 s / 5 s tick, only while the overlay lease is held (10 s) | `perf/mod.rs:41-47`, `perf_lease.rs:61-110` | don't open the perf overlay. Optionally refuse `perf_subscribe` in quiet mode |
| Diff engine | only while a diff view is open; `git` with optional locks off | `real.rs:1213-1312` | don't open a diff |
| OS notifications | on for a plain run (`shell/mod.rs:127-132`) | | off for the smoke, and fix the overlay staleness (§1.4) regardless |
| Session server | one keitora-herdr plus one cmd.exe/ConPTY per lane, in a Job | | one lane |

**Suggested mechanism:**
- a `--live-quiet` flag, implied by `--session-smoke --live-home`, that builds
  `Home::live_quiet()` and `SettingsParts { schedule: false, .. }`;
- or an env `KEITORA_GPUI_LIVE_QUIET=1` read once in `launch::choose`.

Nothing else needs a rate change. The smoke takes about 1–2 minutes.

## 6. The guard script: `plans/0132-gpui-live-home-terminals/live-smoke.ps1`

### 6.1 Shape

It is modelled on `plans/0103-gpui-real-terminals/e2e.ps1`. It is interactive about the human's
consent and never kills anything.

```
param(
  [Parameter(Mandatory)] [string] $HerdrBin,      # pinned keitora-herdr build
  [Parameter(Mandatory)] [string] $Lane,          # registry-key/worktree, e.g. proj/alpha
  [string] $Exe = 'target\debug\keitora-gpui.exe',
  [switch] $Keep)
```

**0. Gate:**
- the quiet checks from e2e.ps1 (`cl`, `link`, `UnrealBuildTool`, no `keitora-gpui`);
- `$env:KEITORA_GPUI_LIVE_HOME -eq 'signed-off'`, set by the human in that shell, never by the
  script;
- **`KEITORA_CONFIG_HOME` and `KEITORA_HOME` must be unset or equal the user's normal values**, so
  the app reads the same registry and homes as Tauri;
- `keitora-app` is running, and its PID and start time are recorded;
- the human confirms the lane by typing it back.

**1. Run folder:**
- `%TEMP%\keitora-gpui-live\<yyyyMMdd-HHmmss>-<rand>`;
- `KEITORA_GPUI_DATA_DIR = <run>\data`, so the server home, `state-live.json` and `sessions.json`
  are disposable;
- outputs hold real paths and stay under `%TEMP%`.

**2. Backups** (before anything else, since this is the slow part):
- the registry: `%APPDATA%\keitora\keitora.toml`, or the `KEITORA_CONFIG_HOME` equivalent;
- every registered project's task DB **with** `-wal`/`-shm`, to `<backup>\<yyyyMMdd-HHmmss>\`;
- the backup root is `%USERPROFILE%\keitora-live-backups`, outside `.keitora` and outside temp,
  so a temp cleanup can't take it;
- each copy uses `[IO.File]::Open(.., 'Open', 'Read', 'ReadWrite, Delete')`, like `Get-LiveHashes`;
- write `manifest.json` (path → sha256, len, mtime).
- Optional and better: a consistent copy through `sqlite3 .backup` or `py -I -c "import sqlite3…"`
  if present (an open question, Q5).
- DB paths are resolved by parsing the registry TOML read-only:
  - a project's `db_path` if set;
  - else the project `keitora.toml`'s `[tasks] db_path`;
  - else `~\.keitora\<name>\shared\tasks.db` (`config.rs:1860`).

**3. Pre-flight on the lane**, all read-only:
- the lane's project is the registry's `active` (until the §1.4 registry fix lands);
- no live herdr pane has the lane's worktree as its cwd (option D). The app checks this itself,
  through `LiveReadOnly` `pane list`, before the launch, and the smoke records the result. The
  script doesn't call herdr: reproducing Tauri's herdr env from PowerShell is error-prone. The
  human also confirms that Tauri shows no session on the lane;
- the lane's `worktree_sessions` row is dumped (Q5) as `row-before.json`.

**4. Just before (T0), in this order, with no pause between:**
- `Get-ScopedHashes` → `hash-before.json`;
- `gpui-live-snapshot.ps1 -Out before.json -HerdrFolders`;
- `Get-HerdrProcs` → the PID, start time and path of every `herdr.exe`/`keitora-herdr.exe`;
- `Get-PreviewPipes`: `[IO.Directory]::GetFiles('\\.\pipe\')` filtered on `live-herdr`, read-only
  (it never opens a pipe), which must be empty;
- `keitora.log` length (and `.1` length/mtime, to detect a rotation).

**5. The run.**
- Start the RM sampler as a background job (§6.3). Then:

```
& $Exe --backend real --live-home --terminals managed --herdr-patched-bin $HerdrBin `
  --session-smoke --smoke-lane $Lane --perf-out <run>\live-smoke.json
```

- The live variant of `--session-smoke`:
  1. ready;
  2. launch (a shell);
  3. attach;
  4. `echo live-<rand>`;
  5. terminate (the pane ends, the flag is in `<data>\live-herdr\sessions.json`);
  6. stop-all;
  7. quit through the same path as "Stop all & quit" (`shell/close.rs:174`), then the
     Job-scoped server stop.

  It has **no background phase and no hook writes, and notifications stay off.**
- Alternatively the human does it by hand in a plain run. The script waits for the app to exit.

**6. Just after (T1)**, immediately on exit: the same four reads, plus `row-after.json`. Stop the
RM sampler.

**7. Checks** (§6.2). Then delete `<run>` unless `-Keep` or a check failed. Backups are always
kept.

### 6.2 What is compared, and what's tolerated

**Hash scope** (`Get-ScopedHashes`): only files the preview could write on live, and nothing else:
- the registry (main file only);
- each task DB's `.db` and `-wal`; `-shm` is recorded but tolerated (§1.1);
- no other part of `.keitora`.

**Known Tauri-noisy writers.** These are listed, never failed:
- `%USERPROFILE%\.keitora\herdr\resume.db*`;
- `status.db*`;
- `logs\*`, which covers `keitora.log` and `hooks.log`;
- `herdr\config\herdr\{session.json, session-snapshots\, herdr-*.log}`, `herdr\keymap.json`;
- task-DB `-wal`/`-shm`, and `.db` after a checkpoint, from Tauri's agents' hooks and
  `drive_turns`;
- worktrees' `.claude\settings.local.json` and `.codex\hooks.json`, rewritten on activation;
- `<KEITORA_HOME>\claude-launch-settings.json`.

`gpui-live-snapshot.ps1`'s `$LiveChurn` already covers most of these.

**Fail conditions:**
1. **Registry changed** between T0 and T1, unless the human says they switched projects in Tauri
   during the run. The preview must make zero registry writes in the smoke. The diff is printed:
   the `active =` line is the tell.
2. **The lane's hook row changed** (state, heartbeat, task or session_id), compared
   semantically. With no agent and no reset, the preview writes nothing there.
   - Byte changes in other DBs, or in other rows of the same DB, are Tauri's. They are listed
     only.
   - Without a row dump (no sqlite available), fall back to: the lane's DB `.db`+`-wal` hash
     changed **and** no `keitora-app`/`keitora` process held it (§6.3), which fails.
3. **The live herdr's** PID or start time changed, a herdr server appeared or vanished
   (`gpui-live-snapshot.ps1` compare), or the `servers=` line differs.
4. **`keitora-app`** is gone, or its PID or start time changed.
5. **New log lines** past the T0 length (or across the rotation into `.1`) match
   `^\S+ (ERROR|WARN ) ` or `panic`.
   - New WARN lines are printed for the human. Only `ERROR`/`panic` fail, since Tauri warns
     routinely.
   - Excluded: lines whose timestamps are earlier than T0.
6. **A leftover preview server:**
   - any `keitora-herdr.exe` PID not present at T0;
   - any `\\.\pipe\…live-herdr…` name;
   - or the smoke report's `stop.job_empty`/`process_gone` false.

   The PID set from T0 includes a running mock-managed preview server, which must still be there,
   unchanged.
7. **The preview data dir check, which is an allowlist:** after the run, everything under
   `<run>\data` is expected. Nothing named `live-herdr` may exist under the **default** data dir
   when `KEITORA_GPUI_DATA_DIR` was set.

### 6.3 Attribution by file holders

- **The Restart Manager API** (`rstrtmgr.dll`):
  - `RmStartSession` → `RmRegisterResources(files)` → `RmGetList`;
  - it returns `RM_PROCESS_INFO` (pid, process start time, app name) for processes holding those
    files open;
  - **it works without admin** for the current user's processes, called from PowerShell 7 via
    `Add-Type` P/Invoke, with no external tool;
  - each process is identified by its start time, so PID reuse can't mislead it.
- **Limits:**
  - it reports **holders, not writers**. SQLite keeps handles open for the life of a connection,
    so `keitora-app` and, during the run, `keitora-gpui` (its `ReadStores` and poll handles) both
    show as holders of every task DB;
  - it reports no access mode (read-only or read-write);
  - processes of other users or elevated processes may be missing.
- **How to use it anyway:**
  - (a) **sample every 2–5 s during the run** in a background job, recording the set of holders
    per file;
  - (b) at T1, check **no `keitora-gpui` PID still holds any live file**, so the handles closed
    with the app;
  - (c) for a file that changed, the attribution line is "holders seen: keitora-app, keitora
    (CLI)" against "keitora-gpui only". A change to a file that only `keitora-gpui` held fails.
- **Handle enumeration** is not recommended:
  - `NtQuerySystemInformation(SystemExtendedHandleInformation)` plus `DuplicateHandle` works
    unelevated for one's own processes, but it is fragile and can hang on pipes;
  - `handle.exe` needs admin;
  - ETW file-I/O tracing needs admin.
- **The real attribution is structural:** in the smoke configuration the preview performs **zero**
  writes outside `<run>\data`, so any live change is by definition not the preview's, unless it is
  on the lane's row or the registry, which fail 1 and 2 catch.
- **Optional (a small code change):** a preview "live write journal". All live writes, of which
  there should be none, go through one guarded writer that appends to `<data>\live-writes.log`.
  The script asserts the journal is empty.

### 6.4 Launching a plain shell instead of an agent

- Today `launch_steps` always calls `host.run_agent(pane, paths.agent)`, which types the
  sandbox's fake agent (`sessions/mod.rs:457-461`). `run_agent` only accepts a file under
  `<sandbox>\bin` (`sandbox_server.rs:507-531`). There is no agent on live, and real ones are out
  of scope.
- **Proposal: `SessionPaths.launcher: Launcher { Agent(PathBuf), Shell }`.**
  - On `PreviewLive` it is `Shell`: `launch_steps` creates the workspace pane and **skips
    `run_agent`** (no `pane run` at all; the live scope's allowlist drops that shape) and skips
    `reset_hook`. The `agent.is_file()` check is skipped too.
  - The pane runs the server's `default_shell`, which the config already sets to an absolute
    `cmd.exe` (`sandbox_config`, `sandbox_server.rs:81-87`), so no profile scripts run.
  - With no `& exit` suffix the pane ends on `pane close` (terminate, stop-all) or when the user
    types `exit`. The smoke's `ended()` waits on the close, so it holds.
  - The lane reads `idle`/`starting` in the overlay (no hook row ever arrives). That's fine for
    the smoke, and the stale fix keeps every other lane as Tauri wrote it.

---

## Recommended design (for the proposal)

1. **Scope type.** Add `ServerScope::PreviewLive(LiveSignoff, DataDir)` with home
   `<data>\live-herdr`, its own checks (§2.4) and pipes checked against the live and managed
   ones. Reuse `SandboxServer`'s Job, ownership, stop and allowlist (minus `pane run`).
2. **Backend.**
   - `Home::live()` carries a `LiveSessions { allowed: AllowedCwds, inert_env, launcher: Shell }`.
   - Keep a host on live only with the `LiveSignoff` token.
   - On live, skip `reset_hook`, and un-stale only the preview's own lanes in the overlay.
   - Add the option D exclusivity check through `LiveReadOnly` `pane list`.
3. **Registry.** On live, `set_active_project` becomes preview-local (`state-live.json`).
   `reorder_projects`, `remove_project` and `set_diff_base` refuse with
   `Unavailable("…live registry is read-only in the preview")`. Add tests on a live-shaped home.
4. **CLI.**
   - `--live-home × managed` is allowed only with `KEITORA_GPUI_LIVE_HOME=signed-off`, checked in
     `cli.rs` as well as in `launch::choose`.
   - `--session-smoke --live-home` requires `--smoke-lane` and implies quiet mode.
   - `--screenshot` stays refused on live.
5. **Quiet mode.** No UBT process scan or UBT tail, no agent-update schedule and no perf
   subscribe, and notifications off for the smoke.
6. **Evidence.** `live-smoke.ps1` as in §6, run in one low-stakes worktree of the active project
   that has no Tauri session.
7. **Sign-off text.** Correct Part 2 of `plans/0103-gpui-real-terminals/signoff.md`:
   - the home path (`live-herdr`);
   - "no registry writes" (true only after point 3);
   - "hook rows" (none in #132);
   - the rollback deletes `<data>\live-herdr` and `state-live.json`, not `<data>\herdr`, which
     is the mock-managed server.

## Open questions

- **Q1 (human).** Real agents on live, in a later task: which namespace do we use for their
  session rows? B is the preview's own store via launch-scoped hooks; it is safe but splits the
  board if task commands follow it. C is an owner column, which needs a Tauri and CLI release
  first. Or do we accept shared rows plus exclusivity (D)?
- **Q2 (human).** On live, should a lane click in another project switch the preview's view only
  (the recommendation), or is writing `active` (and so switching Tauri) acceptable?
- **Q3 (orchestrator).** Which data dir does the smoke use? A temp `KEITORA_GPUI_DATA_DIR` (the
  recommendation: disposable, no clash with an installed preview), or the real
  `%LOCALAPPDATA%\com.keitora.gpui-preview` as the sign-off text says?
- **Q4 (human).** Do live preview sessions stay Job-bound, dying with the app (today's D4), or
  should a later task detach them like the managed server? #132 keeps the Job.
- **Q5 (orchestrator).** Is a SQLite reader acceptable for the row dump and a consistent backup:
  `py -I` with `sqlite3` in `mode=ro`, or a small read-only `keitora-gpui --dump-live-row` mode?
  Without one, the lane-row check falls back to bytes plus RM holders, which is weaker.
- **Q6 (human).** Which worktree is the low-stakes lane? It must be in the active project, have no
  Tauri session, and not be mid-build.
- **Q7 (orchestrator).** Should `scripts/gpui-live-snapshot.ps1` learn the `live-herdr` pipe and
  folder as an "isolated leftover" pattern, as it does for `herdr-stock\` and `herdr-build\`?
- **Q8 (code).** Confirm `keitora session` with an empty or inert `KEITORA_CONFIG_HOME` fails
  closed. It must not fall back to the cwd walk (`config.rs:2215-2217`), which would find the
  live project from a live worktree's cwd. If it does fall back, the inert env alone doesn't
  protect a hand-typed agent CLI in the pane. Then also set `KEITORA_PROJECT` to an inert config.
