# Research: GPUI terminals, the managed keitora-herdr server, and what RealBackend needs

Read-only survey of `gpui-poc` at `1c9d4516` (branch `llm/andrew/keitora/0103-gpui-real-terminals`).
Every claim has a `file:line`. Nothing was built or run.

## TL;DR

- Today **no GPUI pane ever runs an agent session.** Every herdr-backed pane is a *Scratch* pane: a
  `workspace create --cwd <scratch dir>` shell, one per lane, keyed on the lane string, created and
  closed by `ScratchSource` (`gpui/terminal/src/source/scratch.rs:1-35`, `:407-487`). "Launch" and
  "Kill & Restart" just recreate a Scratch shell (`gpui/app/src/focus/pane.rs:806-818`, `:685-698`:
  "Launched: a new Scratch pane (never an agent CLI typed into one)").
- **The Backend and the terminals are wired separately.** `RealBackend` (`gpui/backend-real`) has no
  dependency on `keitora-terminal` (`gpui/backend-real/Cargo.toml:12-24`) and knows nothing about any
  herdr server. The managed server is owned by the app (`gpui/app/src/focus/managed.rs`,
  `gpui/app/src/main.rs:226-235`), never by the backend.
- `--backend real` is **forced to `--terminals mock`** (`gpui/app/src/cli.rs:1026-1038`, test
  `:1090-1096`). So "real backend + managed server" is a combination that does not exist yet.
- RealBackend session actions are stubs: `session_launch/terminate/restart` answer `not_yet`
  (`real.rs:776-786`); `daemon_restart` and `stop_all_sessions` answer `no_private_server`
  (`real.rs:342-348`, `:799-808`). There is **no `daemon_shutdown` on the `Backend` trait** at all
  (`gpui/backend/src/backend.rs:200-300`); it exists only in Tauri (`src-tauri/src/host.rs:1905-1913`).
- The session engine that really launches agents (keymap, `agent start`, resume DB, terminated flag,
  recovery, per-pane `--env`) lives **only in `src-tauri/src/backend/herdr/`** (~33k lines;
  `mod.rs:1-35`, `ops.rs:150-225`, `resume.rs:1-11`, `env.rs:758-800`). It is not in `keitora-core`.
- The managed server is a **live-ish** server: its default home is the installed preview's data folder
  (`%LOCALAPPDATA%\com.keitora.gpui-preview\herdr`), it runs detached and outlives the app. Pointing a
  sandbox run at it would break R1. A sandbox needs its **own** managed home.

---

## 1. How GPUI panes get terminals today

### The `--terminals` modes (`gpui/app/src/cli.rs`)

| Mode | Enum (`cli.rs:107-119`) | What `main.rs::terminals` wires (`main.rs:123-158`) |
|---|---|---|
| `mock` (default, `cli.rs:459`) | `TerminalsChoice::Mock` | `Terminals::Mock(MockSource::new())`; nothing touches herdr |
| `isolated-patched` | `IsolatedPatched` | `focus::isolated::start(&PatchedBoot { bin })` (`main.rs:143-157`); bin = `--herdr-patched-bin` or `default_fork_bin` (`gpui/terminal/src/isolated/session.rs:38`) |
| `managed` | `Managed` | `focus::managed::start(home, ensured)` after the bring-up thread joins (`main.rs:130-142`) |

- `scratch` (panes on the live server) was removed and is refused with `SCRATCH_REMOVED`
  (`cli.rs:103-105`).
- `managed` is interactive-only (`cli.rs:898-901`); `--herdr-patched-bin` doubles as a dev pin for the
  managed build (`cli.rs:886-893`, `focus/managed.rs:20-33`).
- `--stop-managed-server` exits after stopping the install's server (`main.rs:221-225`,
  `focus/managed.rs:226-243`); the installer/uninstaller run it.
- `--backend real` rejects anything but `--terminals mock` (`cli.rs:1036-1038`), with the comment "an
  isolated server's panes would see the live homes" (`cli.rs:1026-1027`).

### `Terminals` → shell (`gpui/app/src/focus/mod.rs:166-180`)

`Terminals::{Mock, Live(test), Isolated { source, server: IsolatedHandle }, Failed(String)}`. Both
`isolated-patched` and `managed` end up as `Terminals::Isolated`, i.e. an `Arc<dyn TerminalSource>` plus
an `IsolatedHandle` wrapping a `Box<dyn IsolatedRun>` (`focus/isolated.rs:40-66`). `Failed` puts the
stage in its error state and opens no pane; there is never a fallback to the live server
(`focus/isolated.rs:1-18`).

### Managed boot (`gpui/app/src/focus/managed.rs:66-101`)

1. `RealOps` brings the server up (`bring_up`, `:55-58`) on its own thread (`begin`, `:50-53`).
2. Builds a `PipePort` on `client_socket_for(home.socket())` (`:79-81`; `client_socket_for` at
   `gpui/terminal/src/isolated/rules.rs:80`).
3. Builds a `ScratchSource::on(RealRunner { env: home.env() }, <home>\scratch, …, fixed_ports(port))`
   (`:82-90`). **So the managed mode still only makes Scratch panes**, just on the managed server.
4. `ManagedRun` watches the server PID's exit (`watch_exit`, `:108-124`) and its `teardown` leaves the
   server running (`:171-179`).

### Lane → pane → stream

- Lane key = `"<registry key>/<worktree>"` (`gpui/app/src/store.rs:577-584`). Note: **registry key**,
  while every Backend session call takes the **resolved name** (`backend.rs:194-197`).
- The focus shell creates `TerminalPane::new(lane_key, Weak<dyn TerminalSource>, …)`
  (`focus/mod.rs:1070-1091`) and passes the backend's terminated flag (`focus/mod.rs:973-976`).
- `TerminalPane::try_open` → `source.open(&lane, size)` (`focus/pane.rs:836-853`) → `PaneHandle`
  (`gpui/terminal/src/source/mod.rs:131-210`) carrying a `StreamTarget { port, pane: PaneId }`.
- `attach` connects `ByteStream::connect(target.port, target.pane, size, history_rows, wake)` and a
  foreground pump task calls `live.stream.pump(&mut self.model)` on each wake (`focus/pane.rs:880-960`;
  `ByteStream` at `gpui/stream/src/stream.rs:784-883`). The hello takes control at the measured size and
  the first Snapshot is the first paint (`gpui/stream/src/lib.rs:1-17`; ADR
  `docs/adr/0001-keitora-renders-pane-output-over-its-own-herdr-build.md`).
- `ScratchSource` wraps the port in `OwnedPort`, which refuses any terminal id this run did not create
  (`source/scratch.rs:83-110`).
- Readiness is the cmd ready gate (`Readiness::Gate`, `source/scratch.rs:468-472`), which assumes the
  Scratch `cmd` prompt (`source/mod.rs:236-245`). An agent pane needs `Readiness::Reported` or a new gate.
- `TerminalSource::restart(lane)` defaults to `close` (`source/mod.rs:225-231`); `relaunch` calls it,
  resets the model and reopens (`focus/pane.rs:806-818`).

### What herdr calls the GPUI client may make

`gpui/terminal/src/allow.rs:73-167` (`classify`) allows exactly: `status server --json`,
`workspace create --cwd <p>`, `pane list|close|get|read`, `terminal session control … --takeover`,
`--help`. Every `HerdrEnv::command` passes `check_argv` (`herdr.rs:267-287`). **No `pane run`,
`agent start`, `--env`, `server stop`, `server`.** The only exception is `ManagedHome::command(Call)`
(`managed.rs:157-165`, `Call::{Status, Serve, Stop}` at `:183-203`), the one place a server is
started/stopped.

### Who launches agent sessions

- GPUI callers: rail lane menu → `RailView::run_action` → `session_restart/terminate/launch`
  (`gpui/app/src/rail.rs:1061-1077`); pane overlay "Launch" → `PaneRequest::Launch` →
  `rail.lane_action(…Launch)` (`focus/mod.rs:1178-1182`, `focus/pane.rs:820-826`); overlay store
  restarts (`pane_overlay_store.rs:300`, `:405`); quit "Stop all" → `stop_all_sessions`
  (`shell/close.rs:170-175`); rail daemon retry → `daemon_restart` (`rail.rs:1404`).
- On `RealBackend` all of these refuse (`real.rs:776-808`); the pane meanwhile just reopens a Scratch
  shell. **Nothing in GPUI launches an agent today.**
- The Tauri reference: `session_terminate` = persist terminated flag then `kill_live`
  (`src-tauri/src/host.rs:1729-1783`); `session_launch` = clear flag then `spawn_pty(… fresh)`
  (`host.rs:1785-1840`); `daemon_shutdown` = `client.shutdown()` + pause gate (`host.rs:1905-1913`);
  `daemon_restart` (`host.rs:1915-1920`). The herdr side: `HerdrOps` seam
  (`src-tauri/src/backend/herdr/ops.rs:150-225`: `workspace_create`, `pane_run`, `agent_start`,
  `pane_close`, `server_stop`, `spawn_server`, `server_instance`…), per-pane env via `--env K=V`
  (`env.rs:758-800`), terminated flag + resume ids in `<herdr home>/resume.db` (`resume.rs:1-11`,
  `:143`), spawn locks per key (`mod.rs:3059-3075`).

---

## 2. The managed keitora-herdr server

Commits: `67ab829c` (pin + sidecar build), `571728a5` (core: bundled build discovery),
`03eabd84` (terminal: managed server), `84e87cc5` (app: `--terminals managed`), `160168b7` (separation
test), `0bed18ce` (own binary, visible exit), `578ef3b9` (off the UI thread), `ed452235` (deps gate).
Plan: `plans/0126-gpui-keitora-herdr/proposal.md`.

### Home and env (`gpui/terminal/src/managed.rs:89-180`)

- `ManagedHome::new(bin, data_dir, vars)`: home = `<data_dir>\herdr` (`HOME_DIR`, `:31`).
  - Refuses a live herdr/Keitora home via `IsolatedTarget::new` (`:101-103`; rules at
    `isolated/target.rs:24-60`: absolute, not under `%USERPROFILE%\.keitora`, `\.herdr`,
    `%KEITORA_HOME%`).
  - Refuses a home overlapping the bundled build's folder (`:104-115`).
  - Env: `HerdrEnv::base(bin, home, vars, |_| false)` (`:118`): sets `XDG_CONFIG_HOME`,
    `XDG_STATE_HOME`, `HERDR_CONFIG_PATH` under the home, strips every inherited `HERDR_*` and
    `KEITORA_PERF_*` (`herdr.rs:186-230`, `is_stripped_var` `:151-156`). Then
    `HERDR_CONFIG_PATH=<home>\config\keitora-herdr\config.toml`, `HERDR_SOCKET_PATH=<…>\herdr.sock`
    (`:119-126`), and `KEITORA_PANE_XDG_{CONFIG,STATE}_HOME` carriers = the user's own XDG (`:36-39`,
    `:127-132`).
  - **It does not touch `KEITORA_HOME` / `KEITORA_CONFIG_HOME`**: the server (and so its panes)
    inherit whatever the app process has. Fine for the preview; wrong for a sandbox (see §4).
- `data_dir` comes from the app's identity (`focus/managed.rs:24-33` →
  `gpui/app/src/shell/identity.rs:48-90`): `KEITORA_GPUI_DATA_DIR` if set (`DataDir::Sandbox`, refused
  inside the live Keitora home), else `%LOCALAPPDATA%\com.keitora.gpui-preview`. **It never follows
  `--sandbox`.** The binary: `bundled_or_pinned(pin, exe)` beside the app; `KEITORA_HERDR_BIN` is
  never read (`focus/managed.rs:20-23`).
- Config written once (`write_config`, `:168-180`): `onboarding = false`, update and manifest checks off
  (`MANAGED_CONFIG`, `:41-42`).

### Lifecycle (`managed.rs:227-397`, Windows `RealOps` `:403-512`)

- `ensure`: status → none: **start**; ours + exact build (`judge_bundled`): **adopt**; ours + other
  build: **replace** (stop, start; notice "sessions restarted", `focus/managed.rs:73-78`); not ours:
  `NotOurs`, left running (`:279-300`, `:314-327`).
- "Ours" = the PID serving the home's named pipe (`pipe_server_pid(pipe_name(socket))`, `:446-448`;
  `isolated/win.rs:43`) has image == bundled exe (`ours`, `:314-325`, path-normalized `same_path`).
- Start: `server` spawned `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`,
  falling back to inside the job (`:454-470`). So **no Job object**: it is meant to outlive the app.
  A failed start stops via socket then kills only the spawned/answering PID after re-checking image
  (`:333-347`, `kill` `:491-493`).
- Stop: `server stop` through its own socket, wait for PID exit, then wait until nothing runs from the
  bundled folder (console hosts) (`stop_ours`/`wait_hosts_gone`, `:371-383`). `stop_for_update`
  (`:304-312`) is the only stop entry, used by the updater (`ManagedQuit`, `focus/managed.rs:203-208`;
  trait `gpui/app/src/updates.rs:120-132`) and `--stop-managed-server`.
- Status: `status server --json` → `ServerSays { version, protocol }` (`parse_status`, `:213-234`); an
  error answer is an error, never "no server". The app's liveness: `ManagedRun::check`
  (`focus/managed.rs:155-166`) + exit watcher on the process handle.
- **Status is not reported to the Backend.** The rail's daemon pill reads `backend.daemon_status()`;
  RealBackend says `never_started()` (`real.rs:722-726`) regardless of the managed server.

### Hooks: `HERDR_BIN_PATH` and `PATH`

- Set by the **fork**, not Keitora: every pane gets `HERDR_BIN_PATH` = the server's own exe, and
  (fork branch, V1) the server exe's directory prepended to the pane `PATH` after portable-pty's
  registry merge (`plans/0126-gpui-keitora-herdr/proposal.md:17-20`, `:87-88`, `:190-194`). Keitora sets
  nothing on the server's `PATH`.
- Proven by the ignored, Windows-only `stock_herdr_and_keitora_herdr_never_see_each_other`
  (`gpui/terminal/tests/separation.rs:15`, `:126-127`, `:228-245`): fork pane resolves
  `keitora-herdr.exe` first and `HERDR_BIN_PATH` = fork bin; stock pane has neither.
- Consumer: `crates/keitora-core/src/deps/tier2.rs:297-298`.

---

## 3. What a RealBackend needs to drive sessions

### Ownership today

- The herdr client in the GPUI app: `HerdrClient` (`gpui/terminal/src/herdr.rs:646-745`) inside
  `Scratch` inside `ScratchSource` (`source/scratch.rs:229-240`), owned by the focus shell via
  `Terminals::Isolated`. `RealBackend` holds `State` (registry, stores, activity, perf) and a worker
  thread (`real.rs:130-140`, `:300-321`); no herdr handle.
- Seams the backend exposes for a server: `daemon_status`, `daemon_stats`, `daemon_recovery`,
  `daemon_list_sessions`, `daemon_restart`, `stop_all_sessions`, `recovery_resume_now`,
  `deps_restart_to_finish`, `agent_update_*` (`backend.rs:216-220`, `:286-303`, `:401-421`). On
  RealBackend: empty / `never_started` / `healthy` / refused (`real.rs:716-745`, `:799-808`,
  `:962-965`).
- Sessions on RealBackend are task-DB hook rows, read-only and **stale** (`real.rs:1-12`,
  `hook_sessions` `:405-414`) via `HookRows` as the core `SessionSource` (`real.rs:615`, `:626`;
  trait `crates/keitora-core/src/projects/mod.rs:33-47`, incl. `terminated_keys`). HookRows reports no
  terminated keys, so `lane.terminated` is always false on RealBackend.

### The mock (`gpui/backend/src/mock.rs`)

- Trait impls record an `Action` and mutate state (`mock.rs:3641-3675`, `:3710-3716`).
- `terminate` (`:1107-1126`): worktree `terminated = true`, session Offline/pid None/agent None,
  activity not working, emits `SessionsChanged` + `WorktreesChanged`.
- `launch(restart)` (`:1147-1185`): restart of a terminated worktree is `Invalid("… is terminated;
  launch it instead")`; otherwise clears terminated, session Idle + pid + agent Present, **bumps and
  returns the generation** (`bump_gen`, gen map `:534`). `fresh` is recorded but ignored.
- `stop_all_sessions` (`:1129-1145`): every session Offline, emits `SessionsChanged` + `DaemonStatus`.
- `daemon_restart` (`:1246-…`): refuses when disconnected and not restartable; queues recovery.

### Contract suite (`gpui/backend/src/contract.rs`)

- No contract covers `session_launch/terminate/restart` or `stop_all_sessions`. Server-related ones:
  `stale_iff_no_server` (`:233`), `working_iff_build_without_a_server` (`:282`),
  `recovery_is_quiet_without_a_server` (`:299`; `daemon_restart` must be `Unavailable`),
  `daemon_status_is_well_formed` (`:314`; disconnected ⇒ `session_count == 0`, `!restartable`).
- `Subject` (`:56-87`) has `set_hook`/`set_task_title`/`tick`, no server handle. `World` has
  `without_server()` (used `:284`, `:301`).
- RealBackend-specific refusal tests: `skeleton_surfaces_answer_empty_or_unavailable`
  (`real_tests.rs:93-105`), `refuses_server_actions` (`real_tests.rs:324-340`: `daemon_restart`,
  `stop_all_sessions` must say "no private herdr server" and emit no `DaemonStatus`).

---

## 4. Isolation guards

| Guard | Where | What it distinguishes |
|---|---|---|
| Live homes for a sandbox | `backend-real/src/sandbox.rs:44-111` (`LiveHomes::from_env`, `check`) + app data folder (`main.rs:201-209`) | `~/.keitora`, OS config/data `keitora`, `~/.herdr`, legacy `keitora-gpui-poc`, any `KEITORA_HOME`/`KEITORA_CONFIG_HOME`/`HERDR_HOME` not inside a sandbox |
| Sandbox marker + registry filter | `sandbox.rs:18-21`, `:442-490`, `filter_registry` `:492` | refuses folder without `keitora-gpui-sandbox.toml`, overlapping a live home, or registry paths outside |
| Real-backend home choice | `backend-real/src/launch.rs:1-77` | `--sandbox`/`KEITORA_GPUI_SANDBOX`; `--live-home` needs `KEITORA_GPUI_LIVE_HOME=signed-off` |
| Sandbox-only writes | `settings.rs:427-430`, `:534-540`; `tasks.rs:84-107` | refuse settings/task writes off a sandbox |
| `Home` shapes | `real.rs:64-125` | `Home::sandbox` (with `shell_env` = sandbox `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `sandbox.rs:467-475`) vs `Home::live` (`allow_live_paths`, `main.rs:256-260`) |
| Isolated target | `terminal/src/isolated/target.rs:24-60` | herdr home not absolute / under `.keitora`, `.herdr`, `KEITORA_HOME` |
| Isolated-patched protocol | `terminal/src/isolated/mod.rs:1-40` | temp `keitora-gpui-perf\<run-id>` home, live server identity (markers, PID, image, start time) captured and re-checked, pipes probed with `WaitNamedPipeW`, spawned suspended into a kill-on-close Job (`job.rs:1-20`, `spawn_suspended_in_job` `mod.rs:322`), teardown never `server stop` |
| Managed home | `managed.rs:97-116` | live homes + overlap with the bundled folder |
| Managed "ours" | `managed.rs:314-325` | PID on the home's pipe must run the bundled exe image; else `NotOurs`, never stopped |
| Argv allowlist + owned panes | `allow.rs:1-13`, `:73-167`, `:192-301`; `herdr.rs:267-287` | exact shapes; pane/terminal ids must be this run's |
| Live client is read-only | `herdr.rs:288-312` (`HerdrTarget`), `LiveReadOnly` `:442-460` | live server: `status` and `pane list` only |
| Server identity | `crates/keitora-core/src/server.rs:12-35` (`ServerInstance { pid, start_time }`, `same_process`) | used by Tauri recovery; not yet by GPUI |
| Data folder | `shell/identity.rs:48-79` | `KEITORA_GPUI_DATA_DIR` refused inside the live Keitora home |

Scripts: `scripts/gpui-sandbox.ps1` (builds the sandbox via the `gpui-sandbox` bin; never deletes on its
own, `:1-14`); `scripts/gpui-live-snapshot.ps1` (read-only before/after; fails when a live server's
PID/start time changes, **a server appears during the run**, a process runs from `herdr-stock\` or
`herdr-build\`, or the registry gains a sandbox fixture, `:1-33`). A sandbox managed server would be
"a server that appeared"; the snapshot needs to learn sandbox managed homes or the runbook must stop it
before the after-snapshot.

**Gaps that matter for this task**

1. The managed home is chosen from the app's data folder, never from the sandbox (`focus/managed.rs:24-33`).
   `--backend real --sandbox X --terminals managed` would put sessions on the preview's real managed
   server.
2. The managed server inherits the app's `KEITORA_HOME`/`KEITORA_CONFIG_HOME`; agent hooks
   (`keitora` CLI) in its panes would write the **live** task DB unless the sandbox's `shell_env` is
   given to each pane. Tauri passes pane env with `--env K=V` on create (`env.rs:758-800`); GPUI's
   allowlist has no `--env` (`allow.rs:120-167`).
3. Whether the fork's Windows pane env keeps non-PATH server vars is unverified (portable-pty rebuilds
   from the registry, `proposal.md:190-194`). Do not rely on server inheritance; pass per-pane env and
   prove it in a fork pane (as `separation.rs:228-245` does for `HERDR_BIN_PATH`).
4. The sandbox's agent CLIs: `Tools::Sandbox { bin }` (`real.rs:84-92`, `settings.rs:56-101`) finds
   agents only in `<sandbox>\bin`. A launch must resolve the agent there (or refuse), never the user's
   `PATH`.

---

## 5. Recommended design

### Shape: a session layer the backend owns, reaching one server through a guarded handle

1. **New seam in `keitora-terminal` (or a small new crate both depend on): `SessionServer`.**
   A handle that can only be built from a `ManagedHome` that passed a **sandbox check**:
   `ManagedHome::for_sandbox(bin, sandbox_root, live: &LiveHomes, vars)` → home
   `<sandbox>\herdr` (inside the marker folder, outside every live home and the preview data folder).
   It owns the herdr client for *agent* calls and exposes typed operations only:
   `create_agent_pane(key, cwd, agent, args, env) -> (pane, terminal)`, `close(pane)`,
   `list() -> Vec<PaneInfo>`, `status()`, `stop()`. Add the needed exact shapes to a **separate
   allowlist** (`workspace create --cwd <p> [--env K=V]…`, `agent start --pane <id> --kind <k> …`,
   `pane close`, `pane list`, `status server --json`), gated on ownership as `OwnedPanes` does. Keep
   `HerdrTarget`/`LiveReadOnly` unable to build any of them.
2. **The app builds the server once and hands it to both sides.** In `main.rs`, when
   `--backend real --sandbox` and `--terminals managed`: derive the managed home from the `Launch`
   (sandbox), not from `identity::data_dir`; `ensure` it; then give
   - `RealBackend::new(home, opener, Some(server))` (new optional field on `State`), and
   - the focus shell a `TerminalSource` over the **same** `SessionServer` (a `SessionSource` that
     attaches to the pane the backend launched instead of creating a Scratch pane).
   Relax `cli.rs:1036-1038` to allow exactly `(Real + sandbox) × (Mock | Managed)`; keep
   `--live-home × Managed` refused until sign-off (and `isolated-patched` refused with real).
3. **Session actions live in backend-real** (`real.rs`, a new `sessions.rs`), on the worker:
   - `session_launch(project, wt, fresh)`: resolve `project` (resolved name) → worktree path via the
     sandbox registry (already filtered, `real.rs:172-188`); refuse unless the path is `inside` the
     sandbox; clear terminated flag; resolve the agent in `<sandbox>\bin`; `create_agent_pane` with
     cwd = worktree, env = sandbox `shell_env` + `KEITORA_PANE_XDG_*` + agent dir on `PATH`; record
     `(key → pane, terminal, gen)` in a keymap; bump and return the generation; emit
     `SessionsChanged`/`WorktreesChanged`.
   - `session_terminate`: persist terminated first (Tauri order, `host.rs:1764-1783`), then close the
     key's pane; emit as the mock does.
   - `session_restart`: mock semantics (`mock.rs:1153-1157`: refused when terminated), close then
     launch; `fresh` chooses resume vs new conversation.
   - **resume** (launch at startup / `recovery_resume_now`): on bring-up, list the server's panes,
     reconcile the keymap (adopted server keeps panes; replaced/started server has none), and relaunch
     keys that were live and not terminated. Resume ids: port `ResumeStore`
     (`src-tauri/src/backend/herdr/resume.rs`) into `keitora-core` per R2 ("extract, don't rewrite"),
     with its DB at `<sandbox>\herdr\resume.db`. Terminated keys feed `SessionSource::terminated_keys`
     so `lane.terminated` becomes real.
   - `stop_all_sessions`: close every pane in this server's keymap (and only those), mark sessions
     offline, emit `SessionsChanged` + `DaemonStatus`.
   - `daemon_shutdown` (new trait method; mock + contract): `server stop` on the sandbox server only
     via `stop_for_update`-style path (ours check first), set a pause gate so nothing restarts it until
     `daemon_restart`/a launch. `daemon_restart`: `ensure` again.
   - `daemon_status`/`daemon_stats`/`daemon_list_sessions`: from the `SessionServer`'s status and
     keymap, so `stale_iff_no_server` and `daemon_status_is_well_formed` keep holding.
   - Without a server (sandbox + mock terminals, or live home) every one of these keeps today's
     `no_private_server` refusal.
4. **Panes attach, they don't create.** The pane's source for a session lane maps the lane key
   (`<registry key>/<wt>`, `store.rs:579`) to the backend's session key (resolved name) and asks the
   keymap for the terminal id; `StreamTarget { port: OwnedPort(PipePort(client_socket_for(home.socket()))),
   pane }` then `ByteStream::connect` exactly as today (`focus/pane.rs:880-900`). `restart(lane)` must
   not close the agent pane (the backend owns it); `relaunch` re-attaches after the backend bumps the
   generation. Readiness becomes `Reported`/stream-driven, not the cmd gate.

### Making it impossible to reach the live or an unknown server

- **Type-level:** the only constructor of `SessionServer` takes a `Sandbox` (opened through its guard)
  plus `LiveHomes`; there is no constructor from env, from `KEITORA_HERDR_BIN`, or from a
  `HerdrTarget`. RealBackend's field is `Option<SessionServer>`, `None` on `Home::live`.
- **Path checks at build:** home inside the sandbox root, not overlapping any `LiveHomes` entry, the
  preview data folder, `%USERPROFILE%\.herdr`, or the bundled folder; socket under the home; pipe name
  ≠ the live/preview pipe names (`isolated/rules.rs:74-80`).
- **Identity checks per mutating call:** the pipe's server PID runs the bundled image (`ours`) and its
  `ServerInstance { pid, start_time }` equals the one recorded at `ensure`
  (`keitora-core/src/server.rs:24-35`); a mismatch refuses (`Unavailable("not the sandbox's server")`)
  and drops the keymap.
- **Per-pane env proof:** every create passes `KEITORA_HOME`/`KEITORA_CONFIG_HOME` from the sandbox;
  refuse a launch whose computed env lacks them or points outside the sandbox.
- **Lifetime:** consider a kill-on-close Job for the sandbox server (as isolated-patched does,
  `job.rs`) so a sandbox run never leaves a detached server; persistence across restarts can then be
  tested explicitly with a "keep" flag, but default to dying with the app until sign-off.

### Tests that prove refusal (all with fakes; no herdr on this machine)

- **Unit (terminal):** `SessionServer::for_sandbox` refuses a home under each live home, the preview
  data folder, a non-marker folder, an overlap with the bundled folder; allowlist rejects agent shapes
  through `HerdrTarget`/`LiveReadOnly`; `--env` values are validated (no `HERDR_*`, sandbox paths only).
- **Fake `ManagedOps`** (pattern at `managed.rs:518-…`): pipe PID with a foreign image → every action
  `NotOurs`, no `stop`/`kill` recorded; recorded instance ≠ current → refused, no herdr call made.
- **Backend-real:** `real_tests.rs` — on `Home::unsandboxed` (`real.rs:95-106`) and live-shaped homes,
  `session_launch/terminate/restart/stop_all_sessions/daemon_shutdown` all `Unavailable` with no
  `Runner` call (keep `refuses_server_actions`, `:324-340`, and extend it); with a fake server on a
  sandbox, launch/terminate/restart/stop_all follow the mock's semantics.
- **Contract:** add `launch_terminate_restart_follow_the_mock` and
  `stop_all_takes_every_session_offline`, run against mock and real-with-fake-server; tighten
  `daemon_status_is_well_formed` for the connected case. Extend `Subject` with an optional server
  fake.
- **CLI:** `cli.rs` tests: `--backend real --live-home --terminals managed` refused;
  `--backend real --terminals isolated-patched` still refused; `--backend real --sandbox X --terminals
  managed` allowed and its managed home is under X.
- **Gated live proof (human-run only, `#[ignore]`, Windows):** a sandbox server pane prints
  `KEITORA_HOME`, `HERDR_BIN_PATH`, `where keitora` and the live server's PID/start time are unchanged
  (extend `separation.rs`), with `gpui-live-snapshot.ps1` before/after.

### Open questions for the plan

1. Extract the Tauri session engine into `keitora-core` (R2) or write a narrow GPUI one? Extraction is
   large (~33k lines in `src-tauri/src/backend/herdr`) but brings resume, recovery, keymap, agent
   start quirks (`agent.rs:127-160`) for free.
2. Does the sandbox server die with the app (Job) or persist like the preview's? Recommend Job until
   sign-off.
3. Does the fork's Windows pane env honor `--env KEITORA_HOME=…`? Must be proven in a sandbox pane.
4. Lane key (registry key) vs session key (resolved name): which side maps, and where two registry
   entries share a resolved name.
