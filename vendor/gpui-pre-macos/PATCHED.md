# Patched copy of gpui-pre-macos 0.3.14

This is the published source of the crate **`gpui-pre-macos` 0.3.14** (crates.io; Zed's
`gpui_macos` crate, snapshot of zed@f126950), licensed under the Apache License 2.0
(`LICENSE-APACHE`), with Keitora's patch applied. The root `Cargo.toml` points
`[patch.crates-io]` here.

**Notice (Apache-2.0, section 4(b)):** Keitora modified this crate. The modified file carries a
notice at its top and marks each changed line with `Keitora patch`. The unmodified files are as
published.

| Patch | Files |
|---|---|
| `0001-stable-toolchain` | `src/window.rs`, this file |

The patch, what it does and how to rebuild or check this copy are in `patches/`
(`README.md`, `apply.ps1`). Don't edit this folder by hand without regenerating the patch:
`pwsh -File patches/apply.ps1 -Check` must pass.
