# 0263 W1: Run settings all the way down

Parent proposal: `plans/0263-post-cutover-architecture.md` (finding F1, workstream W1, decision R5).
Siblings: `02-lifecycle-tests.md`, `03-app-model.md`, `04-hook-recorder.md`.
Position in the one PR: second commit group (order W4, W1, W2, W3). Read-only research was done
on 2026-12-06 against `5f2e11f6`; line numbers below are from that commit and will drift, so
re-find each item by name.

This document stands alone. An implementer needs the repo, this file, `AGENTS.md`, `GLOSSARY.md`,
`docs/architecture.md` sections 2 and 4, and `docs/adr/0004-isolation-is-run-settings.md`.

## 1. Goal

When this group lands:

1. No function that `keitora-core`, `keitora-live`, `keitora-app` or `keitora-surfaces` call
   reads the process environment or the OS profile folders (`dirs::*`). Every path they need
   arrives as a value taken from `keitora_core::run::RunSettings`.
2. `keitora-tasks` reads no environment at all in its library code. The only env readers are
   binaries (`keitora-cli`, `keitora-fake-agents`, `keitora-app` boot through `run::resolve`) and
   test-support guards. The crate-wide `#![allow(clippy::disallowed_methods)]` in
   `crates/keitora-tasks/src/lib.rs:7` is deleted, so clippy proves this.
3. A run given its homes by `--home ROOT` alone resolves a file-less project's `~/.keitora/<name>`
   under that root and never under the real profile, with no env var set to help it.
4. The dead "process registry" twins in `keitora-core` are gone, and `crates/keitora-live/clippy.toml`
   shrinks to the entries that still guard something.
5. `config.rs` (8483 lines) is split: tool discovery moves to `keitora-core::run`; schemas, the
   registry, project-config resolution, `resolve_cli` and `resolve_provider_path` stay in tasks.
6. There is one login-shell PATH probe, not two.

## 2. Current state (evidence)

### 2.1 Every env or `dirs::` read in `keitora-tasks` library code

Test-only reads (`std::env::temp_dir`, reads inside `#[cfg(test)]`) are left out. "App process"
means reachable from `keitora-live`, `keitora-core` or `keitora-app` at runtime.

| Where (`crates/keitora-tasks/src/`) | Reads | App process? | Replaced by |
|---|---|---|---|
| `config.rs:64-65` `expand_tilde` | `KEITORA_CONFIG_HOME`, `KEITORA_HOME` | Yes: via `effective_config` -> `normalize_db_path` (2133), `ProjectConfig::worktrees_root` (1770), `resolve_sidecar_path` (1857), `PtyConfig::herdr_bin_expanded` (671), `resolve_keitora_path` (2547) | `PathRoots::expand_tilde` (section 3.1) |
| `config.rs:86,89` `expand_tilde` | `dirs::home_dir()` | Yes, same path | `PathRoots` user profile |
| `config.rs:1085` `user_config_dir` (via `home.rs:43` `env_override`) | `KEITORA_CONFIG_HOME`, `dirs::config_dir()` | CLI mainly; reachable through `resolve_sidecar_path` from `factory.rs:31` | `PathRoots::registry_dir` |
| `config.rs:2082` `resolve_env_project` | `KEITORA_PROJECT` | CLI only (`resolve`); `resolve_active` is dead | parameter `project_env: Option<&str>` on `resolve`, read in the CLI |
| `config.rs:2595` `login_path` | `SHELL` | Yes (discovery, `unix_spawn_path`, git PATH) | the unified probe in `keitora-core::run::login_env` (3.6) |
| `config.rs:2642` `extra_path_dirs` | `HOME` | Yes (git, `gh`, `unix_spawn_path`) | `ToolEnv` for discovery; the spawn-path slot for git and `gh` (3.7) |
| `config.rs:2676,2722` `unix_spawn_path`, `git_command` | `PATH` | Yes (`git_command` runs for every diff and worktree read) | spawn-path slot (3.7); `unix_spawn_path` moves to core |
| `config.rs:2934` `herdr_release_paths` | `dirs::home_dir()` | No callers anywhere | delete |
| `config.rs:3010,3028,3050,3056,3064,3087,3096` `discover_claude`, `discover_cli` (unix and Windows), `keitora_on_path` (Windows) | `PATH`, `HOME`, `APPDATA`, `LOCALAPPDATA`, `dirs::home_dir()` | Yes: `keitora-live/src/settings.rs:120` (`discover_cli_cached`), `drawer.rs:45`, `settings.rs:800` (`invalidate_discovery_misses`), `real/mod.rs:688` (`keitora_on_path`) | `ToolEnv` (3.5) |
| `config.rs:3227-3257` Windows `discover_cli` | `APPDATA`, `LOCALAPPDATA`, `PATH`, `dirs::home_dir()` | Yes | `ToolEnv` |
| `config.rs:3271` `managed_keitora_bin_dir` | `dirs::data_local_dir()` | No callers anywhere | delete |
| `home.rs:20` `keitora_home` (uses `home.rs:43,103` `env_override`, `os_home`) | `KEITORA_HOME`, `USERPROFILE`/`HOME` | CLI only in practice (callers: `hook_log.rs:64`, `status_store.rs:111`, `live_guard.rs:242`, `config.rs:77`) | `PathRoots::keitora_home` |
| `migration.rs:63` `find_legacy_config` | `KEITORA_SHARED_DIR` | CLI (`main.rs:1540`); the other callers are dead twins | parameter, read in the CLI |
| `github/transport.rs:59` `gh_command` | `PATH`, `HOME` (through `extra_path_dirs`) | No: only the GitHub backend, which `keitora-live` bans (`open_backend`); CLI only | spawn-path slot (3.7) |
| `live_guard.rs:55,148-150` | `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `dirs::*` | Test-support guard (armed only under `cfg(test)` or `live-path-guard`) | stays, with a module-scoped allow (3.9) |
| `test_env.rs` | `set_var`, `remove_var`, `var_os` | Test-support only | stays, module-scoped allow |

The existing root `clippy.toml` already bans all of these; `crates/keitora-tasks/src/lib.rs:7`
switches the ban off for the whole crate, and `crates/keitora-core` has no `clippy.toml` of its own
but is covered by the root one (its `run/env.rs` allows the snapshot module explicitly).

### 2.2 Who calls what today

- `keitora_tasks::effective_config` has 52 call sites. Production ones: `keitora-live/src/registry_view.rs:84`
  (the one backend resolver), `keitora-core/src/activity/mod.rs:298`, `projects/open.rs:38`,
  `projects/overview.rs:41`, `projects/registry.rs:234,298`, `projects/summary.rs:68`, and inside tasks
  `config.rs:1344,2344,2447`, `discovery.rs:138,419`, `registration.rs:59,66`. Tools:
  `tools/keitora-fake-agents/src/hooks.rs:292`, `tools/keitora-test-home/src/rails.rs:234`,
  `tools/keitora-test-home/src/seed.rs:553,585`. The rest are tests.
- `keitora-cli` resolves everything through env-reading tasks functions: `resolve()` (`main.rs:462`,
  `gate.rs:781`), `UserConfig::load()` (`main.rs:633,661,683,1577`), `user_config_path()`
  (`main.rs:1493,1549,1607`), `status_db_path()` (`main.rs:647,665,1144,1433`, `gate.rs:794`),
  `hook_log::hook_log_dir()` (`hook_log.rs:118`), `find_legacy_config()` (`main.rs:1540`). It never
  calls discovery, login PATH or herdr helpers.
- `ProjectConfig::worktree_path` has about 80 call sites across the workspace and falls back to
  `worktrees_root()` (`config.rs:1827-1845`), which calls `expand_tilde`. This is why changing
  `effective_config` alone does not remove the ambient read, and why `worktree_path` must not grow a
  parameter (3.2).

### 2.3 The dead process-registry twins (verified)

For each name below, grep over `crates/` and `tools/` found no call outside the module that defines
it, apart from its own tests. Public re-exports in `keitora-core/src/projects/mod.rs:26-30` were
checked: only `project_overviews`, `projects_overview`, the summary items and `ProjectWorktrees`/
`WorktreeView` are re-exported, and `projects_overview` (the twin) is the only dead one among them.

| File (`crates/keitora-core/src/`) | Delete | Keep (live users) |
|---|---|---|
| `projects/registry.rs` | `registry_path` (50), `reorder_projects` (62), `set_active` (80), `onboard` (122), `detect_legacy` (255), `migrate_legacy` (264), `remove_project` (277) | `*_at` forms, `register_at`, `onboard_with`, `registered_summary`, `find_in_tree_legacy`, `active_summary`, `resolved_project_name`, the event constants and `emit_*` helpers (see note) |
| `projects/summary.rs` | `current_project` (46), `list_projects` (55) | `project_summary`, `project_summaries`, `ProjectSummary` |
| `projects/overview.rs` | `projects_overview` (27) | `project_overviews`, `project_overview` |
| `projects/worktrees.rs` | `worktrees` (36), `worktrees_in` (43), `discover_worktrees` (93), `set_worktrees` (116), `create_worktree` (135), `removed_worktrees` (125, only its own test calls it) | `worktrees_in_with`, `worktree_views`, `ProjectWorktrees`, `WorktreeView` |
| `projects/open.rs` | `open_worktree_shell` (16), `resolve_worktree_dir` (23), `spawn_shell` (81, only caller is `open_worktree_shell`) | `resolve_worktree_dir_in`, `configured_worktree_path`, `check_worktree_name`, `spawn_shell_with` (all three cfg variants) |
| `projects/stores.rs` | `Registry`, `watched_projects`, `RegistryCache`, `REGISTRY`, `REGISTRY_TTL`, `registry()`, `invalidate_registry()`, `SHARED`, `shared()`, and the test `registry_finds_projects_by_resolved_name_and_knows_the_active_one` | `ReadStore`, `ReadStores`, `NEXT_ID` and their two tests (used by `activity/mod.rs:28`, `status/pending.rs:8`, `keitora-live/src/real/mod.rs:38,755,845`) |
| `transfer/registry.rs` | `TransferRegistry::global` (207), `static GLOBAL` (189), free `trail` (563) and `trail_warn` (568) | everything else; `trail_on` is the live path |

Notes:

- The proposal lists `stores.rs` as a whole twin. It is not: `ReadStores` is live. Only the registry
  cache and `shared()` are dead.
- `projects/worktrees.rs` tests at `worktrees.rs:184,211` call `worktrees_in(...)`; rewrite them to call
  `worktrees_in_with(&sessions, &UserConfig::default(), ...)`.
- `registry.rs` tests at `registry.rs:311+` may call the `*_at` forms already; if any calls `onboard(`,
  `set_active(`, `remove_project(` or `reorder_projects(`, switch it to the `*_at` form with a temp
  registry.
- `emit_project_reseed`, `emit_worktrees_changed`, `emit_projects_reordered` (`registry.rs:33,45,56`)
  also have no external callers. They take a sink, so they are not env twins, but check and delete them
  in the same commit if grep still shows none (the constants stay: `keitora-live` reads them).
- `transfer/mod.rs:985-1017` has a source-scan test that forbids the word `global()` in transfer code
  and exempts `registry.rs`. After deleting `global`, remove that exemption (the `if name ==
  "registry.rs" && word == ...` block) so the rule is absolute.
- `keitora-live/src/flows/tests.rs:60-64` is another source scan naming `resolve_active` and
  `user_config_path`; it keeps working (it forbids names), but keep the names in its list.

`crates/keitora-live/clippy.toml` entries that name a deleted item must go (clippy only warns, but CI runs
`-D warnings`, and the file's own header says to check for "does not refer to"). The exact list is in
3.9.

### 2.4 The duplicate login-shell PATH probe

- Tasks: `config.rs:2594` `login_path()` runs `$SHELL` (default `/bin/sh`) with `-l -i -c`, with no
  time limit and no environment scrubbing, and `cached_login_path` (2608) caches it for the process.
  Callers are all inside tasks: `discover_claude` (3018), `discover_cli` (3081, 3101),
  `keitora_on_path` (2975), `unix_spawn_path` (2680) and `git_command` (2724). Nothing outside tasks
  calls `login_path`. It is exported (`lib.rs:55`) but unused outside.
- Live: `crates/keitora-live/src/login_env.rs`. A bounded probe (`PROBE_LIMIT` 3 s, output cap 1 MiB),
  asks the account's shell first (`account_shell`, `getpwuid_r`), validates the shell
  (`is_shell_path`, `usable`), strips `HERDR_*` and `KEITORA_*` from the child's env, reads the PATH
  between marks, and wraps it in `LoginPath` (lazy, once, falls back to the app's own PATH plus the
  usual Homebrew folders). It is `cfg(target_os = "macos")` for `shell_path` and `account_shell`.
  Callers: `host.rs:263,424-428,486`, `flows/guard.rs:12`, `server/lifecycle.rs:60`,
  `home_dispatch_gated.rs:176`, `sessions/host.rs:129`.

The live probe is strictly better (bounded, scrubbed, validated). The tasks one can hang the
discovery thread on a slow profile and is never reaped. The live one survives; it moves to core
(3.6) so discovery can use it.

### 2.5 `keitora-fake-agents`

The proposal says `tools/keitora-fake-agents` "calls `login_path` and would take a dev-dependency on
Core". Both parts are wrong:

- It never calls `login_path` (grep over `tools/keitora-fake-agents/src` finds only
  `keitora_tasks::{effective_config, live_homes, allow_live_paths, path_key::*, LocalStore, UserConfig}`).
- `tools/keitora-fake-agents/Cargo.toml:18` states "Never keitora-core, so its test doubles never unify
  into an app build". It already lists `keitora-core` as a dev-dependency (line 45) for its tests, and
  that stays as it is. The fake gets no new dependency.

What it needs from W1 is a `PathRoots` for `effective_config` (`hooks.rs:292`). It has one without any
env read: `hooks.rs:149-163` already validates `KEITORA_HOME`/`KEITORA_CONFIG_HOME` against `root` and
derives `registry = root/config/keitora/keitora.toml`. It builds
`PathRoots::new(root.join("home"), root.join("config"), root.join("user"))` from the same `root`
(the layout in `docs/architecture.md` section 5).

## 3. Decisions

### 3.1 The input value: `keitora_tasks::PathRoots`

Name: `PathRoots`. It cannot be `Homes` or `UserDirs`: `keitora_core::run::Homes` and `run::UserDirs`
already exist (`run/mod.rs:73,125`) and mean larger things.

Defined in a new file `crates/keitora-tasks/src/roots.rs`, re-exported from `lib.rs`. It lives in tasks
because the CLI must build one without linking Core. Fields are private; all are absolute paths.

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRoots { keitora_home: PathBuf, config_home: PathBuf, user_profile: PathBuf }

impl PathRoots {
    /// Runs the armed live-path check (3.9); aborts in a guarded build on a live or non-temp root.
    pub fn new(keitora_home: PathBuf, config_home: PathBuf, user_profile: PathBuf) -> PathRoots;
    pub fn keitora_home(&self) -> &Path;           // status.db, logs, file-less projects' data
    pub fn registry_dir(&self) -> PathBuf;         // config_home/keitora
    pub fn registry_path(&self) -> PathBuf;        // config_home/keitora/keitora.toml
    pub fn status_db(&self) -> PathBuf;            // keitora_home/status.db
    pub fn hook_log_dir(&self) -> PathBuf;         // keitora_home/logs
    pub fn sidecars_dir(&self) -> PathBuf;         // registry_dir/sidecars
    pub fn user_profile(&self) -> &Path;
    pub fn expand_tilde(&self, s: &str) -> PathBuf;
}
```

`expand_tilde` rule (replaces `config.rs:53-96`): `s` not starting with `~` or `~/` is returned
verbatim. `~/.keitora` or `~/.keitora/<rest>` (separator `/`, and `\` on Windows) becomes
`keitora_home` or `keitora_home/<rest>`. `~` becomes `user_profile`; `~/<rest>` becomes
`user_profile/<rest>`. Nothing else. `keitora_home_takes_tilde` (2264), `RECORDING`,
`HOME_EXPANSIONS`, `record_home_expansions` and `recorded_home_expansions` (2278-2298) are deleted: the
assertion they supported ("a resolution never reached the user's home") is now a plain test on
`PathRoots::expand_tilde`.

Deliberate behavior change: today `~/.keitora/...` follows `keitora_home` only when both
`KEITORA_HOME` and `KEITORA_CONFIG_HOME` are set (or in a guarded test build); a user with
`KEITORA_HOME` alone keeps file-less projects under the real `~/.keitora`. The new rule always follows
`keitora_home`, which is what ADR 0004 says (the Keitora home is a Run setting) and what status.db
already does. The two paths agree for the installed app (`keitora_home` defaults to `~/.keitora`).
The only affected user has set `KEITORA_HOME` alone and has file-less projects. See Risks.

Test-only helper: `PathRoots::for_test(dir: &Path)` under `#[cfg(any(test, feature = "test-support"))]`
returns `PathRoots::new(dir/home, dir/config, dir/user)`.

### 3.2 How the value reaches resolution: argument at the boundary, stamp inside

Do not add a parameter to `worktree_path`, `worktrees_root` and their 80 callers. Instead
`ProjectConfig` gains one `#[serde(skip)]` field, `roots: Option<PathRoots>`, stamped at the resolution
boundary exactly as `effective_worktrees` already is (`config.rs:1538-1546`, skipped so it can never
reach a written `keitora.toml`). Methods that expand `~` use it:

- `worktrees_root()` (1764), `resolve_sidecar_path()` (1853): use `self.roots`. With `None` a `~` path is
  left as written (joined to `root`, as today's "home unknown" fallback). `resolve_sidecar_path`'s
  default (`user_config_dir()/sidecars/<name>.db`) becomes `roots.sidecars_dir().join(...)` and returns
  `None` when `roots` is `None` (docs already allow `None`).
- `ProjectConfig::with_roots(self, roots: &PathRoots) -> ProjectConfig` (new) for tests and scaffolds.

Signatures that gain a `roots: &PathRoots` argument (compile-driven, but this is the expected set):

| Function | New shape |
|---|---|
| `effective_config` (2239) | `effective_config(pref: &ProjectRef, roots: &PathRoots)`; stamps `Some(roots.clone())`; `normalize_db_path` takes `&PathRoots` |
| `ProjectConfig::load` (1724) | `load(path, roots)`; stamps and normalizes `db_path`. `load_raw(path)` is unchanged: it expands nothing |
| `UserConfig::project_config_by_name` (1341) | `(&self, name, roots)` |
| `registered_name`, `registration_for`, `register_checked` (`registration.rs:56,77,176`) | add `roots` |
| `set_project_worktrees_at`, `set_registered_worktrees_at`, `repair_project_worktree_paths` (`discovery.rs`) | add `roots` (private `set_worktrees_in` 124, `effective_entries_for` 415) |
| `migrate_legacy` (`migration.rs:200`) | `migrate_legacy(registry, legacy, roots)` |
| `resolve` (2376), `resolve_in` (2391) | `resolve(roots, project_env: Option<&str>)`; `registry_match` (2339) takes `roots` |
| `resolve_keitora_path` (2543) | `(project, user, roots)` (callers: `keitora-live/src/hooks.rs` x2, `real/mod.rs`, `tools/keitora-test-home/src/cli.rs`) |
| `find_legacy_config` (`migration.rs:60`) | `(shared_dir: Option<&Path>)`; the CLI passes `KEITORA_SHARED_DIR` |
| `create_worktree`, `create_registered_worktree` | take the stamped `ProjectConfig` already; add `roots` only if the compiler asks |

Deleted outright (zero callers outside tasks, or twins): `resolve_active` and `resolve_active_in`
(2430-2460), `Config::find`, `Config::find_active`, `Config::resolved_worktrees` (3511, reads the
process registry; `resolved_worktrees_with` stays), `config_path` (3560), `UserConfig::load` (1164),
`user_config_path` and `user_config_dir` (1078-1090), `keitora_home` (`home.rs:20`),
`status_db_path` (`status_store.rs:110`), `hook_log_dir` and `hook_log_path` (`hook_log.rs:63,68`),
`PtyConfig::herdr_bin_expanded` (667), `herdr_bin_candidates` (684). Verify each by grep before
deleting; callers listed in 2.2 and 2.3 are the only ones found.

Resolve the keitora home for the CLI's `hook_log`: `hook_log::log(...)` in the CLI takes the
`PathRoots` built in `main`; `HookLog*` types stay in tasks.

### 3.3 Who builds `PathRoots`

- App and everything under `boot`: `keitora_core::run::Homes::path_roots(&self) -> PathRoots` (new, in
  `run/mod.rs`): `PathRoots::new(self.keitora_home.clone(), self.config_home.clone(),
  self.user.home.clone())`. `Homes.config_home` is the OS-config base (the registry is
  `config_home/keitora/keitora.toml`, `Homes::registry`), which matches `PathRoots.config_home`.
  `keitora-live` stores it where it stores the registry path today: `RegistryView::at(path)`
  (`registry_view.rs:30`, 7 construction sites in `hooks.rs`, `real/mod.rs`) becomes
  `RegistryView::new(path, roots)`, and `resolve` calls `effective_config(pref, &self.roots)`.
  `keitora-live`'s `State`/`HostEnv` already hold the `Homes` pieces; add `roots` beside them and hand
  it to the few callers listed in 2.2 (`activity/mod.rs:298` gets it through
  `enumerate_worktrees_in(cfg, roots)`; `overview.rs:41`, `open.rs:38`, `registry.rs:234,298` and
  `summary.rs:68` through an extra argument).
- CLI: new `crates/keitora-cli/src/roots.rs` with `pub(crate) fn from_env() -> PathRoots`. It owns what
  `home.rs` had: the "usable override" check (call `keitora_tasks::usable_override`, which stays and is
  pure), the once-per-variable warning (`env_override`, `first_warning`), the `USERPROFILE`/`HOME`
  fallback and the temp-dir fallback (`os_home`, `fallback_home`). It reads `KEITORA_HOME` (default
  `<profile>/.keitora`), `KEITORA_CONFIG_HOME` (default `dirs::config_dir()`), and the profile. It then
  calls the guard's override check (3.9) and `PathRoots::new`. `main.rs:5` already allows
  `disallowed_methods`, so no new allow is needed; add `dirs = "6"` to `keitora-cli/Cargo.toml`.
  `from_env` reads the environment on every call (no `OnceLock`): the CLI's tests set env per test
  through `EnvOverride`, and a cache would break them.
- `keitora-fake-agents`: as in 2.5, from its validated `root`.
- Tools that call `effective_config` on a Test home (`keitora-test-home` `rails.rs:234`, `seed.rs:553,585`):
  build `PathRoots` from the Test home's own layout (`<root>/home`, `<root>/config`, `<root>/user`).
  `keitora-test-home` already knows these folders (`launch.rs:85-99`).

### 3.4 What stays in `keitora-tasks/config.rs`

Schemas and their serde (`CliKind`, `ProviderSpec`, `ProviderConfig`, `UserConfig`, `ProjectConfig`,
`WorktreeEntry`, `UpdatesConfig`, `RecoveryConfig`, `PtyConfig`, `DiffBase`, ...), `UserConfig` read and
write (`load_from`, `update_at`, `save_to`, `write_atomic`), `effective_config`, `ProjectConfig::load*`,
`resolve`, `registry_match`, `stamp_from_registry`, `canonical_key`, path helpers (`strip_extended_prefix*`,
`normalize`, `short_path`), `resolve_cli` (2500), `resolve_provider_path` (2510), `resolve_autonomy`,
`resolve_skip_permissions`, `resolve_keitora_path`, `Config` and `classify_worktree`, `git_toplevel*`,
`git_user_slug`, `current_worktree*`. `resolve_cli` is the one piece the CLI uses of the proposal's
"discovery" group, and it is a pure config rule, so it stays.

A new file `crates/keitora-tasks/src/spawn.rs` takes the lines that tasks itself still needs and that
are not discovery: `CommandNoWindow` (2566-2591), `git_command` (2716), and the unix PATH slot (3.7).
`git.rs:13` and `discovery.rs`/`github/*` import them from there (`crate::spawn::git_command`).

Because tasks itself calls `git_command` (`git.rs:13,24,38`, `discovery.rs:77,285,456,522`,
`github/backend/api.rs:1322`, `config.rs:3596,3613`) and `gh_command`, anything those need cannot move
to Core (tasks cannot depend on Core). That is why they get the slot rather than moving.

### 3.5 What moves to `keitora-core::run::tools` (decision R5, refined)

New file `crates/keitora-core/src/run/tools.rs` (and `login_env.rs`, 3.6), exported from `run/mod.rs`
next to `AgentDiscovery`. The discovery functions take their environment as a value:

```rust
#[derive(Clone)]
pub struct ToolEnv {
    path: Option<OsString>,          // inherited PATH, from SpawnEnv::path()
    home: Option<PathBuf>,           // UserDirs::home
    app_data: Option<PathBuf>,       // Windows APPDATA, from SpawnEnv
    local_app_data: Option<PathBuf>, // Windows LOCALAPPDATA, from SpawnEnv
    login: Arc<LoginProbe>,          // lazily probed once per ToolEnv family (unix)
    cache: Arc<Mutex<HashMap<CliKind, (Instant, Option<String>)>>>,
}
impl ToolEnv {
    pub fn new(spawn: &SpawnEnv, user: &UserDirs) -> ToolEnv;
    pub fn discover_cli(&self, cli: CliKind) -> Option<String>;
    pub fn discover_cli_cached(&self, cli: CliKind) -> Option<String>;
    pub fn forget_misses(&self);                          // was invalidate_discovery_misses
    pub fn keitora_on_path(&self) -> Option<String>;      // login-shell lookup on unix, PATH on Windows
}
```

`RunSettings` gets `pub fn tool_env(&self) -> Option<ToolEnv>` (`None` when `homes` is `None`).
Because the process-wide caches (`LOGIN_PATH` at 2610, `CliCache` at 3198) become per-`ToolEnv`
state, there is no process global left in discovery. Behavior stays identical: a hit is kept, a miss
for `DISCOVER_NONE_TTL` (30 s, constant moves with it), and the login probe runs at most once.

| Item (config.rs line) | Goes to | Callers and new import |
|---|---|---|
| `discover_cli` (3077 unix, 3221 Windows), `discover_claude` (3017, 3045), `agy_*_candidates` (3109, 3118), `codex_unix_candidates` (3135), `first_executable` (3148), the Windows candidate code (3221-3262) | `run::tools`, as `ToolEnv` methods or private fns | none outside discovery except via the cached form |
| `discover_cli_cached` (3188), `discover_cache`, `CliCache`, `discover_cached_with`, `DISCOVER_NONE_TTL` (3159), `invalidate_discovery_misses` (3205), `drop_misses` | `run::tools` | `keitora-live/src/settings.rs:120` becomes `let tools = ...clone(); Arc::new(move |cli| tools.discover_cli_cached(cli))`; `drawer.rs:45` and `settings.rs:800` call `tools.forget_misses()` (the `Settings` service needs the `ToolEnv` handle: it is built where `Discovery::Machine` is built, so pass it down); `keitora-core/src/agent_updates/version.rs:110,253` and `transfer/codex_env.rs:269,340` use `crate::run::tools::DISCOVER_NONE_TTL` |
| `keitora_on_path` (2966, 3009), `keitora_in_login_path`, `keitora_in_path` (2994) | `run::tools` | `keitora-live/src/real/mod.rs:675,688,702`, `cli_notice.rs:35` use `keitora_core::run::tools::keitora_in_path`; `real/mod.rs:688` calls `tools.keitora_on_path()` and loses its `#[allow]` |
| `unix_spawn_path` (2675), `compose_spawn_path` (2652), `prepend_path_dirs` (2617), `extra_path_dirs` (2637) | `run::tools` (unix) as `ToolEnv::unix_spawn_path`; `prepend_path_dirs`/`extra_path_dirs` take `home: Option<&Path>` | only caller `keitora-core/src/agent_updates/version.rs:34` (`base_spawn_path_from`); pass the `ToolEnv` or its path there |
| `find_on_path_windows`, `find_on_windows_path` (2764, 2774), `find_in_path` (2800), `is_executable_file` (2744, 2754) | `run::tools`, public | `keitora-live/src/flows/guard.rs:338,352`, `migrate/client.rs:91`, `server/platform/mac_rules.rs:48`, `keitora-core/src/hooks/claude.rs:277`, `hooks/fill.rs:53` |
| `bundled_cli` (3291), `same_file_name` (3276), `mirror_is_stale` (3311), `mirror_file` (3334), `mirror_file_unlocked`, `mirror_suffix`, `sweep_moved_aside`, `MOVED_ASIDE_MIN_AGE` (3342-3432) | `run::tools` | `keitora-core/src/hooks/cli_install.rs:14`, `keitora-live/src/managed_cli.rs:32,116`, `cli_notice.rs:37`, `hooks.rs:100` |
| `agy_state_dir` (2883) | `run::tools` (pure) | `run/mod.rs:138`, `hooks/trust.rs:92`, `keitora-live/src/real/mod.rs:406,563` and tests |
| `herdr_releases_dir_with_home` (2889), `herdr_release_exes_in` (2919), `herdr_release_order`, `herdr_release_dirs_in`, `compare_versions_desc` (2848), `sort_versions_desc` (2856), `parse_release_version` (2809), `HERDR_EXE_NAME` | `keitora-core/src/deps/` (new `releases.rs`; their only users are `deps/tier1.rs:173,562,698` and `tier2.rs:311`) | |

Deleted instead of moved (no callers anywhere, verified): `herdr_on_path` (2834), `herdr_release_paths`
(2933), `herdr_release_paths_in` (2912), `herdr_release_paths_with_home` (2927),
`herdr_well_known_paths` (2943), `keitora_on_path_fresh` (2974, 2981), `managed_keitora_bin_dir` (3270),
`login_path`'s public export. The string `"keitora_on_path_fresh("` in
`keitora-core/src/hooks/mod.rs:28` is a lint list entry; leave it.

Cycle check: does `keitora-tasks` itself call any moving function? Yes, exactly these, none of them
discovery:

- `git_command`/`gh_command` need `extra_path_dirs`, `prepend_path_dirs`, `cached_login_path`: handled by
  the slot (3.7), not by moving.
- `is_executable_file` is used only inside the moving discovery code. After the move tasks no longer
  needs it (re-grep `crate::config::is_executable_file` in tasks to confirm; `git.rs` does not use it).
- `same_file_name` is used by `bundled_cli` only.
- `strip_extended_prefix` is used by config resolution and stays.

Nothing else moving is called inside tasks, so the move creates no cycle.

### 3.6 One login-shell probe

Survivor: the live implementation. Move `crates/keitora-live/src/login_env.rs` to
`crates/keitora-core/src/run/login_env.rs` and re-export it from live as `pub use
keitora_core::run::login_env;` in `keitora-live/src/lib.rs:35` so the 10 live call sites keep
`crate::login_env::...` unchanged. Changes while moving:

- `shell_path` and `account_shell` become `cfg(unix)` instead of `cfg(target_os = "macos")`
  (`marked`/`BEGIN`/`END` likewise), so Linux uses the same bounded probe. `account_shell` uses
  `libc::getpwuid_r` and `libc::geteuid()` directly (replace `crate::server::mac::process::my_uid()`);
  add `[target.'cfg(unix)'.dependencies] libc = "0.2"` to `keitora-core/Cargo.toml` (`nix` is already
  there; either is acceptable, keep `libc` to match the moved code).
- `is_shell_path`, `is_plain_abs` (from `server/platform/mac_rules.rs`) move with it; `mac_rules.rs`
  imports them back from `keitora_core::run::login_env`. `is_executable` calls
  `crate::run::tools::is_executable_file`.
- `ToolEnv` calls the probe through `login_shell(account_shell(), shell_var, usable)` and `shell_path`
  with `SpawnEnv::pairs()` as the env, wrapped in a per-`ToolEnv` `OnceLock`. Where the probe fails the
  result is `None` and discovery falls back exactly as the tasks code did after `login_path()` returned
  `None`.
- The tasks `login_path`, `cached_login_path`, `PATH_BEGIN`/`PATH_END`, `parse_marked_path` and their
  tests (`parse_marked_path_survives_greeting_noise`, `keitora_in_login_path_reads_the_given_path_not_a_cache`)
  are deleted; the live tests (`the_path_is_what_stands_between_the_marks` and the rest in
  `login_env.rs`) move with the file. Add one core test that `ToolEnv` asks the probe once.

Behavior differences, all improvements: the probe is bounded (3 s) instead of unbounded, scrubs
`HERDR_*`/`KEITORA_*`, and picks the account shell before `$SHELL`.

### 3.7 `git` and `gh` PATH on unix

Tasks cannot read env or call Core, yet `git_command` and `gh_command` must still find Homebrew's
`git-lfs`/`gh` when the app is started from the Dock. Decision: one explicit, write-once value.

In `spawn.rs` (unix only): `static UNIX_SPAWN_PATH: OnceLock<OsString>`, `pub fn
set_unix_spawn_path(path: OsString)` (second call ignored), `git_command()` and `gh_command()` set
`PATH` to it when present and otherwise inherit unchanged. They read no env. `git_path_env`,
`prepend_path_dirs`, `extra_path_dirs` leave tasks (their tests
`prepend_path_dirs_adds_homebrew_and_dedups`, `prepend_path_dirs_handles_empty_current`,
`git_path_env_*` x5 at `config.rs:3681-3750` move with `prepend_path_dirs` to core; the `git_path_env`
ones are deleted with it).

Callers of the setter: the app's boot, after it has a `ToolEnv` (on unix:
`tools.unix_spawn_path()`; probe on a worker thread, never the setup thread, as today's docs say), and
the CLI's `main` on unix with a cheap value that does not spawn a shell (`prepend extra dirs + inherited
PATH`). The CLI used to spawn the login shell for every `git` call; dropping that is a deliberate speedup
and a small macOS behavior change (see Risks). Windows: nothing to set.

This is the one new process-wide slot. It holds a value, not a setting that can isolate a run (a test
home does not change which `git` runs), and it is set by hosts, never read from env.

### 3.8 `login_env` and `agent_updates::version`

`keitora-core/src/agent_updates/version.rs:20` `base_spawn_path()` still reads `PATH` under an allow
whose comment says "removed when its last callers take the Run settings' spawn env". Out of scope here
beyond keeping it compiling: `base_spawn_path_from` calls `ToolEnv::unix_spawn_path` instead of
`keitora_tasks::unix_spawn_path` (3.5).

### 3.9 Lints and guards

- `crates/keitora-tasks/src/lib.rs`: delete line 7. Add `#![allow(clippy::disallowed_methods)]`
  (module-scoped `#[allow]` with a reason, not crate-wide) only on `mod live_guard` and
  `mod test_env`, which are test-support guards. Fix every other site (the table in 2.1 is the
  list). Tests that read `dirs::home_dir()`/env (`config.rs:4904,7194,7246`, `github/*`, etc.) get a
  local `#[allow(clippy::disallowed_methods)] // test reads the host on purpose` or are rewritten to
  use `PathRoots::for_test`.
- Live guard (`live_guard.rs`): keep `armed`, `allow_live_paths`, `guard_armed`, `live_homes`, `check`.
  Add `enforce_roots(&PathRoots)` called by `PathRoots::new` (armed only: abort unless keitora_home and
  `config_home/keitora` are inside the temp dir and outside `live_homes()`). Keep the existing
  `enforce(var, overridden, resolved)` check, now `pub`, and call it from `keitora-cli/src/roots.rs`
  `from_env()` so the "inherited from the shell that started the tests" rule still protects CLI tests.
  `keitora-fake-agents` keeps calling `live_homes()` and `allow_live_paths()` unchanged.
- Root `clippy.toml`: unchanged (it already lists the bans and says that crates with their own file
  repeat them).
- `crates/keitora-core/clippy.toml`: do not add one. Core is already covered by the root file, its only
  env reader is `run/env.rs` (module allow, correct), and a second file would have to repeat the whole
  env list (a crate's `clippy.toml` shadows the root's, as the root file's header notes). After this
  change core has no tasks function left that reads env, so a Core-specific deny list has nothing to
  name. If a later change wants one, it must copy the root's env entries.
- `crates/keitora-live/clippy.toml`: remove these entries (the item no longer exists or no longer
  resolves from the process):
  `keitora_tasks::UserConfig::load`, `user_config_path`, `resolve_active`, `keitora_home`, `resolve`,
  `Config::find_active`, `status_db_path`, `hook_log::hook_log_dir`, `hook_log::hook_log_path`,
  `ProjectConfig::resolve_sidecar_path` (now pure), `managed_keitora_bin_dir`, `keitora_on_path`,
  `keitora_on_path_fresh`, `bundled_cli`, `Config::resolved_worktrees`, `discover_cli_cached`,
  `discover_cli`, `keitora_tasks::config_path`; and from core:
  `projects::list_projects`, `current_project`, `projects_overview`, `worktrees::worktrees`,
  `worktrees::worktrees_in`, `worktrees::set_worktrees`, `worktrees::create_worktree`,
  `stores::registry`, `stores::shared`, `registry::set_active`, `registry::onboard`,
  `registry::migrate_legacy`, `registry::remove_project`, `registry::reorder_projects`,
  `open::resolve_worktree_dir`, `open::open_worktree_shell`, `transfer::registry::TransferRegistry::global`,
  `transfer::registry::trail`, `transfer::registry::trail_warn`.
  Keep: the `*_at` registry writers, `register_checked`, `create_worktree`/`create_registered_worktree`
  (tasks), `UserConfig::{update_at,modify_at,try_update_at,save_to,set_*_at}`, the `config_edit::*`
  writers, `discovery::*`, `ProjectConfig::write*`, the task-store openers, `open_backend`,
  `current_worktree*`, `git_toplevel`, `keitora_live::server::herdr::keitora_home`,
  `VettedExe::host_trusted`, `deps::tier2::{cleanup_staging,prune}`, `registry::migrate_legacy` is gone
  but `keitora_tasks::migrate_legacy` (writes a registry) stays, and the repeated env entries.
  The remaining `#[allow(clippy::disallowed_methods)]` sites that pointed at the deleted entries
  (`real/mod.rs:681`, `settings.rs:119`, the others in `hooks.rs` and `drawer.rs`) are removed with them;
  `cargo clippy` on `keitora-live` will list any that are now unneeded only if
  `clippy::allow_attributes` is on, so grep `disallowed_methods` in `keitora-live/src` and review each.
  Clippy ignores a `disallowed-methods` entry whose crate or item is missing, but it warns
  ("does not refer to an existing function"), and CI uses `-D warnings`. After editing, run clippy and
  search its output for that phrase.

## 4. Change list (commit-sized steps)

Within the W1 group, each step ends green on `cargo clippy --workspace --all-targets --locked -- -D warnings`
and the touched crates' tests. Do not combine steps 4 and 5; step 5 is wide.

1. **Delete the dead twins.** Remove everything in the 2.3 table and the matching `keitora-live/clippy.toml`
   entries and the `transfer/mod.rs` `global()` exemption; fix the two `worktrees.rs` tests; delete dead
   tasks items that need no design (`herdr_on_path`, `herdr_release_paths*`, `herdr_well_known_paths`,
   `herdr_bin_candidates`, `PtyConfig::herdr_bin_expanded` and its tests, `keitora_on_path_fresh`,
   `managed_keitora_bin_dir`, `Config::find`, `config_path`). Grep first. Smallest risk; do it first.
2. **Introduce `PathRoots`** (3.1, 3.9 guard part), `roots.rs`, `Homes::path_roots`, the CLI's `roots.rs`
   with its warn-once helpers, and `PathRoots::for_test`. Nothing calls it yet except new tests.
   `home.rs` keeps `usable_override`, `is_blank`, `KEITORA_HOME_ENV`; the old env functions stay for one more
   step.
3. **Thread roots through resolution** (3.2): change `effective_config`, `ProjectConfig::load`, the stamped
   `roots` field and every function in the 3.2 table; delete `resolve_active*`, `Config::find_active`,
   `Config::resolved_worktrees`, `UserConfig::load`, `user_config_path`, `keitora_home`,
   `status_db_path`, `hook_log_dir/path`, `expand_tilde`'s env code, `RECORDING` machinery. Wire the CLI
   (`main.rs`, `gate.rs`, `hook_log.rs`) to `roots::from_env()` and the app side through
   `RegistryView::new(path, roots)`, `Homes::path_roots`, the `activity` and `projects` call sites, the
   fake agents and test-home tools. This is the wide mechanical commit the proposal's Risks section
   describes; it must include the CLI wiring so no intermediate commit exists where the CLI cannot
   resolve. Update the `live_guard` callers (`enforce_roots`). Remove the env-reading tests in
   `config.rs` that this makes meaningless and replace them with the tests in section 5.
4. **Split `config.rs` and move discovery** (3.4 to 3.8): create `spawn.rs`, `run/tools.rs`,
   `run/login_env.rs`, `deps/releases.rs`; move the code and its tests verbatim first (`git mv` is not
   possible across crates; copy, delete, and keep test names), then change signatures to `ToolEnv`;
   re-point every caller in the 3.5 table; replace `keitora-live`'s own `login_env.rs` with the
   re-export; add `libc` to core; drop the allow on `keitora-live` sites. Add `ToolEnv` to the live host
   state and to the settings service. Delete `login_path`, `cached_login_path`, `PATH_*`,
   `parse_marked_path`.
5. **Drop the crate-wide allow** (3.9): remove `lib.rs:7`, add the two module-scoped allows, fix or allow
   each remaining site, prune `keitora-live/clippy.toml`, run clippy for the three OS targets (3.10).
   Update `docs/architecture.md` section 4 ("Nothing below `main` reads the environment", the sentence
   about `keitora-live/clippy.toml`) and the glossary entry for **Run settings** if its wording
   changed; do not add plan or task identifiers to code, docs or commit messages.

Commit message style: plain Conventional Commits, no trailing task tags (see `AGENTS.md`). Suggested:
`refactor(core): delete the process-registry twins`, `refactor(tasks): resolve project paths from PathRoots`,
`refactor(core): move tool discovery and the login PATH probe into run`,
`chore(tasks): drop the crate-wide env allow`.

## 5. Tests to add

All in `#[cfg(test)]` modules in the same change, using placeholder names (`proj`, `D:/repos/proj`,
users `x`).

`keitora-tasks` (`roots.rs`, `config.rs`):
- `expand_tilde_uses_the_given_roots`: with `PathRoots::new(a/home, a/config, a/user)`,
  `~/.keitora/proj` is `a/home/proj`, `~/.keitora` is `a/home`, `~/x` is `a/user/x`, `~` is `a/user`,
  `/abs` and `rel` are unchanged, and `~/.keitoraX` is `a/user/.keitoraX` (not the home).
- `explicit_roots_ignore_the_environment`: under `EnvOverride::lock()`, set `KEITORA_HOME`,
  `KEITORA_CONFIG_HOME`, `HOME`/`USERPROFILE` to other temp dirs, call
  `effective_config(&ProjectRef::new(root), &roots)` for a file-less project, and assert
  `worktrees_root()`, `tasks.db_path` and `resolve_sidecar_path()` all lie under `roots`, none under any
  env dir. This is the regression test for F1.
- `a_home_only_run_never_reaches_the_real_profile`: roots built as `--home` builds them (one root, three
  subfolders); the file-less project's data lies under it.
- `an_unstamped_config_leaves_a_tilde_path_alone`: `ProjectConfig::scaffold(root).worktrees_root()` (no
  roots) does not expand `~` and `resolve_sidecar_path()` is `None` for the default.
- `load_raw_expands_nothing_and_load_stamps_roots`.
- Rewrite the tests that used `EnvOverride::isolated()` only to survive the old guard (about 31 uses in
  `config.rs`, 9 in `registration.rs`, plus `discovery.rs`, `factory.rs`, `status_store_tests.rs`) to pass
  `PathRoots::for_test(tmp)`; keep `test_env` for the CLI and for tests of the env constructor.
- A source-scan test (like `keitora-core/src/hooks/mod.rs:34-60` and `transfer/mod.rs:985-1017`)
  `no_library_code_reads_the_environment`: scans the production half of every `keitora-tasks/src/**/*.rs`
  except `live_guard.rs` and `test_env.rs` for `env::var`, `var_os`, `env::vars`, `home_dir`,
  `config_dir`, `data_local_dir`, `data_dir`, `env::home_dir` (comments skipped, test modules cut at the
  `#[cfg(test)]` marker). Clippy already enforces this; the scan makes the rule visible and survives a
  future crate-wide allow.
- Guard: `roots_in_a_guarded_build_must_be_in_the_temp_dir` reuses `check` through `enforce_roots`'s
  pure core (the existing `check` tests cover the rest).

`keitora-core`:
- `Homes::path_roots` maps `keitora_home`, `config_home` and `user.home` (a `run/tests.rs` case beside
  the existing resolve tests), including that `registry()` equals `path_roots().registry_path()`.
- `ToolEnv`: discovery over a Test-home-like `SpawnEnv` finds a fake `claude` on its `PATH` and in its
  `home`'s well-known folder and never consults the process (set `PATH` in a temp `ProcessEnv::of`, run
  with the real process `PATH` unset where the test can); the miss cache expires after
  `DISCOVER_NONE_TTL` (move `discover_cli_cached_caches_some_and_expires_none`); `forget_misses` drops
  misses only; the login probe runs once across clones.
- The moved tests: `bundled_cli_*`, `mirror_*`, `find_on_path_windows_*`, `find_in_path_*`,
  `herdr_release_*`, `sort_versions_desc_*`, `parse_release_version_*`, `compose_spawn_path_*`,
  `*_candidates_*`, `first_executable_*`, `executable_predicate_*`, `login_env` tests.
- After the deletion, a test (or the existing `transfer` source scan) that `global()` appears nowhere in
  transfer code.

`keitora-live`:
- `registry_view` test: `RegistryView::new(path, roots).resolve(&file_less_pref)` yields a config whose
  worktrees root is under `roots`, with `KEITORA_HOME`/`HOME` pointing elsewhere.
- The settings service built from a `RunSettings` with `AgentDiscovery::Only(dir)` never calls machine
  discovery (existing tests keep passing; add one asserting `ToolEnv` is untouched).

`keitora-cli`:
- `roots::from_env` honours `KEITORA_HOME`/`KEITORA_CONFIG_HOME` when usable, ignores blank or relative
  values (with the warning), falls back to the profile's `.keitora` and the OS config dir, and applies
  the guard. Move the `home.rs` tests that covered those rules here.
- `keitora-cli`'s one test that the hook command lines Core installs parse is W4's; do not duplicate.

`keitora-fake-agents`:
- The existing role tests (`tests/roles.rs`) must still pass without any env var naming the profile;
  add one that its `lane()` resolves a file-less project under `root/home`.

## 6. Validation

Run in the worktree, with temp dirs on a roomy drive (per `AGENTS.md`/CONTRIBUTING). Do not point any
command at the real `%APPDATA%\keitora` or a running Keitora; tests use temp roots.

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --bins --locked -- -D warnings
cargo test -p keitora-tasks -p keitora-core -p keitora-cli -p keitora-fake-agents -p keitora-test-home --locked
cargo test -p keitora-live --locked
cargo test --workspace --locked          # once, before pushing
pwsh scripts/cross-check.ps1 -Target linux -Clippy
pwsh scripts/cross-check.ps1 -Target macos -Clippy   # unix-only code moves (login_env, spawn path)
```

Greps that must come back empty (AGENTS.md rules plus this plan):

```
git grep -nE 'std::env::(var|var_os|vars|vars_os)|dirs::(home_dir|config_dir|data_dir|data_local_dir)' -- crates/keitora-tasks/src ':!crates/keitora-tasks/src/live_guard.rs' ':!crates/keitora-tasks/src/test_env.rs'   # production code only; review test hits
git grep -nE 'keitora_tasks::(user_config_path|keitora_home|status_db_path|resolve_active|UserConfig::load\(\))' -- crates tools
git grep -nE 'allow\(clippy::disallowed_methods\)' -- crates/keitora-tasks/src/lib.rs
git grep -nE '#[0-9]{3,4}' -- <changed files>
git log -1 --format=%B | grep -E '#[0-9]'
```

Also run clippy on `keitora-live` and grep its output for `does not refer to`. Finally, one manual
check on a real machine once merged: start the app with `--home` and no `KEITORA_*` env, register a
folder with no `keitora.toml`, and confirm its worktrees folder and task DB appear under the given root
and nothing is created under the profile's `.keitora` (`scripts/test-home.ps1 -Reset -Launch app` is the
hand-held way; it sets the env itself, so also launch the exe directly with only `--home`).

## 7. Risks

- **Width of step 3.** `effective_config` and about 12 sibling functions change signature, and the app
  side needs a `PathRoots` where it only had a registry path. It is mechanical and compiler-driven, but
  a reviewer should read it by crate. Keep it one commit including the CLI wiring.
- **Behavior change for `KEITORA_HOME` set alone** (3.1). A user who set only `KEITORA_HOME` and has
  file-less projects will see their default worktrees folder and task DB move from the real
  `~/.keitora/<name>` to `$KEITORA_HOME/<name>`. Mitigation: file-less projects are the scaffold default
  only for projects registered without a `keitora.toml`; the task DB path for a project that already has
  data is stored in its registry entry or file, and only the unconfigured default moves. If this is
  unacceptable, keep today's rule by giving `PathRoots` a sixth field `tilde_keitora: Option<PathBuf>`
  that the CLI sets only when both vars are set, and `Homes::path_roots` always sets; that costs one
  field and one branch in `expand_tilde`. The default here is the simple rule.
- **Login probe moves and widens to Linux.** Linux previously used the unbounded tasks probe; it now
  uses the bounded Mac probe code generalized to unix. The unix code cannot be compiled on Windows by
  `cargo check` locally: CI (Linux) and `cross-check.ps1` cover Linux and macOS compile. A slow profile
  now times out at 3 s and discovery falls back to the well-known folders.
- **CLI git PATH on macOS.** The CLI no longer spawns a login shell for `git`; it uses the extra dirs
  plus its inherited PATH. A user whose `git-lfs` lives only in a login-profile folder not covered by
  the extras would lose LFS in CLI-run git calls. Low risk; the app's own git calls still get the login
  PATH through the slot.
- **Process-wide caches become per-`ToolEnv`.** Anything that created two `ToolEnv`s (a test, or a second
  Settings service) would probe twice. Build one in live's host and share clones.
- **Slot ordering.** On unix, git calls made before the app sets the slot run with the inherited PATH.
  Set it before `Live::open` returns (probe on a worker thread, then set); a call in that window can only
  miss Homebrew, as a bare Dock launch always could.
- **Coordination.** Another branch changes the `RecoveryConfig.resume_concurrency` default at
  `keitora-tasks/src/config.rs:565` and its test at `:4760`. W1 does not touch `RecoveryConfig`, but it
  moves line ranges around it. Expect a trivial textual rebase over those two lines (the struct stays in
  tasks); take their value and keep both edits.

## 8. Out of scope

- The `base_spawn_path()` env read in `keitora-core/src/agent_updates/version.rs:20` (it has its own
  removal note) beyond keeping it compiling.
- Other crates' env reads under their own allows (`keitora-harness`, `keitora-bundle`, `keitora-perf`,
  `keitora-loadgen`, `keitora-test-home`, the app's `boot`/`run::env`). Those are processes.
- Changing `PaneEnv`, `ServerLife` or any herdr server path. W2 owns the server's platform rules.
- A leaf crate for tool discovery (decision R5 holds: Core).
- Removing `registry_round_trips_at` and the registry write lock, or any registry file format change.
- Splitting `config.rs` further than 3.4 (for instance `UserConfig` into its own file) is allowed as a
  follow-up but not required here.
- Adding a `crates/keitora-core/clippy.toml` (see 3.9).

## 9. Cross-references

- `02-lifecycle-tests.md` (W2): touches `keitora-live` `real/tests.rs` and the server modules. It waits
  for the concurrent-resume task. W1's `RegistryView::new(path, roots)` and `ToolEnv` on the live host
  are visible to it; land W1 first so W2's fixtures build `RegistryView`/hosts the final way. W2 can use
  `PathRoots::for_test` and the `Homes` layout from section 3.3.
- `03-app-model.md` (W3): does not use `PathRoots` directly. It touches `Live::open` consumers only through
  the Surfaces, so no overlap beyond `keitora-app/src/shell/first_run_tests.rs:65` (one
  `effective_config` call in a test; give it `PathRoots::for_test`).
- `04-hook-recorder.md` (W4): lands first. It moves `record_session` into `keitora-tasks` and makes
  `keitora-fake-agents` call it; the recorder reads the status DB path, which W1 then gives it as
  `PathRoots::status_db()`. If W4's function takes a `&Path` for the DB (recommended), W1 needs only to
  change the CLI call site that computes it, `main.rs:647,665,1144,1433`. The W4 contract test that parses
  Core's installed hook command lines in `keitora-cli` stays independent of W1.
