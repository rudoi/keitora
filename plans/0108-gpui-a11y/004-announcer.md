# Stage 4: rail drag announcements

**Goal:** the announcer row of `02-surfaces.md`; R11'.
**Prerequisites:** stage 3.
**Implementation:** `RailStore` (`Announcer`, `announcement`, calls in the drag functions);
`RailView` (`RAIL_ANNOUNCER` node, `a11y_was_active` clear); `ids::RAIL_ANNOUNCER`.
**Validation:** keyboard drag: pickup, moves (once per landing), drop, cancel strings on the node;
pointer drag: pickup, moves, drop; first `ForceA11y` render clears a finished drag's message;
no extra renders.
**Commit:** `feat(gpui): announce rail reorders to screen readers`
