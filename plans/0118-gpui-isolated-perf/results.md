# 0118: test results (2026-11-29)

**None of these numbers is a baseline.** Nothing was written to `gpui/results/`. The two smokes
only prove the isolated paths work.

## Validation

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --workspace --all-targets -j 4 -- -D warnings` | clean |
| `cargo clippy -p keitora-gpui --features perf --all-targets -j 4 -- -D warnings` | clean |
| `cargo test --workspace -j 4` (temp `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and `KEITORA_GPUI_DATA_DIR`) | 5353 passed, 0 failed, 13 ignored (36 test binaries) |
| `yarn test` (with the vendored spike junction present) | 76 files, 1475 tests passed |
| `npx tsc -p tsconfig.node.json --noEmit` (`vite.config.ts`) | clean |
| `scripts/gpui-live-snapshot.ps1`, ten compare cases on hand-edited copies | all as specified (see the proposal's implementation note) |

`gpui-live-snapshot.ps1 -Compare` around the workspace test run: ok. The live servers, the
Keitora home and the registry were unchanged.

## Smoke 1: stock herdr 0.9.5 on an isolated server (NOT A BASELINE)

**Binary.** A copy of the installed 0.9.5 release (`herdr.exe` and `conpty\`) in
`%LOCALAPPDATA%\keitora-gpui-poc\herdr-stock\`. Its hash matches the installed binary, both
conpty files are present, and it is not on PATH or in `KEITORA_HERDR_BIN`.

**Command.** From `spikes/gpui-term` (core rebuilt in release first):

```
probe.exe isolated-run --herdr-bin <stock> --herdr-home %TEMP%\keitora-gpui-perf\kgp-<12> -- \
  stream-probe.exe latency --transport frames --cadence fixed50 --keys 50 --herdr-bin <stock> \
  --herdr-home <same> --out-dir <tmp> --cell typing-stock-smoke
```

**Result.**
- `isolated_version` was `0.9.5`, and the command exited 0.
- Teardown: `ok: true`, `job_left: 0`, `isolated_binary_left: 0`, `killed: []`,
  `live_identity_changes: 0`, `live_leaks: 0`, `shared_state_changes: 0`, `live_pid: 13180`.
- 50 of 50 keys echoed, `echo_nowrap` p50 24.8 ms / p95 32.0 ms (72 Frames, 0 gaps). Server CPU:
  6.4% of one core.
- These numbers are a smoke, not a baseline.
- `-Compare` (with `-HerdrFolders`) reported ok.

## Smoke 2: keitora-herdr through `--smoke --terminals isolated-patched` (NOT A BASELINE)

**Binary.** The default `keitora-herdr.exe` in
`%LOCALAPPDATA%\keitora-gpui-poc\herdr-build\target-stream\release\` (reused, not rebuilt), run by
a release `keitora-gpui` with `--features perf`.

**Result.**
- The app exited 0.
- The private server ran as its own PID, with the live server PID 13180 unchanged.
- `steps_ok: true`, `clean: true`, 2 panes opened. Both lanes reported ready, typed, pasted,
  history, the scroll pill and back to live. Lane 1's select/search passed.
- Private server: `clean: true`, 0 private panes left, `job_left: 0`, 0 stragglers,
  `live_identity_changes: 0`, `shared_state_changes: 0`, `live_leaks: 0`.
- `live_accounting`: 38 → 38 live panes, `identical: true`, `untouched: true`.
- `-Compare` reported ok.

## Live identity and registry, before and after every run

Every run, the workspace tests and both smokes, gave the same values before and after:
- **Live `herdr server` processes:**
  - 13180 @ 2026-11-26T17:18:12.5397410Z (the server the guards reported as live);
  - 15152 @ 2026-11-26T19:39:45.0350200Z;
  - 52348 @ 2026-11-26T17:18:34.6499090Z.
- **`%APPDATA%\keitora\keitora.toml` modified time:** 2026-11-29T17:13:26.5934064Z. It was
  never opened, because it never changed.
- **The Keitora home's own state:** 125 files in scope. No failing change. The live writers' own
  churn was listed only.

## After the rebase onto trunk and the quality pass

- **Rebase.** Rebased onto `gpui-poc` 59430155. #91 had not landed, and nothing overlapped.
- **Validation after the rebase:**
  - clippy (workspace, and the app with `--features perf`) is clean;
  - `cargo test --workspace`: 5379 passed, 0 failed, 13 ignored;
  - `yarn test`: 1475 passed.
- **Validation after the `/simplify` and `/code-review high` fixes:**
  - `cargo fmt --check` and workspace clippy are clean;
  - `cargo test --workspace`: 5379 passed, 0 failed, 13 ignored (36 binaries);
  - `yarn test`: 76 files, 1475 passed.
  - The snapshot compare around the test run reported ok.
- **Snapshot script cases.** There are now 14 compare cases, and all behave as specified. The four
  new ones each fail: a server that appeared anywhere, no server in the before snapshot, a registry
  that vanished, and a registry that shrank.
- **The smokes were not re-run.** The review fixes touch only the snapshot script, the typing
  report's process labels and the live client's construction. `HerdrTarget::client` is covered by
  the `LiveReadOnly` unit tests and by clippy.
