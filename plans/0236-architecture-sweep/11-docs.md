# 11 Docs (W12)

## Goal

Bring the glossary, ADRs, READMEs, contributor docs, workflow commands and architecture doc in line with the sweep.

## Context

| # | Question | Decision |
|---|---|---|
| D7 | Preview identity | Retire it fully: one (main) identity, no `gpui-preview` channel or promote workflow. `KEITORA_GPUI_*` becomes `KEITORA_*`, with no aliases. |
| D12 | History | Delete the spike, `perf/herdr-patches`, screens, raw JSON and the React reference assets. FRICTION.md goes to `docs/history/`. Supersede ADR 0001 (slices) and renumber the duplicate 0001. `plans/` stays untouched. |

Related: ADR 0004 (new: isolation is Run settings); 0001-slices is superseded; 0002 and 0003 are amended by this sweep. R1 (the exe becomes `keitora-app`) and R22 (the updater keeps reading `rudoi/keitora` releases, `LATEST_RELEASE_URL`) inform wording; they are quoted below.

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R1 | **The app exe becomes `keitora-app`.** | No GPUI build has ever been published (`gh release list` on both remotes shows only v0.0.1–v0.5.2; no `gpui-v*`/`v0.6*` tags). `keitora-app` is the Tauri exe the installer already replaces (`gpui/bundle/src/plan.rs`, `TAURI_MAIN_BINARY`), so taskbar pins, shortcuts and the uninstall key survive the upgrade. It also keeps the `keitora-app` sibling marker that dev CLI resolution relies on (`keitora-core/src/hooks/claude.rs:331`, `hooks/cli_install.rs:83`, `keitora-tasks/src/config.rs:3495`), which deleting src-tauri would otherwise remove. |
| R22 | **The release source repo is unchanged.** The updater keeps reading `rudoi/keitora` releases (`LATEST_RELEASE_URL`). | Cutting releases is out of scope. The public repo is where the installed Tauri apps look (ADR 0002). |

## Design

### Docs (W12)

W12 runs last (needs every other workstream landed), so it describes the final names: `keitora-app`, `keitora-surfaces`, `keitora-live`, `keitora-demo`, `keitora-updater`, `keitora-bundle`, `keitora-perf`, `keitora-harness`, `keitora-test-home`, `keitora-fake-agents`. Pure path moves of docs already happened in W10a (doc 09, C1): `docs/dialogs.md`, `docs/history/FRICTION.md`, `packaging/README.md`, `tools/keitora-perf/README.md`, `patches/README.md`. W12 edits content and references only.

Two writing rules for every file below: use placeholders only (AGENTS.md: `proj`, `my-game`, `C:/Users/x/...`), and write no task IDs or "Stage N" in anything that is also code or a commit message (docs are exempt, but keep them durable: no "#NNN" in prose either, so nothing churns).

Each file below lists the exact sections to change. Line numbers were checked on `02a51945` and will drift after W1-W11; the section names are the anchors.

#### GLOSSARY.md

- Section "Running and testing" already replaces "Porting" (done in the plan commit). Check it for the final names after W6: **Surface** entry's list ("sessions, tasks, projects, diff, settings, updates") must equal the Surface list W6 landed (doc 05's table). If W6 kept the names `Keitora` (handle) and `Demo world`, keep them.
- **Add** a "Keitora handle" entry after **Surface** (decided: W6 keeps the name, R10):
  - **Keitora handle**: "The one value the views hold: it bundles every Surface and the single event stream, and is built over a Test home, the user's home or the Demo world. Cheap to clone." with `_Avoid_: backend, service locator, context`.
- **Reference app** (under Terminals): reword only if W11 removed the perf live runs it describes (check `docs/history/FRICTION.md`-free wording); otherwise untouched.
- Any entry that says "mock", "preview" or "sandbox" outside an `_Avoid_` line is fixed (current grep: only `_Avoid_` lines, so likely none).

#### docs/adr/ (renumber, supersede, amend)

Renumbering plan (exact commands, one commit `docs(adr): supersede the seam ADR and renumber it`):
1. `git mv docs/adr/0001-gpui-backend-seam-and-slices.md docs/adr/0005-gpui-backend-seam-and-slices.md`. The other `0001-keitora-renders-pane-output-over-its-own-herdr-build.md` keeps 0001 (it is the older, still-current one; D12 only renumbers the duplicate).
2. In `0005-…md`: heading `# 0001 — The GPUI app reaches…` → `# 0005 — The GPUI app reaches the backend through one seam, extracted in slices`; `**Status:** accepted (gpui-poc, 2026-11-28)` → `**Status:** superseded by the Surface seam (architecture sweep, 2026-12-02); accepted (gpui-poc, 2026-11-28). It was numbered 0001 until it was renumbered to remove a duplicate.`; append a closing paragraph:
   `**Superseded.** The 93-method Backend trait became one trait per Surface plus a Keitora handle (docs/architecture.md); MockBackend became the Demo world, which holds state and no rules; the slices finished and src-tauri is gone. The reasons to keep one seam, and to keep UI tests off the real backend, still hold. See ADR 0004 for how a run is isolated.`
3. `0004-isolation-is-run-settings.md` line 4: `ADR 0001 (backend seam and slices, now complete)` → `ADR 0005 (backend seam and slices, numbered 0001 until the sweep; now complete)`.
4. `0002-gpui-preview-identity-and-update-channel.md`:
   - Status line: append ` Amended by the architecture sweep (2026-12-02): the preview identity and the gpui-preview channel are retired; there is one identity (the main one), the exe is keitora-app, and the cutover path below is the live release path.`
   - Heading and Decision stay as history. Add a section `**Amendment (architecture sweep).**` listing: one identity (`com.keitora.dispatch`, "Keitora"); no `gpui-preview` channel, no `gpui-v*` tags, no promote workflow, no `latest.json`; the updater reads GitHub's latest `v*` release (`LATEST_RELEASE_URL`, repo `rudoi/keitora`, unchanged); the exe is `keitora-app.exe`, the Tauri app's own name, so pins and the uninstall key survive; Tauri-updater compatibility is proved by the frozen oracle in `tools/keitora-bundle`; macOS releases are paused until the GPUI macOS release exists.
   - In "The cutover path": `build the GPUI app with its main-identity cargo feature (gpui-bundle --main-identity)` → `build the GPUI app (keitora-bundle); it carries the main identity`; the sentence "break; re-pinning fixes them (see gpui/packaging/README.md)" → "keep working: the exe keeps its name (see packaging/README.md)"; the last sentence "and the preview keeps its gpui-preview channel" is deleted. Keep the numbered discovery steps 1-6 (they describe what installed Tauri apps do and what the oracle freezes) and add the pointer "frozen as test fixtures in tools/keitora-bundle/tests".
5. `0003-vendored-patch-sets-for-upstream-deps.md`:
   - Decision bullet 1: `(perf/herdr-patches/, later perf/gpui-patches/)` → `(patches/)`; add "(herdr's patches were retired when the keitora-herdr fork replaced them; see ADR 0001)".
   - "In use": `perf/gpui-patches/ now carries … vendored copy under gpui/vendor/` → `patches/ carries the GPUI patch sets (five crates), applied as vendored copies under vendor/ through [patch.crates-io]`.
   - Add one line under Status or Consequences: "Amended by the architecture sweep: paths only."
6. `0001-keitora-renders-pane-output-over-its-own-herdr-build.md`: untouched.

Every in-code and doc mention of the renumbered ADR. Verified with `git grep -nE "ADR 0001|ADR-0001|0001-gpui|adr/0001|seam and slices|seam-and-slices" -- . ':!plans'` on `02a51945`: the only hit outside `plans/` and the ADR's own file is `docs/adr/0004-isolation-is-run-settings.md:4` (fixed in step 3). **No Rust, script, workflow or other doc names it**, so the doc's earlier "its in-code mentions" had nothing to fix in code. Re-run the grep after the commit: it must list nothing outside `plans/`. `plans/0094…0104` and `plans/0109…/audit.md` cite `ADR 0001` and the path `docs/adr/0001-gpui-backend-seam-and-slices.md`; `plans/` stays untouched (D12), so those links go stale by design. `plans/0086-…` and `plans/0109-…/audit.md` also cite the *other* 0001 (herdr renders), which keeps its number, so no ambiguity is added.

ADR 0004 is already written ("done"); only the line-4 edit above, plus one check: its Decision says Fake agents go through the production launch path "including its vetting", while D5 removes hash vetting from production. After W2/W3 land, reword to "through the production launch path; production vets nothing by hash" if that is what shipped.

#### README.md

- **3. Install the build tools** (≈ lines 74-84): delete "Tauri's prerequisites page" sentence; keep Rust, Node.js (only for the release scripts and the commit hook), git, Windows C++ Build Tools. Drop the macOS Xcode bullet's claim of a Tauri build (macOS release is paused; keep the compile requirement).
- **4. Build and install Keitora** (≈ 86-104): replace `yarn install` + `yarn tauri:bundle` with `pwsh scripts/bundle.ps1` (Windows; add `-SidecarDir …` note only if the fork is hosted) and say the installer lands in `target/keitora-bundle/<version>/`; the macOS bullet becomes "macOS builds are paused; the GPUI macOS release is tracked as a follow-up". Windows bullet: installer path updated; SmartScreen sentence kept.
- Everything else (CLI, Driving other worktrees, Health, Configuration) is unchanged unless it names `yarn`/Tauri (grep shows none).

#### CONTRIBUTING.md

Sections, in order:
- **Setup**: `yarn install` comment → "installs the release-script tooling and the pre-commit hook". Drop "Xcode Command Line Tools" only if W10 left macOS out of dev setup (it did not: macOS still compiles in CI), so keep it.
- **How it fits together**: replace the Tauri paragraph with the crate map from `docs/architecture.md` in six lines (app, surfaces, live, demo, terminal, core/tasks/cli) and keep the sentence that task logic lives only in `crates/keitora-tasks`.
- **Running a development build**: rewrite around Run settings and Test homes (doc 03's launcher): remove `yarn tauri dev` and `yarn dev:isolated` text, the Vite port, `KEITORA_DEV_HOME` and the "Restart to finish" fragment. New text: an uninstalled build never opens your real home (R4); use `pwsh scripts/test-home.ps1` to create a Test home and print the launch line, or pass `--home`/env explicitly; the "stop strays by PID" paragraph is kept verbatim (it is a standing rule).
- **How Keitora finds herdr**: replace `yarn dev:isolated` mention (≈ line 95) with "a Test home (`scripts/test-home.ps1`)"; keep the rest.
- **Upgrading from ptyd**: unchanged.
- **Commands** table: remove `yarn dev:isolated`/`dev:herdr`, `yarn build`, `yarn tauri:bundle`; `yarn test` → "Release-script tests (Vitest)"; `yarn lint`/`yarn format` → "Biome on `scripts/`"; add `pwsh scripts/bundle.ps1` ("Build the installer"), `pwsh scripts/perf.ps1` ("Perf regression gate"), `pwsh scripts/test-home.ps1` ("Create a Test home"). Keep `cargo test --workspace` and `yarn lint:rust`.
- **Checks**: bullet 1 → "`cargo test --workspace` and `yarn test` (the release scripts) must pass"; bullet 2: "TypeScript is checked by Biome … and `tsc --noEmit`" → "The release scripts are checked by Biome and `tsc --noEmit`"; bullet 3 (CI) → "Clippy and `cargo test` on Windows, macOS and Linux, a main-build leg on Windows, and Biome, `tsc` and `yarn test` for the scripts"; bullet 4 → "and `tsc` when a script changed". Delete the "Recommended editor setup" paragraph's Tauri extension (keep rust-analyzer).
- **Releases** (≈ 148-189): `yarn release` bumps `crates/keitora-app/Cargo.toml` and `Cargo.lock` (no `package.json`/`tauri.conf.json`), commits, tags `v<version>` and pushes; the tag runs `release.yml` (Windows only). Delete the paragraph (≈ 184-188) about `gpui-v<version>`, `gpui-release.yml` and `gpui-promote.yml`. Add: "macOS releases are paused".
- **One-time signing setup** (≈ 190-229): keep the Windows secrets (`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in the `release` environment, `WINDOWS_CERTIFICATE_PFX`, `WINDOWS_CERTIFICATE_PASSWORD`, `KEITORA_WINDOWS_SIGN_COMMAND`); delete the Apple secrets lists (macOS release is paused); note the secrets keep their `TAURI_*` names because the key must stay identical.
- **Updater signing** (≈ 230-268): the public key lives in `crates/keitora-updater/updater-key.pub` only (delete "and, while the Tauri app exists, as `plugins.updater.pubkey`" at ≈ 235-236 and the `tauri.conf.json` mentions at ≈ 247); delete "Local `yarn tauri dev` and `yarn tauri:bundle` need no key…/`createUpdaterArtifacts`/`bundle-overlay.ts`" (≈ 261-262); **delete the `KEITORA_UPDATE_REPO` bullet at ≈ 263** (verified: only the removed Tauri app read it; the GPUI updater has `KEITORA_UPDATE_URL`, which is a test override, so say that instead if the bullet is kept: "`KEITORA_UPDATE_URL` points a dev build's updater at a test server; downloads still verify against the embedded key"); keep the "Rotating" rule (installed Tauri apps embed the old key).
- **Notarization** (≈ 269-291) and **Signed macOS builds** (≈ 292-318): delete both (macOS release is paused; `scripts/build-dmg.sh` and the macOS signing scripts are gone). **macOS permissions (Screen Recording)** (≈ 319-352): delete (it is about `yarn tauri:bundle` and the deleted `macos-*.sh` scripts); the follow-up macOS release task re-adds it for GPUI.
- Last line "Windows installers are unsigned for now" stays.

#### AGENTS.md

- **Tests** section: the line `New logic in the Rust crates ships with #[cfg(test)] coverage … cargo test --workspace and yarn test must stay green.` becomes: `… `cargo test --workspace` must stay green, and so must `yarn test` (the release scripts' Vitest suite).` (It already names both; the change is the parenthetical so nobody expects frontend tests.)
- **Placeholder names** table: add `Unreal targets` row stays; no other change. The `Projects / repos` row keeps `keitora`.
- **No plan or task identifiers**: unchanged.

#### docs/build-plan.md

A 753-line Tauri-era design. Decision: keep it as history with a banner, and update only the two sections that describe the current system.
- Add at the very top (after the title block): `> **Status:** historical. This plan was written for the Tauri app, which has been removed. The current architecture is in docs/architecture.md; the decisions are in docs/adr/. Sections 3 and 8 below were updated to match; the phases in section 9 are kept as the record of how it was built.`
- **§3 Architecture (Tauri)** (≈ 54-91): retitle "Architecture" and replace the Tauri/IPC description with a short pointer paragraph to `docs/architecture.md` (the Backend↔frontend contract subsection is deleted).
- **§8 Repo layout** (≈ 284-319): replace the tree with the final layout (the `crates/` and `tools/` tree from doc 09, five lines of comment each).
- **§9 Phased plan** and **§12 Orchestration harness**: untouched except the `.claude/commands/workflow.md` references, which already match.
- Anywhere else: leave. Do not rewrite history to mention the sweep.

#### docs/windows-backend.md

Its status banner already says "Superseded in part". Append one sentence to the banner: "The Tauri desktop app it describes has been removed (architecture sweep); Windows specifics for the GPUI app are in packaging/README.md and docs/architecture.md." No other edits.

#### docs/github-backend.md, keitora.toml.example

Unchanged (no Tauri/path references).

#### docs/dialogs.md (moved in W10a)

Line 4: `The code is gpui/app/src/dialog/` → `crates/keitora-app/src/dialog/`. Search for any other `gpui/` or "React" comparisons: reword "as React's dialogs sit under its toasts" only in code comments (`crates/keitora-app/src/layers.rs` and `dialog/mod.rs:17`, which names `gpui/dialogs.md` → `docs/dialogs.md`; fix these two comments here, they are code comments but doc-owned references).

#### packaging/README.md (moved in W10a; was gpui/packaging/README.md)

Rewrite by section:
- Title and intro (lines 1-17): "Packaging the app"; delete the preview identity paragraphs; there is one identity.
- **The main identity (the cutover build)** (≈ 18-71): rename "How a release is built"; delete `--main-identity`/`main-identity` text; the exe is `keitora-app.exe`; keep the "Tauri updater finds it" facts (asset names `Keitora_<v>_x64-setup.exe` + `.sig`, in-place replacement, `%LOCALAPPDATA%\Keitora` kept) and point at the oracle (`tools/keitora-bundle/tests/tauri_updater.rs`). Taskbar-pin text: "pins keep working".
- **Signing** (72-95): keep; `TAURI_SIGNING_PRIVATE_KEY` unchanged.
- **No console window**, **The herdr sidecar**: paths only.
- **Using your real projects** (141-259): rewrite around Run settings (doc 01): no sign-offs, no `KEITORA_GPUI_LIVE_*`, no Settings → Preview switches; an installed build uses the real home, an uninstalled one needs explicit settings (R4).
- **Updates** (260-308): one channel; delete the preview channel, `latest.json`, `gpui-preview` text; keep the Tauri-compat verification.
- **Releasing** (309-335): the `v*` tag runs `release.yml`'s jobs (`version`, `sidecar`, `windows-release`, `publish`); delete `gpui-v*`, the draft, `gpui-promote.yml`.
- **What isn't automated here**: macOS release and keitora-herdr macOS are the follow-up.
- Command names: `gpui-bundle` → `keitora-bundle`, `scripts/gpui-bundle.ps1` → `scripts/bundle.ps1`, `target/gpui-bundle` → `target/keitora-bundle` (renamed in W10b).

#### tools/keitora-perf/README.md (moved in W10a; was gpui/perf/README.md)

Retitle "keitora-perf: the perf regression harness"; replace `gpui/app`, `gpui/results/baselines.json`, `gpui/perf/src/suites.rs`, `gpui/results/raw/` with the new paths (`crates/keitora-app`, `tools/keitora-perf/baselines.json`, `tools/keitora-perf/src/suites.rs`, `target/keitora-perf/raw`); the build line `cargo build --release -j 4 -p keitora-app -p keitora-perf --features keitora-app/perf` (or the harness package, per doc 08); `scripts/gpui-perf.ps1` → `scripts/perf.ps1`; the "from `spikes/gpui-term`" reference run row (R3) is reworded or removed with the spike (decide with doc 08: the stock-frames reference now comes from the harness's stock herdr run); the "Live runs" section keeps its isolation rules (the harness still runs on isolated servers).

#### patches/README.md (moved in W10a)

Already edited for paths in W10a. W12 only checks the ADR link (`docs/adr/0003-…` unchanged) and the sentence "perf/herdr-patches" (none left).

#### docs/history/FRICTION.md (moved in W10a)

Add a three-line header: `> **Historical.** The friction log of the GPUI rail port, kept for reasons and measurements. It names paths and crates (gpui/…, keitora-ui-*) that were renamed in the architecture sweep; see docs/architecture.md for the current layout.` No other edits.

#### .claude/commands/workflow.md

- "Source of truth" line `- Crates: task store crates/keitora-tasks; app src-tauri; frontend src.` (line ≈ 36) → `- Crates: task store crates/keitora-tasks; app crates/keitora-app; Surfaces crates/keitora-surfaces; the real adapter crates/keitora-live; the Demo world crates/keitora-demo (docs/architecture.md).`
- **Stage 7 — Testing** (≈ 164-168): `yarn build`/`tsc --noEmit` for frontend; run the app (`yarn tauri dev`) and smoke-test` → `` `cargo test --workspace` and `yarn test`; run the app on a Test home (`scripts/test-home.ps1` prints the launch line) and smoke-test; screenshot UI work through the harness (`keitora-harness screenshot`, doc 08), never against the live home ``; keep the `screencapture` sentence only if still valid on macOS, otherwise drop it.
- Grep the file for `tauri`, `yarn dev`, `src/`: three hits (lines ≈ 36, 166, plus one more at the harness note) are all handled above; any other stays.

#### .claude/commands/release.md

The file describes a local per-platform upload flow that `scripts/release.ts` no longer has (the tag now runs CI; `parseArgs` has no `--overwrite`). Rewrite:
- Intro: "Cut a release with `yarn release` (`scripts/release.ts`). It bumps the version, commits, tags `v{version}` and pushes; the tag runs `.github/workflows/release.yml`, which builds, signs and publishes the Windows installer."
- Preflight: `gh auth status`; `git status --porcelain` (the release commit touches `crates/keitora-app/Cargo.toml` and `Cargo.lock`); drop the macOS signing preflight.
- Flags: exactly one of `--major` / `--minor` / `--patch` / `--set X.Y.Z`, plus `--dry-run`, `--skip-ci-check`; delete the "filling an existing release" and `--overwrite` paragraphs.
- Always dry-run first (kept); execute; report the tag and the Actions run URL (`gh run list --workflow release.yml`), and say the release appears when `publish` finishes.
- Notes: keep the `--set` confirmation note; add "macOS releases are paused".

#### .claude/commands/park.md

Unchanged (no Tauri/path references).

#### docs/architecture.md (new)

Outline (one page each section; prose, no task IDs; about 200 lines total):
1. **What Keitora is** (3 sentences; link GLOSSARY).
2. **Crate map**: the `crates/` and `tools/` tree, one line each, and the dependency direction rules: `keitora-app` → `keitora-surfaces` (+ demo/live injected at `main`); `keitora-live` → `keitora-core`, `keitora-tasks`, `keitora-terminal`, `keitora-surfaces`; `keitora-demo` → `keitora-surfaces`, `keitora-tasks`; `keitora-core` and `keitora-tasks` know nothing of the UI; `keitora-cli` → `keitora-tasks` (and core). GPUI is a dependency only: `vendor/`, `patches/`, `[patch.crates-io]`.
3. **The Surface seam and the `Keitora` handle**: the Surfaces (list from doc 05), the handle's shape, the single event stream, which crate owns rules (`keitora_tasks::rules`, seam rules in `keitora-surfaces`), the Contract suite that runs on both the Demo world and `keitora-live` over a Test home, and how views take only the Surfaces they use.
4. **Run settings**: what they name (home, registry, data folder, herdr server, user/Claude/Codex homes, pane env, agent discovery), resolved once in `main` (R4/R7/R8), "nothing reads env below main", the clippy rule, uninstalled-build default, and how the user's real home is protected in tests (R5, the live-path guard).
5. **Test homes and Fake agents**: layout (`<root>/{home,config,data,user,bin,herdr,tmp}`), the rails, the launcher, `scripts/test-home.ps1`, the launched-agent check; "only test code knows a home is a Test home" (ADR 0004).
6. **The herdr server and Sessions**: one server (adopt-or-own, detached; R2), the Session→Pane link, recovery, the byte-stream client; what survives an app restart.
7. **The harness**: `keitora-harness` modes (demo, perf, smoke, screenshot, scripted, pane-demo) over the `keitora-app` lib; the perf gate (`keitora-perf`).
8. **Release and updates**: one identity (`com.keitora.dispatch`), `keitora-app.exe`, `v*` tag → `release.yml`, updater reads GitHub's latest release (R22), compatibility with installed Tauri apps (oracle), macOS paused.
9. **Decisions**: a list of the ADRs (0001 renders, 0002 identity (amended), 0003 patches (amended), 0004 Run settings, 0005 seam (superseded)) with one line each.
10. **Where to start**: three entries (add a Surface method; add a view; add a test home scenario).
Check at the end: every crate and path named in `architecture.md` exists (`ls`), and the GLOSSARY terms are used as defined.

## Interfaces with other docs

- Needs every other doc to have landed: the docs describe the final crate map ([09-layout-tauri-preview.md](09-layout-tauri-preview.md)), the Surface seam and `Keitora` handle ([05-surfaces-and-demo.md](05-surfaces-and-demo.md)), Run settings ([01-run-settings.md](01-run-settings.md)) and Test homes ([03-test-home.md](03-test-home.md)).
- [09-layout-tauri-preview.md](09-layout-tauri-preview.md) already moved `docs/dialogs.md`, `docs/history/FRICTION.md`, `packaging/README.md`, `tools/keitora-perf/README.md` and `patches/README.md` (W10a) and renamed scripts (`bundle.ps1`, `perf.ps1`, `release-dry-run.ps1`, `live-snapshot.ps1`) and the exe (W10b); this doc edits what they say.
- [08-harness.md](08-harness.md): the harness's command names and the perf README's build line.
- ADR 0001 (seam) has no in-code mentions to fix when renumbered to 0005; the one doc mention is ADR 0004 line 4.

## Validation

- No new logic; no tests are added.
- AGENTS.md's tests line says `cargo test --workspace` + `yarn test` for the scripts, and the slim `yarn test` must pass.
- Docs-only checks (run once, before the commit; none needs a build):
  - `git grep -nE "ADR 0001|0001-gpui|adr/0001|seam and slices" -- . ':!plans'` lists only the two lines inside `docs/adr/0005-…md` (its own history) if any, and nothing else.
  - `git grep -niE "tauri|yarn tauri|src-tauri|gpui-preview|gpui-v|Keitora Preview|KEITORA_GPUI_|gpui/" -- README.md CONTRIBUTING.md AGENTS.md GLOSSARY.md docs packaging tools .claude ':!docs/history' ':!docs/adr/0002*' ':!docs/build-plan.md' ':!docs/windows-backend.md'` lists only deliberate mentions (the three vendored knobs `KEITORA_GPUI_VSYNC/_DEVICES/_A11Y`, the `TAURI_SIGNING_*` secret names, the `Tauri updater` as the thing installed copies run, the oracle).
  - Every path and command a doc names exists: `git ls-files <path>` or `ls` for each, and the scripts (`bundle.ps1`, `perf.ps1`, `test-home.ps1`) exist.
  - No task IDs (`#NNN`) and no real names (placeholders only) in anything edited.
- Every commit builds and runs the touched crates' tests (docs commits trivially; the two code comments fixed here (`layers.rs`, `dialog/mod.rs`) compile).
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

15. **W12**: docs.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

Commit boundaries inside W12 (Conventional Commits, no IDs):
1. `docs(adr): supersede the seam ADR and renumber it to 0005` (the `git mv`, steps 1-3 above)
2. `docs(adr): amend the identity and patch ADRs for the sweep` (0002, 0003)
3. `docs: add the architecture overview and the Keitora handle entry` (`docs/architecture.md`, GLOSSARY)
4. `docs: describe building, running and releasing the one app` (README, CONTRIBUTING, AGENTS, `.claude/commands/{workflow,release}.md`)
5. `docs: bring the packaging, perf and history docs up to date` (`packaging/README.md`, `tools/keitora-perf/README.md`, `docs/dialogs.md` + its two code-comment references, `docs/build-plan.md`, `docs/windows-backend.md`, `docs/history/FRICTION.md` header)

## Singletonize notes

| # | Call | Source checked | Choice |
|---|---|---|---|
| S1 | In-code mentions of ADR 0001 (seam) | `git grep -nE "ADR 0001\|ADR-0001\|0001-gpui\|adr/0001\|seam and slices"` outside `plans/` | None exist in code or other docs; the only hit is `docs/adr/0004…:4`. The doc's "fix its in-code mentions" reduces to that line. `plans/` links go stale by design (D12). |
| S2 | Which 0001 is renumbered | `docs/adr/` listing | `0001-gpui-backend-seam-and-slices` → 0005 (the brief's choice); the herdr-renders ADR keeps 0001. |
| S3 | Who moves `dialogs.md`, the two READMEs, `FRICTION.md` | Doc 09 | Moved in W10a (pure path move); W12 edits content only. This changes the earlier W12 text ("Move gpui/dialogs.md → docs/dialogs.md"). |
| S4 | `KEITORA_UPDATE_REPO` (CONTRIBUTING ≈ line 263) | `git grep` | Only the Tauri app read it; the GPUI updater has `LATEST_RELEASE_URL` and `KEITORA_GPUI_UPDATE_URL` (→ `KEITORA_UPDATE_URL`). The bullet is deleted or replaced by the URL override, not kept as is. |
| S5 | `.claude/commands/release.md` | Read it and `release.lib.ts` `parseArgs` | It describes a local per-platform upload and `--overwrite`, neither of which exists. Rewritten to the tag-driven flow, not merely path-edited. |
| S6 | `docs/build-plan.md` | Read headings | Historical banner plus rewrite of §3 and §8 only. Not a full rewrite (753 lines of phase history). |
| S7 | "Keitora handle" glossary entry | Doc 05 (R10) | Added; the name is kept by W6. If W6 renames it, edit the entry and every mention. |
| S8 | macOS sections of CONTRIBUTING | D4 and `scripts/build-dmg.sh`/`macos-*.sh` deletions | Notarization, Signed macOS builds and macOS permissions are deleted; the macOS follow-up re-adds them for GPUI. |
| S9 | ADR 0004 "including its vetting" | D5 | Flag: re-check wording after W2/W3 land. |
| S10 | `docs/windows-backend.md`, `docs/github-backend.md` | Read headers | Banner sentence only / unchanged. |

Open risks:
- Line numbers in the CONTRIBUTING and README sections are approximate (`≈`) because W1-W11 do not edit them but may add text; anchor on headings.
- `docs/architecture.md` depends on the final shape of W4/W6/W9; write it last and check every named path with `ls`.
- Plans that link `docs/adr/0001-gpui-backend-seam-and-slices.md` will 404 (intended).
