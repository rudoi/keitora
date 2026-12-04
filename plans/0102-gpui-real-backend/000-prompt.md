# 0102 — implementation entry point

Proposal: `proposal.md` (refine revisions R1–R17 and the decided questions are binding).
Branch: `llm/andrew/keitora/0102-gpui-real-backend`, from `gpui-poc`.

Sequential stages, each built test-first (`/tdd`), green and committed before the next.

1. `001-core-explicit-paths.md` — registry-taking core forms (R2).
2. `002-contract-suite.md` — `contract` module, World → Scenario, mock aligned on active removal, mock runs it.
3. `003-sandbox.md` — `gpui/backend-real` crate: Sandbox create/open/guard/reset, `gpui-sandbox` bin, script.
4. `004-real-backend.md` — RealBackend: worker, bridge, mapping, real projects/worktrees, skeleton surfaces, opener; runs the contract.
5. `005-app-wiring.md` — `--backend`, `--sandbox`, `--live-home`, SystemClock, sandbox state file, terminals refusal, screenshots.
