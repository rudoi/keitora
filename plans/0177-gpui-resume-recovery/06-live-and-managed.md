# 0177 / 06 — The live home (`live_agents`) and the managed server's restart

Source: `proposal.md` revision 5 (with the R4 corrections), sections 7 and 10.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`, `app/` means `gpui/app/src/`,
`term/` means `gpui/terminal/src/`. Line numbers are checked against the rebased tree (`a964a585`, #167 landed).

## Goal

1. **`live_agents`**: a Preview setting, off by default and behind its own confirm, that lets Restart, Fresh, boot resume
   and recovery launch agents in the user's real worktrees using the same resume logic as the sandbox. It always refuses a lane
   the Tauri app has a live session in (through #167's gate). The real-CLI launch itself (discovery, flags) is #184 and consumes
   this work; until it lands, "on" still refuses agent launches, with a pointer to it, and recovery never queues live lanes.
2. **The managed server restarts after a crash.** In mock runs with `--terminals managed` (the only runs that use it) a crashed
   managed server is restarted by the shared driver, with its backoff and crash-loop limit.

## Context it depends on

- `01-shared-extractions.md`: `recovery::driver` with the handle, `Parked`, `controller`.
- `03-gpui-resume.md`: the store (writes in `agent_for`, as in Tauri), `agent_for`, the launch path, `AgentArgs`; `04-gpui-recovery.md`:
  the `reconcile` filter this doc defines the live half of, the gate, the machine inputs, `SessionTuning`.
- `05-app-and-pane-ui.md`: the `live_agents` switch UI (in `settings/preview.rs`), `recovery_pane_message` and the Recovering overlay
  the managed server reuses.
- **#167 has landed.** Where its code is now:
  - `SessionMode::LiveShell { lanes: Vec<LiveLane>, scope: Option<LaneScope> }` (`be/sessions/mod.rs:85-98`); `scope: Some` is the live
    smoke's one lane, `scope: None` is **real-projects mode** (the preview on the user's real projects). `SessionPaths.bin` is
    `Option<PathBuf>` (`None` in real-projects mode, the panes keep the user's `PATH`, `be/sessions/mod.rs:68-80`).
  - The homes: `Home::live_smoke` (`be/real.rs:143`), `Home::live_projects` (`be/real.rs:178-203`, `lanes`, `bin: None`, `scope: None`),
    `Home::real_projects()` (`be/real.rs`, true for the real-projects home), chosen by `choose_live_projects` (`be/launch.rs:263`, building
    the home at `:336`).
  - The live gate: `LiveGate::new` (strict) and `LiveGate::shared` (shared policy: a verified live herdr with no panes at all is clear)
    in `term/sandbox_server.rs:229-262` (`check` `:258`); `HomeScope::LiveShell { allowed, gate }` (`:213-222`);
    `SandboxServer::create` runs `gate.check(cwd)` after the pane-env check and before `workspace create`
    (`term/sandbox_server.rs:1478-1510`, the gate at `:1506-1509`); `recheck_exclusive` (`:1149-1160`); `run_agent` refuses an agent on a
    live home (`:1530-1538`, "a live shell lane runs no agent"); `check_agent_path` requires `<sandbox>\bin` (`:1029-1053`).
    The app picks `LiveGate::shared` for real projects (`app/focus/sandbox.rs:496-545`, the choice at `:513`).
  - The gate's reads and rules: `term/live_gate.rs:25` (`LiveReads`), `:136` (`exclusive`), `:144` (`clear_of_live_panes`), `:197`
    (`autorun_clear`); the test doubles `term/live_fake.rs:29` (`FakeLive`, `pub(crate)`); the gated-server tests
    `term/sandbox_server/tests.rs:1696`, `:1829`, `:1838` (`live_server_gated(.., LiveGate::new | LiveGate::shared)`).
  - The real-projects opt-in: `app/src/real_projects.rs` (`FILE = "preview.json"` `:21`, `KEY = "real_projects"`, `applies`, `store`),
    `StateFile::load_real_projects` / `save_real_projects` (`app/src/state_file.rs:176-186`), the pre-read in `app/src/main.rs:226-231`,
    the drawer switch `app/src/settings/preview.rs` (`PreviewSection`, `opt_in_confirm`).
  - A live lane still refuses Restart (`be/sessions/mod.rs:554-558`: "a live lane isn't restarted: terminate it and launch it again") and
    is never resumed at boot (`be/sessions/mod.rs:265-268`).
  - The preview's own live folder is `<data>\live-herdr\herdr` (`gpui/model/src/signoff.rs:48-70`, `LiveShellLayout`).
- #176 (confirm before Restart/Fresh/Terminate) has landed (`app/dialog/confirm.rs:82`, `app/rail.rs:1350-1372`).

## Files

Create:
- `app/focus/managed_recovery.rs` (new): the app-side executor and wiring for the managed server (section 2).
- `be/sessions/launcher.rs` (new): `LiveAgentLauncher` (section 1).

Edit:
- `be/sessions/mod.rs`: `SessionPaths` (new `live_agents: bool`, `:68-80`), `Sessions` (the launcher), `launch_target` (`:538-569`),
  `agent_for` (`:571-602`), `launch_steps` (`:638-708`), `reconcile` filter (04).
- `be/real.rs`, `be/launch.rs`: `Home::live_projects` (`:178`) and `choose_live_projects` (`:263`, `:336`) take `live_agents: bool` and put
  it in `SessionPaths`; `SessionTuning.live_launcher` (04).
- `be/sessions/fake.rs`: a refusal knob for `create`; `be/sessions/tests.rs` (live tests: `:877`, `:897`).
- `app/src/main.rs` (`:226-231`, the pre-read), `app/src/real_projects.rs`, `app/src/state_file.rs` (05, section 5).
- `app/focus/managed.rs` (`watch_exit` `:113-150`, `ManagedRun` `:155-206`, `ManagedQuit` `:208-221`, `stop_installed` `:223-239`),
  `app/focus/mod.rs` (`server_exited` `:1151-1170`, the exit watch `:559-565`), `app/main.rs:555` (`ManagedQuit` built here).
- `gpui/model/src/recovery.rs` and `app/banners.rs` (the reason overlay, section 1).
- `term/sandbox_server/tests.rs`, `term/live_gate_tests.rs` (terminal-layer refusal tests).
- `crates/keitora-sandbox-fake/tests/real_server.rs` (the managed restart verification, section 2).

## Design

### 1. `live_agents`

- **Setting.** `live_agents` (bool, default `false`) in the same `preview.json` as #167's opt-in, under the key `"live_agents"`
  (`real_projects::LIVE_AGENTS_KEY`, new), through `StateFile::load_live_agents` / `save_live_agents` (new, beside
  `load_real_projects`, `app/src/state_file.rs:176-186`). The drawer switch, its confirm and its disabled rule are in
  `05-app-and-pane-ui.md`, section 5 (`app/src/settings/preview.rs`). It is **pre-read in `app/src/main.rs:226-231`** with #167's
  opt-in and needs "restart to apply". It reaches the backend as `choose_live_projects(.., live_agents)` -> `Home::live_projects(.., live_agents)`
  -> `SessionPaths.live_agents` (new `bool`; `false` on a sandbox and on the live smoke).
- **It applies only in real-projects mode** (`SessionMode::LiveShell { scope: None, .. }`). The live smoke stays plain shells with the inert
  environment (`scope: Some`), and plain live has no sessions. On a sandbox the flag is ignored.
- **Off** (the default): live Restart and Fresh stay refused with today's message (`be/sessions/mod.rs:554-558`); boot and recovery relaunch nothing
  on live lanes. Recovery still restarts and reports the live server.
- **The `LiveAgentLauncher` seam (new, decided).** `be/sessions/launcher.rs`:

  ```rust
  pub(crate) trait LiveAgentLauncher: Send + Sync {
      /// Whether agents can be launched on live lanes at all now.
      fn can_launch(&self) -> bool;
      /// The vetted agent executable for `cli` on this live lane, or the refusal.
      fn exe_for(&self, cli: CliKind, lane: &LiveLane) -> Result<PathBuf, BackendError>;
  }
  ```

  The production implementation `Unlaunchable` answers `can_launch() == false` and `exe_for` with
  `BackendError::Unavailable("agent launches on live lanes need #184's real-CLI launch")`. #184 implements the production launcher
  (discovery, vetting, `.cmd` shims, autonomy and hook-trust flags through `keitora_core::resume::agent_args`). Tests inject a
  `FakeLauncher` (`can_launch` true, `exe_for` a fake path) through `SessionTuning.live_launcher` (04). `Sessions` holds an
  `Arc<dyn LiveAgentLauncher>`.
- **On:**
  - `agent_for` on a live lane (`SessionMode::LiveShell`, with `live_agents`, real-projects mode) asks `launcher.exe_for(cli, lane)`
    first, so its refusal propagates **before any pane or store write**, then resolves the decision with the same store, observation
    and fallback as the sandbox (03). Restart, Fresh, boot resume and recovery resume all go through this.
  - **Store writes** follow 03: they happen when the decision is made, after the launcher has given an exe. A pane create that the
    live gate then refuses leaves them standing (the observation is true, and a Fresh the user asked for stays asked for), as in Tauri.
  - Every new pane in a live lane passes the live gate inside `SandboxServer::create` (`term/sandbox_server.rs:1506-1509`): the user's Keitora
    herdr is verified running and has no pane in or above the worktree (`LiveGate::shared`). **So a lane the Tauri app has a live session in is
    refused before anything runs.**
- **`reconcile` and recovery on live lanes (decided).** The `reconcile` filter (04) includes a live lane's key only when
  `live_agents` is on **and** `launcher.can_launch()` is true. Production cannot launch until #184, so until then live lanes are **never queued**
  and episodes do not fail. With the flag on and a launcher that can launch (#184, or a test), live lanes are resumed like sandbox ones.
- **The banner line for skipped lanes (decided).** The executor keeps `skipped_live: Mutex<HashSet<SessionKey>>`, filled by `reconcile` with
  the live lanes it did not queue. While it is non-empty and the phase is `Healthy`, `emit` overlays the published snapshot:
  `reason = "your live lanes need relaunching"` and `reason_code = "live_lanes_need_relaunch"` (`LIVE_LANES_NEED_RELAUNCH`, new const in
  `gpui/model/src/recovery.rs`). `banner_visible` (`:27-37`) returns true for that code, and the strip hides its Resume button for it (nothing to
  resume). A key leaves the set when the user launches or terminates it; the set clears at the next episode start; when empty the overlay stops.
- **Hooks on live.** In real-projects mode the panes carry the user's own Keitora variables (#167), so the agents' hooks write the user's task DBs,
  as with the Tauri app. That is expected, and is the reason for the toggle.
- **#167 has landed**, so the live stage is no longer waiting on it; it is still sequenced last (it needs the stages above).

### 2. The managed server after a crash

The managed server (`keitora_terminal::managed`, `<data>\herdr`) runs only in mock runs with `--terminals managed` (`uses_preview_server`,
`app/focus/sandbox.rs:78`). A real-backend run has one server, the session host, which 04 already recovers. Today a managed server's exit is only
noticed: `watch_exit` (`app/focus/managed.rs:113-150`) posts the exit code on `ManagedRun`'s channel (`async_channel::bounded(1)`, `:164`), and
`FocusView::server_exited` (`app/focus/mod.rs:1151-1170`) shows the stage error "The terminal server failed: ...", shuts the panes down and tears
the server handle down.

New, in `app/focus/managed_recovery.rs`:

- An app-side `Executor` over the shared driver (01):
  - `start_server(_, how)` = `keitora_terminal::managed::ensure(&home, &RealOps, &judge_bundled)` (`app/focus/managed.rs:70-72`, the same exact-build
    gate; `ensure` is `term/managed.rs:389`); returns `ServerInstance { pid: ensured.pid(), start_time: <counter from 1> }` and starts a new exit watch.
    **When `ensure` fails its build gate (for example the bundled build is gone or no longer passes `judge_bundled`), `start_server` returns `Err`**: the
    machine treats it as a start failure, so its backoff and crash-loop limit end the retries (`Paused`). The watcher never restarts a build the gate
    refuses.
  - `sample_headroom` = `SystemHeadroom`.
  - `reconcile` = `Ok(ReconcileOutcome::NewGeneration { to_resume: Vec::new() })`; `resume_runner` = a runner that answers `None` (never called).
  - `notify` = no-op. `emit(payload)` stores the snapshot in an app-side holder and notifies the shell.
- **Death** comes from `watch_exit`, which takes a callback `on_exit(Option<i32>)` instead of only posting on the one-shot channel: it bumps an app-side
  generation and sends `RecoveryHandle::death(DeathEvent { exit_code, signal: None, source: Child (Windows) | Adopted (unix: the poll watcher cannot
  read a code), uptime, headroom_at_death: None, instance, detected_at }, generation)`. The machine's backoff and crash-loop limit apply; after the limit
  (`Paused`) the existing path runs unchanged (`server_exited`: the stage error and the panes shut down).
- **Quit and update**: `ManagedQuit::stop_for_update` (`app/focus/managed.rs:208-221`, built at `app/main.rs:555`) gains the handle and sends
  `ExplicitStop` before it stops the server, so an intended stop is never restarted. `stop_installed` (`:223-239`) is the `--stop-managed-server`
  command, a separate process with no handle to a running app; it does **not** send `ExplicitStop`. If a running app's watcher sees that stop, its
  `ensure` restarts the server only while the build gate passes; once the installer has removed or replaced the bundled build the gate fails and the
  backoff and crash-loop limit end it (the proposal's `stop_installed` claim is corrected).
- **The overlay reuses the Recovering overlay (05), with no invented text.** While the managed machine is not `Healthy` and not `Paused`, every pane gets
  `DaemonState::Disconnected` and `PaneRecovery::Recovering` and the message `recovery_pane_message` gives for the managed snapshot's phase
  (`Restarting` and `Reconciling`: "herdr is restarting - your session will resume automatically"; `Down` and `AwaitHeadroom` with no queue item:
  "Waiting for memory - your session will resume automatically"). There is no queue, so no Start fresh button.
- **Do the panes come back? A gating verification, then a fallback.** Whether a scratch pane source reconnects to a restarted managed server is not
  assumed. A real-server test (below) decides it. **If the pane source reconnects**, the panes re-attach through the existing path
  (`next_pane_status` re-attaches a waiting pane when recovery lets go, `term/pane_status.rs:128-135`) and nothing more is done. **If it does not**, the
  fallback is: when the managed machine returns to `Healthy`, the shell closes and reopens the scratch panes (the existing relaunch path,
  `TerminalPane::relaunch`) on the restarted server.
- The driver thread starts where the managed server comes up (`app/focus/managed.rs::boot` after `watch_exit`, `:99`) through
  `Parked::spawn(Box::new(ManagedExecutor { .. }))` with `ResumeDispatch::Threads`.

## Tests

`live_agents`:
- Session layer (`be/sessions/tests.rs`, `FakeHost` knob `refuse_create: Mutex<Option<HostError>>` (new), `FakeLauncher` through `SessionTuning`): a live
  lane with `live_agents` on and a launcher that can launch, a host whose `create` returns the gate's refusal: **no** agent run reached the host, no agent
  launched and no binding, **no** `ResumeNotice`, the error reaches the caller,
  the map settles (`map.settled`).
- Production launcher: with `live_agents` on, a live Restart is refused with the #184 pointer before any pane or store write; `can_launch()` is false so
  `reconcile` queues no live lane and a crash episode ends `Healthy` with `failed == 0` and the "your live lanes need relaunching" reason on the snapshot;
  launching the lane clears the reason.
- Off: a live Restart/Fresh is refused with today's message; boot and a crash relaunch no live lane; recovery restarts and reports the live server.
- On with a launching `FakeLauncher`: boot and recovery resume the live lane with the same decision as a sandbox lane.
- Sandbox: the flag changes nothing.
- Terminal layer (`term/sandbox_server/tests.rs`, `term/live_gate_tests.rs`, `FakeLive`): a live create with a live pane in or above the worktree is
  refused with the gate's text and **runs nothing** (no `workspace create` call recorded, no `last_exclusive`); the shared gate lets a clear one through
  (`:1829`, `:1838`); `run_agent` on a live home stays refused (`:1536-1538`).
- State file and toggle: default false; the pre-read reaches `SessionPaths` (05, section 5).

Managed server:
- Real-server verification, `crates/keitora-sandbox-fake/tests/real_server.rs`, `a_restarted_managed_server_lets_a_pane_source_reconnect`: runs only with
  `KEITORA_TEST_HERDR_BIN`, in a temp home with `HERDR_*` cleared and its own Job (the file's rig, `:130`, `:141`); `ensure` starts a managed server,
  a scratch pane source opens a pane on it, the server is killed, `ensure` (the call the executor makes) restarts it, and the test records whether the pane
  source reconnects. It asserts the section's chosen behaviour: attached again on its own, or (fallback) closing and reopening the scratch pane succeeds.
- App tests (`app/focus/managed_recovery.rs`, an app-side test double implementing the public `ManagedOps`, `term/managed.rs:344`; the terminal crate's own
  `Fake` `:861` is private): a crash is noticed and the machine walks `Down` -> `Restarting` -> `Healthy` with `ensure` called once; panes read Recovering
  with the phase's message, then Running; a second death inside the breaker window uses the backoff; a crash loop reaches `Paused` and then today's stage error;
  `ExplicitStop` before the stop: no restart; `ensure` failing its build gate ends in `Paused` through backoff.

## Out of scope

- The real-CLI launch on live lanes, `.cmd` shims, autonomy and hook-trust flags, CLI discovery (#184, which implements `LiveAgentLauncher`).
- Reading the Tauri app's `resume.db` on the live home (`--continue` / `resume --last` cover the gap). Antigravity; Codex hook-id capture.
- The managed server's own session resume (it has none).
- herdr's integration install in the sandbox.

## Handoff to #184 (real-CLI launch on live lanes)

#184 is blocked on #167 (landed) and #177. It implements the production `LiveAgentLauncher`
(`can_launch()`, `exe_for(cli, lane)`) and consumes `keitora_core::resume::agent_args` (01). The
refine rounds decided these for it:
- **Path:** the backend resolves the CLI's path through `state.discover()` / `resolve_provider_path`
  (`be/settings.rs`). `discover_cli_cached` is disallowed in backend-real by clippy
  (`gpui/backend-real/clippy.toml`). The terminal checks only the path's properties: absolute, it
  exists, its stem is the CLI's name, and it lies outside the sandbox and app folders.
- **npm `.cmd` shims** (`crates/keitora-tasks/src/config.rs` discovery can return `claude.cmd` /
  `codex.cmd`): the pane runs `node.exe`, so the image match in `runs_image` / `wait_seen` never
  matches. For a `.cmd` path, "seen" means a process other than the pane's shell appears in the
  pane. That is weaker, and stated as such; a native `.exe` keeps the image match.
- **Typed line:** the user's allowed launch flags come first, then the resume words of 03's per-CLI
  grammar. The flags are the autonomy flags from their Keitora config (read-only), plus Codex's
  `-c check_for_update_on_startup=false` and `--dangerously-bypass-hook-trust`, as
  `build_agent_args_opts`. Each is an exact allowlisted word in `quoted()`.
- **The CLI's folder on the pane's PATH**, as in Tauri.
- **Merge surface** shared with #177: `be/sessions/mod.rs` (`agent_for`, `launch_steps`), the overlay,
  `real.rs` and `term/sandbox_server.rs` (`run_agent`, `quoted()`).

## Open items

None. Decided: the `live_agents` flag enters as `SessionPaths.live_agents` through `choose_live_projects` and `Home::live_projects`; the toggle is in
`settings/preview.rs` (05); `reconcile` includes live lanes only with `live_agents` on and a launcher that can launch; the reason overlay is implemented;
the managed overlay reuses `recovery_pane_message`; the managed `DeathSource` is `Adopted` on unix.

## Findings for the planner

All resolved.

1. Resolved: until #184, `reconcile` never queues live lanes (it includes them only when `live_agents` is on and `LiveAgentLauncher::can_launch()`), so
   episodes do not fail.
2. Resolved: the `LiveAgentLauncher` seam is added (production refuses with the #184 pointer; the test implementation returns a fake exe; store writes are
   in `agent_for` after the launcher's exe, as in Tauri; #184 implements the production launcher). The proposal's section 7 is updated.
3. Resolved: "the panes reattach by themselves" is replaced by a gating real-server verification with the fallback "close and reopen the scratch panes after
   the restart"; the Recovering overlay (with `recovery_pane_message`) is reused instead of an invented text. The proposal's section 10 is corrected.
4. Resolved: `stop_installed` cannot reach a running app; the watcher declines to restart when `ensure` fails its build gate, so backoff and the crash-loop limit
   end it. The proposal's `stop_installed` claim is corrected.
5. Resolved: the `ManagedOps` double used in the app's tests is the app's own (the terminal crate's `Fake` is private to its tests).
6. Resolved: `FakeLive` stays `pub(crate)` to the terminal crate; the terminal-layer tests live there.
7. Citation drift corrected against the rebased tree: `be/sessions/mod.rs:554-558` (live refusal), `term/sandbox_server.rs` `run_agent` `:1526-1552` and its live
   refusal `:1536-1538`, `create` `:1478-1510`, `check_agent_path` `:1029-1053`, `LiveGate` `:229-262`; `gpui/model/src/signoff.rs:48-70`;
   `app/focus/managed.rs` `watch_exit` `:113-150` (Windows) and `:129-150` (unix), `ManagedRun` `:155-206`; `app/main.rs:555`.
