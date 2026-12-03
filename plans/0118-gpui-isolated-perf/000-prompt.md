# 0118: implementation prompt

Implement `proposal.md` (read all of it first, especially "Exact specifics") on branch
`llm/andrew/keitora/0118-gpui-isolated-perf`. The stages are **sequential**: each stage is built,
tested and committed before the next one starts.

1. `001-live-read-only.md`: the `LiveReadOnly` runner and its three callers (D9).
2. `002-app-drop-scratch.md`: remove `--terminals scratch` from the app and the terminal crate (D1, D2).
3. `003-harness-drop-scratch.md`: remove `--live scratch` from the harness, and rewrite the README's
   live section with the re-baseline (D3–D8).
4. `004-snapshot-and-vitest.md`: `scripts/gpui-live-snapshot.ps1` (D10–D12) and the vitest exclude
   (D15).

**Test rigour:**
- New logic gets `#[cfg(test)]` coverage in the same commit, written test-first (`/tdd`).
- Every `cargo test` run uses fresh temp `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and
  `KEITORA_GPUI_DATA_DIR`, set in the same command and deleted afterwards.
- Builds use `-j 4`, after a tasklist check: no `cl.exe`, `link.exe` or `UnrealBuildTool`, and at
  least 10 GB of free RAM.
- Never run `--backend real`.
- No herdr process is started in stages 1–4. The isolated smokes belong to Testing.

**Commits:**
- Conventional Commits ending with the `Co-Authored-By` trailer.
- No task numbers, "Stage N" or `plans/` paths in source or commit messages.
- Placeholder names only.
