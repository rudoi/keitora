# Stage 2 — hook rows in the world

- `gpui/backend/src/world.rs`:
  - `WorldSession { key, worktree, state }`;
  - `World.sessions`, standard: `proj/proj` idle, `proj/alpha` busy, `shared-tools/bravo`
    waiting;
  - `scenario()` puts rows in each project, stamped with the resolved name, not stale.
- `gpui/backend-real/src/sandbox.rs`: `build` writes each project's rows to
  `home/<key>/tasks.db` with `LocalStore::open` + `session_upsert`.
- Tests:
  - a world round-trips its rows through the scenario;
  - a built sandbox's DB lists the rows.
