# The React dialogs (parity reference)

Read-only survey at `gpui-poc` (2026-11-29).

- **All dialogs** use `@radix-ui/react-dialog` (no AlertDialog, no shared base). Layers
  (`src/lib/layers.ts`): modal z 1500, toasts 2500, quit 3000. Overlay `bg-black/55`; content
  `bg-bg-1`, line border, card radius, `p-5`, shadow, `max-w-[92vw]`. Title 15px semibold `tx-1`,
  description 12px `tx-3`. Buttons: `btnPrimary` (accent fill), `btnGhost` (`bg-bg-3`, line border).
  Radix defaults: focus trap, first tabbable focused, focus returns to the trigger, role=dialog,
  aria-modal, Esc and outside click dismiss. No component tests exist.
- **ConfirmDialog** (`ConfirmDialog.tsx`): provider; `confirmDialog({title, body, confirmLabel,
  cancelLabel="Cancel", danger})` → boolean; `choiceDialog(+altLabel)` → confirm|alt|cancel; FIFO
  queue; body `whitespace-pre-line`; footer Cancel, Alt, Confirm; confirm outlined accent, or urgent
  when danger; Esc/outside → cancel; 460px. Call sites: remove project (`Remove {key}?` / "It is
  removed from Keitora's registry only. Files on disk are not touched." / Remove, danger), transfer
  to Codex/Claude, agent switch, XDG notice, herdr overwrite (choice).
- **QuitConfirmModal**: opens on `app://close-requested` (live count); title `Quit Keitora?`;
  `The daemon is holding {1 live session|N live sessions}. Choose what happens when you quit.`; two
  stacked full-width buttons: **Quit anyway** + muted ` (sessions keep running)`, **Stop all & quit**
  (urgent); right-aligned Cancel; busy disables all and blocks Esc/outside; 420px.
- **RestartDaemonDialog**: `Restart daemon?` (or `Restart herdr to finish?`); `This interrupts
  {runningSessionsLabel(n)} in this project mid-turn. Their agents resume afterwards with their
  conversation transcript kept.`; Cancel (ghost) + Restart (primary); caller closes; 420px.
- **AddProjectDialog + AddProjectFlow**: `Add project` + ✕; steps entry/checking/error/pick-worktrees;
  `No project configured`, `Choose project folder…`, `Import existing task-config.json` (legacy),
  `Cancel`, `Found a legacy config at {path}`, `Checking folder…`, `Try again`; onboard →
  WorktreePicker; legacy import → done; errors inline; Esc closes any time; 480px.
- **WorktreePicker** (inline card, not a dialog): `Discovering worktrees…`; `Could not discover
  worktrees` + Retry; `No worktrees found` / `No additional git worktrees were discovered under this
  project root.`; `Pick worktrees to track` / `Select the worktrees you want Keitora to manage.`;
  rows checkbox + name + branch + path, all pre-checked; `Track {n} worktree(s)` / `Saving…`; dismiss
  `Skip for now` (onboarding) or `Cancel` (modal); save error inline.
- **CreateWorktreeDialog**: `New worktree` / `Enter a name for the new git worktree.` / `NAME` /
  placeholder `my-feature` (autofocus); Cancel + `Create`/`Creating…`; Enter submits; disabled when
  empty or busy; busy blocks Esc/outside and shows `Creating worktree… this can take a moment.`;
  failure inline, field kept; success selects the lane in Focus; 400px.
