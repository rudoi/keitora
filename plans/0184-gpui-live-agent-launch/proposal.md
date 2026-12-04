# #184 — GPUI: real agent launch on live lanes

Branch `llm/andrew/keitora/0184-gpui-live-agent-launch`, from gpui-poc 2021d72e.

Paths: `be/` = `gpui/backend-real/src/`, `term/` = `gpui/terminal/src/`, `app/` = `gpui/app/src/`.

## Goal

With the Preview's "Launch agents on live lanes" switch on (real projects only), Restart, Fresh, boot resume and recovery start
the user's **real** Claude / Codex CLI in a live lane:
- with the same flags the Tauri app uses: autonomy, Codex's update-check and hook-trust words;
- with the resume id from the Preview's own store;
- with the CLI's folder on the pane's PATH.

When the CLI does not start, the backend reports it the way the Tauri app does ("`<cli> did not start: …`" and
`AgentUpdatePrompt: codex`), so the spawn-failed overlay screens (already in the app) show the real cause.

#177 built the seam (`LiveAgentLauncher`, `Unlaunchable`, `SessionPaths.live_agents`, the recovery filter and the "live lanes need
relaunching" banner). This task fills it in.

## Scope

In:
1. A production `LiveAgentLauncher` (`be/sessions/launcher.rs`). It replaces `Unlaunchable` when `live_agents` is on.
2. The terminal accepts an agent run on a live home that holds the live-agents signoff. Today `run_agent` refuses every live home
   (`term/sandbox_server.rs:1570-1573`), and `check_agent_path` (`:1059-1083`) only admits `<sandbox>\bin`. Both get a live
   variant with their own vetting.
3. Live `claude_projects` (`be/real.rs:256`, `None` today), so Claude resolves `--resume <id>` / `--continue` from the newest
   transcript as on the sandbox.
4. The launch line from `keitora_core::resume::agent_args(cli, &decision, &AgentArgsOpts { autonomy, hook_trust: true })`.
   Its parts:
   - CLI path: the saved provider path (`resolve_provider_path`), else discovery through `state.discover()`;
   - autonomy: `resolve_autonomy`, read-only;
   - the resume id from the store;
   - the CLI folder on the pane's PATH.
5. Launch errors with Tauri's wording, plus a live test that `fresh` starts fresh:
   - `"<cli> did not start: <reason> (tried: …)"`;
   - `AgentUpdatePrompt: codex` when the pane shows Codex's update screen.
6. Gating: everything is behind `live_agents`. Its default comes from one function that returns `cfg!(feature = "main-identity")`,
   so the main identity is all-on by default (#214) and the Preview stays off.

Out:
- Antigravity on live: refused, as on the sandbox.
- Transfer, switch agent and agent update on live (#193).
- Live drive.
- The #215 follow-ups.
- Changing #167's gate policy when the live herdr is down (open question 1).

## Architecture

```
agent_for (be/sessions/mod.rs)
  └─ launcher.exe_for(cli, lane, configured)      ← RealCliLauncher: saved path, else discovery; vetted
  └─ store observe / clear / resolve (as today)
launch_steps → host.create(cwd, agent: Some(exe))  ← #167's LiveGate runs here (unchanged)
run_agent → host.run_agent(pane, exe, AgentArgs::launch(cli, decision, opts))
            terminal: live grammar + live path check + recheck_exclusive, PATH built from the vetted folder
wait_seen (image match; for .cmd any non-shell process)
   └─ gone or never seen → read screen → AgentUpdatePrompt / fallback → "<cli> did not start: …"
```

## Technical design

### Launcher (`be/sessions/launcher.rs`)
- Trait change: `exe_for(&self, cli, lane, configured: Option<&str>)`. `agent_for` (`be/sessions/mod.rs:937`) passes the
  project's saved provider path from `s.config_by_key`.
- `RealCliLauncher { discover: Arc<dyn Fn(CliKind) -> Option<PathBuf> + Send + Sync> }`. Production builds it over
  `state.discover()` (`be/settings.rs:94-104`, the one place `discover_cli_cached` is allowed by `gpui/backend-real/clippy.toml`).
  Tests inject a closure.
- Rule (GPUI's `GpuiProber::exe`, `be/settings.rs:259-263`): use the configured path if it is absolute and non-empty, else
  discovery. Unlike Tauri, Claude is discovered too, because the terminal needs an absolute path.
- Backend vetting, refused with a message naming the CLI and the reason:
  - the file exists;
  - its extension is `.exe` or `.cmd`;
  - its stem is the CLI's binary name;
  - it is not under the sandbox, data or live-herdr folders.
- `can_launch()` is true for `RealCliLauncher` (decided: a switched-on launcher can try; a missing CLI surfaces per lane as
  "did not start", which is what the overlay is for).
- Wired in `RealBackend::with_sessions` (`be/real.rs:1347`). It is `RealCliLauncher` when `home.sessions.agents_on_live_lanes()`,
  else `Unlaunchable`.

### Terminal (`term/sandbox_server.rs`)
- `HomeScope::LiveShell` carries `agents: Option<LiveAgentsSignoff>` (`gpui/model/src/signoff.rs:122-142`). The token is threaded
  `LiveShellLaunch` (`be/launch.rs:105-117`) → `LiveShellSpec` → `real_live_host` (`app/focus/sandbox.rs:496-535`). Without the
  token, `run_agent` still refuses on live, as today.
- `check_live_agent_path`:
  - the general checks: UTF-8, drive-absolute, no metacharacters, no control characters, no `.`/`..` parts;
  - plus: the file exists, its extension is `.exe` or `.cmd`, its stem equals the CLI;
  - it lies outside the sandbox root, the data and `live-herdr` folders and the app's install folder.
  - `agent_stem` strips `.cmd`.
- Live grammar (`tail_ok` for live), each word exact:
  - Claude: `[--dangerously-skip-permissions]`, then the resume words;
  - Codex: `-c check_for_update_on_startup=false`, the resume words, `[--dangerously-bypass-approvals-and-sandbox]`,
    `--dangerously-bypass-hook-trust`.
  - The exact order is `agent_args`' order. The tests pin it against `keitora_core::resume::agent_args` output.
- PATH:
  - `SessionHost::create` gains `agent: Option<&Path>`. On a live home with the signoff, the terminal adds
    `PATH=<vetted exe dir>;<server's PATH>`, duplicates dropped, like Tauri's `pane_path_with`
    (`src-tauri/src/backend/herdr/env.rs:787-888`).
  - Caller text never sets PATH. The fixed-env checks (`check_real_pane_vars`) stay.
- `run_agent` on live calls `recheck_exclusive` before typing, shortening the gap after the create's gate check.

### Backend launch (`be/sessions/`)
- `AgentArgs::launch(cli, &decision, opts)` in `host.rs` wraps `keitora_core::resume::agent_args`. Live lanes use it; sandbox
  lanes keep `from_decision`.
- Autonomy comes from `resolve_autonomy` (`crates/keitora-tasks/src/config.rs:2681`) over the lane's project config.
- Live `claude_projects` = `claude_projects_dir_from(CLAUDE_CONFIG_DIR, live user home)`
  (`crates/keitora-core/src/transfer/transcript.rs:16`), set only when `live_agents` is on.
- `.cmd` shims (`pane_io.rs:165-222`): for a `.cmd` exe, "seen" means a process other than the pane's shell. The weaker
  meaning is commented. `.exe` keeps the image match.

### Launch errors
- When `run_agent` / `launch_steps` give up, the pane's screen is read (`io.read`) before it is closed:
  - if Codex's update screen shows (`keitora_core::agent_updates::model::is_codex_update_screen`), return
    `BackendError::Failed("AgentUpdatePrompt: codex")`;
  - otherwise return `Unavailable("<cli> did not start: <reason> (tried: a -> b -> fresh)")`, sanitized as Tauri's `strict.rs:380`.
- The model's `launch_failure.rs` already parses both. The sandbox gets the same wording: it is one code path, and the overlay
  is the same.
- `resume_one`'s timed-out classification follows the new prefix.

### Switch default
- `StateFile::load_live_agents` (`app/state_file.rs:212`) defaults to `default_live_agents()` =
  `cfg!(feature = "main-identity")`. A stored value still wins.
- Real projects must still be on, as today (`real_projects::applies`).

## Tests (no real CLI, no live herdr)
- **Launcher:**
  - configured vs discovered path;
  - bare/relative configured path → discovery;
  - wrong stem, wrong extension, missing file and inside-sandbox paths refused;
  - `.cmd` accepted.
- **Backend** (`live_backend` + `FakeHost`):
  - the live Restart line equals `agent_args` output;
  - Fresh on live clears and launches fresh;
  - live Claude `--resume <id>` from an observed transcript;
  - early exit → fallback chain → "did not start";
  - Codex update screen → `AgentUpdatePrompt: codex`;
  - `.cmd` seen via a non-shell pid;
  - the switch off → `Unlaunchable`;
  - recovery queues live lanes when on.
- **Terminal** (`FakeLive` / `live_server_gated`):
  - live run refused without the signoff, accepted with it;
  - grammar accepts exactly `agent_args`' words and rejects extra or reordered words;
  - path vetting;
  - PATH built from the vetted folder;
  - `recheck_exclusive` refusal.
- **App:** `default_live_agents` follows the feature; a contract test that the backend's strings produce the overlay's
  CLI-named and update variants.
- **Real check** (sandbox server, fork sidecar, a neutral-named `.cmd` in a temp dir): an interactively typed
  `"<x>.cmd" args & exit` runs the batch and then exits the pane. No real CLI is run.

## Dependencies
- #167 (LiveGate) and #177 (seam): both landed.
- #186 (overlay parity): landed.
- #214 (the main identity's defaults): this task only provides the single default switch.

## Risks
- `.cmd` + `& exit` behaviour: settled by the real check above. If cmd drops the tail after a batch file, the live line uses
  `call "<x>.cmd" …` and the grammar admits a leading `call` for `.cmd` only.
- Install paths with `(`, `%` or `!` are refused by the metacharacter rule. The refusal names the path, and the user can set a
  path without them in Settings.
- The `SessionHost::create` signature spreads to 4 host implementations (mechanical).

## Open questions (for the orchestrator; defaults chosen so work proceeds)
1. Under the main identity the Tauri app and its herdr will not run. #167's `lane_clear` refuses when the live herdr is down
   (`term/live_gate.rs:154-155`), so every live create is refused after cutover. Default: unchanged here (a gate policy
   change belongs with #214/cutover). Flagged.
2. Claude's per-launch `--settings <file>` (Tauri's `launch_prep`) is not added. GPUI relies on its hook-file writer. Default: not
   added.

## Refinement log
- R1 (orchestrator, 2026-12-01): defaults approved.
  1. The gate is unchanged in this task. The main-identity gate policy belongs with #214: a provably down stock herdr is clear;
     a running one with a pane in or above the worktree still refuses.
  2. Relying on GPUI's hook writer instead of Claude `--settings` is fine if it covers everything `launch_prep`'s settings did.
     Stage 002 records the comparison here under "Hook coverage" and notes any gap.
  3. Antigravity refused on live is accepted for this task. It is a parity gap (Tauri launches agy) and is filed as a follow-up.

## Hook coverage
Stage 002's check: what Tauri's `launch_prep` (`src-tauri/src/hooks.rs:229`, via `prepare_worktree` and `launch_prep_for`)
gives a Claude/Codex launch, against what GPUI's hook writer (`be/hooks.rs`, `fill_worktree_hooks` in
`crates/keitora-core/src/hooks/fill.rs`) and the live pane env (`be/launch.rs` `real_pane_vars`) give a live lane.

| Item | Tauri | GPUI live lane | Result |
|---|---|---|---|
| Claude hooks in `.claude/settings.local.json` (Claude and Codex worktrees) | written at every launch | filled by the writer (same events, `merged_hooks_settings`) | covered, for the shown project (see scope) |
| Codex hooks in `.codex/hooks.json` | written at every launch | filled by the writer (`merged_codex_hooks`) | covered, for the shown project |
| Codex hook trust | `--dangerously-bypass-hook-trust` | `agent_args` with `hook_trust: true` (`AgentArgs::launch`) | covered |
| Claude `--settings <launch file>` | only when the project-file write **failed** (a fallback copy of the same hooks, guarded by `KEITORA_LAUNCH_HOOKS=1` in the pane) | not passed; a failed fill only logs | gap (small, rare): no fallback when `settings.local.json` can't be written. Not built (R1 default 2). |
| `KEITORA_PANE=1` | always | always (`real_pane_vars`) | covered |
| `KEITORA_BIN` | `resolve_keitora_bin(wt)`: PATH, then `[cli].path`, then the app's CLI, then the worktree build | the user-level `[cli].path`, else PATH | gap (minor): other order, no project override or app CLI. The hook files carry their own absolute `keitora` path, so hooks are unaffected; only a `keitora` an agent runs by hand differs. Not changed. |
| Stale entry (bin moved) | replaced every launch | the writer fills gaps only; a vanished bin's entry is replaced after `gone_wait` (60 s) | covered for a missing bin; an older-but-present bin is left as is (by design: never undo the desktop app's entries) |
| Scope and timing | every launch, synchronously, in the launching worktree, any project | a pass at start, on every project switch, and every 30 s, over the **shown** project only (`run_pass`, `fill_one` refuses others) | **gap (large)**: boot resume and recovery launch lanes of every project, so a lane outside the shown project (or a worktree created since the last pass) can start with no hooks unless the desktop app already wrote them. Closing it means a pre-launch fill of the lane's worktree from the sessions code, i.e. widening the writer's scope from the shown project to every launched lane. Reported, not built: it changes the writer's write policy on real projects. |
| Antigravity global hooks and trust | written | n/a (Antigravity refused on live) | out of scope |
- R2 (orchestrator, 2026-12-01): hook coverage.
  - Option (A): before each live launch, write the lane's own project hook files. Only for that project, only with
    `live_agents` on, through #175's `HookGrant` and the hook writer's own fill rules (gap-fill; never rewrite a live entry).
  - A failed hook write refuses the launch with a clear reason. A hookless agent is never started.
  - The small gaps (a: no Claude `--settings` fallback, b: the `KEITORA_BIN` lookup order) are accepted as noted under
    "Hook coverage".
  - Implemented in `stages/006-prelaunch-hooks.md`.

## Real check
Settled on 2026-12-01 against a real sandbox server (the fork sidecar at pin `8486028781c6`, a temp sandbox, every `HERDR_*`
cleared, the server stopped by its own PID): **cmd runs the `& exit` tail after a `.cmd` batch typed at an interactive
prompt.** No `call` fallback is needed, and the live line stays `"<x>.cmd" <words> & exit`.

- Gated test: `a_typed_cmd_agent_line_still_exits_its_pane` in `crates/keitora-sandbox-fake/tests/real_server.rs` (runs only
  with `KEITORA_TEST_HERDR_BIN`).
- A neutral `marker.cmd` in the sandbox's `bin` appends a line to `marker.log` and ends on its own, with no `exit` of any kind.
- Two shapes are checked:
  - `"<bin>\marker.cmd" arg1 & exit`, typed at the pane's cmd prompt through the stream. The marker appeared, and the pane
    left `pane list` about 0.1 s later.
  - The server's own `pane run` line from `run_agent` (`"<bin>\marker.cmd" & exit`). The marker appeared, and that pane
    left the list too.
- Negative control: with `& exit` removed from the typed line, the test fails (`the typed line's & exit never ran`), and the
  pane stays listed.
- The full `real_server` suite passed 3 runs in a row (6/6 each).
- R3 (orchestrator, 2026-12-01): the main identity is all on with no prompt; installing the real Keitora is the consent.
  - #214 landed it: under `Build::Main`, `LiveOptIns::all()` mints every proof, `LiveAgents` included, and the Preview section is hidden.
  - Stage 004's `default_live_agents()` was a second source of truth, so it was dropped at the rebase onto #214. The Preview
    keeps its explicit switch and confirm, off by default.
  - The live gate recheck before typing goes through `gate.check`, so it follows #214's `GatePolicy` (`AfterCutover` under Main).
