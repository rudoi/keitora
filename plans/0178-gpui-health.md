# #178 — Health monitor on the GPUI real backend

`health_list` on `gpui/backend-real` always answered empty, so Settings → Health always
read "no issues" and the rail badges never showed. This ports the desktop app's health
monitor (`src-tauri/src/health/`) onto the real backend.

## What moved where

The pure parts now live in `keitora-core` and both apps call them. The desktop app's
behaviour is unchanged: its tests moved with the code and still pass.

| From (src-tauri) | To (keitora-core) |
|---|---|
| `health/mod.rs`: checks, check ids, severities, wording, thresholds, `evaluate` | `health/mod.rs` |
| `health/reconcile.rs`: `Reconciler` (first/last seen, two-miss and instant clears, episodes, remedy rate limit, prune, resync) | `health/reconcile.rs` |
| `health/tests.rs` | `health/tests.rs` |
| `health/commands.rs` `HealthFinding` | `health::HealthFinding` (re-exported by `commands.rs`) |
| `health/driver.rs` `FindingSink` + the lease rewrite (`sync_lease`) | `health::FindingSink`, `health::FindingsOutlet` |
| `engine` `KeyHealth`, `HookEvidence`, `TurnHealth`, `CompletionNote`, `TurnKind`, `UNKNOWN_FINDING_AFTER`; `watchers` `WatcherKind`, `RestartWhy`, `RESTART_WINDOW_MS` | `health/inputs.rs` (re-exported where they were) |
| `hooks.rs` hook facts (`HookFacts`, `LaunchRecord`, `ClaudeSettings`, `FactsPaths`, `SharedFactsFiles`, `hook_facts_in`) | `hooks/facts.rs`; the host passes its last-launch record. The desktop app keeps a wrapper with its old signature |

The desktop-only parts stay in src-tauri: the driver (gathering from the session engine
and the pipeline, dirty marks, the PATH version probe, remedies) and the Tauri commands.

## The GPUI side

`gpui/backend-real/src/health.rs` holds `HealthMonitor`, the findings source:

- **When it runs.** It runs on the poll tick, after the drive requests and the CLI
  dispatch requests and before the status pass. Like the other steps it catches its own
  panic. It evaluates every 30 s, the desktop cadence. Hook facts are re-read every
  5 min, and 5 s after a repair.
- **What it gathers, for every registered project:**
  - the oldest pending drive request (`pending_in`), and whether a pass has seen it;
  - the last pass, stamped when a sandbox serve of that project ends;
  - the hook rows (`sessions_list`) and the driven worktrees (`drives_list`);
  - per resolved worktree: its folder, its provider, and its hook facts
    (`hook_facts_in`) with no launch record;
  - the status-file lease.

  It reads through the backend's own read-only store handles and never opens a DB
  writable.
- **Where it reads the hook facts.** On a sandbox: its own Keitora home's hook log and
  its user home's Codex and Antigravity files. The app's exe isn't passed, because a
  sandbox's hooks never use the app's CLI. On live data: the user home of the home's
  tools, i.e. `.keitora/logs/hooks.log`, Codex's home as the settings resolve it, and
  Antigravity's file with its config-dir override.
- **Where the findings go.** It reconciles with the shared `Reconciler`. On a sandbox it
  writes the findings to the sandbox's status file through `StatusLink`, which implements
  `FindingSink`; dropping the link clears them. It keeps the list for `health_list` and
  sends `HealthChanged` when the list changes. The first evaluation sends no event: it
  runs on the backend's worker ahead of the window's first read, and `health_list` runs
  on the worker too, so it never overtakes that evaluation.
- **Where it is off.** It runs on every home except the live smoke's single lane, whose
  reads are redirected to an inert DB.

### Checks that run here

`status_writer` (sandbox only: the status-file lease), `pipeline_stalled`,
`unconfigured_sessions`, `hooks_missing`, `codex_project_untrusted`, `agy_plumbing`,
`worktree_identity`.

### Deferred

These needed inputs the preview didn't have, so their inputs stayed empty and they never
fired. #211 (and the managed CLI refresh task, for `version_skew`) gave each one its input,
except the watcher checks:

| Check | Missing input | Now |
|---|---|---|
| `hooks_vs_herdr`, `herdr_unknown` | the session engine's views and per-key facts: herdr's agent status, present/unknown since, change counter and settle fields | done by #211: the turn tracker's views and key facts, stale as the status file publishes them (installed Keitora, real projects) |
| `herdr_link` | the engine's link state to herdr | done by #211: the link the status file publishes (installed Keitora, real projects, lease Owned) |
| `completion_without_stop`, `turn_start_not_observed` | the engine's turn tracker (completions, no-activity stalls) | done by #211: the turn tracker's memory (installed Keitora, real projects) |
| `agent_start_refused` | launch records: the preview keeps no record of its launches. The hook facts' launch-based parts (trust bypass, hook version, pane marker) drop out for the same reason | done by #211: live-lane launch records (both builds) |
| `watcher_restarted`, `watcher_silent` | a watcher supervisor: the preview polls and has no watchers | still deferred: no watchers |
| `version_skew` | the desktop app's bundled CLI and managed PATH copy. The check is shared, but the preview doesn't probe PATH | done by the managed CLI refresh task: probed and refreshed in the build owning the managed copy, on real projects |

## Repair-to-permission mapping

The gate (`health::decide`) runs before the reconciler. A refused repair is dropped, and
the finding says why: its message ends with `(not repaired: <why>)` and its detail carries
`unrepaired`. The desktop app has no wording for an unrepaired finding.

| Repair | Sandbox | Real projects (`--live`, "Use my real projects") | Plain live home |
|---|---|---|---|
| reinstall hooks (`hooks_missing`) | yes | the shown project's worktrees only, under the hook writer's own `Home::hook_policy` (`HookPolicy::RealProjects`); other projects refused: *the preview fills hooks only in the project it shows* | refused: *the preview leaves real projects as they are* |
| re-assert agy hooks (`agy_plumbing`) | yes (the sandbox's own Antigravity files) | as reinstalling hooks: the same fill under the same policy | refused |
| request a pass (`pipeline_stalled`) | yes (serves that project's drive requests) | refused: *the preview serves drive requests only in a sandbox* | refused |
| refresh the managed CLI (`version_skew`) | refused: *the preview never changes the keitora on PATH* (never arises) | yes in the build owning the managed copy (the managed CLI refresh task); refused otherwise | refused |

Why the hook repairs use the hook policy rather than a `LivePermissions` switch: they
write the files the preview's hook writer already writes on real projects. That is the
same per-worktree `.claude/settings.local.json` and `.codex/hooks.json`, plus the global
Antigravity entry for agy worktrees. They go through the same `fill_worktree_hooks` gap
fill, with the same binary sources and the same scope (the shown project). The policy
`Arc` is shared between the writer and the monitor, and no new grant is minted. Neither
permission matches any other repair:

- `registry_write` ("projects and settings") writes the registry and project settings,
  which no repair touches.
- `tasks` lets the preview change tasks. But a pass serves drive requests, and the
  preview's flow guard refuses that on live data with or without the permission.

So those repairs are refused.

## The seam for #195

`HealthMonitor` doesn't know about `health_list`. It takes:

- any `FindingSink` (only the lease holder writes; a fresh holder rewrites the table
  through `FindingsOutlet`);
- a `RepairHome`;
- the shared hook policy.

It hands out its list (`HealthMonitor::list`). #183's status pass publishes presence
through `StatusLink`, and the monitor writes findings through the same link. The poll runs
the health pass just before the status pass, so a status file gets each tick's findings
along with its presence.

For #195 (real-projects status), the real-projects home starts its own status link and
passes it to the monitor as the sink. The poll wiring stays as it is. `build` already
gives the monitor whatever status link the home has.
