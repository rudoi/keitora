# 009 - The `live_agents` setting, the launcher seam and live-lane gating

## Goal

Build, and leave switched off, the Preview setting `live_agents`: with it on (and real projects on) Restart, Fresh, boot resume and recovery use the same resume logic on the user's real worktrees. It always refuses a lane the Tauri app has a live session in (through the shared live gate). The real-CLI launch itself is
a later task, behind a `LiveAgentLauncher` seam whose production implementation refuses; until then live lanes are never queued by recovery and the banner says they need relaunching.

## Design docs

`06-live-and-managed.md` section 1 and its live tests; `05-app-and-pane-ui.md` section 5 (the toggle UI and storage); `04` reconcile filter (the live half); `proposal.md` section 7.

## Prerequisites

Stages 4 (`agent_for`, store), 5 (fallback), 6 (recovery, `SessionTuning`, `reconcile`), 7 and 8 not required but the settings drawer and banner code are shared; do this after 8 to avoid conflicts. The shared live gate and `SessionMode::LiveShell { lanes, scope }` already exist on the base.

## Implementation

Paths: `be/` = `gpui/backend-real/src/`, `app/` = `gpui/app/src/`, `term/` = `gpui/terminal/src/`.

1. **State file and toggle, failing tests first** (`app/settings/preview.rs` tests near `:127-145`, `app/state_file.rs`): default `false`; the section reads the stored value; turning on needs the confirm and its body names real worktrees; turning off saves at once; the switch is disabled with the note "Needs Use my real projects." without real projects; the stored key is `live_agents` in `preview.json`.
   Implement `real_projects::LIVE_AGENTS_KEY`, `StateFile::load_live_agents` / `save_live_agents` beside `load_real_projects` (`state_file.rs:176-186`, on `load_bool`/`save_key`), `ids::SETTINGS_PREVIEW_LIVE_AGENTS`, the second switch "Launch agents on live lanes" with `live_agents_confirm()` and "Restart to apply" in `settings/preview.rs`, and the pre-read in `app/main.rs` next to
   the real-projects one (real-projects runs only).
2. **Plumb to the backend, failing test first** (`be/launch.rs` / `be/real.rs` tests): `choose_live_projects(.., live_agents)` -> `Home::live_projects(.., live_agents)` -> `SessionPaths.live_agents` (`false` on a sandbox and on the live smoke; applies only with `SessionMode::LiveShell { scope: None }`).
3. **Launcher seam, failing tests first** (`be/sessions/launcher.rs`, new): `trait LiveAgentLauncher: Send + Sync { fn can_launch(&self) -> bool; fn exe_for(&self, cli, lane: &LiveLane) -> Result<PathBuf, BackendError>; }`, production `Unlaunchable` (`can_launch() == false`; `exe_for` -> `Unavailable("agent launches on live lanes need the real-CLI launch")`; do not use a task number in the text),
   test `FakeLauncher`. Add `SessionTuning.live_launcher: Option<Arc<dyn LiveAgentLauncher>>` and `Sessions` holds an `Arc<dyn LiveAgentLauncher>`.
4. **`agent_for` on live lanes, failing tests first** (`be/sessions/tests.rs`, `FakeHost` gains `refuse_create: Mutex<Option<HostError>>`): with `live_agents` off, live Restart and Fresh keep today's refusal text and boot/crash relaunch nothing while recovery restarts and reports the live server; with it on and the production launcher a live Restart is refused with the launcher's message **before any pane or store write**;
   with it on and `FakeLauncher`, a host whose `create` returns the gate's refusal: no agent run reached the host, no binding, **no `ResumeNotice`**, the error reaches the caller, the map settles (`map.settled`) while the observation and a Fresh's clear stand; with `FakeLauncher`, boot and recovery resume the live lane with the same decision as a sandbox lane; on a sandbox the flag changes nothing.
   Implement: `agent_for` on a live lane asks `launcher.exe_for(cli, lane)` first, then observes, clears and resolves as on the sandbox; the retry path on live is close then create (no `reset_hook`).
5. **Reconcile live filter and the banner reason, failing tests first** (`be/sessions/tests.rs`, `gpui/model/src/recovery.rs` and `app/banners.rs` tests): `reconcile` includes a live lane only when `live_agents` is on and `can_launch()` is true; the executor keeps `skipped_live: Mutex<HashSet<SessionKey>>` filled by `reconcile` with the lanes it did not queue; while non-empty and the phase is `Healthy`, `emit` overlays the snapshot with
   `reason = "your live lanes need relaunching"` and `reason_code = "live_lanes_need_relaunch"` (`LIVE_LANES_NEED_RELAUNCH` const in `model/recovery.rs`); `banner_visible` returns true for that code and the strip hides its Resume button for it; a key leaves the set when the user launches or terminates it; the set clears at the next episode start; with the production launcher a crash episode ends
   `Healthy` with `failed == 0` and the reason on the snapshot, and launching the lane clears it.
6. **Terminal-layer refusal tests** (`term/sandbox_server/tests.rs`, `term/live_gate_tests.rs`, using `FakeLive`, `pub(crate)` to the terminal crate): a live create with a live pane in or above the worktree is refused with the gate's text and runs nothing (no `workspace create` recorded, no `last_exclusive`); the shared gate lets a clear one through; `run_agent` on a live home stays refused. These may already exist at the base (`live_server_gated`);
   add only the missing cases and name what was already covered in the commit body.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-ui-model
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-ui-backend-real
cargo test -j 4 -p keitora-ui-backend
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
```

## Commit message

```
feat(gpui): add the live_agents setting and the live-lane launch seam

Add a Preview setting, off by default and behind its own confirm, that lets
Restart, Fresh, boot and recovery resume agents on real worktrees using the
same resume logic. Agent launches go through a LiveAgentLauncher seam whose
production implementation refuses until real CLI launching exists, so
recovery never queues live lanes and the banner says they need relaunching.
A lane the Tauri app is running is refused by the live gate before anything
runs; tests cover the refusal at the session and terminal layers.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- Safety: this must never launch an agent in a user's real worktree during tests. Tests inject `FakeHost` and `FakeLauncher` only; no test reaches a real herdr or a real CLI.
- The launcher is asked before any store write, so a refused launch writes nothing; a create the gate refuses afterwards leaves the observation and a Fresh's clear, as in Tauri.
- In real-projects mode the panes carry the user's own Keitora variables, so agent hooks write the user's task databases. That is expected and the reason for the toggle; do not change it.
- Merge surface shared with the later real-CLI launch: `be/sessions/mod.rs`, `real.rs`, `term/sandbox_server.rs`, the overlay.
