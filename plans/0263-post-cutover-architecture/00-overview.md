# 0263 overview: post-cutover architecture fixes

The proposal is `plans/0263-post-cutover-architecture.md`. This folder splits it into one document
per workstream. Each document stands alone; this page says how they fit together.

| Doc | Workstream | Crates | Can start |
|---|---|---|---|
| `01-run-settings.md` | W1: Run settings all the way down | keitora-tasks, keitora-core, keitora-live, keitora-cli, tools | Now (rebase over one default that #240 changes in `config.rs`) |
| `02-lifecycle-tests.md` | W2: Lifecycle tests on the PR gate | keitora-live, CI | After #240 lands |
| `03-app-model.md` | W3: One app model, one intent per action | keitora-app, keitora-surfaces, keitora-demo, keitora-live (one rule) | After #242 lands |
| `04-hook-recorder.md` | W4: One hook-event recorder | keitora-tasks, keitora-cli, tools/keitora-fake-agents | Now |

## Deferred findings

The findings the proposal's Out table lists are filed as follow-up tasks on the board (tagged
`architecture`), so they are tracked there rather than in these documents.

## Order

One PR, four green commit groups: W4, W1, W2, W3. The branch rebases onto `main` before W2 and again
before W3, and each of those re-verifies its document's file and line references after the rebase.

## Shared constraints

- CI is Linux-only. Windows and macOS runners are off because of their cost; no workstream adds native
  CI jobs. Coverage comes from making code testable on Linux.
- Tests never contact a running herdr server, never write the user's real registry or homes, and set
  `TMP`/`TEMP` to a scratch folder. Shells inherit `HERDR_*` variables from the pane they run in;
  strip them before any test or build that could start a server.
- New logic in the Rust crates ships with `#[cfg(test)]` coverage in the same commit.
- No plan or task identifiers in code or commit messages; placeholder names only (see `AGENTS.md`).

## What changes for readers of `docs/architecture.md`

- §2: tool discovery moves from `keitora-tasks` to `keitora-core::run`; `keitora-tasks` reads no env.
- §3: the active-project rule joins `keitora_surfaces::rules`; the app has one model entity.
- §4: the env rule covers `keitora-tasks` and `keitora-core` too.
- §5: Fake agents record hook events through the same `keitora-tasks` operation as the CLI.
- §6: W2 describes how the server and Sessions get their platform rules.
- §10 and `GLOSSARY.md`: W3 adds App model and Intent.
The docs update lands with the workstream that changes each section.

## ADRs

ADR 0004 (isolation is Run settings) is what W1 completes. ADR 0005 (the backend seam) still holds:
W3 adds one rule to `keitora_surfaces::rules` and changes no Surface trait. ADR 0001 (Keitora renders
pane output) and ADR 0003 (vendored patch sets) are untouched.
