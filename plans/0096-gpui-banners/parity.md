# 0096 — Banner and overlay parity (GPUI against React)

React: `RecoveryBanner.tsx`, `UpdateBanner.tsx`, `AgentUpdateBanner.tsx`, `PerfOverlay.tsx`,
`KeybindingHelp.tsx`. GPUI: `gpui/app/src/banners.rs`, `updates.rs`, `perf_overlay.rs`,
`perf_lease.rs`, `help.rs`, `keymap.rs`, `focus/app_overlays.rs`, over `keitora_ui_model::{updates,
agent_updates, recovery, perf, keymap}`.

## Screenshots

`--demo <surface>:<variant>` (`cli.rs`, set up by `demo.rs` through the mock's hooks and the app's
stores, applied by `screenshot.rs`). Every capture is `--scenario normal --view focus --width 1280
--height 800 --theme {dark,light}`, on the mock backend, under reduced motion. 13 demos × 2 themes
= 26 files in `gpui/results/screens/<surface>-<variant>-<theme>.png`. Each demo also runs headless
as a test (`focus/tests/demos.rs`).

| `--demo` | Files |
|---|---|
| `banner:update` | `banner-update-{dark,light}.png` |
| `banner:update-busy` | `banner-update-busy-{dark,light}.png` |
| `banner:update-error` | `banner-update-error-{dark,light}.png` |
| `banner:agent` | `banner-agent-{dark,light}.png` |
| `banner:agent-guidance` | `banner-agent-guidance-{dark,light}.png` |
| `banner:agent-outcome` | `banner-agent-outcome-{dark,light}.png` |
| `banner:recovery` | `banner-recovery-{dark,light}.png` |
| `banner:recovery-paused` | `banner-recovery-paused-{dark,light}.png` |
| `banner:recovery-headroom` | `banner-recovery-headroom-{dark,light}.png` |
| `banner:stack` | `banner-stack-{dark,light}.png` |
| `perf:open` | `perf-open-{dark,light}.png` |
| `perf:expanded` | `perf-expanded-{dark,light}.png` |
| `help:open` | `help-open-{dark,light}.png` |

## Checks only a screenshot can make

Each was looked at in both themes.

| Check | Capture | Verdict |
|---|---|---|
| Sparklines stroke in the cell colour at 64×18, CPU floor | `perf:expanded` | pass: CPU in the accent green, Mem in the yellow, low for the idle pinned rows (scaled to the 5 % floor, not to their own peak); none in process rows |
| Bars, badges, the IO `—`, `resolving…` | `perf:expanded` | pass: 2 px share bars under each metric, the uppercase `INFERRED` badge in `warn` on the expanded worktree's path-attributed process, `—` for Keitora and herdr's idle IO, `resolving…` beside the unresolved worktree |
| The fixed head (title, machine stats, column header) | `perf:open` | pass, as the recorded departure below |
| Backdrop colour with the blur skipped | `help:open` | pass: the body dims under `rgba(10,12,16,.62)`, unblurred |
| Chips, the `Ctrl 1 – 9` row, row order | `help:open` | pass: chips per key, `Ctrl` `1` – `9` as one row, rows in table order, the `Press ? or Esc to close` footer |
| Solid Paused style (`busy` fill, `on_accent` text, outlined buttons) | `banner:recovery-paused` | pass: solid `warn`, `#151205` semibold text and an outlined `Resume now`, in both themes (React keeps `--on-accent` dark in light too) |
| Error tone, Retry | `banner:update-error` | pass: urgent tint and edge, `Retry` outlined in urgent. The message is the mock's own failure text |
| Guidance chip and copy button | `banner:agent-guidance` | pass: note, mono chip, copy icon; `update` dimmed (no command) |
| Strip order | `banner:stack` | pass: recovery over the update; the agent row hidden under the update banner |
| The static spinner glyph (reduced motion) | `banner:update-busy`, `banner:recovery` | pass: the arc drawn still, `Downloading 50%…` and `1 / 3` |

### Found and fixed while looking

- **The banners never showed.** The shell drew the stack as a cached view with only `w_full`, and a
  cached view is laid out at the style its parent gives it, not at its content (gpui-fast lays the
  view's root out from the cached style alone). Every strip got zero height and was painted under the
  body. The headless tests found the strips by id (their bounds overflow), so nothing failed. The
  stack now measures its strips each time it renders and emits `Resized` when the height changes; the
  shell lays the cached view out at that height. The change lands a frame after the strips change
  (the first frame paints them at the old height). Tests: `the_strips_push_the_body_down_and_dismissing_brings_it_back`,
  `stacked_strips_all_sit_above_the_body`; the typing render-count test still passes.
- **`perf:expanded` showed no badge.** The demo expanded the first worktree, which has no
  path-attributed process. It now expands the first project's first worktree that has one (falling
  back to the first), so the badge check has something to look at.

## Departures (recorded)

| Departure | Why | Until |
|---|---|---|
| **Fixed perf head**: the title, machine stats and column header sit outside the scrolling rows; React scrolls the head away and keeps only the column header sticky | GPUI has no `position: sticky`; a header tracking the scroll offset by hand isn't worth it. Costs ~50 px of rows at max height and keeps ✕ reachable | — |
| **Help takes the keyboard**; React leaves focus where it is and catches `Esc` on the window | GPUI routes keys through focus. Focus returns to the remembered handle when it's still live inside the shell, else to the shell | — |
| **No backdrop blur** (React: 2 px) | GPUI has no backdrop filter; the colour alone is drawn | a GPUI blur |
| **`name_cmp` for `Intl.Collator`** (default options: case-insensitive first, lowercase first on ties, not numeric) | no ICU collation in the app; tested against the cases the overlay sorts | — |
| **`inferred` badge colour**: `RailTheme.busy` stands for React's `--warn` | the rail theme has no `warn`; `busy` is the same amber | a theme `warn` token |
| **Chevrons rotate instantly** (React: 120 ms) | a transition on every expand isn't worth an animation per row | — |
| **The recovery count isn't in tabular numbers** | GPUI text has no `font-variant-numeric` | — |
| **Paused style checked by its drawn style accessor**, not by pixels, in the tests | the test window has no pixels; the screenshot covers the look | — |
| **Restart after an update** (was a recorded no-op): the outcome row's Restart now restarts — the backend's restart event marks each session and the pane overlay store restarts the shown running ones and offers it on the rest; the toast is React's `Restarting {n} {cli} sessions` | — | — |
| **Toast kinds**: `Copied` is success, the restart toasts info, failures error (React draws every dispatcher toast urgent-red) | the toasts task's deliberate departure, kept | — |
| **No copy-failure toast** (React: `Could not copy: …`) | GPUI's clipboard write can't fail, so there's nothing to report | — |
| **A busy banner re-renders its cached view per frame while the spinner turns** (not under reduced motion) | the spinner is a `with_animation` rotation; the render-budget task's sprite approach hasn't landed. The render-count tests use non-busy banners | the render-budget task |
| **The banner stack's height follows a frame late** | the cached stack is laid out at its last measured height (above) | — |

## Info-only perf measurements

Owed to the quality pass: the perf overlay open in `large` (draw time per sample, idle CPU while
open), and one typing-suite run with a banner showing and the perf overlay open (the keystroke
numbers should match the plain run, as the render-count tests predict). Not gated.
