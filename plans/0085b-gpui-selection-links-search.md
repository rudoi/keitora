# 0085b — GPUI focus view: selection and copy, links, search

This continues `plans/0085-gpui-focus.md`, which was split at G0. Its F10, F11, F12, G5, G8 and G15 hold
here unless overridden below. 0085a is merged into `gpui-poc` and provides:
- `keitora-terminal`, with `RowReader` over the alacritty grid and over fixtures
- the source seam (mock, scratch, isolated-patched)
- the focus shell and the cached `TerminalPane`
- input, clipboard and paste
- the live-tail pill
- the `PaneObserver` hook

## Goal

Bring the terminal pane's three remaining xterm behaviours up to parity:
- selection and copy
- clickable links across wrapped rows
- Ctrl+F history search

Port the logic 1:1 with its TS tests on top of `RowReader`. Keep openers safe in automated runs.

## Decisions

| # | Decision |
|---|---|
| B1 | **Ports onto `RowReader`, with tests:**<br>- `selectionText` (43) and `promptChrome` (16)<br>- `terminalLinks` (65 expanded cases) and `bufferText` (already ported)<br>- `historySearch` (32)<br>- the pure parts of `open_terminal_file` (`src-tauri/src/terminal_links.rs`, lines 42–253: `validate_path_text`, `validate_extension`, `validate_target`, `validate_canonical_target`, and `is_network_path`), with their 9 Rust tests, using temp-dir fixtures<br>Columns are grid cells; a wide glyph counts as 2. Cases that depend on JS RegExp behaviour, such as lookaround or UTF-16 offsets, are adapted and listed. |
| B2 | **Selection model** (in `keitora-terminal`, pure, tested):<br>- Endpoints are anchor and head (row, col), held in "absolute" terms: a viewport row plus the scroll offset when the selection was made.<br>- Modes: character, word (double-click; word characters follow xterm's default), line (triple-click), and rectangle (Alt+drag).<br>- Copy text comes from `selectionText`: wrapped rows rejoined, right-trimmed, CRLF on Windows, and prompt chrome stripped with `promptChrome`. A rectangle copies its raw text. |
| B3 | **Selection lifetime.** S1 (selection following the text) stays cut. A selection is cleared when the rows it covers change in a Frame, or when the scroll offset changes. Typing clears it, as in xterm. The parity checklist records the gap. |
| B4 | **Selection UI.**<br>- Highlight quads are painted under the glyphs with a theme selection colour.<br>- A drag that crosses the top or bottom edge auto-scrolls through `terminal.scroll`, and the selection extends as the rows move. If the extension can't be made reliable, the auto-scroll still runs but the selection stays bounded to the viewport, and that's recorded as a gap.<br>- Ctrl+C copies when a selection exists; the clipboard decision function from 0085a already supports this.<br>- Right-click copies if there's a selection, otherwise pastes, matching Windows Terminal. If xterm's Keitora behaviour differs, the React behaviour wins: check `TerminalPane.tsx`. |
| B5 | **Links.**<br>- Hit-testing runs `terminalLinks` on the logical line under the pointer, rejoined through `RowReader`.<br>- On hover: underline the link, show a pointing-hand cursor, and show a tooltip ("Open link" / "Open file").<br>- A plain left click, with no drag over 4 px and no selection, opens the link.<br>- Openers go through the `Opener` trait from G5. By default they only record. The real opener runs only in a plain, shown, interactive scratch or isolated-patched run with no perf, smoke, driver or screenshot flag. Web links pass only the normalised http(s) URL.<br>- File links are validated by B1. They resolve against the Scratch pane's cwd in scratch mode, against a temp-dir fixture in tests, and are always refused in mock mode, because mock worktree paths are fake.<br>- `openFirstAvailable`-style fallbacks are ported. |
| B6 | **Search.**<br>- Ctrl+F opens a bar at the top right: a text field (gpui-component `Input`), case and regex toggles, "n / m" counts, and next/prev.<br>- Enter or ↑ goes older, Shift+Enter or ↓ goes newer, and Esc closes.<br>- It reads 20,000 lines of history (`read_history`, debounced 150 ms) and searches with `historySearch` `findInLines`.<br>- To jump, it scrolls herdr's viewport by `targetOffset`'s delta through `terminal.scroll` (wheel), waits for the repaint to settle (40 ms quiet, 500 ms cap), then highlights the hit as a selection-like overlay near its expected row.<br>- Output that isn't from its own scroll triggers a re-read and `reanchorIndex`.<br>- `appOwnsScroll` (alternate screen or mouse mode) means highlight only.<br>- Closing the bar returns to the live tail.<br>- The fallback, if scroll-and-settle proves flaky in tests, is to highlight visible hits only. That's recorded. |
| B7 | **Tests.**<br>- The ported suites.<br>- Selection-model unit tests.<br>- Headless GPUI on `MockSource`, which already models history and offset: drag selection, double- and triple-click, Alt-rectangle copy text, Ctrl+C copy versus SIGINT, selection cleared on a Frame, link hover and click recorded by the Opener, file-link refusal in mock mode, search open/type/next/prev/Esc with jump-and-highlight on mock history, and the alternate-screen highlight-only path.<br>- Screenshots on the mock: a selection, a hovered link with its tooltip, and the search bar with highlights. |
| B8 | **Live run.** One guarded smoke on `--terminals isolated-patched`, which avoids the live server entirely:<br>- select and copy, run a search that jumps on real herdr history, and hover a link (recorded only; no real opener in automated runs)<br>- confirm teardown is clean and the live identity is unchanged<br>Perf: frame time while drag-selecting and during a search jump, in release. |

## Scope

**In:** B1–B8.

**Out:**
- S1, selection following the text
- search over the alternate screen buffer
- link detection inside app-drawn (mouse-mode) UIs beyond what `terminalLinks` covers
- a theme menu

## Stages

1. `ports`: B1 and B2 in `keitora-terminal`, with tests.
2. `selection`: B3 and B4 in the pane, with headless tests and a screenshot.
3. `links`: B5, with headless tests and a screenshot.
4. `search`: B6, with headless tests and a screenshot.
5. `live-perf`: B8, then the parity update.

## Revisions after the refine pass (binding; these replace B1–B8 where they conflict)

- **K1. Selection model** (replaces B2 coordinates and B3):
  - **Points.** A point is `(from_bottom, x)`, where `from_bottom = offset + (rows−1−y)`. This is stable
    only under the pane's *own* scrolls.
  - **Own-scroll counter.** The pane counts its own scrolls, like `ownScrollsRef`. **Any Frame that isn't
    the repaint answering our own scroll clears the selection.**
  - **On our own scroll,** measure the actual shift with the ported `alignShift` rather than trusting
    the delta asked for, because herdr clamps at the top.
  - **Rows leaving the screen** are snapshotted into a capped `kept` map: port `RowSnapshot`,
    `snapshotRow`, `rowsToText`, `alignShift` and `boundaryAt`. Copy uses `rowsToText` over `kept` plus
    the live rows.
  - **Drag hit-testing** uses `boundaryAt` (rounding and clamping), not `cell_at`.
  - **Fallback.** If `alignShift` returns `None`, extending stops (the selection is bounded to the
    viewport), and that's recorded.
  - **Word separators** are xterm's default: space, `(`, `)`, `[`, `]`, `{`, `}`, `'`, `,`, `"` and a
    backtick.
  - **`RowReader` row = viewport row.** `TermModel` keeps no scrollback, so assert this.
- **K2. Right-click** (replaces B4's right-click): parity with React on Windows, meaning a context menu
  (gpui-kit `ContextMenuExt`) with **Copy** (enabled when there's a selection; copies the rebuilt text)
  and **Paste**. There's no copy- or paste-on-right-click.
- **K3. Links** (amends B5):
  - **Tooltip.** It shows the **link text or URI** at the bottom left of the pane, as React does.
  - **Activation guards.** The pane must be visible, the button must be left, there must be no drag over
    4 px, and there must be no selection.
  - **Errors.** The validator returns a **typed `Unavailable`** error, and the fallbacks key off it.
  - **OSC 8 hyperlinks** are in scope only if alacritty exposes the cell's hyperlink. The URI passes
    through the classifier, and the tooltip shows the URI. Otherwise OSC 8 is out, and that's recorded.
  - **The opener decision** is one pure function, `opener_for(&Options) -> Opener`. It returns
    `Recording` unless *every* condition for a plain, shown, interactive run holds: no perf, smoke,
    driver, screenshot or test flag, and terminals `scratch` or `isolated-patched`. It's unit-tested
    against each flag.
  - **Isolated-patched** is allowed because it's our private server. Relative file links resolve
    against **that pane's own cwd**.
  - **Absolute paths** are allowed anywhere local, as in React (`validate_target`), and are still subject
    to the extension, device and magic-bytes checks.
  - **Ported tests.** 7 of `terminal_links.rs`'s tests are portable: the `worktree_root` identity test
    and the symlink test are excluded.
- **K4. Search** (amends B6):
  - **The highlight is a real selection,** as React's `term.select` is. So Ctrl+C copies the hit, and
    link clicks are suppressed while it's shown.
  - **Offsets.** `findInLines` offsets are text offsets (bytes in Rust). Cells come from the
    `buffer_row_cells` + `cell_span` mapping on the repainted screen.
  - **Search field** is gpui-component `InputState`: `InputEvent::Change` and
    `PressEnter{shift}`. Up, Down and Esc are bound in a more specific key context
    (`"TerminalSearch > Input"`), because the Input swallows Up and Down.
  - **App-owns-scroll hazard.** When the app owns scrolling, herdr turns `terminal.scroll` into arrow
    keys sent to the app. So `TermModel` gains `app_owns_scroll()` from alacritty's
    `ALT_SCREEN | MOUSE_MODE`. When that's set, a search jump sends **no scroll at all**, and a test
    asserts it.
- **K5. Mock fidelity:**
  - `MockSource::history_text` returns the last N **screen rows**, padded to the screen height, which
    is herdr's row-based history. `push_output` grows the row offset consistently.
  - Add `MockSource::set_app_mode(lane, alt, mouse)`, which emits the mode bytes and records scrolls
    without moving the offset.
  - New tests: a search jump across a wrapped line, and alternate-screen highlight-only with zero
    scrolls sent.
  - Settle timing in tests uses the executor clock.
- **K6. Live smoke** (B8, isolated-patched only). Confirm that herdr's `read_history` returns screen
  rows with the live screen padded, and that `?1049h` / `?100xh` reach the model (run `less` or `more`
  in cmd).
  - Hover a link only; never click one.
  - Gaps recorded: forwarding mouse drags to mouse-mode apps (React forwards them, and Shift+drag
    selects there), and hits that span a wrap boundary (the same gap as React).
- **K7. Cuts, in this order if time runs short:** rectangle selection, OSC 8, drag auto-scroll
  extension (selection then stays bounded to the viewport).

- **K8. Coordination with the byte-stream plan in the other worktree.** That plan is in
  `plans/0086-terminal-latency-ceiling.md` on its own branch.
  - **What changes later:** its stage S3 moves scrollback into `TermModel`. Own-scroll accounting,
    `align_shift`, scroll-and-settle search and live-tail polling will then be replaced.
  - **So 0085b invests in those parts only as far as needed to work today:**
    - The drag auto-scroll extension is **cut now** (K7's third cut); selection stays bounded to the
      viewport.
    - Search keeps the plain scroll-and-settle approach, with no extra polish.
    - Pure selection, link and search logic stays behind `RowReader`.
    - Feed sites are folded into one pane entry point where that's cheap.

## Risks

- **Search scroll-and-settle timing** against herdr repaints. There's a fallback, B6.
- **Selection over herdr's cursor-positioned repaints**, which have no wrap flags. The fill heuristics
  from the TS code are what make rejoin work. Fixtures must mirror herdr-style frames.
- **Openers.** An automated run must never launch a browser or a file. That's enforced by the Opener
  default and tested.
