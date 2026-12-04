# 01: the a11y toolkit, the kill switches and the vendored patches

Fractured from `proposal.md` (§1, §7 patches, "Patch order", R1, R5, R9, R12, R11'). Stands alone.

## A. `gpui/app/src/a11y.rs` (new; `mod a11y;` in `main.rs`)

| Item | Contract |
|---|---|
| `KILL_SWITCH = "KEITORA_A11Y"`, `inaccessible(Option<&str>) -> bool` | true for `off`, `0`, `false` (trimmed, any case); false otherwise and for unset |
| `A11yFlags<E>` + `A11yFlagsExt::{a11y_live(), a11y_modal(), a11y_disabled(bool)}` | wraps any `Element`; forwards `id`, `source_location`, layout, prepaint, paint, `a11y_role`, `a11y_synthetic_children`; `write_a11y_info` calls the inner one, then `set_live(Live::Polite)` / `set_modal()` / `set_disabled()`. Forwards `InteractiveElement`, `StatefulInteractiveElement`, `Styled`, `ParentElement`, so it sits **before** `.test_support()` and the chain goes on. Inherent methods of the same names on `A11yFlags` set the flag on the same wrapper (no nesting) |
| `ForceA11y` (a `Global`) and `active(window, cx)` | `window.is_a11y_active() \|\| cx.has_global::<ForceA11y>()`; tests set the global to render the active path |
| `cached_view(view: impl Into<AnyView>, style, a11y: bool) -> AnyElement` | `a11y == false`: `view.cached(style)`. `true`: `div()` with `*style() = style`, child `view` |
| `tab_stop(e, &FocusHandle, ring: Hsla) -> E` | `e.track_focus(h)`, left mouse down `prevent_default` (a press never moves the keyboard), `focus_visible(border_color(ring))`. Call after `.test_support()`. The handle must be made with `.tab_stop(true)` |

Production `.cached` sites routed through `cached_view` (the only ones outside tests):
`rail.rs` (groups in `RailView::render`, the dock in `RailDock::element`), `board/mod.rs` (open and
done lanes, rows, inspector), `focus/mod.rs` (`overlay_child`, `pane_frame`, the banners),
`focus/app_overlays.rs` (`body_overlays(a11y)`). `FocusShell` gets an `a11y: bool` field set at
the top of `render` from `a11y::active`.

Kill switch: `main.rs` builds the app with
`Application::new_inaccessible(gpui_kit::platform::current_platform(false))` when
`a11y::inaccessible(env KEITORA_A11Y)`, else `gpui_kit::application()`.

## B. Model text (`gpui/model/src`)

- `a11y_labels.rs` (new, `pub mod a11y_labels;`): `shell_label()`, `reorder(key)`,
  `new_worktree(key)`, `group_actions(key)`, `group_body(key)`, `lane_folder(name)`,
  `lane_shell(name)`, `lane_diff(name)`, `lane_collapse(collapsed)`, `inspector_toggle(collapsed)`,
  `pane(lane)` ("{worktree} terminal, {project}"; no `/` → "{lane} terminal"). Each with a test.
- `rail_announce.rs` (new, `pub mod rail_announce;`): `Announcer { spoken: Option<usize> }`;
  `start(key, from, n)`, `moved(key, slot, from, n) -> Option<String>` (once per new landing
  position), `dropped(key, slot, from, n)`, `cancelled(key)`; React's four strings exactly
  (`RailProjects.tsx:209-223`). `landing = rail_drop::landing_index(slot, from) + 1`.

## C. Vendored patches (ADR 0003)

Layout (agreed with tibs-b0): `perf/gpui-patches/apply.ps1` holds a table of rows
`{Name, Version, Patches, Leave}`, applied and checked in this order, with `-Check` and
`-Crate <name>`:

1. `gpui-pre-windows` 0.3.14, `perf/gpui-patches/*.patch` (0001, 0002; unchanged)
2. `gpui-pre` 0.3.14, `perf/gpui-patches/gpui-pre/` (tibs-b0's row, `Leave = examples`; added by
   whichever of us lands second)
3. `gpui-base` 0.11.0, `perf/gpui-patches/gpui-base/0001-dialog-a11y.patch`
4. `gpui-component` 0.11.0, `perf/gpui-patches/gpui-component/0001-dialog-a11y.patch`, then
   `0002-menu-item-names.patch`

Each vendored copy: `gpui/vendor/<crate>/` = published source (minus `.cargo_vcs_info.json`,
`.cargo-ok`) + patches, with `PATCHED.md` (Apache-2.0 §4(b) notice, patch/file table). Root
`Cargo.toml`: `[patch.crates-io]` entries and `exclude` entries for both. Modified files start
with the "Modified by Keitora" notice; each changed region is marked `Keitora patch`.

| Patch | Change |
|---|---|
| gpui-base 0001 | `src/dialog.rs`: field + `pub fn accessibility_description`; in the host chain, when `keitora_a11y_patches()`: `aria_description(desc)` and `a11y_synthetic_children(\|b\| b.parent_node().set_modal())`. `src/lib.rs`: `pub const KEITORA_PATCHES`, `pub fn keitora_a11y_patches()` (env `KEITORA_GPUI_A11Y` != `stock`, read once), its parse and a test |
| gpui-component 0001 | `src/dialog/dialog.rs`: `BaseDialogRoot::{accessibility_label, accessibility_description}` (Dialog arm forwards, AlertDialog arm unchanged); `Dialog::{accessibility_label, accessibility_description}` apply to `base` when the switch is on. `src/lib.rs`: `KEITORA_PATCHES` |
| gpui-component 0002 | `src/menu/popup_menu.rs`: `ElementItem { label: Option<SharedString>, .. }`, `PopupMenuItem::accessibility_label` (ElementItem only, switch on), `a11y_label()` returns it. `src/lib.rs`: the patch in `KEITORA_PATCHES` |

Regenerating: patches are diffs against the published crate with the earlier ones applied; for
gpui-component 0001 the intermediate tree is the published source plus 0001's files.
`pwsh -File perf/gpui-patches/apply.ps1 -Check` must print "matches" for every crate.

## Validation

`cargo test -p keitora-ui-model` (labels, announcer), `cargo test -p keitora-gpui a11y::`
(flags, kill switch), `apply.ps1 -Check`, an app test that `gpui_kit::base::KEITORA_PATCHES` and
`gpui_kit::component::KEITORA_PATCHES` list the patches.
