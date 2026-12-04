# 005 — startup off the critical path

**Goal.** First frame under 300 ms where the platform allows (P8), with the floor attributed by the
phases from 001. Proposal D9, V12.

**Prerequisites.** 004 committed. Read the phases from a fresh `pwsh scripts/gpui-perf.ps1 --only
'rail-startup-normal,focus-startup-large,board,all-surfaces' --runs 3 --no-confirm` run first and
write them into `perf.md` (which phase costs what).

## Implementation (each kept only if the phases show it helps, or it is free)

1. **One theme build:** `gpui_kit::init` already calls `Theme::change(Light)`; set the chosen mode
   so the second `Theme::change` (`main.rs:169`) isn't a full rebuild, or skip it when the mode is
   already the requested one. Check that light and dark still look right (screenshots).
2. **Lazy `BoardView`:** `FocusShell` creates the board on the first switch to Board (or at start
   when `--view board`); everything that reads `board()` handles its absence (tests and the perf
   runs use an accessor that creates it). The first switch is measured by `all-surfaces`'
   `board.first_show_ms`. Tests: focus view starts with no board; the first switch creates it and
   shows the loaded board; the TopBar switch and `--view board` still work.
3. **Deferred clip cleanup:** `cleanup_clip_dir` runs on the background executor after the window
   opens.
4. **Right-sized brand mark:** the TopBar draws the mark in a small box; ship a PNG at 2× that box
   (generated once from `src/assets/keitora-mark.png` and committed under `gpui/app/assets/`), and
   drop the `to_vec` copy (`Image::from_bytes` with the static bytes if the API allows). Screenshot
   check.
5. **Fonts:** if the phases show font registration over ~20 ms, register the faces the first frame
   needs (Inter Regular/Medium/SemiBold and the mono) first and Bold after the first frame, or as
   the phases suggest; otherwise leave it.
6. Anything else the phases show over ~10 ms that the first frame doesn't need.

## Validation

- Tests and clippy as in `000-prompt.md`; screenshots dark/light of the focus view and the board.
- The same startup run as above, before/after in `perf.md`, with the phases. If 300 ms isn't met,
  `perf.md` names the floor (process start → `main`, `application()`, window creation) with the
  measured numbers.

## Commit

`perf(gpui): take theme, board, clip cleanup and the brand mark off the startup path`
