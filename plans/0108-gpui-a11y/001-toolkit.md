# Stage 1: toolkit, labels, kill switch, cached views

**Goal:** `01-toolkit-and-patches.md` §A and §B, without `tab_stop` (it lands with its first user).
**Prerequisites:** none.
**Implementation:** `gpui/app/src/a11y.rs` (flags with forwarding and merging inherent methods,
`ForceA11y`, `active`, `cached_view`, `inaccessible`, `KILL_SWITCH`); `main.rs` (`mod a11y`, the
`new_inaccessible` branch); every production `.cached` site through `cached_view`
(`FocusShell.a11y`); `gpui/model/src/{a11y_labels,rail_announce}.rs`.
**Validation:** `a11y::tests` (flags, merge, before-observation, kill switch), model tests, a
`ForceA11y` test that the focus shell, board and rail render with the same element bounds as
cached; `cargo test -p keitora-gpui -p keitora-ui-model`.
**Commit:** `feat(gpui): add the accessibility toolkit, labels and kill switch`
