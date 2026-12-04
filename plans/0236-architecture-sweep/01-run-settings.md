# 01 Run settings (W1)

## Goal

Resolve one `RunSettings` value in `main` and thread it through the app, so that every path, home, server name and knob is a Run setting. After this, "Keitora has one way to run": it runs on whatever its Run settings name, and tests and manual checks get isolation through different settings (ADR 0004). W1 is plumbing only; the sandbox is removed in [02](02-sandbox-and-guard-removal.md).

## Context

| # | Question | Decision |
|---|---|---|
| D2 | Sign-offs | Delete them all: live permissions, `KEITORA_GPUI_LIVE_*`, and the Settings → Preview switches. The app works fully on its home. |
| D6 | Home-overlap rails | Test-support only; the app trusts its settings. The `cfg(test)` live-path guard in `keitora-tasks` stays. |
| D7 | Preview identity | Retire it fully: one (main) identity, no `gpui-preview` channel or promote workflow. `KEITORA_GPUI_*` becomes `KEITORA_*`, with no aliases. |

Each call was checked against the source cited. These are the refine-pass calls (made by the planner, listed for review at the gate).

| # | Call | Why / source |
|---|---|---|
| R3 | **The on-disk layout stays unchanged.** Data folder, `live-herdr\` (resume.db, session flags), `drive-claims.txt`, the state files, and the first-run import targets keep their paths. Only the constants move and get neutral names (out of `signoff.rs::LiveShellLayout`). | The session `server_id()` is the herdr home path (`sessions/mod.rs:487`). It is stamped into drive baselines, and the turn engine ignores other servers' deliveries (`keitora-tasks/src/drive.rs:366-373`). Moving the paths would orphan resume records and in-flight drives for the user's own dogfood install. Keeping them costs nothing. Inert, smoke-only pieces (`shell_env`, `inert_db`) are deleted. |
| R4 | **Uninstalled builds don't default to the real home.** `RunSettings` uses the user's real home by default only when the build is installed (release + bundled herdr, today's `installed()`). A dev or harness run must be given its home: `--home`/env, or `scripts/test-home.ps1`. | Today `cargo run` can never reach live data (`gpui/app/src/real_projects.rs:9-10`). Dropping sign-offs (D2) without this rule would make any `cargo run -p keitora-app` open the user's registry and start panes in their worktrees, which is the "lanes touching the live herdr" incident class. This is a rule about defaults, not a mode: an installed build, or any build given explicit settings, behaves identically. |
| R5 | **In test builds, `RunSettings::resolve` refuses the user's real homes.** This applies under `cfg(any(test, feature = "live-path-guard"))`. | The existing live-path guard only covers env-resolved paths (`keitora-tasks/src/live_guard.rs` header). Explicit-path APIs bypass it. This extends the existing test-build guard. Production is unaffected. |
| R6 | **`RunSettings` lives in `keitora-core` (`keitora_core::run`). `World` lives in `keitora-surfaces` behind its `contract` feature.** `keitora-test-home` depends on core, tasks and surfaces(contract), never on `keitora-live`. | This avoids a dev-dependency cycle: live's unit tests use test-home, so if test-home depended on live, those tests would see two copies of live's types. `World` is read mostly by the contract suite. Demo mode, screenshots and perf use the mock's JSON scenarios, not `World` (`backend-mock/src/lib.rs:42,128`). |
| R7 | **User home, Claude config dir and Codex home are Run settings**, resolved once in `main` (env first, then the OS profile folder). Discovery, hooks, transcripts, update panes and Antigravity trust/hooks all read them from settings. | On Windows, `dirs` ignores `USERPROFILE`/`APPDATA` (the same lesson as the 2026-11 registry clobber). So a launcher setting env vars cannot move them. Worse, the live launcher silently falls back to discovery under the *real* profile when a vet fails (`sessions/launcher.rs:112-136`, `keitora-tasks/src/config.rs:3244-3247`), so a test could launch the user's real CLI. |
| R8 | **Pane env source is a Run setting** (`stock` or `process`, read from `KEITORA_PANE_ENV` in `main`). The server owner re-sets the fork's carrier from it, after the `KEITORA_*`/`GIT_*`/`HERDR_*` scrub. | Today the carrier is scrubbed by the `KEITORA_*` rule and only the sandbox path re-sets it (`sandbox_server.rs:86, 433-436, 495-497`). Without it, the fork lays the HKLM/HKCU environment over pane env (#162's finding). The plan's "the launcher sets the carrier" would otherwise silently do nothing. |
| R18 | **Env var renames apply only to vars that Keitora's own crates read.** Knobs read inside vendored or patched GPUI (`KEITORA_GPUI_VSYNC`, `_DEVICES`, and the a11y replay knob if it is read there) keep their names, so the patch sets don't drift. `KEITORA_GPUI_A11Y` → `KEITORA_A11Y_REPLAY` only if Keitora reads it, because `KEITORA_A11Y` is already the kill switch. A clippy `disallowed-methods` rule on `std::env::var`/`var_os` outside `main`/`run` enforces "nothing reads env below main" in the app crates. | Release/identity check §5. Vendored readers: `gpui/vendor/gpui-pre-windows/src/{early_devices,frame_demand}.rs` and others. |

Related decisions: D2 (sign-offs deleted), D6 (home-overlap rails are test-support only; the app trusts its settings; the `cfg(test)` live-path guard in `keitora-tasks` stays), D7 (`KEITORA_GPUI_*` becomes `KEITORA_*`, no aliases). R3 is quoted because W1 keeps today's layout.

## Design

W1 is plumbing only: it adds the type, resolves it once, and routes every environment, profile-folder and PATH read through it. It changes no behaviour of an installed build with default settings (R4's refusal applies only to uninstalled builds). Paths below are as of the W10a layout (paths moved, package names still `keitora-gpui`, `keitora-ui-backend`, `keitora-terminal`, `keitora-ui-model`). Symbols are given with today's line numbers as a hint only.

### The type: `keitora_core::run`

New module `crates/keitora-core/src/run/` (files `mod.rs`, `env.rs`, `resolve.rs`, `guard.rs`), `pub mod run;` in `lib.rs`. New dependency `dirs = "6"` (the version `keitora-tasks` uses) and a feature `live-path-guard = ["keitora-tasks/live-path-guard"]` on `keitora-core`.

```rust
/// One value, resolved once in `main`, that every path, home, server name and knob comes from.
pub struct RunSettings {
    /// `None`: a Demo-world run (no homes, no persistence, no server, no panes).
    pub homes: Option<Homes>,
    /// The environment child processes inherit, captured once (never looked up for settings).
    pub spawn_env: SpawnEnv,
    pub knobs: Knobs,
}

pub struct Homes {
    pub keitora_home: PathBuf,       // status.db, hook log; `~/.keitora` by default
    pub config_home: PathBuf,        // the OS-config base; the registry is `registry()` below
    pub data_dir: PathBuf,           // the app's data folder (state files, live-herdr\, drive-claims.txt)
    pub legacy_data_dir: Option<PathBuf>, // the proof-of-concept state folder beside a default data_dir; None when data_dir is explicit
    pub os_local_data: Option<PathBuf>,   // the OS local app-data base (managed CLI copy, Tauri-import sources)
    pub user: UserDirs,
    pub herdr: HerdrSettings,
    pub layout: DataLayout,          // R3: derived from data_dir
    pub agents: AgentDiscovery,
    pub pane_env: PaneEnv,
    origins: Origins,                // private: which paths were explicit; read by `is_real_home()` and R4
}
impl Homes {
    pub fn registry(&self) -> PathBuf;     // <config_home>/keitora/keitora.toml
    pub fn status_db(&self) -> PathBuf;    // <keitora_home>/status.db
    pub fn is_real_home(&self) -> bool;    // every path came from the OS default (see R4)
}

pub struct UserDirs {
    pub home: PathBuf,                    // the profile root
    pub claude_config: PathBuf,           // CLAUDE_CONFIG_DIR, else <home>/.claude
    pub codex_home: PathBuf,              // CODEX_HOME, else <home>/.codex
    pub antigravity_config: Option<PathBuf>, // ANTIGRAVITY_CLI_CONFIG_DIR; None = the CLI's default under <home>
    pub ubt_log: Option<PathBuf>,         // <os_local_data>/UnrealBuildTool/Log.txt; None under a home root
}

pub struct HerdrSettings {
    pub bin: Option<PathBuf>,        // the keitora-herdr build to run (`--herdr-bin`, was `--herdr-patched-bin`); None = the bundled build beside the exe
    pub stock_bin: Option<PathBuf>,  // KEITORA_HERDR_BIN: the user's own stock herdr (deps and the read-only live client); never the server's binary
    pub home: PathBuf,               // `layout.herdr_home` by default (R3); `<root>/herdr` under a home root
    pub api_socket: Option<PathBuf>,    // None = derived from `home` by the server owner (today's `ManagedHome::new` rule: `socket_for` on Unix, a pipe name on Windows)
    pub client_socket: Option<PathBuf>, // None = `derive_client_socket(api)`
}

pub struct DataLayout {              // R3: the constants out of `signoff.rs::LiveShellLayout`, same values
    pub live_root: PathBuf,          // <data>\live-herdr
    pub herdr_home: PathBuf,         // <data>\live-herdr\herdr
    pub bin: PathBuf,                // <data>\live-herdr\bin
}                                    // `shell_env`, `inert` and `inert_db` are not carried over (deleted with the sign-offs)

pub enum AgentDiscovery { Machine, Only(PathBuf /* the folder holding claude / codex / agy */) }
pub enum PaneEnv { Stock, Process }   // R8; the value the server owner re-sets on the fork's carrier

pub struct Knobs {                    // raw strings: the existing parse fns keep their signatures
    pub log_filter: Option<String>,   // KEITORA_GPUI_LOG
    pub log_style: Option<String>,    // KEITORA_GPUI_LOG_STYLE
    pub update_url: Option<String>,   // KEITORA_GPUI_UPDATE_URL (the `--update-url` flag still wins)
    pub reduced_motion: Option<String>, // KEITORA_REDUCED_MOTION
    pub marquee: Option<String>,      // KEITORA_GPUI_MARQUEE
    pub a11y: Option<String>,         // KEITORA_A11Y (the kill switch)
    pub after_pid: Option<u32>,       // KEITORA_GPUI_AFTER_PID, taken once
    pub no_agent_integration: bool,   // KEITORA_HERDR_NO_INTEGRATION is set
}

/// A snapshot of the process environment. Windows names match case-insensitively.
pub struct SpawnEnv(Vec<(OsString, OsString)>);
impl SpawnEnv {
    pub fn get(&self, name: &str) -> Option<&OsStr>;
    pub fn path(&self) -> Option<&OsStr>;                 // PATH
    pub fn names(&self) -> impl Iterator<Item = &OsStr>;  // for "strip what the child must not inherit"
    pub fn pairs(&self) -> &[(OsString, OsString)];       // what `HerdrEnv::base` / `ManagedHome::new` take as `vars`
    pub fn string_pairs(&self) -> Vec<(String, String)>;  // `DepsContext::env` (UTF-8 names and values only)
}
```

Env var names live in one place, `run::env_names` (constants with today's values: `KEITORA_GPUI_DATA_DIR`, `KEITORA_GPUI_LOG`, ...). The W10b rename (D7, R18) is then one file plus docs. W1 does not rename any variable.

**Inputs and entry points.**

```rust
pub struct RunArgs {                  // filled by the app's clap layer; core has no clap dependency
    pub home_root: Option<PathBuf>,       // --home ROOT
    pub keitora_home: Option<PathBuf>,    // --keitora-home
    pub config_home: Option<PathBuf>,     // --config-home
    pub data_dir: Option<PathBuf>,        // --data-dir
    pub user_home: Option<PathBuf>,       // --user-home
    pub herdr_home: Option<PathBuf>,      // --herdr-home
    pub herdr_bin: Option<PathBuf>,       // --herdr-bin
    pub agents: Option<AgentDiscovery>,   // --agents machine|DIR
    pub pane_env: Option<PaneEnv>,        // --pane-env stock|process
    pub installed: bool,                  // set by main: `run::installed_build(current_exe)`
    pub data_dir_name: &'static str,      // the identity's folder name (`identity::DATA_DIR_NAME`)
    pub legacy_dir_name: &'static str,    // `identity::LEGACY_DIR_NAME`
}

pub fn resolve(args: &RunArgs, env: &ProcessEnv) -> Result<RunSettings, RunError>;   // OS folders from `OsDirs::current()`
pub fn resolve_with(args: &RunArgs, env: &dyn Fn(&str) -> Option<OsString>, os: &OsDirs,
                    real_homes: &[PathBuf], guard: Guard) -> Result<RunSettings, RunError>; // pure: the tests' entry point
impl RunSettings { pub fn demo() -> RunSettings }   // homes None; the harness's screenshot, perf and demo runs
pub fn installed_build(current_exe: Option<&Path>) -> bool  // !cfg!(debug_assertions) && bundled_herdr_dir(exe).is_some()

/// The only code that touches the process: `capture()` snapshots every variable, removes
/// `KEITORA_GPUI_AFTER_PID` from the process, and must run before any thread starts.
pub struct ProcessEnv { /* snapshot */ }
impl ProcessEnv { pub fn capture() -> ProcessEnv; pub fn get(&self, k: &str) -> Option<OsString>; pub fn spawn_env(&self) -> SpawnEnv; }
pub struct OsDirs { pub home: Option<PathBuf>, pub config: Option<PathBuf>, pub data_local: Option<PathBuf>, pub state: Option<PathBuf> }
impl OsDirs { pub fn current() -> OsDirs }  // the one `dirs::*` call site
```

`env.rs` is the one file with `#![allow(clippy::disallowed_methods)]` (`std::env::vars_os`, `remove_var`), and `OsDirs::current` carries an item-level allow (`dirs::home_dir`, `config_dir`, `data_local_dir`, `state_dir`).

**Resolution order for each path** (the same for every path, written once in `resolve.rs`): a specific flag, then `--home ROOT`'s derived value, then the specific env var, then the OS default. A `--home` root beats the environment on purpose: a shell that has `KEITORA_HOME` pointing at the real home must not leak through an isolated run. An env value that is blank or not absolute counts as unset (`keitora_tasks::usable_override`, already public).

| Setting | `--home ROOT` derives | Env var | OS default |
|---|---|---|---|
| `keitora_home` | `<ROOT>/home` | `KEITORA_HOME` | `<profile>/.keitora` (`USERPROFILE` on Windows, `HOME` elsewhere, then `OsDirs.home`) |
| `config_home` | `<ROOT>/config` | `KEITORA_CONFIG_HOME` | `OsDirs.config` (the registry is `<config_home>/keitora/keitora.toml`, as `user_config_path`) |
| `data_dir` | `<ROOT>/data` | `KEITORA_GPUI_DATA_DIR` (relative: `RunError::RelativeDataDir`, not a silent fallback) | `<LOCALAPPDATA \| XDG_STATE_HOME \| ~/.local/state>/<args.data_dir_name>`; `legacy_data_dir` = `<same base>/<args.legacy_dir_name>` |
| `user.home` | `<ROOT>/user` | `KEITORA_USER_HOME` (new) | `USERPROFILE` / `HOME`, then `OsDirs.home` |
| agent dirs (`claude_config`, `codex_home`, `antigravity_config`) | `<ROOT>/user/.claude`, `<ROOT>/user/.codex`, `None` | `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `ANTIGRAVITY_CLI_CONFIG_DIR`, read only when `user.home` is not explicit | `<user.home>/.claude`, `<user.home>/.codex`, `None` |
| `herdr.home` | `<ROOT>/herdr` | none | `layout.herdr_home` (frozen by R3) |
| `agents` | `Only(<ROOT>/bin)` | none | `Machine` |
| `pane_env` | `Process` | `KEITORA_PANE_ENV` (`stock` or `process`; anything else: `RunError::BadPaneEnv`) | `Stock` |
| `ubt_log` | `None` | none | `<os_local_data>/UnrealBuildTool/Log.txt` |

`--home ROOT` follows the Test home layout (03: `<root>/{home,config,data,user,bin,herdr,tmp}`). R3's frozen layout applies to the default only. The agent-dir env vars are ignored once `user.home` is explicit, so a test cannot reach the real `~/.claude` through `CLAUDE_CONFIG_DIR` (R7).

**R4, exactly.** `resolve_with` records for every path whether it was explicit (a flag, `--home`, or an env override) or an OS default. If `args.installed` is false and any of `keitora_home`, `config_home`, `data_dir`, `user.home`, `herdr.home` came from the OS default, it returns `RunError::NeedsHome { defaulted: Vec<&'static str> }`. The message names those paths and the two ways out (`--home <dir>`, or set each override) and points at `scripts/test-home.ps1`. `installed_build` is today's `real_projects::installed()` moved: `!cfg!(debug_assertions)` and `keitora_core::herdr_bundle::bundled_herdr_dir(current_exe).is_some()`. `real_projects::installed()` becomes a one-line wrapper until W2 deletes the file. A debug build, or a release build without the bundled herdr (the harness, `target/release`), is "not installed". `Homes::is_real_home()` is true when every path came from the OS default. The first-run import from the Tauri app (`shell::first_run`) and the managed CLI copy (`backend::managed_cli`) run only then, so a run on a given home never touches the real Tauri data or `%LOCALAPPDATA%\Keitora\bin`.

`RunError::NeedsHome` makes `main` print the message and exit 2. Every other `RunError` goes to the existing start-failure window (`run_start_failure`) with its message.

**R5, exactly.** `guard.rs`, compiled under `#[cfg(any(test, feature = "live-path-guard"))]`:
- `keitora_tasks::live_guard` gets one new public fn, `guard_armed() -> bool` (today's private `armed()`), re-exported next to `allow_live_paths` and `live_homes`. `resolve` passes `Guard::Armed` when `guard_armed()` is true; the unit tests pass `Guard::Armed` or `Guard::Off` directly.
- `real_homes(os: &OsDirs, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf>` is the pure form of `keitora_tasks::live_homes()` plus the app-level homes of `LiveHomes::from_env`: `<config>/keitora`, `<data_local>/keitora`, `<home>/.keitora` (both the `dirs` and the `USERPROFILE`/`HOME` spelling), `<home>/.herdr`, `<home>/.claude`, `<home>/.codex`, `<home>/.gemini`, and `<data_local or state>/{com.keitora.dispatch, com.keitora.gpui-preview, keitora-gpui-poc}`. It does not include env-named homes (`KEITORA_HOME`, `CODEX_HOME`, ...): a Test home launcher sets those to the Test home, so an env value cannot tell a real home from a Test home. Inheritance of the task-store override vars is already handled by `keitora_tasks::live_guard::inherited()`.
- `refuse_real_homes(&Homes, &[PathBuf]) -> Result<(), RunError>`: for each of `keitora_home`, `config_home`, `data_dir`, `user.home`, `user.claude_config`, `user.codex_home`, `herdr.home` and an explicit agents folder, refuse it when it is, lies under, or holds a real home (both directions, with `keitora_tasks::path_key::{disk_key, is_within}`; a root like `C:/Users/x` holds `~/.keitora`, so it is refused). Result: `RunError::RealHome { path, home }`.
- `resolve` calls it last, only when `Guard::Armed`. The production binaries call `keitora_tasks::allow_live_paths()` first thing in `main` (app `main.rs`, already there), which disarms it. The harness and test-home bins call it only after the rails pass (03). The overlap rails (03) are the Test home's own check on top; R5 is the in-process backstop for tests.

### Every env read to move

Found with `git grep -nE 'env::var(_os)?\(|var_os\(|vars_os|env::vars\(' -- gpui crates/keitora-core` (non-test sites only), plus the reads that hide behind a name constant or a library (`env_logger`, `dirs`, `keitora_tasks` resolvers). Test modules and `tests/` files are listed after the table. "W2", "W9" and so on mean the stage that deletes or moves the site; W1 leaves a temporary allowance there (see the clippy section). "Commit" is the number in the commit list below.

| # | File and symbol | Reads | Destination | Commit |
|---|---|---|---|---|
| 1 | app `main.rs` `main`: `shell::identity::data_dir(\|k\| std::env::var_os(k))` | `KEITORA_GPUI_DATA_DIR`, `KEITORA_HOME`, `USERPROFILE`, `HOME`, `LOCALAPPDATA`, `XDG_STATE_HOME` | `settings.homes.data_dir`; `identity::data_dir` is replaced by `DataDir::from_settings(&Homes)` (`Local{dir, legacy}` when the data dir is the default, `Sandbox(dir)` when explicit) | 2 |
| 2 | `main.rs` `main`: `first_run::at_start(.., &\|k\| std::env::var_os(k))`; `shell/first_run.rs` `Sources::resolve` | the same, plus the Tauri-import locations | `main` passes `\|k\| env.get(k)` over its `ProcessEnv`, and only when `homes.is_real_home()` | 2 |
| 3 | `main.rs` `terminals()`, the `TerminalsChoice::IsolatedPatched` arm (`vars_os`, `default_fork_bin`) | whole env | `settings.spawn_env.pairs()`; the arm moves to the harness in W9 | 2 |
| 4 | `main.rs` `live_homes()` (`\|k\| ... var_os(k)`) and backend `sandbox.rs` `LiveHomes::from_env` / `user_homes` | `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `HERDR_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, plus `dirs::*` | W2 deletes both (D6; the rails move to test-home). `real_homes` (R5) is their replacement for tests. W1: temporary allowance | 5 |
| 5 | `main.rs` `main`, the `BackendChoice::Real` block (`let env = \|k\| std::env::var_os(k)` into `launch::sandbox_dir`, `choose`, `choose_live_smoke`) | `KEITORA_GPUI_SANDBOX`, `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `CLAUDE_CONFIG_DIR`, `KEITORA_GPUI_LIVE_*` | W2 deletes the sandbox and smoke paths. The live-projects path takes `&Homes` (row 12) | 3 |
| 6 | `main.rs` `main`: `std::env::var(updates::UPDATE_URL_ENV)` | `KEITORA_GPUI_UPDATE_URL` | `opts.update_url.or(settings.knobs.update_url)` | 2 |
| 7 | `main.rs` `main`: `std::env::var(a11y::KILL_SWITCH)` | `KEITORA_A11Y` | `settings.knobs.a11y.as_deref()` into `a11y::inaccessible` | 2 |
| 8 | `main.rs` `main`: `std::env::var(motion::REDUCED_MOTION_ENV)` | `KEITORA_REDUCED_MOTION` | `settings.knobs.reduced_motion.as_deref()` into `motion::reduced_motion` | 2 |
| 9 | `main.rs` `main`: `std::env::var(marquee::SWITCH_ENV)` | `KEITORA_GPUI_MARQUEE` | `settings.knobs.marquee.as_deref()` into `marquee::switched_off` | 2 |
| 10 | `focus/managed.rs` `home_for` (`vars_os`, `data_dir(\|k\| ...)`; `current_exe` stays) | whole env, data dir vars | `home_for(&settings, pin)`: `vars = settings.spawn_env.pairs()`, `data = settings.homes.data_dir`; its `<data>\herdr` folder choice stays until W4 | 2 |
| 11 | `focus/sandbox.rs`, the two fns that call `std::env::vars_os()` (one per sandbox boot) | whole env | W2 deletes the file. Temporary allowance | 5 |
| 12 | `real_projects.rs` `choose` (`let env = \|k\| std::env::var_os(k)`) | `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `CLAUDE_CONFIG_DIR` | `launch::choose_live_projects(.., &Homes, ..)` replaces its `env` closure | 3 |
| 13 | `relaunch.rs` `take_after_pid` (`var_os`, `remove_var`) | `KEITORA_GPUI_AFTER_PID` | `ProcessEnv::capture()` takes and removes it; `main` reads `settings.knobs.after_pid`. `parse_after_pid` stays; `take_after_pid` is deleted | 1, 2 |
| 14 | `settings/preview.rs` data-dir closure | data dir vars | `settings.homes.data_dir`; the file is deleted in W2 | 2 |
| 15 | `shell/mod.rs` `startup` (`identity::data_dir(\|k\| ...)`) | data dir vars | `startup(&opts, &settings, choice, after)` | 2 |
| 16 | `logging.rs` `init`: `env_logger::Builder::from_env(Env::default().filter_or(FILTER_ENV, DEFAULT_FILTER))` and `.write_style("KEITORA_GPUI_LOG_STYLE")` (hidden env reads) | `KEITORA_GPUI_LOG`, `KEITORA_GPUI_LOG_STYLE` | `Builder::new().parse_filters(knobs.log_filter or DEFAULT_FILTER).parse_write_style(knobs.log_style)`: no env read at all | 2 |
| 17 | `shell/identity.rs` `data_dir` and its `abs` closure, `DATA_DIR_ENV` | as row 1 | the logic moves into `run::resolve`; `DATA_DIR_ENV` moves to `run::env_names` | 1, 2 |
| 18 | backend `cli_notice.rs` (`var_os("PATH")`, `dirs::home_dir()`) | `PATH`, the profile | `settings.spawn_env.path()`, `homes.user.home` | 3 |
| 19 | backend `health.rs` (`var_os(CONFIG_DIR_ENV)`) | `ANTIGRAVITY_CLI_CONFIG_DIR` | `homes.user.antigravity_config` | 3 |
| 20 | backend `hooks.rs` `LivePaths::discover` (`KEITORA_HERDR_NO_INTEGRATION`, `ANTIGRAVITY_CLI_CONFIG_DIR`, `dirs::home_dir`) and `LivePaths::binaries` (`keitora_tasks::keitora_on_path`) | as named, plus `PATH` | `LivePaths::from_settings(&Homes, &Knobs, &SpawnEnv)`. On Windows `keitora_on_path` becomes `keitora_tasks::keitora_in_path(path)` (already a public pure fn) over `spawn_env.path()`; on Unix it stays `keitora_on_path()` (it needs the login-shell PATH), the same machine read as `AgentDiscovery::Machine` | 3 |
| 21 | backend `real.rs` `LiveDirs::of_user` (`dirs::data_local_dir`, `dirs::home_dir`, `keitora_on_path`, `keitora_tasks::status_db_path()`), the `keitora_tasks::user_config_path()` call in `Home` construction, and the `dirs::home_dir` near the opener | profile, `PATH`, `KEITORA_HOME`, `KEITORA_CONFIG_HOME` | `LiveDirs::from_settings(&Homes, &SpawnEnv)` (`ubt_log`, `user_home`, `keitora_on_path`, `status_db = homes.status_db()`, `claude_config_dir = Some(homes.user.claude_config)`); `registry = homes.registry()`. `of_user` is deleted | 3 |
| 22 | backend `real.rs` `taskkill` (`SystemRoot`), `app_env_of` / `system_env` / `live_app_env` (`SYSTEM_VARS`, `PATH`, `NPM_CONFIG_PREFIX`, `LIVE_CHILD_VARS`); `sessions/mod.rs` `pane_env` (`SystemRoot`) | those names | functions taking `&SpawnEnv`: `taskkill(env)`, `system_env(env)`, `live_app_env(env)`; `RealBackend` and `SessionPaths` carry the `SpawnEnv` they were built with | 3 |
| 23 | backend `launch.rs` `real_pane_vars` (`env(KEITORA_HOME_ENV)`, `env(CONFIG_HOME_ENV)`), `live_projects_launch` (`env(CLAUDE_CONFIG_DIR_ENV)`), and the two `user_config_path()` calls | as named | the pane vars come from `homes.keitora_home` and `homes.config_home` (always set, so a pane's `keitora` finds the same home); `claude_config_dir` from `homes.user`; `registry = homes.registry()`. The `env` closure parameter leaves the live-projects functions | 3 |
| 24 | backend `launch.rs` sign-off and sandbox reads (`LIVE_ENV` and the four `LIVE_*_ENV` through `env(..)`, `SANDBOX_ENV`) and model `signoff.rs` x5 (`LiveSignoff::from_process`, `RegistryWriteSignoff`, `LiveTasksSignoff`, `LiveAgentsSignoff`, `LiveDriveSignoff`) | `KEITORA_GPUI_LIVE_*`, `KEITORA_GPUI_SANDBOX` | W2 deletes them (D2). Temporary allowance on `signoff.rs` | 5 |
| 25 | backend `managed_cli.rs` `managed_dir` callers (`\|k\| std::env::var_os(k)`; reads `KEITORA_GPUI_DATA_DIR`, `LOCALAPPDATA`) | as named | `managed_dir(brand, windows, base)` where `base = homes.is_real_home().then(\|\| homes.os_local_data.clone()).flatten()` | 3 |
| 26 | backend `settings.rs` `Tools::codex_home` (`var_os("CODEX_HOME")`); `own_var_names` (`vars_os` names for the server-var strip); `Tools::discover` (`discover_cli_cached` reads `PATH`, `APPDATA`, `LOCALAPPDATA` and the profile inside `keitora-tasks`) | as named | `codex_home = homes.user.codex_home`; `own_var_names` = `spawn_env.names()`; `discover`: `AgentDiscovery::Only(dir)` is the existing `in_bin(dir, ..)` arm (no machine lookup, no fallback), `AgentDiscovery::Machine` keeps `discover_cli_cached` as the one allowed machine read. `RealCliLauncher::exe_for` falls back through that same value, so under `Only` a failed vet is a refusal, never the user's real CLI (R7) | 3 |
| 27 | backend `opener.rs` `open_shell` (`vars_os` names for `server_vars`) | names | `spawn_env.names()`; the opener is built with the `SpawnEnv` | 3 |
| 28 | core `agent_updates/version.rs` `base_spawn_path` (non-unix `var_os("PATH")`) | `PATH` | new `base_spawn_path_from(path: Option<OsString>)`, called by `focus/managed.rs` and backend `settings.rs` with `spawn_env.path()`. The old `base_spawn_path()` stays for `src-tauri` with an item-level allowance and is deleted with it (W10) | 4 |
| 29 | core `deps/mod.rs` `binary_version` (`vars_os` names into `version_spec`) | names | new `binary_version_with(proc_, exe, inherited_names)`; backend `managed_cli.rs` calls it with `spawn_env.names()`. The old `binary_version` stays for the core deps service (`service.rs`, `tier1.rs`, `tier2.rs`, `manual.rs`) and `src-tauri` with an item-level allowance, and goes when Tauri's `RealProc` does (W10) | 4 |
| 30 | stream `pipe.rs` `PipePort::from_env` (`HERDR_SOCKET_PATH`, `HERDR_CLIENT_SOCKET_PATH`) | as named | no non-test caller exists: delete `from_env` and its test `from_env_rules_prefer_the_api_socket` (the pure `client_socket_from` and its other tests stay) | 4 |
| 31 | terminal `herdr.rs` `HerdrEnv::from_process` and `HerdrTarget::live_with` (`vars_os`), `live_gate.rs` `RealLiveReads::new` (`vars_os`), `isolated/guards.rs` and `isolated/session.rs` (`HerdrEnv::from_process`), `perf/scrub.rs` `identity` (`USERNAME`, `COMPUTERNAME`) | whole env | These serve the perf fork, the read-only live client of the perf and smoke runs, and the live gate: they move to the harness (W9) or are replaced by the live gate rework (02, W5). W1 leaves them with a temporary allowance rather than thread a value through code that is about to move | 5 |
| 32 | terminal `managed.rs` / `sandbox_server.rs`: `PANE_ENV_CARRIER = ("KEITORA_PANE_ENV", "process")` and `is_scrubbed` | not a read: a write | R8: the server owner sets the carrier from `homes.pane_env` after the scrub. Specified in 04; W1 only provides `PaneEnv` | none |

Reads that stay, by design: `keitora-tasks` (20 reads in `src/`, e.g. `home.rs` `env_override`, `config.rs` `user_config_dir`, `KEITORA_PROJECT`, the `PATH` discovery) and `keitora-cli`: the `keitora` CLI is its own process (D6). The app reaches none of these directly: the existing `disallowed-methods` list in `gpui/backend/clippy.toml` already bans the resolvers (`keitora_home`, `user_config_path`, `status_db_path`, ...) and is kept (W2 shrinks it, R13). `build.rs` files and `env!("CARGO_*")` macros are compile-time and not covered. Vendored GPUI reads `KEITORA_GPUI_VSYNC` and `KEITORA_GPUI_DEVICES` itself and is out of scope (R18); the app never passes them. Test-only reads (`KEITORA_BLESS_DIFF_FIXTURE` in core `diff`, `KEITORA_TEST_HERDR_BIN` in `live_dispatch_gated.rs`, `flows/tests.rs`, `backend/tests/common/mod.rs`, `terminal/tests/{separation,stream_contract}.rs`) keep reading env and carry an item-level `#[allow(clippy::disallowed_methods)] // a test reads its own environment`. `std::env::temp_dir`, `current_exe`, `current_dir` and `args` are not settings reads and stay unbanned (`temp_dir` honours `TMP`/`TEMP`, which a Test home sets; that is intended).

### Clippy: forbid env reads below `main`

- Root `clippy.toml` (new) with `disallowed-methods` for `std::env::var`, `var_os`, `vars`, `vars_os`, `set_var`, `remove_var`, `std::env::home_dir`, and `dirs::home_dir`, `config_dir`, `data_dir`, `data_local_dir`, `state_dir`, `cache_dir`. Clippy takes `clippy.toml` from the nearest ancestor of a crate's manifest, so every member without its own file is covered.
- A crate with its own `clippy.toml` shadows the root file entirely, so `gpui/backend/clippy.toml` (the live crate) gets the same entries appended under a `# env reads` comment. A core test, `every_clippy_toml_bans_env_reads` (in `run/mod.rs`, reading both files through `CARGO_MANIFEST_DIR`), asserts each of the two files lists every entry, so the copies cannot drift.
- Covered (nothing in them reads env): `keitora-core` (except `run`), `keitora-gpui` (the app), `keitora-ui-backend` (live), `keitora-terminal`, `keitora-stream`, `keitora-ui-model`, `keitora-ui-backend-api`, `keitora-ui-backend-mock`, `keitora-gpui-updater`.
- Exempt (each is its own process): `keitora-tasks`, `keitora-cli`, `keitora-sandbox-fake`, `keitora-gpui-bundle`, `keitora-gpui-perf`, `src-tauri`, and later `keitora-harness`, `keitora-test-home`, `keitora-fake-agents`. Each has `#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment` at its `lib.rs`/`main.rs` root, and in its `build.rs` if it has one (the app and bundle crates do).
- Allowed code in covered crates: `keitora_core::run::env` (file-level allow), `OsDirs::current` (item-level), the temporary allowances below, and test code.
- Temporary allowances, each a one-line `#[allow(clippy::disallowed_methods)] // removed when <stage> deletes this`: model `signoff.rs` (5 fns, W2); app `focus/sandbox.rs` (2 fns, W2); app `live_homes()` and backend `LiveHomes::from_env` (W2); core `base_spawn_path` and `binary_version` (W10); terminal `HerdrEnv::from_process`, `HerdrTarget::live_with`, `RealLiveReads::new`, `isolated/guards.rs`, `isolated/session.rs`, `perf/scrub.rs` `identity` (W9, or W5 for the live gate). The stage that removes a site removes its allowance in the same commit; `git grep "removed when"` lists what is left.
- The check is `cargo clippy --workspace --all-targets -D warnings`; no new CI step.

### Threading from `main`

```text
main():
  env = ProcessEnv::capture()                 // before any thread; removes KEITORA_GPUI_AFTER_PID
  keitora_tasks::allow_live_paths()           // as today, first
  args = cli::parse_args(..)                  // RunArgs + Options
  settings = Arc::new(run::resolve(&args.run, &env)?)   // NeedsHome: stderr + exit 2; else the start-failure window
```
- **Home.** The real-projects path (`real_projects::choose` into `launch::choose_live_projects`) takes `&Homes`: registry, data dir, `LiveDirs::from_settings`, pane vars. `Home::live_projects(..)` keeps its signature (W2 collapses the constructors into `Home::new(&RunSettings)`).
- **Server.** `focus::managed::home_for(&settings, pin)` builds the `ManagedHome` from `homes.herdr.bin` or `pin`, `spawn_env.pairs()` and the data dir. The live shell lane builds its server from `homes.herdr.home` and `homes.layout` in place of `LiveShellLayout::new(data)` (sites: `first_run.rs`, `launch.rs`, `real.rs` x2). `homes.pane_env`, `api_socket` and `client_socket` are carried but consumed in 04.
- **Logging.** `logging::init(file, mode, view, &settings.knobs)`; the log file location still comes from `shell::startup`.
- **Updater.** `updates::release_updater(dir, url, ..)` is called with `url = opts.update_url.or(knobs.update_url)`.
- **Identity.** `identity::data_dir` becomes `DataDir::from_settings`; `shell::startup` and the single-instance code read `settings.homes.data_dir`. `BRAND`, `APP_ID` and the other constants stay compile-time.
- **Knobs.** `a11y`, `motion` and `marquee` take the raw string from `knobs`; their parse functions are unchanged.
- **CLI flags.** `cli.rs` gains `--home`, `--keitora-home`, `--config-home`, `--data-dir`, `--user-home`, `--herdr-home`, `--herdr-bin`, `--agents`, `--pane-env` on `RunArgs` (shipping flags; the harness reuses the struct in W9). `--herdr-patched-bin` stays as an alias of `--herdr-bin` until W9 moves the perf fork's use of it.
- **No-home runs.** Screenshot, perf and mock runs pass `RunSettings::demo()`: they persist nothing and take no single-instance lock. Today a plain mock run writes state into the preview's data folder; it no longer does (say so in the commit message).

### Tests (behaviour-named, in `#[cfg(test)]`)

In `keitora-core` `run/`: `an_uninstalled_build_without_a_home_is_refused_and_names_what_is_missing`, `an_uninstalled_build_given_a_home_root_derives_every_path_under_it`, `an_uninstalled_build_with_every_override_set_is_accepted`, `an_installed_build_defaults_to_the_os_profile_paths`, `a_home_root_beats_the_environment_for_every_path`, `a_specific_flag_beats_a_home_root`, `with_an_explicit_user_home_the_agent_dirs_ignore_their_env_vars`, `without_an_explicit_user_home_the_agent_dirs_come_from_their_env_vars`, `a_blank_or_relative_override_counts_as_unset`, `a_relative_data_dir_is_an_error`, `the_pane_env_is_stock_by_default_and_process_under_a_home_root`, `an_unknown_pane_env_is_an_error`, `windows_names_match_case_insensitively_in_the_snapshot`, `a_default_data_dir_carries_the_legacy_folder_and_an_explicit_one_does_not`, `the_layout_keeps_the_frozen_live_herdr_paths`, `only_a_fully_default_home_is_the_real_home`, `demo_settings_have_no_homes`, `real_homes_cover_the_profile_config_and_app_data_folders`, `an_armed_guard_refuses_a_data_dir_inside_a_real_home`, `an_armed_guard_refuses_a_home_root_that_holds_a_real_home`, `an_armed_guard_accepts_a_home_root_in_the_temp_dir`, `a_disarmed_guard_accepts_real_homes`, `every_clippy_toml_bans_env_reads`. `capturing_the_environment_drops_the_after_pid_variable` runs in a child process (the existing `live_guard` probe pattern).

In the app: `identity.rs` `an_explicit_data_dir_is_a_sandbox_dir_with_no_legacy_folder` and `a_default_data_dir_is_local_with_its_legacy_folder` (replacing the env-closure tests); `logging.rs` `the_log_filter_comes_from_the_settings_not_the_environment`; `relaunch.rs` keeps its `parse_after_pid` tests.

In the backend: `launch.rs` `live_pane_vars_carry_the_settings_homes`; `hooks.rs` `agent_integration_is_off_when_the_knob_is_set`; `real.rs` `the_live_dirs_come_from_the_settings_not_the_machine`; `settings.rs` `an_agents_folder_setting_never_falls_back_to_machine_discovery`.

### Commit boundaries

1. `feat(core): add RunSettings, resolved from flags, environment and OS folders`: the `run/` module, `ProcessEnv`, `OsDirs`, `resolve`/`resolve_with`, R4/R5, `keitora_tasks::guard_armed`, the core `dirs` dependency and `live-path-guard` feature, `run::env_names`, and the `run/` tests except the clippy sync test. No caller yet.
2. `refactor(gpui): resolve RunSettings in main and read the data folder, logging and knobs from it`: rows 1, 2, 3, 6-10, 13-17; the cli flags; `DataDir::from_settings`.
3. `refactor(gpui-backend): take the user, agent and spawn-environment paths from RunSettings`: rows 5, 12, 18-23, 25-27; the backend tests above.
4. `refactor(core): drop process-environment reads that settings now supply`: rows 28-30 (the `src-tauri` call sites keep the old fns).
5. `build: forbid environment reads below main`: root `clippy.toml`, the live crate's copy, the exempt-crate allows, the temporary allowances, `every_clippy_toml_bans_env_reads`.

Each commit builds and runs the touched crates' tests; 2 and 3 also run the app and backend suites.

## Interfaces with other docs

- Provides `keitora_core::run::RunSettings` to every other doc. [03-test-home.md](03-test-home.md) produces `RunSettings` for tests and enforces R5's refusal of real homes. [04-server-and-sessions.md](04-server-and-sessions.md) reads the herdr server settings and the pane env source (R8). [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md) collapses `Home`'s six constructors into `Home::new(&RunSettings)` once W1 has landed.
- [09-layout-tauri-preview.md](09-layout-tauri-preview.md) owns the env var renames (R18 is quoted there too) and the W10a path moves, which come before W1.
- [08-harness.md](08-harness.md): harness runs must be given their home (R4).
- [03-test-home.md](03-test-home.md): the launcher passes `--home <root>` (and `--pane-env process` is implied by it) rather than a list of env vars. `--home` derives `<root>/{home,config,data,user,bin,herdr,tmp}`; note `herdr` is the server home there, while the default (no `--home`) keeps R3's `<data>\live-herdr\herdr`. 03 must not assume R3's layout under a root. R5's refusal covers `real_homes()` defined here; 03's rails are the Test home's own overlap check and may reuse `keitora_core::run::real_homes`.
- [04-server-and-sessions.md](04-server-and-sessions.md): reads `homes.herdr` (`bin`, `stock_bin`, `home`, `api_socket`, `client_socket`) and `homes.pane_env`. W1 does not change which folder the managed server uses (`<data>\herdr`) nor the live lane's (`<data>\live-herdr\herdr`); W4 unifies them onto `homes.herdr.home`.
- [02-sandbox-and-guard-removal.md](02-sandbox-and-guard-removal.md): deletes the temporary allowances listed under "Clippy" for the sign-off, sandbox and `LiveHomes` sites, and, when it fixes the deps/settings writes, fills `DepsContext::env` from `spawn_env.string_pairs()`.
- [08-harness.md](08-harness.md): the harness reuses `RunArgs`; its demo, screenshot and perf runs use `RunSettings::demo()`.
- [09-layout-tauri-preview.md](09-layout-tauri-preview.md): W10b renames the constants in `run::env_names` (and the flag aliases) only; W10 deletes the `src-tauri`-shared `base_spawn_path` / `binary_version` allowances.
- Needs from other docs: the W10a path moves (done first) and the CI baseline (R17).

## Validation

- `#[cfg(test)]` coverage for `RunSettings` resolution and defaults (R4, R5, R7, R8).
- A test-build check that `RunSettings::resolve` refuses the user's real homes (R5), under `cfg(any(test, feature = "live-path-guard"))`.
- Clippy `disallowed-methods` on `std::env::var`/`var_os` outside `main`/`run` in the app, live and terminal crates enforces "nothing reads env below main" (R18).
- Every commit builds and runs the touched crates' tests.
- Before staging, these must all pass:
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -D warnings`
- the main-identity CI configuration
- the slim `yarn test`
- The app is smoke-launched on a Test home, both directly and through the harness screenshot path. Nothing is launched against the user's live home without asking.
- The real-path suites are Windows-only: `live_flow_tests`, `live_agents` and `live_canary` effectively run only on Windows. macOS and Linux CI cover compile and unit tests.
- Plan docs may name task numbers, but no task IDs may appear in code, test names, comments or commit messages (AGENTS.md).

Machine-safety rules (the user runs a live herdr and Keitora alongside). Every build or test lane must:
  - strip `HERDR_*` and scratch `XDG_*`
  - set TMP/TEMP to `D:/scratch/<lane>-tmp`
  - run the fork suite with `NoDefaultCurrentDirectoryInExePath=1`
  - build only after a quiet minute (no UBT/cl.exe/link.exe)
  - never batch-kill keitora or herdr
  - never copy system binaries
  - never touch `%APPDATA%\keitora\keitora.toml`
  - never launch against the live home without asking

## Ordering

Implementation order as given in the proposal (R19):

2. **W10a**: path moves only, package names kept, build green.
3. **W1**: `RunSettings` plumbing (R4–R8 rules included), with `main` threading it down.
5. **W2 + W3, suite by suite**: remove one mode family at a time, moving its tests to Test homes in the same commit. The layout stays frozen (R3).

Sequencing turns these into stage files and may re-cut boundaries. The constraints that must hold:
- W1 before W2.
- W5 before W4.
- W7 → W8 → W6.
- R16 before src-tauri is deleted.

## Singletonize notes

Calls made while hardening this doc (call / source checked / choice):

| Call | Source checked | Choice |
|---|---|---|
| Where `main` reads the environment | `gpui/app/src/main.rs` (9 direct sites), `identity.rs`, `first_run.rs` | One `ProcessEnv::capture()` snapshot (also removes `KEITORA_GPUI_AFTER_PID` before threads start); `resolve(args, &env)` is pure over it. `resolve_with(.., os, real_homes, guard)` is the test entry. |
| What "explicit" means for R4 | `real_projects.rs` `installed()`, `identity.rs` `data_dir` | A path is explicit if it came from a flag, `--home`, or a usable env override. An uninstalled build with any of `keitora_home`, `config_home`, `data_dir`, `user.home`, `herdr.home` defaulted gets `RunError::NeedsHome`. `user.home` has its own override, `KEITORA_USER_HOME` (new), because `USERPROFILE`/`HOME` are always set and cannot signal intent. |
| Precedence | `launch.rs` env closures, R7 | specific flag, then `--home` derived, then env, then OS. `--home` beats env so a shell pointing at the real home cannot leak in; once `user.home` is explicit the agent-dir env vars are ignored. |
| Demo runs and the data folder | `shell::plan`, `StateChoice::Mock` | `RunSettings::demo()` has no homes and persists nothing. Behaviour change: a plain mock run used to write into the preview data folder. |
| First-run import and managed CLI copy on a given home | `first_run.rs` `Sources::resolve`, `managed_cli.rs` `managed_dir` | They run only when `homes.is_real_home()`, so an isolated run never reads the real Tauri data or `%LOCALAPPDATA%\Keitorain`. |
| `KEITORA_HERDR_BIN` vs the server binary | `terminal/src/herdr.rs` `HERDR_BIN_ENV`, `focus/managed.rs` header | Two fields: `stock_bin` (the user's own herdr) and `bin` (the keitora-herdr build, `--herdr-bin`). They were different things sharing a name. |
| Pane env default | R8, `sandbox_server.rs` `PANE_ENV_CARRIER` | Default `Stock`; `--home` implies `Process`; `KEITORA_PANE_ENV`/`--pane-env` override. |
| What R5 treats as a real home | `keitora_tasks::live_homes`, `LiveHomes::from_env` | OS-derived homes only (plus `~/.gemini` and the three app data folder names); env-named homes are excluded because a Test home launcher sets them. R5 uses a new `keitora_tasks::guard_armed()` so it disarms with `allow_live_paths()` like the task-store guard. |
| Clippy scope | `gpui/backend/clippy.toml`, clippy config lookup | Root `clippy.toml` + a copy in the live crate (a crate file shadows the root) kept in sync by a test; exempt crates carry a crate-level allow. Core is covered too (the Context table says app crates; the two core reads are parameterised). Core reads still shared with `src-tauri` (`base_spawn_path`, `binary_version`) keep a temporary allowance until W10. |
| Not-yet-removable sites | rows 4, 11, 24, 31 | Left in place with `removed when <stage>` allowances rather than threading settings through code a later stage deletes. |
| Env var renames | `signoff.rs`, `identity.rs` | None in W1; constants gathered in `run::env_names` so W10b is one file. `KEITORA_GPUI_MARQUEE` is read only by the app (not vendored), so it is renamed in W10b with the rest; `KEITORA_GPUI_VSYNC`/`_DEVICES` are vendored-patch-only and keep their names (R18). `KEITORA_GPUI_A11Y` is not read by Keitora at all (only `KEITORA_A11Y`). |
| Refs fixed | | `keitora-tasks` env reads: 20 (not about 25). `signoff.rs` reads are at lines 30, 62, 95, 127, 160 (not 29). Const-only lines in the old list (`identity.rs:39`, `updates.rs:44`, `logging.rs:34`, `motion.rs:43`, `marquee.rs:11`) are name constants; the real reads are `main.rs` and the `env_logger` builder. Added reads the old list missed: `settings.rs:521`, `opener.rs:44`, `sessions/mod.rs`, `core agent_updates/version.rs`, `core deps/mod.rs`, `terminal live_gate.rs` and `isolated/*`. |

Open risks:
- R7's silent fallback is closed only for `AgentDiscovery::Only`. `Machine` still reads the real profile inside `keitora-tasks` (`discover_cli_cached`, `keitora_on_path` on Unix). That is the intended installed behaviour, but a harness run with `--agents machine` on a given home would reach the real CLI; the flag is documented as the explicit opt-in.
- The R5 refusal depends on `allow_live_paths()` not being called by a test binary; the harness and test-home bins must call it only after the rails (03).
- `cargo clippy` honours the nearest `clippy.toml`; if the toolchain's lookup stops at the crate directory rather than walking up, every covered crate needs its own copy. Check once with a deliberate violation in `keitora-core` when landing commit 5, and if the root file is ignored, copy it into each covered crate (the sync test already generalises to a list of files).

> **Reconciled:** where this doc conflicts with [00-overview.md § Cross-doc reconciliation](00-overview.md#cross-doc-reconciliation-singletonize-authoritative), the overview rulings (X1–X16) win.
