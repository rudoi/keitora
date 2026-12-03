# 0100 — GPUI rail parity gaps and the attention latch

Branch `llm/andrew/keitora/0100-gpui-rail-gaps`, off gpui-poc `71e46b9c`. Task #100, row #100 of
`plans/gpui-poc-completion.md`. The rail's parity list already names all five gaps
(`plans/0084-gpui-rail/parity.md`).

## Goal

1. Port `attention.ts`'s latch and acknowledgement rules, with its 47 tests (37 still unported)
   and the 5 hook tests. The GPUI app then derives attention from sessions, as React does,
   instead of reading a map the backend feeds.
2. Close the rail's parity gaps:
   - the tile turning into a chevron;
   - the sticky group header;
   - scrolling the selected lane into view;
   - keyboard reorder;
   - the marquee for long titles. Its model, measurement and the static fallback land here; the
     animation does not (D8).

## What exists

- `gpui/model/src/attention.rs` already has these: `ShellView`, `is_worktree_focused`,
  `should_suppress_notification`, `escalation_body`, `AttentionWatch` (news with baselines and
  pruning), routing and toasts. That covers 10 of `attention.test.ts`'s 47 tests.
- **Attention today:**
  - `Backend::attention()` serves a map. The mock feeds it from fixtures and a test knob, and the
    real backend returns it empty.
  - The store reads it as `Read::Attention`. From there it drives the lanes, the news and the
    badge.
  - The badge counts every attention key, because nothing acknowledges.
- **Rail:**
  - `rail_group_view::sentinel_above`, `rail_drop::{step_slot, slot_target_y}` and the layout
    heights are ported and tested but unused.
  - The list is a plain `overflow_y_scroll` of cached group views sized from the model, with
    card bounds recorded at prepaint.

## Decisions

- **D1. The latch rules go into `attention.rs` as pure functions:**
  - `latch_idle_from_turn`, `latch_state`, `DriveFacts` and `drive_facts`;
  - `needs_input`, `classify_attention`, `next_acknowledged` and `project_changed`.

  They use React's names and semantics. All 37 unported tests are ported one-to-one; the
  `it.each` table becomes one table-driven test. The module doc stops saying the latch isn't
  ported.

- **D2. `AttentionLatch`, a stateful model tracker (the `useAttention` hook without React).**
  - It holds the previous state per worktree, the latch, the previous drive facts, the
    acknowledgements and the project.
  - `update(project, ready, sessions, focused) -> AttentionView { kinds, badge }`.
  - It follows the hook's rules:
    - a project change or empty sessions resets it;
    - the first view seeds silently;
    - a newly seen worktree is a baseline;
    - a stale row keeps its last state;
    - the latch and the acknowledgement work as in React;
    - a worktree that is gone is pruned;
    - the badge counts worktrees that need input and aren't acknowledged.
  - News stays with `AttentionWatch` (the existing tested half), now fed the derived kinds. React
    only acknowledges a focused worktree, which is suppressed anyway, so acknowledgement changes
    the badge and never the news.
  - The 5 hook tests from `attention.hook.test.ts` port as `AttentionLatch` tests, plus a
    project-change reseed test.

- **D3. The store derives attention; the seam method goes.**
  - The store feeds `AttentionLatch` from each sessions read, but only for sessions of the
    active project while it is ready. This replaces the batch-carried-attention guard.
  - `snap.attention` becomes the derived kinds, and the badge uses `AttentionView::badge`.
  - `Backend::attention`, `Read::Attention`, `Update::Attention` and the real backend and
    contract entries are removed. The fixtures' `attention` field becomes session-state seeds
    where a test needs one.
  - The mock gains `set_session(project, worktree, state, agent)`, and `set_attention` goes. The
    rail, focus and shell attention tests move to it.
  - **New behaviour, deliberate (React parity):**
    - the mock ticker's busy→idle now raises a finished attention, a toast and the badge;
    - viewing a finished worktree in Focus or Grid with the window focused acknowledges it, so
      the badge drops.
  - Perf baselines for the rail suites may move because more lanes pulse. They aren't
    re-recorded here (`--update-baselines` is off limits), so the orchestrator is told which
    suites to reseed.

- **D4. The shell tells the rail what the user is viewing.** `RailView::set_viewing(ShellView,
  app_focused)` is called from the focus shell's view change and from window activation. The
  store's acknowledgement needs it. A root rail (`--view rail`) counts as Board, as it does for
  attention today.

- **D5. Sticky header.**
  - A pure `header_pins(cards, view_top, view_height, head_height) -> Vec<Option<f32>>` in
    `rail_group_view.rs`. It gives each open group's header offset while the card's top has
    scrolled past the view top, pushed up as the card's bottom passes. `sentinel_above` is now
    used for the stuck state.
  - `GroupView` takes `pin: Option<f32>` outside its props. A pinned header draws:
    - over the lanes, as the card's last child, at the offset;
    - with the stuck palette: `card_bg_pinned` (the hue at 6% over `bg0`, 5% over `bg1` in the
      light theme), the lift shadow and flat top corners;
    - with the open hairline hidden.
  - Drag geometry adds the pin offset to header spans, so insertion near the top stays right.
  - Pins are recomputed from the scroll offset in the rail's prepaint, using the bounds the rail
    already records, and pushed only when they change. Only the groups whose pin changed
    re-render.

- **D6. The chevron tile.**
  - The monogram and a `chevron-right` icon share the tile.
  - On `group_hover(HEAD_GROUP)` the monogram hides and the chevron shows.
  - An open group's chevron is rotated 90° by a static transformation (opening re-renders
    anyway). Hover is instant, an existing cut that GPUI has no CSS transitions for.
  - The focus-visible half comes with the toggle's focus handle in #108, the accessibility work.

- **D7. Scroll the selected lane into view.**
  - Pure `lane_span(props, key, lane, metrics)` and `reveal_offset(span, view_top, view_h,
    pad_top)` with "nearest" semantics. `pad_top` is the open header height + 2 + 8, matching
    `scroll-padding-top`.
  - It fires only when the selected lane, the active key or whether the active group is open
    changes. It is skipped while a drag runs.
  - The scroll is smooth through a short eased offset loop like `AutoScroll`, or a jump under
    reduced motion. Targets come from the model's heights, not last frame's bounds.

- **D8. The marquee: model and measurement now, the animation after #91's GPUI patches.**
  - GPUI can't move glyphs in the scene today: `TimedTransformation` exists only on `svg()`,
    with no start time or hold. Animating by re-render conflicts with #91's scene-pulse rule.
  - So this task ports and tests `marquee_shift(text_w, box_w)` (text + 32 when it overflows)
    and `marquee_duration(shift)` (`max(4, shift / 40 / 0.86)` s).
  - It also measures overflow per lane at prepaint and keeps the static ellipsis.
  - The animated render (glyph sprites with a start time and a hold, in #91's patch set) is
    recorded as a follow-up for the orchestrator. Nothing here moves on hover.

- **D9. Keyboard reorder with a local binding seam.**
  - The grip gets a focus handle, a tab stop and the key context `RailGrip`, with actions
    `ReorderPickUp`, `ReorderUp`, `ReorderDown`, `ReorderDrop` and `ReorderCancel`.
  - They are bound in one `bind_reorder_keys`, matching dnd-kit:
    - Space or Enter picks up;
    - Up and Down step;
    - Space, Enter or Tab drops;
    - Escape cancels.
  - #98's keymap can fold that function into its table. The context is local, so it doesn't
    collide with the shell's Ctrl+Up/Down.
  - **The drag:**
    - `DragState.keyboard` keeps the orphan-drag cancel and the pointer tracking off a keyboard
      drag. The arrows run `step_slot`.
    - Each step scrolls the line into view with D7's reveal.
    - The lifted copy is hidden, so only the line and the dimmed group show.
    - A drop runs the existing save path, with `LatestWins` and the rollback on failure.
  - The announcement strings port as pure functions with tests, for #108 to wire to a screen
    reader. Clicking the grip focuses it, so a click then Space works.

- **D10. Out of scope:**
  - the marquee animation (D8);
  - the chevron's focus-visible state and screen-reader output (#108);
  - CSS-style hover transitions;
  - any change to #91's pulse path;
  - #99's grid.

  The grid isn't needed: `ShellView::Grid` already exists, so acknowledgement and suppression
  are right once grid is live.

## Tests

- **T1.** The 37 latch tests (D1).
- **T2.** The 5 hook tests plus a project reseed test (D2).
- **T3.** Store and app tests for attention:
  - a ticker busy→idle gives one toast and a badge;
  - viewing it in Focus clears the badge, Board doesn't, and an unfocused window doesn't;
  - a waiting session shows on its lane;
  - another project's sessions never count;
  - the migrated rail, focus and shell attention tests.
- **T4.** `header_pins`:
  - pin;
  - push-up near the bottom;
  - a collapsed group never pins;
  - above the list;
  - two groups.

  A rail test checks that scrolling pins the right header and a click on the pinned header
  toggles it.
- **T5.** A chevron test: hover shows the chevron, and open rotates it.
- **T6.** `lane_span` and `reveal_offset` units (above, below, already visible, padding). A rail
  test checks that Ctrl+N to a lane below the fold scrolls it in, and an unrelated tick doesn't
  scroll.
- **T7.** Keyboard reorder:
  - Space, Down, Down, Space reorders and saves;
  - Escape restores;
  - Tab drops;
  - a failed save rolls back;
  - a keyboard drag survives renders (the orphan cancel ignores it);
  - the announcement strings.
- **T8.** Marquee math, and overflow measured only for overflowing text.

## Commits (each builds and tests on its own)

1. `plan(gpui): propose the rail gaps and the attention latch`.
2. `feat(gpui-model): the attention latch rules` (D1, T1).
3. `feat(gpui-model): an attention tracker` (D2, T2).
4. `feat(gpui): derive attention from sessions` (D3, D4, T3), which removes the seam method.
5. `feat(gpui): sticky group headers` (D5, T4).
6. `feat(gpui): the group tile turns into a chevron` (D6, T5).
7. `feat(gpui): scroll the selected lane into view` (D7, T6).
8. `feat(gpui): reorder projects from the keyboard` (D9, T7).
9. `feat(gpui): measure lane titles for the marquee` (D8, T8).
10. `docs(gpui): rail parity`, which updates `parity.md` and `FRICTION.md`.

## Risks

- **Rebase over #91,** which rewrites `group.rs`, `store.rs`, `rail.rs` and `motion.rs`
  (slot-gated rebuilds). Derived attention must be a slot the groups read. The pins and the
  chevron are props or slot inputs.
- **Rebase over #99:** `focus/mod.rs` (the D4 push) and `rail.rs` `select_lane`.
- **Mock live runs change.** Attention now fires from the ticker, so screenshots and the rail
  perf suites may shift. This is reported, not hidden.
- **Sticky header cost.** Every visible group already re-renders on scroll, because cached views
  key on their origin. The pin is just one more input.

## Refine: binding revisions (fact-check + adversarial review)

Where these conflict with the decisions above, they win.

**Fact-check corrections**
- `slot_target_y` is already used by the drag and the perf drive, and the layout heights by the
  store and the groups. Only `step_slot` and `sentinel_above` are unused.
- "47 tests" counts the `it.each` as one; Vitest runs 53 cases.

**Revisions**
- **V1. One tracker decides news (replaces D2's split).** `AttentionLatch::update` returns
  `news`, using React's `fire` condition: `!before && now && !viewed && !acknowledged`. Because
  a seed, a baseline, an empty-sessions reset and a project reset are all decided in that one
  place, the news can't disagree with the kinds.
  - Without H1, a cold switch or an empty batch would toast every waiting worktree, because the
    watch and the latch would seed at different times.
  - `AttentionWatch` is removed with its tests. Its cases are covered by the tracker's tests.
  - The ported hook tests assert the tracker's own news.
- **V2. The latch runs when its inputs change.** That means on every sessions read, on
  `set_viewing` (view change, and window activation and deactivation), and on every selection
  change. Re-running on the same sessions is idempotent and raises no news. The badge is
  emitted from the rail's `sync`, so viewing a finished worktree clears it at once.
- **V3. Only the active project's sessions are read.** Rows are filtered on
  `session.project == active resolved name`. Any update while the project isn't ready resets the
  tracker (`update(project, ready, …)` with `ready == false` resets it), so A→B→A never carries
  a latch across, and the old project's `alpha` never reads as the new one's.
- **V4. Mock runs keep attention in the app.** A plain mock run's ticker would post a real OS
  notification about every 15 s. So a run on the mock backend routes attention in-app (a
  toast), whatever the OS-notification default. Live perf suites already route in-app.
  - The cost of deriving attention is the in-app toasts in `rail-live-large` and
    `focus-live-large`, which affect CPU and draw p50, not group renders: a finished lane never
    animates.
  - Those suites are named for the orchestrator to reseed. They aren't re-recorded here.
- **V5. Fixtures follow the derivation:**
  - `normal.json`'s `attention` maps go;
  - my-game's `alpha` is driven and brokered, so it is quiet by React's rules;
  - `proj`'s `main: finished` can't come from a seed;
  - `large` derives attention from every waiting session.

  Tests that leaned on "the scenario's attention is the seed" set up their attention through
  session states and a busy→idle step, using the mock's new `set_session`.
- **V6. Sticky pins are computed in `RailView::render`, not at prepaint.** They come from the
  store's model heights and the scroll offset, so a pin is never a frame late and never needs a
  later redraw to land.
  - The header renders once, pinned by an offset inside its card, so ids, the menu anchor and
    the focus handles aren't duplicated.
  - The pinned header blocks the mouse to the lanes under it.
  - Drag geometry takes header spans from the same pins.
- **V7. Scroll-into-view fires once, and only when ready.** It runs only once the active project
  is ready and a lane is selected, so a cold switch scrolls once. Targets use the store's
  rounded metrics, and GPUI clamps the offset at layout, not against last frame's maximum. The
  loop stops on wheel input and when a drag starts.
- **V8. Keyboard reorder never takes the keyboard by accident.**
  - A pointer press doesn't focus the grip. It is reached by Tab, and is visible while focused
    (focus-within), like React's grip container.
  - Every reorder action except pick-up propagates when no keyboard drag runs, so Tab and Escape
    keep their meanings.
  - A keyboard drag is cancelled on blur, on window deactivation and when the project list
    changes.
  - The screen-reader strings wait for #108, which has their consumer.
- **V9. The marquee is cut from this task (replaces D8).** Measuring text at prepaint would rerun
  on every cached-group miss, and every scroll frame, with nothing consuming it. The math and
  measurement go to the follow-up with #91's glyph-animation patch, recorded there.
- **V10. Recorded follow-ups, not built here:**
  - **Background-project notifications.** React's `bg_notifier.rs` has no GPUI counterpart.
    Other groups still show Waiting from raw session state.
  - **Session polling.** React polls sessions every 3 s because a background task's idle→busy
    emits no event, and GPUI reads sessions only on events. This doesn't matter yet, because the
    real backend's `sessions_list` is empty.
- **V11. The commits split.**
  - **4a** derives attention in the store and migrates the tests. It ignores the backend map and
    adds the mock's `set_session` and the V4 routing.
  - **4b** removes the seam from the backend, the real backend, the contract, `scenario.rs` and
    the fixture JSON.
  - The marquee commit goes.
- **V12. The chevron hides the monogram by opacity, not display, so the tile doesn't shift.** The
  drag copy keeps the monogram only.
