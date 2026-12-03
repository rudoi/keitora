# 0086 — Terminal latency ceiling: Keitora renders Pane output itself over its own herdr build

## Goal

Get the **lowest keystroke-to-paint latency Keitora can reach**, Windows first, as part of the GPUI
conversion (`plans/gpui-poc-roadmap.md`, item 4b).

**Decision (user, refine cycle 1):** the user chose **option C**. A Keitora-owned build of herdr streams
each Pane's output as a **Byte stream**: a **Snapshot**, then ordered bytes with **Stream offsets**
(see `GLOSSARY.md`). Keitora's GPUI pane parses and renders those bytes itself instead of consuming
herdr's ANSI Frames. herdr keeps the PTYs, its terminal state, persistence, agent detection, and the
CLI/API that Keitora's backend uses. Going upstream comes later.
See `docs/adr/0001-keitora-renders-pane-output-over-its-own-herdr-build.md`.

**Background:** `plans/0083-herdr-roundtrip.md` and `plans/0083-herdr-roundtrip/perf-report.md`.
- A keystroke takes under 0.4 ms through herdr and ConPTY. The rest is herdr's 16 ms render gate,
  plus about 6.6 ms of UI (paint and vsync) in the GPUI spike.
- Patching herdr's gate (H1+H2+H3) cut the echo to 0.9/1.2 ms, and end to end from 40.8/53.3 ms to
  7.75/9.73 ms.
- Option C goes further. It removes the server render, the ANSI re-encode, the CLI child, base64/JSON,
  and the second parse, and makes server cost per keystroke O(bytes) instead of O(cells × attached
  clients).

**Labels used in this plan and its documents:** **[V]** = verified in code, with file:line; **[I]** = inference; **[M]** =
measured. herdr paths are relative to the fork at `D:/repos/keitora-herdr` (v0.9.5 plus the perf
commits). GPUI paths are relative to `gpui/` on the in-flight 0085b branch.

## Assumptions checked (auto refine, cycle 2)

Four independent passes checked: herdr internals, the GPUI pane, Keitora's backend/distribution, and
the earlier protocol research. Corrections to the earlier draft:

| Earlier assumption | Verdict | Fact |
|---|---|---|
| Every render redraws *every* attached terminal for each control client | **Partly** | Each control client gets only its own terminal, but *every* full render pass rebuilds *every* client's frame, whichever terminal changed. The identical-frame skip (`render_stream.rs:124`) runs after the frame is built, so it saves encode and send, not the render [V] |
| `EndpointControl` carries the new stream with no protocol work | **Partly** | No version bump is needed for a new kind (`wire.rs:459-463`). But control clients use `TerminalHello`, have no endpoint control writer (`client_transport.rs:877`), and need an exact `PROTOCOL_VERSION` 22 match (`wire.rs:1756-1766`). The stream needs its own client mode ([02](0086-terminal-latency-ceiling/02-fork-stream-mode.md), D1–D2) [V] |
| A snapshot under the terminal lock gives gap-free resync | **Partly** | `process_pty_bytes` holds `core.lock()` across every VT write (`pane/terminal.rs:1353-1556`), so "snapshot, then every later byte" works if the tee push happens inside that lock. But these change the VT *outside* the byte path: `resize()` (reflow, and it may replay recent ANSI, ~1745), host theme/palette and OSC 10/11 pushes (`osc.rs:778-811`), color scheme, `pane.clear` (1798), plus history and handoff seeding [V]. Each needs an ordered stream event |
| A snapshot is "the screen as ANSI" | **Wrong** | `pane.read` is trimmed, has no wrap flags, cursor or modes (`terminal.rs:2950-3050`). A faithful Snapshot needs: both screens, cursor (position, style, visibility), modes (DECAWM, origin, scroll region, bracketed paste, mouse, app cursor, focus, kitty keyboard, modifyOtherKeys), palette and default colors, tab stops, charsets [V] |
| Keitora's parser can share herdr's view | **Risk** | herdr parses with **libghostty** (`crates/ghostty-vt`). The GPUI pane uses **alacritty_terminal 0.26** (`terminal/src/model.rs`). The same bytes don't guarantee the same state: reflow, grapheme width, C1 controls, kitty keyboard and graphics, sync timing [I] |
| Terminal queries are answered server-side | **Confirmed** | libghostty answers natively (DSR, DA, XTGETTCAP, ...). herdr overrides OSC 10/11 and C1 XTGETTCAP (`terminal.rs:1158-1166, 1491-1565`). The GPUI model already drops every alacritty event (`Term<VoidListener>`, `model.rs:9`) [V]. That must stay so and be tested |
| Raw bytes would carry herdr's side effects | **Confirmed** | herdr rewrites nothing. OSC 52, OSC 7, title, OSC 9, BEL and kitty graphics are only *observed* server-side and also reach a byte client [V]. Each effect needs one owner: herdr |
| herdr owns scrollback | **Confirmed, and 0085b is built on it** | `scrolling_history: 0` (`model.rs:179`). Search reads `pane read --source recent`. Wheel/page keys send `terminal.scroll`. Live tail polls `pane get` offsets. Selection uses own-scroll accounting (`selection.rs`, `history_search.rs`, `live_tail.rs`, `pane.rs:1182-1345`) [V] |
| History default 16 MB | **Wrong** | `DEFAULT_SCROLLBACK_LIMIT_BYTES = 10_000_000` (`config.rs:76`) [V] |
| One feed entry point in the GPUI pane | **Wrong** | There are four: the attach snapshot, live frames, a hidden second model in `source/scratch.rs` that detects `Ready`, and the mock source; current line refs in [04](0086-terminal-latency-ceiling/04-pane-switch.md) [V] |
| Cursor hold is server-only | **Confirmed** | It applies on Windows only (`terminal.rs:45`, `cursor.rs`): 20 ms for small steps, up to 100 ms for jumps. A byte client sees every intermediate ConPTY cursor move, so it must port this [V] |
| Input bypasses rendering | **Wrong** | Client reader → `mpsc(64)` → the main loop's `apply_terminal_attach_input` (which takes the core lock for `scroll_reset`) → forwarder → writer thread. A long render pass delays input (`headless.rs:341`, `pane_input.rs:187-200`) [V] |
| Live handoff/resync on herdr upgrade | **Unix-only** | `#[cfg(unix)] mod handoff` (`server/mod.rs:12-13`). On Windows, shutdown kills the panes, and Keitora's resume brings agents back [V] |
| Moving users from a stock server to the fork is a migration | **Wrong** | Keitora already runs **its own** herdr home and server (`backend/herdr/env.rs:1-22`), and starts it itself (`real.rs:470-472`). Switching binaries is the existing `restart_backend` path: agents restart and resume [V] |
| A fork can be named `keitora-herdr` | **Risk** | Apache-2.0 §6 grants no trademark rights. Rename the binary and product strings, or ask for permission (general information, not legal advice) [V] |
| Hooks call Keitora's herdr | **Wrong** | Integration scripts call `$HERDR_BIN_PATH` or else `herdr` on PATH. The server *does* set `HERDR_BIN_PATH` for every pane (`integration/env.rs:28-32`, from `pane.rs:203`) [V]; the risk is the bare `herdr` fallback in the scripts and hooks installed outside panes. Fix: rename the fallback in the fork and prepend the bundled directory to the pane PATH ([05](0086-terminal-latency-ceiling/05-distribution.md)) |

**Still unverified:** the actual latency of option C, how far alacritty and libghostty diverge on real
ConPTY streams, and what a Snapshot costs with 10 MB of history. S0 answers these
([01](0086-terminal-latency-ceiling/01-prototype.md)).

## Index of workstream documents

The workstream detail lives in `plans/0086-terminal-latency-ceiling/`:

- [01-prototype.md](0086-terminal-latency-ceiling/01-prototype.md): S0, minimal tee plus probe client, VT-engine decision, latency C vs B
- [02-fork-stream-mode.md](0086-terminal-latency-ceiling/02-fork-stream-mode.md): S1, the `TerminalStream` client mode in the fork
- [03-stream-client.md](0086-terminal-latency-ceiling/03-stream-client.md): S2, the `keitora-stream` crate
- [04-pane-switch.md](0086-terminal-latency-ceiling/04-pane-switch.md): S3 and S4, the GPUI pane switch (blocked on 0085b)
- [05-distribution.md](0086-terminal-latency-ceiling/05-distribution.md): S5, bundled build design (implementation needs sign-off)
- [06-research.md](0086-terminal-latency-ceiling/06-research.md): R1, stock herdr slow-key share, with the early findings

## Work plan

| # | Workstream | Touches | Can start |
|---|---|---|---|
| **S0** (01) | **Prototype (latency + VT parity):** a minimal tee and `TerminalStream` in the fork; a probe client in `spikes/gpui-term` that feeds bytes to both alacritty and ghostty-vt and diffs the grids; typing latency for C against B on isolated servers, under live-like load | fork, spike only | now |
| S1 (02) | Fork stream mode, production quality: ordered events, Snapshot, overflow, input bypass, herdr-style tests | fork | after S0 |
| S2 (03) | `keitora-stream` (interface above): PipePort, MemPort/MemServer, ReplayPort, and the fault-mix property test | new files | after S0 |
| S3 (04) | The pane's feed switch: one entry point, `Ready` on the pane's model, client scrollback, scroll routing, cursor hold | GPUI pane | **after 0085b merges** |
| S4 (04) | Selection, search and live tail on local history | GPUI pane | after S3 |
| S5 (05) | Distribution: sidecar, discovery, hooks PATH, CI and Zig, signing, rename | backend, CI | after the user signs off on real use |
| R1 (06) | Research, lower priority now: what sets stock herdr's slow-key share (for the upstream PRs). Trace the hidden-only path; vary cadence and visibility | fork trace | any time |


## Scope

**In:**
- the fork (local repo `D:/repos/keitora-herdr`, branch `keitora`, never pushed)
- the prototype and benchmarks in `spikes/gpui-term`
- the byte-stream client crate
- the GPUI pane switch after 0085b
- the distribution design
- the ADR and glossary terms

**Out until the user signs off:**
- running the fork as Keitora's real herdr server
- bundling and shipping
- changes to the Tauri app
- upstream PRs
- pushing anything

## Safety

The isolated-server protocol in `plans/0083-herdr-roundtrip.md` is binding for every fork run.
- Never start, stop or restart the live herdr server; never touch panes we didn't create.
- Never write under `%USERPROFILE%\.keitora` or `%USERPROFILE%\.herdr`.
- Fork builds run only through the `core::isolated` guards, with flags passed via `--server-env`.
- Kill only by PIDs we launched.
- Build only after a tasklist check (no `cl.exe`, `link.exe` or UnrealBuildTool; at least 10 GB free),
  with `-j 4`.
- Scrub committed results.
- Everything stays local.

## Risks

- **Engines diverge (alacritty vs libghostty).** Mitigation: S0 measures it; engine (b) removes it.
- **Snapshot cost.** Formatting up to 10 MB of history under the lock stalls that pane's reader.
  Mitigation: a screen-plus-recent-window Snapshot, with deeper history fetched lazily.
- **Out-of-band state changes missed by the tee.** The client drifts silently. Mitigation: a
  test-only checksum of the server grid at an offset, compared with the client grid.
- **Lock contention.** The tee push sits inside the reader's critical section. Mitigation: push into a
  lock-free queue only.
- **0085b work that partly goes unused.** Own-scroll accounting and `read_history` are replaced in S4.
  The pure logic behind `RowReader` carries over.
- **Fork burden.** A rebase per herdr release, Zig in CI, signing, and one maintainer.
- **Synthetic cadence bias.** The 50 ms injector shapes gate behaviour. S0 adds a cadence that looks
  like human typing.

## How the earlier workstreams map

The pre-decision workstreams W1–W6 map as follows: W1 (slow-key share) → R1 ([06](0086-terminal-latency-ceiling/06-research.md)), optional; W2 (live-like load) → S0's load profile; W3 (cost profile) → S0's server CPU per keystroke; W4 (cursor fast path) → S3's client-side cursor hold; W5 (Keitora UI hop) → re-measured in S3 with history enabled; W6 (decision) → done (ADR 0001).

## Decisions (refine cycle 3, user)

1. **Name:** `keitora-herdr`, for the fork, its binary and its product strings. The user chose this
   knowing about the Apache-2.0 §6 trademark note. Confirm with outside counsel before distributing
   (general information, not legal advice).
2. **VT engine:** decided by S0's parity and latency data. Engine (b), ghostty-vt, is picked if
   alacritty diverges on everyday agent TUIs.
3. **Snapshot depth (revised after S0, user decision):** the screen plus the **500** most recent
   rows. S0 measured 2000 rows at p95 5.09 ms at 80x24 loaded (gate 5 ms) and about 11.9 ms at 200x60;
   the cost is about 30 ns per cell. Older history is fetched lazily in **chunks of at most 500 rows**
   per request (`StreamHistoryRequest{before_row, rows}`), each built under the lock at the same cost
   bound. The client keeps the fetched rows as a read-only **archive** rendered above the model's own
   history. Selection, search and copy read archive and model through one row reader; the VT model is
   never replayed for them. The revised gate: p95 <= 5 ms for a Snapshot at **both** 80x24 and 200x60
   with 500 rows, and for one 500-row chunk at 200x60, idle and loaded. The window is a Keitora setting,
   `terminal.snapshot_history_rows` (default 500, clamped by the client to `0..=10_000`, sent in the
   stream hello), and the fork bounds every lock-held build by cells, not rows:
   `STREAM_SNAPSHOT_CELL_BUDGET = 150_000` (about 4.5 ms at the measured ≈30 ns per cell). The Snapshot
   carries the full screen plus as many recent rows as fit the remaining budget at the pane's width, up
   to the window; the rest of the window arrives automatically as chunks, each capped by the same budget
   (rows per chunk = budget / cols, at most 500). The setting controls how much history arrives, never
   how long one build stalls the pane; the gate reads p95 <= 5 ms per lock-held build at every measured
   size.
4. **Protocol:** an appended stream hello, keeping `PROTOCOL_VERSION` 22, so stock CLIs and hooks keep
   working against the fork.
5. **Coalescing:** all of this lands in the local trunk `gpui-poc` (local merge at finalization;
   nothing is pushed).

## Complexity

**Large.** It spans a forked server, a new client module, the GPUI pane, CI and packaging. Fractured into
`plans/0086-terminal-latency-ceiling/` by workstream (see the index above). Next: singletonize and
sequence. S0 can start as soon as refine
closes.
