# 0013 — Rail header: fade dark spot, sticky-header jump on overscroll

## Goal

Fix two visual glitches in the rail's project-group header:

1. **Dark spot before the grip.** On hover, a dark vertical smudge shows just left of the
   header's action buttons (grip, +, ⋯). It stands out most on the active group.
2. **Header jumps on overscroll.** Scrolling past either end of the rail makes a pinned
   (sticky) group header slide with the scroll for a frame and then snap back. The rail
   should stop hard at its ends, with the header holding still. (The user chose this
   option: no rubber-band effect.)

## Scope

**In:**
- The fade behind the header actions (`head_actions`, `crates/keitora-app/src/group.rs`).
- The scroll offset the rail uses to work out the sticky-header pins (`Rail::pin_headers`,
  `crates/keitora-app/src/rail/mod.rs`; `RailStore::header_pins`, `crates/keitora-app/src/store.rs`).
- Unit tests for the new clamping logic.

**Out:**
- Elastic or rubber-band scrolling of any kind (GPUI has none, and we aren't adding it).
- Changes to vendored GPUI (`vendor/gpui-pre`).
- Other scroll containers (focus pane, settings, perf overlay).

## Root causes

### 1. Gradient from transparent *black*

`head_actions` paints its fade as
`linear_gradient(90°, stop(TRANSPARENT, 0), stop(head_bg, 0.15))`. `TRANSPARENT`
(`theme/color.rs`) is `rgba(0,0,0,0)`. GPUI interpolates the stops without premultiplying,
so the colour passes through dark grey with partial alpha on its way from black to
`head_bg`. That band is the smudge. It contrasts most with the lighter
`active_head_bg`. CSS has the same issue with `transparent` in older engines.

### 2. Pins computed from the unclamped offset

GPUI's scroll-wheel listener (`vendor/gpui-pre/src/elements/div.rs`,
`paint_scroll_listener`) adds the wheel delta to the scroll offset **without clamping**. The
clamp to `[-max, 0]` only happens at the next layout (`div.rs`, the `scroll_max` clamp in
prepaint). The rail's `render` calls `pin_headers` **before** that layout, on purpose (so a
pin is never a frame late). It reads `-scroll.offset().y` as `view_top`. When a scroll goes
past an end:

- **Bottom:** `view_top` > the real maximum, so a pinned header is pushed further down its
  card for that frame. The layout then clamps the list, so the list doesn't move but the
  header did. Next frame it snaps back.
- **Top:** `view_top` < 0 changes no pin. The first card's `head_top` is
  `LIST_PAD + card_border` > 0, so nothing is pinned at 0 or below. The visible bug is the
  bottom end only. The top is clamped too, for consistency: `drag_to` and `set_layout` read
  the raw offset.

Trackpad momentum sends a stream of these events, so the header shakes visibly at the
bottom.

## Technical design

### Fix 1: fade from a transparent `head_bg`

Start the gradient at `head_bg` with alpha 0 instead of `TRANSPARENT`. Add
`Rgba::with_alpha(self, a) -> Rgba` (`theme/color.rs`; `Rgba` is `Copy` with pub fields and
has no alpha helper yet). Pull the fade into `fn head_fade(head_bg: Rgba) -> Background` in
`group.rs`, whose first stop is `head_bg.with_alpha(0.0)`. GPUI's `Background` fields are
`pub(crate)`, so tests check `with_alpha` rather than the built gradient.
GPUI's `ColorSpace::Oklab` option was considered and rejected: it still interpolates
non-premultiplied alpha from black, so it would still darken.
Interpolation then changes only alpha, so no dark band. The drag-state override
(`.when(p.dragging, |d| d.bg(hsla(TRANSPARENT)))`) is a solid fill, not a gradient. It
stays.

### Fix 2: clamp the pinning offset to the real scroll range

Clamp the scroll offset to the scrollable range **before** pinning, so the pins (and the
layout-tracking that reads `scroll_y()`) see the same offset the layout will settle on.

- Add a pure function in `rail/group_view.rs` next to `header_pins`, for example
  `clamp_view_top(view_top: f32, content_h: f32, view_h: f32) -> f32`. It returns
  `view_top.clamp(0.0, (content_h - view_h).max(0.0))`.
- `content_h` comes from the model, the same source the pins already use:
  `RailStore::content_height() -> Option<f32>` =
  `2·LIST_PAD + Σ p.height + (n−1)·group_gap`. Compute it directly, not from the
  `card_tops()` scan state, which adds a trailing gap after the last card. `p.height`
  already includes the card borders, and the absolute drop line adds nothing. It returns
  `None` when there are no groups: the empty/loading placeholder's height isn't in the
  model, so the clamp is skipped there.
- `view_h` is `scroll.bounds().size.height`. Before the first layout (zero bounds), skip
  the clamp and keep the current behaviour. The bounds are the previous frame's, so on the
  first frame after a resize the clamp uses the old height. That is benign: any offset was
  set against the old range.
- Put the clamp in one rail method (`clamp_scroll`) that writes the clamped offset back,
  called at the top of `render` before `pin_headers`. `set_offset` only writes a RefCell,
  with no notify, so this can't loop.
- In `Rail::render`, before `pin_headers`: if the handle's offset is outside the clamped
  range, write the clamped value back with `scroll.set_offset(...)`. Then the pins, the
  layout and `record_layout` all agree for the frame, and the wheel delta past the end is
  simply dropped. That gives the hard stop the user asked for.

**Why the model's content height, not `ScrollHandle::max_offset()`:** `max_offset` is from
the *previous* layout. After a group expands, `reveal_selected` may set an offset past the
old maximum to show the new lanes. Clamping to a stale maximum would cut that reveal
short. The model heights are already up to date for this frame (that's why the pins use
them).

**Drag auto-scroll and reveal** set offsets through the same handle. Both aim for
in-range targets already (`reveal_target` floors at 0; auto-scroll steps within the
list). The clamp is a no-op for them, which the tests check.

## Tests

- `clamp_view_top`: in range is unchanged; negative → 0; past the end → max; content
  shorter than the view → 0; exact edges.
- `RailStore::content_height`: `None` for 0 groups; 1 and n groups count the gap n−1
  times.
- Rail-level (`rail/tests.rs`, `open_sized` + `scroll_to`): with the large demo, after a
  draw the model max matches `scroll_handle().max_offset().y` to within 0.5px (layout
  rounds). `scroll_to(max + 200)` leaves the last open group's pin equal to its value at
  exactly `max`. Choose a group whose pin at `max` is below its `room`, or `.min(room)`
  hides the bug. A negative offset is clamped to 0.
- An animated reveal on a long list still reaches its target (the clamp is a no-op for
  reveal).
- `Rgba::with_alpha` keeps r,g,b and sets a. Check the fade visually with a harness
  screenshot.

## Validation

- `cargo test -p keitora-app` during implementation; `cargo test --workspace` and
  `yarn test` once in Testing.
- Harness screenshot of a hovered active and inactive header (no dark band).
- A manual overscroll check on a Test home build: the header holds still at both ends.

## Dependencies

None. This is self-contained in `keitora-app`.

## Risks

- **Wrong content height** (off by a padding or gap): the clamp would cut off the last few
  px of the list or still allow a small overscroll. Mitigation: the `content_height` tests,
  and a check against `scroll.max_offset()` after layout in a rail test.
- **Writing the offset from render**: `set_offset` during render is already done by
  reveal/auto-scroll from other paths. Clamping is idempotent, so it can't loop.

## Open questions

None. The user picked the hard-stop behaviour.

## Complexity

**Small**: `group.rs`, `theme/color.rs`, `rail/mod.rs`, `rail/group_view.rs`, `store.rs`,
`rail/tests.rs`. One subsystem. Fracture, Singletonize and Loss check are skipped.
