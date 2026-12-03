# 0114 — implementation entry point

Read `proposal.md`. Refine cycles 1 and 2 supersede everything above them. Each stage is one
green commit, and every test runs guarded.

1. **keitora-tasks** (src-tauri calls the new pieces, behaviour identical):
   - `SqliteBackend::open_read_only`;
   - a shared task-revision SQL;
   - in `dispatch`: `queued_reason`, `TASK_DETAIL_LOG_LIMIT`, `ListFilter::board`, the
     unknown-worktree rule.
2. **World, mock and sandbox:**
   - `World::with_tasks()`;
   - the scenario's tasks, deps, logs and reservations;
   - the mock-parity fixes;
   - sandbox seeding through explicit paths.
3. **RealBackend:**
   - `task_store` with the write gate re-checked at the open;
   - every task call;
   - the poller's two halves;
   - the opener bans;
   - strict row mapping.
4. **Contract:** every task case on both adapters; real-only safety tests.
