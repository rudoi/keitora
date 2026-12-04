# 008 — app: the agent update hint

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §9 item 2 and the hint's shell wiring: `UpdateNow` → `UiStub::AgentUpdate`, dismiss and
restart; mounted panes, status forwarding and mark resolution through the store.

## Implementation
`/tdd`, red first, with the hint tests from §12: the prompt shows while running, survives attaching and
goes when the pane ends; `update {cli}` records the stub; `×` dismisses; a restart mark set before mount
becomes the notice and `restart` calls `session_restart`; a mark set while mounted restarts at once with
no hint; a hidden pane's status leaves the visible lane's marks alone; banner and hint stack.

## Validation
`cargo test -j 4 -p keitora-gpui`; clippy (both feature sets).

## Commit
`feat(gpui): show the agent update hint over the shown pane`
