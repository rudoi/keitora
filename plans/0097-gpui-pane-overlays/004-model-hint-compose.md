# 004 — model: the update hint, `PaneStatus` and the composition

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §3 and §4: `update_prompt_hint`, `restart_notice_copy`, `PendingRestartAction`,
`pending_restart_action` (in `agent_updates.rs`); `gpui/model/src/pane_overlays.rs` (new): `PaneStatus`,
`UpdateHint`, `PaneOverlayInputs`, `PaneOverlaySpec` (`is_empty`), `compose`; and in
`gpui/terminal/src/pane_status.rs`, `impl From<Status> for PaneStatus`.

## Implementation
`/tdd`: port `agentUpdates.test.ts` `pane copy` (the hint) and `pendingRestartAction` (4 cases). Compose
rules, one test each: nothing → empty; a transfer hides the banner and both hints; the banner only while
running; the prompt only while running; the notice only for `Notice` and never with the prompt;
`pane_down`. The terminal crate's `From` gets a test over `ALL_STATUSES`.

## Validation
`cargo test -j 4 -p keitora-ui-model -p keitora-terminal`; clippy on both.

## Commit
`feat(gpui-model): add the pane update hint and the pane overlays' composition`
