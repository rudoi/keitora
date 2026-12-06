# Architecture

How Keitora is put together today: the crates, the seam the views talk through, how a run is
told where its data lives, and how releases reach installed copies. The words in **bold** are
defined in [GLOSSARY.md](../GLOSSARY.md); the decisions behind them are in [adr/](adr/).

## 1. What Keitora is

Keitora is a desktop workspace for running coding agents across many git worktrees. Each agent
lives in a **Session**: a terminal on a **herdr server** (Keitora's own build, keitora-herdr) that
outlives the app. The app is one native window drawn with GPUI: the **Rail**, the board, and the
selected lane's terminal, which Keitora renders itself from the Pane's **Byte stream**.

## 2. Crate map

```
crates/
  keitora-app/          the app: lib (`boot`, `config`, and the `harness` facade in a perf or
                        screenshot build) + the thin `keitora-app` bin; window, views, store,
                        view logic, assets
  keitora-surfaces/     the Surface traits, the Keitora handle and its events, the wire types,
                        the seam rules; the contract suites and World behind `contract`
  keitora-live/         every Surface over a home: sessions, the herdr server module, flows,
                        poll, status, the first-run migration
  keitora-demo/         the Demo world (`Demo`): in memory, loaded from JSON scenarios
  keitora-terminal/     the pane source seam, pane status, prompt chrome, themes, file drops
                        (no process spawning)
  keitora-term/         the terminal model, the keitora-herdr byte-stream client, keys, paste,
                        selection, links (tagged term-vX.Y.Z)
  keitora-probe-counters/
                        the perf counters, histograms, stamps and Tracy zones (a std-only leaf)
  keitora-core/         domain logic with no UI: registry, worktrees, sessions, status,
                        transfer, diff, deps, agent updates; `run` (Run settings)
  keitora-tasks/        the task store, registry and config resolution, `rules`
  keitora-cli/          the `keitora` CLI (its bin package is `keitora`)
  keitora-updater/      the self-updater (GitHub's latest release, Tauri-compatible signatures)
tools/
  keitora-bundle/       the installer and packager, plus the frozen Tauri-updater oracle
                        (`tests/tauri_updater.rs`)
  keitora-harness/      the `keitora-harness` bin (demo, screenshot, perf, smoke runs over the
                        keitora-app lib) and the perf fork (a private keitora-herdr server)
  keitora-probe/        the perf measurement core: key injector, typing state machine,
                        scrubbed results writer
  keitora-perf/         the perf regression gate and `baselines.json`
  keitora-test-home/    lib + bin: seed a Test home, install Fake agents, the rails, the Run
                        settings of a run on it
  keitora-fake-agents/  the Fake agent CLIs (claude, codex, agy, npm), one bin
vendor/                 GPUI and its component crates, vendored (built through [patch.crates-io])
patches/                the patch sets the vendored copies carry, and apply.ps1
packaging/              icons, the NSIS installer script, packaging/README.md
```

Dependency direction (only `[dependencies]`; dev-dependencies may reach further):

- `keitora-app` → `keitora-surfaces` for everything its views call. It also links
  `keitora-demo` and `keitora-live`, but only `boot` names them: it builds one world, takes its
  `Keitora` handle and hands that to the views.
- `keitora-live` → `keitora-core`, `keitora-tasks`, `keitora-terminal`, `keitora-term`,
  `keitora-surfaces`.
- `keitora-demo` → `keitora-surfaces`, `keitora-tasks`, `keitora-core`.
- `keitora-surfaces` → `keitora-terminal`, `keitora-term`, `keitora-tasks`. The terminal crate
  never depends on the surfaces.
- `keitora-terminal` → `keitora-term`. `keitora-term` → `keitora-probe-counters` only.
- `keitora-core` → `keitora-tasks`. Neither knows anything of the UI.
- `keitora-cli` → `keitora-tasks` only, so the CLI and the app agree on task rules.
- The tools sit on top: the harness on the app lib, the test home on core, tasks and surfaces
  (never on `keitora-live`, so live's own tests can use it).

GPUI is a dependency, not a crate of ours: `vendor/` holds the copies, `patches/` the changes
they carry, and the workspace `Cargo.toml` points `[patch.crates-io]` at them (ADR 0003).

## 3. The Surface seam and the Keitora handle

Views never call Keitora's backend directly. They go through **Surfaces**, one trait per thing
acted on, in `crates/keitora-surfaces/src/surface/` (the updater's lives in `updates.rs`):

| Surface | What it covers |
|---|---|
| `Sessions` | lanes and their panes, launch/restart/terminate, drive and transfer, the server's state and recovery |
| `Tasks` | the board: tasks, claims, dispatch |
| `Projects` | the registry: projects, worktrees, the active project, order |
| `Diff` | a worktree's diff and its Diff base |
| `Settings` | the settings drawer, deps install and upgrade |
| `AgentUpdates` | the agent CLIs' versions and update panes |
| `Updates` | the app's own updater |
| `Perf` | the perf overlay's samples (one lease per watcher) |

The **Keitora handle** (`keitora_surfaces::Keitora`, `keitora.rs`) bundles one world's Surfaces
as `Arc<dyn …>` fields plus its single event stream. It is cheap to clone. A view takes only the
Surfaces it uses: a dialog that adds a project holds an `Arc<dyn Projects>`; a view that follows
events (the board, the banners, the perf overlay) takes the handle or the parts plus an event
receiver.

Two worlds implement every Surface:

- `keitora_live::Live`: every Surface on one executor (`real/exec.rs`, the Diff Surface a struct over it), acting on
  the home the Run settings name. `Live::open` builds it; `.keitora(updates)` gives the handle.
- `keitora_demo::Demo`, the **Demo world**: in-memory state and scripted timing, for the demo
  run, screenshots, perf baselines and UI tests. `Demo::keitora()` gives the handle.

Rules live once. Store refusals (claim, assign, release, done, worktree names) are in
`keitora_tasks::rules`, which the task store and the Demo both call; seam refusals and the
dispatch gate are in `keitora_surfaces::rules`. The Demo holds no rule of its own.

The **Contract suite** (`keitora-surfaces/src/contract/`, feature `contract`) has one module and
one macro per Surface. The Demo runs every case; `keitora-live` runs them over a Test home (its
lib tests and `tests/live_canary.rs`); the release updater runs the updates cases.

## 4. Run settings

`keitora_core::run::RunSettings` is everything a run is told when it starts: the Keitora home,
the registry's config folder, the data folder, the herdr binary and server home, the user's
profile with Claude's config folder and Codex's home, how agent CLIs are found, where pane env
comes from (`PaneEnv`), how long the server lives (`ServerLife`) and a few knobs. A Demo run has
no homes at all.

- They are resolved once, in `main` (`run::resolve`), from flags (`--home ROOT` or one flag per
  path), then the environment, then the OS folders. Nothing below `main` reads the environment:
  the root `clippy.toml` bans `std::env::var` and the `dirs` folders outside the crates that are
  their own process, and `crates/keitora-live/clippy.toml` bans the helpers that resolve the
  registry or a home from the process.
- An uninstalled build (`cargo run`, the harness) must be given its homes. Defaulting to the
  user's real ones is refused (`RunError::NeedsHome`). Only the installed app uses the real home
  by default.
- In a test build, a home that is or holds one of the user's real homes is refused
  (`RunError::RealHome`), and `keitora-tasks` keeps its compile-time live-path guard. Tests can
  not reach the user's registry by accident.

There is no sandbox mode and no capability tier: isolating a run means passing different Run
settings (ADR 0004).

## 5. Test homes and Fake agents

A **Test home** is a throwaway Keitora home under one root:

```
<root>/home     Keitora home (status.db, hook log)
<root>/config   the registry's config folder
<root>/data     the data folder (state files, transfers)
<root>/user     the user profile the agents see
<root>/bin      the Fake agents, the only agent CLIs a run on it discovers
<root>/herdr    the herdr server's home
<root>/tmp      scratch space
```

`tools/keitora-test-home` seeds it from a `World` (placeholder git projects with their own
registry), installs the **Fake agents** (`tools/keitora-fake-agents`) into `bin`, and builds the
command line and environment of a run on it: `--home <root>`, plus the agent CLIs' env
(`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, the profile) set on the process it starts. Its rails refuse a
root that overlaps the user's real homes; they run in test code only.

`scripts/test-home.ps1` is the hand-held way in: it builds or resets the Test home and, with
`-Launch app` or `-Launch harness`, starts that exe on it and prints its PID. Fake agents go
through the same launch path as real ones. Only test code knows a home is a Test home.

## 6. The herdr server and Sessions

A home has one herdr server: `keitora_live::server` (`lifecycle.rs`). By default it is detached
(`ServerLife::Detached`): it outlives the app, and the next run adopts it after checking it owns
it (the process at its endpoint runs the bundled build; on Windows its markers name it too). A
server that fails a check is never adopted. A test launcher can ask for `KillOnClose` instead, which never adopts and ends
with the run. The installer stops the home's server before it replaces the bundled herdr
(`server/installed.rs`, the app's `--stop-managed-server`).

On a Mac the endpoints are two sockets in the server's private home (`server/mac/`). A server is
the home's own only when both sockets lead to one process of this user that runs the bundled build,
by its path and by the very file. That process is named by its PID and start time together, and
both are read again before it is stopped or ended. The start record (`server-start.json`) can only
refuse a start; it never proves ownership. Anything that can't be read counts as a refusal, and
Keitora never deletes a socket file or signals a process group.

Every call to the server is typed and allowlisted (`server/herdr.rs`, `owned.rs`), and the gate
(`server/gate.rs`) checks a lane's pane before it is made. A **Session** is linked to its Pane by
id; the sessions module (`keitora-live/src/sessions/`) launches, restarts and terminates them,
and keeps which conversation a lane resumes in `resume.db` in the server's home. After a restart
of the app, the panes are still there: the server kept them, and the next run takes them back.
When the server itself goes away, the recovery machine (`sessions/recovery.rs`) brings it back
and resumes the lanes, one at a time.

The terminal is drawn by the app: `keitora-term` reads the Pane's Byte stream and Snapshot
and keeps the terminal model the views render; `keitora-terminal` is the pane crate on top of it
(ADR 0001).

## 7. The harness

`keitora-harness` (`tools/keitora-harness`) is every run that is not the shipping app, over the
`keitora-app` lib:

- `demo` (also the run with no command): the app over the Demo world, persisting nothing;
- `screenshot`: render offscreen to a PNG (feature `screenshot`);
- `perf startup|live|drag|board|diff|typing`: measure a scripted run (feature `perf`);
- `smoke` and `session-smoke`: drive lanes and account for every pane (feature `perf`;
  `session-smoke` runs on the home `--home` names).

The shipping `keitora-app` has none of these subcommands and neither feature. The perf gate is
`tools/keitora-perf`: `pwsh scripts/perf.ps1` builds the harness with `perf`, reruns every
baseline and fails on a regression against `tools/keitora-perf/baselines.json`.

## 8. Release and updates

There is one identity: app id `com.keitora.dispatch`, named "Keitora", installed per user in
`%LOCALAPPDATA%\Keitora` as `keitora-app.exe`, the same exe name the Tauri app had, so pins and
the uninstall key carry over.

- `yarn release` bumps `crates/keitora-app/Cargo.toml`, commits, tags `v<version>` and pushes.
- The tag runs `.github/workflows/release.yml` on Windows and on Mac (Apple silicon). It builds
  keitora-herdr from the pinned fork for each (`sidecar`, `sidecar-macos`), bundles with
  `keitora-bundle` and signs (`windows-release`, `macos-release`; the Mac app is also notarized).
  It publishes five files: `Keitora_<v>_x64-setup.exe` and its `.sig`, `Keitora_<v>_aarch64.dmg`,
  and `Keitora.app.tar.gz` and its `.sig`. It publishes only when both platforms built.
- Runs that aren't a tag build both platforms unsigned (`windows-build`, `macos-build`) and
  publish nothing.
- The updater (`keitora-updater`) reads GitHub's latest `v*` release of `rudoi/keitora`
  (`LATEST_RELEASE_URL`) and verifies against the committed updater key.
- Installed Tauri copies find and install the same release. That is proved by the frozen oracle
  in `tools/keitora-bundle/tests/tauri_updater.rs` (ADR 0002).
- Linux CI compiles and runs the unit tests; there is no Linux release.

`pwsh scripts/bundle.ps1` builds the installer locally (into `target/keitora-bundle/<version>/`);
[packaging/README.md](../packaging/README.md) has the details.

## 9. Decisions

- [0001](adr/0001-keitora-renders-pane-output-over-its-own-herdr-build.md): Keitora renders Pane
  output itself, over its own herdr build.
- [0002](adr/0002-gpui-preview-identity-and-update-channel.md): identity and update channel
  (amended: one identity, the cutover path is the release path).
- [0003](adr/0003-vendored-patch-sets-for-upstream-deps.md): upstream changes as vendored patch
  sets (amended: paths).
- [0004](adr/0004-isolation-is-run-settings.md): isolation is Run settings; no sandbox mode.
- [0005](adr/0005-gpui-backend-seam-and-slices.md): one backend seam, extracted in slices
  (superseded by the Surfaces above).

## 10. Where to start

- **Add a Surface method.** Add it to the trait in `crates/keitora-surfaces/src/surface/`, a
  contract case in `src/contract/`, then implement it in `crates/keitora-live/src/real/surface/` and
  `crates/keitora-demo/src/mock/surface/`. If it refuses anything, put the rule in
  `keitora_surfaces::rules` (or `keitora_tasks::rules` for the store) and call it from both.
- **Add a view.** Put it under `crates/keitora-app/src/`, give it only the Surfaces it calls, and
  test it over `Demo::keitora()`. Screenshot it with `keitora-harness screenshot`.
- **Add a Test home scenario.** Extend the `World` the Test home is seeded from
  (`crates/keitora-surfaces/src/world.rs`) or seed more in a test, and run the live side through
  `TestHome::temp`. Check it by hand with `pwsh scripts/test-home.ps1 -Reset -Launch app`.
