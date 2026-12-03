# gpui-poc — finishing the port

This plan follows `plans/gpui-poc-report.md`. That work delivered the herdr latency patches, the rail, the
focus/terminal view and the board, all on the mock backend. This plan finishes the GPUI port to the point
where it can replace the Tauri app. The work runs as a `/loop` of `/workflow`s on the local trunk
`gpui-poc`.

## Ground rules (standing)

- **Local only.** Never push and never open a PR.
- **Linear history.** Each workflow branches from `gpui-poc`, rebases onto it, and lands as a
  **fast-forward**. There are no merge commits from here on; earlier merge commits stay as they are.
- **Each workflow:**
  - a thorough automatic refine at 2A (a fact check plus an adversarial review)
  - open questions settled with a recommendation that is then taken
  - auto-advance
  - the local `/code-review high` and `/simplify` before landing
  - a parity file per surface
- **Safety:**
  - Never disturb the live herdr server or its Sessions.
  - Live terminals use only Scratch panes and the owned-pane guards; patched or forked herdr runs only on
    isolated servers.
  - Never write the live `.keitora` state without the user's sign-off (see R-decisions below).
  - Kill processes only by PID.
  - Run builds with `-j 4`. Running games don't block builds; UnrealBuildTool, `cl.exe`, `link.exe` and
    low RAM do.
  - This repo is public: placeholder names only, no plan IDs in code or commit messages.
- **Coordination with task #86** (`keitora-herdr` and the byte-stream feed, in another worktree). It owns:
  - the terminal pane's feed (`TerminalPane::feed`)
  - `ScrollSeam` and client-side scrollback
  - selection, search and the live tail on local history
  - the cursor hold
  - distributing the herdr fork (sidecar, discovery, hooks PATH, CI and Zig, signing)

  Tasks here don't edit those areas. Any task that needs them is blocked on #86.

## Decisions (recommended defaults; the user can override them)

- **R1. The real backend runs in a sandbox until sign-off.** The GPUI app's real backend points at a
  separate `KEITORA_HOME` (a sandbox copy of the config, with placeholder projects and repos) and at an
  isolated herdr server. Running it against the live Keitora home and the live herdr requires an explicit
  user sign-off at that task's review gate.
- **R2. Extract the backend; don't rewrite it.**
  - Move `src-tauri`'s Tauri-free logic into library crates (`keitora-core` and friends), using the
    existing `EmitSink` seam.
  - `src-tauri` becomes thin glue and keeps compiling, so the React app and `cargo test --workspace` stay
    green on `gpui-poc`.
  - The GPUI app gets a `RealBackend` adapter that implements the existing `Backend` trait.
- **R3. Packaging uses `cargo-packager`:** NSIS on Windows, and DMG plus app bundle on macOS. The updater
  reuses the existing GitHub-release discovery and minisign verification. Bundling the herdr sidecar comes
  from #86's stage S5.
- **R4. Accessibility uses GPUI's AccessKit support** (merged in May 2026). Labels come from the ported
  label logic, aiming at the parity that React and Radix give today.

## Work (keitora tasks; dependencies in brackets)

### Phase A: remaining surfaces (mock backend)

| Task | Scope |
|---|---|
| #90 **Toasts and notices** | A GPUI toast system: info, success, error, action buttons, and de-duplication. It replaces the stderr messages and inline notice lines in the rail, the terminal pane and the board. Attention toasts that jump to a worktree are included. |
| #92 **Dialog framework + 6 dialogs** [toasts] | Built on gpui-component `Dialog`: Confirm, QuitConfirm (with the window close guard), RestartDaemon, AddProject, WorktreePicker, CreateWorktree. Each one replaces the "recorded confirm" stubs. |
| #93 **Task Inspector + TaskForm** [dialogs] | The board's Inspector panel (view and edit a task, deps, log) and the New/Edit task dialog, against new mock task methods. |
| #94 **Diff viewer** | A nested file tree with compact folders, virtualised diff rows, tree-sitter highlight spans (from `src-tauri/src/diff`, reached through a backend seam; mock data first), and a configurable diff base. |
| #95 **Settings drawer** [dialogs] | Appearance (all 9 themes, the terminal palette, font size), providers, deps (install, upgrade, doctor; DepsUpgrade and AgentUpdate dialogs), the health panel, and the dispatch-step editor. |
| #96 **Banners and overlays** [toasts] | The app update banner, the agent update banner, the recovery banner, the perf overlay, and the keybinding help. **Pane-level overlays** (DriveBanner, agent update hint, transfer overlay) are a separate task [#86]. |
| #97 **Pane overlays** [banners, #86] | DriveBanner, the agent update hint and the transfer overlay inside the terminal pane, after #86's stage S3 lands the new feed. |
| #98 **Full keymap** | All of `keybindings.ts` (46 tests) as GPUI actions and key contexts, including the project cycle, view switching, zoom, search, and the Ctrl+N lane/project chords, plus a help overlay. |
| #99 **Grid view** | The stage's 2-column grid of visible panes, honouring the owned-pane cap and lazy sizing. |
| #100 **Rail parity gaps + attention rules** | The tile turning into a chevron, a sticky header, a marquee for long titles, scrolling the selected lane into view, keyboard reorder, and a port of `attention.ts` (47 tests) to replace the mock-fed attention. |

### User decisions recorded during the loop

- **No MSI.** Windows ships the NSIS `.exe` installer only, and macOS the DMG, matching today's outputs. This
  applies to #106 and #112.
- **No Frames fallback.** `--terminals scratch` against a stock live herdr gets no Frames fallback once #86
  lands; testing uses the shipping path, `keitora-herdr`. So:
  - #118 moves the live smoke and the stock-comparison perf suite onto isolated servers, and is blocked on
    #86.
  - #103 builds on `keitora-herdr`.
  - The packaged managed-server path is #86's S5 follow-up.
- **S5 is for the GPUI app only (2026-11-29).** The GPUI app bundles `keitora-herdr` and runs it as its own
  managed server in a dedicated Keitora-owned home (`<GPUI data folder>\herdr`). The Tauri app keeps stock
  herdr, unchanged; switching it stays a cutover decision. Done in #126: the bundled build sits in the
  install's `herdr\` folder (with its exact `conpty\` set), is pinned by `scripts/herdr-fork.json` and gated by
  an exact build-id match, and runs only behind `--terminals managed` until #103's real-use sign-off.

### Phase B: the real backend

| Task | Scope |
|---|---|
| #101 **Extract the backend core** | Move projects and registry, activity, health, deps, drive, transfer, perf, diff, the updater's discovery and the agent updates into Tauri-free crates. `src-tauri` becomes glue. All Rust tests stay green and the React app still builds. |
| #102 **RealBackend adapter** [extract] | Implement `Backend` over the core crates with an event bridge, behind `--backend real`, sandboxed per R1. Covers projects, worktrees, sessions, tasks, activity, health, daemon status and stats, deps and drives. |
| #103 **Real terminals** [RealBackend, #86] | Session panes on the real backend through #86's byte stream, with launch, terminate, restart and resume. Sandboxed per R1. |
| #104 **Transfer, drive and agent-update flows** [RealBackend, pane overlays] | Claude↔Codex transfer, driving other worktrees, and agent CLI updates, end to end. |

### Phase C: shipping

| Task | Scope |
|---|---|
| #105 **App shell** [toasts] | A single instance, saved window state, native Windows toast notifications with click-to-focus, the taskbar badge count, and the close guard. |
| #106 **Packaging and signing** [shell, #86] | `cargo-packager` (NSIS on Windows; DMG plus app bundle on macOS), code signing (Windows Authenticode and macOS codesign plus notarization, using the same secrets layout as today), and a local bundle script. The herdr sidecar comes from #86 S5. |

### Phase CI: CI and release parity (added at the user's request: Tauri's architecture as the model)

What exists today (Tauri): `.github/workflows/ci.yml` runs fmt, clippy and test on 3 operating systems,
plus the frontend job. `release.yml` turns a tag into an NSIS installer and a DMG, `tauri-plugin-updater`
artifacts signed with minisign (`TAURI_SIGNING_PRIVATE_KEY`), and a GitHub release. The updater's release
discovery is already custom Rust (`src-tauri/src/updater/`); only download, verify and install come from
the plugin.

| Task | Scope |
|---|---|
| #110 **CI parity for the GPUI app** | `ci.yml` jobs for every GPUI crate on Windows, macOS and Linux, including GPUI's Linux system packages (xkbcommon, fontconfig, wayland, x11) and fxc on Windows release builds. Keep the React/Tauri jobs green for as long as both apps exist. The workflows are **validated locally** with actionlint and a `scripts/ci-local` dry run that mirrors each job. The first real GitHub run is owed to the user. |
| #111 **Self-updater (Tauri-style)** [shell] | Port the updater's design in plain Rust:<br>- a `latest.json` manifest (version, notes, per-platform URL and minisign signature), discovered by the existing GitHub-release code<br>- a download with progress, then minisign verification against the embedded public key<br>- install: run the NSIS installer silently and relaunch on Windows; swap the app bundle and relaunch on macOS<br>- UI: the update banner and settings, from the banners task<br>Tested end to end against a local mock release server, never the real GitHub releases. **Cutover decision, recorded but not executed:** keep the manifest format and public key compatible with today's Tauri updater, so installed Tauri builds could later upgrade to the GPUI build.<br>**Done with two departures (#111):** discovery is a static `latest.json` on the rolling `gpui-preview` prerelease (the main channel's GitHub-latest discovery can't serve a preview without hijacking it), and the settings UI waits for #95, behind the read-only `updates.auto_check` key. Signatures must also bind the published file and version (a #112 hand-off). |
| #112 **Release pipeline parity** [packaging, updater, CI, #86] | `release.yml` for the GPUI app: tag → build, bundle and sign on Windows and macOS → updater artifacts plus `latest.json` signed with the same minisign key → a GitHub release (draft), with the herdr sidecar from #86 S5. Validated locally with a dry run that produces every artifact and verifies the signatures with a throwaway key. **Nothing is published or tagged without the user.** |
| #107 **macOS and Linux** [RealBackend, packaging] | A macOS build with Metal plus a parity run, and a Linux smoke test. |
| #108 **Accessibility** [keymap, dialogs] | AccessKit roles and labels across the rail, board, pane, dialogs and settings, plus a screen-reader smoke test. |
| #109 **Cutover readiness audit** [all of the above] | Parity across every surface, the gaps that remain, perf and memory against the React app, and a go/no-go. |

### Phase P: performance (added at the user's request: maximise it, starting with the ~6.5 ms of UI per keystroke)

| Task | Scope |
|---|---|
| #89 **UI keystroke latency: measure and cut "frame read → painted"** | **Measure** the ~6.5 ms (p50, 240 Hz) hop by hop with QPC stamps: event and channel wake, notify → render, layout, prepaint and text shaping, paint and scene build, GPU submit, `Present`, and the vsync wait. Add PresentMon or ETW to see when pixels actually reach the glass.<br>**Experiments** (each measured; kept only if it helps without visual regressions):<br>- draw immediately when a Frame arrives rather than at the next frame tick<br>- a DXGI swapchain with max frame latency 1 and a waitable object<br>- flip-model present with tearing allowed (an option)<br>- repainting only damaged terminal rows and caching glyph runs<br>- skipping layout for an unchanged pane<br>GPUI changes go in a vendored patch set (like `perf/herdr-patches`, Apache-2.0) applied through `[patch.crates-io]`. **Coordination:** the terminal element's feed and model belong to #86; changes to the paint path are agreed with that worktree, and the two efforts share the same latency harness. |
| #91 **Whole-app render and idle budget** [toasts] — *also investigate the rail drift flagged by #88's harness: drag draw +22% and live tick apply +64% against its first recording (`plans/0088-gpui-perf-harness/baseline-drift.md`)* | Make the frame cost of what isn't being touched approach zero, which also lowers the cost when everything redraws:<br>- one pulse timer for the whole app<br>- the work dot animated through SVG/scene animation without re-rendering its group<br>- idle CPU near 0% with no pulses<br>- the cost of a refresh-driven redraw on the board, rail and pane cut further<br>- startup (first frame: currently ~320 ms for the rail, ~400 ms for the board, ~700 ms to the first terminal) moved off the critical path<br>- memory trimmed<br>Every change is measured with the regression harness. |
| #88 **Perf regression harness** (moved here) | A single local script that reruns every perf baseline and flags regressions; the other perf tasks use it. Also an owed item for the user: Keitora's `KEITORA_LATENCY_PROBE` numbers. |

## Planning review (ask-matt): questions answered from the user's preferences

Method: the ask-matt map. We have a working directory, so this is `/grill-with-docs` (grilling plus
domain-modeling). For an effort spanning several sessions it adds `/wayfinder`'s "decisions before
deliverables" and `/to-tickets`' tracer-bullet slices with blocking edges. Those skills are user-invoked,
so their method was applied here directly, and the interview was answered from the user's standing
preferences: local only; safety first around live herdr and Sessions; a thorough refine with decisions
taken; tests with every change; placeholder names; performance as a priority; linear history; CI parity in
Tauri's style.

| # | Question | Answer (binding unless the user overrides it) |
|---|---|---|
| P1 | **Destination:** what does "finished" mean? | A GPUI app that is **ready for cutover** on Windows: parity with the React app on every surface, CI and release parity, perf budgets met, and the audit (#109) giving a go/no-go. Actually cutting over (switching users or the update channel) is the **user's decision**, outside this loop. |
| P2 | Does the React/Tauri app keep working on `gpui-poc`? | Yes, throughout. `src-tauri` keeps building and its tests stay green; extraction never breaks it. |
| P3 | How does `gpui-poc` keep up with `main`? | **Rebase `gpui-poc` onto `origin/main` at phase boundaries**, before backend extraction especially, since that touches `src-tauri`. This never makes merge commits. Each trunk rebase is announced to the #86 worktree with the old and new tips so it can rebase too. `main` hasn't moved since `ade9e4a` so far. |
| P4 | Backend extraction: one big move, or slices? | **Slices.** A whole extraction is a wide refactor, so it's split. #101 becomes the *expand* step: the crate skeleton, plus the first module (project registry and worktrees) moved behind the existing `EmitSink` seam, with `src-tauri` re-exporting it. Each later slice moves only what one surface needs, wires it into `RealBackend`, and keeps Tauri green. Slices: rail reads (projects, worktrees, sessions, daemon); board (tasks are already a crate); activity and health; deps and agent updates (settings); drive, transfer and agent-update flows (#104); diff. |
| P5 | How is the real backend tested? | **One seam, two adapters.** A shared *Backend contract suite* runs against both `MockBackend` and `RealBackend`. The mock and the real backend can't drift apart, and the UI tests stay on the mock. |
| P6 | Which data does the real backend see before sign-off? | A **sandbox home** built by `scripts/gpui-sandbox`: placeholder projects as real `git init` repos under `%TEMP%\keitora-gpui-sandbox`, its own `KEITORA_HOME`, and an isolated herdr server. The user's live `.keitora`, task databases and live herdr are used only after sign-off at the real-terminals review gate. |
| P7 | How do the GPUI app and the installed Tauri app coexist? | A **separate identity until cutover**: its own app id, install folder, data folder and update channel (`gpui-preview`), so it never touches the installed Keitora. The update manifest format and minisign public key stay **compatible** with today's updater, so cutover later is just publishing a manifest. Recorded as an ADR. |
| P8 | Performance budgets (#88–#91 and the harness's thresholds) | **Keystroke latency:** the UI hop (frame read → painted) under 3 ms at p50 on 240 Hz if the platform allows it; otherwise report the floor that was measured. **Idle CPU:** under 1% with no pulses. **First frame:** under 300 ms. **Memory:** under 60 MiB with every surface loaded. **Regression gate:** any baseline more than 10% worse fails the harness. |
| P9 | Changes to upstream dependencies (herdr, GPUI)? | **Vendored patch sets** under `perf/*-patches/`, applied by a build script or `[patch.crates-io]`. Apache-2.0 notices kept, each patch switched by a flag where it changes behaviour, and upstream PRs offered by the user. Recorded as an ADR. |
| P10 | macOS without a Mac at hand? | CI compiles the macOS target and runs its headless tests (when the user runs CI). A hands-on macOS run is **owed to the user**. Linux gets a smoke test. |
| P11 | Accessibility target? | Parity with what Radix gives the React app (roles, names, focus order, dialog semantics), checked with a Windows Narrator smoke test. |
| P12 | How should implementer agents build? | **`/tdd`** (red–green, one slice at a time) for new logic, inside each `/workflow`. For questions code must answer, such as present latency or the updater's install-and-relaunch: **`/prototype`**, kept on a `prototype/<name>` branch with the verdict recorded in the task. |
| P13 | Research legwork? | **`/research`** background agents during each workflow's Plan stage, writing cited notes under `plans/<work>/research/`. Topics: Tauri's updater manifest and install, `cargo-packager`, DXGI present latency and GPUI's present path, AccessKit in GPUI. |
| P14 | Anything to do before the loop? | Running **`/retro`** on this session is recommended: it's user-invoked, and the lessons belong in the environment (checks, navigation pointers, coding standards), not just in memory. Specifically: the denylist hook caught a worktree name; `--no-verify` was used once; GPUI friction lives in long files; a running game stalled builds. |

**Fog left on purpose** (`/wayfinder`'s "not yet specified"):
- herdr sidecar distribution and auto-upgrade, which belong to #86 S5
- whether to cut over, and when
- user data migration at cutover: keep the same `.keitora`, or migrate it

Each graduates into a task when its prerequisites land.

## Suggested loop order

0. #88 the perf regression harness, then #89 UI keystroke latency (the user's priority), then #110 CI parity,
   then #91 the whole-app render budget once toasts have landed
1. toasts, then dialogs, then Inspector and TaskForm
2. diff viewer
3. keymap
4. banners and overlays
5. settings
6. grid
7. rail gaps and attention rules
8. backend: #101 expand → #102 RealBackend, contract suite and sandbox → slices #113 rail, #114 board, #115
   activity and health, #116 deps and agent updates, #117 diff (rebase `gpui-poc` onto `main` first, per P3)
9. app shell, then #111 the self-updater
10. accessibility
11. then, once #86 lands: pane overlays, real terminals, flows, packaging, #112 release pipeline, macOS and
    Linux
12. audit last

Anything blocked on #86 is skipped until #86 is done.
