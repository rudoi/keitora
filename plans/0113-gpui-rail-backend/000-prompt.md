# 0113 — implementation entry point

Read `proposal.md`. Refine cycle 2's binding revisions supersede everything above them.
Four stages, each one commit that builds and passes on its own. Every test runs guarded,
with `EnvOverride` or with paths passed explicitly; nothing resolves a live path.

1. `010-core-sessions.md`: `keitora_core::projects::sessions` (`reconciled_sessions_in` over
   `Option<&views>`, `HookRows`); src-tauri wraps it.
2. `020-sandbox-hook-rows.md`: `World.sessions`, sandbox seeding, the mock scenario rows.
3. `030-real-reads.md`: RealBackend `sessions_list`, overview/worktrees via `HookRows`,
   `daemon_status` NeverStarted, `daemon_stats` default, the contract cases for reads,
   the clippy ban.
4. `040-sessions-poller.md`: the revision poller (`poll_once`, `Weak<State>`, `Drop`),
   the contract case for `SessionsChanged`, and the P8 cost recorded.
