# 0236: Architecture sweep of the GPUI cutover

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

### Run settings (W1)

`keitora_core::run::RunSettings` is resolved once, in `main`, from CLI flags and the environment. It holds:
- the Keitora home, the registry/config home, and the app data folder (keeping today's layout, R3)
- the user home, Claude config dir and Codex home (R7)
- the herdr server: binary, home, socket and pipe names
- the pane env source (R8)
- agent CLI discovery: machine discovery or explicit paths
- the log folder, the update URL, and the reduced-motion and a11y knobs

Defaults follow R4. The test-build refusal follows R5.

Below `main`, nothing reads `KEITORA_*`, `HERDR_*`, `CODEX_HOME` or `CLAUDE_CONFIG_DIR`. Clippy enforces this in the app, live and terminal crates (R18). Today's reads are spread across:
- app `main.rs` (9 sites), `shell/identity.rs:39`, `shell/mod.rs`, `focus/managed.rs`, `real_projects.rs`, `updates.rs:44`, `logging.rs:34,233`, `relaunch.rs:15`, `marquee.rs:11`, `a11y.rs`, `motion.rs:43`
- model `signoff.rs:29,62,95,127,160`
- backend `real.rs`, `hooks.rs:64`, `managed_cli.rs:37`, `settings.rs:83`, `health.rs`, `launch.rs:40,493`, `cli_notice.rs`, `sessions/mod.rs`, `live_dispatch_gated.rs`
- terminal `herdr.rs:34`
- stream `pipe.rs:133-134`

`keitora-tasks`' own env reads (about 25, e.g. `home.rs:42`, `config.rs:64,1105,2101`) stay, because the `keitora` CLI is its own process. The app passes explicit paths instead.

W1 is plumbing only. `Home`'s six constructors collapse in W2, once their modes are gone.

### No sandbox, no sign-offs, no coexistence (W2)

**Delete from production:**
- `gpui/backend/src/sandbox.rs`: the seeders and rails move to W3, the layout constants to R3, and `filter_registry` is deleted.
- the `Sandbox` variants of `SessionMode`, `Tools`, `ViewScope`, `HookPolicy`, `Setup`, `RepairHome`, `WriteDb`, `FlowHome`, `StatusTarget`, `SessionPlace`, `AgentGrammar` and `HomeScope`, then each enum's surviving variant collapses (see the table below)
- `launch.rs`: `KEITORA_GPUI_SANDBOX` and `choose`
- `confine_to_sandbox` (`lib.rs:58`)
- `keitora-tasks`: the global `RESOLVE_POLICY`, `ResolvePolicy::Sandbox` and `ResolveError::OutsideSandbox` (`config.rs:383, 2302-2416`), plus its match in `keitora-cli/src/main.rs:471`
- `flows/guard.rs`: `require_sandbox`, `is_sandbox`, `vet_exe` (fake hash) and `SANDBOX_DIRS`
- `flows/drive.rs`: `open_sandbox_store`
- the sign-offs:
  - `gpui/model/src/signoff.rs`, `LivePermissions` and `LiveOptIns` (`launch.rs:26,176-253`)
  - `live_dispatch_gate` (`tasks.rs:398`)
  - `recovery.rs` `LIVE_LANES_NEED_RELAUNCH*`
  - `real_projects.rs` `choose_live_projects`/`SIGNOFF_REFUSED`
  - every "needs a sandbox until sign-off" refusal
  - Settings → Preview
  - `backend/tests/signoff_sites.rs`
- the app CLI's mode surface: the `sandbox` subcommand, `screenshot --sandbox`, `session-smoke --sandbox` (moves to the harness), `--real-account`, `SandboxTerminals`, and `BackendChoice`/`TerminalsChoice` (`cli.rs:132-220, 599-606, 1065-1087, 1227, 1484-1499`)
- `focus/sandbox.rs` `Plan`/`plan`, and `shell/identity.rs` `DataDir::Sandbox`
- the `gpui-sandbox` bin

**Rename instead of delete.** These carry sandbox names but serve real homes:
- `SandboxUpdatePane` (`flows/agent_update.rs:101-105`) becomes the agent-update pane.
- `keitora_core::agent_updates::SANDBOX_SHELLS` (also used by the live update path, `agent_update.rs:64`) becomes the shells an update pane may open.
- `SANDBOX_SYSTEM_VARS` survives only as the flows' `SYSTEM_VARS` (`guard.rs:46`).

**Which rule survives, per enum and coexistence rule (R13):**

| Today | After |
|---|---|
| `Home` (six constructors, about 12 mode predicates) | One `Home::new(&RunSettings)`. The predicates disappear. The helpers (`codex_home_in`, `transcript_dirs`) take settings. |
| `writable_registry` refuses real data. `set_active_project` writes the app's private `pick` (`real.rs:1419-1426, 2580-2622, 3252`; `drive_serve.rs:758`) | Registry writes go through the existing single read-modify-write save and keep `registry_round_trips_at` (`real.rs:1441`), because the CLI writes the registry too. Set-active writes the registry's `active`, and the private `pick` and `preview.json` go. Health's shown project (`health.rs:317`) then matches. |
| `Setup` never writes `active` and refuses legacy import or worktree removal (`setup.rs:9-15`) | All three are allowed. Legacy import and worktree removal keep a confirm in the UI. |
| `WriteDb` opens existing task DBs only (`tasks.rs:7-9`) | Create is allowed. Migrate is allowed, except that `existing.rs:36-40`'s schema-equality refusal stays when an older CLI could be locked out. Its message drops the "preview" wording. |
| `RepairHome` (health): `RequestPass` refused, `RefreshCli` gated (`health.rs:158,187-190`) | `RequestPass` is allowed. `RefreshCli` keeps `owns_cli`, so a dev build never overwrites the `keitora` on PATH. |
| `StatusTarget` (sandbox file vs the user's own, never-delete) | One target, recreated when no live writer holds it (R15). |
| Lanes fixed at start (`LANES_PENDING`) | Lanes refresh on registry change (R14). |
| `gpui/backend/clippy.toml` (about 50 write bans, reason "the user's own Keitora owns it") | Each ban is re-examined. Bans that protect the user's home from tests stay, with new reasons. Bans that only enforced coexistence go. |
| Deps install/upgrade sandbox-only (#235) | Allowed on the home. The upgrade confirm stays (`deps_upgrade.rs:45`), because it restarts herdr under running sessions. |
| `brand::pick` (about 20 sites; some Main strings are isolation wording, e.g. `health.rs:158`, `setup.rs:30`) | One string each, rewritten so it no longer describes a mode. |

Non-Windows platforms run the same path. macOS releases are paused (D4). The macOS build must compile, and its unit tests must pass in CI.

**Kept as behaviour, because these are correctness rules and not modes:**
- `vet_live_agent`, including its forbidden folders
- the AfterCutover live gate (#234 refines it)
- the status.db writer lease
- the single-instance lock
- the server env scrub
- the registry round-trip check

### Test-support (W3)

`tools/keitora-test-home` is a dev-dependency plus bin, `publish = false`. It depends on core, tasks and surfaces(contract) (R6). It provides:

- **Seeding.** `World` → disk: git repos, `keitora.toml`, task DBs, drives, workflow files. Moved from `sandbox.rs:238-633, 819-872`.
- **Layout.** `<root>/{home,config,data,user,bin,herdr,tmp}`, where `user` is the profile root for R7's homes.
  - The data folder sits inside the root, so live scratch (`<data>\transfer`) is inside it too.
  - Fake agents go to `<root>\bin`, which sits beside `<root>\data` and outside every forbidden folder `vet_live_agent` checks (`sandbox_server.rs:257-271`).
  - Roots containing `( ) & ! % ^ ;` are refused (`:128, 1355`).
- **Fake agents.** Installs `keitora-fake-agents` as `claude.exe`/`codex.exe` (copies of our own build, never system binaries) into `<root>\bin`. It writes their paths into the Test home's registry (`[claude] path` / `[codex] path`) and puts them on PATH.
- **Rails** (moved from production). The overlap check against the user's real `~/.keitora`, `~/.herdr`, `~/.claude`, `~/.codex` and app data folder, plus a marker file. These run on every launch and every in-process build. A test asserts that the rails refuse the real homes. After launch, a check asserts the agent that was launched lies under `<root>\bin` (R7's fallback hazard).
- **Launcher.** Produces `RunSettings`, for in-process tests, or args and env, to spawn `keitora-app` or `keitora-harness`:
  - the homes, the herdr home and pipe names, the pane env `process` (R8)
  - `PATH = <root>\bin` plus system dirs
  - `TMP`/`TEMP` under the root
- **Scripts.** `scripts/test-home.ps1` replaces `scripts/gpui-sandbox.ps1`, and `gpui-live-snapshot.ps1` is re-pointed.

**Fake agent changes** (`keitora-fake-agents`):
- Replace the exact 16-var `SPAWNED_ENV` check (`main.rs:51-68, 182-231, 342-360`) with "no home var points outside the marked root". Live probes inherit the app env, and live transfers pass `LIVE_CHILD_VARS`.
- Strip the autonomy flags before parsing Claude's start (`main.rs:512-519`).
- Replace `ResolvePolicy::sandbox(root)` in its hooks (`hooks.rs:284`) with its own containment check.
- Keep its "refuse outside a marked Test home" self-check as a safety net.
- Rename its marker from `keitora-gpui-sandbox.toml` (`main.rs:48`), and keep a test pinning that it matches test-home's constant.
- Codex rollout emulation is added only if a resume test needs it.

**Suites re-pointed to Test homes** (none are dropped):
- the contract suite's real run (`real_tests.rs:281`, `tests/live_canary.rs:166`)
- `sessions/tests.rs`, `flows/tests.rs`, `live_flow_tests.rs` (the main real-launch-path coverage)
- `health_`, `setup_`, `drawer_`, `tasks_tests.rs`, `launch.rs` tests, `live_gate_tests.rs`, `first_run_tests.rs`
- `tests/sandbox_*.rs`, `sandbox_server/tests.rs`, `tests/live_agents.rs`
- `keitora-sandbox-fake/tests/*`

Each new tools crate enables `keitora-tasks/live-path-guard` in its dev-dependencies, and its bins call `allow_live_paths` only after the rails pass.

### Session→Pane ownership and one server (W4)

**Server.** `keitora-live::server` (R9) owns the herdr server for the home (R2). That covers:
- the lifecycle: adopt-or-own, detached, the Job only for an owned start, ownership checks
- the typed verbs
- the agent vet and launch grammar
- the live gate
- the pane env carrier (R8)

`--stop-managed-server` stops it.

**Sessions.** The app's `SandboxHost` (`app/src/focus/sandbox.rs:272,358`) moves into `keitora-live` as the real `SessionHost`/`PaneIo` adapter. `FakeHost` (`sessions/fake.rs:344`) stays as the second adapter. There is one recovery driver, the backend's: `focus/managed_recovery.rs` and `focus/managed.rs` fold into `keitora-live`.

**Pane source.** The Sessions Surface returns a **pane source** handle for a Session. This is the one new cross-crate type W4 designs. It wraps `keitora-terminal`'s `OwnedPort` plus the binding wait, and its types live in `keitora-surfaces`.

**What `keitora-app` keeps.**
- Outside `main`, the app keeps only UI-side terminal modules: render, source, keys, paste, selection, links, search, clip_image, file_drop, wheel, fit.
- `focus/session_source.rs`'s `Binding`/`SessionMap` use goes behind the pane source.
- Its `locks::lock` use is replaced with a local helper.
- First-run file writes move into `keitora-live`'s `first_run`. Only UI prefs stay app-side.
- `session_smoke.rs`, `focus/isolated.rs` and the perf parts of `focus/drive.rs` move to the harness (W9).

### Guard shrink, #234, #235 (W5, before W4's move)

**`flows/guard.rs` (1817 lines)** shrinks to the rules every run uses: agent vetting, `vet_live_codex` plus the flow env (`SYSTEM_VARS`, `LIVE_CHILD_VARS`), the writer gate, and the Antigravity launch rules.

**`sandbox_server.rs` (2421 lines)** loses `classify_sandbox`, the sandbox profile (`sandbox_profile_env`, `SANDBOX_SHELL_KEYS`, `SANDBOX_PANE_SYSTEM_VARS`, `REAL_ACCOUNT_VARS`, `SERVER_DIR_VARS`), the cleared-env branch and the sandbox grammar. W4 then moves what remains.

**#235** dissolves: the deps service and settings-drawer writes become the only path (`settings.rs:587-589`, `setup.rs:84`, `drawer.rs:141`).

**#234.** The gate's "is Keitora's old herdr up?" check:
- ignores `herdr.exe` processes from other homes
- treats Keitora's old herdr as down when its API pipe is absent and no marker names a live server
- logs managed-server starts

The decision is a pure function, tested over a fake process table. Tests are named for the behaviour, e.g. `a_stock_herdr_in_another_home_is_ignored`. No task IDs appear in names, comments or commits.

### Surfaces and the Demo world (W6, after W7 and W8)

R10 sets the shape. Grouping (R11):

| Surface | Methods (after merges) | Live module(s) |
|---|---|---|
| Sessions | sessions_list, worktree_activity, daemon_status/stats/recovery/list_sessions, session_launch/restart/terminate, stop_all_sessions, daemon_restart/shutdown, reveal_daemon_log, recovery_resume_now/focus/start_fresh, drives_list, drive(DriveAction), drive_swap_report, drive_swaps_confirmed_here, transfer(TransferMode), cancel_transfer, transfer_settled, inject_handoff_summary, pane source (W4), transfer preview + diagnostics (W11) | sessions/*, server, poll, status, hooks, flows/{drive*,transfer} |
| Tasks | board_snapshot, active_tasks, task_get/new/update/done/unclaim/delete/claim/release, dispatch_apply | tasks.rs |
| Projects | list_projects, current_project, projects_overview, worktrees, reorder/set_active/remove_project, reveal_project_root, open_worktree_folder/shell, onboard_project, detect/migrate_legacy, discover/set/create_worktree(s) | registry_view, setup, opener, first_run, core projects |
| Diff | diff_summary, diff_committed, file_diff, diff_revision, diff_base, set_diff_base, diff_watch | diff.rs + core diff Engine |
| Settings | get_settings, save_project/user_settings, set_skip_permissions, commit_settings_to_project, available_providers, health_list (read from the poller), deps_* | drawer, settings, health, managed_cli |
| AgentUpdates | agent_updates_status/check, agent_update_skip/restart/run/close/live_sessions/stop, set_agent_update_check_hours (holds a Sessions handle) | settings.rs (agent updates), flows/agent_update |
| Updates | the existing `Updates` trait (the app's own updates) | keitora-updater |
| Perf | perf_watch() -> PerfLease, perf_snapshot | State.perf |

**Removed from the seam:** `home_dir` (a Run setting), `ui_stub` (Demo knob), `tasks_writable`, `tasks_revision`, `load_board`.

**`RealBackend`'s forwarding table** (`real.rs:2524-3319`) is replaced by per-Surface structs in `keitora-live`. Each holds one shared executor (`Arc<State>` + worker + poller + the `job`/`write`/`session_job` hops, `real.rs:2307, 2426`), so the plumbing is not copied seven times.

**Contract suite.** `Subject.backend` becomes `Subject.keitora: Keitora`. The four macros (`backend_contract!`, `flows_contract!`, `settings_contract!`, `updates_contract!`; 97+6 generated tests today) split into one macro per Surface over the same `make: fn(&World) -> Subject`. Cross-Surface contracts use several fields of one handle.

**Demo world.** `keitora-demo` keeps state, scripted ticks, `fail_next`, the perf sampler and `CLAIM_TICKS` as Demo-only API outside the Surface traits. It calls the shared rules (R12) instead of re-implementing the 18 copied rules listed in the refine notes. "No update is available." moves from src-tauri to the updater.

### Model split (W7, first of the deepening group)

The `gpui/model` crate disappears.

**Types the Surfaces speak go to `keitora-surfaces`:**
- whole modules: `types`, `tasks` (its project-stamp guards go to the app), `diff`, `providers`, `brand` (single identity), `format`, `clock`
- the wire halves of `settings`, `agent_updates`, `updates`, `transfer`, `drive`, `perf`
- `rail_groups::activity_key`
- `deps::HERDR_FLOOR`

**`PaneStatus` and `ThemeKey` go to `keitora-terminal`.**

**View logic goes into `keitora-app`**, named by what it does, merged into existing modules rather than parallel `*_model` files:

| From | To |
|---|---|
| `rail_*` | `rail/{groups,order,expand,drop,menus,titles,announce}` |
| `attention`, `badge`, `session_counts`, `activity`, `stage` | `rail/{attention,badges,counts,activity,stage}` |
| `board_lanes`, `board_dispatch`, `lane_state`, `card_nav`, `tag_filter`, `inspector`, `dispatch_steps` | `board/{lanes,dispatch_menu,lane_state,card_nav,tag_filter,inspector_rows,dispatch_steps}` |
| `diff_rows`, `diff_tree` | `diff/{rows,tree}` |
| `deps`, `health` | `settings/{deps_copy,health_rows}` |
| `recovery` | `banners/recovery` |
| `launch_failure` | `focus/launch_failure` |
| the form, banner and phase halves of `settings`, `agent_updates`, `updates`, `transfer`, `drive`, `perf` | `settings_form`, `agent_update_banner`, `update_banner`, `transfer_phase`, `drive_badge`, `perf_view` |
| `dialogs`, `task_form`, `quit`, `toast`, `resume_notice`, `modifier_hint`, `a11y_labels`, `color`, `window_state`, `keymap`, `marquee`, `layout`, `project_hue` | the existing `dialog/*`, `shell/close`, `toast`, `banners`, `keymap`, `a11y`, `theme`, `state_file` and `marquee` modules |

`validate_worktree_name` moves to `keitora_tasks::rules` (R12). `signoff` is deleted (W2).

### View intents (W8, over today's trait, before W6)

`rail.rs` (18 `cx.spawn` sites), `focus/mod.rs` and `board/mod.rs` stop calling the backend directly. Views emit intents. A controller beside `store.rs` (already a deep, pure module; `route_event` :264) runs the calls and folds the results into the store. Pending and in-flight state lives in the store.

UI tests that assert behaviour (`rail_tests.rs`, `focus/tests.rs`, `banners_tests.rs`) move to driving the store and controller without a window. Tests that assert rendering stay as window tests.

W6 then changes only the controller's calls.

### Harness binary (W9)

- `keitora-app` becomes lib + bin. The shipping bin keeps only user-facing flags (open project, `--home`/settings flags, `stop-managed-server`, update and relaunch plumbing).
- `tools/keitora-harness` owns the following, built over the app lib:
  - demo (the Demo world), perf (`Measure`), smoke, screenshot, scripted and pane-demo (`cli.rs:229-512`, `perf.rs`, `live_perf.rs`, `screenshot.rs`, `scripted.rs`, `focus/session_smoke.rs`)
  - the perf fork (`isolated/`) and `scratch`
- The app's `perf`/`screenshot` cargo features move to the harness.
- Callers switch features and package names: `ci.yml:96,104`, `ci-local.ps1:55-61,184`, `gpui-release-check.yml:51`, `gpui-perf.ps1:15-31`, and `tools/keitora-perf`'s exe discovery (`perf/src/cli.rs:58`, `main.rs:79,441`).

### Layout, Tauri removal, preview retirement (W10)

**Moves (W10a, first).** Path moves only, with package names kept, so history stays readable. Fix the paths that break:
- `[patch.crates-io]`/`exclude` (`Cargo.toml:22-30,46-50`)
- `app/build.rs:23-26`
- `bundle/src/plan.rs:132,134,534`
- `perf/src/baselines.rs:16`, `perf/src/main.rs:74`
- `core/diff/highlight.rs:342`, `diff/mod.rs:861`
- `patches/apply.ps1:42`, the `rustfmt-staged.mjs` vendor skip, `.gitignore:5,21`
- the vendored crates' own path deps
- tests that join `"gpui"`: `topbar.rs:278`, `theme.rs:979`, `verify.rs:157`, `shell/identity.rs:283,324`, `bundle/src/plan/tests.rs:276`
- CI path filters, `-p` names, the version check paths in workflows and scripts
- `perf/gpui-patches/README.md`'s ADR link

`gpui/model` can't move as a unit. Its pieces move in W7.

**Renames (W10b, late, one mechanical commit).** Rename the packages to the layout names and update every `use`. Rename the exe to `keitora-app` (R1), covering:
- `updater/src/install.rs:27-31` (its refused-name test changes)
- `updater/src/bundle.rs:25`
- `bundle/src/plan.rs:108`, `run.rs:117,124`
- `terminal/src/scratch.rs:52`, `winproc.rs:76`
- `winres.rs:82,108`
- the single-instance prefix (`identity.rs:187`, which drops `-preview`)
- `focus/managed.rs:384-394`
- `herdr_bundle.rs:286` fixture
- the docs

Also rename `keitora-gpui:` log prefixes and the log file names, and the `Gpui*` names that don't wrap a gpui type (`keymap.rs:57,131`, `backend/settings.rs:251,381,407`). Keep the legitimate GPUI uses (R18; `InjectorChoice::Gpui`, `GpuiTimer`/`GpuiExecutor`, the `a11y.rs` patch IDs).

**Tauri out.**
- Delete the `src-tauri` member and the files above, plus `bundle/build.rs` and `src/tauri_compat.rs`, *after* R16's oracle is frozen. Also delete `verify.rs`'s Tauri key check and the React-comparison halves of the `topbar.rs`/`theme.rs` tests.
- Remove the installer's `KEITORA_REPLACES` block (`installer.nsi:501-517`), since the exe now has the same name, and make the `MainBinaryName` write unconditional. `TAURI_MAIN_BINARY`, `Identity::replaces` and their tests go.
- CI: drop `frontend` (`ci.yml:122-130`). `rust` stays the aggregate.
- `release.yml`: delete `build-windows`, `build-windows-release`, `build-macos` and `build-macos-release`. Keep `sidecar` and `build-windows-gpui-release` (renamed `windows-release`, unconditional on `v*`). Reduce `route` to "tag == `keitora-app` crate version". Rewrite `publish` to two Windows files, latest, non-prerelease. Fold in `gpui-release.yml`'s secret-free PR build (`:141`) and its herdr-fork cache save, since `release.yml:244` restores it.
- Keep `gpui-release-check.yml`, renamed (e.g. `release-check.yml`) and retargeted to the new packages and harness.
- Delete `gpui-release.yml` and `gpui-promote.yml`.
- Scripts: rewrite `release.lib.ts`'s `BUMPED_FILES` and checks (`:21-26, 326-331`) to `crates/keitora-app/Cargo.toml` + `Cargo.lock`. Rewrite `release-route*`, `cli.ts` (drop `TAURI_CONF`) and `check-updater-sig.ts` (drop the Tauri key comparison).
- `package.json` keeps `release`, `test`, `prepare`, `lint`/`format` on `scripts/`, and `lint:rust`. Its devDeps are husky, lint-staged, tsx, vitest, typescript, biome and @types/node. Its `version` field is no longer a version source.
- The pre-commit hook keeps the denylist, lint-staged, clippy on `.rs`, and `tsc --noEmit` for `scripts/*.ts`.

**Preview retired.**
- One brand: today's `MAIN` (`com.keitora.dispatch`, "Keitora"), with the version from the app crate and no separate `version: Some("0.6.0")`. Delete the `main-identity` feature (`app/Cargo.toml:17`, `model/Cargo.toml:15`) and `Identity::Preview` (`bundle/src/plan.rs:20`).
- `keitora-updater` keeps only the main channel. Delete `Channel::Preview`, `PREVIEW_PREFIX` (`channel.rs:16`), the manifest fetch path, `MANIFEST_URL`/`RELEASE_URL` (`manifest.rs:20-23`), the preview transport rules (`transport.rs:172`), the fixtures (`testing.rs:296-313`) and the `Preview`-named errors (`lib.rs:104-116`). `manifest.rs` shrinks to `Platform`/`Candidate`/`NOTES_LIMIT`. `Channel` becomes a constant.
- Delete the legacy `keitora-gpui-poc` fallbacks: `identity.rs:43`, `terminal/src/scratch.rs:43`, `clip_image.rs`, and the bundle plan.
- Rename the env vars per R18: `KEITORA_DATA_DIR`, `KEITORA_UPDATE_URL`, `KEITORA_SIDECAR_DIR`, `KEITORA_LOG`, `KEITORA_LOG_STYLE`, `KEITORA_AFTER_PID`, `KEITORA_MARQUEE`, and `KEITORA_A11Y_REPLAY` if applicable. The sandbox and `_LIVE_*` vars are deleted. The docs and test strings that name them are updated.
- Remove the remaining "Keitora Preview" wording, including `focus/managed.rs`'s "Keitora Preview.app" paths.
- The first-run migration from the Tauri app (#189) stays. It reads the Tauri app's files on the user's disk at runtime, never `src-tauri/`.

**macOS.** The release jobs go. File a follow-up task for the GPUI macOS release (bundle + keitora-herdr macOS).

### Parity ports, newly enabled operations, dead code (W11)

**Triage of src-tauri.**
- Already covered: status.db publishing (`publish_views`), notifications, clipboard images, Antigravity trust, open folder/shell, quit, CLI install, and every Backend-shaped command.
- Obsolete: `db_watch` (R14 covers the registry part), `latency_probe`, the PTY bridge, the XDG leak notice, `drive_set_open_projects`.

**Ports.**
- **Transfer confirm with preview (M).** Wire `keitora_core::transfer::transcript::build_preview` (`transcript.rs:204`) through the Sessions Surface into the rail's transfer action (`rail.rs:1400`, `pane_overlay_store.rs:836`). The confirmed path is passed to the import.
- **Transfer diagnostics (S).** Move `render_diagnostics`/`diagnostics_text` (`src-tauri/src/transfer_registry.rs:10,48`) into `keitora_core::transfer`. Add "Copy diagnostics" on a failed transfer toast (`pane_overlay_store.rs:520`).
- **Registry refresh on the poll tick (R14).**

**Newly enabled on the user's home** (from W2's table). Each one gets a test through its Surface on a Test home:
- set active and reorder, remove project, diff base
- legacy import and worktree removal (with confirm)
- task DB create and migrate (schema rule)
- `RequestPass`
- deps install and upgrade (with confirm)
- settings writes

**Dead code.**
- Delete: `keitora_tasks::resolve_claude_path` (`config.rs:2719`), `windows_keitora_bin_dir` (`config.rs:3648`, re-export `lib.rs:71`), `keitora_core::platform::process_is_alive`.
- Narrow the src-tauri-only `pub` exports to `pub(crate)`. Each is re-verified with `git grep` at implementation time:
  - `kill_group_kill`, `procs::{cmd_of, hide_window, truncate_at_char_boundary}`, `session::normalize_cpu`
  - `launch_error::sanitize_ui_tokens`, `deps::herdr_var_names`, `projects::project_overview`, `registry::resolved_project_name`, `codex_env::codex_home_dir`
  - `keitora_tasks::{cached_login_path, discover_claude, unix_spawn_path, ProviderSpec}`

**Stale wording.** Comments and strings that describe "the desktop app", "the user's own Keitora", "the preview" or Tauri as present:
- `poll.rs:7,206-208`, `status.rs:1-12,33`, `drive_serve.rs:1,189,217,824`, `cli_notice.rs:9`
- `core/emit.rs:2`, `diff/mod.rs:1`, `diff/watch.rs:12`, `providers.rs:3-4`, `deps/service.rs:1151`, `transfer/flow.rs:485,495`
- `keitora-tasks` `factory.rs:4`, `git.rs:2`, `existing.rs:39`, `config.rs:49-50,2447,6739-6744`, `registry_lossless.rs:5`, `drive.rs:370`, `discovery.rs:115`
- `core/lib.rs:3`, `backend/tasks.rs:11`
- the `herdr_bundle.rs:286,303` fixtures

Rewrites state the behaviour without task IDs. For example, `(#189)` in a comment is dropped.

### Docs (W12)

- GLOSSARY: Running and testing replaces Porting (done in the plan commit). Add a "Keitora handle" entry if W6 keeps that name.
- ADR 0004 (done). Mark `0001-gpui-backend-seam-and-slices` superseded and renumber it to 0005, fixing its in-code mentions. Amend 0002 ("retired; one identity; the exe is `keitora-app`") and 0003's paths (`vendor/`, `patches/`).
- Update README, CONTRIBUTING (including `KEITORA_UPDATE_REPO` at `:263`), AGENTS.md (the tests line: `cargo test --workspace` + `yarn test` for scripts), `docs/build-plan.md`, `.claude/commands/workflow.md` (`yarn tauri dev`, the "app `src-tauri`; frontend `src`" lines, the stage 7 run step) and `.claude/commands/release.md`.
- Move `gpui/dialogs.md` → `docs/dialogs.md`. Fold `gpui/packaging/README.md` and `gpui/perf/README.md` into `packaging/README.md` and `tools/keitora-perf/README.md`.
- New `docs/architecture.md`: the crate map, the Surface seam and the `Keitora` handle, Run settings, Test homes.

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
