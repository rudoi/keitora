# 011 — quality pass and land prep

**Sequential.** Last stage, after 010. Rules: `000-prompt.md`. The checks mirror the task brief's
validation list.

## Goal

Prove the branch is ready to merge into `gpui-poc`: formatted, lint-clean, fully tested, flat on the perf
harness, with every screenshot inspected.

## Prerequisites

- 010 committed. Machine quiet and at least 10 GB free (tasklist check from `000-prompt.md`).

## Implementation and validation

Run in this order, fixing as needed in focused commits (`fix(gpui): ...` or `refactor(gpui): ...`):
```powershell
cargo fmt --all -- --check
cargo clippy -j 4 --workspace --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
cargo test --workspace -j 4
yarn test
pwsh scripts/gpui-perf.ps1 --runs 3
```
1. Plain and `perf`/`screenshot` clippy are both clean with warnings denied.
2. `cargo test --workspace -j 4` and `yarn test` are green (React is unchanged, so `yarn test` guards only
   against accidental edits). If the workspace run is too heavy for the machine, say so in the report.
3. The perf run: the expected result is **flat** against the committed baselines (no banner or overlay
   shows in a gated suite). A regression means the empty banner stack, the idle lease task or the idle
   script driver costs something: find it before landing. Record the two info-only measurements in
   `parity.md`.
4. Re-open every dark and light capture from 010 once more after any code change that could move pixels.
5. Final greps: `git grep -nE '#[0-9]{3,4}' -- gpui` shows nothing new; no real names in fixtures, demos or
   commits; `git diff --stat gpui-poc... -- gpui/app/src/present.rs` is empty.

## Commit

Only if this pass changed anything (otherwise no commit):
```
fix(gpui): address the final quality pass on banners and overlays

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
Then finalize as in `000-prompt.md` (merge locally into `gpui-poc`; never push).
