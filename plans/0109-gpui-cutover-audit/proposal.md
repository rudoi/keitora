# 0109 — GPUI cutover readiness audit

Task #109, the last row of `plans/gpui-poc-completion.md`. It is a read-only audit of `gpui-poc` at
`57990fa5`, and it ends in a go/no-go.
- Branch: `llm/andrew/keitora/0109-gpui-cutover-audit`, from `57990fa5`.
- Output: `plans/0109-gpui-cutover-audit/audit.md`.
- No code changes. Blocking gaps become keitora tasks, and they are reported, not fixed.

## What "go" means here

P1 defines finished as a GPUI app **ready for cutover on Windows**. That means:
- parity with the React app on every surface;
- CI and release parity;
- perf budgets met (P8);
- this audit giving a go/no-go.

Actually cutting over is the user's decision and stays outside this task. So the verdict answers one
question: **is anything left that the loop itself must still build before the user can decide?**
- What only the human can do (live smokes, signing secrets, the first tag run, a Mac at hand) is owed. It
  is listed, but it does not make the verdict no-go on its own.
- The verdict is **go with conditions** when the remaining gaps are all owed checks or deferrable
  polish.
- It is **no-go** when a core daily flow is missing or broken, a safety rule can be broken, or a P-decision
  isn't honoured. Each of these is filed as a blocking task.

## Method

1. **Decisions.** Check R1–R4, P1–P14, the user decisions recorded in the loop, and ADRs 0001–0003.
   Each gets honoured, partly or not, with the code or commit that shows it.
2. **Task rows.** For every gpui task (#82–#166): where it landed (commits on `gpui-poc`), departures from
   its row, owed items, and follow-ups. Also note where the task DB disagrees with git (landed work still
   marked open).
3. **Parity checklist** against the Tauri app, checked in the GPUI code, not only in the parity docs:
   - views, dialogs, overlays and banners;
   - the keymap (`src/lib/keybindings.ts`);
   - flows and settings;
   - packaging, the updater and the release;
   - a11y, and macOS and Linux.
4. **Open and backlog gpui tasks,** each classified as blocking or not, with the reason.
5. **Owed manual checks:** one consolidated, de-duplicated list from every "owed" section across
   `plans/*`.
6. **Validation** at the audited head: fmt, the three clippy runs, `cargo test --workspace`, the bins run
   with the perf and screenshot features, and `yarn test`.
   - Perf is deferred to the orchestrator's quiet pass. Other lanes are running, so numbers taken now
     would be noise.
   - Existing recorded numbers are cited instead.

The reading legwork is split across read-only background agents (P13): two for the task rows, two for
parity (UI surfaces; shipping, perf and decisions), and one for the owed list. Their notes are evidence,
not conclusions. Every blocking call in the audit is re-checked against the code by hand.

## Pending at audit time

These are still running, and the orchestrator folds them in when they land:
- **#152** (live home on the sandbox-profile block, and the sandbox fake agent);
- **#166** (the src-tauri supervisor test race).

The audit records each one's current state and whether it blocks.

**Addendum (2026-11-30): the human wants to install the Preview locally, on their real projects.** Two
high-priority tasks were opened for that, and they are pending **blocking** items for the goal "the human
can install and run it":
- **#167:** an opt-in real-projects mode for the installed app: the real backend, the live home, and
  managed terminals on its own bundled `keitora-herdr` server, with the registry read-only.
- **#168:** the local Windows installer with the sidecar, plus a short install, enable and uninstall
  guide. It was first blocked on #167, but that dependency was dropped, and it now runs in parallel.

The verdict therefore has two parts:
- **cutover readiness** (P1);
- **local install readiness** (#167 and #168).

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against the audit and the code. The
fact-check verified about 75 citations and found 8 slips: line numbers, contract-suite scope, a stale
typing figure and task states. All are corrected. The adversarial review spot-checked 14 ✔ citations,
and all of them hold.

The review's findings, folded in:
- **V1. Local install is narrower, and it has conditions.** Deps and settings writes are sandbox-only,
  so the "could use deps settings" claim is dropped. #167 must meet five conditions:
  1. no duplicate OS attention from the shared hook rows;
  2. one app per worktree;
  3. #176 lands first;
  4. live panes carry `KEITORA_PANE` and `KEITORA_BIN`;
  5. the guide warns that an update stops the managed server.

  The Tauri app writes hooks for every worktree of the active project (at startup, on activation and on
  worktree changes) and at each launch. The "relies on" line now says so, and #175 covers all of those.
- **V2. The blocking list is split** into "unbuilt" and "built, waiting for sign-off". R1 parks only the
  live writes (#179); everything else is unbuilt loop work inside a row's scope. That answers the
  strongest GO-with-conditions case.
- **V3. Resume and recovery (#177) and health (#178) become blockers.**
  - Restart and Fresh both start fresh, recovery always reads healthy, and resume-now is a no-op. That
    is #103's row.
  - Health is always empty, which falls under the #102 and #115 rows.
  - The Recovery banner is marked PART.
- **V4. First frame stays non-blocking only by the human's explicit waiver.** P8's floor clause covers
  only the keystroke hop. The attribution is corrected: the 18 ms figure came from a different run.
- **V5. Smaller fixes:**
  - the S5 evidence now reads "Tauri config, sidecar and release unchanged", not "Tauri side untouched";
  - the macOS cutover manifest keeps pointing at Tauri;
  - #174 needs one drive-request server per home;
  - the perf overlay on the live home is partial.
- **Validation:** filled in §6. Everything is green at `57990fa5`.

The blocking items were filed as #170–#179 (the audit's T1–T10). #176 first blocked #167; the orchestrator later cleared that gate and lands #176 first. Also, #170, #172, #174, #177, #178 and #179 are blocked on #167.

## Quality pass

- **`/code-review high`:** two important findings and eight nits. All ten are taken; none changes the
  verdict.
  - **The hooks scope:** the Tauri app also writes hooks at startup and on activation. This is
    corrected in the audit, in V1, and in #175's description.
  - **#166 is a production fix to the src-tauri supervisor,** not test-only. It landed after the audited
    head, so the land-prep validation reruns on the rebased tree.
  - **The nits:**
    - follow-up cross-references;
    - Terminate as today's live-home risk (Restart of a live lane is refused);
    - the source of the typing figure;
    - the first-frame arithmetic, about 21–38 ms;
    - #165 still open in the DB;
    - the badge gate;
    - the existing `diff` memory suite;
    - #82 and #83 covered.
- **`/simplify`:** skipped. The diff is two plan documents with no code, so there is nothing to reuse,
  simplify or speed up.
