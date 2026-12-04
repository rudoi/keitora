# #170: project onboarding, legacy import and worktrees on the real backend

Base: gpui-poc a964a585. This builds on #167's real-projects mode, #139's read-only live registry and
the #122 guard. Testing uses sandboxes and temp registries only: there is no live run, and the live
herdr and the user's registry are never touched.

## Today
- The real backend's six setup calls are `not_yet` stubs (`real.rs` ~1698-1723), which answer
  `Unavailable`: `onboard_project`, `detect_legacy`, `migrate_legacy`, `discover_worktrees`,
  `set_worktrees` and `create_worktree`. Because of that, Add project, the worktree picker, New
  worktree and Import all fail on real data, on a sandbox as well as live.
- The Tauri app runs these through `keitora-core` and `keitora-tasks` (`src-tauri/src/host.rs:146-242`).
  The process-registry wrappers are banned in `gpui/backend-real/clippy.toml`. The `_at` / explicit-path
  forms can be used.
- On live, `State::writable_registry` answers `None` (#139). The user's Tauri Keitora watches the
  registry (`start_registry_watcher`, 200 ms debounce): a changed `active` switches its project, and
  any other change refreshes its list.

## Design

### D1. The six calls
All run on the worker, through the home's `RegistryView`.

- **discover_worktrees(root)** is read only, on every home. It runs `keitora_tasks::discover_worktrees`
  and works out "tracked" from the view's config, not the process registry. On a sandbox the root must
  lie inside the sandbox.
- **onboard_project(path)** writes through the setup registry (D2).
  - On a sandbox:
    - the path must be inside the sandbox;
    - a committed `keitora.toml` is required;
    - the candidate registry must pass `filter_registry` before it is written, so it is refused rather
      than silently dropped;
    - the project becomes active, as in Tauri.
  - On live (signed off):
    - it registers the project without setting `active`, and sets the preview's own pick;
    - a folder holding an in-tree legacy config is refused ("import it from your Keitora"), so nothing
      writes a `keitora.toml` into the user's repo.
  - The returned summary's `name` is the registry key, which the picker passes on to `set_worktrees`.
  - It emits the reseed and `ProjectsReordered`.
- **set_worktrees(key, entries)** goes through `view.project_config(key)` and `set_project_worktrees_at`
  on the setup registry. Worktrees it removes have their sessions closed on the preview's server. It
  emits `WorktreesChanged` and `SessionsChanged`.
- **create_worktree(key, name)** checks the name and calls `keitora_tasks::create_worktree` on the setup
  registry.
  - On a sandbox, the target must lie inside the sandbox, because the default `~/.keitora/<proj>` is
    outside it.
  - It emits `WorktreesChanged`.
  - On live, this runs `git worktree add` in the user's repo and creates a branch, exactly as Tauri does.
    The confirm says so.
- **detect_legacy() / migrate_legacy()** work on a sandbox only, searching its `repos/`. On live they
  answer `Ok(None)`, because migrate can set `active` and writes `keitora.toml` into a repo. The Tauri
  app keeps the import.
- **No hook writes here.** The Tauri app installs hooks on its next activation, and #175 owns the
  preview's hook writer.

### D2. The sign-off for live registry writes
- A second switch under Settings → Preview, "Let the preview add projects and worktrees":
  - it is enabled only while "Use my real projects" is on, and asks first;
  - it is stored as `edit_projects` in `preview.json`;
  - it takes effect at the next start;
  - the confirm says: it registers projects in your Keitora registry and runs `git worktree add` in your
    repos; your Keitora sees these changes but never switches its project for them; new worktrees open a
    shell after a restart.
- **The token.** `RegistryWriteSignoff` in `keitora_ui_model::signoff`, minted only in `launch.rs` from a
  `LiveSignoff` plus the stored bool. The `signoff_sites.rs` scan pins its mint, and pins the launch's
  caller to `main.rs`.
  - `--live` takes it from a second key in the env, `KEITORA_GPUI_LIVE_EDIT=signed-off`, so that a dev run
    is signed off the same way.
- **The plumbing.**
  - `Home::live_projects(.., Option<RegistryWriteSignoff>)`, then `RegistryView`'s live scope carries the
    setup path.
  - A new `State::setup_registry()` gives the sandbox's path, or the live path only with the token.
  - `writable_registry()` is unchanged, so reorder, remove, diff-base and the settings' registry writes
    stay read-only on live.

### D3. Writing the live registry safely
- **The lost-update window.** Both apps load, change and save the whole file, with no cross-process lock.
  So a live write re-reads the registry, applies its one change, and saves immediately: a single
  `try_update_at`-style read-modify-write, through `save_to`'s atomic rename. That keeps the window to
  milliseconds.
- **The window that remains.** The Tauri app saving a copy it loaded before our write would drop our
  change. This is recorded as a known risk in the guide, and the remedy is to repeat the action.
- **`active` is never written on live.**

### D4. Lanes after a live add
- Lanes and the server's allowed folders are fixed at start (#167), and a launch in a new worktree already
  refuses with "needs a restart".
- The rail adds no extra note: the refusal toast says it.
- Refreshing lanes at runtime goes to backlog.

## Tests (red first)
- **Sandbox:**
  - onboard: inside versus outside, missing `keitora.toml`, filter pre-check, active set, events;
  - discover: tracked from the view;
  - set: sessions closed and events;
  - create: an outside target refused, inside created, the registry entry written;
  - detect / migrate over `repos/`.
- **Live, on a temp registry through `Home::live_projects`:**
  - without the token every setup write is refused and the registry is byte-identical;
  - with it, onboard registers, never writes `active`, and sets the pick; set and create write;
  - an in-tree legacy folder is refused; detect and migrate give `None`.
- **Sign-off:**
  - the scan pins the new mint and the launch caller;
  - the CLI and env wiring;
  - the Settings switch is disabled unless real projects is on, and its confirm text.

## Out of scope (backlog)
- Refreshing lanes at runtime.
- Legacy import on live.
- A cross-process registry lock.
- Hook writes (#175).

## Refine (one adversarial pass) and revision, approved by the orchestrator
1. **A live save drops unknown fields.** `UserConfig` has no catch-all, so a version gap with
   the Tauri app could wipe newer settings for good. Every live write first runs
   `keitora_tasks::registry_round_trips_at`, which refuses when this build's load and save would
   drop a key, and names that key.
2. **`onboard_at` always set `active`.** Core now has `register_at`, which never activates and
   refuses an in-tree legacy config. It writes only the registry.
3. **The worktree writes could fall back to rewriting `<repo>/keitora.toml`.** Core now has
   `set_registered_worktrees_at` and `create_registered_worktree`, which refuse an unregistered
   project. The create refuses before any git call. Both are used on every home.
4. **Clippy bans:** `register_at`, `register_checked`, `create_worktree`, the two registry-only
   forms and `migrate_legacy` are banned. They are allowed only at the `setup_registry` sites.
5. **The Tauri app is not told about removals, and its worktree list refreshes only on its next
   project load.** Live `set_worktrees` therefore adds only, and the confirm and the guide state
   what the Tauri app sees and when.
6. **Sessions of removed worktrees** close by key and worktree before the write
   (`Sessions::release`), on a sandbox.
7. **Mint rules:**
   - the env key counts only beside the env's sign-off;
   - `edit_projects` counts only beside the Settings opt-in;
   - turning the real projects off clears the permission.

## Commits
1. `feat(core)`: `register_at`, the registry-only worktree writes, and `registry_round_trips_at`.
2. `feat(gpui-backend-real)`: the six calls through `State::setup_registry`, with the
   `RegistryWriteSignoff` minted in the launch.
3. `feat(gpui)`: the second Settings permission.
4. `docs(gpui)`: the guide, and this plan.

## Follow-ups
- Once #175 lands, new worktrees get their hooks through #175's writer, either as a rebase-time
  hook-up or as a follow-up.
- Refreshing lanes at runtime goes to backlog.

## Quality pass (`/code-review high` and `/simplify`)

**Fixed (code review, important):**
- **The lossless check misreported keys this build knows:** an alias such as
  `[claude] skip_permissions`, or a default left out on save. It now asks serde which keys this
  build ignores (`serde_ignored`, pinned to 0.1.10) and refuses only those. A test covers both
  kinds.
- **Sandbox picker:** it refuses a worktree path outside the sandbox.
- **Sandbox import:** `keitora_tasks::legacy_migration_paths` lets it check the derived project
  root and the legacy DB before writing.
- **Sandbox onboarding:** it is refused only for drops that registering the project adds, not for
  ones that are already there.
- **Removed worktrees:** their sessions close after the registry write, so a failed write keeps
  them.

**Fixed (nits):**
- An inherited environment sign-off no longer hides the Settings permission.
- The drawer re-reads the store after any save.
- An empty path stays path-less.
- The refusal text's line continuations are restored.

**Fixed (simplify):**
- `setup_registry` gives a `Setup` enum (sandbox or live).
- One `confine` check and one `project` lookup replace their copies.
- Discovery also ticks an unregistered repo's committed worktrees.

**Skipped:**
- Moving the lossless check under the write lock. The lock is in-process, so it narrows the
  window without closing it. Follow-up: a "shared registry" mode on the keitora-tasks writers.
- `activate` / `registered_only` stay private flags behind named wrappers.
- Consolidating the test fixtures.

## Hooks for added worktrees (after #175 landed)
- No follow-up is needed. #175's writer (`gpui/backend-real/src/hooks.rs` `run_pass`) fills
  hooks for every on-disk worktree of the project the preview shows. It runs on its 30 s
  fingerprint, which includes the worktree set, and on each reseed.
- A worktree that New worktree or the picker adds to the shown project gets its hooks on the
  next pass, within about 30 s. One added to another project gets them when that project is
  next shown.
- On live data it acts only under the real-projects `HookPolicy`.
