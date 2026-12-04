# Narrator smoke test for the follow-ups (owed to the user)

This covers what headless tests can't see for #131:
- a cached view keeping its AccessKit nodes under a real screen reader (the `gpui-pre/0002`
  replay);
- the menus' roles, disabled flags and descriptions (`gpui-component/0004`).

About 20 minutes. Mock backend only; nothing touches herdr.

## Setup

1. Build: `cargo build -p keitora-gpui -j 4`. Use a debug build: it panics on a duplicate
   a11y node id or two focused nodes, and either one is a finding.
2. Point the app at throwaway homes, so nothing writes the real config:
   ```powershell
   $env:KEITORA_CONFIG_HOME = Join-Path $env:TEMP 'keitora-a11y-smoke'
   $env:KEITORA_HOME = Join-Path $env:TEMP 'keitora-a11y-smoke-home'
   $env:KEITORA_GPUI_DATA_DIR = Join-Path $env:TEMP 'keitora-a11y-smoke-data'
   ```
3. Start it on the mock backend: `target\debug\keitora-gpui.exe --scenario normal`.
4. Start Narrator: **Win+Ctrl+Enter**.
   - The Narrator key is Caps Lock (or Insert).
   - Caps+Arrow Right/Left moves through items in scan mode.
   - Caps+Space toggles scan mode.
   - Caps+Tab reads the focused item.
5. Optional, and recommended for part A: run Accessibility Insights for Windows (Live
   Inspect) or `inspect.exe` beside it, to watch the UIA tree.

Mark each step pass or fail, and note what Narrator said when it differs. Where a step is
compared with the stock behaviour, the comparison run is the same steps with
`$env:KEITORA_GPUI_A11Y = 'stock'` set before starting the app.

## A. Cached views keep their nodes (the replay)

Two kinds of activity re-render part of the window while the rest is reused from its cache:
- the mock's ticker moves session states every few seconds, re-rendering only the groups
  whose sessions changed;
- typing into the focused terminal pane re-renders the stage.

In each step, "while active" means letting the ticker run and typing a few characters into
the pane.

- [ ] **Rail nodes persist.**
  - With Narrator on, open Accessibility Insights and expand the window's tree down to a
    rail group (its toggle "proj, …, button").
  - Watch it for 30 s while active. The group's node stays in the tree; it doesn't flicker
    out and back.
  - Under `stock` it would vanish on frames that reuse the group.
- [ ] **Focus doesn't fall to the window.**
  - Tab to a rail group's toggle and wait 20 s while the ticker runs.
  - Caps+Tab still reads the toggle, and Narrator never says the window's name on its own.
- [ ] **No repeated announcements.** Idle for 20 s while the ticker runs. Narrator announces
      nothing on its own (no live region, toast or drag message re-read).
- [ ] **Clicks still work on a reused view.**
  - In scan mode, move to a rail lane's "View diff for main, button" and press Enter. That
    invokes it through UIA's Invoke on a node that was replayed, not re-rendered.
  - The diff opens.
- [ ] **The board's lanes.**
  - Switch to the board (the view switch "Board, button").
  - Scan through a lane's cards while nothing changes: each card reads as "<title>, button".
  - Then claim a card from another one's menu, which re-renders that lane only. The other
    lanes' cards stay readable, in the same order.
- [ ] **The perf overlay and settings drawer.**
  - Open the perf overlay (footer "perf, button"). Its rows read in scan mode, and stay
    while active.
  - Open settings: the drawer's fields read, and Tab moves through them as before.
- [ ] **Turning Narrator off and on.**
  - Turn Narrator off and on again (Win+Ctrl+Enter twice).
  - The tree comes back whole: the rail, the stage and the dock read, with no duplicate
    items.
  - The debug build didn't panic.

## B. Menus (separators, headings, disabled items)

- [ ] **A project's menu.**
  - Open a non-active project's menu: Tab to its "… actions, button", then Enter.
  - The first row reads as a heading with the project's name (in capitals), not as a menu
    item.
  - Arrow Down moves through "New worktree…", the reveal item, "Collapse others", "Expand
    all" and "Remove project…". The separators are skipped, as before.
  - In scan mode, the separators read as separators, or not at all; never as blank menu
    items.
- [ ] **A disabled item.**
  - Open the **active** project's menu.
  - "Remove project…" reads as dimmed/unavailable (Narrator says "unavailable" or
    "disabled"), and its description reads "Switch to another project first". Use Caps+0
    (read the description) if it isn't spoken.
- [ ] **The board's dispatch menu.**
  - On the board, hover a card and open its "Dispatch to…" caret (or Tab to it and press
    Enter).
  - The first row reads as the heading "DISPATCH TO…".
  - Each target reads by name (e.g. "@bravo → dispatch").
  - The offline target reads as unavailable.
- [ ] **Judgement call:** is a heading inside a menu read sensibly, or confusingly? Note
      Narrator's words. If it confuses, the heading row should go back to a disabled menu
      item.

## Reporting

Note the build (`git rev-parse --short HEAD`) and Windows build. For a failure, write down
the step, what Narrator said and, if Accessibility Insights was open, what the tree showed. A
debug-build panic message (it names a duplicate node or a second focus) is the most useful
evidence for part A.
