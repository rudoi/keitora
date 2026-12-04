# 0094 — the diff viewer: implementation entry point

Proposal: `plans/0094-gpui-diff-viewer/proposal.md` (D1–D16, then the binding revisions V1–V19).
Branch: `llm/andrew/keitora/0094-gpui-diff-viewer` (from local trunk `gpui-poc`; local only).

Sequential: each stage builds, passes its tests and is committed before the next. Built with
`/tdd`, one slice at a time. New logic ships with tests in the same commit (`#[cfg(test)]` in the
model and backend, headless GPUI tests on `MockBackend` in the app). Builds use `-j 4`. No herdr.

| Stage | Goal | Commit |
|---|---|---|
| 001 model | `diff.rs` (wire types), `diff_tree.rs` (tree port + `TreeState`), `diff_rows.rs` (rows + `split_by_spans`), every `diffRows.test.ts` case ported | `feat(gpui-model): diff wire types, file tree and row transforms` |
| 002 engine contract | `attach_spans` extracted in `src-tauri` (behaviour unchanged, tested); `gpui_mock_fixture_matches_the_engine` and the wire golden test; `fixtures/diff_sources.json` and `diff_wire.json` blessed | `test(diff): pin the GPUI mock's spans and wire shape to the engine` |
| 003 seam + mock | `Backend` diff methods keyed on the registry key, `DiffWatch` guard, `Arc<FileDiff>`, `Event::DiffBaseChanged`, `UiStub::OpenDiff` removed; `mock_diff.rs` change sets (cached, large set, span cap), base resolution, read hooks, actions; tests | `feat(gpui-backend): a diff seam and a mock diff world` |
| 004 view | `gpui/app/src/diff/`: data flow (V1, V2, V8), tree panel (`uniform_list`), header, states, rows (`list`, wrapping, spans), theme `DiffColors`; `RailEvent::OpenDiff`; shell overlay with the close rule (V11, V12); headless tests | `feat(gpui): the diff view overlay with tree and virtualised rows` |
| 005 picker + prefs + CLI | base picker (V5), toggles persisted in the state file, `--view diff`, `--diff-worktree`, `--diff-demo`; screenshots dark and light | `feat(gpui): diff base picker, persisted toggles and diff screenshots` |
| 006 perf + docs | `diff_perf.rs`, `--diff-perf`, the `diff` suite in `gpui/perf`, seeded baseline (`--update-baselines --only diff --runs 10`), README table; `parity.md`, FRICTION notes, GLOSSARY **Diff base** | `perf(gpui): a diff view suite with its baseline` and `docs(gpui): diff viewer parity and friction notes` |

Validation per stage: `cargo test -j 4 -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui`
and clippy on the touched crates (`-D warnings`); stage 002 also `cargo test -j 4 -p keitora --lib
diff`. At the end: `cargo fmt --check`, both clippy variants from `scripts/ci-local.ps1`,
`cargo test --workspace -j 4`, `yarn test`, `pwsh scripts/gpui-perf.ps1 --runs 3`.
