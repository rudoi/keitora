# 003: turn checks

## Goal
On the Main build's real-projects home, with the lease Owned, `completion_without_stop` and `turn_start_not_observed` fire
from the `TurnEngine`'s memory, as Tauri's fire from its engine's. Needs #223.

## Implementation (proposal: scope 3, Q1, Q3)
- `TurnEngine::turn_health() -> Vec<(SessionKey, TurnHealth)>` (`be/flows/turns.rs`). ren adds it in #223's quality pass;
  add it here only if the landed #223 lacks it. It is `TurnMemory::health()` per driven key, sorted, as Tauri's
  `SessionEngine::turn_health()` (`src-tauri/src/engine/mod.rs:869`).
- **Monitor feed.**
  - `HealthMonitor::tick` takes `engine: Option<&TurnEngine>`. `Poller::run_once` passes its `turns` engine, the one
    `track_turns` set; it is already stepped earlier in the same tick.
  - `gather` maps `turn_health()` by key and sets `WorktreeInputs.turns` (today `None`, `be/health.rs:365`).
- **Pane hint.** `turn_start_not_observed` reads `key.pane_id`, else `view.pane_id`. Until stage 004 fills them, the
  message has no `(try: herdr agent explain …)` hint. Stage 004 adds it; test the hint there.
- **`NoTranscript`.** No relabelling (Q3 default). A herdr-only finish's `transcript_miss: no_provider_support` passes
  through to the finding's detail.

## Tests (`FakeHost` scripted `agent_list`, a fake `TurnLease`, temp stores)
- Two herdr-only completions among the last five raise `completion_without_stop`: warn while the latest has no reply,
  info otherwise. Three hook replies clear it at once. An agy lane never fires.
- A delivery with no activity for the stall raises `turn_start_not_observed`, and a later completion clears it at once.
- An unjudged key (another server's delivery) and a standby lease contribute no notes, so nothing fires.
- With no engine (the sandbox and the Preview build), both stay silent.
- One `run_once` steps the engine before the health tick, so a completion is seen in the same tick.
