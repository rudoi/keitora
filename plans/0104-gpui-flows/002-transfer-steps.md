# 002-transfer-steps

**Sequential.** Rules: `000-prompt.md`.

## Goal
Add the seams (`TransferHome`, `ChildEnv`, `VettedExe`, `CodexLauncher`, `PaneControl`/`PaneError`) and `transfer::steps`; Tauri's bodies call the steps in their existing structure; add the GPUI `transfer::flow` and an owned registry guard.

## Prerequisites
1b.

## Implementation
`seams-and-guard.md` §1.1-1.5 and §4 (the owned guard and `request_cancel_all`); `transfer.md` §2 and §2.1, with the N7 binding constraints. `/tdd`: the core flow tests over fakes (the in-process `fake_app_server` launcher), including `flow_vets_before_it_releases_the_session`, plus the kept Tauri test `tauri_panes_keep_the_list_kill_poll_order`.

## Validation
fmt, clippy, tests on `keitora` and `keitora-core`. Every kept Tauri test passes unchanged.

## Commit
`refactor(core): expose the transfer as steps both hosts compose`
