# 003 — eager present
Goal: draw a visible pane's new output immediately. `gpui/app/src/present.rs`: `should_kick` (tested),
`EagerPresent::for_window` (HWND via raw-window-handle), `kick` = `InvalidateRect`. The pane's
`set_on_output` hook fires after a batch applied a Frame while visible. `--present vsync|eager`.
Validation: harness typing p50 and `ui_read_to_vblank` both drop; full mock harness: no regression.
