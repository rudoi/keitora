# 0084 — Rail parity checklist (GPUI against React)

These results use the mock backend, release build, Windows. Raw perf numbers are in
`gpui/results/perf-rail.json`, and screenshots are in `gpui/results/screens/`.

| Feature | Status | Note |
|---|---|---|
| Header: tile, name, health glyph, driven count, live count, subtitle path and age | done | |
| Header: needs-input ring and its pulse, work dot and its pulse | done | |
| Header: dot strip, focused dot, "+N" | done | |
| Header: the tile changes to a chevron on hover and rotates when the group is open | done | the swap is instant (no CSS transition); the focus-visible half waits for screen-reader work |
| Header hover actions: grip, add, ⋯ | done | |
| Lane status block: state colour, attention glow, pulse, stale, brokered | done | |
| Lane: provider glyph, name, health button, task id, status, work dot | done | |
| Lane: folder, shell and diff buttons, drive chip, stage chip, task title, branch, build bar | done | the build bar's width doesn't animate |
| Lane: selected, hover lift, dimmed when terminated or missing | done | |
| Sticky header | done | pinned from the model's heights and the scroll offset, with the pinned fill and lift shadow |
| Marquee for long titles | gap (cut) | long text ends with an ellipsis; animating text needs a GPUI glyph-animation patch |
| Group open animation, hover transitions | gap (cut) | instant |
| Collapse, persistence, Collapse others, Expand all | done | `state.json` holds only the expanded groups |
| Selection, cold project switch, then the pending action runs | done | |
| Project and worktree menus with their enable/disable rules | done | right-click and ⋯; focus returns after the menu closes |
| Transfer and switch-agent actions | partial | the menu items are shown; the mock only records the action |
| Pointer drag, drop line, optimistic order with rollback, latest wins, auto-scroll, Esc | done | |
| Drag polish | partial | a 2 px threshold instead of 4 px; no lift animation, grabbing cursor or hover stand-down |
| Keyboard reorder | done | grip Tab stop; Space/Enter, arrows, Tab, Esc as dnd-kit binds them; bound in one function for an app keymap |
| Drag announcements | gap | the strings wait for screen-reader support |
| Ctrl number hints, Ctrl+1..9 | done | |
| Dock: connected, pending, offline with Restart, the restarting phases | done | |
| Dock: deps line, footer buttons | partial | stubs |
| Empty and loading states | done | |
| Dark and light themes, project hues | done | the 8 named palettes are out of scope |
| Reduced motion | done | a flag, an env var, or the Windows setting |
| Live updates through the changed-group set | done | groups below one that changes height re-render too, because GPUI's view cache keys on position |
| Accessibility labels, screen reader, focus rings | gap | the label logic is ported, but GPUI has no screen-reader support yet |
| The selected lane scrolls into view | done | nearest, clear of the pinned header; smooth unless motion is reduced |
| Attention latch rules | done | derived from the active project's sessions (`attention.ts` and its tests); viewing a worktree clears the badge. Background projects are tracked too (#124; `plans/0105-gpui-app-shell/parity.md`), never counted in the badge |
| Error toasts | gap | failures are written to stderr; toasts arrive with surface 7 |

## Performance (release, 240 Hz display)

| Metric | normal | large (12 × 8) |
|---|---|---|
| Process start → first rail frame (median of 5) | 317 ms | 324 ms |
| Private working set after load | 24.8 MiB | 28.3 MiB (35.5 MiB with all 96 lanes open) |
| Store update per tick, p50 | 0.04 ms | 0.14 ms |
| Draw after a tick, p50 / p95 | 0.37 / 0.9 ms | 0.39 / 1.7 ms (0.55 / 6.1 ms with all groups open) |
| Frame interval during a drag | n/a | p50 4.17 / p95 4.75 ms (keeps up with 240 Hz) |
| Draw cost per drag frame | n/a | p50 1.15 / p95 1.3 / max 2.1 ms |

CPU while pulsing (large scenario, all groups open, 74 pulses in 12 groups):

| Setup | CPU (% of one core) |
|---|---|
| Pulses on, no ticks | 11.3 |
| Reduced motion, no ticks | 2.0 |
| Pulses on, ticks every 250 ms | 14.8 |
| Reduced motion, ticks every 250 ms | 4.7 |

**Why the pulses cost what they do:** each pulsing group re-renders itself at 15 fps. Two follow-ups could
cut this:
- one pulse timer for the whole app, so every pulsing group redraws in the same frame
- moving the work dot to GPUI's SVG scene animation, which pulses without re-rendering the group
