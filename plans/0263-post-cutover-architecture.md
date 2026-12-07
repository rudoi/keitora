# 0263: Post-cutover architecture fixes

Branch: `llm/andrew/keitora/0263-post-cutover-architecture`, off `origin/main` (5f2e11f6)
Task: #263
Status: Stage 1 (Plan), proposal ready for refine
ADRs: 0001 (Keitora renders pane output), 0003 (vendored patch sets), 0004 (isolation is Run
settings) and 0005 (backend seam) all stand. W1 finishes what ADR 0004 promised.

## Why now

The GPUI cutover and the 0236 architecture sweep have landed. I reviewed the new state in three
parallel read-only passes: one over `keitora-app`, one over `keitora-live`/`-surfaces`/`-demo`, and one
over `keitora-core`/`-tasks`/`-terminal`/`-cli`. Each pass applied the deletion test, and I re-checked
every critical claim by hand. Most of the sweep's targets held. There is one server owner, eight
Surfaces whose contract suites run against both worlds, a Demo world with no rules of its own, and a
lint that enforces the Run settings rule in the app crates.

Four findings are critical. Each is a correctness or safety gap, or a blind spot in the tests of code
that ships, and each has already drifted. This proposal fixes those four and files the rest as
follow-up tasks (see "Out").

## Goal

After this work:

1. Run settings reach all the way down. No library code the app links reads the process environment or
   the OS profile folders. ADR 0004 says isolating a run means passing different Run settings; that
   will hold for project resolution too, and not only in the crates the clippy ban covers.
2. The session lifecycle that ships runs on the PR gate. The `launches` half of the Sessions contract
   and the `FakeHost` session tests run on Linux CI against the live adapter as well as the Demo.
   Linux is the only CI platform (Windows and macOS runners are off because of their cost), so the
   tests have to run there.
3. The app has one model, and every view action has one intent. The store moves out of the Rail view
   and views subscribe to it directly. The sweep started view intents for the rail, the board's claim,
   release and dispatch, and the banners; this work finishes them for settings, deps, the board
   inspector and the task form.
4. Recording a hook event is one operation. The CLI and the Fake agents call the same `keitora-tasks`
   function, and a test checks that the hook command lines Core installs parse in the CLI.

## Findings this addresses

| # | Finding | Evidence (verified) | Why critical |
|---|---|---|---|
| F1 | `keitora-tasks` reads env inside the app process | `keitora-tasks/src/lib.rs:7` allows `disallowed_methods` for the whole crate ("this crate is its own process"). `config.rs:53-93` `expand_tilde` reads `KEITORA_HOME`/`KEITORA_CONFIG_HOME` and `dirs::home_dir()`. `keitora-live/src/registry_view.rs:84`, "the one way the backend resolves a registered project", calls `effective_config` with no Run settings. | A run given its homes by `--home` alone would expand a file-less project's `~/.keitora/<name>` under the user's real profile. Test homes hide this because they also set both env vars (`tools/keitora-test-home/src/launch.rs:85-99`). The only guard is a deny list of about 90 entries in `keitora-live/clippy.toml`, and `keitora-core` has none. |
| F2 | The live session lifecycle never runs on PR CI | Every `ci.yml` job runs on `ubuntu-latest`, and `native-tests.yml` runs only on `workflow_dispatch`. `real/tests.rs:620` limits the `launches` contract cases (22 of 41 Sessions cases, plus 5 of 8 agent-update cases) to Windows and macOS. In `sessions/tests.rs`, 82 tests are gated the same way, though they run over `FakeHost` (singletonize count; the first review counted 109 gate attributes). `FlowGuard::require_flows` also refuses every live flow on Linux. | `server/platform/mod.rs:74` `current()` is a global fixed at compile time that returns `WindowsRules` on Linux. `lifecycle.rs:738`, `agent.rs:28,182` and `guard.rs:237` call it, and `host.rs:509` (`home_host`, the real-server builder) refuses a server on Linux. Regressions in launch, restart, terminate, recovery, transfer and drive reach `main` unless someone runs the native tests by hand. |
| F3 | The app's store lives inside the Rail view | `RailStore` is a field of `RailView`. Focus reads it through `rail.read(cx).store()` 7 times and writes through `rail.update` 13 times in `focus/mod.rs`. `RailEvent` has 15 variants, 9 of them pure relays, with `last_*` mirrors (`rail/mod.rs:340-417`, `sync` at 829-880). "What the user is viewing" is held twice, in `FocusShell.target` and `RailStore.viewing`. | The intents stopped halfway. Views still call Surfaces directly in `settings/form.rs` (6), `deps_ctl.rs` (6), `pane_overlay_store.rs` (7), `diff/mod.rs` (4), `dialog/agent_update.rs` (4), `board/inspector.rs` and `dialog/task_form.rs`. One drift has shipped: removing a project from Settings (`settings/form.rs:667-690`) skips the rail intent's fold (`store/intents.rs:187-195`) and leaves a stale expanded entry in the rail state file. |
| F4 | Hook-event recording lives in the CLI's `main.rs`, and the Fake agents copy it | `keitora-cli/src/main.rs:546-613` (`record_session`). `tools/keitora-fake-agents/src/hooks.rs:227-273` re-implements it and already calls different store functions (`session_reply_record`/`session_upsert` against `…_for_turn`/`…_with_id`). | Every Test-home test that relies on hook state runs through a copy that no longer matches production. No test feeds the hook command lines Core installs (`hooks/claude.rs:152-157`, `antigravity.rs:31-33`) through the CLI's parser. |

## Scope

### In

| Workstream | What changes |
|---|---|
| W1: Run settings all the way down | Path resolution in `keitora-tasks` takes its homes and the user profile as inputs. The CLI's `main` resolves them from env, as `boot` does for the app, and the crate-wide allow moves to the CLI bin. Delete the unused process-registry twins in `keitora-core::projects` and `transfer` (`registry.rs:50-81,122,255-278`, `summary.rs`, `worktrees.rs`, `open.rs`, `overview.rs`, `stores.rs`, `TransferRegistry::global`); grep finds no callers outside their own modules. Split `config.rs` (8483 lines). Registry and project-config resolution stay in tasks. Discovery of agent CLIs, herdr and `keitora`, plus the login-shell PATH probe, moves to `keitora-core::run` next to `RunSettings`' `AgentDiscovery`, and the duplicate `login_path` merges with `keitora-live/src/login_env.rs`. `resolve_cli` (the config rule that picks claude, codex or agy) stays in tasks: it is the only piece the CLI uses. Narrow `unix_spawn_path`, which the sweep's W11 left public. Cut `keitora-live/clippy.toml` down to the entries that still apply and add one for `keitora-core`. |
| W2: Lifecycle tests on the PR gate | The server and session modules are given their platform rules instead of looking them up through `platform::current()`. `Server` and `Sessions` hold them, and `Live::open` chooses them. `FakeHost` stops refusing on Linux. Remove the `cfg(any(windows, macos))` gates from the `launches` contract cases and the `FakeHost` session tests; lifecycle tests that need real processes stay native-only and run by hand through `native-tests.yml`. CI stays Linux-only: Windows and macOS runners are off on purpose because of their cost, so this workstream adds no native jobs. |
| W3: One app model, one intent per action | Move `RailStore` out of `RailView` into an app-level model entity. The Rail, Focus, board, deps, health and recovery views subscribe to it directly. Delete the `RailEvent` variants and `last_*` mirrors that only forward. Keep "what the user is viewing" in the model only. Finish intents for settings, deps, the board inspector (`task_get`/`task_delete`) and the task form (`task_new`/`task_update`). Remove-project gets one intent with one fold, which fixes the stale expanded entry. "The active project can't be removed" becomes a seam rule in `keitora_surfaces::rules`: the live adapter (`real/surface/projects.rs:101`, which accepts the call today) and the Demo both apply it, the two view copies (`rail/menus.rs:193`, `settings/user.rs:85`) read it, and the Projects contract suite gets a refusal case. The board's `decide_lane` (`board/dispatch_menu.rs:79-113`) stops copying the store's refusals and derives its drop and menu decisions from `keitora_tasks::rules`, which fixes its divergence on `assigned_to == worktree`. |
| W4: One hook-event recorder | Move `record_session`'s logic (reply first, then state, with the turn id and session id) into one `keitora-tasks` operation that the CLI and `keitora-fake-agents` both call. Add a test that generates Core's installed hook commands and parses each one with the CLI's `clap` definition. |

### Out (filed as follow-up tasks at the end of Plan)

| Finding | Strength | Why deferred |
|---|---|---|
| `real::State` god struct (about 25 fields and 45 methods; `Sessions` and `State` depend on each other) | Strong | Large, and it needs W2's injected platform rules first. Next in line. |
| One Session-record module that owns the flags, the pane binding and the generation/epoch counters | Strong | Depends on the State extraction. |
| `FocusShell` and `TerminalPane` god views, whose behaviour can only be tested through a window | Strong / Worth exploring | W3 moves the store out first; moving FocusShell's decisions into the model comes after. |
| Three herdr call allowlists and a duplicated `fn value` checker | Worth exploring | They could drift, but no bug has shipped. |
| Seam bypasses (pane source, migration and first-run use a raw `Live`); type mapping by JSON round-trip that silently drops rows | Worth exploring | Needs a decision on which flows stay live-only. |
| Transcripts split across five modules in two crates | Worth exploring | No shipped bug. |
| Transfer handoff policy in the untested effect interpreter | Worth exploring | Belongs behind the Sessions Surface; no shipped bug. |
| Refusals the Demo world still copies; no refusal cases for `onboard_project` in the contract suite | Speculative to Worth exploring | Low risk. |
| Nothing enforces the rule that only `boot` names the live and core crates | Speculative | Needs a lint. |
| Path keys normalised locally; `Result<_, String>` pass-throughs | Speculative | Cleanup. |

## Architecture

### W1: before and after

```
before: app boot ──RunSettings──▶ keitora-live ──▶ registry_view::resolve ──▶ keitora_tasks::effective_config
                                                                                  └─ reads KEITORA_HOME, dirs::home_dir()  ✗
after:  app boot ──RunSettings──▶ keitora-live ──▶ registry_view::resolve ──▶ keitora_tasks::effective_config(homes)
        cli main ──env→Homes────▶ keitora_tasks::effective_config(homes)
```

The input is a small value (Keitora home, registry folder, user profile). The app builds it from
`RunSettings`, and the CLI builds it from env. Only the CLI bin reads env for `keitora-tasks`. The
compile-time live-path guard (`live_guard`) stays.

### W2: the seam

`PlatformRules` is already a pure trait (`server/platform`). What changes is where the rules come from:
a field on the server and sessions modules, set by `Live::open`. Production passes the host OS's rules,
and tests can pass either set. Tests on any OS will then use both adapters (`WindowsRules` and
`MacRules`), which makes this a real seam.

### W3: the app model

```
before: FocusShell ─owns─▶ RailView ─owns─▶ RailStore      board/deps/settings ─▶ rail.read().store()
                     ◀─16 RailEvent relays + last_* mirrors─┘
after:  AppModel (entity, holds the store + viewing) ◀─subscribe─ Rail, Focus, Board, Deps, Settings, Banners
        every view action ─▶ Intent ─▶ controller ─▶ Surface;  fold settles the model once
```

`RailStore` keeps its 68 GPUI-free tests. The new model entity only owns the store; behaviour stays in
the plain store and its intent folds, so window tests can move to plain tests where possible.

### W4: the recorder

One function in `keitora-tasks`, next to the status and drive stores it writes, takes the parsed hook
event and does the writes in order. `keitora-cli` and `keitora-fake-agents` both call it. The contract
test lives in `keitora-cli`, with a dev-dependency on `keitora-core` for the installed command lines.

## Dependencies and ordering

W1 and W4 touch `keitora-tasks`, `keitora-core` and `keitora-cli`; W2 touches `keitora-live`; W3 touches
`keitora-app`. None depends on another, so they can run as parallel lanes. In one PR, the suggested
commit order is W4, W1, W2, W3. W4 goes first because it is the smallest and it makes the Fake-agent
tests match production again.

Two other worktrees have active tasks in the same code, so each workstream waits for the task it
overlaps to land (checked against their branches and plans on 2026-12-06):

| Active task | Worktree | Files it changes | Overlaps | Rule |
|---|---|---|---|---|
| #240 concurrent resume | main | `keitora-live/src/sessions/{mod,flags}.rs`, `server/lifecycle.rs` (+ tests), `keitora-core/src/recovery/{machine,driver}.rs`, `keitora-terminal/src/pane_status.rs`, `keitora-app/src/banners/recovery.rs`, one default in `keitora-tasks/src/config.rs` (`resume_concurrency`, line 565, and its test at 4760) | W2 heavily; W1 trivially | W2 starts only after #240 lands. W1 rebases over the one-line default. |
| #242 rail before activity | another worktree | `keitora-app/src/{store,startup_phases}.rs`, `rail/{mod,groups,layout,tests}.rs`, `keitora-live/src/real/{mod,exec,tests}.rs`, `keitora-demo/src/mock/*`, `keitora-surfaces/src/event.rs`, `keitora-core/src/activity/*` | W3 heavily; W2 lightly (`real/tests.rs`) | W3 starts only after #242 lands. |

W4 and W1 can start now. The commit order stays W4, W1, W2, W3, and the branch rebases onto `main`
before W2 and again before W3. If either task stalls, W2 or W3 waits rather than working around it;
none of this work edits a file those branches are rewriting until they land.

## Risks

- The seam rule for the active project makes the live adapter refuse a call it accepts today. Nothing
  in the app sends that call (both views block it first), so no user flow changes.
- W1 changes `effective_config` and related functions, which `keitora-cli` calls in many places. The
  change is mechanical but wide; make it one commit that includes the CLI wiring.
- Moving tool discovery in W1 moves process-wide caches. Keep their behaviour identical and covered by
  tests.
- With the gates removed, W2 may expose real Linux-only failures, such as path separators or the `.cmd`
  fake paths at `launcher.rs:166`. Budget a pass to fix them.
- W3 changes GPUI ownership. Subscriptions replace relays, so notifications may arrive in a different
  order. The 775 window tests cover this; also run the harness screenshots for the rail, board and
  settings.
- Four workstreams make a large PR. It lands as one PR, with each workstream a green commit group so
  review can go group by group.

## Singletonize corrections

The per-workstream documents in `plans/0263-post-cutover-architecture/` are authoritative where they
differ from this proposal. The main differences: W1 names the input `PathRoots` and stamps it on
`ProjectConfig`, and keeps a write-once spawn-path slot in tasks because tasks runs `git` itself; W2
gives `SessionHost` a `rules()` method (the host chooses, `Live::open` passes it on) and removes the
Linux refusal in `FlowGuard::require_flows`; W3 replaces the contract case
`remove_of_the_active_project_clears_it`, which asserts the opposite of R4, and makes the
`keitora-surfaces` dependency on `keitora-tasks` non-optional for the board rule fix; W4 keeps payload
parsing in the CLI and moves only the ordered writes, as `LocalStore::record_hook_event`.

## Decisions (refine)

| # | Question | Decision |
|---|---|---|
| R1 | CI coverage for W2 | CI stays Linux-only; Windows and macOS runners are off because of their cost. W2 makes the lifecycle tests run on Linux and adds no native jobs. (User) |
| R2 | PR shape | One PR, with four green commit groups in the order W4, W1, W2, W3. (User) |
| R3 | Board `decide_lane` rule copy | Folded into W3. (User) |
| R4 | "The active project can't be removed" | A seam rule in `keitora_surfaces::rules`, applied by both worlds and covered by the Projects contract suite. (User) |
| R5 | Where tool discovery goes | `keitora-core::run`, next to `AgentDiscovery`. The CLI uses none of it (its only call, `resolve_cli`, stays in tasks), and every discovery caller is `keitora-core` or `keitora-live`, which already depend on Core. A leaf crate would be a seam with one user. `keitora-fake-agents` calls `login_path` and would take a dev-dependency on Core. (Recommended by me; the user asked which was better) |

## Complexity

Large: five crates plus the CI test gates. Keep Fracture (one doc per workstream) and Singletonize, and do a light
Loss check.
