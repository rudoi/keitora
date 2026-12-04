# 05 — Machine-under-load track

## Purpose

Measure typing tail latency (p95/p99/max, hitch counts) while the machine is busy, with a portable,
contained load generator, so that later scheduling mitigations can be judged.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (section "6. Load track"; Architecture; Risks; Grilling decisions).
- Index and global decisions: [00-index.md](00-index.md).
- Mock typing suites it extends: [02-scale-mock.md](02-scale-mock.md) (`focus-typing-scale`, `--load-panes` on the mock).
- Isolated typing suite and server binary: [03-scale-home.md](03-scale-home.md).
- Metrics: [04-counters-and-tracing.md](04-counters-and-tracing.md) (the `counters` and `process` report objects ride along in every report).
- Workspace membership and cross-check: [06-platform-and-scripts.md](06-platform-and-scripts.md).
- Implementation rules: `AGENTS.md` (no plan or task ids in code or commits; placeholder names only; new logic ships with `#[cfg(test)]` coverage; tests never copy system binaries such as `cmd.exe` or run CLI-named fakes).

## Verified facts (read 2026-12-03)

- `tools/keitora-fake-agents` (bin `keitora-fake-agents`, `src/main.rs`, `src/hooks.rs`): one binary copied into a Test home's `bin` under each CLI's name. `main()` takes the role from the executable **file stem** (`role(stem, args)`: `codex`, `claude`, `agy`, `npm`; anything else exits `EXIT_USAGE` = 2) and from the argument shape (`--version`, `codex app-server`, `codex exec resume`). A pane launch is `Role::Agent { name }`, run by `agent(name, args, dir, root)`: it requires a Test home (a folder above the exe holds `keitora-test-home.toml`, else exit 65), prints `keitora fake agent: <name> ready\r\n`, enables bracketed paste, prints the prompt `<name>>`, then handles **whole lines** through the `Prompts` iterator (a line ends at `\r`, `\n` or both; `echo <text>` answers `<text>`; `exit` ends it) and writes every byte it reads as hex to `<name>.input` beside itself (`HexLog`). The terminal is put in raw VT mode on Windows by `RawConsole::enter()`. It reads no `KEITORA_FAKE_*` variable except `KEITORA_FAKE_NPM_EXIT` today.
- `tools/keitora-perf`: `src/cli.rs` (`Cli` with clap, `Options`, `select()`, `parse_args`), `src/main.rs` (`run` -> `measure` -> `run_once`), `src/suites.rs`, `src/gate.rs`, `src/report.rs` (`Row`), `src/baselines.rs`. Suites run the harness as `keitora-harness <suite.args> --perf-out <report>` through `run_once` (stdout and stderr to a per-run log, killed by its own handle on timeout). `Suite { name: &'static str, args, metrics, checks, source }`; `Source::{Mock, IsolatedPatched}`; `Metric { path, unit, better, gated, budget }` where `gated: false` ("info") never fails and `budget` is shown, never enforced; `Check::{True, Eq, Absent, AtLeast, AtMost}`. `--live isolated-patched [--herdr-patched-bin P]` appends `focus-typing-isolated-patched` (`live_suite()` in `suites.rs`). `--update-baselines` writes the median of every judged row (`baselines.set` loop in `measure`), and `select()` refuses it with `--live` unless `--only` names live suites alone. `check_machine` compares the baselines file's machine fingerprint (logical CPUs, refresh interval).
- The typing suite is built by `typing(name, terminals, keys, runs, source)` in `suites.rs`: args `perf typing --terminals <t> --keys <n> --runs <r>`; metric paths `runs[repeat=0].hops.<hop>.<p50|p95>` (repeat 0 pools the unflagged repeats); checks include `repeats_flagged == 0` (a repeat is flagged when keys were dropped or it timed out), `repeats_pooled >= 1`, `env.present`. Hop names that exist: `t0_to_painted` (key to painted), `ui_read_to_presented`, `frame_read_to_painted`, `stdin_to_echo_frame` (isolated only), and others. The probe's `Stats` (`tools/keitora-probe/src/typing.rs`, about line 518) has `n, min, p50, p95, p99, max, median, spread` and **no hitch counts**.
- The isolated typing run types into a **shell** pane today: `ready_pane` (`crates/keitora-app/src/focus/probe.rs`) waits for a row that ends with `>` with the cursor right after it (`typing_start`), then the probe types keys and finds each echo by reading the row after that position. The harness's `--load-panes` (isolated only, `MAX_LOAD_PANES = 3`) runs bounded `cmd` print loops in other lanes.
- `crates/keitora-live/src/server/job.rs`: `create_kill_on_close()` creates a Windows Job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (via `windows-sys` `Win32_System_JobObjects`); the caller owns the handle and closing it kills what is in the Job. This is the pattern the loadgen reuses (the function itself is Windows-only and lives in `keitora-live`, which the loadgen must not depend on; the loadgen re-implements the same 25 lines).
- `scripts/perf.ps1` builds `-p keitora-harness -p keitora-perf --features keitora-harness/perf` and runs `target/release/keitora-perf.exe`. `tools/keitora-perf/README.md` lists the live preflight (quiet machine, at least 10 GB free RAM, no `cl.exe`/`link.exe`/`UnrealBuildTool`, no `keitora-harness` running).
- Free RAM: `sysinfo` 0.37 (`features = ["system"]`, `System::available_memory()`) is already in the build graph through `keitora-core`.

## Design

### `tools/keitora-loadgen`

A new binary crate `tools/keitora-loadgen` (package `keitora-loadgen`, bin `keitora-loadgen`),
added to the workspace `members`, `[lints] workspace = true`, `publish = false`. Dependencies:
`clap` 4 (derive), `sysinfo` 0.37 (`default-features = false`, `features = ["system"]`); Unix:
`libc`; Windows: `windows-sys` 0.61 with `Win32_Foundation`, `Win32_System_JobObjects`,
`Win32_System_Threading`. It depends on **no** other workspace crate.

Command line (exactly this; `--help` prints it):

```
keitora-loadgen --profile <PROFILE> --seconds <S> [--scratch <DIR>]
```

| Profile | Meaning |
|---|---|
| `cpu:<N>` | N busy threads (normal priority, the same as the app's). `N` is an integer, or the words `cores` (the logical CPU count) or `2xcores` (twice that). Refused above `4 x logical CPUs` |
| `churn:<R>` | R process spawns per second, `50 <= R <= 200`. Each child is the loadgen itself started with the hidden flag `--child-spin-ms 20`: it spins on the CPU for 20 ms and exits (never a system binary). At most 64 children alive at once; when the cap is hit the spawn is skipped |
| `mem:<G>` | hold G GiB (a decimal) resident: allocate in 64 MiB chunks and write a non-zero byte every 4 KiB, then once a second re-touch a random sixteenth of the pages. Refused above 1024 GiB (a sanity bound) |
| `io` | two writer threads write 1 MiB blocks with `sync_all` into `--scratch`, rolling a ring of 64 files of 4 MiB (256 MiB at most), deleting the oldest. Needs `--scratch` |
| `mixed` | `cpu:<cores/2, at least 1>` plus `churn:50` plus `mem:1` plus `io` (needs `--scratch`) |

- `--seconds` is **required**, `1 <= S <= 900`: the hard duration cap. The process exits 0 when it expires.
- `--scratch <DIR>`: must be an existing directory that is empty or holds the marker file `keitora-loadgen.marker` (the loadgen writes the marker on first use), must not be the current working directory or a parent of it, and must have at least 2 GiB free. It only ever creates and deletes files named `lg-<n>.bin` in it, and removes them on exit. The caller picks a folder on a non-system drive (for example `D:/scratch/loadgen`), never a path it did not create for this.
- **Safety refusals** (checked before any load starts; exit code 3, one line on stderr `keitora-loadgen refused: <why>`, no ready line): available RAM below 10 GiB (any profile); `mem:<G>` leaving under 6 GiB available after it (`available - G < 6`); any cap above exceeded. While `mem` allocates, the available RAM is re-checked per chunk and the allocation stops growing (and the profile keeps running at the size reached) if it would drop under 4 GiB available.
- **Ready line**: when every worker is running (threads spinning, memory touched, io ring filled once, first churn child spawned), print exactly one line to stdout and flush: `keitora-loadgen ready profile=<canonical> pid=<pid> seconds=<S>`, where `<canonical>` spells `cores`/`2xcores` out as numbers (`cpu:8`, `cpu:16`, `churn:100`, `mem:2`, `io`, `mixed`). Nothing else is printed to stdout. Diagnostics go to stderr.
- **Stop**: a thread reads stdin; end of input (the parent closed the pipe or died) or a line `quit` stops the load. The hard `--seconds` deadline stops it too. On stop it terminates its workers, waits for its children, removes its scratch files and exits 0.
- **Exit codes**: 0 normal stop, 2 usage (clap's code), 3 safety refusal, 4 containment could not be set up (it never runs uncontained).

Containment (set up before any worker starts; a failure exits 4):

- **Windows**: create a Job object with `KILL_ON_JOB_CLOSE` (same calls as `create_kill_on_close` in `crates/keitora-live/src/server/job.rs`) and assign **the loadgen's own process** to it with `AssignProcessToJobObject(GetCurrentProcess())`; children inherit the Job. When the loadgen is killed, the handle closes and the system kills every child. Nested Jobs are allowed on current Windows, so a parent Job does not block this.
- **macOS and Linux**: the loadgen calls `setpgid(0, 0)` to become its own process-group leader (so one group signal reaches it and every child), and on every exit path (normal stop, deadline, a panic through a guard) kills every still-alive churn child through its `Child` handle and waits for it before exiting 0. Churn children stay in the loadgen's group (no `process_group` call) and, on Linux only, are started with `prctl(PR_SET_PDEATHSIG, SIGKILL)` in `pre_exec`. If the loadgen itself is `SIGKILL`ed, only children from the last 20 ms can be alive and they exit by themselves; on Linux they die at once through the parent-death signal. All other work runs on threads of the loadgen, so killing it ends them.
- Linux **cgroups are not implemented** in this task (process-group containment is the default and is enough); a delegated-cgroup mode can be a later follow-up.

Tests in the crate (`#[cfg(test)]`, nothing runs real load for more than a moment): the profile grammar (every row of the table, `cores`/`2xcores`, every out-of-range value refused), canonical spelling, the refusal rules as pure functions over `(available_gib, profile)`, the `--scratch` validation (marker, non-empty foreign folder refused, cwd refused) on `tempfile` folders under `D:/scratch`-style paths, the ready line format, and a contained-child test that runs `cpu:1` with `--seconds 2` through the real binary (`CARGO_BIN_EXE_keitora-loadgen`), reads the ready line, closes stdin and asserts exit 0 within 5 s. The test uses only the loadgen's own binary.

### Fake agent redraw mode

`tools/keitora-fake-agents` gains an Ink-like mode selected by the environment variable
`KEITORA_FAKE_AGENT_MODE`, because roles come from the executable stem and argument shape and
cannot carry a mode:

- Unset or empty: the existing line mode, unchanged.
- `redraw`: the mode below. Honored only for `Role::Agent` (a pane launch). For any other role the variable is ignored.
- Any other value: exit `EXIT_USAGE` (2) with a message naming the accepted values.

Behaviour of `redraw`, in `agent_redraw(...)` next to `agent(...)`, chosen at the point where
`agent()` would start `Prompts` (all the checks, the record file, the `claude_start`, the hook
calls and `RawConsole::enter()` stay as they are):

1. Print the same banner line `keitora fake agent: <name> ready\r\n` and `BRACKETED_PASTE_ON`, then the first frame.
2. A **frame** is four rows, drawn with `\r\n` between them and no trailing newline (the cursor ends right after the last row):
   - row 1: `+` + 38 `-` + `+`
   - row 2: `| ` + the typed text shown as its last 36 characters, padded with spaces to 36 characters + ` |`
   - row 3: `+` + 38 `-` + `+`
   - row 4: `<name>>` + the whole typed text (this row is what the typing probe reads; it keeps the prompt's shape, so `ready_pane`'s `typing_start` and the echo detection work unchanged).
3. Input is read **one byte at a time** from the same `HexLog` reader (so `<name>.input` still logs it). Bracketed-paste markers are consumed; bytes between them are typed text. Control bytes other than the ones below are ignored.
4. For every printable character (after UTF-8 decoding) or backspace (`0x7f`, `0x08`: remove the last character), update the typed text, then write **one** buffer with a single `write_all` and one `flush`: `ESC[3A` (cursor up three rows), `\r`, then the four rows, each preceded by `ESC[2K` (erase line) and joined with `\r\n`; the buffer ends with the cursor after row 4. Net effect: the frame redraws in place on every key, about 150 bytes per key.
5. On Enter (`\r`, or `\n` not directly after a `\r`): write `\r\n`, then the answer to the typed line exactly as line mode produces it (`answer()`, then `\r\n`), call the hooks (`prompt`, `stop`) as line mode does for a non-empty line, clear the typed text and draw a fresh frame below. A typed (not pasted) line that is exactly `exit` ends the agent like line mode (`hooks.end()`).
6. Unit tests in `tools/keitora-fake-agents/tests/roles.rs`, next to the line-mode tests: the frame bytes for an empty line and for `ab`; a backspace; Enter answers and draws a new frame; `exit` ends; an unknown `KEITORA_FAKE_AGENT_MODE` exits 2; unset gives line-mode output unchanged. A pure `frame(name, typed) -> String` function carries the layout so most of this is tested without a process.

How the isolated typing suite uses it: `perf typing` gains `--pane-agent shell|fake-redraw`
(default `shell`, so `focus-typing-isolated-patched` and its baseline are untouched), valid only
with `--terminals isolated-patched` (anything else is a usage error). With `fake-redraw` the
harness (`tools/keitora-harness`, perf feature) creates a throwaway Test home with
`keitora_test_home::TestHome` and installs the fake agents into it
(`install_fake_agents(built_fake_agents()?)`; copy the calls from
`tools/keitora-harness/src/session_smoke.rs`), and after `ready_pane` types one launch line into
the shell pane, then waits for the banner row `keitora fake agent: claude ready` and a bare `claude>` prompt
before the first key. The launch line is `set KEITORA_FAKE_AGENT_MODE=redraw&& "<home>\bin\claude.exe"` for `cmd` panes on Windows and
`KEITORA_FAKE_AGENT_MODE=redraw "<home>/bin/claude"` for POSIX shells (placeholders; the real
home path is built at run time and scrubbed from reports by the existing boundary). The run's
report records `env.pane_agent` (`"shell"` or `"fake-redraw"`). The home is deleted when the run
ends.

### Invocation

`keitora-perf --load <PROFILE>` selects the **loaded suites** (below) instead of the default
set, and with `--live isolated-patched` also the isolated one. New `keitora-perf` options:

| Option | Meaning |
|---|---|
| `--load <PROFILE>` | one loadgen profile (the grammar above; `cores`/`2xcores` allowed). One profile per invocation: a second profile is a second invocation with its own `--out`, which keeps suite names and reports unambiguous |
| `--confirm-quiet` | required with `--load`; the human's statement that the machine is quiet (see the quiet-window rule). Without it keitora-perf exits 2 with a message pointing at the rule |
| `--loadgen <PATH>` | the loadgen binary (default `target/release/keitora-loadgen[.exe]`) |
| `--load-scratch <DIR>` | passed to `--scratch`; required when the profile is `io` or `mixed` |

`--load` is refused (exit 2, usage) with `--update-baselines`, and when `--timeout` is above 870
(the loadgen cap is `timeout + 30` and may not exceed 900).

Per **run** (not per invocation), in `run_once`'s caller in `tools/keitora-perf/src/main.rs`:

1. Start the loadgen: `Command::new(loadgen).args(["--profile", P, "--seconds", &(timeout_s + 30).to_string()])` plus `--scratch` when given, `stdin(Stdio::piped())`, `stdout(Stdio::piped())`, stderr to the run's log file (`<tag>.loadgen.log` beside the report).
2. Read its stdout on a thread until a line starting with `keitora-loadgen ready ` arrives, **30 s** at most. A refusal exit (code 3), any other exit or the timeout is a broken run (exit 2 of keitora-perf, loadgen killed by its own handle first). The ready line's `profile=` value is the **canonical** profile; keep it.
3. Run the app exactly as `run_once` does, with the suite's args plus `--load-label <canonical profile>`.
4. Stop the loadgen: drop its stdin (end of input), wait up to 10 s for exit, then `Child::kill()`; wait on it. This happens on every path (success, failed check, timeout of the app), so a load never outlives its run. If keitora-perf itself dies, the closed stdin pipe stops the loadgen, and the loadgen's own containment removes its children.
5. The loaded run's report is judged as usual; `summary.json` gains a top-level `"load": { "profile": "<canonical>", "loadgen_exit": <code> }` (absent without `--load`).

The loadgen is therefore load-on only while an app run is in progress, which also bounds how
long any real work on the machine can be disturbed.

`keitora-harness perf typing` gains `--load-label <STRING>` (any non-empty string up to 40
characters of `[a-z0-9:._-]`), which does nothing except write `env.load_profile` into the report
(next to `env.load_panes` in `tools/keitora-harness/src/drive.rs`). The harness never starts or
stops load itself. Without the flag the report has `env.load_profile: null`.

On Windows, `perf.ps1` also brackets the isolated redraw suite's run (any `--live` run) with `live-snapshot.ps1` before and after, so `--load ... --live isolated-patched` is bracketed like every other isolated run ([06-platform-and-scripts.md](06-platform-and-scripts.md), step 5); mock-only `--load` runs are not.

`scripts/perf.ps1` adds `-p keitora-loadgen` to its `cargo build` line (exact line in [06-platform-and-scripts.md](06-platform-and-scripts.md)) so the binary exists next
to the harness. (If the script's argument handling needs a change for `--load`'s `:` in a
value, it must pass the value through unchanged; test with `cpu:2xcores`.)

### Report-only class and budgets

`Suite` gains a field `class: Class` with `enum Class { Gated, ReportOnly }` in
`tools/keitora-perf/src/suites.rs`. Every existing suite constructor sets `Class::Gated`; only
the loaded suites set `Class::ReportOnly`. Semantics:

- **Metrics**: every metric of a report-only suite is built with `info(..)` (`gated: false`), so the 10% gate and `check_run`'s "missing gated metric" rule can never fail it. Its `Row` has no baseline (`baselines.value` is `None`), so its verdict prints as `report` instead of `new` (add the label for a row of a report-only suite; `Verdict` itself is unchanged).
- **Budgets**: a report-only metric may carry `budget`. For a report-only suite the budget is **judged**: `Row` gains `budget_met: Option<bool>` (`Some(median <= budget)`, `None` when there is no budget or no median); the printed table marks a miss `OVER BUDGET`; `summary.json` rows get `"budget_met"`. Failing a budget does not change the exit code (exit stays 0 unless a run is broken). Budgets in gated suites keep today's behaviour (shown, never enforced).
- **`--update-baselines`**: refused with `--load` at parse time (above), and as a second guard the baselines-write loop in `measure` skips every row whose suite is report-only. The report-only suites' values never enter `baselines.json`.
- **Machine check**: when every selected suite is report-only, `check_machine` is skipped (no baselines are compared, so a different machine is no reason to refuse).
- **`--list`** prints `[report-only]` after a loaded suite's name.
- Tests: `gate`/`report` tests for `budget_met`, a `suites` test that every loaded suite is `ReportOnly` and has no gated metric, a `cli` test that `--load` with `--update-baselines`, without `--confirm-quiet`, and with `--timeout 900` are refused, and that `--load` selects only loaded suites (and the isolated one only with `--live isolated-patched`).

### The loaded suites and their budgets

`--load` selects exactly these (`--only` narrows within them). All are `ReportOnly`, all metrics
`info`, run at `--runs 3 --warmup 1` unless the user passes others.

| Suite | App run (before `--load-label`) | Needs |
|---|---|---|
| `focus-typing-mock-loaded` | the same args as `focus-typing-mock` (`perf typing --terminals mock --keys 300 --runs 1`) | nothing new |
| `focus-typing-scale-loaded` | the same args as `focus-typing-scale` ([02](02-scale-mock.md)) | 02's suite and mock load panes |
| `focus-typing-isolated-redraw-loaded` | `perf typing --terminals isolated-patched --keys 500 --runs 3 --pane-agent fake-redraw` plus `--herdr-patched-bin` when given | `--live isolated-patched` and the isolated go-ahead |

Checks per loaded suite: `AtLeast("runs[repeat=0].values.repeats_pooled", 1.0)` and
`Eq("env.present", DEFAULT_PRESENT)` (kept from `typing()`); the `repeats_flagged == 0` check is
**not** carried over (a repeat flagged for dropped keys under load is a result, reported by an
`info` metric `runs[repeat=0].values.repeats_flagged`, not a broken run). The isolated one also
checks `Eq("env.pane_agent", "fake-redraw")`. Every loaded suite checks that `env.load_profile`
equals the canonical profile (set by keitora-perf from the ready line; the check is built at
run time, since the profile is only known then, by the same function that appends
`--load-label`).

Metrics, for each hop in the table, for `p50`, `p95`, `p99`, `max`, `over_16_7`, `over_33`,
`over_100`, at path `runs[repeat=0].hops.<hop>.<field>`:

| Hop | Meaning | Suites |
|---|---|---|
| `t0_to_painted` | key to painted | all three |
| `ui_read_to_presented` | the UI hop | all three |
| `stdin_to_echo_frame` | the agent's echo | isolated only |

`over_16_7`, `over_33`, `over_100` are the hitch counts: the number of pooled samples strictly
greater than 16.7, 33 and 100 ms. They are new fields of the probe's `Stats`
(`tools/keitora-probe/src/typing.rs`: `pub over_16_7: u32, over_33: u32, over_100: u32`, with
`#[serde(default)]`, filled by `Stats::of` assuming the samples are milliseconds, with
a doc comment saying so), so every hop in every typing report gains them; existing baselined
paths are unchanged. Test: `Stats::of` over a known sample set.

Plus, per suite, `info` metrics for the process and counters: `process.self.page_faults`,
`counters.pane_wakes`, `counters.hist.pump_visible_us.p95` ([04](04-counters-and-tracing.md)).

Absolute budgets (estimates, shown and judged, never gating), on `t0_to_painted` and on
`ui_read_to_presented`: `p99 <= 50 ms` and `max <= 150 ms`. They are meaningful for the profile
`cpu:2xcores` (the source's `cpu:2N`); the same numbers are attached for every profile so the
table reads the same, and results for other profiles are interpreted against `cpu:2xcores`.
`stdin_to_echo_frame` has no budget.

Output format: the normal `keitora-perf` table (suite, metric, median, runs, `report` or
`OVER BUDGET`) and `summary.json`, under the `--out` folder; the loadgen logs are in the
run folders.

### Mitigations

`--mitigations` is not added here, since there is nothing to switch yet. The scheduling-policy
follow-up adds it with named switches, and the loaded suites then compare off vs on.

### Quiet-window rule

The load generator never runs beside real work. Load suites are quiet-machine runs:
implementation pauses at them and the user picks a window (agents paused, no builds or games).
(User, 2026-12-03.) Hard caps on duration and memory, contained processes, never run alongside
real builds.

For the implementer, as steps: (1) build and test everything first (the unit and contract tests above need no load and no window);
(2) **stop and ask the user** for a quiet window before the first run of any loaded suite, and
again before an isolated one (it also needs the once-per-session isolated go-ahead); (3) only
then pass `--confirm-quiet` yourself, never earlier and never to "just try it"; (4) if the user
has not answered, report the work as done up to the window and do not run. A game running is not
"busy" for builds, but it is for load runs: a load run is a quiet-machine run.

## Decisions that apply

- Linux containment is process-group based by default; cgroups only when delegated (not implemented in this task; never required).
- Loaded suites are report-only with absolute budgets; never gated by 10%, never baselined.
- No `--mitigations` yet.
- Quiet-machine runs pause for a user-picked window.
- Isolated keitora-herdr runs: one go-ahead per session at the start of Testing; on Windows every such run is bracketed by `live-snapshot.ps1` through `perf.ps1`.
- Cross-platform hard rule: one Rust API, three backends.
- Build demotion is undecided; the load suites measure it later as one mitigation among others ([07-improvement-map-and-results.md](07-improvement-map-and-results.md)).
- The redraw typing suite is a separate new suite (`focus-typing-isolated-redraw-loaded`); `focus-typing-isolated-patched` stays on its shell pane. Budgets are set on both `t0_to_painted` and `ui_read_to_presented`.
- One profile per `keitora-perf` invocation; the loadgen runs per app run (started before it, stopped after it); the existing isolated typing suite stays on its shell pane and keeps its baseline, with the redraw agent in the new `focus-typing-isolated-redraw-loaded` suite.

## Acceptance criteria

- `keitora-loadgen` implements all five profiles on Windows, macOS and Linux, with containment (Job object / process group) and the hard 900 s duration cap; killing the parent (or closing its stdin) leaves no orphan load processes; the safety refusals fire with exit 3.
- `KEITORA_FAKE_AGENT_MODE=redraw` redraws the four-row frame on every key with the prompt row last; unset behaves as before; an unknown value exits 2.
- `keitora-perf --load <profile> --confirm-quiet` starts the loadgen per run, waits for its ready line, runs the loaded suites with `--load-label`, and stops it on every path.
- Loaded suites are `ReportOnly`, report p50/p95/p99/max plus the three hitch counts for their hops, judge the absolute budgets (`budget_met`, `OVER BUDGET`) and never affect the exit code unless a run is broken.
- `--update-baselines` never writes loaded suites (refused with `--load`; skipped in the write loop).
- `focus-typing-isolated-patched` and the baselines file are unchanged.
- All new logic has its `#[cfg(test)]` tests; builds and lints on all three OSes via the cross-check invocations of [06-platform-and-scripts.md](06-platform-and-scripts.md) (plain, and with `keitora-harness/perf,keitora-harness/screenshot` and `keitora-harness/perf,keitora-harness/tracy`; `keitora-loadgen` is covered by the plain pair as a workspace member); `cargo test --workspace` and `yarn test` stay green.

## Out of scope

- `--mitigations` and any scheduling policy (follow-up task).
- Running the loadgen beside real work or in CI.
- Linux cgroup containment.
- Multiple load profiles in one invocation.
- Implementing fixes from the map.
