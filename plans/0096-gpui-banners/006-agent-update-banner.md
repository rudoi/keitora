# 006 — agent update banner

**Sequential.** After 005; before 007. Rules: `000-prompt.md`.

## Goal

The agent update rows and the outcome row inside `BannerStack`, hidden while the app update banner shows,
with `update`, `skip this version`, `later`, copy and the outcome buttons wired.

## Prerequisites

- 005 committed (the stack, the store, `toast::failure` usage).

## Implementation

Proposal sections "Agent update banner" (Store, Interactions, Toast kinds), "BannerStack", "Ids".
1. `BannerStack` gains `agent`, `later`, `run`, `run_seq`, `outcome_dismissed` and the event task for
   `AgentUpdatesStatus` and `AgentUpdateRun` (subscribe first, then seed from `agent_updates_status()`
   only if no status event arrived). Render order: the update strip, then, only when it is `None`, the
   outcome row and `banner_rows`.
2. `update` records `UiStub::AgentUpdate(cli)`, disabled by `update_disabled_reason(row, recovery.phase)`
   with a `Tooltip` (recovery still defaults to healthy until 007 reads it; wire `recovery.phase` now by
   reading `daemon_recovery()` into the stack). Skip, later and the guidance chip with the copy button
   (`write_to_clipboard`, `Toast::success("Copied")`). Outcome `restart {cli} sessions`: dismiss first,
   call `agent_update_restart`, the honest toasts (zero keys `No {cli} sessions to restart`; N keys the
   "will restart once pane restarts are ported" text); `dismiss`.
3. Style per "Agent update banner: Style" (disabled opacity 0.45, chip, copy button).
4. Tests: `strips_stack_recovery_then_update_then_agent` (the agent half now; the recovery half is
   completed in 007), `the_agent_banner_returns_once_the_update_is_dismissed`,
   `agent_update_is_disabled_while_recovering_or_without_a_command`, `skip_replaces_the_snapshot`,
   `a_failed_skip_toasts`, `later_hides_until_a_newer_release`, `copy_writes_the_guidance_and_toasts_copied`,
   `the_outcome_row_restarts_with_an_honest_toast`, `a_new_run_brings_the_outcome_row_back`.

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: all pass; no test removes or weakens a 005 test.

## Commit

```
feat(gpui): show agent update rows and the update outcome row under the title bar

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
