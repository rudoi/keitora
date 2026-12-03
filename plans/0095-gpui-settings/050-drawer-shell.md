# 050 — the drawer, Appearance and Health

**Goal.** The drawer opens from the rail, takes and returns the keyboard, and shows Appearance and
Health (proposal D1, D3, D8, R3, R10, R12, R18, R19).

**Implementation.**
- `layers.rs`: `DRAWER = 5` in the order test.
- `settings/mod.rs`: `SettingsDrawer` (key context `SettingsDrawer`, Escape/backdrop/✕ close, header,
  scroll body, sections as child entities; only the root is cached, at a fixed size, inside the shell's `deferred(..)` (C7)), `SettingsEvent::Close`, `open_at(section)`.
- `settings/appearance.rs`: the Theme select (gpui-component `Select` over `THEME_MODES` labels) →
  `theme::apply` + save; the note; the `Terminal font size` row through the shell's zoom path.
- `settings/health.rs`: grouped findings from the shell's health store, `recently cleared (n)`,
  `copy as JSON` (clipboard + toast), the 30 s age tick while open, scroll-to when opened at Health.
- `focus/app_overlays.rs`: `settings`; `focus/mod.rs`: open/close, `take_keyboard` checks the drawer
  first, `keyboard_after_dialogs` returns to it.
- `rail.rs`: `RailEvent::OpenSettings(SettingsSection)` from the footer and the health glyph; the
  rail-only window keeps the stub.
- `cli.rs`: `--settings-demo general|health|deps` (with `--screenshot`).

**Tests.** Rig: open from footer and glyph, Escape/backdrop/✕ close and focus restored; drawer →
dialog → event → close keeps focus in the drawer; theme select applies and persists; font row
zooms; health groups and copy; typing in a drawer input renders no group, card or pane.

**Commit.** `feat(gpui): the settings drawer with appearance and health`
