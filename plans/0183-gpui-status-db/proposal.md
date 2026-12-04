# 0183 — The GPUI app publishes status.db beside the Tauri app

Task #183, a cutover item. It blocks #190.
- Branch: `llm/andrew/keitora/0183-gpui-status-db`, from `gpui-poc` `a3115cbf`.

## What status.db is to the CLI

`crates/keitora-tasks/src/status_store.rs` is Keitora's machine-wide status file,
`<KEITORA_HOME>/status.db`.
- **One writer holds a lease:** the `writer` row with an `instance_id`, heartbeat every 5 s, stale after
  15 s.
- **The holder publishes:**
  - per-worktree session views (`sessions`);
  - one `app_projects` row per registered project (`open`, watcher state, pending requests);
  - health `findings`.
- **What the CLI reads from it:**
  - `status` shows whether an app runs.
  - The drive gate, `task watch` and `drives` use the views only when Fresh.
  - `wait` and the request and dispatch timeouts use freshness and `app_projects` to say why nothing
    picked a request up.

Holding the lease tells the CLI more than "an app is alive". When the views are Fresh with an agent
present, `wait` expects the holder to record turns (`drive.rs:1740`). When an app is present, the
timeout diagnosis reads `app_projects` to say whether the project is open and its request watcher
runs. So the preview must publish only what it actually does.

What the GPUI app does today:
- **Sessions:** hook rows plus its own pane map, with no herdr `agent list`.
- **Live data:** plain shells only. It serves no drive or dispatch requests and records no turns.
- **Sandbox:** it serves dispatch requests, and refuses `send`, `reset`, `wake` and `swap`.

## Design

### D1. Extract the Tauri-free pieces into keitora-core

Move these as they are, with their tests:
- `StatusPublisher` (`src-tauri/src/engine/writer.rs`): the lease, the 5 s heartbeat, takeover and
  release;
- `HerdrLink`;
- the pure presence helpers (`presence_urgent` / `presence_touch`).

The Tauri app re-exports them, and its behaviour is unchanged.

### D2. What the preview publishes, by home (a policy, as with the hook writer)

| Home | Publishes |
|---|---|
| Mock, read-only `--live-home`, the smoke lane | nothing |
| Sandbox | to the sandbox's own `status.db` (`sb.keitora_home()`) |
| Real projects | to the user's `~/.keitora/status.db`, behind a grant only the real-projects home mints |

What it writes:
- **The writer row:** the version reads `preview-<version>`, so `keitora status` shows which app runs.
- **The herdr link:** from the preview's own terminal server, mapped as up, starting or down. The
  snapshot is the last pass.
- **Sessions:** the preview's own rows (hook rows plus its panes) as `StatusSession`s.
  - `agent` is `present` only where a hook row says an agent session runs.
  - Never `brokered` or escalated, and no sequences: the preview doesn't track those.
- **`app_projects`:** one row per registered project.
  - `open` for the project the preview shows.
  - The watcher is `running` only where the preview really serves requests (a sandbox's dispatch).
  - On real projects it is `stopped`, with `last_error` "the preview serves no requests on real
    projects". So a timed-out request says the watcher isn't running, not that nothing is there.
- **Findings:** cleared when it takes the lease, as the Tauri app's resync does. After that, none,
  until the preview has health findings (#178).
- **No turns.** The preview never delivers a drive request (it refuses `send`), so no delivery
  exists for `wait` to expect a recorded turn for.

### D3. Coexistence: the preview steps aside for the Tauri app

The lease is first-come, with no "someone is waiting" signal. If the preview held it, a Tauri app
starting later would stay on standby: it would publish nothing and record no turns.
- So the preview never tries for the lease while a Tauri Keitora runs for this user (its
  `keitora-app` process).
- It releases at its next beat when one starts.
- When a lease is held by another live instance, it stays on standby like any second writer.

### D4. Thread and lifetime

- The publisher runs on its own thread, like the hook writer: a pass every 2.5 s to 5 s from the
  backend's own reads (no extra registry reads beyond the poller's).
- It releases the lease when the backend drops (quit).
- The heartbeat stays on the moved publisher's thread.

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the code. They
showed that publishing on real projects gives the CLI wrong or less useful answers than no app at
all:
- **Timeouts:** the preview serves no requests there, so a timeout would say "open it in Keitora"
  or "its watcher … restarts on its own" instead of the correct "start Keitora, then retry". The
  dispatch diagnosis never reads the watcher state (`drive.rs:829-831`), and `last_error` is shown
  nowhere.
- **Fresh views:** when the views are Fresh, a worktree without a published row reads as offline.
  The drive gate then stops brokering its dialogs (`gate.rs:216-219`), and `task watch` loses its task.
- **The preview's rows add nothing.** They are the same hook rows the CLI already falls back to.

These revisions replace D2–D4 wherever they disagree.

- **R1. Never Fresh.**
  - The preview never sets `last_snapshot_at`, so its store always reads NotReady.
  - It writes no `sessions` rows.
  - So `session gate`, `task watch`, `drives` and `wait` behave exactly as with no app: they read hook
    rows.
- **R2. Sandbox only, for now.**
  - The preview publishes only to a sandbox's own `status.db` (`<root>/home/status.db`, from
    `Home::sandbox`), where it really serves dispatch and drive `read` requests.
  - **Real projects publish nothing in this task.** That waits until the preview serves requests and
    records turns there (#179 and #174), and is recorded as a follow-up.
  - The human's coexistence requirement holds trivially: the preview never writes the Tauri app's
    `status.db`.
- **R3. Accurate presence on the sandbox.** One `app_projects` row per sandbox project:
  - `open` and `open_reported_at` for the projects the poll serves;
  - `watcher_state` set to `running` (one of the schema's absent, starting, running or exited; "stopped"
    is rejected and would drop the lease);
  - `last_pass_at` and `last_pass_trigger` from the poll;
  - the real `pending_count` and `oldest_pending_at`.

  So `keitora status` shows the app as running with its version, and a request or dispatch timeout
  reports the real reason.
- **R4. Findings are untouched.** Nothing clears or writes them.
- **R5. No process-name check, and no step-aside rule.** A sandbox never shares a file with the Tauri
  app, and a name probe is wrong for other users, dev builds and zombies.
- **R6. The file.** `open_or_recreate` is used only on the sandbox's own file.
  - The real-home path is never resolved: `status_db_path` stays banned in backend-real.
  - `HerdrLink`: `up` while the sandbox's server answers, `down` otherwise. The store still reads
    NotReady (R1).
- **R7. The version** reads `<version>-preview`, so `status` prints `v0.1.0-preview`.
- **R8. Release on drop.** The publisher releases the lease when the backend drops, and deletes its
  `app_projects` rows. Nothing of the preview's survives in a file another writer takes over.
- **R9. Extraction.**
  - `StatusPublisher` and `HerdrLink` move to keitora-core.
  - The presence helpers (`presence_urgent` / `presence_touch`, in `pipeline.rs`) move with their tests
    and become `pub`.
  - `publish_presence` stays in Tauri; the preview builds its own rows.

## Tests (sandbox and temp paths only)

- **The moved tests,** unchanged.
- **The policy:** mock, read-only and smoke publish nothing; a sandbox writes only its own
  `status.db`; real projects only with the grant.
- **What a pass writes:** the writer row and its version, sessions from the preview's rows, the
  `app_projects` open and watcher fields, and findings cleared on acquire.
- **Coexistence:**
  - no acquire while a Tauri process is seen;
  - a release when one appears;
  - standby while another instance holds the lease.
- **CLI-facing:** with the preview publishing on a sandbox, `keitora status` (its `status::render` over
  the store) reports the app as running, and a dispatch timeout reports the right reason.

## Built

- **`keitora_core::status`**, moved unchanged from src-tauri with its tests:
  - `publisher`: `StatusPublisher`, `LeaseState`, the heartbeat;
  - `HerdrLink`;
  - `presence`: `presence_urgent` and `presence_touch`.
- **New in core:** a `PresenceBook` plus the `PresenceSink` trait, which `StatusPublisher` implements.
  It brings the published `app_projects` rows to exactly a given set: urgent changes at once, throttled
  columns with the heartbeat, deletes for projects that left, and `clear()` before a release. The
  desktop app's pipeline keeps its own loop; this is for #195 and the preview.
- **`gpui/backend-real/src/status.rs` `StatusLink`:**
  - `start(db)` takes the lease (version `<v>-preview`, link `unavailable`).
  - `pass(state, now)` publishes every sandbox project: open, watcher `running`, the last pass
    `sweep`, and real pending and oldest values from `drive_requests_pending`.
  - `Drop` clears its rows, then releases the lease.
  - It is started only by the production constructors, only for a sandbox home (`Home::status_db`,
    under `sb.keitora_home()`).
  - The poller runs `pass` after each tick's serving, through a weak reference.
  - `State::configs_by_key` gives each project's registry key.

## For #195 (real-projects publishing)

- **The live file:** `StatusPublisher::open` goes through `StatusWriter::open_or_recreate`, which
  deletes a file of another schema when no live holder has it. Before the publisher touches the
  user's `status.db`, #195 needs an open mode that never deletes (stand by on a mismatch).
- **The live data sources:**
  - presence rows from the live home's request serving (#174, #179);
  - session views only once turns are recorded;
  - `open` from the preview's shown projects.
- **The lease:** it only needs the policy `Home::status_db` to answer for the real-projects home,
  behind a grant, as the hook writer's does. `PresenceBook` and `StatusLink::pass` take the rows as
  they are.

## Quality pass

- **`/code-review high`:** two important findings and five nits. Six are taken.
  - **Lease loss:** after a lost and regained lease, the book went on sending touches, which only
    update rows that exist, so project rows stayed missing or stale.
    - `PresenceSink` gained `writing()`. `StatusPublisher` answers whether it holds the lease.
    - While the sink isn't writing, the book forgets its rows, so they are written whole once the
      lease is back.
  - **The pending count** now follows the desktop app's `pending_in`: the pending drive requests (one
    when an older table can't list them), plus the pending dispatch requests.
  - **A panicking pass** is contained and counted, like the dispatch serve beside it. The publisher
    locks with `locks::lock`, so a panic no longer poisons it.
  - **Diagnostics:** the publisher logs through `log`, which the GPUI app doesn't print, so the preview
    says on stderr when the lease is held elsewhere or the file can't be opened.
  - **The first pass** lands with the baseline tick: the link is set before that tick is queued.
  - **One book for both apps:** the desktop pipeline now uses the core `PresenceBook` and
    `PresenceSink`, and drops its own copy. It gains the lease-loss fix too, with the same writes
    otherwise; its tests pass.
  - **Skipped:** reusing read handles for the pending counts. It is a sandbox-only path over a few
    DBs every 2.5 s, and #195 will read through the live home's store handles anyway.
- **`/simplify`** (reuse, simplification, efficiency, altitude).
  - **Taken:**
    - **The pending read** both apps share is now `keitora_core::status::pending::{pending_in,
      DrivePending}`, with `count()` and `oldest_ms()`. The desktop pipeline re-exports it.
    - The preview reads through its backend's own `ReadStores` handles, not a new connection per tick.
    - The status tests share one fixture and one `proj` helper.
    - The book's test sink carries its own writing flag, with no wrapper sink.
  - **Skipped:**
    - **Handing the poll's registry read to the pass.** That is one more registry read per 2.5 s on a
      sandbox only, and it isn't worth the coupling.
    - **The Weak in the poller plus the backend's Arc.** That pairing is what makes the link's release
      run when the backend goes, not when a queued tick finishes.
    - **A re-acquire generation on the publisher** (a lease lost and regained between two publishes is
      not seen). This gap is recorded for #195: two clients today, and the next lease change is caught
      within one pass.
    - Cloning in `lease()`, and the pipeline's row `Vec`: noise.

## Land prep

- **Rebased** onto `gpui-poc` `717a692c`, which includes #170. The rebase conflicted in two import
  lines; both sides were kept.
- Every commit builds on its own.
- **Validation passed:**
  - `cargo fmt --check`;
  - the three clippy runs;
  - `cargo test --workspace`: 7046 passed, 0 failed, 17 ignored;
  - bins with the features: 1372 passed;
  - `yarn test`: 1480 passed;
  - the macOS and Linux cross-checks with clippy (`scripts/cross-check.ps1 -Target macos|linux
    -Clippy`).
- **Perf:** deferred to the orchestrator's quiet pass. The publisher runs on the poll's tick and on
  the sandbox only.
