# 0171 — GPUI real backend: the settings service

## Goal

Serve the settings drawer's five calls on the real backend, at parity with the Tauri app:
- `get_settings`
- `save_project_settings`
- `save_user_settings`
- `set_skip_permissions`
- `commit_settings_to_project`

They are `not_yet` stubs today (`gpui/backend-real/src/real.rs`), so the drawer shows a load
error in place of its project and user forms. On a sandbox they read and write the sandbox's
own files. On the user's real projects they write only with the user's permission, through
the same lossless check the setup calls use.

## The question for the orchestrator: which switch gates live settings writes?

**Recommendation: widen the existing "Let the preview add projects and worktrees" switch to
"Let the preview edit projects and settings".** Keep the same proof (`RegistryWriteSignoff`),
the same store key (`edit_projects`, no migration) and the same environment key.

Why one switch rather than a new one:
- **The same file, the same risk.** Project and user settings live in the same live registry
  the setup calls already write. They have the same lossless round-trip check
  (`registry_round_trips_at`) and the same check-then-write race the confirm already admits.
  A second switch would guard the same write twice.
- **The tasks precedent doesn't apply.** Task edits got their own switch because they write a
  different store: the task DBs. Settings don't.
- **Less churn.** A separate switch costs:
  - a third proof type in `signoff.rs`;
  - a key in `launch.rs`'s `permissions`;
  - an opt-in, a store key and a Settings row;
  - plus the sign-off site scan.

  That is about 150 lines in files that just changed, for a split few users would want
  (allowing a new worktree but not a new retention period).

What widening adds, said in the confirm copy:
- **Settings saves can write the project's committed `keitora.toml`.** This happens on a
  save when the file exists (the project-level provider paths, as in the Tauri app), and on
  "Commit to project file". These writes are surgical `toml_edit` edits that keep comments and
  unknown keys, made only by an explicit save in the drawer.
- **Today's setup rule changes.** It says a live write "never writes into a repository". That
  stays true for setup (Add project, New worktree); the settings writes are the stated
  exception.

The alternative, if a separate switch is preferred, is "Let the preview change settings",
with its own `LiveSettingsSignoff` modelled on `LiveTasksSignoff`. The service code below is
the same either way: only the gate's proof type changes.

The copy change touches only strings in `settings/preview.rs` and the refusal constant in
`real.rs`. No code in `signoff.rs` or `launch.rs` changes.

## Design

### Shared write rules (keitora-core)

The Tauri app's pure write-shaping helpers move from `src-tauri/src/host.rs` into a new
`keitora_core::settings` module, with their tests, so both apps share one rule set:
- `build_settings_patch`: the form's registry patch, the day floors, an empty step list as an
  explicit value;
- `apply_user_settings`: trimmed paths, empty clears, the default CLI, and whether a path
  changed;
- `apply_skip_permissions`;
- `provider_writes`: the effective provider values as a committed-file write;
- `commit_seed`: the scaffold seeded with the effective values.

`host.rs` calls them instead; its commands don't change. The Tauri DTOs and the snapshot
builder stay in `host.rs`. The preview's snapshot is a different type (`keitora_ui_model`).

### Reads: `get_settings`

On any home, live included (it only reads):
- The active project is the registry's active one as this home's `RegistryView` loads it. On
  live data that is the preview's own pick, never `resolve_active`.
- Its config is `RegistryView::project_config`, which applies the sandbox's own policy on a
  sandbox.
- Availability is the home's discovery (`cli_availability_with`, as `available_providers`
  already does), after `invalidate_discovery_misses` on live data.

A pure `snapshot(config, user, available) -> SettingsSnapshot` maps into the model types: day
counts to `u32`, providers into `ByCli`, the diff base. No active project gives `NotFound`, as
the Tauri app errors.

### Writes

All four writes go through one gate, `State::settings_write()`. It returns the setup calls'
`Setup` (a sandbox's registry and root, or the live registry with `RegistryWriteSignoff` and
the round-trip check), plus the active project's key and config read through the same view.

- **`save_project_settings`:**
  - `UserConfig::update_at(registry, set_project_settings_by_root(root, patch))`.
  - When a registry entry matched and `<root>/keitora.toml` exists,
    `set_project_provider_path` writes each CLI's project path, as the Tauri app does.
  - An unregistered project can't happen here: the active project comes from the registry.
  - Then `ProjectChanged` goes out. `DiffBaseChanged { key }` follows when the base changed,
    with each worktree's cached base invalidated.
- **`save_user_settings`:** `update_at(registry, apply_user_settings)`, then `ProjectChanged`.
  The Tauri app's Antigravity hook re-sync and herdr integration refresh are not run: the
  preview owns no herdr integration, and the hook re-sync is the user's Keitora's (backlog).
- **`set_skip_permissions`:** `modify_at(registry, apply_skip_permissions)`, with no event, as
  in Tauri.
- **`commit_settings_to_project`:**
  - When the file exists, a surgical `write_project_settings` of the effective values.
  - Otherwise, the scaffold seeded with them.
  - On a sandbox, the seed keeps the project's resolved `db_path` and `worktrees_dir`. The
    scaffold's `~/.keitora/…` defaults would make the project unresolvable under the
    sandbox's policy. On live data, the Tauri app's relative or tilde form is kept.
  - The new file is written with the atomic writer, not `write_initial`'s plain `fs::write`.
  - Then `ProjectChanged`.

**Confinement:**
- On a sandbox, `Setup::confine` refuses a project root outside it before anything is
  written. Each write's own `#[allow(clippy::disallowed_methods)]` names the gate.
- On live data, nothing writes without the sign-off. The refusal tells the user to turn the
  switch on, then restart.

The existing sandbox-only settings writes keep `writable()`; widening them is out of scope:
- the agent update skip;
- the check-hours write;
- the deps pin.

### The mock and the contract

The mock already serves all five. The shared contract suite (`settings_contract.rs`) gains:
- the settings round trip (save, read back);
- the day floor's refusal;
- the events.

Both backends run it; the real one on a sandbox.

## Tests (red first)

- **`keitora_core::settings`:** the moved Tauri tests, plus the commit seed's sandbox form.
- **The snapshot mapping:** a pure test over a built `ProjectConfig` and `UserConfig`.
- **The real backend on a sandbox:**
  - each write reads back;
  - a project root outside the sandbox is refused, with nothing written;
  - commit creates a resolvable `keitora.toml`;
  - the events.
- **On live data**, with a temp live registry (`Home::live_at`):
  - every write is refused without the sign-off;
  - with it, a registry this build can't round-trip is refused, with the file unchanged;
  - a write keeps an unknown-to-the-preview key.
- **The contract additions**, on the mock and the real backend.

No test reads or writes the real `%USERPROFILE%\.keitora` or `%APPDATA%\keitora`. Each runs
in a temp home under `EnvOverride::isolated()`.

## Out of scope

- The Antigravity hook re-sync after a user save (the user's Keitora does it); backlog.
- Live writes for the agent update skip, the check interval and the deps pin.
- `set_worktree_diff_base` on live data.

## Decision (orchestrator)

**Widen the switch.** It becomes "Let the preview edit projects and settings", with the same
proof, store key and environment key.
- No migration is needed: the installed preview predates the add-projects switch, so nobody
  consented to the narrower wording. This answers the refine review's one blocker.
- The confirm copy must say plainly that a settings save can write the project's committed
  `keitora.toml` (provider paths, "Commit to project file").
- The Antigravity re-sync skip is backlogged as #204.

## Refine (adversarial review)

Changed by the review:
- **A sandbox save never makes its own project vanish.** Before writing, every path the save
  sets must stay inside the sandbox: the worktrees folder and each project and user CLI path.
  Otherwise the filter would drop the project, or strip the user path on read.
- **One commit seed everywhere.** On a sandbox, a project without a `keitora.toml` is refused
  and filtered out, so a sandbox commit always takes the existing-file branch. The Tauri
  app's relative or tilde seed is kept everywhere, which keeps the committed file shareable.
  The seed is tested pure, and the new-file write on a live temp home.
- **A new `keitora.toml` is written atomically and only if absent:**
  `ProjectConfig::write_initial_atomic` in keitora-tasks (with the dispatch hint), banned in
  backend-real's `clippy.toml` like `write_initial`.
- **Events name the preview's pick.** `ProjectChanged` is built from the home's view
  (`project_event(&s.load()?.user)`), never from the raw registry a write loaded. On live data
  it is the preview's pick, and a write never changes the file's `active`.
- **The snapshot's `project.name` is the registry key** the drawer passes back (Re-discover),
  not the config's name. It's tested with a project whose key and name differ.
- **Diff bases.** A project-level change clears every cached base
  (`keitora_core::diff::invalidate_all_bases`). "Base changed" is decided from the effective
  config before and after.
- **A registry entry gone between read and write** is `NotFound`, with nothing written; live
  data never falls back to the committed-file write.
- **Provider paths.** Only changed provider paths are written to the committed file, so a save
  that changes nothing there leaves it untouched.

Noted, not changed:
- **The registry's comments are dropped on every save.** They already are by the setup writes
  and the Tauri app (`to_string_pretty`), so the copy promises "keeps comments" only for the
  project file.
- **The check-then-write race is no wider than setup's.**
- **On the live shell lane, writes are refused already** (no permissions there), and its
  snapshot shows the lane's inert DB path; acceptable for that scripted run.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A stale test** (code review, important): `settings_calls_are_not_served_yet` still
  expected every settings call to be refused; it is gone, and the drawer tests and the
  contract cover the calls now.
- **A save whose provider path can't be written** (code review, important) still tells the
  rail and the diff view of the registry it already saved. The file write's failure stays
  the call's answer.
- **The real backend lists the registered projects in the rail's order**
  (`ordered_project_names`), as the shared `settings_follow_the_world` contract expects.
- **Committed provider paths are trimmed** before the sandbox check and the comparison, and a
  path outside a sandbox is `Invalid`, like the registry check (code review, nit).
- **`write_initial_new`:**
  - It shares `write_initial`'s text.
  - Its temporary name carries a counter, so two threads never share one.
  - It falls back to an exclusive create where hard links aren't supported, such as FAT or
    some shares (code review, nit; simplify).
- **One copy of each shared helper:**
  - `SettingsProject::to_save()` replaces three hand-written form mappings (the drawer tests,
    the contract and the mock's tests).
  - The drawer tests use the setup tests' sandbox and live homes instead of a copy.
- **Small tidy-ups:**
  - one `has_committed_file`;
  - `changed` is empty for a file-less project instead of two `if committed` blocks;
  - `path_inside` is one line;
  - `setup_registry`'s doc names the settings saves.

Skipped:
- **A fallible-free `ByCli` mapping in place of `tasks_cli`.** The conversion goes through the
  provider name by design, shared with every other real-backend call.
- **A struct in place of `active()`'s triple.**
- **One availability helper shared with `available_providers`.** It lives on the settings
  service, which has no `State`; the two are four lines each.
- **A sandbox check on every registry writer.** Only the drawer's saves can add an outside
  path today.
- **The Antigravity re-sync after a user save** is backlog #204, as decided.
