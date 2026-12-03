# 003: launch errors the spawn-failed overlay understands

## Goal
A launch that never starts returns Tauri's strings, so `gpui/model/src/launch_failure.rs` shows the CLI-named "did not start"
and the update-prompt variants.

## Implementation (proposal: "Launch errors", `.cmd` shims)
- When the launch gives up (never seen, or gone after the whole fallback chain), read the pane's screen before closing it:
  - Codex's update screen (`keitora_core::agent_updates::model::is_codex_update_screen`) → `BackendError::Failed("AgentUpdatePrompt: codex")`;
  - otherwise `BackendError::Unavailable("<cli> did not start: <reason> (tried: a -> b -> fresh)")`, sanitized like Tauri's
    `src-tauri/src/backend/herdr/strict.rs:~380`.
  - It is the same for sandbox and live (one code path).
  - Replace the `NEVER_RAN` wording (`be/sessions/mod.rs` ~:113) and update `resume_one`'s timed-out classification.
- `.cmd` shims (`be/sessions/pane_io.rs:165-222`): for a `.cmd` exe, "seen" = a process other than the pane's shell. The
  weaker meaning is commented. `.exe` keeps the image match.

## Validation
- `FakeHost` tests: exits early through the whole chain → "did not start" with the tried list; the Codex update screen →
  `AgentUpdatePrompt: codex`; a `.cmd` launch is seen via a non-shell pid and not via the shell alone.
- A contract test feeds these errors' `message()` to `launch_failure::spawn_failed_copy` / `update_prompt_cli_of` and asserts
  the CLI-named and update variants.
- Existing launch-failure tests stay green.

## Commit
`feat(gpui): report an agent that did not start the way the overlay expects`
