# 0123 — Cursor drawn one row low in a narrow pane

Task #123. Found by the grid work (#99): in a narrow mock pane where long lines wrapped,
the cursor showed one row below the prompt. Focus at full width was fine.

## Root cause

The terminal model isn't at fault. The **mock source** tells the server where the cursor
is for each Snapshot (`place_cursor` → `server.set_cursor`), and it worked that row out
from its own idea of the screen: `rows()` cut every line into rows by **character
count**.

- **Colour escapes:** the demo script's coloured lines (`\x1b[1;32m   Compiling\x1b[0m …`)
  count their escape sequences as characters. Near the pane width, such a line counts as
  wrapping while the terminal shows it on one row. The cursor row is then one too many.
- **Wide glyphs:** `日本語` counts as one cell per glyph where the terminal uses two. A
  line can wrap on screen but not in the count, which puts the cursor a row too high.

In wide panes no line comes near the width, so both errors stay hidden.

## Fix

The mock cuts rows by **display cells**, as the terminal does:
- an escape sequence takes no cells;
- a wide glyph takes two, moving to the next row whole when only one cell is left;
- an exactly full row doesn't start another.

The cursor column comes from the cells the input line's last row fills. Widths come from
`unicode-width`, which is already in the lock through `alacritty_terminal`.

## Tests

`the_snapshot_cursor_counts_cells_not_characters`. A green 8-cell line at 10 columns puts
the cursor after the prompt on row 1, not row 2. Five wide glyphs at 8 columns put it on
row 2, not row 1. The colour case failed before the fix.

## Not touched

The model's reflow, the `ByteStream` pump and the Windows cursor hold: none of them
was involved.

## Review outcomes (`/code-review high`)

- **Fixed: escape strings.** OSC, DCS, PM, APC and SOS strings, and the 8-bit C1
  introducers, now take no cells. An OSC 8 link counts only its text.
- **Fixed: the input-line erase.** It counted characters too. It now counts the rows the
  line really took, so a wide or coloured input line leaves no stale row behind (the same
  root cause).
- **Fixed: tabs.** A tab moves to its next 8-cell stop, never past the row's last cell.
- **Added tests:**
  - an odd width (five wide glyphs at 7 columns);
  - a wide input line's Snapshot cursor across its wrap;
  - running a wide input line, which erases all its rows.
- **Not modelled: a wide glyph in a 1-cell row.** Alacritty adds a spacer row, but a pane
  is never narrower than the PTY minimum of 10 columns, so this can't occur.
