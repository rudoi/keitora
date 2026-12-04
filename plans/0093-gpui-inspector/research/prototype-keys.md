# Prototype: keys in a form inside the app's Dialog

Throwaway headless prototype on branch `prototype/task-form-keys`:
`gpui/app/src/dialog/tests_proto.rs`, which uses the `dialog/tests.rs` `Rig`, the `Host`, and
`frame(..)`. Run it with
`cargo test -j 4 -p keitora-gpui --bin keitora-gpui tests_proto -- --nocapture`. All 10 tests
pass.

Versions: gpui-component / gpui-base / gpui-kit 0.11.0. The Dialog binds `escape → Cancel`
and `enter → Confirm` in key context `Dialog`. The Input binds in context `Input`: `enter → Enter`,
`escape → Escape`, `up/down → MoveUp/MoveDown`, and so on.

## How dispatch works here (needed for every answer below)

1. A keystroke resolves to all matching bindings, deepest context first: `Input`, then any
   wrapper context, then `Dialog`. Each one is dispatched in that order until a handler
   stops propagation.
2. Action handlers run **before** key-down listeners. A key-down listener
   (`on_key_down` / `capture_key_down`) sees a key only when no action handler consumed it.
3. The single-line `InputState`'s `Enter` and `Escape` handlers call `cx.propagate()`
   (unless `clean_on_escape` is set). That is why Enter reaches the dialog's `on_ok` and
   Escape reaches its `on_cancel`. Single-line `MoveUp`/`MoveDown` also propagate, and the
   Dialog binds neither.
4. `capture_action::<A>` on an ancestor runs before the bubble-phase handlers for action `A`.
   It is the same mechanism `Input::list` uses.

## 1. Multi-line field: works out of the box

Test: `multiline_enter_inserts_newline_and_escape_cancels`

- The multi-line type in this version is **`TextareaState` + `Textarea`**
  (`gpui_kit::component::input::{Textarea, TextareaState}`), built with
  `TextareaState::new(window, cx).rows(4)` (or `.auto_grow(min, max)`). `InputState` has no
  `multi_line` here.
- **Enter inserts a newline and does not reach `on_ok`.** `input("one")`, `enter`,
  `input("two")` gives `"one\ntwo"`, with `ok == 0`. `shift-enter` also stays in the field.
- **Escape closes the dialog.** `on_cancel` fires once and the dialog is gone.
- `ctrl-enter` (secondary Enter) propagates out of the textarea, but the Dialog binds only
  `enter`, so nothing fires (`ok == 0`). To get Ctrl+Enter to submit, bind
  `KeyBinding::new("ctrl-enter", Confirm { secondary: true }, Some("Dialog"))` (cmd on
  macOS), or handle `Enter { secondary: true }` in a wrapper.
- Avoid `submit_on_enter(true)`. It makes a plain Enter propagate to `on_ok`.

```rust
let notes = cx.new(|cx| TextareaState::new(window, cx).rows(4));
// render: div().child(Textarea::new(&notes))
```

## 2. Custom suggestion list over a single-line Input: yes, with actions, not key-down

Tests: `suggest_child_actions`, `suggest_parent_actions`, `suggest_capture_action`,
`suggest_capture_key_down_misses_bound_keys`

Each test checks the same script:

- typing shows the list
- Down, Down, Up moves the highlight
- Enter applies the suggestion with no `on_ok`
- Enter with the list hidden reaches `on_ok`
- Escape with the list shown closes only the list
- Escape with the list hidden cancels and closes the dialog

| Technique | Verdict |
|---|---|
| `capture_key_down` / `on_key_down` on a wrapper | **Fails.** Up/Down arrive, but Enter is consumed by the Dialog's Confirm and Escape by its Cancel before any key-down listener runs. |
| Wrapper `key_context("X")` + actions bound in `"X"` | Works, because the Input propagates Enter, Escape, Up and Down first. |
| Wrapper `key_context("X")` + actions bound in `"X > Input"` | Works. These run at the Input's own depth and win because they are bound later. Same pattern as `board/lane.rs`'s tag filter. |
| **`capture_action` on the wrapper for `Enter` / `Escape` / `MoveUp` / `MoveDown`** | **Works, and is recommended.** It needs no new bindings or key context and is the technique `Input::list` uses. |

The recommended technique:

```rust
use gpui_kit::component::input::{Enter, Escape, MoveDown, MoveUp};

div()
    .capture_action(cx.listener(|this, _: &Enter, w, cx| {
        if this.list_open { this.apply_selected(w, cx); cx.stop_propagation(); }
        // otherwise do nothing: the Input propagates Enter to the Dialog's on_ok
    }))
    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
        if this.list_open { this.list_open = false; cx.notify(); cx.stop_propagation(); }
        // otherwise Escape reaches the Dialog's on_cancel
    }))
    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
        if this.list_open { this.prev(cx); cx.stop_propagation(); }
    }))
    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
        if this.list_open { this.next(cx); cx.stop_propagation(); }
    }))
    .child(Input::new(&self.input))
```

If you use the binding alternative, the handler must call `cx.propagate()` whenever the list
is hidden, so the Dialog still gets the key.

## 3. Typing with `input(text)` and `InputEvent::Change`: yes

Tested in every suggestion test. `window.input("br", cx)` with focus in the Input sets the
value to `"br"`, and a `cx.subscribe(&input, ..)` hears `InputEvent::Change`. Focus the
input right after `open_dialog` (`focus.focus(window, cx)` inside the host opener, as
`create_worktree.rs` does). `input` only types into the current focus. To edit text, use
`press("backspace")`.

## 4. React's tag suggestions on `Input::list(&ListState)`: yes, with two caveats

Tests: `input_list_tags_in_a_dialog`, `input_list_reopens_after_a_pick`,
`input_list_enter_guard`

The `ListDelegate`:

- `perform_search(query)` splits on `,`, filters by the last token, and hides tags that are
  already entered. The popup passes the whole trimmed value, so `"bug, "` arrives as
  `"bug,"`, with an empty token and every remaining tag.
- `confirm` rewrites the whole value with `apply_tag`:
  `input.update(cx, |s, cx| s.replace_all("a, b, picked, ", window, cx))`.

| Behaviour | Result |
|---|---|
| Typing searches the token, and entered tags are hidden | ✅ `"b"` shows `[bug, backend]`. After `bug, `, Down shows `[backend, ui, perf, docs]`. |
| Down highlights, Enter applies (`"bug, "`, then `"bug, backend, "`), `on_ok` not fired | ✅ |
| Clicking a row applies it (`…docs, `), focus stays in the field, no `on_ok` | ✅ |
| Escape with the list shown closes only the list (`cancel == 0`, dialog open) | ✅ |
| Escape with the list hidden cancels and closes the dialog | ✅ |
| List stays open after a pick | ❌ The popup always closes on accept and ignores the change the accept writes. **Workaround (tested):** in `confirm`, `cx.defer_in(window, \|_, w, cx\| w.dispatch_action(Box::new(MoveDown), cx))`. The list reopens with the remaining tags, but **with nothing highlighted**, so the user presses Down again before Enter picks. Typing the next letter also reopens it. |
| Enter with the list shown but nothing highlighted | ⚠️ Nothing is highlighted until Down (by design), so the popup closes and Enter propagates to the dialog's **`on_ok`** (`ok 0 → 1`, value `"…, p"` unchanged). **Guard (tested):** a wrapper `capture_action(Enter)` that stops propagation while the current token is non-empty and nothing is highlighted. With the guard, Enter on a half-typed tag does nothing and the list stays. After a pick (empty token), Enter submits the form again. |

The guard, on the wrapper div around `Input::new(&input).list(&list)`. The wrapper is an
ancestor of the Input root, so its capture runs before the popup's:

```rust
.capture_action(cx.listener(|this, _: &Enter, _, cx| {
    let (_, token) = split_tags(&this.input.read(cx).value());
    let highlighted = this.list.read(cx).delegate().selected.is_some();
    if !token.is_empty() && !highlighted {
        cx.stop_propagation(); // a half-typed tag never submits the form
    }
}))
```

Alternatives to the guard: submit anyway and treat the half-typed token as a tag in `submit`,
or auto-pick the first match in the guard.

## 5. Multi-line description

See section 1. `Textarea` works in the dialog: Enter adds a newline and Escape closes the
dialog.

## 6. gpui-component `Select` for the priority: yes, with no extra code

Test: `select_in_a_dialog`, using
`SelectState::new(SearchableVec::new(vec!["low","medium","high"]), Some(IndexPath::new(1)), window, cx)`
and `Select::new(&state)`. The trigger is focused with `state.read(cx).focus_handle(cx)`,
which returns the trigger while the select is closed.

- **Enter on the closed trigger opens it** (the Select's own `Confirm` in context `Select`)
  and does **not** reach `on_ok`. Within the select, Enter never submits the form.
- Down on the closed trigger opens it too, and a click opens it.
- With the popup open, Down/Up move and Enter picks (`medium → high`). That emits
  `SelectEvent::Confirm`, closes the popup and returns focus to the trigger. No `on_ok`.
- **Escape with the popup open closes only the popup** and keeps the value. The List's and
  Select's `Cancel` handlers stop propagation (`cancel == 0`, dialog open).
- Escape with the popup closed reaches the dialog and cancels it.

## Summary

| Question | Verdict |
|---|---|
| Textarea Enter adds a newline, not `on_ok` | Yes |
| Textarea Escape closes the dialog | Yes |
| Custom list intercepts Up/Down/Enter/Escape over the Dialog | Yes, through `capture_action` on Input actions or through bindings. Not through key-down listeners. |
| `input(text)` types, `InputEvent::Change` fires | Yes |
| `Input::list` tag suggestions | Yes. The list does not stay open after a pick (`MoveDown` workaround). Enter with no highlight submits unless guarded. |
| `Select` in the dialog | Yes, with no extra code |
