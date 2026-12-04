# 001 — the perf report's run root and scrubbers

**Sequential**, first. Rules: `000-prompt.md`.

## Goal
Proposal §14: the report's `run_root` and its scrubbers name the root the panes actually ran under
(an isolated run's perf root), and the harness scrubs that root out of the run logs.

## Implementation
- `gpui/app/src/focus/drive.rs`: `run_root(TerminalsChoice)`, `report_scrubber(TerminalsChoice)`;
  `write_report(&DriveOptions, &Value)`; the report's `run_root` from `run_root(opts.terminals)`.
- `gpui/perf/src/main.rs`: `scrubbers` → `[Scrubber; 3]` with the isolated root **first** (each
  scrubber also rewrites the username, so a root containing the user must match before that).

## Validation (red first)
`cargo test -j 4 -p keitora-gpui-perf` and `cargo test -j 4 -p keitora-gpui --features perf the_run_root`;
clippy on both with `perf,screenshot`.

## Commit
`fix(gpui-perf): point the report's run root and scrubbers at the isolated server root`
