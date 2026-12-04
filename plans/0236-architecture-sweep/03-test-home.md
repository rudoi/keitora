# 03 Test home (W3)

## Goal

Provide test-support (`tools/keitora-test-home` and `tools/keitora-fake-agents`) so tests and manual checks get isolation through different Run settings instead of an app-level sandbox (ADR 0004). Behaviour tests move toward the real code running over a Test home (D3). Fake agents sit on the configured CLI path or PATH (D5).

## Context

| # | Question | Decision |
|---|---|---|
| D3 | Mock backend | Shrink it to a **Demo world**: state and scripted timing, with no copied rules. Behaviour tests move toward the real code running over a Test home. |
| D5 | Agents under test | Use the real launch path: Fake agents sit on the configured CLI path or PATH. Hash vetting, the sandbox grammar and the sandbox pane profile leave production. |
| D6 | Home-overlap rails | Test-support only; the app trusts its settings. The `cfg(test)` live-path guard in `keitora-tasks` stays. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R5 | **In test builds, `RunSettings::resolve` refuses the user's real homes.** This applies under `cfg(any(test, feature = "live-path-guard"))`. | The existing live-path guard only covers env-resolved paths (`keitora-tasks/src/live_guard.rs` header). Explicit-path APIs bypass it. This extends the existing test-build guard. Production is unaffected. |
| R6 | **`RunSettings` lives in `keitora-core` (`keitora_core::run`). `World` lives in `keitora-surfaces` behind its `contract` feature.** `keitora-test-home` depends on core, tasks and surfaces(contract), never on `keitora-live`. | This avoids a dev-dependency cycle: live's unit tests use test-home, so if test-home depended on live, those tests would see two copies of live's types. `World` is read mostly by the contract suite. Demo mode, screenshots and perf use the mock's JSON scenarios, not `World` (`backend-mock/src/lib.rs:42,128`). |
| R7 | **User home, Claude config dir and Codex home are Run settings**, resolved once in `main` (env first, then the OS profile folder). Discovery, hooks, transcripts, update panes and Antigravity trust/hooks all read them from settings. | On Windows, `dirs` ignores `USERPROFILE`/`APPDATA` (the same lesson as the 2026-11 registry clobber). So a launcher setting env vars cannot move them. Worse, the live launcher silently falls back to discovery under the *real* profile when a vet fails (`sessions/launcher.rs:112-136`, `keitora-tasks/src/config.rs:3244-3247`), so a test could launch the user's real CLI. |

Related decisions: D3 (mock backend shrinks to a Demo world; behaviour tests move toward real code over a Test home), D5 (agents under test use the real launch path), D6 (home-overlap rails are test-support only).

## Design

### Where things live

Paths are the final ones (W10a moves directories first; this doc renames the fake's package itself, see "Fake agents").

| Thing | Final path | Package |
|---|---|---|
| Test home lib + bin | `tools/keitora-test-home/` (`src/lib.rs`, `layout.rs`, `home.rs`, `seed.rs`, `rails.rs`, `agents.rs`, `launch.rs`, `src/main.rs`) | `keitora-test-home`, `publish = false` |
| Fake agents bin | `tools/keitora-fake-agents/` (was `crates/keitora-sandbox-fake`) | `keitora-fake-agents`, bin `keitora-fake-agents` (was `keitora-sandbox-fake`) |
| Script | `scripts/test-home.ps1` (replaces `scripts/gpui-sandbox.ps1`) | n/a |

### Dependency graph (R6, acyclic)

```
keitora-test-home ──► keitora-core            (RunSettings, run:: env-name constants)
                  ├─► keitora-tasks           (UserConfig, LocalStore, SqliteBackend, path_key)
                  └─► keitora-ui-backend-api  (World; the package W6 turns into keitora-surfaces,
                                               `contract` feature on)
                      (+ keitora-ui-model for SessionState / WorktreeStatus / TaskStatus until W7 re-homes them)
                  [dev] keitora-tasks/live-path-guard, tempfile
                  [normal] tempfile, serde_json, futures (block_on), toml, dirs
```

- Nothing in this crate may name `keitora-live`, `keitora-terminal`, `keitora-app` or `keitora-stream`. `cargo tree -p keitora-test-home` must show none of them (checked by hand in the first commit; a one-line `cargo tree` check goes in the validation list).
- `keitora-fake-agents` keeps its production deps unchanged (`serde_json`, `keitora-tasks`, never `keitora-core`, never `live-path-guard`). Its **dev**-dependencies gain `keitora-test-home`; `keitora-test-home` never depends on `keitora-fake-agents` (it finds the built exe by path), so there is no cycle.
- Consumers add `keitora-test-home` as a **dev**-dependency only: `keitora-live` (today `gpui/backend` = `keitora-ui-backend`), `keitora-app` (today `gpui/app`), `keitora-fake-agents`, `keitora-harness` (a normal dependency of the harness bin only if 08 needs it; 08 decides). Each such crate also keeps `keitora-tasks = { features = ["live-path-guard"] }` in dev-dependencies.
- `World` today is `keitora_ui_backend_api::World` (`gpui/backend-api/src/world.rs`, re-exported from `contract`); the surfaces crate W6 creates must keep exporting it under `contract` (R6). Test-home's `use` lines are the only edit W6/W7 need to make here.

### The `keitora-test-home` library API

Names are final; signatures are sketches.

```rust
// layout.rs
pub const MARKER: &str = "keitora-test-home.toml";          // was "keitora-gpui-sandbox.toml"
pub const DEFAULT_DIR: &str = "keitora-test-home";           // was "keitora-gpui-sandbox"
pub const FAKE_AGENTS_EXE: &str = "keitora-fake-agents.exe"; // was SANDBOX_FAKE_EXE
pub const FAKE_AGENT_BANNER: &str = "keitora fake agent";    // unchanged value
pub const FAKE_NAMES: [&str; 5] =                            // unchanged
    ["codex.exe", "claude.exe", "agy.exe", "npm/codex.exe", "npm/npm.exe"];
pub fn default_root() -> PathBuf;                            // %TEMP%\keitora-test-home

// home.rs
pub struct TestHome { root: PathBuf }                        // Clone, Debug
impl TestHome {
    pub fn create(root: &Path, world: &World) -> Result<TestHome, String>; // rails, then seed; fails if root non-empty
    pub fn bare(root: &Path) -> Result<TestHome, String>;    // layout + empty registry + marker, no World
    pub fn open(root: &Path) -> Result<TestHome, String>;    // rails: marker, overlap, registry containment
    pub fn reset(root: &Path) -> Result<(), String>;         // rails, then remove_dir_all (junctions unlinked)
    pub fn temp(world: &World) -> TempHome;                  // tempdir + create(<tmp>/th, world)
    // layout accessors, all under root:
    pub fn root(&self) -> &Path;
    pub fn home(&self) -> PathBuf;          // <root>/home      KEITORA_HOME; <home>/<key>/tasks.db
    pub fn config_home(&self) -> PathBuf;   // <root>/config    KEITORA_CONFIG_HOME
    pub fn registry(&self) -> PathBuf;      // <config>/keitora/keitora.toml
    pub fn data(&self) -> PathBuf;          // <root>/data      the app data folder (R3 layout lives inside)
    pub fn transfer(&self) -> PathBuf;      // <data>/transfer
    pub fn user(&self) -> PathBuf;          // <root>/user      the profile root
    pub fn codex_home(&self) -> PathBuf;    // <user>/.codex
    pub fn claude_config(&self) -> PathBuf; // <user>/.claude
    pub fn bin(&self) -> PathBuf;           // <root>/bin       fake agents; first on PATH
    pub fn herdr_home(&self) -> PathBuf;    // <root>/herdr
    pub fn tmp(&self) -> PathBuf;           // <root>/tmp       TEMP/TMP
    pub fn ubt_log(&self) -> PathBuf;       // <root>/ubt/Log.txt
    pub fn task_db(&self, key: &str) -> PathBuf; // <home>/<key>/tasks.db
}
pub struct TempHome { /* TempDir + TestHome */ }              // Deref<Target = TestHome>; drops the folder

// launch.rs  (the launcher)
impl TestHome {
    pub fn run_settings(&self) -> Result<RunSettings, String>;            // rails, then settings
    pub fn launch_env(&self) -> Result<Vec<(OsString, OsString)>, String>; // rails, then env
    pub fn launch_args(&self) -> Vec<OsString>;                            // empty today; the place a --home flag goes if 01 adds one
}

// agents.rs
pub enum FakeSource { Built, Exe(PathBuf), Placeholder }
impl TestHome {
    pub fn install_fake_agents(&self, source: FakeSource) -> Result<(), String>;
    pub fn assert_launched_under_bin(&self, program: &Path) -> Result<(), String>; // R7 rail
}

// rails.rs
pub struct LiveHomes(Vec<PathBuf>);      // new(), from_env(), with(), paths(), check(root)
pub fn registry_problems(root: &Path, registry: &UserConfig) -> Vec<String>;
```

Behaviour, decided:

- **`create`**: runs `LiveHomes::from_env().check(root)` first (no write before it passes), refuses a non-empty folder, builds, removes the folder again if the build fails, writes `MARKER` last (so a half-built Test home will not open). Rails are always on: there is no `LiveHomes` argument any more (the old `LiveHomes::default()` in about 60 tests meant "no rail", which D6 turns into "always rails, over the temp dir"; a temp dir never overlaps a real home).
- **`bare`** builds exactly what `create` builds for a world with no projects: every layout folder, the empty `.gitconfig`, an empty registry (`default_cli = Claude`), and the marker. Used by suites that need a layout, not projects (fake-agents tests, server-logic tests).
- **`open`**: marker present, `LiveHomes` check, then `registry_problems` empty.
- **`temp(world)`**: the one-line entry point for in-process tests; the root is `<tempdir>/th`.
- **`transfer()` moves** into the data folder (`<data>/transfer`), as the layout list says; the old `<root>/transfer` is gone.
- **`state_file()` is not carried over.** The app derives its rail state file from the data folder, so a Test home needs no state-file accessor (callers that read `sb.state_file()` today read it from the settings' data folder). Open risk: confirm the name 01 gives the state file; test-home must put nothing at `<root>/gpui-state.json`.
- **Rails are not a mode.** They are checks that run (a) in `create`, `open`, `reset`; (b) at the head of `run_settings()` and `launch_env()` (so every in-process build and every spawn re-checks); (c) in the bin before it prints anything. They live only here; production never calls them.

#### Layout (final)

```text
<root>/
  keitora-test-home.toml      marker, written last
  .gitconfig                  empty global git config (user identity, hooks, signing never apply)
  home/                       KEITORA_HOME; home/<key>/tasks.db
  config/keitora/keitora.toml KEITORA_CONFIG_HOME's registry
  data/                       the app data folder; live scratch (data/transfer) and the R3 files live inside
  user/                       profile root: user/.claude, user/.codex, user/AppData/{Roaming,Local}
  bin/                        fake agents and (optionally) a stand-in keitora; the only place agents are found
  herdr/                      the herdr server's home and session flags
  tmp/                        TEMP/TMP
  ubt/Log.txt                 the UBT log a Test home's builds would write
  repos/<key>/                a real git repo with a committed keitora.toml
  repos/<key>-wt/<name>/      its other worktrees (`git worktree add`)
```

Constraints that stay:

- `<root>\bin` sits beside `<root>\data` and outside every folder `vet_live_agent` forbids (`live_agent_forbidden` in `gpui/terminal/src/sandbox_server.rs`: the data folder, the herdr binary's folder, the app folder, `~/.keitora`, `~/.herdr`). `create` refuses a root that lies inside one of those.
- `create` refuses a root containing any of `( ) & ! % ^ ; " | < >` (`AGENT_METACHARS` in `sandbox_server.rs`, plus `;` which breaks PATH). Test: `create_refuses_a_root_cmd_would_misread`.
- The data folder is inside the root, so `data/transfer` is too.

#### Seeding: what moves from `gpui/backend/src/sandbox.rs`, by name

All of this is **copied** into the new crate in the first test-home commit (the old file stays until the last suite is re-pointed; the final commit of the W2/W3 sequence deletes `sandbox.rs`). Doing it as a copy-then-delete is forced by R19: W3 scaffolding (step 4) lands before the suites move (step 5).

| Item in `sandbox.rs` | Goes to | Change |
|---|---|---|
| `MARKER`, `FAKE_AGENT_BANNER`, `SANDBOX_FAKE_EXE`, `FAKE_NAMES`, `DEFAULT_DIR`, `default_root` | `layout.rs` | renamed as listed above |
| `LiveHomes` (`new`, `from_env`, `with`, `paths`, `check`, private `overlapping`), `HOME_VARS`, `user_homes` | `rails.rs` | `without` is deleted (only the preview's data-folder case used it). `from_env` keeps `keitora_tasks::live_homes()`, `~/.herdr`, `~/.claude`, `~/.codex`, the env overrides not already inside a Test home, and the legacy `keitora-gpui-poc` data folder (dropped in the commit that deletes that fallback, owned by 09) |
| `Sandbox` struct and path methods (`root`, `tmp`, `transfer`, `config_home`, `registry`, `keitora_home`, `user_home`, `bin`, `herdr_home`, `ubt_log`, `task_db`) | `home.rs` as `TestHome` | `keitora_home`→`home`, `user_home`→`user`; `transfer` re-rooted; `opened_at` and `state_file` deleted |
| `create`, `build`, `create_project`, `write_workflows`, `write_sessions`, `write_session`, `write_tasks`, `task_store`, `local_store`, `make_changes`, `git`, `write_files`, `io`, consts `SEED_FILES`, `COMMITTED_EDITS`, `RENAMED_PANEL`, `UNCOMMITTED_EDITS` | `seed.rs` | verbatim; `git`'s test identity email becomes `user@example.com`. `build` also creates `data/`, `repos/`, `ubt/`, `user/.claude`, `user/.codex`, `user/AppData/{Roaming,Local}`, `herdr/`, `tmp/`, `bin/` |
| `write_hook`, `write_hook_at`, `rename_task`, `bind_drive`, `file_request`, `file_dispatch_request` | `seed.rs` (public `impl TestHome`) | verbatim. `write_hook_at` keeps its "db must lie in this Test home" check via `path_key::inside` |
| `install_fakes`, `fake_not_built` | `agents.rs` as `install_fake_agents`, `FakeSource` | see below |
| `open`, `reset`, `guard`, `problems`, `filter_registry`, `project_problems` | `home.rs` / `rails.rs` | `filter_registry` is **not** moved (it mutates a registry for the app; W2 deletes it). `problems` becomes `registry_problems`, **non-mutating**, and no longer uses `ResolvePolicy::sandbox` (see "Registry containment") |
| `shell_env` | deleted | its job is `launch_env()` |
| `require_inside` | deleted | it returns `BackendError`; test-home returns `String` via `path_key::inside` |
| `inside`, `under`, `same`, `same_text`, `comparable`, `plain` | **`keitora-tasks` `path_key`**, not test-home | see next paragraph |
| `in_a_sandbox` | `rails.rs` as `in_a_test_home` (private) | marker constant changes |
| `stand_in_fake_path`, `install_stand_in_fake` (both `#[cfg(test)]`) | deleted | replaced by `FakeSource::Placeholder` |

**The path helpers are production code and must not move into test-home.** `inside`, `same`, `same_text` and `plain` are called from non-test production code that survives W2: `flows/guard.rs` (`vet_live_codex`/vetting: lines near `sandbox::same`, `sandbox::inside`, `sandbox::plain`, `sandbox::same_text`), `hooks.rs` (`inside`), `settings.rs` (`inside`), `launch.rs` (`inside`), `real.rs` (`same`, in the CLI discovery match), `live_dispatch_gated.rs` (`same`), `setup.rs` (`same`), `sessions/pane_io.rs` (`same`). A production crate must never depend on test-support, so the first W3 commit moves them, verbatim with their tests, into `keitora_tasks::path_key` as `under(path, base)`, `inside(root, path)`, `same_path(a, b)`, `same_text(a, b)` (`#[cfg(windows)]`) and `plain(p)`, and switches those call sites (sandbox.rs keeps compiling through `pub(crate) use keitora_tasks::path_key::{...}`). The sandbox-only callers (`require_inside`, `filter_registry`, `problems`) stay in `sandbox.rs` until W2 deletes them. This is a W2 prerequisite that 02 does not list; 02 must reference it.

#### Registry containment (`registry_problems`), without `ResolvePolicy::Sandbox`

`ResolvePolicy::Sandbox` and `ResolveError::OutsideSandbox` are deleted in W2, but test-home must still refuse a registry whose project reaches outside the root. Decision: a pure check with no policy.

1. For every project in the registry: `pref.path` must be `inside(root, ..)`.
2. Read the project's `keitora.toml` with `toml`. If `[project].worktrees_dir` or `[tasks].db_path` is missing, report `"<key>: <field> is unset (it would default under the user's home)"` and **do not** resolve that project. This is what stops `effective_config` from reaching the guarded home resolvers, which abort the process in a test build.
3. Otherwise call `keitora_tasks::effective_config(pref)` and require every path in `pc.referenced_paths(registry)` to be `inside(root, ..)`.
4. Every tool path (`[claude] path`, `[codex] path`, `[antigravity] path`, `[cli] path`, `[pty] herdr_bin`) that is set must be `inside(root, ..)`.

Open risk (logged below): confirm that `effective_config` performs no env or `dirs` lookup when both keys are set. If it does, the check must take the toml route for every field.

#### Fake agents: install and the R7 rail

```rust
impl TestHome {
    pub fn install_fake_agents(&self, source: FakeSource) -> Result<(), String>;
}
```

- `FakeSource::Built`: the `keitora-fake-agents.exe` beside the current test binary's `deps` folder, or beside the current exe (the lookup `built_fake()` in `gpui/backend/tests/common/mod.rs` does today). Missing: `Err("<path> isn't built: run cargo build -p keitora-fake-agents")`.
- `FakeSource::Exe(p)`: that file (used by the fake's own integration tests, which have `env!("CARGO_BIN_EXE_keitora-fake-agents")`). Refused if `p` lies inside the Test home (a reset would delete it).
- `FakeSource::Placeholder`: writes the bytes `placeholder agent: never run` for each name. For in-process tests whose sessions run on a fake host and never spawn an agent (today's `install_stand_in_fake`). Since hash vetting leaves production (D5), the placeholder no longer has to match anything.
- For `Built` and `Exe`: `fs::copy` of our own build into `<root>/bin/<name>` for each of `FAKE_NAMES`, creating `bin/npm/`. Never a system binary.
- Then writes the registry: `[claude] path = <bin>/claude.exe`, `[codex] path = <bin>/npm/codex.exe` (so an agent update finds the fake npm beside it), `[antigravity] path = <bin>/agy.exe` (the old installer set only codex's; D5 puts all three on the configured path), saved with `UserConfig::save_to` on the Test home's own registry.
- `assert_launched_under_bin(program)`: `Err` unless `inside(<root>/bin, program)` (canonical). Tests call it on the program the launcher reports it launched (the vetted exe in a `LiveAgentLauncher` result, or the first token of a typed launch line). This is the R7 fallback hazard: a failed vet that silently falls back to real-profile discovery would launch a program outside `bin`, and the assertion fails. Test: `a_program_outside_the_test_home_bin_fails_the_launch_check`.

#### The launcher (`run_settings`, `launch_env`)

- `run_settings()` calls `RunSettings::resolve_from(..)` (a pure variant of `resolve`, see "Needs from 01") with the Test home's explicit env map and an explicit profile (`user()`), never the process environment and never `dirs`. Because R5's refusal lives in that function, building settings through it exercises the same refusal the app does. The settings it returns name:
  - Keitora home `home()`, config home `config_home()` (registry under it), data folder `data()`;
  - user home `user()`, Claude config dir `claude_config()`, Codex home `codex_home()` (R7);
  - herdr: home `herdr_home()`, socket and pipe names derived from the root (a stable hash of the canonical root, never a fixed name, so two Test homes and the user's herdr never share a pipe); the herdr binary comes from `KEITORA_TEST_HERDR_BIN` if set, else unset (in-process tests that do not start a server need none);
  - pane env source `process` (R8), agent CLI discovery: explicit paths (the three `bin` paths), the log folder `tmp()/logs`, update URL unset, reduced motion off.
- `launch_env()` returns the env a spawned `keitora-app`/`keitora-harness` (or a flow's child) gets: the host's system variables only (`SystemRoot`, `SystemDrive`, `windir`, `PATHEXT`, `ComSpec`), `PATH = <bin>;<SystemRoot>\System32;<SystemRoot>`, `TEMP`/`TMP` = `tmp()`, `HOME`/`USERPROFILE` = `user()`, `APPDATA`/`LOCALAPPDATA` = `user()/AppData/{Roaming,Local}`, plus the Run-setting variables under the names 01 exports as constants in `keitora_core::run` (home, config home, data folder, herdr home, Codex home, Claude config dir, pane-env source). Test-home never spells those names itself, so 01's and 09's renames (R18) cost nothing here.
- Test `launch_env_resolves_back_to_the_same_run_settings`: `resolve_from(launch_env())` equals `run_settings()`. This pins the pair.
- Test `launch_env_names_no_real_home`: every path value in the env lies inside the root or is a system variable.
- Never set by test-home: `KEITORA_PROJECT`, `HERDR_*` other than the herdr home the settings name, or any value read from the process.

#### The bin

`keitora-test-home [create|env|check|reset] [options] [DIR]` (default DIR `default_root()`):

| Command | Options | Does |
|---|---|---|
| `create` (default) | `--reset` delete an existing marked Test home first; `--fake <exe>` (else the `keitora-fake-agents.exe` beside this bin); `--world standard\|tasks\|bare` (default `tasks` = `World::standard().with_tasks()`) | rails on `DIR`; refuses to proceed unless the fake exe exists (before anything is built, reset or reported); builds, installs the fakes, re-opens it, prints the root, registry, `KEITORA_HOME` and the `env` hint. An existing Test home is not rebuilt: its fakes are refreshed and it is re-checked |
| `env` | `--json` (default) or `--lines` | `open(DIR)`, then prints `launch_env()` (`{"root": "...", "env": {"NAME": "value"}}` or `NAME=value` lines) |
| `check` | none | `open(DIR)`; exit 0 if the rails pass, else 1 with the reasons |
| `reset` | none | `TestHome::reset(DIR)` |

Exit codes: 0 ok, 1 refusal or failure, 2 bad usage (the old bin's). The bin's `main` runs `LiveHomes::from_env().check(DIR)` first, **then** calls `keitora_tasks::allow_live_paths()` (it resolves live homes only to keep clear of them), then does the work. It never reads a process variable except through `LiveHomes::from_env`.

### Fake agents (`keitora-fake-agents`)

The package is renamed in the same commit that rewrites it (package and bin `keitora-fake-agents`; `-p` names in `scripts/`, CI and the other crates' dev-dependencies change with it). 09's W10b skips it. Files: `tools/keitora-fake-agents/Cargo.toml`, `src/main.rs`, `src/hooks.rs`, `tests/{console,hooks,roles,server_env,real_server}.rs`, new `tests/marker.rs`.

**Marker.**
- `main.rs`: `const MARKER` becomes `"keitora-test-home.toml"`. During the transition (suites still on the old sandbox) a second constant `OLD_MARKER = "keitora-gpui-sandbox.toml"` is also accepted by `test_home_root` (renamed from `sandbox_root`); the commit that deletes `sandbox.rs` deletes `OLD_MARKER`.
- The "refuse outside a marked Test home" self-check stays as the safety net: `main` still exits `EXIT_OUTSIDE` (65) when no folder above the exe holds the marker.

**Exact checks replaced.**
- `SPAWNED_ENV` (16 names, `main.rs` `const SPAWNED_ENV`) and `env_problems` (the "unexpected X"/"missing X" and the exact-folder comparisons, and the PATH-starts-with-bin check) are replaced by:

```rust
/// Variables naming a home or scratch folder; each one that is set and non-empty must lie
/// inside the Test home's root.
const HOME_VARS: [&str; 11] = ["TEMP", "TMP", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
    "CODEX_HOME", "CLAUDE_CONFIG_DIR", "KEITORA_HOME", "KEITORA_CONFIG_HOME", "HERDR_HOME"];
fn env_problems(vars: &[(String, OsString)], root: &Path) -> Vec<String>;
```

  It reports `"<NAME> is <value>, outside <root>"` for each outside value (names compared case-insensitively; paths compared canonical via `hooks::within`). It reports nothing for a missing or extra variable: live probes inherit the app's env, and live transfers pass `LIVE_CHILD_VARS` (21 names in `flows/guard.rs`), so "exactly these" can no longer hold. `PATH` is not checked (the launcher puts `bin` first; the R7 assertion covers what was launched).
- The check still runs for `app-server`, `exec resume` and `--version`, after the record is written, and still exits `EXIT_ENV` (64) with `"not the Test home's env: ..."`.
- `PANE_ENV` (`["KEITORA_HOME","KEITORA_CONFIG_HOME","PATH"]`) shrinks to `["PATH"]`. `Hooks::open` already writes no rows (and logs `no hooks: ...`) when `KEITORA_HOME`/`KEITORA_CONFIG_HOME` are unset or outside the root, so a pane launched without them still runs, just without hook rows. Tests that assert hook rows run on a launch whose pane env carries those two variables (R8's `process` pane-env source provides them from the launcher's env). Open risk, see notes.
- `PANE_RECORDED_VALUES` is unchanged.

**Flag stripping.** New `fn strip_autonomy(args: &[String]) -> Vec<String>` in `main.rs` drops exactly `--dangerously-skip-permissions` (Claude, Antigravity), `--dangerously-bypass-approvals-and-sandbox` and `--dangerously-bypass-hook-trust` (Codex) wherever they appear (these are the three flags `keitora_core::resume::agent_args` emits). `claude_start` calls `ClaudeStart::of(&strip_autonomy(args))`; no other parsing changes. (Today `ClaudeStart::of` at `main.rs` treats `--dangerously-skip-permissions --resume <id>` as `Other` and so skips the transcript check, which is what the real launch path would hit.) Tests added in `main.rs`: `claude_resume_with_the_skip_permissions_flag_is_still_a_resume`, `claude_continue_with_the_skip_permissions_flag_is_still_a_continue`, `strip_autonomy_drops_only_the_three_autonomy_flags`.

**Hooks (`hooks.rs`).** `lane()` currently resolves each project with `ResolvePolicy::sandbox(root)` (`let policy = ResolvePolicy::sandbox(root);` and `effective_config_with(pref, &policy)`). It becomes:
1. `keitora_tasks::effective_config(pref)` (policy-free; `Hooks::lane` has already called `allow_live_paths()` after `env_refusal` passes, so the guard is off in this process only);
2. the project is skipped (as an unresolvable project is today) unless `within(&pref.path, root)`;
3. its own containment check: every path in `pc.referenced_paths(&user)` and `pc.tasks.db_path` must satisfy `within(.., root)`, else `Err("<key>: <what> <path> is outside the Test home")` for the matching lane (an outside store for the lane at `cwd` stays a refusal, as the test `an_env_or_store_that_isn_t_the_sandbox_s_own_writes_nothing` requires);
4. `use keitora_tasks::{LocalStore, ResolvePolicy, UserConfig}` loses `ResolvePolicy`.

`env_refusal` keeps its signature and its tests (it already is "home/config equal the Test home's own folders, no live home, no `KEITORA_PROJECT`"); only its wording changes ("the Test home's"). In W3 the fake still builds against a `keitora-tasks` that has `ResolvePolicy`, and step 1 is valid either way.

**The marker pin.** New `tools/keitora-fake-agents/tests/marker.rs`, dev-dependency `keitora-test-home`:
- `the_fake_accepts_the_marker_test_home_writes`: `TestHome::bare(<tmp>/th)`, `install_fake_agents(FakeSource::Exe(env!("CARGO_BIN_EXE_keitora-fake-agents").into()))`, run `bin/claude.exe --version` with `env_clear()` + `launch_env()`; exit code is 0 and stdout `2.0.0 (Claude Code)`.
- `the_fake_refuses_a_folder_without_the_marker`: copy the fake into `<tmp>/plain/bin/claude.exe` (no marker above): exit 65.
- `the_fake_accepts_exactly_the_launch_env_it_is_given`: the same run with one home variable (`CODEX_HOME`) set to a path outside the root exits 64 and names `CODEX_HOME`.

Together these pin that the marker, `launch_env()` and the fake's check agree (the fake cannot import test-home's constant, so the pin is behavioural, not a string compare). The two string constants are also compared once, in `tools/keitora-test-home/tests/marker.rs`: `the_marker_is_the_documented_name` asserts `MARKER == "keitora-test-home.toml"` so a rename is a conscious edit of both.

**Not added.** Codex rollout emulation stays out; add it only in the commit that adds a resume test needing it.

**Fake-agent tests, re-pointed (all five stay).**
- `console.rs` (`sandbox(tmp)` builds `bin tmp home config user/AppData/*`, writes the old marker, copies the fake): replace its body with `TestHome::bare(&tmp.join("th"))?` + `install_fake_agents(FakeSource::Exe(FAKE.into()))`; `pane_env(root)` keeps building its env from `th.user()`, `th.tmp()` etc. (rename `sandbox`→`test_home` and the doc strings).
- `hooks.rs` (`sandbox(parent, db_path)` hand-writes a one-project registry): `TestHome::create(&parent.join("th"), &World::standard())`, then overwrite `repos/proj/keitora.toml` only for the cases that need a different `db_path` ("a task store outside"); `pane_env` built from `th.launch_env()` minus system keys it does not need. The refusal table is unchanged.
- `roles.rs`: `sandbox(tmp)` → `TestHome::bare` + `install_fake_agents(Exe)`; `spawned_env(root)` → `th.launch_env()` (it is the env a flow now spawns with); tests `the_spawned_env_passes_exactly` / `an_extra_or_missing_variable_fails` (the unit versions in `main.rs`) are rewritten as `the_launch_env_passes`, `an_extra_variable_is_allowed`, `a_home_outside_the_test_home_fails`, `a_missing_variable_is_allowed`; `a_path_not_led_by_the_sandbox_bin_fails` is deleted (PATH is no longer checked).
- `server_env.rs` and `real_server.rs` import `keitora_terminal::sandbox_server::{SandboxHome, SANDBOX_MARKER, PANE_ENV_CARRIER, ...}`. `SandboxHome` and the sandbox pane profile are deleted in W5 and the server moves in W4. Decision: `server_env.rs` (it tests exactly the deleted sandbox profile's allowlist) is **deleted in the W5 commit that deletes the profile**, its job taken by 04's pane-env test on the new server; `real_server.rs` is re-pointed in the W4 commit that moves the server (`TestHome::bare` + `install_fake_agents(Exe)` + the new server's start, with `launch_env()` as the server's env), keeping every test body. Until then both keep compiling against the old marker through the transition acceptance above.

### Registry, drives, hooks and tasks seeders: unit tests that move with the code

These sandbox.rs tests move into `tools/keitora-test-home/src/*.rs` (same bodies, new names, `TestHome` for `Sandbox`):

| Old test (`sandbox.rs`) | New name |
|---|---|
| `a_changed_worktree_has_committed_uncommitted_and_untracked_changes` | same |
| `a_created_sandbox_resolves_to_its_world` | `a_created_test_home_resolves_to_its_world` |
| `a_created_sandbox_holds_the_world_s_hook_rows_in_each_task_db` | `a_created_test_home_holds_the_world_s_hook_rows_in_each_task_db` |
| `a_sandbox_of_a_world_with_tasks_holds_its_task_store` | `a_test_home_of_a_world_with_tasks_holds_its_task_store` |
| `a_created_sandbox_records_each_workflow_stage_on_its_branch` | `a_created_test_home_records_each_workflow_stage_on_its_branch` |
| `a_created_sandbox_has_no_agent_until_the_fakes_are_installed` | `a_created_test_home_has_no_agent_until_the_fake_agents_are_installed` |
| `the_per_cli_fakes_banner_holds_the_fake_agent_banner` | same (reads `FAKE_AGENT_BANNER`) |
| `create_refuses_a_folder_that_is_not_empty`, `create_refuses_a_live_home_before_writing_anything`, `an_added_home_is_refused_like_the_others`, `a_failed_build_leaves_no_folder_behind` | same |
| `a_home_inside_a_sandbox_is_not_live`, `the_agent_cli_homes_are_live_unless_they_point_into_a_sandbox` | `a_home_inside_a_test_home_is_not_live`, `the_agent_cli_homes_are_live_unless_they_point_into_a_test_home` |
| `open_refuses_a_folder_without_the_marker`, `open_refuses_a_sandbox_overlapping_a_live_home` | `open_refuses_a_folder_without_the_marker`, `open_refuses_a_test_home_overlapping_a_live_home` |
| `open_refuses_a_registry_reaching_outside`, `a_project_without_a_worktrees_folder_reaches_the_user_home`, `a_project_whose_keitora_toml_is_gone_is_dropped_unresolved` | `open_refuses_a_registry_reaching_outside`, `a_project_without_a_worktrees_folder_is_refused_unresolved`, `a_project_whose_keitora_toml_is_gone_is_refused` |
| `the_filter_clears_tool_paths_outside_and_keeps_inside_ones` | `registry_problems_names_each_tool_path_outside_and_none_inside` |
| `a_path_climbing_out_through_a_missing_folder_is_outside` | moves to `keitora-tasks` `path_key` tests |
| `reset_deletes_only_a_marked_sandbox` | `reset_deletes_only_a_marked_test_home` |
| `a_created_sandbox_has_its_scratch_folders` | `a_created_test_home_has_its_layout_folders` (asserts the layout list) |
| `installing_the_fakes_copies_them_and_points_codex_at_the_npm_tree` | `installing_the_fake_agents_copies_them_and_points_each_cli_at_its_exe` (asserts all three registry paths) |
| `installing_a_missing_fake_says_how_to_build_it` | `installing_a_missing_fake_agents_exe_says_how_to_build_it` |
| `a_shell_started_in_the_sandbox_sees_its_homes` | deleted (`launch_env_names_no_real_home` replaces it) |

New tests (behaviour-named): `create_refuses_a_root_cmd_would_misread`, `create_refuses_a_root_inside_a_folder_agents_are_refused_in`, `bare_makes_the_layout_and_an_empty_registry`, `temp_removes_its_folder_when_dropped`, `the_rails_refuse_the_real_homes` (below), `launch_env_resolves_back_to_the_same_run_settings`, `launch_env_names_no_real_home`, `run_settings_refuses_a_root_overlapping_a_real_home`, `a_program_outside_the_test_home_bin_fails_the_launch_check`, `install_with_a_placeholder_writes_inert_files_and_the_registry_paths`, `install_refuses_a_fake_inside_the_test_home`, `the_marker_is_the_documented_name`.

`the_rails_refuse_the_real_homes` (the validation test the doc asks for) builds `LiveHomes::new(vec![<tmp>/live/.keitora, <tmp>/live/.herdr, <tmp>/live/.claude, <tmp>/live/.codex, <tmp>/live/appdata/keitora])` and asserts `create`/`open`/`run_settings` refuse a root equal to, inside, or containing each (the `from_env` set is asserted to contain the real `~/.keitora`, `~/.herdr`, `~/.claude`, `~/.codex` and the app data folder by comparing against `dirs`, never creating anything there).

### Suites re-pointed to Test homes (none dropped, except where a suite asserts sandbox/sign-off/Shared-gate behaviour, which R17 deletes)

Two replacement patterns cover everything:

**Pattern A, in-process real backend over a Test home** (today `Sandbox::create(..)` + `Home::sandbox(&sb)` [+ `.with_fake_source(fake)`], or `Sandbox::create` + `launch::live_projects_launch(LiveSignoff::for_tests(), sb.registry(), LiveDirs{..}, LivePermissions{..}, .., Some(data), &LiveHomes::default())`):

```rust
let th = TestHome::temp(&World::standard().with_tasks());
th.install_fake_agents(FakeSource::Placeholder)?;      // only when the test needs agents; Built when it spawns one
let settings = th.run_settings()?;                     // owned, Clone, public fields: tests set e.g. status_db or user_home
let home = Home::new(&settings);                       // 02 lands Home::new; until then the commit uses the surviving constructor
let b = quiet_sessions(home, Arc::new(RecordingOpener::default()), Some(HostParts::of(host.clone())));
```

`TempHome` owns the folder; tests that kept `(tmp, sb)` pairs keep one binding (`th`). `with_fake_source`, `LiveHomes::default()`, `LiveSignoff::for_tests()`, `LivePermissions`, `LiveAgentsSignoff` and friends disappear from the test (02 deletes the types in the same commit). A test that used `Home::sandbox(&sb)` for a registry-only check uses `Home::new(&settings)` with no agents installed.

**Pattern B, real herdr server** (`gpui/backend/tests/*`): `TestHome::create` + `install_fake_agents(FakeSource::Built)` + the new server's start with `th.launch_env()` (04 provides the server entry point; the `SandboxHome::new(bin, root, &shell_env, live.paths(), &vars, false)` call in `tests/common/mod.rs::start` is the call replaced). Tests keep their `KEITORA_TEST_HERDR_BIN` skip.

Per suite (paths today, with the replacement):

| Suite | Today | Replacement |
|---|---|---|
| Contract real run: `gpui/backend/src/real_tests.rs` (`real_backend`, `sandbox_of`, `backend_contract!(real, ..)`), `gpui/backend/tests/live_canary.rs` (`real(world)`) | `Sandbox::create(&tmp/sb, world, &LiveHomes::default())`, stand-in fake bytes written by hand then `install_fakes`, `Home::sandbox(&sb).with_fake_source(fake)`, `Sandbox::open(..)` for `sb2`, `sb.write_hook`, `sb.rename_task` | Pattern A. `real(world)`: `TestHome::temp(world)`; `install_fake_agents(Placeholder)` when `world.server`; `Home::new(&th.run_settings()?)`; `sb2` is `th.clone()` (no re-open); `set_hook`/`set_task_title` closures call `th.write_hook` / `th.rename_task`. `opening_resolves_the_folder_from_the_registry_and_hands_shells_the_sandbox` asserts `*env == sb.shell_env()`: becomes `opening_resolves_the_folder_from_the_registry_and_hands_shells_the_run_settings_env`, asserting the shell env equals the one derived from the settings (04/02 define the opener's env; the assertion compares against `th.launch_env()`'s Keitora-home pair). The canary's armed-guard stays |
| `gpui/backend/src/sessions/tests.rs` | `bare_sandbox()`/`sandbox()` helpers (`Sandbox::create` + `install_stand_in_fake`), `claude(sb)`, `backend(sb, host)` with `stand_in_fake_path`, `switch_lane`, `Sandbox::open` | Pattern A. `bare_sandbox()` → `bare_home()` = `TestHome::temp(&World::standard())`; `sandbox()` → `home_with_agents()` = the same + `install_fake_agents(Placeholder)`; `backend()` drops `with_fake_source`; `claude(sb)` → `th.bin().join("claude.exe")`. The tests that assert the hash-vet refusal (`is not the sandbox's fake` family) are deleted with the vet (R17); the rest keep their bodies |
| `gpui/backend/src/flows/tests.rs` | `Fixture { sb, fake }` from `real::tests::flows::fixture`, `guard_of` builds `FlowGuard::new(Some(sb.root()), Some(fake), system_env)`, plus source scans | `fixture` uses `TestHome::temp`; `FlowGuard::new` loses its sandbox-root and fake-source arguments (02), so `guard_of` calls the new constructor. **The source scan `flow_and_fake_code_never_runs_or_copies_a_system_binary` lists files by path** (`crates/keitora-sandbox-fake/src`, `.../tests`, `src/sandbox.rs`, `src/bin/gpui-sandbox.rs`); the first commit that moves them updates the list to `tools/keitora-fake-agents/{src,tests}` and `tools/keitora-test-home/{src,tests}` (and drops the two deleted files with the last commit). The "system binary" needles are unchanged, so test-home's `fs::copy` of our own exe passes |
| `gpui/backend/src/sessions/live_flow_tests.rs` | `struct Live { tmp, sb, host, lanes, codex, b }`; `Live::build(Opts { on, launcher, app_path, status, main, user_home, drive })` creates `bare_sandbox()`, writes empty `claude/codex/agy.exe` into `<tmp>/live-bin`, builds the home with `live_projects_launch(LiveSignoff::for_tests(), sb.registry(), LiveDirs{ user_home, status_db, .. }, LivePermissions{ agents: on.then(..), drive: drive.then(..), gate: AfterCutover\|Shared }, .., Some(<tmp>/data), &LiveHomes::default())`; hand-built `app_env` (decoys included) | Pattern A. `Live` holds `th: TempHome` instead of `tmp`+`sb`. `build`: `th = TestHome::temp(&World::standard())`; `th.install_fake_agents(Placeholder)` (empty files in `<root>/bin`, replacing `<tmp>/live-bin`; `bin` passes `vet_live_agent`'s forbidden folders, see Layout); `settings = th.run_settings()?`; `settings.user_home` set per `UserHome` (`Tmp` → `th.user()`, `At(h)` → `Some(h)`, `Missing` → `None`); `settings.status_db = status.then(|| th.root().join("status.db"))` (was `<tmp>\status.db`); `Home::new(&settings)`. `app_env` = `th.launch_env()?` with `PATH` replaced by `app_path(th.root())` and the existing decoys appended (`ProgramFiles(x86)`, `USERDOMAIN`, `NUMBER_OF_PROCESSORS`, the "never passed on" `HERDR_SOCKET_PATH`/`KEITORA_HOME` decoys, `CLAUDE_CODE_ENTRYPOINT`); assertions that mention `tmp/codex-home` or `user/tmp` use `th.codex_home()` / `th.tmp()`. `Opts.on`, `Opts.main` and `Live::new(on)`/`with(on, ..)` lose their flag: `Live::new()`/`Live::with(launcher)`. `drive: true` still binds the drive with `th.bind_drive("proj", DRIVER, W, 0)`. **Deleted** (they assert sign-off or Shared-gate refusals, R17): `off_every_live_flow_still_refuses`, `off_a_live_update_still_refuses`, `off_claude_s_own_updater_is_not_named_by_its_path`, and `a_live_update_refuses_while_the_user_s_app_runs_in_the_preview` becomes `a_live_update_refuses_while_another_keitora_holds_the_status_db` only if W2's status-db rule (R15) still refuses an update then, otherwise it is deleted (02 decides, since it owns R15). All other tests keep their bodies. Windows-only as today. Each test that launches a program adds `th.assert_launched_under_bin(&exe)` on the program the launcher recorded |
| `gpui/backend/src/{health_,setup_,drawer_}tests.rs`, `gpui/backend/src/tasks_tests.rs` | each has its own `sandbox()`/`rig()` helper: `Sandbox::create(&tmp/sb, &World::standard()[.with_tasks()], &LiveHomes::default())` (+ `install_stand_in_fake`), `on_sandbox(sb)` = `quiet(Home::sandbox(sb), ..)`, `on_live(sb, tmp, edit)` = `live_projects_launch(LiveSignoff::for_tests(), ..)` with `RegistryWriteSignoff`/`LiveTasksSignoff` flags | Pattern A. `setup_tests::sandbox()` returns `TestHome::temp(..)` and `on_sandbox`/`on_live` collapse into one `on_home(&th)` (there is one way to run); the `edit`/`tasks` flags and every test that asserts the "off" refusal are deleted with the sign-offs (R17), while the "on" tests keep their bodies. `health_tests::sandbox()` keeps its extra step (a runnable `keitora` stand-in in `bin` and `[cli] path`) using `th.bin()` / `th.registry()`. `drawer_tests` imports `setup::tests::{on_live, on_sandbox, sandbox}`: `a_sandbox_save_never_reaches_outside_it` (asserts the sandbox-only registry filter) is deleted with `filter_registry` (R17); the rest keep their bodies |
| `gpui/backend/src/launch.rs` tests | `Sandbox::create` + `LiveHomes` in about 30 sites testing `choose`, `real_projects`, `live_projects_launch` | the tests of `choose`, sandbox selection, `LiveHomes`-driven refusals and sign-offs are deleted with `launch.rs`'s mode surface (02, R17). The ones that test what a run on a home resolves (`real_projects`: which projects, the data folder, the state file) are rewritten as `Home::new(&settings)` tests in the module that replaces it, over `TestHome::temp` |
| `gpui/app/src/shell/first_run_tests.rs`, `gpui/app/src/banners_tests.rs` | `Sandbox::create(.., &LiveHomes::default())` for a registry and a Keitora home; banners also hand-write a stand-in fake and call `sb.install_fakes` | `TestHome::temp(..)`; `sb.keitora_home()` → `th.home()`; banners: `install_fake_agents(Placeholder)`, `Home::new(&th.run_settings()?)` |
| `gpui/backend/tests/sandbox_dispatch.rs`, `sandbox_drive.rs` | `LiveHomes::from_env()`, `Sandbox::create`, `confine_to_sandbox`, `built_fake()`, `install_fakes`, `common::start(bin, &sb, &live, fake)` | Pattern B. Renamed `real_server_dispatch.rs` and `real_server_drive.rs`; `confine_to_sandbox` is gone; `tests/common/mod.rs::start` takes `&TestHome`, starts the server with `th.launch_env()` and builds the backend with `Home::new(&th.run_settings()?)`; `built_fake()` is deleted (use `FakeSource::Built`); test names `a_board_dispatch_and_a_cli_request_type_into_the_fake_agent_on_a_real_server` and `a_drive_send_then_wait_runs_end_to_end_on_a_real_server` are kept |
| `gpui/backend/tests/sandbox_resolve.rs` | one test, `a_sandboxed_run_never_resolves_a_path_outside_its_sandbox`: drops a project's `keitora.toml`, expects `Sandbox::open` to refuse and the strict resolver never to expand a home | deleted with `ResolvePolicy::Sandbox` (it asserts sandbox behaviour, R17). Its surviving half, "a registry whose project lacks its `keitora.toml` is refused before anything resolves", is `a_project_whose_keitora_toml_is_gone_is_refused` in test-home |
| `gpui/terminal/src/sandbox_server/tests.rs` | `sandbox()` writes `SANDBOX_MARKER` into a temp folder; tests drive `SandboxHome` with a fake OS (`Fake`) | the tests of the sandbox profile, the sandbox marker and `SandboxHome` die in W5 (R17). The ones that stay (spawn, ownership, typed verbs) move with the server in W4 and use `TestHome::bare` for their root (`th.root()`, `th.herdr_home()`, `th.bin()`) in place of the hand-written marker folder |
| `gpui/terminal/src/sandbox_server/tests/live_agents.rs` | `Rig { dir, fake, server, live }` with `<dir>/data` and `<dir>/tools` hand-made; empty CLI files "never run"; sign-off flag `agents: bool` | `Rig` holds a `TestHome::bare`; `data()` → `th.data()`, `tools()` → `th.bin()`; the fake OS stays (no process, no pipe, no real herdr). The `agents: bool` parameter and its "off" cases go with the sign-off |
| `gpui/terminal/src/live_gate_tests.rs` | pure functions over a fake process table (`FakeLive`) | **not a Test-home suite.** It uses no sandbox. It stays as is; the gate fix adds its own tests (02) |
| `crates/keitora-sandbox-fake/tests/*` | see "Fake agents" | `TestHome::bare` / `create` + `install_fake_agents(Exe)` |
| `src-tauri` suites | n/a | not touched here |

Each of these crates keeps `keitora-tasks = { features = ["live-path-guard"] }` in `[dev-dependencies]`. Bins built by a test run (the test-home bin, the fake) call `allow_live_paths()` only after their rails pass; the fake calls it in `Hooks::lane` after `env_refusal`, as today.

### Scripts

**`scripts/test-home.ps1`** (replaces `scripts/gpui-sandbox.ps1`; same header comment style):

```powershell
param(
    [switch]$Reset,                        # delete and rebuild the Test home first
    [string]$Dir = '',                     # default: %TEMP%\keitora-test-home
    [ValidateSet('', 'app', 'harness')]
    [string]$Launch = '',                  # '' = just build and print; app/harness = then start it on the Test home
    [Parameter(ValueFromRemainingArguments)] [string[]]$Rest = @()   # passed to the launched exe
)
```

1. `cargo build -q -j 4 -p keitora-fake-agents -p keitora-test-home` (never builds the app unless `-Launch` is given).
2. `cargo run -q -j 4 -p keitora-test-home -- create [--reset] [DIR]`, forwarding the exit code. The script never deletes anything itself; the bin deletes a folder only when it holds the marker and the rails pass.
3. With `-Launch`: reads `cargo run -q -p keitora-test-home -- env [DIR] --json`, builds the target (`cargo build -q -j 4 -p keitora-app` or `-p keitora-harness`), starts that exe with `Start-Process`-style `-Environment` from the JSON (an environment built from the JSON only, plus nothing else of the shell's), passes `$Rest`, and prints the PID. It never touches a process it did not start and never kills anything.
4. Prints, in the no-launch case, the folder, the registry, and the `-Launch app` command to run next.

The script refuses (exit 1) when `$Dir` resolves to anything under `$env:APPDATA`, `$env:LOCALAPPDATA\keitora`, `$env:USERPROFILE\.keitora`/`.herdr`/`.claude`/`.codex` before calling the bin (a cheap early echo of the rails; the bin remains the authority). Dev hygiene (strip `HERDR_*`, TMP on `D:/scratch/<lane>-tmp`) is unchanged and stays the caller's.

**`scripts/gpui-live-snapshot.ps1`** (read-only before/after check, content unchanged otherwise). Edits:
- The header and `Test-Fixture` comment: "sandbox fixture" → "Test-home fixture" (`FAIL: REGISTRY ... changed and holds a Test-home fixture`). The placeholder names it detects (`proj`, `other-proj`, `shared-tools`) and the temp-folder test stay as they are: they are the World's names and `default_root()` is still under `%TEMP%`.
- The `docs`: "see gpui/perf/README.md, Live runs" line is replaced by `scripts/test-home.ps1` and the harness README (08 owns the exact link).
- `Get-KeitoraHome` keeps resolving `KEITORA_HOME` the way `RunSettings` does (a blank or relative value counts as unset); its comment now points at `keitora_core::run` instead of `gpui/terminal/src/herdr.rs`.
- Rename the file to `scripts/live-snapshot.ps1` is **not** done here (09 owns names under `scripts/`); only the contents change.

## Interfaces with other docs

- **Needs from [01-run-settings.md](01-run-settings.md)** (new, precise):
  1. `keitora_core::run::RunSettings` is `Clone` with public fields, so a test can override one (`settings.status_db = ...`).
  2. A pure `RunSettings::resolve_from(args: &RunArgs, env: &dyn Fn(&str) -> Option<OsString>, profile: Option<&Path>) -> Result<RunSettings, RunError>`; `resolve()` is `resolve_from` over the process env and OS profile. R5's refusal of the user's real homes lives in `resolve_from` under `cfg(any(test, feature = "live-path-guard"))`.
  3. The env-variable names, exported as `pub const` in `keitora_core::run` so test-home never spells them (R18's renames land there once).
  4. No other crate may build `RunSettings` by hand except `resolve_from`; test-home goes through it.
- **Needs from [05-surfaces-and-demo.md](05-surfaces-and-demo.md)**: `World` stays reachable under the surfaces crate's `contract` feature. Until W6 it is `keitora_ui_backend_api::World`; W3 (step 4) lands before W6 (step 12), so test-home depends on the package as it exists then.
- **Needs from [09-layout-tauri-preview.md](09-layout-tauri-preview.md)**: W10a places the directories (`tools/keitora-fake-agents`, `tools/keitora-test-home` is created new); this doc renames the fake's package and bin, so W10b must skip it. W10a's path fixes must include the source scans in `flows/tests.rs` that name `crates/keitora-sandbox-fake`.
- **Provides to [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md)**: `TestHome`, `FakeSource`, rails, and `keitora_tasks::path_key::{under, inside, same_path, same_text, plain}` (the production helpers `sandbox.rs` used to hold; 02's list of what is deleted must not delete these). 02 owns the order of the mode families; each family commit re-points the suites above. 02's `Home::new(&RunSettings)` is what Pattern A calls.
- **Provides to [04-server-and-sessions.md](04-server-and-sessions.md), [08-harness.md](08-harness.md) and [10-parity-and-cleanup.md](10-parity-and-cleanup.md)**: `launch_env()`/`launch_args()` for spawning `keitora-app` or `keitora-harness`, `scripts/test-home.ps1 -Launch`, and Test homes for the smokes and per-operation tests. 04 provides the server entry point Pattern B calls and the `process` pane-env behaviour (R8) the hook-row tests rely on.
- [09-layout-tauri-preview.md](09-layout-tauri-preview.md): `scripts/test-home.ps1` replaces `scripts/gpui-sandbox.ps1`.

## Validation

- `the_rails_refuse_the_real_homes`, `run_settings_refuses_a_root_overlapping_a_real_home`, `create_refuses_a_live_home_before_writing_anything` and `open_refuses_a_test_home_overlapping_a_live_home` pass.
- `a_program_outside_the_test_home_bin_fails_the_launch_check` passes, and every re-pointed test that launches a program asserts `assert_launched_under_bin` on it.
- `the_fake_accepts_the_marker_test_home_writes`, `the_fake_refuses_a_folder_without_the_marker`, `the_fake_accepts_exactly_the_launch_env_it_is_given` (fake-agents) and `the_marker_is_the_documented_name` (test-home) pass.
- The fake's "refuse outside a marked Test home" self-check (exit 65) is covered.
- All suites in the table run on Test homes; the only deletions are the sign-off, Shared-gate, sandbox-filter and hash-vet tests named above (R17).
- `cargo tree -p keitora-test-home` lists none of `keitora-live`, `keitora-ui-backend`, `keitora-terminal`, `keitora-app`.
- Each new tools crate enables `keitora-tasks/live-path-guard` in dev-dependencies, and its bins call `allow_live_paths` only after the rails pass.
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`
- The app is smoke-launched on a Test home, both directly (`scripts/test-home.ps1 -Launch app`) and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests (test-home's seeders and rails compile and run there; `FAKE_NAMES` stays `.exe` names, the macOS follow-up owns unix naming).
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md). Fixtures use placeholder names only (`proj`, `other-proj`, `C:/Users/x/...`, `user@example.com`).

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering and commits

Implementation order as given in the proposal (R19):

4. **W3 scaffolding**: test-home crate, layout, rails, launcher, Fake agent changes.
5. **W2 + W3, suite by suite**: remove one mode family at a time, moving its tests to Test homes in the same commit. The layout stays frozen (R3).

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

Commits of this workstream (Conventional Commits, no IDs, each builds and tests its crates; the Co-Authored-By trailer follows the session's configuration):

Step 4 (scaffolding):
1. `refactor(tasks): share the path comparison helpers through path_key` : add `under`, `inside`, `same_path`, `same_text`, `plain` and their tests to `keitora-tasks`; switch the production call sites in `gpui/backend` (`flows/guard.rs`, `hooks.rs`, `settings.rs`, `launch.rs`, `real.rs`, `live_dispatch_gated.rs`, `setup.rs`, `sessions/pane_io.rs`); `sandbox.rs` re-exports them `pub(crate)`.
2. `feat(test-home): add the Test home crate with its layout, seeders and rails` : `layout.rs`, `home.rs`, `seed.rs`, `rails.rs`, `agents.rs` (`FakeSource`), the moved/renamed tests, the new rail tests; workspace member; dev-dependencies. `sandbox.rs` untouched (copy, not move).
3. `feat(test-home): produce Run settings and the launch environment` : `launch.rs`, the round-trip and no-real-home tests (needs 01 landed).
4. `refactor(fake-agents): rename the crate and check the env against the Test home` : package and bin rename, `HOME_VARS`/`env_problems`, `PANE_ENV` shrink, `strip_autonomy`, transitional second marker, hooks containment, all five test files re-pointed to `TestHome::bare`/`create`, `tests/marker.rs`; update `-p` names in `scripts/`, CI, and `flows/tests.rs`'s source-scan paths.
5. `feat(test-home): add the test-home command and script` : `src/main.rs`, `scripts/test-home.ps1`, the `gpui-live-snapshot.ps1` edits.

Step 5 (jointly with 02's mode-family commits; the test side of each, in dependency order, one commit per row, message `test(<area>): run <suite> on a Test home` or `refactor(<area>): ...` where 02's change is in the same commit):
6. app crate: `first_run_tests`, `banners_tests`.
7. backend: `setup_tests`, `drawer_tests`, `health_tests`, `tasks_tests`.
8. contract real run: `real_tests`, `tests/live_canary.rs`.
9. backend: `sessions/tests.rs`, `flows/tests.rs`, `sessions/live_flow_tests.rs`, `launch.rs` tests.
10. backend: `tests/sandbox_dispatch.rs` → `real_server_dispatch.rs`, `sandbox_drive.rs` → `real_server_drive.rs`, `tests/common/mod.rs`; delete `sandbox_resolve.rs` (these use 04's entry point, so they land with or after 04's server commit if that order is chosen at sequencing).
11. terminal/live server tests (`sandbox_server/tests.rs`, `live_agents.rs`) and fake-agents `real_server.rs` / `server_env.rs`, as the server shrinks (W5) and moves (W4).
12. `refactor(backend): remove the sandbox home` : delete `gpui/backend/src/sandbox.rs`, `src/bin/gpui-sandbox.rs` (and its `[[bin]]`), `scripts/gpui-sandbox.ps1`, the fake's `OLD_MARKER`, the `sandbox` module line and docs in `lib.rs`, and the entries for those files in `flows/tests.rs`'s scan list. This is the commit that makes "no sandbox" true; it is last in group (a)'s test migration, after every suite above is off `Sandbox`.

## Singletonize notes

Calls I made, each with the source I checked and the choice.

| Call | Source checked | Choice |
|---|---|---|
| Test home crate is a **copy** first, `sandbox.rs` deleted in the last commit | `00-overview.md` R19 order: W3 scaffolding (step 4) before suites move (step 5) | copy-then-delete; commit 12 deletes. |
| Path helpers `inside`/`same`/`same_text`/`plain`/`under` are production code | `git grep "crate::sandbox::"` in `gpui/backend/src`: `flows/guard.rs`, `hooks.rs`, `settings.rs`, `launch.rs`, `real.rs`, `live_dispatch_gated.rs`, `setup.rs`, `sessions/pane_io.rs` use them outside `#[cfg(test)]` | move them to `keitora-tasks` `path_key`, not test-home (doc 02 and the proposal silently deleted `sandbox.rs`, which would have broken production). First commit. |
| `World` source at W3 time | `gpui/backend-api/src/world.rs` (`pub use` from `lib.rs`); R19 puts W6 after W3 | depend on `keitora-ui-backend-api` now; it becomes the surfaces crate's `contract` export in W6. |
| `filter_registry` is not moved | 02: "`filter_registry` is deleted"; it mutates a registry the app loads | rails get a non-mutating `registry_problems`. |
| Registry containment without `ResolvePolicy::Sandbox` | `sandbox.rs` `project_problems` used the policy; `live_guard.rs` aborts the process on guarded resolutions | raw-toml precheck that both keys are set before `effective_config`. Risk: see below. |
| Fake package rename done in W3 | `09` lists `keitora-fake-agents` as "was `crates/keitora-sandbox-fake`", W10a keeps package names | the fake's files and every test are rewritten here anyway; rename in commit 4, W10b skips it. |
| Fake env check | `main.rs` `SPAWNED_ENV` (16), `env_problems`; `flows/guard.rs` `LIVE_CHILD_VARS` (21) | "no home variable (11 names) set outside the root"; missing/extra variables allowed; PATH unchecked. |
| Flag stripping set | `keitora-core/src/resume.rs` `SKIP_PERMISSIONS_FLAG`, `agent_args` (codex flags) | strip exactly the three autonomy flags before `ClaudeStart::of`. |
| Transitional marker | old `Sandbox` and `sandbox_server::SANDBOX_MARKER` use the old name until W2/W5 delete them | the fake accepts both markers until commit 12. |
| `PANE_ENV` shrinks to `PATH` | `Hooks::open` already degrades to "no hooks"; real panes' `KEITORA_HOME` is today inert or unset (`LiveShellLayout::shell_env`) | require `PATH` only; hook-row tests rely on R8's `process` pane env. |
| Placeholder vs Built fake | `install_stand_in_fake` (empty "build's fake" bytes) used by in-process tests; `built_fake()` by real-server tests | `FakeSource::{Placeholder, Built, Exe}`. |
| `[claude]`/`[antigravity]` registry paths | `install_fakes` set only `[codex] path`; the doc says claude and codex | set all three. |
| `transfer` and `state_file` | doc: "live scratch (`<data>\transfer`)"; `launch.rs:93` state file; R3 | `transfer = <data>/transfer`; no `state_file` accessor. |
| `live_gate_tests.rs` is not a Test-home suite | `gpui/terminal/src/live_gate_tests.rs` uses `FakeLive`, no sandbox | listed as untouched (the doc's list said it was re-pointed). |
| `sandbox_resolve.rs` deleted, `sandbox_server` profile tests deleted | R17 permits deleting tests that assert sandbox behaviour | deleted; the surviving property is test-home's `a_project_whose_keitora_toml_is_gone_is_refused`. |
| `flows/tests.rs` source scan names paths | `flow_and_fake_code_never_runs_or_copies_a_system_binary` lists `crates/keitora-sandbox-fake/*`, `src/sandbox.rs`, `src/bin/gpui-sandbox.rs` | updated in commit 4 and trimmed in commit 12. |
| `launch_env` var names | 01 lists contents, not names; R18 renames | names come from `keitora_core::run` constants; round-trip test pins them. |

Open risks:
- `effective_config` with both keys set may still consult `dirs`/env (see `config.rs` near line 3244). If it does, `registry_problems` must read every field from the raw toml; verify in commit 2 before relying on it. (The fake is not exposed, since it disarms the guard first.)
- Hook-row tests through a real server require the pane to carry `KEITORA_HOME`/`KEITORA_CONFIG_HOME`. If 04's `process` pane-env path scrubs them (`is_scrubbed` drops `KEITORA_*`), those tests cannot pass; 04 must re-set them from the settings on the server side (R8 says the carrier is re-set after the scrub).
- 01 must provide `resolve_from` (and public fields). If it does not, `run_settings()` has to build the struct directly and R5's refusal is then exercised only by `the_rails_*` tests.
- `UserHome::Missing` in `live_flow_tests` assumes `RunSettings.user_home` is optional; if 01 makes it mandatory, those two tests (`a_live_switch_needs_no_codex_home_or_claude_projects`, the unreachable-home update test) assert the new refusal instead.
- The Windows-only suites cannot be exercised by macOS/Linux CI; `FAKE_NAMES` stays `.exe` until the macOS follow-up.

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
