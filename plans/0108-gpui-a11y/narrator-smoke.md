# Narrator smoke test (owed to the user)

A hands-on pass of the GPUI app with Windows Narrator, covering what headless tests can't see:
the live AccessKit tree, live-region speech, the modal flag, and focus as Narrator reports it.
About 30 minutes. Mock backend only; nothing touches herdr.

## Setup

1. Build: `cargo build -p keitora-gpui -j 4` (debug is fine; a debug build panics on a
   duplicate a11y node id or two focused nodes, which is a finding in itself).
2. Point the app at throwaway homes so nothing writes the real config:
   ```powershell
   $env:KEITORA_CONFIG_HOME = Join-Path $env:TEMP 'keitora-a11y-smoke'
   ```
3. Start it on the mock backend: `target\debug\keitora-gpui.exe --scenario normal`.
4. Start Narrator: **Win+Ctrl+Enter**. Narrator key = Caps Lock (or Insert). Useful keys:
   Caps+Arrow Right/Left (next/previous item in scan), Caps+Space (scan mode on/off), Caps+Tab
   (read the focused item), Caps+F1 (commands list).
5. Optional: Accessibility Insights for Windows or `inspect.exe` to see the UIA tree beside it.

Mark each step pass/fail and note what Narrator said when it differs.

## 1. Window and activation

- [ ] Focus the window: Narrator says the window title ("Keitora" or the preview name).
- [ ] Nothing was announced twice in a row while idle for 10 s (no stray live-region repeats).

## 2. Rail

- [ ] Tab: the top row's + says "Add project, button".
- [ ] Tab: the first group's toggle says its name and counts (e.g. "proj, 1 busy, 2 live
      sessions, button, expanded"); the active project also says "selected".
- [ ] Tab: "Reorder proj, button"; Tab: "New worktree in proj, button"; Tab: "proj actions,
      button, collapsed". The header's buttons are visible while one of them has the keyboard.
- [ ] Tab: the lane buttons: "Open folder for main, button", "Open PowerShell in main, button",
      "View diff for main, button" (and a health glyph when the lane has issues).
- [ ] Enter on a toggle collapses/expands the group; Narrator says "collapsed"/"expanded".
- [ ] Scan mode (Caps+Space) over the lanes: each lane reads as a list item with its worktree
      name; the selected lane says "selected".
- [ ] Clicking a lane's folder button with the mouse leaves the keyboard in the terminal (type
      a letter: it reaches the shell).
- [ ] Footer: Tab to "settings, button", "perf, button" (pressed state when the perf overlay is
      open), "shortcuts, button".

## 3. Drag announcements

- [ ] Tab to a grip ("Reorder proj"), press Space: Narrator says "Picked up proj, position 1 of
      N."
- [ ] Arrow Down: "proj will move to position 2 of N." Arrow Down again: position 3. A step that
      doesn't change the landing position says nothing.
- [ ] Space: "proj dropped at position 3 of N." The order changed.
- [ ] Pick up again, Escape: "Reorder cancelled. proj is back where it was."
- [ ] With the mouse, drag a header past two others and drop: pickup, the moves and the drop
      are spoken.
- [ ] Turn Narrator off and on again (Win+Ctrl+Enter twice): the last drop is **not** spoken
      again.

## 4. Board

- [ ] Switch to the board (the view switch "Board, button"). Tab: "show done, check box, not
      checked"; Space toggles it.
- [ ] "New, button"; the Done lane's toggle "Collapse lane, button, expanded"; "Filter by tag,
      button"; the inspector toggle "Collapse inspector, button, expanded".
- [ ] Scan mode: a task card reads its title as a button; its Claim / Dispatch ↵ buttons are
      reachable in scan mode and invoke with Caps+Enter.
- [ ] The "Dispatch to…" caret opens the menu; its items are read by name.

## 5. Pane

- [ ] Back to Focus. Tab from the rail's last stop reaches the terminal: "main terminal, proj".
- [ ] In the terminal, Tab and Ctrl+C reach the shell (Tab completes, Ctrl+C interrupts), and
      Tab does not leave the pane.
- [ ] Start a transfer on the mock (the lane menu's transfer entry): the overlay is announced
      ("Transferring…" or the phase title) without moving to it; the keyboard lands on Cancel,
      which shows a visible focus ring; Narrator says "Cancel, button".
- [ ] A drive banner (a driven lane in the mock) is announced politely when it appears.

## 6. Dialogs

- [ ] Rail + → Add project: Narrator says "Add project, dialog" and the description; Tab stays
      inside the dialog; Escape closes it and the keyboard returns to the + button.
- [ ] A group's + → "New worktree": dialog name, then the Name field ("Name, edit"); Tab never
      leaves the dialog; Escape returns the keyboard to the group's +.
- [ ] Remove project (⋯ menu) → the confirm dialog: name and description read; scan mode
      can't wander into the rail behind it (modal); Caps+Enter on Cancel closes it.
- [ ] `?` opens the keybinding help: "Keyboard shortcuts, dialog"; its ✕ reads "Close, button".
- [ ] With `KEITORA_GPUI_A11Y=stock` set before launch, dialogs are announced without a name
      (upstream's behaviour) — the switch works.

## 7. Kill switch

- [ ] Launch with `KEITORA_A11Y=off`: Narrator reads only the window title; Inspect shows no
      children under the window.

## 8. Settings drawer (owed)

- [ ] Tab to the rail's "settings, button", Enter: Narrator says "Settings, dialog"; the next
      Tab reads "Close settings, button".
- [ ] Scan mode can't wander into the rail or the pane behind the drawer (modal).
- [ ] Heading navigation (H in scan mode): every section title is read as a level-2 heading in
      its written case ("Project · my-game, heading level 2", "Appearance", "User", each
      provider, "Daemon", "Updates", "agent cli updates", "Dependencies", "health").
- [ ] Name, Task DB path and Worktrees read as read-only edits with their values, and Tab never
      lands on them.
- [ ] Tab walks every control top to bottom: Re-discover worktrees, Worktrees directory,
      Archive days, Log retention days, the Diff base select, Save project, the project file
      button, Theme, the font −, +, Reset ("Decrease terminal font size, button", …), the
      Default CLI buttons, and on through Health's copy as JSON; then back to Close settings.
      Shift+Tab walks it backwards. Tab never leaves the drawer.
- [ ] The Default CLI buttons read "Default CLI, grouping" and each "Claude, toggle button,
      pressed / not pressed"; the unavailable one says unavailable (dimmed).
- [ ] "Automatically check for updates, toggle switch, on/off" and each provider's autonomy
      switch; Space flips it and Narrator says the new state.
- [ ] Type `x` in Archive days: Caps+Tab reads the field's name and "Invalid: a whole number of
      days, 1 or more."; a whole number reads no description. The same for the check interval
      ("Invalid: a whole number of hours, 0 to 168.").
- [ ] A dispatch step's input reads "Dispatch step 1, edit" and "Alt+Up and Alt+Down move the
      line."
- [ ] Tab to "Remove proj", Enter: Confirm / Cancel appear and the keyboard stays in the drawer
      (Tab moves on, Escape closes the drawer).
- [ ] With a health finding on a lane, the dots read "warn" / "error" / "info"; "recently
      cleared (n), button, collapsed/expanded".
- [ ] Check now in Updates: the status line is spoken as it changes ("Checking…", then the
      result) without moving focus.
- [ ] Dependencies, during an install (Upgrade / Install on a row): the running line is spoken
      as it moves ("Downloading 25%…"); in the upgrade dialog the same line is spoken.
- [ ] An agent CLI update (the banner's update, when the mock offers one): "Update Codex,
      dialog"; "Starting the update…" and then "Updating…" and the outcome are spoken. Close
      while it runs: Narrator says "Interrupt the update?, alert dialog" and its line.
- [ ] Escape closes the drawer and the keyboard is back on the settings button.
- [ ] With Narrator on, the drawer still updates live (the health ages, a deps line) — it's
      drawn uncached while a screen reader reads the tree.

## Report

For each failure: the step, what Narrator said, and whether Inspect shows the node with the
expected role/name. File follow-ups against the GPUI accessibility task.
