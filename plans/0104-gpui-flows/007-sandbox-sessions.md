# 007-sandbox-sessions

**Sequential.** Rules: `000-prompt.md`.

## Goal
Rebase onto #103 (landed on `gpui-poc`, or its tip, recorded). Add `PaneIo` with its four shapes in `SandboxServer` and `SandboxHost`, `SessionPanes` with the strict send rule, `PaneControl` and `SandboxUpdatePane` over `Sessions`, `ResumeArg` and launch by CLI with the generic fallback and the `& exit` suffix, the transfer-body hold in launch, resume and terminate, and the prompt watch; then the real-backend contract over sandbox sessions.

## Prerequisites
6, and #103 available.

## Implementation
`seams-and-guard.md` §2 and §4; `transfer.md` §5; `agent-updates.md` §2.2 and §2.4. Update #103's tests that expect the generic launch.

## Validation
fmt, clippy (all `gpui/*` crates plus `keitora-gpui` with the perf and screenshot features), tests on those. A guarded sandbox smoke of the four fork verbs, only when the machine is quiet and the isolated-server guards allow it; otherwise it is recorded as owed.

## Commit
`feat(gpui-backend): run the flows on the sandbox's own sessions`
