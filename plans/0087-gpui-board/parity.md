# 0087 — Board parity (GPUI against React) and performance

| Feature | Status | Note |
|---|---|---|
| Board/Focus switch, Grid inert, view kept per project for the session | done | |
| Header: title, inline error, "show done" (saved), "+ New" | done | "+ New" is a stub |
| Open lane, scrolling worktree rows, collapsible Done lane, selection, Claim actor | done | |
| Inspector | gap | out of scope |
| Card states, badges, priority bar, tags with "+N"; buttons don't start a drag | done | the caret and Release are added on hover (Release keeps its space), not faded in |
| Compact cards, ready pulse, fly-in, reduced motion | partial | the fly-in fade is linear, not eased |
| Rows as cached entities; row flash; dimmed offline rows | done | 0 re-renders of untouched rows across 600 updates |
| Drag overlay | partial | no 1.5° tilt, because GPUI has no element transforms; the 1.02 scale is applied to sizes; width comes from the content |
| Drop targets, decision chips, hover, drop rules, snap back, ignoring a repeat dispatch | done | the whole Open column is a target, header included |
| Drag activation and collision | partial | 2 px threshold instead of 6 px; pointer hit instead of dnd-kit's overlap |
| Drag cancel paths, auto-scroll | done | |
| Rows repaint only when they change during a drag | partial | the board notifies only the rows it should, but GPUI redraws the whole window on every pointer move (`refresh()` bypasses cached views); cards were made cheap instead |
| Keyboard drag, screen-reader announcements | gap | the dispatch menu covers keyboard dispatch |
| Dispatch menu: order, separators, offline disabled, blocked note, Release, `d` (ignored in the filter field) | done | |
| Tag filter: popover, search, checkboxes, empty state, Clear, pruning, filtered count | partial | the checkboxes use gpui-component's style |
| Dispatch rules, ported tests, store, hosting, no focus theft, project stamp, notice line | done | `decide_lane` is stricter than the TS |

## Performance (release, `large` scenario: 200 tasks, 12 worktrees; median of 5)

After the card render pass, against the build before it, five runs of each interleaved on
the same machine (the earlier recording, kept in the results file as `before`, ran on a
slower day: 25.6 ms for a whole-window redraw):

| Metric | Before | After |
|---|---|---|
| Whole-window redraw (every drag move, every focus change) | 17.7 ms | **8.1 ms** |
| Redraw: roots only / one row / Open lane | 1.0 / 1.57 / 3.9 ms | 0.8 / 1.03 / 2.0 ms |
| Frame interval during a drag, p50 / p95 | 19.6 / 24.9 ms (about 51 fps) | **10.4 / 14.1 ms (about 96 fps)** |
| One drag move's draw, p50 | 19.2 ms | 9.7 ms |
| A move with only the board's own notifications | 1.3 ms | 1.1 ms |
| Dispatch menu, open + draw / close + draw | 22.1 / 6.1 ms | 10.4 / 3.1 ms |
| Tag filter: open + draw / one key + draw | 21.1 / 5.1 ms | 12.5 / 3.6 ms |
| `TasksChanged`: store / draw, p50 | 0.27 / 5.3 ms | 0.20 / 2.6 ms; 1.0 row re-rendered per update, plus the Open lane |
| Process start → first board frame | 413 ms | 399 ms |
| Private working set after settling | 51.9 MiB | 42.4 MiB |

**The rail inside the shell, before and after the fix in this branch** (focus view, release, large scenario, all
groups open, 250 ms ticks):

| | Before | After |
|---|---|---|
| CPU | 29.4% | 16.4% |
| Groups rendered per tick | 12 | 4.9 |
| Draw after a tick, p50 | 12.0 ms | 2.2 ms |

Raw numbers are in `gpui/results/perf-board.json` (after, the same-session baseline, and the
earlier recording) and `gpui/results/perf-shell-rail.json`.
