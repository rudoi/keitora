# Refine 1: adversarial review of the real-terminals proposal

This is a read-only review of `proposal.md` against `gpui-poc@68006b73`. It also reads the keitora-herdr
fork checkout at the pinned commit `068a2189d20f` (`scripts/herdr-fork.json:4`; the checkout's HEAD
is that commit). Fork paths are prefixed `fork:`. Nothing was built or run.

## 1. Fact-check

| Claim | Verdict | Evidence |
|---|---|---|
| GPUI panes: `workspace create` on a fixed allowlist, no `agent start`, no `--env` | true | `gpui/terminal/src/allow.rs:120-124` (only `["workspace","create","--cwd",cwd]`); the single choke point is `herdr.rs:258-275` |
| `session_launch/terminate/restart` not-yet; `stop_all_sessions`/`daemon_restart` refuse | true | `gpui/backend-real/src/real.rs:776-786`, `:801-808` |
| `daemon_shutdown` isn't on the trait | true | `gpui/backend/src/backend.rs:216-299`; there is also **no GPUI caller** for it anywhere (grep `daemon_shutdown` in `gpui/` finds nothing) |
| `--backend real` forces mock terminals (`cli.rs:1036`) | true | `gpui/app/src/cli.rs:1036-1037` |
| #126's server is detached with no Job | true | `gpui/terminal/src/managed.rs:417-419`, `:454-470` (`CREATE_BREAKAWAY_FROM_JOB`) |
| Its home is the preview data folder | true, unless `KEITORA_GPUI_DATA_DIR` is set | `gpui/app/src/focus/managed.rs:24-33`; `shell/identity.rs:49-89` |
| Panes inherit the app's `KEITORA_HOME`/`KEITORA_CONFIG_HOME` | partly true | `HerdrEnv::base` never sets them (`herdr.rs:191-230`). On Windows a pane's base env is the server's env **with every registry value laid over it** (`fork:vendor/portable-pty/src/cmdbuilder.rs:138-180`). So a user-level `KEITORA_HOME` in the registry also wins over the server's. Only explicit per-pane env is reliable |
| The Tauri engine is about 33k lines | true | 34,588 lines under `src-tauri/src/backend/herdr/` (`mod.rs` 10,974) |
| Tauri has no "is this server ours" check | true | `supervisor.rs:544-556` stops, then kills whatever PID `server_instance()` reports |
| `SessionServer::for_sandbox(&Sandbox, &LiveHomes, bin)` in `keitora-terminal` | **can't compile** | `Sandbox`/`LiveHomes` live in backend-real (`sandbox.rs:44`, `:113`). keitora-terminal can't depend on backend-real, and backend-real has no terminal dependency (`backend-real/Cargo.toml:12-24`). See B2 |
| It refuses a home under "the preview data folder" | no source for this | `main.rs:198-205` adds the data folder to `LiveHomes` only when it is `DataDir::Local`. With the temp `KEITORA_GPUI_DATA_DIR` the E2E requires, the preview folder is in no list (m1) |
| "The pipe name differs from the live and preview names" | true by construction | the pipe name **is** the socket path (`isolated/rules.rs:74-76`). The check must compare case-folded, normalised paths |
| Ownership by `ServerInstance { pid, start_time }` | too weak as specified | core's `start_time` is in seconds, and `same_process` falls back to the PID alone when a time is 0 (`crates/keitora-core/src/server.rs:12-35`). See M2 |
| Image must be the bundled or pinned build | true today | `managed.rs:314-325` (`ours`) |
| Kill-on-close Job | exists but isn't reachable from managed | `job.rs:1-37` and `spawn_suspended_in_job` (`isolated/mod.rs:304-322`). Managed `RealOps::spawn` breaks away from any Job, so it can't be reused |
| D5 option "`workspace create` with the agent as its command" | **impossible** | `fork:src/api/schema/workspaces.rs:8-20`: `WorkspaceCreateParams` = `source_workspace_id, cwd, focus, label, env`, with no command |
| Extract `ResumeStore` into core | not cheap | `src-tauri/.../resume.rs:17-22` imports `keymap::{held_cwd, normalize_cwd, HerdrPane}`, `cli::{AgentSessionKind, PaneInfo}` and `crate::transfer` helpers. 1,044 lines plus what they drag in (M9) |
| `--stop-managed-server` ignores the pin | true | `focus/managed.rs:209-224` (`home_for(None)`) |
| `HERDR_BIN_PATH` and the PATH prepend come from #126 | true, set by the fork | `fork:src/integration/env.rs:37-57`. Per-pane `--env` is applied **before** them (`fork:src/pane.rs:187-205`), so the server's folder still goes first on PATH |
| stop-all "follows Tauri" | diverges (fine, but say so) | Tauri's stop-all is a server stop (`host.rs:1998`, tl §1.4). The proposal closes panes only. The mock emits `DaemonStatus` on stop-all (`mock.rs:1129-1145`) |

## 2. D5, answered from source (no prototype needed)

The fork is herdr 0.9.5 plus Keitora patches. Its CLI parsers match stock 0.9.5; the fork headers
change only usage text.

- **`workspace create --cwd <p> [--label L] [--focus|--no-focus] [--env K=V]…`: yes.**
  - Source: `fork:src/cli/workspace.rs:42-103`, then `handle_workspace_create`
    (`fork:src/app/api/workspaces.rs:40-68`).
  - Validation is `normalize_launch_env` (`fork:src/app/api/env.rs:3-33`): non-empty key, no `=`,
    no NUL.
  - The env reaches the pane's `CommandBuilder` through `apply_pane_launch_env`
    (`fork:src/pane.rs:187-205`), after `CLAUDECODE`/`CODEX_THREAD_ID`/… are stripped and before
    `apply_pane_base_env`. An explicit `cmd.env` beats the registry merge, so `--env KEITORA_HOME=…`
    does reach a Windows pane.
  - **There is no command parameter:** the pane always starts the default shell (config
    `[terminal] default_shell`, `fork:src/config/model.rs:258-260`). `pane split` also takes
    `--cwd`/`--env` (`fork:src/cli/pane.rs:690-726`).
- **`agent start <name> --kind <k> --pane <id> [--timeout MS] [-- args…]`: yes.**
  - Source: `fork:src/cli/agent.rs:290-…`; server side `start_agent` (`fork:src/app/agents.rs:145-232`).
  - `kind` must be a known agent label (`fork:src/detect/mod.rs:188-218`).
  - The server *types* `interactive_agent_executable(kind) + args` into the pane's shell
    (`agents.rs:197-201`). The binary name is fixed by kind (`claude`, `codex`, `agy`…,
    `detect/mod.rs:153-170`) and found on the pane shell's PATH. An arbitrary fake agent can only
    be started this way if it is named after a real kind.
- **Other ways to run a command:**
  - `pane run <pane> <text…>` = send the text plus Enter (`fork:src/cli/pane.rs:1040-1053`).
  - `pane send-text`/`send-keys`.
  - Tauri uses `workspace create --env` then `agent start` (`src-tauri/.../real.rs:265`, `:369`).
- **GPUI today:**
  - Panes come only from `ScratchSource` doing `workspace create --cwd <scratch>` through the
    allowlist, then typing `CMD_SWITCH` and the `RDY_` gate (`source/mod.rs:236-245`).
  - Managed boot hands that source a `RealRunner { env: home.env() }` (`focus/managed.rs:79-90`).
- **Verdict:**
  - Launch = `workspace create --cwd <wt> --env …` and then start the agent in that pane.
  - Drop the D5 prototype stage. The one runtime fact left (the env really shows up in a sandbox
    pane) becomes an E2E step: the fake agent prints `%KEITORA_HOME%`.

## 3. Findings

### Blockers

**B1. herdr restores its own session on every server start, without the per-pane env, and re-runs agents.**
- **Evidence:**
  - The headless server runs `AppPolicy::PRODUCTION` (`fork:src/server/headless/bootstrap.rs:65`;
    `fork:src/app/mod.rs:80-86`: `restore_session: true`, which no config can change).
  - Restored panes get `PaneLaunchEnv::from_extra(Vec::new())` (`fork:src/persist/restore.rs:572-580`;
    deferred agent resume, `fork:src/app/agent_resume.rs:250-253`). So they carry the
    server/registry env, which means the live `KEITORA_HOME`.
  - `resume_agents_on_restore` defaults to `true` (`fork:src/config/model.rs:269-283`).
    `MANAGED_CONFIG` doesn't turn it off (`managed.rs:42-43`); Tauri does (`env.rs:984`).
  - Any server restart (the proposal's "resume across a server restart", `daemon_restart`, the next
    app run) would bring back shells, and agents named after a real kind, with live env.
  - Those panes aren't in `OwnedPanes`, so GPUI can't even close them.
- **Fix:**
  - The sandbox config writes `[session] resume_agents_on_restore = false`.
  - Before every start, delete `session.json`, `session-history.json` and `session-snapshots\` in the
    sandbox server's config dir (inside `<sandbox>\herdr`; see `rules.rs:478-480` for the names).
  - Give the server process itself the sandbox `KEITORA_HOME`/`KEITORA_CONFIG_HOME` as a second line
    of defence.
  - Tests: the config text, and that the files are gone before `spawn` is called (fake ops).

**B2. The `SessionServer` constructor crosses crate layers.**
- **Evidence:** see the §1 row.
- **Fix:**
  - backend-real defines a narrow `SessionHost` trait: `create(cwd, env) -> (pane, terminal)`,
    `close(pane)`, `list()`, `status()`, `stop()`, `instance_ok()`. `State` holds
    `Option<Arc<dyn SessionHost>>`.
  - backend-real also provides `Sandbox::herdr_home()`, which runs the sandbox and `LiveHomes`
    checks on the path.
  - The keitora-terminal implementation (`SandboxServer`) takes that checked path and re-runs
    `IsolatedTarget::new` plus the bundled-folder overlap check.
  - The app is the only place that joins them, and only on `Launch::Sandbox`.
  - The same trait gives backend-real tests and the contract suite their fake. No GPUI types enter
    backend-real.

**B3. The managed boot starts before the sandbox is chosen, on the data folder.**
- **Evidence:** `main.rs:223-232` (`home_for` and `begin`) runs before `launch::choose` (`:240-255`).
  `home_for` homes the server in `identity::data_dir` (`focus/managed.rs:24-33`).
- **Risk:** lifting `cli.rs:1036` alone would start or adopt the preview's (or a temp data dir's)
  managed server for a sandbox run.
- **Fix:** do it in the same commit as the CLI change.
  - With `--backend real`, never call `home_for`/`begin`.
  - Build the sandbox server after `choose`, from `Launch`.
  - Add a CLI/unit test that real+sandbox+managed never resolves a data-dir home.

### Major

**M1. `ensure()` adopts or replaces; a Job server must only ever be started.**
- **Evidence:** `managed.rs:278-297`. Adopting puts a server outside the Job; replacing runs
  `server stop` on whatever answers.
- **Fix:** the sandbox start mirrors isolated's `pre_checks` (`isolated/mod.rs`, `WaitNamedPipeW`
  probe, never open).
  - Anything that answers the sandbox pipe is refused (`Unavailable("a server already runs in this
    sandbox")`): no adopt, no stop.
  - Otherwise spawn suspended into the kill-on-close Job (`spawn_suspended_in_job`), then resume.
  - Never use `RealOps::spawn`.

**M2. Ownership needs the process handle, not seconds.**
- **Evidence:** `server.rs:12-35` (seconds; PID alone when a time is 0).
- **Fix:**
  - Keep the spawned child's handle for the server's life; an open handle stops the PID from being
    reused.
  - Each mutating call requires all of these:
    - `GetNamedPipeServerProcessId(pipe) == child pid` (`isolated/win.rs:43`);
    - `IsProcessInJob(handle, our job)`;
    - the image equals the bin.
  - An unknown answer anywhere refuses. Do not use `same_process`.
  - The image check alone can't tell two servers from one pinned build apart (other lanes run the
    same sidecar path). The pipe and the Job are what make a server "ours".

**M3. The managed stop waits on the whole build folder.**
- **Evidence:** `stop_ours` → `wait_hosts_gone` → `runs_from(bin dir)` (`managed.rs:371-383`,
  `:494-505`).
- **Risk:** if the preview server or another lane runs from the same folder, the sandbox stop times
  out.
- **Fix:** the sandbox stop is `server stop` (after the M2 check), then `TerminateJobObject`, then
  wait until the Job's active process count is 0. No folder scan.

**M4. A fake agent started by `agent start` resolves through the user's shell and PATH.**
- **Evidence:** the kind fixes the executable name (§2). The pane shell is the user's default (pwsh
  runs `$PROFILE`). Its PATH comes from the registry (`cmdbuilder.rs:168-…`), with `--env PATH`
  then the server folder put first.
- **Risk:** a profile that changes PATH can run the user's **real** `claude`, with real tokens and
  global hooks.
- **Fix (this slice):** no `agent start`.
  - Launch = `workspace create --cwd <wt> --env …`, then type the fake agent by **absolute path**.
    It must lie under `<sandbox>\bin`; refuse otherwise. Use an allowlisted
    `pane run <owned pane> <abs path>`.
  - The sandbox config sets `[terminal] default_shell = "cmd.exe"` (no pwsh profile), which the fake
    expects.
  - `agent start` waits for the real-agent sign-off slice.

**M5. The pane-attach change doesn't fit today's pane flow.**
- **Evidence:**
  - Kill & Restart and Start fresh never reach the backend: `press` → `relaunch` → `src.restart` →
    `close` (`focus/pane.rs:806-823`; default `restart` = `close`, `source/mod.rs:225-231`).
  - Launch re-attaches through `set_terminated(false)` → `relaunch` (`pane.rs:686-697`), which races
    the backend's keymap write.
  - Opening a pane on a terminated lane calls `src.close` (`pane.rs:858-864`).
  - `OwnedPort` refuses ids its own source didn't create (`source/scratch.rs:83-110`).
  - The Scratch gate types into the pane (`source/mod.rs:236-245`).
- **Fix:** a `SessionPaneSource` that:
  - shares the server's owned-pane set;
  - opens by awaiting a keymap entry whose generation is newer than the last one attached (with a
    timeout, after which the pane shows `SpawnFailed`);
  - makes `close`, `restart` and eviction **detach only**;
  - returns `Readiness::Reported` and sends `PaneEvent::Ready` on the first Snapshot, typing
    nothing.

  The pane sends `KillRestart`/`StartFresh` as a `PaneRequest` → `session_restart`.
  `ByteStream::connect`/`pump`/`kick_eager` (`pane.rs:877-960`) stay unchanged, so the eager present
  (`present.rs`) isn't touched. Tests: the source never calls `pane close`, and no input is sent
  before the first Snapshot.

**M6. Sessions don't come from the server, and the contract will catch it.**
- **Evidence:**
  - Rows are task-DB hook rows (`real.rs:1-12`, `:606-630`, `HookRows`). The fake agent writes no
    hooks, so a launched lane still shows offline.
  - `stale_iff_no_server` (`contract.rs:232-243`) needs **every** row to be non-stale once
    `Connected`, including fixture rows with no pane.
  - `terminated_keys` is always empty today.
- **Fix:**
  - Overlay the keymap and flag store in a `SessionSource` wrapper:
    - a live pane reads Idle with its PID;
    - a mapped key that is gone reads Offline;
    - terminated keys come from the flag store.
  - In the contract, `Make` attaches a fake `SessionHost` exactly when `World` has a server (keep
    `without_server()`). Add the connected case to `daemon_status_is_well_formed` (`:314-325`).

**M7. Lane key vs session key is left open.**
- **Evidence:** a lane is `"<registry key>/<wt>"` (`store.rs:577-583`), while backend calls take the
  resolved name (`backend.rs:194-197`; gt open question 4).
- **Fix:** the keymap is keyed by `(registry key, worktree)`. The source maps the lane directly.
  `session_*` resolves the name to the key once, and refuses when two entries share a resolved name.
  Test that.

**M8. `daemon_shutdown` has no caller.**
- **Evidence:** no GPUI UI or code path calls it (§1).
- **Fix:** cut it from this slice, and drop its E2E step. Under D4 the end-of-run teardown is
  stop-all plus closing the app (the Job). Add it later with its Settings entry.

**M9. The `ResumeStore` extraction is heavy, and the fake agent has no resume ids.**
- **Evidence:** `resume.rs:17-22` dependencies; the fake writes no transcripts.
- **Fix:**
  - Extract only the terminate-flag plus "was live" half, as a small core store with the same table
    shape, in `<sandbox>\herdr\resume.db`.
  - The resume-id resolution and `transfer` helpers move with the real-agent slice; record that as a
    follow-up per R2.

**M10. D4 contradicts the E2E text.**
- **Evidence:** ge §4 step 7 expects the managed server to survive closing the app. Under the Job
  it dies.
- **Fix:** restate the step. "Resume" means relaunch the app, get a **new** server (Started), and
  relaunch the keys that were live and not terminated from the store. Record both server PIDs. The
  after-snapshot runs only once the app is closed, which keeps `gpui-live-snapshot.ps1`'s "server
  appeared" check green.

### Minor

- **m1. The preview folder is missing from `LiveHomes` under `KEITORA_GPUI_DATA_DIR`**
  (`main.rs:198-205`). **Fix:** always add the *default* `%LOCALAPPDATA%\com.keitora.gpui-preview`
  (and its legacy name), whatever the override.
- **m2. `--stop-managed-server` honouring the pin** doesn't matter under the Job, and touches only
  data-dir homes. **Fix:** move it to a follow-up, or keep it as a 5-line fix with its test. It
  doesn't gate the E2E.
- **m3. Env validation is under-specified.** **Fix:**
  - Refuse any `HERDR_*`, `KEITORA_PERF_*` or carrier key in `--env`.
  - `KEITORA_HOME`/`KEITORA_CONFIG_HOME` must be `Sandbox::shell_env()` exactly
    (`sandbox.rs:467-475`).
  - `PATH` must start with `<sandbox>\bin`.
  - Set the `KEITORA_PANE_XDG_*` carriers to the sandbox's `user\` dirs, not the user's
    (`managed.rs:127-132` copies the user's), so agents in the sandbox see no real XDG config.
- **m4. Blocking calls on the single worker.** Each CLI call may take up to 10 s (`CALL_DEADLINE`,
  `managed.rs:421`), which stalls rail polls. **Fix:** run session calls on their own thread, or use
  short deadlines on mutating calls.
- **m5. Hook routes outside the DB.** A pane's `keitora` resolves from the registry PATH to the
  user's installed Keitora. Any hook that talks to a running live app over IPC rather than the DB
  isn't fenced by `KEITORA_HOME`. **Fix:** the fake runs no hooks. List this in `signoff.md` as a
  check for the real-agent run.
- **m6. A separate allowlist means a second choke point.** It must also apply `HerdrEnv` and
  `configure_command`, and `LiveReadOnly` must still refuse it. **Fix:** a unit test that every
  sandbox shape is refused by `classify` and by `LiveReadOnly`.

## 4. Size

These are estimates.

| Piece | Code | Tests |
|---|---|---|
| Sandbox server (home + config + session-file wipe, Job start, handle ownership, typed calls) | ~450 | ~350 |
| backend-real (`SessionHost`, flag store, launch/terminate/restart/stop-all, session overlay) | ~700 | ~550 |
| App (CLI and `main` ordering, `SessionPaneSource`, pane request routing) | ~550 | ~350 |
| Contract additions | ~200 | — |

- **With the cuts below:** about 3.2k lines.
- **As proposed:** about 5–6k lines. That adds `daemon_shutdown` (trait, mock, contract), the full
  `ResumeStore` extraction (~1.3k lines moved plus Tauri re-exports), `agent start` with its
  fallback chain, the D5 prototype branch, and the pin fix.

Cut to reach the E2E: M8, M9 (keep only the flag store), M4 (`agent start`), the D5 prototype,
m2, and perf.

## 5. Minimal slice order to reach the sandbox E2E

1. **Plan fix-up.**
   - D5 answered as in §2.
   - Launch = `workspace create --env` plus the fake agent's absolute path.
   - Restate the E2E for D4 (M10).
   - Record the cuts.
2. **Terminal: `SandboxServer`.**
   - Checked home, and config (B1).
   - Refuse anything that already answers, then start suspended into the Job (M1).
   - Ownership by handle, pipe and Job (M2); stop through the Job (M3).
   - Typed calls: create with `--env`, close/list owned panes, status, `pane run` to an absolute
     path under `<sandbox>\bin`.
   - All tested over fake ops.
3. **backend-real.**
   - `SessionHost` trait and `Sandbox::herdr_home()` (B2).
   - Flag store; launch, terminate, restart and stop-all with the mock's semantics.
   - Session overlay (M6) and key mapping (M7).
   - Refusal tests: no host, live-shaped home, foreign or changed instance → no call made.
   - Contract with a fake host.
4. **App.**
   - CLI `(real + sandbox) × managed`, and the boot reordering (B3).
   - One host shared by the backend and `SessionPaneSource` (M5).
   - Pane requests routed to `session_restart`.
   - CLI and pane tests.
5. **Startup resume.** Relaunch the keys that were live and not terminated from the flag store, once
   the new server is Started.
6. **Evidence.**
   - Sandbox E2E per ge §4 with the M10 wording, plus the fake agent printing `%KEITORA_HOME%`.
   - Snapshot before and after; task-DB hash.
   - `signoff.md`, including m5.
