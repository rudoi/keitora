# 002 — S0: `stream-probe`, recorder and parity diff

**Sequential.** After 001 (its build exists); before 003. Rules: `000-prompt.md`.

## Goal

The probe client in the spike workspace: the tap's client side, the `record` mode that captures a stream
plus the server's reference grid, and the offline `parity` mode that replays a stream into alacritty and
ghostty-vt and diffs both against the reference grid under the comparison rules. The three workload
scripts exist. First real contact with the tap happens here, on an isolated server.

## Prerequisites

- 001 committed on `keitora-s0`; both fork exes built (`keitora-s0` for C, `keitora` for B).
- The harness check from `000-prompt.md` (Safety, harness decision): `git diff --no-index` of the two
  `rules.rs` files is empty. If not, stop and port the difference first.
- Zig and the fork source available for the `ghostty` feature (junction below).

## Implementation

Follow `01-prototype.md`, sections "Probe client: `stream-probe`", "VT-engine verdict" (recordings,
replay and compare, comparison rules) and the `record`/`parity` subcommands of "Modes":
1. `spikes/gpui-term/core/Cargo.toml`: `[[bin]] name = "stream-probe"`, the optional `ghostty-vt` path
   dependency `../vendor/ghostty-vt` and the `ghostty` feature (off by default). To use it, create the
   directory junction `spikes/gpui-term/vendor/ghostty-vt` to `D:/repos/keitora-herdr-s0/crates/ghostty-vt`
   (`vendor/` is gitignored; commit no machine path). Everything that touches `ghostty_vt` is behind
   `#[cfg(feature = "ghostty")]`.
2. `core/src/bin/stream-probe.rs` with the subcommand dispatcher, and library modules under `core/src/`
   (for example `stream_tap.rs` for the framing codec and client, `parity.rs` for the comparison) so the
   logic is testable without a server.
3. `TermModel::raw_cells()` in `core/src/model.rs` (unresolved `fg`/`bg`/flags straight from `term.grid()`);
   the normalization to `default` / `idx:N` / `rgb:RRGGBB` and the attrs bitset (blink and overline
   excluded).
4. `record --workload <name> --out <dir> --herdr-bin EXE --herdr-home DIR`: create the typed Scratch pane
   (`Scratch::create`), discover `pane_raw` by echo (`Hello` mode 0, `CMD_SWITCH`, `echo KS<hex>`),
   `Select`, run the workload, write `<name>.kstream` (the `Bytes` frames in order, as the framing table)
   and let the server write `<name>.grid.jsonl`. Record the Windows build number (`RtlGetVersion`) in the
   results file.
5. `parity --stream <file> --grid <file>`: quiescent points (record followed by at least 100 ms of
   recorded silence), the synchronized-output rule (`stop_sync` if the gap is at least 150 ms, else
   `mid_sync`; **confirm the method name and timeout against the `alacritty_terminal` 0.26 source first**),
   the divergence report (workload, `end_offset`, row/col, the three values, last 64 bytes escaped), and
   the ghostty-vs-reference self-check (a difference there means a faulty recording).
6. Workload scripts in `spikes/gpui-term/workloads/`: `shell-typing`, `tui-repaint`, `agent-burst`
   (>= 50 `?2026` sync blocks), generic content only, run via
   `powershell -NoProfile -EncodedCommand ...`.
7. Tests (`#[cfg(test)]`): framing codec round-trip and error cases; normalization table for named,
   indexed and rgb colors in both engines' representations; quiescent-point detection on a synthetic
   record list; `mid_sync` exclusion; the divergence report on a crafted stream whose alacritty grid is
   made to differ (a case alacritty is known to handle differently, or a hand-edited reference line);
   workload scripts have no `_` in emitted lines where the burst-file rule applies and stay under cmd's
   8191-character line limit; `record` against a fake tap server on loopback (no herdr).

## Validation

From `spikes/gpui-term` (its own workspace), after the tasklist check:
```powershell
cargo test -p gpui-term-core -j 4
cargo test -p gpui-term-core -j 4 --features ghostty      # with the junction in place and ZIG set
cargo clippy -p gpui-term-core -j 4 --all-targets
```
Expected: all pass, no warnings. Then one real, short recording through the guards (no latency numbers
are taken in this run):
```powershell
$h = "$env:TEMP\keitora-gpui-perf\kgp-<run>"   # a fresh run id as isolated::new_run_id makes it
cargo run -p gpui-term-core -j 4 --bin probe -- isolated-run --herdr-bin <...\target-s0\release\herdr.exe> `
  --herdr-home $h --server-env KEITORA_PERF_STREAM=1 --server-env KEITORA_PERF_STREAM_PORT_FILE=$h\port.txt `
  --server-env KEITORA_PERF_STREAM_GRID=$h\grid-shell-typing.jsonl -- <stream-probe exe> record --workload shell-typing ...
```
Expected: the run reports empty `live_identity_changes`, `live_leaks` and `shared_state_changes`; a
`.kstream` and `.grid.jsonl` appear under `results/raw/streams/`; `parity` on them with the `ghostty`
feature shows **ghostty-vt matching the reference at every quiescent point** (if not, the recording or
grid log is faulty: fix before continuing). `git status` shows no raw files (they are gitignored).
Verify `tasklist` afterwards: no stray `herdr`/probe process from this run.

## Commit

Keitora branch, one commit (the workload scripts and probe code together):

```
feat(spike): add stream-probe with a stream recorder and a two-engine parity diff

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
