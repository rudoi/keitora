# 010 — demos, screenshots and parity notes

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §13: `DemoSurface::Overlay` with its 10 variants in `cli.rs` (`Demo::ALL` grows), the seeds and
acts in `demo.rs`, a headless test per demo, 20 PNGs (dark and light) under `gpui/results/screens/`,
each looked at and fixed if wrong, and `plans/0097-gpui-pane-overlays/parity.md` (the checks and the
proposal's departures).

## Implementation
Captures, per demo and theme, with temp homes (record `%APPDATA%\keitora\keitora.toml`'s mtime before
and after):
```powershell
$env:KEITORA_CONFIG_HOME = "$env:TEMP\k97-cfg"; $env:KEITORA_GPUI_DATA_DIR = "$env:TEMP\k97-data"
cargo run -j 4 -p keitora-gpui --features screenshot -- --scenario normal --view focus --width 1280 --height 800 --theme dark --demo overlay:drive --screenshot gpui/results/screens/overlay-drive-dark.png
```

## Validation
`cargo test -j 4 -p keitora-gpui --features keitora-gpui/screenshot`; clippy (both feature sets);
`git status` shows only the CLI and demo code, 20 new PNGs and `parity.md`.

## Commit
`docs(gpui): pane overlay demo screenshots and parity notes`
