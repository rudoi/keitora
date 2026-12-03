# 002: agent update on live lanes

## Goal
With the LiveAgents proof, the update screen's Update button runs the CLI's real update in a live update pane and restarts the
lane, as in Tauri, with every typed program absolute and vetted.

## Implementation (proposal: scope item 7)
- **Gate.** `flows/agent_update.rs` `require_sandbox`, `guard.update_program` / `guard.update_line`, and `agent_update_stop`
  (`real.rs`) admit a live home with the proof.
- **Terminal** (`term/sandbox_server.rs`): the live server admits an update pane. It is a create with no agent and cwd = the
  user's home (threaded through `LiveShellSpec` from where the live home is built), with the env checked as today, the live
  gate applied to that cwd, and `NoDefaultCurrentDirectoryInExePath=1` in its env. Lane panes are unchanged.
- **Shell:** live update panes render for `cmd` (`SANDBOX_SHELLS`).
- **Live update-line vet**, exactly `render_cmd_line`'s shape. The args must equal one of the static `CliInfo` arg strings
  (`core/agent_updates/model.rs`). The program is absolute and vetted:
  - for npm installs, the `npm.cmd`/`npm.exe` beside the vetted CLI install, else `npm` resolved on PATH skipping the cwd,
    outside `live_agent_forbidden`;
  - for `claude update`, the vetted claude exe from `exe_for`.
  - Bare names are refused. Put program resolution in core (`agent_updates`) if it is pure, with tests.
- **Target install:** the lane's vetted exe (`exe_for`), not `GpuiProber::exe`'s pick.
- **Preview only:** refuse a live update while the user's Keitora app is running (find the existing `no_app_running` /
  status.db app-holding check that live drive or dispatch uses, and reuse it). Under Main there is no other app.

## Validation
- The line vet accepts each static `CliInfo` line with an absolute vetted program, and refuses bare programs, forbidden-folder
  programs and altered or extra args.
- Backend: a live update run creates the home-cwd update pane, types the vetted line, the sentinel completes it, and the
  restart relaunches via #184. The Preview refusal while the app runs. Off case unchanged.
- Terminal (`FakeLive`, `live_server_gated`): update-pane create rules (home cwd only, no agent, gate, env).
- Real check (`crates/keitora-sandbox-fake/tests/real_server.rs`, gated on `KEITORA_TEST_HERDR_BIN`): with a neutral fake named
  `npm.cmd` in a temp dir (it only echoes and sets an errorlevel; it is not a CLI-named fake run with /D /C), the typed update
  line runs in a real pane and the sentinel with the errorlevel comes back. The herdr bin is
  `D:/repos/keitora-worktrees/stella/target/keitora-herdr/ff4c42535533/sidecar/herdr/keitora-herdr.exe`, or the current pin's
  if `scripts/herdr-fork.json` moved. Check no herdr process of yours is left.
- Touched crates' tests, clippy and fmt.

## Commit
`feat(gpui): update an agent CLI from a live lane`
