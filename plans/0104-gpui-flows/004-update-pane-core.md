# 004-update-pane-core

**Sequential.** Rules: `000-prompt.md`.

## Goal
Move the agent update pane run into `keitora_core::agent_updates::pane`, with `RunRefusal`, host shell families plus the gated `ShellFamily::Cmd`, the `vet` hook, and the prompt detector and event.

## Prerequisites
3.

## Implementation
`agent-updates.md` §1 (including the §1.6 Tauri adapter and orchestrator decision 1: the host npm-candidate parameter, with Tauri's default unchanged). The unknown-shell text is pinned byte for byte.

## Validation
fmt, clippy, tests on `keitora-core` and `keitora`; the kept Tauri call-order test passes unchanged.

## Commit
`refactor(core): move the agent update pane run into the backend core`
