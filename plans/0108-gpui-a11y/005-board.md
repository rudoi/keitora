# Stage 5: the board

**Goal:** `02-surfaces.md` Board table.
**Prerequisites:** stage 4.
**Implementation:** `board/mod.rs`, `board/lane.rs`, `board/card.rs`, `board/inspector.rs`; stops
for the singletons through `a11y::tab_stop` with handles on their views.
**Validation:** role/name/state per row; Tab reaches the singletons in order.
**Commit:** `feat(gpui): give the board roles, names and keyboard stops`
