# 0117 — the diff backend slice: the engine in core, the real backend's diff calls

## Goal

Make the GPUI diff view (#94) work on the real backend. Per P4 and ADR 0001:
- Move the diff engine (`src-tauri/src/diff`: the one-scan summary, the fs watcher, the
  configurable base, tree-sitter highlighting) into the Tauri-free core crate `keitora-core`, the
  way #101 moved the project registry. `src-tauri` keeps only its Tauri commands as glue, stays
  green, and behaves identically.
- Fill in `RealBackend`'s skeleton diff calls, so `--backend real` shows real diffs in the
  sandbox home (P6).
- Add diff cases to the Backend contract suite, run against the mock and the real backend (P5).
- Every commit builds on its own.

## What exists

- **The engine** is already Tauri-free apart from `diff/mod.rs`'s seven `#[tauri::command]`s
  (`State<Snapshotter | DiffWatchers | DiffCache | DiffJobs>` + `spawn_blocking`) and two calls to
  `keitora_tasks::resolve_active()`: `worktree_dir` (the worktree's path) and
  `effective_base_spec` (its configured base, read on a base-cache miss). It emits no events; the
  watcher only bumps a generation counter. Process-wide statics `BASE_CACHE` and `OIDS_CACHE` are
  keyed by worktree path. `DiffCache`'s `FileKey` and `DiffJobs`' supersede key use the bare
  **worktree name**, which collides across projects.
- **`keitora-core`** (#101): `emit` (`EmitSink`), `locks`, `projects`; depends only on
  `keitora-tasks` and serde. src-tauri imports core directly (`host.rs`) or through crate aliases
  (`lib.rs:34-39`). Host-registry forms (`*_in(&UserConfig)`, `*_at(&Path)`) exist so a host with
  its own registry never touches the process-wide one.
- **`RealBackend`** (`gpui/backend-real/src/real.rs`): one FIFO worker thread runs every job
  (`RealBackend::job`); `State` holds the Home's registry; `resolve_worktree_dir_in` finds a
  worktree's path by registry key. Its `clippy.toml` bans `resolve_active`, `UserConfig::load` and
  friends. The diff calls answer `not_yet(DIFF)`; `diff_watch` returns `DiffWatch::none()`.
- **The sandbox** (`sandbox.rs`): placeholder projects as real git repos, one "Initial commit",
  worktrees added from it — clean, so nothing to diff.
- **The contract suite** (`gpui/backend/src/contract.rs`): plain functions over a `World`, one
  `#[test]` each through `backend_contract!`. The only diff check is the loose part of
  `every_read_resolves`. The mock's diffs are synthesised (`mock_diff.rs`), not drawn from the
  World.

## Decisions

| # | Decision |
|---|---|
| D1 | **Move, don't rewrite.** `cache`, `highlight`, `jobs`, `parse`, `snapshot`, `watch` and the engine half of `mod.rs` move to `crates/keitora-core/src/diff/` with their tests (git renames where possible). `keitora-core` gains `notify`, `tree-sitter`, `tree-sitter-highlight` and the grammar crates, at the versions src-tauri pins today; src-tauri drops the ones it no longer uses directly. `src-tauri/src/diff.rs` becomes glue: the seven commands plus `pub use keitora_core::diff::*` (and its submodules), so `host.rs`'s `crate::diff::{cache, jobs, snapshot, watch, invalidate_base, invalidate_all_bases}` keep compiling unchanged. |
| D2 | **The engine takes a worktree path and a base source, never the active project.** Entry points: `Engine::summary(dir, base, ignore_ws)`, `committed_rows(dir, base, ignore_ws)`, `file_diff(dir, base, path, old_path, ignore_ws, untracked)`, `revision(dir, base)`, `base_info(dir, base)`, `watch(dir)` → acquire/release. `base: &dyn Fn() -> DiffBase` is evaluated only on a base-cache miss, exactly as `effective_base_spec` is today. Each entry resolves the base once and passes the `ResolvedBase` down (`base_ref`, `worktree_oids`, `compute_file_diff`, the snapshot) instead of re-reading the cache by path. `Engine` owns the four state handles (`Snapshotter`, `DiffWatchers`, `DiffCache`, `DiffJobs`), each already a cheap `Clone`. |
| D3 | **Cache and job keys use the worktree path**, not its bare name, so two projects' `alpha` can't share a cached diff or supersede each other's jobs. For the Tauri app (one active project at a time) this changes nothing visible. |
| D4 | **The Tauri glue keeps its behaviour.** Each command resolves the active project once (`resolve_active`), computes the worktree path (`config.worktree_path`) and passes a base source that looks the worktree up in that config (`effective_base_spec`'s logic, moved to core as `diff::base_spec_in(config, dir)`), runs the engine on `spawn_blocking`, and returns the same JSON. `app.manage` registers one `Engine`. `set_worktree_diff_base` and the settings save keep calling `invalidate_base` / `invalidate_all_bases`. |
| D5 | **Real backend: resolve on the worker, compute off it.** A diff call submits a short job to the worker (registry read: key → `ProjectRef` → `effective_config` → worktree path + base spec, `NotFound` for an unknown key or worktree), then runs the git work on a fresh blocking thread (the Tauri app's `spawn_blocking` equivalent) so a slow scan never blocks the rail's calls on the FIFO worker. The future resolves through a oneshot. |
| D6 | **Watching on the worker queue.** `diff_watch` submits "acquire" to the worker and returns a `DiffWatch` whose drop submits "release". The worker's FIFO order guarantees release never overtakes acquire (the race #94's review found), and the release closure holds only a sender and the key/worktree, not the State. |
| D7 | **Setting a base.** `set_diff_base` runs on the worker: `UserConfig::update_at(home registry, |cfg| cfg.set_worktree_diff_base_by_root(root, worktree, base, entries))`, then `diff::invalidate_base(path)`, then `Event::DiffBaseChanged { key }` to subscribers. The registry's own `project://changed` from core settings writes also maps to `DiffBaseChanged` for the active project (#94 V10). |
| D8 | **Types: field copies, no JSON round trip.** A small `diff_convert.rs` in backend-real maps core's `parse::{DiffFileSummary, FileDiff, DiffHunk, DiffLine, Span, DiffStatus, DiffLineKind}`, `DiffBaseInfo`/`Compare` and `keitora_tasks::DiffBase` to and from the GPUI model types, with tests (a 20 000-line diff must not go through `serde_json`). `file_diff` returns `Arc::new(converted)`. |
| D9 | **The sandbox gets something to diff.** `World` worktrees gain an optional `changes` flag; `World::standard` sets it on `proj/alpha`. `Sandbox::create` then gives that worktree, after the initial commit: a committed change (one file modified, one added, one deleted, one renamed), an uncommitted edit, and an untracked file — placeholder content with real Rust and TypeScript so highlighting shows. The mock ignores the flag (its change sets stay synthesised). |
| D10 | **Contract cases** (both backends, behaviour they can agree on): unknown key or worktree → `NotFound`; the committed rows are a subset of the summary and carry no untracked row; for every non-binary row, the file diff's add/del counts equal the row's; a broken `Ref` base → `diff_base` error and empty summary and committed rows, cleared again by `None`; `set_diff_base` emits `DiffBaseChanged { key }`; the revision is stable while nothing changes; a watch guard is taken and dropped without hanging. The real backend's `skeleton_surfaces…` test drops its diff assertions; a real-only test checks the sandbox's `alpha` summary has every status it was given. |
| D11 | **Golden tests move with the engine.** `gpui_mock_fixture_matches_the_engine` and `gpui_wire_fixture_matches_the_engine` move to core with the fixture path re-rooted (`../../gpui/backend/fixtures`). |
| D12 | **Every commit builds.** Sequence: (1) plan; (2) one refactor commit for the move + the path/base-source API + glue (a move can't be split without a broken middle); (3) real backend + sandbox + converter; (4) contract cases; (5) docs/perf. Checked with `git rebase -x "cargo check --workspace --all-targets -j 4" gpui-poc`. |
| D13 | **Perf.** The `diff` suite runs on the mock, so it measures the view, which this task doesn't change; it must stay within the gate. A core-side check is a test, not a suite: the engine move must not change a summary's or file diff's output (the existing engine tests, moved unchanged, pin that). |

## Risks

- **tree-sitter's C builds join core.** Every crate that depends on `keitora-core` (src-tauri,
  backend-real, the app through backend-real) now compiles the grammars; they are already built
  in the workspace for src-tauri, so a clean build costs the same and an incremental build
  nothing.
- **The user's global git config.** `git_in` runs git with the user's global config (as the Tauri
  app does). In the sandbox that is read-only diffing against placeholder repos, so it is safe;
  settings like `diff.external` are overridden by the engine's explicit flags. Recorded, not
  changed.
- **A real diff for a missing worktree folder** (`Missing` status): `resolve_worktree_dir_in`
  checks `is_dir`, so the call answers `NotFound` instead of running git in a bad path.

## Out of scope

- Moving `set_worktree_diff_base` out of `host.rs` into core: the real backend writes through
  `update_at` directly; the Tauri command stays as it is (behaviour identical).
- Any change to the GPUI view.

## Revisions after the refine pass (binding; these replace D1–D13 where they conflict)

A fact check (about 20 claims: 3 wrong, 5 noteworthy) and an adversarial review (12 findings)
ran against the proposal and the code. Every real finding is folded in below. The review changed
the commit plan, the contract cases and the real backend's threading, so the revisions were
re-checked by hand against `snapshot.rs`, `watch.rs`, `config.rs:1191-1212` and `real.rs`.

- **V1. src-tauri keeps `notify`** (`db_watch.rs` uses it); it drops only the tree-sitter crates.
  `invalidate_base` / `invalidate_all_bases` become `pub` in core.
- **V2. The commits split.** D12 was wrong: the engine is Tauri-free apart from its commands, so a
  pure move builds on its own.
  1. `refactor(core)`: the pure move (git renames), with `worktree_dir` / `effective_base_spec`
     still calling `resolve_active` (allowed in core), and src-tauri's `diff.rs` holding only the
     commands plus `pub use keitora_core::diff::*`.
  2. `refactor(core)`: the path + base-source API (D2), with `base_spec_in(config, dir)`;
     `resolve_active` leaves core.
  3. `refactor(core)`: cache and job keys by worktree path (D3).
  4. `fix(core)` × 2: the snapshot/base bug (V3) and the git flags (V4), each with its test.
  5. `feat(gpui-backend-real)`, `test(...)` contract cases, `docs`.

  Every commit is checked with `git rebase -x "cargo check --workspace --all-targets -j 4"`.
- **V3. A base change must invalidate the summary snapshot.** This is an existing Tauri bug:
  `Snapshot` keeps only `gen`, `ignore_ws` and the rows, and is reused while the generation
  matches or during the cooldown, so after a base change it serves the old base's summary. The
  snapshot will record the resolved base it was computed against (ref name, compare mode, error),
  and a different base is a miss. Its own `fix(core)` commit, with a test.
- **V4. Diff commands pass `--no-ext-diff --no-color`**, so a user's `diff.external` or
  `color.diff=always` can't break parsing (`fix(core)`, tested by parsing under those configs).
  The user's global excludes stay respected: the real app should hide what the user ignores. The
  sandbox's untracked file is named so no ordinary global ignore matches it. `core.fsmonitor` is
  left alone, since it speeds up status in big repos.
- **V5. `worktree_oids` takes the resolved base.** It has its own 2 s cache keyed by path, and it
  read the base internally. Both caches stay process-wide and keyed by path, and `invalidate_base`
  clears both, as now. The real backend invalidates with the same `config.worktree_path(name)`
  value its reads use (an exact-key match); a test sets a base and reads it straight back.
- **V6. `set_diff_base` validates first.** `set_worktree_diff_base_by_root` copies the effective
  worktree list and pushes a name-only entry for an unknown name. So the real backend resolves
  the worktree (V8) and answers `NotFound` before `update_at`. `update_at`'s closure returns an
  `Option`, so the write's `Result<bool>` is adapted with the error captured; `false` (no matching
  root) becomes `NotFound`. It sends exactly one `DiffBaseChanged { key }`. Contract cases:
  unknown key or worktree → `NotFound`; setting a base leaves `worktrees()` unchanged.
- **V7. No `project://changed` → `DiffBaseChanged` mapping** (D7's second half is dropped). It
  would reload every open diff view on each project switch. The project-default writer (Settings,
  #95) emits `DiffBaseChanged` and calls `invalidate_all_bases` when it lands.
- **V8. One worktree rule on both backends.** The real backend resolves a diff target itself:
  - registry key → `ProjectRef`, else `NotFound("project …")`;
  - then `effective_config`;
  - the name must be the main worktree or a configured one, else `NotFound("worktree …")`;
  - its folder must exist, else `NotFound`.

  The mock answers `NotFound` for a `Missing` worktree too. Contract case: `charlie` (Missing) →
  `NotFound` on both.
- **V9. A small blocking pool, not a thread per call.** Diff work runs on a fixed pool of 4 threads
  owned by the real backend (Tauri's `spawn_blocking` pool is bounded too). A unit test shows a
  blocked pool job doesn't delay the worker's registry calls. A superseded file diff maps to
  `Failed`; it is an older request the view already ignores by request id.
- **V10. Watching on its own FIFO thread, keeping the resolved path.**
  - `diff_watch` sends "acquire" through the worker, which resolves the path into a shared slot,
    to a dedicated watch thread.
  - The guard's drop sends "release" the same way, so release can't overtake acquire. It releases
    the slot's path (nothing if acquire failed), never a fresh lookup.
  - Watcher setup (`git rev-parse`, a recursive `notify` watcher) runs on the watch thread, not
    the worker.
  - The real backend exposes its watcher count for tests. Dropping a guard after the backend is
    gone is a no-op (tested).
- **V11. Contract cases, made non-vacuous:**
  - unknown key or worktree, and the `Missing` worktree → `NotFound` (V8);
  - committed rows are a subset of the summary **by path**, and none is untracked;
  - the summary is non-empty, and for every non-binary row the file diff's add/del counts equal
    the row's (the sandbox keeps its untracked file under the count limits);
  - a broken `Ref` base → a `diff_base` error and empty summary and committed rows; `None` clears
    it (needs V3);
  - `set_diff_base` emits one `DiffBaseChanged { key }` and leaves `worktrees()` unchanged;
  - with a watch held and one warm-up read, two revision reads with nothing in between agree;
  - a watch guard drops without hanging.

  Real-only tests:
  - the sandbox's `alpha` has added, modified, deleted, renamed (at least 50 % similar, so `-M`
    pairs it), untracked and committed-then-edited rows;
  - an unwatched revision moves on each read (the intended fallback).
- **V12. Sandbox changes go into the worktree's own folder** through `Sandbox::git` (isolated
  config, fixed identity), with file contents written by `std::fs`; placeholder content only.
  `WorldWorktree` gets `changes: bool` through the `wt()` helper, and literal constructions are
  updated.
- **V13. Missing tests added:**
  - two projects' `alpha` worktrees don't share a cached file diff or supersede each other's jobs;
  - `base_spec_in` falls back to `Auto` for an unknown folder and finds the main worktree;
  - the snapshot/base test (V3);
  - the pool test (V9);
  - the watcher-count test (V10).
- **V14. Docs in the moved code are corrected:** the module doc's "three Tauri commands", and a
  `crate::` doc link that won't resolve from core. The core crate's description names the diff
  engine, and no comment refers to a plan or task number.
