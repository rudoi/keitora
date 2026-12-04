# 0086 loss check (workflow stage 4)

Compared: the pre-fracture proposal (`git show 5b53958:plans/0086-terminal-latency-ceiling.md`) and
`refinement_history` in `WORKFLOW_STATE.json`, against `plans/0086-terminal-latency-ceiling.md` and
`plans/0086-terminal-latency-ceiling/01` to `06`. Also checked: `WORKFLOW_STATE.json` and
`docs/adr/0001-...md` where they hold current decisions.

Record-keeping issues found along the way (not losses, but they affect the record):
- The refinement history says "14 assumptions checked". The assumptions table has 16 rows, in both the
  pre-fracture proposal and the current one.
- The current main-doc table still says "the server doesn't appear to set `HERDR_BIN_PATH`". 05 Facts
  corrects that claim, and the table was not updated.

## Preserved

- Goal, option C decision, and herdr keeps PTYs, state, persistence, agent detection and CLI. Main doc, Goal and Decisions.
- The 16 assumption verdicts, with their file:line facts. Main doc, Assumptions table.
- Background numbers (0.4 ms, 0.9/1.2 ms, 7.75/9.73 ms, O(bytes) cost). Main doc, Background.
- Name `keitora-herdr`. Main doc Decisions 1; 05 Decisions 1; 02 D11 (binary and product strings).
- Snapshot = screen plus a recent window (2000 rows at fracture; revised after S0 to the `terminal.snapshot_history_rows` setting, default 500, under a 150 000-cell budget per build, with older history in chunks of at most 500 rows), with a 1.5 MB cap. 02 D1, D6 and Settled by S0; 01 snapshot gate; 03 "History window"; 04 "History from before attach", "The archive"; main Decisions 3.
- Appended hello, `PROTOCOL_VERSION` kept at 22. 02 D1, D3 and Tests; main Decisions 4; 05 D10.
- Coalesce into local `gpui-poc`, never pushed. Main Decisions 5; `WORKFLOW_STATE.json` base, trunk, staging_note.
- Auto-advance to review_gate. `WORKFLOW_STATE.json` `auto_advance: true`, staging_note (process state, not in the plan docs).
- Design-it-twice hybrid. 03 "The interface". Minimal design is the interface; flexible design is ReplayPort; common-caller scroll routing and cursor hold are in 04.
- `connect` / `pump` / `send`, `Screen` as a sink, `MemPort`/`MemServer`, `ReplayPort`. 03 Interface, Port at the seam.
- Rejected alternatives (multiplexed connection, observers and taps, stream owning the VT model, parsing thread with shared mutex). 03 Rejected.
- Client parser never answers queries. 03 `Screen` sink (type-enforced); 04 "No replies" test asserts `MemServer::input()` is empty; `Term<VoidListener>` kept.
- One owner for OSC 52, title, bell and cwd (herdr). 04 "No replies and no effects"; main table, "Raw bytes" row.
- Hooks PATH (bundled dir first, `HERDR_BIN_PATH` to bundled). 05 Decisions 5, D7.
- Trademark note (Apache-2.0 §6, outside counsel before distributing). Main Decisions 1; 02 D11; 05 Licensing note.
- Safety rules: no live-server start/stop, no `.keitora`/`.herdr` writes, `core::isolated` guards, kill by PID, tasklist check, `-j 4`, scrubbed results, local only. Main Safety; 01 Setup and Safety checklist; 03 contract-test rule.
- Early R1 findings: bimodal statistic, input/echo race falsified, previous key's cursor render, untraced gate stamps, fan-out to attached clients. 06 Early findings.
- Risk: engine divergence. Main Risks; 01 verdict; 04 Risks.
- Risk: Snapshot cost under lock. Main Risks; 02 D6 cap and Risks; 04 Risks; 01 Snapshot gate.
- Risk: out-of-band drift, with test-only checksum. Main Risks; 02 D5 table and checksum test.
- Risk: lock contention (tee inside reader critical section). Main Risks; 02 Risks. Mitigation changed, see Modified and Unintentionally dropped.
- Risk: 0085b work partly unused. Main Risks; 04 deletion table; 04 Risks.
- Risk: fork burden. Main Risks; 05 Risks.
- Risk: synthetic cadence bias. Main Risks; 01 load profile (human cadence, bursty load); 06 R1-b.
- Tauri app stays on Frames, fork serves both modes. Main Scope; 02 "Not in this workstream"; 04 Unchanged.
- Work plan S0 to S5 and R1. Main Work plan; 01 to 06 headers.
- Scope In and Out lists (fork never pushed, no real-server run, no bundling, no Tauri change, no upstream PRs). Main Scope.
- Coordination: blocked until 0085b merges, no pane edits before then. 04 header and S3 row; `WORKFLOW_STATE.json` coordination.agreed.
- Feed entry points (four), with the cite correction. 04 Facts.
- Scrollback client-owned: history on, display_offset rendering, wheel, page, live tail local; own-scroll accounting, `align_shift`, polling and seq/gap deleted. 04 S3 and deletion table.
- Windows cursor hold ported client-side, with fast path and flicker measurement. 04 Windows cursor hold; 01 S3 check.
- Wheel routing (mouse, DECSET 1007, local). 04 "Wheel, page keys and app-owned scroll".
- Selection, search and live tail on local history; wrap flags real. 04 S4.
- Controller ownership, resize rights, agent resume on attach. 02 D9, D10.
- Delivery lane separate from render slot and control lane; overflow marks needs-snapshot; reader never blocks. 02 D7, D8.
- Input bypasses main loop and does not scroll_reset. 02 D9; 04 "Any key or paste...scrolls view to live".
- Housekeeping: self-update disabled, manifest URLs repointed, LICENSE kept, modified files marked. 02 D11; 05 D6.
- Distribution: sidecar and `conpty/` layout, discovery (bundled step), exact build-id gate, `Bundled` layout, no `herdr update`, Zig 0.16.0 CI, Authenticode, macOS nested signing and notarization, first-switch restart, upstream rebase cadence. 05 D1 to D11 and checklists A to D.
- Exe-name assumptions to remove (`env.rs`, `config.rs`, `preflight.rs`, `tier2.rs`, `doctor.rs`). 05 checklist B.
- Early-findings R1 experiments R1-a, R1-b, R1-c (hidden-only path, cadence sweep, visibility sweep). 06 Experiments.
- Latency gate (p50 <= 0.9 ms, p95 <= 1.5 ms) and no-go fallback to option B. 01 Latency gate and Output.
- VT-engine decision by S0 data, with divergence reporting. 01 VT-engine verdict; main Decisions 2.
- Snapshot cost measured at 80x24 and 200x60, idle and loaded. 01 Snapshot cost.
- Perf-overlay diagnostics (`epoch`, `resyncs`). 03 Diagnostics.
- Wire-protocol tests (tags, frozen digests, handshake, lanes, input routing). 02 Tests; 03 Tests.

## Modified (justified)

- Snapshot "both screens": now the active screen only. When the alternate screen is active, the primary is omitted and a fresh Snapshot is forced on return. Reason: the formatter cannot emit the primary screen while the alternate is active (02 D6).
- Snapshot payload: `VtReplay` by default, `GhosttyState` only if S0 picks ghostty-vt. Reason: S0 decides the engine (02 Settled by S0).
- Paste: the pane composes paste and brackets only when bracketed-paste is on, instead of `terminal.input`. Reason: the stream mode writes input verbatim (04 Input).
- Hooks fact: the server does set `HERDR_BIN_PATH` for panes, so no fork change is needed for that. Reason: verified in code (05 Facts, which corrects the earlier "doesn't appear to set" claim). The main-doc table still carries the old claim.
- R1 start: main table says "any time"; 06 says it cannot start before the S0 `stream-probe` client exists. Reason stated in 06. The main table was not updated.
- Exe naming: bundled lookups use `keitora-herdr`; stock fallbacks keep `herdr`. Reason: a user-installed stock herdr is still a valid, non-stream choice (05 D3).
- Discovery order: bundled build is first among automatic steps; explicit overrides stay above it. Reason: dev and user pins must still win (05 D2).
- Rename scope: `HERDR_*` env vars, socket names, protocol ids and the `herdr-agent-state` hook key are not renamed. Reason: Keitora passes explicit paths and external hooks still look for these (02 D11).
- Stock-server hello behaviour: a stock server drops the connection with no reply, so the stream client sees EOF, not a version error. Reason: verified (02 Corrections). This is a fact change that 03 does not reflect (see Unintentionally dropped).
- Workstream labels: W1 to W5 became S0 to S5 and R1. Reason: cycle 2 fracture. The mapping sentence was dropped from the main doc; the content is in 01 and 04.
- Trademark: "rename, or ask for permission" became "rename" plus the counsel note. Reason: the user chose the name knowing the note (main Decisions 1). See Intentionally dropped.

## Intentionally dropped

- "Ask for permission" alternative to the trademark rename. Reason: user chose `keitora-herdr` with the note (main Decisions 1).
- Multiplexing all panes over one connection. Reason: rejected in 03 (one point of failure, herdr attaches one client per terminal).
- Observers, taps and unknown-event passthrough. Reason: rejected in 03 (no caller).
- Stream module owning the VT model. Reason: rejected in 03 (wide trait, poor locality).
- Parsing thread with a shared mutex. Reason: rejected in 03; decide from S0 data first.
- `AttachScroll`, `AttachMouse`, `ClipboardImage` not used on the stream path. Reason: 02 D1 (ignored for stream).
- Observer clients without resize rights. Reason: out of scope (02 D9).
- Image paste to a stream pane (`DirectTerminal`). Reason: unsupported for stream in v1 (02 D2).
- Kitty graphics images not in the Snapshot. Reason: v1 limitation (02 Risks). Its "see 04" pointer is dangling, since 04 does not discuss it.
- Running the fork as the real server, bundling, shipping, upstream PRs, Tauri changes, pushing. Reason: out until user sign-off (main Scope).
- Resize and reflow not in S0 recordings. Reason: coverage gap stated in 01; S1 must cover it.

## Unintentionally dropped

- Lock-free queue for the tee push (main Risks: "push into a lock-free queue only"). 02 D4, D7 and Risks now use a queue mutex, with no reason stated. Silent change.
- VT-engine verdict rule. User decision (cycle 3) was "engine (b) if alacritty diverges on everyday agent TUIs". 01 now picks (b) if any compared cell or cursor differs at any quiescent point in any of the three workloads. Stricter, no reason stated. Silent change.
- Pre-attach history fallback for engine (a): seed from `pane read --source recent` (approximate). In the pre-fracture S3 text; no trace in 04, which applies the Snapshot path to both engines without saying why.
- Deeper history fetched lazily (user cycle 3, decision 3). 04 says rows older than the window "are not fetched in this work". No reason; contradicts the decision.
- libghostty-vt vendor patches in CI (pre-fracture CI bullet). 05 D8 only uses `vendor/libghostty-vt.vendor.json` as a cache key.
- W1 and W4 re-scope (refine cycle 1, pending). Never mapped to S-numbers anywhere in the current docs.
- ADR 0001 is stale. Its status still says "the build's name [is] still open", so user decision 1 (`keitora-herdr`) has no trace in it. It also omits the Snapshot, hello and coalescing decisions.
- Stock-server rejection maps to `Incompatible` (03 EndReason table, "a stock server without stream mode"). 02 says a stock server drops the connection with no reply, so the client sees EOF, which 03 counts as a failed attempt. That leads to `Unreachable`, not `Incompatible`. Contradiction; the `Incompatible` path for stock servers is not reachable as written.
- Main-doc table row "Hooks call Keitora's herdr" still states the superseded fact (see Modified).
- Dangling cross-references: main table "see *Fork design*" (no such section); 03 cites 02 sections *Delivery*, *Tee*, *Snapshot*, which 02 does not have as headings; 02 kitty note says "see 04", which does not cover it.
