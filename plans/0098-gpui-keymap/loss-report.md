# 0098 — loss report

Compared: the orchestrator brief, proposal `7cdfa01` (first draft), `3243fd2` (refine cycle 1: fact-check
+ design review) and `dbcd577` (singletonized). No fracture: the plan stays one document.

## Preserved
- All of `keybindings.ts` (24 rows) as actions + contexts, `when`/`run` parity, generated `bind_keys`,
  help rows from the real table (Global + Board).
- All 46 TS tests mapped one to one (41 new, 2 from #96, 3 existing `pane_keys.rs` tests topped up).
- Root Tab/Shift+Tab/Ctrl+C: the terminal keeps them; the rail decision is recorded.
- Windows double delivery covered by tests; #108 reserved keys and inherited decisions; stacking.
- Scope limits: no `src/` changes, no task store, mock backend only.

## Modified (justified)
- Double-delivery mechanism rewritten: a handled keydown never produces `WM_CHAR`
  (`translate_accelerator`), so the tests target listener propagation and printable-key contexts.
- `selected`/`available` are ready-filtered (review M4), adding departure 8 (mid-switch no-ops).
- Global arrow chords lose to `Input`'s word movement in text fields (departure 7).
- TS tests 39/40/42 map to existing tests (topped up) instead of new duplicates.
- "Rail must rebind Tab/Shift+Tab/Ctrl+C" (brief) → the rail deliberately does not: the root's
  traversal is the focus mechanism #108 needs; pinned by a test. The terminal's rebinding is kept and
  tested.

## Intentionally dropped
- None. (The first draft's "Ctrl chords carry no text" claim was wrong and is replaced.)

## Unintentionally dropped
- None found. Checked: project cycle, view switching (Cmd+N → Focus), zoom, search, Ctrl+N lane
  chords, project chords, help content, Windows double delivery, #108 focus keys, 46-test mapping,
  screenshots in Testing (carried into `000-prompt.md`).
