# 0115 — implementation entry point

Read `proposal.md`. Refine cycles 1 and 2 supersede everything above them. Each stage is one
green commit. Every move keeps Tauri behaviour identical through re-exports, and every test
runs guarded (`EnvOverride` or explicit paths).

1. Done (`05f2e494`): `keitora_core::{session, procs}`.
2. `keitora_core::headroom` (the Windows memory probe). src-tauri keeps `FakeHeadroom`.
3. Server identity and death types: `ServerInstance`, `Generation`, `ServerStartHow`,
   `DeathEvent`, `DeathSource`, `ReconcileOutcome`.
4. `keitora_core::recovery::{machine, payload}`. src-tauri's `recovery/mod.rs` re-exports them.
5. `keitora_core::activity`: `workflow`, `branch`, `progress` and the engine.
   - No `Default`s; `ubt_log_path` stays in Tauri.
   - Fix the backdated `Instant` in `branch.rs`.
   - A worktree-cache closure, `ReadStores` pruning, and `UnavailableProbe` with `seq: 1`.
6. `keitora_core::perf`: `attribute`, `history`, `roots`, `sampler` and the types,
   `PaneProcessInfo`, a `not_found` error, and `start_sampler`.
7. World, sandbox and mock:
   - workflow stages;
   - `WORKFLOW_STATE.json` written with the branch;
   - `<root>/ubt/`;
   - the scenario's activity rows;
   - `World::without_server()`.
8. RealBackend and the contract:
   - `worktree_activity`;
   - perf with a `Weak` sink, the lease released on drop, roots seeded, NaN sanitised;
   - `daemon_recovery` healthy and `recovery_resume_now` a no-op;
   - restart and stop-all refusals, tested on sandbox and non-sandbox homes;
   - the clippy bans;
   - the contract cases;
   - P8 measured.
