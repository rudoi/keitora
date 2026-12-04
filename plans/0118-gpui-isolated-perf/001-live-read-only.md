# 001: read-only live clients

**Goal.** Every client of the live herdr server can only run `status server --json` and
`pane list` (D9).

**Prerequisites.** None.

**Implementation.**
- `gpui/terminal/src/herdr.rs`: add `LiveReadOnly(pub Arc<dyn Runner>)` with `over(env)`, as
  specified in proposal "Exact specifics".
- Switch the callers:
  - `gpui/app/src/focus/drive.rs` `lister()`;
  - `gpui/terminal/src/isolated/session.rs` `PatchedSession::start` (the live client);
  - `gpui/terminal/src/isolated/guards.rs` `Guards::for_process` (the `live_runner`).

**Validation.**
- Tests first, in `herdr.rs`'s test module, with the existing fake runner:
  - the allowed shapes delegate;
  - `workspace create`, `pane close` and `--help` are refused with nothing recorded.
- Run `cargo test -p keitora-terminal -j 4` and `cargo clippy -p keitora-terminal -p keitora-gpui
  --features keitora-gpui/perf --all-targets -j 4 -- -D warnings`.

**Commit.** `feat(terminal): limit live herdr clients to status and pane list`
