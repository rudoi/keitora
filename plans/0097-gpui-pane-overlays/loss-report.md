# 0097 — Loss check

The original proposal (`a1cc526c`, after the rebase onto `6a3a01bd`) compared with the current one
(after refine cycles 1 and 2 and the in-place singletonize, `7bf6a5c4`), reading the refine tables
(F1–F22, V1–V14, P1–P2) as the change record. Automated diff (Haiku), checked by the driver.

**Preserved:** the goal, the hard constraint and the run_root framing; every UI string in "What
React does" (byte-identical except the reworded prompt-hint drop rule); the placement table; Scope
In 1–5 and all eight Out seams; departures 1–7 verbatim; the architecture and the untouched pump and
present paths; the signatures in §1–§4; the real-backend stubs and the mock's default scripts; the
store's fields and effects; the rail routing; the render child; the view's layout and ticker; the
layers note; zero-work tests 4 and 5; the model, store and shell test lists; all 10 screenshot
variants and the parity file; the run_root fix and its commit message; Perf, Dependencies,
Complexity and Risks.

**Modified, with justification** (row cited): prompt-mark rule (F11, V4); empty escalated reason
(F16); `paused`/`pending_count` precedence (V12); camelCase wire (F12); two in-flight texts and their
tone (F10, F18); `Fresh` → Info (F18); `PaneStatus` with `From` in the terminal crate (F22); the
`jsonl` parameter (F19); the mock's wake, hang, dropped receivers and the `mock_tests.rs` ripple
(F7, F8, V10); the CLI on the worktree record (F9); demo hooks (F13); `perf_active()` (V11); restart
marks resolved at once and per mount (F3, V4, V5); session keys (V9); the rail `Clock` and its
plumbing (F17, V6, V7); the quiet check (P1); `RailEvent::Drive` placement, `pane_drive` by `driven`,
`StageLane.resolved` (F20, F14); lane-aware subscriptions (F1); the `pane_overlays` rename (F15,
V8); the focus rule, sync placement, recreate on lane change, window-less teardown,
`was_on_overlay` (F2, F4, F5, V1–V3, V14); per-entity counters and non-vacuity (F6); departures
8–13.

**Intentionally dropped:** the process-global overlay render counter (F6); the wall-clock elapsed
(F17); the single in-flight string (F10); "called from `refresh` (end)" (V2); the open questions
(settled in cycle 1).

**Unintentionally dropped — all restored:**
- U1: the Architecture trigger list now includes the view switches (`show_view`,
  `open_diff`/`close_diff`) that §8 added.
- U2: zero-work test 3 again states that the pump path is unchanged.
- U3: §12 now places the exhaustive `PaneStatus` mapping test in the terminal crate.
- U4: §12's store tests now say the prompt mark survives `Attaching`, and the in-flight test checks
  both texts.
- U5: §13 names the `set_drive_session`/`update_drive` hooks; the took-over note rides on the
  `drive-paused` demo (no eleventh variant).
- U6: "What React does" now gives React's two in-flight texts with their sources.

Nothing is left unintentionally dropped.
