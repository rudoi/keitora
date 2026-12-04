# 0082 — GPUI spike: implementation entry point

Read these first: `../0082-gpui-spike.md` (the proposal; decisions D1–D17 are binding),
`reference.md` (verified APIs and the herdr protocol) and `/GLOSSARY.md`.
Branch: `llm/andrew/keitora/0082-gpui-spike`.

## Stages (sequential; each is tested before the next starts)
1. `001-core-herdr.md`: scaffold the workspace, the herdr client, Scratch-pane lifecycle, the
   Controller, paste, and a `probe` CLI with a first live check.
2. `002-model-keys-workload.md`: the terminal model, key encoder and workload logic (pure, unit-tested).
3. `003-gpui-app.md`: the GPUI window, rail, pane element, input, switching and status strip.
4. `004-measure.md`: run workloads from the app, paint stamps, replay, scrubbed results JSON,
   `memsample`.
5. `005-run-findings.md`: release build, measurement runs, a Keitora sample, `findings.md` with the
   friction log.

## Rules for every stage
- **Isolation:**
  - Only Scratch panes the spike created. Never take over a Pane found through `pane list`.
  - Never start, stop or restart a herdr server.
  - Never write under `%USERPROFILE%\.keitora`.
  - Never kill by image name (`taskkill /IM`); kill by PID only.
  - Never run `yarn dev:*`.
- **Build load:** before any `cargo build`, `test` or `check` in `spikes/gpui-term`, confirm there are
  no `cl.exe`, `UnrealBuildTool` or `link.exe` storms (`tasklist`). Always pass `-j 4`. Use the spike's
  own `target/`.
- **Tests:** `core` has no GPUI dependency, so `cargo test -p gpui-term-core -j 4` stays fast. Every
  piece of new core logic ships with `#[cfg(test)]` tests that use fakes; no herdr in unit tests.
- **Public repo:** placeholder names only (AGENTS.md). Results are scrubbed (D16). No `#NNNN` or
  "Stage N" in code or commit messages.
- **Commits:** Conventional Commits, `feat(spike): …` and so on, ending with the configured
  `Co-Authored-By` trailer. Commit once per stage.
- **Friction log:** append to `spikes/gpui-term/FRICTION.md` as you go: what was confusing, API
  mismatches with `reference.md`, compile times (clean and incremental), and workarounds.
