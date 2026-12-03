# Stage 1 — workspace scaffold + herdr core

**Goal:** a GPUI-free `core` crate that can safely create, drive and clean up Scratch panes on Keitora's
running herdr server, plus a `probe` CLI that verifies the unknown herdr behaviours live.

## Implementation
- **Root workspace:** add `exclude = ["spikes"]` to the root `Cargo.toml` `[workspace]`. That's the only
  root change.
- **Spike workspace:** `spikes/gpui-term/Cargo.toml` has its own `[workspace]` with `resolver = "2"`
  and members `core` (package `gpui-term-core`), `app` (stub) and `memsample` (stub), with lints
  matching the root's strictness.
  - Add `spikes/gpui-term/.gitignore` for `target/` and `results/raw/`.
  - Add a short `README.md`.
  - Commit `Cargo.lock`.
- **`core::herdr`:**
  - binary discovery and environment construction per `reference.md`
  - a `Runner` trait with a real implementation (`std::process::Command`, `CREATE_NO_WINDOW`,
    deadlines, JSON and error-body parsing) and a fake for tests
  - `server_up()`
- **`core::scratch`:**
  - the ledger, `<tmp>\keitora-gpui-spike\ledger.jsonl`, appended **before** each create and updated
    with the ids after
  - `create(n)` → `ScratchPane{workspace_id, pane_id, terminal_id, cwd}`
  - `close` (`pane_not_found` counts as success)
  - a `ScratchGuard` that closes on drop
  - `sweep()`, which needs both the ledger id and a normalised cwd to match
- **`core::control`:**
  - Spawn `terminal session control <tid> --takeover --cols C --rows R` with stdin, stdout and stderr
    piped. stderr is drained on a thread.
  - Assign the child to a process-wide Job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
    (`windows-sys`).
  - A reader thread parses NDJSON into `ControlEvent::{Frame{bytes, full, seq, width, height,
    read_at}, Closed{reason}, Eof}` and sends it over a channel.
  - A writer with `input_text`, `input_bytes`, `resize` (clamped to ≥1), `scroll` and `paste`.
  - `seq`-gap detection.
  - A same-size resize right after takeover.
  - Detach by closing stdin.
  - After takeover, the caller types `cmd /d /q\r` (D13).
- **`core::paste`:** a port of `src-tauri/src/backend/herdr/paste.rs`, with its test cases.
- **`probe` binary** (`core/src/bin/probe.rs`), run as `probe [--sweep]`:
  1. Check the server is up, else exit.
  2. Record the size of `<herdr home>\state` (read-only).
  3. Create 1 Scratch pane and take control at 80×24.
  4. Log whether the first Frame is `full`.
  5. Switch to cmd, run the gate `echo RDY_^1`, and confirm the marker shows up as output.
  6. Run `herdr workspace --help` and save whether a workspace close or delete exists.
  7. Detach and log whether `terminal.closed` or EOF arrives.
  8. Close the pane (and the workspace, if needed), sweep, and record the state size again.
  9. Print a scrubbed JSON summary.

## Validation
- `cargo test -p gpui-term-core -j 4` passes. It covers env construction, the binary version sort, CLI
  JSON and error-body parsing, ledger and sweep matching, NDJSON parsing (blank or garbage lines, a
  frame without bytes, `seq` gaps), writer line formats, paste, and the guard with a fake runner.
- Run `probe` **once** live, after the build-load check. Then confirm `pane list` shows no pane under
  the spike's temp root. Add a "Verified live" section to `reference.md`.
- At the root, `cargo metadata --no-deps` must not list spike crates.

**Commit:** `feat(spike): add herdr scratch-pane core and live probe for a GPUI experiment`
