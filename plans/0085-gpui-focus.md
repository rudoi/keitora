# 0085 — GPUI port: the focus view, with the terminal pane at parity

## Goal

Port Keitora's **focus view** to the GPUI app on `gpui-poc`. The focus view is the rail next to one terminal
pane for the selected lane. The terminal pane should match the xterm behaviours Keitora relies on. Lane
data comes from the existing mock backend. Terminals run on **Scratch panes** on the live herdr server for
interactive use, and on a **mock terminal** for tests and screenshots.

## Decisions

| # | Decision |
|---|---|
| F1 | **A new crate, `gpui/terminal` (`keitora-terminal`), joins the root workspace.** It starts as a copy of the spike core's terminal pieces: herdr client with allowlist and `HerdrTarget`, control stream, scratch lifecycle, alacritty model, key encoder, paste, render helpers, and the Job object. `spikes/gpui-term` stays frozen as the perf harness. The isolated-server and perf code is not copied. |
| F2 | **Terminal seam.** A `TerminalSource` trait creates and attaches a pane for a lane and returns a handle. The handle supports input, paste, resize, repaint, scroll, `scroll_offset`, `read_history(lines)`, `read_visible()`, detach, and an event stream of frames and close. It has two implementations:<br>- `ScratchSource`: real herdr Scratch panes on the live server. Every spike safety rule applies (own panes only, ledger and sweep, never start or stop the server, CLI allowlist). New herdr calls: `pane read --source visible\|recent --format ansi\|text --lines N` and `pane get` for the scroll offset. Both are read-only and target our own pane ids only.<br>- `MockSource`: scripted frames and history, used by headless tests and screenshots. |
| F3 | **Lanes map to Scratch panes lazily.** Selecting a lane opens a Scratch pane for it the first time; the pane runs cmd, labelled "scratch". At most **4 live Scratch panes**: the least recently used is closed when a fifth opens, and all are closed when the app exits. `--terminals mock\|scratch` picks the source. The default is `mock`, so nothing touches herdr unless you ask for `scratch`. |
| F4 | **Focus view layout:**<br>- a TopBar with the brand, a `project / worktree` breadcrumb, and a Board/Focus/Grid switch. Board stays inert until the board port; Grid is out of scope.<br>- the rail on the left, and the stage showing the selected lane's pane.<br>- with no lane selected, or a worktree whose folder is missing, the stage is empty, as in React.<br>- Cmd/Ctrl+1..9 (the rail's existing hints) also selects a lane in the focus view. |
| F5 | **The pane's status state machine, ported** (`paneStatus`, `attachErrors` adapted). It covers attaching (a spinner after 500 ms), running, ended (Kill & Restart or Start fresh, which recreates the Scratch pane), terminated (from mock state: Launch or Launch fresh), and daemon-down (Retry). Input is blocked unless the pane is running. The "↩ reattached" pill appears after an attach that brought back earlier output. Banner overlays (DriveBanner, agent update hint, transfer, recovery) are **out of scope** and come with the dialogs and banners surface; the mock drive state still shows in the rail. |
| F6 | **Attach and first paint.** Before taking control: `read_visible` (ANSI) is written into the model. Then take control at the measured size, then apply a same-size repaint. Sizing follows `termFit`: `MIN_PTY` of 4 rows × 10 cols, no size sent until the pane has been measured, and a size committed only once it is the same across two frames. Hidden panes keep parsing and resize lazily, as in the spike. |
| F7 | **Ported 1:1 with their tests** into `keitora-terminal`:<br>- `termFit` (44)<br>- `liveTail` (18)<br>- `terminalLinks` (34) and `bufferText` (6)<br>- `selectionText` (43) and `promptChrome` (16)<br>- `historySearch` (32)<br>- `terminalPaste` (20)<br>- `terminalClipboard` (13)<br>- `terminalThemes` (10 palettes)<br>- `fontSize`<br>- `paneStatus` (13)<br>- `attachErrors` (6, adapted)<br>- `terminalFileDrop` (24)<br>- the pure validation in `open_terminal_file` (`src-tauri/src/terminal_links.rs:180-215`), ported as Rust tests<br>**Not ported:** `frameCoalescer`. GPUI's pump already batches frames into one render, and hidden panes parse instead of buffering. That's documented with its reasoning. |
| F8 | **Input and clipboard:**<br>- Keys go through the key encoder.<br>- Windows clipboard keys: Ctrl+V and Ctrl+Shift+V paste; Ctrl+C copies when there's a selection, otherwise sends SIGINT.<br>- Paste turns `\r?\n` into `\r` and enforces the 1 MiB cap, with an error banner instead of a toast.<br>- A clipboard image (when there's no text) is saved as a PNG under `%TEMP%\keitora-gpui-poc\clip\`, and its quoted path is pasted. Saving to `.keitora` is not allowed.<br>- IME as in the spike.<br>- OS file drop through GPUI's external-paths drop, then `terminalFileDrop` quoting, accepted only while the pane is running.<br>- Shift+PgUp/PgDn send `page_key` scrolls of rows−1; End jumps to the live tail while the pill shows. |
| F9 | **Scrolling.** The wheel accumulates using `termFit`'s wheel helpers: pixel, line and page modes, a 100-line cap, and the remainder dropped on a direction change. Scrolls batch per frame into `terminal.scroll`. The live-tail pill (`liveTail`) waits 150 ms after a scroll, then asks `scroll_offset`; "↓ live" jumps down. |
| F10 | **Selection and copy:**<br>- Mouse drag selects. Double-click selects a word and triple-click a line. Alt+drag makes a rectangle.<br>- The selection is painted over the grid.<br>- Copy rejoins wrapped rows, trims the right, uses CRLF on Windows, and strips prompt chrome (`selectionText`, `promptChrome`). A rectangle copies its text raw.<br>- **Selection follows the text on scroll and repaint** is in scope as stretch S1. The fallback clears the selection when the rows under it change, and that's recorded in the parity checklist. |
| F11 | **Links.** Hovering over a link (web or file, across wrapped rows, from `terminalLinks`) underlines it and shows a tooltip. A plain click with no drag opens it. Web links open in the OS browser. File links are validated by the ported rules against the lane's worktree path and opened with the OS opener. Under `--terminals mock`, in tests and screenshots, opening is **recorded, not executed**. |
| F12 | **Search.** Ctrl+F opens a search bar at the top right of the pane:<br>- It reads 20k lines of history (`read_history`), debounced at 150 ms, with case-sensitive and regex modes.<br>- Enter or ↑ moves to an older hit, Shift+Enter or ↓ to a newer one, and Esc closes.<br>- To jump to a hit it scrolls herdr's viewport (`historySearch` `targetOffset`), waits for the repaint to settle, then highlights the hit.<br>- When the app owns scrolling (alternate screen or mouse mode), it highlights without scrolling.<br>- Closing the bar returns to the live tail.<br>If the scroll-and-settle approach proves unreliable within the timebox, the fallback is highlighting hits on the visible screen only, and that's recorded. |
| F13 | **Themes and font.** The 10 terminal palettes can be switched live (`--terminal-theme` plus a TopBar menu stub). The font is the bundled JetBrains Mono, with Ctrl+= / Ctrl+- / Ctrl+0 zoom (8–32, default 13) and a brief size readout. The font size is saved in the app's `state.json`. |
| F14 | **Tests.**<br>- The ported logic tests.<br>- Headless GPUI tests on `MockSource`: attach and first paint, status overlays and relaunch, Ctrl+C copy vs SIGINT, paste normalisation and cap, selection rejoin, link click recorded, search jump on mock history, live pill, zoom, file drop.<br>- One opt-in live smoke on `ScratchSource`: create, type, paste, scroll, search, close, then confirm the sweep leaves 0 panes. It isn't part of `cargo test`.<br>- Screenshots: dark and light focus view with mock content, a selection, the search bar, and the live pill. |
| F15 | **Perf** (release, `ScratchSource`, the spike's high-resolution injector reused as an opt-in `--perf typing` mode):<br>- keystroke-to-paint latency in the full app with the rail live<br>- memory with the rail and 4 Scratch panes open<br>- frame time while scrolling a 20k-line history and while search highlighting<br>Compared against the spike's 40.8 / 53.3 ms baseline. The herdr patches aren't involved; this is live stock herdr. |

## Scope

**In:** F1 to F15.

**Out:**
- grid view
- DriveBanner and the other pane banners and overlays (they come with the dialogs and banners surface)
- transfer
- the agent update hint
- recovery
- attention toasts
- the latency probe's IPC shape
- real Keitora sessions: we only ever drive Scratch panes

## Risks

- **Selection follows text (S1)** is the hardest xterm behaviour. It's a stretch goal with a recorded
  fallback.
- **Search scroll-and-settle** depends on herdr repaints. It has a timeboxed fallback (F12).
- **GPUI clipboard image support** on Windows is unknown. Check it first. If it's missing, read the image
  with `windows-sys` through the clipboard API directly, or record a gap.
- **OS openers** in an auto-advancing run could open browsers or files on the user's machine. Opening is
  recorded under the mock source and in tests, and only an explicit interactive `scratch` run really
  opens anything.
- **Scratch panes on the live server.** Every spike guard applies, plus the 4-pane cap and the sweep on
  exit and startup.

## Revisions after the refine pass (binding; these replace the sections above where they conflict)

### Split
- **G0.** This work is split in two.
  - **0085a (this branch):** the terminal crate, the source seam, the focus shell, input and clipboard,
    the live-tail pill, and the ports of `termFit`, `paneStatus`, `terminalPaste`, `terminalClipboard`,
    `terminalFileDrop`, `bufferText` (the row-reader foundation) and `liveTail`.
  - **0085b (next workflow):** selection and copy, links, search, and the full perf measurement.
  - Selection following text on scroll (S1) is **cut**. The fallback clears the selection when the rows
    under it change.

### Safety (live herdr server)
- **G1. Owned panes.**
  - `keitora-terminal` keeps an `OwnedPanes` set. It is filled only from the ledger's `Created` record
    of a create this process made.
  - Every call that takes a pane id or terminal id checks the set first and returns `Refused` for
    anything else. That covers `pane read`, `pane get`, `pane close` and `terminal session control`.
  - The first-word allowlist is replaced with an **exact list of argv shapes**:
    - `status server --json`
    - `workspace create --cwd <p>`
    - `pane list`
    - `pane close <owned>`
    - `pane read <owned> --source visible|recent --format ansi|text [--lines N]`
    - `pane get <owned>`
    - `terminal session control <owned-terminal> --takeover --cols C --rows R`
    - `--help`
  - Each shape is unit-tested, including refusal of a foreign id and of every other shape.
  - `pane read` uses a raw-output runner (not JSON). `pane get` reads `/result/pane/scroll/offset_from_bottom`.
- **G2. The sweep and its root.**
  - The app's scratch root is `%TEMP%\keitora-gpui-poc\scratch\`, with `ledger.jsonl` inside.
  - The sweep **skips runs whose PID is still alive** and whose image is `keitora-gpui.exe`, so a second
    instance or a smoke run never closes another instance's panes.
  - Pane cwds use a **counter that only goes up** within a run, never the lane index, so each cwd is used
    once.
- **G3. Creating and evicting panes.**
  - Creates go through a **single serial queue**, and the 4-pane cap counts creates still in flight.
  - To evict a pane, drop its receiver and guard. Never close a pane while its create is still running.
- **G4. Live runs.**
  - Automated runs use `--terminals mock` by default.
  - **One** guarded live smoke and **one** latency run (500 keys × 3) on Scratch panes are allowed,
    after G1–G3 are in place and unit-tested, and only when the machine is quiet. This is the footing
    the spike ran on.
  - `--screenshot` with `--terminals scratch` is a **CLI error**, because the cmd prompt shows `%TEMP%`
    and so the username.
  - Mock frames use only `C:\Users\x\…` paths.
- **G5. Opening links.**
  - An `Opener` trait records by default. The **real** opener is used only for a plain shown-window run
    with `--terminals scratch` and no driver, perf, smoke or screenshot flag.
  - Web links pass only the normalised http(s) URL from the ported classifier.
  - File links resolve against the **Scratch pane's own cwd** in scratch mode, and against a temp-dir
    fixture in tests, never against mock worktree paths.
  - This belongs to 0085b.
- **G6. No renames.** Panes are not renamed in herdr; there's no "scratch" label call. "Launch / Launch
  fresh / Start fresh" means recreating the cmd Scratch pane. It **never types an agent CLI** into a
  pane.

### Architecture
- **G7. Views.**
  - A `FocusShell` root owns `Entity<RailView>`, the TopBar and up to 4 `Entity<TerminalPane>`.
  - The visible pane is drawn with `AnyView::cached`, so the rail's pulses never reshape the terminal
    and terminal frames never redraw the rail.
  - `TerminalPane` keeps a **cache of shaped lines per row**, keyed by the row's content hash, font size
    and theme.
  - One Controller, pump task and guard per pane.
  - Hidden panes keep parsing without notifying the view.
- **G8. Row reader.**
  - A `RowReader` trait (`rows()`, `cells(row)`, `wrapped(row)`) has two implementations: one over the
    alacritty grid and one over fixtures that mirror the TS `fakeBuffer`.
  - herdr repaints with cursor positioning, so wrap flags are mostly unset. The fill heuristics
    (`isFilled`, `wrapsWideGlyphAfter`) carry the behaviour, as they do in TS.
  - The 0085b ports of `selectionText`, `terminalLinks` and `historySearch` sit on top of this trait.
  - Search columns are **grid cell columns** (a wide glyph counts as 2). The Rust `regex` crate has no
    lookaround, so JS-specific cases are adapted, not ported 1:1.
- **G9. Image paste uses GPUI's native clipboard**, which reads images on Windows (PNG, GIF, JPG and SVG
  as-is, `CF_DIB` as BMP).
  - The image is saved **in its own format**, with a sanitised extension, as
    `%TEMP%\keitora-gpui-poc\clip\paste-<hex>.<ext>`.
  - On startup, files older than 24 h are removed, and the folder is capped at 50 files.
  - `ClipboardItem::text()` falls back to file paths, so a file copy pastes as text.

### Tests
- **G10. `MockSource`.**
  - It emits herdr-style full repaints with no wrap flags.
  - It models `scroll_offset` and `terminal.scroll` over a history window.
  - Test code pushes frames into the same async channel. No `std::thread` is used, so
    `run_until_parked` stays deterministic.
- **G11. Testable hit-testing.**
  - `Metrics` (cell width and height) is injectable, and a pure `cell_at(point, origin, metrics)` is
    unit-tested. GPUI tests fix the cell size, because `NoopTextSystem` can't measure text.
  - Guard against a zero advance, which would otherwise divide by zero.

### Clarifications
- **G12.** "Worktree missing" comes from the mock's state, never from the filesystem.
- **G13.** `HerdrTarget` is kept only as the live target, with no isolated paths.
- **G14.** Font-size persistence follows `Options::persists`, so tests and screenshots never write
  `state.json`.
- **G15. Themes.**
  - The 10 palettes are ported as data, selected with `--terminal-theme`; there is no menu.
  - `terminalLinks` has 65 test cases, which belong to 0085b.
  - `terminalThemes` and `fontSize` have no TS tests, so they get new Rust tests.
- **G16.** The "↩ reattached" pill can only happen under the mock source, because eviction closes the
  Scratch pane. Test it on the mock.

### Added by the user (2026-11-28): the patched herdr inside the POC
- **G17. `--terminals isolated-patched`.**
  - **The server.** The app starts and owns a private herdr server, using the patched binary with
    `KEITORA_PERF_INPUT_RENDER=1`, `KEITORA_PERF_INTERACTIVE=1` and `KEITORA_PERF_TIMER=1` passed as
    server-only variables. It runs in a fresh scratch home, `%TEMP%\keitora-gpui-perf\kgp-<run id>`.
  - **Safety.** It reuses the isolated-server protocol that passed every check in 0083:
    - identity checks on the live server (PID and start time) before and after
    - targeted shared-state checks
    - pipe probes with `WaitNamedPipeW`
    - the server created suspended, assigned to its own Job, then resumed
    - marker PID equals the child's PID, and `detached_server_daemon` is false
    - teardown only through `TerminateJobObject`, never `herdr server stop`

    The isolated guard code is ported from `spikes/gpui-term/core/src/isolated/` into `keitora-terminal`
    behind this mode, with its tests. G13 still holds for the live target.
  - **Panes.** `ScratchSource` aims at that server, with every G1–G3 rule unchanged.
  - **Failure.** If any guard fails, the app shows an error state for the stage, tears the server down,
    and never falls back to the live server on its own.
  - **Binary location.** `--herdr-patched-bin <path>`, default
    `%LOCALAPPDATA%\keitora-gpui-poc\herdr-patched\herdr.exe`, with the bundled `conpty\` folder next to
    it. The app refuses the installed herdr path.
- **G18. Rebuilding the binary.** `perf/herdr-patches/build.ps1` rebuilds the patched binary from
  scratch:
  1. Fetch the herdr v0.9.5 source at its tag, and check the commit is `2ecf19a9`.
  2. Apply the three patches.
  3. Fetch Zig 0.16.0 and check its sha256 against `ziglang.org`'s `index.json`.
  4. Build `--release -j 4` into a work folder outside the repo.
  5. Copy the bundled `conpty\` folder from the installed herdr. This is a read-only copy, and the hashes
     are checked.
  6. Install into the default path above.

  The script never touches the installed herdr or `.keitora`, and never adds anything to PATH. It's run
  once in stage 5, after a load check.
- **G19. Stock vs patched inside the POC.**
  - Stage 5 runs the same guarded 500 keys × 3 typing run on `--terminals scratch` (live stock) and on
    `--terminals isolated-patched`, each with the rail live.
  - The results are committed after scrubbing, and they feed the final report's perf analysis.
  - A tester can type in the POC on the patched server, which is the point of the mode.

### 0085a stage order
1. `terminal-crate`: copy the spike core, then add G1, G2, G8, and the ports of `termFit`, `bufferText`,
   `paneStatus`, `terminalPaste`, `terminalClipboard`, `terminalFileDrop`, `liveTail`, the themes and
   `fontSize`, with tests.
2. `source`: `TerminalSource`, `ScratchSource` (G1–G3, `pane read`/`get`) and `MockSource` (G10), with
   safety tests.
3. `focus-shell`: `FocusShell`, TopBar, cached `TerminalPane` with the line cache (G7, G11), status
   overlays, attach with first paint, sizing guards, themes and zoom, screenshots on the mock.
4. `input`: keys, Ctrl+C/V, paste, image paste (G9), IME, file drop, page scroll, wheel, the live-tail
   pill, then the guarded live smoke and latency run (G4).
5. `patched-herdr`: G17–G19. Port the isolated guards, add `isolated-patched` mode and `build.ps1`, build
   the binary once, then run stock against patched in the POC.

## Complexity

**Large.** Superseded by the 0085a stage order above. The original proposal's stages were:
1. `terminal-crate`: the copy, the F7 ports and tests
2. `source`: the seam, scratch additions, the mock, safety tests
3. `focus-shell`: layout, TopBar, pane view, status overlays, attach and first paint, sizing, themes, zoom
4. `input`: keys, clipboard, paste, image paste, IME, file drop, page scroll, wheel
5. `selection-links`
6. `search-live-tail`
7. `perf-parity`
