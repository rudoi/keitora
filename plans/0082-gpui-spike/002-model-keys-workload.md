# Stage 2 — terminal model, key encoder, workload logic

**Goal:** all remaining non-UI logic, pure and unit-tested, in `gpui-term-core`.

## Implementation
- **`model`:**
  - `TermModel` wraps `alacritty_terminal::Term` with `scrolling_history: 0`, plus a `Processor`.
  - `apply(frame)` resets the Term first when the frame is `full`. `resize(c, r)`.
  - `snapshot() -> GridSnapshot` holds rows of cells (char, fg/bg resolved to RGB through a fixed dark
    palette, flags) plus the cursor.
  - `row_text(i)`, `find_output_row(marker)` (the row must *start* with the marker), and `app_cursor()`.
- **`keys`:**
  - `encode(&KeyInput, app_cursor) -> Option<Vec<u8>>`, where `KeyInput { key, key_char, ctrl, alt,
    shift }` mirrors GPUI's keystroke without depending on GPUI.
  - Covers:
    - printable text
    - Enter (`\r`) and Backspace (`0x7f`)
    - Tab and Shift+Tab (`ESC[Z`), Escape
    - Ctrl+letter (`0x01–0x1a`) and Ctrl+`[`/`\`/`]`
    - Alt as an ESC prefix
    - arrows (CSI, or SS3 in app-cursor mode)
    - Home/End, Insert/Delete, PgUp/PgDn, F1–F12
    - xterm modifier parameters (`ESC[1;5A` and so on)
  - Tests assert the exact byte sequences.
- **`workload`:**
  - A seeded xorshift generator for keys drawn from `[a-z0-9]` and the printable-ASCII 1 MB burst file
    with CRLF lines.
  - Markers: `gate_cmd(n)` gives `echo RDY_^n\r` and `gate_marker(n)` gives `RDY_n`. The same for
    `END_`.
  - A `TypingRun` state machine:
    - its inputs are `key_injected`, `stdin_written`, `frame_read`, `model_applied(snapshot)` and
      `painted`, each with a time
    - it matches echoes relative to the cursor at the start, with wrapping
    - a 2 s drop timeout
  - A `BurstRun` that tracks paint gaps and the end-marker time per pane.
  - A `FrameRecorder` and `Replayer`, which hold `(offset, frame)` pairs and replay at the recorded
    pacing through an injected clock.
  - `Stats`: nearest-rank percentiles (the same as Keitora's `latency_probe::percentile`), median and
    spread.
  - Serde `Results` plus `scrub(&mut Results, user, host)` (D16).

## Validation
`cargo test -p gpui-term-core -j 4` covers:
- the model, with ANSI fixtures: colours, cursor moves, a full-frame reset, wide characters
- the key encoder's byte sequences
- generator determinism and its printable-only output
- marker rows (the echoed command line must not match)
- typing matching, including wraps and drops
- burst gaps
- replay timing
- percentiles and scrubbing

**Commit:** `feat(spike): add terminal model, key encoder and workload logic`
