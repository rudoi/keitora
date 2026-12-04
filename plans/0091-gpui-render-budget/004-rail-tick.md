# 004 — the rail's tick: rebuild only what changed

**Goal.** A tick that changes daemon stats, or anything the groups don't read, costs no group
rebuild and no rail-root render; `focus_target()` and `board_inputs()` are rebuilt only when their
sources changed. Proposal D5–D7 as revised by V9 and V10.

**Prerequisites.** 003 committed. Read `gpui/app/src/store.rs` (`apply_all`, `set`, `recompute`,
`build_input`, `props_for`, `dock_model`, `focus_target`, `board_inputs`, `Changes`),
`gpui/app/src/rail.rs` (`sync`, `render`, `dock`), `gpui/backend/src/mock.rs` (the tick's batches).

## Implementation

1. **Profile first.** In a test-only or perf-only micro-benchmark (a `#[test] #[ignore]` timing loop
   over `RailStore::apply_all` with the `large` scenario's tick batches is enough), measure the
   share of one tick spent in `build_input`/`build_groups`, `props_for`, `GroupView::set_props`
   (`Cache::new`), `focus_target` and `board_inputs`. Record the split in `perf.md`. It decides
   whether step 4 is built.
2. **Group-affecting slots (V9).** `set` reports which slot changed (an enum or bitset).
   `apply_all` rebuilds groups (`recompute`'s group half) only when a group-affecting slot changed
   or `labels_until` expired; it always recomputes the dock (`dock_model`). Read `build_input` and
   `props_for` to classify every `Update` variant; a test pins the classification (each variant →
   affects groups or not) and a test shows a stats-only batch leaves every group's `Arc` and props
   untouched and sets only `dock_changed`.
3. **`RailDock` view.** The dock becomes its own entity drawn `.cached()` by the rail root; the
   store's dock changes notify the dock entity only; the rail root re-renders on list changes only.
   Test: a stats-only update re-renders the dock and neither the rail root (`counters::rail_renders`)
   nor any group.
4. **Change-gated `focus_target` / `board_inputs` (V10).** Compute each only when one of its source
   slots changed in this batch (current project, worktrees, sessions, selection, daemon, and
   whatever else they read); otherwise keep the last value. The emitted events stay identical: test
   that an unrelated update emits neither `Focus` nor `Board` and does not rebuild them (a counter
   under `#[cfg(test)]`), and that a sessions change still emits `Board` when the inputs differ.
5. **Only if step 1 shows `Cache::new` is ≥ 20% of apply:** reuse each lane's `LaneLabels` when the
   lane's name, `LaneModel` and hint badge are unchanged, and the group-level ids/monogram/palette
   when the key and theme are unchanged. Test: one changed lane rebuilds one `LaneLabels`. If it
   isn't built, say so in `perf.md` with the number.

## Validation

- Tests and clippy as in `000-prompt.md`.
- `pwsh scripts/gpui-perf.ps1 --only 'rail-live-large,focus-live-large,rail-drag,board' --runs 3 --no-confirm`;
  record tick apply/draw before and after in `perf.md`.

## Commit

`perf(gpui): keep stats and unrelated updates out of the rail's group rebuild`
