# 0134: a sandboxed app never resolves the default `~/.keitora`

Found by the real-terminals review: in a sandboxed (non-test) GPUI run, a registered project
without a `keitora.toml` makes `effective_config` fall back to `ProjectConfig::scaffold`, whose
task DB (`~/.keitora/<name>/shared/tasks.db`) and worktrees folder (`~/.keitora/<name>`) are
expanded by `expand_tilde` against the **live** home. Test builds are covered by the live-path
guard (it routes `~/.keitora` through `keitora_home()` and aborts on a live one); production
builds are not, and the GPUI app deliberately never sets `KEITORA_HOME`/`KEITORA_CONFIG_HOME`
in its own process (P6: the sandbox is passed by explicit paths), so nothing redirects it.

## Facts (checked in the code)

- `expand_tilde` (`keitora-tasks/src/config.rs`) expands `~` through `dirs::home_dir()`; only
  an armed guard (tests, or a test-unified build) routes `~/.keitora` elsewhere.
- `effective_config(pref)` builds the scaffold and **normalizes its `db_path` before**
  `apply_registry_overrides` applies the registry's own `db_path`, so even a project whose
  registry entry names a sandbox DB first resolves (and canonicalizes, a stat on) the live
  default.
- `ProjectConfig::worktrees_root()` defaults a missing `worktrees_dir` to `~/.keitora/<name>`
  and canonicalizes it; `referenced_paths()` calls it.
- Reached from the GPUI real backend: `backend-real` (`real.rs`, `diff.rs`, `sessions/`,
  `sandbox.rs`'s registry filter, which resolves before it checks the paths are inside) and
  `keitora-core` (`activity`, `projects::{open, summary, registry}`), all through
  `effective_config` with only a `ProjectRef`: no mode reaches them.
- The sandbox writes every project a committed `keitora.toml` with relative `db_path` and
  `worktrees_dir`, so only a foreign, file-less or `~`-based entry reaches the default.
- The Tauri app (`src-tauri`) and the CLI reach the same function and support file-less
  projects (an optional `keitora.toml` is a feature there); they always run on the live home.
- #133 (empty home overrides) changes `home.rs`/`user_config_dir`/the guard's env reading and
  leaves production `expand_tilde` alone (its stated out-of-scope). Orthogonal; rebase onto it
  if it lands first.

## Decisions

- **D1 A resolve policy, chosen by the app.** `keitora_tasks::config::ResolvePolicy`:
  - `Permissive` (default; Tauri, CLI, tests): today's behaviour, scaffolding allowed.
  - `LiveHome` (GPUI `--live-home`): never scaffold. A project without a `keitora.toml` is
    refused with `ResolveError::Unconfigured { root }` ("…has no keitora.toml: run `keitora
    config init` there").
  - `Sandbox` (GPUI `--sandbox`): never scaffold, and never expand `~`: a `db_path` or
    `worktrees_dir` that starts with `~` (after the registry's overrides), or a missing
    `worktrees_dir` (whose default is `~/.keitora/<name>`), is refused with
    `ResolveError::OutsideSandbox`. Every path a sandboxed project resolves is then explicit.
  Refusals are checked on the raw values **before** any expansion, so a refused project never
  resolves a home path at all.
- **D2 Process-wide and only ever tightening.** The policy is a process-wide setting
  (`set_resolve_policy`), because the resolution runs inside `keitora-core` entry points that
  take only a `ProjectRef`, on background threads, and threading a mode through every
  signature would touch both apps. `set_resolve_policy` only tightens
  (`Permissive < LiveHome < Sandbox`), so parallel tests and a later call can never loosen it.
  `backend-real` sets it when it builds its `Home` (`Home::sandbox` → `Sandbox`,
  `Home::live` → `LiveHome`). A pure `effective_config_with(pref, policy)` carries the logic
  and is what the unit tests call.
- **D3 Override order.** `effective_config` applies the registry's `db_path` before it
  normalizes anything: the scaffold's default DB path is only expanded when the registry names
  none. Same result as today when there is no override; no live stat when there is one.
- **D4 The sandbox filter refuses first.** With the policy set, `effective_config` fails fast
  for a file-less entry, so `filter_registry` reports it as a problem instead of resolving it.
- **D5 Tauri keeps scaffolding.** File-less projects are a supported Tauri feature, the Tauri
  app only ever runs on the live home, and it never sets the policy: identical behaviour,
  `src-tauri` tests unchanged.
- **D6 Evidence on resolved paths.** A test-support recorder in `keitora-tasks` (built under
  the existing `live-path-guard` feature and `cfg(test)`) records every `~` expansion
  `expand_tilde` performs. The production-path test builds a real sandbox, deletes a
  project's `keitora.toml`, runs the real backend's load and project summaries under the
  sandbox policy, and asserts: no `~` expansion was recorded, every resolved path lies inside
  the sandbox, and the file-less project is reported (not resolved). It asserts on the paths,
  not on the guard.

## Not in scope

#133's blank overrides; the sidecar/`hook_log`/`status_store` `keitora_home()` reads (they go
through the explicit env the sandbox sets for child processes); Tauri behaviour.

## Binding revisions (refine cycle 1: adversarial fact-check)

Every finding was real; these override D1-D6 where they differ.

- **V1 The policy is set at the start of the run, not in `Home`.** `launch::choose` opens the
  sandbox (`Sandbox::open`, whose registry check resolves every project) before any `Home`
  exists, and the `gpui-sandbox` tool never builds one. `gpui/app/src/main.rs` sets the policy
  next to `allow_live_paths()`, before `launch::choose`, and `gpui-sandbox`'s `main` sets it too.
  `Home` constructors stay free of side effects, so backend-real's unit tests never change it.
- **V2 One setting per process (`OnceLock`), `ResolvePolicy::{Permissive, Sandbox { root }}`.**
  Production runs one launch per process; only tests mix homes, and they never set it.
  `effective_config_with(pref, &policy)` carries the logic; `effective_config(pref)` reads the
  process setting (default `Permissive`).
- **V3 Live home keeps today's behaviour (D1's `LiveHome` refusal dropped).** Registering a
  folder without a `keitora.toml` is the default onboarding path (`keitora-core` registry case
  c), so live registries hold such projects; on the live home, `~` *is* the live home, and
  hiding them would part the GPUI app from the Tauri one. The brief's "unless the project is
  properly configured" is met by the registry entry itself: an unregistered folder never
  resolves at all. Only the sandbox refuses.
- **V4 Raw values are checked before anything expands.** `ProjectConfig::load` expands and
  canonicalizes `db_path` itself, so it is split: `load_raw` parses (root set, paths as
  written) and `load` = `load_raw` + normalize (unchanged for every caller).
  `effective_config_with` takes `load_raw` or the raw scaffold, applies the registry's
  overrides raw (D3's order, now for loaded projects too), checks the policy, then normalizes
  `db_path` once. `stamp_from_registry` keeps its behaviour through the same raw-override step.
- **V5 What the sandbox refuses** (before any expansion; mirrors `expand_tilde`'s `~` rule): a
  project with no `keitora.toml` (`ResolveError::Unconfigured`); a `db_path` or
  `worktrees_dir` that starts with `~`, a missing `worktrees_dir` (its default is
  `~/.keitora/<name>`), or an absolute path not lexically under the sandbox root
  (`ResolveError::OutsideSandbox`). Messages say what to write: "give it a keitora.toml with a
  relative db_path and worktrees_dir" (not `keitora config init`, whose scaffold uses `~`).
- **V6 Refusals are reported, not swallowed.** `project_problems` (the sandbox's registry
  check) resolves with the sandbox policy explicitly and reports `Unconfigured` and
  `OutsideSandbox` as problems; an unreadable `keitora.toml` (`Io`) stays ignored, as a test
  relies on. A sandbox with a file-less entry stays refused at open, as today, but for a stated
  reason; the "no worktrees folder" test expects the new refusal.
- **V7 The CLI's `ResolveError` match gets the two arms** (the only exhaustive one; Tauri and
  the GPUI crates use `?`/`.ok()`/`to_string`).
- **V8 `~/.keitora` follows `KEITORA_HOME` whenever it is set, in every build.** The sandbox
  gives its panes `KEITORA_HOME` (not `HOME`), so a `keitora` CLI run or agent hook in a sandbox
  pane would otherwise write a `~`-based project's DB under the live `~/.keitora`. With
  `KEITORA_HOME` unset (Tauri, the CLI on the live home) nothing changes.
- **V9 The production-path test runs in its own process** (`gpui/backend-real/tests/`), so no
  other test's expansions reach its recorder: a process-wide `Mutex<Vec<String>>` under
  `cfg(any(test, feature = "live-path-guard"))`, recording every `~` expansion `expand_tilde`
  performs (before the guard redirects it). It builds a standard sandbox, sets the sandbox
  policy, deletes a project's `keitora.toml`, drives the real backend's project list,
  overviews, worktree activity and task DBs, and asserts: no `~` expansion, every resolved path
  inside the sandbox, the file-less project reported. An isolated env override is held so a
  regression fails the assertion instead of aborting through the guard.

### Sequence

1. `keitora-tasks`: `load_raw`, raw overrides (override order), `ResolvePolicy` +
   `effective_config_with` + the refusals and errors, the CLI arms, the expansion recorder.
2. `expand_tilde` follows `KEITORA_HOME` when set.
3. `backend-real` + the app: the sandbox check reports refusals; the app and `gpui-sandbox`
   set the policy; the production-path test.
4. Docs (FRICTION, the sandbox's notes).

### Quality pass and land prep

- **Code review (high): 8 findings, all fixed.** The sandbox policy checks everything a
  project names (root, worktrees, tool paths, a GitHub sidecar) and the resolved DB and
  worktrees folder again once links are followed; a second, different confinement is an
  error; `~` expansions are recorded only once a test opts in; the production-path test
  unwraps the backend's answers.
- **V8 revised: a sandbox pane is recognised by its two home overrides.** A `KEITORA_HOME`
  alone (a user's own, a development instance) must leave `~` the user's home, and a marker
  variable of its own was refused by the sandbox pane's environment allowlist (exactly
  `KEITORA_HOME`, `KEITORA_CONFIG_HOME` and `PATH`). So `~/.keitora` follows `KEITORA_HOME`
  only when both home overrides are set and usable (blank or relative counts as unset, the
  rule the trunk's home overrides now share).
- **Simplify: 5 of 8 applied;** skipped a self-confining `Sandbox::open` (tests open many
  sandboxes in one process, and a process is confined once), dropping the registry check's
  overlap with the resolver's (defence in depth, at open only), and sharing a test helper
  (API widening).
