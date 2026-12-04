# #0179 GPUI live home: task writes behind a separate sign-off

## Problem

The preview on the user's real projects (the live home, #0167) read every task DB but wrote
none: every board write was refused off a sandbox. Claiming, finishing, creating, editing,
releasing, deleting and dispatching tasks there needed the user's own Keitora.

## Sign-off: a second permission, sibling of #0170's

"Let the preview edit tasks" is built as a sibling of #0170's "Let the preview add projects
and worktrees", sharing its pieces rather than copying them:

- **Proof:** `LiveTasksSignoff` beside `RegistryWriteSignoff` in `gpui/model/src/signoff.rs`,
  the same shape (`from_process(live)`, `from_opt_in(live, stored)`, `for_tests`), its key
  `LIVE_TASKS_ENV = KEITORA_GPUI_LIVE_TASKS` beside `LIVE_EDIT_ENV`. Panes never inherit it
  (the server drops every `KEITORA_*`). The `signoff_sites` scan pins both pairs to `launch.rs`.
- **Launch:** one `launch::permissions(live, signed_by_env, opt_ins, env)` gives both, each on
  the sign-off's own route (its key beside the environment's sign-off; its opt-in beside the
  Settings one). `choose_live_projects` takes `LiveOptIns { real, edit, tasks }`; the home
  carries `LivePermissions { registry_write, tasks }` (`real.rs`), and `Home::live_tasks`
  answers only on a real-projects home.
- **App:** `preview.json` key `edit_tasks` beside `edit_projects`; `real_projects::save_real`
  clears both when real projects go off; `real_projects::opt_ins` reads both for a run that
  took the real-projects opt-in. The Preview section adds `Which::Tasks` to #0170's switch
  enum: same toggle (confirm on, store off at once), same enable rule (`!usable || !on`), same
  reload-after-save.

Without it the live home stays read only. Refusals (`tasks.rs`): real projects without the
permission get `LIVE_TASKS_REFUSAL`, worded as #0170's ("…needs your permission: turn on "Let
the preview edit tasks" in Settings, then restart the preview"); any other live home keeps
"task changes need a sandbox: this home is the user's own".

## Safe DB open (`crates/keitora-tasks/src/existing.rs`)

`SqliteBackend::open_existing` / `LocalStore::open_existing`:

- opens only a file that is already there (`SQLITE_OPEN_READ_WRITE`, no `CREATE`): no file,
  no parent folder;
- sets only connection-scoped pragmas (`foreign_keys`, busy timeout); never `journal_mode`
  (a DB the Tauri app made is already WAL; a rollback-journal one stays so);
- runs no `init_schema`, migration or rebuild;
- refuses unless the DB's schema version is exactly this build's, naming both.

A task DB has no version number (`user_version` is unused; `init_schema` is additive), so the
version is a fingerprint (FNV-1a, 16 hex digits) of what `init_schema` shapes: each table's
columns (name, upper-cased type, NOT NULL, PK; sorted, so a migrated column matches a fresh
one), whether each CHECK-rebuilt table has the current CHECK (`CHECK_MARKERS`, now shared
with `init_schema`), and index and trigger names. Column defaults are left out so a long-lived
migrated DB reads as current. The expected version is computed once from `init_schema` on an
in-memory DB.

The sandbox path keeps `SqliteBackend::open` / `LocalStore::open` exactly as before.
`write_db` (pure) picks: sandbox (checked inside) / live (signed-off real projects) / refusal.

## Live dispatch

`pane_io` widened, narrowly. A line is typed only into a live binding (a pane this backend's
own server created; the server's ownership check refuses any other), and:

- sandbox: unchanged (the vetted per-CLI fake);
- real projects **with** the tasks sign-off: the pane's foreground process list (other than
  its shell) has an image named exactly the worktree's registry CLI (`claude.exe`,
  `codex.exe`, `agy.exe`, case aside) — `runs_agent_cli`;
- live smoke, or real projects without the sign-off: never.

So never a bare shell (`cmd.exe`, an empty list, `node.exe`, `claude-helper.exe`), never the
user's Tauri Keitora's herdr (the host is the preview's own `live-herdr` server), never a
pane the preview didn't create.

Gate (`live_dispatch_gate`): real projects' hook rows are never confirmed by a server (always
`stale`), so staleness is ignored there; instead the preview's pane must run the agent CLI
(`State::pane_runs_agent`), else `Gate::NoAgent` (queued; a CLI request is refused "no agent
runs in its shell"). The row must still read present, `idle`, not settling, as #0172's rule.

CLI dispatch requests on real projects: served only with the sign-off (same gate as board
writes), and only fresh (< 10 min) requests for the preview's own lanes
(`takes_live_request`); the rest stay pending for the user's Keitora, which owns the DB and
its expiry. A store with nothing to take is never opened writable.

Known limits: hook rows carry no pid, so an idle row written by an earlier agent in that
worktree can read idle before a newly started agent's first hook; the process check still
requires an agent in the preview's pane. An agent started through an interpreter shim
(`node.exe`) is not recognised and its lane queues.

## UI

`Backend::tasks_writable` (default true; the real backend: sandbox, or signed-off real
projects; the mock has `set_tasks_read_only`). A read-only board: "read only" chip instead of
"+ New", cards with no claim, release, `Dispatch ↵`, caret or drag (a ready card shows
queued), the inspector's actions replaced by a note, and every action method refusing
itself. Button wording is unchanged from the React app.

## Tests

- keitora-tasks `existing`: missing DB not created (no file, no folder); a newer and an older
  schema refused, the file byte-identical and nothing left beside it, no migration run; a
  migrated DB reads as current; a current DB takes a write and keeps its journal mode (and a
  WAL one stays WAL).
- backend-real: `write_db`, `live_dispatch_gate`, `takes_live_request`, `runs_agent_cli`,
  `image_is_binary`, each permission on the sign-off's route (`permissions`) and the home; a real-projects
  rig over the fake host: every write refused without the sign-off (DB untouched), writes
  landing with it, a missing DB refused and not created, bare shell / other programs queue,
  an idle agent gets the line, a busy one queues, requests served only signed off and only
  for the preview's lanes.
- Gated (`KEITORA_TEST_HERDR_BIN`): `live_dispatch_gated` runs the pinned keitora-herdr as
  the preview's live shell server over a live-home-shaped temp home (fake live machine for
  the gate; no inherited `HERDR_*`; temp `KEITORA_HOME`/`KEITORA_CONFIG_HOME`): a bare cmd
  shell is not typed into; after our own fake is started in it as `claude.exe`, the dispatch
  line reaches its input; the server's Job empties on stop.
- app: `opt_ins` reads each permission only beside real projects, `save_real` clears both,
  the section reads stray permissions as off, the confirm wording; a read-only board offers
  nothing.

## Deferred to #193

Real-CLI transfer, switch agent and agent update on the live home: untouched (their flows
still refuse off a sandbox via `FlowGuard::require_sandbox`).
