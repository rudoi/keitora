# 0236 Implementation prompt: architecture sweep of the GPUI cutover

Read this file first. It is the entry point for the implementing agent. Then read the stage file you are about to run, and only the docs and sections that stage names.

**Proposal:** `plans/0236-architecture-sweep.md`
**Overview:** `plans/0236-architecture-sweep/00-overview.md`. Read these sections before stage 001 and re-read them when a stage cites them:
- "Decisions from the user" (D1-D15)
- "Decisions made during refine" (R1-R22)
- "Dependencies"
- "Cross-doc reconciliation" (X1-X16, which **override** any workstream doc they contradict)
- "Risks"

**Workstream docs** (`plans/0236-architecture-sweep/`): `01-run-settings.md`, `02-sandbox-and-guard-removal.md`, `03-test-home.md`, `04-server-and-sessions.md`, `05-surfaces-and-demo.md`, `06-model-split.md`, `07-view-intents.md`, `08-harness.md`, `09-layout-tauri-preview.md`, `10-parity-and-cleanup.md`, `11-docs.md`. Also read `AGENTS.md` (repo root) before the first commit.

## Branch and base

- Work branch: `llm/andrew/keitora/0236-architecture-sweep`, cut from `gpui-cutover` on `old-origin` (6e85d380).
- Base for the PR: **`gpui-cutover` on `old-origin`** (the private repo). The PR goes to `old-origin`, **never** the public `origin`. Never push to `origin`. Do not push at all unless the orchestrator asks.
- Rebase onto `old-origin/gpui-cutover` at the start of implementation (D13: `gpui-cutover` is frozen, so this should be a no-op) and again before the PR is staged. Prove a rebase with `git merge-base --is-ancestor old-origin/gpui-cutover HEAD`, not with a log range.
- The PR lands by rebase-merge and keeps every focused commit (D15). Do not squash.

## Stages, in order

Implementation is **sequential**. Run one stage at a time, in this order. Each stage's file is `plans/0236-architecture-sweep/<name>.md`.

**Group (a): one way to run** (Run settings, sandbox removal, Test home, one server)

| # | File | Goal |
|---|---|---|
| 1 | `001-ci-baseline-and-layout-moves.md` | A main-identity CI job that is green on today's code, then the pure path moves (`gpui/` to `crates/`, `tools/`, `vendor/`, `patches/`, `packaging/`). |
| 2 | `002-run-settings.md` | `keitora_core::run::RunSettings` resolved once in `main` and threaded down; env reads forbidden below `main`. |
| 3 | `003-test-home-scaffolding.md` | `keitora-test-home`, `keitora-fake-agents`, the shared path helpers, `scripts/test-home.ps1`. Nothing is removed yet. |
| 4 | `004-registry-tasks-and-gate-signoffs.md` | `Home::new(&RunSettings)`, drop the live smoke and the Shared gate, allow registry and task writes on the home. |
| 5 | `005-agent-drive-and-app-signoffs.md` | Agents and drive/health requests run on the home without a switch; the live sign-off and Preview settings are deleted. |
| 6 | `006-resolution-tools-and-flows.md` | One project resolver, one tools/hooks/deps policy (closes #235), flows run on the home only. |
| 7 | `007-sessions-cli-and-sandbox-deletion.md` | One session path, no mode flags in the CLI, the sandbox module and old home constructors deleted. |
| 8 | `008-guard-shrink-and-live-gate.md` | Flow guard and server shrink, the #234 live-gate fix, managed-server start log. |
| 9 | `009-server-module-and-moves.md` | Harness lib, then the `keitora-live::server` module takes the herdr verbs and the managed lifecycle. |
| 10 | `010-gate-session-host-and-pane-source.md` | Live gate and agent vet move; session host and one recovery driver move; `PaneSource` handed out by the Sessions surface. |
| 11 | `011-detached-server-and-group-a-gate.md` | First-run writes move; the detached server (R2); **group (a) gate**. |

**Group (b): framework-agnostic and Tauri-free**

| # | File | Goal |
|---|---|---|
| 12 | `012-oracle-and-diagnostics-core.md` | Transfer-diagnostics core move (X7), the frozen Tauri-updater oracle (R16), the spike and stale perf deletions. |
| 13 | `013-tauri-removal-and-release-flow.md` | Delete `src-tauri` and the React app, install the slim Node setup, rewrite CI and the release workflow. |
| 14 | `014-preview-retirement.md` | One identity: no preview brand, channel, feature or legacy fallback. |
| 15 | `015-renames-and-group-b-gate.md` | Package and exe renames (not the model), env var renames; **group (b) gate**. |

**Group (c): deepening**

| # | File | Goal |
|---|---|---|
| 16 | `016-model-split-preparation.md` | Directory conversions and in-place wire/view splits inside the model crate. |
| 17 | `017-model-split-moves.md` | Decouple the terminal crate from the model, then move types and the rail logic out. |
| 18 | `018-view-logic-moves-and-model-removal.md` | Move the remaining view logic next to its views; delete `keitora-ui-model`. |
| 19 | `019-view-intents.md` | Rail, board and banner controllers: intents folded in the store, Surface calls in one place. |
| 20 | `020-shared-rules-and-trait-reshape.md` | Shared rules (`keitora_tasks::rules`, `keitora_surfaces::rules`), perf lease, one drive and one transfer call, drop what the seam does not carry. |
| 21 | `021-surface-traits-and-app-migration.md` | Surface traits and the `Keitora` handle; migrate the app off `Arc<dyn Backend>`. |
| 22 | `022-demo-live-split-and-contract-suite.md` | Per-Surface Demo and live structs, contract suite split, remove `Backend`. |
| 23 | `023-harness-binary.md` | `keitora-app` as a library, `keitora-harness` binary, harness modes out of the shipping CLI. |
| 24 | `024-transfer-and-registry-ports.md` | Transfer preview and confirm; registry refresh on the poll tick. |
| 25 | `025-enabled-operations-and-dead-code.md` | A test per newly enabled operation, dead code, stale wording. |
| 26 | `026-docs-and-final-gate.md` | ADRs, glossary, architecture doc, README/CONTRIBUTING/AGENTS; **final gate** before the PR is staged. |

## Sequential implementation, no deferred tests

- Each stage builds, passes its tests and commits **before the next stage starts**. Inside a stage, each commit builds and passes before the next commit.
- Behavioural tests are **never deferred**. A commit that removes or moves behaviour moves or deletes its tests in the same commit. The only tests deleted are those that assert sandbox, sign-off, Shared-gate or preview behaviour (R17), and each such deletion is named in the stage.
- A commit that is too big to review splits into a "move" commit (no assertion changes) and an "edit" commit. A `git mv` is never mixed with a rewrite of unrelated lines.
- The stage order resolves the overview's tension about renames (X6): W10a moves directories to their final names while packages keep their old names, and W10b (stage 15) renames every package except `keitora-ui-model`. Until stage 15, read a final name from the docs as the package in the **name bridge** (`09-layout-tauri-preview.md`, "Name bridge").

### Path and name bridge

Docs 01-08 and 10-11 cite pre-move paths (`gpui/backend/...`) and final package names. Map them like this until the renames land.

| Doc path or name | After stage 1 (directory) | Package until stage 15 |
|---|---|---|
| `gpui/app` / `keitora-app` | `crates/keitora-app` | `keitora-gpui` |
| `gpui/backend-api` / `keitora-surfaces` | `crates/keitora-surfaces` | `keitora-ui-backend-api` |
| `gpui/backend` / `keitora-live` | `crates/keitora-live` | `keitora-ui-backend` |
| `gpui/backend-mock` / `keitora-demo` | `crates/keitora-demo` | `keitora-ui-backend-mock` |
| `gpui/terminal`, `gpui/stream` | `crates/keitora-terminal`, `crates/keitora-stream` | unchanged |
| `gpui/updater` / `keitora-updater` | `crates/keitora-updater` | `keitora-gpui-updater` |
| `gpui/bundle`, `gpui/perf` | `tools/keitora-bundle`, `tools/keitora-perf` | `keitora-gpui-bundle`, `keitora-gpui-perf` |
| `crates/keitora-sandbox-fake` | `tools/keitora-fake-agents` | `keitora-sandbox-fake`, renamed to `keitora-fake-agents` in stage 3 |
| `gpui/model` | `gpui/model` (does not move) | `keitora-ui-model`; deleted in stage 18 |
| `gpui/vendor`, `perf/gpui-patches` | `vendor`, `patches` | n/a |

The workspace `Cargo.toml` dependency keys use the package name, so use the old package name in `-p` flags and `Cargo.toml` until stage 15.

## Test rigor

- New Rust logic ships with `#[cfg(test)]` tests **in the same commit**. Untested new logic is not done (AGENTS.md). Test names are behaviour-named sentences (`a_stock_herdr_in_another_home_is_ignored`), never task IDs.
- Per commit, all must be green before committing:
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test -p <crate>` for every crate the commit touched (and the crates that depend on a changed public item)
- At each **group boundary** (stage 11, stage 15, stage 26) the full gate runs:
  - `cargo test --workspace`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - the slim `yarn test` once it exists (it exists from stage 13; before that run the existing `yarn test` only when a stage touches `scripts/`)
  - the main-identity CI configuration (until it is deleted in stage 14)
  - a Test-home smoke: `scripts/test-home.ps1 -Launch app` and the screenshot path, on a Test home only (the screenshot path is the app's `screenshot` command until the harness binary exists in stage 23, and `keitora-harness` afterwards)
- Real-path suites (`live_flow_tests`, `live_agents`, `live_canary`) run only on Windows. macOS and Linux CI cover compile and unit tests; do not claim more.
- The Fake agents are the agents under test. Nothing launches a real `claude`, `codex` or `agy`.

## Before any build or test

Run this checklist before every `cargo`, `yarn` or smoke command in a lane. Machine safety is not optional: the user runs a live herdr and Keitora alongside.

- [ ] Strip all `HERDR_*` env vars and scratch `XDG_*` from the shell you build and test in.
- [ ] Set `TMP` and `TEMP` to `D:/scratch/<lane>-tmp`, created fresh and emptied only by exact path. Never touch C:'s `%TEMP%`.
- [ ] Run the keitora-herdr fork suite with `NoDefaultCurrentDirectoryInExePath=1`.
- [ ] Build without a quiet-minute wait and with cargo's default job count (no `-j`). Run each touched crate's full test suite once per stage.
- [ ] Never batch-kill keitora or herdr processes. Kill by exact PID only, and only a process you started.
- [ ] Never copy system binaries (`cmd.exe` etc.) and never run CLI-named fakes with `/D /C` args.
- [ ] Never touch `%APPDATA%\keitora\keitora.toml` or the user's live `~/.keitora` / herdr.
- [ ] Never launch the app against the user's live home.
- [ ] If D: drops under 150 GB free, delete only your own `target/debug/incremental` before building.

Also: tests and smokes run on a Test home (`scripts/test-home.ps1`, from stage 3), never on the live home. If a background `Bash` task is stopped, `taskkill /T` your own root PID and verify nothing is left looping before saying it is paused.

## Commit rules

- Conventional Commits: `type(scope): description`. Messages are copied or derived from the stage file.
- **No task IDs or "Stage N" in code, comments, test names or commit messages.** That means no `#0036`, `#234`, "Stage 2", and no `plans/NNNN-...` path in source. Plan documents under `plans/` are exempt. Before each commit run `git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'`; both must be empty for source and commits.
- **Placeholder names only** in fixtures, paths, mock data and commit text: `proj`, `other-proj`, `my-game`, `C:/Users/x/...`, `user@example.com`. If the denylist hook rejects a staged line, swap that text for a placeholder and retry.
- End every commit message with the trailer:

  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  ```
- Never use `--no-verify`. The pre-commit hook runs `cargo clippy` when `.rs` files are staged, so commit only after the quiet-minute check; edit and stage during the quiet window and commit once the window is quiet.
- Never push to the public `origin`. Never amend a commit that a later stage depends on; add a fix commit instead.

## WORKFLOW_STATE.json

`WORKFLOW_STATE.json` at the repo root is gitignored. Never commit it. Update it in place at every stage transition and after every commit's stage bookkeeping.

- Before starting a stage: set `implementation_progress.current_stage` to the stage file name (for example `"003-test-home-scaffolding.md"`) and `last_updated` to the current UTC time.
- After the stage's last commit is green: append that file name to `implementation_progress.completed_stages`, set `current_stage` to the next file name (or `null` after the last), and update `last_updated`.
- If a stage cannot finish: append `{ "stage": "<file>", "reason": "<one line>" }` to `implementation_progress.failed_stages`, leave `current_stage` on it, and escalate.
- Keep exactly one `WORKFLOW_STATE.json` at the root of this worktree and one task claim; do not park copies elsewhere.
- The `stages` array at the bottom of this file may be copied into `sequenced_stages`.

## Escalation and judgement calls

- **A blocking question stops the work and is reported.** Blocking means: the plan is wrong in a way that changes behaviour or safety, two rulings contradict each other and X1-X16 do not settle it, an action would touch the user's live home, or a gate cannot be met without an out-of-scope change. Stop, leave the tree clean at the last green commit, and report the question with what you checked.
- **Everything else you decide yourself.** Verify the call against its source (grep the symbol, read the file at the commit you are on; line numbers in the docs drift, symbols do not), make it, and log it in the stage file's **Implementation notes** as `call / source checked / choice`. Do not stop for naming, ordering within a stage, or a stale line number.
- Where a doc and the code disagree, the code wins for facts and the overview's X-rulings win for design. Record the disagreement in Implementation notes.
- Fill the stage file's Implementation notes with a note per commit (hash, deviations) and commit that edit with `plan(architecture): record notes for <topic>` after the stage's last code commit. This is a plan-document change, so the plan may name task numbers, but the commit message still follows the rules above.

## Known sequencing calls (made while ordering)

These resolve cross-doc conflicts found while cutting the stages. Do not relitigate them; log a deviation in Implementation notes if reality differs.

1. **Test-side work rides with the W2 family it belongs to.** 03's "Suites re-pointed" rows 6-11 are not separate commits. Each W2 commit re-points the suites of its family to a Test home in the same commit (stage 4-7 name them).
2. **`sandbox.rs` is deleted once.** 02's W2-13 and 03's final commit are the same commit (stage 7). The `OLD_MARKER` and the `gpui-sandbox` bin and script go with it.
3. **Real-server test fixtures bridge until the server moves.** 03's Pattern B wants 04's server entry point, which lands in stage 9. In stage 7 the real-server tests (`home_drive`, `home_dispatch`, `tests/common/mod.rs::start`) start the server through the surviving `sandbox_server` API using the Test home's launch env; stage 9 re-points them to `keitora_live::server::Server`. The renamed files use 02's names (`home_drive.rs`, `home_dispatch.rs`); 03's `real_server_*` names are not used.
4. **X4 narrows 04's first commit.** `scratch` and `source/scratch.rs` stay (production pane lifecycle); only `isolated/session.rs`, `isolated/guards.rs`, the guard-only helpers and `perf/` leave the terminal crate for the harness lib. `OwnedPort` goes to `server/owned.rs`. `focus/isolated.rs`'s `PatchedBoot`/`PatchedRun`/`start` move only in stage 23, when the app crate is a library.
5. **Settings-type names.** 03 calls `RunSettings::resolve_from`; 01 defines `resolve`/`resolve_with`. Use 01's names and add a `resolve_from` alias only if test-home needs it; record the choice. No `keitora-run` crate exists (X2).
6. **Model split order is 6 before 5.** The terminal crate imports `format`, `pane_overlays` and `theme_mode` from the model. Moving those into `keitora-surfaces` (which depends on `keitora-terminal` from stage 10) before decoupling the terminal would create a cycle. Stage 17 runs the terminal decoupling first.
7. **Transfer diagnostics core move is pulled forward** to stage 12 (X7) and the remaining W11 commits run in stages 24-25.

## Stage file anatomy

Every stage file has: Goal; Prerequisites (prior stages and the exact docs and sections to read); Implementation (commits in order); Validation (commands and tests that must exist and pass, plus grep checks); Exit criteria; Implementation notes (empty, for you to fill).

## stages

```json
[
  "001-ci-baseline-and-layout-moves.md",
  "002-run-settings.md",
  "003-test-home-scaffolding.md",
  "004-registry-tasks-and-gate-signoffs.md",
  "005-agent-drive-and-app-signoffs.md",
  "006-resolution-tools-and-flows.md",
  "007-sessions-cli-and-sandbox-deletion.md",
  "008-guard-shrink-and-live-gate.md",
  "009-server-module-and-moves.md",
  "010-gate-session-host-and-pane-source.md",
  "011-detached-server-and-group-a-gate.md",
  "012-oracle-and-diagnostics-core.md",
  "013-tauri-removal-and-release-flow.md",
  "014-preview-retirement.md",
  "015-renames-and-group-b-gate.md",
  "016-model-split-preparation.md",
  "017-model-split-moves.md",
  "018-view-logic-moves-and-model-removal.md",
  "019-view-intents.md",
  "020-shared-rules-and-trait-reshape.md",
  "021-surface-traits-and-app-migration.md",
  "022-demo-live-split-and-contract-suite.md",
  "023-harness-binary.md",
  "024-transfer-and-registry-ports.md",
  "025-enabled-operations-and-dead-code.md",
  "026-docs-and-final-gate.md"
]
```
