# Patched copy of gpui-base 0.11.0

This is the published source of the crate **`gpui-base` 0.11.0** (crates.io, the version
`gpui-kit =0.11.0` pins), licensed under the Apache License 2.0 (`LICENSE-APACHE`), with
Keitora's patches applied. The root `Cargo.toml` points `[patch.crates-io]` here.

**Notice (Apache-2.0, section 4(b)):** Keitora modified this crate. The modified files carry a
notice at their top and mark each changed region with `Keitora patch`. The unmodified files are
as published.

| Patch | Files |
|---|---|
| `0001-dialog-a11y` | `src/dialog.rs`, `src/lib.rs`, this file |
| `0002-input-description` | `src/input/base/state.rs`, `src/lib.rs` (the patch list), this file |
| `0003-public-a11y-disabled` | `src/a11y_disabled.rs`, `src/lib.rs` (the export and the patch list), this file |

What they do: the base `Dialog` host is modal and takes an accessible description
(`accessibility_description`); `src/lib.rs` adds `KEITORA_PATCHES` and the
`keitora_a11y_patches()` switch (0001). An input's accessibility projection takes a
description (`InputAccessibility::with_description`), written on the editor's node (0002).
The disabled wrapper (`A11yDisabled`, `A11yDisabledExt`) is public, so gpui-component's menu
items can mark their nodes disabled (0003).
`KEITORA_GPUI_A11Y=stock` switches the patches off (and gpui-component's accessibility patches
with them).

The patches themselves, what they do and how to rebuild or check this copy are in
`patches/` (`README.md`, `apply.ps1`). Don't edit this folder by hand without
regenerating the patch: `pwsh -File patches/apply.ps1 -Check` must pass.
