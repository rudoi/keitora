# 007 — recovery banner and the `recovering` fixture

**Sequential.** After 006 (shares `BannerStack`); before 008. Rules: `000-prompt.md`.

## Goal

The recovery strip, first in the stack, in every phase's copy and style, plus the `recovering` scenario
that gives screenshots and manual runs a stable Paused state.

## Prerequisites

- 006 committed. Re-read `gpui/backend/src/scenario.rs:19-27` and the scenario tests that loop over
  `SCENARIOS` and `FIXTURES`.

## Implementation

Proposal sections "Recovery banner" (Reason text, Fixture, View, state machine; including "The `offline`
scenario now shows the banner"), "Risks" 2 and 3.
1. `BannerStack` reads `daemon_recovery()` plus `Event::DaemonRecovery` (already read in 006 for the
   disabled reason); render the strip from `banner_visible`, `banner_busy`, `banner_count`,
   `banner_resume_label`. Paused solid style (`RailTheme.busy`, `board.on_accent`), tinted otherwise,
   `spinner(ids::RECOVERY_SPINNER, 12., ..)` while busy, an empty `flex_1` spacer for a missing reason.
   Resume calls `recovery_resume_now`; failure `toast::failure(cx, Some("Resume failed"), &e)`.
2. `gpui/backend/fixtures/recovering.json` exactly as written; `SCENARIOS` to `[&str; 5]` and
   `FIXTURES` to `4` in `scenario.rs`; the CLI picks it up through `SCENARIOS`.
3. Tests: `each_phase_has_its_copy_spinner_count_and_label` (table-driven over the state machine),
   `a_missing_reason_still_shows_count_and_button`, `paused_uses_the_solid_style`, `resume_calls_the_backend`,
   `a_failed_resume_toasts`, `herdr_not_found_hides_the_strip`; complete
   `strips_stack_recovery_then_update_then_agent`; `the_recovering_scenario_loads` via the scenario loops;
   in `focus/tests.rs`, the offline test's new assertion (`herdr server exited` and `Resume now` show);
   `a_banner_appearing_causes_at_most_one_pane_resize` (driven by `simulate_next_frame`).

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-backend -p keitora-gpui
cargo clippy -j 4 -p keitora-ui-backend --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: all pass; the committed `gpui/results/screens/offline-*.png` are not modified.

## Commit

```
feat(gpui): show the recovery banner and add a recovering scenario

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
