# Stage 3: the rail

**Goal:** `02-surfaces.md` Rail table except the announcer; R3, R4, R2', R6', R7'.
**Prerequisites:** stage 2.
**Implementation:** `a11y::tab_stop`; GroupView handles (`toggle_focus`, `add_focus`,
`more_focus.tab_stop(true)`, lane map), the rail root handle for "keyboard in the rail",
`focus_within`, roles/names/states in `group.rs`; `rail.rs` top row +, dock buttons (RailDock
handles), `on_focus_lost` fallback in `attach`.
**Validation:** role/name/state tests per row; Tab walk; lane handles untracked with the pane
focused; mouse press keeps the pane's keyboard; header reveal; focus fallback on collapse;
existing keymap Tab tests unchanged.
**Commit:** `feat(gpui): give the rail roles, names and keyboard stops`
