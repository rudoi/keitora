# 014 — S4: selection, search and live tail on local history

**BLOCKED until 0085b merges into `gpui-poc`** (and 013 must be committed). Sequential: after 013.
Rules: `000-prompt.md`.

## Goal

Selection, search and the live pill work on the model's own history; the herdr-owned scroll machinery
that 0085b built is deleted. Deeper history is fetched lazily.

## Prerequisites

- 013 committed. Re-find the symbols in the deletion table of `04-pane-switch.md` by name; if 0085b's
  merge changed one, update the table in the plan first.

## Implementation

Follow `04-pane-switch.md`, "S4" and "What gets deleted, simplified and kept":
1. Selection points become absolute grid rows (history first); output never clears a selection; only a
   resize, `reset` or typing does.
2. Search: `history_search.rs` keeps `find_in_lines`, `Match`, `step_index`, `reanchor_index`,
   `target_offset`, `match_cells_on`; its line source becomes the model's rows joined while
   `RowReader::wrapped`, with row start offsets to map a match back to `(row, col)`; jumping calls
   `scroll_display`; the `app_owns_scroll` guard stays.
3. Live tail: the pill is `scrolled_back()`; click, End or input calls `scroll_to_live()`; no `pane get`
   polling.
4. History window and archive (`04-pane-switch.md`, "The history window is a setting", "The archive",
   "History beyond the window"): read `terminal.snapshot_history_rows` (default 500) at pane open and pass
   it to `ByteStream::connect`; `HistoryArchive` above the model, filled by `Screen::history`, cleared on
   `reset` and `Resize`; rendering and scroll over archive plus model; one `PaneRows` row reader for
   selection, search, copy and links; scrolling to the top of the archive, or a search running past it,
   sends `Out::FetchHistory { before_row, rows }`. Needs `Out::FetchHistory`, `Screen::history` and the
   unasked fill in `keitora-stream` (add them here if 010 left them out) and the fork's
   `StreamHistoryRequest`/`StreamHistoryChunk` path from the fork stages.
5. Delete exactly the rows of the table (own-scroll accounting, `align_shift`, `frame_origin`,
   `read_history`, the `terminal.scroll` path, live-tail polling, `ScrollQueue`, seq/gap/superseded) with
   their tests, keeping the listed survivors; update `gpui/FRICTION.md` if anything surprising was found.
6. Tests: selection stability while the view scrolls and while output scrolls; copy rejoin across wrapped
   rows from local history; search over wrapped logical lines, match-to-cell mapping, jump anchoring and
   re-anchor after output; the alt-screen guard; the history flow through `MemServer` (window
   chunks fill the archive after the Snapshot; a scroll-to-top fetch prepends a chunk and the view stays
   where it is; a selection and a search that span the archive/model seam; a `Resize` clears the
   archive); the pill state machine; and a check that the deleted
   symbols no longer exist (`git grep` in Validation).

## Validation

At the repo root, after the tasklist check:
```powershell
cargo test -j 4 -p keitora-stream
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-stream -p keitora-terminal -p keitora-gpui --all-targets
git grep -nE "pending_own|align_shift|frame_origin|read_history|ScrollQueue|LiveTail::poll|superseded" -- gpui   # no live references
```
Expected: all pass, no warnings, grep empty. Then, if the machine is quiet, the root
`cargo test --workspace -j 4` (once; the finalization run in `000-prompt.md` can be this one). If too
heavy, say which crates ran. Visual and real-app checks (selection feel, search, pill, latency with the
fork as the real server) are **owed** to the user; the screenshot harness runs only with the mock source.

## Commit

```
feat(gpui): select, search and track the live tail on the terminal's own history

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
