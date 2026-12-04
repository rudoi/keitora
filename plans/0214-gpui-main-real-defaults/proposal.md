# 0214 — GPUI main identity: real data on by default, no opt-in switches

## Decision (the human's)

Under the main identity (the installed Keitora after the cutover, the app's `main-identity`
feature), every real-data feature is on by default with no opt-in, as in today's Tauri app:
- real projects;
- editing projects and settings;
- editing tasks;
- live agents;
- live drive (#199, landing first).

The opt-in switches stay only in the Preview build.

## What's there (checked at 2021d72e)

- **The proofs.** `keitora_ui_model::signoff` has `LiveSignoff`, `RegistryWriteSignoff`,
  `LiveTasksSignoff` and `LiveAgentsSignoff`. Each is minted `from_process` (an env key) or
  `from_opt_in(stored)`, and the callers are kept to the backend's launch by a source scan
  (`backend-real/tests/signoff_sites.rs`).
- **The launch.**
  - `backend-real::launch::choose_live_projects(data, LiveOptIns, env, homes)` mints the
    sign-off from the env, else `LiveSignoff::from_opt_in(opt_ins.real)`.
  - `permissions()` grants each proof from its env key or `opt_ins.real && opt_ins.<x>`.
- **The app.**
  - `main.rs`: `real_projects::applies(plain, installed, || store.load_real_projects())`
    decides whether a plain launch of the installed build runs as `live`.
  - `real_projects::opt_ins(opted_in, store)` reads the permissions from `preview.json`.
  - `settings::preview::PreviewSection` holds the switches, and the drawer always shows it.

## Design

- **The backend.** `LiveOptIns::all()`: every field true, written out field by field so
  #199's `drive` must be added there on rebase (otherwise it won't compile). No new mint
  route: the main identity passes `all()` and the existing `from_opt_in` mints each proof.
  The source scan is unchanged.
- **The app (`real_projects`).**
  - `enum Build { Preview, Main }` with `Build::CURRENT` from `cfg!(feature = "main-identity")`.
  - `Build::opts_in()` is true for Preview only.
  - `applies(build, plain, installed, stored)`: Main never reads `stored`. A plain launch of
    the installed build is the real projects (Windows only, as now: the live terminal server
    runs only there).
  - `opt_ins(build, opted_in, store)`: Main and `opted_in` gives `LiveOptIns::all()` and
    never reads the store.
  - `main.rs` passes `Build::CURRENT`.
- **Settings.** The drawer builds and shows the Preview section only when
  `Build::CURRENT.opts_in()`. Under Main, `preview.json` is never read or written.
- **Messages.** The refusal in `choose_live_projects` names the Preview's switch. It stays
  as is: a Main plain launch never hits it (the sign-off is unconditional), and a Main
  `live` with arguments is the developer route, which keeps the env sign-off.

## Not changed

- A Main build launched with arguments (`live`, `sandbox`) keeps the env sign-off: only the
  installed app's plain launch is the user's.
- Read-only notes that name the Preview switches ("turn on … in Settings") appear only
  without the permission, which a Main real-projects run always has.

## Scope addition: the live gate after the cutover

The shared live gate (`terminal::live_gate`) refuses every live create while the stock
herdr is down, since its panes can't be checked. After the cutover no Tauri app runs a stock
herdr, so under Main no live lane or agent could ever launch.

- **`live_gate::clear_after_cutover`** treats a provably down stock herdr as clear, with no
  herdr call. Provably down means:
  - its API pipe is absent (probed without opening it), and
  - there's no API marker, or the marker's PID is gone, dead or not a `herdr.exe`.

  Anything else goes through the shared gate: a running stock herdr with a pane in or above
  the worktree still refuses, and so does any doubt. That covers a pipe that's there or
  can't be probed, a `herdr.exe` on the marker's PID, and a reused PID.
- **`ExclusiveFacts.server`** becomes an `Option`: `None` only when the herdr was down.
- **`LiveGate`** takes a `GatePolicy` (Strict, Shared, AfterCutover).
  `focus::sandbox::real_projects_gate(build)` picks Shared for the preview and AfterCutover
  for Main. The live smoke stays Strict.
- **Tests:**
  - the gate's down cases, which still refuse under the preview's gates;
  - the running and doubtful cases;
  - a server-level create under each policy;
  - the build-to-policy mapping.

## Refine (adversarial review)

Taken:
- **A test that fails under the feature.** `shell/identity.rs`'s default-folder test
  hard-coded the preview's folder; it now expects the build's own.
- **Copy a Main user sees.** The `--help` summary is now per build (`ABOUT`). The CLI and
  launch doc comments name the main build. The `--live` refusal no longer sends a Main user
  to a Preview switch.
- **The fallback comment in `main.rs`** said "where Settings can turn it off"; it now says
  that only the preview's Settings can.

Backlogged:
- **#216: a failed start under Main falls back to the demo data silently**, with no switch
  left to recover. The likeliest case is a fresh install with no registry, or no worktree on
  disk. It needs an empty real home or a persistent banner; that's beyond this change.
- **#217: macOS under Main** never runs the real projects (`applies()` and the live host are
  Windows-only), as before.

Noted, not changed:
- **The read-only notes** (`board/inspector.rs`, `backend-real/src/tasks.rs`) name the
  Preview's switch. A Main real-projects run always has the permission, so they show only on
  a developer `live` run without the env keys.
- **Tests that read the default data folder** (`focus/managed.rs` `home_for`, and the
  drawer's `PreviewSection::new`) only read it. The second isn't built under Main. The
  feature test run points `KEITORA_GPUI_DATA_DIR` at a temp dir anyway.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **"Provably down" counted doubt as proof** (code review, three important findings). A
  wrong live home, an unreadable marker, or a stock herdr still starting all read as "no
  marker, no pipe". So did a missing API marker while the client marker named a live
  herdr. The gate now also needs a process snapshot showing no `herdr.exe` running
  anywhere (`LiveReads::stock_herdr_running`), and checks both markers' PIDs. A reader that
  can't take the snapshot answers doubt by default. These are tested as refusals.
- **The gate's reads needed a stock herdr on disk** (code review, important).
  `RealLiveReads::new` found the read-only client eagerly, so a machine with no stock herdr
  refused every lane before the after-cutover check could run. The client is now found
  lazily: only `status` and `pane list` need it.
- **The build had two sources of truth** (simplify). `Build::CURRENT`, and the `--help`
  summary (one `ABOUT`), now come from `shell::identity::BRAND`. The gate choice is
  `Build::gate_policy`, which replaces a free function with its own cfg'd test module. The
  build test now checks the identity and the gate instead of restating the cfg.
- **Small tidy-ups:**
  - `FakeLive::stopped()` replaces two hand-built "down" fixtures;
  - the identity test uses `DATA_DIR_NAME`;
  - the `LiveShellLaunch` docs and the `--live` refusal's wording are fixed (code review
    nits).
- **macOS cross-check:** the gate choice was dead code on macOS. It's now gated to Windows
  and tests.

Noted, not changed:
- **The silent fall back to demo data** is #216, high priority, next after this change.
- **Repeated reads on the refusal path** (simplify, efficiency): an extra pipe probe and
  marker read, microseconds per lane create.
- **`live_server` and `provably_down` both look up the marker's process.** Their meanings
  differ (an error versus "not proof"), so a shared helper wouldn't simplify either.
- **`LiveGate::new` and `shared` are kept**, as `with_policy` wrappers that many tests use.
- **Moving the gate policy onto `LiveShellLaunch`** (altitude): the backend has no notion of
  the build. `Build` now holds every build rule (`opts_in`, `gate_policy`), and the launch
  stays build-agnostic.
- **Red-first:** the tests were written before the code, but the red run was a compile
  failure (the API didn't exist yet), so it wasn't run separately.

## Verify

- **Pure tests in the default build:**
  - `applies`/`opt_ins` for both builds;
  - Main with no `preview.json`, and Main with a `preview.json` that has everything off, both
    give all on;
  - Preview is unchanged.
- **Backend:** `permissions(live, false, LiveOptIns::all(), no_env)` mints every proof, and
  `choose`-level `live_projects_launch` with those permissions gives a home with each one.
- **Feature build:**
  - A test checks that `Build::CURRENT` follows the feature. A data folder with no
    `preview.json` gives all on for `Build::Main`, a pure test that runs in every build.
  - A drawer test checks the Preview section is absent under Main and present otherwise.
  - Run them with `cargo test -p keitora-gpui --features main-identity`: the whole crate,
    with the data folder pointed at a temp dir, plus clippy with the feature.

## Rebase onto live drive

Rebased onto gpui-poc 0d851f13 (live drive landed). `LiveOptIns::all()` now includes
`drive`, so the main build also mints `LiveDriveSignoff`, and the backend test asserts it.
The Preview section, with its new "Let the preview drive agents" switch, stays hidden under
Main. The only conflict was in `real_projects.rs`'s tests, which now take the build and the
drive field.

## Validation (at the rebased head)

- **Passed:** fmt, workspace clippy, keitora-gpui clippy (`perf,screenshot`), keitora-gpui
  clippy (`main-identity`), the macOS cross-check clippy, and the whole keitora-gpui suite
  under `main-identity` (data folder in a temp dir).
- **Workspace tests:** 48 of 49 suites passed. keitora-ui-backend-real failed one test per
  full run under load, and a different one each time:
  - `a_running_lane_whose_task_db_is_gone_still_shows_in_the_overview` (a deleted DB still
    there);
  - `an_ordinary_fresh_launch_waits_no_window` (960 ms against its window);
  - live drive's `a_drive_send_goes_to_an_idle_agent_through_the_server_s_agent_prompt` (its
    claims file not yet empty).

  None touches this change. Each passed 3 of 3 alone. They match the backend-real load
  flakes already backlogged.
