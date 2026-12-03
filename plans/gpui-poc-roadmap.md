# gpui-poc — roadmap

`gpui-poc` is a **local-only** trunk branch, never pushed and never opened as a PR. It carries an
experimental GPUI port of Keitora's frontend, started from the GPUI spike (`plans/0082-gpui-spike*`). Each
piece of work is one `/workflow` run:
- it branches from `gpui-poc` and rebases on it
- it settles its own open questions
- auto-advance is on
- it finishes with a local merge back into `gpui-poc`

## Standing decisions

- **Backend:**
  - Keitora's backend is pulled out of `src-tauri` into a Tauri-free library crate.
  - The GPUI app's surfaces are built and tested against a **mock backend**, so the user's live herdr
    server and Sessions are never touched.
  - Terminals only ever use the spike's **Scratch panes**.
  - Wiring the real backend to real Sessions stays off until an isolated herdr server exists and the
    user signs off.
- **Where the app lives:** it moves from `spikes/gpui-term/` to a `gpui/` folder that is a
  root-workspace member, on `gpui-poc` only. Builds use `-j 4`, after a check that the machine is quiet.
- **Safety rules** (from the spike) carry over unchanged:
  - Only touch panes the app created.
  - Never start, stop or restart the live herdr server.
  - Never write under `%USERPROFILE%\.keitora`.
  - Kill processes only by their PID.
  - Committed results are scrubbed of real names and paths.

## Queue (being implemented)

1. **herdr round trip.** Find where the ~33 ms between a keystroke and its echoed Frame goes on Windows,
   and cut it. Patched herdr builds run only on a provably isolated server.
2. **Rail with project groups:**
   - collapsible project groups
   - worktree lanes with Sessions
   - activity, health and stage chips
   - drag reorder
   - against the mock backend
3. **Focus / terminal view:** the terminal pane at parity for the core xterm behaviours Keitora relies
   on:
   - wrapped-row links
   - copy that rejoins wrapped rows
   - bracketed paste
   - wheel scroll through herdr, with a live-tail pill
   - Ctrl+F history search
   - lazy sizing

   Terminals run on Scratch panes.
4. **Board:** lanes, task cards, filters and drag between lanes, against the mock backend.
4b. **Terminal byte stream over keitora-herdr** (`plans/0086-terminal-latency-ceiling.md`). A
   Keitora-owned herdr fork streams each pane's PTY bytes (a snapshot, then ordered bytes with offsets),
   and the GPUI pane parses and renders them itself instead of consuming herdr's ANSI Frames. herdr
   keeps PTYs, sessions, persistence and agent detection. The fork runs only on isolated servers until
   the user signs off. The pane's feed switch lands after the focus view (3) is merged.
   **Done:** landed on `gpui-poc` by fast-forward. The pane is fed only by the byte stream (Frames path
   removed; the user tests on `keitora-herdr`). Next: S5 for the GPUI app, which runs `keitora-herdr` as
   the app's managed server in a dedicated home, with stock herdr still running separately.

## Documented, not implemented in this round

5. **Diff viewer:**
   - nested file tree with compact folders
   - virtualised diff rows
   - tree-sitter highlight spans reused straight from `src-tauri/src/diff/` (it is already Rust)
   - a configurable diff base
6. **Settings:**
   - the settings drawer
   - provider groups
   - dependency setup (herdr and agent CLIs)
   - health
   - dispatch-step editor
7. **Dialogs, toasts and overlays:**
   - the 9 modal dialogs: task form, create worktree, agent update, dependency upgrade, confirm, quit,
     restart daemon, add project, worktree picker
   - toasts
   - perf overlay, inspector, transfer overlay, font-size HUD, keybinding help
   - banners: attention, update, drive, recovery
8. **Keybindings:** the full keymap from `src/lib/keybindings.ts`, done as GPUI actions and key contexts.
   The spike already showed that the window root binds Tab, Shift+Tab and Ctrl+C, so terminal contexts
   must rebind them.

Also still to do before any real use:
- the updater, packaging and signing; Tauri's bundler and updater plugin go away
- native notifications and the badge
- dropping OS files onto a pane
- wiring the real backend to an isolated herdr server

## Next phase

The rest of the port is planned in `plans/gpui-poc-completion.md` (tasks #88–#112). From that phase on, work lands
on `gpui-poc` by rebase plus fast-forward, with **no merge commits**.

## Coordination with other worktrees

- **Terminal latency ceiling** (another worktree) (branch `llm/andrew/keitora/0086-terminal-latency-ceiling`,
  from `gpui-poc`, local only):
  - It plans a Keitora-owned herdr fork that streams raw PTY bytes, with the GPUI pane parsing them
    itself, replacing herdr's ANSI Frames.
  - It won't touch the terminal pane, `TermModel` or the frame feed until **0085b** (selection, links,
    search) is merged into `gpui-poc`.
  - 0085b keeps the Frame→TermModel feed behind **one entry point** in the pane, where a frames-or-bytes
    switch can plug in later.
  - **0085b merged into gpui-poc at `21464d3`**, and the other session has been notified.
    The feed entry point is `TerminalPane::feed` (`gpui/app/src/focus/pane.rs`). The scroll boundary is
    `gpui/terminal/src/scroll_seam.rs`. The Scratch source's Ready shadow model is not folded into the
    entry point.
  - **0086 landed on gpui-poc by fast-forward.** `TerminalPane::feed`, `scroll_seam.rs`, `live_tail.rs`,
    the Ready shadow model and the Frames controller are gone; the pane is fed by `ByteStream::pump`
    (`gpui/stream`). `--terminals scratch` against a stock live herdr now ends panes "incompatible";
    the stock baseline and smoke move to isolated servers (the other session's follow-up).

## Exit report

When the queue is done, a final report covers:
- what was ported
- parity gaps
- friction, building on the spike's `FRICTION.md`
- **a detailed performance analysis** of the herdr round trip and the GPUI app
