# 0236 Overview: Architecture sweep of the GPUI cutover

This is the overview of the fractured proposal `plans/0236-architecture-sweep.md`. Per-workstream documents are indexed at the end.

**Branch:** `llm/andrew/keitora/0236-architecture-sweep`, cut from `gpui-cutover` (`old-origin`, 6e85d380)
**PR:** against `gpui-cutover` on `old-origin` (the private repo). It lands by rebase-merge and keeps the focused commits.
**Absorbs:** #234 (live gate vs a stock herdr in another home) and #235 (deps and settings writes only work on a sandbox)
**ADRs:** 0004 (new: isolation is Run settings). 0001-slices is superseded; 0002 and 0003 are amended here.
**Freeze:** no other lane lands on `gpui-cutover` until this PR merges.

## Goal

The cutover works, but it still carries the scaffolding it was built with:

- an app-level *sandbox*
- a live/sandbox capability matrix
- "preview beside the user's own Keitora" coexistence rules
- a `gpui/` tree named after the UI framework
- a preview identity
- the whole Tauri/React app

About 61 of the 129 GPUI tasks were spent porting sandbox-only behaviour to real projects, or patching leaks between the two worlds.

After this PR:

- **Keitora has one way to run.** It runs on whatever its Run settings name. Tests and manual checks get isolation through different settings, which test-support code prepares (ADR 0004).
- **Keitora is the user's app.** Nothing defers to "the user's own Keitora": there is no second app to coexist with.
- **The codebase reads as a native Rust app that uses GPUI.** Crates are named by domain. GPUI appears only as a dependency: `vendor/`, `[patch.crates-io]`, `use gpui`.
- **Tauri, React and the preview identity are gone.** The parity gaps they leave behind are ported.
- **These modules are deepened:**
  - the Session→Pane link
  - the 93-method `Backend` trait, which becomes Surfaces
  - the model crate
  - view orchestration, which becomes store intents
  - the harness modes in the shipping CLI

## Decisions from the user (Plan Q&A, 2026-12-02)

| # | Question | Decision |
|---|---|---|
| D1 | PR target | Branch on `old-origin`, PR into `gpui-cutover`. Never push to the public `origin`. |
| D2 | Sign-offs | Delete them all: live permissions, `KEITORA_GPUI_LIVE_*`, and the Settings → Preview switches. The app works fully on its home. |
| D3 | Mock backend | Shrink it to a **Demo world**: state and scripted timing, with no copied rules. Behaviour tests move toward the real code running over a Test home. |
| D4 | macOS | Pause macOS main-channel releases and delete Tauri fully. A follow-up task covers the GPUI macOS release. |
| D5 | Agents under test | Use the real launch path: Fake agents sit on the configured CLI path or PATH. Hash vetting, the sandbox grammar and the sandbox pane profile leave production. |
| D6 | Home-overlap rails | Test-support only; the app trusts its settings. The `cfg(test)` live-path guard in `keitora-tasks` stays. |
| D7 | Preview identity | Retire it fully: one (main) identity, no `gpui-preview` channel or promote workflow. `KEITORA_GPUI_*` becomes `KEITORA_*`, with no aliases. |
| D8 | Tauri-only behaviour | Triage it, port what matters, and delete the rest with a note (W11). |
| D9 | Crate names | Domain names under `crates/`. No `gpui` or `ui-backend` in any name. |
| D10 | Node | Keep a slim Node setup (tsx, vitest, husky, biome on `scripts/`). Release scripts read the version from the app crate. |
| D11 | Extra depth in this PR | Split the model crate. Split `Backend` by Surface. Turn view orchestration into intents on the store. Move harness modes out of the shipping CLI. |
| D12 | History | Delete the spike, `perf/herdr-patches`, screens, raw JSON and the React reference assets. FRICTION.md goes to `docs/history/`. Supersede ADR 0001 (slices) and renumber the duplicate 0001. `plans/` stays untouched. |
| D13 | Concurrency | Freeze `gpui-cutover`. Rebase at the start of implementation and again before staging. |
| D14 | Gates | Auto-advance to `review_gate`. In refine I make the calls myself and list them for review. |
| D15 | Landing | Rebase-merge, keeping the commits. |

## Decisions made during refine (pass 1, for review at the gate)

Each call was checked against the source cited. These are mine, not the user's, so they are listed for review.

| # | Call | Why / source |
|---|---|---|
| R1 | **The app exe becomes `keitora-app`.** | No GPUI build has ever been published (`gh release list` on both remotes shows only v0.0.1–v0.5.2; no `gpui-v*`/`v0.6*` tags). `keitora-app` is the Tauri exe the installer already replaces (`gpui/bundle/src/plan.rs:30`), so taskbar pins, shortcuts and the uninstall key survive the upgrade. It also keeps the `keitora-app` sibling marker that dev CLI resolution relies on (`keitora-core/src/hooks/claude.rs:331`, `hooks/cli_install.rs:83`, `keitora-tasks/src/config.rs:3495`), which deleting src-tauri would otherwise remove. |
| R2 | **One herdr server for the user's home: detached, adopt-or-own.** It is built from `keitora_terminal::managed`'s lifecycle plus `sandbox_server`'s typed verbs and ownership checks. | Today, real projects run on `sandbox_server`'s kill-on-close Job. Its own header says this is sandbox design ("never adopts … deletes the session files so nothing is restored"), stretched over live lanes. GLOSSARY says the herdr server "keeps every Pane alive across Keitora restarts", which matches the Tauri behaviour. Behaviour change: real-project panes now outlive the app. This lands in its own commit with a Test-home smoke. The installer's `--stop-managed-server` stops this server. |
| R3 | **The on-disk layout stays unchanged.** Data folder, `live-herdr\` (resume.db, session flags), `drive-claims.txt`, the state files, and the first-run import targets keep their paths. Only the constants move and get neutral names (out of `signoff.rs::LiveShellLayout`). | The session `server_id()` is the herdr home path (`sessions/mod.rs:487`). It is stamped into drive baselines, and the turn engine ignores other servers' deliveries (`keitora-tasks/src/drive.rs:366-373`). Moving the paths would orphan resume records and in-flight drives for the user's own dogfood install. Keeping them costs nothing. Inert, smoke-only pieces (`shell_env`, `inert_db`) are deleted. |
| R4 | **Uninstalled builds don't default to the real home.** `RunSettings` uses the user's real home by default only when the build is installed (release + bundled herdr, today's `installed()`). A dev or harness run must be given its home: `--home`/env, or `scripts/test-home.ps1`. | Today `cargo run` can never reach live data (`gpui/app/src/real_projects.rs:9-10`). Dropping sign-offs (D2) without this rule would make any `cargo run -p keitora-app` open the user's registry and start panes in their worktrees, which is the "lanes touching the live herdr" incident class. This is a rule about defaults, not a mode: an installed build, or any build given explicit settings, behaves identically. |
| R5 | **In test builds, `RunSettings::resolve` refuses the user's real homes.** This applies under `cfg(any(test, feature = "live-path-guard"))`. | The existing live-path guard only covers env-resolved paths (`keitora-tasks/src/live_guard.rs` header). Explicit-path APIs bypass it. This extends the existing test-build guard. Production is unaffected. |
| R6 | **`RunSettings` lives in `keitora-core` (`keitora_core::run`). `World` lives in `keitora-surfaces` behind its `contract` feature.** `keitora-test-home` depends on core, tasks and surfaces(contract), never on `keitora-live`. | This avoids a dev-dependency cycle: live's unit tests use test-home, so if test-home depended on live, those tests would see two copies of live's types. `World` is read mostly by the contract suite. Demo mode, screenshots and perf use the mock's JSON scenarios, not `World` (`backend-mock/src/lib.rs:42,128`). |
| R7 | **User home, Claude config dir and Codex home are Run settings**, resolved once in `main` (env first, then the OS profile folder). Discovery, hooks, transcripts, update panes and Antigravity trust/hooks all read them from settings. | On Windows, `dirs` ignores `USERPROFILE`/`APPDATA` (the same lesson as the 2026-11 registry clobber). So a launcher setting env vars cannot move them. Worse, the live launcher silently falls back to discovery under the *real* profile when a vet fails (`sessions/launcher.rs:112-136`, `keitora-tasks/src/config.rs:3244-3247`), so a test could launch the user's real CLI. |
| R8 | **Pane env source is a Run setting** (`stock` or `process`, read from `KEITORA_PANE_ENV` in `main`). The server owner re-sets the fork's carrier from it, after the `KEITORA_*`/`GIT_*`/`HERDR_*` scrub. | Today the carrier is scrubbed by the `KEITORA_*` rule and only the sandbox path re-sets it (`sandbox_server.rs:86, 433-436, 495-497`). Without it, the fork lays the HKLM/HKCU environment over pane env (#162's finding). The plan's "the launcher sets the carrier" would otherwise silently do nothing. |
| R9 | **All server code moves into `keitora-live::server`.** That covers spawn, Job, pipe/marker ownership, adopt-or-own, the live gate (incl. #234), typed verbs, agent vet and launch grammar, and the structural single-`Command::new` test. `keitora-terminal` keeps the terminal model, render state, source traits, the pane-attach protocol, paste, and pure pane logic, and has zero `Command::new`. The perf fork (`isolated/`) and `scratch` move to the harness. | Today three owners live in `keitora-terminal` (`managed.rs`, `sandbox_server.rs`, `isolated/`). The backend reaches into `sandbox_server` from about 10 sites (`guard.rs:36-46`, `launch.rs:24`, `real.rs:97,719`, `sessions/*`). |
| R10 | **Surfaces shape: one trait per Surface, plus a concrete `Keitora` handle struct** (`Clone`, with `Arc<dyn Sessions>`, `Arc<dyn Tasks>`, … fields). There is one event stream on the handle. Views take only the Surfaces they use. | The `Updates` trait (`backend-api/src/updates.rs:56`) is already this shape, with its own contract macro. Events cross Surfaces (`mock.rs:1901-1902`; `store.rs:264` folds them all). An accessor trait over the bundle would be shallow, with two implementations that are only bundles. |
| R11 | **Surface grouping** follows the code: see W6's table. Server control (`daemon_*`, `stop_all_sessions`, `recovery_*`) goes in Sessions. `home_dir` becomes a Run setting. `ui_stub` becomes a Demo-only knob. `tasks_writable` and `tasks_revision`/`load_board` (dead) are deleted. Perf becomes one lease (`perf_watch() -> PerfLease`). Drive verbs become `drive(project, driven, DriveAction)`. Transfer/switch become one call with `TransferMode`. | Method census in the refine notes (93 methods, `backend.rs:218-526`). |
| R12 | **Shared rules.** Store-owned refusals (claim/assign/release/done/unclaim, `queued_reason`, `unknown_worktree_refusal`, worktree-name validation) go into a pure `keitora_tasks::rules` module, which `sqlite_backend.rs` and the Demo both call. Seam-level rules go in `keitora-surfaces`: the dispatch gate over the model's `WorktreeSession`, `ALREADY_DISPATCHED`, `IN_PROGRESS`, "nothing to update", "no herdr path given". Core-owned wording (onboarding, deps) is asserted by the contract suite. | `keitora-tasks` is shared with the CLI, so it cannot depend on the seam crate. The Demo picks up `keitora-tasks`, which the app links anyway. The error kinds (`Conflict` vs `Invalid`) get pinned along the way. |
| R13 | **Keitora is the only app.** The rules that exist only because "the user's own Keitora owns it" go. The real hazard rules stay as plain rules (see W2's table). | Adversarial review B1 and I3. Sources: `writable_registry` (`real.rs:1419-1426`), `setup.rs:9-15`, `tasks.rs:7-9`, `health.rs:158,187,317`, `gpui/backend/clippy.toml`. |
| R14 | **Polling stays (2.5 s). The same tick also checks the registry and `keitora.toml` mtimes**, emits a projects event, and refreshes lanes. No watcher thread. | The CLI polls requests every 200 ms with 30–300 s timeouts (`keitora-cli/src/drive.rs:72-161,641`), so nothing assumes near-instant serving. The real loss from dropping Tauri's `db_watch` was registry changes: a project added from the CLI doesn't appear until restart. |
| R15 | **status.db: recreate the file when no live writer holds it** (as the Tauri app did). Keep the lease. Drop the "never delete, shared with every Keitora build" mode. Fix the stale "never reports session rows" header (`status.rs:7-12`). `publish_views` does report them. | `status.rs:98-102`, `publisher.rs:60-63`. A leftover Tauri-era status.db with an older schema would otherwise keep drive and dispatch serving closed forever (`status_store.rs:944-946`). |
| R16 | **Freeze a Tauri-updater oracle before deleting src-tauri.** Copy `src-tauri/src/updater/release.rs`'s discovery and verify logic into `tools/keitora-bundle` test fixtures, so main-identity releases stay provably discoverable by installed Tauri apps. | `bundle/src/tauri_compat.rs:1-13` is today's only proof of the ADR 0002 cutover path. It reads src-tauri at build time. |
| R17 | **CI baseline first.** Before W2, add one CI configuration that builds and tests the main identity. Delete only tests that assert sandbox, sign-off, Shared-gate or preview behaviour (`off_*_still_refuses`, signoff_sites). Re-point real-path suites to Test homes. | CI runs only the preview identity today (`ci.yml:72`). The shipped Main path (`AfterCutover`, `LiveOptIns::all`) has almost no CI coverage. |
| R18 | **Env var renames apply only to vars that Keitora's own crates read.** Knobs read inside vendored or patched GPUI (`KEITORA_GPUI_VSYNC`, `_DEVICES`, and the a11y replay knob if it is read there) keep their names, so the patch sets don't drift. `KEITORA_GPUI_A11Y` → `KEITORA_A11Y_REPLAY` only if Keitora reads it, because `KEITORA_A11Y` is already the kill switch. A clippy `disallowed-methods` rule on `std::env::var`/`var_os` outside `main`/`run` enforces "nothing reads env below main" in the app crates. | Release/identity check §5. Vendored readers: `gpui/vendor/gpui-pre-windows/src/{early_devices,frame_demand}.rs` and others. |
| R19 | **Ordering**: see Dependencies. Pure path moves come first. RunSettings plumbing comes before sandbox removal. The server shrink comes before the server move. Model split → intents over today's trait → Surfaces, so the view call sites are edited once. Package renames are one mechanical commit late. | Adversarial review I5. |
| R20 | **Kept as one PR, in phased commit groups.** The reviewer suggested three stacked PRs; the user chose one PR (D-Q&A). The PR is organized as three commit groups, each green: (a) Run settings + sandbox removal + Test home, (b) layout + Tauri + preview, (c) deepenings. Each group could be cut into its own PR at the gate if wanted. | Adversarial review I7; user decision on PR shape. |
| R21 | **The transfer confirm preview (M) stays in scope.** | It is the one irreversible flow that lost a safety confirm in the port. The core helper is ready (`keitora-core/src/transfer/transcript.rs:204`). |
| R22 | **The release source repo is unchanged.** The updater keeps reading `rudoi/keitora` releases (`LATEST_RELEASE_URL`). | Cutting releases is out of scope. The public repo is where the installed Tauri apps look (ADR 0002). |

## Scope

**In:**

| Workstream | Content |
|---|---|
| W1 | Run settings |
| W2 | Sandbox, sign-off and coexistence removal |
| W3 | Test-support (Test home, Fake agents) |
| W4 | Session→Pane ownership and the single server |
| W5 | Guard shrink, #234, #235 |
| W6 | Surfaces and Demo world |
| W7 | Model split |
| W8 | View intents |
| W9 | Harness binary |
| W10 | Layout, Tauri removal and preview retirement |
| W11 | Parity ports, newly enabled operations, dead code |
| W12 | Docs, glossary, ADRs |

**Out:**
- The GPUI macOS release (follow-up task)
- Porting the release scripts to Rust
- `plans/` cleanup
- Upstreaming patches
- Changes to the keitora-herdr fork
- Release cutting and the release repo
- Renaming `TAURI_SIGNING_*` secrets. That is an optional human step in repo settings, and the key must stay identical.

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
- the Tauri/React app: `src-tauri/`, `src/`, `index.html`, `vite.config.ts` (a standalone `vitest.config.ts` replaces it), `dist/`
- `gpui/`, as a folder
- `spikes/`
- `perf/herdr-patches/`, plus `gpui/results/{screens,raw}` and the `perf-*.json` files (`baselines.json` moves)
- `gpui/app/assets/reference/`
- the preview workflows: `gpui-release.yml`, `gpui-promote.yml`
- the Tauri and preview scripts: `build-dmg.sh`, `bundle-overlay.ts`, `stage-sidecars.mjs`, `signing.mjs` (+ test), `dev-herdr.mjs` (+ test), `gpui-latest-json.ts`, `gpui-release.lib.ts` (+ test), `macos-*.sh`

**Retargeted:** `tsconfig*.json` and `biome.json` now cover `scripts/`.

**Names:**
- `keitora-surfaces`: GLOSSARY "Surface".
- `keitora-live`: the adapter that acts on a home. Its only alternative is the Demo world, so this is a real seam with two adapters, not a mode.
- `keitora-demo`: GLOSSARY "Demo world".
- The exe: R1.

## Dependencies (implementation order, R19)

**Group (a): one way to run**
1. **CI baseline** (R17): a main-identity CI configuration, green on the current code.
2. **W10a**: path moves only, package names kept, build green.
3. **W1**: `RunSettings` plumbing (R4–R8 rules included), with `main` threading it down.
4. **W3 scaffolding**: test-home crate, layout, rails, launcher, Fake agent changes.
5. **W2 + W3, suite by suite**: remove one mode family at a time, moving its tests to Test homes in the same commit. The layout stays frozen (R3).
6. **W5**: guard and server shrink, #234, #235.
7. **W4**: one server in `keitora-live::server` (R2, R9), with the Session host and recovery moved and the pane source added.

**Group (b): framework-agnostic and Tauri-free**

8. **R16 oracle**, then **W10 Tauri removal**, CI/release/scripts, **preview retirement**.
9. **W10b**: package and exe renames, env renames.

**Group (c): deepening**

10. **W7**: model split.
11. **W8**: view intents over the existing trait.
12. **W6**: Surfaces + Demo world + shared rules + contract split.
13. **W9**: harness binary.
14. **W11**: ports, newly enabled operation tests, dead code, wording.
15. **W12**: docs.

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.
- Package renames after W7, so `model` is never renamed only to be split.

## Risks

- **Size.** This is the largest change to the repo. Mitigations:
  - three commit groups, each green
  - focused commits, with moves kept separate from edits
  - stop only on blocking questions
  - the ability to cut each group into its own PR at review (R20)
- **Real-data safety.** Dropping sign-offs enables writes on the user's home. Mitigations:
  - R4: uninstalled builds need explicit settings
  - R5: test builds refuse real homes
  - R7: no silent fallback to the real profile
  - the hazard rules kept in W2's table
  - a test per newly enabled operation (W11)
- **Server lifecycle change (R2).** Panes now outlive the app on real projects. Recovery, quit (keep/stop) and the installer's server stop are smoke-tested on a Test home.
- **Test isolation on this machine.** The user runs a live herdr and Keitora alongside. Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking
- **The real-path suites are Windows-only.** `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- **Releases.** Windows `v*` must keep producing Tauri-updater-compatible assets (R16 proves it). macOS users stop receiving updates (D4).
- **Cold caches.** Expect cold CI caches after the renames. No required status checks are enforced on `gpui-cutover`: the private repo has no branch protection on its plan.
- **W8 balloon risk.** `rail.rs` is 2922 lines and `focus/mod.rs` 2678. Limit W8 to moving the Surface calls and pending state. Leave rendering untouched.

## Open questions

None are blocking. Refine pass 1 settled the original seven (R1, R6, R9, R11, R12, R14, R21), and the gate reviews R1–R22.

## Complexity

**Large.** All stages run.

## Test rigor

Every commit builds and runs the touched crates' tests.

New logic ships with `#[cfg(test)]` coverage:
- `RunSettings` resolution and defaults (R4, R5, R7, R8)
- the Test home rails and the launched-exe check
- the #234 gate decision
- the shared rules (R12) and the Demo calling them
- the Surface contract splits
- intent folding in the store
- registry refresh
- transfer diagnostics and preview
- each newly enabled operation

Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`

The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.

## Index of workstream documents

| Doc | Workstream(s) | R-calls quoted in it |
|---|---|---|
| [01-run-settings.md](01-run-settings.md) | W1 Run settings | R4, R5, R6, R7, R8, R18 (plus R3 for the layout it keeps) |
| [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md) | W2 Sandbox, sign-off and coexistence removal; W5 Guard shrink, #234, #235 | R3, R13, R15 (plus R17) |
| [03-test-home.md](03-test-home.md) | W3 Test-support (Test home, Fake agents) | R5, R6, R7 |
| [04-server-and-sessions.md](04-server-and-sessions.md) | W4 Session->Pane ownership and the single server | R2, R3, R8, R9 |
| [05-surfaces-and-demo.md](05-surfaces-and-demo.md) | W6 Surfaces and Demo world | R10, R11, R12 |
| [06-model-split.md](06-model-split.md) | W7 Model split | R10, R12 (destinations and rules that move) |
| [07-view-intents.md](07-view-intents.md) | W8 View intents | none of its own |
| [08-harness.md](08-harness.md) | W9 Harness binary | R18 |
| [09-layout-tauri-preview.md](09-layout-tauri-preview.md) | W10 Layout, Tauri removal, preview retirement (W10a moves, W10b renames, Tauri out, preview retired, macOS) | R1, R16, R17, R18, R22 |
| [10-parity-and-cleanup.md](10-parity-and-cleanup.md) | W11 Parity ports, newly enabled operations, dead code | R14, R21 |
| [11-docs.md](11-docs.md) | W12 Docs, glossary, ADRs | none of its own |

R19 (ordering) and R20 (one PR, three commit groups) are quoted in this overview, and the dependency list appears in the Ordering section of every doc.

## Cross-doc reconciliation (Singletonize, authoritative)

The hardening pass found conflicts between docs. These rulings override any doc they contradict.
Each affected doc carries a pointer back here.

| # | Conflict | Ruling |
|---|---|---|
| X1 | `sandbox.rs` path helpers (`inside`, `same`, `same_text`, `plain`) are called from surviving production code (guard, hooks, settings, launch, real, setup, pane_io). | They move to `keitora_tasks::path_key` in 03's first commit. 02 must not delete them; it re-points imports. |
| X2 | Where the Run-settings types live: 01 says `keitora_core::run`, 04 mentions a `keitora-run` crate, with `ServerSettings`/`ServerLife`/`PaneEnv` defined in `keitora-live`. | **No `keitora-run` crate.** Every Run-settings type lives in `keitora_core::run`, including `ServerSettings`, `ServerLife` (`Detached`/`KillOnClose`) and `PaneEnv` (`Stock`/`Process`). `keitora-live` consumes them. This keeps R6's acyclic graph (test-home → core, never live). |
| X3 | Server home for a Test home vs R3's default. | `--home ROOT` maps the server home to `<ROOT>/herdr`. Without `--home`, R3's unchanged default `<data>\live-herdr\herdr` applies. `--home` implies `PaneEnv::Process`. 03's launcher passes `--home <root>`. |
| X4 | R9's scope was too broad: `scratch` and half of `isolated/` are production pane-lifecycle and server primitives. | Narrowed R9. Moves to `tools/keitora-harness`: `isolated/session.rs`, `isolated/guards.rs`, the guard-only helpers, `perf/`, and `focus/isolated.rs`'s `PatchedBoot`/`PatchedRun`/`start`. Moves to `keitora-live::server`: process, pipe, marker and Job ownership, plus `OwnedPort` (`server/owned.rs`), `allow.rs`, `herdr.rs`, `job.rs`, `winproc.rs` and the live gate. Anything that `keitora-terminal`'s remaining UI modules (e.g. `clip_image.rs`) import stays in `keitora-terminal`. The rule is: process and pipe ownership leaves the terminal crate, UI-side helpers stay. |
| X5 | 04 says `keitora-surfaces` depends on neither live nor terminal, but `PaneSource` needs `TerminalSource`/`StreamPort`. | `keitora-surfaces` → `keitora-terminal`, `keitora-stream` (one direction). `keitora-terminal` never depends on `keitora-surfaces` (06 keeps it so). `Timer` is already in surfaces. |
| X6 | The overview's numbered order puts W10b (renames) before W7, while its constraint says renames go after W7. | Use the **name bridge** from 09. W10a moves directories to their final names, and packages keep their old names. W10b renames every package **except `keitora-ui-model`**, which W7 dissolves. The constraint becomes: "the model crate is never renamed". Docs 01–08 use final names; read them through 09's bridge table. |
| X7 | The transfer-diagnostics port needs `src-tauri/src/transfer_registry.rs`, which W10 deletes first. | 10's core move (`render_diagnostics`/`diagnostics_text` into `keitora_core::transfer`) is pulled forward to just before 09's Tauri-deletion commit, together with R16's oracle. |
| X8 | `dispatch_gate` shape. | 02 keeps `dispatch_gate(row, live, agent, settling)` with `Gate::NoAgent` when it folds `live_dispatch_gate` in. 05 relies on that shape. |
| X9 | When the harness lib is created. | It is created in 04's first commit (W4), because the perf fork must leave `keitora-terminal` before the server moves to `keitora-live`. 08 (W9) then adds the bin, scenarios and CLI modes. |
| X10 | The fake-agent rename. | 03 renames the package/bin to `keitora-fake-agents` and its directory in W3. 09 (W10a/W10b) skips it. |
| X11 | `session-smoke --sandbox` can't wait for W9 to leave the CLI. | 02's W2-12 swaps the flag for the Run-settings home flag. 08 then moves `session-smoke` to the harness. |
| X12 | Settings 02 needs from 01. | 01's `RunSettings` also carries `ubt_log`, `scan_processes`, `claude_projects`, `agy_state_dir`, the herdr binaries (`stock_bin`, `bin`), the Keitora home, and the `spawn_env` that fills `DepsContext::env`. `keitora_core::run::DataLayout` (`run/layout.rs`) is reserved for 02's W2-0. |
| X13 | `ui_stub` can't be a Demo knob outside the traits (R11). | R11 is amended: `ui_stub` is deleted. Its call sites assert effects instead (05). |
| X14 | Panes need `KEITORA_HOME`/`KEITORA_CONFIG_HOME` for hook rows after the server's `KEITORA_*` scrub. | These pane vars come from `RunSettings`, as explicit pane env (`launch.rs` already passes them per pane). They don't depend on server env inheritance. R8's carrier covers only the fork's env source. |
| X15 | A detached server holds `$INSTDIR\herdr` open during app self-update. | 09's updater/installer path calls `keitora_live::server::stop_installed` before replacing the bundled herdr (04's installer path). |
| X16 | Contract test count. | There are 95 generated tests today (not 124 or 97+6). Only `backend_contract!` takes `&World`. 05 maps all 95 to 8 Surface macros, for a total of 102 with the new tests. |
