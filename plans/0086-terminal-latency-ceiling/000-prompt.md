# 0086 — terminal latency ceiling: implementation entry point

Read these first, in this order:
1. `../0086-terminal-latency-ceiling.md` (the proposal: goal, decisions, assumptions, safety, risks).
2. The workstream documents in this folder: `01-prototype.md` (S0), `02-fork-stream-mode.md` (S1),
   `03-stream-client.md` (S2), `04-pane-switch.md` (S3 and S4), `05-distribution.md` (S5, design only),
   `06-research.md` (R1). They are **binding**; the stage files below say *which sections to implement*
   and in what order, and do not repeat them. `loss-report.md` lists what was checked against the
   pre-fracture proposal.
3. `/AGENTS.md`, `/GLOSSARY.md` (use the terms Byte stream, Snapshot, Stream offset, Controller,
   Takeover, Live tail), `/docs/adr/0001-keitora-renders-pane-output-over-its-own-herdr-build.md`,
   `../gpui-poc-roadmap.md` (item 4b), `../0083-herdr-roundtrip.md` (Safety: isolated server protocol,
   **binding**), `../0085-gpui-focus/000-prompt.md` (the rules carry over).

## Branches

- **Keitora:** `llm/andrew/keitora/0086-terminal-latency-ceiling`, from the local trunk `gpui-poc`.
  Local only: **never push and never open a PR.** It is merged locally into `gpui-poc` at finalization.
- **Fork** (a separate local repo, `D:/repos/keitora-herdr`, trunk branch `keitora`, **never pushed**):
  - `keitora-s0`: S0's throwaway tee, in its own worktree `D:/repos/keitora-herdr-s0`
    (`git -C D:/repos/keitora-herdr worktree add D:/repos/keitora-herdr-s0 -b keitora-s0 keitora`).
    **Never merged into `keitora`.** Kept (local) as the record of what S0 measured.
  - `keitora-stream`: S1's production commits, in the worktree `D:/repos/keitora-herdr-stream`
    (`git -C D:/repos/keitora-herdr worktree add D:/repos/keitora-herdr-stream -b keitora-stream keitora`),
    branched **from `keitora`, not from `keitora-s0`**. Fast-forwarded into `keitora` locally at the end of
    the last S1 stage. (The workstream docs say "S1 lands on `keitora`"; the worktree branch keeps the
    trunk clean until each stage's tests are green.)
  - R1's scratch branch `keitora-r1` (optional) is described in its stage file.
- Fork commits follow the same commit rules as Keitora commits, with a placeholder author and the same
  trailer.

## Stages, in order

Every stage is **sequential**: the next one starts only after this one's validation passes and its commit
is made. S0 is strictly sequential, and ends in a go/no-go gate.

| # | File | Workstream | Where | Notes |
|---|---|---|---|---|
| 001 | `001-s0-fork-tee.md` | S0 | fork `keitora-s0` | env-gated tee, input registration, trace, snapshot cost, grid log |
| 002 | `002-s0-stream-probe.md` | S0 | spike | `stream-probe` bin, `record` and `parity`, workload scripts |
| 003 | `003-s0-load-cadence.md` | S0 | spike | `bursty_load_cmd`, `human_schedule`, `fixed<ms>` cadence |
| 004 | `004-s0-latency-snapshot-modes.md` | S0 | spike | `latency` and `snapshot` modes, stage split, extra clients |
| 005 | `005-s0-measure-verdict.md` | S0 | spike, plans | the matrix, findings, engine verdict, **go/no-go gate** |
| 006 | `006-s1-wire-handshake.md` | S1 | fork `keitora-stream` | wire variants, `TerminalStream` mode, handshake |
| 007 | `007-s1-tee-snapshot.md` | S1 | fork | `StreamTee`, out-of-band events, Snapshot |
| 008 | `008-s1-lane-input.md` | S1 | fork | writer lane, overflow and resync, input bypass, ownership |
| 009 | `009-s1-housekeeping.md` | S1 | fork | self-update off, binary rename, product strings, license headers |
| 010 | `010-s2-stream-core.md` | S2 | `gpui/stream` | `ByteStream`, `Screen`, `MemPort`/`MemServer`, fault-mix property test |
| 011 | `011-s2-ports.md` | S2 | `gpui/stream`, `gpui/terminal` | `PipePort`, `ReplayPort`, ignored contract test |
| 012 | `012-s3-feed-switch.md` | S3 | `gpui/terminal`, `gpui/app` | **BLOCKED on 0085b** |
| 013 | `013-s3-scroll-cursor.md` | S3 | `gpui/terminal`, `gpui/app` | **BLOCKED on 0085b** |
| 014 | `014-s4-local-history.md` | S4 | `gpui/terminal`, `gpui/app` | **BLOCKED on 0085b**; after 013 |
| 015 | `015-r1-research.md` | R1 | fork `keitora-r1`, spike | **OPTIONAL**, skippable; last |

**S5 (`05-distribution.md`) has no stage.** It is design-only: its implementation is deferred until the
user signs off on real use. Do not start any item of its checklists.

## The S0 gate (stage 005)

S0 ends with a go/no-go. **Go** needs both gates: the latency gate (option C echo p50 <= 0.9 ms and
p95 <= 1.5 ms under the 6-load-pane human-cadence profile, pooled over 5 runs) and the Snapshot gate
(revised after the first S0 verdict: p95 <= 5 ms per lock-held build at every measured size, idle and
loaded: the Snapshot with the 500-row window at 80x24 and 200x60, and one 500-row history chunk at 200x60;
proposal, Decisions item 3) from `01-prototype.md`.
- **If either gate fails:** stages 006 to 014 **do not run**. Record the findings in `01-prototype.md`,
  commit them, and **report to the user** (fallback: option B, stock herdr with the perf patches). Do not
  work around the gate by changing it. Stage 015 (R1) may still be offered, since it matters most then.
- **If both pass:** record the engine verdict and continue with 006. Stages 006 to 011 do not depend on
  the engine verdict, except that a ghostty-vt verdict adds the later `GhosttyState` payload noted in
  `02-fork-stream-mode.md` D6, which is **not** built in 006 to 011: if the verdict is (b), finish 011,
  then stop and report instead of improvising the client side of 012 to 014.

## Blocked stages (012, 013, 014)

012 to 014 are **blocked until 0085b (`llm/andrew/keitora/0085b-gpui-selection-links-search`) is merged
into `gpui-poc`.** Another session messages when that happens; do not infer it. Until that message,
do not edit `gpui/app` or the pane files in `gpui/terminal` (`model.rs`, `source/`, `selection*.rs`,
`history_search.rs`, `live_tail.rs`, `control.rs`). When the message arrives: rebase this branch on
`gpui-poc`, re-find every symbol in `04-pane-switch.md` by name (line numbers will have drifted), and
only then start 012. If the unblock message has not arrived when 011 finishes, **stop and report** that
the unblocked stages are done.

## Test rigor

- New Rust logic ships with `#[cfg(test)]` coverage **in the same commit** (`AGENTS.md`). Each test names
  the invariant it protects.
- Fork changes extend herdr's own test modules as listed in `02-fork-stream-mode.md` (Tests). Run the
  fork's **unit tests only** (`cargo test --locked -j 4 -p herdr --bin herdr <filter>`; the fork has no lib target); do **not** run the integration
  tests under the fork's `tests/` (they launch the built binary); compile them with `--no-run` when a
  stage touches them.
- Spike: `cargo test -p gpui-term-core -j 4` from `spikes/gpui-term` (its own workspace).
- GPUI: root `cargo test -j 4 -p <crate>` for **only the crates a stage touches** (`keitora-stream`,
  `keitora-terminal`, `keitora-gpui`), named in each stage. The full `cargo test --workspace -j 4` runs
  once, at finalization, if the machine is quiet; if it is too heavy, say so in the final report.
- Property tests use the seeded RNG decided in `03-stream-client.md` (no new dependency); print the seed
  on failure.
- Warnings are denied workspace-wide; clippy-clean (`cargo clippy -j 4 -p <crate>`) for touched crates.

## Build rules

- Cargo: always `-j 4`. `zig build` ignores `-j`.
- Before **any** build or test compile, check the machine is quiet:
  ```powershell
  tasklist /FI "IMAGENAME eq cl.exe"; tasklist /FI "IMAGENAME eq link.exe"
  tasklist /FI "IMAGENAME eq UnrealBuildTool.exe"
  (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB   # GB free; need >= 10
  ```
  If any of the three processes is running or less than 10 GB is free, wait; do not build.
- The fork builds with the Zig 0.16.0 that is already unpacked at
  `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\zig\zig-x86_64-windows-0.16.0` (the `ZigExe` in
  `perf/herdr-patches/build.ps1`). Set it for the build only, and remove every `HERDR_*` and
  `KEITORA_PERF_*` variable from the build environment (as `build.ps1` does):
  `$env:ZIG = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\zig\zig-x86_64-windows-0.16.0\zig.exe"`.
  Use a separate `--target-dir` per fork branch (`...\herdr-build\target-s0`, `...\target-stream`).
- A built fork needs the bundled `conpty\` folder **next to the exe**: copy it from
  `%LOCALAPPDATA%\keitora-gpui-poc\herdr-patched\conpty` (hash-checked by `build.ps1`; see
  `perf/herdr-patches/README.md`). Never build into, or copy over, the installed herdr.

## Safety (binding; repeated from `../0083-herdr-roundtrip.md`, Safety)

- **Never run `herdr` or `keitora-herdr` directly**, not even `--version` or `--help`. The only way a
  fork binary ever runs is as the server that `probe isolated-run` (or `isolated-dry`) starts.
- Every server run goes through `probe isolated-run|isolated-dry --herdr-bin <exe> --herdr-home <dir>
  --server-env K=V ...`, with `<dir>` = `<temp>\keitora-gpui-perf\kgp-<run>`. Flags reach the server only
  as `--server-env`, and only `HERDR_RENDER_PROF`, `HERDR_LOG`, `HERDR_WINDOWS_CONPTY` and names starting
  `KEITORA_PERF_` pass the guard. **Do not loosen that guard.** Every S0 switch therefore starts with
  `KEITORA_PERF_`.
- Never start, stop or restart the live herdr server; never touch a pane this process did not create.
  Never write under `%USERPROFILE%\.keitora` or `%USERPROFILE%\.herdr`.
- Kill only by PID, by Job. Never by image name. Never `herdr server stop`.
- Before and after every run the live identity and the shared-state snapshot must be unchanged; a
  non-empty `live_identity_changes`, `live_leaks` or `shared_state_changes` aborts the report.
- Committed results go through `Scrubber` (`core/src/text.rs`; `scrubbed_pretty`) into
  `spikes/gpui-term/results/perf/`. Raw streams and grid logs stay in the gitignored `results/raw/`.
- Nothing is pushed anywhere (Keitora or fork). If an isolation check cannot be met, abandon isolated
  runs and report; do not weaken the check.
- **Harness decision.** The isolated-server guards exist twice: the spike's `core::isolated` and the
  maintained port `gpui/terminal/src/isolated/`. The two `rules.rs` files are byte-identical (the
  `--server-env` allowlist is the same), and `guards.rs` differs only by type renames, an app-only
  `exit_signal`, and the owned-pane allowlist; the later path-resolution fix lives in the port's
  `session.rs`, which is app-session code the harness does not use. So **S0's `stream-probe` and every
  latency run use the spike harness** (it carries `workload`, `inject`, `trace` and the `probe
  isolated-run` command, none of which exist in the port). Before 002, re-run
  `git diff --no-index spikes/gpui-term/core/src/isolated/rules.rs gpui/terminal/src/isolated/rules.rs`
  and confirm it is empty; if it is not, stop and port the difference into the spike first. The **contract
  test in 011** runs on the maintained port, as `03-stream-client.md` says.

## Commit rules

- Conventional Commits, `type(scope): description`. Keitora scopes: `spike`, `gpui`, `plan`; fork scopes:
  `stream`, `perf`, `build`.
- **No plan or task identifiers** in code or commit messages: no `#NNNN`, no "Stage N", no `S0`/`S1`
  labels, no `plans/` paths in comments. Say what and why on its own terms. (Plan documents under
  `plans/` are exempt.) Before committing: `git grep -nE '#[0-9]{3,4}' -- <changed files>` and
  `git log -1 --format=%B | grep -E '#[0-9]'` are both empty; also grep the diff for the Windows username
  (`$env:USERNAME`) and for real project, company, repo and machine names (placeholders only:
  `proj`, `my-game`, `alpha`, `C:/Users/x/...`, `D:/scratch`).
- Every commit ends with a blank line and `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Work in the Keitora worktree for spike, GPUI and plan changes; in the named fork worktree for fork
  changes. Never commit fork code to the Keitora repo or the reverse.

## Finalization

After the last stage that ran: root `cargo test --workspace -j 4` if the machine is quiet; fast-forward
`keitora-stream` into `keitora` in the fork (local); merge this branch into `gpui-poc` locally. Report:
S0 numbers and the engine verdict, what S1 to S4 changed, what is deferred (S5, and R1 if skipped), and
what live smokes remain owed (real-app typing latency, resize/reflow parity, the S5 sign-off).
