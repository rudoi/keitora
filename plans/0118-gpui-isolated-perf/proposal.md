# 0118 — GPUI: the live smoke and the stock-comparison perf suite move onto isolated servers

## Goal

Since task #86 landed on `gpui-poc`, the GPUI pane is fed only by `ByteStream::pump`
(`gpui/stream`), and only the `keitora-herdr` fork serves that byte stream. A stock herdr drops the stream
hello without replying, so every pane on `--terminals scratch` against the user's live stock server
ends `Incompatible` (`plans/0086-terminal-latency-ceiling/04-pane-switch.md`, "Sources";
`03-stream-client.md`, `Incompatible`). Three things still assume that path works:

1. the focus view's live `--smoke` run (`--smoke --terminals scratch`, `gpui/FRICTION.md` "Live smoke");
2. the perf harness's stock-comparison typing suite (`gpui-perf --live scratch` →
   `focus-typing-scratch`, whose historical result is `gpui/results/perf-focus-typing-stock.json`);
3. the code behind both (`TerminalsChoice::Scratch`, `OpenerTerminals::Scratch`,
   `ScratchSource::live`, `Source::LiveScratch`).

This work moves (1) and (2) onto isolated servers and deletes (3). It also defines how the live
numbers are re-baselined. **Seeding the baselines is not part of this work.** The orchestrator
does that on a quiet machine.

## Background read

- `plans/0086-terminal-latency-ceiling.md` (ADR 0001, option C; the pane switch is in 04).
- `plans/gpui-poc-roadmap.md` item 4b: done, and the Frames path is removed.
- `plans/0083-herdr-roundtrip.md` "Safety: isolated server protocol" (steps 1–10), implemented twice:
  - `gpui/terminal/src/isolated/**` (`Guards`, `IsolatedServer`, `IsolatedBuild`,
    `check_patched_bin`, `default_fork_bin`, `FORK_SERVER_VARS`), used by the app's
    `--terminals isolated-patched`;
  - `spikes/gpui-term/core/src/isolated/**`, used by `probe isolated-run|isolated-dry`.
  (The brief named "`crates/keitora-core` (`isolated`)". The root `keitora-core` crate has no
  isolated module; the spike's `gpui-term-core` crate is the "`core::isolated`" that 0083 refers to.)
- `gpui/perf/README.md`, `gpui/perf/src/{cli,suites,main}.rs`, `scripts/gpui-perf.ps1`.

## Scope

**In**
- App (`gpui/app`): remove `--terminals scratch`. Parsing it fails with a message that points to
  `isolated-patched`. The only real-terminal smoke is now `--smoke --terminals isolated-patched`,
  which already exists and already checks the teardown and the live pane accounting.
- Terminal crate (`gpui/terminal`): remove `OpenerTerminals::Scratch`, `ScratchSource::live` and
  `server_ports` (only `live` uses it).
- Harness (`gpui/perf`): remove `--live scratch` and `Source::LiveScratch`. Parsing
  `--live scratch` fails with a message that points to the stock procedure.
  `--live isolated-patched` (keitora-herdr) is unchanged.
- The stock baseline comes from **stock `herdr.exe` on an isolated server**, through the spike's
  existing `probe isolated-run` and `stream-probe latency --transport frames`. No spike code changes.
- The re-baseline definition (suites, binaries, file names, procedure), written here and in
  `gpui/perf/README.md`.
- A `gpui/FRICTION.md` entry.

**Out**
- Seeding or overwriting `gpui/results/baselines.json` or any `gpui/results/perf-*.json`.
- The spike's own live mode (`gpui-term` app and `probe` without `isolated-*`). It still works,
  because stock herdr still serves Frames, and it stays frozen as the historical baseline harness.
- The managed `keitora-herdr` server for the packaged app (0086 S5), and `--backend real` terminals (#103).
- New harness suites. The live smoke is not added as a harness suite (see D3).
- Tauri app, `src/`, `src-tauri/`.

## Decisions (made autonomously; auto-advance, no human gate)

**D1. `--terminals scratch` is removed, not redirected.** Silently mapping it to `isolated-patched`
would change which server a command touches without the caller asking. A parse error that names
the replacement is explicit and safe. The variant, its match arms, the live-server `herdr_version`
env branch, and the smoke's Scratch-ledger accounting branch (`focus/drive.rs`, the
`else if let Some(before)` arm) all go.

**D2. `Terminals::Live` keeps its name but becomes `#[cfg(test)]`** (refine cycle 1). After D1 only
`focus/tests.rs` builds it, to inject a fake source. The workspace denies warnings
(`[workspace.lints.rust] warnings = "deny"`), so an unused variant is a hard error. The variant and
its match arm in `FocusShell` get `#[cfg(test)]`, and its doc says what it is now: a source handed
in as is (tests). The name is kept, because renaming it would add churn to `focus/mod.rs`.

The smoke's Scratch-ledger branch is removed (D1). The helpers it alone used, `account`,
`PaneAccounting` and `run_pid`, are deleted together with their tests, and the `Ledger` import goes
with them.

**D3. The live smoke stays an app run, not a harness suite.** The live smoke has no gated metric that
belongs in `baselines.json`. Its value is pass/fail (`steps_ok`, `clean`, the private server's
teardown, `live_accounting.untouched`). A checks-only suite would need harness changes (a suite with
no gated metric) in files #91 is reworking. The procedure documents the command:
`target/release/keitora-gpui.exe --smoke --terminals isolated-patched --perf-out <file>` (a
`--features perf` release build, as `scripts/gpui-perf.ps1` makes it). `focus-smoke-mock` stays in the
default set.

**D4. The stock baseline cannot be a GPUI app run.** The pane speaks only the byte stream, so an
isolated stock server (`--herdr-patched-bin <stock herdr.exe>`; `IsolatedBuild::Stock` would accept
the image) would end every pane `Incompatible`. The stock number comes from the spike's frames
client instead. `probe isolated-run --herdr-bin <stock copy>\herdr.exe` runs `stream-probe latency
--transport frames`, the same Controller client measured as config "B" in 0083 and 0086 S0. It runs
**without** `--server-env`: stock 0.9.5 has no `KEITORA_PERF_*` switches, and the baseline is meant
to be pure stock.

**D5. The stock binary is a copy, not the installed one.** Both guard sets refuse the installed
`herdr.exe` and anything under `%USERPROFILE%\.herdr`, `%USERPROFILE%\.keitora` or the Keitora home
(spike `Guards::new`; app `check_patched_bin`). The procedure copies the installed 0.9.5 release
directory (`herdr.exe`, `conpty\`) **read-only from the source** to
`%LOCALAPPDATA%\keitora-gpui-poc\herdr-stock\`, next to the existing `herdr-build\`. That folder is
never put on PATH and is never installed.

**D6. keitora-herdr is measured through the existing isolated-patched path.** It uses
`gpui-perf --live isolated-patched` (suite `focus-typing-isolated-patched`), whose default binary is
`default_fork_bin` → `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release\keitora-herdr.exe`,
with `FORK_SERVER_VARS`. The existing build is reused. Nothing is rebuilt, and any future fork build
goes on D:.

**D7. The comparison is reported, not gated.** The stock probe measures key → echo in a Frame (no
UI). The app measures key → echo bytes (`stdin_to_echo_frame`) and key → painted (`t0_to_painted`).
The app's round-trip hops exclude wrap keys, so the stock side uses the spike cell's
`echo.echo_nowrap`. The reference sets out two pairs:
- stock `echo_nowrap` beside keitora-herdr `stdin_to_echo_frame`;
- stock `echo_nowrap` plus the mock UI hop (`focus-typing-mock` `ui_read_to_presented`) beside
  keitora-herdr `t0_to_painted`, labelled an estimate.

Only `focus-typing-isolated-patched` is gated (10% rule), once seeded. It gates two metrics:
`ui_read_to_presented.p50` and `stdin_to_echo_frame.p50`.

**D8. Harness edits stay small and local** (#91 is rewriting `suites.rs`, `README.md` and
`baselines.json`):
- `suites.rs`: drop one enum variant, one match arm and one test line;
- `cli.rs`: drop one parse arm, add a targeted error, update `USAGE` and tests;
- `main.rs`: one message match;
- `README.md`: only the "Live suites" section.

`scripts/gpui-perf.ps1` is not touched.

**D9. Live clients are read-only by construction** (orchestrator-approved, refine cycle 1). There is
a new `LiveReadOnly` runner in `gpui/terminal/src/herdr.rs`. It wraps an `Arc<dyn Runner>`, classifies
each argv with `allow::classify`, and runs it only when it is `HerdrCall::StatusServer` or
`HerdrCall::PaneList`. Anything else returns `HerdrError::Refused` and spawns nothing. Every client
of the live server is built over it:
- the smoke's `lister()` in `focus/drive.rs`;
- the live client in `isolated/session.rs` `PatchedSession::start`;
- the guards' `live_runner` in `Guards::for_process`.

Today these use `OwnedPanes::new()`, which still allows `workspace create`. Unit tests cover the
allowed and refused shapes, using the crate's `FakeRunner`.

**D10. The environment for an isolated run** (an orchestrator decision; it replaces "a temp
`KEITORA_HOME` for every run"). The guards find the live server's markers through `KEITORA_HOME`
(`herdr::keitora_home`, then `SocketPaths::live`). With a temp `KEITORA_HOME`, `capture_live` finds
no live server and refuses. That fails closed, but no isolated run can start. So:
- every **isolated run** (the two validation smokes, and R1–R4) uses the **real `KEITORA_HOME`
  read-only**, only to locate the live markers;
- the snapshot (D12) records the modified time and size of every file under `KEITORA_HOME` before
  and after, and the run fails if anything changed;
- the run also fails unless the guard-reported live PID (`live_pid` in the app's private-server
  report; `teardown.live_pid` in the probe output) is the expected live server;
- fresh temp `KEITORA_CONFIG_HOME` and `KEITORA_GPUI_DATA_DIR` are still set in the same command and
  deleted afterwards (only the literal `%TEMP%` paths created there);
- **cargo tests** keep all three temp dirs, `KEITORA_HOME` included.

**D11. The live registry is recorded, not frozen** (orchestrator decision). The human always runs a
real Keitora, which may write `%APPDATA%\keitora\keitora.toml`, so there is no "Keitora not running"
precondition. Before and after each run, the snapshot records the file's modified time. If it
changed, the snapshot **reads** the file (it never writes it) and fails loudly if the file holds a
sandbox fixture: the names `proj`, `other-proj` or `shared-tools`, or a path under `%TEMP%`. A change
without fixtures is reported and does not fail the run.

**D12. One committed read-only snapshot helper: `scripts/gpui-live-snapshot.ps1`.** Every run needs
the same before/after checks, so they live in one script instead of in prose.
- `-Out <file>` writes a JSON snapshot to a temp path. The snapshot holds:
  - every `herdr.exe` and `keitora-herdr.exe` process: PID, start time, full image path, and whether
    it is a `server`;
  - the `keitora.toml` modified time;
  - the modified time and size of every file under `KEITORA_HOME`;
  - with `-HerdrFolders`, the names and modified times of `%USERPROFILE%\.herdr` (top level),
    `%APPDATA%\herdr` and `%LOCALAPPDATA%\herdr`, for the stock run.
- `-Compare <before> <after>` exits 1 on any of these:
  - a changed, added or removed file under `KEITORA_HOME`;
  - a registry file that changed **and** holds a fixture (D11);
  - a `server` process from before that is gone or has a different start time;
  - an `after` process whose path is under `herdr-stock\` or `herdr-build\` (an isolated leftover);
  - a herdr-folders difference.

  It prints what changed.

The script never selects or kills by image name. Its output stays under `%TEMP%` and is never
committed, because it holds real paths.

**D13. The stock copy is checked** (review N1/N2).
- The installed 0.9.5 `herdr.exe` is copied **with** `conpty\` (`conpty.dll`, `x64\OpenConsole.exe`)
  to `%LOCALAPPDATA%\keitora-gpui-poc\herdr-stock\`, reading the source only.
- Both conpty files must exist in the copy.
- The probe's start output must report the isolated version `0.9.5`.
- The folder never goes on PATH or into `KEITORA_HERDR_BIN`; live discovery would pick it.
- The precheck confirms that no `herdr.exe` runs from under `herdr-stock\`.

**D14. The run id is generated once** (review S3). For R3 and the stock smoke, one variable holds
`kgp-<12 alnum>`, and the **same** variable feeds both `--herdr-home` flags (`probe isolated-run` and
`stream-probe latency`). The probe JSON must show `teardown.ok: true` and zero leftovers.

**D15. A vitest exclude for vendored spike checkouts** (orchestrator). Locally,
`spikes/gpui-term/vendor/herdr` is a gitignored junction to a herdr checkout whose `bun:test` suites
break `yarn test`. `vite.config.ts` gains
`test: { exclude: [...configDefaults.exclude, "spikes/**/vendor/**"] }`, with `configDefaults` from
`vitest/config`.

## Technical design

### App (`gpui/app`)
- `cli.rs`:
  - remove `TerminalsChoice::Scratch` and its `is_herdr` doc;
  - `"scratch"` in `--terminals` returns the error `--terminals scratch was removed: panes need
    keitora-herdr's byte stream (use --terminals isolated-patched)`;
  - the unknown-value message lists `mock or isolated-patched`;
  - drop the Scratch arm in `opener_context`, i.e. the `OpenerTerminals` mapping;
  - fix the messages and docs that say "scratch and isolated-patched";
  - rewrite the tests that parse `--terminals scratch` to use `isolated-patched`, or to assert the
    new error.
- `main.rs`: remove the `TerminalsChoice::Scratch` arm in `terminals()` and the `ScratchSource`
  /`ScratchConfig` import if it is now unused. Update the module doc (line 12).
- `focus/drive.rs`:
  - remove the Scratch arm in `terminals_name` and in the env builder;
  - remove the smoke's Scratch-ledger accounting branch;
  - keep `lister()`/`pane_list` (read-only live `pane list` for the isolated smoke's
    `live_accounting`);
  - update the module doc.
- `focus/mod.rs`: re-document `Terminals::Live` (D2).

### Terminal crate (`gpui/terminal`)
- `opener.rs`: remove `OpenerTerminals::Scratch`; adjust `kind` and the tests.
- `source/scratch.rs`: remove `ScratchSource::live` and `server_ports` (and their now-unused imports:
  `HerdrTarget`, `derive_client_socket`, `PipePort` if unused). `ScratchSource::on`, `fixed_ports` and
  `OwnedPort` stay; the isolated session uses them.
- `herdr.rs`: add the `LiveReadOnly` runner (D9), with tests.
- `isolated/guards.rs` (`Guards::for_process`) and `isolated/session.rs` (`PatchedSession::start`):
  wrap the live runner in `LiveReadOnly`. Nothing else in the guards changes.

### Harness (`gpui/perf`)
- `suites.rs`: remove `Source::LiveScratch` and its `live_suite` arm; update the test
  `the_live_suites_exist_only_when_asked_for_and_pass_the_patched_bin`.
- `cli.rs`:
  - `--live scratch` returns the error `--live scratch was removed: the pane needs keitora-herdr;
    the stock baseline runs through the spike (see gpui/perf/README.md)`;
  - `USAGE` says `--live isolated-patched`;
  - rewrite the tests that use `--live scratch` for `isolated-patched` (suite
    `focus-typing-isolated-patched`).
- `main.rs`: the `--live` banner names the private server only.
- `README.md`: rewrite "Live suites (opt-in only)" as "Live runs (opt-in, isolated servers only)",
  covering the keitora-herdr suite, the live smoke command (D3), the stock procedure (D4–D5) and the
  re-baseline (below).

### Exact specifics (singletonized, checked on the rebased tree at 5b1a5475)

Anchors are symbols, not line numbers: `cli.rs`, `main.rs` and `focus/*` moved when #96 and #98
landed.

**Error strings** (asserted verbatim by the tests):
- App: `--terminals scratch was removed: panes need keitora-herdr's byte stream (use --terminals isolated-patched)`.
- App, unknown value: `unknown terminals {v:?} (mock or isolated-patched)`.
- App, rail check: `--terminals isolated-patched needs the focus view`.
- Harness: `--live scratch was removed: panes need keitora-herdr; the stock baseline runs through the spike (see gpui/perf/README.md)`.
- Harness, unknown value: `unknown --live {v:?} (isolated-patched)`.

**`LiveReadOnly`** (`gpui/terminal/src/herdr.rs`, beside `RealRunner`):
- `pub struct LiveReadOnly(pub Arc<dyn Runner>);`
- `impl Runner for LiveReadOnly`:
  - turn `args` into `&str`s and call `crate::allow::classify`;
  - on `Ok(HerdrCall::StatusServer | HerdrCall::PaneList)`, delegate to the inner runner;
  - on any other `Ok`, return `HerdrError::Refused("the live server takes only `status server --json` and `pane list` from this process")`;
  - on `Err`, return that error.
- `impl LiveReadOnly { pub fn over(env: HerdrEnv) -> Self }`, which wraps a `RealRunner`.

The refusal is `HerdrError::Refused(String)` (verified, `herdr.rs`); it displays as "herdr call refused: ...".

Tests:
- `pane list` and `status server --json` reach the fake runner;
- `workspace create --cwd x`, `pane close <id>` and `--help` are refused, and the fake records no
  call.

**Callers switched to `LiveReadOnly`:**
- `focus/drive.rs` `lister()`;
- `isolated/session.rs` `PatchedSession::start` (the `live` client);
- `isolated/guards.rs` `Guards::for_process` (the `live_runner` argument).

`Guards::new` keeps taking an `Arc<dyn Runner>`, so the fakes in `isolated/tests.rs` are
unchanged.

**Deleted:**
- App:
  - `TerminalsChoice::Scratch`;
  - `OpenerTerminals::Scratch` (the `TERMINALS` test array goes from `[_; 3]` to `[_; 2]`);
  - in `focus/drive.rs`: the Scratch arms in `terminals_name` and the env builder, the
    `else if let Some(before)` smoke branch, and `PaneAccounting`, `run_pid` and `account` with their
    tests (`created`/`closed` helpers and the `account` cases);
  - the `Ledger` import, and `LedgerEntry` and `canonical_root` if they become unused.
- Terminal crate:
  - `ScratchSource::live`, `server_ports`, and the test `server_ports_need_the_status_socket` in
    `source/scratch/tests.rs`;
  - imports that become unused: `HerdrTarget`, `RealRunner`, `derive_client_socket`, `PipePort`,
    `Path`, as the compiler reports.
  - `scratch_root` stays reachable for `tests.rs` (`scratch_roots_never_point_at_the_keitora_home`):
    import it in the test module if the parent no longer does.
  - The module-doc link to `[server_ports]` is reworded.
- Harness: `Source::LiveScratch` and its `live_suite` arm. The `main.rs` banner `match` becomes a
  plain string.

**Kept, with doc fixes:**
- `Terminals::Live`, under `#[cfg(test)]` (D2);
- `lister()` and `pane_list`;
- `ScratchSource::on`, `fixed_ports` and `OwnedPort`;
- `scratch_root` for the isolated run's pane cwds;
- historical `FRICTION.md` and plan entries, left untouched; a new FRICTION entry is added.

**Tests repointed, not just left green:** every `cli.rs` test that used `--terminals scratch` to
exercise another rule now uses `isolated-patched`:
- backend-real refusal;
- the opener-kind loop;
- the run-mode table;
- board-perf refusal;
- `the_terminal_flags_parse`;
- the screenshot refusal;
- `is_herdr`;
- the patched-bin and load-panes `bad` lists;
- the rail refusal;
- `persists`;
- `every_flag_parses`;
- the smoke parse.

One new test asserts the removal message. In the harness, the tests for `--only focus-typing-scratch`
and `a_live_run_adds_its_suite_and_may_update_only_that_one` move to `focus-typing-isolated-patched`,
and one new test asserts the `--live scratch` message.

**`scripts/gpui-live-snapshot.ps1`** (PowerShell 7, read-only, no module dependencies):
- **Interface:**
  - `-Out <path>`;
  - `-Compare <before> <after>`;
  - `-HerdrFolders` (switch, with `-Out`).
- **Exit codes:**
  - `0`: ok;
  - `1`: a failing difference, each one printed;
  - `2`: bad usage, or a snapshot it cannot read.
- **The snapshot JSON:**
  - `processes`: `[{pid, start_utc, path, server}]`, from `Get-CimInstance Win32_Process` for
    `herdr.exe` and `keitora-herdr.exe`; `server` = the command line ends in ` server`;
  - `registry`: `{path, mtime_utc}`;
  - `keitora_home`: `{root, files: {relpath: [size, mtime_utc]}}`. The root is `$env:KEITORA_HOME`
    if set, else `%USERPROFILE%\.keitora`. A missing root records `null` and fails the compare;
  - `herdr_folders`: `{dir: {name: mtime_utc}}` or `null`.
- **Fixture scan** (only when the registry modified time differs): read the after file as text.
  Fail if it matches the regex `(?im)["'/\\](proj|other-proj|shared-tools)["'/\\]` or contains the
  value of `[IO.Path]::GetTempPath()`.

### Tests (TDD, in the same commits)
- App: `--terminals scratch` is refused with the message that names `isolated-patched`; every former
  Scratch case is now the isolated mode.
- Terminal: the opener test covers `{Mock, IsolatedPatched}`.
- Harness: `--live scratch` is refused with the message that names the spike procedure; the
  live-update rule is tested with `isolated-patched`.

## Re-baseline definition (the orchestrator seeds; this work does not)

**Preconditions (every run).**
- The machine is quiet. In the tasklist: no `cl.exe`, `link.exe` or `UnrealBuildTool`, at least 10 GB
  of free RAM, and no `keitora-gpui` running. A running Keitora (Tauri) is expected and fine.
- The isolated guards' live identity and shared-state checks are always on.
- `pwsh scripts/gpui-live-snapshot.ps1 -Out <tmp>\before.json` before the run, the same with
  `after.json` after it (add `-HerdrFolders` for R3), then
  `-Compare <tmp>\before.json <tmp>\after.json`. A non-zero exit fails the run (D11, D12).
- The real `KEITORA_HOME` is used read-only. Fresh temp `KEITORA_CONFIG_HOME` and
  `KEITORA_GPUI_DATA_DIR` are set in the same command and deleted afterwards (D10).
- Abort unless the run reports the expected live server PID (D10).
- R3 only: the stock copy's checks (D13) and one run id (D14).

| # | Suite | Binary | Command | Writes |
|---|---|---|---|---|
| R1 (gated) | `focus-typing-isolated-patched` (500 keys × 3 per run, `FORK_SERVER_VARS`) | `keitora-herdr.exe`, `%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release\` (the default) | `pwsh scripts/gpui-perf.ps1 --live isolated-patched --only focus-typing-isolated-patched --update-baselines --runs 10` | `gpui/results/baselines.json`, suite `focus-typing-isolated-patched`, two gated metrics. This is a partial update: the machine fingerprint is kept, and the update aborts if this machine's CPUs or refresh rate differ from the file's |
| R2 (reference) | the live smoke | the same keitora-herdr | `target/release/keitora-gpui.exe --smoke --terminals isolated-patched --perf-out <tmp>\smoke.json` | none committed; must report `steps_ok`, `clean`, `live_accounting.untouched` all true |
| R3 (reference, stock) | spike frames latency, 500 keys, `--cadence fixed50`, 0 load panes, idle | a copy of stock 0.9.5: `%LOCALAPPDATA%\keitora-gpui-poc\herdr-stock\herdr.exe` (+ `conpty\`) | from `spikes/gpui-term`: `target/release/probe.exe isolated-run --herdr-bin <stock>\herdr.exe --herdr-home %TEMP%\keitora-gpui-perf\kgp-<8+ alnum> -- target/release/stream-probe.exe latency --transport frames --cadence fixed50 --keys 500 --herdr-bin <same> --herdr-home <same> --out-dir <tmp> --cell typing-stock` (written as `<tmp>\typing-stock-<unix>.json`), with one run-id variable per run (D14); run 3 times | `gpui/results/perf-typing-stock-isolated.json`: the three scrubbed cells plus each run's probe guard summary (`start`, `guards`, the live identity before/after) |
| R4 (reference, keitora-herdr) | app typing, 500 keys × 3 | the same keitora-herdr as R1 | `target/release/keitora-gpui.exe --perf typing --terminals isolated-patched --keys 500 --runs 3 --perf-out <tmp>\typing.json` | `gpui/results/perf-focus-typing-keitora-herdr.json` (scrubbed by the app) |

**Comparison (D7).** In `gpui/FRICTION.md`, and in this plan's results note when seeded, put
R3's echo p50/p95 beside R4's `stdin_to_echo_frame` p50/p95. Also put R3 echo +
`focus-typing-mock` `ui_read_to_presented` p50 beside R4's `t0_to_painted` p50, labelled an
estimate. `perf-focus-typing-stock.json` (live, Frames era) and `perf-focus-typing-patched*.json`
stay as historical records and are never overwritten.

**Order.** R3 (stock) runs first, then R1, then R4, then R2. Each run gets its own isolated home
and its own live-identity check. Only one isolated server runs at a time.

## Validation (this work)

- `cargo fmt --check`.
- `cargo clippy --workspace --all-targets -j 4 -- -D warnings` and
  `cargo clippy -p keitora-gpui --features perf --all-targets -j 4 -- -D warnings`. `focus/drive.rs`
  compiles only in test and perf builds, so dead code there shows only with the feature.
- `cargo test --workspace -j 4` and `yarn test` (the interim rule is lifted), with fresh temp
  `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and `KEITORA_GPUI_DATA_DIR`.
- One short isolated smoke per binary (**not baselines**, never written to baseline files):
  - **stock:** `probe isolated-run` of the stock copy with `stream-probe latency --transport frames
    --keys 50`;
  - **keitora-herdr:** `keitora-gpui --smoke --terminals isolated-patched` (release, perf feature).

  Each smoke is wrapped in the snapshot helper (D12) and runs with the D10 env. Record in
  `results.md`:
  - the live server PIDs and start times;
  - the registry modified time;
  - the `KEITORA_HOME` verdict;
  - the herdr-folders verdict (stock smoke only).

## Risks

- **Conflict with #91.** It touches `cli.rs`, `main.rs`, `focus/*`, `suites.rs`, `README.md` and
  `FRICTION.md`. Mitigation: small hunks, then rebase onto `gpui-poc` before staging if #91 has
  landed, resolving in #91's favour.
- **A stale spike build.** `spikes/gpui-term/target/release/{probe,stream-probe}.exe` are older than
  the last `spikes/gpui-term/core` commits. Rebuild them first, from `spikes/gpui-term`, after the
  tasklist check: `cargo build --release -p gpui-term-core -j 4`.
- **Several live `herdr server` processes.** Three stock `server` processes are running, and the
  guards pick one by Keitora's markers. The snapshot records every `herdr.exe` by PID, start time
  and full path, and the results note which PID the guards reported (D12).
- **Partial coverage of stock herdr's writes.** The guards compare only the live markers, the live
  config hash and `.herdr\packages`. D12's herdr-folders listing covers the other known folders for
  the stock run.

## Complexity

**Medium.** About 13 files: three crates, one new script, `vite.config.ts` and docs. One real design
decision (D4) plus the safety hardening (D9–D14).
Fracture is skipped. Singletonize runs in place on this document, and the loss check is light.

## Refinement log

- **Cycle 1 (automated).** A Sonnet fact-check of every symbol and path, and an Opus adversarial
  isolation-safety review, both read-only. The fact-check found nothing false. It flagged the
  warnings-as-errors dead-code fallout (D2), a missed `scratch.rs` test and import, the
  echo-without-wrap comparison, the second gated metric, and the stale spike binaries.

  The safety review found no path that touches the live server. Its one blocker: a temp
  `KEITORA_HOME` blinds the live-marker lookup, so every isolated run refuses. That led to the
  orchestrator's decisions D10 and D11. It also recommended read-only live clients (D9),
  process-by-path records and a herdr-folders listing (D12), stock-copy checks (D13) and a single
  run id (D14). The orchestrator added the vitest exclude (D15) and rejected a "Keitora not running"
  precondition in favour of D11.

## Implementation note: how far the `KEITORA_HOME` snapshot reaches (amends D10 and D12)

Taken literally, "the modified time and size of every file under `KEITORA_HOME`, fail if anything
changed" can't work on this machine. Measured on 2026-11-29 (metadata only):
- the home holds about 750 000 files, nearly all of them inside worktree checkouts;
- the live Keitora and herdr rewrite some files every few minutes, independently of any run: the
  `resume.db`/`tasks.db` WAL files, `logs\`, `herdr-client.log` and `herdr-server.log`, and new
  `session-snapshots\*.json`.

A whole-home comparison would fail on almost every run, and a single walk would take minutes.

So `scripts/gpui-live-snapshot.ps1` does this:
- It walks the home's **own state**: its top-level files, `herdr\**` (the live server's home,
  holding the markers, `config.toml` and session files), `logs\**`, and each `<project>\shared\**`
  (task databases).
- It counts worktree checkouts but does not walk them. An isolated herdr writes only to its XDG
  dirs, never into a git checkout.
- In that scope, any new, vanished or changed file **fails** the run, except the live writers'
  own files (`*.db*`, `logs\`, the two herdr logs, `session.json`, `session-snapshots\`,
  `keymap.json`). Changes to those are listed, not failed.
- The live markers (`herdr.sock`, `herdr-client.sock`) and the live `config.toml` are in the
  failing set. The guards' own shared-state check also hashes `config.toml` and compares the
  markers.

A snapshot takes about 1.5 s. Ten compare cases on hand-edited copies all behave as specified:
- 0 for identical, churn-only and a fixture-free registry change;
- 1 for a changed or new home file, an isolated leftover, a restarted server, a registry with a
  fixture name or a temp path, and a herdr-folders change.
