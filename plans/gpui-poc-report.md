# gpui-poc — final report

This is the local trunk `gpui-poc`. It was never pushed. Every number below comes from a Windows 11 machine
with 32 logical CPUs, an RTX 4090 and a 240 Hz display, using release builds and medians of several runs
unless noted. Committed results are scrubbed of real names and paths and live under `gpui/results/` and
`spikes/gpui-term/results/`.

## 1. What was built

| Item | Where | Status |
|---|---|---|
| GPUI spike: terminal panes over the running herdr, with measurements | `spikes/gpui-term`, `plans/0082-gpui-spike*` | done (perf harness, kept frozen) |
| herdr round trip: where the time goes, and three patches | `plans/0083-herdr-roundtrip*`, `perf/herdr-patches/` | done |
| Rail with project groups, on a mock backend | `gpui/model`, `gpui/backend`, `gpui/app` | done ([parity](0084-gpui-rail/parity.md)) |
| Focus view and terminal pane: input, clipboard, scratch and isolated-patched sources | `gpui/terminal`, `gpui/app/src/focus` | done ([0085 plan](0085-gpui-focus.md)) |
| Selection, links and search in the terminal | same | done ([parity](0085b-gpui-selection-links-search/parity.md)) |
| Board on the mock backend | `gpui/app/src/board` | done ([parity](0087-gpui-board/parity.md)) |
| Diff viewer, settings, dialogs, toasts and overlays, the full keymap | `plans/gpui-poc-roadmap.md` | documented only |

**Tests:** `keitora-ui-model` 403, `keitora-ui-backend` 78, `keitora-terminal` 613, `keitora-gpui` 355. Root
`cargo test --workspace` is green.

## 2. Performance analysis

### 2.1 Keystroke latency: where the time goes

The path is: keystroke → herdr → ConPTY → the echo coming back → a herdr Frame → the GPUI model → paint.

| Hop | Stock herdr, live server | Patched herdr, private server |
|---|---|---|
| Client → herdr socket (the CLI control process) | ~0.05 ms | ~0.05 ms |
| herdr handles the input | ~0.02 ms | ~0.02 ms |
| Write to ConPTY | ~0.05 ms | ~0.05 ms |
| **ConPTY echo** (also measured with herdr out of the path: 0.075–0.088 ms p50) | **~0.06 ms** | ~0.06 ms |
| **Waiting for herdr's render gate** | **~20–33 ms** | **~0.5–0.7 ms** |
| Frame → client | ~0.1 ms | ~0.1 ms |
| **GPUI: Frame read → painted** (layout, shaping, paint, then up to one vsync) | ~6.5–7.4 ms | ~6.5 ms |

**Root cause.** herdr allows one render per 16 ms window (`MIN_RENDER_INTERVAL`), and three things keep
restarting that window:
1. **The keystroke itself.** Every keystroke from a `terminal session control` client triggers a render whose
   frame is identical and gets skipped, but it still restarts the 16 ms window. This happens once for each
   attached client.
2. **Busy panes on the same server.** Their output keeps restarting the shared window too.
3. **Windows timer rounding.** herdr's sleeps round up to the 15.6 ms Windows tick, because herdr never calls
   `timeBeginPeriod`. Since Windows 10 2004 the timer resolution is per process, so another program raising
   it doesn't help herdr.

**Side finding.** herdr already has a fast "interactive input" allowance, but only its own shell client gets
it.

**Stock herdr is bimodal under load.** Each freshly started loaded server settled into either a slow mode
(~21–24 ms) or a fast mode (~1.3 ms) and kept it. 3 of 5 isolated test servers were slow. The live server sits
in the slow mode at ~34 ms. The root cause of the two modes is not established yet; the other worktree is
investigating it.

**The three patches** (in `perf/herdr-patches/`; switched by env vars; run only on private servers):
- **H1:** control-client input returns `scroll_changed` instead of forcing a full render.
- **H2:** `note_interactive_input` for panes attached to the terminal.
- **H3:** `timeBeginPeriod(1)` and an opt-out of power-throttling timer resolution.

Measured on isolated servers (stdin → glyph Frame, ms, p50 / p95):

| Config | Idle | With 3 busy panes |
|---|---|---|
| Stock | 0.8 / 28.6 | 23.4 / 31.2 |
| H1 only | 0.8 / 28.3 | 0.9 / 28.0 |
| H2 only | 0.9 / 1.8 | 1.0 / 1.4 |
| H1 + H3 | 0.7 / 1.1 | 0.7 / 4.0 |
| **H1 + H2 + H3** | **0.7 / 1.0** | **0.9 / 1.2** |

- **H3** also cuts the cursor-follow frame from ~28 ms to ~22 ms.
- **The cursor hold remains.** herdr holds the cursor 20 ms after each character on Windows, and 100 ms when it
  jumps, for example at a line wrap. It now trails the glyph by ~22 ms (~98 ms at line wraps). It never delays
  the glyph itself.
- **CPU:** H2 alone adds ~1.5–2 points of one core while typing. With all three patches, CPU stays at the
  stock level.

**End to end in the POC app** (rail live, 500 keys × 3, keystroke → painted, ms):

| | p50 | p95 |
|---|---|---|
| Spike, live stock herdr | 40.8 | 53.3 |
| POC focus view, live stock herdr (`--terminals scratch`) | 42.3 | 53.7 |
| POC, patched private server (`--terminals isolated-patched`) | 8.2 | 10.4 |
| POC, patched, after the paint-path work | **7.5** | **9.4** |
| POC, patched, with 3 busy panes on that server | 9.8 | 12.0 |

**Conclusion.** About 80% of today's typing latency is herdr's render gate, not the UI. With herdr patched, the
GPUI UI becomes the main cost: ~6.5 ms of layout, paint and vsync wait on a 240 Hz display.

### 2.2 Terminal pane interactions (release, patched private server)

| Metric | Value |
|---|---|
| Drag-select, from pointer move to paint, p50 / p95 | 8.2 / 9.4 ms |
| Search step to the selected hit (includes the 40 ms settle and herdr's scroll repaint) | 127–137 ms |
| First search, including the 150 ms debounce | 362 ms |

### 2.3 Rail (mock backend, release)

| Metric | normal | large (12 projects × 8 worktrees) |
|---|---|---|
| Process start → first rail frame | 317 ms | 324 ms |
| Private working set | 24.8 MiB | 28.3 MiB (35.5 with every lane open) |
| Store update per tick, p50 | 0.04 ms | 0.14 ms |
| Draw after a tick, p50 / p95 | 0.37 / 0.9 ms | 0.39 / 1.7 ms |
| Frame interval during a group drag | — | p50 4.17 ms (keeps up with 240 Hz), drag-frame CPU ~1.2 ms |

**Pulse animations** (74 pulses in the large scenario): 11–17% of one core with pulses on, 1.6–2% with
reduced motion. Each pulsing group re-renders at 15 fps.

**A regression, found and fixed.** When the rail sat inside the focus shell as a cached view, every rail
re-render (including every pulse frame) re-rendered every group. Drawing the rail uncached in the shell, so the
groups keep their own caches, fixed it:

| Rail in the shell (large, 250 ms ticks) | CPU | Groups per tick | Draw after a tick, p50 |
|---|---|---|---|
| Before the fix | 29.4% | 12 | 12.0 ms |
| After the fix | 16.4% | 4.9 | 2.2 ms |

### 2.4 Board (mock backend, release; 200 tasks across 12 worktrees)

| Metric | Before the card pass | After |
|---|---|---|
| Whole-window redraw | 17.7 ms | **8.1 ms** |
| Frame interval during a card drag, p50 / p95 | 19.6 / 24.9 ms (~51 fps) | **10.4 / 14.1 ms (~96 fps)** |
| Dispatch menu, open + draw | 22.1 ms | 10.4 ms |
| Tag filter, open / one key | 21.1 / 5.1 ms | 12.5 / 3.6 ms |
| Draw after a task change | 5.3 ms | 2.6 ms (one row plus the Open lane re-render) |
| Process start → first board frame | 413 ms | 399 ms |
| Private working set | 51.9 MiB | 42.4 MiB |

**Why the card pass mattered.** In gpui-pre 0.3.14, `Window::refresh()` skips the cached-view reuse path, and
GPUI calls it on every pointer move during a drag and on every focus change. So every card re-rendered on every
move, whatever the app asked it to. The fix was to make cards cheap:
- precomputed card view-models (shared strings, colours resolved once)
- about 11 elements per card instead of about 24
- lane widths cached per data change
- pointer-comparison change detection instead of deep comparisons

### 2.5 Against the Tauri/React app

From the spike (`plans/0082-gpui-spike/findings.md`):
- **Memory:** a GPUI app with 4 terminal panes used 31 MB private working set, against Keitora's 206 MB
  (14 panes). WebView2 was 84% of Keitora's total.
- **Typing:** with both on stock herdr, typing latency is dominated by herdr. Keitora's own probe numbers were
  never collected, so the webview's share of typing latency is still unmeasured.

## 3. Findings beyond performance

1. **herdr drops terminal modes from its Frames.** ConPTY passes all of these through, but herdr re-renders into
   Frames and loses them, so no Frames client sees them:
   - alternate screen and mouse modes (`?1000/1002/1006`)
   - bracketed paste (`?2004`)
   - application cursor keys (`?1`)
   - alternate scroll (`?1007`)
   - OSC 8 hyperlinks

   This was confirmed together with the other worktree's byte-stream recordings. **Consequence:** an app that
   owns scrolling is never detected, and herdr turns scroll requests into arrow keys sent to that app. **The
   current React Keitora very likely has the same exposure.** The byte-stream fork in the other worktree would
   carry the modes through.
2. **"Isolated" herdr on Windows.** herdr sets `HERDR_SOCKET_PATH` in every pane, and that wins over `XDG_*`.
   That is how the old dev launcher reached the real server. The isolation recipe (strip all `HERDR_*`,
   separate XDG home, server created suspended in a Job, marker PID matches the child, live identity checked
   before and after, teardown via the Job only) held for every run in this work.
3. **Safety rules for automated runs.** Owned-pane checks, exact herdr command shapes, a serial pane-create
   queue with a cap, and a link opener that fails closed (`RunMode`) were all added after review found gaps.
   The live server's PID, start time and pane list were unchanged after every guarded run.

## 4. Ergonomics (from `spikes/gpui-term/FRICTION.md` and `gpui/FRICTION.md`)

**Worse than React and Tauri:**
- **Learning:** GPUI is learned by reading its source; the docs are thin.
- **Feedback loop:** rebuilding after a UI change takes ~4–6 s and restarts the app, against Vite's sub-second
  hot reload. A first GPUI build takes 100–200 s.
- **Rendering model:** caching is all or nothing per view. A refresh bypasses caches, cached views must have a
  definite size, and a view moving or changing height invalidates its cache. Performance needs deliberate
  entity design.
- **Input traps:** the window root binds Tab, Shift+Tab and Ctrl+C. Windows delivers typed keys twice unless
  text goes only through the input handler. The Input component swallows arrow keys. Background windows are
  throttled to 30 fps.
- **Gaps:** no element transforms (rotate or scale), no headless renderer on Windows (screenshots need a hidden
  real window), no screen-reader support yet, and serde_json `preserve_order` turned on for the whole
  workspace.

**Better:**
- One language, and no serialisation or IPC between the backend and the UI.
- Small custom elements, precise control of the keyboard and IME, and deterministic headless tests.
- An app of about 21 MB with no runtime.
- Memory of roughly 25–55 MiB against hundreds for WebView2.

## 5. Recommendations

1. **Upstream the herdr patches.** Offer H1 + H2 and H3 as two separate PRs to herdr. They cut typing latency
   about 5× for every herdr client, including today's React Keitora, with or without a GPUI port. Shipping a
   patched herdr inside Keitora is a separate decision for you.
2. **Fix or work around the dropped modes.** Whatever the UI, the search-jump and scroll paths must not send
   scrolls to full-screen apps. The other worktree's byte-stream plan fixes this at the source.
3. **A GPUI port is viable on performance and memory.** The ported surfaces match or beat the targets: ~8 ms
   keystroke-to-paint with patched herdr, 96–240 fps interactions, and 25–55 MiB. The real cost is engineering:
   about 4 of the 8 surfaces are done, and the rest (diff, settings, dialogs, the keymap, the updater, packaging
   and signing, wiring the real backend, accessibility) is still to come. GPUI also needs deliberate render
   design.
4. **Still owed:** Keitora's own `KEITORA_LATENCY_PROBE` numbers, for a fair UI-to-UI comparison; macOS runs;
   and the cursor-hold fast path.
