# 013 — S3b: client scrollback, wheel routing and the Windows cursor hold

**BLOCKED until 0085b merges into `gpui-poc`** (the same precondition as 012; 012 must be committed).
Sequential: after 012, before 014. Rules: `000-prompt.md`.

## Goal

The pane owns its scrollback and viewport: local history in `TermModel`, the wheel and page keys routed by
terminal mode, the live pill driven by `display_offset`, and the Windows cursor hold ported client-side.

## Prerequisites

- 012 committed (the pane is fed only through the stream; `Screen` for `TermModel` exists).

## Implementation

Follow `04-pane-switch.md`, S3 sections "Scrollback becomes the client's", "Wheel, page keys and
app-owned scroll" and "Windows cursor hold":
1. `TermModel`: `scrolling_history` 10 000 via `const SCROLLBACK_LINES`; `scroll_display`,
   `scroll_to_live`, `scrolled_back`, `history_len`; `build_snapshot` renders at `display_offset` with
   the cursor only at offset 0 and the damage reuse skipped whenever scrolled back (verify
   `Term::scroll_display` damages the term; if not, force the full rebuild and test it); output while
   scrolled back leaves the view in place; input and scroll-to-live reset it.
2. History from before attach: `reset` replays the Snapshot ANSI (the recent rows scroll into local
   history) then applies the state record; the old `pane read --source recent` seeding replaced.
3. `terminal/src/wheel.rs`: `route_wheel(mode, dir, lines, col, row, mods) -> WheelRoute { Pty, Local,
   None }` with mouse-report encodings (SGR, X10, UTF8, the over-222 drop), alt-screen arrows
   (`ESC O`/`ESC [` by `APP_CURSOR`), local otherwise; `on_scroll` keeps its guards and routes through it;
   page keys and End as specified (alt-screen Page keys are sent to the app).
4. `terminal/src/cursor_hold.rs`, `#[cfg(windows)]` at the declaration: the line-for-line port of the
   fork's `CursorPositionSettleState` with an injected `now`, the same constants (20 ms, 100 ms), the
   fork's unit tests ported with the same expectations, the printable same-row fast path, and
   `TermModel::cursor_hold_deadline()` with one replaceable timer in the pane. Selection and links keep
   using grid coordinates. A resize settles the held cursor immediately.
5. Tests: `route_wheel` for every branch, both mouse encodings, UTF8 overflow drop and Shift/Alt bits;
   scrolled-back rendering (cursor hidden, correct rows, full rebuild); `scroll_display` bounds; new
   output while scrolled back; reset after Snapshot resets `display_offset`; the cursor-hold tests
   (ported) plus the fast-path and resize-settle cases; the memory note: a test or measurement recording
   the model's heap with `SCROLLBACK_LINES` full on several panes is **reported**, and the constant lowered
   only if it matters.

## Validation

At the repo root, after the tasklist check:
```powershell
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-terminal -p keitora-gpui --all-targets
```
Expected: all pass, no warnings; the ported cursor-hold tests pass on Windows and the module is absent
elsewhere (`cargo check -j 4 -p keitora-terminal --target x86_64-unknown-linux-gnu` only if that target is
installed; otherwise note that it was not checked). If `keitora-gpui` tests are too heavy, run
`-p keitora-terminal` plus `cargo check -j 4 -p keitora-gpui` and state it. Cursor-flicker tuning against
real ConPTY is **owed** to the live smoke; record it, do not run against the live server.

## Commit

```
feat(gpui): own terminal scrollback and route the wheel by terminal mode, with the cursor hold on Windows

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
