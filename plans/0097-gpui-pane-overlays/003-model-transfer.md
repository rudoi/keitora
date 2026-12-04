# 003 — model: the transfer phase machine and overlay view

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §2: `gpui/model/src/transfer.rs` (new, registered in `lib.rs`): the wire types
(`TransferPhase`, `TransferProgress`, `TransferOutcome`, camelCase fields), `transfer_reduce`,
`same_visible_entry`, the toast/label/elapsed/cancel helpers, `already_in_flight_message(mode)`,
`TransferOverlayView` and `transfer_overlay_view`.

## Implementation
`/tdd`: port `transferPhase.test.ts` `transferReducer` (every case), `transferReducer: switch`, the
ported `transfer helpers` (fresh toast, progress labels, elapsed, `canCancel`, `blocksInput`), and the
controller's "a progress event that changes nothing visible" as a `same_visible_entry` test. Then the
overlay view: switching; importing (every line in order; Cancel only for Claude→Codex; disabled while
cancelling or persisting; `Cancelling…`); restarting (`Starting {Cli}…`); `ticking` only while
importing. Toast tones (§2) and a serde round-trip of the wire names.

## Validation
`cargo test -j 4 -p keitora-ui-model transfer`; clippy `-p keitora-ui-model`.

## Commit
`feat(gpui-model): port the transfer phase machine and the transfer overlay's view`
