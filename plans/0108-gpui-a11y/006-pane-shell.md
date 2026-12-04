# Stage 6: pane, overlays, view switch

**Goal:** `02-surfaces.md` Pane and Shell; R8; the Cancel ring.
**Prerequisites:** stage 5.
**Implementation:** `focus/pane.rs` (Terminal role, name, handle `.tab_stop(true)`),
`focus/overlay.rs` and `focus/pane_overlays.rs` (live, Cancel ring and disabled),
`focus/pane/search.rs` (button names), `focus/topbar.rs` (view switch, breadcrumb).
**Validation:** pane role/name; Tab from the rail's last stop reaches the pane and the pane keeps
Tab and Ctrl+C; overlay roles; the focused Cancel's ring; view switch roles/selected; screenshots
of the rings in both themes.
**Commit:** `feat(gpui): name the pane, its overlays and the view switch`
