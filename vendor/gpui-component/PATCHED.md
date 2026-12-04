# Patched copy of gpui-component 0.11.0

This is the published source of the crate **`gpui-component` 0.11.0** (crates.io, the version
`gpui-kit =0.11.0` pins), licensed under the Apache License 2.0 (`LICENSE-APACHE`), with
Keitora's patches applied. The root `Cargo.toml` points `[patch.crates-io]` here.

**Notice (Apache-2.0, section 4(b)):** Keitora modified this crate. The modified files carry a
notice at their top and mark each changed region with `Keitora patch`. The unmodified files are
as published.

| Patch | Files |
|---|---|
| `0001-dialog-a11y` | `src/dialog/dialog.rs`, `src/lib.rs`, this file |
| `0002-menu-item-names` | `src/menu/popup_menu.rs`, `src/lib.rs` (the patch list), this file |
| `0003-input-description` | `src/input/input.rs`, `src/lib.rs` (the patch list), this file |
| `0004-menu-item-semantics` | `src/menu/menu_item.rs`, `src/menu/popup_menu.rs`, `src/lib.rs` (the patch list), this file |

What they do: the component `Dialog` passes an accessible name and description
(`accessibility_label`, `accessibility_description`) through to its base host (0001); a custom
element menu item takes an accessible name (`PopupMenuItem::accessibility_label`, 0002); an
`Input` passes an accessible description (`aria_description`) through to gpui-base's input
projection (0003, needs gpui-base's 0002); each menu row reports its role (separators
`Splitter`, labels `Heading`), a disabled item its disabled state, and an element item a role
and description it is given (0004, needs gpui-base's 0003); `KEITORA_PATCHES` in `src/lib.rs` lists them. `KEITORA_GPUI_A11Y=stock` switches them off.

The patches themselves, what they do and how to rebuild or check this copy are in
`patches/` (`README.md`, `apply.ps1`). Don't edit this folder by hand without
regenerating the patch: `pwsh -File patches/apply.ps1 -Check` must pass.
