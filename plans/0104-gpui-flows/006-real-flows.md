# 006-real-flows

**Sequential.** Rules: `000-prompt.md`.

## Goal
Mock fixes; `contract_flows.rs` with `flows_contract!` over the mock and the real backend; the real backend's transfer, switch, cancel, settle and inject; drive list, actions and request serving; the agent-update run, close, live sessions, stop and restart over fakes (`NoPanes`, fake `PaneIo`); `PromptPayload` decode.

## Prerequisites
5.

## Implementation
`transfer.md` §3, §6, §7; `drive.md` §3-§7; `agent-updates.md` §2.3, §3, §4. Replace the `not_yet` stubs and update `real_tests.rs`'s pins.

## Validation
fmt, clippy (`keitora-ui-backend`, `keitora-ui-backend-real`, `keitora-gpui`), tests on those plus `keitora-ui-model`.

## Commit
`feat(gpui-backend): run the flows on the real backend over fakes, under one contract`
