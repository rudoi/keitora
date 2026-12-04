# Patched copy of gpui-pre 0.3.14

This is the published source of the crate **`gpui-pre` 0.3.14** (crates.io; Zed's `gpui` crate,
snapshot of zed@f126950), licensed under the Apache License 2.0 (`LICENSE-APACHE`), with
Keitora's patches applied. It leaves out the published `examples/` folder, whose `[[example]]`
targets are only built for the crate itself. The root `Cargo.toml` points `[patch.crates-io]`
here.

**Notice (Apache-2.0, section 4(b)):** Keitora modified this crate. The modified files carry a
notice at their top and mark each changed region with `Keitora patch`.
`tests/keitora_glyph_animation.rs` and `tests/keitora_a11y_replay.rs` are new. The unmodified
files are as published.

| Patch | Files |
|---|---|
| `gpui-pre/0001-timed-glyph-animation` | `src/elements/svg.rs`, `src/scene.rs`, `src/window.rs`, `src/app.rs`, `src/gpui.rs`, `Cargo.toml` (its test target), `tests/keitora_glyph_animation.rs` (new), this file |
| `gpui-pre/0002-a11y-cached-view-replay` | `src/window.rs`, `src/window/a11y.rs`, `src/gpui.rs`, `Cargo.toml` (its test target), `tests/keitora_a11y_replay.rs` (new), this file |

The patches themselves, what they do and how to rebuild or check this copy are in
`patches/` (`README.md`, `apply.ps1`). Don't edit this folder by hand without
regenerating the patch: `pwsh -File patches/apply.ps1 -Check` must pass.
