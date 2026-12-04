# GPUI patches

Keitora's patch sets for five crates, at the versions `gpui-kit =0.11.0` pins: GPUI's Windows
platform crate **`gpui-pre-windows`** 0.3.14 (the `*.patch` files in this folder), GPUI's core
crate **`gpui-pre`** 0.3.14 (the `*.patch` files in `gpui-pre/`; its vendored copy leaves out the
published `examples/`, whose `[[example]]` targets are only built for the crate itself),
gpui-kit's **`gpui-base`** and **`gpui-component`** 0.11.0 (`gpui-base/`, `gpui-component/`), and
GPUI's macOS platform crate **`gpui-pre-macos`** 0.3.14 (`gpui-pre-macos/`). `apply.ps1` applies
and checks them in that order. Each is carried as a vendored copy per ADR-0003
(`docs/adr/0003-vendored-patch-sets-for-upstream-deps.md`):

- `vendor/<crate>/`: the crate's published source with its patches applied, its
  `LICENSE-APACHE`, and a `PATCHED.md` with the Apache-2.0 modification notice. The root
  `Cargo.toml` points `[patch.crates-io]` at it and lists it under `exclude`, so workspace clippy
  and tests never lint or run upstream's code.
- `patches/*.patch`: each patch as a diff against the published crate (paths `a/…` /
  `b/…` from the crate root), the source of truth for what changed.
- `apply.ps1`: rebuilds each vendored copy from the registry source plus its patches, or checks
  that it still matches (`-Check`, which ignores CR at line ends; `-Crate <name>` for one).

Every changed region in the vendored files is marked `Keitora patch`. The patches apply in name
order; each is a diff against the published crate with the ones before it applied.

## The patches

| Patch | What it does |
|---|---|
| `0001-demand-driven-vsync.patch` | Upstream's `VSyncProvider` thread invalidates every window on every vblank, so an idle window runs GPUI's frame callback at the display's refresh rate. With the patch a window gets frames only when it asks, as on macOS. It asks through `frame_waker` and `schedule_frame` (GPUI's own re-arming: dirty views, next-frame callbacks, scene animations, throttled retries); through every present (`WindowsWindow::draw`), so GPUI's keep-presenting after high-rate input keeps getting `WM_PAINT`s and a frame that presents nothing ends the chain; through a re-entrant `WM_PAINT` that had to be deferred; on restore from minimized; and through DirectManipulation (touchpad scrolling, updated only inside `WM_PAINT`): the pointer hit-test, a viewport status other than ready, and every content update. The vsync thread invalidates only shown windows that asked, keeps invalidating a window for 250 ms after its last request (a backstop), and parks while no shown window wants frames (1 s timeout, which also bounds the idle device-lost check). Hidden or minimized windows neither consume their demand nor keep the thread awake. A thread woken from its park invalidates at once instead of waiting a vblank. OS-sent `WM_PAINT` (resize, expose) and the app's own invalidations are unaffected. `WindowsPlatform::debug_state` reports the patch list, the vsync mode and running counts of `WM_PAINT`s and presents, which every perf report records under `env`. |
| `0002-early-directx-devices.patch` | Upstream creates the DirectX devices (the DXGI factory and `D3D11CreateDevice`, which loads the GPU's user-mode driver) in `run`, on the main thread, after the platform is built and before the app's launch callback; on a desktop NVIDIA driver that is about 200 ms with nothing else running, the largest single cost before the first frame. With the patch a `DirectXDevices` thread starts creating them at the top of `WindowsPlatform::new`, so the driver loads while the platform builds OLE, DirectWrite, its window and the drag-and-drop helper (about 50 ms), and `run` takes the result. An early failure (an error or a panicked thread) is retried on the main thread as upstream creates them, so it is reported the same way; a platform that starts headless discards them. Creating the devices off the main thread is what upstream already does after a device loss (the vsync thread recreates them). `debug_state` reports which path made the devices the platform holds: `"devices": "early"`, `"serial"` (made in `run`), `"retried"` (the early creation failed) or `"none"` (headless). |
| `gpui-pre/0001-timed-glyph-animation.patch` (core) | Upstream can move only an SVG with a scene animation (`TimedTransformation`, evaluated by the window before every present, so nothing re-renders): every animation runs on one app-wide clock, with no start time and no hold, and glyphs are always painted still. The patch adds three things, all new API, so existing behaviour is unchanged. **Timing:** `TimedTransformation::starting_at(origin)` (time counts from `origin` on the app's animation clock, `App::animation_time()`, and before it the pose is `from`), `with_delay(d)` (each cycle holds at `from` for `d`, then moves over the period) and `with_pixel_snap()` (the translation lands on whole device pixels, so moving text keeps its rasterized coverage). With no start and no delay the pose is computed exactly as before. **Moving glyphs:** `Window::paint_animated_text(clip, travel, motion, f)` paints `f`'s glyphs as sprites carrying `motion`, both grayscale and subpixel (ClearType) ones; the subpixel sprite's old padding holds its animation id. The glyphs' real clip is set at insert, and they are culled and ordered by the box they sweep between the motion's ends, so a glyph that starts outside its box but scrolls into it is kept, also when a cached view's scene is replayed. The text's own per-glyph cull is let through by a mask widened rightwards by `travel` while `f` runs. Emoji glyphs don't move. **Reports and tests:** `gpui::KEITORA_PATCHES` names the patch for perf reports (`env.gpui_core_patches`), and test-support accessors read and advance a window's sprites and force subpixel text. The app uses it for the rail title marquee. |
| `gpui-pre/0002-a11y-cached-view-replay.patch` (core) | Upstream's `Window::reuse_prepaint` replays a cached view's hitboxes, tooltips, dispatch subtree, element states, layouts and deferred draws, but not its AccessKit nodes, so under a screen reader every frame that reuses a view drops that view's nodes (focus falls to the window, live regions re-announce). The patch replays them. `PrepaintStateIndex` also records how many nodes are finished, so a view's (or deferred draw's) prepaint range spans its nodes: a contiguous post-order slice of the frame's list, whose top-level nodes (those no node in the slice lists) are re-attached under the current node with their subtrees copied, bounds and focus ids copied and action listeners moved. Focus inside a replayed view is resolved at the end of the frame (the node registered with the window's focus id, when nothing claimed focus), and so is the previous active descendant, only if it was replayed this frame and focus is on the same node as before (a descendant drawn fresh without its claim, or a focus that moved, drops it). A subtree clashing with an id already in the frame is skipped whole, and after a replay the tree's repair drops nodes no parent lists (AccessKit panics on either). `Window::transact` rolls the nodes back with the rest. The previous frame is kept only while a11y stays active; an inactive frame forgets it, so nothing replays across a gap, and the first active frame after one reuses no view (it renders as a refresh).  The previous frame is kept as repaired, so a dropped orphan never replays. Cost while a11y is active: one clone of the finished list per frame (kept as the previous one) and a clone of each replayed node. `keitora_a11y_replay()` reports the switch, `Window::keitora_force_a11y_active` (test-support) turns a test window's a11y on, and the patch is listed in `KEITORA_PATCHES`. |
| `gpui-pre-macos/0001-stable-toolchain.patch` (macOS) | Upstream calls `Option::map_or_default` in three places in `src/window.rs`; it is still unstable on the pinned toolchain (1.96.1, rust#138099), so the macOS platform didn't compile at all. Each becomes `.map(f).unwrap_or_default()`, which is the same thing. Nothing else in the macOS crate changes; drop the patch once the API is stable on the pinned toolchain. |

| `gpui-base/0001-dialog-a11y.patch` | The base `Dialog`'s host (the `Role::Dialog` node) is **modal** for accessibility clients (Radix's `aria-modal`; GPUI has no setter, so the host sets it on its own AccessKit node through `a11y_synthetic_children`) and takes an accessible description (`Dialog::accessibility_description`, Radix's `aria-describedby`). `src/lib.rs` adds `KEITORA_PATCHES` and the switch `keitora_a11y_patches()`. |
| `gpui-component/0001-dialog-a11y.patch` | The component `Dialog` holds its base dialog privately and passes no accessible name through, so a dialog reached assistive technology unnamed. The patch adds `Dialog::accessibility_label` and `Dialog::accessibility_description`, forwarded to the base host (the base `AlertDialog` takes neither and is left as it is). Needs the gpui-base patch. `src/lib.rs` adds `KEITORA_PATCHES`. |
| `gpui-component/0002-menu-item-names.patch` | A custom element menu item (`PopupMenuItem::element`, how every app menu row is built) reached assistive technology unnamed (`a11y_label()` returned `None`). The patch adds `PopupMenuItem::accessibility_label`, stored on the `ElementItem` and returned by `a11y_label()`, which names the item's row. |
| `gpui-base/0002-input-description.patch` | An input's accessibility projection (`InputAccessibility`, what the editor's AccessKit node is built from) carries a name and a placeholder but no description, so a field couldn't say why its value is invalid (AccessKit has no `aria-invalid`). The patch adds `InputAccessibility::with_description`, written on the editor's node as its description. New API only: an input given none is unchanged. |
| `gpui-base/0003-public-a11y-disabled.patch` | gpui-base marks a disabled control's AccessKit node disabled through a wrapper element (`A11yDisabled`, `a11y_disabled.rs`; GPUI has no `aria_disabled` setter), but kept it crate-private, so gpui-component's menu items couldn't use it. The patch makes `A11yDisabled` and `A11yDisabledExt` public and exports them. Visibility only. |
| `gpui-component/0004-menu-item-semantics.patch` | Every popup-menu row reached assistive technology as a `MenuItem`, and `disabled` only changed its styling: a separator was an unnamed menu item, a heading a disabled one, and a disabled item read as usable. The patch gives each row its role (separators `Splitter`, which UIA reports as a separator; `PopupMenuItem::Label` rows `Heading`; menu items otherwise), marks a disabled menu item's node disabled (gpui-base's 0003), and adds `PopupMenuItem::accessibility_role` (a heading built as an element row) and `PopupMenuItem::accessibility_description` (why an item is disabled, say) for element items. Keyboard navigation is unchanged: it skips rows by kind and the disabled flag, not by role. Needs gpui-base's 0003; switched off with the other accessibility patches. |
| `gpui-component/0003-input-description.patch` | The component `Input` builds the projection and took only a name. The patch adds `Input::aria_description`, passed to gpui-base's projection while the accessibility patches are on. Needs gpui-base's 0002. |

## Switches

| Variable | Effect |
|---|---|
| `KEITORA_GPUI_VSYNC=always` | Upstream's behaviour: every window invalidated on every vblank. `debug_state` then reports `"vsync": "always"`, and the perf harness refuses the run. |
| `KEITORA_GPUI_DEVICES=serial` | Upstream's behaviour: the DirectX devices are created in `run`, on the main thread. `debug_state` then reports `"devices": "serial"`. |
| `KEITORA_GPUI_A11Y=stock` | Upstream's accessibility trees: the dialog host isn't modal and takes no description, gpui-component passes no dialog or menu item names or input descriptions through, and a reused cached view doesn't replay its nodes (any case, spaces ignored). |
| `KEITORA_MARQUEE=off` | The app never calls the core patch's moving-glyph API: every rail title paints still and ellipsized, as without the marquee. The patch itself changes no existing behaviour. |

## Tests

The vendored crate's unit tests (the patches' decisions live in `src/frame_demand.rs` and
`src/early_devices.rs`) aren't part of the workspace run. Run them with the crate's own lock
and a separate target dir:

```powershell
cargo test --manifest-path vendor/gpui-pre-windows/Cargo.toml -j 4 --target-dir target/vendor-test
cargo test --manifest-path vendor/gpui-base/Cargo.toml -j 4 --target-dir target/vendor-test --lib keitora_patch_tests
```

The core patch's tests are an integration test, over a text system whose glyphs rasterize
(the default test one paints none). It links the library without its `cfg(test)` modules, two
of which need files the vendored copy doesn't carry:

```powershell
cargo test --manifest-path vendor/gpui-pre/Cargo.toml --features test-support --test keitora_glyph_animation --locked -j 4 --target-dir target/vendor-test
cargo test --manifest-path vendor/gpui-pre/Cargo.toml --features test-support --test keitora_a11y_replay --locked -j 4 --target-dir target/vendor-test
```

## Changing a patch

Edit the vendored copy, then regenerate the patch from a copy of the registry source with the
patches before it applied (`a`; for `gpui-pre`, without `examples/`) and the vendored copy (`b`),
side by side in a scratch folder; for the platform crate's last patch:

```sh
git -c core.autocrlf=false diff --no-index --no-prefix a b > patches/0002-early-directx-devices.patch
```

and rewrite new files' `diff --git b/x b/x` headers to `a/x b/x`. Then
`pwsh -File patches/apply.ps1 -Check` must pass.

## Upgrading GPUI

Moving to a new GPUI version: bump `$Version` in `apply.ps1` and the pins, run
`pwsh -File patches/apply.ps1` to re-apply the patches onto the new published source
(fix any rejected hunk and regenerate the `.patch`), then run the perf harness. Upstream PRs are
offered by the user. The core patch is meant to be offered upstream as two changes: the
timing (`starting_at`, `with_delay`, `with_pixel_snap`) on `TimedTransformation`, and animated
glyphs (`paint_animated_text`); its Keitora-only parts (the patch list, the test accessors)
stay here.
