# 07 — Improvement map and results deliverable

## Purpose

Turn research findings into a measured, ranked improvement map and ship the results (baselines, A/B
verdicts, ranked map), then create follow-up tasks at Finalization. This task measures and maps
only; every fix is its own task, judged by the suites in the other documents.

## Context it depends on

- Source proposal: [../0237-perf-baseline-at-scale.md](../0237-perf-baseline-at-scale.md) (section "Improvement map"; Scope; Decisions; Grilling decisions).
- Index and global decisions: [00-index.md](00-index.md).
- A/B and baselines: [01-baseline-ab.md](01-baseline-ab.md).
- Suites that produce the measured numbers: [02-scale-mock.md](02-scale-mock.md), [03-scale-home.md](03-scale-home.md), [05-load-track.md](05-load-track.md).
- Counters: [04-counters-and-tracing.md](04-counters-and-tracing.md).

## Design

### Improvement map (research findings, to be confirmed by the suites)

All costs are **estimates** from reading code, at ~60 worktrees; the suites above turn each into a
number. Ranked by user-visible impact. File references were re-checked against the tree on
2026-12-03 (line numbers drift; treat them as locators). Each item ends with **Judged by**: the suite and metric that will put a number on it, or
"no suite, estimate only". Suite ids are the ones listed in [00-index.md](00-index.md) (defined in 02, 03 and 05); metric
paths are the report paths those documents define (`counters.<key>` for the registry of
[04](04-counters-and-tracing.md)).

Range note: the map's costs are for 45 to 77 worktrees. The `scale` world (62) is the middle of
that range, and the existing `large` world (100 worktrees) already exceeds the top of it for the mock suites,
so the upper bound is covered by suites that have baselines; `scale-2x` (124) is opt-in for stress runs only
([02](02-scale-mock.md)).

**Input under load**
1. No scheduling control anywhere: UI, stream threads, herdr, agents, builds all at default priority
   (`crates/keitora-stream/src/stream.rs:923-937` spawns the writer and reader threads;
   `crates/keitora-live/src/server/lifecycle.rs:2001-2025` is `spawn_detached`, the Windows
   server start).
   → cross-platform `SchedulingPolicy` (raise UI + I/O threads; **boost the focused pane's agent**
   — the user's highest-confidence item; App Nap hold on macOS). Demoting builds is **undecided**:
   the load suites measure it as one mitigation among others, and the default is chosen once the
   rest are in.
   *Judged by:* `focus-typing-mock-loaded`, `focus-typing-scale-loaded` and
   `focus-typing-isolated-redraw-loaded` ([05](05-load-track.md), `--load cpu:2xcores` and
   `churn:100`): `t0_to_painted` and `ui_read_to_presented` p99/max and `over_16_7`/`over_33`/`over_100`
   (path `runs[repeat=0].hops.<hop>.<field>`); `stdin_to_echo_frame` on the isolated one. The
   off-vs-on comparison arrives with the follow-up's `--mitigations`.
2. Pane output for every pane, hidden included, is VT-parsed on the UI thread, up to 256 KiB per wake
   (`PUMP_BUDGET`, `stream.rs:21`; the wake handler is `focus/pane.rs:1194-1218`, `service` →
   `stream.pump`). → per-pane parse thread (Alacritty/Ghostty model), or at least a small
   hidden-pane budget.
   *Judged by:* `focus-typing-scale` ([02](02-scale-mock.md), 3 hidden mock load panes):
   `runs[repeat=0].hops.ui_read_to_presented.p50`; pump split `counters.hist.pump_visible_us.p95` vs
   `counters.hist.pump_hidden_us.p95` ([04](04-counters-and-tracing.md)).
3. `ByteStream::send` and the reader share one mutex (`stream.rs:1033`, `739-775`) — priority
   inversion under load. (`send` writes on the calling thread when the transport takes it at
   once, so the lock hold is short; whether it matters is the open question.)
   *Judged by:* no direct suite, estimate only; the tail of `stdin_to_echo_frame` (p99/max) in
   `focus-typing-isolated-redraw-loaded` is the nearest signal.
4. The "input box" is the agent's own TUI: every key round-trips through the agent process. Local
   predictive echo is not recommended (local server, full-redraw TUIs). A native compose box is
   **out** unless it keeps the agent's live slash-command and @-mention completion — so the fix here
   is making the agent's round trip fast (items 1–3), not replacing it.
   *Judged by:* `focus-typing-isolated-redraw-loaded` ([05](05-load-track.md), redraw fake agent):
   `runs[repeat=0].hops.stdin_to_echo_frame.p50`, which records the round trip as a number (no fix
   is attached to this item).
5. Windows `WM_PAINT` starvation under sustained input (upstream zed#61469, unfixed) — reproduce,
   then patch the vendored GPUI.
   *Judged by:* no suite, estimate only; reproducing it is the first step of its follow-up (the
   hitch counts `over_100`/`over_33` of the loaded typing suites would show it once it reproduces).

**Startup and session start**
6. `WORKFLOW_STATE.json` discovery walks up to 2,000 dirs (depth 4) per worktree under the activity
   lock on the single backend worker (`crates/keitora-core/src/activity/workflow.rs`: bounds and
   intervals 260-270, `discover` 288-325, probe interval choice ~375-390;
   `crates/keitora-core/src/activity/mod.rs:333-349`). Worktrees with no matching file re-walk
   every 30 s (`PROBE_INTERVAL`), matched ones every 300 s; they all start together, so their
   walks line up. The rail's first fill waits on it (`Slot::Activity` is an initial read joined
   in `load_all`, `crates/keitora-app/src/store.rs:186, 244, 320`). Est. 1.6–8 s stall per 30 s
   with ~40 unmatched worktrees; tens of seconds on a cold cache.
   *Judged by:* `startup-scale-home-focus` and `live-scale-home-rail` ([03](03-scale-home.md)):
   `startup.phases.activity_compute_start` to `activity_compute_done` and `startup.phases.first_rail_apply`;
   `counters.dir_reads` per `counters.discover_walks` ([04](04-counters-and-tracing.md)).
7. Reboot resume is serialised on one session worker despite `resume_concurrency` 3
   (`crates/keitora-live/src/sessions/recovery.rs:238, 336` run each job on the worker;
   the cap is `crates/keitora-core/src/recovery/machine.rs:309, 548`); user launches are
   refused meanwhile. Est. 2.5–3.5 min at 60.
   *Judged by:* `scale-home-resume` ([03](03-scale-home.md), opt-in, 12 fake-agent sessions
   resumed by boot recovery on the scale home's own server): `resume.all_resumed_ms`,
   `resume.per_lane_ms.p50`/`.p95` and `resume.user_launch_blocked_ms`; `session-start-scale-home`
   still measures the per-launch stamps a single resume is built from (`stages.*`). The fix task
   must tag the resume stamps with a lane key before the resumes run concurrently (03 explains why).
8. Resumed panes stay blank ≥2.1 s: bind waits for the 2 s early-exit watch
   (`crates/keitora-live/src/sessions/mod.rs:1232` `watch_window`, `1355` `run_agent`, `1387`
   `bind_as`; `EARLY_EXIT_WINDOW`, `sessions/pane_io.rs:45`).
   *Judged by:* `session-start-scale-home` ([03](03-scale-home.md)): `stages.run_agent_to_seen`,
   `stages.seen_to_bound` and `warm_total_ms.p50` (the `wait_seen` → `bind_as` stamps and first painted frame).
9. Every herdr operation spawns `herdr.exe` (`crates/keitora-live/src/server/herdr.rs:470`
   `run_bounded`); 25–45 per resumed launch, ~48/min at idle. → one kept-open API connection.
   *Judged by:* `counters.herdr_spawns` ([04](04-counters-and-tracing.md)) in `live-scale-home-rail`
   (idle rate) and `herdr_calls.p50` (calls per launch) in `session-start-scale-home` ([03](03-scale-home.md)).
10. `StatusPublisher::open` (→ `beat`) takes the `status.db` lease with a 1 s busy timeout
    (`crates/keitora-tasks/src/status_store.rs:324`) on the UI thread before the window opens
    (`crates/keitora-core/src/status/publisher.rs:85-123`).
    *Judged by:* `startup-scale-home-focus` ([03](03-scale-home.md)): `startup.status_publisher_open_ms`
    (the `status_publisher_open_start` to `status_publisher_open` stamps around `StatusPublisher::open`
    in `keitora-core`); contended only while another Keitora holds the lease, so the idle number may
    read near zero.

**Background cost**
11. One backend worker serves polls, reads and writes; ticks queue unbounded
    (`crates/keitora-live/src/poll.rs:556-586`) and every write is followed by a full poll pass
    on the same worker (`crates/keitora-live/src/real/exec.rs:380-391`), so queued reads and
    the next write wait behind it.
    *Judged by:* `counters.hist.worker_queue_wait_us.p50`/`.p95` ([04](04-counters-and-tracing.md)) in
    `live-scale-home-rail` run with `--churn` ([03](03-scale-home.md); a churn run is never a baseline).
12. Registry/TOML re-parsed 25–40× and SQLite opened 35–45× per tick
    (`crates/keitora-live/src/registry_view.rs:63`, `crates/keitora-core/src/projects/overview.rs:64`).
    *Judged by:* `counters.toml_parses` and `counters.sqlite_opens` ([04](04-counters-and-tracing.md))
   in `live-scale-home-rail` (per tick from the window length and tick interval).
13. `SessionsChanged`/`TasksChanged` carry no project → all 11 overviews re-read
    (`crates/keitora-live/src/poll.rs:357-360` sends them;
    `crates/keitora-app/src/store.rs:291-301` maps both to `Read::Overview`).
    *Judged by:* `counters.events_per_subscriber` and `counters.sqlite_opens` ([04](04-counters-and-tracing.md))
    in `live-scale-home-rail` with `--churn` ([03](03-scale-home.md)); SQLite opens per event.
14. No visibility gating for backend work: polls and timers keep running while the window is
    minimised (pulses already stop: per 0091 a hidden window gets no vsync wakes or `WM_PAINT`).
    *Judged by:* no suite, estimate only (no suite minimises the window; the counters could be read
    with the window hidden once the follow-up exists).
15. Diff view: `OIDS_TTL` (`crates/keitora-core/src/diff/mod.rs:56`, 2 s) equals the view's `POLL`
    (`crates/keitora-app/src/diff/mod.rs:68`, 2 s), so git spawns every 2 s; recursive watcher
    with no ignore list (`crates/keitora-core/src/diff/watch.rs:191`).
    *Judged by:* no suite for git spawn rate, estimate only; the existing `diff` suite
    ([tools/keitora-perf README](../../tools/keitora-perf/README.md)) judges view latency only.
    Adding a git-spawn counter is the follow-up's first step.

**Render**
16. Every glyph re-looked-up and re-inserted each pane frame
    (`crates/keitora-app/src/focus/element.rs:460-462`, `line.paint` → GPUI's glyph painting in
    the vendored `gpui-pre`); est. 1.5–3 ms on dense 200×60 screens.
    *Judged by:* `focus-typing-dense` ([02](02-scale-mock.md)):
    `runs[repeat=0].hops.ui_prepaint_start_to_paint_end.p50` (`paint_us`); `counters.glyphs_painted`
    ([04](04-counters-and-tracing.md)).
17. Cold worktree switch past 4 panes replays the snapshot unbudgeted on the UI thread
    (`crates/keitora-terminal/src/model.rs:923-933`, `reset`); est. 3–8 ms + IPC.
    *Judged by:* `focus-switch-cold` ([02](02-scale-mock.md)): `switch.to_painted.p50_ms` (or
   `switch.to_presented.p50_ms` if 02's switch fallback applies).
18. Scrolling output rebuilds the whole snapshot; byte-at-a-time FNV row hash
    (`crates/keitora-terminal/src/render.rs:98-114`, `row_key`).
    *Judged by:* `focus-typing-dense-stream` ([02](02-scale-mock.md)):
    `runs[repeat=0].values.rows_rebuilt_per_key`, `runs[repeat=0].hops.ui_prepaint_start_to_paint_end.p50`.
19. Each pane frame re-renders the shell and the `RailView` root
    (`crates/keitora-app/src/rail/mod.rs:2024-2195`). 0089/0091 made groups cached views and
    judged the root cheap; this is a cost to measure at scale with the rail expanded, not a
    known defect.
    *Judged by:* `rail-scroll-scale` ([02](02-scale-mock.md)): `group_renders_per_frame.mean`; the
    existing render counters on the `scale` world in `focus-typing-scale`.
20. Rail scroll misses every group's cached view (bounds must match exactly,
    `vendor/gpui-pre/src/view.rs:545`); no virtualization.
    *Judged by:* `rail-scroll-scale` ([02](02-scale-mock.md)): `draw.p50_ms`,
    `group_renders_per_frame.mean`.
21. Pulses keep the pacer re-arming each vblank (0091's owed V3, recorded there as out of scope).
    `rail-idle-pulsing` CPU stays info, as 0091 decided; a fix is judged on presents/s and CPU.
    *Judged by:* the existing `rail-idle-pulsing` suite: presents/s (must stay at least 10 while
    pulses animate; the point of a fix is to lower it), CPU as info. **Intentional modification of
    the source proposal:** the pacer's vblank re-arms live inside the vendored GPUI, so counting
    them needs a GPUI patch, which belongs to this item's own fix task ([04](04-counters-and-tracing.md),
    "Intentional omission"); until then the item is judged by presents/s and CPU, as 0091 did, with
    no re-arm counter.
22. Link-hover rescan per output frame (`crates/keitora-app/src/focus/pane/pointer.rs:318-401`,
    `after_output` → `link_at`); per-frame `ShapedLine` clones and map allocations
    (`crates/keitora-app/src/focus/element.rs:59-81`).
    *Judged by:* `focus-typing-dense-hover` ([02](02-scale-mock.md), opt-in, info: the pointer parked over
    the streaming dense pane): `runs[repeat=0].values.link_row_scans_per_s` and `counters.link_row_scans`
    ([04](04-counters-and-tracing.md): the former `cfg(test)`-only `link_row_scans` count, promoted into the
    registry by this task), with `ui_prepaint_start_to_paint_end.p50` (`paint_us`) of `focus-typing-dense`
    as the cost side; the same suite without the flag (`focus-typing-dense-stream`) is the control.

**GPUI**: the vendored snapshot (`zed@f126950`) already carries the upstream text-layout and
cached-view fixes; candidates are the starvation patch (#5), a frame-latency-waitable swapchain
experiment behind a switch (Linux: wgpu `desired_maximum_frame_latency: 1`), upstreaming our vsync
patch (cf. zed#66796), and auditing `window.refresh()` / `cx.notify` fan-out.
*Judged by:* starvation patch: as item 5 (no suite). Swapchain experiment: `ui_read_to_presented`
and `t0_to_painted` p50/p99 in `focus-typing-scale` and `focus-typing-mock-loaded` (Windows numbers only until someone runs Linux).
Vsync patch: the existing mock suites already check `env.vsync`; no new number. Fan-out audit:
`counters.events_per_subscriber` (`live-scale-home-rail`) and `group_renders_per_frame.mean` (`rail-scroll-scale`).

### Mitigations designed in research (for follow-up tasks)

Nothing here is built by this task; it is the design the follow-up tasks start from, kept so the
research is not lost. The loaded suites ([05](05-load-track.md)) judge it once `--mitigations` exists.

**Keystroke path facts (read 2026-12-03).** Everything runs at default priority today (nothing
sets a thread or process priority, QoS or affinity). `ByteStream::send` and the reader thread share one mutex.
Hidden panes' output is VT-parsed on the UI thread. The "input box" is the agent's own TUI, so every key
round-trips through the agent process.

**`SchedulingPolicy`**, one cross-platform Rust API (the hard rule in [06](06-platform-and-scripts.md)):

- Roles: `UiInteractive`, `StreamIo`, `ServerIo`, `FocusedAgent`, `Agent`, `Build`, `Background`.
- Trait methods: `apply_thread(role)`, `apply_process(pid, role)`, `contain(pid)`, `keep_resident(pid)`,
  `hold_activity(reason)` (returns a guard) and `capabilities()`. Every method returns `Done`, `Partial`
  or `Unsupported`; an `Unsupported` degrades silently and is reported, never an error.

Per-OS design:

| Mitigation | Windows | macOS | Linux |
|---|---|---|---|
| Raise UI and I/O threads | thread priority `ABOVE_NORMAL` up to `HIGHEST` by role (UI and I/O threads), EcoQoS (power throttling) off via `SetProcessInformation` | `USER_INTERACTIVE` QoS class on those threads | rtkit (`org.freedesktop.RealtimeKit1`) when available; otherwise fall back to demoting the others |
| Focused-agent boost | `ABOVE_NORMAL` on the focused pane's agent process | by demoting the others (no per-process raise without privileges) | by demoting the others |
| Build demotion (opt-in; **default undecided**, see the global decision) | `BELOW_NORMAL` plus EcoQoS on plus low memory priority | `PRIO_DARWIN_BG` | `nice` 10, `ioprio` idle class, optional cgroup CPU weight where delegated |
| Keep resident (opt-in) | per-OS mechanism chosen by the follow-up | per-OS mechanism chosen by the follow-up | per-OS mechanism chosen by the follow-up |
| App Nap hold | not applicable | `NSProcessInfo` activity hold while a session is live | not applicable |

Load shedding, independent of OS: pause the background polls for about 1 s after a key (so a typing
burst does not share the worker with a poll pass), and give hidden panes a parse budget per wake
instead of the full `PUMP_BUDGET` (item 2). MMCSS and real-time priority classes are **not
recommended**: they can starve the system and the gain over the raised normal classes is unproven.
Local predictive echo (mosh-style) is not adopted, for the reasons in item 4.

### Results deliverable

`plans/0237-perf-baseline-at-scale/results.md`, written at the end by the Finalization stage from
the scrubbed run outputs. Structure (these section titles, in this order):

1. **Environment** — a scrubbed fingerprint: commit shas (`main`, A/B old commit), logical CPUs,
   RAM, display refresh interval, GPU class, OS version, which suites ran in a quiet window and
   which with `--load`, and the memory definition in use (`memory_source`: private working set on Windows, `phys_footprint` or RSS on macOS, `Pss` or RSS on Linux). No username, machine name, repo root or real project names
   (the harness scrubs its own output; re-read before committing).
2. **A/B verdicts** — one table per suite family from [01](01-baseline-ab.md): metric, old
   median, new median, delta, survives interleaving (yes/no); then a list of real regressions
   with their bisect ranges.
3. **New baselines** — one table: suite, metric, value, spread over 10 runs, gated or `info`
   (stable-only rule from [02](02-scale-mock.md)), source sha. Includes `grid-live-large`.
4. **Loaded results** — per `--load` profile and suite: p50/p95/p99/max, hitch counts
   >16.7/33/100 ms, the budget and whether it was met; stated as report-only.
5. **Ranked map** — all 22 items plus the GPUI section, ordered by measured user-visible cost,
   then by estimate. Columns: rank, item, the **judging suite and metric** (from the list
   above), measured number or the word "estimate", and the follow-up task id once created.
   Unmeasured items are marked "estimate" and placed after the measured ones.
6. **Owed** — macOS/Linux numbers, anything skipped for lack of a quiet window.

Only placeholder names appear in `results.md` and the artifact (see AGENTS.md); no plan or task
identifiers in code or commits (the plan folder itself is exempt).

The **artifact** is a private page built from `results.md` (same six sections, the tables as
tables, a bar chart of the ranked map's measured costs), published through the artifacts tool and
left private; the link goes in the final report. Raw run outputs are never committed and never
uploaded. Check `results.md` for real project names, paths and machine names before it is turned
into the artifact.

### Follow-up tasks

Follow-up tasks are created at Finalization, one per map item worth doing, **after** the map is
re-ranked, with the focused-pane boost created first. The CLI (`crates/keitora-cli/src/main.rs`,
`TaskCmd::New`) is `task new <title> [-d|--desc <text>] [-p|--priority <p>] [-t|--tags a,b]`;
`--tags` is comma-separated and supported, so every task carries `perf`:

```sh
./keitora task new "<title>" -d "<what to change; judged by <suite>: <metric>, today <number or estimate>>" -p <priority> -t perf
```

Order and first task (title wording is a draft; the number is filled from `results.md`):

```sh
./keitora task new "Boost the focused pane's agent under load (scheduling policy)" \
  -d "Cross-platform SchedulingPolicy: raise UI and I/O threads, boost the focused pane's agent; build demotion stays undecided until measured. Judged by the loaded typing suites (t0_to_painted and ui_read_to_presented p99/max under --load cpu:2xcores and churn:100 in focus-typing-mock-loaded, focus-typing-scale-loaded and focus-typing-isolated-redraw-loaded), adding --mitigations off/on." \
  -p high -t perf
```

then the remaining items in ranked order. Each description names its judging suite from the map
above (or says "no suite yet: add one first"); each task is one fix (scheduling policy,
off-thread VT parsing, worker split, discovery rewrite, herdr socket API, GPUI patches…),
including the cheap ones. The default priority is `normal`; use `high` only for items the
measurements show above their budgets. The command writes to the task DB of the worktree it runs
in, so run it from this worktree at Finalization, then `./keitora task list` once to confirm the
tasks and their order (no claim, no other change).

## Decisions that apply

- Scope: framework + baselines + improvement map only; every fix is a follow-up task.
- Build demotion: undecided until the other mitigations are measured; boosting the focused pane is
  the confident first step.
- Compose box: not pursued unless it keeps live slash/@ completion.
- The map is re-ranked by measurement (measured cost, then estimate).
- Follow-up tasks are created at Finalization, tagged `perf`, focused-pane boost first.
- Deliverables: `results.md` plus a private artifact; raw outputs local and scrubbed.
- Placeholder names only in results and artifact (see AGENTS.md); no plan identifiers in code or commits.

## Acceptance criteria

- `results.md` exists with the six sections above; all 22 items plus the GPUI section appear with either a measured number or an explicit "estimate" marker, and each names its judging suite (or "no suite, estimate only").
- A private artifact of the results exists; no raw outputs are committed.
- Each follow-up task worth doing is created with `./keitora task new ... -t perf`, naming its judging suite; the focused-pane boost is first.
- Real regressions found by the A/B ([01-baseline-ab.md](01-baseline-ab.md)) appear as map entries with bisect ranges.

## Out of scope

- Implementing any fix in the map (including cheap ones).
- Deciding the build-demotion default.
- A native compose box.
- Photon-level measurement.

## Appendix: Research sources

What each source informed in this plan (design inputs, not dependencies):

- Alacritty `FairMutex` and its separate PTY thread, https://git.causa-arcana.com/PolytreeDE/alacritty/src/branch/master/alacritty_terminal/src/sync.rs : the parse-off-the-UI-thread model behind item 2 and the shared-mutex concern of item 3.
- Ghostty's IO thread and renderer thread split, https://git.uoc.run.place/Applied-Software/ghostty/src/commit/01040326795c4662c81e3a1e7967163009cbb74d : the per-pane parse thread option of item 2.
- Windows Terminal latency in 1.19, https://chadaustin.me/2024/02/windows-terminal-latency/ : how to measure and read key-to-photon latency; the hop breakdown of the typing suites.
- Dan Luu on terminal latency and tail latency under load, https://danluu.com/term-latency/ and https://danluu.com/input-lag/ : why the loaded suites report p99/max and hitch counts, not only medians.
- Zed `WM_PAINT` starvation, https://github.com/zed-industries/zed/issues/61469 and the attempts https://github.com/zed-industries/zed/pull/61632, https://github.com/zed-industries/zed/pull/63489 : item 5 and the GPUI starvation patch candidate.
- Upstream demand-driven vsync, https://github.com/zed-industries/zed/pull/66796 (draft) and https://github.com/zed-industries/zed/pull/63182 : the vsync-patch upstreaming candidate in the GPUI section.
- gpui-fast frame latency 1 and idle-wake first frame, https://github.com/longbridge/gpui-fast/pull/190 : the frame-latency-waitable swapchain experiment.
- Zed https://github.com/zed-industries/zed/pull/66147 and https://github.com/zed-industries/zed/pull/65952 : already in our vendored snapshot, so not repeated as candidates.
- DXGI waitable swapchain and flip model, https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_3/nf-dxgi1_3-idxgiswapchain2-getframelatencywaitableobject and https://learn.microsoft.com/en-ie/Windows/Win32/direct3ddxgi/for-best-performance--use-dxgi-flip-model : the swapchain experiment and the present-latency hops.
- `SetProcessInformation` and EcoQoS, https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setprocessinformation and https://devblogs.microsoft.com/sustainable-software/introducing-ecoqos/ : the Windows column of the `SchedulingPolicy` table.
- Apple QoS and App Nap, https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/PrioritizeWorkAtTheTaskLevel.html and https://developer.apple.com/library/content/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/AppNap.html : the macOS column (QoS classes, the activity hold).
- mosh paper (predictive echo), https://mosh.org/mosh-paper.pdf , and VS Code local echo, https://code.visualstudio.com/docs/terminal/advanced#_local-echo : why local predictive echo is not adopted (item 4: local server, full-redraw agent TUIs).
- Tracy https://github.com/wolfpld/tracy, PresentMon https://github.com/GameTechDev/PresentMon, Typometer https://github.com/pavelfatin/typometer : the profiling companions and the manual photon-level method ([04](04-counters-and-tracing.md)).
