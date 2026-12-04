# Notes: building the private results artifact

Build the artifact from `results.md` once Finalization has filled it.

## Shape

- Same six sections, same order: Environment, A/B verdicts, New baselines, Loaded results,
  Ranked map, Owed. Keep "Early smoke signals (not baselines)" under Environment, labelled as it is
  in `results.md`.
- Tables stay tables.
- Add one bar chart of the ranked map's measured costs, in rank order. Items still marked
  "estimate" are left out of the chart and listed beneath it.
- Read the artifacts guide before the first publish, then publish through the artifacts tool and
  leave the artifact private. Put its link in the final report.

## Never

- Never upload raw run outputs (`target/keitora-perf/`, `target/perf-ab/`, loadgen logs). Only
  the figures that already sit in `results.md` go in.
- Never change sharing or publish publicly.

## Scrub checklist (run over `results.md`, `follow-ups.md` and this file before publishing)

1. Read the local denylist at `$(git rev-parse --git-common-dir)/info/sensitive-terms` and grep the
   three files for every line in it. Never copy its terms into any committed file.
2. Grep for the repo root path, the user's name, the machine name and the home directory.
3. Grep for real project, game, company, repo and worktree folder names; only placeholders
   (`proj-01` to `proj-11`, `my-game`, `alpha`, `bravo`) may appear.
4. Grep for `\Users\`, `/Users/`, drive-letter paths other than `D:/scratch`, and email addresses.
5. Grep `results.md` for `-dirty` in any recorded sha (a dirty tree is not a baseline).
6. Re-read the tables by eye: the harness scrubs its own output, but hand-copied values and notes
   are not scrubbed.
