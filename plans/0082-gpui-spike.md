# 0082 — GPUI spike: native terminal panes over the running herdr

## Goal

Answer one question with a working program and numbers rather than opinion: **would a GPUI Keitora be
faster and nicer to build than the Tauri + React one?**

The spike is a small native app, built on GPUI and gpui-component, that shows a rail of Scratch panes on
the user's running herdr server, with one pane visible at a time. It measures memory, startup, keystroke
latency, burst throughput and pane-switch latency, and keeps a friction log of what building it was like.
The output is a findings report with a go/no-go recommendation for a real port.

It must not disturb anything in flight. In particular, it never touches a Session's Pane, the herdr
server's lifecycle, or any Keitora state file. See `GLOSSARY.md` for Session, Pane, Controller, Takeover,
Frame, Scratch pane and Reference app.

## Decisions settled in planning

| # | Decision |
|---|---|
| D1 | The code lives in `spikes/gpui-term/` as its **own Cargo workspace** with its own `target/`. It is not a member of the root workspace, so `cargo test --workspace`, CI and `Cargo.lock` never see it. |
| D2 | Only **findings** land on `main`: this proposal, `GLOSSARY.md` and the results report. The spike code is kept on a `prototype/gpui-term` branch that the report links to. |
| D3 | GPUI comes through the umbrella crate **`gpui-kit = "=0.11.0"`**, which pins `gpui-pre =0.3.14`, `gpui-component 0.11.0`, the Windows platform crate and assets. gpui-component is used for the rail and chrome, because a real port would need it. The lockfile is committed and versions aren't bumped during the time box. |
| D4 | The terminal model is **`alacritty_terminal` from crates.io** (Apache-2.0), drawn by our own GPUI element. Nothing is copied from Zed's GPL `terminal`, `terminal_view` or `editor` crates. |
| D5 | The spike covers only the behaviour the measurements need: grid, colours, cursor, keys (Ctrl and Alt chords), resize, bracketed paste, wheel scroll through herdr, and IME. Links, search, selection and copy, and multiple themes are out. |
| D6 | **Windows only.** macOS is a possible follow-up. |
| D7 | **Rail plus one visible pane**, like Keitora's focus view, not a grid. |
| D8 | Hidden panes **remain Controllers and keep parsing Frames into their grid; they skip only painting.** |
| D9 | The Reference app is the **installed Keitora** with a matching number of Sessions. The comparison is loose: the thresholds below are guidance, not gates, and the final call combines the numbers with hands-on feel. |
| D10 | The workload runner is **deterministic and self-checking**: seeded input, a ready gate, completion markers, dropped-key accounting and repeat runs. Its logic is unit-tested. |
| D11 | Time box: about **5 working days** of implementation, with a hard stop that writes up whatever has been measured. |
| D12 | Heavy builds run with `-j 4` in the spike's own target directory, only after checking that the machine is quiet. |
| D13 | `workspace create` can't choose a program, so each Scratch pane starts in herdr's default shell and the spike immediately types `cmd /d /q` and Enter. All workloads then run in `cmd`: a plain, known prompt with no PSReadLine predictions and no shared history. That one `cmd /d /q` line may land in the default shell's history. |
| D14 | The spike brings its **own xterm-compatible key encoder** (Ctrl letters, Alt as an ESC prefix, cursor keys honouring application-cursor mode, Home/End/PgUp/PgDn/Delete/function keys). Keitora has no Rust encoder; xterm.js encodes keys in the webview. |
| D15 | **Burst load on the shared server is capped.** Burst-all runs live in 4 panes at **1 MB each, 3 repeats**. Typing-under-load and switch-under-burst **replay a recorded burst Frame stream in-process** into the hidden models, so they add no herdr load and measure only the UI. Before each live burst the spike checks how long `herdr status server` takes, and aborts the burst if it takes more than 1 s. That keeps the installed Keitora's 3 s status check from timing out and flagging herdr as down. |
| D16 | **Results are scrubbed for the public repo.** Paths are stored relative to the run root, the username and machine name are replaced with placeholders before anything is written under `spikes/` or `plans/`, and only the spike's own process names are recorded. |
| D17 | The pane count is **fixed at 4**; the 1–9 option is dropped to bound herdr's memory, which can reach 16 MB of history per pane. |

## Scope

**In**
- `spikes/gpui-term/`: a core library (herdr Scratch-pane client, terminal model, workload runner), the
  GPUI app, and a process-tree memory sampler CLI.
- Rail (gpui-component):
  - each row shows the pane's name, an activity dot and its size in columns and rows
  - click, Ctrl+1 to Ctrl+9 and Ctrl+Tab switch panes
  - a status strip shows live numbers
- Exactly 4 Scratch panes (D17), each with its own temp working directory.
- Three workloads:
  - **Typing:** keystrokes into the focused pane while the others are idle.
  - **Burst-all:** a live 1 MB `type` runs in every pane at once (D15).
  - **Typing under load:** keystrokes into the visible pane while the hidden panes run the burst.

  Plus switch latency, over 50 switches with the panes idle and again under burst.
- Measurements written to JSON. A findings report with a friction log and a recommendation.
- A loose comparison: the same memory sampler on the installed Keitora as it's running, reported in
  total and per mounted Session.
  - If the user restarts Keitora once with `KEITORA_LATENCY_PROBE=1`, its existing probe numbers are
    added. The restart must use **"Quit (sessions keep running)"** (`QuitConfirmModal.tsx:85`), and the
    typing should be into a plain shell Session.
  - Keitora's perf overlay will count the spike's scratch shells as herdr server load
    (`perf/attribute.rs:69`); the report notes that.

**Out**
- Any change to `src/` or `src-tauri/`, and anything on `main` except the findings.
- Attaching to any Session's Pane, or starting, stopping or restarting a herdr server.
- Links, search, selection and copy, themes, macOS and Linux, packaging and the updater, accessibility.
- A Tauri twin of the spike (dropped during planning in favour of the installed app as Reference app).

## Architecture

```
spikes/gpui-term/            own [workspace], own target/, inherits rust-toolchain 1.96.1
├── core/                    no UI; all logic unit-tested
│   ├── herdr      locate binary, Keitora's herdr env (read-only), server-up check
│   ├── scratch    Scratch pane lifecycle: create, close guard, sweep leftovers
│   ├── control    the Controller: NDJSON Frames in; input/resize/scroll/paste out
│   ├── paste      bracketed-paste rules (ported from src-tauri's paste.rs)
│   ├── keys       xterm-compatible keystroke → bytes encoder (D14)
│   ├── model      alacritty_terminal Term fed by Frames; grid snapshot + marker search
│   └── workload   seeded inputs, ready gate, markers, per-key timing, stats → JSON
├── app/                     GPUI + gpui-component binary
│   ├── rail       pane list, activity dots, shortcuts
│   ├── pane       custom Element: paints the visible pane's grid + cursor; keys, IME, wheel, paste
│   └── status     live numbers; runs workloads from a menu or CLI flag
└── memsample/               CLI: private working set summed over a process tree (any PID)
```

Data flow for one pane:

```
herdr server (running, Keitora's)                 spike process
  Pane ◄── terminal session control --takeover ──► control (reader thread)
        stdout: terminal.frame (b64 ANSI)  ────────►  model.apply(frame)  ──► notify pane view if visible
        stdin : input / resize / scroll    ◄────────  pane view key / wheel / paste, workload runner
```

Each Scratch pane has its own Controller process and model. Only the visible pane's view paints; hidden
models keep applying Frames (D8), so a switch paints immediately from an up-to-date grid.

## Technical design

### herdr client (core/herdr, core/scratch, core/control)

- **Finding the binary:** follow Keitora's search order, minus the user config:
  1. `KEITORA_HERDR_BIN`
  2. `herdr.exe` on `PATH`
  3. the newest `%USERPROFILE%\.herdr\packages\standalone\releases\<ver>-<triple>\herdr.exe`, sorted by
     numeric major.minor.patch

  See `src-tauri/src/backend/herdr/env.rs:461-587` and `crates/keitora-tasks/src/config.rs:2558-2688`.
- **Reaching Keitora's server:**
  - The herdr home is `%KEITORA_HOME%\herdr`, falling back to `%USERPROFILE%\.keitora\herdr`
    (`crates/keitora-tasks/src/home.rs:15-28`, `env.rs:630`).
  - Every herdr call sets `XDG_CONFIG_HOME=<home>\config`, `XDG_STATE_HOME=<home>\state` and
    `HERDR_CONFIG_PATH=<home>\config\herdr\config.toml`.
  - It removes every inherited variable whose name starts with `HERDR_`, case-insensitively, and removes
    `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` when they point under the Keitora root
    (`env.rs:114-127`, `236-246`, `664-699`).
  - It **never** calls `HerdrEnv::with_options`, which rewrites `config.toml` (`env.rs:672-674`).
  - All spawns use `CREATE_NO_WINDOW` (`0x0800_0000`, `backend/launch.rs:27`) and never
    `DETACHED_PROCESS`.
- **Herdr calls:** each one is `herdr <args>` with a deadline: 3 s for status, 5 s for quick calls, 10 s
  for `workspace create`.
  - Stdout is one JSON object.
  - A `{"error":{…}}` body counts as an error even on exit code 0 (`real.rs:114`).
- **Server-up check:** `herdr status server --json` returns a flat `{running, version, protocol, socket}`.
  - It counts as **down** when the spawn fails, the body is an error, or `running` is false. On any of
    those the spike exits with a message.
  - There is no path that starts a server.
- **Creating a Scratch pane:**
  - Run `herdr workspace create --cwd <tmp>\keitora-gpui-spike\<run>\<n> [--env K=V…]`.
  - Read `workspace_id`, `pane_id` and `terminal_id` from `/result/root_pane` (`real.rs:264-287`,
    `cli.rs:16-43`, `cli.rs:165`).
  - No `--env` is passed: a Scratch pane never runs an agent, so Keitora's per-agent XDG handling
    (`pane_shell_env`, `env.rs:826`) doesn't apply.
  - The pane starts in herdr's default shell and is switched to `cmd /d /q` right away (D13).
  - **Before** each `workspace create`, the spike appends a ledger entry (run id and cwd) to
    `<tmp>\keitora-gpui-spike\ledger.jsonl`, then records the returned ids in the same file.
  - The temp working directory must not be any worktree path, because Keitora's reconcile re-adopts panes
    by working directory (`keymap.rs:705-735`, `reconcile.rs:525-548`).
- **Cleanup:**
  - A drop guard runs `herdr pane close <pane_id>` when the window closes, the app quits normally, or
    the app panics (unwinding, not `panic=abort`). It treats `pane_not_found` as success
    (`real.rs:311-312`).
  - All Controller processes are put in a Windows **Job object with `KILL_ON_JOB_CLOSE`**, so killing the
    spike from Task Manager still detaches them.
  - `gpui-term --sweep` closes leftover panes only where **both** the ledger id and the cwd match, and
    it also runs automatically at startup.
  - Stage 1 checks whether herdr also needs the now-empty workspace closed, using `herdr workspace
    --help`, which is read-only. If it does, the guard closes the workspace too.
  - The sweep reads `pane list` (`/result/panes`) and compares cwds as normalised paths: strip a `\\?\`
    prefix, unify slashes, and compare case-insensitively, like `normalize_cwd` in `keymap.rs`. This
    matters because herdr restores leaked panes after a restart.
  - Stage 1 records the size of `<herdr home>\state` before and after a create/close cycle (a read-only
    check), so the report can say what herdr persists for the spike's panes.
  - Controller stderr is drained on a thread (or set to null) so a full pipe can't block it.
  - It never runs `herdr agent start` in a Scratch pane.
- **Controller:** spawn `herdr terminal session control <terminal_id> --takeover --cols C --rows R`
  (`real.rs:486-526`), then:
  - **Read:** NDJSON lines. `terminal.frame` carries `bytes` (b64 ANSI), `full`, `width`, `height` and
    `seq`; `terminal.closed` carries `reason` (`bridge.rs:823-827`).
  - **Write:** `terminal.input` with `text` or `bytes`, `terminal.resize`, and `terminal.scroll`. Wheel
    scrolls larger than 1 line are split into `lines:1` commands, as Keitora does (`bridge.rs:116-191`).
  - **First paint:** immediately after takeover, send a same-size `terminal.resize` so the first Frame is
    `full` (`bridge.rs:15-17`). Whether herdr's first frame is already `full` hasn't been verified.
  - **Teardown:** close stdin to detach.
- **Paste:** port the rules of `src-tauri/src/backend/herdr/paste.rs`: strip markers, wrap exactly one
  bracketed block, enforce the 1 MiB cap. It's copied rather than linked, because `keitora_lib` exposes
  only `run()` and pulls in Tauri.

### Terminal model (core/model)

- One `alacritty_terminal::Term` per pane, sized to the pane.
- A `full` Frame resets the Term before applying; an incremental Frame is fed as is, since it's ANSI
  relative to the current screen.
- A size change means resizing the Term and sending `terminal.resize`.
- Exposes a read-only grid snapshot (cells with colours and flags, plus the cursor) for painting, and a
  `find(marker)` for the workload runner.

### GPUI app (app/)

- **Pane element:**
  - lays out its cell size from the font metrics
  - paints by row as batched text runs grouped by style, then background rectangles, then the cursor
  - turns keystrokes into bytes with the spike's own encoder in `core/keys` (D14), which is unit-tested
    against xterm's sequences
  - handles IME through GPUI's `EntityInputHandler`
  - turns the wheel into `terminal.scroll` with the column and row under the pointer
- **Rail:** gpui-component list rows update from each pane's activity, which exercises views updating
  from other entities' state.
- **Hidden panes:** they don't notify the window. Their activity flag is the only cross-view update.
- **Window resize:** resizes the visible pane immediately. Hidden panes resize lazily, when shown, so a
  window drag doesn't send N resize storms to herdr. This matches Keitora's rule of never fitting while
  hidden.

### Workload runner (core/workload)

- **Fixed input:** keystroke sequences, the burst file and markers all come from a fixed seed.
  - The burst file is **printable ASCII plus CRLF only**, so no control sequence (OSC 52 clipboard
    writes included) can reach the user's machine.
  - Typed keys are drawn from `[a-z0-9]` only. Enter and shell metacharacters are never generated.
  - After each typing run the spike sends Ctrl+C to abandon the line.
- **Markers whose output differs from what was typed:**
  - Gates use `echo RDY_^<n>`, which cmd prints as `RDY_<n>`, so the typed command line never matches.
  - A marker counts only on a row that **starts** with it, which is output, not the echoed prompt line.
- **Ready gate:** run the marker in each pane and wait for it. Abort after 10 s.
- **Keystrokes:** 500 keys at 20 per second, injected through the same path real key events take.
  - An echo is matched **relative to the cursor position when typing starts**, allowing for wrapping.
  - A key not seen within 2 s counts as dropped.
- **Timing points for each key,** with their Keitora counterparts:
  - injected, after encoding (Keitora's `t0`, stamped after xterm encodes the key,
    `TerminalPane.tsx:1317`)
  - written to stdin (`t0_to_stdin`)
  - first Frame read (`t0_to_frame_received`; the stdin-relative hop is `stdin_to_first_frame`,
    `latency_probe.rs:121-148`)
  - applied to the model (`t0_to_write_done`)
  - **painted**, stamped from `window.on_next_frame` after the frame that shows the echo. Keitora has no
    equivalent, so this hop is reported as spike-only.
- **Live burst-all (D15):** `cmd /c "type <file> & echo END_^<n>"` with a 1 MB file in all 4 panes,
  3 repeats.
  - Records total time, the longest gap between paints in the visible pane, and the time for each hidden
    pane to reach its end marker.
  - One run's Frame stream is saved for replay.
- **Under load (D15):**
  - Typing-under-load and switch-under-burst replay the saved Frame stream into the hidden models
    in-process, at its recorded pacing.
  - The UI cost is read from the **frame-read → painted** hop. Herdr round-trips are reported separately.
- **Repeats:** typing runs 5 times; live bursts run 3 times. Report the median and spread, and flag
  (don't average) any run that dropped keys or timed out.
- **No Keitora counterpart:** burst and switch numbers are reported as absolute values.
- **Unit tests:** cover the seeding, the gates, matching keys to cells, drop accounting and the statistics
  with fake Frames. No herdr is involved.

### Measurements

| Metric | How | Guidance (D9) |
|---|---|---|
| Memory | `memsample`: private working set **and** commit charge, summed over the process tree. The tree includes the app and its Controller children, plus the WebView2 helpers for Keitora. Both sides **exclude the herdr server process and everything under it**, because a Keitora that started the server is its parent on Windows. Controller counts are recorded on both sides. GPU dedicated memory is added if the per-process counter is easy to read. Sampled 10 s after start, at the peak during burst-all, and 10 s after. Median of 3. | spike ≤ 50% of Keitora; Keitora is also reported per mounted Session |
| Cold start | process launch → first painted Frame of the visible pane; pane creation reported separately. Release build, median of 5. | < 500 ms excluding pane creation |
| Keystroke latency | per-hop p50/p95 aligned with Keitora's probe hops, plus the spike-only painted hop; idle typing compares with Keitora, under-load typing (replayed) is UI-only | ≥ 20% better than Keitora's probe numbers, where available |
| Burst | live burst-all (1 MB × 4) time and the longest paint gap in the visible pane; absolute | no paint gap > 100 ms |
| Switch latency | rail click or shortcut → first paint of the new pane, 50 switches, idle and under a replayed burst; absolute | qualitative: feels instant |
| Ergonomics | friction log: API churn, missing docs, incremental compile time for UI edits, what was easier or harder than React | qualitative |

## Isolation guarantees

| Hazard (from the code) | Mitigation |
|---|---|
| A Takeover of a Session's Pane ends Keitora's stream ("ended" pane), resizes the Pane and can start a takeover fight (`bridge.rs:341-347`, `writer.rs:530-536`) | The spike only controls panes it created. Panes come from its own `workspace create` calls, never from `pane list`. |
| Reconcile adopts or closes panes by working directory (`keymap.rs:705-735`, `reconcile.rs:525-548`) | Temp working directories outside every worktree path. |
| Starting or stopping the server kills every live Session (see the earlier incident notes) | The spike never starts, stops or restarts a server; it exits if the server is down. |
| Rewriting herdr's `config.toml` (`env.rs:672`) | Environment variables only. The spike never writes under `%USERPROFILE%\.keitora` itself. herdr may persist state there for its panes, and Stage 1 measures how much. |
| Keitora state files: `herdr/`, `status.db`, `logs/`, `resume.db`, `keymap.json`, config, sidecars, task DBs | Not opened. The spike writes only its temp folder and `spikes/gpui-term/results/`. |
| Leaked panes come back after a herdr restart; a GUI app killed from Task Manager runs no drop guard | Ledger written before each create, a Job object that kills Controllers with the app, a drop guard, and `--sweep` matching both ledger id and cwd. |
| Long bursts slow the shared server enough that Keitora's 3 s status check times out and shows herdr as down (`status_loop.rs:582-587`) | Live bursts capped at 1 MB × 4 × 3, under-load workloads replayed in-process, and a status-latency guard that aborts a burst (D15). |
| Burst bytes or a key-encoder bug acting on the machine (OSC 52 clipboard writes, a stray Enter running text) | Printable-ASCII burst file; typed keys drawn only from `[a-z0-9]`. |
| Real usernames or paths reaching the public repo | Results scrubbed before writing (D16); the pre-commit denylist hook is the backstop. |
| Build load on a busy machine | The spike's own target directory, `-j 4`, built only after checking the machine is quiet (D12). |
| The root build and CI absorbing GPUI | Separate workspace (D1). The pre-commit hook still runs rustfmt and the root clippy when `.rs` files are staged; that's acceptable, and it never builds the spike. |

## Dependencies

- `gpui-kit =0.11.0`, which brings `gpui-pre =0.3.14`, `gpui-component 0.11.0` and `gpui-kit-assets`.
  `cargo fetch` works from crates.io alone, with no git sources.
- `alacritty_terminal =0.26.0` (Apache-2.0, on `vte 0.15`).
- `serde`/`serde_json`, `base64` (`general_purpose::STANDARD`), `smol` or `async-channel` for moving
  Frames from a thread to the UI, and `windows-sys` for the memory sampler.
- Release builds of `gpui-pre-windows` compile HLSL with `fxc.exe`, found through `GPUI_FXC_PATH`, `PATH`
  or the Windows SDK registry key. The SDK here has it. Debug builds don't need it. `rc.exe` is needed for
  the Windows manifest resource.
- The toolchain is pinned at 1.96.1 by the repo, at or above Zed's 1.95.
- A running herdr server owned by Keitora. Keitora itself doesn't need to be running, but it usually will
  be.

## Risks

- **GPUI on Windows** is GPUI's least-proven platform: display-change crashes and font refresh fixes are
  still landing as of Nov 2026. A crash in the spike affects only the spike, but it could make the
  numbers unrepresentative.
- **Version lock** between `gpui-pre` and gpui-component: a mismatch fails with `Render` trait errors.
  Pin both and don't bump during the time box.
- **Incremental Frames into alacritty:** herdr's diffs are assumed to be plain ANSI relative to the
  current screen. Keitora itself only logs `seq` gaps (`bridge.rs:98-104`). The spike adds its own
  recovery: on a gap, send a same-size resize to force a full Frame.
- **Undocumented herdr protocol:** `terminal.resize` was checked against herdr 0.9.3 and protocol 22
  (`bridge.rs:18-19`). It isn't in herdr's docs, so a herdr upgrade could change it.
- **Key encoder scope (D14):** this is new work with no Keitora counterpart. Keep it to the keys the
  workloads and a shell actually need.
- **Unknown herdr behaviour,** to be verified in the first implementation stage against a Scratch pane
  only:
  - whether a closed stdin ends with `terminal.closed`
  - whether the first Frame after takeover is `full`
- **Measurement asymmetry:** Keitora's probe stops at `term.write` returning, not at paint. Name it in the
  report instead of pretending the two match.
- **The comparison is loose:** Keitora with 4 Sessions also runs its rail, board and background engines.
  Report memory as-is, with that caveat.
- **Time box:** the first release build (HLSL via `fxc`) and the terminal element may eat most of the 5
  days. Stage order puts the measurable path first. If time runs short, cut in this order:
  1. IME
  2. paste
  3. wheel scroll
  4. keys beyond printable, Enter, Backspace, Ctrl+C and arrows
  5. switch-under-burst
- **Shared-server load (D15):** even capped, live bursts add CPU on the herdr server that the user's
  agents share. The latency guard aborts early. Bursts run only when the build-load check says the
  machine is quiet.

## Open questions

- Should a macOS run follow if the Windows result is a "go"? Decide after the findings.
- If the result is a "go", what's the next step: a staged port starting with one surface, or a second
  spike on the rail and board? That's for the findings to recommend.

## Complexity assessment

**Medium.** About 10 to 15 new files in one isolated subsystem, with the design decisions settled above
and no changes to existing code. Recommend **skipping Fracture**, keeping a **light Singletonize** (pin
exact crate versions and confirm the APIs exist), and a **light Loss check**.

## Deliverables

- `spikes/gpui-term/` on the branch, preserved as `prototype/gpui-term` before Finalization removes it.
- `plans/0082-gpui-spike/findings.md`: the numbers, the friction log and the recommendation.
- `GLOSSARY.md` (new), carrying the terms this work settled.
