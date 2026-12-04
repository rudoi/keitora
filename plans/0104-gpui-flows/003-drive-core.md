# 003-drive-core

**Sequential.** Rules: `000-prompt.md`.

## Goal
Move the drive views, actions and request helpers into `keitora_core::drive`; add `drives_revision` to `keitora-tasks`.

## Prerequisites
2 (independent in code; kept sequential for one green chain).

## Implementation
`drive.md` §1-§2. Tauri's four commands call core; `deliver_read`'s text path uses the core helpers.

## Validation
fmt, clippy, tests on `keitora-tasks`, `keitora-core` and `keitora`.

## Commit
`feat(core): move the drive views and actions into the backend core`
