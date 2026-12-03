# 0109 — GPUI cutover readiness audit

Audited tree: `gpui-poc` at `57990fa5` (2026-11-30). This audit is read-only: no code was changed.
Paths are repo-relative. `be/` means `gpui/backend-real/src/`, and `app/` means `gpui/app/src/`.
Evidence notes from the read-only agents were re-checked by hand for every blocking call; those checks
are marked ✔.

## Verdict

| Question | Verdict |
|---|---|
| **Cutover** (P1: the GPUI app replaces the Tauri app on Windows) | **NO-GO** |
| **Local install** (the human installs the Preview beside the Tauri app and runs it on their real projects) | **NO-GO until #167 and #168 land**, and #167 meets the conditions below. After that it is a **GO with conditions** for a read-mostly side-by-side preview. |

Every surface is built, and the UI is close to parity **on the mock backend**. The shipping machinery
(installer, updater, release workflow, CI) is built and dry-run, but it has never run for real.

What stops cutover is the **real backend over the user's own data**. Apart from reads, almost every path
is refused or not yet built:
- no agent sessions on the live home;
- no task writes and no real dispatch;
- no project onboarding or worktree setup;
- no settings;
- flows only with fake CLIs;
- no conversation resume, and recovery and health that always read healthy;
- no drive verbs.

Two more things are missing: the bundle doesn't ship the `keitora` CLI or install the session hooks
(the Tauri app does), and there is no confirm before killing a running session. Most of this is loop
work, unbuilt even on the sandbox. Only the live writes (#179) are built and waiting for the human's
sign-off. So the verdict is no-go (proposal: "What go means here").

**Local install, after #167 and #168:**
- **The human could:** read every project, open managed terminals on the Preview's own `keitora-herdr`
  server, and use the diff and the board (read-only).
- **The human couldn't:**
  - change projects, tasks or settings;
  - install or upgrade dependencies, or run agent updates (deps and settings writes are sandbox-only:
    `be/settings.rs:533-536`);
  - run transfers;
  - resume a conversation (#177).

  Those stay in the Tauri app.
- **What it relies on:** the Tauri app having put the `keitora` CLI on PATH and written the session
  hooks.
  - The Tauri app writes hooks for every worktree of the active project: at startup
    (`src-tauri/src/host.rs:2395`), on project activation and on worktree changes (`host.rs:212,1004`).
  - It also writes them at each agent launch (`src-tauri/src/hooks.rs`).
  - So the Preview has hook rows only for projects the Tauri app has activated, and only while that app
    keeps running.

**Conditions #167 must meet** (two apps on the same worktrees; the review found no guard in either):
1. **No duplicate attention.** OS notifications are on for every real-backend run
   (`app/main.rs:623-624`). The taskbar badge is on in every run and counts the same rows
   (`app/main.rs:690`). On the live home, the Preview's session rows are the same hook rows the Tauri
   app reads (`be/real.rs:537-553`). With both apps open, every turn would toast and badge twice. On the
   live home, notify only for sessions the Preview runs, or keep OS notifications off.
2. **One app per worktree.** The session row is keyed only by worktree name, and the Tauri app decides
   whether an agent runs by asking its own server. Either app can start a second agent in a worktree the
   other is running. #167 refuses that or warns about it, and #168's guide states the rule.
3. **#176 lands first.** There is no confirm before Restart, Fresh or Terminate.
   - Today, on the live home, Terminate is the risk: one click ends a live lane. Restart of a live lane is
     refused (`be/sessions/mod.rs:550-554`).
   - Once #167 runs agents there, Restart is a risk too: it always starts a fresh conversation
     (`be/real.rs:1502-1512`, #177).
4. **Panes carry the hook env.** Live-home panes set `KEITORA_PANE` and `KEITORA_BIN`, so hooks and
   Antigravity report from them.
5. **Updates.** The updater is on by default in release builds (`app/updates.rs:99-114`). It is harmless
   while `gpui-preview` is unpublished, but installing an update stops the managed server, which ends
   live panes. The guide says so.

## Blocking list

Each item is filed as a keitora task, tagged `gpui`, with the reason it blocks. The list is in two parts:
- **unbuilt:** loop work inside a completion-plan row's scope, missing even on the sandbox;
- **built, waiting for sign-off:** it works on the sandbox, and only the live sign-off is owed (R1).

This answers the strongest GO-with-conditions case: that R1 deliberately parked live writes behind the
human. That covers the second part only. The first part is unbuilt.

### Unbuilt (loop work)

| # | Gap | Evidence | Blocks |
|---|---|---|---|
| **#167** (open, unclaimed) | Installed app on real projects, opt-in: live home plus managed terminals on its own bundled server, registry read-only | `be/real.rs:228-240` `Home::live` has `sessions: None` ✔; `app/focus/sandbox.rs:66-70` refuses live-home managed terminals except the smoke lane ✔ | local install, cutover |
| **#168** (active) | Local Windows installer with the sidecar, plus an install, enable and uninstall guide | the installer has never been installed (`plans/0106-gpui-packaging/smoke.md`) | local install, cutover |
| **#170** | Real backend: project onboarding, legacy import, worktree discovery, set and create on the live home (registry writes, behind a sign-off) | `be/real.rs:1612-1634` all `not_yet` ✔ | cutover |
| **#171** | Real backend: settings (`get_settings`, project and user saves, `set_skip_permissions`, commit to project) | `be/real.rs:1942-1960` all `not_yet` ✔; drawer shows a load error for Project, User, Providers and Dispatch steps | cutover |
| **#172** | Real backend: dispatch that types into a running session (today it only reserves and queues, even on a sandbox) | `be/tasks.rs:247-271` ✔ | cutover |
| **#173** | Agent-update wiring: the pane's update-hint button opens the dialog, and restart-after-update restarts | hint is `UiStub::AgentUpdate` (`app/focus/mod.rs:1819-1823`); restart a no-op (`plans/0096-gpui-banners/parity.md:75-76`) | cutover |
| **#174** | Real backend: drive verbs `send`, `reset`, `wake`, `swap` and the `drive_turns` that `keitora wait` reads | `plans/0104-gpui-flows/parity.md:33-36` ✔ | cutover |
| **#175** | Ship the `keitora` CLI in the GPUI bundle, install it with the first-run CLI prompt, and write the session hooks as the Tauri app does: for every worktree of the active project at startup, on activation and on worktree changes, and at each agent launch | Tauri: `src-tauri/tauri.bundle.conf.json:4` ✔, `src-tauri/src/cli_install.rs`, `src-tauri/src/hooks.rs` (installer lives only there ✔); nothing in `gpui/` or `crates/keitora-core` ✔ | cutover (a GPUI-only machine gets no session rows) |
| **#176** | Confirm before Restart, Fresh or Terminate of a running session | `app/rail.rs:1318-1329` calls `session_restart` / `session_terminate` directly ✔; React confirms (`src/components/TerminalPane.tsx`, `src/lib/resumeNotice.ts`) | cutover; **a prerequisite of #167** |
| **#177** | Resume and recovery on the real backend: Restart resumes and Fresh starts new, a resume store (#103's row), recovery that reports and resumes | `be/real.rs:1502-1512` ignores `fresh` ✔; `daemon_recovery` always healthy (`:1456-1458`) ✔; `recovery_resume_now` a no-op (`:1729-1732`) ✔; `plans/0103-gpui-real-terminals/proposal.md:306` | cutover; local install needs at least the confirm (#176) |
| **#178** | Health findings on the real backend (#102 and #115 rows) | `health_list` returns `empty()` (`be/real.rs:1462-1464`) ✔, so Health always reads "no issues" | cutover |

### Built on the sandbox, waiting for live sign-off

| # | Gap | Evidence | Blocks |
|---|---|---|---|
| **#179** | Live-home writes behind a sign-off: task writes (claim, done, create, edit, dispatch reserve, release), and the flows on real CLIs (transfer, switch agent, agent update) | writes refused off a sandbox (`be/tasks.rs:86-100`) ✔; flows run with fake CLIs on a sandbox (`plans/0104-gpui-flows/parity.md:23-24,37-39`) | cutover |

**Dependencies:**
- #170, #172, #174, #177, #178 and #179 build on #167's live-home server and its read-only rules.
- #170 and #179 need a live-write sign-off from the human (R1).
- #176 lands before #167 launches agents. The orchestrator lands it first, so it is no longer a DB gate on #167.
- #174 needs one drive-request server per home. GPUI serves requests only on a sandbox today, so there is
  no race yet.

### Priority for a daily driver

The goal here is narrower: the installed Preview becomes the human's daily driver on their real
projects, with #167 landed. It doesn't need everything cutover needs. Sizes are S, M or L.

| Task | For a daily driver | Size | Why |
|---|---|---|---|
| #176 | **Must** | S | One click ends a live lane today |
| #177 | **Must** | L | Restart and Fresh both start fresh, there is no resume store, and recovery does nothing, so every restart or reboot loses the conversations |
| #175 | **Must** | M | Without the Tauri app running, the Preview has no hook rows: no session state, no attention |
| #179 | **Must** for task writes; the real-CLI flows can come later | M | Without it the board is read-only. Mostly guard work plus the human's sign-off |
| #172 | **Must** | M | The board's main action only queues today |
| #170 | Nice to have, until Tauri is uninstalled | L | Add projects and worktrees in the Tauri app meanwhile. Registry writes need a sign-off design |
| #171 | Nice to have | M | Settings change rarely; use the Tauri app or the config files meanwhile |
| #174 | Nice to have | M | Matters only for cross-worktree driving |
| #173 | Nice to have | S | Agents can be updated from the Tauri app or by hand |
| #178 | Nice to have | S–M | "No issues" is misleading, but it doesn't stop work |

Suggested order: #176, then #175 and #177 in parallel, then #179's task writes, then #172. The
orchestrator cleared #176 as a gate on #167, so the two run in parallel, and #176 lands first.

**Pending, not blocking:**
- **#152** (landed during the audit, `3a95743b`, `9c8ee7f4`, `2400d055`): the sandbox runs only the
  compiled fake agent, and the sandbox's fakes are refreshed on every run.
  - Only a sandbox's server spawn now starts from a cleared env.
  - The live shell's server inherits the app's env, minus the variables it scrubs, as before
    (`9c8ee7f4`).
  - So #167 decides the live-home pane env itself. Condition 4 above (`KEITORA_PANE` and
    `KEITORA_BIN`) still stands.
- **#166** (landed during the audit, `49ce8e80` and `880de894`): a src-tauri supervisor fix. When its
  own child exits early, `Supervisor::start` now adopts the server that won the socket. It is Tauri-side
  production code, landed after the audited head, so §6 doesn't cover it.

## 1. Decisions P1–P14, R1–R4, the recorded user decisions, and the ADRs

| Decision | Verdict | Evidence |
|---|---|---|
| R1 real backend sandboxed until sign-off | Honoured | Default `BackendChoice::Mock` (`app/cli.rs:547`); `--backend real` alone refused (`be/launch.rs:1-11`); `--live-home` needs `KEITORA_GPUI_LIVE_HOME=signed-off`; live-home managed terminals limited to the smoke lane (`app/focus/sandbox.rs:66-70` ✔) |
| R2 extract, don't rewrite | Honoured | `crates/keitora-core` holds activity, deps, diff, drive, perf, projects, recovery and transfer; `src-tauri` re-exports them. The hooks and CLI installer stayed in `src-tauri` (#175) |
| R3 cargo-packager, reuse discovery and minisign | Honoured, with recorded departures | NSIS and App+DMG (`gpui/bundle/src/plan.rs:102-106`); static `latest.json` on `gpui-preview` (recorded at `plans/gpui-poc-completion.md:115`, ADR-0002 notes) |
| R4 AccessKit | Code in; parity check owed | `app/a11y.rs` plus patches `gpui-pre/0002`, `gpui-base/0001-0003`, `gpui-component/0001-0004`; Narrator smokes all unchecked |
| P1 destination | This audit | — |
| P2 Tauri keeps working | Honoured | `src-tauri` is still a workspace member; `ci.yml` keeps the 3-OS Rust and frontend jobs; green at the audited head and again after rebasing onto #166's fix (§6) |
| P3 rebase on `main` | Honoured, with nothing to do | `main` = `origin/main` = merge-base `ade9e4a`, so no main commit is missing. No merge commits since the completion plan (`c16913a7`) |
| P4 slices | Honoured | 0101 expand → 0113 rail, 0114 board, 0115 activity, 0116 deps, 0117 diff, 0104 flows |
| P5 one contract suite, two adapters | Honoured | `backend_contract!` (`gpui/backend/src/contract.rs`) on mock (`gpui/backend/src/lib.rs:74`) and real (`be/real_tests.rs:139`); also `settings_contract!` (`be/real_tests.rs:1173`) and `flows_contract!` (`:1897`) on both, and `updates_contract!` on the mock and the release updater (`gpui/updater/src/release.rs:741`) |
| P6 sandbox home | Honoured | `scripts/gpui-sandbox.ps1`; sandbox confined before anything opens (`app/main.rs:272-280`) |
| P7 separate identity, compatible key and manifest | Honoured | App id `com.keitora.gpui-preview` (`app/shell/brand.rs:7`); own install and data folders (`app/shell/identity.rs`); channel `gpui-preview` (`gpui/updater/src/manifest.rs:21`); public key identical to Tauri's (`gpui/updater/src/verify.rs:21`). **Open:** version `0.1.0` against Tauri `0.5.2` (`gpui/app/Cargo.toml:3` ✔), so a cutover manifest would read as older. This is a cutover-time step (`plans/0106-gpui-packaging.md:213-215`) |
| P8 perf budgets | **Partly**: first frame missed | §5 |
| P9 vendored patch sets | Mostly honoured | `perf/gpui-patches/*`, `perf/herdr-patches/*`, `gpui/vendor/*` with notices and flags. `apply.ps1 -Check` is not in CI. Upstream PRs are owed to the user |
| P10 macOS/Linux | Configured, never run | `ci.yml` 3-OS matrix; compile cross-check from Windows only; macOS and Linux smokes unchecked |
| P11 Radix parity, Narrator | Owed | §7 E |
| P12 `/tdd`, `/prototype` | Honoured | `prototype/*` branches; verdicts in `plans/0111-gpui-updater.md`, `plans/0089-gpui-ui-latency.md` |
| P13 `/research` | Mostly honoured | Research notes for the updater, packaging and AccessKit; the DXGI findings sit inline in `plans/0089-gpui-ui-latency/results.md` |
| P14 `/retro` | Not done | It was a recommendation only the user can invoke; no artifact |
| No MSI | Honoured | `plan.rs:102-106` |
| No Frames fallback | Honoured | `--terminals scratch` refused (`app/cli.rs:116-127`) |
| S5 GPUI-only | Honoured | managed home `<data>\herdr` (`gpui/terminal/src/managed.rs`); exact build-id gate (`crates/keitora-core/src/herdr_bundle.rs`, `plan.rs:281-316`). The Tauri app still runs stock herdr: `tauri.conf.json`, `stage-sidecars.mjs` and `release.yml` are unchanged since `ade9e4a`, and nothing in `src-tauri/src` names `keitora-herdr`. (`src-tauri`'s logic did move into the core crates, per R2) |
| ADR 0001 (seam and slices) | Honoured | as P4 and P5 |
| ADR 0001 (renders over keitora-herdr) | Honoured in code; consequences owed | the pane is fed only by `ByteStream::pump`; Zig is pinned in the release. **Owed:** fork hosting (`scripts/herdr-fork.json` `"repo": ""` ✔), the naming check with outside counsel, a macOS fork build. **Housekeeping:** two ADRs share the number 0001 |
| ADR 0002 | Honoured | as P7 |
| ADR 0003 | **Partly** | "Release builds must name which patches they include": only perf reports record them (`app/platform_frames.rs`, `app/perf.rs:97`); `bundle-summary.json` (`gpui/bundle/src/summary.rs:28-38`) and `latest.json` don't. Not blocking; filed as a follow-up below |

## 2. Task rows

The roadmap tasks #82–#87, every row of the completion plan (#88–#112) and every follow-up up to #166
have landed on `gpui-poc`,
except those listed below. Commits are cited in the evidence notes. The full row-by-row record is under
"Row evidence" at the end.

**Landed work the task DB still shows open** (for the orchestrator to close):
- #147 (`ba232365`);
- #153, #157 and #158 (fork commits inside the pin `c8f8f06`);
- #162 (fork `9285594`, `ee2b160`, `c8f8f06`; pin bump `85efc727`, plan `b1b7207c`).

**Departures from rows, as recorded by their own plans:**
- **#101:** only the expand step. The other modules moved in slices #113–#117 and #104, per P4.
- **#103:** no resume store, so real agent conversations don't resume
  (`plans/0103-gpui-real-terminals/proposal.md:306`). This is part of #177 and #167.
- **#104:** "end to end" only on a sandbox with fake CLIs. Drive verbs are refused (#174).
- **#107:** compile-checked from Windows only. The release builds `keitora-herdr` for Windows only
  (`plans/0107-gpui-macos-linux/proposal.md:213`).
- **#111:** the channel departure is recorded in the row itself.
- **#99:** the grid caps live panes at 4 (`app/focus/mod.rs:120`, D3 of `plans/0099-gpui-grid/proposal.md`).

## 3. Parity checklist against the Tauri app

Status key: **P** parity · **PD** parity with a documented departure · **PART** partial · **MISS**
missing. "On real" refers to the gaps in the blocking list.

### Views and flows

| Surface | Status | Notes |
|---|---|---|
| Rail (groups, lanes, chips, drag, dock, sticky header, marquee) | PD | 2 px drag threshold, no lift animation (`plans/0084-gpui-rail/parity.md:25`); group-open animation cut (`:19`); marquee is implemented (`app/marquee.rs`) though that parity doc still says "cut" |
| Focus pane (byte stream, overlays, Launch/Retry) | P | on real: #167 |
| Board, dispatch menu, Inspector, tag filter | PD | no card tilt or keyboard drag; dispatch menu covers it. On real: #172, #179 |
| Grid | PD | cap of 4 live panes |
| Diff viewer | PD | **no text selection or copy in the diff body** (`plans/0094-gpui-diff-viewer/parity.md:46-47`) |
| Top bar | P | |
| First-run onboarding screen and deps step | PART (undocumented) | the rail's "No projects" plus Add project stand in; deps are reachable from the drawer |
| Config-error card with Retry; picker for a project with no worktrees | PART (undocumented) | the stage shows the error; the picker comes only from the drawer |
| Add project / create worktree / worktree picker | P (UI) | on real: #170 |
| Transfer and switch agent | PD | no transcript preview, switch confirm or Copy diagnostics (`plans/0097-gpui-pane-overlays/parity.md:34-39`). On real: #179 |
| Drive banner and menu | P (UI) | CLI verbs: #174 |
| Agent update dialog, banner and pane hint | PD / PART | no embedded pane; hint button and restart are stubs (#173) |
| Terminate / restart / launch / resume | PART | **no confirm (#176)**; Restart and Fresh both start fresh, no resume (#177); no resume notice line |
| Daemon restart, stop-all on quit | P (UI) | |
| Drag-drop of OS files onto a pane | P | `app/focus/pane.rs:1522-1541` |
| Links, copy/paste, search | PD | OSC 8 partial (herdr strips it), no auto-scroll while selecting, no alt-screen search (`plans/0085b-gpui-selection-links-search/parity.md`) |

### Dialogs, overlays and banners

| Item | Status |
|---|---|
| Confirm, RestartDaemon, QuitConfirm (in-app), TaskForm with tag suggestions | P |
| DepsUpgrade, AgentUpdate, WorktreePicker | PD |
| Attention toasts plus OS notifications and badge | PD (a click goes to Focus) |
| Toast | PD (no swipe, F8 or Esc) |
| Update banner | P |
| Recovery banner | PART: the UI is at parity, but the real backend always reports healthy and its resume is a no-op (#177) |
| AgentUpdate banner | PD (restart is a no-op: #173) |
| Drive banner, PerfOverlay, KeybindingHelp, TerminalSearch | PD |
| FontSizeHud | P |
| XDG leak notice | MISS. It doesn't apply to the GPUI app (a Tauri-era migration note) |
| `keitora` CLI install prompt | MISS (#175) |

### Settings drawer

Appearance (all themes), Updates, Agent CLI updates, Dependencies and Daemon are at P or PD. Project,
User, Providers and the dispatch-steps editor are P in the UI, but they **show a load error on the real
backend** (#171). Health is P in the UI, but **`health_list` is empty on the real backend**
(`be/real.rs:1462-1464` ✔), so it always reads "no issues" (#178). Dependencies and Agent CLI updates
work on a sandbox only; on the live home their writes are refused.

### Keymap

Every row of `src/lib/keybindings.ts` has a GPUI binding (`app/keymap.rs:131-157`). The table is an
exhaustive match over `keymap::Command`. GPUI adds F6 and Shift+F6 region cycling. **Parity.**

### Shipping

| Area | Status | Owed |
|---|---|---|
| NSIS installer (per-user, no MSI), Authenticode wiring | Built and checked by script; never installed | install, upgrade and uninstall smoke; certificate and secrets |
| macOS DMG and app bundle, codesign and notarize | Configured; never built on a Mac; **no `keitora-herdr` in the macOS release** | Mac hands-on |
| Updater (Tauri `latest.json`, minisign, install and relaunch) | Built; tested against a mock server only | updater smoke |
| Release pipeline (`gpui-release.yml`, `gpui-promote.yml`) | Built; dry-run script exists; **never run** | fork hosting, GPUI on `main`, first `gpui-v` tag |
| CI, 3 OSes, Linux packages, fxc | Configured (the Linux leg is `continue-on-error`, `ci.yml:44`); mirrored by `scripts/ci-local.ps1`; never run on GitHub | first real run |
| Sidecar pin and build-id gate | Done on Windows | live managed-server smoke from an installed build |
| `keitora` CLI and hooks | **Missing** | #175 |
| Single instance, notifications, badge, close guard, window state | Done | Mac checks |
| Accessibility | Built (AccessKit plus patches) | Narrator passes |
| macOS / Linux | Compile-checked only | smokes |

## 4. Open and backlog gpui tasks

| Task | State | Blocking? | Why |
|---|---|---|---|
| #167 | open, high | **Yes** | local install and cutover (real projects) |
| #168 | active, high | **Yes** | local install (installer plus guide) |
| #152 | landed (`2400d055`, plan `21df1d71`) | No | sandbox fake switch; the live shell keeps the app's env |
| #166 | done (landed `880de894`) | No | Tauri-side supervisor fix (production code), after the audited head |
| #169 | open | No | src-tauri flaky boot test; Tauri-side, test-only |
| #165 | open in the DB (cancelled, then unclaimed) | No | Investigated: the live `keitora.toml` rewrites were the human's own project switches, not a test. Close it |
| #147, #153, #157, #158, #162 | open in the DB | No | landed (§2); close them |
| #154 | open | No | fork, Unix-only integration tests |
| #160 | backlog | No | real-backend refactor |
| #161, #163 | backlog | No | fork test waits |
| #164 | backlog | No | live-home reseed only when a registry read fails |
| #170–#179 | new | **Yes** | blocking list |

## 5. Performance and memory

| P8 budget | Latest | Verdict |
|---|---|---|
| Keystroke UI hop < 3 ms p50 @ 240 Hz | `frame_read_to_painted` p50 2.39 ms (mock), 2.49 ms (isolated `keitora-herdr`) | Met |
| Idle CPU < 1 % (no pulses) | `rail-idle-reduced` 0.16 % | Met |
| First frame < 300 ms | rail 350.4 / 338.6, focus 344.1, board 355.4 ms (`gpui/results/baselines.json` ✔, 2026-11-29) | **Not met.** `plans/0091-gpui-render-budget/perf.md` puts the floor at about 305–320 ms of driver and platform start (NVIDIA device creation dominates). Its "about 18 ms of app work" figure comes from a 317.9 ms run, so the gated suites (mock backend) sit about 21–38 ms above that run |
| Memory < 60 MiB, every surface | `all-surfaces` 40.55 MiB | Met, on a narrower scope: focus, board and a toast on mock. The `diff` suite alone is 43.65 MiB. No settings, dialogs, grid or real backend |
| Regression gate 10 % | `threshold_pct: 10`, enforced locally | Honoured; CI perf is warn-only |

**Recommendation on first frame:** not blocking, **but only with the human's explicit waiver** (§7 A).
P8's "report the floor" clause covers only the keystroke hop, and the proposal treats an unhonoured
P-decision as no-go. The measured floor is mostly graphics-driver start, and no React startup number
exists to compare against.
- Ask: accept a budget of about 360 ms on this machine;
- or keep 300 ms and file the startup work.

**Against the React app:**
- The only like-for-like figure is memory, from the spike: about 31 MB for the GPUI spike against 205.9 MB
  for the installed Tauri app, 84 % of it WebView2 (`plans/0082-gpui-spike/findings.md`, 2026-11-28).
- The UI-to-UI keystroke comparison needs the human's `KEITORA_LATENCY_PROBE` numbers, which are still
  owed.
- Today's typing figures compare the servers, not the UIs: stock herdr Frames
  `echo_nowrap` 24.0 ms p50 (`gpui/results/perf-typing-stock-isolated.json`) against `keitora-herdr`
  `stdin_to_echo_frame` 0.36 ms in the same run (`fdc83962`), and 0.28 ms in the gated baseline.

**Perf owed to the orchestrator's quiet pass:**
- No full gate has run since `b8d5e415` (2026-11-29), across about 450 later commits.
- The marquee and a11y suites were deferred, and `grid-live-large` has no baseline.
- No release-build numbers exist on the real backend.

This audit ran no perf: lanes were running, so the numbers would be noise.

## 6. Validation at the audited head

Run on `57990fa5`, with `KEITORA_CONFIG_HOME`, `KEITORA_HOME` and `KEITORA_GPUI_DATA_DIR` pointed at
scratch and every `HERDR_*` stripped.

Run on 2026-11-30; every step exited 0.

| Step | Result |
|---|---|
| `cargo fmt --all --check` | pass |
| clippy `-D warnings`: all targets; bins; all targets with `keitora-gpui/perf,keitora-gpui/screenshot` | pass, all three |
| `cargo test --workspace -j 4 --locked --no-fail-fast` (src-tauri included) | 6920 passed, 0 failed, 17 ignored |
| `cargo test --workspace --bins` with the perf and screenshot features | 1357 passed, 0 failed, 1 ignored |
| `yarn test` | 1480 passed (77 files) |

**Land prep:** the branch was rebased onto `gpui-poc` `21df1d71`, which added #166's supervisor fix
and #152, and the same validation was rerun. Every step passed:
- `cargo test --workspace`: 6924 passed, 0 failed, 17 ignored;
- bins with features: 1357 passed;
- `yarn test`: 1480 passed;
- fmt and the three clippy runs: clean.

Perf is deferred to the orchestrator's quiet pass.

## 7. Owed to the human (consolidated)

The list is de-duplicated across every "owed" section in `plans/*`. Only one item is recorded as done:
the live-home plain-shell smoke (`plans/0132-gpui-live-home-terminals/evidence/README.md`, 2026-11-30).
Items are ordered by weight for the cutover decision.

**A. Sign-offs and decisions**
1. The real-terminals sign-off file still has its boxes unchecked. Authority for the live home was given
   and recorded (`plans/0132-gpui-live-home-terminals/proposal.md:7`), but Part 1, the interactive
   sandbox run, has no recorded completion (`plans/0103-gpui-real-terminals/signoff.md:44-86,203-207`).
2. The flows sign-off Part 1, with fake CLIs on a sandbox (`signoff.md:140-201`). Part 2, with a real
   Claude and Codex in a scratch worktree, waits on #179 (`signoff.md:188-199`).
3. Live-write sign-offs for #170 and #179: registry, tasks and real CLIs on live data (R1).
4. The cutover itself, the update channel, and user-data migration: keep `.keitora` or migrate it
   (P1; fog in the completion plan).
5. The GPUI version scheme, so a cutover manifest reads as newer than Tauri `0.5.2` (ADR-0002). Until a
   macOS `keitora-herdr` exists, the cutover manifest keeps macOS pointing at Tauri builds.
6. A waiver, or not, for the first-frame budget miss (§5).

**B. Release and signing**
1. Land the GPUI app on `main`. Both workflows run from there, so this gates every release item
   (`plans/0112-gpui-release/owed.md:18-19`).
2. Host the `keitora-herdr` fork and set `repo` in `scripts/herdr-fork.json`. The pin is now `c8f8f064`;
   `owed.md` still names `068a2189`.
3. A Windows code-signing certificate and the `WINDOWS_CERTIFICATE_PFX` / `_PASSWORD` secrets. Without
   them the installer ships unsigned and SmartScreen warns.
4. Confirm the macOS and updater secrets for the preview (`MACOS_*`, `APPLE_API_*`,
   `TAURI_SIGNING_PRIVATE_KEY*`).
5. Create the first `gpui-v<version>` tag, inspect the draft (six files), and promote it with
   `gpui-promote.yml`.
6. Fast-forward the fork's `keitora` branch to the pin.

**C. Live smokes**
1. Managed terminals from an **installed** Preview: the server in `<data>\herdr`, hooks find
   `keitora-herdr`, quit leaves the server running, the next launch adopts it, the user's herdr is
   untouched (`plans/0126-gpui-keitora-herdr/owed.md:5-9`). #168's guide should carry this.
2. Byte-stream terminal feel against real ConPTY: flicker on pane switch, scroll and cursor, selection,
   search, live pill (`plans/0086-terminal-latency-ceiling/04-pane-switch.md:266` and S3/S4 notes).
3. Rail live update within about 2.5 s after `keitora session busy`
   (`plans/0113-gpui-rail-backend/proposal.md:251-253`).
4. Background attention through the real hook command: the hook's worktree derivation, and whether the
   OS shows the toast (`plans/0129-gpui-overview-rows/research/refine-1.md:254-255,321-322`). No sign-off
   file lists it.
5. A non-US keyboard layout: `?` and Ctrl+digit on AZERTY (`plans/0098-gpui-keymap/proposal.md:376-378`).
   No sign-off file lists it.
6. The real-app look of banners and overlays, and typing with an overlay open
   (`plans/0096-gpui-banners/000-prompt.md:98-102`).

**D. Install, update and uninstall (Windows)**
1. Install, upgrade and uninstall: AUMID, Start menu, toast and badge, the Tauri app left untouched,
   uninstall with and without data (`plans/0106-gpui-packaging/smoke.md`).
2. The same with the sidecar: the installer and uninstaller stop the managed server and replace or remove
   `herdr\` (`plans/0126-gpui-keitora-herdr/owed.md:10-12`).
3. The updater smoke, about 30 min, including its negative cases (`plans/0111-gpui-updater/smoke.md`).
   Keep the real updater key away from agents.
4. A known leftover: the AUMID registry key stays after uninstall (`smoke.md:40-42`).

**E. Accessibility (Narrator)**
1. The main pass, about 30 min, including the settings drawer section
   (`plans/0108-gpui-a11y/narrator-smoke.md`).
2. The follow-ups pass, about 20 min: cached-view nodes and menu roles
   (`plans/0131-a11y-followups/narrator-smoke.md`).
3. Board roving selection, about 10 min (`plans/0141-a11y-board-roving/narrator-smoke.md`).
4. Keyboard reach (`plans/0140-a11y-keyboard-reach/proposal.md:132`).
5. The top bar, banner and toast stops from #144 are in no checklist yet. Add them to pass 1.

**F. CI first run**
1. The first GitHub run of `ci.yml` and `gpui-release-check.yml` on macOS, Linux and hosted Windows:
   apt list, non-Windows `cfg` twins, fxc on the hosted image, cache sizes
   (`plans/0110-gpui-ci-parity.md`).
2. Warm the release caches with a manual run on `main` (`plans/0112-gpui-release/owed.md:31`).

**G. macOS (hands-on, Apple silicon)**
1. Everything in `plans/0107-gpui-macos-linux/smoke.md`, 25 steps: build, Metal present, typing feel,
   managed server, single instance, Dock badge, DMG, sign and notarize, updater swap.
2. A macOS `keitora-herdr` build in the release. This is engineering work, not a check; it is needed
   before any macOS cutover. P1 scopes cutover to Windows.

**H. Linux**
1. The informational smoke (`plans/0107-gpui-macos-linux/smoke.md:104-119`).

**I. Perf numbers**
1. Tauri `KEITORA_LATENCY_PROBE` numbers for the UI-to-UI keystroke comparison
   (`plans/0088-gpui-perf-harness/latency-probe.md`). This restarts the live Keitora, so only the human
   can do it.
2. macOS and Linux perf were never taken.

**J. Legal**
1. The naming check for distributing the herdr-derived `keitora-herdr`. This is general information, not
   legal advice: confirm with outside counsel before any public release
   (`plans/0126-gpui-keitora-herdr/owed.md:13-15`).

## 8. Non-blocking follow-ups

These are listed, not filed:
- The perf overlay on the live home doesn't attribute agent processes to panes (partial).
- Text selection and copy in the diff viewer.
- Copy diagnostics and a switch confirm on a failed transfer.
- A first-run onboarding screen and deps step; the config-error card with Retry.
- ADR-0003 release naming: list the patch sets in `bundle-summary.json` and the release notes.
- `apply.ps1 -Check` in CI.
- Renumber one of the two ADR 0001s.
- Refresh stale docs:
  - `plans/0084-gpui-rail/parity.md`: marquee, deps line, error toasts;
  - `plans/0087-gpui-board/parity.md`: "+ New", Inspector;
  - `plans/0105-gpui-app-shell/parity.md`: the quit prompt is in-app; macOS has a badge;
  - `plans/0095-gpui-settings/parity.md`: the agent-update run is served on a sandbox;
  - the `app/shell/badge.rs:4` doc;
  - the pins named in the 0112 and 0126 `owed.md` files.
- The memory suite covering every surface (settings, dialogs, grid).

## Row evidence

Per-task evidence (plan, commits, departures, owed items) was gathered by the read-only agents and
re-checked for every blocking call. Summary:
- **Landed with commits on `gpui-poc`:** #82–#108, #110–#151, #155, #156 and #159.
- **Landed in the fork, inside the pin `c8f8f06`:** #138, #146, #148, #149, #153, #157, #158 and #162.
- **Still running:** #168. #152 and #166 landed during the audit. **#167** is open and not yet claimed.
- **Investigated, not a bug, but still open in the DB:** #165. Close it.
