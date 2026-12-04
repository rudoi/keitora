# 0175 — The GPUI app ships the keitora CLI and writes session hooks like the Tauri app

Task #175 is a blocker from the cutover audit (`plans/0109-gpui-cutover-audit/audit.md`), and a must-have
for using the Preview day to day. The human signed off writing hooks on the real setup.
- Branch: `llm/andrew/keitora/0175-gpui-cli-hooks`, from `gpui-poc` `40a4ab91`.

## The gap

- **The Tauri app:**
  - ships `keitora-cli` next to its exe (`src-tauri/tauri.bundle.conf.json:4`);
  - offers a CLI install on first run (`src/lib/useKeitoraCliInstall.ts`);
  - writes the session hooks that make agents report state.
- **The hooks:**
  - **Claude:** `<wt>/.claude/settings.local.json`, marker `keitora:session-hook`. This is
    `src-tauri/src/hooks.rs`.
  - **Codex:** `<wt>/.codex/hooks.json`, marker `keitora:codex-session-hook`. This is `codex_hooks.rs`.
  - **Antigravity:**
    - the hook file is the global `~/.gemini/config/hooks.json`, under the `"keitora"` key
      (`antigravity_hooks.rs`);
    - workspace trust is `~/.gemini/antigravity-cli/settings.json` (`antigravity_trust.rs`).
  - **Fallback:** a per-launch Claude settings file under `~/.keitora/hooks/`, used only when the
    project file can't be written.
- **When it writes them:**
  - at startup (the cwd's project and the active project);
  - on project activation, and on `set_worktrees`, both over every resolved worktree
    (`install_active_session_hooks`, plus `sync_registry` for Antigravity);
  - on `worktree_create`;
  - at **each launch** (`launch_prep` → `prepare_worktree`).
- **The GPUI app does none of this,** and its bundle has no CLI. On a machine without the Tauri app
  running, the Preview gets no session rows and no attention.

The code is all Tauri-free plain Rust, using `keitora_tasks`, `serde_json`, `log` and `dirs`. The one
real obstacle is safety: real-home writes are gated by `cfg!(test)` (`global_writes::allowed`,
`app_bundled_cli`, `launch_prep`, `warm_keitora_on_path`). That is only true inside a crate's own unit
tests, so once the code lives in `keitora-core`, the GPUI and Tauri test binaries would lose it.

## Design

### D1. Extract, don't rewrite (R2, P4)

Move these into `keitora-core` as `keitora_core::hooks::{claude, codex, antigravity, antigravity_trust,
global_writes, cli_install}`:
- `src-tauri/src/{hooks, codex_hooks, antigravity_hooks, antigravity_trust, global_writes,
  cli_install}.rs`;
- the two helpers `integration_enabled` and `NO_INTEGRATION_ENV`, from the herdr supervisor.

How the move works:
- Each `src-tauri` module becomes a `pub use` of its core twin, so every call site and test in
  `src-tauri` keeps compiling unchanged.
- The tests move with the code.
- `codex_env` is already in core.
- `keitora-core` gains `dirs`.
- This step changes no behaviour: the format, markers, merge rules and resolution order stay
  byte-identical, and the moved tests prove it.

### D2. A runtime guard instead of `cfg!(test)`

`keitora-tasks` exposes `live_paths_armed()`, the existing `live_guard::armed()`, which is:
- `cfg!(any(test, feature = "live-path-guard"))`;
- and no `allow_live_paths()` has been called.

Every `cfg!(test)` safety gate in the moved code becomes `cfg!(test) || live_paths_armed()`.
- **Why this works:** every crate that reaches this code enables `live-path-guard` in its
  dev-dependencies: `src-tauri`, `gpui/app`, `gpui/backend-real` and `keitora-core`. So any test build
  refuses real-home writes.
- **Binaries are unaffected:** they call `allow_live_paths()` first, so they behave exactly as today.
- **A new canary test** in `gpui/backend-real` proves `global_writes::allowed()` is false in that test
  binary, and that the real-home wrappers (`install_antigravity_hooks`, `sync_registry`,
  `sync_worktree`, `install_trust_for`) write nothing. It checks the real `~/.gemini` files' metadata
  before and after, read-only.

### D3. Coexisting with the installed Tauri app

Both apps write the same files with the same core code, so the format is identical by construction.
- **Duplicate entries:** impossible. Each event's merge removes every Keitora entry (`is_ours`)
  before pushing exactly one.
- **The one way they could fight:** neither app finds `keitora` on PATH and neither has a `[cli].path`
  override. Each then resolves its **own** bundled `keitora-cli`, and each pass would rewrite the
  other's command path.
- **Fix:** the merge takes a `ForeignBin` policy.
  - The Tauri app passes `Replace`, which is today's behaviour.
  - The GPUI app passes `KeepIfLive`. When the file already holds a Keitora set on every event, whose
    command names a binary that exists, the GPUI app leaves that file alone. It writes only when the set
    is missing, partial, or names a binary that no longer exists (for example, the Tauri app was
    uninstalled).
  - The binary is read from the pinned command shape: `[ -x "<bin>" ]` in the POSIX command, and the
    quoted path in Codex's PowerShell form. Tests pin both.
  - A command that can't be parsed counts as not live, so the GPUI app rewrites it, which is today's
    behaviour.
- **The global Antigravity `"keitora"` key** gets the same check.
- **No ownership marker is added.** The Tauri app owns the files whenever its entries are live; the
  GPUI app fills the gaps.
- **Partial writes:** `merge_json_file` switches from `std::fs::write` to `keitora_tasks::write_atomic`,
  so two apps writing at once never leave a half-written file for an agent to read. The Tauri app gains
  this too, harmlessly.

### D4. When the GPUI app writes, and where

A `HookWriter` in `gpui/backend-real` runs on the worker, with a policy chosen from the home:

| Home | Per-worktree files | Global `~/.gemini` and the `~/.keitora/hooks` fallback |
|---|---|---|
| Mock / `--live-home` read-only / the live smoke lane | nothing | nothing |
| Sandbox | yes (the sandbox's own repos) | redirected to the sandbox's user home and `KEITORA_HOME` (path-injected forms) |
| Real-projects mode (#167) | yes | yes, through `global_writes::allowed()` |

Triggers, one call site each:
- startup;
- `set_active_project`;
- `set_worktrees`;
- just before `agent_for` in `Sessions::launch_target`.

The last trigger covers sandbox launches today, and any live launch later. #167's live panes are
shells where the user types `claude`, so startup and activation are what cover them.

Coordination with #167 (agreed with its lane):
- The policy reads a `Home` predicate, `Home::real_projects()`, which #167 adds.
- Until #167 lands, the live home maps to "nothing". Whichever task lands second wires the one arm.
- #167 sets `KEITORA_PANE=1` and `KEITORA_BIN` in its pane env, so this task doesn't touch the pane env.
- Files #167 owns are not edited here: the `Home::live_projects` and `LiveDirs` area of `real.rs`,
  `SessionMode::LiveShell` and `pane_env` in `sessions/mod.rs`, `sessions/overlay.rs`, `launch.rs`,
  `sandbox_server.rs` (live shell), `live_gate.rs`, and the app's `cli.rs`, `main.rs`, `state_file.rs`
  and settings.

### D5. The bundled CLI

- **The bundle:** `gpui/bundle` stages `keitora-cli[.exe]` next to the app exe, as the Tauri app's
  `externalBin` does, so that `keitora_tasks::bundled_cli(exe)` finds it.
- **The release:** the release workflow builds it with the app, `bundle-summary.json` names it, and
  Windows signs it with the app.
- **The CLI's own guard:** `app_bundled_cli()` stays `None` in debug and test builds, as today.

### D6. The first-run CLI prompt

The prompt is a one-time Confirm dialog, shown only in real-projects mode and never in a sandbox.
- **The decision:** it uses the same `cli_install::decide`, with the bundled CLI as the located
  binary.
- **Unix:** a symlink in `~/.local/bin`, as the Tauri app makes.
- **Windows:** the Tauri app has no install there; it only refreshes the managed copy
  (`%LOCALAPPDATA%\keitora\bin`) when that copy is what's on PATH.
  - The GPUI app does **not** refresh that shared copy. It belongs to the Tauri install, and refreshing
    it would make the two apps fight over the exe's version.
  - It offers to copy its CLI there only when no `keitora.exe` exists there yet. It then says whether
    that folder is on PATH.
- **Answering:** the answer is saved in the GPUI app's own `state.json`, so the prompt doesn't come
  back.

## Not chosen

- **GPUI-only hook writers:** a second format would drift, and the two apps would fight over the
  files.
- **An ownership field in the JSON:** it changes the format other tools read, and the Tauri app would
  need a matching release first.
- **The GPUI app refreshing the managed CLI copy:** that is a version fight with the Tauri app over a
  shared exe.

## Tests (all on temp dirs; the real home is never written)

- **The moved tests,** unchanged, now in `keitora-core`.
- **The guard:**
  - `live_paths_armed()` is true in a guarded test build and false after `allow_live_paths()`;
  - the canary in `gpui/backend-real`, as in D2.
- **The foreign-bin policy:**
  - a live foreign set is kept (no write);
  - a dangling one is replaced;
  - a partial one is replaced;
  - an unparseable command is replaced;
  - `Replace` keeps today's behaviour;
  - each case for Claude, Codex and Antigravity;
  - two writers with different bins converge after one pass each.
- **The `HookWriter` policy matrix** over the homes in D4, with injected paths. Sandbox writes land
  only under the sandbox root.
- **Triggers:** in a sandbox, a launch writes the worktree's files before the agent runs, and activation
  and `set_worktrees` cover every worktree.
- **The bundle plan** stages `keitora-cli` and names it in the summary.
- **The CLI prompt's decision:**
  - mock and sandbox: never;
  - real-projects mode: asks only when it's not on PATH and the managed copy is absent;
  - Windows: never refreshes an existing copy.

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the code. The review
showed the first design failed two hard requirements:
- A **release** sandbox run (unarmed) could still write the real `~/.gemini`, through
  `prepare_worktree` → `sync_worktree`. It could also add sandbox paths to the real Antigravity trust
  list.
- The moved entry points read process-wide state: `UserConfig::load`, `Config::find_active`,
  `keitora_home()`, `dirs::home_dir()` and the env. In the live home they would install hooks for the
  **Tauri app's** active project.

The revisions below replace D1–D6 wherever they disagree.

- **V1. A thin extraction, with injected-only core APIs** (replaces D1).
  - **What moves to `keitora_core::hooks`:** only pure code:
    - the command builders and markers, `is_ours` and `every_event_has`;
    - the Claude and Codex merges, and `merge_json_file`;
    - the Antigravity hooks merge (`apply_hooks_at`) and the trust merge;
    - `resolve_keitora_bin` and `resolve_global_keitora_bin`, over `KeitoraBinSources::from_parts`;
    - `prepare_worktree_with(wt, cli, &HookEnv)`;
    - the pure `cli_install` helpers;
    - each with its tests.
  - **`HookEnv`** carries the bin sources and an optional `AgyTargets { hooks_file, trust_file }`.
    `None` means no Antigravity write at all.
  - **No function in `keitora_core::hooks`** calls `UserConfig::load`, `Config::find*`,
    `keitora_home()`, `dirs::*` or `current_exe`, or reads the env. A source-scan test enforces this.
  - **What stays in `src-tauri`, unchanged and calling into core:**
    - the real-home wrappers: `install_antigravity_hooks`, `sync_registry`, `sync_worktree`,
      `install_trust_for*`, `install_session_hooks`, `install_active_session_hooks`,
      `prepare_new_worktree`;
    - `launch_prep*`, `KeitoraBinSources::gather` and `app_bundled_cli`;
    - `LaunchRecords` and the hook facts for health;
    - `global_writes`.

    Their `cfg!(test)` gates keep working there.
  - **Visibility:** the `pub(crate)` items other `src-tauri` modules use stay in `src-tauri`, or become
    `pub` in core where they move: `posix_fallback_command`, `merge_json_file`, `every_event_has`.
- **V2. The guard** (replaces D2).
  - No `live_paths_armed()` export is needed: the gated code stays in `src-tauri`.
  - `gpui/backend-real/clippy.toml` also bans the `src-tauri`-only names, in case anything reaches
    them.
  - The GPUI writer can only reach real files through an explicit `HookPolicy::RealProjects`, built
    from #167's sign-off token (`LiveSignoff`-style). The default is `Nothing`, so a mistake in a policy
    table can't open writes.
  - The tests:
    - follow the `live_canary.rs` pattern, with an empty canary dir that must stay empty;
    - never read the real `~/.gemini`;
    - include a test that the sandbox policy builds `agy: None`.
  - **Residual risk, stated:** an e2e run of a test-built binary never exercises hook writes; unit
    tests with injected paths prove them.
- **V3. Per-event gap-fill** (replaces D3's `KeepIfLive`).
  - **The GPUI merge (`FillGaps`):**
    - For each event, it leaves alone a Keitora entry whose binary exists, or which uses the var form
      (`$KEITORA_BIN` / `%KEITORA_BIN%`).
    - It adds an entry only where an event has none, and replaces only entries whose binary is gone.
    - The binary it writes is the live one already in the file, if any ("adopt"); otherwise its own.
  - **The Tauri app keeps `Replace`.** GPUI never rewrites a live entry, so the files converge after
    one pass of each app, whichever is newer.
  - **Reading the binary:** done with the existing `agy_command_path`-style first-quoted-path parse,
    across all four command shapes (POSIX, Codex PowerShell, Antigravity POSIX and cmd). The
    Antigravity cmd shape has no existence test, so liveness is a stat.
  - **The trust list** is add-only and needs no check.
  - **The GPUI app never writes `~/.keitora/hooks/claude-launch-settings.json`.** That file is shared,
    and the GPUI app has no `--settings` consumer.
  - **Codex limitation, stated:** a `codex` typed by hand in #167's shells reports nothing until the user
    trusts `.codex/hooks.json`. Gap-fill never churns that file, so trust survives.
  - **`write_atomic` is dropped:** it doesn't stop lost updates (Claude Code also writes
    `settings.local.json`), and it would change Tauri behaviour.
- **V4. Policy, triggers and thread** (replaces D4).

  | Home | What the writer does |
  |---|---|
  | Mock, `--live-home` read-only, the smoke lane | nothing |
  | Sandbox | per-worktree files only; no global or fallback writes; bin sources from the sandbox registry only (no host PATH, no app CLI); if no binary resolves, nothing |
  | Real projects (#167 token) | per-worktree files plus the Antigravity global files, all gap-fill |

  - **The project** is always the backend view's project, never the registry's `active`.
  - **Triggers:** startup, the project reseed that `set_active_project` emits, and the poller's
    `WorktreesChanged` for the shown project. Merges are no-ops when nothing changed.
  - **Dropped triggers:** `set_worktrees` and the launch trigger. `set_worktrees` and
    `create_worktree` are `not_yet`, and live launches don't exist.
  - **Obligation, recorded:** whoever implements those writes, live settings writes or GPUI agent
    launches calls `HookWriter::project(...)`.
  - **The thread:** the writer runs on its own coalescing thread, not the backend's serial worker or
    the UI thread. The on-PATH probe is cached and warmed once.
- **V5. The bundle** (adds to D5):
  - `keitora-cli` is a cargo-packager `Binary`, so it lands beside the exe;
  - the GPUI release builds `-p keitora-cli`, and its path filter includes `crates/keitora-cli`;
  - Windows signs it, and macOS codesigns it (hardened runtime) before notarization;
  - `bundle-summary.json` gains a binaries field, checked by the release workflow;
  - the Windows installer handles `keitora-cli.exe` being in use, since hooks run it every turn.
- **V6. The CLI prompt** (replaces D6).
  - **Windows:** no copy into `%LOCALAPPDATA%\keitora\bin` (the Tauri app's live home).
    - Hooks fall back to the bundled sibling.
    - The app tells the user once per launch, as a toast and only in real-projects mode, when
      `keitora` isn't on PATH: hooks use `<install>\keitora-cli.exe`, and adding that folder to PATH
      makes `keitora` typeable. The PATH check is a fresh read of the process PATH, split on `;`.
  - **Unix:** a Confirm, as the Tauri app shows.
    - It never retargets an existing link whose target exists; it only creates a missing link or
      replaces a dangling one.
    - The decision uses a fresh PATH probe.
    - It refuses an untrusted (dev or translocated) exe.
  - **No state-file change:** the prompt is per launch, like the Tauri app's.
- **V7. Smaller corrections:**
  - the fact-check's list of `cfg!(test)` sites and triggers (`launch_prep_for_session`, the
    settings-change sync, health remedies);
  - `keitora-core` gains `dirs` only if a moved pure function needs it (V1 says none should).

## Revisions after refine, round 2 (binding)

A second adversarial review (opus) of V1–V7 found spec gaps, not a redesign. All of them are taken.

- **W1. Triggers.**
  - The poller never sends `WorktreesChanged`, and nothing watches the registry.
  - So the writer runs its own **30 s timer**. Each tick does nothing while a fingerprint (the registry
    file, the project's `keitora.toml`, the worktree set) is unchanged.
  - It also runs a pass on each project reseed it receives.
  - This replaces V4's poller trigger.
- **W2. The grant.** `LiveSignoff` is `Copy`, and it is minted for the read-only and smoke homes too.
  - Writes need a separate, non-`Clone` `HookGrant`, held as `Home.hook_grant`.
  - Only #167's real-projects path mints it; until then, nothing does.
  - A source-scan test pins where it is minted.
- **W3. The Antigravity `"keitora"` key is one unit.** The Tauri app replaces it whole.
  - The GPUI app leaves the key alone if every handler is live, uses the var form, or has an unknown
    shape.
  - Otherwise it writes the whole key.
- **W4. Liveness.**
  - An entry is **gone** only when it names an absolute path that can't run.
  - Anything unparseable is kept, so a newer Tauri shape is never rewritten and Codex trust survives.
  - The two legacy unquoted forms are parsed, so dead old entries can still be replaced.
- **W5. The per-event rules, defined.**
  - **Gaps:** judged by event name only, never by matcher.
  - **Dead entries:** on an event that already has a live entry, they are removed (no doubled gate or
    Stop hook).
  - **Two live bins in one file:** adopt the first live one in the GPUI app's event order, per file.
  - **Scope of adoption:** a bin is never copied across files, or into the global Antigravity file.
- **W6. The Tauri side.**
  - The Tauri `prepare_worktree` keeps its body, and calls core pieces with an explicit `Replace`.
  - The GPUI entry point is `fill_worktree_hooks(wt, cli, &HookEnv)`. `HookEnv` carries the merge
    policy, the bin sources and the optional Antigravity targets.
  - `global_writes` is split: `read_json_or_skip` and `write_json_atomic` move to core, while
    `allowed()` stays in `src-tauri`.
  - The maps and markers become `pub`.
  - `write_executable` sits behind core's `test-support` feature.
  - `exe_is_untrusted_for_bundled_cli` moves to core.
  - The GPUI writer honours `KEITORA_HERDR_NO_INTEGRATION` for the global Antigravity writes, read once
    at the composition root.
- **W7. Where the writer hangs.**
  - On `RealBackend`, as `Settings` does, not on `State`.
  - It reads the shown project through a clone of the registry view (`view.load()`), never
    `State::load`.
  - It holds a weak reference, and is joined when the backend drops.
  - It is off in the test constructors unless a test asks for it.
  - `gpui/backend-real/clippy.toml` bans `keitora_on_path*` and `bundled_cli`, except at the one
    composition site.
- **W8. Debounce.** A gone entry is replaced only once a second pass, 60 s or more later, still sees it
  gone. A Tauri update's brief gap doesn't force a rewrite or a Codex re-trust.
- **W9. Obligations for #167, passed to its lane.** Its real-projects shells must not carry the smoke's
  inert `KEITORA_HOME`, `KEITORA_CONFIG_HOME` or `KEITORA_PROJECT`, and must unset an inherited
  `KEITORA_LAUNCH_HOOKS`.
- **W10. Sandbox `[cli].path`.** Only an absolute override inside the sandbox root is accepted;
  `~/x` would reach the real home.
- **W11. Smaller fixes.**
  - The CLI is built as `keitora`, so the bundle stages it as `keitora-cli[.exe]`.
  - The Windows PATH check splits on `;`.
  - The unix link install uses a new helper that never retargets a live link.

## Built

- **`keitora_core::hooks`**, the thin extraction:
  - Claude, Codex, Antigravity, trust, JSON and cli_install, moved with their 119 tests.
  - The desktop app keeps its real-home wrappers, `launch_prep*`, the launch records, the hook facts
    and `global_writes::allowed()`.
  - `KeitoraBinSources::gather` became `hooks::gather_sources`.
  - A source scan bans live resolvers in the module.
- **`hooks::fill`:** `FillGaps` per event, liveness (live, gone or unknown, for every command shape),
  adopting the live binary, the Antigravity key as one unit, `HookEnv`, `AgyTargets` and
  `fill_worktree_hooks`.
  - Tested for: convergence of two writers, older and newer shapes, dead duplicates, matchers, and
    the gone wait.
  - Mutation-checked: always replacing turns four tests red.
- **`gpui/backend-real/src/hooks.rs`:**
  - `HookGrant` (not `Clone`), and `HookPolicy` (Nothing, Sandbox or RealProjects).
  - `LivePaths::discover`, the one site allowed to name the app CLI, PATH and the home.
  - `run_pass`: a fingerprint skip and a 60 s gone wait.
  - `HookWriter`, a coalescing thread on `RealBackend`, joined on drop, kicked by
    `set_active_project`, and off in the test constructors.
  - `Home::hook_policy` mints the grant only for `Home::real_projects()`. This replaces #167's
    `RealProjectsSignoff`, and its test was retargeted.
  - The clippy config bans `keitora_on_path*` and `bundled_cli`.
- **The bundle:**
  - `keitora-cli` is a cargo-packager `Binary` beside the exe, built with the app.
  - It is Authenticode-signed on Windows, and codesigned with the app in `Contents/MacOS`.
  - `bundle-summary.json` has `binaries`, checked by `gpui-release.yml`, whose path filter now includes
    `crates/keitora-cli`.
  - The NSIS template moves an in-use `keitora-cli.exe` aside, and the uninstaller removes the leftover.
- **`cli_notice`** (backend-real) plus a startup toast in real-projects mode:
  - Windows names the folder to add to PATH, and copies nothing.
  - Unix offers a link through the new `install_link_if_absent`, which never retargets a live link.
- **Departure, recorded:** the unix PATH check reads the process PATH, not a login shell, to keep a
  shell launch off startup. Because a link that already resolves is never touched, the worst case is a
  needless offer.

The design is ready to build. The order:
1. core extraction, with Tauri green;
2. `FillGaps` and liveness;
3. `HookEnv` policy and the grant;
4. the writer thread on `RealBackend`;
5. bundle and release;
6. the CLI notice and prompt.

## Quality pass

- **`/code-review high`:** five important findings and three nits. All eight are taken.
  - **The Windows notice** named a folder that holds `keitora-cli.exe`, not `keitora.exe`.
    - The toast now says to run it as `keitora-cli`.
    - The notice treats the shipped CLI's folder on PATH as done, so it stops coming back.
  - **The fingerprint skip** missed folders that appear later, deleted hook files, and binaries that
    vanish.
    - The fingerprint now holds whether each folder exists and the hook files' modification times.
    - Every 10th pass runs in full, and looks up the live binaries again.
  - **A gone `keitora` on PATH** could be written back over a gone entry. The fill now drops every
    source binary whose absolute path isn't a file.
  - **Writes:** the GPUI fill writes worktree files atomically (`write_json_atomic`).
    - This reverses V3's "drop `write_atomic`" for the GPUI writer only; the desktop app's
      `merge_json_file` is unchanged.
  - **The gone clock** is now per project: a switch never inherits another project's wait.
  - **Nits:**
    - an unknown `hooks` or event shape is left alone;
    - the bundle summary names the CLI only when it was staged;
    - dropping the writer waits at most 2 s, then lets a running pass finish alone.
- **`/simplify`** (four angles: reuse, simplification, efficiency, altitude).
  - **Taken:**
    - **The PATH check:** one search for `keitora` now serves every caller. `keitora_tasks::keitora_in_path`
      (`.exe`, `.cmd` and `.bat` on Windows) is used by the notice, which no longer hand-rolls a scan.
    - **Liveness and the runnable filter** use `keitora_tasks::is_executable_file`.
    - **The runnable filter** became `KeitoraBinSources::runnable()`, beside the struct. It notes that
      the desktop app's resolver deliberately trusts `on_path`.
    - **The shipped-CLI lookup** is one `hooks::shipped_cli()` for the writer and the notice: one copy
      of the untrusted-exe gate.
    - **Shared helpers:** `claude_events()`, `codex_events()`, `write_if_changed()`, and an
      `agy_key_gone()` predicate. The pending check no longer runs the Antigravity fill twice.
    - **Defaults:** derived `Default` on `Filled`, through `#[default]` on `FileWrite::NotApplicable`.
    - **The fingerprint:** a named `Target`, and `KeitoraBinSources` as its sources. The gone clock is
      an `Instant`, reset when the last pass's project differs.
    - **Rediscovery:** `PassState::wants_rediscover` now looks the live binaries up again only before
      a full pass or a replace, not on every pass while an entry is pending.
    - **The notice:** `Option<CliNotice>`, and `show_cli_notice` matches only once.
    - **The installer:** a second aside name when an earlier aside copy is still running. The
      uninstaller removes both with `/REBOOTOK`.
  - **Skipped:**
    - **The double policy gate** (the live paths are blanked in both `run_pass` and the thread's
      lookup). It is kept on purpose, so a sandbox writer never even looks up the live paths.
    - **Replacing `FULL_PASS_EVERY` with liveness in the fingerprint.** That is more stats per tick for
      the same effect, so it stays a nit.
    - **Per-file gone clocks.** One clock per project already covers the debounce.
    - **Moving the notice off startup.** It runs about 20–40 stats on real projects only. Only a PATH
      entry on a dead network share could stall it.
    - **Sharing test helpers across crates.**

## Land prep

- Rebased onto `gpui-poc` `dd7d6bd7`, which includes #168's install guide.
- Every commit builds on its own (`git rebase -x "cargo check --workspace --all-targets"`).
- **Validation passed:**
  - `cargo fmt --check`;
  - the three clippy runs (all targets, bins, and with the perf and screenshot features);
  - `cargo test --workspace`: 7019 passed, 0 failed, 17 ignored;
  - bins with the features: 1371 passed;
  - `yarn test`: 1480 passed.
- **macOS cross-check** (`scripts/cross-check.ps1 -Target macos`): it fails on dead-code variants
  `Attached` and `NoConsole` in `gpui/app/src/console.rs`. They come from trunk commit `dc5f6d05`, which
  this branch doesn't touch. This is reported, not fixed here.
- **Perf:** deferred to the orchestrator's quiet pass. The writer runs off the UI thread, and the
  startup notice is real-projects only.
