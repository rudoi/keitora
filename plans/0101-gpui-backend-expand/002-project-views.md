# 002 — project and worktree views

**Goal.** The read side of the module lives in core: `projects::{summary, worktrees, overview, open}`
plus the `SessionSource` seam; `host.rs`'s read commands are glue.

**Implementation.** Per proposal "Scope" and refine decisions 2, 3, 7, 8. `HostSessions` in `host.rs`
implements `SessionSource`; `worktrees` takes `State<SharedEngine>`. Moved tests: summary (3), overview
(no-db, unreadable-db, order), worktrees (terminated flag, no active project), open (3). New: wire-key
tests, `sessions()` not called without a readable DB, `sessions()` default is empty.

**Validation.** `cargo test -p keitora-core`; `cargo test -p keitora --lib host::`.

**Commit.** `refactor(core): move the project and worktree views into the backend core`

**As built.** The worktree-list writes (`discover_worktrees`, `set_worktrees` + `removed_worktrees`,
`create_worktree`) landed here too, since they live in `projects::worktrees`; 003 keeps the registry writes.
