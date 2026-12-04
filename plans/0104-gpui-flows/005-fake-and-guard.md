# 005-fake-and-guard

**Sequential.** Rules: `000-prompt.md`.

## Goal
Add the `keitora-sandbox-fake` crate, the sandbox builder installing it (`bin\codex.exe`, `bin\claude.exe`, `bin\npm\...`), and `gpui/backend-real/src/flows/guard.rs` with every refusal test.

## Prerequisites
4.

## Implementation
`seams-and-guard.md` §3 and §5; `agent-updates.md` §2.1 and §5 (the `npm/` subtree and the `[providers]` codex path in the sandbox registry). Refusal tests: a path outside the sandbox, a live home, a bare-name exe, an unvetted exe, a hash mismatch, a held-file rename, a reparse point in `bin`, a scratch dir outside the sandbox, an exact env recorded by the fake, and an `initialize` home outside the sandbox.

## Validation
fmt, clippy (with the new crate), tests on `keitora-sandbox-fake` and `keitora-ui-backend-real`.

## Commit
`feat(gpui-backend): guard the flows to the sandbox and add its fake agents`
