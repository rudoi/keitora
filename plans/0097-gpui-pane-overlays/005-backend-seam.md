# 005 — backend: the pane overlays' seam and the scripted mock transfer

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §5: the three events; the "Pane overlays" trait block (`transfer_worktree` with `jsonl`,
`switch_worktree_cli` returning `TransferOutcome`, `cancel_transfer`, `transfer_settled`,
`inject_handoff_summary`); the real backend's `not_yet` stubs; the mock's scripted transfer, its hooks
and the `agent_update_restart` event. The rail's two call sites compile against the new signatures
(`transfer_worktree(p, &w, to, None)`, outcome dropped) until 006 routes them.

## Implementation
`/tdd` in `mock_tests.rs`: every mock test listed in §5, red first. Rewrite the existing test that
`block_on`s both calls so it drives them with `step_scripts`. Registering and cancelling set
`st.wake`; a hanging script stops counting in `scripts_active()` once its steps are out; a dropped
receiver unregisters. Persist the CLI on the worktree record and the activity row; emit
`WorktreesChanged`.

## Validation
`cargo test -j 4 -p keitora-ui-backend -p keitora-ui-backend-real`; `cargo check -j 4 -p keitora-gpui`;
clippy on the three.

## Commit
`feat(gpui-backend): add the pane overlays' seam and a scripted mock transfer`
