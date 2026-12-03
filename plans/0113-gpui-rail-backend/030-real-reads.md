# Stage 3 — real backend reads

- `real.rs`:
  - `HookRows` replaces `NoSessions` in the overview and worktrees.
  - `sessions_list`: the active config from `State::load()`; `LocalStore::open_read_only`
    (missing DB → empty); `reconciled_sessions_in(.., None, ..)`; map the rows.
  - `daemon_status` = `DaemonInfo::never_started()`; `daemon_stats` = default.
- Contract:
  - `sessions_follow_the_world`;
  - `stale_iff_no_server`;
  - `daemon_status_is_well_formed`;
  - `every_read_resolves` stays.
- Real-only tests:
  - an unconfigured row is dropped;
  - `Some(empty)` views read offline (core-level);
  - the skeleton test is updated.
- `clippy.toml`: ban `keitora_core::projects::stores::registry`.
