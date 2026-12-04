# 0181 — GPUI backend crate rename

The live backend takes the `gpui/backend` path and drops its `-real` suffix, and the mock
backend moves out into its own test/demo support crate. This is a mechanical refactor. It
waits for a quiet window, because every lane that touches the backend would have to rebase
over it.

**Scope of this document:** the plan only. Nothing moves until the orchestrator gives the go.

## What is there today (trunk 5a88066d)

| Path | Package | What it holds | Depends on |
|---|---|---|---|
| `gpui/backend` | `keitora-ui-backend` | **The seam and the mock in one crate.** Seam: `Backend` trait, `Event`, `BackendError`, `Timer`/`ManualTimer`, `Updates`/`UpdatesOff`, `World` (the registry world both backends load), and the contract suites (`contract`, `contract_flows`, `settings_contract`, `updates_contract`, feature `contract`). Mock: `mock.rs` (4.9k lines), `mock_diff.rs`, `mock_settings.rs`, `scenario.rs`, `folders.rs`, the `mock_*_tests.rs` files, `fixtures/*.json`, and four `mock_*_contract` test modules in `lib.rs`. 26 files, about 15.8k lines. | model, futures, serde, serde_json |
| `gpui/backend-real` | `keitora-ui-backend-real` | `RealBackend`, `Home`, sandbox, flows, sessions, first-run migration, hooks, the `gpui-sandbox` bin, `clippy.toml` (bans the process-wide registry calls), and 5 integration tests. 60 files. | seam, model, terminal, keitora-core, keitora-tasks, rusqlite, ureq, windows … |

**Who depends on what**

- `gpui/app` (`keitora-gpui`) uses the seam and the mock in **production code**, not only in tests:
  - `main.rs` always builds a `MockBackend::named(--scenario)`. It is the demo backend, and its
    ticker and scripts run when no real backend is picked.
  - `cli.rs` takes `SCENARIOS` for `--scenario`.
  - `rail.rs` uses `ACTIVITY_POLL`, a mock constant that is really the rail's poll period.
  - `marquee.rs`, `demo.rs` and `screenshot.rs` use the mock too, as do the perf modules
    (`board_perf.rs`, `diff_perf.rs`, `live_perf.rs`, `perf_lease.rs`).
  - It also uses `keitora-ui-backend-real` as a normal dependency, and as a dev-dependency with
    `test-support`.
  - 65 app source files name `keitora_ui_backend`, and 9 name `keitora_ui_backend_real`.
- `gpui/backend-real` uses only the seam: `Backend`, `Event`, `BackendError`, `World`, and the
  contracts in its dev-dependencies. **It never uses the mock.** `World::standard()` is also
  production code here, because `Sandbox::create` and the `gpui-sandbox` bin seed a sandbox
  from it. 36 files name the seam crate.
- `gpui/updater` uses only the seam (`Updates`, `UpdateEvent`, `BackendError`, plus
  `updates_contract` in its dev-dependencies). One source file (`src/release.rs`).
- `crates/keitora-core` has two tests that read the mock's fixtures by path:
  `diff/highlight.rs:342` (`../../gpui/backend/fixtures/diff_sources.json`) and
  `diff/mod.rs:861` (`…/diff_wire.json`).
- Nothing else names these crates: `gpui/perf`, `gpui/bundle`, `src-tauri`, `.github/workflows`,
  `scripts/cross-check.ps1` and `scripts/ci-local.ps1` all build `--workspace` or `-p keitora-gpui`.
  The one exception is `scripts/gpui-sandbox.ps1:33`
  (`cargo run -p keitora-ui-backend-real --bin gpui-sandbox`).
- Path strings inside sources:
  - `gpui/backend-real/tests/signoff_sites.rs` lists `backend-real/src/launch.rs` and
    `backend-real/tests/signoff_sites.rs`. The paths are relative to `gpui/`, at four places.
  - `sandbox.rs:1116` has `include_str!("../../../crates/keitora-sandbox-fake/src/main.rs")`. The
    crate stays at the same depth, so this path does not change.
  - `flows/tests.rs` and `hooks.rs` scan `CARGO_MANIFEST_DIR/src`. These paths are relative and
    do not change.
- No README, AGENTS, CONTRIBUTING, docs or packaging file names these crates. Older `plans/`
  documents do, and they stay as they are: they are history, and the plan exemption covers them.

**What ties the seam to the mock** (all small):

- `world.rs` imports `mock::mock_drive` and `scenario::Scenario`, but only for `World::scenario()`
  and the three tests on it.
- `lib.rs` re-exports the mock and holds the mock's four contract test modules.
- `mock.rs` uses `crate::settings_contract::Saved` in `saved()`, which is already
  `cfg(any(test, feature = "contract"))`. No other crate calls `saved()`.
- `ACTIVITY_POLL` lives in `mock.rs`, but the app's production rail uses it.
- Nothing in the seam side uses `pub(crate)` items of the mock side, and nothing goes the other
  way except `mock_drive`.

## Target layout (recommendation)

```
gpui/backend-api   keitora-ui-backend-api    the seam: Backend, Event, BackendError, Timer,
                                             ManualTimer, Updates, World, ACTIVITY_POLL, and the
                                             contract suites (feature `contract`, unchanged)
gpui/backend       keitora-ui-backend        the live backend (was backend-real): RealBackend,
                                             Home, sandbox, flows, sessions, gpui-sandbox bin,
                                             clippy.toml
gpui/backend-mock  keitora-ui-backend-mock   the mock and demo backend: MockBackend, Action*,
                                             Scenario, SCENARIOS, mock_diff, folders,
                                             fixtures/*.json, the mock's own contract runs
```

Dependency edges: api ← live; api ← mock; api ← updater; api, live, mock ← app. The live crate
**never** depends on the mock, and the mock never depends on the live crate (verified by
`cargo tree`, see Verify).

- **The mock is a normal dependency of `keitora-gpui`, not a dev-dependency.** The demo world,
  screenshots, perf runs and `--updater mock` all ship in the app binary today. Putting the demo
  path behind a `demo` cargo feature is a separate decision (open question 4). This rename does
  not change behaviour.
- **The contracts stay in the api crate, behind `contract`.** They depend only on the seam, and
  the live crate, the mock and the updater all run them.
- **`World` stays in the api crate.** The live backend seeds sandboxes from it at run time.
  `World::scenario()` moves to the mock as `Scenario::from_world(&World)`, together with its three
  tests, so `world.rs` loses both of its mock imports.
- **`ACTIVITY_POLL` moves to `backend-api/src/backend.rs`**, because the rail uses it. The mock
  takes its tick from there (`TICK_MS` stays in the mock and still equals it).
- **No glob re-exports between the crates.** `keitora-ui-backend` (live) must not
  `pub use keitora_ui_backend_api::*`. The reason: after the rename, a stale
  `keitora_ui_backend::Event` should fail to compile loudly, and must never bind silently.
- **Inside the mock crate, keep `crate::…` paths working.** `backend-mock/src/lib.rs` brings the
  api modules in privately (`use keitora_ui_backend_api::{backend, timer, updates, world};`, with
  the contract modules under `cfg(test)`). Then `mock.rs` and its tests keep their
  `crate::backend::…` imports unchanged. That keeps git's rename detection strong for
  `mock.rs`, and makes a lane's in-flight `mock.rs` hunk apply cleanly.

### Alternatives considered

- **Fold the seam into the live crate.** The mock and the updater would then pull keitora-core,
  rusqlite, ureq and windows just to name the trait, and the mock's test cycle would get much
  slower. Rejected.
- **Fold the seam into `keitora-ui-model`.** This saves one crate. But it puts a trait,
  futures and the contract suites into the pure-data crate, and it churns model files that
  in-flight lanes edit (for example `model/src/drive.rs`). Not recommended.
- **Rename paths only and keep the package names** (`gpui/backend` would hold
  `keitora-ui-backend-real`, and `gpui/backend-api` would hold `keitora-ui-backend`). Almost no
  use-path churn, but the folder and package names would contradict each other. This is a
  fallback only, if rebase pain must be minimal.
- **Name the mock crate `gpui/demo` (`keitora-ui-demo`).** This describes its shipped role well,
  but loses the match with `MockBackend`. Open question 2.

## Files that change

**159 files** in total, measured on 5a88066d:

- **86 move:** 26 out of `gpui/backend` and 60 out of `gpui/backend-real`. About 40 of them also
  get a use-path edit.
- **73 are edited in place:** 65 app sources, `gpui/updater/src/release.rs`, two keitora-core
  tests, `Cargo.toml`, `Cargo.lock`, `gpui/app/Cargo.toml`, `gpui/updater/Cargo.toml` and
  `scripts/gpui-sandbox.ps1`.
- **2 are new:** `gpui/backend-mock/Cargo.toml` and `gpui/backend-mock/src/lib.rs`. The mock's
  `lib.rs` is carved out of the old seam `lib.rs`.

Moves:

- `gpui/backend/src/{mock,mock_diff,mock_settings,scenario,folders}.rs`,
  `mock_{tests,board_tests,diff_tests,overlay_tests,settings_tests}.rs` and `gpui/backend/fixtures/`
  go to `gpui/backend-mock/`.
- The rest of `gpui/backend/` goes to `gpui/backend-api/`: `backend.rs`, `contract*.rs`,
  `settings_contract.rs`, `updates*.rs`, `timer.rs`, `world.rs`, `lib.rs` and `Cargo.toml`.
- `gpui/backend-real/` (all of it, `clippy.toml` included) goes to `gpui/backend/`.

Hand edits (small, carried as a patch, see the script):

- `backend-api/src/lib.rs`: drop the mock modules, the mock re-exports and the four
  `mock_*_contract` modules. Rewrite the crate doc. Re-export `ACTIVITY_POLL`.
- `backend-api/src/world.rs`: remove `scenario()`, its tests and the two mock imports.
- `backend-api/src/backend.rs`: add `ACTIVITY_POLL`.
- `backend-mock/src/lib.rs`: module list, `pub use` of the mock surface, the private api module
  imports, the four contract runs (`keitora_ui_backend_api::backend_contract!` and the like),
  and `Scenario::from_world` with its tests.
- `backend-mock/src/mock.rs`: define `ACTIVITY_POLL` by re-export from the api crate.
  `saved()` becomes `#[cfg(test)]`.
- `backend-mock/Cargo.toml`: futures, model, serde, serde_json and the api crate, plus a
  dev-dependency on the api crate with `contract`. `[lints] workspace = true`.
- Three `description` strings: app, api and live.

Mechanical edits:

- Workspace `members`.
- Cargo path dependencies and package names in the app, the updater, the live and mock crates,
  and the live crate's self dev-dependency (`path = "."`).
- `keitora_ui_backend[_real]` use paths in `*.rs`.
- The `backend-real/` strings in `signoff_sites.rs`.
- The two keitora-core fixture paths, which become `../../gpui/backend-mock/fixtures/…`.
- `scripts/gpui-sandbox.ps1` (`-p keitora-ui-backend`).

**Cargo.lock:** no external crate or version changes. The `keitora-ui-backend` stanza becomes
`keitora-ui-backend-api`, and the `keitora-ui-backend-real` stanza becomes `keitora-ui-backend`.
A new `keitora-ui-backend-mock` stanza appears, and the dependency lists of `keitora-gpui`,
`keitora-gpui-updater` and the live crate change. The lock is rewritten offline by the first
`cargo check` (or `cargo metadata --offline`). After that, CI's `--locked` passes. None of the
active lanes change `Cargo.lock` today.

## Steps: three commits, each one builds

The pre-commit hook runs `cargo check`, so a moves-only commit cannot land. Each phase does its
moves (`git mv` first, so history follows) and its rewrites, and commits a tree that builds.
**Phase 2 must come before phase 3,** because phase 3 hands the freed name `keitora-ui-backend`
to the live crate.

1. **`refactor(gpui): move the mock backend into its own crate`**
   - `mkdir gpui/backend-mock/src`, then `git mv` the mock files and `fixtures/` into it.
   - Apply the hand-edit patch: api `lib.rs`, `world.rs`, `backend.rs`, plus the mock's `lib.rs`
     and `Cargo.toml`.
   - Add `gpui/backend-mock` to the members, and to `gpui/app/Cargo.toml` dependencies.
   - Rewrite every `keitora_ui_backend::<mock symbol>` to `keitora_ui_backend_mock::…`, splitting
     use groups (see the symbol table below).
   - Fix the keitora-core fixture paths.
   - `cargo fmt --all`, then `cargo check -j 2 --workspace --all-targets`.
2. **`refactor(gpui): rename the backend seam crate to keitora-ui-backend-api`**
   - `git mv gpui/backend gpui/backend-api`.
   - Package name, members and `../backend"` paths become `../backend-api"`.
   - Rename the word `keitora_ui_backend` (not followed by `_`) to `keitora_ui_backend_api`, and
     the word `keitora-ui-backend` (not followed by `-`) to `keitora-ui-backend-api`.
   - fmt, check.
3. **`refactor(gpui): make the live backend gpui/backend`**
   - `git mv gpui/backend-real gpui/backend`.
   - Package `keitora-ui-backend-real` becomes `keitora-ui-backend`.
   - `keitora_ui_backend_real` becomes `keitora_ui_backend`, and `../backend-real` becomes
     `../backend`.
   - Update the self dev-dependency, the `signoff_sites.rs` strings, `scripts/gpui-sandbox.ps1`
     and the descriptions.
   - fmt, check.

Commit bodies end with the session's `Co-Authored-By:` trailer. No task numbers.

**Symbol table** (the script checks it against each crate's `lib.rs` before rewriting):

- **Mock:** `MockBackend`, `Action`, `ActionKind`, `LoggedAction`, `TransferScript`,
  `TypedPrompt`, `CLAIM_TICKS`, `DOWNLOAD_STEP(S)`, `DOWNLOAD_TOTAL`, `MOCK_CURRENT_VERSION`,
  `PERF_*`, `SCRIPT_STEP`, `TICK_MS`, `Scenario`, `SCENARIOS`, and the modules `mock`,
  `mock_diff`, `scenario`, `folders`.
- **Api:** everything else the seam exports today, plus `ACTIVITY_POLL`.
- **Live:** `RealBackend`, `Home`, `Opener`, `OsOpener`, `RecordingOpener`, `SessionHost`,
  `SessionMap`, `Host*`, `PaneIo`, `FakeHost`, `SwitchHeadroom`, `SessionTuning`,
  `quick_recovery`, `quick_tuning`, `recovery_snapshot`, `confine_to_sandbox`,
  `allow_live_paths`, and the modules `cli_notice`, `diff`, `first_run`, `flows`, `hooks`,
  `launch`, `opener`, `real`, `sandbox`, `sessions`.

These three sets are disjoint today. The script aborts if they ever overlap.

### Script outline (`rename.py`, regenerated against the current trunk)

Kept with the plan, not in `scripts/`; it is a one-off. Run it with `python -I`. It is pure
text plus `git`; the only cargo calls are the checks.

```text
rename.py [--phase 1|2|3|all] [--rewrite-only] [--no-check]

preflight:
  - clean tree; HEAD is the rename branch rebased on the current trunk; record trunk SHA
  - detect the phase already reached from the tree (backend-mock/? backend-api/? backend-real/?)
    and skip phases that are done (idempotent per phase)
  - quiet-minute gate (no UnrealBuildTool/cl/link for 60 s, >= 12 GB free) before any cargo call
  - parse pub items of gpui/backend/src/lib.rs (and backend-real's) -> verify the symbol table
    covers every exported name and the three sets are disjoint; abort with the diff if not

phase 1 (skip moves under --rewrite-only):
  git mv the mock files + fixtures -> gpui/backend-mock/
  git apply --3way plans/0181-gpui-backend-crate-rename/phase1.patch  (the hand edits)
    -> on conflict stop: trunk changed lib.rs/world.rs/backend.rs; redo those hunks by hand
  toml_edit-free text edits: members, gpui/app/Cargo.toml dep line
  for every tracked *.rs outside gpui/backend-mock:
    split `use keitora_ui_backend::{...};` groups (brace-aware, multi-line, nested) by first
    path segment into api and mock groups; rewrite inline `keitora_ui_backend::<Sym>` by the table
  fix the two keitora-core fixture paths
  cargo fmt --all; cargo check -j 2 --workspace --all-targets --offline; commit

phase 2:
  git mv gpui/backend gpui/backend-api
  regex over tracked *.rs:   \bkeitora_ui_backend\b(?!_)  -> keitora_ui_backend_api
  regex over Cargo.toml:     \bkeitora-ui-backend\b(?!-)  -> keitora-ui-backend-api
                             "\.\./backend"               -> "../backend-api"
  root members; fmt; check; commit

phase 3:
  git mv gpui/backend-real gpui/backend
  regex over tracked *.rs:   keitora_ui_backend_real -> keitora_ui_backend
  regex over Cargo.toml/ps1: keitora-ui-backend-real -> keitora-ui-backend ; ../backend-real -> ../backend
  signoff_sites.rs: "backend-real/ -> "backend/ ; root members; descriptions; fmt; check; commit

post: git grep must find no backend-real / keitora_ui_backend_real / keitora-ui-backend-real
      outside plans/; print the per-phase commit SHAs for the lanes' stepwise rebase
```

`--rewrite-only --phase N` runs only that phase's text rewrites, with no moves and no patch, on a
lane's own branch (see below). Each phase's regex is safe only in the state that phase leaves.
For example, phase 2's rename must never run after phase 3 has given `keitora_ui_backend` its new
meaning. That is why the lanes rebase one phase at a time.

## Rebase pain

Active lanes when this plan was written (`./keitora task list`):

| Lane | Branch state | Overlap with the rename |
|---|---|---|
| #193 live CLI flows | 7 commits on an older trunk, plus a large uncommitted change | Edits 13 live-crate files: `flows/{guard,transfer,agent_update,fakes,mod,tests}.rs` (guard +669), `real.rs` +284, `launch.rs`, `settings.rs`, `live_dispatch_gated.rs`, `real_tests.rs`, `sessions/{mod,tests,pane_io}.rs`. Adds `sessions/live_flow_tests.rs` (1,008 lines, new). Also touches 3 app files that name both crates (`focus/sandbox.rs`, `focus/session_smoke.rs`, `real_projects.rs`). **Heaviest.** |
| #200 drive swap | 7 commits on 81c4bdeb | Live crate: `flows/{drive,drive_serve,mod,tests}.rs`, `real.rs`, `sessions/tests.rs`, new `flows/drive_swap.rs`. **Seam: `backend.rs`, `contract.rs`, `lib.rs` (adds `SWAP_NOT_WAITING` to the re-export, which is a sure conflict, since `lib.rs` is carved up), and `mock.rs` +67.** App: `store.rs`, `pane_overlay_store*.rs`. |
| #195 status publish | no commits; uncommitted | Live crate: `launch.rs`, `real.rs`, `status.rs`, `tasks_tests.rs`. Light. |

What a lane meets when it rebases over the rename:

1. **Directory renames.**
   - Edits to existing files follow the renames: git's rename detection maps them.
   - New files under a renamed directory (`live_flow_tests.rs`, `drive_swap.rs`) are relocated by
     merge-ort's directory-rename detection (`merge.directoryRenames`, default `conflict`: the
     file is placed and flagged for review).
   - **Hazard:** `gpui/backend` is the source of one rename (to `backend-api`) and the target of
     another (from `backend-real`). If a lane rebases straight onto the final trunk, git sees a
     chained, transitive directory rename. A file the lane adds under the old `gpui/backend/src`
     can land in the wrong crate, and one under `backend-real/` may be left alone.
2. **Use-line conflicts.**
   - The rename rewrites the `use keitora_ui_backend…` lines of 36 live-crate files and 65 app
     files. A lane hunk that touches the same import block conflicts. Today that means
     `flows/tests.rs`, `sessions/tests.rs`, `real_tests.rs` and the app's `store.rs`, where the
     imports sit close to the edits.
   - The rest merges cleanly, but the lane's **new** code still says `keitora_ui_backend…`. It
     compiles to errors, never to a wrong binding, because the symbol sets are disjoint.
3. **The carved seam `lib.rs` and `world.rs`.** #200's `lib.rs` hunk conflicts for certain. Its
   `mock.rs` hunk applies, because the mock keeps its `crate::` paths. Its `backend.rs` and
   `contract.rs` hunks follow the rename to `backend-api/`.

**Recommendation**

- **Timing (superseded: see Decisions, item 5; the rename runs last).** Originally: run the rename as one quick batch in a quiet window, right after #193 and #200
  land, and before #223 or #224 (both open and both live-crate work) start. Those three, and
  #181, all block #190, so waiting costs no critical path.
  - If #195 is still in flight then, its rebase is small.
  - If the orchestrator wants the rename sooner, it still works, at the cost of the recipe below
    for each lane.
- **Batch.** On a freshly rebased branch, run `rename.py --phase all`. Land prep is fmt and the
  full clippy and test matrix. Land the three commits together, with no other work in the batch.
- **Lane recipe** (stepwise; one unambiguous directory rename per step):
  ```text
  git rebase <phase-1 SHA>  && python -I rename.py --rewrite-only --phase 1 && fix up, check
  git rebase <phase-2 SHA>  && python -I rename.py --rewrite-only --phase 2 && fix up, check
  git rebase <phase-3 SHA>  && python -I rename.py --rewrite-only --phase 3 && fix up, check
  git rebase <trunk>        # whatever landed after the rename
  ```
  Each step's rewrite is idempotent within that step. Commit the rewrite into the lane's last
  commit, or as its own `refactor(gpui): follow the backend crate rename` commit. An uncommitted
  lane (#195, and #193's working tree) first commits its work in progress; it never uses a bare
  stash.

## Verify

Each phase is checked with `cargo check -j 2 --workspace --all-targets` before its commit. At land
prep, after a quiet minute, with `-j 2`:

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo clippy -p keitora-gpui --all-targets --features main-identity --locked -- -D warnings`
- `cargo clippy --workspace --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot --locked -- -D warnings`
- In the clippy output for the live crate, no "does not refer to" warnings: its `clippy.toml`
  moved with it, so check that it still applies.
- `scripts/cross-check.ps1` (macOS and Linux clippy of the workspace, which covers the live
  crate's unix code under its new name).
- Full suite once: `cargo test --workspace --locked`, then
  `cargo test --workspace --bins --features keitora-gpui/perf,keitora-gpui/screenshot --locked`.
  This follows the repo rules: test isolation, stripping `HERDR_*`, and never touching the user's
  live homes.
- `cargo build -j 2 -p keitora-ui-backend --bin gpui-sandbox` (build only; nothing is run).
- Graph checks:
  - `cargo tree -p keitora-ui-backend -e normal` lists the api crate and no `-mock`.
  - `cargo tree -p keitora-ui-backend-mock -e normal` lists neither the live crate nor
    keitora-core.
  - `cargo tree -p keitora-gpui-updater -e normal` lists the api crate only.
- Leftovers: `git grep -nE 'backend-real|keitora_ui_backend_real|keitora-ui-backend-real' -- ':!plans'`
  finds nothing, and `git grep -n 'gpui/backend/fixtures'` finds nothing.
- History: `git log --follow --oneline gpui/backend/src/real.rs` and
  `gpui/backend-mock/src/mock.rs` reach back past the rename.
- Repo rules: `git grep -nE '#[0-9]{3,4}'` on the changed files and the commit messages finds
  nothing, and the pre-commit denylist hook passes.

## Risks

- **The name `keitora-ui-backend` changes meaning** (seam before, live backend after). Old plans,
  notes and an un-rebased lane read it the old way. Compile errors make this loud, which is why
  there are no glob re-exports. The `plans/` history stays as written.
- **Chained directory rename on a straight rebase:** files land in the wrong crate. The stepwise
  rebase covers this.
- **The hand-edit patch drifts** if trunk changes the seam `lib.rs`, `world.rs` or `backend.rs`
  before the batch. `git apply --3way` stops the run, and those hunks are small to redo.
- **Full rebuild.** Every lane rebuilds keitora-gpui and the three crates once, and stale
  `target/` artifacts stay under the old names. Lanes follow the disk rule: under 150 GB free on
  D:, delete their own `target/debug/incremental` first.
- **Import churn hides in diffs.** Splitting app use groups reorders imports through rustfmt.
  Review commit 1 with `--stat` and spot-read the app split. Commits 2 and 3 are pure
  find-and-replace, so review them with `git diff -M --word-diff`.
- **An external tool or script names `-p keitora-ui-backend-real`.** Inside the repo that is only
  `gpui-sandbox.ps1`. Personal scripts outside the repo will break, and that is noted in the
  landing report.

## Decisions (settled)

1. **Seam crate:** `keitora-ui-backend-api` at `gpui/backend-api` (the human's pick).
2. **Mock crate:** `keitora-ui-backend-mock` at `gpui/backend-mock` (the human's pick).
3. **Live crate:** `keitora-ui-backend` at `gpui/backend`. The old seam name is reused (the human's pick).
4. **Mock in release builds:** it stays a plain dependency of `keitora-gpui` for this rename. A
   default-on `demo` feature is filed as follow-up task #227.
5. **Timing:** the rename runs **last**, after #193, #195, #223, #224, #211, #225 and #226 have all
   landed. This supersedes the "right after #193 and #200" suggestion under Rebase pain. Before
   running, regenerate against the final trunk: re-run the inventory greps, refresh the file
   counts and the per-file lists above, then `rename.py --phase all`. With every listed lane
   landed, no lane needs the stepwise recipe. It stays here only in case a late lane appears.
6. **`rename.py`** lives in `plans/0181-gpui-backend-crate-rename/` as one-off tooling, and is
   deleted once the rename lands.
