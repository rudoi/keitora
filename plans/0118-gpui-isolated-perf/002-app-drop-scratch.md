# 002: the app drops `--terminals scratch`

**Goal.** The app has no live-server pane source. `--terminals scratch` is refused with a message
naming `isolated-patched`, and the smoke's only real-terminal run is isolated (D1, D2).

**Prerequisites.** 001.

**Implementation.** Follow the proposal's "Exact specifics" delete, keep and repoint lists:
- `gpui/app/src/cli.rs`: the enum, the parse arm and its error, `opener_context`, the rail message,
  the docs and the tests;
- `gpui/app/src/main.rs`: the `terminals()` arm, the import and the module doc;
- `gpui/app/src/focus/drive.rs`: the arms, the ledger branch and its helpers and tests, the docs;
- `gpui/app/src/focus/mod.rs`: `Terminals::Live` becomes `#[cfg(test)]`;
- `gpui/terminal/src/opener.rs`: `OpenerTerminals::Scratch`;
- `gpui/terminal/src/source/scratch.rs` and its tests: `live`, `server_ports` and their test, the
  imports.

**Validation.**
- Test first: a new `cli.rs` test asserts the removal message verbatim.
- Run `cargo test -p keitora-gpui -p keitora-terminal -j 4`, then `cargo clippy` with and without
  `--features keitora-gpui/perf` (`--all-targets -- -D warnings`).
- `git grep -n "TerminalsChoice::Scratch\|OpenerTerminals::Scratch\|ScratchSource::live\|server_ports"`
  is empty.

**Commit.** `refactor(gpui): drop the live-server scratch terminals`
