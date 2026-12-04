# 001 — frame trace
Goal: per-echo breakdown of frame_read → painted. Implementation: `gpui/app/src/focus/frame_trace.rs`
(pure join + `ticks_to_next_vblank`, tested), `PaneObserver::{pump_woke, drawn}` (default no-op),
`TerminalElement` stamps gated on `stamp`, `cx.defer` after Present, the typing probe merges
`FrameTrace::hops` into the repeat's samples. Harness: `info` metrics for the main `ui_*` p50s.
Validation: unit tests; one harness run shows the `ui_*` rows.
