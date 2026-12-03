# 0083 — herdr round trip: where the ~33 ms goes, and cutting it

## Goal

In the GPUI spike, Windows takes **33.1 ms at p50 and 44.6 ms at p95** (`stdin_to_first_frame`) from
writing a keystroke to the first Frame back. That is ~81% of the keystroke-to-paint time. This work
explains that time hop by hop, with measurements rather than estimates, and cuts it as far as it safely
can. Results feed the gpui-poc exit report (`plans/gpui-poc-roadmap.md`).

## Hypotheses (from reading the herdr v0.9.5 source, commit 2ecf19a9; to be checked by measurement)

- **H1. Input uses up the render slot.** A `terminal session control` input is treated as a full-render
  change (`headless.rs:2084-2105`, returned at 2104 → `2665-2671`). The resulting render produces an
  identical frame, which is skipped (`headless/render.rs:865`), but it still restarts the 16 ms
  `MIN_RENDER_INTERVAL` gate (`app/mod.rs:39`, `runtime.rs:74-94`, `149-152`). The echo then waits
  for that gate.
- **H2. Control clients never get the fast path.** Only shell clients call `note_interactive_input`
  (`headless.rs:2451`). That call grants an allowance of 16 renders per 16 ms (`headless.rs:170-171`,
  `headless/render.rs:4-34`), covering PTY output that arrives within **32 ms** of input. It would
  also work for control clients, because attached-terminal panes are already marked immediate
  (`headless/render.rs:326-333`).
- **H3. Windows timer rounding.** herdr never calls `timeBeginPeriod`, so tokio sleeps probably round up
  to the 15.6 ms tick. A "16 ms" gate then really lasts 16–31.6 ms.
- **H4. The cursor hold only affects the cursor.** On Windows the cursor is held 20 ms for a small step
  and 100 ms for a jump (`cursor.rs:5-6`, `257-259`). That delays only a later cursor-only frame; the
  glyph render is requested immediately (`pane.rs:2802-2815`).
- **H5. Our own measurement is tick-bound.** The spike schedules keys on GPUI timers at 50 ms intervals
  (`app/src/driver.rs`, `core/src/drive.rs`). If those timers also land on the 15.6 ms tick, every key
  arrives at the same point in the tick, which can lock the gate wait near two ticks (~31 ms). Part of
  the measured 33 ms may therefore be an artefact of the harness.
- **H6. Small hops.** The ConPTY echo (E) and the CLI and pipe hops (~1 ms) should each be a few ms at
  most.

## Decisions

| # | Decision |
|---|---|
| P1 | **Measure before patching.** Every configuration runs the same typing workload. Configuration B is stock herdr on an isolated server, and it has to reproduce the live numbers (L) before any patch result (C) counts. L and B are re-measured **in the same session, alternating L/B/L/B**. |
| P2 | **High-resolution injector.** Before anything else is measured, keys are injected from a dedicated thread using a high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`), with a random 0–16 ms offset on a 50 ms base. Each key records its phase within the 15.6 ms tick. The old GPUI-timer cadence is measured once more for comparison, to test H5. |
| P3 | **`conpty-echo` (configuration A).** A spike tool runs `cmd.exe` in its own pseudoconsole and uses the same injector, measuring ConPTY echo time with no herdr in the path. It runs in two modes: `--conpty system`, and `--conpty bundled`, which loads herdr's bundled `conpty.dll` copied into scratch. It answers ConPTY's startup DSR cursor query, logs the raw echo bytes, and strips `HERDR_*` from the child's environment. |
| P4 | **herdr patched outside the repo.** v0.9.5 is cloned into the session scratchpad and built `--release` only. Each patch is toggled by an env var read once at startup into a `OnceLock<PerfFlags>` (`src/perf_flags.rs`): `KEITORA_PERF_INPUT_RENDER` (H1 fix: return `scroll_changed`, not `true`), `KEITORA_PERF_INTERACTIVE` (H2: call `note_interactive_input` for the panes attached to the terminal), `KEITORA_PERF_TIMER` (H3: `timeBeginPeriod(1)` plus opting out of power-throttling timer resolution; needs the `Win32_Media` windows-sys feature). Patches are saved as `perf/herdr-patches/*.patch` with herdr's Apache-2.0 notice. **A patched binary is never installed, never put on PATH, and never pointed at the live server.** |
| P5 | **Build requirements.** Zig 0.16.0, the official release with its checksum verified, is unpacked into the scratchpad and passed through `ZIG`; nothing is installed system-wide. Copy herdr's bundled `conpty\` folder (read-only copy from the installed 0.9.5) next to each scratch binary. Without it a build silently falls back to the system ConPTY. Run the build only on a quiet machine. Note that `zig build` ignores `-j`. |
| P6 | **Patch matrix,** each 500 keys × 5 on the isolated server: **B** (stock release binary) and **B′** (the scratch build with every flag off, ruling out build differences); **C1** = H1 fix; **C2** = H2 only; **C3** = H1+H2+H3. Single-patch ablations of H3 run only if C3 beats C1/C2. **The cursor-text fast path is cut** (flicker risk can't be judged here) and is listed as a follow-up. |
| P7 | **Server-side timestamps.** The patched build optionally logs raw QPC timestamps (`KEITORA_PERF_TRACE`) at input received, PTY write, PTY read, render, and frame sent. QPC is comparable across processes, which lets the report split server time into input handling, ConPTY echo, and gate wait. `HERDR_RENDER_PROF=1` counts identical-frame renders per keystroke, which tests H1. |
| P8 | **Load equivalence.** Besides the single-pane B, there's a **B-loaded** configuration: 3 extra isolated panes produce synthetic output at agent-like rates, because the live server's render gate is shared with other panes. |
| P9 | **What each key reports:** `stdin_to_first_frame` (any Frame), `stdin_to_echo_frame` (the Frame showing the glyph, from `echo_frame`) and `stdin_to_cursor_frame`. Keys at line wraps are reported separately, because they trigger the 100 ms jump hold. |
| P10 | **Out of scope:** shipping a patched herdr, changing Keitora's dependency installer, the direct-protocol client, and the cursor-text fast path. The report recommends what to do upstream and in Keitora; the user decides. |

## Safety: isolated server protocol

1. **CLI allowlist.** Every herdr command the spike runs against the live server goes through one choke
   point, `HerdrEnv::command` (`core/src/herdr.rs`). It allows only `status`, `workspace`, `pane`,
   `terminal` and `--help`. It rejects an empty argv, `server`, `session`, `update`, `client`,
   `--session`, `--remote` and `remote-*`, and the allowlist is unit-tested. Starting a server is
   possible only through a separate typed path in `core::isolated`, which refuses the live socket path
   and the live binary.
2. **`HerdrTarget`.** Isolated mode requires both `--herdr-bin` and `--herdr-home`. It refuses a home
   under `%USERPROFILE%\.keitora` or `%USERPROFILE%\.herdr`, and it never falls back to Keitora's home.
3. **Record the live identity.** Read the live markers (`<KH>\herdr\config\herdr\herdr.sock` and
   `herdr-client.sock`; `<pid>:<unix_nanos>`) with a plain read. Then confirm that PID is alive, that its
   image is `herdr.exe`, and record its process start time. `status server --json` with the live env
   must report running, using the **installed stock** binary.
4. **Snapshot shared state.** Record file names and modified times under `%USERPROFILE%\.keitora` and
   `%USERPROFILE%\.herdr`, read-only. Any change between before and after aborts the run.
5. **Isolated home** is `%TEMP%\keitora-gpui-perf\<run>\`. The env for every isolated call:
   - strip **all** `HERDR_*` variables
   - set `XDG_CONFIG_HOME=<home>\config`, `XDG_STATE_HOME=<home>\state`,
     `HERDR_CONFIG_PATH=<home>\config\herdr\config.toml` and
     `HERDR_SOCKET_PATH=<home>\config\herdr\herdr.sock`
   - add back only `HERDR_RENDER_PROF`, `HERDR_LOG` and `HERDR_WINDOWS_CONPTY`, and only on the server
   - set `[update] version_check = false` and `manifest_check = false` in the isolated `config.toml`
6. **Pre-checks before starting.**
   - Both isolated pipe names (`\\.\pipe\<path>`, built from exactly the same string the server uses) are
     probed with `WaitNamedPipeW(name, 1)`. They must return `ERROR_FILE_NOT_FOUND`. Never probe by
     opening them.
   - The isolated names must differ from the live ones.
   - `status server --json` under the isolated env must report **no running server**.
7. **Start.** Run `herdr server` (foreground, no re-spawn) in its **own** Job object with
   `KILL_ON_JOB_CLOSE`, assigned straight after spawn. A failed assignment aborts the run. Before each
   isolated call, check the child is alive with `try_wait`.
8. **Verify after start.**
   - The isolated marker PID equals the child's PID.
   - `capabilities.detached_server_daemon` is false.
   - The live marker PID and its start time are unchanged, and the live server still reports running.

   Any mismatch ends the Job and aborts. If Keitora's own watchdog restarts the live server during a
   run, the run aborts too, which is the safe outcome.
9. **Teardown.**
   - Use `TerminateJobObject` on the isolated Job, **never** `herdr server stop`.
   - Confirm the Job's process list is empty.
   - List processes whose image path is the scratch herdr binary; any match is ours, so kill it by PID.
   - Re-check the live identity and the shared-state snapshot.
   - The isolated server's panes go away with the Job, so the Scratch ledger and sweep are not used
     there.
10. **If an isolation check can't be met**, all isolated runs are abandoned. The report then uses A, L
    and the source analysis.

## Scope

**In:**
- the high-resolution injector and tick-phase recording
- `conpty-echo`
- the `core::isolated` module, the CLI allowlist and `HerdrTarget`
- `--herdr-bin` and `--herdr-home` options for the app, probe and workloads
- echo-frame and cursor-frame timing
- the herdr patch set, built outside the repo
- the measurement matrix
- `plans/0083-herdr-roundtrip/perf-report.md`

**Out:** any change to `src/` or `src-tauri/`, and installing or distributing a patched herdr.

## Measurements and report

| Config | What |
|---|---|
| A-sys / A-bundled | `conpty-echo`, 500 keys × 5, each ConPTY |
| L | live server; spike typing with the new injector; alternated with B |
| L-old | live server with the old GPUI-timer cadence, once (H5) |
| B / B′ / B-loaded | isolated stock release / scratch build with every flag off / with 3 noisy panes |
| C1 / C2 / C3 | isolated patched (P6) |

The report breaks p50 and p95 into: client to server, server input handling, ConPTY echo (E), render
gate wait, timer rounding, cursor hold, and server to client. QPC traces and ablations back each part,
and inferences are marked. It also reports latency against the injection's tick phase, CPU use while
typing for each configuration, and renders per keystroke. Every committed artefact is scrubbed (no
expanded `%TEMP%`, username or host).

## Risks

- **Isolation surprises.** Covered by the identity checks before and after and the abort-on-mismatch
  rule.
- **Build load.** `zig build` uses every core, so build only when the machine is quiet.
- **Patch side effects.** The interactive allowance could raise CPU use while typing; it's measured.
- **Measurement artefacts.** The injector, the echo/cursor-frame detection and the tick-phase binning are
  new logic, so they get unit tests with fake clocks and fake frames.
- **Licensing.** The patches carry herdr's Apache-2.0 notice. This is general information, not legal
  advice; confirm with outside counsel before publishing them anywhere beyond this local branch.

## Complexity

**Medium.** Fracture is skipped; Singletonize and Loss check are light.
