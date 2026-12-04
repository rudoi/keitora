# Follow-up tasks

One task per area, filed (tasks 238 to 256) with `./keitora task new -t perf` in this order (most impact first; the
typing-under-load task first, as decided). Each description carries that area's findings, a
recommended approach and the suite that judges it. The ByteStream task (252) is blocked by the guard fix (239).

Dropped after measuring: herdr process spawns (0 on the fork backend), the `StatusPublisher::open`
lease (3 ms) and the link-hover rescan (no UI-hop cost).

## 1. Task 238: Typing under CPU load: cut key-to-painted p99 from 45 ms to one frame (scheduling policy) (high)

**Findings.** Under --load cpu:2xcores (normal-priority spinners, two per core), key to painted is p99 40 to 45 ms and max 67 to 71 ms, while the UI's own share (ui_read_to_presented) is only 2.3 to 2.7 ms. Quiet, the same suite is p99 about 6 ms. churn, mem:8, mem:80 and mixed loads leave p99 at 6 to 8 ms, so CPU contention is the whole problem: every thread on the key-to-echo path (UI, stream writer/reader, fork server, the agent) waits for a core.

**Recommended approach.** Target: p99 at or under 16.7 ms and max under 33 ms under cpu:2xcores; stretch p99 10 ms. (1) Attribute first: Tracy or ETW/perf context-switch capture of one loaded run to see which hop waits (UI, stream threads, fork server, agent); needs the isolated-guard fix for stdin_to_echo. (2) One cross-platform SchedulingPolicy interface. Windows: opt the app and fork server out of EcoQoS (ProcessPowerThrottling / ThreadPowerThrottling), ABOVE_NORMAL priority class for the app and server, ABOVE_NORMAL/HIGHEST for the UI and stream threads; try MMCSS on the input/echo threads as an experiment. macOS: QOS_CLASS_USER_INTERACTIVE for UI and stream threads, USER_INITIATED for the server. Linux: per-thread setpriority (negative nice needs CAP_SYS_NICE or rtkit; degrade quietly without it). Never realtime. (3) Boost the focused pane's agent process tree while focused and restore it on blur. (4) Build demotion stays undecided: measure it with --load mixed before deciding.

**Judged by.** focus-typing-mock-loaded and focus-typing-scale-loaded under --load cpu:2xcores: hops.t0_to_painted p99/max and over_16_7/over_33, with --mitigations off/on.

## 2. Task 239: Fix the isolated-run guard after the herdr cutover (high)

**Findings.** perf --live isolated-patched refuses with 'no private herdr: server_not_running': the guard still looks for the stock herdr in the Keitora home, which the cutover retired. So focus-typing-isolated-patched (real agent typing) and focus-typing-isolated-redraw-loaded were never measured, and the loaded typing gap cannot be split into agent vs server vs UI time.

**Recommended approach.** Point the guard at the fork's managed server in the sandbox home, keep its refusal for anything touching the real home, then re-record both suites and add their numbers to the findings doc. This unblocks the attribution step of the typing-under-load task and the ByteStream lock task.

**Judged by.** focus-typing-isolated-patched and focus-typing-isolated-redraw-loaded run and record stdin_to_echo_frame p50/p99.

## 3. Task 240: Run reboot resume concurrently, with user launches ahead of it (high)

**Findings.** Resume is serialised on one session worker. On the 62-worktree scale home all lanes take 30.0 s (2.4 s each) and a launch the person asks for during resume waits 32.8 s. Worker queue wait p95 is 262 ms or more during resume.

**Recommended approach.** (1) Give user launches their own lane or priority so they never queue behind resume. (2) Tag resume stamps with a lane key so per-lane timing survives concurrency. (3) Resume with bounded concurrency (start at 4 to 8, measure), keeping the early-exit watch per lane. (4) Resume the focused/visible worktrees first.

**Judged by.** scale-home-resume: resume.user_launch_blocked_ms (target under 500 ms), resume.all_resumed_ms, resume.per_lane_ms.p50/.p95.

## 4. Task 241: Bind new and resumed panes before the 2 s early-exit watch ends (high)

**Findings.** A new session takes 2,418 ms to paint on the scale home, 2,059 ms of it between the agent being seen and the pane binding: the pane waits out the 2 s early-exit window before it shows anything.

**Recommended approach.** Bind and show the pane as soon as the agent is seen; keep the early-exit watch running in the background and, on an early exit, unbind and show the failure in place. This also shortens each resumed lane by about 2 s.

**Judged by.** session-start-scale-home: stages.seen_to_bound.p50_ms (target under 100 ms) and warm_total_ms.p50 (target under 500 ms).

## 5. Task 242: Show the rail before workflow-state discovery finishes (high)

**Findings.** On 62 worktrees activity compute takes 1.32 s of the 1.66 s (rail) or 2.04 s (focus) first frame: 24,161 directory reads in 62 walks looking for WORKFLOW_STATE.json.

**Recommended approach.** (1) Apply the rail without activity first and fill activity in when it lands. (2) Bound the walk (root plus known plan dirs, a depth cap, skip target/node_modules/.git) and cache results keyed by directory mtime. (3) Run it off the activity lock and off the backend worker.

**Judged by.** startup-scale-home-rail and -focus: startup.first_frame_ms (target under 500 ms), the activity_compute_start to activity_compute_done phase, counters.dir_reads.

## 6. Task 243: Bisect the draw-time drift since the GPUI landing (normal)

**Findings.** An interleaved A/B (10 pairs) found draw p50 up 13 to 27% in rail-live-large, rail-drag, focus-live-large and board (whole window, dispatch menu) between the old main and the GPUI landing; presented-to-painted improved 18%.

**Recommended approach.** Bisect with scripts/perf-ab.ps1 over the landing's commits. Suspects: accessibility roles with the cached-view replay patch, the title marquee. Fix it, or accept it and re-baseline with a note.

**Judged by.** the four suites' draw.p50_ms back within 10% of the old main, via scripts/perf-ab.ps1.

## 7. Task 244: Split the backend worker (polls, reads, writes) and carry the project in change events (normal)

**Findings.** One worker serves polls, reads and writes. Queue wait p95 is 24 us idle, 10.4 ms under 4 changes a second, and 262 ms or more during reboot resume. SessionsChanged/TasksChanged carry no project, so every subscriber re-reads every overview (4 events per subscriber under churn).

**Recommended approach.** Separate queues (or a small pool) so writes and user actions never wait behind polls; put the project (and worktree where known) in change events so subscribers re-read only what changed.

**Judged by.** live-scale-home-rail --churn 4 and scale-home-resume: counters.hist.worker_queue_wait_us.p50/.p95, counters.events_per_subscriber.

## 8. Task 245: Parse the registry once per tick and reuse SQLite connections (normal)

**Findings.** On an idle 62-worktree home: 31 TOML parses and 7 SQLite opens a second; 52 and 13 under churn.

**Recommended approach.** Cache the parsed registry keyed by file mtime (the registry watcher already knows when it changes); keep one long-lived connection per database per thread.

**Judged by.** live-scale-home-rail: counters.toml_parses and counters.sqlite_opens (target near 0 a second idle).

## 9. Task 246: Cache glyph lookups across pane frames (normal)

**Findings.** Every glyph is looked up again each frame. A dense screen's UI hop is 3.09 ms, over its 3 ms budget; paint is 1.79 ms.

**Recommended approach.** Cache shaped runs per row keyed by (text, style, font size) and reuse them while the row is unchanged.

**Judged by.** focus-typing-dense: hops.ui_read_to_presented.p50 (under 3 ms), hops.ui_prepaint_start_to_paint_end.p50, counters.glyphs_painted.

## 10. Task 247: Budget the cold worktree switch snapshot replay (normal)

**Findings.** A cold switch paints in 16.5 ms against 9.45 ms warm (p50, 40 switches).

**Recommended approach.** Replay the snapshot in visible-rows-first order and paint before the rest of the scrollback is parsed; prewarm the next likely worktree.

**Judged by.** focus-switch-cold (opt-in): switch.to_painted.p50_ms.

## 11. Task 248: Rail: keep group cached views valid on scroll and stop root re-renders (normal)

**Findings.** Scrolling re-renders all 11 project groups each frame (draw 3.9 ms); each pane frame also re-renders the shell and rail root.

**Recommended approach.** Keep group cached views valid across scroll (scroll is a transform, not new content), or virtualize the rail; stop pane notifications reaching the rail root.

**Judged by.** rail-scroll-scale: group_renders_per_frame.mean and draw.p50_ms.

## 12. Task 249: Rebuild only changed rows when output scrolls (normal)

**Findings.** Scrolling output rebuilds 7.6 rows per key against 1.2 on a still screen, though the UI hop is no worse (2.95 vs 3.09 ms).

**Recommended approach.** Track scroll as a row offset and rebuild only rows that entered the viewport or changed.

**Judged by.** focus-typing-dense-stream: values.rows_rebuilt_per_key, ui_prepaint_start_to_paint_end.p50.

## 13. Task 250: Stop the pacer presenting 15 times a second while pulses animate (normal)

**Findings.** An idle rail with pulses presents 15 times a second at 3% of a core.

**Recommended approach.** Needs a GPUI patch: animate pulses at a lower rate or only on visible items, and add a re-arm counter.

**Judged by.** rail-idle-pulsing: presents/s (aim well under 10) and CPU as info.

## 14. Task 251: Parse hidden panes' output off the UI thread (normal)

**Findings.** Three hidden panes streaming add 0.2 ms to the UI hop (1.36 vs 1.16 ms). Small now; it grows with the number of streaming panes.

**Recommended approach.** Parse hidden panes on a background thread and hand the UI a ready grid when the pane becomes visible.

**Judged by.** focus-typing-scale (opt-in): hops.ui_read_to_presented.p50, counters.hist.pump_hidden_us.p95.

## 15. Task 252: Make the agent round trip faster: split the ByteStream send/reader lock (normal)

**Findings.** ByteStream::send and the reader share one mutex, so a key can wait behind a read. Not measured: needs the isolated-guard fix.

**Recommended approach.** Separate the write and read halves so sends never wait on reads; measure first, after the guard fix.

**Judged by.** focus-typing-isolated-redraw-loaded: stdin_to_echo_frame p50/p99.

## 16. Task 253: Reproduce and patch Windows WM_PAINT starvation in the vendored GPUI (normal)

**Findings.** Not seen in the loaded runs (no key over 100 ms). An estimate from research.

**Recommended approach.** Reproduce under sustained input first; patch only if it shows.

**Judged by.** the loaded typing suites' over_33/over_100 counts.

## 17. Task 254: Gate backend polls and timers on window visibility (normal)

**Findings.** Polls and timers keep running while the window is minimised. An estimate; no suite yet.

**Recommended approach.** Add a minimised-window counter suite first, then pause polls and timers while hidden and catch up on show.

**Judged by.** a new minimised-window counter read.

## 18. Task 255: Diff view: stop the 2 s git spawn cadence and ignore build folders in the watcher (normal)

**Findings.** OIDS_TTL equals the view's POLL, so git spawns every 2 s; the recursive watcher has no ignore list. An estimate; no suite yet.

**Recommended approach.** Add a git-spawn counter first; refresh OIDs on watcher events instead of a timer; ignore target/, node_modules/, Intermediate/ and Binaries/.

**Judged by.** a new git-spawn counter.

## 19. Task 256: GPUI: present-on-input frame latency, vsync upstreaming, notify fan-out audit (normal)

**Findings.** Candidates in the vendored GPUI, not measured yet. Under load each frame can also wait a vsync.

**Recommended approach.** Try a frame-latency waitable swapchain with max latency 1 and present right after an input-driven frame; upstream the vsync fix; audit notify fan-out.

**Judged by.** ui_read_to_presented and t0_to_painted p50/p99 in focus-typing-mock and focus-typing-mock-loaded; counters.events_per_subscriber and group_renders_per_frame.mean.
