# 08 Harness binary (W9)

## Goal

Move harness modes (demo, perf, smoke, screenshot, scripted, pane-demo) out of the shipping CLI into `tools/keitora-harness`, built over the `keitora-app` lib (D11: move harness modes out of the shipping CLI). The shipping bin keeps only user-facing flags.

## Context

| # | Question | Decision |
|---|---|---|
| D11 | Extra depth in this PR | Split the model crate. Split `Backend` by Surface. Turn view orchestration into intents on the store. Move harness modes out of the shipping CLI. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R4 | **Uninstalled builds don't default to the real home.** `RunSettings` uses the user's real home by default only when the build is installed (release + bundled herdr, today's `installed()`). A dev or harness run must be given its home: `--home`/env, or `scripts/test-home.ps1`. | Today `cargo run` can never reach live data (`gpui/app/src/real_projects.rs:9-10`). Dropping sign-offs (D2) without this rule would make any `cargo run -p keitora-app` open the user's registry and start panes in their worktrees, which is the "lanes touching the live herdr" incident class. This is a rule about defaults, not a mode: an installed build, or any build given explicit settings, behaves identically. |
| R9 | **All server code moves into `keitora-live::server`.** That covers spawn, Job, pipe/marker ownership, adopt-or-own, the live gate (incl. #234), typed verbs, agent vet and launch grammar, and the structural single-`Command::new` test. `keitora-terminal` keeps the terminal model, render state, source traits, the pane-attach protocol, paste, and pure pane logic, and has zero `Command::new`. The perf fork (`isolated/`) and `scratch` move to the harness. | Today three owners live in `keitora-terminal` (`managed.rs`, `sandbox_server.rs`, `isolated/`). The backend reaches into `sandbox_server` from about 10 sites (`guard.rs:36-46`, `launch.rs:24`, `real.rs:97,719`, `sessions/*`). |
| R18 | **Env var renames apply only to vars that Keitora's own crates read.** Knobs read inside vendored or patched GPUI (`KEITORA_GPUI_VSYNC`, `_DEVICES`, and the a11y replay knob if it is read there) keep their names, so the patch sets don't drift. `KEITORA_GPUI_A11Y` → `KEITORA_A11Y_REPLAY` only if Keitora reads it, because `KEITORA_A11Y` is already the kill switch. A clippy `disallowed-methods` rule on `std::env::var`/`var_os` outside `main`/`run` enforces "nothing reads env below main" in the app crates. | Release/identity check §5. Vendored readers: `gpui/vendor/gpui-pre-windows/src/{early_devices,frame_demand}.rs` and others. |

Related: R4 (a dev or harness run must be given its home) and R9 (the perf fork `isolated/` and `scratch` move to the harness).

## Design

W9 runs at step 13 of the order, after the package renames (W10b) and Surfaces (W6). Names below are the final ones: package `keitora-app` at `crates/keitora-app`, `keitora-live`, `keitora-demo`, `keitora-surfaces`, `keitora-perf` at `tools/keitora-perf`. Today's names, for finding the code: `keitora-gpui` (`gpui/app`), `keitora-ui-backend`, `keitora-ui-backend-mock`, `keitora-gpui-perf`. Symbols are given with today's line numbers as a hint only.

### Targets

- `crates/keitora-app`: `[lib] name = "keitora_app"` (`src/lib.rs`) and `[[bin]] name = "keitora-app"` (`src/main.rs`). The bin is a thin shell: it parses the shipping flags, resolves `RunSettings` (01), calls `keitora_app::run_app`.
- `tools/keitora-harness`: `[[bin]] name = "keitora-harness"`, `publish = false`, a workspace member. Dependencies: `keitora-app` (lib), `keitora-core`, `keitora-terminal`, `keitora-live` (session-smoke), `keitora-demo`, `keitora-surfaces`, `clap`, `serde_json`, `gpui-kit`, `futures`, `windows-sys` (as the app's perf feature needs it). Dev-dependencies: `gpui` and `gpui-kit` with `test-support`, `tempfile`, `keitora-test-home`, and `keitora-tasks` with `live-path-guard` (03). `#![allow(clippy::disallowed_methods)]` at its root (01: it is its own process and scrubs reports with `USERNAME`/`COMPUTERNAME`).
- Both bins call `keitora_tasks::allow_live_paths()` first thing; the harness does so only after it has resolved its `RunSettings` successfully (03's rails run in `keitora-test-home`, which launches it).

### Features: what actually moves

The `perf` and `screenshot` cfg gates are inside the view code of `keitora-app` (`#[cfg(any(test, feature = "perf"))]` in `focus/`, `rail.rs`, `board/`, `diff/`, `counters.rs`, `startup_phases.rs` and more, about 150 sites), so the features must stay **declared** on `keitora-app`: `perf = ["windows-sys/Win32_Graphics_Dwm", "windows-sys/Win32_System_Performance"]` and `screenshot = ["gpui-kit/test-support", "dep:image"]`. What moves is who turns them on. The shipping bin and the installer never enable them; only the harness does:

```toml
# tools/keitora-harness/Cargo.toml
[features]
default = []
perf = ["keitora-app/perf"]
screenshot = ["keitora-app/screenshot"]
```
`default` is empty on purpose: the perf gate measures a `--features perf` release build without the screenshot feature (which brings GPUI's test support). Without a feature the matching subcommands exist and exit 2 with `keitora-harness: <command> needs a build with --features <name>` (the message `main.rs` prints today for `screenshot`). `perf` covers `perf <kind>`, `smoke` and `session-smoke`.

### What leaves the shipping CLI (`gpui/app/src/cli.rs`, `main.rs`)

Moves to `tools/keitora-harness/src/cli.rs` (clap), by symbol:
- Subcommands: `Command::{Screenshot, Perf, Smoke, SessionSmoke}` and, from the plain-run shape, a new `demo` subcommand: today's no-argument, mock-data run (what `keitora-gpui` does without `--live` or `sandbox`). `Command::Live` and `Command::Sandbox` are not moved: W2 deletes them.
- Args structs: `ScreenshotArgs`, `PerfKind`, `PerfArgs`, `DrivenArgs`, `PerfStartupArgs`, `PerfLiveArgs`, `PerfTypingArgs`, `SmokeArgs`, `SessionSmokeArgs`; `LookArgs`' demo-only flags (`--scenario`, `--tick-ms`, `--expanded`, `--hints`, `--width`, `--height`); `TermArgs` stays shared (see below).
- Enums and types: `Run`, `Measure`, `InjectorChoice`, `PaneDemo`, `BoardDemo`, `DiffDemo`, `DialogDemo`, `ToastDemo`, `PulsePose`, `SettingsDemo`, `DrivenTerminals`, `AnyTerminals`, `SCRATCH_REMOVED`'s check; the parsers `smoke_lane`, `group_lane`, `ranged` uses, `tick_ms`; consts `DEFAULT_TICK_MS`, `DEFAULT_SECONDS`, `DEFAULT_KEYS`, `DEFAULT_RUNS`, `MAX_LOAD_PANES`; `Options` fields `run`, `scenario`, `tick_ms`, `expanded`, `hints`, `width`, `height`, `keys`, `runs`, `injector`, `perf_out`, `load_panes`, `smoke_lane`, the demo and pose fields; the `measures()`, `measuring()`, `focus_drive()`, `session_smoke()`, `screenshot()` helpers; and the tests of those flags (`cli.rs` `mod tests`: a test moves with the flag it parses; a test of a flag combination in `check` splits by whether the combination can occur in the shipping CLI).
- `Demo`, `DemoSurface`, `DemoVariant` (and `Demo::parse`) do **not** move to the harness's cli: they go with `demo.rs`, which stays in the lib (see "Stays in the lib").

Stays in the shipping CLI (the bin's `src/cli.rs`): `Cli { run: RunArgs, stop_managed_server }` where `RunArgs` flattens 01's run-settings flags and these app flags: `--view`, `--diff`, `--theme`, `--reduced-motion`, `--terminal-theme`, `--font-size`, `--present`, `--updater`, `--update-url`, `--update-dry-run`. Plus `--stop-managed-server [--herdr-bin PATH]` (the installer's call). There is no "open project" argument today and none is added. The shipping CLI has no subcommands (`args_conflicts_with_subcommands` goes away). Its terminals are always the managed server (04), so `--terminals` and `--herdr-patched-bin` leave it (the alias 01 keeps is removed here).

Shared between the bins, in the lib (`keitora_app::config`): `AppConfig`, `ViewChoice`, `UpdaterChoice`, `PresentMode`, the window consts `RAIL_WIDTH`, `DEFAULT_HEIGHT`, `FOCUS_WIDTH`, `FOCUS_HEIGHT`, and a clap `RunFlags` (derive `clap::Args`) holding 01's run-settings flags with `fn into_run_args(self, installed: bool) -> keitora_core::run::RunArgs`. Both CLIs flatten `RunFlags` and `AppFlags` (the app flags above); the harness adds its own.

The harness CLI:
```text
keitora-harness demo [--scenario S] [--tick-ms N] [--terminals mock|isolated-patched] [--herdr-patched-bin F] [APP] [LOOK] [TERM] [UPDATER]
keitora-harness screenshot OUT [--home ROOT] [--view ..] [--diff WT [--diff-demo ..]] [--drag-demo] [--pane-demo ..]
        [--board-demo ..] [--dialog-demo ..] [--toast-demo ..] [--settings-demo ..] [--demo surface:variant]
        [--pulse-pose peak|rest] [--marquee-pose 0.5 --marquee-lane group/lane]
keitora-harness perf startup [--all-surfaces] | live [--seconds 10] | drag | board | diff | typing [--terminals mock|isolated-patched]
        [--keys 500] [--runs 3] [--injector hires|gpui] [--load-panes 3] [--view ..] [--perf-out f.json]
keitora-harness smoke [--terminals mock|isolated-patched] [--perf-out f.json]
keitora-harness session-smoke --home ROOT --lane group/lane [--perf-out f.json]
```
`screenshot --sandbox DIR` becomes `--home ROOT`; `session-smoke --sandbox DIR [--real-account] | --live-home --lane` becomes `--home ROOT --lane` (`--real-account` and `--live-home` die with W2/D5). Demo, screenshot without `--home`, and perf over scenarios use `RunSettings::demo()` (01): no homes, nothing persisted, no single-instance lock. `screenshot --home`, `session-smoke` and `perf live` over a home use `RunFlags`; an uninstalled harness without `--home` gets `RunError::NeedsHome` (R4). `--herdr-patched-bin` stays a harness flag (the perf fork binary, which the perf runner forwards).

### Modules that move

From `crates/keitora-app/src/` to `tools/keitora-harness/src/` (`git mv`, one commit with no edits beyond imports):

| Module | Why it moves |
|---|---|
| `perf.rs` (drag perf, `emit_report`, `frame_stats`, `refresh_interval`) | harness runner |
| `live_perf.rs` (`PerfRun`, `startup` and `live` suites, `memory_json`, `ms_f`) | harness runner |
| `board_perf.rs`, `diff_perf.rs` | harness runners |
| `screenshot.rs` (`Shot`, `capture`, `exit_code`) and its tests | harness runner |
| `scripted.rs` (pointer scripts: `input_move`, `lift`, `drag_to`) | used only by the runners |
| `platform_frames.rs` | reports only; `main.rs`'s `platform_frames::record(cx)` becomes `Scenario::init` |
| `focus/drive.rs` (typing run and `smoke`; the whole file is `cfg(perf)`) | harness runner |
| `focus/session_smoke.rs` | harness runner (over a Test home) |
| `focus/isolated.rs`: `PatchedBoot`, `PatchedRun`, `start` (the perf fork boot) | perf fork; the generic server handle in the same file (`IsolatedHandle`, `IsolatedRun`, `IsolatedBoot`, `IsolatedReport`, `Exited`) is shared with `focus/managed.rs` and stays in the lib (04 renames it) |
| `focus/sandbox.rs` | deleted in W2, not moved |

From `keitora-terminal` (R9, narrowed; see Singletonize notes): the perf fork only. `isolated/session.rs` (`PatchedSession`, `default_fork_bin`, `check_patched_bin`, `fork_server_vars`, `pane_diff`, `ledger_open`), `isolated/guards.rs` (`Guards`, `IsolatedServer`, `IsolatedRunner`, `Timing`, `LivePaths`, the start and teardown reports), `perf/` (`inject.rs`, `typing.rs`, `scrub.rs`), and the helpers in `isolated/rules.rs` and `isolated/target.rs` that only the guards use: `is_run_id`, `new_run_id`, `names_run`, `descends_from`, `IsolatedBuild`, `LiveIdentity`, `identity_changes`, `Snapshot`/`take_snapshot`/`diff_snapshots`, `SharedState`/`shared_state_changes`, `content_hash`, `isolated_evidence`, `live_leaks`, `check_server_vars`, `isolated_env`, `PERF_DIR`, `RUN_PREFIX` (the commit confirms each with the compiler: whatever `managed.rs`, `sandbox_server.rs`, `live_gate.rs` or `live_fake.rs` still use stays and goes to `keitora-live::server` in W4). `scratch.rs` and `source/scratch.rs` **stay**: they are the production pane lifecycle (`ScratchSource`, `OwnedPort`, `SCRATCH_CAP`, the ledger; `managed.rs`, `allow.rs`, `clip_image.rs` and `focus/mod.rs` use them), only misnamed. `keitora-terminal` loses its `perf` module and the fork-only half of `isolated`; its structural zero-`Command::new` test (R9) must still pass afterwards.

Stays in the lib (hooks the runners call; none is public except through the facade below): `counters.rs`, `startup_phases.rs`, `focus/frame_trace.rs` (`pane.rs` uses `DrawStamps`/`dwm_clock`), every `#[cfg(any(test, feature = "perf"))]` and `...feature = "screenshot"` hook in `focus/`, `rail.rs`, `board/`, `diff/`, `drag.rs`, `toast.rs`, `motion.rs` and so on, `perf_overlay.rs` and `perf_lease.rs` (the user-facing overlay), and `demo.rs` with `focus/tests/demos.rs` (the `--demo surface:variant` poses drive private shell state and their test uses the shell's private test rig `focus/tests.rs::Rig`; the harness only selects a pose).

### The lib's public surface

`crates/keitora-app/src/lib.rs` declares every current module as a private `mod`, plus exactly these `pub mod`s (a test, `the_app_lib_exposes_only_boot_config_and_the_harness_facade`, scans `lib.rs` for `pub mod` lines and compares them with this list):

1. `config`: `AppConfig`, `ViewChoice`, `UpdaterChoice`, `PresentMode`, the window consts, `RunFlags`, `AppFlags`.
2. `boot`: the entry point and the hooks:
```rust
pub fn run_app(settings: Arc<RunSettings>, config: AppConfig, backend: AppBackend,
               scenario: Option<Box<dyn Scenario>>) -> i32;      // today's body of `main()` after parsing; returns the exit code
pub enum AppBackend { Home(Keitora /* 05: the Surfaces handle over the home */), Demo(Arc<DemoWorld>) }
pub struct AppConfig { view, diff, theme, reduced_motion, terminal_theme, font_size, present,
                       updater, update_url, update_dry_run, window: WindowPlan, persist: Persist }
pub struct WindowPlan { size: Option<(f32, f32)>, shown: bool /* false: offscreen */, hints: bool,
                        expanded: Option<Vec<String>>, tick_ms: u64 }
pub enum Persist { Normal, None }                                // the harness always passes None
pub trait Scenario {
    fn init(&self, cx: &mut App) {}                              // right after the platform exists (platform_frames::record)
    fn ticks(&self) -> TickPolicy { TickPolicy::Normal }          // Normal | Off (board perf) | Custom (live perf drives its own ticker)
    fn static_look(&self) -> bool { false }                       // screenshots draw the static look; replaces `opts.screenshot().is_some()` in the motion and opener setup
    fn measures_startup(&self) -> bool { false }                  // `shell::Options::measures_startup`
    fn start(&self, ctx: ScenarioCtx, cx: &mut App);              // after the window opens: the runner's `start`/`capture`
    fn exit_code(&self) -> i32 { 0 }                              // `screenshot::exit_code`, `drive::failed`, `session_smoke::failed`
}
pub struct ScenarioCtx { pub window: AnyWindowHandle, pub rail: Entity<RailView>, pub shell: Option<Entity<FocusShell>>,
                         pub demo: Option<Arc<DemoWorld>>, pub ticker: Option<TickerHandle>,
                         pub keitora: Option<Keitora>, pub pane_source: Option<..>, pub host: Option<..> } // what `main()` hands `perf::start`, `board_perf::start`, `diff_perf::start`, `live_perf::start`, `drive::start_smoke`, `session_smoke::start`, `screenshot::capture` today
```
Every `opts.measuring(..)` / `opts.screenshot()` branch in `main()` (the sites at `main.rs` around the ticker choice, `platform_frames::record`, the offscreen window, the held pose, the `screenshot::Shot` build, the five `start` calls and `exit_code`) becomes a `Scenario` method or `ScenarioCtx` field; the lib never names a harness type. The session-smoke fields (`pane_source`, `host`) are the home's session map and host that `main()` builds today for the smoke only.
3. `harness`, gated `#[cfg(any(feature = "perf", feature = "screenshot"))]`: a facade of `pub use` lines, nothing else. Exactly what the moved modules import from the lib today (derived from their `crate::` paths): `drag::{AUTOSCROLL_ZONE, NUDGE, scripted_path}`, `rail::{RailView, remove_confirm}`, `board::{BoardView, drop::{DropGeometry, Rect}}`, `focus::{FocusShell, View, pane::TerminalPane, frame_trace::{DrawStamps, FrameTrace, dwm_clock}}`, `diff::DiffView`, `motion::{Pulses, pulses, HeldPulse}`, `counters::{group_renders, rail_renders, notifications_posted}`, `startup_phases::{stamp, Stamped}`, `store::{initial_reads, RailStore, load_all, route_event, Read, Update}`, `toast::{Region, Toast, Handlers, layer, show_with}`, `dialog::{confirm, quit}`, `deps_ctl::fixtures::{section, too_old}`, `ids::{ADD_PROJECT_CHOOSE, INSPECTOR_EDIT}`, `settings::SettingsScroll`, `pane_overlay_store::store`, `updates` (only what `demo.rs` and the runners use), and `demo::{Demo, DemoSurface, DemoVariant, seed, act, advance, arrange, samples, sampler_ready, sample}`. A moved module that needs one more item gets a `pub use` here, never a `pub mod` on a view module. Fields and methods the runners call on `FocusShell`, `RailView`, `BoardView`, `DiffView` and `TerminalPane` are already `pub` inside their private modules (they are `pub fn` under the `perf`/`screenshot` cfg gates today); a method that is `pub(crate)` and called from a moved module becomes `pub` under the same cfg gate.

### Tests

- Move with their code: the `mod tests` of `cli.rs` (split as above), `screenshot.rs`, `focus/session_smoke.rs`, `focus/drive.rs`, `perf.rs`, `live_perf.rs`, `board_perf.rs`, `diff_perf.rs`. They keep their names.
- Stay: `focus/tests/perf.rs` (it tests the lib's perf hooks), `focus/tests/demos.rs` (tests `demo.rs`), `perf_overlay_tests.rs`.
- New, shipping: `the_shipping_cli_has_no_harness_subcommands` (parsing `screenshot x.png`, `perf drag`, `smoke` and `session-smoke` all fail), `the_shipping_cli_keeps_the_stop_managed_server_flag`, `the_shipping_cli_accepts_the_run_settings_flags`, `the_app_lib_exposes_only_boot_config_and_the_harness_facade`, `the_shipping_bin_enables_neither_the_perf_nor_the_screenshot_feature` (reads `crates/keitora-app/Cargo.toml` `[dependencies]`/`[features]` defaults and `scripts`/`tools/keitora-bundle` for any `--features keitora-app/`).
- New, harness: `a_harness_run_over_a_home_without_a_home_is_refused` (R4), `a_demo_run_resolves_demo_settings_and_persists_nothing`, `the_harness_demo_run_matches_the_old_plain_mock_run_flags`, `a_harness_built_without_the_screenshot_feature_refuses_screenshot`, `a_harness_built_without_the_perf_feature_refuses_perf_and_smoke`, `the_perf_runner_flags_are_all_accepted` (a table of every flag `tools/keitora-perf/src/suites.rs` forwards: `--all-surfaces`, `--expanded`, `--keys`, `--reduced-motion`, `--scenario`, `--seconds`, `--tick-ms`, `--view`, `--terminals`, `--herdr-patched-bin`, `--perf-out`).
- A Test-home smoke (not a unit test): `keitora-harness screenshot out.png --home <test root> --view rail` and `keitora-harness session-smoke --home <test root> --lane proj/main`, launched by `keitora-test-home` (03), never against the live home.

### Every script and CI line to update

All of these change in commit 3 (the harness crate), because that is the commit after which the perf features are enabled through the harness. The `ci.yml` and `ci-local.ps1` lines are mirrored (ci-local checks the mirror), so they change identically.

| File and line (today) | Change |
|---|---|
| `.github/workflows/ci.yml:96` `cargo clippy --workspace --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot --locked -- -D warnings` | `--features keitora-harness/perf,keitora-harness/screenshot` |
| `.github/workflows/ci.yml:97-102` comment ("every feature gate lives in the keitora-gpui bin ... `-p keitora-gpui` (or `--bin keitora-gpui`)") | rewrite: the gates live in `keitora-app`'s lib and the harness; keep the `--workspace` reasoning |
| `.github/workflows/ci.yml:104` `cargo test --workspace --bins --features keitora-gpui/perf,keitora-gpui/screenshot --locked` | `cargo test --workspace --lib --bins --features keitora-harness/perf,keitora-harness/screenshot --locked` (`--lib` is new: the app's tests live in its lib target now; without it the feature-gated tests silently stop running) |
| `.github/workflows/ci.yml:86-88` `cargo clippy --workspace --bins` ("shipping bins") | unchanged; it now also compiles the featureless harness, which proves the cfg gates |
| `.github/workflows/gpui-release-check.yml:51` `cargo build --release --locked -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf` | `cargo build --release --locked -p keitora-harness -p keitora-perf --features keitora-harness/perf` (`keitora-app` is dropped: the harness is the measured exe; building it too would put the perf hooks in a shipping-named exe) |
| `.github/workflows/gpui-release-check.yml:50,67` comments naming `scripts/gpui-perf.ps1`; `:71` `target/release/gpui-perf.exe`; `:96-97` cache globs (`target/release/keitora*`, `gpui-perf*`, `gpui_perf*`) | the script and bin names follow 09's renames; `keitora*` already matches `keitora-harness*`, the `gpui-perf*` globs change to the perf bin's new name |
| `scripts/ci-local.ps1:55,56` | mirror of ci.yml:96,104 (identical text) |
| `scripts/ci-local.ps1:61` | mirror of gpui-release-check.yml:51 |
| `scripts/ci-local.ps1:63,192` `target/release/gpui-perf.exe` | the perf bin's new name (09) |
| `scripts/ci-local.ps1:184-186` `Get-Process -Name 'keitora-gpui'` and its message | `keitora-harness`. Not `keitora-app`: a running real Keitora is fine for a perf run (`gpui/perf/README.md` says so), and the check exists because Windows cannot replace a running exe, which is now the harness |
| `scripts/gpui-perf.ps1:15-18` `Get-Process -Name 'keitora-gpui'` and the error text | `keitora-harness` (same reason) |
| `scripts/gpui-perf.ps1:31` `cargo build --release -j 4 -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf` | `cargo build --release -j 4 -p keitora-harness -p keitora-perf --features keitora-harness/perf` |
| `scripts/gpui-perf.ps1:35` `target/release/gpui-perf.exe` | the perf bin's new name (09) |
| `tools/keitora-perf/src/cli.rs:58` doc ("default target/release/keitora-gpui") | `keitora-harness` |
| `tools/keitora-perf/src/main.rs:79` `format!("target/release/keitora-gpui{}", ..)` | `target/release/keitora-harness{}` |
| `tools/keitora-perf/src/main.rs:441` `"app": "keitora-gpui"` | `"app": "keitora-harness"`; the commit greps `baselines.json` and the report readers for the `app` key and updates any consumer |
| `tools/keitora-perf/src/main.rs:74` `gpui/perf/Cargo.toml` existence check | `tools/keitora-perf/Cargo.toml` (09's W10a path move; listed so it is not missed) |
| `tools/keitora-perf/src/suites.rs` (`perf startup ...`, `perf live ...`, `perf typing --terminals ...`, `perf board ...`, `perf diff ...`) | unchanged: the harness keeps these subcommands and flags (`the_perf_runner_flags_are_all_accepted`) |
| `tools/keitora-perf/README.md` (was `gpui/perf/README.md`) lines 16, 25-26, 73, 112 (`keitora-gpui perf ...`, `-p keitora-gpui ... --features keitora-gpui/perf`) | rewrite to the harness commands; `docs`/`packaging` references to `keitora-gpui screenshot|smoke` (`gpui/packaging/README.md:107`, `gpui/dialogs.md:188`) are 11's wording pass |
| `Cargo.toml` workspace `members` | add `tools/keitora-harness` |

`scripts/gpui-sandbox.ps1` is 03's (`scripts/test-home.ps1`). `scripts/gpui-bundle.ps1` and the bundle crate build the shipping bin only and are unaffected.

### Commit boundaries

1. `refactor(app): make keitora-app a library with a thin bin`: `lib.rs`, `boot::run_app` holding today's `main()` body, the bin calling it, `config` (`AppConfig`, `ViewChoice`, ..., `RunFlags`), the `--lib --bins` CI change (`ci.yml:104`, `ci-local.ps1:56`) so the app's tests keep running. No behaviour change.
2. `refactor(app): run post-window scripted runs through a Scenario hook`: `Scenario`, `ScenarioCtx`, the five `start` calls and `exit_code` moved behind it, the in-lib runners implementing it. Still no moves.
3. `feat(harness): add keitora-harness with the demo, screenshot, perf and smoke runs`: the new crate, the module moves (table above), the `harness` facade, the harness CLI and its tests, the features, every CI, script and perf-runner line in the table.
4. `refactor(app): leave the harness subcommands out of the shipping CLI`: delete the moved enums and args from `crates/keitora-app/src/cli.rs`, the shipping CLI tests, the `Options` fields that only the harness used.
5. `refactor(terminal): move the perf fork into the harness`: the `isolated/` and `perf/` halves listed above, `focus/isolated.rs`'s `PatchedBoot`/`PatchedRun`, and the harness's use of them; `scratch` stays.

Each commit builds and runs the touched crates' tests; 3 also runs the harness tests with both features on Windows.

## Interfaces with other docs

- Needs [05-surfaces-and-demo.md](05-surfaces-and-demo.md): the Demo world (`keitora-demo`) for the demo mode.
- Needs [04-server-and-sessions.md](04-server-and-sessions.md): `session_smoke.rs` and the whole of `focus/drive.rs` (the file is entirely `cfg(perf)`) move to the harness. R9 is narrower than 04 reads it: only the perf-fork half of `keitora-terminal::isolated` (`session.rs`, `guards.rs` and the helpers only they use) and `perf/` move; the server-ownership primitives in `isolated/` (`Marker`, `PipeProbe`, `ProcessFacts`, `IsolationOs`, `RealOs`, `pipe_name`, `SocketPaths`, `IsolatedTarget`, `FORK_APP_DIR`, `is_herdr_image`, `client_socket_for`, `process_exit_waiter`) and `scratch.rs` / `source/scratch.rs` (the production pane lifecycle) stay, and go to `keitora-live::server` or stay in `keitora-terminal` per 04. In `focus/isolated.rs` only `PatchedBoot`/`PatchedRun`/`start` move; the generic server handle stays in the lib. 04 must not move those, and W9 lands after 04 has relocated the primitives (W4 is step 7, W9 step 13).
- Needs [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): `session-smoke --sandbox` moves to the harness there.
- Needs [01-run-settings.md](01-run-settings.md): `RunArgs`/`RunFlags`, `RunSettings::demo()` for demo, screenshot-without-home and perf runs, and `RunError::NeedsHome` for a harness run over a home with none given (R4). 01 keeps `--herdr-patched-bin` on the shipping CLI as an alias until this doc removes it (commit 4).
- Needs [03-test-home.md](03-test-home.md) for launching the harness with Run settings (`--home <root>`).
- Needs [09-layout-tauri-preview.md](09-layout-tauri-preview.md): final package names, workflow files (`ci.yml`, `gpui-release-check.yml`) and `tools/keitora-perf`.
- Provides to [09-layout-tauri-preview.md](09-layout-tauri-preview.md): `gpui-release-check.yml` is retargeted to the new packages and harness.

## Validation

- Callers switch features and package names and still work: `ci.yml:96,104`, `ci-local.ps1:55-61,184`, `gpui-release-check.yml:51`, `gpui-perf.ps1:15-31`, and `tools/keitora-perf`'s exe discovery (`perf/src/cli.rs:58`, `main.rs:79,441`).
- The harness is the only crate that enables `keitora-app/perf` and `keitora-app/screenshot` (`the_shipping_bin_enables_neither_the_perf_nor_the_screenshot_feature`); the features stay declared on `keitora-app`.
- The app is smoke-launched on a Test home through the harness screenshot path.
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md).

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering

Implementation order as given in the proposal (R19):

13. **W9**: harness binary.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

## Singletonize notes

Calls made while hardening this doc (call / source checked / choice):

| Call | Source checked | Choice |
|---|---|---|
| "The app's `perf`/`screenshot` features move to the harness" | `gpui/app/Cargo.toml`, `git grep 'feature = "perf"'` (about 150 cfg sites in view code) | Not literally possible: the gates are inside `keitora-app`'s views, so the features stay declared there. What moves is who enables them: the harness forwards them (`perf = ["keitora-app/perf"]`, `screenshot = ["keitora-app/screenshot"]`, `default = []`); the shipping bin never enables either (a test pins that). |
| Public surface of the lib | `crate::` imports of `perf.rs`, `live_perf.rs`, `board_perf.rs`, `diff_perf.rs`, `screenshot.rs`, `scripted.rs`, `demo.rs`, `focus/session_smoke.rs` | Three `pub mod`s only: `config`, `boot` (`run_app`, `Scenario`, `ScenarioCtx`, `AppBackend`), and a gated `harness` facade of `pub use` lines (list in the doc). Guarded by a scan test. |
| How `main()` stops knowing the runs | `main.rs` post-window block (the `screenshot`, `focus_drive`, `session_smoke`, `Board`, `Diff`, `Drag`, `Live`/`Startup` branches), `opts.measuring(..)` in the ticker and motion setup, `exit_code()` | A `Scenario` trait (`init`, `ticks`, `static_look`, `measures_startup`, `start`, `exit_code`) with a `ScenarioCtx`; the harness implements one per run. |
| `demo.rs` ("demo" in the brief) | `demo.rs` drives private `FocusShell` state; `focus/tests/demos.rs` uses the shell's private `Rig` | The `--demo surface:variant` poses and `Demo`/`DemoSurface`/`DemoVariant` stay in the lib (re-exported through the facade). "Demo mode" in the harness means the `demo` subcommand: a run over the Demo world. |
| What "demo" and "pane-demo" are as CLI | `cli.rs` | There was no `demo` subcommand: it is the plain no-argument mock run. It becomes `keitora-harness demo`. `pane-demo` is `screenshot --pane-demo`, which moves with `ScreenshotArgs`. `scripted` is a helper module, not a subcommand. |
| "open project" flag on the shipping bin | `cli.rs` `Cli`, `RunArgs`, `AppArgs` | No such flag exists today and none is added; the shipping flags are 01's run-settings flags plus `--view`, `--diff`, `--theme`, `--reduced-motion`, `--terminal-theme`, `--font-size`, `--present`, `--updater`, `--update-url`, `--update-dry-run`, `--stop-managed-server`. |
| CI test line | `ci.yml:97-104` | `--bins` alone stops covering the app once its code is in a lib target; the line becomes `--workspace --lib --bins`. |
| Which process the perf scripts guard | `gpui-perf.ps1:15`, `ci-local.ps1:184`, `gpui/perf/README.md` ("A running Keitora is fine") | `keitora-harness`, not `keitora-app`: the check protects the exe a build replaces, and the user's real Keitora must not block a perf run. |
| `keitora-app` in the release-check build | `gpui-release-check.yml:51` | Dropped from the command: the harness is the measured exe, and building `keitora-app` with the perf feature would make a shipping-named exe carry the hooks. |
| R9 ("the perf fork `isolated/` and `scratch` move to the harness") | `terminal/src/managed.rs:33,38,582`, `sandbox_server.rs:62-68`, `live_gate.rs:26,99,256`, `live_fake.rs:9`, `allow.rs:21`, `clip_image.rs:14`, `source/scratch.rs`, `focus/managed.rs:115-116` | Factually too broad. `scratch.rs` and `source/scratch.rs` are the production pane lifecycle and stay. `isolated/` is half server-ownership primitives (used by `managed`, `sandbox_server`, `live_gate`) and half the perf fork. Only the fork half (`session.rs`, `guards.rs`, the guard-only helpers, `perf/`) moves. R9 is kept; this doc records the narrower scope and 04 is told. |
| `focus/isolated.rs` | `focus/isolated.rs` structure; `focus/managed.rs:18` imports its handle types | The generic handle (`IsolatedHandle`, `IsolatedRun`, `IsolatedBoot`, `IsolatedReport`, `Exited`) is production (managed uses it); only `PatchedBoot`/`PatchedRun`/`start` move. |
| `focus/frame_trace.rs` | `focus/pane.rs:112` uses `DrawStamps`/`dwm_clock` | Stays in the lib (a hook); only `focus/drive.rs` moves. |
| `--herdr-patched-bin` | `tools/keitora-perf` forwards it (6 uses) | Stays a harness flag (the perf fork binary); the shipping CLI's alias from 01 is removed in commit 4. |
| `session-smoke --live-home`, `--real-account`, `screenshot --sandbox` | `cli.rs` | `--home ROOT` replaces the sandbox forms; the other two die with W2/D5. |
| Test rig | `focus/tests.rs` `Rig` is private | Tests that need it stay in the lib; runner tests move with their module. |

Open risks:
- The `harness` facade will grow while the moves are done (each moved module imports more than the first scan shows); the rule that keeps it honest is "a `pub use`, never a `pub mod`", and the scan test.
- The `Scenario` extraction (commit 2) touches the middle of an 800-line `main()`; keeping it as its own no-move commit with the in-lib runners still in place is the mitigation.
- `keitora-harness` links `keitora-live` only for `session-smoke`; if that drags the live crate's heavy dependencies into every perf build, gate it behind the `perf` feature (the dependency list above says `keitora-live` is unconditional; check the build time at commit 3).
- 04 and 09 must be read with the narrowed R9; if 04 still plans to move `scratch` or all of `isolated/`, it conflicts with this doc.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
