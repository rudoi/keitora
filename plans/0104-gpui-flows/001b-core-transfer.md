# 001b-core-transfer

**Sequential.** Rules: `000-prompt.md`.

## Goal
Split `transfer.rs` and `agent_switch.rs` into `keitora_core::transfer::*`; the ambient reads become parameters.

## Prerequisites
1a.

## Implementation
`transfer.md` §1.2. The resolving wrappers stay in `src-tauri`. `transfer_code_never_resolves_the_active_project` is rewritten to walk core's `transfer/` files plus the N13 forbidden list (`seams-and-guard.md` §3.5).

## Validation
Count proof: `keitora` 1537 and `keitora-core` 751 (adjusted by 1a's actual count). fmt, clippy, tests on `keitora` and `keitora-core`.

## Commit
`refactor(core): move the transfer protocol, import and handoff into the backend core`
