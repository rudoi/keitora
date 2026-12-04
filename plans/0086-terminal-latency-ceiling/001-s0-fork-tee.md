# 001 — S0: the throwaway tee in the fork

**Sequential.** First stage; strictly before 002. Rules: `000-prompt.md` (safety, build, commit).

## Goal

An env-gated byte tap in the fork, on branch `keitora-s0`, that a probe client can connect to: PTY bytes
with Stream offsets out, input in, a Snapshot-cost reply, and an optional reference grid log. It is
**throwaway** (`01-prototype.md`, "What S0 is"): it is never merged into `keitora`.

## Prerequisites

- The Keitora branch is checked out; the fork repo `D:/repos/keitora-herdr` is on `keitora` at the
  commit the docs were checked against (`1a9da28`) with a clean tree.
- Create the worktree and branch: `git -C D:/repos/keitora-herdr worktree add D:/repos/keitora-herdr-s0
  -b keitora-s0 keitora`. All edits below happen in `D:/repos/keitora-herdr-s0`.
- Build prerequisites (tasklist check, Zig env, `conpty\` copy) from `000-prompt.md`, Build rules.

## Implementation

Follow `01-prototype.md`, section "Fork side: the stream tap", and "Corrections to earlier drafts"
(read both first):
1. `src/perf_flags.rs`: add `stream: bool` read from `KEITORA_PERF_STREAM` (the name matters: the
   isolation guard only passes `KEITORA_PERF_*`), documented in the file header. Unset means no code path
   changes.
2. New `src/stream_tap.rs` (declare it in `main.rs`/the crate root where the other modules are):
   - the framing codec (`u32 LE length`, `u8 tag`, body; tags 1-4 and 10-11 exactly as the table);
   - the loopback TCP listener on `127.0.0.1:0` with `TCP_NODELAY`, port written to the file named by
     `KEITORA_PERF_STREAM_PORT_FILE`;
   - per-connection writer thread draining one unbounded `std::sync::mpsc` channel;
   - the subscriber registry, `pane_raw`-keyed input handles (`register`/deregister).
3. Hook 1 (offset and push): `stream_offset: u64` on `GhosttyPaneCore`; in
   `GhosttyPaneTerminal::process_pty_bytes` (the real one, not the `PaneTerminal` wrapper), push under the
   held `core` guard after the VT write.
4. Hook 2 (input registration): in `spawn_command_builder` (Windows path), register a clone of the
   `PtyIoActorHandle` before wrapping it; a selected connection's `Input` calls `try_write_user_input`.
5. Hook 3 (trace): `stream_read`, `stream_pushed`, `stream_written` through `perf_flags::trace`.
6. Hook 4 (Snapshot cost): `SnapshotReq` builds the throwaway text-with-style Snapshot under the lock and
   replies `SnapshotDone` with `build_ns` (lock wait and socket serialization excluded).
7. Hook 5 (reference grid log): `KEITORA_PERF_STREAM_GRID=<path>` appends one JSON line per VT write with
   the visible grid, using `core.render_state.update(&core.terminal)` as `osc.rs:911` does.
8. Tests (`#[cfg(test)]` in `src/stream_tap.rs`): framing round-trip for every tag; a truncated frame and
   an oversize length are rejected; the offset advances by exactly the bytes pushed and `end_offset` of
   consecutive records chain; with the flag off `register`/`push` are no-ops; the grid-line serializer
   produces the documented JSON shape. A `perf_flags` test that `stream` is false when the variable is
   unset.

## Validation

All commands in `D:/repos/keitora-herdr-s0`, after the tasklist check:
```powershell
$env:ZIG = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\zig\zig-x86_64-windows-0.16.0\zig.exe"
cargo test --locked -j 4 --lib stream_tap --target-dir "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-s0"
cargo test --locked -j 4 --lib perf_flags --target-dir "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-s0"
cargo build --release --locked -j 4 --target-dir "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-s0"
```
Expected: the tests pass, the release build succeeds with no new warnings. Copy `conpty\` next to
`...\target-s0\release\herdr.exe`. Also build `keitora` (option B) once, into `...\target-keitora`, from
`D:/repos/keitora-herdr`, and copy `conpty\` next to it; keep both exe paths in the findings.
**Do not run either exe.** The first run of the tap is in 002, through `probe isolated-dry`.
`git -C D:/repos/keitora-herdr-s0 status` is clean after the commit; `git -C D:/repos/keitora-herdr status`
is unchanged (still clean on `keitora`).

## Commit

In `D:/repos/keitora-herdr-s0`, branch `keitora-s0`, one commit:

```
perf(stream): add an env-gated byte tap with input, snapshot cost and grid log

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
