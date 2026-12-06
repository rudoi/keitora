# 0274 — Loss report

Compares the first proposal (`dc265878`) and the refine feedback against the final proposal
(`plans/0274-general-terminal-crate.md` after singletonize).

## Unintentionally dropped, now handled

| Item | Outcome |
|---|---|
| The assumption that `[lints] workspace = true` resolves for a git dependency, and that cargo caps lints for non-path dependencies | Dropped in the review rewrite. Restored as an **Assumption** under Manifest, checked by the `file://` git build. |
| "Module names stay as they are" (Out) against the renames `terminal_links` → `links` and `stream/stream.rs` → `stream/byte_stream.rs` | Kept. The first proposal already placed the links code in `links`, and clippy's denied `module_inception` forbids `stream/stream.rs` inside `stream`. The Out line names both renames as the only ones. |

## Intentionally dropped

- The per-stream probe hook, its latency risk and its open question. The user chose to keep the
  `keitora-probe-counters` dependency after review.
- "Land the move as one quick, mechanical stage first". Replaced by seams first, then the move.
- A macOS CI step of its own. `native-tests.yml`'s macOS job runs the whole workspace, which builds
  and tests `keitora-term` with default features; `pipe/unix` is also covered on Linux.

## Modified, as the feedback asked

The wire split, `PASTE_LIMIT` ungated with only the chunking behind `herdr`, the two-argument copy
filter, the opener split with `OpenError` and `Opened`, `find_output_row` staying, the corrected
import counts, the docs list, the CI jobs, the `file://` proof, and the seams-first order.

## Checked

- `tools/keitora-fake-agents/src/main.rs` imports `paste::BRACKET_START` and `BRACKET_END` only
  inside a test, so `keitora-term` as a dev-dependency there is right.

## Preserved

Goal, the three Done-when lines, one crate, workspace membership, `term-vX.Y.Z` tags, the palette
and scrollback defaults, no re-export shim, the Out list, and the risks.
