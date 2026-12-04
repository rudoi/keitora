# 006 — results, drift verdict, locking in

**Goal.** Before/after against every P8 budget, proven in one session; the rail drift verdict; the
improvements locked into `baselines.json` with reasons. Proposal D12, V11.

## Implementation

1. **Interleaved A/B:** build the before binary (trunk `f8440ba` plus stage 001's harness
   definitions, i.e. this branch's 001 commit) and the after binary (HEAD) into separate output
   folders (`git worktree add` a throwaway checkout of the 001 commit under the scratchpad and build
   it there with its own target dir, or `--out` copies of each `target/release` build), then run
   `gpui-perf.exe` against each alternately (A, B, A, B; `--runs 3` each, `--no-confirm`,
   `--baselines` pointing at a scratch copy so nothing is written) for the startup, live, idle,
   board, drag and all-surfaces suites. Remove the throwaway worktree afterwards.
2. **`perf.md`:** a table per P8 budget (idle CPU, first frame per view, memory with every surface,
   the 10% gate), before → after medians, the floor and its reason for any budget not met; the
   group renders and presents per second; tick apply/draw; the phases; the vendored test result; the
   coordination notes (frame scheduling under every pane; the spinner; `present.rs`'s doc for #86);
   what was owed (the frame-pacer patch in `gpui-pre`, V3).
3. **Rail drift verdict** (D12): from the archaeology in the proposal plus the A/B: what part of
   +22% drag draw / +64% tick apply was measurement drift, what was code, and what this task
   changed.
4. **`gpui/FRICTION.md`:** a short entry on scene animation (what works, the 240 Hz pacer caveat)
   and the vendored platform patch.
5. **Lock in:** `pwsh scripts/gpui-perf.ps1 --update-baselines --runs 10 --only '<suites the
   harness reports improved>'`, then the full `pwsh scripts/gpui-perf.ps1 --runs 3` must PASS. If a
   suite fails the gate for session noise only (the unchanged metric moves, as the before-run's tick
   costs did), re-run it; don't re-baseline an unchanged metric to make it pass.

## Commits

1. `docs(gpui): render budget results and the rail drift verdict`
2. `chore(gpui-perf): lock in the render budget's improvements` (baselines only; the message lists
   what moved and why)
