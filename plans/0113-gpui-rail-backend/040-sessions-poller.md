# Stage 4 — SessionsChanged poller

- `RealBackend` starts a poller thread:
  - holds `Weak<State>`;
  - waits on a stop channel with `recv_timeout(2.5 s)`;
  - caches the DB set, keyed by the registry file's mtime;
  - takes a revision per project with `open_read_only` (missing → "");
  - the first tick is the baseline only; a changed tick sends one `Event::SessionsChanged`.
- `Drop` sends stop and does not join.
- `poll_once()` is public for tests. A tick panic is caught and counted
  (`poll_panics()`).
- Contract: `Subject` gains `set_hook` and `tick`, and
  `a_hook_change_tells_sessions_changed` runs on both adapters.
- Record the idle cost (P8) in the proposal: ticks per minute × projects × one read-only
  open and query.
