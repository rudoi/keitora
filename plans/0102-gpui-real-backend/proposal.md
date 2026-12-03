# 0102 — RealBackend skeleton, Backend contract suite, sandbox home

Task #102, lane B (`plans/gpui-poc-completion.md` row #102; decisions **P5**, **P6**, **R1**; ADR
`docs/adr/0001-gpui-backend-seam-and-slices.md`). Builds on #101 (`keitora-core`), whose proposal
recorded what this task needs (`plans/0101-gpui-backend-expand/proposal.md`, "What #102 needs").

## Goal

The GPUI app can run on Keitora's real backend, `--backend real`, against a **Sandbox home** only.
Projects and worktrees are real (through `keitora-core`); every other surface exists at skeleton depth
with an honest answer and is filled in by its slice (#113 rail reads, #114 board, #115 activity and
health, #116 deps and agent updates, #103 real terminals, #104 flows). One **Backend contract suite**
runs the same tests against `MockBackend` and `RealBackend` so the two can't drift (P5).

## Scope

**In**
1. New crate `gpui/backend-real` (`keitora-ui-backend-real`): `RealBackend: Backend`, its event
   bridge, the interim session source, the OS opener seam, the **Sandbox home** builder and guard,
   and a `gpui-sandbox` binary.
2. `keitora-ui-backend` gains a `contract` module (feature `contract`, also on under `cfg(test)`):
   a `World` spec, `World → Scenario` for the mock, and a `backend_contract!` macro that expands the
   contract tests for any `fn(&World) -> Arc<dyn Backend>`. The mock runs it in its own tests; the
   real crate runs it as a dev-dependency.
3. `scripts/gpui-sandbox.ps1`: builds (or `-Reset`s) the default sandbox at
   `%TEMP%\keitora-gpui-sandbox` by running the `gpui-sandbox` binary.
4. The app: `--backend mock|real` (default mock), `--sandbox <dir>` (or `KEITORA_GPUI_SANDBOX`),
   `--live-home` (the documented opt-in for the user's sign-off; never used by agents). `--backend
   real` refuses to start without a valid sandbox unless `--live-home` is given.
5. Small `keitora-core` additions the real backend needs to stay off process globals (path- or
   registry-taking forms), each with tests.

**Out**
- Filling any surface beyond projects/worktrees (each slice listed above).
- A registry watcher for out-of-app changes (#113 with the rail reads).
- Starting herdr. Sessions come from the interim source (nothing terminated, no rows); #103 brings
  terminals on an isolated server.
- Aligning the mock where it differs from the Tauri app (recorded below as follow-ups).

## Architecture

```
gpui/app ──--backend mock──▶ MockBackend (keitora-ui-backend)
        └─--backend real──▶ RealBackend (keitora-ui-backend-real)
                               ├─ Home { registry, keitora_home }   (sandbox or, with sign-off, live)
                               ├─ Worker: one thread, runs every blocking core call in order
                               ├─ Bridge: EmitSink → keitora_ui_backend::Event fan-out
                               ├─ NoSessions: SessionSource (interim until #113)
                               ├─ Opener: OS open/shell (recording fake in tests)
                               └─ keitora-core::projects, keitora-tasks
contract (keitora-ui-backend, feature `contract`)
  World ──▶ Scenario ──▶ MockBackend       } same backend_contract! tests
  World ──▶ Sandbox::create ─▶ RealBackend }
```

### RealBackend

- **Explicit paths, never the globals.** Every registry read/write goes through `Home.registry`
  (`UserConfig::load_from`, the core `_at` writers, `update_at`). The active project is the
  registry's `active` entry (`UserConfig::active_project` → `effective_config`), **not**
  `resolve_active()`, which also honours `$KEITORA_PROJECT` and a cwd match (departure from the Tauri
  app, recorded below). **The app never sets `KEITORA_HOME` / `KEITORA_CONFIG_HOME` in its own
  process** (refine R1: it would blind the isolated herdr guards); only spawned shells get the
  sandbox env.
- **Worker.** `Backend` futures are `'static`; core calls are blocking (file + `git`). One worker
  thread runs them in submission order and answers through a oneshot; registry writes are serialized
  in-process as Tauri's lock does, plus `UserConfig::write_lock` inside the writers. The thread ends
  when the backend is dropped.
- **Event bridge** (#101 note): the core emits Tauri wire events with `null` payloads; the bridge maps
  `project://changed` → `ProjectChanged(current summary)` (re-read), `projects://reordered` →
  `ProjectsReordered(keys)` (re-read), `worktrees://changed` → `WorktreesChanged`,
  `sessions://changed` → `SessionsChanged`, `tasks://changed` → `TasksChanged`; others are dropped.
  `subscribe()` hands out unbounded receivers; closed ones are pruned on send.
- **Mapping** core → `keitora_ui_model`: a `serde_json` round trip (the wire shapes match field for
  field; checked at Plan). A row that doesn't map (e.g. an unknown session state) is dropped with a
  log line rather than failing the whole read.
- **Opener seam**: `trait Opener { open_path, open_shell }`; `OsOpener` (explorer/`open`/`xdg-open`,
  and `keitora_core::projects::open` for the shell) in the app, `RecordingOpener` in tests — contract
  tests never spawn anything.

### Surfaces at skeleton depth

| Surface | Methods | Now | Filled by |
|---|---|---|---|
| Projects, worktrees | list/current/overview/worktrees, reorder, set active, remove, reveal, open folder/shell | **real** | — |
| Sessions | `sessions_list`, `daemon_list_sessions` | `Ok([])` | #113 |
| Activity | `worktree_activity` (polled every 2.5 s) | `Ok([])` | #115 |
| Health | `health_list` | `Ok([])` | #115 |
| Attention | `attention` | `Ok({})` | #113 |
| Drives | `drives_list` | `Ok([])` | #104 |
| Daemon | `daemon_status`, `daemon_stats`, `daemon_recovery`, `daemon_restart` | `Unavailable` | #113 / #103 |
| Deps, providers | `deps_status`, `deps_restart_to_finish`, `available_providers` | `Unavailable` | #116 |
| Tasks | `active_tasks`, `board_snapshot`, `tasks_revision`, claim/dispatch/release | `Unavailable` | #114 |
| Session actions | terminate/launch/restart/transfer/switch, drive actions | `Unavailable` | #103 / #104 |
| `home_dir` | | **real** (`dirs::home_dir`) | — |

List reads that are polled or re-read on events answer empty (truthful "nothing known yet", and no
log spam every 2.5 s); singular status reads and actions answer `Unavailable("… arrives with …")`,
which the rail already handles (a failed read is logged and skipped; a failed action toasts).

### Sandbox home (P6, R1)

`Sandbox::create(root, &World)` builds, under `root` (default `%TEMP%\keitora-gpui-sandbox`):
- `config/` → `KEITORA_CONFIG_HOME` (the registry at `config/keitora/keitora.toml`);
- `home/` → `KEITORA_HOME`;
- `repos/<project>/` → a real `git init` repo with one commit and a committed `keitora.toml` whose
  `db_path` and `worktrees_dir` point **inside the sandbox** (#101 finding: the defaults expand under
  the real user home); configured worktrees are real `git worktree add`s, and a "missing" one is
  configured with no folder;
- `keitora-gpui-sandbox.toml`: a marker naming the layout version.

`Sandbox::open(root)` is the **guard**: it refuses unless the marker exists, and unless no sandbox
path is, contains, or lies under the user's live homes (`%USERPROFILE%\.keitora`, the OS config dir's
`keitora`, the live `$KEITORA_HOME`). `--live-home` skips the sandbox and uses the process
environment as-is; it is documented in the CLI usage and `gpui/README`-level docs as the user's
sign-off switch.

**herdr.** The existing isolated guards (`gpui/terminal/src/isolated/`) choose their own home
(`%TEMP%\keitora-gpui-perf\kgp-…`) and refuse anything under `KEITORA_HOME`; the sandbox can't and
shouldn't host it. So the sandbox's "own herdr server" is the app's isolated server: `--backend real`
accepts `--terminals mock` or `isolated-patched` and **refuses `scratch`** (live herdr). #103 wires
session panes to that isolated server.

### Contract suite (P5)

`World` = projects (key, resolved name, worktrees with status), display order, active key. The mock
loads `World → Scenario` (cold ticks 0, no delays, no failure knobs); the real backend loads
`Sandbox::create(tempdir, world)`. Contracts (each a `#[test]` per backend):
- list order, the active flag, `current_project` = the active entry **named by its registry key**;
- `worktrees` tagged with the active resolved name; names, status and `terminated=false` per world;
- `projects_overview` keys/resolved names/worktrees in display order;
- `set_active_project`: switches `current_project`; emits `ProjectChanged(Some(new))` then
  `WorktreesChanged` (extra events allowed); unknown key → `NotFound`;
- `reorder_projects`: a permutation persists and emits `ProjectsReordered(order)`; a non-permutation →
  `Invalid` and nothing changes;
- `remove_project` of a non-active project: gone from the list, `ProjectsReordered` emitted;
  unknown → `NotFound`;
- skeleton surfaces: every read resolves (`Ok` or `Unavailable`, never another error or a panic).

## What later tasks get
- #113 swaps `NoSessions` for the engine-backed source and adds the registry watcher.
- Each slice turns its rows of the table above to real and **tightens the skeleton contract into a
  real contract** for its surface.
- #103 starts the isolated server from `--backend real` runs.

## Risks
- **Process-global env.** `keitora-tasks` reads `KEITORA_HOME`/`KEITORA_CONFIG_HOME`; RealBackend avoids
  them, and only the app (single process, before threads) sets them. Tests never set env.
- **`git` in tests.** The sandbox builder shells out to `git`; tests already rely on it in
  `keitora-tasks`.
- **Build cost.** The GPUI app now links `keitora-tasks` (rusqlite bundled). Perf harness checks
  startup/memory on the mock path; no change expected.

## Departures from the Tauri app (recorded)
- `current_project` names the project by its **registry key** (as `list_projects` and the mock do);
  Tauri's `current_project` uses the resolved name.
- Active-project resolution is registry-only (no `$KEITORA_PROJECT`, no cwd match).

## Refine cycle 1 — binding revisions (supersede the text above where they differ)

A read-only fact-check + adversarial agent reviewed the proposal against the code: 4 facts wrong, 6
risks, 6 gaps. All are folded in:

- **R1. No process env.** Setting `KEITORA_HOME` in the app makes the isolated herdr guards
  (`gpui/terminal/src/isolated/guards.rs`, `terminal/src/herdr.rs` `keitora_home`) take the *sandbox*
  as the live home, so they'd watch the wrong server. The app sets nothing; RealBackend uses explicit
  paths only; `OsOpener` passes `KEITORA_HOME`/`KEITORA_CONFIG_HOME` to the shells it spawns.
- **R2. Explicit-path core forms** (the claim "every read goes through `Home.registry`" was not true
  of today's core): add `worktrees::worktrees_in_with(&UserConfig, …)` (resolution reads the
  registry's `default_cli`), `registry::remove_project_at(registry, key)` (takes the write lock around
  `keitora-tasks`' unlocked `_at` remover), `open::resolve_worktree_dir_in(&UserConfig, …)`, and a
  public `open::spawn_shell_with(dir, envs)`. RealBackend calls only these forms.
- **R3. Typed errors.** RealBackend pre-checks keys (load, no lock) → `NotFound`, and permutations →
  `Invalid`, then calls the core writer (which takes the lock itself). Never hold `write_lock` across a
  writer (not reentrant).
- **R4. Guard by content, not just location.** `Sandbox::open` requires the marker, canonicalizes
  (8.3 names, junctions), refuses overlap with every live home (`%USERPROFILE%\.keitora`,
  `%USERPROFILE%\.herdr`, the OS config dir's `keitora`, and any pre-set `KEITORA_HOME` /
  `KEITORA_CONFIG_HOME`), **and** checks that every registry entry, effective `db_path`, worktrees root
  and resolved worktree path lies under the sandbox (a project without `worktrees_dir` would resolve
  under the real `~/.keitora/<name>`).
- **R5. Live-home opt-in needs two keys:** `--live-home` **and** `KEITORA_GPUI_LIVE_HOME=signed-off`
  in the environment. Documented in the CLI usage; agents never set it.
- **R6. Sandbox state file.** Real runs keep the rail's state file inside the sandbox
  (`<sandbox>/gpui-state.json`), never `%LOCALAPPDATA%\keitora-gpui-poc\state.json`.
- **R7. Reset is the binary's job**, only on a directory holding the marker, via
  `std::fs::remove_dir_all` (doesn't follow junctions); the script never deletes.
- **R8. Worker.** Holds only `Weak` back-references; each job runs under `catch_unwind`; a dead worker
  answers `Unavailable` (cancelled oneshot), never hangs; the thread is detached, not joined, on drop;
  the bridge re-reads **inline on the worker** (never through the async API, which would queue behind
  itself). Skeleton reads answer immediately without the worker.
- **R9. Element-wise mapping.** Rows are mapped one by one (overview sessions too), so a bad row is
  dropped with a log line instead of failing the read.
- **R10. Hermetic git.** The sandbox builder runs `git` with `GIT_CONFIG_GLOBAL` = an empty file,
  `GIT_CONFIG_NOSYSTEM=1`, `-c user.name=Keitora -c user.email=sandbox@example.com
  -c commit.gpgsign=false`, `init -b main`.
- **R11. Sandbox facts.** A committed `[tasks] worktrees` list must name the main worktree (the root
  folder's name) — only `scaffold` adds it; a name-only entry resolves to `<worktrees_root>/<name>`, so
  a configured worktree with no folder is `missing`. `db_path`/`worktrees_dir` are **relative** (joined
  to the root), so the sandbox can move. The sandbox registry pins `default_cli = "claude"`.
- **R12. Contract world:** one project's resolved name differs from its key; the main worktree is
  named after its folder; no raw `root`/`db_path` comparisons.
- **R13. Mock emits corrected:** set active → `ProjectChanged`, `WorktreesChanged`, `SessionsChanged`
  (cold ticks 0); reorder failure → `Invalid`, no event; removal of a non-active project →
  `ProjectsReordered` only. The skeleton contract calls with valid arguments (the mock's
  `drives_list` returns `NotFound` for an unknown project).
- **R14. Clock:** real runs use `SystemClock`.
- **R15. Bridge:** a failed re-read never emits `ProjectChanged(None)` by mistake — it's skipped and
  logged.
- **R16. More departures** (recorded): activating a project does not install hooks, run the repair
  pass or restart watchers (Tauri's `activate_resolved`); terminate flags are not read (they live in
  the Tauri app's herdr store; #113/#103 bring them).
- **R17. GLOSSARY:** "Sandbox home" no longer claims its own herdr server (the app's isolated server
  is separate, its home chosen by the guards); add "Backend contract suite".

### Open questions — decided
1. **`gpui/backend-real`** — keeps the mock and UI tests free of rusqlite (ADR 0001 "UI tests stay on
   the mock", P5, P8 build cost); the contract module stays in `keitora-ui-backend` behind `contract`.
2. **Removal emits `ProjectsReordered(keys)`** always (re-reads only the list), plus
   `ProjectChanged` + `WorktreesChanged` when the active project was removed.
3. **Removing the active project follows the Tauri app** (P1 parity, P5 no drift): `active` is cleared,
   `current_project` → `None`, `ProjectChanged(None)`. **The mock is aligned now** (it fell back to the
   first project) and contracted.
4. **`--screenshot` with `--backend real`: allowed with a sandbox only**, refused with `--live-home`
   (screenshots get shared; placeholder names rule).
5. **One worker thread** (ordered writes, no idle cost, P8); skeleton reads answer inline. Revisit a
   pool at #113.

## Refine cycle 2 — tightening (binding)

A second read-only review checked R1–R17 against the code. Verdict: no further material change; these
tighten the stages:

- **C1. Allowed core forms, enforced.** RealBackend may call only explicit forms
  (`project_summaries`, `project_overviews`, `active_summary`, `worktrees_in_with`, `set_active_at`,
  `reorder_projects_at`, `remove_project_at`, `resolved_project_name`, `resolve_worktree_dir_in`,
  `spawn_shell_with`, `effective_config`, `UserConfig::load_from`). `gpui/backend-real/clippy.toml`
  bans the global ones via `disallowed-methods` (`UserConfig::{load,update,save}`,
  `user_config_path`, `resolve_active`, `Config::resolved_worktrees`, and the core wrappers
  `list_projects`, `current_project`, `projects_overview`, `worktrees::worktrees`,
  `registry::{remove_project,reorder_projects,set_active,onboard}`, `open::resolve_worktree_dir`).
- **C2. No isolated panes yet.** Isolated herdr panes build their env from the app's own env, so a pane
  would see the live homes. Until #103 passes the sandbox homes to the server's panes as data,
  `--backend real` accepts **`--terminals mock` only**.
- **C3. Guard per path.** Every checked path must be absolute and is canonicalized (the nearest
  existing ancestor for paths that don't exist yet), so a junction to a live repo fails. Checked:
  registry entry roots, effective `db_path`, worktrees root, every resolved worktree path, and the
  per-machine overrides through their effective result. Non-project registry paths (`[claude] path`,
  `[pty] herdr_bin`, provider/`[cli]` paths) must be absent or inside the sandbox.
  `%LOCALAPPDATA%\keitora-gpui-poc` joins the refused homes.
- **C4. Re-check on every load.** A sandbox shell can register a real repo, or a checkout can change a
  committed `keitora.toml`; so the worker filters every registry it loads through the same content
  check and drops offending entries with a log line.
- **C5. No active project.** Contracted for both backends (registry with no `active`: list flags
  nothing, `current_project` is `None`, `worktrees` untagged and empty), plus a store test. The rail
  has no onboarding view; it shows the groups with none active.
- **C6. Stale or broken active.** `current_project` is `Ok(None)` when `active` names no entry or its
  config fails to resolve (as Tauri's `resolve_active` failure does); contracted.
- **C7. Lock traps** written into the worker: `remove_project_at` wraps the *unlocked*
  `keitora-tasks` remover; nothing emits from inside an `update_at` closure.

## Quality pass (code review high + simplify) — outcome

**Code review (3 important, 7 nits; all fixed, each with a test where it is logic):**
- Reorder compared against every registry key; a project whose config won't load is not listed, so the
  rail could never send a full permutation. Now compared against the listed projects.
- A sandbox shell inherited the app's `HERDR_*` connection and pane identity (`KEITORA_PANE`,
  `KEITORA_PROJECT`): now removed (`opener::server_vars`, `spawn_shell_with`'s remove list).
  `HERDR_HOME` joins the live homes; the sandbox shell is refused on macOS (Terminal.app gets no env).
- `gpui-sandbox` / `Sandbox::create` checked live-home overlap only at open: now before writing.
- A failed build left an unmarked, undeletable folder: now removed.
- `--live-home` shared the mock runs' state file: it gets `state-live.json`.
- Dropped registry entries were logged on every read: now when the set changes.
- Removing the active project emits the full reseed; the contract asserts `WorktreesChanged` and
  `SessionsChanged` too.
- A sandbox shell's own `KEITORA_HOME`/`KEITORA_CONFIG_HOME` read as live homes: homes inside a
  marked sandbox are not live.
- Docs: a sandbox can't be moved (the registry names repos absolutely); GLOSSARY says terminals are
  mock-only for now.

**Simplify (4 angles):** applied `ProjectConfig::referenced_paths` in `keitora-tasks` (the guard checks
one list), reuse of `strip_extended_prefix_str` (fixes a `\?\UNC…` prefix test), one `guard` for open
and reset, the core `lock` helper, message constants. Skipped: a registry cache (milliseconds today;
revisit at #113 when real reads poll), sharing `gpui/terminal`'s opener (would pull GPUI into the
backend), merging `LiveHomes` with the isolated guards' `LivePaths` (different shapes), a shared
subscriber hub (the mock batches events), a typed core-event enum and a `Home` context through the
whole core (wider than this slice; recorded as follow-ups).
