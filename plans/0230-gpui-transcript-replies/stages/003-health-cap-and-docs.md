# 003: #211's cap, and the docs

## Goal
`completion_without_stop` on the preview reads as it does in the desktop app, now that replies come from transcripts:
no info cap. The packaging README says where a reply comes from.

## Implementation (proposal: scope 4–5, "#211's cap")
First, on the rebased base, run `git grep -n completion_without_stop -- gpui/backend-real/src/health.rs`.
- **Order A** (#211's stage 003 landed with the cap): remove the cap from `gpui/backend-real/src/health.rs`, and turn its
  capped test around (a latest herdr-only completion with no reply warns). Record it in the refinement log; the
  orchestrator tells #211's owner.
- **Order B** (no cap on the base): nothing to remove. If #211's stage 003 is in flight on its branch, the orchestrator
  tells its owner that R1 Q3's condition is met and the cap isn't added. Add the parity test below only if the monitor
  already reads `TurnEngine::turn_health()` on the base; otherwise #211's stage 003 adds it. Note which in the
  refinement log.
- **Parity test** (either order, once the monitor reads turns): an engine whose latest completion's reply came from the
  transcript makes `completion_without_stop` info; one whose latest herdr-only completion has no reply warns.
- **Docs**: `gpui/packaging/README.md:231-235`. The installed Keitora records each turn's reply from the Stop hook, else
  from the agent's own transcript (Claude, Codex honouring `CODEX_HOME`, Antigravity), as the Tauri app does. A turn with
  neither has no reply, and `keitora read` still shows the pane.

## Tests
- The parity test above (or #211's turned-around test, in Order A).
- The touched crates, clippy and fmt, as in the rules.

## Commit
Order A: `feat(gpui-backend-real): report hook-less completions at full severity`. Order B:
`docs(gpui): say where the preview's turn replies come from`.
