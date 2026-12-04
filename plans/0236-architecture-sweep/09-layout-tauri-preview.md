# 09 Layout, Tauri removal, preview retirement (W10)

## Goal

Make the codebase read as a native Rust app that uses GPUI: crates named by domain, `gpui/` gone, the Tauri/React app gone, and the preview identity retired (one main identity, no `gpui-preview` channel or promote workflow). W10a moves paths first; W10b renames late in one mechanical commit; macOS releases are paused.

## Context

| # | Question | Decision |
|---|---|---|
| D1 | PR target | Branch on `old-origin`, PR into `gpui-cutover`. Never push to the public `origin`. |
| D4 | macOS | Pause macOS main-channel releases and delete Tauri fully. A follow-up task covers the GPUI macOS release. |
| D7 | Preview identity | Retire it fully: one (main) identity, no `gpui-preview` channel or promote workflow. `KEITORA_GPUI_*` becomes `KEITORA_*`, with no aliases. |
| D8 | Tauri-only behaviour | Triage it, port what matters, and delete the rest with a note (W11). |
| D9 | Crate names | Domain names under `crates/`. No `gpui` or `ui-backend` in any name. |
| D10 | Node | Keep a slim Node setup (tsx, vitest, husky, biome on `scripts/`). Release scripts read the version from the app crate. |
| D12 | History | Delete the spike, `perf/herdr-patches`, screens, raw JSON and the React reference assets. FRICTION.md goes to `docs/history/`. Supersede ADR 0001 (slices) and renumber the duplicate 0001. `plans/` stays untouched. |
| D13 | Concurrency | Freeze `gpui-cutover`. Rebase at the start of implementation and again before staging. |
| D15 | Landing | Rebase-merge, keeping the commits. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R1 | **The app exe becomes `keitora-app`.** | No GPUI build has ever been published (`gh release list` on both remotes shows only v0.0.1–v0.5.2; no `gpui-v*`/`v0.6*` tags). `keitora-app` is the Tauri exe the installer already replaces (`gpui/bundle/src/plan.rs`, `TAURI_MAIN_BINARY`), so taskbar pins, shortcuts and the uninstall key survive the upgrade. It also keeps the `keitora-app` sibling marker that dev CLI resolution relies on (`keitora-core/src/hooks/claude.rs:331`, `hooks/cli_install.rs:83`, `keitora-tasks/src/config.rs:3495`), which deleting src-tauri would otherwise remove. |
| R16 | **Freeze a Tauri-updater oracle before deleting src-tauri.** Copy `src-tauri/src/updater/release.rs`'s discovery and verify logic into `tools/keitora-bundle` test fixtures, so main-identity releases stay provably discoverable by installed Tauri apps. | `bundle/src/tauri_compat.rs:1-13` is today's only proof of the ADR 0002 cutover path. It reads src-tauri at build time. |
| R17 | **CI baseline first.** Before W2, add one CI configuration that builds and tests the main identity. Delete only tests that assert sandbox, sign-off, Shared-gate or preview behaviour (`off_*_still_refuses`, signoff_sites). Re-point real-path suites to Test homes. | CI runs only the preview identity today (`ci.yml:72`). The shipped Main path (`AfterCutover`, `LiveOptIns::all`) has almost no CI coverage. |
| R18 | **Env var renames apply only to vars that Keitora's own crates read.** Knobs read inside vendored or patched GPUI (`KEITORA_GPUI_VSYNC`, `_DEVICES`, and the a11y replay knob if it is read there) keep their names, so the patch sets don't drift. `KEITORA_GPUI_A11Y` → `KEITORA_A11Y_REPLAY` only if Keitora reads it, because `KEITORA_A11Y` is already the kill switch. A clippy `disallowed-methods` rule on `std::env::var`/`var_os` outside `main`/`run` enforces "nothing reads env below main" in the app crates. | Release/identity check §5. Vendored readers: `gpui/vendor/gpui-pre-windows/src/{early_devices,frame_demand}.rs` and others. |
| R22 | **The release source repo is unchanged.** The updater keeps reading `rudoi/keitora` releases (`LATEST_RELEASE_URL`). | Cutting releases is out of scope. The public repo is where the installed Tauri apps look (ADR 0002). |

Related decisions: D1 (PR target is `old-origin`, never the public `origin`), D4 (pause macOS main-channel releases and delete Tauri fully; a follow-up task covers the GPUI macOS release), D7 (retire the preview identity fully), D8 (triage Tauri-only behaviour), D9 (domain crate names), D10 (slim Node setup), D12 (history deletions), D13 (freeze `gpui-cutover`; rebase at the start of implementation and again before staging). Out of scope: the GPUI macOS release, porting the release scripts to Rust, `plans/` cleanup, upstreaming patches, changes to the keitora-herdr fork, release cutting and the release repo, and renaming `TAURI_SIGNING_*` secrets (an optional human step in repo settings; the key must stay identical).

## Design

## Target architecture

### Layout

```
crates/
  keitora-app/          lib + bin `keitora-app`: window, views, store, view logic, assets, build.rs
  keitora-surfaces/     Surface traits, the Keitora handle, the types they speak, seam rules;
                        contract suites + World behind `contract`
  keitora-live/         every Surface over a home: sessions, server (herdr lifecycle), flows, poll, status
  keitora-demo/         the Demo world (in-memory; JSON scenarios)
  keitora-terminal/     terminal model, render state, pane-attach protocol, paste (no process spawning)
  keitora-stream/       herdr byte-stream client
  keitora-core/         Core: domain logic + `run` (RunSettings)
  keitora-tasks/        task store, registry/config resolution, `rules`
  keitora-cli/          the `keitora` CLI
  keitora-updater/      self-updater (main channel only)
tools/
  keitora-bundle/       installer/packager (+ frozen Tauri-updater oracle fixtures)
  keitora-perf/         perf regression gate + baselines.json
  keitora-harness/      bin: demo / perf / smoke / screenshot / scripted / pane-demo over the keitora-app lib (+ perf fork, scratch)
  keitora-test-home/    lib + bin: seed a Test home, install Fake agents, rails, launch with Run settings
  keitora-fake-agents/  bin: Fake agents (was crates/keitora-sandbox-fake)
vendor/                 gpui-pre, gpui-pre-windows, gpui-pre-macos, gpui-base, gpui-component
patches/                patch sets + apply.ps1 (was perf/gpui-patches)
packaging/              icons/, nsis/, README.md (was gpui/icons, gpui/packaging)
docs/                   architecture.md, adr/ (renumbered), dialogs.md, history/FRICTION.md, build-plan.md
scripts/                slim-Node release tooling, cross-check, herdr-fork build, test-home.ps1
```

**Deleted:**
- the Tauri/React app: `src-tauri/`, `src/`, `index.html`, `vite.config.ts` (a standalone `vitest.config.ts` replaces it), `dist/` (untracked build output), `.harness/` (the React screenshot harness, which mocks Tauri IPC), `tsconfig.node.json`
- `gpui/`, as a folder (it empties when W7 deletes `gpui/model`)
- `spikes/`
- `perf/herdr-patches/`, plus `gpui/results/{screens,raw}` and the `perf-*.json` files (`baselines.json` moves)
- `gpui/app/assets/reference/`
- the preview workflows: `gpui-release.yml`, `gpui-promote.yml`
- the Tauri and preview scripts: `build-dmg.sh`, `bundle-overlay.ts`, `stage-sidecars.mjs`, `signing.mjs` (+ test), `dev-herdr.mjs` (+ test), `gpui-latest-json.ts`, `gpui-release.lib.ts` (+ test), `macos-*.sh`

**Retargeted:** `tsconfig.json` and `biome.json` now cover `scripts/` and `vitest.config.ts`.

**Names:**
- `keitora-surfaces`: GLOSSARY "Surface".
- `keitora-live`: the adapter that acts on a home. Its only alternative is the Demo world, so this is a real seam with two adapters, not a mode.
- `keitora-demo`: GLOSSARY "Demo world".
- The exe: R1.

### Layout, Tauri removal, preview retirement (W10)

All line numbers below were checked on `02a51945`; the code drifts as earlier workstreams land, so every site is also named by its symbol. The implementer greps the symbol, not the line.

#### Name bridge (until W10b)

W10a keeps package names, but docs 01-08 describe final names. Until the W10b commit lands, read a final name as the package at the same directory:

| Final name (docs 01-08) | Directory (from W10a) | Package until W10b |
|---|---|---|
| `keitora-app` | `crates/keitora-app` | `keitora-gpui` |
| `keitora-surfaces` | `crates/keitora-surfaces` | `keitora-ui-backend-api` |
| `keitora-live` | `crates/keitora-live` | `keitora-ui-backend` |
| `keitora-demo` | `crates/keitora-demo` | `keitora-ui-backend-mock` |
| `keitora-updater` | `crates/keitora-updater` | `keitora-gpui-updater` |
| `keitora-terminal`, `keitora-stream` | `crates/keitora-terminal`, `crates/keitora-stream` | unchanged |
| `keitora-bundle` | `tools/keitora-bundle` | `keitora-gpui-bundle` (bin `gpui-bundle`) |
| `keitora-perf` | `tools/keitora-perf` | `keitora-gpui-perf` (bin `gpui-perf`) |
| `keitora-fake-agents` | `tools/keitora-fake-agents` | `keitora-sandbox-fake` |
| (model, deleted by W7) | `gpui/model` | `keitora-ui-model` |

`Cargo.toml` dependency keys use the package name, so a new crate written before W10b (for example `tools/keitora-test-home`) lists `keitora-ui-backend-api` for its `keitora-surfaces(contract)` dependency. W10b renames that one line.

#### W10a: path moves (commits C1 and C2)

**Commit C1: `refactor(layout): move the app crates under crates/ and tools/ and the vendored trees to the top level`.** Moves and the path edits that keep the build green. Packages keep their names. Run from the repo root:

```sh
mkdir tools
git mv gpui/stream        crates/keitora-stream
git mv gpui/terminal      crates/keitora-terminal
git mv gpui/backend-api   crates/keitora-surfaces
git mv gpui/backend       crates/keitora-live
git mv gpui/backend-mock  crates/keitora-demo
git mv gpui/updater       crates/keitora-updater
git mv gpui/app           crates/keitora-app
git mv gpui/perf          tools/keitora-perf
git mv gpui/bundle        tools/keitora-bundle
git mv crates/keitora-sandbox-fake tools/keitora-fake-agents
git mv gpui/vendor        vendor
git mv perf/gpui-patches  patches
mkdir packaging
git mv gpui/icons         packaging/icons
git mv gpui/packaging/nsis packaging/nsis
git mv gpui/packaging/README.md packaging/README.md
git mv gpui/results/baselines.json tools/keitora-perf/baselines.json
git mv gpui/dialogs.md    docs/dialogs.md
mkdir docs/history && git mv gpui/FRICTION.md docs/history/FRICTION.md
```

Order matters: `mkdir tools` and `mkdir packaging` come before the moves into them (`git mv` needs the parent). `perf/` is left holding only `herdr-patches/` (deleted in C4). `gpui/` keeps only `model/`.

`gpui/model` does not move in W10a. It can't move as a unit to a final home: W7 splits it into `keitora-surfaces`, `keitora-terminal` and `keitora-app`. Until then it stays at `gpui/model`, package `keitora-ui-model`, a member of the workspace at that path. W7's last commit deletes the directory, and `gpui/` disappears with it. Every moved crate reaches it by a relative path (`../../gpui/model`).

Path fixes in C1, each verified with grep on `02a51945`:

1. **Root `Cargo.toml`**
   - `members`: `crates/keitora-tasks`, `crates/keitora-cli`, `crates/keitora-core`, `crates/keitora-stream`, `crates/keitora-terminal`, `crates/keitora-surfaces`, `crates/keitora-demo`, `crates/keitora-live`, `crates/keitora-app`, `crates/keitora-updater`, `gpui/model`, `tools/keitora-perf`, `tools/keitora-bundle`, `tools/keitora-fake-agents`, `src-tauri`. (`crates/keitora-sandbox-fake` leaves the list.)
   - `exclude`: `spikes` stays until C4, then goes; the five `gpui/vendor/*` entries become `vendor/*`.
   - `[patch.crates-io]` (lines 48-52): `gpui/vendor/<name>` becomes `vendor/<name>`. Its comment names `perf/gpui-patches`: change to `patches`.
2. **Path dependencies** (each crate's `Cargo.toml`). A sibling under `crates/` uses `../<dir>`; a tool uses `../../crates/<dir>`; the model uses `../../gpui/model` from `crates/*` (and from `tools/*`, it is `../../gpui/model` too, same depth):
   - `crates/keitora-terminal`: model (`[dependencies]` line 9, dev line 50) → `../../gpui/model`; `keitora-stream` (line 23) → `../keitora-stream`; `keitora-core` (25) → `../keitora-core`; `keitora-tasks` (27) → `../keitora-tasks`.
   - `crates/keitora-surfaces`: model → `../../gpui/model`.
   - `crates/keitora-demo`: model → `../../gpui/model`; `keitora-ui-backend-api` (both lines) → `../keitora-surfaces`.
   - `crates/keitora-live`: `keitora-core`, `keitora-tasks` (lines 23-24, 43-44) → `../keitora-core`, `../keitora-tasks`; `keitora-terminal` → `../keitora-terminal`; `keitora-ui-backend-api` (27, 45) → `../keitora-surfaces`; model (28, 48) → `../../gpui/model`; the self dev-dependency `path = "."` is unchanged.
   - `crates/keitora-app`: model (30, 109) → `../../gpui/model`; `keitora-ui-backend-api` (31) → `../keitora-surfaces`; `keitora-ui-backend-mock` (32) → `../keitora-demo`; `keitora-gpui-updater` (33, 113) → `../keitora-updater`; `keitora-ui-backend` (35, 107) → `../keitora-live`; `keitora-terminal` → `../keitora-terminal`; `keitora-core` → `../keitora-core`; `keitora-stream` → `../keitora-stream`; `keitora-tasks` (115) → `../keitora-tasks`.
   - `crates/keitora-updater`: `keitora-ui-backend-api` (16, 32) → `../keitora-surfaces`; model → `../../gpui/model`.
   - `tools/keitora-perf`: `keitora-terminal` → `../../crates/keitora-terminal`.
   - `tools/keitora-bundle`: `keitora-gpui-updater` → `../../crates/keitora-updater`; `keitora-core` (39) unchanged (`../../crates/keitora-core` is still right).
   - `tools/keitora-fake-agents`: `keitora-tasks`, `keitora-core` → `../../crates/<name>`; `keitora-terminal` (26) → `../../crates/keitora-terminal`; `keitora-stream` (28) → `../../crates/keitora-stream`.
   - `crates/keitora-cli`, `crates/keitora-core`, `crates/keitora-tasks`, `src-tauri`: unchanged. `gpui/model`: no path dependencies.
   - The vendored crates' `Cargo.toml` files have no path dependencies (every `path =` is a `[lib]`/`[[example]]`/`[[test]]` file inside the crate), so nothing to fix there. Do not edit anything under `vendor/` by hand except as step 12 says.
3. **`crates/keitora-app/build.rs`**: the icon is `manifest.parent().join("icons").join("icon.ico")` (the `expect("gpui/app sits under gpui/")` chain). Replace the chain with `manifest.join("../../packaging/icons/icon.ico")`. The `#[path = "src/shell/brand.rs"]` and `src/winres.rs` includes are crate-relative and stay.
4. **Cross-crate `#[path]` includes of `brand.rs`.** `tools/keitora-bundle/src/plan.rs` (`#[path = "../../app/src/shell/brand.rs"] mod brand;`) and `gpui/model/src/brand.rs` (same text) both become `#[path = "../../../crates/keitora-app/src/shell/brand.rs"]`. (From `<crate>/src` the third `..` is the repo root in both cases.)
5. **`tools/keitora-bundle/src/plan.rs`**: `NSIS_TEMPLATE` → `"packaging/nsis/installer.nsi"`, `NSIS_UPSTREAM` → `"packaging/nsis/installer.upstream.nsi"`, their doc comment's `gpui/packaging/nsis` likewise, and the icons directory accessor (`self.repo.join("gpui").join("icons")`) → `self.repo.join("packaging").join("icons")`. In `plan/tests.rs`: `abs("gpui/icons")` → `abs("packaging/icons")`; the test `the_bundle_icons_are_in_the_gpui_folder` becomes `the_bundle_icons_are_in_the_packaging_folder`, with `repo.join("gpui").join("icons")` → `repo.join("packaging").join("icons")` and its doc comment updated. The `join("../..")` test roots (`installer_tests.rs` `repo()`, `tests.rs` five sites) stay valid: `tools/keitora-bundle` has the same depth as `gpui/bundle`.
6. **`tools/keitora-perf`**: `BASELINES_PATH` (`src/baselines.rs`) → `"tools/keitora-perf/baselines.json"`; the repo-root check in `src/main.rs` (`Path::new("gpui/perf/Cargo.toml")`) → `"tools/keitora-perf/Cargo.toml"`; the doc comments and help strings naming `gpui/results/baselines.json` or `gpui/perf/README.md` (`baselines.rs` header, `main.rs` header, `cli.rs` help for `--update-baselines` and `--baselines`, `cli.rs` two README mentions, `suites.rs` header, `Cargo.toml` description) point at the new paths. `target/gpui-perf/latest` (the default `--out`) is a build-output name and is renamed in W10b with the bin.
7. **`crates/keitora-core` fixtures** that read the Demo crate's JSON: `src/diff/highlight.rs` (`.join("../../gpui/backend-mock/fixtures/diff_sources.json")`) and `src/diff/mod.rs` (`.../diff_wire.json`) → `../../crates/keitora-demo/fixtures/...`. The `include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/herdr-fork.json"))` in `herdr_bundle.rs` is unchanged (same depth).
8. **Tests that join `"gpui"` as a repo folder.** Verified with `git grep -nE '"gpui"|"gpui/'`:
   - `crates/keitora-app/src/focus/topbar.rs` (`the_reference_mark_is_the_react_apps`) and `src/theme.rs` (`the_reference_themes_css_is_the_react_apps`): `root.join("gpui").is_dir()` → `root.join("crates").is_dir()`. Both tests are deleted in C5.
   - `crates/keitora-updater/src/verify.rs`: `root.join("gpui").join("updater").is_dir()` → `root.join("crates").join("keitora-updater").is_dir()`. The whole test is deleted in C5.
   - `tools/keitora-bundle/src/plan/tests.rs`: see step 5.
   - **Not a path:** `crates/keitora-app/src/shell/identity.rs` joins `"gpui"` twice (`live.join("gpui")` and the `.join("gpui")` in the symlink-escape case). That is a folder name under a fake `~/.keitora`, not the repo folder. It does not break on the move. W10b changes the fixture to `"proj"` so no test says `gpui`.
9. **`crates/keitora-live` tests and includes that point at the Fake agents crate.**
   - `src/flows/tests.rs` (`flow_and_fake_code_never_runs_or_copies_a_system_binary`): `workspace.join("crates/keitora-sandbox-fake/src")` and `.../tests` → `tools/keitora-fake-agents/src` and `.../tests`.
   - `src/sandbox.rs` (`include_str!("../../../crates/keitora-sandbox-fake/src/main.rs")`) → `include_str!("../../../tools/keitora-fake-agents/src/main.rs")` (same depth, so the `../../../` stays).
   - `tests/signoff_sites.rs` scans `CARGO_MANIFEST_DIR.parent()` (the old `gpui/`). It now scans `crates/`: rename the local `gpui` variable to `crates` in its three tests, and the path strings become `ALLOWED = ["keitora-live/src/launch.rs"]`, `"keitora-live/tests/signoff_sites.rs"`, `["keitora-app/src/real_projects.rs"]`, `["keitora-app/src/main.rs"]`. The filter on `"model/src/signoff.rs"` is dead (the model is outside `crates/`) and is removed. The whole file is deleted in W2.
   - Not path-dependent: `CARGO_BIN_EXE_keitora-sandbox-fake` (package name unchanged), `base.join("keitora-sandbox-fake.exe")` (built exe name unchanged until W10b), `include_str!("../fixtures/...")` and `include_bytes!("../assets/...")` (crate-relative).
10. **`.gitignore`**: line 21 `/gpui/results/raw/` and its comment (line 20) are removed in C4, not here; line 5 (`!src-tauri/src/activity/progress/fixtures/*.log`) is rewritten in C5 to `!crates/keitora-core/src/activity/progress/fixtures/*.log`.
11. **`scripts/rustfmt-staged.mjs`**: the vendor skip `includes("/gpui/vendor/")` → `includes("/vendor/")`, and its header comment.
12. **`patches/apply.ps1`** (was `perf/gpui-patches/apply.ps1`): line 42 `$Repo = (Resolve-Path (Join-Path $Here '..\..')).Path` → `'..'` (one level up now); line 62 `Join-Path $Repo "gpui\vendor\$name"` → `"vendor\$name"`; the three messages (`gpui/vendor/$name differs…`, `…matches…`, `rebuilt gpui/vendor/$name`) → `vendor/$name`; the header comments. **Vendored text:** the strings `perf/gpui-patches` and `gpui/vendor` also appear inside `vendor/**` (`PATCHED.md`, source comments) and inside the `+` lines of `patches/**/*.patch` that create them. Replace them with one `sed` over both trees: `perf/gpui-patches` → `patches`, `gpui/vendor` → `vendor`. A same-line-count replacement keeps every patch hunk valid and the vendored copy equal to registry plus patches. Verify with `pwsh -File patches/apply.ps1 -Check` (needs the registry sources in the cargo cache; this is a file diff, not a build). Do not touch `KEITORA_GPUI_VSYNC/_DEVICES/_A11Y` text there (R18).
13. **Docs that name moved paths** are fixed in W12 (doc 11) except `patches/README.md`, which changes here with the move: `gpui/vendor/` → `vendor/`, `perf/gpui-patches/` → `patches/` (lines naming the layout, the `cargo test --manifest-path gpui/vendor/...` commands, the `git diff` command, and the `apply.ps1` invocations), and the ADR link `docs/adr/0003-...` stays (the ADR keeps its number).

Verification for C1 (no builds run in this review; the implementer runs them in a quiet window): `git grep -nE 'gpui/(app|backend|backend-api|backend-mock|bundle|perf|stream|terminal|updater|vendor|icons|packaging|results|dialogs)' -- ':!plans' ':!docs/history' ':!*.md'` must list only workflow and script files (fixed in C2) and `.rs` doc comments you chose to leave for W10b; then `cargo check --workspace` and `cargo test -p keitora-updater -p keitora-gpui-bundle -p keitora-gpui-perf` (package names unchanged).

**Commit C2: `ci: point workflows and scripts at the new layout`.** Build inputs only; still no renames.
- `.github/workflows/gpui-release.yml` (deleted in C6, but green until then): `paths:` `gpui/bundle/**` → `tools/keitora-bundle/**`, `gpui/updater/**` → `crates/keitora-updater/**`, `gpui/packaging/**` → `packaging/**`, `gpui/icons/**` → `packaging/icons/**` (covered), the version `sed` on `gpui/app/Cargo.toml` (line 68) and its message (line 70) → `crates/keitora-app/Cargo.toml`, the comments at lines 14 and 57.
- `.github/workflows/gpui-release-check.yml`: `paths: gpui/**` → `crates/**`, `tools/**`, `vendor/**`, `packaging/**`; comment naming `gpui/results/baselines.json` → `tools/keitora-perf/baselines.json`.
- `.github/workflows/release.yml`: `paths:` line 43 `gpui/updater/updater-key.pub` → `crates/keitora-updater/updater-key.pub`; header comment (line 8).
- `scripts/`: `check-updater-sig.ts` and `cli.ts` (`join(ROOT, "gpui", "updater", "updater-key.pub")` → `join(ROOT, "crates", "keitora-updater", "updater-key.pub")`; the message in `check-updater-sig.ts:22`), `release.lib.ts:720` (error text), `updater-signing-key.sh` (lines 8, 18, 32, 63, 71, 103), `release-route.ts:41` and `release-route.lib.test.ts:43` (`gpui/app/src/shell/brand.rs` → `crates/keitora-app/src/shell/brand.rs`), `release-route.lib.ts:29` (comment), `gpui-release-dry-run.ps1:39,43` (`gpui/app/Cargo.toml`, `gpui/app/src/shell/brand.rs`), `gpui-perf.ps1:1`, `gpui-live-snapshot.ps1:2,55`, `ci-local.ps1:41` (comments), `gpui-bundle.ps1:15` (comment).
- `package.json` is untouched (no script names a moved path).
- Check: `yarn test` (scripts and the brand reader) and `git grep -n 'gpui/' -- .github scripts` lists only the lines C6 deletes or W10b renames.

#### R17: the CI baseline (commit C0, before W2)

**Commit C0: `ci: build and test the main identity on Windows`.** In `ci.yml`, add a job `rust-main-identity` (Windows only; the real-path suites run only there):
- `runs-on: windows-latest`, `timeout-minutes: 60`.
- steps: `actions/checkout@v7`; `./.github/actions/setup-rust` with `key-prefix: cargo-main-identity` (its own cache entry, so it neither evicts nor reads `cargo`'s); `cargo clippy --workspace --all-targets --features keitora-gpui/main-identity --locked -- -D warnings`; `cargo test --workspace --features keitora-gpui/main-identity --locked`; a save-cache step with the same condition and `trim` as `rust-os`'s.
- add it to the `rust` aggregate's `needs:` and to its `[ ... ]` result check (`MAIN_RESULT: ${{ needs.rust-main-identity.result }}`).
- The `main-identity` feature name is what exists today (`gpui/app/Cargo.toml`: `main-identity = ["keitora-ui-model/main-identity"]`); the model's own feature is turned on through it, so one flag is enough.
- First-run risk: tests that assert preview-only wording or paths (`wording_tests.rs`, `shell/first_run_tests.rs:511`, `focus/tests/daemon_updates.rs:165-175`, `updates.rs:397-401`) already carry `cfg(feature = "main-identity")` / `cfg(not(...))` guards, but the main-identity build has never run on CI, so the first run can expose failures. Fix them in this same commit: a test that assumes the preview gets `#[cfg(not(feature = "main-identity"))]` (it is deleted in C7); a test that is wrong for main is corrected. The commit is not done until the job is green on the current code.
- C7 deletes the job (the default build is then the main identity, so `rust-os` covers it).

#### R16: the Tauri-updater oracle (commit C3)

**Commit C3: `test(bundle): freeze the Tauri updater's release discovery as an oracle`.** Today `tools/keitora-bundle/build.rs` copies the *items* of `src-tauri/src/updater/release.rs` (everything before `#[cfg(test)]\nmod tests`, minus `//!` lines) into `OUT_DIR/tauri_release.rs`, and `src/tauri_compat.rs` (under `#[cfg(test)] mod tauri_compat;` in `lib.rs`) includes it. After src-tauri is gone nothing reads it. C3 makes the copy a committed fixture and removes the build script; src-tauri is still present, and C3 asserts the fixture equals the live source until C5 deletes it.

Files (all under `tools/keitora-bundle/`):
- `tests/fixtures/tauri_updater/release.rs`: a verbatim, committed copy of `src-tauri/src/updater/release.rs`'s items, with the `//!` lines removed (exactly what `build.rs` produces today). Frozen symbols: `NOTES_LIMIT`, `Platform` (+ `current`, `label`), `Candidate`, `Assessment`, `GhRelease`, `GhAsset`, `tag_version`, `installer_name`, `assess`, `truncate_notes`, `manifest`. A header comment records the source path and the commit it was copied at, and says "Frozen: do not edit. It stands for what installed Tauri apps (up to 0.5.2) do."
- `tests/fixtures/tauri_updater/source.rs`: the pure items of `src-tauri/src/updater/source.rs`: `DEFAULT_OWNER`, `DEFAULT_REPO`, `REPO_ENV`, `SourceError` (+ `Display`), `classify`, `parse_repo`. Everything touching `reqwest`/`rustls`/`GithubSource`/`http_client`/`install_crypto_provider` is left out (it needs the Tauri app's dependencies). Same header.
- `tests/tauri_updater.rs`: an integration test (it uses only `keitora_gpui_bundle::{plan, release}` public items: `plan::publish_name`, `plan::Host`, `release::{sign_published, throwaway_key, check_key, SigningKey}`, all `pub` today; it also dev-depends on `keitora-gpui-updater`, `minisign-verify`, `semver`, `base64`, `tempfile`, `serde_json`, which the crate already has). It declares `#[path = "fixtures/tauri_updater/release.rs"] mod tauri_release;` and the same for `source`. It replaces `src/tauri_compat.rs` (deleted) and the `#[cfg(test)] mod tauri_compat;` line in `lib.rs`; `build.rs` is deleted and removed from `Cargo.toml` (it has no `build =` key, so deleting the file is enough).
- No `Cargo.toml` change is needed: an integration test sees `[dependencies]` and `[dev-dependencies]` together, and `base64`, `minisign`, `serde_json`, `keitora-gpui-updater` (dependencies) and `minisign-verify`, `semver`, `tempfile` (dev-dependencies) are all there already.

Frozen test vectors (the tests that move into `tests/tauri_updater.rs`, kept as they are except where marked):
1. `a_tauri_keitora_finds_and_verifies_the_main_identity_release`: a 0.6.0 release published as the bundle leaves it passes `assess` for `WindowsX64` (and `MacArm64` while the fixture still builds one), the manifest's `signature` equals the `.sig` text, `pub_date` is carried, the `.sig`'s untrusted comment is `signature from the Keitora release`, and it never says "preview". (The mac half is dropped in this test after C6: macOS isn't published.)
2. `the_tauri_updater_refuses_what_it_must`: signed for another version → `SignedVersionMismatch`; tampered installer → minisign error; installed ≥ release → `UpToDate`. The "preview release matches no asset" assertion is deleted in C7 (no preview). For C3 it stays.
3. `the_main_channel_updater_agrees_with_the_tauri_updater`: for `["0.5.2","0.6.0","0.7.0"]` × both platforms, `keitora_gpui_updater::latest::assess` and the frozen `tauri_release::assess` agree on version, `asset_url`, `sig_url`, `notes`, `release_url`.
4. `the_release_job_s_mixed_release_serves_both_platforms`: extended below, reads `release.yml`'s `publish:` job's `files=(…)` globs and checks each matches exactly one published name.
5. New, replacing the src-tauri-reading test: `the_tauri_apps_embedded_facts_are_the_facts_releases_are_checked_with`. It holds as constants what installed Tauri apps embed, copied from `src-tauri/tauri.conf.json` before C5: `TAURI_UPDATER_PUBKEY` (the `plugins.updater.pubkey` string), `TAURI_IDENTIFIER = "com.keitora.dispatch"`, `TAURI_PRODUCT = "Keitora"`, `TAURI_INSTALL_MODE = "currentUser"`, `TAURI_MAIN_BINARY = "keitora-app"`, `TAURI_LAST_VERSION = "0.5.2"`. It asserts: `TAURI_UPDATER_PUBKEY == keitora_gpui_updater::verify::public_key()`; the bundle's identity facts (`identifier()`, `product_name()`) equal the constants; the installer's install mode equals `TAURI_INSTALL_MODE`; the exe name the installer lays down (`plan::BINARY` + `.exe`) equals `TAURI_MAIN_BINARY` (after W10b; before it, the test asserts `TAURI_MAIN_BINARY` against the installer's replaces define, so it changes shape in C8); and the main identity's version is greater than `TAURI_LAST_VERSION`. While src-tauri exists, a second assertion in C3 reads `src-tauri/tauri.conf.json` and checks each constant matches it, so the freeze cannot drift; C5 deletes that second assertion with src-tauri.
6. New: `the_frozen_release_discovery_still_matches_the_source` (exists only until C5): reads `src-tauri/src/updater/release.rs`, applies the same item extraction `build.rs` used, and asserts it equals the fixture byte for byte (after normalizing CRLF). Deleted in C5.
7. New, from `source.rs`: `a_tauri_app_reads_releases_from_this_repo` asserts `parse_repo("rudoi/keitora")` and the `DEFAULT_OWNER/DEFAULT_REPO` constants equal the repo `keitora_gpui_updater::latest::LATEST_RELEASE_URL` reads (R22), and `classify` returns `RateLimited` for 429 and for 403 with `x-ratelimit-remaining: 0`.

`release_job_files` (item 4) parses `release.yml` for `"\n  publish:\n"` and the first `files=(` … `)` list, so the rewritten workflow below keeps that exact shape. After C6 the list has two globs (`windows/Keitora_*_x64-setup.exe`, `windows/Keitora_*_x64-setup.exe.sig`), so the test's `assert_eq!(uploaded.len(), 5)` becomes `2` and the macOS fixture files are removed from `names` (the macOS half of the "mixed release" test becomes the assertion that a Windows-only release gives a Tauri macOS app `Failed("release has no macOS arm64 installer")`; this is the pause (D4), pinned as a known consequence).

Check for C3: `cargo test -p keitora-gpui-bundle --test tauri_updater` and `-p keitora-gpui-bundle` (lib tests).

#### Tauri out (commits C4 and C5)

**Commit C4: `chore: delete the spike, the herdr perf patches and the stale perf results`.** Deletions that do not depend on anything else (D12):
- `git rm -r spikes perf/herdr-patches` (`perf/` empties), `gpui/results` (tracked files: `perf-*.json`, `screens/`; `baselines.json` already moved), `.gitignore` lines 20-21 (`/gpui/results/raw/` and its comment). Root `Cargo.toml` `exclude` loses `"spikes"`.
- `crates/keitora-terminal/src/isolated/session.rs` error text `(run perf/herdr-patches/build.ps1)` and any other doc/comment naming `perf/herdr-patches` (`git grep -n 'perf/herdr-patches'`): the perf fork is owned by W9 (doc 08), so reword to "the keitora-herdr fork build (scripts/herdr-fork-build.py)" and leave the code move to W9.
- `tools/keitora-perf` help text and README sentences that say "through the spike" (`src/cli.rs` two places, `README.md`): reword to "through the harness's stock herdr run" or delete the sentence.
- `docs/adr/0003` mentions `perf/herdr-patches/` historically: left to doc 11.

**Commit C5: `refactor!: remove the Tauri and React app`.** The big deletion, after C3 froze the oracle and C4 prepared the slim Node setup (see "Node" below; the slim `package.json` is part of C5 so `yarn install` and `yarn test` stay green in the same commit).
- Delete: `src-tauri/`, `src/`, `index.html`, `vite.config.ts`, `.harness/`, `tsconfig.node.json`, `scripts/{build-dmg.sh,bundle-overlay.ts,stage-sidecars.mjs,signing.mjs,signing.test.ts,dev-herdr.mjs,dev-herdr.test.ts,gpui-latest-json.ts,gpui-release.lib.ts,gpui-release.lib.test.ts,macos-capture-doctor.sh,macos-local-signing-cert.sh,macos-signing-secrets.sh}`; `crates/keitora-app/assets/reference/` (`keitora-mark.png`, `themes.css`); `tools/keitora-bundle/build.rs` and `src/tauri_compat.rs` (already replaced in C3).
- Edit the root `Cargo.toml`: drop `"src-tauri"` from `members` and the header comment ("the Tauri app").
- `Cargo.lock`: run `cargo metadata --format-version 1 > /dev/null` (it rewrites the lock without the Tauri-only packages; no compile) and commit it. CI's `--locked` then passes.
- Tests that change with the reference assets (verified):
  - `crates/keitora-app/src/focus/topbar.rs`: delete `SOURCE_MARK_PNG` and `the_reference_mark_is_the_react_apps`. In `the_mark_is_twice_its_drawn_size_in_the_sources_aspect`, replace `png_size(SOURCE_MARK_PNG)` with `const SOURCE_MARK_SIZE: (u32, u32) = (473, 431);` (the deleted file's header size, read from it before deletion) and rename the test `the_mark_is_twice_its_drawn_size_in_the_source_marks_aspect`.
  - `crates/keitora-app/src/theme.rs`: delete `css_block`, `the_reference_themes_css_is_the_react_apps` and `every_palettes_tokens_match_themes_css`. They only compare Rust palettes to the React CSS, and `dark_and_light_tokens_match_the_css` (inline literals, no reference file) stays. Fix the module doc and the comments that say `themes.css` is the source: say "the dark and light token sets" with no file.
  - `crates/keitora-updater/src/verify.rs`: delete `the_tauri_app_carries_the_same_key_while_it_exists` and fix the module doc (`//!` lines 11-12) to say the oracle in `tools/keitora-bundle` holds the embedded key.
  - `tools/keitora-bundle`: delete C3's items 6 and the second assertion in item 5.
- Installer (`packaging/nsis/installer.nsi` and `installer.upstream.nsi` stays as published): remove the `!ifdef KEITORA_REPLACES … !endif` block at lines 501-517 (the "replace a Tauri install" kill-and-delete) and make the `WriteRegStr SHCTX "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"` at lines 581-583 unconditional (drop its `!ifdef` wrapper). In `tools/keitora-bundle/src/plan.rs` delete `TAURI_MAIN_BINARY`, `REPLACES_DEFINE`, `Identity::replaces` and the define it feeds; delete their tests in `plan/installer_tests.rs` and `plan/tests.rs` (`git grep -n 'replaces\|REPLACES\|TAURI_MAIN_BINARY' tools/keitora-bundle`). The installer-vs-upstream diff test keeps checking the remaining additions (stop-managed-server, clear `herdr\`).
- `gpui/updater/src/verify.rs`'s Tauri key check, the React-comparison halves of the `topbar.rs`/`theme.rs` tests: above.
- `.gitignore`: line 5 → `!crates/keitora-core/src/activity/progress/fixtures/*.log`; lines 14-15 (`dist`, `dist-ssr`, Vite output) removed. `.vscode/extensions.json`: drop `tauri-apps.tauri-vscode`.
- `.gitattributes`: the comment "(perf/herdr-patches keeps its patches byte-exact)" is dropped (`patches/` has its own rule? it has none today; no rule to move).
- `keitora` (the repo-root launcher script) is unchanged: it builds `-p keitora-cli`.
- `crates/keitora-tasks/src/factory.rs` and `crates/keitora-core/src/lib.rs` doc comments that say "the Tauri app (`src-tauri`)": wording cleanup is W11 (doc 10). The `keitora-app` sibling marker (R1) is read by `keitora-core/src/hooks/claude.rs:331`, `hooks/cli_install.rs:83`, `keitora-tasks/src/config.rs:3495`; none of those read `src-tauri` itself.

**Node: the slim setup (inside C5).**
- `package.json` (every key):
  - remove `version` (it is not a version source any more; `private: true` stays), `dependencies` (all of it), and `scripts`: `dev`, `dev:isolated`, `dev:herdr`, `build`, `bundle-cli`, `tauri:bundle`, `preview`, `tauri`.
  - keep `name`, `private`, `license`, `type: "module"`.
  - `scripts` after: `"release": "tsx scripts/release.ts"`, `"test": "vitest run"`, `"typecheck": "tsc --noEmit"`, `"prepare": "husky"`, `"lint": "biome check scripts vitest.config.ts"`, `"format": "biome format --write scripts vitest.config.ts"`, `"format:check": "biome format scripts vitest.config.ts"`, `"lint:rust": "cargo fmt --all --check && cargo clippy --workspace --all-targets"` (unchanged).
  - `lint-staged`: `"*.ts": "biome check --write --no-errors-on-unmatched --files-ignore-unknown=true"` (was `*.{ts,tsx}`), `"*.rs": "node scripts/rustfmt-staged.mjs"` (unchanged).
  - `devDependencies` after: `@biomejs/biome` (2.5.1), `@tauri-apps/cli` (kept only for `yarn tauri signer generate` in `scripts/updater-signing-key.sh`, which must produce a key in the Tauri signer's format; this is an addition to the brief's list, see Singletonize notes), `@types/node` (add; `^22` to match CI's Node 22), `husky`, `lint-staged`, `tsx`, `typescript`, `vitest`. Removed: `@tailwindcss/vite`, `@types/react*`, `@vitejs/plugin-react`, `tailwindcss`, `vite`.
  - Run `yarn install` once to rewrite `yarn.lock` and commit it; `CI` uses `--frozen-lockfile`, so the lock must match.
- `vitest.config.ts` (new, repo root):
  ```ts
  import { configDefaults, defineConfig } from "vitest/config";

  export default defineConfig({
    test: {
      include: ["scripts/**/*.test.ts"],
      // target/ holds build output, such as the scratch clone the keitora-herdr build script makes.
      exclude: [...configDefaults.exclude, "target/**"],
    },
  });
  ```
  (The old config's `spikes/**/vendor/**` exclude goes with the spike.)
- `tsconfig.json` (replace): `target ES2022`, `module ESNext`, `moduleResolution bundler`, `allowImportingTsExtensions`, `noEmit`, `strict`, `skipLibCheck`, `isolatedModules`, `resolveJsonModule`, `noUnusedLocals`, `noUnusedParameters`, `noFallthroughCasesInSwitch`, `types ["node"]`, `lib ["ES2022"]` (no DOM, no JSX); `include ["scripts/**/*.ts", "vitest.config.ts"]`; no `references`. `tsconfig.node.json` is deleted. (`.mjs` files are not type-checked.)
- `biome.json`: `files.includes` → `["scripts/**/*.ts", "vitest.config.ts"]` (drop the three `src` entries); the `a11y` rule overrides and `javascript.formatter` stay (harmless). `vcs`, `formatter`, `assist` unchanged. Because the scripts were never biome-checked, run `yarn biome check --write scripts vitest.config.ts` after the rewrite in C5 and fix what remains by hand; a formatting-only diff in the rewritten files is expected.
- `.husky/pre-commit` (diff in words): keep the denylist block unchanged, `npx lint-staged` unchanged (its comment "biome on ts/tsx" becomes "biome on scripts/*.ts"), the Rust clippy gate unchanged. The final block changes from "Type-check the frontend when TS/TSX is staged" with `grep -qE '\.(ts|tsx)$'` to "Type-check the scripts when a script or the vitest config is staged" with `grep -qE '^(scripts/.*\.ts|vitest\.config\.ts)$'`, running the same `yarn tsc --noEmit`.
- Release scripts (rewritten in C5, tests in the same commit):
  - `scripts/release.lib.ts`: `BUMPED_FILES` → `["crates/keitora-app/Cargo.toml", "Cargo.lock"]`; `APP_CRATE` → `"keitora-gpui"` (changed to `"keitora-app"` in C8); delete `getPackageJsonVersion`, `setPackageJsonVersion`, `getTauriConfVersion`, `setTauriConfVersion`, `getJsonVersion`, `setJsonVersion` (only those four use them), `readUpdaterPubkey`, `BundleTarget`, `BundleOverlayInput`, `isReleaseTagRef`, `bundleOverlay` (their only caller was `bundle-overlay.ts`). Keep `UPDATER_PUBKEY_PLACEHOLDER`, `isPlaceholderPubkey`, `placeholderPubkeyError` and `UpdaterSigningError`, because `updaterSigProblem` still uses them (`updaterSigProblem` returns `placeholderPubkeyError().message`); narrow `UpdaterErrorCode` to `"UPDATER_PUBKEY_PLACEHOLDER"` (the `UPDATER_KEY_MISSING` arm was only thrown by `bundleOverlay`), and change the placeholder message from `src-tauri/tauri.conf.json` to `crates/keitora-updater/updater-key.pub`. In `release.lib.test.ts` keep the `updaterSigProblem` placeholder test (`/^UPDATER_PUBKEY_PLACEHOLDER: /`). `readVersions`/`bumpFiles` iterate `BUMPED_FILES` and use `getCargoPackageVersion`/`getCargoLockVersion` (already exist). `readGpuiUpdaterPubkey` stays; its error text names `crates/keitora-updater/updater-key.pub` (C2).
  - `scripts/release.ts`: it reads the current version from `versions["package.json"]` (line 169); change to `versions["crates/keitora-app/Cargo.toml"]`. The `readVersionFiles()` helper reads `BUMPED_FILES`, so it follows.
  - `scripts/release.lib.test.ts`: fixtures `FILES`/`TAURI_CONF`/`PACKAGE_JSON` shrink to `{ "crates/keitora-app/Cargo.toml": CARGO_TOML, "Cargo.lock": CARGO_LOCK }`; delete the `tauri.conf.json version`, `package.json version`, `bundleOverlay`, `isReleaseTagRef`, `readUpdaterPubkey` describe blocks; the disagreement message test becomes `"the version files disagree: crates/keitora-app/Cargo.toml 0.3.0, Cargo.lock 0.2.0"`.
  - `scripts/release-route.ts` → `scripts/release-version.ts`, `release-route.lib.ts` → `release-version.lib.ts`, `release-route.lib.test.ts` → `release-version.lib.test.ts` (use `git mv`, then edit). Contents: keep `tagVersion`, `windowsAssets`, `CREATE_FLAGS`, `EDIT_FLAGS`; `releaseAssets(version)` returns `windowsAssets(version)` only; delete `GPUI_WINDOWS_FROM`, `WindowsRoute`, `windowsRoute`, `brandMainVersion`, `macosAssets`. `versionProblems({ tag, appCrate })` returns `["the tag is v<tag> but crates/keitora-app/Cargo.toml is <appCrate>"]` on disagreement (the `package.json` and `brand.rs` comparisons go). The CLI keeps two modes: `--ref <ref>` prints `version=<v>` (empty on a non-tag ref; on a tag it fails before anything builds when the tag and the app crate's version disagree; it reads the version with `getCargoPackageVersion(read("crates/keitora-app/Cargo.toml"))`) and `--check-windows <dir> --version <v>` (renamed `--check-release`) prints what the publish job would upload. Tests, named by behaviour: `reads the version only from a tag ref`; `a tag must equal the app crate's version`; `the release carries exactly the installer and its signature`; `a release is created published, not a prerelease and marked latest`; `a re-run makes the release latest again`.
  - `scripts/cli.ts`: delete `TAURI_CONF`, `committedUpdaterPubkey`, and the `readUpdaterPubkey` import; keep `failCli` and `committedGpuiUpdaterPubkey` (renamed `committedUpdaterPubkey`).
  - `scripts/check-updater-sig.ts`: delete the `existsSync(TAURI_CONF)` branch and its imports; header comment says the key is `crates/keitora-updater/updater-key.pub`.
  - `scripts/updater-signing-key.sh`: stop reading, backing up and writing `src-tauri/tauri.conf.json`; it writes only `crates/keitora-updater/updater-key.pub`. Installed Tauri apps embed the old key, so rotating still follows CONTRIBUTING's "Rotating" rule (doc 11).
  - `scripts/gpui-release-dry-run.ps1` (renamed `release-dry-run.ps1` in C8): drops the `gpui-latest-json.ts` step (`:105`), the `-MainIdentity` switch and the brand read (lines 39-47: the version is `crates/keitora-app/Cargo.toml`'s), and calls `check-release` instead of `check-main-release` (C7 renames the subcommand).
- Check for C5: `yarn install --frozen-lockfile`, `yarn test`, `yarn tsc --noEmit`, `yarn biome ci scripts vitest.config.ts`, `cargo check --workspace --locked`, `cargo test -p keitora-gpui-bundle -p keitora-gpui-updater -p keitora-gpui`.

#### CI, release and hooks (commit C6)

**Commit C6: `ci: ship releases from one workflow`.**

`ci.yml`:
- delete the `frontend` job; add a `scripts` job in its place (the slim `yarn test` is a gate): `runs-on: ubuntu-latest`; steps `actions/checkout@v7`, `./.github/actions/setup-node-yarn`, `yarn biome ci scripts vitest.config.ts`, `yarn tsc --noEmit`, `yarn test`. `rust` (the required check) gains `scripts` in `needs` and in its result check, so it stays the aggregate.
- the Linux prerequisites drop only the Tauri-only libraries (`libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev`); keep `libdbus-1-dev libssl-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig-dev`; the comment "Tauri's Linux libraries, then GPUI's" becomes "GPUI's".
- `rust-main-identity` stays until C7 deletes it.

`release.yml` (rewrite; triggers and secrets unchanged in meaning):
- Triggers: `push: tags: ["v*"]`, `workflow_dispatch`, `schedule: cron "17 6 * * 1"`, and `pull_request` with `paths`: `.github/workflows/release.yml`, `.github/actions/**`, `packaging/**`, `tools/keitora-bundle/**`, `crates/keitora-updater/**`, `crates/keitora-cli/**`, `crates/keitora-app/Cargo.toml`, `scripts/release.lib.ts`, `scripts/release-version.ts`, `scripts/release-version.lib.ts`, `scripts/check-updater-sig.ts`, `scripts/cli.ts`, `scripts/gpui-bundle.ps1` (`bundle.ps1` after C8), `scripts/herdr-fork.json`, `scripts/herdr-fork-build.py`, `rust-toolchain.toml`, `Cargo.lock`, `package.json`, `yarn.lock`. Same `concurrency` (`release-${{ github.ref }}`, no cancel), `permissions: contents: read`, `env` (`HUSKY`, `SAVE_RELEASE_CACHE`, `CARGO_*`), `defaults.run.shell: bash`.
- Jobs:
  1. `version` (was `route`): `ubuntu-latest`, 10 min, no secrets, `needs` none. Output `version`. One step: `yarn --silent tsx scripts/release-version.ts --ref "$GITHUB_REF" | tee -a "$GITHUB_OUTPUT"`. On a tag it fails before anything builds when the tag and `crates/keitora-app/Cargo.toml`'s version disagree.
  2. `sidecar`: `windows-latest`, 90 min, `needs` none, runs on every event. Folds in `gpui-release.yml`'s `sidecar` job (outputs `hosted`; reads `scripts/herdr-fork.json`; "Require a hosted fork" runs `if: steps.pin.outputs.hosted != 'true' && startsWith(github.ref, 'refs/tags/v')`; restores and, when `env.SAVE_RELEASE_CACHE == 'true'` and the restore missed, saves the cache `key: keitora-herdr-${{ runner.os }}-${{ hashFiles('scripts/herdr-fork.json') }}` over `target/keitora-herdr/<id>/work/{zig,zig-cache,target}`; builds with `python scripts/herdr-fork-build.py --jobs 4`; uploads artifact `keitora-windows-sidecar` from `target/keitora-herdr/<id>/sidecar`, `if-no-files-found: error`, 14 days; the build and upload steps run `if: steps.pin.outputs.hosted == 'true'`). This replaces today's tag-only `sidecar`, which only restores the cache; its cache comment ("gpui-release.yml's cache entry") goes.
  3. `windows-build`: `if: ${{ !startsWith(github.ref, 'refs/tags/v') }}`, `needs: sidecar`, `windows-latest`, 120 min, **no environment, no secrets**. Steps: checkout; `setup-rust` with `key-prefix: cargo-release`; `setup-node-yarn`; `actions/download-artifact@v8` of `keitora-windows-sidecar` into `sidecar` when `needs.sidecar.outputs.hosted == 'true'`; "Bundle the app (unsigned)" runs `pwsh scripts/gpui-bundle.ps1 -Jobs 4 @sidecar` (no `-MainIdentity`); upload artifact `keitora-windows-unsigned` from `target/gpui-bundle/` minus `bin/` and `out/`, 14 days; cargo cache save with `trim: target/gpui-bundle` under the `SAVE_RELEASE_CACHE` condition. This is `gpui-release.yml`'s secret-free `build-windows` (`:141`).
  4. `windows-release` (was `build-windows-gpui-release`, renamed): `if: ${{ startsWith(github.ref, 'refs/tags/v') }}`, `needs: [version, sidecar]`, `windows-latest`, 120 min, `environment: release`. Steps unchanged except: drop the route condition; the `-MainIdentity` flag; `setup-rust` `key-prefix: cargo-release`. Secrets used, by name: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (updater key; missing key fails the job), `WINDOWS_CERTIFICATE_PFX`, `WINDOWS_CERTIFICATE_PASSWORD` (optional Authenticode, imported to the user store; thumbprint exported as `KEITORA_WINDOWS_CERT_THUMBPRINT`), variable `vars.KEITORA_WINDOWS_SIGN_COMMAND`. Verifies the ConPTY signatures, bundles and signs (`pwsh scripts/gpui-bundle.ps1 -Jobs 4 -SidecarDir …`), collects `Keitora_<v>_x64-setup.exe` and `.sig` into `$RUNNER_TEMP/keitora-windows`, runs `yarn --silent tsx scripts/release-version.ts --check-release "$out" --version "$VERSION"` and `scripts/check-updater-sig.ts`, uploads artifact `keitora-windows` (14 days). Never saves a cache.
  5. `publish`: `if: ${{ always() && github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v') && needs.version.result == 'success' && needs.windows-release.result == 'success' }}`, `needs: [version, windows-release]`, `ubuntu-latest`, `permissions: contents: write`. Downloads `keitora-windows` into `windows/`; keeps the exact `files=( windows/Keitora_*_x64-setup.exe windows/Keitora_*_x64-setup.exe.sig )` shape (the oracle parses it), requires `${#files[@]} -eq 2`, and creates or updates the release as today: published, not prerelease, `--latest --generate-notes --verify-tag`; a re-run uploads with `--clobber` and runs `gh release edit "$TAG" --latest --draft=false --prerelease=false`. `GH_TOKEN` is `github.token`.
- Deleted jobs: `build-windows`, `build-windows-release`, `build-macos`, `build-macos-release`, `route`'s windows output. The header comment is rewritten (Windows only; macOS paused; one app; tag must match the app crate version).
- The oracle's `release_job_files` reads the new `publish` job (see C3).

`release-check.yml` (`git mv .github/workflows/gpui-release-check.yml .github/workflows/release-check.yml`, retargeted):
- `name: Release check`; `paths:` `crates/**`, `tools/**`, `vendor/**`, `packaging/**`, `Cargo.lock`, `Cargo.toml`, `rust-toolchain.toml`, `.github/actions/**`, `.github/workflows/release-check.yml`; `concurrency.group: release-check-${{ github.ref }}`.
- Job `gpui-release` → `release-build`; `key-prefix: cargo-release-check` (was `cargo-gpui-release`, which two other workflows also used).
- Build step unchanged at C6 (`cargo build --release --locked -p keitora-gpui -p keitora-gpui-perf --features keitora-gpui/perf`); W10b renames the packages, and W9 (doc 08) retargets it at `keitora-harness`.
- Perf smoke baselines comment → `tools/keitora-perf/baselines.json`; artifact name `gpui-perf-smoke` → `perf-smoke`; step wording "GPUI" dropped.
- `scripts/ci-local.ps1`: `$rc = 'release-check.yml'`, the job id `'release-build'`, and the three comment lines naming the baselines path.

Deleted in C6: `.github/workflows/gpui-release.yml`, `.github/workflows/gpui-promote.yml`.

Hooks and local scripts also touched in C6: `.husky/pre-commit` (see Node), `scripts/gpui-release-dry-run.ps1` (its text says it simulates `gpui-release.yml`; it simulates `release.yml`'s `windows-release` now).

#### Preview retired (commit C7)

**Commit C7: `refactor: retire the preview identity`.**
- One brand. `crates/keitora-app/src/shell/brand.rs`: delete `PREVIEW`, `Brand::main_channel`, and `Brand::version`'s `Option`; `MAIN` becomes the only brand, with `version` taken from the app crate (`env!("CARGO_PKG_VERSION")`). **Set `crates/keitora-app/Cargo.toml` `version = "0.6.0"`** (today `0.1.0`; the release scripts now read it, and it is the cutover version above the last Tauri release 0.5.2) and `Cargo.lock`'s `keitora-gpui` entry with it. Because `brand.rs` is shared by `build.rs`, `tools/keitora-bundle` and `gpui/model/src/brand.rs` through `#[path]`, update all four consumers in this commit.
- Delete the `main-identity` feature (`crates/keitora-app/Cargo.toml` and `gpui/model/Cargo.toml`) and every `cfg(feature = "main-identity")`/`cfg(not(feature = "main-identity"))`: keep the `main` arm, delete the `not` arm and its tests. Sites (`git grep -n 'main-identity'`): `main.rs` (two `#[cfg]`s), `shell/identity.rs` (`BRAND`), `shell/first_run.rs` (`ACTIVE` becomes `true`; delete the constant and its checks), `shell/first_run_tests.rs`, `shell/mod.rs`, `real_projects.rs`, `cli.rs` (`IS_MAIN` and its test), `updates.rs`, `focus/tests/daemon_updates.rs`, `build.rs`, `crates/keitora-live/src/wording_tests.rs` (header says it runs with `--features keitora-ui-model/main-identity`; it now always runs). `crates/keitora-ui-model`'s `brand` module (`IS_MAIN`, `pick`, `names_preview`, `THE_APP`) loses its second arm; `pick(preview, main)` calls become the main string. Delete the `rust-main-identity` CI job from C0.
- `tools/keitora-bundle`: delete `Identity` (enum, `Preview` arm, `Identity::Main.cargo_features()`, `MAIN_FEATURE`, `--main-identity` and the `identity` field of `Options`) and `publish_name`'s identity parameter; `run.rs`'s `--features keitora-gpui/main-identity` branch goes. The bundle's CLI already has a preview `check-release <dir>` subcommand (it reads `latest.json` through `release::check_release` and `manifest::parse`); delete it with `latest.json` support (`release::check_release`, `is_updater_payload`'s `latest.json` use and their tests), then rename the main one: `check-main-release <dir> <version>` → `check-release <dir> <version>` (`main.rs`: the three `check-main-release` arms and their help text and the `check_main_release` fn), `src/main_release.rs` → `src/release_check.rs`. `scripts/gpui-bundle.ps1` loses its `-MainIdentity` switch. (The Node script's `--check-release` mode from C5/C6 is a different tool.) The oracle tests lose their `Identity::` arguments and the "preview refuses" assertions.
- `keitora-updater` keeps only the main channel: delete `Channel::Preview`, `PREVIEW_PREFIX` (`channel.rs`), `MANIFEST_URL`, `RELEASE_URL` (`manifest.rs`), the manifest fetch path (`download.rs::fetch_manifest`, `Manifest`, `manifest::parse` and `MANIFEST_CAP`), the preview rules and tests in `transport.rs` (`release_hosts_need_https` fixture URL `…/gpui-preview/latest.json` becomes `…/releases/latest`-shaped), the preview fixtures in `testing.rs` (`ReleaseRig::new`'s `Channel::Preview`, the `/latest.json` route, `ReleaseRig::on`'s `channel` argument) and the `Preview`-named error texts in `lib.rs` (`the_banner_s_errors_name_the_build_s_identity` collapses to "no error text says preview"). `manifest.rs` shrinks to `Platform`, `Candidate`, `NOTES_LIMIT`. `Channel` becomes a constant: remove the enum and have `latest::LATEST_RELEASE_URL` and the asset prefix (`Keitora`) be plain constants.
- Delete the legacy proof-of-concept fallbacks: `shell/identity.rs` `LEGACY_DIR_NAME` and `DataDir::Local { legacy }` with every user (`shell/mod.rs` `StateParams.legacy`, `state_file::migrate_legacy` calls, `real_projects.rs` and `first_run_tests.rs` fixtures that build a `legacy` path); `crates/keitora-terminal/src/scratch.rs` `app_temp_root` (`keitora-gpui-poc`) → `<tmp>\keitora` (so Scratch cwds sit in `<tmp>\keitora\scratch`; old `keitora-gpui-poc` temp folders are simply orphaned), the same in `clip_image.rs` (`<tmp>\keitora\clip`) and the asserts in `allow.rs`, `scratch.rs`, `source/scratch/tests.rs`; `tools/keitora-bundle/src/plan.rs` (the uninstall cleanup entry `$LOCALAPPDATA\keitora-gpui-poc`) and its test in `plan/tests.rs`; `scripts/herdr-fork-build.py` (`("LOCALAPPDATA", "keitora-gpui-poc")` in `refuse_live_home`). Left alone on purpose: `crates/keitora-terminal/src/isolated/session.rs` `FORK_BUILD_DIR` (`keitora-gpui-poc\herdr-build\...`) is where a developer's local keitora-herdr build already lives on disk; W9 (doc 08) owns that file when `isolated/` moves to the harness.
- Remove "Keitora Preview" wording everywhere: `crates/keitora-updater/src/bundle.rs` (`REQUIRED`'s doc, the `KeitoraPreview.app.tar.gz` and `Keitora Preview.app` fixtures → `Keitora.app.tar.gz`, `Keitora.app`), `crates/keitora-app/src/focus/managed.rs` (the `/Volumes/Keitora Preview/Keitora Preview.app/...` test paths), `winres.rs` tests (`product`/`description` strings), `install.rs` fixtures (`KeitoraPreview_0.2.0_x64-setup.exe`), `download.rs` (`NAME`), the `packaging/README.md` prose (also W12).
- The first-run migration from the Tauri app stays. It reads the Tauri app's files on the user's disk at runtime (`%LOCALAPPDATA%\com.keitora.dispatch` and the keystore/state it imports), never `src-tauri/`.

#### Renames (commits C8 and C9, W10b)

W10b runs after C7 and before W7. The model keeps its name: `keitora-ui-model` is not renamed (W7 deletes it).

**Commit C8: `refactor(layout): name the packages and the exe by what they are`.** One mechanical commit; every `use` and `-p` is updated by search and replace, then `cargo check --workspace --all-targets` and the touched crates' tests. Verified old to new:

| Old package (dir) | New package | Rust path in `use` | Other renamed names |
|---|---|---|---|
| `keitora-gpui` (`crates/keitora-app`) | `keitora-app` | none: the crate is bin-only today (no `src/lib.rs`, no `[lib]`), so only the package and bin names change; doc 08 adds the lib and names it `keitora_app` | bin `keitora-gpui` → `keitora-app`; feature names `keitora-gpui/perf`, `keitora-gpui/screenshot` → `keitora-app/perf`, `keitora-app/screenshot` (`ci.yml:96,104`, `ci-local.ps1:55,56,61`, `gpui-perf.ps1:31`, `release-check.yml`) |
| `keitora-ui-backend-api` (`crates/keitora-surfaces`) | `keitora-surfaces` | `keitora_ui_backend_api` → `keitora_surfaces` (about 99 files) | |
| `keitora-ui-backend` (`crates/keitora-live`) | `keitora-live` | `keitora_ui_backend` → `keitora_live` (about 15 files) | bin `gpui-sandbox` in `src/bin/` is deleted in W2 |
| `keitora-ui-backend-mock` (`crates/keitora-demo`) | `keitora-demo` | `keitora_ui_backend_mock` → `keitora_demo` (about 31 files) | |
| `keitora-gpui-updater` (`crates/keitora-updater`) | `keitora-updater` | `keitora_gpui_updater` → `keitora_updater` (about 11 files); `transport.rs` user agent `keitora-gpui-updater/` → `keitora-updater/` | |
| `keitora-gpui-bundle` (`tools/keitora-bundle`) | `keitora-bundle` | `keitora_gpui_bundle` → `keitora_bundle` | bin `gpui-bundle` → `keitora-bundle` (`Cargo.toml [[bin]]`, `scripts/gpui-bundle.ps1`, `gpui-release-dry-run.ps1`, `release.yml`, docs); output folder `target/gpui-bundle/<version>/` → `target/keitora-bundle/<version>/` (the `plan.rs` paths and the asserts in `plan/tests.rs:225,226,307,311`, `release.yml`'s three uses (`target/gpui-bundle/$VERSION`, the `trim:` and the unsigned-artifact paths), `release-check`, `main.rs` doc) |
| `keitora-gpui-perf` (`tools/keitora-perf`) | `keitora-perf` | | bin `gpui-perf` → `keitora-perf` (`release-check.yml` smoke step and trim globs, `ci-local.ps1:63,192`, `gpui-perf.ps1:34`); default `--out target/gpui-perf/latest` → `target/keitora-perf/latest`; temp dir `keitora-gpui-perf` → `keitora-perf` (`isolated/mod.rs` `PERF_DIR`, `guards.rs`, `shell/mod.rs:168` lock name, their tests); the summary JSON's `"app": "keitora-gpui"` → `"keitora-app"` (`perf/src/main.rs`) |
| `keitora-sandbox-fake` (`tools/keitora-fake-agents`) | `keitora-fake-agents` | | `CARGO_BIN_EXE_keitora-sandbox-fake` in five test files, `SANDBOX_FAKE_EXE`, the `keitora-sandbox-fake.exe` strings (`guard.rs`, `sandbox.rs`, `tests/common/mod.rs`) and "run cargo build -p keitora-sandbox-fake" messages (`guard.rs`, `live_dispatch_gated.rs`, `sandbox.rs`, `sessions/tests.rs`), the fake's own role names (`hooks.rs`, `main.rs`) — W3 (doc 03) already renames the marker `keitora-gpui-sandbox.toml`; if W3 has landed, only the package and exe names remain |
| `keitora-ui-model` | not renamed | | |
| `keitora-terminal`, `keitora-stream`, `keitora-core`, `keitora-tasks`, `keitora-cli` | unchanged | | |

- **The exe becomes `keitora-app`** (R1). Sites (all verified; grep `keitora-gpui` and `keitora_gpui`, excluding `vendor/`, `plans/` and `docs/history/`): `crates/keitora-updater/src/install.rs` (`APP_EXE`, both cfg arms; its "refused-name" test changes to refuse any name that is not `keitora-app(.exe)`), `crates/keitora-updater/src/bundle.rs` (`REQUIRED`: `Contents/MacOS/keitora-app`, plus fixtures), `tools/keitora-bundle/src/plan.rs` (`BINARY` → `"keitora-app"`; `run.rs`'s two `plan::BINARY` uses follow), `crates/keitora-terminal/src/scratch.rs` (`APP_IMAGE` and its tests), `winproc.rs` (doc), `crates/keitora-app/src/winres.rs` (the `exe:` and `OriginalFilename` test strings, ``"keitora-gpui.exe"``), `src/shell/identity.rs` (`instance_name` prefix `keitora-gpui-preview-` → `keitora-app-`, and its three assertions), `src/focus/managed.rs` (about ten `eprintln!("keitora-gpui: ...")` prefixes and the `…/Contents/MacOS/keitora-gpui` fixture paths), `crates/keitora-core/src/herdr_bundle.rs` (the `keitora-gpui.exe`/`keitora-gpui` test fixture) and the `shell/mod.rs` perf lock name, `logging.rs` (file names `keitora-gpui.log`, `-live.log`, `-dev-<hash>.log` → `keitora-app*.log`, with the tests) and every `eprintln!("keitora-gpui: …")` prefix in `main.rs`, `shell/*.rs`, `crates/keitora-live/src/real.rs` (→ `keitora-app:`), the `title: Some("keitora-gpui".into())` window title in `main.rs`, `build.rs`'s `.rc` file name `keitora-gpui.rc`, `scripts/gpui-perf.ps1:15,18`, `ci-local.ps1:184,186` (`Get-Process -Name 'keitora-gpui'`), the single-instance and docs prose. Then `git grep -n 'keitora-gpui' -- ':!plans' ':!docs/history' ':!vendor'` must list nothing but historical prose in docs fixed by W12.
- Also rename scripts: `scripts/gpui-bundle.ps1` → `bundle.ps1`, `gpui-perf.ps1` → `perf.ps1`, `gpui-release-dry-run.ps1` → `release-dry-run.ps1`, `gpui-live-snapshot.ps1` → `live-snapshot.ps1`; update `release.yml`, `release-check.yml` path filters, `ci-local.ps1` and prose (`gpui-sandbox.ps1` is replaced by `test-home.ps1` in W3).
- Other `Gpui*` names that don't wrap a gpui type: `keymap.rs` (the `Gpui*` binding names at lines 57 and 131), `crates/keitora-live/src/settings.rs` (lines 251, 381, 407). Legitimate and kept (R18): `InjectorChoice::Gpui` and its CLI value `"gpui"` (`cli.rs`, `focus/drive.rs`), `GpuiTimer`/`GpuiExecutor`, the `a11y.rs` patch identifiers, `gpui_kit`, `gpui-kit/test-support`, `KEITORA_GPUI_VSYNC`, `KEITORA_GPUI_DEVICES`, `KEITORA_GPUI_A11Y`.
- `crates/keitora-app/src/shell/identity.rs` test fixtures that join `"gpui"` (the two `.join("gpui")`) → `"proj"`.
- C3's constant-checking test item 5 changes shape: the installer's exe name `plan::BINARY` + `.exe` now equals `TAURI_MAIN_BINARY`.
- `APP_CRATE` in `scripts/release.lib.ts` and its test fixtures → `"keitora-app"`; `Cargo.lock` regenerates (`cargo metadata`).
- Docs and comments naming old package names are fixed here where they are code comments, and by W12 where they are Markdown.

**Commit C9: `refactor: drop the GPUI prefix from the variables Keitora reads`.** Verified readers (everything else keeps its name):

| Old | New | Read in (symbol) |
|---|---|---|
| `KEITORA_GPUI_DATA_DIR` | `KEITORA_DATA_DIR` | `crates/keitora-app/src/shell/identity.rs` `DATA_DIR_ENV`; `crates/keitora-live/src/managed_cli.rs` `DATA_DIR_ENV`; text in `launch.rs`, `main.rs`, `real_projects.rs`, `first_run.rs` |
| `KEITORA_GPUI_UPDATE_URL` | `KEITORA_UPDATE_URL` | `crates/keitora-app/src/updates.rs` `UPDATE_URL_ENV`; `cli.rs` doc |
| `KEITORA_GPUI_SIDECAR_DIR` | `KEITORA_SIDECAR_DIR` | `tools/keitora-bundle/src/plan.rs` (`SIDECAR_DIR`); `scripts/gpui-release-dry-run.ps1` line 64 |
| `KEITORA_GPUI_LOG` | `KEITORA_LOG` | `crates/keitora-app/src/logging.rs` `FILTER_ENV`; `main.rs` doc |
| `KEITORA_GPUI_LOG_STYLE` | `KEITORA_LOG_STYLE` | `logging.rs` (`write_style`) |
| `KEITORA_GPUI_AFTER_PID` | `KEITORA_AFTER_PID` | `crates/keitora-app/src/relaunch.rs` `AFTER_PID_ENV` |
| `KEITORA_GPUI_MARQUEE` | `KEITORA_MARQUEE` | `crates/keitora-app/src/marquee.rs` `SWITCH_ENV` |
| `KEITORA_GPUI_A11Y` | **unchanged** | Read only in vendored crates (`vendor/gpui-base/src/lib.rs` `keitora_a11y_patches`, `vendor/gpui-pre/src/gpui.rs` `keitora_a11y_replay`). `crates/keitora-app/src/a11y.rs` only mentions it in docs and test strings. The kill switch `KEITORA_A11Y` stays. |
| `KEITORA_GPUI_VSYNC`, `KEITORA_GPUI_DEVICES` | **unchanged** | Vendored (`vendor/gpui-pre-windows/src/{frame_demand,early_devices}.rs`); mentioned in `crates/keitora-perf/src/suites.rs` text |
| `KEITORA_GPUI_SANDBOX`, `KEITORA_GPUI_LIVE_HOME/_TASKS/_EDIT/_AGENTS/_DRIVE` | deleted | W1/W2 (doc 01, doc 02) remove them with the sign-offs; any remaining text hit is fixed here |

Doc 01's `RunSettings` resolves `KEITORA_DATA_DIR`, `KEITORA_UPDATE_URL`, `KEITORA_LOG`, `KEITORA_LOG_STYLE`, `KEITORA_AFTER_PID`, `KEITORA_MARQUEE` in `main` only; C9 renames the constants and every string naming them (tests, `--help` text, `CONTRIBUTING.md` and `README.md` prose go in W12). No aliases. `git grep -n 'KEITORA_GPUI_'` afterwards lists only the three vendored-read names and the vendored text.

#### macOS

The release jobs are gone (C6). Keep `rust-os`'s macOS leg (compile + unit tests). File the follow-up task for the GPUI macOS release (bundle + keitora-herdr macOS) with `./keitora task new "GPUI macOS release (bundle and keitora-herdr)" -d "…"` once the PR is open; no code change.

## Interfaces with other docs

- Provides to every other doc: W10a path moves come first (order step 2), with package names kept so history stays readable. The name bridge above is how docs 01-08 map their final names onto steps 3-7.
- [01-run-settings.md](01-run-settings.md): the env var renames (R18, C9) apply to vars Keitora's crates read; `main` resolves them once. The legacy `DataDir::Local.legacy` removal (C7) touches the `DataDir` type doc 01 may reshape: whichever lands first, the other rebases.
- [06-model-split.md](06-model-split.md): package renames come after W7 for the model only (`gpui/model` keeps its name and place until W7 deletes it); every other package renames in C8, before W7.
- [08-harness.md](08-harness.md): `release-check.yml` is retargeted to the new packages and harness (C6 renames the file, C8 renames the packages, W9 retargets the build step); `tools/keitora-perf`'s exe discovery follows the C8 names.
- [03-test-home.md](03-test-home.md): `tools/keitora-fake-agents` exists from C1 under the package name `keitora-sandbox-fake`; W3's tests and test-home use the directory path until C8 renames the package. `scripts/test-home.ps1` replaces `scripts/gpui-sandbox.ps1`.
- [04-server-and-sessions.md](04-server-and-sessions.md): the installer's `--stop-managed-server` stays; the `focus/managed.rs` prefix and fixture renames are C8.
- [10-parity-and-cleanup.md](10-parity-and-cleanup.md): the first-run migration from the Tauri app stays; stale wording and dead code are cleaned there.
- [11-docs.md](11-docs.md): ADR 0002 amended, 0003 paths, docs referencing renamed paths; `docs/dialogs.md` and `docs/history/FRICTION.md` already moved in C1.
- Release scripts and CI must keep producing Tauri-updater-compatible assets (R16 proves it).

## Validation

- Add a CI baseline that builds and tests the main identity before W2 (C0, R17), green on the current code.
- Freeze the Tauri-updater oracle (C3, R16) into `tools/keitora-bundle` before deleting `src-tauri` (C5).
- Tests named for the work:
  - bundle: `a_tauri_keitora_finds_and_verifies_the_main_identity_release`, `the_tauri_updater_refuses_what_it_must`, `the_main_channel_updater_agrees_with_the_tauri_updater`, `the_release_job_s_mixed_release_serves_both_platforms`, `the_tauri_apps_embedded_facts_are_the_facts_releases_are_checked_with`, `a_tauri_app_reads_releases_from_this_repo`, `the_bundle_icons_are_in_the_packaging_folder`
  - scripts (vitest): `a tag must equal the app crate's version`, `the release carries exactly the installer and its signature`, `a release is created published, not a prerelease and marked latest`, `the version files must agree`
  - updater: `the_installer_refuses_every_name_but_keitora_app` (the refused-name test of `install.rs`, changed with the exe rename)
- Delete `TAURI_MAIN_BINARY`, `Identity::replaces` and their tests (C5); delete the React-comparison tests in `topbar.rs`/`theme.rs` and `verify.rs`'s Tauri key check (C5).
- The rewritten release scripts (`release.lib.ts`, `release-version*`, `cli.ts`, `check-updater-sig.ts`) pass the slim `yarn test`, `yarn tsc --noEmit` and `yarn biome ci scripts vitest.config.ts`.
- The macOS build must compile and its unit tests must pass in CI (`rust-os`); macOS release jobs go; file a follow-up task for the GPUI macOS release (bundle + keitora-herdr macOS).
- The main-identity CI configuration must pass until C7, then `rust-os` is the main-identity configuration.
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
  - `cargo test --workspace`
  - `cargo clippy --workspace --all-targets -D warnings`
  - the main-identity CI configuration
  - the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md). Before each commit: `git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'` are empty.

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

1. **CI baseline** (R17): C0, a main-identity CI configuration, green on the current code.
2. **W10a**: C1 and C2, path moves only, package names kept, build green.
8. **R16 oracle** (C3), then **W10 Tauri removal** (C4, C5), CI/release/scripts (C6), **preview retirement** (C7).
9. **W10b**: package and exe renames (C8), env renames (C9).

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 (C3) before src-tauri is deleted (C5).
- C8 renames every package except `keitora-ui-model`, which W7 deletes.
- C5 needs C3 and C4; C6 needs C5 (the `scripts` CI job runs the slim Node setup); C7 needs C5 (the `Identity::replaces` removal is in C5, the rest of the identity in C7); C8 needs C7.

## Singletonize notes

Calls made while hardening this doc (call / source checked / choice), and open risks.

| # | Call | Source checked | Choice |
|---|---|---|---|
| S1 | Destination of each moved tree | Layout block above; `Cargo.toml`; every crate's `Cargo.toml` | Directory names are the final domain names from C1; packages keep their old names until C8. A "name bridge" table lets docs 01-08 (which use final names) work in steps 3-7. |
| S2 | Where `gpui/model` sits | Doc 06; `gpui/model/Cargo.toml` | Stays at `gpui/model`, package `keitora-ui-model`, workspace member `gpui/model`; moved crates depend on it as `../../gpui/model`. W7's last commit deletes it. |
| S3 | Also move `dialogs.md`, `FRICTION.md`, `baselines.json`, icons, packaging, vendor, patches in C1 | Doc 11 said W12 moves `dialogs.md` | Pure path moves belong in W10a. W12 only edits content and references. |
| S4 | `shell/identity.rs:283,324` | Read the tests | They join `"gpui"` as a folder under a fake `~/.keitora`, not as a repo folder. No W10a fix; W10b changes the fixture to `proj`. The overview's list was wrong about these two. |
| S5 | `signoff_sites.rs` | Read the file | Scans `CARGO_MANIFEST_DIR.parent()` (was `gpui/`, now `crates/`); strings updated; deleted in W2. |
| S6 | `crates/keitora-sandbox-fake` | Doc 03 names `tools/keitora-fake-agents` | Move in C1 as a directory; package rename in C8, so a W3 author uses the path, not the package name. |
| S7 | Vendored text `perf/gpui-patches` | `git grep` in `gpui/vendor` and the patch files | Replace in both trees with one `sed` (same line count) and verify with `patches/apply.ps1 -Check`. Editing only one side would fail `-Check`. |
| S8 | `apply.ps1:42` | Read it | Line 42 is `$Repo` and is right; the vendor join is at line 62 (not cited before). Both fixed. |
| S9 | Oracle location and content | `tauri_compat.rs`, `build.rs`, `release.rs`, `source.rs`, `lib.rs` | Fixture copies of the pure items of `release.rs` and `source.rs`, an integration test, a drift-guard test that disappears with src-tauri, and the embedded Tauri constants (pubkey, identifier, product, install mode, main binary, last version) frozen as constants, replacing the test that read `tauri.conf.json`. |
| S10 | `release.yml` graph | Read both workflows and `release-route.ts` | `version` → `sidecar` → `windows-build` (non-tag) / `windows-release` (tag) → `publish`; macOS jobs deleted; the `publish` job keeps the `files=(…)` shape the oracle parses. |
| S11 | `route` job and `release-route*` scripts | `release-route.lib.ts` | Renamed `version` / `release-version*`: with one app there is no route, only the tag-equals-app-crate-version check. |
| S12 | App crate version | `crates/keitora-app/Cargo.toml` (`0.1.0`), `brand.rs` `MAIN` (`0.6.0`), `release-route.lib.ts` | Set the app crate to `0.6.0` in C7 so "version from the app crate" gives the cutover version. |
| S13 | `@tauri-apps/cli` stays a devDependency | `scripts/updater-signing-key.sh` runs `yarn tauri signer generate` | Kept only for key generation (key format must stay Tauri-signer compatible). Addition to the brief's devDependency list. |
| S14 | Scripts never ran under biome | `biome.json` covers `src` only; `release-route.ts` has lines over 100 chars | A formatting pass over `scripts/` and `vitest.config.ts` is part of C5; expected, not a logic change. |
| S15 | `frontend` CI job | `ci.yml` ran `yarn test` for scripts too | Replaced by a `scripts` job (not just dropped) so the slim `yarn test` stays a gate; `rust` aggregates it. |
| S16 | R18 a11y knob | `git grep KEITORA_GPUI_A11Y` | Read only in vendored crates; keeps its name. The rename of the other six readers is C9. |
| S17 | `KEITORA_UPDATE_REPO` | `git grep` | Read only by `src-tauri`; the GPUI updater has no such override (only `KEITORA_GPUI_UPDATE_URL`). It disappears with Tauri; doc 11 removes the CONTRIBUTING line. |
| S18 | React reference tests | `theme.rs`, `topbar.rs` | More than "halves": `css_block` and `every_palettes_tokens_match_themes_css` also need the CSS and go; the mark test keeps its aspect check against a constant `(473, 431)`. |
| S19 | `.harness/`, `tsconfig.node.json`, `.vscode` Tauri recommendation, `.gitignore` entries | `ls -a`, files read | Added to the deleted/edited lists (the overview did not name them). |
| S20 | `keitora-gpui-poc` temp and local folders | `git grep` | The scratch and clip temp root becomes `<tmp>\keitora`; uninstall cleanup and `refuse_live_home` entries go; `FORK_BUILD_DIR` (a developer's local fork build) is kept and left to W9. |
| S21 | `check-main-release` | `bundle/src/main.rs` | Renamed `check-release` (module `release_check`) in C7 because "main" means nothing with one identity. |
| S22 | CI main-identity job placement | `ci.yml` | Windows only, own cache key, in the `rust` aggregate; deleted in C7. |
| S23 | `check-main-release` rename target | `tools/keitora-bundle/src/main.rs` `subcommand` | A preview `check-release` already exists; it is deleted with `latest.json` support first, then the main one takes the name. |
| S24 | Bundle output folder | `plan/tests.rs`, `release.yml` | `target/gpui-bundle` becomes `target/keitora-bundle` in C8 (no `gpui` in a name); C6's workflow still says `gpui-bundle` until then. |

Open risks:
- **Ordering conflict in the overview:** its constraint says "Package renames after W7", but its numbered list puts W10b (step 9) before W7 (step 10) and docs 03/04/05 use final names in steps 3-7. This doc resolves it as above (name bridge; model excluded from C8). If the gate wants every rename after W7, the name bridge must be extended through W6 and the `use` rewrite in C8 touches the Surfaces/Demo files W6 has already reshaped.
- **R17's first CI run** may expose failures in the never-CI'd main-identity build (C0); the fixes are test-only.
- **`cargo metadata` as the lock refresher** (C5, C8): confirm it rewrites `Cargo.lock` without `--locked`; otherwise run `cargo check --workspace` once in a quiet window.
- **`apply.ps1 -Check`** needs the registry sources of the five vendored crates in the local cargo cache.
- **macOS Tauri users** (installed 0.5.x) will see "release has no macOS arm64 installer" until the follow-up release exists; pinned by the oracle test, accepted by D4.
- **Perf baselines** move with the machine-local file; `tools/keitora-perf/baselines.json` keeps its content.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
