# 001 — layers, overlay scaffold and spinner

**Sequential.** First stage. Rules: `000-prompt.md`.

## Goal

The shared pieces every later stage hangs on: the paint-layer module, the one overlays module and field
in the shell, and a reusable spinner. Nothing visible changes.

## Prerequisites

- On the branch, tree clean. #91 status re-checked (`000-prompt.md`): if it landed, build the spinner on
  its sprite approach.

## Implementation

Proposal sections "Layers", "Spinner", "Shell changes" (the `AppOverlays` part), "Rendering cost".
1. `gpui/app/src/layers.rs`: the five constants and the quit-ordering rule in the module doc;
   `toast.rs` becomes `pub use crate::layers::TOAST as LAYER_PRIORITY;`. `mod layers` in `main.rs`/lib.
2. `gpui/app/src/focus/app_overlays.rs`: `AppOverlays` (`Default`) with `body_overlays()` and
   `window_overlays()` returning empty iterators for now; the perf and help fields are added by 008 and
   009. `FocusShell` gains `overlays: AppOverlays`; `render` calls both (the body row becomes `.relative()`,
   the pane and board layout unchanged).
3. `gpui/app/src/spinner.rs`: `spinner(id, size, color, cx)`, static under `cx.reduce_motion()`, else a
   900 ms repeating rotation of the `loader-circle` icon. Do not touch the pane's own spinner.

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Tests (same commit): `layers` constants are strictly ordered (`MODAL < TOAST`, both above
gpui-component's popup priority) and `toast::LAYER_PRIORITY == layers::TOAST`; `spinner` renders an
element in both motion modes (headless); the shell with an empty `AppOverlays` lays out exactly as
before (the existing `focus/tests.rs` suite stays green). `git diff --stat` shows no screenshot or
baseline files.

## Commit

```
feat(gpui): add a paint-layer scale, an app overlays module and a reusable spinner

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
