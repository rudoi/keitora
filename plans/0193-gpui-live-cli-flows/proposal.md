# #193 — GPUI: transfer, switch agent and agent update on live lanes

Branch `llm/andrew/keitora/0193-gpui-live-cli-flows`, from gpui-poc 574beb39 (#184 landed).

Paths: `be/` = `gpui/backend-real/src/`, `term/` = `gpui/terminal/src/`, `core/` = `crates/keitora-core/src/`.

## Goal
With the LiveAgents permission (the Preview's "Launch agents on live lanes" switch; under Main, #214's `LiveOptIns::all()`), the
three real-CLI flows work on live lanes with Tauri parity:
- **transfer**: Claude ↔ Codex, through Codex's app-server import or `exec resume` handoff, then a relaunch;
- **switch agent**: release the pane, change the lane's CLI, relaunch fresh;
- **agent update**: the CLI-wants-update screen → the update dialog → an update line in a pane → restart.

#104 built them for sandbox lanes; #184 built the live launch. On live the relaunch side already works (`live_tail_ok` admits
`build_agent_args` output). The work is the flows' own live paths.

## Scope
In:
1. **Live flow gate.** `require_sandbox` (`be/real.rs:1962-1980`, `flows/transfer.rs:125/:163`, `flows/agent_update.rs:52`,
   cancel/settle/inject at `real.rs:2640/:2652`, `transfer.rs:262`, `agent_update_stop` at `real.rs:2513`) admits a live home that
   holds the LiveAgents proof. Without it the refusal is unchanged; `a_live_home_refuses_every_flow` stays as the off case.
2. **Live flow vet.** The Codex exe for app-server, exec and `--version` comes from #184's `RealCliLauncher::exe_for(Codex, lane,
   saved)` (`vet_live_agent` + `live_agent_forbidden`), not `guard::vet_exe`'s `<sb>\bin` rule. `target_available` asks the
   same launcher, so a switch or transfer target must pass the vet.
3. **Live transfer home.**
   - The real registry (through the write path in 4).
   - `live_claude_projects`.
   - `Tools::codex_home()` (honours `CODEX_HOME`) instead of a hardcoded `~\.codex`.
   - Scratch at `<data_dir>\transfer`, never `%TEMP%`, so the flow-source scans hold.
   - `flow_configs` uses `configs_by_key`, so projects without a committed `keitora.toml` work.
4. **The registry write for a flow.** A transfer or switch must persist the lane's new `cli` and its ids, or the relaunch uses
   the old CLI. Default (Q1): LiveAgents alone permits exactly this narrow write: that project's `cli`, the resume id and the
   thread id, through the registry's locked `update_at`. It is not a general registry write.
5. **Handoff inject (Codex → Claude).** Default (Q2): `takes_lines` admits the transfer's own summary into the lane it just
   relaunched under LiveAgents, and only that line, for that pending handoff. Other typing still needs tasks or drive.
6. **Codex child env.** Default (Q3): a filtered `ChildEnv::Exact`: system variables, `PATH` with the vetted exe folder first,
   `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, and `CODEX_HOME` when set. No `HERDR_*`, `KEITORA_*` or `CLAUDE_CODE_*`. A `.cmd`
   Codex is started through core's own launcher helper, not a shell in flow code. If Rust's batch-argument escaping rejects the
   prompt, the prompt goes through a file, as `--output-schema` / `-o` already do.
7. **Live agent update.**
   - **Shell:** the update pane runs `cmd` (the `SANDBOX_SHELLS` rendering).
   - **Terminal:** the live server admits an *update pane*: a create with no agent, cwd = the user's home, env checked as
     today, and the live gate on that cwd (Q4).
   - **Live update-line vet**, exact shape `render_cmd_line`:
     - args must equal one of the static `CliInfo` arg strings;
     - the program is an absolute, vetted path: the `npm.cmd`/`npm.exe` beside the vetted CLI install, else `npm` resolved on
       `PATH` (skipping the cwd), or the vetted `claude` exe for `claude update`. Bare names are never typed (Q5).
     - The pane env also sets `NoDefaultCurrentDirectoryInExePath=1`.
   - **Target install:** it is the lane's vetted exe (Q7), not `GpuiProber::exe`'s active-project pick.
   - **Preview:** refuse while the user's Keitora app is running (`no_app_running`), since both would update the same install (Q4).
8. **Antigravity:** a switch or transfer to it on live is refused up front, until #218.

Out:
- Antigravity live launch (#218).
- Drive on live.
- The registry-wide write permission (`edit`).

## Design notes
- **Relaunch after a flow:** `session_restart` → `agent_for` reads the registry's new CLI → `exe_for(newCli)` →
  `fill_hooks(newCli)` → the launch. The hook gap-fill, shim flag and errors all come from #184 unchanged. #186's
  `restart_after_failure` works once the registry holds the new CLI.
- **Codex's own import** writes the thread into the real `~/.codex`. That is the point, and it matches Tauri. Keitora itself
  writes nothing into `~/.claude` or `~/.codex`. `contained_by` pins the Codex home that Codex reports to the expected one.
- **Writing the user's real global CLI install** is intended. It stays behind the existing dialog and the stop-first prompt.

## Tests (no real CLI, no live herdr)
- Permission-on twin of `a_live_home_refuses_every_flow`:
  - a live switch writes only the lane's cli/ids and relaunches fresh on the new CLI;
  - a live transfer uses the vetted Codex exe, the scratch under data, the Codex home from `CODEX_HOME`, and the filtered env;
  - the handoff summary is typed into the relaunched lane and nothing else is;
  - Antigravity is refused;
  - a target that fails the vet is refused.
- Update:
  - the line vet accepts each static `CliInfo` line with an absolute vetted program and refuses bare, forbidden-folder or
    altered lines;
  - the update pane create on a live home: home cwd, no agent, gate applied;
  - refused while the user's app runs (Preview).
- Terminal (`FakeLive`, `live_server_gated`): the update-pane create rules.
- Real check (`real_server.rs`, a neutral `npm.cmd` fake): the typed update line runs, and its sentinel and errorlevel come back.

## Open questions (orchestrator; defaults above so work proceeds)
- Q1: may LiveAgents alone make the narrow registry write (cli and ids for the flowed lane), or must `edit` be on too?
- Q2: may the transfer's own summary be typed under LiveAgents alone?
- Q3: filtered `Exact` env for Codex children (default), or `Inherit` for Tauri parity?
- Q4: the live gate on the home-cwd update pane, plus a refusal while the user's Keitora runs (Preview)?
- Q5: absolute programs only, never bare names?
- Q7: update the lane's vetted install, not the prober's pick?

## Refinement log
- R1 (orchestrator, 2026-12-01): all six defaults approved.
  - Q1: LiveAgents alone permits the narrow registry write, on one condition: it goes through the same lossless round-trip check
    as the live settings writes (`registry_round_trips_at`) and refuses when this build would drop unknown keys.
  - Q2: admit only the transfer's own summary line into the lane it just relaunched.
  - Q3: the filtered `Exact` env.
  - Q4: refuse a live update while the user's Keitora runs (Preview only). Under Main the gate is #214's, so there is no extra
    refusal.
  - Q5: absolute vetted programs plus `NoDefaultCurrentDirectoryInExePath=1`. A deliberate difference from Tauri, which types bare
    `npm` / `claude` and so lets cmd find a program in the cwd first; this build never does.
  - Q7: update the lane's vetted install.
  - Antigravity is refused until #218.
- R2 (orchestrator, 2026-12-01, after #218 landed): keep the Antigravity refusal in #193. Every live refusal (a switch or
  transfer to Antigravity, and its update) goes through one function, `refuse_live_antigravity` in
  `gpui/backend-real/src/flows/guard.rs` (message `LIVE_ANTIGRAVITY`). #225 lifts it once #193 lands. Tests that pin it:
  `the_live_antigravity_refusal_refuses_only_antigravity` (`flows/tests.rs`) and `antigravity_is_refused_on_a_live_lane`
  (`sessions/live_flow_tests.rs`).
