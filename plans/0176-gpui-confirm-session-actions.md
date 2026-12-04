# #176: GPUI confirm before Restart, Fresh or Terminate (React parity)

## React behaviour (source of truth)

- `src/lib/transferPhase.ts` `restartNeedsConfirm(status)`: asks unless the pane status is
  `ended`, `ended-while-away`, `lost`, `spawn-failed` or `terminated`. An idle session asks too.
- `src/lib/resumeNotice.ts`: the copy.
  - Restart: "This will terminate the running session and resume its most recent conversation.
    Output since your last visit will be lost." / "Confirm kill"
  - Fresh: "This will end the running session and start a new, empty conversation. The
    previous conversation stays on disk." / "Confirm fresh start"
  - Terminate: "This will terminate the running session. It stays down, and is not resumed,
    until you launch it again." / "Confirm terminate"
  - The second button is "Cancel".
- Transfer and driver restarts (`transfer`, `drive-*` kinds) never ask; neither does Launch.

## GPUI

- `keitora_ui_model::dialogs::SessionKill`: React's copy word for word, plus a title (the
  menu entry's label with "?", since the dialog frame needs one). `needs_confirm(terminated,
  state)` is the rail-side version of `restartNeedsConfirm`: no ask for a terminated
  worktree or an `offline` session, ask for idle, busy or waiting, and ask when the snapshot
  doesn't know the session yet (safe side).
- `rail.rs` `run_action` sends Restart, Fresh and Terminate through `kill_session`, which
  asks via the existing confirm dialog (urgent confirm button) when needed. Every trigger goes
  through it: the worktree menu (pointer and keyboard), the pane's Kill & Restart and Start
  fresh buttons (focus emits `PaneRequest::Restart` to the rail), and the board, which uses
  the same rail. Transfer and driver restarts go through `pane_overlay_store` and stay
  unconfirmed, as in React. With no dialog host it does nothing rather than kill unasked.

## Tests

- Model: the copy is React's word for word, and the confirm rule covers each state.
- Rail: a busy session asks for all three kills, and Cancel, Escape and Enter (Cancel is
  the first button) kill nothing. A confirmed fresh start goes through as fresh. An offline
  session restarts without asking. On the keyboard path, Tab reaches "Confirm kill" and Enter
  presses it. The rail test harness now binds the dialog keys, as the app does.
- Focus: the pane's buttons ask first; a cancel kills nothing; a confirm reaches the backend.
