# 0195 — GPUI: publish status.db on real projects (scope A′)

## Goal and scope (decided with the orchestrator after the adversarial review)

Only the installed Keitora's own build (main identity) writes the user's `status.db` on real
projects. After the cutover it replaces the Tauri app (same exe and install), so the two
never run together. The preview stays read-only.

It publishes presence (`app_projects`) and the health findings. It writes no session rows
and no snapshot, so the file reads NotReady, and the CLI's `wait`, `gate` and `task watch`
keep their hook fallback. That is correct until turns are recorded. What the CLI gains:
`keitora status` names the app, and a timed-out request gets the real reason.

Split off:
- **Turn recording** is #223 (ren): the derive move into core, the `agent list` read and the
  hook evidence.
- **Session views** are a later task, blocked on #223 and this one. The review showed that
  session views without turns make `wait` hang: GPUI's sends already carry a `delivery_id`,
  so a Fresh view skips the hook reply. Fresh rows would also read unseen worktrees as
  `offline`.
- **Dropped:** a shared-core yield rule for a preview writer. An installed Tauri neither
  yields nor stops serving on standby.

## Design

1. **Never delete the user's file.**
   - `StatusWriter::open_or_standby(path, now)`: a corrupt or other-schema file is never
     removed. It answers `WriterOpen::Unusable(reason)`, or `Held` while a writer still
     heartbeats there. A missing file is created.
   - `StatusPublisher::{start_with, open_with}` take an `OpenMode` (`Recreate`, as today;
     `NeverDelete`). `Unusable` reads as `Closed` and is retried on every beat.
2. **Lease generation.**
   - `StatusPublisher::generation()` counts the leases this instance has taken.
     `PresenceSink` and `FindingSink` gain `generation()` (default 0).
   - `PresenceBook` forgets its rows, and `FindingsOutlet` rewrites the table, when it
     changes. So a lease lost and taken back between two passes rewrites everything (the gap
     recorded in 0183).
3. **The grant.**
   - `Home::status_target()` replaces `status_db()`: `Sandbox(path)`, or
     `RealProjects(path, StatusGrant)`.
   - `RealProjects` only on the installed build (`IS_MAIN`), on a real-projects home that
     serves the user's requests (live drive or live tasks), with the user's `status.db` path.
   - `StatusGrant` isn't `Clone` and is minted only there. `status_target_as(main)` is the
     testable form.
4. **The link** opens `RealProjects` with `NeverDelete`. Its presence rows mark `open` only for
   projects with a lane (`Home::lane_projects`). It exposes `instance_id()` and passes the
   generation through its `FindingSink` impl.
5. **Its own lease isn't another app.**
   - `keitora_tasks::no_live_writer_except(path, now, own)`. `Home` holds the link's instance
     id (`set_status_owner`, set as the link starts, before the poller runs), and
     `no_app_running` passes it.
   - With the lease ours, serving goes on. Under another app's, it stops, as today.
6. **Hole 4, corrected.** Taking a stale lease already clears the old writer's session rows
   (an empty publish). That's tested in keitora-tasks, and noted rather than changed: those
   rows were the old writer's view.

## Not changed

- **Turns, session views and the `agent list` read** (#223, then the views task).
- **The sandbox link** behaves exactly as before (`Recreate`).
- **A crashed Tauri's `app_projects` rows** stay until it returns. The new holder's book
  writes its own projects.

## Verify

- **keitora-tasks:** `open_or_standby` never deletes (garbage, other schema, live writer,
  missing file); a stale takeover clears sessions; `no_live_writer_except`.
- **keitora-core:**
  - `NeverDelete` leaves an unusable file alone and takes the lease once it's usable;
  - a lease taken back is a new generation and rewrites presence;
  - `FindingsOutlet` rewrites on a new generation.
- **backend-real**, on the live-shaped rig (a temp `status.db`):
  - the installed build publishes (writer instance, presence with `open` per lane) and the
    preview doesn't;
  - its own lease keeps serving open, another app's closes it;
  - no permission means no target;
  - a garbage user file is never deleted.
- **Validation:** gated clippy (the workspace, plus the gpui feature sets), both cross-checks,
  the touched crates' tests, and the full suite once at land prep.

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A regained lease no longer forgets which rows to delete** (code review). The book
  rewrites every row on a new generation but keeps its keys, so a project that left the
  registry meanwhile is still deleted. Tested.
- **The owner id is a resettable cell** (`Mutex<Option<String>>`), so a later link's id
  replaces an earlier one (code review).
- **An unusable user file is reported once per reason**, not on every beat. Its schema
  version is read from the header alone first, so it isn't integrity-checked on every retry
  (code review, simplify).
- **`open_or_recreate` and `open_or_standby` share one helper** (`open_unless_unusable`),
  and `no_live_writer` takes the owner directly (simplify, reuse). Its old one-argument form
  had only test callers.
- **`StatusGrant` is gone** (simplify). It was minted and dropped unchecked. The target is
  `pub(crate)` and built only by `Home::status_target`, which now uses
  `types_into_live_shells`.
- **The lanes come from one helper** (`real_lanes`, `has_lane`), with no set built per pass.
  The `lanes_pending` doc is back on its function.
- **A pass that can't write reads nothing** (simplify, efficiency). Standing by or closed, it
  returns before loading the registry and the task DBs.
- **`FindingsOutlet` keeps one field** (`held: Option<u64>`) for the lease and its
  generation.

Noted, not changed:
- **Our own row is "ours" even when stale** (code review). The old rule already reads any
  stale row as no app, so requiring freshness changes nothing.
- **`open` marks a project with a lane, whatever the permission** (code review). With drive
  but not tasks, a dispatch timeout reads "not examined". That's documented on the row, and
  the CLI's text is still true.
- **Keep the own-lease check on the file, not on the link's in-memory lease** (altitude).
  The file is the truth; the in-memory lease can lag a takeover by up to a heartbeat.
- **Keep the generation resync in the sinks, not the publisher** (altitude). The publisher
  would have to store the presence rows and the findings set; there are only two sinks.
- **Keep `start`/`start_with` and `open`/`open_with`.** Merging them touches about 15 call
  sites for one setting.

## Land prep (on gpui-poc bcc50465)

- **Rebase:** onto bcc50465, with no conflicts.
- **Green:** fmt, workspace clippy, keitora-gpui clippy (`perf,screenshot`), keitora-gpui
  clippy (`main-identity`), and the full workspace tests (49 suites, including src-tauri over
  the shared core changes).
- **The macOS and Linux cross-checks are red on trunk itself.** backend-real's test build
  has dead code off Windows, in files this change doesn't touch:
  - `sessions/launcher.rs` (`Tree`);
  - `sessions/tests.rs` (`switch_lane`);
  - `flows/fakes.rs` (`handed`, and the fields `call`/`exe`/`env`/`scratch`/
    `registry_write`/`codex_home`).
  Reported.
