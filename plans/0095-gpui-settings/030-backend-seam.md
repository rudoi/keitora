# 030 — backend seam: the settings calls

**Goal.** The settings calls this task owns, on `Backend`, with a mock world and contract cases. The
deps and agent-update calls are the deps/agent-updates slice's (proposal "Coordination"); not added
here.

**Implementation.**
- `backend.rs`, a "Settings" block: `get_settings`, `save_project_settings`, `save_user_settings`,
  `set_skip_permissions`, `commit_settings_to_project`, `reveal_daemon_log()`, `daemon_shutdown()`.
- `mock.rs`: a settings world per scenario (placeholder names; `has_committed_file` true for the
  default project), saves applied and recorded (`Action`/`ActionKind` for each), `ProjectChanged`
  after saves, `DiffBaseChanged` when the project base changes; `daemon_shutdown` records and sets
  the daemon disconnected.
- `real.rs`: settings calls `not_yet(..)`; `daemon_shutdown` and `reveal_daemon_log` refuse
  (`Unavailable`) with a test that proves `daemon_shutdown` refuses without an isolated server.
- `contract.rs`: one case per new read through `ok_or_unavailable`.

**Validation.** `cargo test -j 4 -p keitora-ui-backend -p keitora-ui-backend-real` (env-isolated);
`cargo check -j 4 -p keitora-gpui`; clippy on both crates.

**Commit.** `feat(gpui-backend): the settings calls with a mock settings world`
