# 0096 — Loss check (light)

The original proposal (`a2d6b360`) is compared with the current one (after refine cycles 1 and 2, whose
tables F1-F18, R1-R12 and C1-C23 are read as the change record).

**Preserved:** every surface (update, agent update and recovery banners, perf overlay, help); every
exact string; the banner order; the scope and out-of-scope lists with their seams; the lease behaviour
(4 s renewal, release on close, serial calls); the mock sampler's shape (first sample after 1 s, every
2 s, lapse, history of 150); `UiStub::AgentUpdate`; the rail footer events; `.cached()` banners; the
perf overlay mounted only while open; the layers module; the ported React tests; every headless test
group (banners, perf, help, layers); the info-only perf measurement; the parity file; open questions 1-8.

**Modified, with justification:**
- Layers: `SWITCH`/`QUIT` constants became a documented rule, and gpui-component's real priorities are
  recorded (R1).
- `UpdatesStore` is the single updater owner instead of state inside `BannerStack` (R2); `update_apply`
  never quits and the app quits through `quit_for_update` (R3, C18).
- Mock updater: the `UpdateApplied` action became `UpdateDownload`/`UpdateApply` with Tauri's phase rules
  (C12, C15). Mock restart returns stopped plus live sessions across projects, not the active project's
  (C11). `set_agent_update` takes an entry (F13, C1).
- Perf: a fixed head outside the scrolling rows, with the sticky-header departure now recorded (F17, OQ13);
  `name_cmp` replaces "the rail's natural compare" because the rail has none (C8); the lease is one
  consumer task with a refcounted guard (D14); the script driver advances in fixed 250 ms steps (D13).
- Help: `terminal.search` became `search.open` in the `Terminal` context (F7); table order follows
  `DEFAULT_BINDINGS` (C9); rows gained `keystroke`/`context`/`action`/`handled` for the keymap task (R6, C22).
- Toast kinds: restart toasts are `Info` and the N-session text is honest about pane restarts (F14, OQ5).
- Perf button pressed style is `accent-text` only (C3). Demos moved from three flags to one
  `--demo <surface>:<variant>`.
- Tests grew (render counts, resize count, wire round-trips, mock updater and sampler tests).

**Dropped on purpose:**
- Binding `TogglePerf` again in `Terminal`, and `shift-/` for `?` (F1, F2, OQ7, OQ8).
- The `Could not copy: …` toast: GPUI's clipboard write cannot fail (C23).
- Refreshing the offline screenshots: they are rail-root captures and don't change (C4).
- The `QUIT`/`SWITCH` constants (R1).

**Dropped by accident (restored in the proposal):**
- The test for a failed release-notes open (`Could not open release notes: …`): the original test list had
  it and both refine cycles lost it. Restored as `a_failed_release_notes_open_toasts`.
- The `on_key_down` fallback for `?` if a layout fails (original Risk 1). Restored as a one-line fallback
  in Risk 1.
