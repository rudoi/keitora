# 0084 — GPUI rail: implementation entry point

Read these first: `../0084-gpui-rail.md`. **The "Revisions after the refine pass" section (V1–V13) is
binding and overrides the earlier R-decisions where they conflict.** Also read `../gpui-poc-roadmap.md`,
`/GLOSSARY.md`, `/AGENTS.md`, `../0082-gpui-spike/reference.md` (GPUI API notes) and
`spikes/gpui-term/FRICTION.md` (GPUI gotchas already learned).

The React source of truth is `src/components/Rail.tsx`, `src/components/rail/*`, `src/lib/*` (the
modules in V13 and their `*.test.ts`) and `src/App.css` (the rail tokens).

Branch: `llm/andrew/keitora/0084-gpui-rail`, from the local trunk `gpui-poc`. **Local only: never push
and never open a PR.**

## Stages (in order; each is tested before the next)
1. **`model`:** `gpui/model` (`keitora-ui-model`):
   - TS-shaped view-input types (V6)
   - every V13 port, with its TS test cases as `#[cfg(test)]`
   - oklch→sRGB, unit-tested against reference values
   - the pure cached-height function for a group (V1)
   - an injectable `Clock`

   No GPUI dependency.
2. **`backend`:** `gpui/backend` (`keitora-ui-backend`):
   - a `Backend` trait whose methods return futures, plus an `Event` enum (V4, V5)
   - `MockBackend` with JSON scenario fixtures (placeholder names only), executor-timer ticks, the
     2.5 s activity poll, and knobs for failure, delay and cold switch
   - action recording
   - a test that deserialises every fixture

   No GPUI UI dependency; the executor abstraction may be a small trait.
3. **`shell`:** `gpui/app` (`keitora-gpui`):
   - window, theme tokens (V9 and R9), `RailStore`, the root `Rail` view plus one cached entity per
     group (V1)
   - a static render of groups, lanes, chips and the dock from a scenario
   - the `screenshot` feature (V9), producing dark/light screenshots of the scenarios
4. **`interactions`:** collapse and persistence (`state.json`, expanded groups only), selection, hover
   actions, both menus with mock round-trips (V11), number hints, and headless UI tests (V8).
5. **`drag`:** pointer drag reorder with the single `on_drag_move` (V2), the drop line, optimistic order
   with rollback and `latestWins` (V3/V4), auto-scroll, and headless or store-level drag tests (V8
   fallback rule).
6. **`live-perf`:**
   - live updates through the changed-group set and the pulse budget
   - the large scenario
   - perf numbers: render and layout time, frame time during a drag, memory
   - a parity checklist (`plans/0084-gpui-rail/parity.md` content, delivered in the agent's final
     report, because subagents may not write report `.md` files; the orchestrator writes it)

## Rules
- Build with `-j 4`, only after a `tasklist` check that no `cl.exe`, `link.exe` or UnrealBuildTool is
  running and at least 10 GB of RAM is free.
- Root `cargo test --workspace -j 4` must stay green. Run it at the end of each stage.
- Every new piece of logic is unit-tested.
- Placeholder names only: projects `my-game`, `shared-tools`, `proj`, `other-proj`; worktrees `main`,
  `alpha`, `bravo`, `charlie`; paths `D:/repos/proj`, `C:/Users/x/...`.
- No `#NNNN` or "Stage N" in code or commit messages. Commits are Conventional Commits, `feat(gpui): …`,
  ending with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Before committing, grep for the Windows username (`$env:USERNAME`); the result must be empty.
- The app never touches herdr, `.keitora` or the real Keitora config. The only app state file is
  `%LOCALAPPDATA%\keitora-gpui-poc\state.json`.
- Add GPUI friction to `gpui/FRICTION.md` (a new file, continuing the spike's log).
