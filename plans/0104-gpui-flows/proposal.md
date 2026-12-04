# 0104 — transfer, drive and agent-update flows on the real backend

**Task:** #104 (`plans/gpui-poc-completion.md` row #104; decisions **R1**, **R2**, **P2**, **P4**, **P5**,
**P6**, **P12**, **P13**; ADRs 0001-0003). **Branch:** `llm/andrew/keitora/0104-gpui-flows` from
`gpui-poc@330225a9`. **Research (P13):** `research/transfer.md` (*tr §n*), `research/drive.md`
(*dr §n*), `research/agent-updates.md` (*au §n*).

**Human gate (R1).** Ends at `review_gate`. Everything runs on the **Sandbox home** and the sandbox's
own herdr server (#103). `--live-home` refuses every flow in this task until the human signs off.

## Goal

On `--backend real --sandbox <dir>`, the three pane-overlay flows that #97 built against the mock run
on the **Backend core** with the same behaviour as the Tauri app:

1. **Claude↔Codex transfer** (and the non-transfer **switch**): transfer, cancel, settle, handoff
   injection, with the UI's phase machine (`gpui/model/src/transfer.rs`) fed by real
   `transfer://progress` and a real `TransferOutcome`.
2. **Driving other worktrees:** the DriveBanner's `drives_list`, take over, pause/resume and release,
   with the rail told when a sandbox `keitora drive …` changes a binding.
3. **Agent CLI updates:** run (in a pane), close, live sessions, stop and restart, plus the update-prompt
   event (`agent-updates://prompt`).

Tauri-only logic each flow needs moves into `keitora-core` (#101's pattern, R2/P4): `src-tauri` calls the
moved code, behaviour is identical, and the moved tests move with it.

## Scope

**In**
- `keitora_core::transfer` (registry, codex env, app-server client, import, transcript, handoff, a sync
  `flow`), `keitora_core::drive` (views + the three DB actions), and the pane half of
  `keitora_core::agent_updates` (`UpdatePane`, `start_run`, the shell family, the watch, the prompt
  detector). `src-tauri` keeps glue and re-exports the old paths.
- `gpui/backend-real`: the `not_yet` stubs for the five transfer methods, the three drive actions plus
  `drives_list`, and the four agent-update pane methods; the prompt event; a **flow guard** that
  refuses anything outside the sandbox.
- A `PaneIo` trait in `gpui/backend-real/src/sessions/` (tibs' request: SessionHost stays narrow),
  implemented by #103's app-side `SandboxHost` through new ownership-checked `SandboxServer` calls.
- `gpui/backend/src/contract_flows.rs`: a `flows_contract!` macro run against the mock and the real
  backend over the same `World` (P5). The mock is corrected where the real store disagrees.
- A runnable **fake Codex** (`keitora-fake-codex`) the sandbox builder can install into `<sandbox>/bin`,
  speaking the app-server handshake/import and `exec resume -o`, for the human's sandbox check.
- One app fix the real backend exposes: inject the handoff summary only once the restarted session is
  idle (React's `injectHandoffWhenIdle`).

**Out** (each a follow-up, recorded in the report)
- **The drive request runner** (`send`/`read`/`reset`/`swap`/`wake`, *dr §1.1 1624-2500*). Its gates
  read the session engine (`status.db` publisher, herdr agent snapshots, *dr §1.4*), which is its own
  slice (P4, ADR 0001). A weaker GPUI-only gate could type into a busy agent. Pane verbs stay unserved,
  so the sandbox CLI times out with its existing "no app" diagnosis (*dr §1.6*). `drive`, `release`,
  `drives`, `prompts`, `answer` and `wait` need no app and work in a sandbox pane today.
- The transfer's transcript preview, the switch confirm and the diagnostics action (#97 departures 4 and
  6); the strict Codex launch (`transfer=true`) on restart; the `pty://resume` notice.
- The agent update dialog (`UiStub::AgentUpdate`): it belongs to the settings drawer (#95, P4).
- `codex_hooks.rs` (startup hook install; not part of the transfer, *tr §1*).

## Architecture

```
crates/keitora-core
  transfer/   mod (wire types, pairs, decisions, events), registry, codex_env, app_server,
              import, transcript, handoff, flow (sync: claude_to_codex, codex_to_claude, switch,
              inject), fake_app_server (cfg(test) + feature "test-support")
  drive.rs    DriveView, PendingPromptView, drive_views, drives_at(db), take_over/pause/release(db)
  agent_updates/  + pane.rs (UpdatePane, start_run, shell family, watch_pane, stop_with),
                  + model::is_codex_update_screen, PROMPT_EVENT
        ▲                                              ▲
src-tauri (glue, identical behaviour)          gpui/backend-real
  #[tauri::command]s → core; AppSink;            flows/ (new): guard.rs, transfer.rs, drive.rs,
  impl PaneControl/UpdatePane for PtyBackend;    agent_update.rs; a per-backend TransferRegistry;
  DispatchGate, recovery lock, strict launch     a transfer thread (not the rail worker)
  stay here; re-exports keep crate:: paths       sessions/pane_io.rs (PaneIo) ← #103's SandboxHost
```

### Seams

1. **`TransferHome`** (core): every path a transfer touches — `registry`, `claude_projects`,
   `user_home`, `scratch` — and a `child_env: Vec<(String, OsString)>` forced onto every spawned Codex
   (*tr §2 path table*). Tauri builds it from today's resolvers (`user_config_path()`,
   `CLAUDE_CONFIG_DIR`/`~/.claude/projects`, `dirs::home_dir()`, `temp_dir()/keitora-transfer`, empty
   child env), so its behaviour is unchanged. The real backend builds it from the sandbox only.
2. **`PaneControl`** (core): the six pane calls the flow makes — `is_terminated`, `live_gen`, `kill`,
   `is_live`, `write_line`, `set_resume_record` (*tr §2 herdr table*). Tauri: an adapter over
   `dyn PtyBackend`. GPUI: over `PaneIo` + #103's `SessionMap`/flags; before #103, `NoPanes`.
3. **`CodexLauncher`** (core): `spawn_app_server(&CodexEnv, &extra_env) -> AppServer` and
   `run_summary(args, env) -> Result<HandoffSummary>`. The production impl is today's `AppServer::spawn`
   / `run_codex_handoff_summary`; tests inject the in-process `fake_app_server`, so no test spawns a
   process (apart from the existing real-spawn smoke tests, which move as they are).
4. **`UpdatePane`** (core, *au §4*): close existing, open, shell, type line, kill, history. Tauri:
   `HerdrUpdatePane` over `PtyBackend` on the reserved key. GPUI: over `PaneIo`; `None` → `run`/`stop`
   answer `Unavailable`.
5. **`PaneIo`** (backend-real `sessions/pane_io.rs`): `send_text(pane, text)`, `send_keys(pane, keys)`,
   `read(pane, lines) -> String`, `shell_name(pane) -> Option<String>`. Implemented by #103's
   `SandboxHost` through three new `SandboxServer` methods beside `run_agent`/`close`, each with the
   per-call ownership check and a `classify_sandbox` allowlist shape; fakes in `sessions/fake.rs` and the
   terminal crate's fake ops (tibs' answer 2).
6. **`EmitSink`** (existing): `transfer://progress`, `worktrees://changed`, `agent-updates://*`. The real
   backend's sinks map them onto `Event::TransferProgress`, `WorktreesChanged`, `AgentUpdate*` by a serde
   round trip into the model types (the #102 mapping rule: an unmappable value is dropped with a log).

### Flow guard (sandbox refusal)

`flows/guard.rs` owns one rule, checked at the moment of use (not only at registry load):
- No sandbox (`--live-home`) → every flow method answers `Unavailable("… needs a sandbox until sign-off")`.
- Every path a flow will read, write or run — worktree cwd, confirmed `jsonl` (canonical), task DB,
  registry, scratch, Claude projects dir, Codex home, the Codex exe — must lie inside the sandbox root
  (`sandbox::inside`) and outside every `LiveHomes` folder; `LiveHomes` gains `~/.claude` and `~/.codex`.
- The Codex exe must be an absolute path inside `<sandbox>/bin` (never a bare name, which would hit
  `PATH`).
- Every child gets `HOME`, `USERPROFILE`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR` forced to the sandbox
  user home, so a real Codex would read and write only sandbox transcripts and its ledger.
- Pane I/O only reaches panes the sandbox server owns (its own check, under #103's guards).

Refusal tests per flow prove each rule (paths, homes, exe, server).

## Technical design

### 1. Transfer (*tr §2-§7*)

**Move.** `transfer_registry.rs` (verbatim; the free `trail()` keeps a `global()` for Tauri, core code
threads `&TransferRegistry`), `codex_env.rs` minus `probe_codex_env_from_machine` and its version cache,
and the pure/Tauri-free parts of `transfer.rs` listed in *tr §2* ("Pure" and "Process spawning"),
`agent_switch.rs`'s `check_switch`/`switch_plan`, and `ResumeRecord`. `fake_app_server.rs` moves with
its 35 harness tests, first and unchanged (protocol fidelity, *tr Risks*). About 165 of the 181 tests
move; the ~16 that need `FakeBackend`, `RecoveryHandle` or the tokio gate stay in `src-tauri` (*tr §6*).
`transfer_code_never_resolves_the_active_project` moves to core and also scans the GPUI flow module.

**Flow.** The async bodies of `transfer_claude_to_codex` (769-909) and `transfer_codex_to_claude`
(919-989) become core sync functions over the seams above, with the host's commit gate passed in as a
closure (`persist: &dyn Fn(&mut dyn FnMut() -> Result<…>) -> Result<…>`), so Tauri keeps
`persist_under_gate` + `DispatchGate` + the recovery lock wrapped around the core call in today's order.

**Real backend.**
- `transfer_worktree` / `switch_worktree_cli` run on a dedicated **transfer thread** (one per call, as
  Tauri's `spawn_blocking`), never the rail worker, so a minutes-long import doesn't stall reads.
- `cancel_transfer` and `transfer_settled` are registry calls answered at once (no queueing behind the
  import).
- A per-backend `TransferRegistry::new()`, not the global.
- `inject_handoff_summary` → core `inject` over `PaneControl::write_line` (the session's owned pane).
- Restart stays the overlay's `Backend::session_restart` (#103), which launches the worktree's CLI from
  the registry the transfer just persisted. #103's launch runs one sandbox agent; this task makes it pick
  `<sandbox>/bin/<cli>` when present (a small change in #103's `sessions/mod.rs`, after it lands).

### 2. Drive (*dr §1-§5*, slice A)

**Move** `PendingPromptView`, `DriveView`, `drive_views`, `release_in`/`take_over_in`/`pause_in`
(2544-2640) into `keitora_core::drive`, path-taking (`drives_at(db)`, `take_over(db, wt)`, …), with
their 4 DB tests (2502, 2533, 2551, 2572) and a wire-parity test against `keitora_ui_model::DriveView`.
`src-tauri` keeps `project_config` and the four command wrappers.

**Real backend.** `drives_list(project)` by resolved name through `State::load`'s filtered registry; the
actions open the DB writable only through the flow guard (by resolved name, not just the active
project); after each action emit `DrivesChanged{project}` + `SessionsChanged`.
**Refresh.** Add `LocalStore::drives_revision()` to `keitora-tasks` (rows, max rowid and `SUM(paused)`
over `drives` + `drive_prompts`); `poll.rs` reads it beside the two revisions and emits
`DrivesChanged{project}` for each moved DB (*dr §3 item 3*).

**Mock.** Match the real store (*dr §2 divergences 1-3*): take over keeps the binding and returns the
escalated count; take over of an undriven worktree → `Ok(0)`; release/pause of an undriven worktree →
`Failed("@x isn't driven")`.

### 3. Agent updates (*au §1-§5*)

**Move** `start_run` and `pane_shell_family` into core behind `UpdatePane`, with `watch_pane`
(`watch` + `history(WATCH_LINES)` + `wait_unless_superseded`) and `stop_with(cli, keys, kill)`; error
strings copied exactly. Nine of the ten pane tests move to core over a `FakePane`; one Tauri test keeps
the exact `FakeBackend` call order (`ListSessions, Spawn, PaneShell, RunLine`). Move
`is_codex_update_screen` and the `agent-updates://prompt` name into core.

**Real backend.**
- `SettingsParts.pane: Option<Arc<dyn UpdatePane>>`; production gets one from `PaneIo` once #103 is in,
  tests a `FakePane`; `None` → `Unavailable`. **A run never executes on this machine:** the line is only
  ever typed into a sandbox pane, and in tests into a fake whose history answers the sentinel.
- `live_sessions(cli)` = #103's live session map, filtered by each worktree's CLI (`sessions_of`);
  empty with no server. `stop(cli)` = core `stop` (emits first), then close each pane through the
  sessions module. `close` = core `close` + `close_existing`. `restart` keeps today's core call with the
  live list filled in.
- **Prompt.** After a sandbox launch of `codex`, a bounded watch (a few reads over ~5 s on the session
  worker) runs `is_codex_update_screen` over the pane's screen and emits `Event::AgentUpdatePrompt`;
  `SettingsSink` decodes the event too. Detection stays in core, so both hosts share it.

### 4. Contract (`contract_flows.rs`)

`flows_contract!(make)`; a `FlowsSubject { backend, keep, codex: FakeCodexScript, panes: FakePanes,
finish_run: Box<dyn Fn(CliKind, i32)>, tick }`. Cases (each runs on the mock and the real backend):
transfer phases in order → `Imported` + CLI persisted + `WorktreesChanged`; cancel mid-import →
`Cancelled`, nothing persisted; cancel after persisting is a no-op; a second transfer for the key is
refused; Codex→Claude → `Done`, then inject → `true`; switch → `Switched{from,to}`; drives list shape;
take over keeps the binding and counts; pause flag; release removes; undriven errors; a run needs a
command; a run reports running then its outcome; close is idempotent; stop emits first and restart hands
back the stopped. Real-only refusal tests live in `real_tests.rs`/`flows/` (guard rules above).

### 5. App

`PaneOverlayStore`'s `InjectHandoff` effect waits 800 ms, then polls the session until it reads idle (15 s
cap), then calls `inject_handoff_summary` (React `App.tsx:562-584`). Ported with its timing tests on the
mock clock.

## Dependencies

- **#103** (tibs-b0): `SessionHost`, `SessionMap`, flags, `SandboxServer`, `SandboxHost`. Stages that
  need them come last; until they land on `gpui-poc`, flows run over `NoPanes`/fakes and the contract
  uses fakes. Shared files agreed: `sessions/pane_io.rs` (new), `sessions/fake.rs`, `sandbox_server.rs`
  (new methods + allowlist shapes), `backend.rs` (rebase over `daemon_shutdown`), `contract_flows.rs`
  (new, not `contract.rs`).
- #97 overlays and `PaneOverlayStore`; #101/#102 core and real backend; #116 agent-update core.

## Risks

- **Size.** About 2,750 lines of transfer code and 3,900 lines of tests move (*tr §7*). Mitigation: move
  verbatim first (a pure `git mv`-style commit with re-exports, tests green), reshape the flow second.
- **Behaviour drift in Tauri** (P2). Error strings, the kill-before-spawn order, the commit-then-persist
  order and the cancel window are pinned by the moved tests plus the kept `FakeBackend` sequence tests.
- **The `$HOME` leak** (*tr Risks*): Codex reads `$HOME/.claude/projects` and `~/.codex` from its
  environment. The forced child env plus the guard close it; a refusal test spawns nothing.
- **Protocol fidelity:** the 35 harness tests move first, untouched.
- **#103 timing.** If #103 hasn't landed by land prep, the PaneIo implementation and the launch-by-CLI
  change wait as a follow-up and the flows stop at `NoPanes` (import, summary and persist work; inject
  and restart are `Unavailable`).
- **Banner visibility:** the DriveBanner draws only over a running pane (#97 departure 1), so the
  end-to-end drive check needs #103's terminals; the lane badge and menu work without them.

## Open questions (to settle in Refine)

1. Move all of `transfer.rs`'s pure code now, or only what the GPUI flow calls? (Lean: all of it, R2's
   "extract, don't rewrite", and it keeps `crate::transfer` users on one source.)
2. `CodexLauncher` as a trait or a pair of closures?
3. Does the drive poll get a new revision in `keitora-tasks`, or should the store refetch drives on
   `SessionsChanged` as React does?
4. Is a runnable fake Codex worth its cost, or do scripts in `<sandbox>/bin` suffice?
5. Should pane verbs be refused quickly instead of left to time out?

## Complexity

**Large**: cross-cutting (`keitora-core`, `keitora-tasks`, `src-tauri`, `gpui/backend`,
`gpui/backend-real`, `gpui/terminal`, `gpui/app`), three flows, new seams, coordination with #103. All
stages run. Fracture splits along the flows: `transfer.md`, `drive.md`, `agent-updates.md`,
`seams-and-guard.md`.

---

## Refine cycle 1: binding revisions

Sources: `research/refine-1-factcheck.md` (*fc n*, sonnet) and `research/refine-1-review.md` (*B/M/m n*,
opus), plus tibs-b0's answers on #103's seams. Where these revisions contradict the text above, **they
win**. Each decision cites what settles it.

### Safety model (replaces "Flow guard" above)

- **R-B1. Exe identity, not env, is the boundary before sign-off (R1, P6).**
  - The sandbox builder writes `<sandbox>/bin/fakes.lock`: one `name sha256` line per fake it installs.
  - Right before **any** execution (the Codex version probe, the app-server, `exec resume`, a pane
    launch, the update line's program), `flows/guard.rs` canonicalises the exe and refuses a reparse
    point under `bin`. It hashes the file and refuses one that isn't in the lock. The order is always
    guard → version probe → spawn.
  - Only the guard can build a `VettedExe` token, and `CodexLauncher` takes one, so a test with a fake
    launcher still runs through the guard (OQ2).
- **R-B1b. Exact child env.** Core models `ChildEnv::{Inherit, Exact(Vec<(String, OsString)>)}`.
  - Tauri passes `Inherit`, so it behaves as today.
  - The sandbox passes `env_clear()` plus exactly these:
    - `SystemRoot` and `PATHEXT`;
    - `TEMP` and `TMP` = `<sandbox>/tmp`;
    - `PATH` = `<sandbox>/bin;%SystemRoot%\System32`;
    - `HOME` and `USERPROFILE` = `<sandbox>/user`;
    - `CODEX_HOME` = `<user>/.codex` and `CLAUDE_CONFIG_DIR` = `<user>/.claude` (*fc 25*);
    - `KEITORA_HOME` and `KEITORA_CONFIG_HOME` = the sandbox's.
  - A test has the fake record its env and asserts exactly this list.
- **R-B1c. Contained ledger home.** `TransferHome::contain(&Path)` runs on the home the server reports
  in `initialize`. In the sandbox, a home outside it aborts the import as a protocol failure, before any
  ledger read. In Tauri it's a no-op.
- **R-m1.** The tree killer's path is a launcher parameter. Tauri keeps `"taskkill"`; the sandbox passes
  `%SystemRoot%\System32\taskkill.exe`.
- **R-m2 / fc 24.** `LiveHomes` isn't plumbed into `Home`. Containment is `sandbox::inside` on
  **canonical** paths, plus the root check `Sandbox::open` already runs, plus the exe lock.
  - `LiveHomes::from_env` gains `~/.claude`, `~/.codex`, and the process's `CODEX_HOME` and
    `CLAUDE_CONFIG_DIR` values, so a sandbox root can't overlap them.
  - Every open uses the canonical path that was checked (closing the junction TOCTOU).
- **R-M2c / fc 26.** `gpui/backend-real/clippy.toml` bans `TransferRegistry::global`, the free `trail`
  and `trail_warn`, `codex_version` and core's resolving `persist_worktree_cli`.
  - Core's public surface keeps only the path-taking `_at` forms.
  - The resolving wrappers stay in `src-tauri`.
- **The sandbox is Windows-only** (*fc 28*): the flows' sandbox paths are `cfg(windows)`. Elsewhere the
  real backend answers `Unavailable`, as it does for #103's sessions.

### Agent updates (replaces §3's run claims)

- **R-B2.** Typing a line into a sandbox pane is a real execution on this machine. So:
  - The run guard accepts only an `UpdateCommand` with `program_is_path` whose program is inside the
    sandbox **and** listed in `fakes.lock`. Brew, bare-name and native updaters are refused before
    sign-off.
  - Core `start_run` takes the host's allowed shell families. Tauri passes today's three, so its
    behaviour is identical. A new `ShellFamily::Cmd` render arm
    (`"<prog>" <args> & echo __KEITORA_AGENT_UPDATE_DONE:%ERRORLEVEL%`) is enabled only by the sandbox
    host, because #103's panes run `cmd.exe` (*fc 1*).
  - The fake `npm` records its argv to a sandbox file, and the contract asserts it.
  - Refusal tests cover a bare name, a program outside the sandbox and an unlisted program; in each,
    nothing is typed.
- **R-fc3.** The GPUI `UpdatePane` runs over `SessionHost` (create, close) plus `PaneIo` (type, read,
  shell). It keeps its own `Mutex<Option<(HostPane, gen)>>` and a generation counter for the reserved
  key, which `SessionMap` never holds.
- **R-fc23.** `SettingsParts.pane` is late-bound (`Arc<OnceLock<Arc<dyn UpdatePane>>>`) and set when
  #103's host starts, because `Settings` is built before any server exists.
- **R-m5.** Core gets a typed `RunRefusal` whose `Display` is today's exact text. The Tauri wire is
  unchanged, and GPUI maps by variant (no command → `Invalid`, as the mock does).
- **R-fc16.** The unknown-shell message moves **byte for byte**, including its 21-space run, and a new
  test pins it. Fixing it is out of scope (P2: identical behaviour).
- **R-fc19.** The prompt decode uses a `PromptPayload { project, worktree, cli }` type, because the event
  is a struct variant.
- **R-m8.** The prompt watch runs on its own thread holding `Weak`. It stops when the generation changes
  or the session is terminated.
  - Departure: the `AgentUpdatePrompt: <cli>` spawn-error path, because #103's launch has no
    `agent start` NotReady step.
- **Mock (fc 22).** `finish_agent_run` clears `running` and emits status, as core's `finish_run` does.

### Transfer (replaces §1's flow shape)

- **R-M1 / fc 5. Steps, not an orchestrator, in Tauri (P2).**
  - Core exposes the steps: `resolve_env`, `codex_version`, `pick_transcript`, `run_import`,
    `persist_plan`, `commit_then_persist`, `release_session`, `summarize`, `write_handoff` and `inject`.
  - Tauri's two `async fn` bodies and `switch_worktree_cli` keep their structure line for line, calling
    those steps inside the same `spawn_blocking` / `persist_under_gate` / `with_recovery_lock`, with
    emits at today's points.
  - GPUI composes the same steps in a sync `keitora_core::transfer::flow`. A shared step-order test runs
    both compositions over the same fakes.
- **R-fc6 / C10-C12.** The host provides the remaining hidden dependencies:
  - `codex_version` becomes a launcher method. Tauri keeps its cache; GPUI probes the vetted exe.
  - The switch's `target_available` is computed by the host.
  - `refresh_integration` is an `after_persist` hook. GPUI's is a no-op: the sandbox herdr's integration
    belongs to #103.
  - Core gets `nix` under `cfg(unix)` for `kill_group_kill` (C3). It can't be compiled here, so it's
    owed to CI (P10).
- **R-M2.**
  - `TransferRegistry` becomes `Arc`-held with an owned `begin_owned()` guard.
  - The transfer thread holds `Weak<State>`. `RealBackend::drop` calls a new `request_cancel_all()`,
    and the commit step re-checks that the backend is alive.
  - #103's launch, resume, restart and terminate skip or refuse an `is_transferring` key (the recovery
    hold's equivalent; tibs agreed).
  - Tests: dropping the backend mid-import persists nothing and ends the thread; a resume during a
    transfer skips the key.
- **R-M3 / fc 4.** GPUI's `PaneControl` runs over #103's `Sessions`:
  - `kill` = close plus clearing the live flag, without setting terminated;
  - `live_gen` and `is_live` come from `SessionMap`;
  - `write_line` goes through `PaneIo`, behind R-B3;
  - `set_resume_record` is a documented `Ok(())`: GPUI has no resume store, because the registry's
    persisted ids drive the relaunch (R-B4).
- **R-B3. Send rule (agreed with tibs-b0).** `PaneIo::send_text` and `send_keys` need a live binding.
  On top of that, exactly one of these must hold:
  - (strict) `pane process-info` shows the pane's foreground process is the launched agent exe, a
    per-CLI fake in `<sandbox>\bin` listed in `fakes.lock`. The flow tests use per-CLI fakes, so this
    rule is exercised for real.
  - (generic) the binding's recorded launch exe is exactly the sandbox's own
    `<sandbox>\bin\keitora-fake-agent.cmd`, #103's interactive fake. It is sendable only while its
    binding is live, so the human's sign-off steps work against it.

  A test proves a generic fake outside a sandbox is never sendable. The check doesn't change #103's
  launch, terminate or restart. Further rules:
  - Text has no control characters, doesn't start with `-`, and is at most 8 KiB. Submit is a separate
    `send_keys Enter` after the 60 ms delay.
  - Otherwise the answer is `Unavailable("the agent in @<wt> isn't running")`.
  - Refusal test: the agent exited → inject is refused, nothing is sent, the handoff file is kept.
- **R-B4. The flows are end to end, not "stop at NoPanes" (the brief's hard requirement).**
  - The #103-dependent stages are required before `review_gate`.
  - This branch stacks on #103: on `gpui-poc` once #103 lands, else on #103's branch tip, recorded as
    "#104 lands after #103" (tibs and the coordinator agreed).
  - The launch gains a validated resume argument (`ResumeArg`, `[0-9A-Za-z-]{1,64}`; shapes
    `pane run <pane> "<abs>" resume <id>` and `… --resume <id>`).
  - **Launch exe (agreed with tibs-b0):** prefer `<sandbox>\bin\<cli>.exe` by the worktree's registry
    CLI. Else fall back to #103's `keitora-fake-agent.cmd` on a sandbox. Refuse, naming both files, only
    when neither exists. The generic fake takes no resume argument; the restart is then fresh, as
    #103's smoke expects.
  - Contract case: after a transfer, the restart runs the per-CLI fake with the persisted thread id,
    which the fake records.
- **R-M3b. PaneIo shapes (four, fc 2):**
  - `pane send-text <owned> <text>`;
  - `pane send-keys <owned> <Enter|Escape|C-c>`;
  - `pane read <owned> --source recent --format text --lines <1..=500>`;
  - `pane process-info <owned>`.

  Each has an ownership-checked `SandboxServer` method and a `classify_sandbox` arm. Tests show
  `LiveReadOnly` and `allow::classify` refuse all four.
  - **No separate prototype (P12):** the Tauri app drives stock herdr 0.9.5 with exactly these verbs
    (`src-tauri/src/backend/herdr/input.rs`, `cli.rs:112`), and the fork is pinned on 0.9.5
    (`scripts/herdr-fork.json`). The sandbox smoke exercises them on the fork.
- **R-M4. Idle on the real backend.** A lane with a bound pane reads `idle` through #103's overlay. The
  ported inject-when-idle (800 ms, 400 ms ticks, 15 s cap, abandon if the project changed) waits for the
  new binding's idle, and R-B3 then confirms the agent can be sent to.
  - Departure: there is no engine idle, so a real Claude that is still booting could be typed into.
    Sandbox fakes buffer input; the human's sign-off run checks a real CLI.
  - Contract case: on a timeout, the handoff file is kept.
- **R-M5. Contract cases the mock can match (P5).**
  - Assert a phase **subsequence** (`Preflight … Importing … Persisting`) plus the outcome variant,
    never the exact list.
  - Mock fixes:
    - cancel emits nothing (Tauri only sets the flag);
    - the refusal reads exactly "a transfer or switch is already in progress for this worktree";
    - the marker stays until `transfer_settled`;
    - inject answers `true` once after a Codex→Claude transfer, else `false`.
  - The fake Codex answers `mock-thread-1`.
  - New cases: "blocked until settled", "inject with no handoff → false", "inject twice → true, then
    false".
  - The cancel is deterministic: the fake Codex holds at `Importing` until released, and the subject's
    `tick` means "advance until phase X".
- **R-m9.** A reply that fails `map_one` becomes `Failed("unreadable transfer outcome")`; only events
  are dropped. A parity test covers every `TransferOutcome` and failure variant.
- **R-m10.** The handoff file uses the resolved name, at `<sandbox>/transfer`. Refusal test: a scratch
  dir outside the sandbox.
- **R-m11.** `CodexLauncher::spawn_app_server` returns `AppServer<Box<dyn Write + Send>>`, so the trait
  is object-safe.
- **R-m6.** The verbatim-move commit records the `cargo test -- --list` counts for `src-tauri` and core,
  before and after. The totals match, apart from the tests listed as staying (about 12, *fc G*).
- **R-m7.** `transfer_code_never_resolves_the_active_project` walks core's `transfer/` files; a sibling
  test in `gpui/backend-real` walks `flows/`.

### Drive (replaces §2's details and the runner "Out" item)

- **R-fc7.** Three DB tests move, rewritten over a bare temp `LocalStore`; the payload test (2572)
  stays.
- **R-fc10.** `drives_revision` = an ordered `group_concat` of each row's `driven`, `driver`, `paused`,
  `forced_from`, `awaiting_turn` and `escalate_after_s`, plus `COUNT` and `MAX(id)` of `drive_prompts`,
  in one read transaction. A DB with no drive tables reads `"0"` (m4).
- **R-fc11.** `State::task_dbs()` returns `(resolved, db)`, and `Moved` carries the set of names that
  moved, so `DrivesChanged{project}` is precise.
- **R-fc12.** A drive opener by resolved name: `inside(root, canonical db)` first, then one
  `#[allow(clippy::disallowed_methods)]` `LocalStore::open` of the checked path.
  - Reads use `open_task_db`, which never creates.
  - Tauri keeps its creating fallback in `drives_list`; core's `drive_views` takes a `&LocalStore`.
- **R-fc13.** The wire-parity test lives in `gpui/backend-real`.
- **R-fc9.** `drives_list` was `empty()`; `real_tests.rs:98` changes with it.
- **R-M6. Pane verbs, honestly.**
  - `wait` needs the engine's `drive_turns`, so it does **not** work without an app; the earlier claim
    is withdrawn.
  - `read` is gate-free: the real backend serves it through `PaneIo::read` + `tail_cap`, reusing core
    moves of `parse_request`, `clamp_lines`, `tail_cap`, the outcome payloads and `resolve`.
  - `send`, `reset`, `wake` and `swap` are **resolved quickly** on the sandbox DB, through
    `drive_request_begin` then `drive_request_resolve` (compare-and-set), as `refused` with an exact
    per-verb reason: `send` needs the session engine's gate; `reset`, `wake` and `swap` need the window's
    confirm events, which the `Backend` trait lacks (OQ5).
  - This happens only on a sandbox, and only on DBs that pass the opener's guard.
  - Every brief item not served is listed for the human at `review_gate`.

### Open questions: settled

1. **Move all the pure transfer code:** yes. One mechanical commit with the m6 count proof, before any
   reshaping (R2 "extract, don't rewrite"; ADR 0001).
2. **`CodexLauncher`:** a trait taking a guard-issued `VettedExe`, object-safe per m11.
3. **Drives refresh:** a new `drives_revision` in `keitora-tasks` (additive; Tauri doesn't call it). No
   extra refetch on `SessionsChanged`.
4. **Fake Codex:** one dev-only Rust binary, `keitora-sandbox-fake`, installed as `codex.exe`,
   `claude.exe` and `npm.exe` and acting by its own file name. Its roles:
   - the app-server, reusing `fake_app_server` under `test-support`;
   - `exec resume -o`;
   - an interactive agent that prints a ready marker, echoes typed input, and records its argv and env;
   - the npm recorder.

   It's listed in `fakes.lock` beside #103's generic `keitora-fake-agent.cmd`, and never bundled (ADR
   0002's preview identity is untouched).
5. **Pane verbs:** resolved quickly, and `read` is served (R-M6).

### Stage order (complexity still large)

1. Transfer core move, verbatim, with re-exports and the count proof.
2. Transfer steps with the seams; Tauri bodies calling the steps; the core `flow`; the step-order test.
3. Drive core, `drives_revision` and the request helpers; Tauri calls them.
4. Agent-update pane core (`UpdatePane`, `RunRefusal`, the gated `ShellFamily::Cmd`, the prompt
   detector) and the Tauri adapter.
5. The fake binary and `fakes.lock` in the sandbox builder; `flows/guard.rs` with refusal tests.
6. Mock fixes and `contract_flows.rs` over the mock; the real backend's flows over fakes: drive, plus
   `read` and the quick refusal; transfer import, summary and persist; the agent-update guards.
7. *After #103:*
   - `PaneIo` in `SandboxServer` and `SandboxHost`;
   - `PaneControl` and `UpdatePane` over `Sessions`;
   - `ResumeArg` and launch by CLI with the generic fallback;
   - the transferring skip;
   - the prompt watch;
   - the real-backend contract with real sandbox sessions.
8. The app's inject-when-idle; screenshots; `signoff.md`.

---

## Refine cycle 2: binding revisions

Source: `research/refine-2-review.md` (*N n*, opus), which reviewed cycle 1's revisions. These win
over everything above. The changes tighten the design without redrawing it, so a third cycle isn't
needed (workflow.md: repeat only on a material design change).

- **N1 (replaces R-M2's "skip `is_transferring`").** `State` gets a `held` set scoped to the transfer
  thread's body: a key is inserted at begin and removed on return or drop (a guard), mirroring
  `with_recovery_lock`.
  - Boot resume skips held keys; rail launch and terminate refuse them.
  - The overlay's `session_restart` and the flow's own `PaneControl` calls are exempt.
  - `is_transferring` stays only for the second-transfer refusal and dispatch.
  - Test: a transfer, then a restart before settle, succeeds.
- **N2 (replaces R-B3's generic rule).** **Only the strict rule stays.** A binding that runs #103's
  generic `keitora-fake-agent.cmd` answers inject and send with
  `Unavailable("the agent in @<wt> isn't running")` and keeps the handoff file. The generic fake stays
  launchable through #103's own launch. Sent to tibs-b0 with the reasons.
- **N3.** The strict check takes the pids from `pane process-info`, resolves each pid's image through
  `SandboxOps::process(pid)`, and requires the canonical image to equal the vetted per-CLI fake, with
  `shell_pid` as an ancestor.
  - An empty or missing list refuses (fail closed).
  - Stage 7's exit runs a fork smoke. If Windows gives no list, inject is recorded as unavailable (a
    departure) until the fork reports one.
- **N4 (replaces `fakes.lock`).**
  - The expected hash comes from the build: the guard hashes the source fake binary once, when the
    backend starts. That binary is the app's sibling `keitora-sandbox-fake.exe` in production, or a
    path injected by tests. All installed names (`codex.exe`, `claude.exe`, `npm.exe`) are copies of it.
    No lock file lives in `bin`.
  - Before execution, the guard opens the exe with `share_mode(FILE_SHARE_READ)` and
    `FILE_FLAG_OPEN_REPARSE_POINT`, checks its final path by handle, and hashes it from that same handle.
  - The handle is held across `spawn`. For a pane launch, it's held until N3's check sees the child
    running that image (5 s cap, else the pane is closed).
  - A test pins that a held file can't be overwritten or renamed.
- **N5.** The boundary, stated exactly:
  - **Spawned roles** (version probe, app-server, `exec resume`) get `ChildEnv::Exact` with:
    - `SystemRoot`, `PATHEXT`, `ComSpec`, `SystemDrive` and `windir`;
    - `TEMP` and `TMP` under `<sb>\tmp`;
    - `PATH` = `<sb>\bin;%SystemRoot%\System32;%SystemRoot%`, expanded, with backslashes;
    - `HOME` and `USERPROFILE` = `<sb>\user`, with `APPDATA` and `LOCALAPPDATA` under
      `<sb>\user\AppData`;
    - `CODEX_HOME` and `CLAUDE_CONFIG_DIR` under `<sb>\user`;
    - `KEITORA_HOME` and `KEITORA_CONFIG_HOME`.

    The fake asserts this list exactly.
  - **Pane roles** rest on exe identity alone, because pane children inherit the herdr server's env.
    Their fake asserts only #103's three pane keys.
  - The fake never calls `dirs::home_dir`.
- **N6.** `VettedExe` lives in core.
  - `pub fn host_trusted(PathBuf)` is for Tauri. `gpui/backend-real/clippy.toml` bans it, and
    `flows/guard.rs` is the single `#[allow]`.
  - `resolve_env` doesn't probe the version; claude→codex calls `codex_version` separately, as Tauri
    does today (`transfer.rs:814`). Codex→claude never probes.
- **N7 (replaces R-M1's shared test).** The cross-host step-order test is dropped. A core test pins
  GPUI's order, which runs **the guard before `release_session`** so a refusal never strands a
  worktree. Tauri's order stays pinned by its moved and kept `FakeBackend` tests. Binding constraints:
  - The `PaneControl` adapter passes `PtyBackendError`'s Display through verbatim and keeps
    `ListSessions → Kill → IsLive*`.
  - `Persisting`, the trail and `record_resume` stay inside the `commit_then_persist` closure, after
    `mark_committed`.
  - The switch's `refresh_integration` runs after the recovery lock is released and before the
    `worktrees://changed` emit. It is not an in-gate hook.
  - `changes_worktrees` emits after the recovery lock.
- **N8 (stage 1 split).**
  - **1a** moves the prerequisites, re-exported from their old paths:
    - `ResumeRecord`;
    - `CODEX_NO_UPDATE_CHECK`;
    - `truncate_at_char_boundary`;
    - `kill_group_kill` and `process_is_alive`, with core's `nix` (unix) and the `windows`
      `Win32_System_Threading` feature;
    - `transfer_registry.rs`, with `global`/`trail`/`trail_warn` kept and banned in backend-real;
    - `codex_env.rs`, minus `probe_codex_env_from_machine`.
  - **1b** splits `transfer.rs` along N8's lists.
    - What stays in `src-tauri`: `release_session_with`, `record_resume`, `refuse_terminated`,
      `with_recovery_lock`, `persist_under_gate`, `off_runtime`, `load_project`, `TransferCtx`,
      `ProgressEmitter`, the async bodies and the commands.
    - The tests that stay are N8's list. `pub(crate)` items Tauri still calls become `pub`.
  - Each part carries the m6 count proof.
- **N9.** `drives_revision` also folds `MAX(id)` and the pending `COUNT` of `drive_requests`. When a
  sandbox DB's drive revision moves, the poll serves or refuses its pending rows (no event for this
  part).
- **N10. The CLI contract, exactly:**
  - Claim each row with `drive_request_begin(id)` and skip it on `false`.
  - **Refused:** `drive_request_resolve(id, "refused", reason, "")`.
  - **Served `read`:** `resolve(id, "applied", "", tail_cap(text, DRIVE_READ_RESULT_MAX))`, plain text
    capped at 64 KiB, as Tauri's `deliver_read`. A read error becomes `refused` with
    `could not read @<wt>: <e>`.
  - **Before reading, re-check Tauri's gates:** the project isn't open, an unknown worktree, not driven
    by the requester, terminated. A paused drive still allows `read`.
  - The `pane read` lines arm allows `1..=2000` (`DRIVE_READ_LINES_MAX`).
  - Noted for `review_gate`: a `send` filed without `--wait` exits 0, and the refusal shows only in
    `keitora wait`.
- **N11.** The `Cmd` line is `"<prog>" <args> & call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%`.
  - The args must pass `AGENT_METACHARS` and hold no `%` or `!`.
  - Test: the fake `npm` exits 3, and the outcome is 3.
- **N12.** The resume arm is one new `classify_sandbox` shape (tibs-b0: #103 now appends a fixed `& exit` suffix, so the pane ends with its agent; the resume shape keeps it, e.g. `"<abs>" --resume <id> & exit`). `typed` matches
  `"<abs under bin>"( resume| --resume) [0-9A-Za-z-]{1,64}`. #103's tests that expect the generic
  launch are updated for launch by CLI.
- **N13.** The core scan (R-m7) forbids these in `transfer/*.rs` production code: `dirs::`,
  `temp_dir(`, `env::var`, `user_config_path` and `global()`, apart from the allow-listed registry
  `global` definition. The resolving wrappers live only in `src-tauri`.
- **N14.** The fake binary is its own crate, `crates/keitora-sandbox-fake`, a dev tool with its own copy
  of the app-server replies. It doesn't enable `keitora-core/test-support`, so that feature never
  unifies into app builds. Core's tests keep `fake_app_server` under `cfg(test)`.
- **N15.** A formatted handoff over 8 KiB answers `Unavailable("the handoff summary is over 8 KiB")` and
  keeps the file. This is a departure: Tauri types any length.
- **N16.** Stages 1-6 stay off #103's files and are based on `gpui-poc`. The branch rebases onto #103
  (landed, or its tip) only at stage 7.

### Refine: complete

All open questions are settled (cycle 1 OQ1-5, refined by N2, N4 and N14). Complexity stays **large**;
the next stages are Fracture (one document per flow plus seams), Singletonize and the Loss check.
