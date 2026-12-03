# Narrator smoke test for the board's roving selection (owed to the user)

This is the follow-on to `plans/0131-a11y-followups/narrator-smoke.md`, using the same setup:
a debug build, throwaway `KEITORA_CONFIG_HOME`, `KEITORA_HOME` and `KEITORA_GPUI_DATA_DIR`,
and `target\debug\keitora-gpui.exe --scenario normal --view board`. It takes about 10
minutes, on the mock backend only.

## Cards region

- [ ] **Reaching the region.**
  - From the board, Tab past "show done" and "+ New". The next stop reads as "Tasks,
    group".
  - Narrator announces no card selection on arrival: nothing gets selected just by
    reaching the region.
- [ ] **The first arrow.** Arrow Down reads the Open lane's first card as an option:
      "<title>, 1 of 5, selected" or similar, with its lane list "Open". A claimable card
      also reads its description, "Enter claims".
- [ ] **Within a lane.** Arrow Down and Up move through Open's cards. Each is read with its
      position, and the inspector follows the selection.
- [ ] **Into the rows.**
  - Arrow Right moves into the worktree rows, at the first row shown. The card reads with
    its row's list name ("main").
  - Arrow Down and Up move between rows, to the card nearest the one you left.
- [ ] **Home and End.** They go to the first and last card of the current lane.
- [ ] **Scan mode.** Turn scan mode on (Caps+Space) and press Arrow Down. Note whether the
      arrows still reach the app (the selection moves) or Narrator takes them. Then turn
      scan mode off again.
- [ ] **Enter on a ready card.**
  - Select bravo's ready card (#16, "Dispatch ↵"). It reads "ready, Enter dispatches".
  - Enter dispatches it: a toast or the fly-in appears.
- [ ] **A held Enter.** Holding Enter on a claimable card claims it once, not repeatedly.
- [ ] **The menu key.**
  - Shift+F10 (or the context-menu key) opens "Dispatch to…" on the selected card. Narrator
    reads the menu and its heading.
  - Escape closes it, and Narrator is back on the selected card in the region.
- [ ] **A Done card.** Turn "show done" on and select a Done card with the arrows. Shift+F10
      and `d` open nothing, and the keyboard stays on the region.
- [ ] **Leaving the region.** Tab away to the inspector toggle. Narrator reads the toggle,
      not the previously selected card.

## Reporting

As for the follow-ups: the build, the Windows build, and for each failure the step and
what Narrator said. A debug-build panic naming the active descendant (claimed twice, or
"not in the tree") is the key evidence here.
