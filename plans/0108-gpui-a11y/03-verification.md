# 03: tests, perf, screenshots and the Narrator pass

Fractured from `proposal.md` (§9, §10, Risks, R1, R3, R6', R8, R9, R10, R11', R12). Stands alone.

## How tests see the tree

AccessKit is never active under the test platform. Tests use gpui-base's observation: elements
built with `.test_support()` (flags before it, `track_focus` after it) report role, label,
description, selected, expanded, toggled/checked, disabled and focused through
`window.find(id)` / `gpui_kit::test::TestQueryExt::{elements, find_by_label, find_all_by_role}`.
`live` and `modal` are checked by unit tests on `write_a11y_info` (`a11y::tests`), and the
active-only paths (synthetic children, the patched modal flag) by the Narrator pass.

## Required tests (each in the commit that adds its behaviour)

| Area | Test (file) |
|---|---|
| Toolkit | flags live/modal/disabled, merge, id kept, before-`test_support` reaches the observation; kill switch parse (`a11y.rs`) |
| Model | labels; announcer once-per-slot, drop, cancel, new drag (`a11y_labels.rs`, `rail_announce.rs`) |
| Patches | `KEITORA_PATCHES` of gpui-base and gpui-component list their patches (`a11y.rs` tests) |
| Rail roles | every row of the rail table in `02-surfaces.md` (`rail_tests.rs`) |
| Rail stops | Tab from the + walks: +, then per group toggle, grip, +, ⋯, lane buttons in order, then the dock; with the pane focused no lane button tracks a handle (`focus/tests/a11y.rs`) |
| No trap | the existing `tab_and_copy_resolve_as_the_root_and_the_pane_say` and `focus_navigation_keys_are_left_unbound` unchanged; Tab from the rail's last stop reaches the stage pane, which keeps Tab |
| Mouse | clicking a lane's folder button leaves the keyboard in the pane (R3) |
| Focus fallback | a focused lane button whose group collapses hands the keyboard to the group toggle (R6') |
| Header reveal | a header action with the keyboard makes the actions opaque (R4) |
| Announcer | pointer drag and keyboard drag produce React's pickup/move/drop/cancel strings on the `RAIL_ANNOUNCER` node; a move within the same landing says nothing new; under `ForceA11y` (first active render) a finished drag's message is gone (`rail_tests.rs`) |
| Menus | an open project menu's items are named by their labels (`rail_tests.rs`) |
| Board | every row of the board table (`board/tests.rs` / `interaction_tests.rs`) |
| Pane | Terminal role and name; overlays' roles; Cancel ring style when focused by keyboard; disabled Cancel (`focus/tests/pane_overlays.rs`) |
| Dialogs | confirm and new-worktree hosts are `Role::Dialog` named by the title with the description; new-worktree traps Tab (focus stays inside over N Tabs) and Escape returns focus to a non-pane trigger (`dialog/tests.rs`, `board/task_form_tests.rs` as fits); help card role/name, ✕ named (`help_tests.rs`) |
| Shell | view switch roles, names and selected state (`focus/tests/a11y.rs`) |
| ForceA11y layout | with `ForceA11y`, every `cached_view` site's element keeps its bounds (dock, banners, pane overlays, panes, board lanes/rows/inspector) |

## Perf (no per-frame cost)

Tests (`focus/tests/a11y.rs`, using the existing render counters: `counters::{group_renders,
rail_renders, pane_renders}`, `GroupView::renders`, `RailDock::renders`):

1. **Idle:** N `render_frame`s with nothing changed add zero group, dock and pane renders.
2. **Terminal output:** N output batches on the shown pane add zero group and dock renders, and
   the lane handles aren't tracked (R2').
3. **Caching kept:** with a11y inactive, an unrelated change re-renders no cached view that it
   didn't touch (rail groups, dock, board rows).
4. **Drag:** the announcement adds no renders beyond the drag's own.
5. **Cost under a UIA client (measured, not gated):** with `ForceA11y`, count group renders per
   output batch and report it in the final report (R1).

The perf harness (`pwsh scripts/gpui-perf.ps1 --only 'rail-idle-reduced,focus-typing-mock,rail-live-large' --runs 3`)
only if it starts within a few minutes on a quiet machine; else "perf deferred to orchestrator
quiet pass". Never `--update-baselines`. `present.rs` and `ByteStream::pump` are untouched
(checked in the diff).

## Screenshots

Visible changes: the focus rings (rail toggle/buttons, the transfer Cancel). Capture with the
existing flags (`gpui/app/src/screenshot.rs`, `--screenshot`, `--theme dark|light`, the pane
overlay demo for the transfer overlay) with the keyboard on the element, both themes; look at
them.

## Narrator

`narrator-smoke.md`: the hands-on pass, owed to the user.

## Full validation (before ready_to_land)

`cargo fmt --check`; `cargo clippy --workspace --all-targets -j 4 -- -D warnings` and with
`--features keitora-gpui/perf,keitora-gpui/screenshot`; `cargo test --workspace -j 4` (with
`KEITORA_CONFIG_HOME` and the home override on temp dirs); `yarn test`; `cargo check` per commit
from a detached checkout; `apply.ps1 -Check`; `%APPDATA%\keitora\keitora.toml` mtime unchanged.

## Restored by the loss check

- **Label work:** lane labels are built in the group's existing `Cache` (`LaneLabels`), only when
  props change; the existing `new_props_rebuild_only_the_lanes_whose_labels_changed` covers it,
  so no separate label counter (render counters show no extra renders, which is where labels are
  read).
- **Hidden panes and idle:** the existing hidden-pane zero-work tests in `focus/tests.rs` run
  unchanged (they now go through `cached_view` with a11y inactive). Idle 0%: nothing in a11y
  requests frames (no timers, notifies or subscriptions added); the idle-frames test asserts no
  renders, and the perf harness's `rail-idle-reduced` measures CPU when it runs.
- **R2' both halves:** with the pane focused no lane button is focus-tracked; with the keyboard
  in the Rail every available lane's buttons are.
- **Invariants:** a test per surface that no two observed elements share a path (GPUI panics on
  duplicate node ids under a screen reader), and no handle is tracked by two elements.
- **Pinned header:** a test pins the R7' order with a pinned header.
- **Recorded, not done here:** the gpui-pre `view.rs` a11y-node replay (R1 follow-up), toasts'
  and banners' live-region review, a terminal text model, the diff viewer's a11y, an F6 region
  key, disabled menu items. Vendored crate size (gpui-base ~6 MB, gpui-component ~5 MB)
  accepted per ADR 0003.

## Implementation notes (what changed against the plan)

- **R3 as built:** a press on a rail button never puts the keyboard on the button, but the
  press still lands on the rail's root (as it did before the rail had stops), so the keyboard
  moves from the pane to the rail; the test pins that.
- **`A11yFlags` merging:** the inherent merge methods weren't needed (nothing in production
  chains two flags); chained calls nest, which writes the same node.
- **Board:** the tag filter's trigger is named with its expanded state but isn't a Tab stop
  (it's a gpui-component `Popover` trigger); card buttons are named, not stops.
- **Screenshots:** `--demo keys:rail` and `--demo keys:transfer` (both themes) under
  `gpui/results/screens/keys-*.png`.
- **Measured cost with a UIA client attached:** 8 group renders per output batch for 4
  groups (each group twice), from `the_cost_under_a_screen_reader_is_measured`.
