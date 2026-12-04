# Settings drawer: accessibility checklist

For whoever lands the GPUI settings drawer (task #95, built in another worktree). Parity target:
what Radix and `SettingsDrawer.tsx` give the React app. Toolkit: `gpui/app/src/a11y.rs`
(`A11yFlagsExt`, `tab_stop`, `cached_view`); patched dialog names: `perf/gpui-patches/`.

1. The drawer is a gpui-component `Dialog`/`Sheet` named "Settings" through the patched
   `accessibility_label`, modal, focus moved in on open and returned to the Settings button.
2. The close ✕: `Role::Button`, "Close settings".
3. Every section heading a `Role::Heading` with `aria_level(2)`; the section nav (if any)
   `Role::TabList`/`Tab` with `aria_selected`.
4. Toggles (`autoCheck` and friends): `Role::Switch` or `CheckBox` with `aria_toggled`; React's
   `aria-pressed` buttons (Default CLI group) as toggle buttons inside a `Role::Group` named
   "Default CLI".
5. Number fields (`hours`): an Input with `aria_label`; invalid state through the description
   (GPUI has no `aria-invalid`).
6. Read-only fields (project name): labelled, not Tab stops (React `tabIndex=-1`).
7. The health panel: each finding's severity glyph named by its severity (React `aria-label={f.severity}`).
8. The deps/agent update dialogs: `AlertDialog` "Interrupt the update?" needs the gpui-base
   AlertDialog name passthrough (not in this task's patch; add it then); progress text a polite
   live region.
9. Every control reachable by Tab in visual order; the drawer traps Tab while open.
10. A test per item with `TestQueryExt`, and a Narrator pass added to `narrator-smoke.md`.
11. If the drawer or a section is a cached view, draw it through `a11y::cached_view` (GPUI
    drops a reused cached view's nodes while a screen reader is attached).
12. Keyboard stops through `a11y::tab_stop` (a mouse press never steals the keyboard; the
    focus ring is the rail's), disabled controls through `a11y_disabled`, live text through
    `a11y_live` — flags before `.test_support()`.
