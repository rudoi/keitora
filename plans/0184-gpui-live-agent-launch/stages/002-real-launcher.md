# 002: the production live launcher

## Goal
With `live_agents` on, live Restart, Fresh, boot resume and recovery launch the user's real CLI with Tauri's flags.

## Implementation (proposal: "Launcher", "Backend launch")
- **Trait:** `LiveAgentLauncher::exe_for(cli, lane, configured: Option<&str>)`. `agent_for` (`be/sessions/mod.rs`, ~:937)
  passes the project's saved provider path (`resolve_provider_path` over `s.config_by_key`). Update `FakeLauncher` and
  `Unlaunchable`.
- **`RealCliLauncher { discover: Arc<dyn Fn(CliKind) -> Option<PathBuf> + Send + Sync>, forbidden roots }`:**
  - the path is the configured one if it is absolute and non-empty, else `discover(cli)`;
  - backend vetting as in the proposal; refusals name the CLI and the reason (`BackendError::Unavailable`);
  - `CliKind::Antigravity` is refused (a known parity gap; the orchestrator tracks it as a follow-up);
  - `can_launch()` is true.
  - Production builds `discover` over `state.discover()` (`be/settings.rs:94-104`). `discover_cli_cached` stays disallowed
    elsewhere by clippy.
- **Wiring:** `RealBackend::with_sessions` (`be/real.rs:~1347`) uses `RealCliLauncher` when
  `home.sessions.agents_on_live_lanes()`, else `Unlaunchable`.
- **Live `claude_projects`** (`be/real.rs:~256`): `claude_projects_dir_from(CLAUDE_CONFIG_DIR, live user home)` when
  `live_agents` is on, else `None`.
- **`AgentArgs::launch(cli, &decision, opts)`** in `be/sessions/host.rs` over `keitora_core::resume::agent_args`. Live lanes use
  it, with autonomy from `resolve_autonomy` (`crates/keitora-tasks/src/config.rs:~2681`) for the lane's project. Sandbox lanes
  keep `from_decision`. The exe passed to `host.create(.., agent)` is the launcher's.
- **Hook-writer gap check (decided with the orchestrator):** GPUI does not pass Claude `--settings <file>` per launch.
  1. Compare what Tauri's `launch_prep` (`src-tauri/src/hooks.rs:~208-222`) puts in that settings file with what GPUI's hook
     writer (`be/hooks.rs`) installs for a live lane.
  2. Record the comparison in `../proposal.md` under a new "Hook coverage" heading (covered / gap per item).
  3. Close a small gap here; report a large one rather than build it.

## Validation
Backend tests (`live_backend` in `be/sessions/tests.rs`, `FakeHost`):
- the live Restart run line equals `agent_args` output, autonomy on and off;
- live Fresh clears and runs fresh;
- live Claude `--resume <id>` from an observed transcript in live `claude_projects`;
- the switch off → `Unlaunchable` refusal;
- recovery queues live lanes when on.

Launcher unit tests with temp files and an injected `discover`:
- configured wins;
- bare/relative configured → discovery;
- wrong stem, extension or folder, and a missing file, refused;
- `.cmd` ok;
- Antigravity refused.

## Commit
`feat(gpui): launch the real agent CLI on live lanes`
