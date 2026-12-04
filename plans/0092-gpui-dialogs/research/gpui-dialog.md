# gpui-component 0.11 dialogs (read in the crate source)

- The app already runs under base `Root` (`gpui_kit::open_window` wraps every window) and
  `gpui_kit::init` registers gpui-component's `WindowState` plugin; `WindowState::update` panics
  without them.
- `window.open_dialog(cx, |dialog, window, cx| …)`, `open_alert_dialog`, `close_dialog`,
  `close_all_dialogs`, `has_active_dialog` (`window_ext.rs`). The builder re-runs while open: create
  entities (InputState) before opening; focus content on the first call only.
- `Dialog` builder: `title`, `content`/`child`, `footer`, `w` (default 448), `margin_top`,
  `centered`, `overlay`, `overlay_closable`, `keyboard` (Esc), `close_button`, `on_ok`/`on_cancel`
  (return true to close) / `on_close`. A plain `Dialog` renders no buttons.
- Layering: base dialogs `deferred(..).with_priority(10 + id)` with a window-lifetime id counter;
  popups 100, tooltips 200; the app's toast layer 1000 stays above. Stacked dialogs supported (16px
  offset each); only the topmost owns Esc, backdrop and the focus trap.
- Focus: dialog focused on open, previous focus restored on close; `focus_trap` + Root Tab cycling;
  key context `Dialog`: `escape` → Cancel, `enter` → Confirm (only when `keyboard` is true).
- Single-line `Input`: Enter emits `PressEnter` and propagates to the dialog's Confirm.
- A11y: role Dialog/AlertDialog on the base host; gpui-component never sets a label; gpui-pre has
  `.role`, `.aria_label`, `.aria_description`, no aria-modal or labelledby.
- Inputs: `InputState::new(window, cx).placeholder(..)`, `Input::new(&state)`, `value()`,
  `set_value`, `set_disabled`, `InputEvent::{Change, PressEnter, Focus, Blur}`.
- Folder picker: `cx.prompt_for_paths(PathPromptOptions { directories: true, .. })` (native).
- Tests: open via `open_dialog`, `run_until_parked`, draw; reduced motion makes close one frame;
  gpui-kit `TestWindowExt` (`find`, `click`, `press`, `input`) needs ids + `.test_support()`.
