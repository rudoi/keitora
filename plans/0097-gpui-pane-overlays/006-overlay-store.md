# 006 — app: the pane overlay store and transfer routing

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §6 and the routing half of §7: `gpui/app/src/pane_overlay_store.rs` (a global entity;
`init(backend, clock, cx)` beside `updates::init` in `main.rs` and in every test rig that calls
`updates::init`), its events, `begin`, `cancel`, effects, backstops, pane facts, reads and the `reads()`
counter. `rail.rs` `run_action` selects the lane, then calls `begin` (with a fallback when the global is
absent).

## Implementation
`/tdd` with the store tests listed in §12 (a TestAppContext, the mock and its script driver on the
manual timer), red first. The backstop test advances the executor clock by `RESTARTING_BACKSTOP`.

## Validation
`cargo test -j 4 -p keitora-gpui pane_overlay_store` and the rail tests; clippy (both feature sets).

## Commit
`feat(gpui): add the pane overlay store and route transfers through it`
