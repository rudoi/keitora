# 0083 — herdr round trip: implementation entry point

Read these first: `../0083-herdr-roundtrip.md` (decisions P1–P10 and the Safety protocol are
**binding**), `../gpui-poc-roadmap.md`, `../0082-gpui-spike/reference.md`,
`../0082-gpui-spike/findings.md` and `/GLOSSARY.md`. The herdr v0.9.5 source and notes are in the session
scratchpad (`herdr-src/`, `herdr-src-notes.md`); the orchestrator passes the exact path.

Branch `llm/andrew/keitora/0083-herdr-roundtrip`, from the local trunk `gpui-poc`. **Never push and never
open a PR.**

## Stages (in order; each one tested before the next)

1. **`001-harness`:** CLI allowlist, `HerdrTarget` (`--herdr-bin`/`--herdr-home`), the high-resolution
   injector with tick phase, and per-key `stdin_to_echo_frame`/`stdin_to_cursor_frame` with wrap
   tagging, all unit-tested. Then one live run L (new injector) and one L-old (GPUI timer), 500 keys × 3
   each, on Scratch panes only.
2. **`002-conpty-echo`:** a new `conpty` crate (`conpty-echo` binary) that shares the injector. Run
   A-sys, then A-bundled (using a read-only copy of herdr's bundled `conpty\` placed in scratch), 500
   keys × 5. Log a sample of the raw echo bytes.
3. **`003-isolated-and-build`:**
   - `core::isolated`, following the Safety protocol exactly. Every check is unit-tested with fakes:
     allowlist, home guards, pipe-name derivation, marker parsing, identity comparison, snapshot diff.
   - Fetch Zig 0.16.0 (official, checksum verified) into the scratchpad.
   - Write the herdr patch set (`perf_flags`, H1, H2, H3, `KEITORA_PERF_TRACE`) in the scratch clone.
   - Build `--release` once machine load allows. Copy the bundled `conpty\` folder next to the binary.
   - Save the patches to `perf/herdr-patches/`.
   - **No isolated server is started in this stage.**
4. **`004-isolated-runs`:**
   - One dry run of the isolated protocol: start, verify, typing 50 keys, teardown, and confirm the live
     server is untouched.
   - Then the full matrix: B, B′, B-loaded, C1, C2 and C3, with L/B alternated, plus QPC traces and
     `HERDR_RENDER_PROF`.
   - Then the H3 ablations, if C3 wins.
   - Abort everything on any isolation failure.
5. **`005-report`:** `plans/0083-herdr-roundtrip/perf-report.md`, covering:
   - the latency breakdown and the patch matrix
   - tick-phase plots as tables
   - CPU use while typing
   - recommendations for upstream herdr and for Keitora
   - scrubbed results under `spikes/gpui-term/results/perf/`

## Rules
- Every rule in `../0082-gpui-spike/000-prompt.md` still applies: only Scratch panes on the live server,
  never start or stop the live server, never write under `.keitora`, kill only by PID, `-j 4`, load
  checks before builds, placeholder names, no `#NNNN` or "Stage N" text, and Conventional Commits with
  the `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` trailer.
- Before any build, check the machine is quiet: no `cl.exe`, `link.exe` or UnrealBuildTool running, and
  at least 10 GB of RAM free. The herdr build in particular (`zig build` uses every core) waits until
  that holds.
- Add new friction to `spikes/gpui-term/FRICTION.md`.
