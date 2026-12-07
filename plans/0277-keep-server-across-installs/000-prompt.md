# Implementation entry point

Proposal (binding, singletonized): `plans/0277-keep-server-across-installs.md`. The loss check is
`plans/0277-keep-server-across-installs/loss-report.md`. Read both and `AGENTS.md` before
starting. Stage files below name the proposal sections and decisions they implement; they do not
paste the document, so keep it open. Where a stage file and the proposal disagree, the proposal
wins and the disagreement is reported, not silently resolved. Where the loss report shows a point
that the proposal dropped by accident (Windows file locks on a changed build; the ConPTY files
being Microsoft-signed and never re-signed), carry it as a code or doc comment in the stage that
owns it (stages 002 and 001) rather than ignore it.

Branch: `llm/andrew/keitora/0277-keep-server-across-installs` (already checked out; never switch
branches). No fork change and no pin bump.

## Stages

1. `001-bundle-fingerprint.md` - `tools/keitora-bundle` `fingerprint.rs`, `plan::sidecar` verifies the sidecar against `build-info.json`, `Sidecar` carries info and fingerprint, staged sidecar gets `herdr/build-fingerprint`.
2. `002-installer-rendering.md` - NSIS template marker, `plan::render_installer`, `Paths::nsis_template`, `herdr` leaves the Windows packager `resources`, in-process file-list assertion, installer tests.
3. `003-sidecar-refusal-and-opt-out.md` - `--no-sidecar` / `-NoSidecar`, `require_sidecar` refusal rules, `scripts/bundle.ps1`, `scripts/release-dry-run.ps1`, `release.yml` `windows-build`.
4. `004-launch-record-and-adoption.md` - `build_id.rs`, `launch_record.rs`, Windows `replace_file`, write at spawn, delete in `forget_record`/`prepare`, macOS record pre-check in `check_program`, Windows `build_verdict` safety net, `sha2` dependency.
5. `005-inputs-digest-and-restart-advised.md` - inputs digest, `Started.inputs_changed`, `HostStatus.restart_advised`, `Server` state, `DaemonInfo.restart_advised`.
6. `006-restart-banner.md` - `BannerStore` state, restart strip, ids, `BannerStackEvent::RestartServer`, shell routing to `restart_daemon`.
7. `007-updater-stop-decision.md` - `HERDR_DIR`, `Pending::staged_bundle`, `StagedHerdr`, `stop_for_update(&StagedHerdr)`, `running_build` on host and installed, "may restart" banner wording.
8. `008-docs.md` - `packaging/README.md` ("Updates", "One unit"), comment and doc updates, final full-workspace pass.

## Sequencing

Sequential by default: finish and validate a stage, commit it, then start the next. Never start
a stage while the previous one fails validation. Dependencies:

- 001 first: 002 needs `Sidecar.info`/`Sidecar.fingerprint` and the staged `build-fingerprint`
  file (the installer's file list includes it).
- 002 before 003: 003's refusal text and `HERDR_KEEP` path rely on `run.rs` already rendering the
  template. 003 only adds the opt-out flag and its pass-through.
- 004 needs only the file format of `build-fingerprint` (fixed in the proposal, section 1), not
  code from 001-003.
- 005 needs 004 (`launch_record.rs`, `Started`, the adopt arm).
- 006 needs 005 (`DaemonInfo.restart_advised` and the `Event::DaemonStatus` it rides).
- 007 needs 004 (launch record read for the running build). It also edits
  `crates/keitora-live/src/host.rs`, as 005 does, so it follows 006 in the default order.
- 008 last: the text describes what shipped.

Parallel-safe pairs (disjoint files): stages 001-003 (only `tools/keitora-bundle`,
`packaging/nsis`, scripts, `release.yml`) and stage 004 (only `crates/keitora-live` plus
`Cargo.toml`/`Cargo.lock` for `sha2`) touch different files, so the bundle track and the live
track may run in parallel if two implementers are available; commit `Cargo.lock` changes in 004
only and rebase the other track onto it. Within a track nothing is parallel. 005, 006, 007 and
008 are not parallel with anything (shared `host.rs`, banners, `keitora-app`). Default:
sequential in the numbered order.

## Test rigor

- Every stage with new Rust logic ships `#[cfg(test)]` tests in the **same commit** as the logic
  (AGENTS.md). Each stage file names the tests it owns, by the proposal's names; they are the
  minimum.
- Per stage: `cargo test -p <touched crates>` and
  `cargo clippy -p <touched crates> --all-targets -- -D warnings` must pass before the commit.
  Run clippy again after any rebase.
- Stages that touch `cfg(unix)` or `cfg(target_os = "macos")` code (004, 005, 007) also run, from
  the repo root:
  `pwsh scripts/cross-check.ps1 -Target linux -Clippy` and
  `pwsh scripts/cross-check.ps1 -Target macos -Clippy`
  (the script type-checks the whole workspace with `--all-targets`; it needs only
  `rustup target add`, which it runs itself). The `mac_tests.rs` module is `cfg(all(test, unix))`
  and runs on Linux CI; the cross-check only compiles it here, so write those tests with extra
  care.
- Stages that change a type shared across crates (005, 007) also run `cargo build --workspace`.
- Full `cargo test --workspace` and `yarn test` once at the end of stage 008.
- Before each commit: `git grep -nE '#[0-9]{3,4}' -- <changed files>` and
  `git log -1 --format=%B | grep -E '#[0-9]'` must both be empty. Also check no "Stage N" or
  `plans/` paths appear in source, comments or commit text.

## Environment rules (every cargo/test/build run)

- Set `TMP` and `TEMP` to `D:\scratch\0277-tmp` (create it) for every cargo and test run. Never
  delete anything in C:'s `%TEMP%`; empty your scratch dir by exact path only.
- Strip every `HERDR_*` variable (and any scratch `XDG_*`) from the environment before any build
  or test run: the shells sit inside a live herdr pane and inherit them.
- Tests must never touch the running real keitora-herdr server, the live home
  (`%LOCALAPPDATA%\com.keitora.dispatch`), the live registry or `%APPDATA%\keitora`. Use fakes,
  temp dirs and the existing `Fake` ops. Never run the app on the real home; smoke only on a Test
  home (`pwsh scripts/test-home.ps1`).
- Tests never copy system binaries (`cmd.exe` etc.) or run CLI-named fakes with `/D /C` args.
- Never kill keitora or keitora-herdr processes by image name; only by a PID you started.
- The pre-commit hook runs cargo checks: let it run, never `--no-verify`. Edit and stage, then
  commit.
- After each stage, update `WORKFLOW_STATE.json` (repo root, gitignored) under
  `implementation_progress`: `current_stage`, `completed_stages` (append `"NNN-name"`),
  `failed_stages`.

## Commit rules

- Plain Conventional Commits, `type(scope): description`. No task or plan identifiers anywhere
  (no `#NNN`, no "Stage N", no `plans/...` paths) in code, comments or commit messages.
- Placeholder names only in fixtures and examples (AGENTS.md table).
- Each commit ends with a blank line and
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never push.

## Owed to a human (Testing stage, not implementation)

- macOS: one real update between two builds with the **same** fingerprint. Check the server PID
  is unchanged and the new app adopts it (the proposal's Risks, "macOS swap, unverified").
- Windows: an install over a running server on a Test home, twice: same build (server PID
  survives, `herdr\` untouched) and changed build (server stopped, `herdr\` replaced). This also
  confirms the assumption that `--stop-managed-server` works from the installed exe with the app
  closed, via an in-app update where the build changed.
- Windows: a sidecar-less installer built with `--no-sidecar` over a working install leaves
  `herdr\` and the server alone.
- Restart strip on an adopted server with a changed `config.toml`: shows once, Restart confirms
  through the Settings path, dismiss hides for the run.

## What stops the line

Stop and report (do not improvise) if: a stage needs something the environment rules forbid; a
proposal statement is contradicted by the source in a way that changes a Decision; a validation
fails twice for the same reason; a line number in the proposal has moved (search by the named
function or item instead, and carry on).
