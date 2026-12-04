# 0101 — Backend core, expand step

Task #101, lane B of the GPUI completion loop (`plans/gpui-poc-completion.md`, row #101, decision
**P4**; ADR `docs/adr/0001-gpui-backend-seam-and-slices.md`).

## Goal

Create the Tauri-free backend core crate and move its **first module**, the project registry and
worktrees, out of `src-tauri`, behind the existing `EmitSink` seam. `src-tauri` re-exports it and keeps
only Tauri glue for it. Behaviour is identical; the existing tests prove it, moved alongside the code.
This is the *expand* step of a sliced extraction (P4), not the whole move.

## Scope

**In**
- New crate `crates/keitora-core` (package `keitora-core`, lib `keitora_core`), a root-workspace member.
  Depends on `keitora-tasks`, `serde`, `serde_json`; no Tauri, no GPUI.
- `EmitSink` moves to `keitora_core::emit`. `src-tauri` re-exports it from `crate::backend`, so the ~20
  `crate::backend::EmitSink` users don't change.
- The project registry and worktrees module, `keitora_core::projects`:
  - `stores`: the whole of `src-tauri/src/project_stores.rs` (registry snapshot cache + shared read-only
    task-DB handles), moved verbatim with its tests.
  - `summary`: `ProjectSummary`, `project_summary`, `project_summaries`, `current_project`,
    `list_projects` (from `host.rs`).
  - `worktrees`: `WorktreeView`, `ProjectWorktrees`, `worktrees_in`, `worktree_views`,
    `discover_worktrees`, the Tauri-free halves of `set_worktrees` / `worktree_create`, and the
    folder/shell resolution from `worktree_open.rs` (`resolve_worktree_dir`, `configured_worktree_path`,
    `spawn_shell`).
  - `overview`: `ProjectOverview`, `project_overviews`, `project_overview`.
  - `registry`: the Tauri-free halves of `reorder_projects`, `set_active_project`, `onboard_project`,
    `detect_legacy`, `migrate_legacy`, `remove_project` (`resolved_project_name`), plus
    `find_in_tree_legacy` and the change-event helpers (`emit_project_reseed`, …).
- `locks::lock` (the poison-tolerant mutex helper) moves to `keitora_core::locks`; `src-tauri` re-exports
  it (`crate::locks`), so its users don't change.

**Out** (later slices, per P4/ADR 0001 — each moves only what one surface needs)
- #113 rail reads: sessions, daemon status/stats, the session engine, `PtyBackend`.
- #114 board, #115 activity + health, #116 deps + agent updates, #117 diff, #104 flows.
- The registry/config watchers, `on_project_activated`, `ACTIVE_PROJECT`, hook installation, the bg
  notifier, recovery: all stay in `src-tauri` (they are side effects owned by other modules).
- The GPUI `RealBackend` itself (#102).

## Architecture

```
crates/keitora-tasks   (unchanged: config, registry file, discovery, task store)
        ▲
crates/keitora-core    NEW — Tauri-free backend core
  emit.rs              EmitSink (moved)
  locks.rs             lock() (moved)
  projects/
    mod.rs             re-exports + SessionSource seam + event names
    stores.rs          project_stores.rs (moved verbatim)
    summary.rs         ProjectSummary & friends
    worktrees.rs       worktree views, discovery, create/set halves, folder/shell resolution
    overview.rs        ProjectOverview & friends
    registry.rs        reorder / set-active / onboard / legacy / remove halves, events
        ▲                               ▲
src-tauri (glue)                        gpui/backend RealBackend (#102)
  backend/emit.rs: pub use + AppSink    implements SessionSource, maps core DTOs
  host.rs commands: State/AppHandle →   onto keitora_ui_model types
  core call → side effects             
  lib.rs: use keitora_core::projects::stores as project_stores; locks re-export
```

### The seams

1. **`EmitSink`** (existing). Moved, not changed: `fn emit(&self, event: &str, payload: Value)`.
   `impl EmitSink for AppHandle` would now be an orphan impl (foreign trait, foreign type), so
   `src-tauri` gets a newtype `AppSink(AppHandle)` in `backend/emit.rs`; the four sites that build an
   `Arc<dyn EmitSink>` from an `AppHandle` wrap it (`agent_updates/mod.rs`, `backend/herdr/mod.rs`,
   `host.rs::select_pty_backend`, `perf/mod.rs`). Core functions that emit take `&dyn EmitSink`.
   Event payloads that were `()` are emitted as `Value::Null` — the same JSON on the wire.
2. **`SessionSource`** (new, in `projects`). What the project views need from the session layer, which
   stays in `src-tauri` until #113:
   ```rust
   pub trait SessionSource {
       /// Worktree names of `project` (resolved name) whose session the user terminated.
       fn terminated_keys(&self, project: &str) -> HashSet<String>;
       /// `project`'s reconciled session rows, read from its task DB `local`.
       fn sessions(&self, local: &LocalStore, project: &str, config: &ProjectConfig)
           -> Result<Vec<WorktreeSession>, String>;
   }
   ```
   `src-tauri` implements it with `HostSessions { client: &dyn PtyBackend, engine: &SessionEngine }`
   (`terminated_keys` → `PtyBackend::terminated_keys`; `sessions` →
   `tasks::reconciled_sessions_in(local, &engine.views(project), project, config).map(|r| r.sessions)`),
   which is exactly what `worktree_views` / `project_overview` call today. `sessions()` defaults to no rows (refine decision 2). The `worktrees` command gains
   an `engine: State<SharedEngine>` parameter to build it (Tauri injects it; the frontend's `invoke`
   arguments are unchanged).
3. **Re-exports keep paths stable.** `crate::project_stores::*`, `crate::locks::lock`,
   `crate::backend::EmitSink` all resolve to the core items, so only the moved code and its direct
   callers change.

### What stays in a host command (glue) vs. moves

Each command becomes: extract `State`/`AppHandle` → call the core function → run the `src-tauri` side
effects in the **same order as today**. E.g. `onboard_project`:

| step | today (`host.rs`) | after |
|---|---|---|
| validate dir + `.git`, pick name, migrate legacy | inline | `core::registry::onboard_register(path)` → `(name, UserConfig)` |
| register + set active + save under `write_lock` | inline | same core fn |
| `on_project_activated` | inline | glue |
| summary from `effective_config` | inline | `core::registry::registered_summary(&user, &name)` |
| `restart_project_watchers`, `start_bg_notifier` | inline | glue |

`set_worktrees`: core returns `(resolved project name, names before)` after the write; glue computes the
recovery cancels with `core::worktrees::removed_worktrees(before, after)` (new, pure) and keeps
`cancel_removed_worktrees`, the hook/agy threads, and the events.

### Hermetic tests

`UserConfig::load()/save()` resolve the registry under `$KEITORA_CONFIG_HOME` / the OS config dir —
**not** `$KEITORA_HOME`. Core tests must never read or write it, and setting env vars races parallel
tests. So the core registry writers are split into a path-taking form used by tests and the production
form that passes `keitora_tasks::user_config_path()`:
`reorder_projects_at(path, order)` / `set_active_at(path, name)` / `register_at(path, name, root)`, each
`load_from` → change → `save_to` under `UserConfig::write_lock()`. `UserConfig::load()` is literally
`load_from(&user_config_path()?)`, so the production path is unchanged. Functions that go through
`keitora_tasks` globals (`resolve_active`, `set_project_worktrees`, `create_worktree`,
`remove_project_from_registry`) are thin pass-throughs and are covered by `keitora-tasks`' own suite.

## Technical design: test plan

- **Moved tests** go with their code: `project_stores` (3), `worktree_open` (3), and from `host.rs` the
  ones independent of `src-tauri` types: `project_summary_maps_fields`,
  `project_summary_from_fileless_effective_config`, `project_summary_list_follows_order_…`,
  `project_overview_without_db_…`, `…_with_unreadable_db_…`, `project_overviews_follow_order_…`,
  `worktrees_carry_the_terminated_flag`, `worktrees_without_an_active_project_are_empty` — re-pointed
  from `FakeBackend`/engine to a core test `FakeSessions`.
- **Stay in `src-tauri`** (they test the glue's `HostSessions` against the real engine):
  `project_overview_shows_a_rowless_live_agent_as_idle`, `…_with_db_scopes_and_stamps_sessions`,
  `…_carries_active_tasks` (uses `tauri::async_runtime`), `set_worktrees_cancels_only_the_removed_ones`,
  `a_removed_project_is_cancelled_by_its_resolved_name` (calls the core fn).
- **New core tests** (TDD, red first): `removed_worktrees`; `reorder_projects_at` /
  `set_active_at` (unknown key rejected, file unchanged) / `register_at` on a temp registry; the event
  helpers against a recording `EmitSink` (names and order identical to today's); `onboard_register`
  validation errors (not a dir, no `.git`) and name selection (committed file vs. basename) under a temp
  `KEITORA_CONFIG_HOME`-free path; the `SessionSource` contract via `FakeSessions`.
- **Wire parity**: a core test serializes `ProjectSummary`, `ProjectWorktrees`, `ProjectOverview` and
  asserts the JSON keys the React app (and `keitora_ui_model`) read — guards the move against a serde
  drift.

## What #102 needs (recorded so it can follow directly)

- **Depend on `keitora-core`** from the RealBackend crate (recommend a new `gpui/backend-real`
  crate, `keitora-ui-backend-real`, so `keitora-ui-backend` and the UI tests keep a mock-only,
  lightweight graph; the contract suite lives in `keitora-ui-backend` behind a `contract` module that
  takes any `Arc<dyn Backend>`, and `backend-real` runs it as a dev-dependency).
- **Mapping**: core DTOs serialize to exactly the Tauri wire shapes, and `keitora_ui_model`'s
  `ProjectSummary` / `ProjectOverview` / `WorktreeInfo` deserialize that wire. Simplest correct mapping
  is a `serde_json` round trip per call; a typed mapping can replace it later.
- **Events**: implement `EmitSink` with a sink that turns `project://changed`, `worktrees://changed`,
  `projects://reordered`, … into `keitora_ui_backend::Event` and fans them out to subscribers.
- **Sessions until #113**: implement `SessionSource` with a no-session source (nothing terminated, no
  rows) — the rail shows projects and worktrees with offline lanes. #113 swaps in the engine.
- **Sandbox (P6)** — corrected at refine (finding 9). Env vars alone don't isolate:
  - `KEITORA_CONFIG_HOME` must point into the sandbox (the project registry, `keitora/keitora.toml`).
  - `KEITORA_HOME` must point into the sandbox (`.keitora` state).
  - **and** every sandbox project needs a committed `keitora.toml` (or registry overrides) with a
    sandbox-local `db_path` and `worktrees_dir`: a file-less project's DB defaults to
    `~/.keitora/{name}/shared/tasks.db` and its worktrees root to `~/.keitora/{name}`, both expanded
    through `dirs::home_dir()` (`keitora-tasks` `config.rs` `expand_tilde`), which ignores
    `KEITORA_HOME` and, on Windows, `USERPROFILE`. The contract suite should assert that no resolved
    path leaves the sandbox.
- **Event payloads**: `keitora_ui_backend::Event::ProjectsReordered(Vec<String>)` and
  `ProjectChanged(Option<ProjectSummary>)` carry data, while the core emits `null` (the Tauri wire).
  The GPUI sink re-reads (`list_projects` / `current_project`) to build them; the core's wire stays
  unchanged.
- **`reveal_project_root(key)`**: the Tauri app reveals the root via the frontend's opener; RealBackend
  takes the root from `project_summaries` and needs its own opener (an OS `open`/`explorer` call, like
  `projects::open::spawn_shell`). `open_worktree_folder` uses `projects::open::resolve_worktree_dir`
  plus that opener.
- **Registry cache**: none of the moved project views read `stores::registry()` (they load the user
  config directly), so a RealBackend write needs no `invalidate_registry()` until #113 brings in the
  cache's consumers (engine evidence, drives); then a registry watcher invalidates it, as
  `src-tauri`'s does.
- **Blocking calls**: core functions are synchronous (file + `git` I/O); RealBackend runs them on a
  background executor, as Tauri's `#[command(async)]` does.
- **Contract suite**: lives in `keitora-ui-backend` behind a `contract` cargo feature so its helpers stay
  out of the app build; `backend-real` enables it as a dev-dependency.

## Dependencies

- `gpui-poc` at `da532e17`; `main` has not moved since the base (`ade9e4a`), so no trunk rebase (P3).
- No new third-party dependencies (`tempfile` as a dev-dependency, already in the lock).

## Risks

- **Orphan rule on `EmitSink for AppHandle`** — handled by `AppSink`; compile errors point at every site.
- **Process-wide statics moving crates** — `REGISTRY`/`SHARED` remain one instance per process (the core
  crate is linked once). No behaviour change.
- **Hidden behaviour drift in the split commands** — mitigated by keeping side-effect order identical and
  by the moved tests + wire-parity test.
- **Build cost** — one more small crate; negligible. GPUI perf harness should be unaffected (no GPUI code
  changes); run it to confirm.

## Refine (cycle 1): fact-check + adversarial review — binding revisions

One read-only review agent checked every claim against `HEAD` and attacked the design. Most claims held
(four `AppHandle` sinks exactly; `UserConfig::load()` is `load_from(user_config_path())`; `stores`
depends only on `locks` + `keitora_tasks`; the engine is managed before the backend; the handler list is
unchanged). The design did not change materially, so one cycle suffices. Binding revisions:

1. **Project events move from `tauri::Emitter` to `EmitSink`.** The moved helpers emit through
   `&dyn EmitSink` (`AppSink` in the glue); `null` payloads are identical on the wire. Call sites outside
   the commands use the same helpers: `on_registry_change` (→ `activate_resolved` /
   `emit_project_reseed`), so event order is unchanged.
2. **Lock scope.** `UserConfig::write_lock` is not reentrant, and `keitora_tasks::migrate_legacy`,
   `set_project_worktrees` and `remove_project_from_registry` take it themselves. The core onboarding
   function keeps validation, legacy migration and name selection **outside** the lock, and locks only
   register → set active → save, exactly as `host.rs` does today. Each core writer's doc says whether it
   takes the lock.
3. **Hermetic onboarding tests** cover not-a-dir, no-`.git`, committed-file name and basename only; the
   legacy branch writes through the global registry path and stays covered by `keitora-tasks`.
4. **Error strings are byte-identical** (`"No project named '{name}' is registered."`, the onboarding
   messages, `ResolveError::to_string`).
5. **The onboarding/migration summary quirk is kept**: they return `project_summary(&pc, true)` with
   `name` = the resolved name (unlike `project_summaries`, which uses the registry key).
6. **Order preserved**: `onboard_project` still runs `on_project_activated` before `effective_config`
   (whose error returns with watchers not restarted); `removed_worktrees` keeps `before` order (the
   cancel-order test asserts it).
7. **`WorktreeView.inner` / `ProjectOverview.worktrees` become `pub`** (serialization unchanged, wire
   test covers `WorktreeView`'s flattened fields and the overview keys).
8. **A core test proves a missing/unreadable DB never calls `SessionSource::sessions`.**
9. **#102 notes corrected** (sandbox paths, event payloads, reveal/open, registry cache, contract
   feature) — see "What #102 needs".

### Open questions — decided

1. **`crates/keitora-core`.** GLOSSARY.md tells writers to avoid "backend" (the herdr server), and the
   word already means `[tasks] backend`, `PtyBackend` and the GPUI `Backend` trait. R2 names
   `keitora-core`.
2. **One trait, `SessionSource`, with `sessions()` defaulting to no rows.** `worktrees_in` needs only
   `terminated_keys`; #102 can read terminate flags for real without faking the session layer, and #113
   overrides `sessions()`. One trait keeps the overview signature to one seam (ADR 0001: one seam).
3. **The `worktrees` command takes the engine** and builds `HostSessions`. The state is guaranteed
   managed (finding 4); a closure would push an asymmetry into the core.
4. **Move `locks`** (core `stores` needs it; duplicating invites drift in the poison policy);
   `src-tauri` re-exports it.
5. **GLOSSARY: add "Backend core"; amend "Sandbox home"** (it needs `KEITORA_CONFIG_HOME` and
   sandbox-local `db_path`/`worktrees_dir`). No new ADR: ADR 0001 covers the decision.

## Complexity

Medium (≈10 files, one subsystem plus seams). Fracture/Singletonize/Loss check skipped: one proposal is
enough for a move of this size.

## Quality pass (code review high + simplify) — outcome

**Changed decision.** Refine decision 2 gave `SessionSource::sessions()` a default of "no rows". Both
the code review and the altitude reviewer flagged that a host can then forget to wire sessions and
silently show every lane offline. `sessions()` is now **required**; #102's interim source returns
`Ok(vec![])` explicitly (one line), and #113 replaces it.

**Applied.**
- `keitora_tasks::UserConfig::update_at(path, f)` (saves only when `f` returns `Some`); `update` now
  calls it. The core `_at` writers use it instead of hand-rolling lock → load → save. Later slices
  (settings, diff base) should use it too, not add more `_at` pairs.
- `registry::emit_projects_reordered`; the host's reseed wrapper inlined; duplicated
  `resolved_project_name` asserts dropped from `host.rs`; the `_at` module doc corrected; onboarding
  errors instead of defaulting if the registry update is ever refused; the `crate::locks` /
  `crate::project_stores` re-exports commented as transitional.
- New `src-tauri` test: `HostSessions::sessions` fails on an unreadable task DB (the real reconciler
  path, previously covered by a deleted host test).

**Skipped, with reason.**
- Pre-existing behaviours (out of scope: this task keeps behaviour identical; filed as follow-ups):
  onboarding a second clone whose committed name collides replaces the registered project; an
  onboarding summary failure returns after activation without restarting watchers; `set_worktrees`
  reads its "before" list outside the registry lock.
- Replacing the event literals in modules that haven't moved (they move with their slices).
- Pointing `src-tauri` callers at `keitora_core::` paths directly instead of the re-exports (the task
  asks for re-exports; callers move with their modules).
- `src-tauri/src/deps` has its own `AppSink(AppHandle)` for `DepsSink`; **#116 should fold `DepsSink`
  into `EmitSink`** rather than add a third wrapper.
