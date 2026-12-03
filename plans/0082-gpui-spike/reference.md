# 0082 — Implementation reference (verified)

These facts were checked against downloaded crate sources and Keitora's code on 2026-11-28. The core
crate and the GPUI app now build against them (see the "Compiler-checked" notes under each section).
If a signature differs, the compiler wins: record the difference in
the friction log and fix this file.

## Crates (pin exactly; commit Cargo.lock)

```toml
[dependencies]
gpui-kit = "=0.11.0"            # brings gpui-pre =0.3.14, gpui-component 0.11.0, platform + assets
alacritty_terminal = "=0.26.0"  # Apache-2.0, vte 0.15 re-exported as alacritty_terminal::vte
```

- `gpui_kit` re-exports `gpui::*`, `gpui_component as component`, `gpui_kit_assets as assets` and
  `gpui_platform as platform`.
- The toolchain is pinned to 1.96.1 by the repo root's `rust-toolchain.toml`, which also applies to
  subdirectories.
- A release build needs `fxc.exe`, which is found through `GPUI_FXC_PATH`, `PATH` or the Windows SDK
  registry key. A debug build doesn't. `rc.exe` (Windows SDK) compiles the manifest resource.

## GPUI (gpui-pre 0.3.14)

### App, window and view
```rust
gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx: &mut App| {
    gpui_kit::init(cx);                       // component init: theme, root, list, …
    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| cx.new(|cx| Shell::new(window, cx)));
});
// open_window wraps the view in gpui_base::Root and returns Result<(AnyWindowHandle, Entity<V>)>
pub trait Render: 'static + Sized {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement;
}
```

### Custom element
```rust
pub trait Element: 'static + Sized {
  type RequestLayoutState: 'static; type PrepaintState: 'static;
  fn id(&self) -> Option<ElementId>;
  fn source_location(&self) -> Option<&'static core::panic::Location<'static>>;
  fn request_layout(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>,
      window: &mut Window, cx: &mut App) -> (LayoutId, Self::RequestLayoutState);
  fn prepaint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>,
      bounds: Bounds<Pixels>, rl: &mut Self::RequestLayoutState, window: &mut Window, cx: &mut App)
      -> Self::PrepaintState;
  fn paint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>,
      bounds: Bounds<Pixels>, rl: &mut Self::RequestLayoutState, pp: &mut Self::PrepaintState,
      window: &mut Window, cx: &mut App);
}
// layout: window.request_layout(style, children, cx)
```

### Text and painting
```rust
let ts = window.text_system();
let font_id = ts.resolve_font(&font);
let cell_w = ts.em_advance(font_id, font_size)?;          // or ts.advance(font_id, size, 'm')?.width
let line = ts.shape_line(text: SharedString /* no '\n' */, font_size, &[TextRun{ len /*utf8 bytes*/, font,
    color: Hsla, background_color: None, underline: None, strikethrough: None }], None);
line.paint(origin, line_height, TextAlign::Left, None, window, cx)?;
window.paint_quad(fill(bounds, color));                   // paint phase only
```

### Input
- **Keys:** `KeyDownEvent { keystroke: Keystroke { modifiers, key: String, key_char: Option<String> }, is_held, … }`.
  `Modifiers` has `control`, `alt`, `shift` and `platform`.
- **Element methods:** `.on_key_down(..)`, `.on_scroll(..)` (`on_scroll_wheel` is deprecated), `.track_focus(&handle)`,
  `.key_context("Terminal")`, `.on_action(cx.listener(..))` and `.on_mouse_down(..)`.
- **Scroll:** `ScrollEvent { position, delta: ScrollDelta::{Pixels(Point<Pixels>), Lines(Point<f32>)}, modifiers, touch_phase, .. }`.
- **IME:** implement `EntityInputHandler` on the pane view. In `paint`, call
  `window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)`.
- **Clipboard:** `cx.read_from_clipboard()?.text()`.
- **Actions:** `actions!(spike, [NextPane, …])` together with
  `cx.bind_keys([KeyBinding::new("ctrl-tab", NextPane, None)])`.
- **Focus:** `cx.focus_handle()`, `window.focus(&handle, cx)` and `handle.is_focused(window)`.

### Async: thread → UI
```rust
let (tx, rx) = smol::channel::unbounded();      // reader thread owns tx
self._pump = cx.spawn(async move |this, cx| {    // keep the Task alive or the loop is cancelled
    while let Ok(msg) = rx.recv().await { if this.update(cx, |t, cx| t.on_msg(msg, cx)).is_err() { break } }
});
```
- `cx.notify()` only for the visible pane (D8).
- `window.on_next_frame(|w, cx| ..)` runs after the current frame renders. Use it to timestamp paints.

### gpui-component
- `Sidebar::new(id)` with `.header(..)`, `.footer(..)` and `.child(..)`; `SidebarMenu`/`SidebarMenuItem::new(label)`
  with `.active(bool)` and `.on_click(..)`.
- The simpler fallback is `v_flex()` plus `Button::new(id).label(..).on_click(..)`. Use it if the
  Sidebar's generic bounds fight back, and log that in the friction log.

### Compiler-checked (the GPUI app builds against these)
- **Assets:** `gpui_kit::assets::Assets` is the default icon bundle; `AllAssets` is the full catalog.
- **Custom element:** `IntoElement` is blanket-implemented for every `Element`; implementing it
  yourself is E0119. `Style::default()` with `size.width/height = relative(1.).into()` and
  `window.request_layout(style, [], cx)` gives a fill-the-parent element.
- **Text:** `shape_line`'s fourth argument, `force_width: Option<Pixels>`, forces every glyph's advance,
  which keeps a terminal row on the grid. `Pixels::as_f32()` converts for arithmetic; `Pixels * f32`
  and `.round()` work directly. `font(family)` returns a `Font`; set `fallbacks =
  Some(FontFallbacks::from_fonts(vec![..]))`, `weight = FontWeight::BOLD`, `style = FontStyle::Italic`.
- **Painting:** `fill(bounds, hsla)`, `rgb(0xRRGGBB).into()` for `Hsla`, `.opacity(a)`, and
  `window.with_content_mask(Some(ContentMask { bounds }), |window| ..)` to clip. `UnderlineStyle {
  thickness, color, wavy }` and `StrikethroughStyle { thickness, color }`.
- **Scroll:** the event is `ScrollEvent` (`ScrollWheelEvent` is a deprecated alias). `ScrollDelta::Lines`
  y > 0 is taken as "up" (not yet confirmed with a real wheel).
- **Key dispatch order:** key bindings are matched first, along the focus path with the deepest
  context winning; `on_key_down` listeners run only if no action stopped propagation.
- **The window root's bindings:** `gpui_base::Root` binds `tab` and `shift-tab` (focus traversal) and
  `ctrl-c` (`Copy`) in its `"Root"` context, which is an ancestor of everything. A terminal must rebind
  all three in its own key context (the spike maps them to its own actions), or the shell never sees
  Tab or Ctrl+C.
- **Windows character input:** the message loop always calls `TranslateMessage`, so a printable key
  produces a `KeyDownEvent` **and** a `WM_CHAR` that goes to the focused input handler's
  `replace_text_in_range`. Sending text from `on_key_down` as well would type it twice. Control
  characters (Enter, Tab, Backspace, Escape, Ctrl+letter) are filtered out of `WM_CHAR`, so those must
  be sent from `on_key_down`. `KeyDownEvent::prefer_character_input` flags AltGr characters.
- **IME:** `EntityInputHandler` has eight required methods (`text_for_range`, `selected_text_range`,
  `marked_text_range`, `unmark_text`, `replace_text_in_range`, `replace_and_mark_text_in_range`,
  `bounds_for_range`, `character_index_for_point`); `UTF16Selection { range, reversed }`.
  `window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)` in `paint` compiles as
  written.
- **Async:** `cx.spawn(async move |this: WeakEntity<T>, cx: &mut AsyncApp| ..)` and
  `cx.background_executor().timer(duration).await` compile as written.
- **Closing:** `window.on_window_should_close(cx, |window, cx| -> bool)`; on Windows the app quits when
  the last window closes (`QuitMode::LastWindowClosed`).
- **Frame timing:** `window.on_next_frame` callbacks run at the start of the next frame
  request (before it draws), one platform tick after the registering frame was presented.
  `WindowOptions::inactive_frame_interval` and `low_power_frame_interval` default to 33 ms;
  set them to `None` to keep full rate in a background window.
- **Async window work:** `cx.spawn_in(window, async move |this: WeakEntity<T>, cx: &mut
  AsyncWindowContext| ..)`; inside, `Entity::update(cx, ..)` returns `R` directly,
  `cx.update(|window, cx| ..)` returns `Result<R>`, and `window.dispatch_action(Box<dyn
  Action>, cx)` dispatches on the focused node (deferred). `window.gpu_specs()` gives
  `device_name`/`driver_name`.
- **gpui-component:** `component::{Theme, ThemeMode, ActiveTheme, h_flex, v_flex}`;
  `Theme::change(ThemeMode::Dark, None, cx)`; `cx.theme().success/muted/danger/border/muted_foreground`.
  `Sidebar::new(id).collapsible(false).w(..).header(..).child(SidebarMenu::new().children(items))`, and
  `SidebarMenuItem::suffix(|window, cx| element)` for the activity dot. No generic-bound trouble, so
  the fallback was not needed. `actions!(ns, [..])` from `gpui_kit` works with a namespace.

## alacritty_terminal 0.26.0

```rust
use alacritty_terminal::{term::{Term, Config}, event::{EventListener, Event}, vte::ansi::{Processor, Handler}};
use alacritty_terminal::term::test::TermSize;            // public helper: TermSize::new(cols, rows)
struct Sink; impl EventListener for Sink {}              // or VoidListener
let mut term = Term::new(Config { scrolling_history: 0, ..Default::default() }, &TermSize::new(c, r), Sink);
let mut parser: Processor = Processor::new();
parser.advance(&mut term, &bytes);
term.resize(TermSize::new(c, r));
term.reset_state();                                      // via the Handler trait (import it)
let content = term.renderable_content();                 // display_iter: Indexed<Cell>{point, cell}
// Cell { c, fg, bg, flags }; Color::{Named(NamedColor), Spec(Rgb), Indexed(u8)}; content.colors[i]: Option<Rgb>
// Flags: INVERSE BOLD ITALIC UNDERLINE DIM HIDDEN STRIKEOUT WIDE_CHAR WIDE_CHAR_SPACER …
// content.cursor.point / .shape; term.mode() contains TermMode::APP_CURSOR for the key encoder
```
`scrolling_history: 0` is used because herdr owns history; the spike only needs the viewport.

Compiler-checked (the `model` module builds and its tests pass against these):
- The crate is **edition 2024** (`rust-version` 1.85); fine on the pinned toolchain. Its default
  feature is `serde`; the spike uses `default-features = false`.
- On Windows it pulls `windows-sys 0.59` (a second copy beside the spike's 0.61), `polling`, `piper`
  and `miow` for its PTY event loop, which the spike never uses. Clean `check` of all of it: about 4 s.
- `Processor` defaults its type parameter (`Processor<T: Timeout = StdSyncHandler>`), so
  `let p: Processor = Processor::new();` works as written.
- `term.colors() -> &Colors` exists as a getter; `Colors` indexes by `usize` and by `NamedColor`,
  and holds only OSC overrides (`None` means "use your own palette").
- `NamedColor` numbering: 0–15 ANSI, `Foreground = 256`, `Background`, `Cursor`, `DimBlack..=DimWhite`
  (259–266), `BrightForeground`, `DimForeground`.
- `Cell` also has `extra: Option<Arc<CellExtra>>`; `Flags` adds `ALL_UNDERLINES`, `WRAPLINE` and
  `LEADING_WIDE_CHAR_SPACER`. A wide character is `WIDE_CHAR` on its cell and `WIDE_CHAR_SPACER` on
  the next.
- Direct grid access: `term.grid()[Line(row as i32)][Column(col)]` (`index::{Line, Column}`;
  `Line` wraps an `i32`), and `term.grid().cursor.point`.
- `renderable_content().cursor` already moves the cursor off a wide spacer and reports
  `CursorShape::Hidden` when `SHOW_CURSOR` is off.
- `reset_state()` resets the grid, cursor, SGR template and modes (`APP_CURSOR` included) but **not**
  `colors` (OSC 4/10/11 overrides survive a full Frame).

## herdr (Keitora's server)

### Environment and binary
- **Home:** `KH = %KEITORA_HOME%` or `%USERPROFILE%\.keitora`. The herdr home is `H = KH\herdr`.
- **Set:** `XDG_CONFIG_HOME=H\config`, `XDG_STATE_HOME=H\state`, `HERDR_CONFIG_PATH=H\config\herdr\config.toml`.
- **Remove:** every inherited `HERDR_*` variable (case-insensitive prefix), and `XDG_DATA_HOME`,
  `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` when they're under `KH`.
- **Binary:**
  1. `KEITORA_HERDR_BIN`
  2. `herdr.exe` on `PATH`
  3. the newest `%USERPROFILE%\.herdr\packages\standalone\releases\<ver>-<triple>\herdr.exe`, by numeric
     version (a leading `v` is ignored), then by name descending
- **Spawning:** `CREATE_NO_WINDOW = 0x0800_0000`.

### CLI (stdout is one JSON object; `{"error":{code,message}}` means failure even on exit 0)

| Call | argv | Read |
|---|---|---|
| server up | `status server --json` (3 s) | flat `{running, version, protocol, socket}`; down if spawn fails, error body, or `running:false` |
| create | `workspace create --cwd <dir> [--env K=V]…` (10 s) | `/result/root_pane/{workspace_id,pane_id,terminal_id,cwd}` |
| close | `pane close <pane_id>` (5 s) | `pane_not_found` counts as success |
| list | `pane list` (5 s) | `/result/panes[]` with the same fields; entries missing ids are skipped |

### Control stream: `terminal session control <terminal_id> --takeover --cols C --rows R`

**Read** from stdout, one JSON object per line. Skip blank or garbage lines.
- `{"type":"terminal.frame","bytes":"<b64 STANDARD>","encoding":"ansi","full":bool,"width":W,"height":H,"seq":N}`
  - A frame with no `bytes` is skipped.
  - `full` means reset, then apply.
  - A `seq` gap (`seq != last + 1`, wrapping) triggers the spike's resync: a same-size resize.
- `{"type":"terminal.closed","reason":…}` means the stream ended. EOF also means ended.

**Write** to stdin, one line each, terminated with `\n`:
- `{"type":"terminal.input","text":"…"}` for UTF-8, or `{"type":"terminal.input","bytes":"<b64>"}`
- `{"type":"terminal.resize","cols":C,"rows":R}`
  - `cols` and `rows` are at least 1.
  - Any resize, including a same-size one, makes the next frame full.
  - Send one right after takeover.
- `{"type":"terminal.scroll","direction":"up|down","source":"wheel","lines":1,"column":c,"row":r}`
  - Coordinates are 0-based cells.
  - A wheel scroll of N ≤ 128 lines is sent as N `lines:1` lines in one write.
  - Confirm the `direction` and `source` literals against `ScrollDirection::as_str` and
    `ScrollSource::as_str` in `src-tauri/src/backend/mod.rs`.

**Detach:** close stdin.

### Paste (port of `src-tauri/src/backend/herdr/paste.rs`)
- Constants: `BRACKET_START = "\x1b[200~"`, `BRACKET_END = "\x1b[201~"`, limit `1024*1024` bytes
  including the markers (exactly 1 MiB is accepted).
- `sanitize(&str) -> Cow<str>` strips NUL and both markers, including markers formed by splicing after a
  deletion, in a single pass.
- `bracketed(payload) = START + sanitize(payload) + END`. Over the limit means refuse, never truncate.
- Sent as a single `terminal.input` `text` line.

## Keitora comparison points
- Keitora's latency probe (`KEITORA_LATENCY_PROBE=1`) logs `latency-probe hop=<h> n=200 p50= p95= p99=`
  to `KH\logs\keitora.log`.
  - Its hops are `ipc_queue`, `t0_to_stdin` and `stdin_to_first_frame`, plus the frontend hops
    `t0_to_frame_received` and `t0_to_write_done`.
  - It stops at xterm's `write` callback, not at paint.
- The installed app runs from `%LOCALAPPDATA%\Keitora\keitora-app.exe`. Its process tree includes the
  WebView2 helpers and its herdr control children.

## Verified live (2026-11-28, herdr 0.9.5, protocol 22)

One run of `probe` against a single Scratch pane on the running server; the scrubbed output is in
`spikes/gpui-term/results/probe.json`.

- **Server check:** `status server --json` answered in about 58 ms with the flat
  `{running, version, protocol, socket}` shape.
- **`workspace create`:** about 150 ms; `/result/root_pane` carried all three ids.
- **First Frame:** arrives about 75 ms after the control child starts, **already `full`**
  (`seq` 1, 80×24, before any resize). The same-size resize is still sent: the next Frame after it
  was `full` too, about 25 ms later.
- **cmd switch (now):** the default shell is pwsh, so the switch line is
  `cmd /d /q /k "prompt ^>&cls"` (no `$` for pwsh to expand); every pane then sits at a bare
  `>` prompt on a cleared screen. The line below records the first, path-showing version.
- **cmd switch and gate:** typing `cmd /d /q` then `echo RDY_^1` produced a row starting with
  `RDY_1` about 25 ms after the echo. pwsh would have printed `RDY_^1`, so the marker also
  proves the switch to cmd worked. No `seq` gaps.
- **Detach:** closing stdin produced `{"type":"terminal.closed","reason":"detached"}` within
  1 ms, **then** EOF; the control child exited on its own. So a closed stream ends with `closed`
  (reason `detached`) followed by EOF; treat either as ended.
- **Workspace close:** `herdr workspace --help` lists `list, create, get, focus, rename,
  report-metadata, close`. After `pane close` of the root pane, `pane list` showed no pane in the
  spike's workspace. Whether the empty workspace object itself lingers was **not** checked
  (`workspace get`/`list` were outside this run's allowed calls); the guard closes the pane only.
  Keitora itself never closes workspaces.
- **State dir:** `<herdr home>\state` held 1 file of 36 bytes before create, after create and after
  close: no measurable growth from a Scratch pane's create/close cycle there.
- **Cleanup:** pane close returned ok; `pane list` afterwards showed no pane under the spike's temp
  root, and the post-run sweep found nothing to close.
