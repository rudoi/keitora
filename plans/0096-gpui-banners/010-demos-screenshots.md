# 010 — `--demo` captures, screenshots and the parity file

**Sequential.** After 005 to 009; before 011. Rules: `000-prompt.md`.

## Goal

One screenshot-only flag with 13 demos, 26 inspected captures (dark and light), the parity file with the
recorded departures, and FRICTION notes.

## Prerequisites

- 009 committed; machine quiet (screenshot builds use the `screenshot` feature).

## Implementation

Proposal sections "Screenshots" and "Perf" (the info-only measurements).
1. `cli.rs`: `--demo <surface>:<variant>` parsed into `Demo { surface, variant }` enums; `--toast-demo`
   stays. `screenshot.rs`: the 13 setups through mock hooks and the stores, then `settle`; a unit test per
   demo name parses and runs (headless, no PNG needed).
2. Capture, per demo and theme:
   ```powershell
   cargo run -j 4 -p keitora-gpui --features screenshot -- --scenario normal --view focus --width 1280 --height 800 --theme dark --demo banner:update --screenshot gpui/results/screens/banner-update-dark.png
   ```
   (repeat for `--theme light` and every demo; 26 files). **Look at every image** and check it against the
   React look; the table "Checks that only a screenshot can make" names the capture for each check.
3. `plans/0096-gpui-banners/parity.md`: the checks with their verdicts, and the departures: fixed perf
   head, help takes focus, no blur, honest restart toast, toast kinds, no copy-failure toast, `name_cmp`
   for `Intl.Collator`, busy spinner re-render until the render budget task. Record the two info-only
   measurements (perf overlay open in `large`; one typing run with a banner and the overlay up) once
   011's perf run is done, or mark them owed here and fill them in 011.
4. `gpui/FRICTION.md`: the sticky-header departure, the missing backdrop blur, the `?` keystroke finding.

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-gpui --features keitora-gpui/screenshot
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: pass; `git status` shows 26 new PNGs under `gpui/results/screens/`, `parity.md`, FRICTION and
the CLI and screenshot code only; no existing PNG changes.

## Commit

```
docs(gpui): banner and overlay demo screenshots, parity notes and friction

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
