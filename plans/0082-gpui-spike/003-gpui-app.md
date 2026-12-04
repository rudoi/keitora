# Stage 3 — GPUI app

**Goal:** a working Windows app built with `gpui-kit =0.11.0`: a Rail with 4 Scratch panes, one pane
visible at a time.

## Implementation (`app`, package `gpui-term-app`, binary `gpui-term`)
- **`main`:** `gpui_kit::application().with_assets(..).run`, then `gpui_kit::init`, a startup `sweep()`,
  the server-up check (on failure, show a message view and quit), then create 4 Scratch panes on
  threads and open the window through `gpui_kit::open_window`.
- **`Shell` view:** the Rail (gpui-component `Sidebar`, or the `v_flex` + `Button` fallback, noting
  which in FRICTION.md) and a `PaneView` per pane. Only the active one is in the element tree. A status
  strip at the bottom.
- **`PaneView`:**
  - Owns a `TermModel` and the Controller writer. Events arrive over a channel pump (`cx.spawn` loop,
    see `reference.md`), which keeps parsing while the pane is hidden (D8).
  - Calls `cx.notify()` only when visible. When hidden it sets an activity flag that the Rail shows as
    a dot.
- **`TerminalElement`, a custom `Element`:**
  - cell metrics from `em_advance` and the line height
  - paints background runs as quads, text as one `shape_line` per row with `TextRun`s per style, and a
    block cursor
  - registers an `ElementInputHandler`, so IME through `EntityInputHandler` on `PaneView` sends
    committed text as `input_text`
- **Keys:** `on_key_down` → `keys::encode` → `input_bytes`. App actions with `KeyBinding`s:
  - Ctrl+1 to Ctrl+4 select a pane
  - Ctrl+Tab and Ctrl+Shift+Tab cycle
  - Ctrl+Shift+V pastes

  Plain Ctrl letters must reach the shell.
- **Wheel:** whole lines become `terminal.scroll` messages (`lines:1` × N, N ≤ 128) with the cell under
  the pointer.
- **Resize:**
  - The active pane derives its columns and rows from its bounds in `prepaint`. On a change it resizes
    the model and sends `resize`.
  - Hidden panes resize when shown.
- **Window close:** drop the guards (closing the panes), then quit.

## Validation
- After the build-load check, `cargo build -p gpui-term-app -j 4` (debug) succeeds. Record the clean
  and incremental build times in FRICTION.md.
- Agent smoke run:
  1. Launch it in the background, logging to a file. Confirm the 4 panes were created and the active
     one reached the cmd prompt (from the log).
  2. Take one screenshot of the window to `spikes/gpui-term/results/screens/` (PowerShell
    `CopyFromScreen`).
  3. Close it by its PID.
  4. Confirm `pane list` has no leftovers under the spike's temp root.
- `cargo test -p gpui-term-core -j 4` is still green.

**Commit:** `feat(spike): add GPUI shell with rail and terminal element`
