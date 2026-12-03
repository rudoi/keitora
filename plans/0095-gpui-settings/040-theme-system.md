# 040 — the theme system covers every mode

**Goal.** The app draws in any `ThemeKey`, switches live, and persists the mode (proposal D2, R4–R7, F7–F8).

**Implementation.**
- `theme.rs`: `RailTheme.key`, `on_accent`, `high`, `normal`, `low`; `RailTheme::palette(Palette)`
  from `src/themes.css`; `for_key` statics; `derived()`/`diff()` cached per key; `BoardColors` reads
  the new fields (Dark/Light values unchanged); `AppTheme` global; `RailTheme::of` reads it;
  `apply(key, cx)` (R6).
- `group.rs`: the palette cache keys on `ThemeKey`.
- `focus/pane.rs`: `set_theme`; `focus/mod.rs`: the shell's terminal theme follows the key unless
  pinned by `--terminal-theme`, and every pane swaps on change.
- `state_file.rs`: `"theme"` load/save. `cli.rs`: `--theme` takes every mode; `main.rs`: the start
  mode per R7, observe the window appearance for System.

**Tests.** Token parity for each palette against `themes.css` values; caches per key (every pair);
`apply` no-op on the same key; pane palette swap leaves no old colour; state file round trip;
CLI parsing; System resolves with the injected `os_dark`.

**Validation.** `cargo test -j 4 -p keitora-gpui`; clippy plain and with
`keitora-gpui/perf,keitora-gpui/screenshot`.

**Commit.** `feat(gpui): draw every theme and switch it live`
