# 0086 / 01 — S0: Prototype (latency and VT parity)

Part of `plans/0086-terminal-latency-ceiling.md` (the proposal: goal, decisions, assumptions, safety,
risks). Related: [02 fork stream mode](02-fork-stream-mode.md), [03 stream client](03-stream-client.md),
[04 pane switch](04-pane-switch.md), [06 research](06-research.md). Terms (Byte stream, Snapshot, Stream
offset, Controller) are in `GLOSSARY.md`.

**Labels:** **[V]** = verified in code, with file:line; **[I]** = inference; **[M]** = measured. Paths
without a prefix are relative to the fork at `D:/repos/keitora-herdr` (v0.9.5 plus the perf commits);
spike paths start with `spikes/gpui-term/`. GPUI paths are relative to `gpui/` on the in-flight 0085b
branch.

## What S0 is

A throwaway, env-gated stream tap in the fork, plus a probe client in `spikes/gpui-term`. It touches the
fork and the spike only, and can start now. S0 answers three open questions and nothing else:

1. the latency of option C against option B under live-like load
2. whether `alacritty_terminal` 0.26 and `ghostty-vt` agree with the fork server's own grid on real ConPTY
   streams (the engine verdict)
3. what building a Snapshot costs under the core lock

The tap is **not** the production design ([02](02-fork-stream-mode.md)): no `ClientConnectionMode`, no
protocol change, no ordered out-of-band events, no overflow handling. S0 outputs are numbers, recorded
streams and a verdict, not code that S1 keeps.

**Option B** in this document means the fork's `keitora` branch with the three perf switches on
(`KEITORA_PERF_INPUT_RENDER=1`, `KEITORA_PERF_INTERACTIVE=1`, `KEITORA_PERF_TIMER=1`; `src/perf_flags.rs`
[V]), with the Controller path (ANSI Frames) as the client. **Option C** is the `keitora-s0` branch with
the same three switches plus `KEITORA_PERF_STREAM=1`, with the byte tap as the client.

## Corrections to earlier drafts (read before implementing)

- **The server env var is `KEITORA_PERF_STREAM`, not `KEITORA_STREAM`.** `--server-env` is checked by
  `check_server_vars` (`core/src/isolated/rules.rs:236`): only `HERDR_RENDER_PROF`, `HERDR_LOG`,
  `HERDR_WINDOWS_CONPTY` and names starting with `KEITORA_PERF_` pass (`PERF_VAR_PREFIX`,
  `core/src/herdr.rs:142`) [V]. A `KEITORA_STREAM` name is refused. Do not loosen that guard: the
  isolation rules are binding. Every S0 switch below therefore starts with `KEITORA_PERF_`.
- **`process_pty_bytes` exists twice** in `src/pane/terminal.rs`: the `PaneTerminal` wrapper (line 232)
  and the real one on `GhosttyPaneTerminal` (line 1353) [V]. The tap goes in the real one.
- **`_response_writer` is not the PTY input path.** It is a dummy `mpsc::channel(1)` whose receiver is
  dropped (`src/pane.rs:2531, 2704`) [V]. Input to the PTY goes through `PtyIoActorHandle` (Windows:
  `try_write_user_input`, `src/pty/actor.rs:87`; the handle is `Clone`) [V].
- **Two PTY reader sites exist** (`src/pane.rs:2589`, `#[cfg(unix)]` handoff path, and `:2792`, the
  command-builder path used on Windows) [V]. Both call the same `process_pty_bytes`, so the tap in
  `GhosttyPaneTerminal::process_pty_bytes` covers both. The input registration (below) goes only in the
  Windows path (`spawn_command_builder`, `src/pane.rs:2687`).
- **The wire code is `src/protocol/wire.rs`** (the proposal cites bare `wire.rs:...`) [V].
- **The pane's terminal is not known by the reader thread.** The reader has the global `PaneId`
  (`src/layout.rs:11`, `raw() -> u32`), not the `term_N` id or `wN:pM` pane id that the CLI shows;
  that mapping lives in app state (`terminal_id_for_pane`, `src/app/actions.rs:617`) [V]. The tap
  therefore identifies a pane by `PaneId::raw()` and the probe discovers the number by echo (see
  *Discovery*).

## Setup (the implementer does this once)

1. **Fork branch.** Create a separate worktree so other fork work is not disturbed:
   `git -C D:/repos/keitora-herdr worktree add D:/repos/keitora-herdr-s0 -b keitora-s0 keitora`.
   Never push it. Never commit S0 code to `keitora`.
2. **Build rules (proposal, Safety).** Check `tasklist` first: no `cl.exe`, `link.exe` or
   UnrealBuildTool, and at least 10 GB free. Then `cargo build --release --locked -j 4` in the worktree
   (the `justfile` build uses `--release --locked`, line 85 [V]). The ghostty-vt build needs Zig; if the
   fork's own build already works, the same toolchain works here. Build `keitora` (B) once into its own
   target dir and `keitora-s0` (C) into its own; keep both `herdr.exe` paths.
3. **Isolation.** Every server run goes through
   `probe isolated-run --herdr-bin <exe> --herdr-home <dir> --server-env K=V ... -- <command>`
   (`spikes/gpui-term/core/src/bin/probe.rs`), under the guards of `plans/0083-herdr-roundtrip.md`
   (Safety: isolated server protocol, binding). `<dir>` is `<temp>\keitora-gpui-perf\kgp-<run>` as
   `isolated::new_run_id` makes it (`core/src/isolated/mod.rs:64`, `PERF_DIR`). Kill only by PID, by
   Job. Never run `herdr` directly; never touch `%USERPROFILE%\.keitora` or `.herdr`.
4. `probe isolated-run` spawns `<command>` with the **probe's own environment** (no isolated env is
   injected; `probe.rs`, `Command::new(&a.command[0])`) [V]. The command must therefore receive
   `--herdr-bin` and `--herdr-home` as arguments and build its own `HerdrEnv` with
   `HerdrEnv::resolve_process(bin, home)` (`app/src/main.rs:44` does the same) [V].

## Fork side: the stream tap (new file `src/stream_tap.rs`)

Everything is behind `KEITORA_PERF_STREAM=1`. Add `stream: bool` to `PerfFlags` in `src/perf_flags.rs`,
read once like the other flags, and document it in that file's header. With it unset, no code path
changes: no thread, no socket, no field read on the hot path beyond one `bool` test.

**Transport (decision).** A loopback TCP listener on `127.0.0.1:0`, with `TCP_NODELAY` on both ends. The
server writes the chosen port, as decimal text plus `\n`, to the file named by `KEITORA_PERF_STREAM_PORT_FILE`
(pass a path under the isolated home). It is a prototype stand-in for the production named pipe
(`PipePort`); a loopback socket and a named pipe cost about the same per write, but that is **[I]**, so
S0's findings must state it, and S1 re-measures on the real transport. The listener binds loopback only
and an ephemeral port, so it cannot collide with a live server.

**Framing.** Every record in both directions: `u32 LE length` (of everything after it), `u8 tag`, then the
body. All integers little endian.

| Dir | Tag | Body | Meaning |
|---|---|---|---|
| c→s | 1 `Hello` | `u8 mode` (0 = all panes, discover; 1 = selected) | open |
| c→s | 2 `Select` | `u32 pane_raw` | from now on send only this pane |
| c→s | 3 `Input` | bytes | write to the selected pane's PTY |
| c→s | 4 `SnapshotReq` | `u16 recent_rows` | build a Snapshot, reply with timing |
| s→c | 10 `Bytes` | `u32 pane_raw`, `u64 end_offset`, `u64 server_qpc`, bytes | PTY bytes; `end_offset` is the Stream offset **after** them |
| s→c | 11 `SnapshotDone` | `u64 build_ns`, `u32 bytes`, `u16 cols`, `u16 rows` | reply to 4 |

**Hook 1, offset and push.** Add `stream_offset: u64` to `GhosttyPaneCore` (`src/pane/terminal.rs:198`).
In `GhosttyPaneTerminal::process_pty_bytes` (line 1353), after the VT write and while the `core` guard is
still held, do `core.stream_offset += bytes.len()`, then push `(pane_raw, end_offset, QueryPerformanceCounter,
bytes)` to every connected subscriber. Holding the lock is deliberate: it is the proposal's "tee push
inside the lock" invariant, and it is what S0 measures. The push is a clone of the bytes into one
`std::sync::mpsc` channel per connection (unbounded; **prototype only**, S1 bounds it). One writer
thread per connection drains the channel and writes records to the socket. No socket I/O happens inside
the lock.

**Hook 2, input registration.** In `spawn_command_builder` (`src/pane.rs:2687`), where
`PaneRuntimeIo::Actor(PtyIoActor::spawn(...)?)` is built (around line 2870), bind the handle first,
`stream_tap::register(pane_id, handle.clone())`, then wrap it. A `Select`ed connection's `Input` record
is passed to that handle's `try_write_user_input(Bytes)`. This is the production design's "input
straight to the PTY writer" (02, item 7); it skips the main loop. Deregister when the pane is dropped
(a `Weak` or a removal on drop is enough for S0; leaks in a throwaway server are acceptable).

**Hook 3, trace.** Reuse `perf_flags::trace(event, id, extra)` (`src/perf_flags.rs:76`, output via
`KEITORA_PERF_TRACE=<path>`) for three points, in QPC ticks: `stream_read` (entry of
`process_pty_bytes`), `stream_pushed` (after the push, inside the lock) and `stream_written` (writer
thread, after the socket write). They split the client-measured latency into server stages.

**Hook 4, Snapshot cost.** On `SnapshotReq`, take the pane's `core` lock, build a throwaway Snapshot of
the active screen plus the last `recent_rows` history rows as UTF-8 text rows with per-cell style
(visit rows with `Terminal::screen_text_rows_range`, `crates/ghostty-vt/src/lib.rs:1318`, and
`RenderState`/`RowIter`/`RowCellIter` for style, the same iteration the renderer uses; `core.render_state`
is at `src/pane/terminal.rs:205`), drop the lock, reply `SnapshotDone`. `build_ns` is QPC time from
lock acquired to Snapshot built (lock wait excluded, serialization to the socket excluded). The format is
throwaway; S0 measures the cell walk. This is a **lower bound** on production Snapshot cost, which also
carries modes, palette, tab stops and charsets; say so in the findings.

**Hook 5, reference grid log (record runs only).** If `KEITORA_PERF_STREAM_GRID=<path>` is set (a path
under the isolated home), then after every VT write, still under the lock, append one JSON line:
`{"off": end_offset, "qpc": ticks, "cursor": [row, col, visible], "rows": [[cell, ...], ...]}` for the
visible `rows × cols` grid, where each `cell` is `[text, fg, bg, attrs]`. This is the **reference truth**:
the fork server's own libghostty grid at that Stream offset. It is expensive and must **never** be on
during latency or CPU runs (a flag, not a default). Normalisation of `fg`, `bg`, `attrs` is defined under
*Comparison rules*. Use `core.render_state.update(&core.terminal)` as `src/pane/osc.rs:911` and
`src/pane/terminal/windows_recent_fallback.rs:168` do [V].

## Probe client: `stream-probe` (new bin in `spikes/gpui-term/core`)

The spike is its own Cargo workspace (`spikes/gpui-term/Cargo.toml`, members `core app memsample conpty`
[V]), so nothing here touches the root build.

- **Where.** `spikes/gpui-term/core/src/bin/stream-probe.rs`, plus
  `[[bin]] name = "stream-probe" path = "src/bin/stream-probe.rs"` in `core/Cargo.toml` next to `probe`
  and `perf-analyze` [V]. Warnings are denied workspace-wide (`[workspace.lints.rust] warnings = "deny"`),
  and new logic needs `#[cfg(test)]` coverage like the rest of the spike.
- **Feature `ghostty` (off by default).** In `core/Cargo.toml`:
  `[features] ghostty = ["dep:ghostty-vt"]` and
  `ghostty-vt = { path = "../vendor/ghostty-vt", optional = true }`.
  `spikes/gpui-term/vendor/` is gitignored. To use the feature, a developer creates a directory junction
  `spikes/gpui-term/vendor/ghostty-vt` pointing at the fork's `crates/ghostty-vt`
  (`mklink /J vendor\ghostty-vt <fork>\crates\ghostty-vt`), so this works in any worktree and no
  machine path is committed. Anything that uses ghostty-vt is behind
  `#[cfg(feature = "ghostty")]`, so `cargo build` without the feature compiles without the fork.
  `ghostty-vt`'s API (`Terminal::new(cols, rows, max_scrollback)`, `write`, `RenderState`) is at
  `crates/ghostty-vt/src/lib.rs:860, 973, 2884` [V]; it needs Zig at build time.
- **Modes (subcommands).**
  - `record --workload <name> --out <dir> --herdr-bin EXE --herdr-home DIR`
  - `parity --stream <file> --grid <file>` (offline, no server)
  - `latency --transport frames|stream --cadence fixed<ms>|human --keys N --load-panes K --extra-clients M --herdr-bin EXE --herdr-home DIR`
  - `snapshot --size 80x24|200x60 --recent-rows N --samples N --herdr-bin EXE --herdr-home DIR`
- **Discovery.** `record`, `latency --transport stream` and `snapshot` create their own panes with
  `Scratch::create(n)` (`core/src/scratch.rs:283`) through `HerdrClient` on the isolated runner (the CLI
  allowlist permits `workspace`, `pane`, `terminal`, `status`). To learn the typed pane's `pane_raw`:
  connect with `Hello(mode 0)`, switch the pane's shell with `CMD_SWITCH` (`core/src/workload.rs:148`),
  type `echo KS<12 random hex digits>`, find which `pane_raw`'s `Bytes` contain the token, send
  `Select`. Start load panes only **after** `Select`, so no load traffic crosses the socket.
- **Latency measurement.** `t_in` = QPC (`core/src/inject.rs`, `now()`) taken immediately before the
  `Input` record is written to the socket (C) or before `Controller::input_bytes`
  (`core/src/control.rs:348`) (B). `t_out` = QPC when the read that returned the first `Bytes` record
  (C) or `ControlEvent::Frame` (B; `Frame.bytes`, `core/src/control.rs:26`) containing the key's byte
  returns. Keys come from `workload::typing_keys` (alphabet `a-z0-9`), one every gap. Echo latency =
  `t_out - t_in`. B's number is the Frame **read** time, which is how the 0083 echo figures were taken
  (`KeyRecord::echo_frame`, `core/src/workload.rs:199`) [V], so B and C are comparable and neither
  includes UI paint. Percentiles: `workload::percentile` (`core/src/workload.rs:904`). Report n, p50,
  p95, p99, max.
- **Server CPU.** `probe isolated-run` already prints `cpu_during_command.server_pct_of_one_core` for the
  whole command (`probe.rs`) [V]. Run each config twice with the same `--load-panes`, same wall time:
  once typing (`--keys N`) and once idle-with-load (`--keys 0 --hold-secs <same as typing>`, new flag).
  Report `typing% - idle%` as the typing cost and both raw values. Use `--extra-clients` and `--keys` as
  the only differences between cells.

## Load profile

Reuse the spike's workload module (`core/src/workload.rs`) and extend it. Keep the existing pieces.

- **Keep:** `load_cmd` (cmd loop plus `ping`, line 159) and the 50 ms injector
  (`inject::schedule`, `core/src/inject.rs:31`: key `i` at `i * 50 ms` plus 0–16 ms) as `--cadence fixed50` (the option accepts any `fixed<ms>`; the gap is the base interval, with the same
  seeded 0–16 ms offset; [06](06-research.md) uses other values).
- **Add `bursty_load_cmd(seed, secs, n) -> String`** in `core/src/workload.rs`: a timer-driven generator
  that is not `ping`. It runs `powershell -NoProfile -EncodedCommand <base64 of a UTF-16LE script>` so
  the typed line has no `\`, `:` or quotes. The script, seeded: loop until `secs` elapsed on a
  `System.Diagnostics.Stopwatch`; each burst writes 1–40 lines of 60–110 printable ASCII characters,
  each line followed by CRLF, with 0–2 ms between lines (spin on the Stopwatch, no `Sleep`); then wait an
  exponentially distributed gap with mean 100 ms (spin for the last 2 ms). Lines never contain `_`
  (burst-file rule, `core/src/workload.rs:62`) so no marker can appear in output. Unit-test: the string
  ends with `\r`, has exactly one `\r`, contains only `[A-Za-z0-9+/=]` in the encoded part, and is under
  8000 characters (cmd's line limit is 8191).
- **Add `inject::human_schedule(seed, n) -> Vec<Duration>`** (`--cadence human`): strictly increasing
  offsets. Gap = lognormal with median 120 ms and sigma 0.5 (`exp(ln 120 ms + 0.5 * N(0,1))`), clamped to
  30–1500 ms; at the start of each key, with probability 0.10, begin a burst of 3–8 keys with 40–70 ms
  gaps. Seeded `XorShift` (`core/src/workload.rs:19`), no new dependency (Box-Muller from two
  `next_u64`). Unit-test strictly increasing, median within 100–145 ms over 10 000 draws, burst
  frequency within 5–15% of keys.
- **The gate profile ("6-load-pane live-like"):** 6 load panes (`MAX_LOAD_PANES`,
  `core/src/workload.rs:177`; isolated servers only) each running `bursty_load_cmd`, plus the typed pane;
  500 keys, `--cadence human`. Also run `--cadence fixed50` and 3 load panes for continuity with the 0083
  numbers. 5 runs per cell; report pooled percentiles and the per-run p50 range.

## Latency gate and matrix

**Gate.** Under the 6-load-pane profile, human cadence, option C echo (`t_in` to bytes received) must be
**p50 <= 0.9 ms and p95 <= 1.5 ms**, pooled over 5 runs. For reference, the patched renderer (0083 C3)
measured 0.9 / 1.2 ms with 3 load panes and 1.8 / 2.2 ms with 6 (`plans/0083-herdr-roundtrip/perf-report.md`,
the "Loaded isolated servers" table) [M]. **If the gate fails, S1 is no-go and the fallback is option B**
(see *Output*).

| Cell | Transport | Load panes | Cadence | Extra stream clients | Reported |
|---|---|---|---|---|---|
| B6 | frames | 6 | human | n/a | echo p50/p95/p99, server CPU |
| C6 | stream | 6 | human | 0 | echo p50/p95/p99, server CPU, stage split |
| B3, C3 | frames, stream | 3 | fixed50 | 0 | echo p50/p95 (continuity with 0083) |
| C6-n | stream | 6 | human | 0, 5, 11 (1, 6 and 12 attached clients in all) | echo p50/p95 |

Extra stream clients are `Hello(mode 1)` + `Select` connections to the same pane that read and discard.
Also report **server CPU as % of one core** while typing for B6 versus C6 (typing minus idle, as above).
Stage split for C comes from the `KEITORA_PERF_TRACE` points (`stream_read`, `stream_pushed`,
`stream_written`) computed inside `stream-probe latency`: it reads the trace file (`<event> <ticks> <id> <extra>` lines;
the first line records the QPC frequency, `src/perf_flags.rs` header [V]) and matches each `Input` to
the next `stream_read` with the typed pane's raw id. Do not extend `perf-analyze`.

## VT-engine verdict

**Options.** (a) `alacritty_terminal` 0.26, as today (`TermModel`, `core/src/model.rs`; the GPUI pane
uses the same crate, `terminal/src/model.rs` [V]); (b) herdr's `ghostty-vt`, the engine on both ends.
Reasons they may differ: reflow, grapheme width, C1 controls, kitty keyboard/graphics, sync timing [I].

**Recordings (at least 3 workloads).** Run each in the typed pane of an isolated **C-build** server
(`KEITORA_PERF_STREAM=1` and `KEITORA_PERF_STREAM_GRID=<home>\grid-<name>.jsonl`, no latency measurement
in the same run) at 80x24, via `stream-probe record`. The workloads are generic scripts; use no real
product names. Put scripts in `spikes/gpui-term/workloads/` and run each with
`powershell -NoProfile -EncodedCommand ...` like `bursty_load_cmd`:

1. **`shell-typing`:** `CMD_SWITCH`, then 40 commands typed with `--cadence human` through the `Input`
   record: `echo` lines, `dir /b %windir%`, `ver`, a 200-character line that wraps twice, three edits
   with backspace, one Ctrl-C.
2. **`tui-repaint`:** enter the alternate screen (`ESC[?1049h`), repaint a full 80x24 frame 200 times at
   100 ms with cursor positioning, 16-colour and 256-colour and truecolor SGR, box-drawing, bold/italic/
   underline/inverse/faint, a few CJK wide characters and combining marks; leave the alternate screen.
3. **`agent-burst`:** an agent-TUI-like session: bursts of streamed coloured text with gaps drawn from
   10–400 ms, a one-line spinner (braille frames, `\r` rewrites) at 80 ms, a multi-line status region
   repainted with cursor-up and erase-line **wrapped in synchronized output (`ESC[?2026h` ... `ESC[?2026l`)**,
   and a final prompt box. Include at least 50 sync blocks.

The recorded stream is **what ConPTY emitted**, not what the script wrote; record the Windows build number
(from `RtlGetVersion`, as the spike's results already do for the app) in every results file. **Coverage gap, stated up front:** resize and reflow are not
recorded (the S0 tap has no resize event), so reflow divergence is out of scope for S0 and S1 must
cover it. Raw files go in `spikes/gpui-term/results/raw/streams/<name>.kstream` (records are the `Bytes`
frames of the framing table, in order) and `<name>.grid.jsonl`; that directory is gitignored
(`spikes/gpui-term/.gitignore` has `/results/raw/` [V]). They may contain local paths: never commit them.

**Replay and compare (`stream-probe parity`).** Feed each `Bytes` record into both engines, in order, at
80x24: `TermModel::apply_parts(false, None, bytes)` (`core/src/model.rs:155`) for alacritty; with the
`ghostty` feature, `ghostty_vt::Terminal::write` for ghostty-vt. A **quiescent point** is a record whose
`end_offset` is followed by at least 100 ms of recorded silence (the next record's `server_qpc` minus
this one's, or end of file). At each quiescent point compare each engine's visible grid with the
`grid.jsonl` line whose `off` equals that `end_offset`.

*Comparison rules (decisions; they exist to avoid false divergences):*
- Compare the 24x80 visible cells and the cursor `(row, col, visible)`.
- `text`: the cell's grapheme cluster as a string; an empty cell is `" "`; skip the spacer cell after a
  wide character and compare the wide cell as width 2.
- `fg`/`bg`: **unresolved** specs, so palette differences cannot cause noise: `default`, `idx:N`
  (0–255), or `rgb:RRGGBB`. Alacritty `NamedColor` Black..White maps to `idx:0..7`, Bright* to
  `idx:8..15`, `Foreground`/`Background`/`Cursor` to `default`, `Dim*` to the base index. Do **not**
  apply inverse; compare the flag.
- `attrs` bitset: bold, italic, faint, inverse, invisible, strikethrough, underline (any style).
  Blink and overline are excluded from the comparison and the verdict because alacritty cannot
  represent them.
- Alacritty exposes cells through `TermModel::snapshot()` with **resolved** colours (`core/src/model.rs:247`),
  which is unsuitable here. Add `TermModel::raw_cells()` that reads `term.grid()` cells' `fg`, `bg` and
  `flags` directly.
- **Synchronized output.** `alacritty_terminal`'s `Processor` holds bytes back while a `?2026` block is
  open and releases them on `?2026l` or a timeout. At a quiescent point with a block open: if the gap
  is at least 150 ms, call `Processor::stop_sync` as the real client's timer would, then compare; if
  it is shorter, mark the point `mid_sync`, exclude it from the verdict, and count it in the report.
  Confirm the method name and timeout against the 0.26 source before relying on them **[I]**.

**Verdict rule (decision).** Pick **ghostty-vt (b)** if alacritty differs from the reference grid in any
compared visible cell, or in the cursor, at any quiescent point (excluding `mid_sync` points) of any of
the 3 workloads. Otherwise pick **alacritty (a)**. Also run ghostty-vt against the reference: any
difference there means the recording or the grid log is faulty, not the engine; fix it before
trusting the verdict. For every divergence report: workload, byte offset (`end_offset`), row/col, the
three values (reference, alacritty, ghostty-vt), and the escape sequence ending at that offset
(the last 64 bytes, escaped). A verdict made from fewer than 3 workloads is not a verdict.
*Why stricter than "diverges on everyday agent TUIs" (the user's wording):* the three workloads stand
in for everyday agent TUIs, and a cell that differs at a quiet point is visible and persists until the
next full repaint, so any divergence counts.

## Snapshot cost (`stream-probe snapshot`)

1. Create one isolated C server, a typed pane, and `Select` it. Fill its history to the 10 MB cap
   (`DEFAULT_SCROLLBACK_LIMIT_BYTES = 10_000_000`, `src/config.rs:76` [V]) with `burst_cmd`
   (`core/src/workload.rs:126`, `burst_file` makes the data) until `pane read --source recent` stops
   growing. *(Correction: `pane read` returns at most 1000 rows (`lines.min(1000)`,
   `src/app/api_helpers.rs:117` [V]), so it cannot show a 10 MB history growing. `stream-probe snapshot`
   instead writes the cap plus one 1 MB burst (11 bursts) and records the 1000-row read after each
   burst as a sanity check; the history cap counts cell memory, more than a byte per character, so
   this overfills it.)*
2. 200 `SnapshotReq(recent_rows = 500)` requests, 50 ms apart, at **80x24**, with the pane idle; then
   again with `bursty_load_cmd` running in the typed pane. Then repeat both at **200x60** and at the
   portrait **120x150**: resize the pane before the run with `Controller::resize`
   (`core/src/control.rs:353`), then `detach` that controller so the only client is the tap.
   *(Revised after the first S0 verdict, proposal Decisions item 3: the window was 2000 rows and missed
   the gate at 80x24 loaded.)*
3. **The 500-row history chunk cell at 200x60.** The S0 tee builds only the most recent window
   (`build_snapshot` in the fork's `src/stream_tap.rs` takes rows `history_end - recent_rows ..
   history_end`, then the screen); it cannot read a window at an offset from the top without a fork
   change. So the chunk is measured by **proxy**: the 200x60 Snapshot with `recent_rows = 500` formats
   500 rows of 200 columns **plus** the 60-row screen (112 000 cells against a chunk's 100 000), which
   bounds one chunk's build from above [I: assumes a deep history row costs no more to reach than a
   recent one].
4. Report `build_ns` p50, p95, max for each cell, the Snapshot byte size, and the cells per ms (cells =
   `cols x (rows + recent_rows)`), so `STREAM_SNAPSHOT_CELL_BUDGET` (02, D6) can be checked.
5. **Gate: p95 <= 5 ms per lock-held build at every measured size, idle and loaded:** the Snapshot with
   500 rows at 80x24 and at 200x60, and one 500-row chunk at 200x60. 120x150 is report-only unless it
   exceeds 5 ms; if it does, the cell budget is what bounds it in the design (02, D6). A miss means the
   Snapshot must shrink further or be built off the lock, which is an S1 design change, recorded in the
   findings.

## Safety checklist for every run

- [ ] `tasklist` check before any build; `-j 4`.
- [ ] Only through `probe isolated-run`; isolated home is `<temp>\keitora-gpui-perf\kgp-...`.
- [ ] The live server's marker and start time are unchanged before/after (the probe verifies this; a
      non-empty `live_identity_changes`, `live_leaks` or `shared_state_changes` aborts the report).
- [ ] `KEITORA_PERF_STREAM_GRID` is off for latency and CPU runs.
- [ ] Committed JSON is scrubbed with `Scrubber` (`core/src/text.rs`; `scrubbed_pretty`) into
      `spikes/gpui-term/results/perf/` (the committed results directory [V]); raw streams stay in
      `results/raw/`.
- [ ] Nothing pushed; the fork branch stays local.

## Output of S0

1. **Numbers**, in `results/perf/` (scrubbed JSON, one file per cell) and summarized in the findings
   below: the latency matrix, server CPU for B6 versus C6, echo p50/p95 with 1, 6 and 12 attached
   clients, the stage split for C, and the Snapshot costs.
2. **Recorded streams** under `results/raw/streams/` (local only) and a **scrubbed summary** per
   workload in `results/perf/`: record count, bytes, quiescent-point count, `mid_sync` count, and the
   divergence list. `ReplayPort` ([03](03-stream-client.md)) consumes the raw files locally.
3. **The engine verdict** (a) or (b) from the rule above, with every divergence listed.
4. **A go/no-go for S1.** **No-go if the latency gate fails** (C6 p50 > 0.9 ms or p95 > 1.5 ms); then
   the plan falls back to option B (stock herdr with the perf patches, [05](05-distribution.md) upstream
   route) and S1 to S5 are not started. Also **no-go if the Snapshot gate fails** until the Snapshot is
   redesigned. A pass on both is a go.
5. **A short findings section appended below** (this file), under the heading *S0 findings*, with the
   fields in the template.

S1, S2 and S3 start from outputs 1–4 ([02](02-fork-stream-mode.md), [03](03-stream-client.md),
[04](04-pane-switch.md)).

## Assumptions to expose in the findings

- Loopback TCP stands in for the named pipe **[I]**.
- The three perf switches on both builds make B the best stock-like case, as in 0083's C3 **[I]**.
- Snapshot cost is a lower bound (no modes, palette, tab stops, charsets) **[I]**.
- Resize/reflow, kitty graphics and mouse/keyboard-mode changes are not exercised by the recordings.
- ConPTY output, not script output, is what is compared; results are specific to the recorded Windows
  build.

## S0 findings

*(Filled in by whoever runs S0. Do not edit the rest of this file when doing so.)*

- **Date / fork commits:** 2026-11-28. Fork `keitora` `1a9da28` (B), `keitora-s0` `32bfdaa` (C), spike
  `7f50acd` (the measuring code; the passthrough check and a test-timing fix are in this stage's commit),
  Windows `10.0.26100`. Both fork builds are release, `-j 4`, own target dirs. Every run went through
  `probe isolated-run`; all kept runs and the recordings report `live_identity_changes`, `live_leaks`,
  `shared_state_changes` = 0, `job_left` = 0, and no fork process was left afterwards [M]. Results:
  `spikes/gpui-term/results/perf/byte-stream/` (one scrubbed JSON per run, pooled `summary.json`).
- **Machine load.** The tasklist check passed before every run, but another session linked intermittently
  (`link.exe` bursts of 3–40 s, seen by a 2–3 s sampler). The six runs a burst overlapped (C6 r3, C6-n=5
  r5, C6-n=11 r5, C3 r5, both Snapshot runs) were rerun **once**; the C6-n=11 r5 rerun overlapped a burst
  again and is kept. Some idle twins overlapped short bursts (CPU only, not gated). A game launcher and
  the user's live Keitora and herdr ran throughout (about 3 of 32 cores).
- **Latency (pooled, 5 runs × 500 keys, ms, nearest rank; 0 dropped keys in every cell)** [M]:

  | Cell | Transport, load panes, cadence | n | p50 | p95 | p99 | max | per-run p50 |
  |---|---|---|---|---|---|---|---|
  | B6 | frames, 6, human | 2500 | 0.744 | 1.217 | 1.708 | 4.300 | 0.640–0.858 |
  | C6 (C6-n=0) | stream, 6, human, 1 client | 2500 | 0.357 | 0.595 | 0.922 | 5.471 | 0.295–0.380 |
  | C6-n=5 | stream, 6, human, 6 clients | 2500 | 0.377 | 0.601 | 0.879 | 1.621 | 0.359–0.417 |
  | C6-n=11 | stream, 6, human, 12 clients | 2500 | 0.377 | 0.596 | 0.819 | 2.405 | 0.353–0.403 |
  | B3 | frames, 3, fixed50 | 2500 | 0.765 | 1.259 | 1.897 | 15.173 | 0.657–0.834 |
  | C3 | stream, 3, fixed50 | 2500 | 0.358 | 0.553 | 0.786 | 2.280 | 0.299–0.384 |

- **Latency gate: pass.** C6 pooled p50 0.357 ms <= 0.9 and p95 0.595 ms <= 1.5. C halves B's echo at
  every percentile, and 12 attached clients cost about 0.02 ms at p50.
- **Server CPU (% of one core), typing minus idle:** B6 **-0.3**, C6 **-0.7** (means over 5 pairs; raw
  typing/idle means B6 25.6/25.9, C6 28.6/29.3; single pairs range from -6.0 to +6.7). 500 keys of typing
  cost less than the run-to-run spread of 6 bursty load panes, so the typing cost cannot be resolved at
  this load. C's server runs about 3 points of a core above B's in both phases (tap thread, per-write
  push), inside the same spread [M].
- **Stage split (C6, median of per-run medians, ms):** `Input` socket write -> `stream_read` 0.269;
  `stream_read` -> `stream_pushed` 0.015; `stream_pushed` -> `stream_written` 0.073; `stream_written` ->
  client read 0.005; total 0.369 (452 of 500 keys matched per run; a key echoed in the same read as
  another is skipped). Most of the time is ConPTY's input-to-echo path, not the tap. With 12 clients
  `stream_read -> stream_pushed` grows to 0.056 (one clone per subscriber inside the lock) [M].
- **Snapshot (build under the lock, 2000 recent rows, history filled past the cap with 11 MB; ms)** [M]:

  | Cell | p50 | p95 | max | bytes |
  |---|---|---|---|---|
  | 80x24 idle | 3.892 | 4.821 | 5.448 | 811 641 |
  | 80x24 loaded | 3.943 | **5.087** | 6.215 | 811 641 |
  | 200x60 idle | 9.323 | 11.481 | 11.931 | 2 062 077 |
  | 200x60 loaded | 9.967 | 11.872 | 12.858 | 2 062 077 |

  **Snapshot gate: fail.** 80x24 idle p95 4.821 ms passes; 80x24 loaded p95 5.087 ms misses 5 ms. The
  first, load-overlapped and discarded attempt also missed (loaded 5.302, idle 6.931). The numbers are a
  lower bound (no modes, palette, tab stops, charsets). At 200x60 the throwaway format is 2.06 MB, over
  the planned 1.5 MB `STREAM_SNAPSHOT_MAX_BYTES`.
- **Engine verdict: (a) alacritty.** Recordings reused from the stream-probe stage (C build, grid log on,
  80x24, no latency in the same run), re-diffed here with both engines. Quiescent points / compared (the
  first point lies before the workload baseline): shell-typing 46/45, tui-repaint 101/100, agent-burst
  16/15; `mid_sync` 0 and `sync_stopped` 0 everywhere (agent-burst's 61 `?2026` blocks are always closed
  at a quiet point). ghostty-vt vs reference: 0 divergent points, so the recordings are sound. alacritty
  vs reference: **0 divergent points, 0 cell and 0 cursor divergences**; there is no divergence to list.
  The `modes` recording also matches on both engines (17/16).
- **Mode passthrough (`workloads/modes.ps1`, isolated C server, `stream-probe modes`)** [M]. Every
  sequence the script wrote reached the raw stream exactly once, and alacritty's replay holds the
  expected state at the quiet point after it. ConPTY drops none of them, so stage 013's scroll routing
  needs no fallback for these modes. (Not part of the gate.)

  | Sequence | Written | In stream | alacritty at the next quiet point |
  |---|---|---|---|
  | `?1000h`, `?1006h` (one write) | 1, 1 | 1, 1 | set, set |
  | `?1002h` | 1 | 1 | set |
  | `?2004h` | 1 | 1 | set |
  | OSC 8 open, close (ST) | 1, 1 | 1, 1 | the linked text carries the URI |
  | `?1h` | 1 | 1 | set |
  | `?1007h` | 1 | 1 | set (alacritty's default is already on) |
  | `?1000l` `?1006l` `?1002l` `?2004l` `?1l` `?1007l` | 1 each | 1 each | each cleared |

  No other DEC mode or OSC 8 sequence appeared after the baseline. Before it, at shell start, ConPTY
  emits `?9001h` (win32-input-mode), `?1004h` (focus events) and `?25`/`?7` toggles in every recording.
- **Go/no-go for S1: no-go.** The latency gate passes; the Snapshot gate fails (80x24 loaded p95
  5.087 ms > 5 ms). Stages 006 to 014 do not run. Per the plan a Snapshot-gate miss means redesigning the
  Snapshot before any S1; until then the fallback is option B (stock herdr with the perf patches,
  [05](05-distribution.md) upstream route). R1 (015) may still be offered.
- **Surprises / things S1 must change.**
  - The Snapshot is the blocker, not latency. The cell walk costs about 2 µs per row at 80 columns
    (about 2024 rows in 3.9 ms) and grows with width. Redesign options: a smaller default recent window
    (1000 rows would roughly halve it) or copying rows under the lock and formatting outside it. Either
    changes the proposal's Decisions item 3 and 02 D6 and needs a re-measure. 200x60 already overflows
    the 1.5 MB cap.
  - The tap clones the bytes once per subscriber inside the core lock (`read -> pushed` 0.015 -> 0.056 ms
    from 1 to 12 clients). S1's `StreamTee` should push one shared buffer (`Arc`/`Bytes`) per write.
  - B6 (0.74 / 1.22 ms) is far better than 0083's 1.8 / 2.2 ms with 6 load panes: the bursty generator
    loads the server less than 0083's ping loop. C still halves B under the same load.
  - Server CPU cannot separate typing from load at this profile; measure typing CPU on an idle server if
    it matters.
  - `mode_get` accepts modes 6, 7 and 25 and follows their sets and resets (new ghostty-parity test, [M]),
    so 02's `STREAM_SNAPSHOT_MODES` can keep them. The formatter-extras-with-a-selection question (02 D6)
    needs a fork change to test and was **not** answered by S0; it stays an S1 check.
  - ConPTY asks for win32-input-mode (`?9001h`) and focus events (`?1004h`) at shell start. A stream
    client sees both (frames clients never do); S1/S3 must decide whether the client's input encoder
    honours `?9001` or the server keeps translating input.
  - Assumptions, unchanged: loopback TCP stands in for the named pipe [I]; Snapshot cost is a lower bound
    [I]; resize/reflow, kitty graphics and keyboard modes are not exercised; results are specific to the
    ConPTY of Windows 10.0.26100.

### Revision: 500-row window

*(Appended after the user's decision on the first verdict, proposal Decisions item 3. The latency results
above stand and were not re-run; only the Snapshot cells were re-measured.)*

- **Date / commits:** 2026-11-28. Same binaries as above: fork `keitora-s0` `32bfdaa` (C), spike release
  `stream-probe` from `a11d74c`. `stream-probe snapshot --recent-rows 500 --samples 200`, 50 ms apart,
  history overfilled as before (11 bursts of 1 MB, `filled` true in every run), one isolated server per
  size through `probe isolated-run` with the stage-004 switches. Every run: `live_identity_changes`,
  `live_leaks`, `shared_state_changes` = 0, `job_left` = 0, `isolated_binary_left` = 0. The tasklist check
  passed before each run (no `cl.exe`, `link.exe` or `UnrealBuildTool.exe`, 63 GB free) and a 2.5 s
  sampler saw no `link.exe` or `cl.exe` during any run, so nothing was rerun. Results:
  `spikes/gpui-term/results/perf/byte-stream/S80r500-*`, `S200r500-*`, `S120x150r500-*` [M].
- **Snapshot (build under the lock, 500 recent rows plus the screen; ms; 200 replies, 0 failures each)**
  [M]:

  | Cell | cells | p50 | p95 | max | bytes | cells/ms at p50 | cells/ms at p95 |
  |---|---|---|---|---|---|---|---|
  | 80x24 idle | 41 920 | 0.780 | 1.289 | 1.740 | 210 141 | 53 700 | 32 500 |
  | 80x24 loaded | 41 920 | 0.778 | 1.272 | 1.756 | 210 141 | 53 900 | 33 000 |
  | 200x60 idle | 112 000 | 2.169 | **2.837** | 3.724 | 560 577 | 51 600 | 39 500 |
  | 200x60 loaded | 112 000 | 2.153 | 2.625 | 3.618 | 560 577 | 52 000 | 42 700 |
  | 120x150 idle (portrait, report-only) | 78 000 | 1.570 | 2.321 | 2.851 | 390 667 | 49 700 | 33 600 |
  | 120x150 loaded (portrait, report-only) | 78 000 | 1.545 | 2.032 | 2.827 | 390 667 | 50 500 | 38 400 |
  | 500-row chunk at 200x60, **proxy** = the 200x60 rows above | ≤ 112 000 | ≤ 2.169 | ≤ 2.837 | ≤ 3.724 | ≤ 560 577 | | |

  *cells* = `cols x (rows + 500)`. **The chunk cell is a proxy, not a direct measurement:** the S0 tee
  cannot read a window at an offset from the top without a fork change, so the 200x60 Snapshot (500 rows
  of 200 columns plus the 60-row screen) stands in as an upper bound for one 500-row chunk (100 000
  cells), on the assumption [I] that a deep row costs no more to reach than a recent one. S1's
  `stream_history_chunk` should confirm it with a direct measurement.
- **Revised Snapshot gate: pass.** Worst p95 2.837 ms (200x60 idle) <= 5 ms; 80x24 p95 1.289 / 1.272 ms;
  the proxy chunk p95 <= 2.837 ms. Every max is under 3.8 ms. The portrait 120x150 cell (p95 2.321 /
  2.032 ms) is under 5 ms too, so the cell budget does not bind at the default window there.
- **Cells per ms and the budget constant.** The builds run at about 50 000–54 000 cells/ms at p50
  (≈19 ns per cell) and 32 500–42 700 cells/ms at p95 (≈23–31 ns per cell). The first run's 2000-row
  builds were slower per cell (80x24 loaded: 161 920 cells, 24 ns per cell at p50, 31 ns at p95; 200x60
  loaded: 412 000 cells, 29 ns at p95). At the slowest p95 rate measured (≈31 ns per cell),
  `STREAM_SNAPSHOT_CELL_BUDGET = 150 000` costs about **4.6–4.7 ms**: inside 5 ms but with little margin,
  and on the S0 format, which is a lower bound for the real formatter. S1 should re-measure a full-budget
  build with the real formatter and lower the constant if its p95 exceeds 5 ms. At the default window of
  500 rows no measured size reaches the budget (largest: 200x60 at 112 000 cells).
- **Bytes.** 200x60 with 500 rows is 0.56 MB in the throwaway format, under the 1.5 MB
  `STREAM_SNAPSHOT_MAX_BYTES`; a full 150 000-cell build would be about 0.75 MB at the same density.
- **Go/no-go for S1: go.** The latency gate passed (C6 pooled p50 0.357 ms, p95 0.595 ms); the revised
  Snapshot gate passes at every measured size, idle and loaded (chunk by proxy). Engine verdict (a)
  alacritty. Stages 006 onward may run, with 02's revised D1/D6 (history window, cell budget,
  `StreamHistoryRequest`/`StreamHistoryChunk`).
