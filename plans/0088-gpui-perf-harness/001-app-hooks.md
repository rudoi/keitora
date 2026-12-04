# 001 — App hooks

**Goal:** the harness never parses prose, and no perf window is throttled when it loses focus.

- `gpui/app/src/perf.rs`: `DragReport::to_json` (same field names as the live/board
  runs) written to `--perf-out`; `start` takes the out path.
- `gpui/app/src/cli.rs`: `--perf-out` accepted with `--drag-perf`; `perf_run` visible to main.
- `gpui/app/src/main.rs`: `inactive_frame_interval = None` for `perf_run() || focus_drive()`.

**Validation:** `cargo test -p keitora-gpui --features perf -j 4`; a release
`--drag-perf --perf-out` writes the JSON.
