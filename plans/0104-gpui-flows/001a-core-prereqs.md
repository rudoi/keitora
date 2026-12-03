# 001a-core-prereqs

**Sequential.** Rules: `000-prompt.md`.

## Goal
Move the transfer prerequisites into the backend core, re-exported, with no behaviour change.

## Prerequisites
None (first stage).

## Implementation
`transfer.md` §1.1 exactly; clippy bans per `seams-and-guard.md` §3.5 for `global`/`trail`/`trail_warn`.

## Validation
Count proof (`transfer.md` §1.3): `keitora` and `keitora-core` lib test lists sum to 2288 and the moved set is exactly the moved tests. fmt, clippy (`keitora-core`, `keitora`, `keitora-ui-backend-real`), tests on those crates.

## Commit
`refactor(core): move the transfer registry, codex env and process helpers into the backend core`
