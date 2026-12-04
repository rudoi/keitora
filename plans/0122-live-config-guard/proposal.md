# 0122 — never write the live Keitora registry or home from tests or sandboxed runs

Task #122, lane B. High priority: every other lane waits on it.

## Incident

On 2026-11-29 at 00:53, a backend-real test overwrote the live `%APPDATA%\keitora\keitora.toml` with
sandbox placeholders. The test was part of another lane's uncommitted diff-base work. Here is how it
happened:

- `RealBackend::set_diff_base` called `UserConfig::update_at(<sandbox registry>, |u| u.set_worktree_diff_base_by_root(..))`.
- `set_worktree_diff_base_by_root` ends with `self.save()`.
- `save()` re-resolves `user_config_path()`. With `KEITORA_CONFIG_HOME` unset, that is the live file.

So the closure loaded the registry from the sandbox and saved it to the live path.

There is a second, latent hole. keitora-tasks tests `set_var`/`remove_var` `KEITORA_CONFIG_HOME`
process-wide. Tests that don't take `TEST_ENV_LOCK` can resolve the live path while it is unset:

- `config.rs:5980` resolves it today and only escapes `save()` because the root doesn't match.
- `5803`, `5848`, `7214` and `keitora-core` `worktrees.rs:182,208` read the live registry.

The read-only inventory of writers, resolvers, tests and crates (file:line) is in the research
agent's report, summarised in **Inventory** below.

## Goal

A test build, or a GPUI run on a sandbox, cannot write (or resolve) the live registry or Keitora home.
This is made structural three ways:

1. The type system: no hidden saves.
2. A test-build runtime guard: resolvers panic outside the temp dir.
3. Lint: the GPUI crates cannot name a live resolver.

src-tauri and CLI behaviour stay identical.

## Inventory (from the research agent, `gpui-poc@fc7876e`)

**Hidden-path writers in keitora-tasks:**

- `UserConfig::save` (config.rs:1406) and `UserConfig::update` (1062). Callers:
  - host.rs:698, 770, 787, 795, 972
  - agent_updates/commands.rs:61
  - cli main.rs:1612
  - migration.rs:279
- Instance mutators that end in `self.save()`:
  - `set_project_worktrees_by_root` (1148): no production callers.
  - `set_project_settings_by_root` (1187): host.rs:543.
  - `set_worktree_diff_base_by_root` (1212): host.rs:608.
  - `set_worktree_provider_state_by_root` (1252): transfer.rs:2529.
- Static process-path writers:
  - `UserConfig::set_skip_permissions` (1373): tests only.
  - `UserConfig::set_herdr_bin` (1384): deps/mod.rs:176.
- `config_edit` process forms:
  - `set_user_provider_path`, `set_user_claude_path`, `set_user_codex_path`: no outside callers.
  - `remove_project_from_registry`: keitora-core registry.rs:258.
- `discovery::set_project_worktrees` (98), reached through `create_worktree` (core worktrees.rs:137)
  and `persist_repaired_worktrees` (host.rs:1018).
- `migration::migrate_legacy`, reached from `resolve_in` (config.rs:2245). Any `resolve()` that falls
  back to a legacy `task-config.json` saves the live registry. Also called from cli main.rs:1546 and
  core registry.rs:174, 247.

**Live resolvers that lead to writes:**

| Resolver | Override |
|---|---|
| `user_config_path` (config.rs:1037) | `KEITORA_CONFIG_HOME` |
| `resolve_sidecar_path` default (1811/1828) | `KEITORA_CONFIG_HOME` |
| `keitora_home` (home.rs:15) | `KEITORA_HOME` |
| `status_db_path`, `hook_log_dir`/`hook_log_path` | through `keitora_home` |
| `managed_keitora_bin_dir` (3080) | none (`dirs::data_local_dir`) |

The `~/.gemini` writers are already gated by `global_writes::allowed()` (false under `cfg!(test)`),
which is the existing precedent for a structural gate.

**Test env mutation:**

| File | Calls | Variable | Lock |
|---|---|---|---|
| keitora-tasks config.rs | 41 | `KEITORA_CONFIG_HOME`, `KEITORA_PROJECT` | `TEST_ENV_LOCK` |
| keitora-tasks discovery.rs | 18 | | `TEST_ENV_LOCK` |
| keitora-tasks migration.rs | 2 | | `TEST_ENV_LOCK` |
| keitora-tasks home.rs | 5 | `KEITORA_HOME` | `TEST_ENV_LOCK` |
| keitora-tasks status_store_tests.rs | 3 | `KEITORA_HOME` | `TEST_ENV_LOCK` |
| src-tauri transfer.rs | 6 | `KEITORA_CONFIG_HOME` | its own `CONFIG_ENV_LOCK` |
| src-tauri transfer.rs | | `CLAUDE_CONFIG_DIR` | its own lock |

- `TEST_ENV_LOCK` is `pub(crate)`, so other crates can't share it.
- Every keitora-tasks block ends in `remove_var`: it restores nothing and is not panic-safe.

**Crates:**

- Crates that depend on keitora-tasks: keitora-cli, keitora-core, gpui/backend-real, src-tauri.
- gpui/app reaches it only through backend-real.
- The only `clippy.toml` is `gpui/backend-real/clippy.toml`.

## Scope

**In**

1. **No hidden saves.** Every keitora-tasks writer takes its registry path. Nothing persists except
   through `save_to(path)` / `update_at(path)` / `try_update_at(path)`:
   - `UserConfig::save()` and `UserConfig::update()` are **removed**. Callers write
     `save_to(&user_config_path()?)` / `update_at(&user_config_path()?, ..)`, which is the same file
     with no behaviour change.
   - The four `_by_root` mutators become **pure**: they return `bool` (matched) and never save. The
     changed return type makes the compiler visit every caller. The callers (host.rs, transfer.rs)
     wrap them in `update_at(&user_config_path()?, |u| u.x(..).then_some(()))`. That saves only when
     matched, exactly as today, under the same write lock. `set_project_worktrees_by_root` (no
     production caller) is deleted in favour of the existing `_in`.
   - `set_skip_permissions` / `set_herdr_bin` become `_at(path, ..)`.
   - The `config_edit` process forms (`set_user_*_path`, `remove_project_from_registry`) are removed;
     callers use the `_at` forms.
   - `discovery::set_project_worktrees`, `create_worktree`, `repair_project_worktree_paths` take the
     registry path.
   - `migrate_legacy` and `resolve_in` take the registry path; `resolve()` passes `user_config_path()?`.
   - keitora-core keeps its process-path wrappers (the Tauri entry points), resolving
     `user_config_path()` once at the top and calling the `_at` forms.
2. **Test-build guard** (keitora-tasks feature `live-path-guard`, on under `cfg(test)` too).
   - With the guard armed, these panic unless their override env var is set and lexically inside
     `std::env::temp_dir()`:
     - `user_config_path`
     - `resolve_sidecar_path`'s default
     - `keitora_home` (and so `status_db_path`, `hook_log_*`, the herdr home)
   - `managed_keitora_bin_dir`, which has no override, panics whenever the guard is armed.
   - The panic message names the env var and says to use `keitora_tasks::test_env`.
   - The feature is enabled from the `[dev-dependencies]` of every crate that reaches keitora-tasks:
     keitora-cli, keitora-core, backend-real, src-tauri, and gpui/app (a new direct dev-dep). With
     resolver 2 it is on only when test targets are built.
   - **Binaries disarm.** `cargo test` rebuilds `target/debug/keitora`, the file `./keitora` runs, with
     dev-dep features unified, and a guarded CLI would panic for the human and every lane.
     `keitora_tasks::live_paths_allowed()` disarms the guard: a no-op without the feature, an
     `AtomicBool` with it. It is called first thing in keitora-cli `main` and src-tauri `main`. The
     GPUI app calls it only on the signed-off `--live-home` path. Test harnesses never run a
     binary's `main`, so lib and integration tests stay armed.
3. **Tests stop mutating env process-wide.**
   - Once (1) lands, tests that only set `KEITORA_CONFIG_HOME` so a hidden save would land in temp
     pass the path explicitly instead.
   - Tests that genuinely exercise a resolver (`user_config_path`, `keitora_home`, `resolve()`,
     `status_db_path`) use one shared helper, `keitora_tasks::test_env::EnvOverride`. It:
     - is public under `cfg(any(test, feature = "live-path-guard"))`;
     - takes the one process-wide env mutex;
     - points the var at a fresh temp dir;
     - restores the previous value on drop, which makes it panic-safe.
   - `TEST_ENV_LOCK` and src-tauri's `CONFIG_ENV_LOCK` fold into it.
   - `CLAUDE_CONFIG_DIR` (transfer.rs) is unrelated to Keitora's live home and keeps its own lock.
4. **Clippy.**
   - `gpui/backend-real/clippy.toml` gains every remaining live-path resolver and process-path
     writer:
     - `resolve_sidecar_path`, `status_db_path`, `hook_log_dir`, `hook_log_path`,
       `managed_keitora_bin_dir`, `resolve`, `migrate_legacy`
     - keitora-core `set_worktrees`, `migrate_legacy`
     - `dirs::config_dir`, `home_dir`, `data_local_dir`, `data_dir`
   - The self-saving methods no longer exist, so their bans go: a path that no longer resolves
     would itself warn.
   - `gpui/app` gets a `clippy.toml` banning the `dirs` resolvers, the keitora-tasks resolvers (via
     the new dev-dep), and `Home::live` outside the signed-off path, with an allow at that one site.
   - Paths must resolve in each crate: clippy 1.96 warns on unresolvable `disallowed-methods`
     entries, and `-D warnings` fails on that. Checked by the clippy runs.
5. **Canary.** A `gpui/backend-real/tests/live_canary.rs` integration test binary:
   - Points `KEITORA_CONFIG_HOME` and `KEITORA_HOME` at a fresh empty temp dir, once and before any
     backend exists, then never removes them.
   - Runs the backend contract suite on the real adapter.
   - Runs every registry write, including `set_diff_base` and the other diff writes (whatever they
     return on trunk).
   - Asserts after each test that the canary dirs are still empty, so any process-path resolution
     that writes is caught even when it resolves into temp.
6. **Verification.** The full `cargo test --workspace -j 4` and `yarn test` run with the guard on
   and both override vars **unset**: the guard panics before any write, so an unguarded resolution
   fails loudly. Fix every test that relied on the live path.

**Out**

- The diff-base writes themselves (another lane's diff slice). The canary only exercises whatever
  trunk has.
- Making src-tauri production code stop resolving process paths: it is the app and resolves them by
  design.
- herdr or isolated-server paths: they already pass homes as data (`gpui/terminal` `keitora_home(vars)`).

## Safety while building

- Until the guard lands (stage 2), every test run sets `KEITORA_CONFIG_HOME` and `KEITORA_HOME` to a
  fresh temp dir and runs keitora-tasks with `--test-threads=1`.
- After it lands, runs use unset vars so the guard proves itself.

## Decisions (proposed)

1. **Remove `save()`/`update()` rather than ban them.** A ban is lint-only and per crate; removal
   makes "persist through an explicit path" a compile-time fact everywhere (P6). The cost is around
   10 call-site edits that keep the same behaviour.
2. **Panic on resolution, not on write.** The guard sits in the resolvers, the one choke point, so
   reads of the live registry in tests fail too (they make tests machine-dependent: P5).
3. **Lexical "inside temp_dir" check.** Both sides are normalised: separators,
   case-insensitive on Windows, and the `\\?\` prefix stripped via `strip_extended_prefix_str`.
   `canonicalize` is used only when both paths exist, which covers 8.3 short names.
4. **Binaries disarm explicitly** (see Scope 2), rather than detecting libtest heuristically.

## Risks

- A wide test fix-up in src-tauri, where `keitora_home` users (logging, herdr env, hooks) may
  resolve in tests. Mitigation: run once with the guard and fix each test by passing paths or
  `EnvOverride`.
- `set_var` in a multi-threaded test binary. The canary sets once, before any backend exists, guarded
  by `Once`; edition 2021, Windows.
- The dev-dep feature also lands in `cargo clippy --all-targets` builds, which is harmless.
- A forgotten disarm in a future binary would panic loudly in debug test builds, never in a release.

## Complexity

Medium. Sequenced stages, no fracture.

## Refine cycle 1 — binding revisions

A read-only fact-check and adversarial review: 4 facts wrong, 4 misses, 6 risks. All are folded in
below and supersede the sections above where they conflict. Keeping to the one thorough cycle the
orchestrator asked for (high priority); the design gained cases but kept its shape.

**Facts corrected**
- transfer.rs has 3 `KEITORA_CONFIG_HOME` mutations (6644–6653); the other 3 are `CLAUDE_CONFIG_DIR`.
  home.rs already restores the previous value. Line drift: unmatched-settings test ~5990, sidecar
  default 1828–1831, bin dir 3079.
- Decision citations: P5 is the contract suite, P6 the sandbox home. The guard serves P6 (sandbox
  isolation) and keeps the contract suite (P5) hermetic.
- **`cargo test` does not rebuild `target/debug/keitora.exe`** today (no CLI integration tests, no
  `CARGO_BIN_EXE`): a bin's unit-test harness lands in `target/debug/deps/`. A guarded
  `keitora.exe` would come only from `cargo build --all-targets`/`--tests` or a future integration
  test. The disarm stays as defence in depth. The canary integration test makes `cargo test` build
  `target/debug/gpui-sandbox.exe` with the guard on; it resolves nothing live, so it stays armed.
- The path helper is `keitora_tasks::path_key::{normalize_path, is_within}`, not
  `strip_extended_prefix_str` (which only drops `\?\`).
- Clippy 0.1.96, probed in a scratch crate: a `disallowed-methods` entry naming a crate that is not
  in the graph is **silently ignored**. An entry naming a missing item in a known crate **warns but
  does not fail `-D warnings`**. So stale bans rot quietly: the clippy runs in this task are checked
  for "does not refer to a reachable function", and removed functions lose their entries.

**Binding design changes**
1. **The guard aborts, it does not panic.** `RealBackend`'s worker `catch_unwind`s every job
   (real.rs:195). Refusal contracts would pass with the guard firing, and gate.rs:823, detached
   `thread::spawn` and tokio join errors swallow panics too. The resolver prints the message plus a
   captured backtrace to stderr and calls `std::process::abort()`. The decision logic is a pure
   `fn check(..) -> Result<(), String>` tested directly. Resolvers have pure forms
   (`keitora_home_from(override, home)`, `user_config_path_from(override, config_dir)`) so the
   default-resolution tests (home.rs:52, the sidecar default at config.rs:~7444) test those instead
   of the env.
2. **The guard also refuses live homes**, not only "outside temp" (`TMP` can point anywhere). It
   refuses a path inside `dirs::config_dir()/keitora`, `dirs::data_local_dir()/keitora`, or
   `<home>/.keitora`, even if it is inside `temp_dir()`. Comparison uses `path_key`.
3. **Scaffold defaults go through `keitora_home()`.** `~/.keitora/<name>` (worktrees dir, task DB)
   in `ProjectConfig::scaffold`/`worktrees_root`/`effective_config`'s file-less fallback expands via
   `expand_tilde` → `dirs::home_dir()`. That bypasses every override and wrote a sandbox's file-less
   projects under the live `~/.keitora`. `expand_tilde` maps a leading `~/.keitora` (whole
   component) to `keitora_home()`, so it is guarded and honours `KEITORA_HOME`; any other `~/…`
   keeps `dirs::home_dir()`.
   - Production with `KEITORA_HOME` unset: identical. `keitora_home()` is `%USERPROFILE%\.keitora`,
     the same folder as the known-folder home.
   - With `KEITORA_HOME` set (isolated dev runs): task DBs follow it. That is a deliberate fix, and
     is recorded as such.
4. **The registry path threads through readers as well as writers.** `create_worktree`
   (discovery.rs:278), `persist_repaired_worktrees` (341), `effective_entries_for` (368), `resolve_in`
   (2223) and `migrate_legacy_inner` (274) take the registry path for their loads too. `onboard_at`'s
   legacy branch (core registry.rs:126-128, documented as writing the live registry) now writes the
   given registry. That is a deliberate behaviour change for `onboard_at(<sandbox>)`; Tauri, whose
   registry is the live one, is unchanged.
5. **Lock semantics are kept exactly.**
   - Callers that hold `write_lock()` today (host.rs:543, 608; transfer.rs:2525) drop their outer
     guard when they move to `update_at`, which takes the lock and is non-reentrant.
   - transfer.rs maps `None` to its existing "not registered" error and gains
     `persist_worktree_cli_at(registry, ..)`, so its env tests pass a path.
   - core `remove_project` routes through core's locking `remove_project_at`, never config_edit's
     lock-free `_at`.
   - `set_skip_permissions_at`/`set_herdr_bin_at` keep the lock inside.
   - CLI `cmd_config_use` becomes `try_update_at` (adds the lock, which is harmless; an unknown
     project still saves nothing).
   - host.rs:972 keeps ignoring errors.
6. **Lint placement.**
   - **No `gpui/app` clippy.toml.** It calls no keitora-tasks or `dirs` resolver, and `Home::live`
     is called only in backend-real `launch.rs:50`.
   - backend-real's clippy.toml gains the resolvers in Scope 4, plus `dirs::{config_dir,
     data_local_dir, data_dir, home_dir}`, with scoped `#[allow]` at real.rs:409 and
     `LiveHomes::from_env` (sandbox.rs:54-61).
   - The disarm for `--live-home` sits in gpui/app `main.rs`'s signed-off live-home branch through a
     backend-real re-export.
   - gpui/app still gets the dev-dep feature: under `-p`, only that package's dev-deps count.
7. **`managed_keitora_bin_dir`** aborts only on the write path (`ensure_windows_keitora_alias`).
   Read-only probes (`cli_install::default_link_path`, health, host) keep resolving.
8. **`LiveHomes` gains the GPUI `APP_ID` data folder** (it lists only the legacy
   `keitora-gpui-poc`).
9. **Canary** uses `backend_contract!` as it is: its make-closure sets the canary env behind a `Once`
   and puts a Drop guard in `Subject.keep` that asserts the canary dirs are still empty (skipped
   while panicking). Extra cases:
   - onboard a file-less folder, create a worktree, open the board (the scaffold-default path);
   - every diff write trunk has.

**Accepted risk.** While one test holds `EnvOverride`, an unrelated thread that resolves the process
path passes the guard and writes into that test's temp dir. Nothing live is touched, but the bug can
go unseen and flaky. A thread-local flag would break worker-thread tests. Mitigated by (1)'s explicit
paths: after this task, almost no test needs `EnvOverride` at all.

### Decisions (final)
1. Remove `save()`/`update()` and make the `_by_root` mutators pure: a compile-time "persist only to
   a named path" (P6).
2. Guard at resolution, by abort: a single choke point that no `catch_unwind` swallows.
3. Inside temp and not inside a live home, compared with `path_key`.
4. Binaries disarm explicitly (defence in depth; the premise is corrected above).
5. `~/.keitora` defaults expand through `keitora_home()` (P6: a sandbox never writes the live home).

## Quality pass — outcomes

`/code-review high` (6 findings) and `/simplify` (4 angles) ran on the branch; all real
findings were fixed in one commit.

**Decision 5 revised.** `~/.keitora` keeps meaning the user's home outside guarded builds;
only a guarded test build expands it through `keitora_home()`. Otherwise a `KEITORA_HOME`
a user sets (the macOS socket-path hint suggests it) would silently move existing task
DBs and worktrees: src-tauri behaviour stays identical.

**Fixed.**
- Paths compare by their longest existing ancestor (`path_key::canonical`, moved from the
  sandbox), so an override that doesn't exist yet is still inside a short-named or
  linked temp dir.
- An override inherited from the shell that started the tests is refused.
- A Windows backslash after `~/.keitora` counts as a separator.
- `gpui-sandbox` disarms the guard.
- One `keitora_tasks::live_homes()` list, which `LiveHomes::from_env` extends.
- `EnvOverride::isolated()`, `UserConfig::modify_at`, `live_guard::forbid`.
- Removed: the `with_temp_dir` wrapper and the `_in` suffix; stale docs fixed.
- Canary: stale empty canary dirs are removed, and the walk doesn't follow links.

**Skipped (with reason).**
- A shared per-process test home to restore test parallelism: tests would share default
  task DBs and race (several assert nothing was created).
- Guarding writes instead of resolution: refine decision 2, a single choke point.
- Reworking scaffold defaults to `keitora_home()`: production is unchanged after the
  revised decision 5.
- Caching the guard's comparison keys, and the per-call `OsString` clone: test-only or
  negligible.
- An app-side `registry()` helper for the repeated `user_config_path()` mapping: cosmetic.
- An opt-in marker instead of binaries disarming: the disarm is explicit and covered.
