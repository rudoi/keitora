# Stage 2: vendored patches, dialogs, menus

**Goal:** `01-toolkit-and-patches.md` §C; `02-surfaces.md` Dialogs; menu item names.
**Prerequisites:** stage 1.
**Implementation:** `gpui/vendor/{gpui-base,gpui-component}` + `PATCHED.md`;
`perf/gpui-patches/{gpui-base,gpui-component}/*.patch`; `apply.ps1` crate table; README; root
`Cargo.toml` (`[patch.crates-io]`, `exclude`) and `Cargo.lock`; `dialog/frame.rs` (name,
description, disabled buttons); `help.rs` (Dialog role, modal, ✕ name); `menu.rs`
(`accessibility_label` for entries and headings).
**Validation:** `apply.ps1 -Check`; dialog tests (host role/name/description for confirm and
new-worktree; new-worktree trap over N Tabs; Escape returns focus to a non-pane trigger);
`KEITORA_PATCHES` test; help test; a menu test (items named).
**Commit:** `feat(gpui): name and describe dialogs and menu items through patched gpui-base and gpui-component`
