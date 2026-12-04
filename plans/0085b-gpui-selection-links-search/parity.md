# 0085b — Parity: selection, links, search (GPUI against React and xterm)

| Area | Item | Status | Note |
|---|---|---|---|
| Selection | Character, word, line and rectangle selection, and copy | done | Copy rejoins wrapped rows, uses CRLF, and strips prompt chrome; a rectangle copies raw |
| Selection | Survives the pane's own scrolls; any other Frame clears it | done | |
| Selection | Right-click menu with Copy and Paste | done | Matches React on Windows |
| Selection | Auto-scroll when dragging past the edge | gap (cut) | K7/K8: replaced once scrollback moves client-side |
| Selection | Selection follows the text | gap | S1 |
| Selection | Drags forwarded to mouse-mode apps | gap | |
| Links | Web and file links: hover, tooltip, open | done | Openers only record in every automated run |
| Links | OSC 8 | partial | Works on the model; herdr strips OSC 8 live |
| Links | Hits that span a wrap boundary | gap | Same gap as React |
| Links | Relative file links after a `cd` | gap | They resolve against the folder the pane started in |
| Search | Bar, keys, counter, toggles, error states | done | |
| Search | Jump, highlight as a real selection, Ctrl+C copy, re-anchor, return to live tail | done | |
| Search | Highlight-only when the app owns scrolling | partial | Works on the mock. Live, herdr does not forward `?1049h` / `?1000h`, so the check never fires (see below) |
| Search | Search over the alternate screen | gap | Out of scope |

## Live findings (isolated-patched, release)

- **History format.** `pane read --source recent --format text` returns LF line endings with a final
  newline, and rows are trimmed on the right. With a full screen, the last *rows* lines equal the screen.
  The live screen is **not padded**; for example, after `cls` 22 lines came back for a 43-row screen.
  `history_search` pads it to the screen height before counting (`pad_to_screen`).
- **Mode forwarding (risk).** Alternate-screen and mouse-mode switches written by the shell did not reach
  the client's model, and it isn't yet clear whether ConPTY or herdr drops them. herdr itself turns
  `terminal.scroll` into arrow keys when the app owns scrolling, so a search jump over a full-screen app
  would send arrow keys to that app. The current React Keitora receives the same herdr Frames, so it very
  likely has the same exposure. The byte-stream plan in the other worktree would carry the modes through.
  - **Update (from the other worktree's raw-byte recordings on an isolated server):** ConPTY passes
    `?1049h` through. The raw stream herdr receives contains each of `?1049h` and `?1049l` exactly once.
    The loss is in herdr, which draws the alternate screen into its own grid and re-encodes cells, so the
    mode never reaches a Frames client.
  - **Update 2 (same recordings):** ConPTY passes **every** mode tested, each appearing exactly once in the
    raw stream:
    - mouse modes `?1000h/l`, `?1006h/l` and `?1002h/l`
    - `?2004h/l` (bracketed paste)
    - `?1049h/l` (alternate screen)
    - OSC 8 open and close
    - `?1h/l` (application cursor keys)
    - `?1007h/l` (alternate scroll)

    So both the missing `app_owns_scroll` and the stripped OSC 8 come from herdr re-rendering into Frames.
    The React app very likely shares the exposure. ConPTY itself also emits `?9001h` (win32 input mode)
    and `?1004h` (focus events) when a shell starts, which a byte-stream client will see.
- **OSC 8** hyperlinks are stripped by herdr.
- **Perf:**
  - Drag-select, from mouse move to paint: p50 8.2 ms, p95 9.4 ms.
  - Search step to the selected hit: 127–137 ms (40 ms of it is the settle).
  - First search, including the 150 ms debounce: 362 ms.
