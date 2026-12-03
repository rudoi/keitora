# 0097 — pane overlays: parity notes

Checked against `TerminalPane.tsx`, `DriveBanner.tsx`, `TransferOverlay.tsx`, `src/lib/drive.ts`,
`src/lib/transferPhase.ts`, `src/lib/agentUpdates.ts` and `App.css`, on the 20 captures under
`gpui/results/screens/overlay-<variant>-<theme>.png` (mock backend, `normal` scenario, 1280×800, dark and
light), each looked at.

## Checks

| Check | Capture | Verdict |
|---|---|---|
| Banner text, Take over disabled with nothing pending, Release | `overlay-drive-*` | match |
| Deciding row: lead, mono summary, `(+1 more)`; waiting colours (`--waiting` is blue in both React themes) | `overlay-drive-deciding-*` | match |
| Paused text, Resume between Take over and Release, took-over note | `overlay-drive-paused-*` | match |
| Escalated text wins over paused; the deciding row still shows (React's conditions) | `overlay-drive-escalated-*` | match |
| Banner over the terminal's top rows, never resizing it | all drive captures | match |
| Prompt hint copy, `update claude`, `×`, centred 8px under the top edge, accent border, shadow | `overlay-update-prompt-*` | match |
| Restart notice copy with the installed version | `overlay-update-restart-*` | match |
| Hint under the banner | `overlay-stack-*` | departure 3 (flows 8px under the banner) |
| Transfer overlay: spinner, `Transferring to Codex…`, progress label, detail, elapsed, input note, Cancel | `overlay-transfer-*` | match |
| Restart phase `Starting Codex…`; the lane's CLI already persisted | `overlay-transfer-restarting-*` | match |
| Switch awaiting its outcome `Switching to Antigravity…` | `overlay-switching-*` | match |
| 82 % `bg-0` backdrop over the running terminal | transfer captures | match |

Tests carry the rest: every string and condition (model tests ported from the React suites), the focus
moves, the zero-work proofs (`gpui/app/src/focus/tests/pane_overlays.rs`).

## Departures

1. The drive banner hides while the pane is not running (React draws it under the status overlay,
   dimmed and inert): GPUI's overlay layer sits above the pane's own status overlay.
2. The transfer overlay's backdrop goes opaque over a non-running pane instead of React hiding the
   pane's status overlay (that would need a per-render check in the pane).
3. The hint flows 8px under the banner instead of React's fixed `top: 44px`.
4. Transfer toasts have tones (success; info for a fresh fallback and a cancel; error for failures);
   React has one kind. No Copy diagnostics action yet.
5. "Restart" (the transfer's restart and the update restart) is `Backend::session_restart`; the
   Scratch pane itself is not relaunched.
6. Transfers and switches start unconfirmed (no transcript preview, no switch confirm) until the
   real-flow task.
7. Banner and hint buttons have ids and roles but no tab stops (as the app banners); the transfer
   overlay's Cancel takes the keyboard and Enter or Space activates it.
8. On the mock, the elapsed line steps with the mock clock's ticks (2.5 s); the real clock ticks by
   the second.
9. The in-flight refusal toast is info.
10. Two registered projects sharing one resolved name share overlay state (keys are resolved names).
11. `?` typed while the transfer overlay holds the keyboard opens the help.
12. A phase change moves the keyboard only when it sits on the overlay or that lane's pane (or the
    transfer just appeared); React refocuses on every phase change.
13. `blocks_input` is ported and tested but unused: the overlay takes the keyboard in every phase.
14. No visible focus ring on the focused Cancel (React shows the browser's): the accessibility task's.

## The grid

Every grid pane draws its own overlays, as each React pane does (one cached view per shown pane
that has something to show). A transfer on an unselected grid pane takes the keyboard only when
the keyboard was on that pane; the selected pane's transfer takes it as in Focus.

## Found by the tests, fixed

- The prompt hint's long text pushed its `×` past the clipped pane edge, so the button could not be
  clicked; the hint now takes the pane's width less its gutters and its text wraps.
