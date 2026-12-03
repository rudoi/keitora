# 0104 — flows on the real backend: parity notes

The behaviour source is the Tauri app (`src-tauri/src/transfer.rs`, `agent_switch.rs`, `drive.rs`,
`agent_updates/`) and the React overlays already ported by #97 (`plans/0097-gpui-pane-overlays/parity.md`).
Everything below runs on the **Sandbox home** with fake agent CLIs only, so where a departure is "until
sign-off", a live-home task follows.

## Same as Tauri (pinned by moved or contract tests)

- Transfer Claude→Codex: phases, cancel window (before the commit only), commit-then-persist order,
  `Fresh` on a failed import, `Cancelled` persisting nothing, the second-transfer refusal text, the marker
  held until `transfer_settled`.
- Transfer Codex→Claude: live session released first, summary best-effort, `Done`, the handoff injected
  once (`true`, then `false`).
- Switch: refusals in Tauri's order and words, the target's stored id cleared, `Switched{from,to}`.
- Drive: list shape, take over keeps the binding and counts, pause/resume, release, the "isn't driven"
  conflict, `DrivesChanged` on every change (now including CLI-side changes through `drives_revision`).
- Agent updates: refusals (`RunRefusal`'s text is Tauri's), stop emits before closing, restart hands back
  the stopped, the run line per shell, the exit sentinel.

## Departures

1. **Fake CLIs only before sign-off.** Every exe a flow runs must be the build's `keitora-sandbox-fake`
   (hash-checked under a held handle). A real `codex`/`claude`/`npm` is refused until a live-home task.
2. **Exact child env** for spawned roles (version probe, app-server, `exec resume`); Tauri inherits the
   process env. Pane roles inherit the sandbox herdr server's env, as #103's panes do.
3. **The ledger home is contained:** a Codex home outside the sandbox aborts the import as a protocol
   failure (Tauri doesn't check).
4. **Handoff injection** needs the restarted session to read idle through #103's overlay (a bound pane),
   not the engine's agent idle, and the pane's process to be the vetted per-CLI fake. Into #103's generic
   `keitora-fake-agent.cmd` it is refused and the file is kept. Summaries over 8 KiB are refused (Tauri
   types any length).
5. **Drive pane verbs** (updated by #174 and #201), on a sandbox:
   - **Served:** `read`, `send`, `reset` and `wake`. A `send` types a line of up to 8 KiB; it pastes a
     multi-line text, a longer line or one starting with `-` as one bracketed block (in `send-text`
     chunks), then presses Enter after 300 ms.
   - **`wait`:** finishes on the agent's Stop hook. The preview records the delivery but writes no
     `drive_turns`, since its status file never reports a snapshot.
   - **Refused:** `swap` (no confirm path yet, #200). The paste brackets whatever the pane's `?2004`
     mode, which only the sandbox's own fake is made to read (#202).
   - **Real projects:** drive requests are left to the user's Keitora (#199).
6. **Agent update run** types only into a sandbox pane, in `cmd.exe` (a sandbox-only shell family with a
   `call echo %^ERRORLEVEL%` sentinel); Brew, bare-name and native updaters are refused. The update dialog
   itself is still the settings drawer's (#95); the hint's button records a stub.
7. **Update prompt:** detected by reading a codex pane's screen after launch; the `AgentUpdatePrompt:
   <cli>` spawn-error path has no equivalent (#103's launch has no `agent start` NotReady step).
8. **No resume store:** a relaunch takes its resume id from the sandbox registry (`ResumeArg`), so
   `set_resume_record` is a documented no-op.
9. **No strict Codex launch** (`transfer=true`) on restart, no transcript preview, no switch confirm, no
   diagnostics action, no `pty://resume` notice (#97 departures 4 and 6 stand).
10. **Windows only:** the sandbox's flows answer `Unavailable` elsewhere, as #103's sessions do.
11. **The Windows spawn smoke** (`real_spawn_smoke_windows`, core) is opt-in (`--ignored`) after an
    endpoint-security kill of a since-removed draft test; it spawns a CLI-named fake through cmd and
    PowerShell.
