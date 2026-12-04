# 003 — model: perf view and help rows

**Sequential.** After 002; before 004. Pure logic. Rules: `000-prompt.md`.

## Goal

The perf overlay's wire types and view model (sorting, grouping, attribution, sparkline coordinates) and
the help overlay's row rules, with every ported test.

## Prerequisites

- 002 committed. #98 status re-checked: if it landed with its own table type, `keymap.rs` here keeps only
  the rules (`help_rows`, `key_chips`) that its table can feed.

## Implementation

Proposal sections "Perf overlay" (Model), "Keybinding help" (Model), "React tests to port", "Tests"
(Model).
1. `gpui/model/src/perf.rs`: wire types, `HISTORY_LEN`, `PerfSortKey/Dir`, `PerfSort`,
   `DEFAULT_PERF_SORT`, `next_sort`, `io_of`, `name_of`, `name_cmp` (case-insensitive, lowercase first on a
   tie, not numeric), `mem_fraction`, `PerfGroup`, `PerfPinned`, `PerfView`, `build_perf_view` (follows
   `perf.ts:83-112`; ties by `name_cmp` ascending regardless of direction; `attributed_share` `None` below
   0.05), `toggle_in_set`, `sparkline_points` (coordinates, no string form).
2. `gpui/model/src/keymap.rs`: `HelpGroup`, `HELP_GROUPS`, `HelpEntry`, `Chip`, `HelpRow`, `HelpSection`,
   `help_rows(entries, mac)`, `key_chips(keys, mac)` with the symbol map.
3. `lib.rs`: `pub mod keymap, perf`.
4. Tests: all 16 of `lib/perf.test.ts` ported; `name_cmp` (`is_case_insensitive_with_lowercase_first`,
   `is_not_numeric`); `help_rows` (`collapses_worktree_select_into_one_row_at_its_position`,
   `keeps_table_order`, `drops_an_empty_group`); `key_chips` (`maps_symbols`,
   `uses_the_platform_modifier`); wire round-trips against the `perf/mod.rs:349-399` fixtures.

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-model
cargo clippy -j 4 -p keitora-ui-model --all-targets -- -D warnings
```
Expected: all pass; `git status` shows only `gpui/model/**`.

## Commit

```
feat(model): port the perf overlay view model and the keybinding help rules with their tests

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
