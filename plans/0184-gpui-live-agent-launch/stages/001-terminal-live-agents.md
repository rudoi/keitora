# 001: the terminal accepts agent runs on a live home with the live-agents signoff

## Goal
`SandboxServer::run_agent` on a live home runs a vetted real CLI when the home holds `LiveAgentsSignoff`. Without the token it
refuses, as today.

## Implementation (proposal: "Terminal")
- **Token threading:** `HomeScope::LiveShell` (`term/sandbox_server.rs:211-222`) gets `agents: Option<LiveAgentsSignoff>`
  (`gpui/model/src/signoff.rs:122-142`). Thread it through `LiveShellLaunch` (`be/launch.rs:105-117`) → `LiveShellSpec` →
  `real_live_host` (`app/focus/sandbox.rs:496-535`). Only the backend's `live_agents` permission mints it.
- **`check_live_agent_path(cli, path)`:**
  - the general checks `check_agent_path` already makes (UTF-8, drive-absolute, metacharacters, control characters, `.`/`..`);
  - the file exists; the extension is `.exe` or `.cmd`; the stem equals the CLI's binary;
  - not under the sandbox root, the data/`live-herdr` folders or the app's install folder.
  - `agent_stem` strips `.cmd` as well as `.exe`.
- **Live grammar for `tail_ok`:** exactly the words `keitora_core::resume::agent_args(cli, decision, opts{autonomy, hook_trust: true})`
  can produce, in its order. Read `crates/keitora-core/src/resume.rs` for the real order; the code wins over the proposal's
  sketch. Resume ids still go through `resume_id`. The sandbox grammar is unchanged.
- **PATH:**
  - `SessionHost::create` (and the terminal's create) gains `agent: Option<&Path>`.
  - On a live home with the token, the pane env gets `PATH=<vetted exe dir>;<this process's PATH>`, duplicates dropped
    case-insensitively on Windows (port `pane_path_with`, `src-tauri/src/backend/herdr/env.rs:787-888`).
  - Caller text never supplies PATH.
  - Update every host implementation: `SandboxHost` (`app/focus/sandbox.rs`), `FakeHost` (`be/sessions/fake.rs`),
    `be/live_dispatch_gated.rs`, `gpui/backend-real/tests/common/mod.rs`. Sandbox callers pass `None`.
- **Recheck:** `run_agent` on live calls `recheck_exclusive` (or the gate's equivalent) before typing.

## Validation
Terminal tests (`FakeLive`, `live_server_gated` in `term/sandbox_server/tests.rs`):
- a live run is refused without the token and accepted with it;
- the grammar accepts each `agent_args` output (Claude/Codex × Fresh/Continue/Resume × autonomy on/off) and rejects extra,
  reordered and unknown words;
- path vetting cases;
- PATH content and dedup;
- a recheck refusal stops the run.

The terminal, backend-real and app crates build and pass.

## Commit
`feat(gpui-terminal): run a vetted real agent CLI on a live home that holds the live-agents signoff`
