# Patched copy of gpui-pre-windows 0.3.14

This is the published source of the crate **`gpui-pre-windows` 0.3.14** (crates.io; Zed's
`gpui_windows` crate, snapshot of zed@f126950), licensed under the Apache License 2.0
(`LICENSE-APACHE`), with Keitora's patches applied. The root `Cargo.toml` points
`[patch.crates-io]` here.

**Notice (Apache-2.0, section 4(b)):** Keitora modified this crate. The modified files carry a
notice at their top and mark each changed region with `Keitora patch`. `src/frame_demand.rs` and
`src/early_devices.rs` are new. The unmodified files are as published.

| Patch | Files |
|---|---|
| `0001-demand-driven-vsync` | `src/frame_demand.rs` (new), `src/gpui_windows.rs`, `src/platform.rs`, `src/window.rs`, `src/events.rs`, `src/direct_manipulation.rs`, this file |
| `0002-early-directx-devices` | `src/early_devices.rs` (new), `src/gpui_windows.rs`, `src/platform.rs`, `src/frame_demand.rs` (the patch list), this file |

The patches themselves, what they do and how to rebuild or check this copy are in
`patches/` (`README.md`, `apply.ps1`). Don't edit this folder by hand without
regenerating the patch: `pwsh -File patches/apply.ps1 -Check` must pass.
