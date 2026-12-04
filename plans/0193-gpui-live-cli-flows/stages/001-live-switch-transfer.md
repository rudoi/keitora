# 001: switch agent and transfer on live lanes

## Goal
With the LiveAgents proof, a live lane's switch agent and Claude ↔ Codex transfer run as in Tauri and relaunch through #184's
launcher. Without the proof, every flow refuses as today.

## Implementation (proposal: scope items 1–6 and 8)
- **Gate.** Replace the sandbox-only checks with "sandbox, or a live home holding the LiveAgents proof". Find how #184 reaches
  the proof (`agents_on_live_lanes`, `LiveAgentsSignoff`). The sites:
  - `be/real.rs` `transfer()` / `require_sandbox`;
  - `flows/transfer.rs` `take` / `run` / inject;
  - the cancel and settle calls in `real.rs`;
  - `guard.transfer_home()`.
- **Vet.** On live, the Codex exe for the flow's child runs comes from the sessions' `RealCliLauncher::exe_for(Codex, lane,
  saved)`. The flow guard takes the vetted exe instead of `vet_exe`'s `<sb>\bin` rule. `target_available` asks the same
  launcher.
- **Live transfer home.**
  - The real registry, through the narrow write below.
  - `live_claude_projects`.
  - `Tools::codex_home()`.
  - Scratch at `<data_dir>\transfer`.
  - `flow_configs` uses `configs_by_key`.
  - `contained_by` pins the reported Codex home.
  - Keep the flow-source scans in `flows/tests.rs` passing: no `temp_dir(`, `dirs::`, `env::var` or `user_config_path` in flow
    files. Put live path discovery outside `flows/`, for example in `real.rs` or `launch.rs`.
- **Narrow registry write.**
  - A live switch or transfer persists only that project's `cli` and resume/thread ids, through the registry's locked
    `update_at` (see how `setup_registry` / `registry_round_trips_at` do a safe live write).
  - Gate it on the LiveAgents proof via a small new capability, not `RegistryWriteSignoff`. It must pass the same lossless
    round-trip check as the live settings writes (`registry_round_trips_at`) and refuse when this build would drop unknown keys.
  - The write must refuse any other field change (a test proves the rest of the file is byte-identical).
- **Handoff inject.** `takes_lines` (`sessions/pane_io.rs`) admits, under LiveAgents, only the pending transfer's own summary
  into the lane it relaunched. Everything else still needs tasks or drive.
- **Codex child env.**
  - A filtered `ChildEnv::Exact`: system variables, `PATH` with the vetted exe folder first, `USERPROFILE`, `APPDATA`,
    `LOCALAPPDATA`, and `CODEX_HOME` if set. No `HERDR_*`, `KEITORA_*` or `CLAUDE_CODE_*`.
  - A `.cmd` Codex goes through core's existing launcher path. Check `SystemLauncher` / `cli_command` in
    `core/transfer/app_server.rs` and `core/agent_updates/version.rs`, and don't start a shell from flow code.
  - If batch-argument escaping can't carry the prompt, pass it by file.
- **Antigravity.** A switch or transfer to Antigravity on live is refused up front with a clear reason.

## Validation
- Off case: `a_live_home_refuses_every_flow` still passes.
- On case (extend `live_backend` with what it needs):
  - a switch writes cli+ids only (the rest of the registry is byte-identical) and the relaunch line is the new CLI's
    `build_agent_args` fresh line;
  - Claude→Codex transfer: the scripted `CodexLauncher` import runs with the vetted exe, the filtered env, the Codex home from
    `CODEX_HOME`, and scratch under data; the relaunch is `codex … resume <thread>`;
  - Codex→Claude: the exec handoff, then the summary typed into the relaunched lane, and no other line admitted;
  - Antigravity is refused; a target failing the vet is refused.
- backend-real lib and integration tests, plus core if touched; clippy and fmt.

## Commit
`feat(gpui): switch agents and transfer conversations on live lanes`
