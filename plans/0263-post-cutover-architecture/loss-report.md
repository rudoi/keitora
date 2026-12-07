# 0263 loss report

Checked: the proposal (`plans/0263-post-cutover-architecture.md`) against the five docs in this folder
(00 overview, 01 run settings, 02 lifecycle tests, 03 app model, 04 hook recorder) and the
`refinement_history` in `WORKFLOW_STATE.json` (cycles 1 and 2). Read-only check. Bracketed names are the
doc that covers the item; "D" numbers are decisions inside a doc and "3.x" are sections of 01.

## Preserved

Findings
- F1 env reads in keitora-tasks, including KEITORA_HOME and profile reads in expand_tilde; test homes
  hiding the leak by setting both vars; registry_view resolve taking roots; the clippy deny list [01, 2.1, 3.1, 3.3, 3.9].
- F2 platform::current() global [02, D1, D2]; FlowGuard refusal on Linux [02, D5]; home_host refusal on Linux
  [02, CI section]; gated launches cases and FakeHost session tests [02, Counts, Step 5].
- F3 RailStore inside RailView [03, D1, D2]; RailEvent relays and last_* mirrors [03, D4, D5]; remove-project
  drift [03, 2.6, D8]; direct Surface calls in settings, deps, board inspector, task form [03, D7, D9].
- F4 CLI and Fake agent copies of record_session [04, D1 to D5, Steps 1 to 3]; no test parsing Core's hook
  commands through the CLI [04, parse contract, Step 5].

Workstreams
- W1 process-registry twins deleted in keitora-core [01, 2.3, 3.9]; config.rs split with registry, project
  config and resolve_cli staying in tasks [01, 3.4]; discovery of agent CLIs and keitora moved to
  keitora-core::run [01, 3.5]; duplicate login_path merged into keitora-live login_env [01, 3.6]; keitora-live
  clippy.toml trimmed [01, 3.9]; CLI resolves roots from env as boot does [01, 3.3].
- W2 CI stays Linux-only with no native job, native-tests.yml untouched (R1) [02, Goal, Step 7; 00]; tests
  needing real processes stay native-only [02, D7]; guard test against naming a real server [02, Step 6].
- W3 AppModel entity owns the store and views subscribe [03, D1, D2, D4]; intents for settings, deps, board
  inspector (get, delete) and task form (new, update) [03, D7]; decide_lane derives from task rules (R3) [03, D10];
  active-project seam rule in keitora_surfaces::rules, applied by both adapters and read by both views (R4)
  [03, D8]; Projects contract refusal case (R4) [03, D8]; notification ordering risk [03, D11, Risks];
  harness screenshots for rail, board and settings [03, Validation].
- W4 one recorder operation used by CLI and Fake agents [04, D1 to D5]; contract test with a dev-dependency
  on keitora-core and the CLI clap definition [04, D7, Step 5].

Ordering, risks, docs, glossary
- R2 one PR, order W4, W1, W2, W3 [00, Order; 04; 01]. W2 waits for task 240 [02, opening]; W3 waits for task
  242 [03, Ordering gate]. W1 and W4 start now [00 table].
- Risks: active-project race [03]; wide effective_config change kept in one commit [01]; Linux-only failure
  budget [02, Step 5.6]; board behaviour change in PR text [03]; Cargo change with no cycle [03]; process-wide
  caches [01]; overlap with tasks 240 and 242 [01, 02, 03].
- docs/architecture.md updates per workstream [01; 02, Step 7; 03, Step 12; 04, Step 6]. Note: 00 lists
  sections 2 to 5 only, but 02 edits section 6 and 03 edits section 10.
- GLOSSARY: App model and Intent [03, D3, Step 12]; Run settings wording [01, 3.9].
- Singletonize corrections: PathRoots stamped on ProjectConfig [01, 3.2]; write-once spawn slot [01, 3.7];
  SessionHost::rules() [02, D3]; FlowGuard refusal removed [02, D5]; contract case replaced and tasks
  dependency made non-optional [03, D8, D10]; payload parsing stays in the CLI [04, Out].

## Modified

- Crate-wide disallowed_methods allow: not moved to the CLI bin. Deleted, with module-scoped allows on the two
  test guards; the CLI main already has its own allow [01, 3.9].
- unix_spawn_path: replaced by a write-once slot set by hosts, because tasks cannot call Core and reads no env [01, 3.7].
- Herdr discovery: release-folder helpers go to keitora-core deps/releases.rs, since only deps uses them; dead
  herdr helpers are deleted [01, 3.5].
- Process-wide caches become per-ToolEnv. The login probe is bounded at 3 s, and the CLI stops spawning a login
  shell for git, a small macOS change framed as a speedup [01, 3.5 to 3.7, Risks].
- stores.rs is only partly dead (ReadStores stays), not a whole twin [01, 2.3].
- Server and Sessions hold the rules: Sessions reads them from the host via SessionHost::rules(), and Live::open
  only passes them on, since it receives HostParts [02, D3].
- "Tests on any OS use both adapters": only the Mac-style lifecycle twins and rules tests run on Linux. The 87
  Windows lifecycle tests stay Windows-only because their fixtures need Windows Path semantics [02, D6].
- launcher.rs:166 .cmd path is not reached on Linux, so no change beyond the budget [02, FakeHost needs].
- "Keep viewing in the model only": FocusShell.target stays as the layout baseline and per-project view memory
  stays as UI state; the model holds view and window focus [03, D6].
- RailEvent count restated as 15 variants with 6 genuine UI or navigation events [03, section 9]; D5 keeps four
  surviving variants.
- Pane_overlay_store, diff, agent_update and modal dialog Surface calls stay direct, since they are effects,
  watches or modal phase state, not shared model state [03, D9]. The proposal's findings cite them; its scope did not.
- Board inspector intents include claim, done and unclaim with get and delete, since they share one call path [03, 2.5, D7].
- Projects contract: remove_of_the_active_project_clears_it is replaced, not added to, because it asserts the
  opposite of R4 [03, D8, section 9].
- Board behaviour: an open card on its own worktree is Dispatch or Queue, and backlog cards lose Release,
  matching the backend and the Demo [03, D10].
- Notification ordering: fixed handler order, RailView subscribes first, LaneSelected before routing [03, D11].
- The "775 window tests" figure is not repeated; the doc names the test files instead [03, Risks].
- Recorder placed in keitora-tasks hook_event.rs next to drive_store.rs, not beside the status store, since
  status.db is the app cache [04, D1].
- Payload parsing stays in the CLI; only the ordered writes move, as LocalStore::record_hook_event [04, Out].
- "None depends on another, so parallel lanes" becomes one ordered PR, with W1 before W2 and W2 before W3, to
  match R2 [00; 01, 02, 04 Cross-references].

## Intentionally dropped

- A keitora-core clippy.toml: not added, since the root file covers core and a copy would repeat the env list [01, 3.9].
- real::State god struct and the Session record [02, Out of scope].
- FocusShell replacement of target and decomposition of FocusShell and TerminalPane [03, Out of scope].
- Transfer effect interpreter and its handoff policy in pane_overlay_store.rs [03, D9, Out of scope].
- Renaming RailStore; merging the inspector claim with the card claim; any change to BoardStore [03, D3, D7].
- Rewriting Windows lifecycle fixtures for Linux, and narrowing other cfg(unix) and cfg(windows) branches [02, D6, Out of scope].
- Leaf crate for tool discovery; R5 stays with keitora-core [01, Out of scope].
- Registry format changes, removing registry_round_trips_at, and further UserConfig split [01, Out of scope].
- Atomic reply and state writes in the recorder; changes to hook command text or clap definitions [04, Out of scope].

## Unintentionally dropped

- Three herdr call allowlists and the duplicated fn value checker (proposal Out table, "Worth exploring").
- Seam bypasses (pane source, migration and first-run using a raw Live) and JSON round-trip type mapping that
  silently drops rows (proposal Out table, "Worth exploring").
- Transcripts split across five modules in two crates (proposal Out table, "Worth exploring").
- Refusals the Demo world still copies, and no refusal cases for onboard_project in the contract suite (proposal Out table).
- Nothing enforces that only boot names the live and core crates; needs a lint (proposal Out table, "Speculative").
- Path keys normalised locally and Result<_, String> pass-throughs (proposal Out table, "Speculative").
- Filing the Out items as follow-up tasks at the end of Plan: no doc records this step, so this check cannot
  confirm it happened.
- Banners as an AppModel subscriber (proposal Architecture diagram): no W3 scope or decision covers them.
- ADRs 0001, 0003 and 0005 "all stand" (proposal header): only ADR 0004 is cited, and W3 touches the backend
  seam that ADR 0005 covers.

Refinement history: cycle 1 (CI Linux-only, W2 keeps Linux lifecycle tests) and cycle 2 (R2 to R5) are both
reflected in the docs. Nothing from the refinement history is dropped.
