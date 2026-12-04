# 0118: loss report

Sources compared:
- the original proposal (`c522b701`, rebased as `f7c8cf40`);
- refine cycle 1 (`3d360968`): the fact-check, the safety review and the orchestrator's decisions
  1–5 on resume;
- the singletonized proposal (`adadd745`).

## Preserved

- The four brief items:
  - the smoke moves onto an isolated server (D1, D3);
  - the stock comparison runs on isolated servers: stock `herdr.exe` through the spike (D4, D5) and
    keitora-herdr through the isolated-patched path (D6);
  - the scratch-on-live-stock paths are dropped (D1, D2, Technical design);
  - the re-baseline definition (R1–R4, the preconditions, the order).
- No baseline seeding (Scope "Out", Validation).
- Small harness edits for #91 (D8).

## Modified (justified)

- **D2.** `Terminals::Live` was going to keep its name and only get a doc fix. It now becomes
  `#[cfg(test)]` because of the workspace `warnings = "deny"` (fact-check). The ledger helpers that
  only the removed branch used are deleted.
- **Preconditions.** "Temp `KEITORA_HOME` for every run" was replaced by D10 (the real
  `KEITORA_HOME`, read-only, with a file snapshot) after the safety review's blocker and the
  orchestrator's decision 1. The live-registry rule changed from "abort on any modified-time change"
  to D11 (a fixture scan on change), per orchestrator decision 3.
- **Validation.** The interim per-crate test list was replaced by `cargo test --workspace` and
  `yarn test`, because #122 landed. Clippy now also runs with `--features perf`.
- **The comparison.** It uses `echo_nowrap`, and R1 is noted as gating two metrics (fact-check).
- **The isolated guards.** "Not changed" became "the live runner is wrapped in `LiveReadOnly`" (D9,
  orchestrator decision 2).

## Added

- D9 (read-only live clients), D12 (the snapshot script), D13 (stock-copy checks), D14 (one run id)
  and D15 (vitest exclude, orchestrator decision 5).
- The singletonized specifics: verbatim error strings, the `LiveReadOnly` API, the delete and keep
  lists, the tests to repoint, and the snapshot script's interface.

## Intentionally dropped

- The "Keitora (Tauri) not running" precondition the safety review suggested (S5), rejected by the
  orchestrator.

## Unintentionally dropped

None found.
