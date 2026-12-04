# 002 — model: updates, agent updates, recovery helpers

**Sequential.** After 001; before 004 (the backend reuses these wire types). Pure logic, no GPUI.
Rules: `000-prompt.md`.

## Goal

The updater reducer and banner rules, the agent update banner rows and outcome copy, and the recovery
banner helpers, ported from `lib/updates.ts`, `lib/agentUpdates.ts` and `lib/recovery.ts` with their tests.

## Prerequisites

- 001 committed (not needed by the code; keeps the order).

## Implementation

Proposal sections "App update banner" (Model), "Agent update banner" (Model), "Recovery banner" (Model),
"React tests to port", "Tests" (Model).
1. `gpui/model/src/updates.rs`: the wire types (`Serialize + Deserialize`), `UpdatesState`,
   `UpdatesAction`, `reduce`, `is_busy`, `BannerTone`, `UpdateBanner`, `banner_of`, `install_label`,
   `format_progress` (over `format::format_bytes`), `toast_for`, `install_update`. Reducer rules and
   strings exactly as written (Unicode `…`).
2. `gpui/model/src/agent_updates.rs`: wire types with `agents: BTreeMap<CliKind, AgentUpdateEntry>`,
   `AgentUpdatesSnapshot::default()`, `LaterMap`, `AgentBannerRow`, `banner_rows`,
   `update_disabled_reason`, `OutcomeCopy`, `run_outcome_copy`.
3. `gpui/model/src/recovery.rs`: `HERDR_NOT_FOUND`, `banner_visible`, `banner_resume_label`,
   `banner_count`, `banner_busy` next to the existing helpers.
4. `lib.rs`: `pub mod agent_updates, updates` (perf and keymap come in 003).
5. Ports (names kept in snake case): `updatesReducer` 10, `bannerOf` 6, after a failed apply 2,
   `installLabel` 1, `formatProgress` 2, `installUpdate` 3, `toastFor` 2; `bannerRows` 5,
   `updateDisabledReason` 2, `runOutcomeCopy` 3; `bannerVisible` 2, `bannerResumeLabel` 1, `bannerCount`
   1; plus `banner_busy` and the wire round-trips (JSON shaped like the Tauri serializer's test fixtures,
   `updater/mod.rs:976-1030`, re-serialized to the same value).

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-model
cargo clippy -j 4 -p keitora-ui-model --all-targets -- -D warnings
```
Expected: all pass; the ported test count matches the table above (27 + 26 + 23 sources, only the listed
blocks); `git status` shows only `gpui/model/**`.

## Commit

```
feat(model): port the update, agent update and recovery banner rules with their tests

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
