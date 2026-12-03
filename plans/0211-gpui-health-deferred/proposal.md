# #211 — GPUI health: the deferred checks

Plan branch `llm/andrew/keitora/0211-gpui-health-deferred`, from gpui-poc 076a1c58. The build branches from a gpui-poc that
has #223 (drive turns) and #224 (session views) landed; see `stages/000-prompt.md`.

Paths: `be/` = `gpui/backend-real/src/`, `core/` = `crates/keitora-core/src/`, `tauri/` = `src-tauri/src/`. Line numbers are
at 076a1c58 unless a branch is named. `#223:` refs are on `llm/andrew/keitora/0223-gpui-drive-turns` (61b0e635).

## Goal

#178 (`plans/0178-gpui-health.md`) put the desktop app's health monitor on the GPUI real backend (`be/health.rs`) and left
seven checks with empty inputs, so they never fire. #211 gives each one its input, with Tauri parity: the same check
function in core, the same thresholds, wording, severities and clears. The checks:

`hooks_vs_herdr`, `herdr_unknown`, `herdr_link`, `completion_without_stop`, `turn_start_not_observed`,
`agent_start_refused`, `version_skew`.

The checks themselves are already shared (`core/health/mod.rs`); the work is gathering. No check is re-implemented in
backend-real.

## Scope

In:
1. **`version_skew`.** A PATH `keitora --version` probe off the poll worker, as Tauri's `VersionProbe`
   (`tauri/health/driver.rs:101`, `real_version` at `:425`), filling `HealthInputs.path_cli` (today `None`,
   `be/health.rs:385`). Report only: `refreshable` is always false.
2. **`agent_start_refused`, plus the launch record.** The preview keeps a per-lane `LaunchRecord`
   (`core/hooks/facts.rs:30`) for every live-lane launch, as Tauri's `note_launch` / `note_start_refused`
   (`tauri/hooks.rs:284`, `:291`; call sites `tauri/backend/herdr/mod.rs:1032`, `:1103`). The monitor passes it to
   `hook_facts_in` (today `None`, `be/health.rs:341`), so `HookFacts.last_launch` is set as in Tauri.
3. **`completion_without_stop`, `turn_start_not_observed`.** `WorktreeInputs.turns` (today `None`, `be/health.rs:365`) from
   #223's `TurnEngine::turn_health()`.
4. **`hooks_vs_herdr`, `herdr_unknown`.** `WorktreeInputs.view` and `.key` (today `None`, `be/health.rs:362-363`) from #223's
   `TurnEngine::views()` and its per-key `KeyMemory`; `WorktreeInputs.hook` (today `None`, `be/health.rs:364`) from core's
   `read_rows` (#223), which also replaces `hook_rows_and_driven` (`be/health.rs:435-454`).
5. **`herdr_link`.** `HealthInputs.link` (today `None`, `be/health.rs:383`) from the link state #224 publishes through
   `StatusLink`.
6. **Docs.** `be/health.rs`'s module docs (`:13-18`), `gpui/packaging/README.md`, and #178's deferred table.

Out:
- `watcher_restarted`, `watcher_silent`: the preview polls and has no watcher supervisor (#178's reason stands).
- Refreshing the managed CLI copy (`Remedy::RefreshCli`): the preview never writes the `keitora` on PATH
  (`be/health.rs:95-99`, `:282`).
- Transcript replies (#230). Until then the engine runs `NoTranscript` (Q3).
- Dirty-mark re-evaluation on a view change (Tauri's 2 s `DEBOUNCE`, `tauri/health/driver.rs:37`): the monitor keeps its
  30 s cadence (Q6).
- Any change to the shared checks' wording or thresholds in core.

## Per-check map

"Main/real" = the installed Keitora's build (`IS_MAIN`) on a real-projects home, where `Home::status_target()`
(`be/real.rs:206`) is `RealProjects` and #223 makes a `TurnEngine`. "Live lanes" = any live home whose lanes launch agents
(the LiveAgents permission under Preview, `LiveOptIns::all()` under Main).

| Check | Tauri definition | Input (`HealthInputs` field) | Input source | Where it runs |
|---|---|---|---|---|
| `version_skew` | `core/health/mod.rs:846`; probe `tauri/health/driver.rs:101-130`, `:425-456` | `path_cli: PathCli` | **trunk**: `LivePaths.on_path` / `shipped_cli()` (`be/hooks.rs:83-102`), `core::deps::binary_version` (`core/deps/mod.rs:308`), `exe_is_untrusted_for_bundled_cli`, `keitora_tasks::mirror_is_stale`; `default_link_path` moves from `tauri/cli_install.rs:11` to `core/hooks/cli_install.rs` | Main build, live homes. Off on sandbox and the Preview build (Q5) |
| `agent_start_refused` | `core/health/mod.rs:629` | `facts.last_launch: LaunchRecord` (`start_refused`, `at_ms`, `cli`); clears on `view.agent == present` with `key.present_since_ms >= at_ms` | **trunk / #184**: the launch path `be/sessions/mod.rs:1197` (`launch_steps`), `:1129` (`run_agent`), `:1178` (`gave_up`), `be/sessions/launch_error.rs:36`/`:56`; record type `core/hooks/facts.rs:30` | Live lanes (both builds). Off on sandbox (Q2). The presence clear needs views (main/real); elsewhere a later launch clears it |
| `completion_without_stop` | `core/health/mod.rs:415` | `turns.recent: Vec<CompletionNote>` | **#223**: `TurnEngine::turn_health()` in `be/flows/turns.rs` (ren adds it in the quality pass; `TurnMemory::health()`, `#223:core/status/turns.rs:409`) | Main/real only |
| `turn_start_not_observed` | `core/health/mod.rs:460` | `turns.no_activity`; pane id from `key.pane_id` else `view.pane_id` | **#223**: as above; pane id from `KeyMemory.view.pane_id` | Main/real only |
| `hooks_vs_herdr` | `core/health/mod.rs:366`; gate `:341-345` | `view` (`agent`, `herdr_status`, `agent_session`, `stale`), `key.present_since_ms`, `hook: HookEvidence`; link Up | **#223**: `TurnEngine::views()` → `View::to_status`, `KeyMemory.present_since_ms` (`#223:core/status/model.rs:226-239`), `read_rows` → `DbEvidence.rows` (`#223:core/status/model.rs:273`). **#224**: the stale rule (assumed, A4) | Main/real only |
| `herdr_unknown` | `core/health/mod.rs:803`; gate `:341-345` | `view.agent`, `view.herdr_status`, `key.unknown_since_ms`; link Up | **#223**: as above, `KeyMemory.unknown_since_ms`. **#224**: the stale rule | Main/real only |
| `herdr_link` | `core/health/mod.rs:775` | `link: LinkFacts { link, since_ms, last_snapshot_ms }` | **#224**: the link `StatusLink::pass` sets from the engine's `agents()` outcome (assumed, A2/A3) | Main/real only, while the lease is Owned |

Thresholds (all in core, unchanged): `HOOKS_SILENT_AFTER_MS` 30 s and `HOOK_WRITE_SLACK_MS` 60 s (`core/health/mod.rs:174`, `:178`);
`STALL_MEMORY_MS` 24 h (`:180`); `LINK_WARN_MS` 15 s, `LINK_ERROR_MS` 120 s (`:189-190`); `UNKNOWN_AFTER_MS` 30 s
(`:192`, `core/health/inputs.rs:9`); `DRIVE_STALL_NO_ACTIVITY_S` 30 s (`crates/keitora-tasks/src/drive.rs:184`); version probe
every 10 min with core's `VERSION_TIMEOUT` (`tauri/health/driver.rs:43`). Instant clears: `completion_without_stop`,
`turn_start_not_observed`, `herdr_link`, `herdr_unknown` (`core/health/mod.rs:150-157`); the others clear after two misses.
Remedies: only `version_skew` has one (`RefreshCli`), and the preview never offers it.

### What runs where, by home

| Home | Engine checks (turns, views, link) | `agent_start_refused` | `version_skew` |
|---|---|---|---|
| Sandbox | silent: no `TurnEngine` (a sandbox keeps the Stop hook fallback, #223) | silent: no record (Q2) | silent (Q5) |
| Preview build, live data | silent: no status target, so no `TurnEngine` and no link | fires on a refused live launch; a later launch clears it | silent (Q5) |
| Main build, real projects, lease Owned | all fire | fires; clears on presence or a later launch | fires |
| Main build, real projects, Standby (the user's other Keitora owns `status.db`) | silent: `TurnEngine` forgets on a lost lease, and `link` is `None` (A3). `status_writer` reports the standby | fires | fires |
| Live smoke's single lane | no monitor at all (`be/real.rs:2031`) | — | — |

This matches a Tauri instance with no engine: `evaluate` skips a `None` input. It is the default for Q1.

## Design notes

- **One gather, more inputs.** `HealthMonitor::gather` (`be/health.rs:306-388`) gains three feeds, handed to `tick` by the
  `Poller` each tick rather than owned by the monitor:
  - `engine: Option<&TurnEngine>`, the `Poller`'s `turns` (#223 `be/poll.rs`, `track_turns`);
  - `link: Option<LinkFacts>`, from the upgraded `StatusLink` (#224);
  - `launches: &dyn Fn(&SessionKey) -> Option<LaunchRecord>`, from `State::sessions()`.

  The poll order on #223 is serves → turn pass → health → status pass. So health reads this tick's views and turns, and the
  link from the previous tick's status pass. That lag is at most one poll (2.5 s), well under `LINK_WARN_MS`.
- **Keys.** The `TurnEngine` keys lanes by `SessionKey { project: pc.project.name, worktree }`. That is the same resolved
  name the monitor uses for `ProjectInputs.name`, so views, turns and launch records join on it directly.
- **Key health.** Tauri's `key_health()` (`tauri/engine/mod.rs:909-927`) maps `KeyMemory` to `KeyHealth`. The `TurnEngine`
  keeps `KeyMemory` in `Inner.memory` (`#223:be/flows/turns.rs:56-66`) but exposes only `views()`. #211 adds
  `TurnEngine::key_health() -> Vec<(SessionKey, KeyHealth)>`, the same mapping, unless ren adds it with `turn_health()`
  (A1).
- **Views as the checks read them.** `WorktreeInputs.view` is `View::to_status(&key)` with `stale` set by the same rule
  #224 publishes (A4). The monitor calls #224's helper and doesn't copy the rule, so the badge and `keitora status` never
  disagree on a row. A worktree with no hosted lane has no view (`None`), and `evaluate` skips it.
- **Hook evidence.** `read_rows(&rs.store)` through `state.stores.with` gives `DbEvidence { rows, drive }`. `rows` feeds
  `WorktreeInputs.hook` and `ProjectInputs.hook_rows` (worktree, `written_ms`); `drive.driven` feeds `driven`. That is one
  read per project per evaluation, replacing `sessions_list` + `drives_list`. It runs on every home: without a view the
  view checks don't run, and `unconfigured_sessions` reads the same rows as today.
- **Launch records** (`agent_start_refused`):
  - **Storage.** An in-memory map on `Sessions`, keyed by `SessionKey`; a restart forgets it, as in Tauri
    (`tauri/hooks.rs:277-303`). Read with `Sessions::last_launch(&SessionKey)`.
  - **When one is written.** Each live-lane attempt that reaches `run_agent` writes one. `trust_bypass` comes from the typed
    words (`AgentArgs::launch` adds Codex's bypass, `be/sessions/host.rs:91`). `env_names` are the keys of `pane_env()`
    (`be/sessions/mod.rs:925`), which carry `KEITORA_PANE` on real-projects panes (`be/launch.rs:452`).
    `claude_settings: NotApplicable`, since the preview fills `settings.local.json` before launch and passes no per-launch
    file. `hook_version: HOOK_VERSION`.
  - **What `start_refused` holds.** The preview types the agent into a shell pane and doesn't use herdr's `agent start`,
    so herdr returns no `agent_not_ready` code. The preview's refusal is its own give-up:
    - `Ran::NotSeen` → `never_ran`;
    - `Ran::Exited` with no fallback left → `exited_at_once`;
    - the update screen → `update_prompt`;
    - a server refusal of the run line (`run_agent` `Err`) → `run_refused`.

    A launch that comes up records `None`. The hooks-not-written refusal (`launch_error.rs:47`) runs nothing, so it writes
    no record (`hooks_missing` covers it). Q2 asks about these codes and the wording.
  - **Knock-on, which is Tauri parity.** Once a record exists, the launch-based parts of `hooks_missing`,
    `codex_project_untrusted` and `agy_plumbing` see it, as #178 noted they would. On a live Codex lane,
    `codex_project_untrusted` drops from warn to info after a bypassed launch, as in Tauri. Facts are re-read when the
    record's `at_ms` changes, as Tauri's cache does (`tauri/health/driver.rs:242-273`). `CachedFacts` gains `launch_at`.
  - **Folder trust.** Claude's folder-trust prompt doesn't refuse a preview launch: the process runs, so the launch
    succeeds. That case shows up as `hooks_vs_herdr` after 30 s (herdr sees the agent; no hook has written).
    `agent_start_refused`'s Claude hint never shows on the preview. That's acceptable: the hint is keyed to herdr's own code.
- **`version_skew` probe.**
  - **Lookup.** `PathCli` is built as `real_version` builds it:
    - `path` = `LivePaths.on_path`;
    - `version` = `binary_version(RealProc, path)`;
    - `bundled_version` from `shipped_cli()`, kept once found;
    - `dev_build` = `exe_is_untrusted_for_bundled_cli(path)`;
    - `managed_stale` against `default_link_path()`, moved into `core/hooks/cli_install.rs` with `tauri/cli_install.rs`
      re-exporting it.
  - **Report only.** `refreshable: false`, so the finding carries no remedy and reads exactly as Tauri's report-only
    variant, with no "(not repaired: …)" suffix. After the cutover the Tauri managed copy
    (`%LOCALAPPDATA%\keitora\bin\keitora.exe`) is no longer refreshed by anyone (`be/cli_notice.rs:8-10`). So
    `managed_stale` will warn for users who still have it on PATH. That is a true finding.
  - **Off the worker.** The probe runs on a spawned thread every `VERSION_EVERY` (10 min), and the monitor reads its last
    answer, as Tauri does. `HealthParts` gains `version: Arc<dyn Fn() -> Option<PathCli> + Send + Sync>` and
    `spawn`. Tests inject both, so no test runs a `keitora`.
- **Turns.** `TurnEngine::turn_health()` (ren, A1) feeds `WorktreeInputs.turns` per key. The engine is stepped earlier in
  the same `run_once`, so the notes are this tick's. Unjudged keys (a delivery from another app) carry no notes while the
  delivery is open (#223), and the checks stay silent for them, as in Tauri, which never sees another app's delivery.
- **No new remedies, no new writes.** The only new file reads are the store reads above. The probe runs the user's
  `keitora --version` (bounded, `HERDR_*` stripped by `version_spec`, `core/deps/mod.rs:300-305`). Nothing calls herdr:
  views and the link come from the engine's last pass.

## Dependencies and assumptions

**#223** (ren; in its quality pass, not landed). Confirmed by ren:
- `TurnEngine` (`be/flows/turns.rs`), owned by the `Poller` (`track_turns`), exists only when the status target is
  `RealProjects`, and is stepped before the health tick.
- `TurnEngine::views() -> (Vec<(SessionKey, View)>, i64)` and `TurnEngine::unjudged(&SessionKey) -> bool` are stable.
- ren adds `pub(crate) TurnEngine::turn_health() -> Vec<(SessionKey, TurnHealth)>` in the quality pass.
- `TurnMemory`, `TurnHealth`, `CompletionNote`, `read_rows`, `View` and `KeyMemory` moved verbatim into
  `keitora_core::status::{model, turns}`.
- The engine uses `NoTranscript` until #230: a herdr-only completion records `reply_source: "none"` with
  `transcript_miss: Some("no_provider_support")` (`#223:core/status/turns.rs:201-206`).
- A lost or new lease forgets all memory, so turn and key facts restart empty.

To confirm with ren:
- **A1.** Will ren also add `TurnEngine::key_health()` (Tauri's mapping from `KeyMemory`)? Default: #211 adds it beside
  `turn_health()`, in `be/flows/turns.rs`.
- **A1b.** The agent-list parser lives at `keitora_core::herdr_agents` on the branch (`#223:crates/keitora-core/src/herdr_agents.rs`),
  not `keitora_core::herdr::agents` as #223's proposal and tibs' note say. #211 doesn't import it directly; noted so the
  names line up.

**#224** (tibs; next, not started; no plan yet). As tibs described it:
- `StatusLink::pass` (`be/status.rs:86`), called by the poll with the engine's views in the same tick, writes session rows
  and decides which are stale. A row is stale when a configured worktree has no hosted lane, or its lane's open delivery is
  unjudged.
- The same pass sets the herdr link to `Up` and calls `set_last_snapshot(at_ms)` after `agents()` succeeds. If `agents()`
  fails, the link goes `Down` and every row goes stale. Nothing is written without the lease.
- The monitor's `FindingSink` stays that `StatusLink`.

Assumed shapes, all to confirm with tibs:
- **A2.** `StatusLink` keeps the link it published and exposes it:
  `pub(crate) fn link_facts(&self) -> Option<keitora_core::health::LinkFacts>`, with `since_ms` = when the link entered its
  value, `last_snapshot_ms` = the last successful `agents()` pass. `StatusPublisher` has setters only
  (`core/status/publisher.rs:292`, `:311`), so the link needs a copy kept on the link side. Default if #224 doesn't add it:
  #211 adds the getter, recording what `pass` sets.
- **A3.** `link_facts()` is `None` unless the lease is `Owned`. A standby publishes no link, the `TurnEngine` forgets, and
  `status_writer` reports the standby. It also returns `None` on a sandbox `StatusLink`, which still sets `Unavailable` at
  start (`be/status.rs:57`). Without this, `herdr_link` would fire on every sandbox after 15 s.
- **A3b.** How the link learns `agents()`' outcome: `agents()` is called inside `TurnEngine::pass`
  (`#223:be/flows/turns.rs:149-155`), which returns early on `Err` and leaves `views()` and `at_ms` as they were. Assumed:
  #224 adds an outcome to the engine, such as `TurnEngine::last_read() -> Option<Result<i64, i64>>` (the ms of the last
  success or failure). `StatusLink::pass` maps it to `Up`/`Down`. A pass with no hosted lane, or no driven lane if R5's
  "only when driven" applies, makes no read and leaves the link as it was.
- **A4.** #224 exposes its stale rule as a function the monitor can call, e.g.
  `pub(crate) fn row_stale(engine: &TurnEngine, key: &SessionKey) -> bool` or a `session_rows(...)` builder. The monitor
  must not copy the rule. Default if not: the monitor computes `stale = view.stale || engine.unjudged(&key)` (no lane
  means no view) and a test pins that it matches #224's published rows.
- **A5.** On an `agents()` failure every row goes stale and the link goes `Down`, so the view checks stop (stale views
  and the link gate at `core/health/mod.rs:340-345`) and `herdr_link` takes over after 15 s, as in Tauri.

**#184** (landed): `RealCliLauncher`, `launch_error::did_not_start` / `update_prompt`, and `LaunchMark.via_shim`
(`be/sessions/map.rs:34`). #211 adds a record beside the launch mark and doesn't change the launch or its errors.

**#195** (landed): `StatusTarget::RealProjects`, `StatusLink` as `FindingSink`.

## Tests (no real CLI, no live herdr)

All in backend-real unless noted, using `FakeHost` (scripted `agent_list` from #223), `FakeLauncher` for live launches
(`be/sessions/live_flow_tests.rs`), a fake `TurnLease`, a temp `status.db`, and an injected version probe. No test runs
a `keitora`, an agent CLI, or contacts herdr.

- **`version_skew`:**
  - the probe's answer → older warns, newer is info, a dev build or equal versions say nothing;
  - `managed_stale` warns with no remedy and no "(not repaired" suffix;
  - the probe runs through the injected spawn, at most every `VERSION_EVERY`, never on a sandbox or the Preview build;
  - core: `default_link_path` moved, Tauri's tests unchanged.
- **Launch records / `agent_start_refused`:**
  - a live launch that comes up records `start_refused: None` with the typed words' bypass and the pane env's names;
  - `never_ran`, `exited_at_once`, `update_prompt` and `run_refused` each record their code;
  - a hooks-not-written refusal records nothing;
  - a sandbox launch records nothing;
  - the finding fires with Tauri's wording, a later successful launch clears it, and (with an engine) a present agent
    since the launch clears it;
  - knock-on: a bypassed live Codex launch turns `codex_project_untrusted` into info.
- **Turn checks:**
  - an engine with two herdr-only completions in the last five → `completion_without_stop` (warn while the latest is `none`);
  - three hook replies clear it;
  - agy never fires;
  - a no-activity stall → `turn_start_not_observed` with the pane hint, and a completion clears it;
  - an unjudged key and a standby contribute nothing;
  - the Preview build and the sandbox have no engine, so both stay silent.
- **View checks:**
  - an agent present 31 s with no hook row, an offline row, an old row or another session's row → `hooks_vs_herdr`;
  - a fresh write clears it after two evaluations;
  - `unknown` for more than 30 s → `herdr_unknown`, and a status change clears it;
  - a stale or unjudged view, or a link that isn't Up, silences both;
  - the monitor's staleness matches #224's published rows for the same tick.
- **`herdr_link`:**
  - `Down` 15 s warns, 120 s errors, and a successful read clears it;
  - a standby or a sandbox link gives `None`, so it never fires.
- **Wording parity:** each new finding's message equals core's for the same inputs (`be/wording_tests.rs` style).
- **Poll order:** one `run_once` steps the engine, then health sees that tick's turns.

## Open questions (each with a default, so work proceeds)

- **Q1. Engine checks on the Preview build and the sandbox.** The `TurnEngine` exists only on the main build's real-projects
  home. Default: the five engine checks stay silent elsewhere (inputs `None`, as a Tauri instance without an engine). No
  separate engine for the Preview or the sandbox; a sandbox keeps the Stop hook fallback (#223).
- **Q2. `agent_start_refused` on the preview.** Herdr never refuses a preview launch, since the agent is typed into a
  shell. Default: record the preview's give-ups with codes `never_ran`, `exited_at_once`, `update_prompt` and
  `run_refused`, on live lanes only. Keep core's wording unchanged: "herdr could not start its {cli} agent ({code}); open
  its pane to see why". Its "open its pane" is loose, because `gave_up` closes the pane. Alternatives: a host-supplied
  hint in core (touches Tauri), or leave the check off on the preview. Sandbox records are left out because the fake's
  launch line has no Codex bypass, which would raise a false `hooks_missing`.
- **Q3. `NoTranscript` misses before #230.** Every herdr-only finish records `reply_source: none` with
  `transcript_miss: no_provider_support`. So `completion_without_stop` warns where Tauri, which reads transcripts, would
  often only inform. Default: fire as core says. The finding is true (no reply was recorded; `keitora read` works), and
  the detail's miss reason truthfully says the app has no transcript reader. Revisit when #230 lands. Alternative: cap at
  info while the engine runs `NoTranscript`.
- **Q4. Which link value means "no read this pass".** No hosted lane, so no `agents()` call. Default: the link keeps its
  last value and `since` (A3b). Alternative: `Up` whenever the server answers `status`.
- **Q5. `version_skew` scope.** Default: the Main build on live homes only. A sandbox's hooks never use PATH's CLI. The
  Preview build's shipped CLI isn't the one the user's PATH means. Report only (`refreshable: false`).
- **Q6. Re-evaluate on a view change.** Tauri re-evaluates a worktree 2 s after a view change. Default: no; the preview
  keeps the 30 s cadence #178 chose. All thresholds are 15 s or more, so a finding shows at most about 30 s later than in
  Tauri.

## Complexity

Medium.
- The checks are already shared; each stage is gathering plus tests.
- The risk is in the joins with #223 and #224: the stale rule, the link outcome, and the poll order. Hence the explicit
  assumptions above.
- Stages 001–002 depend only on trunk and could be built and reviewed first if wanted. The build waits for #224, as the
  task's dependencies say, and lands as one branch.
- About 5 commits; roughly 600–900 lines with tests.

## Stages

1. `stages/001-version-skew.md`: trunk inputs only.
2. `stages/002-launch-records.md`: `agent_start_refused` and the launch record (#184, trunk).
3. `stages/003-turn-checks.md`: `completion_without_stop`, `turn_start_not_observed` (#223).
4. `stages/004-view-checks.md`: `hooks_vs_herdr`, `herdr_unknown` (#223 views + #224 stale rule).
5. `stages/005-herdr-link-and-docs.md`: `herdr_link` (#224 link) and the docs.

## Refinement log
- R1 (orchestrator, 2026-12-01): #211 is claimed. The #224 gate is lifted: stages 001–002 build now, 003 after #223
  lands, and 004–005 after #224 lands.
  - Q1, Q2, Q4, Q6: approved as defaults.
  - Q3: cap `completion_without_stop` at info until #230 (the transcript reader) lands, so the preview never warns
    falsely. Lift the cap with #230.
  - Q5: report only for now. A new task adds the Main build's "refresh managed CLI" repair, and `version_skew` offers
    that fix once it lands.
  - The launch records' side effect on `codex_project_untrusted` (warn → info after a trust-bypass launch, as in Tauri)
    is wanted.
- R1 (tibs, #224 owner): A2–A5 confirmed.
  - A2: `StatusLink::link_facts() -> Option<LinkFacts>` (state, since, last snapshot), the last link it published.
  - A3: `None` unless the lease is Owned.
  - A3b: `TurnEngine::last_read()` (`Ok(at_ms)` or `Err(reason)` of the last `agents()` call). #224 adds it unless #223
    lands one first.
  - A4: one function, `status::row_stale(view, unjudged, has_lane) -> bool`, used by the link's rows and exported for the
    monitor, with a parity test. Unseen worktrees (no lane) are stale too, so the monitor calls it rather than the
    fallback.
  - A5: a failed read makes every row stale and the link Down.
- Open with ren (#223): A1 (`key_health()`: #223 or #211 adds it; default #211 adds it in `turns.rs` after #223 lands)
  and A1b (the agent-list module's final path).
- D1 (build, stage 001): `default_link_path` moved to a new `keitora_core::cli_link`, not `core/hooks/cli_install.rs`:
  core's `hooks` module has a guard test (`nothing_here_resolves_live_state`) refusing any `dirs::`/`env::var` call
  there, and the function resolves `%LOCALAPPDATA%`/`HOME`. `tauri/cli_install.rs` re-exports it; behaviour unchanged.
  backend-real bans it in `clippy.toml` except at the PATH probe.
- D2 (build, stage 002): `Ran::Exited` with no fallback is unreachable in the code (only a resume or continue reports
  `Exited`, and both always have a weaker step); a fresh agent whose pane is gone at once is `Ran::NotSeen`. So
  `NotSeen` now carries its code: a pane gone at once records `exited_at_once`, a pane that never showed the agent
  `never_ran`. The unreachable `Exited` arm keeps `exited_at_once`. The four codes and their meanings are as planned.
  The launch lookup is passed to `HealthMonitor::tick`/`evaluate` as a `Launches` closure built by the `Poller` from
  `State::sessions()`.
- R2 (build, stage 003; rebased onto gpui-poc 57ffac37, which has #223; `merge-base --is-ancestor` holds). Re-checked
  against the landed #223 code:
  - ren's A1: #223 added `TurnEngine::turn_health()`, `key_health()` (`-> Vec<(SessionKey, KeyHealth)>`, sorted, through
    core's `status::model::key_health_of`) and `last_read()` (`-> Option<Result<i64, String>>`: the read's wall ms, or
    why it failed). #211 adds none of them. `turn_health()` is core's `status::turns::turn_health_of` over the engine's
    `turns`, sorted, as planned. All four sit in one `#[allow(dead_code)]` block until 004–005 use them.
  - ren's A1b: the agent-list parser is `keitora_core::herdr_agents` (the `FakeHost.agent_list` scripts its
    `AgentInfo`). #211 still doesn't import it outside tests.
  - `TurnInput.server: Option<&str>` exists; the engine passes its sessions' `server_id()` (the server's herdr home).
    `DeliveryTrack.foreign: bool` exists: a delivery whose baseline names no server or another one is foreign, and
    `TurnEngine::unjudged(key)` reports it. Core's `note_no_activity` skips a foreign delivery, and its completions are the
    Stop hook's, so an unjudged lane gives the checks no notes. A test pins this through the engine.
  - Differences from the plan:
    - `HealthMonitor::tick`/`evaluate` take `turns: Option<&TurnEngine>` as a separate argument after D2's `Launches`.
      The `Poller` passes its `turns` engine on each tick and in its test `evaluate_health`.
    - The no-activity stall is a wall-clock rule in core: settled idle at the baseline's seqs, with
      `at_ms - delivered_at_ms >= 30 s`. A pass can therefore find the stall on its own tick, which the same-tick poll test
      uses.
    - No `key` input yet: `turn_start_not_observed` has no `(try: herdr agent explain …)` hint until 004 sets
      `WorktreeInputs.key`/`view`, as planned.
    - The info cap lives in backend-real as `health::cap_transcriptless`. It runs on `evaluate`'s findings before the
      repair gate, and changes only `completion_without_stop`'s `Warn` to `Info`, keeping core's wording and detail.
      Core's checks are unchanged.
  - Orchestrator decision (2026-12-02): this stage keeps the info cap on `completion_without_stop`. Once #230 (the
    transcript reader) lands, #211 drops `cap_transcriptless` and flips its capped tests to warn
    (`turns_finishing_without_the_stop_hook_are_reported_in_cores_words_capped_at_information`,
    `herdr_only_turns_reach_the_health_check_and_a_lost_lease_clears_it`). That way #211 and #230 can each land
    independently.
- R3 (build, stages 004–005; rebased onto gpui-poc 07288752, which has #223, #230 and #224, plus the managed CLI refresh
  task; `merge-base --is-ancestor 07288752 HEAD` holds). What tibs sent for #224 (final, after its quality pass), each
  point checked against the landed code:
  - **Stale rule.** `status::row_stale(view_stale, unjudged, has_lane)` (`be/status.rs`). The view publisher calls it
    as `row_stale(row.stale || no fresh read, unjudged, true)`, with `unjudged` from `TurnEngine::published()`.
    `evidence_missing` is gone: `TurnEngine::unjudged()` now covers both a foreign delivery and a project whose
    evidence couldn't be read (`Inner.no_evidence`). Matches the code.
  - **One read.** `TurnEngine::published() -> Published { views: BTreeMap<SessionKey, (View, bool /* unjudged */)>,
    last_read }`, read under one lock. Matches the code.
  - **No "Starting + forget views" on standby.** A standby or closed lease publishes no rows and leaves the link as it
    was. `StatusLink::start` sets `StatusPublisher::set_snapshot_ttl(10 s)` on the installed build's (never-delete)
    link only, and the publisher writes an `up` link whose snapshot has aged out as `down` at each beat or takeover
    (`link_at`). Matches the code. Difference noted: `link_state()` (and so `link_facts()`) returns the link as last
    *set*, not the TTL-aged one the file shows. The aged case is a stuck or panicking poll, which also stops the health
    tick, so the checks never see it; a poll that runs but can't read sets `down` itself (below).
  - **Link facts.** `StatusLink::link_facts() -> Option<LinkFacts { link: HerdrLink, since_ms, last_snapshot_at }>`
    reads `StatusPublisher::link_state()`; `None` unless the lease is Owned; `since_ms` is the time of the last link
    change (`set_link` ignores a repeat). Matches the code. It is backend-real's own `LinkFacts` (`last_snapshot_at`),
    mapped by the monitor to core's (`last_snapshot_ms`).
  - **Unchanged.** `StatusLink::pass(state, now_ms, engine: Option<&TurnEngine>)`. No read yet publishes nothing; a
    failed read, or one older than `STALE_READ_MS` (10 s), sets the link `down` and every row stale. Every configured
    worktree, names two projects share included, gets a row, stale (`unseen`) when it has no view. Matches the code.
  - **Difference from A3 (sandbox).** A sandbox `StatusLink` owns its own file's lease, so `link_facts()` is
    `Some(Unavailable)` there, not `None`. Likewise the installed build's link reads `Unavailable` from its start until
    the engine's first read. `Unavailable` is the preview's "this file reports no herdr link", not a herdr outage, so
    the monitor drops it: only `Up`/`Down` (set from the engine's reads) reach `HealthInputs.link`. A sandbox and an
    engine with no read yet never raise `herdr_link`, as A3 intended.
  - **Q4 in the landed code.** A pass with no read (no server yet) keeps the last link, but only for 10 s: the next
    status pass finds the read aged out and sets `down`, so `herdr_link` warns 15 s after that. That is #224's design
    (a read that stops is an outage); the stage 005 test follows it.
- Decisions recorded with R3:
  - Stage 001 is superseded by the managed CLI refresh task (ff8e5480, `be/managed_cli.rs`). It probes the `keitora` on
    PATH on real projects in a build owning the managed copy and feeds core's `version_skew` through
    `HealthParts.cli: Option<CliParts>` / `HealthMonitor.cli: Option<CliProbe>`, with a real `RefreshCli` repair. The
    stage 001 commit was dropped in the rebase: no `VersionProbe`, `path_cli`, `keitora_core::cli_link` or clippy ban
    survive (D1 is void), and `default_link_path` stays in src-tauri. `HealthParts::for_tests()` (stage 002) is kept,
    on trunk's fields (`cli: None`).
  - Orchestrator decision (2026-12-02): #230 has landed, so #211 drops the info cap on `completion_without_stop`
    (`cap_transcriptless` and its call) and flips the capped tests to core's warning.
- R4 (build, quality pass over `git diff 785845f0...HEAD`, plans excluded; the branch was rebased onto gpui-poc
  785845f0, which has #233, without conflicts; `merge-base --is-ancestor 785845f0 HEAD` holds). Built after R3:
  - Stage 004 (e9be2250): `gather` reads `TurnEngine::published()` and `key_health()`. A lane's view is
    `status::lane_row(published, key, fresh)`, with `fresh` from `status::fresh_read(last_read, now_ms)`. Both helpers
    were pulled out of `StatusLink::publish_views`, so the published rows and the monitor share one builder, not just
    `row_stale`. Hook rows and `driven` come from one `read_rows` per project (`hook_rows_and_driven` is gone). The
    parity test (`the_health_checks_read_a_lane_as_stale_as_the_status_file_publishes_it`, Windows rig) reads the
    status file's row and the monitor's finding in the same tick: fresh, a failed read, and an unjudged delivery.
  - Stage 005 (e7e44331): `tick`/`evaluate` take one `Feeds { launches, turns, link }`, built by `Poller::with_feeds`.
    That replaces the separate `Launches` and `turns` arguments and keeps `gather` under clippy's argument limit.
    `health::link_input` maps the status link's facts to core's `LinkFacts` and drops `Unavailable` (see R3).
  - Info cap dropped (ac6e0ed8): the two capped tests now expect core's warning. The monitor-level test keeps the
    transcript case: a latest reply from the transcript reads as information, and three hook replies clear it.
- Quality-pass findings:
  - Fixed (4e6228ef): `StatusLink::link_facts`' doc claimed a sandbox gives `None`; it gives `Unavailable`. The turn
    tracker's accessor block said "the next tasks wire them"; only `views`, `unjudged` and `last_read` are test-only now.
  - Reviewed, no change: the launch records (`note_launch` before each live run, `note_start_refused` on every give-up
    path including a refused run line); the facts cache keyed on the launch's `at_ms`; the poll order (the link is
    the previous tick's status pass, as Feeds documents); `published()` and `key_health()` are two locks, but only the
    poll worker steps the engine, so they read one pass.
- Backlog (wrap-up mode, no new task filed):
  - `TurnEngine::views()`, `unjudged()` and `last_read()` are test-only under the block's `#[allow(dead_code)]`;
    fold the tests onto `published()` and drop them.
  - `link_facts()` returns the link as set, not the TTL-aged one the file shows. Only a stuck poll sees the difference,
    and a stuck poll runs no health tick either.
