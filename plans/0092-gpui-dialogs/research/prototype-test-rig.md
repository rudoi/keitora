# Prototype: driving a gpui-component dialog from the focus test rig

Branch `prototype/dialog-test-rig` (one throwaway test, not landed). Verdict: **yes**.

In the existing focus rig (`open(cx, "normal")`, reduced motion on), a dialog opened with
`window.open_dialog(cx, |d, _, _| …)`:
- its content is found by id (`try_find`) through the rig's `exists`;
- `press("escape")` runs `on_cancel` and closes it; `press("enter")` runs `on_ok` and closes it;
- `keyboard(!busy)` / `overlay_closable(!busy)` read from a shared flag on each build: while busy,
  Escape is ignored; after a refresh with the flag cleared, Escape closes again (so the builder
  re-runs and per-render toggles work);
- a `div` inside the dialog with `on_click(|_, window, cx| window.close_dialog(cx))` closes it.

Not found by the rig's `texts()`: gpui-component's own title element (not marked for tests). The
framework renders its title and body in its own elements with `test_text`, so tests can read them.
