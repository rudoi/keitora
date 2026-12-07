# 0263 / W2: Lifecycle tests on the PR gate

Parent: `plans/0263-post-cutover-architecture.md` (finding F2, workstream W2, decision R1).
Siblings: `01-run-settings.md` (W1), `03-app-model.md` (W3), `04-hook-recorder.md` (W4).
Status: Stage 1 (Plan). Every file:line reference was taken at commit 19908f47 (code as of 5f2e11f6).

Read this first: **do not start implementing until task #240 has landed on `main`.** #240 rewrites
`keitora-live/src/sessions/{mod,flags}.rs` and `keitora-live/src/server/lifecycle.rs` (and their tests).
Rebase onto `main`, then re-verify every file:line in this document with the commands in Step 0.
Line numbers below will have moved. The names and the rules are what to trust.

## Goal

The session lifecycle that ships (launch, restart, terminate, recovery, transfer, switch, drive) is
tested on every PR, on Linux, which is the only CI platform. Decision R1: Windows and macOS runners
stay off because of their cost. This workstream adds no native CI job and does not edit
`.github/workflows/native-tests.yml`.

Two things stop that today:

1. Tests that run over `FakeHost` (a fake terminal server: no process, no pipe) are compiled out on
   Linux by `#[cfg(any(windows, target_os = "macos"))]`.
2. Without the gates they would still fail on Linux, because code asks a compile-time global,
   `platform::current()`, which names Windows rules on Linux, while `FakeHost` plays a Unix machine.

After this work the platform rules are an input. The server module and the sessions module are handed
their rules. Production hands them the host operating system's rules, and tests hand them whichever
set the test needs. The gates come off every test that needs no real process and no real operating
system API. About 375 tests become Linux-runnable (counted below) and about 100 stay native.

## Current state (evidence)

### The rules trait and its one global

- `crates/keitora-live/src/server/platform/mod.rs:34` `trait PlatformRules`: pure rules for sockets,
  folders, the pane shell, the run line, case handling and `flavor()`. `WindowsRules` and `MacRules`
  build on every OS.
- `platform/mod.rs:74` `pub fn current()` is `if cfg!(target_os = "macos") { &MacRules } else { &WindowsRules }`.
  On Linux it answers `WindowsRules`. This is the root of F2.
- `server/agent.rs:20-30` `enum Flavor { Windows, Unix }` and `Flavor::host()`, which is
  `platform::current().flavor()`.

### Every call site of `platform::current()` and `Flavor::host()` (non-test)

| Site | What it decides |
|---|---|
| `server/lifecycle.rs:174` (`overlaps`) | whether folder overlap also folds case |
| `server/lifecycle.rs:360` (`ServerHome::live_shell`) | the rules a live home is built with |
| `server/lifecycle.rs:406` (`ServerHome::to_stop`) | the rules of a stop-only home |
| `server/lifecycle.rs:738` (`quoted`, used by `classify_call` at 768) | whether a typed agent run line is allowed |
| `server/agent.rs:28` (`Flavor::host`) | the base of the next three rows and the two Sessions rows |
| `server/agent.rs:108` (`live_agent_forbidden`) | whether a `.app` bundle joins the forbidden folders |
| `server/agent.rs:182` (`CliDir::get`) | `cli_folder(platform::current(), ..)`, the managed CLI folder |
| `server/agent.rs:486` (`vet_live_agent`) | how an agent path and name are judged |
| `server/agent.rs:551` (`pane_path_front`) | the `PATH` separator and entry rules of a pane |
| `sessions/pane_io.rs:146` (`candidate_pids`) | which pids of a pane may be its agent |
| `sessions/pane_io.rs:177` (`names_image`) | the same rule, for a launch's wait |
| `flows/guard.rs:237` (`LiveFlows::update_home`) | whether the user's home is a folder a pane may open in |
| `server/gate.rs:419` (`lane_clear`) | calls `lifecycle::overlaps`, so it reads the global through it |

Not call sites: `server/agent.rs:985` (a test of `Flavor::host`) and `settings.rs:571`
(`Platform::current()` is a different, settings-only type).

`ServerHome` already holds the rules (`lifecycle.rs:325`, `rules: &'static dyn PlatformRules`) and
already has a constructor that takes them (`assemble_with`, `lifecycle.rs:429`; `mac_tests.rs:641`
calls it with both rule sets). The global is read only where the rules are first chosen (`live_shell`,
`to_stop`) and in free functions that never receive them. `Sessions` holds no rules at all. It reaches
them only through `Flavor::host()` in `pane_io.rs`, through the launcher (`launcher.rs:98`,
`vet_live_agent`) and through the flow guard.

### Other compile-time platform branches a FakeHost test path can hit

Most `cfg!(unix)`, `cfg!(windows)` and `#[cfg(unix)]` branches describe the OS the test process itself
runs on (file modes, shells in fake panes). They stay. `FakeHost` already branches the same way
(`sessions/fake.rs:40,46,48,164,473,665`), so on Linux it plays a Unix machine, correctly.

| Site | Verdict |
|---|---|
| `sessions/fake.rs:40-48,164,473,665` | stay: the fake's world follows the build's OS family |
| `sessions/pane_io.rs:260-270` (`is_script_or_renamed`, `cfg(unix)`) | stay: it reads the real exe file |
| `real/mod.rs:1164,1172` (`pane_foreground`, `cfg!(unix)`) | **change** to the host's flavor: it means "this host's panes are Unix" |
| `flows/guard.rs:181-204,239,559-592` | stay: how this OS starts a spawned CLI |
| `flows/agent_update.rs:63,217`, `flows/drive_live.rs:511` | stay |
| `hooks.rs:70,257,326,392,511,552` (`windows: cfg!(windows)`) | stay: the hook file format of the OS the files are written on |
| `flows/guard.rs:406-407` (`require_flows` returns `UNSUPPORTED_OS` when `!cfg!(any(windows, target_os = "macos"))`) | **change**: this refuses every live flow on Linux. See D5 |
| `flows/guard.rs:723-726` | the test of the line above; update with it |
| `host.rs:403,509` (`home_host`), `server/installed.rs:86-94` (`real_ops`), `lifecycle.rs:2522-2527` (`RealServerOps`) | stay: Linux has no real server and must keep refusing to build one |
| `server/paths.rs:113,141`, `server/scratch.rs:103-117,884` | stay: real server paths and scratch panes, never reached by a FakeHost test |

Correction to the proposal: the refusal at `host.rs:509` is `home_host`, the builder of the real
server host. `FakeHost` (`sessions/fake.rs`) has no Linux refusal. `home_host` must keep refusing on
Linux (`host_tests.rs:98` pins it). So nothing needs to change in `FakeHost` to make it "stop
refusing"; what `FakeHost` lacks is a way to say which rules it plays (D3).

### The gates

`grep -c 'any(windows, target_os = "macos")'` gives 109 hits in `sessions/tests.rs` and about 80 more
across 25 other files in `keitora-live`. The 109 are gate attributes, not tests. At 19908f47,
`sessions/tests.rs` holds 112 `#[test]`s:

- 58 carry the gate directly, and 24 more sit in `mod live_agents` (gated at the module, line 3140): 82.
- 2 carry `#[cfg(windows)]` (lines 758 and 2643).
- 28 are not gated.
- About 50 of the 109 gate attributes sit on helpers and imports, not tests.
- `mod live_flows;` (line 4271, file `sessions/live_flow_tests.rs`) is gated at the module: 31 more tests.

Gated tests elsewhere in `keitora-live`:

| File | Gated tests | Gate |
|---|---|---|
| `flows/tests.rs` | 72 (9 single, 63 in `mod on_the_home`, line 831) | `any(windows, macos)` |
| `tasks_tests.rs` | 62 (`mod launched` 12, `mod real_projects` 50) | same |
| `sessions/hold_tests.rs` | 6 | gated at `sessions/hold.rs:134` |
| `sessions/moved_tests.rs` | 13 | gated at `sessions/moved.rs:378` |
| `real/tests.rs` | 5 single, plus the contract cases below | same |
| `host_tests.rs` | 4 in `mod on_a_fake_os` (line 178) | same |
| `migrate/matching_tests.rs` | 1 (`paths_compare_without_case`, line 257) | same |
| `home_dispatch_gated.rs` | 3 | `lib.rs:31` |
| `tests/home_dispatch.rs`, `tests/home_drive.rs` | 1 each | `#![cfg(any(windows, macos))]` |
| `tests/mac_move.rs`, `tests/mac_home_shell.rs` | 1 each | `#![cfg(target_os = "macos")]` |
| `server/lifecycle/tests.rs` + `tests/live_agents.rs` | 65 + 22 = 87 | `cfg(all(test, windows))`, `lifecycle.rs:2648` |
| `server/lifecycle/mac_tests.rs` + `mac_tests/live_agents.rs` | 50 + 11 = 61 | `cfg(all(test, target_os = "macos"))`, `lifecycle.rs:2651` |

The contract suites. `sessions_contract!` has 41 cases, of which 22 are marked `launches` (12 launch
only, 10 launch and fakes). `agent_updates_contract!` has 8, of which 5 are marked `launches`. The
proposal says "22 of 42"; the measured figure is 22 of 41 sessions cases, plus 5 of 8 agent-update cases.

- `real/tests.rs:620` `sessions_contract!(real, launches: #[cfg(any(windows, target_os = "macos"))])`: 22 tests.
- `real/tests.rs:625` `agent_updates_contract!(real, launches: #[cfg(any(windows, target_os = "macos"))])`: 5 tests.
- `tests/live_canary.rs:192` `sessions_contract!(real, launches: #[cfg(any(windows, target_os = "macos"))], fakes: #[cfg(any())])`:
  the 12 launch cases that are not also `fakes` cases (the other 10 are already left out by `fakes`).

### Why the lifecycle tests are two sets

The Windows lifecycle tests (`lifecycle/tests.rs`) build their fixtures from Windows path strings
(`C:\Program Files\...`, `D:\repos\...`) and pass them through `std::path::Path`. On Linux a `Path`
does not split on a backslash, so `home.parent()` is `None` and `assemble_with` refuses the home
(`lifecycle.rs:446-455`). They cannot run on Linux without rewriting every fixture. The Mac twins
(`lifecycle/mac_tests.rs`) use POSIX fixtures (`/t/data`, `/opt/keitora-test`) over a fake system
(`World`, fake `ServerOps`) and use only `std::os::unix` and `tempfile`, nothing from `server::mac`. They
are the lifecycle tests that can run on Linux once the rules are injected.

### What FakeHost-driven tests need from Linux

- `FakeHost` (`sessions/fake.rs:66`, `#[derive(Default)]`) implements `SessionHost` (`fake.rs:382`) and
  `PaneIo` (`fake.rs:601`). It spawns nothing.
- Fake agent paths: `sessions/launcher.rs:166` `FakeLauncher::with_cmd_shims` already answers an
  extensionless name on Unix (`ext: if cfg!(unix) { "" } else { ".cmd" }`). `FakeLauncher::new` uses
  `std::env::consts::EXE_SUFFIX` (empty on Linux). `sessions/pane_io.rs:126` `cli_exe` does the same.
  `tools/keitora-test-home/src/agents.rs:107` sets mode 0o755 on installed fake agents, which the Unix
  vet (`mac_rules::is_executable`) needs. So the fake-path and separator assumptions already hold on any
  Unix; the `.cmd` at `launcher.rs:166` is a Windows-only branch and is not reached on Linux.
- `real/tests.rs` helper `agent_tuning` builds the launcher's forbidden set through
  `live_agent_forbidden`, which asks `Flavor::host()`. On Linux today that says Windows.

### The CI job

`.github/workflows/ci.yml` job `rust-linux` runs `cargo nextest run --workspace --locked --profile ci`
(profile in `.config/nextest.toml`: `retries = 0`, `fail-fast = false`) and
`cargo test --doc --workspace --locked`. No feature flags: `keitora-live`'s dev-dependencies turn on
`keitora-core/test-support`, `keitora-tasks/live-path-guard` and `keitora-surfaces/contract`, and its own
test-only code is behind `#[cfg(any(test, feature = "test-support"))]`. So every test that is no longer
gated runs in `rust-linux` with no workflow change. The job installs no herdr, and Linux has no
`RealServerOps` (`lifecycle.rs:2522-2527`), so no test compiled on Linux can start one; `home_host`
returns `Err` on Linux (`host.rs:509`). `native-tests.yml` (manual, Windows and macOS) stays as it is and
keeps running the full suite, which after this change is a superset of what Linux runs.

## Decisions

**D1. Where the rules come from.** `platform::current()` stays as the one production choice, called only
at the two process entry points: `host::home_host` (`host.rs:447`, the real server host) and
`installed::stop_installed` (the installer's stop). It is also what `FakeHost` falls back to (D3). Every
other consumer receives rules or a `Flavor`. Delete `Flavor::host()`.

**D2. `current()` follows the build's OS family.** Change it to
`if cfg!(windows) { &WindowsRules } else { &MacRules }`. Linux then gets the Unix rules, matching the fake
world. Production on Linux never reaches it (no server there), so no shipped behavior changes.

**D3. The Sessions side takes its rules from the host.** Add a required method to `SessionHost`
(`sessions/host.rs`, near line 116): `fn rules(&self) -> &'static dyn PlatformRules;`.

- `LiveHost` (`host.rs:211`) returns `self.server.home().rules()`. The server's home already holds the
  rules, so production has one source.
- `FakeHost` gets a field `rules: Option<&'static dyn PlatformRules>` (an `Option` so
  `#[derive(Default)]` still works), where `None` means `platform::current()`, and a builder
  `FakeHost::with_rules(self, rules)`. `FakeHost::default()` is unchanged for every existing test and for
  `keitora-app/src/banners/tests.rs`.
- `Sessions` gets no new field. It reads `self.host.rules()` through a private helper
  `fn flavor(&self) -> Flavor`. `Live::open` and `Exec::build` (`real/exec.rs:~106`) need no new
  parameter, because the rules travel inside `HostParts`.

Correction to the proposal ("`Live::open` chooses them"): `Live::open` receives `HostParts`, so the host
is where the rules are chosen. `Live::open` only passes them along.

**D4. The server side takes its rules in the spec.** Add a first field `rules: &'static dyn PlatformRules`
to `LiveShellSpec` (destructured at `lifecycle.rs:348`). `ServerHome::to_stop` and `installed::stop_on`
gain a leading `rules` parameter. Free functions stop reading the global and take their rules (or a
`Flavor`) from the caller: `overlaps(rules, a, b)`, `classify_call(rules, args)`,
`lane_gate` and `lane_clear` (`server/gate.rs:353,394`, `lane_gate(rules, r, worktree)`),
`CliDir::get(&self, rules)`. `LiveAgents` (the vet scope inside a home) gets a `flavor: Flavor` field set
by `live_shell`. Pass a `Flavor` where only the flavor is used: `live_agent_forbidden`,
`vet_live_agent`, `pane_path_front`, `candidate_pids`, `names_image`, `runs_agent_cli`,
`runs_besides_shell`, `seen`, `wait_seen`, `wait_runs`. Pass `&'static dyn PlatformRules` where more is
used. `RealCliLauncher::new` takes a `Flavor`. `LiveFlows::new` takes the rules (it needs `is_lane`).

**D5. Live flows are no longer refused by compile-time OS.** Delete the `cfg!` test in
`FlowGuard::require_flows` (`guard.rs:406-407`) and the `UNSUPPORTED_OS` constant. To keep the
protection (no live flow on an OS with no server), `State::with_sessions` (`real/mod.rs:~855`) builds
`LiveFlows` only when it was given `Some(sessions)`, which is exactly the case where a host exists
(`exec.rs:~101`, `(Some(paths), Some(host))`). On Linux production `home_host` returns `Err`, so there is
no host, no `Sessions`, no live flows, and a flow answers the generic "runs only on the home's live
lanes" `Unavailable`. Verify this claim in Step 4 before deleting the check: `Home::live_flows`
(`real/mod.rs:457`) needs only `self.sessions`, which is `Some` on every real-projects home whether or
not a host exists, so confirm `with_sessions` (`real/mod.rs:858`) is its only caller.

**D6. The two rule sets and where each is tested on Linux.** `MacRules` runs through the whole
Linux-runnable lifecycle (the Mac twins) and every FakeHost test. `WindowsRules` runs on any OS through
its own unit tests (`platform/windows_rules.rs`), the new rules tests below and the existing
`build(&WindowsRules, ..)` refusal at `mac_tests.rs:653-659`. The 87 Windows lifecycle tests stay
Windows-only because their fixtures need Windows `Path` semantics. Rewriting those fixtures so they run
on Linux is a follow-up, not part of W2.

**D7. Classification rule.** A gated test is:

- (a) **Linux-runnable** if it reaches no real process, no real socket or pipe and no OS API that exists
  only on Windows or macOS, and it uses only `FakeHost`, `Server` over fake `ServerOps`, the fake
  launchers and panes (`flows/fakes.rs`), or plain files in a temp folder. It may start `git` through
  `TestHome`; the already-ungated tests do too.
- (b) **Native-only** if any of these holds: it names `RealServerOps`, `home_host`, a real
  `keitora-herdr`, `std::process::Command` for anything but `git`, `winproc`, or the real Job, pipe or
  socket code; it depends on a file system behavior that differs on Linux (case folding, 8.3 names); its
  fixtures are Windows path strings handed to `std::path::Path`; or it is already `#[cfg(windows)]` only.

When in doubt, un-gate it, run it on Linux, and decide from the result (Step 5.6).

## Change list

Each step is one commit. After every step the tree builds and `cargo test -p keitora-live` is green on
Windows. From Step 5 on it is also green on Linux. Commits are plain Conventional Commits with no task
numbers (AGENTS.md).

**Step 0. Rebase and re-verify (no commit).**
After #240 has landed, rebase onto `main` and run, in `crates/keitora-live`:

```
grep -rn "platform::current\|Flavor::host" src tests
grep -rn 'any(windows, target_os = "macos")' src tests
grep -rn "cfg(all(test, windows))\|cfg(all(test, target_os = \"macos\"))" src
grep -rn "LiveShellSpec {" src tests ../../tools
grep -rn "impl SessionHost for" src
```

Compare with the tables above and update the line numbers you use. Record the new gated-test counts
with the counting rule in "Tests". If #240 added gated tests, classify them with D7. If #242 (rail
before activity) has landed, expect it to have edited `real/{mod,exec,tests}.rs`; if it has not, W2 edits
those files first and #242 rebases.

**Step 1. `current()` follows the OS family (D2).**
Edit `platform/mod.rs:74`. Add `current_is_the_build_s_family` in a new `#[cfg(test)] mod tests` there:
`(current().flavor() == Flavor::Windows) == cfg!(windows)`. Fix the doc comment: the rules this build's
server runs with; only the entry points call it.

**Step 2. The server module takes its rules (D1, D4 server half).**
- `LiveShellSpec.rules`; `live_shell` reads it (line 360 becomes part of the destructure).
- `ServerHome::to_stop(rules, settings, vars)` and `installed::stop_on(rules, ..)`; `stop_installed`
  passes `platform::current()`.
- `overlaps(rules, a, b)` (callers: `lifecycle.rs:470,480`, `gate.rs:419`).
- `classify_call(rules, args)`; `quoted` loses its global read (its caller `ServerHome::command`,
  `lifecycle.rs:681`, passes `self.rules`).
- `lane_gate(rules, r, worktree)` and `lane_clear`; `LiveGate::check(&self, rules, cwd)` is called by the
  server with its home's rules; `gate_tests.rs` passes `&WindowsRules`.
- `CliDir::get(&self, rules)` (callers near `lifecycle.rs:2265,2272`).
- `home_host` (`host.rs:447`) sets `rules: platform::current()`.
- Update every `LiveShellSpec { .. }` literal and every `to_stop` and `stop_on` call. The literals, as of
  19908f47: `home_dispatch_gated.rs:186`, `host.rs:447`, `host_tests.rs:277`,
  `lifecycle/mac_tests.rs:70`, `lifecycle/mac_tests/live_agents.rs:146`,
  `lifecycle/tests.rs:73,677,730,1774,1864,1965,2117,2222,2593`,
  `lifecycle/tests/live_agents.rs:154,493,636`, `tests/common/mod.rs:101`, and
  `tools/keitora-fake-agents/tests/{mac_real_server,mac_server,real_server,server_env}.rs`.
  Windows fixtures get `&WindowsRules`, Mac fixtures `&MacRules`, and the native real-server tests
  `keitora_live::server::platform::current()`. The macOS-only files cannot compile on the dev machine:
  edit them by reading them carefully, and let `native-tests.yml` prove them before the PR leaves draft.
- Add the new rules tests (see "Tests") in `server/lifecycle/rules_tests.rs`, declared `#[cfg(test)]`
  and ungated.

**Step 3. The sessions module takes its rules from the host (D3, D4 Sessions half).**
- `SessionHost::rules()`; `LiveHost::rules()`; `FakeHost` field, `with_rules` and `rules()`.
- `Sessions::flavor()`. Thread `flavor: Flavor` through `pane_io.rs`: `candidate_pids`, `names_image`,
  `runs_agent_cli`, `runs_besides_shell`, `seen`, `wait_seen`, `wait_runs` (the `_in` variants collapse
  into the plain ones). Callers: `sessions/mod.rs:1303`, `pane_io.rs:475`, `real/mod.rs:1131,1156`.
- `real/mod.rs` `pane_runs_agent` and `pane_foreground` read `se.flavor()`; replace `cfg!(unix)` at
  `real/mod.rs:1164,1172` with a comparison to `Flavor::Unix`.
- `live_agent_forbidden(flavor, ..)`, `vet_live_agent(flavor, ..)`, `pane_path_front(flavor, ..)` and
  `LiveAgents.flavor`. Callers: `lifecycle.rs:375`, `agent.rs:532`, `lifecycle.rs:2265,2272`,
  `launcher.rs:98`, `guard.rs:319,431`, `real/mod.rs:614`, `real/tests.rs:257`,
  `lifecycle/tests/live_agents.rs:459`.
- `RealCliLauncher::new(discover, forbidden, flavor)`, `live_launcher(home, flavor)` (`real/mod.rs:590`)
  and `live_agent_forbidden_of(home, flavor, exe)`. `Live::open_with` (`real/mod.rs:1885`) passes
  `host.as_ref().map(|h| h.host.rules().flavor())`; a home with no host builds the `Unlaunchable`
  launcher as today.
- `LiveFlows::new(.., rules)`; `update_home` uses its field (`guard.rs:237`); `State::with_sessions`
  passes `se.host().rules()`. The four test constructors in `guard.rs` (811, 931, 1153, 1332) pass
  `&WindowsRules` or `&MacRules` to match their fixtures.
- Delete `Flavor::host()` and the test at `agent.rs:985`.
- After this step `grep -rn "platform::current" crates tools` shows only `host.rs`, `installed.rs`,
  `FakeHost::rules`, native-only tests and `platform/mod.rs`.

**Step 4. Live flows stop being refused by OS (D5).**
Verify the D5 claim. Delete the `cfg!` check at `guard.rs:406-407` and `UNSUPPORTED_OS`. Condition
`live_flows` on `sessions.is_some()` in `State::with_sessions`. Rewrite the test near `guard.rs:720` so a
guard with no live flows answers "runs only on the home's live lanes" on every OS. Fix the module doc at
`guard.rs:2` ("on Windows and macOS only").

**Step 5. Lift the gates, then triage.** Build and run `keitora-live` on Linux after each item.

1. Helpers, imports and dead-code allowances. Remove the gate from every non-test item: about 50 in
   `sessions/tests.rs`; `flows/fakes.rs:63,97,103,236,244,274`; `flows/drive_swap.rs:108`;
   `flows/turns.rs:90,105,137`; `real/exec.rs:357,390`; `real/mod.rs:245,356,1975`;
   `sessions/mod.rs:499,1662,1668`; `sessions/fake.rs:272`; `sessions/pane_io.rs:125`; `status.rs:235`.
   Simplify `sessions/mod.rs:118-123` to `#[cfg_attr(not(test), allow(dead_code))]`.
2. `sessions/hold.rs:134`, `sessions/moved.rs:378`, and every gate in `sessions/tests.rs` except the two
   `cfg(windows)` tests, including `mod live_agents` and `mod live_flows`. Then the now-redundant gate
   at `live_flow_tests.rs:935`.
3. `flows/tests.rs`, `tasks_tests.rs`, the single gates in `real/tests.rs`, and `host_tests.rs`
   `on_a_fake_os` (its server home gets `&MacRules` off Windows, as its constants already branch).
4. The contract gates. `real/tests.rs:620,625` and `tests/live_canary.rs:192` become
   `sessions_contract!(real)`, `agent_updates_contract!(real)` and
   `sessions_contract!(real, fakes: #[cfg(any())])`. Keep the `launches:` argument in both macros
   (`keitora-surfaces/src/contract/{sessions,agent_updates}.rs`), because a world that cannot launch may
   come back, and fix the doc lines that say `#[cfg(windows)]`.
5. Mac twins. `lifecycle.rs:2651` `cfg(all(test, target_os = "macos"))` becomes `cfg(all(test, unix))`,
   and `lifecycle.rs:626` (`extras`) likewise. In `host_tests.rs` the Mac `sessions_host_contract` (line 89)
   becomes `cfg(unix)` and the `not(any(windows, macos))` variant (line 98) is deleted, so Linux runs the
   real `LiveHost` over the fake server too. Update the comment at `lifecycle.rs:2646-2647`.
   `mac_tests.rs` keeps its name (a rename is churn); fix its module doc if it says it is Mac only.
6. Triage. Run the whole crate on Linux. For each failure do one of two things: fix the code or the
   fixture (a portable bug, a path separator, a fixture that assumed Windows or macOS), or re-gate that
   one test with `#[cfg(any(windows, target_os = "macos"))]` and a one-line reason comment naming the
   D7(b) condition it meets. Never add a retry, a sleep or a longer timeout to get a green run (nextest
   has `retries = 0` on purpose); fix a flaky timing test by waiting on its event. List every re-gated
   test and its reason in the PR description.

**Step 6. Guard against touching a real server (new test, runs everywhere).**
In `flows/tests.rs`, next to `flow_and_fake_code_never_runs_or_copies_a_system_binary` (ungated), add
`ungated_tests_never_name_a_real_server`. It `include_str!`s the test files that are now ungated
(`sessions/tests.rs`, `sessions/live_flow_tests.rs`, `sessions/hold_tests.rs`, `sessions/moved_tests.rs`,
`flows/tests.rs`, `tasks_tests.rs`, `real/tests.rs`, `tests/live_canary.rs`) and asserts none contains
`RealServerOps`, `home_host(`, `keitora-herdr` or `KEITORA_TEST_HERDR_BIN`. Split each needle with
`concat!` so the file does not match itself, as the sibling test does.

**Step 7. Docs.**
`docs/architecture.md` section 6: add one paragraph saying sessions and the server take their platform
rules as input (`SessionHost::rules`, `LiveShellSpec.rules`), `FakeHost` plays the build's own family,
and the FakeHost session tests, the `launches` contract cases and the Unix lifecycle twins run on Linux
CI, while the Windows lifecycle tests and anything needing a real server stay native
(`native-tests.yml`). Section 3's contract-suite paragraph gets "including the `launches` cases, over
`FakeHost`". No new GLOSSARY term (`PlatformRules` is a code name, not domain language). In
`.github/workflows/ci.yml` only the comment above `rust-linux` may change, to say the FakeHost lifecycle
runs there. Do not add, remove or edit a job, and do not touch `native-tests.yml`.

## Tests

### Counts (measured at 19908f47; re-measure in Step 0)

Become Linux-runnable (D7a):

| Group | Tests |
|---|---|
| `sessions/tests.rs` (58 single gates + `live_agents` 24) | 82 |
| `sessions/live_flow_tests.rs` | 31 |
| `sessions/hold_tests.rs` | 6 |
| `sessions/moved_tests.rs` | 13 |
| `flows/tests.rs` | 72 |
| `tasks_tests.rs` | 62 |
| `real/tests.rs` single gates | 5 |
| `real/tests.rs` contract cases (22 sessions + 5 agent updates) | 27 |
| `tests/live_canary.rs` contract cases | 12 |
| `host_tests.rs` `on_a_fake_os` | 4 |
| Unix lifecycle twins (`mac_tests` 50 + `live_agents` 11) | 61 |
| Total | 375 |

Plus the Mac-variant `sessions_host_contract` (it already ran on Linux in its weaker `FakeHost`-only
form; it now runs the `LiveHost`-over-fake-server form) and the new tests below.

Stay native-only (D7b), about 100:

| Group | Tests | Reason |
|---|---|---|
| Windows lifecycle (`lifecycle/tests.rs` 65, `tests/live_agents.rs` 22) | 87 | Windows `Path` fixtures |
| `sessions/tests.rs` `cfg(windows)` | 2 | Windows only by design |
| `home_dispatch_gated.rs` 3, `tests/home_dispatch.rs`, `tests/home_drive.rs`, `tests/mac_move.rs`, `tests/mac_home_shell.rs` | 7 | a real `keitora-herdr`, `RealServerOps` |
| `host_tests.rs` `mac_shell_env` | 3 | the macOS login-shell probe |
| `migrate/matching_tests.rs` `paths_compare_without_case` | 1 | file system case behavior |

Counting rule for Step 0 and the PR description: count `#[test]` attributes inside each gated item,
including every test inside a gated `mod`, and count a contract macro case once per macro expansion that
compiles it. The authoritative before and after numbers come from `cargo nextest list -p keitora-live
--locked` on Linux. After minus before should equal 375, less any tests re-gated in Step 5.6, plus the
new tests.

### New tests

All run on every OS.

- `platform/mod.rs`: `current_is_the_build_s_family` (Step 1).
- `server/lifecycle/rules_tests.rs` (Step 2), each asserting both rule sets in one test:
  - `a_run_line_is_judged_by_the_injected_rules`: `classify_call(&MacRules, ["pane","run","p1", mac_line])`
    is `Ok` and `classify_call(&WindowsRules, ..same..)` is `Err`, and the Windows line the other way
    round (each line made by its own rules' `run_line`).
  - `overlap_case_folding_follows_the_injected_rules`: `overlaps(&MacRules, "/t/Repos/a", "/t/repos/a/b")`
    is true and `overlaps(&WindowsRules, ..)` is false for the same strings.
  - `a_home_built_by_one_family_refuses_the_other_s_paths`: both directions through `assemble_with`,
    plus `to_stop` (the existing `mac_tests.rs:653-659` covers `assemble_with`; keep it).
  - `the_managed_cli_folder_follows_the_injected_rules`: `CliDir::get(&MacRules)` accepts a POSIX folder
    and `CliDir::get(&WindowsRules)` refuses it; a drive folder the other way.
- `sessions/tests.rs` (Step 3): `sessions_judge_a_pane_by_their_host_s_rules`. `FakeHost::with_rules(&WindowsRules)`
  makes `Sessions::flavor()` answer `Flavor::Windows`, and `FakeHost::default()` answers the build's
  family. With a scripted `Procs::Fixed` list whose only pid is the pane's shell and whose image is not
  a shell, `runs_agent_cli` is true under `Flavor::Unix` and false under `Flavor::Windows`.
- `flows/guard.rs` (Step 4): `update_home_follows_the_injected_rules` (`/Users/x` accepted with
  `&MacRules`, refused with `&WindowsRules`; `C:\Users\x` the other way) and
  `a_guard_without_live_flows_refuses_by_name_on_every_os`.
- `flows/tests.rs` (Step 6): `ungated_tests_never_name_a_real_server`.

## Validation

1. Windows (the dev machine): `cargo test -p keitora-live` and `cargo test --workspace` stay green after
   every step. Set `TMP` and `TEMP` to a folder on D: for the run, strip every `HERDR_*` variable from the
   shell first (the shell sits inside a live herdr pane), and build when the machine is not loaded. Never
   start, stop or touch the user's running herdr or keitora.
2. Linux, before pushing, under WSL or a Linux container, with the same `TMP` and `HERDR_*` rules:
   `cargo nextest run -p keitora-live --locked` and
   `cargo clippy -p keitora-live --all-targets --locked -- -D warnings`. Run
   `cargo nextest list -p keitora-live --locked` before Step 5 and after Step 6 and put both totals in the
   PR description.
3. The proof is the CI job `rust-linux` (`cargo nextest run --workspace --locked --profile ci`). Its junit
   artifact (`nextest-junit-linux`) must list the tests named above. Check by name:
   `launch_terminate_restart_follow_the_mock` appears under `real::tests::sessions_contract` and in
   `live_canary`, and a Unix lifecycle test appears under `server::lifecycle::mac_tests`.
4. No contact with a real herdr: `grep -rn "RealServerOps\|home_host(" crates/keitora-live/src` hits only
   code compiled on Windows or macOS, plus the Linux refusal in `host.rs`, and
   `ungated_tests_never_name_a_real_server` is green.
5. After any later rebase, re-run only the touched crates and clippy; the full suite once before landing.
6. `native-tests.yml` (manual) on Windows and macOS once before the PR leaves draft. It is the only
   proof for the macOS-only files edited in Step 2.

## Risks

- **Linux-only failures once the gates come off.** Tests that passed on macOS may lean on macOS behavior
  (a case-insensitive disk, `/private` canonical paths, a macOS-only `cfg(target_os)` branch such as
  `real/mod.rs:326` or `login_env.rs`). Step 5.6 is the budget for this. Each re-gate needs a reason, and
  a long re-gate list means D7 was applied too loosely; update the counts in the PR if so.
- **Timing.** `sessions/tests.rs` uses waits of 5 s and 30 s (`WAIT`, `RECOVERY_WAIT`) and real threads. A
  shared CI runner is slower than a developer machine. Fix by waiting on events, never by retry.
- **Run time of the Linux job.** About 375 more tests, each building a Test home (a few `git` runs).
  Expect a visible rise in `rust-linux` time; compare the junit artifact. If it grows by more than a few
  minutes, record it and raise it with whoever owns CI. R1 forbids new native jobs; a second Linux job
  is a separate decision.
- **Flow protection (D5).** Deleting the OS check relies on "no host means no live flows". If Step 4 finds
  another path that builds `LiveFlows` without a host, keep the check but express it as a rules fact (a
  `PlatformRules` method that is true for both current sets) instead of `cfg!`, and report it.
- **Public API churn.** `LiveShellSpec`, `ServerHome::to_stop`, `classify_call`, `vet_live_agent`,
  `live_agent_forbidden`, `pane_path_front`, `lane_gate` and `SessionHost` change. The only users outside
  `keitora-live` are `tools/keitora-fake-agents/tests/*` (Step 2) and `keitora-app`'s `managed_stop.rs`,
  which calls `stop_installed` (signature unchanged). Compile `cargo check --workspace --all-targets` on
  Windows; the macOS-only test files cannot compile there, so read them line by line.
- **Overlap with other work.** #240 lands before this (see the top). #242 edits `real/{mod,exec,tests}.rs`,
  which Steps 3 to 5 also edit; whichever lands second rebases. W4 edits
  `tools/keitora-fake-agents/src/hooks.rs`, while Step 2 edits that crate's `tests/`, so the files do not
  collide. The ungated hook-state tests (`hook_state` in `sessions/tests.rs`) are only as faithful as the
  Fake agents, so land W4 first, as the parent's commit order says.

## Out of scope

- Extracting `real::State` and the Session record (flags, pane binding, generation and epoch counters).
  They are follow-up tasks; this work only removes the rules global they would otherwise inherit.
- Rewriting the Windows lifecycle fixtures so `WindowsRules` lifecycle runs on Linux.
- Any new CI job, any change to `native-tests.yml`, any Windows or macOS runner.
- Running `home_dispatch*`, `home_drive`, `mac_move` or `mac_home_shell` anywhere new (they need a real
  server).
- `FakeHost` playing a Windows machine on Linux (its images and paths follow `cfg!(unix)`).
  `FakeHost::with_rules` only changes which rules `Sessions` judges by, and exists for the one seam test.
- Narrowing the other `cfg!(unix)` and `cfg!(windows)` branches marked "stay".

## Cross-references

- `01-run-settings.md` (W1): W1 trims `keitora-live/clippy.toml` and moves tool discovery into
  `keitora-core::run`. Neither touches the files above except `real/mod.rs` (the discovery call inside
  `live_launcher`). No ordering constraint beyond the parent's commit order (W4, W1, W2, W3).
  `platform::current()` is not on the clippy deny list, and W2 adds no entry to it.
- `03-app-model.md` (W3): W3 starts after #242 and after this work. It must not rely on `Flavor::host()` or
  `platform::current()`; neither exists on app-facing paths afterwards. `FakeHost::default()` keeps its
  signature, so the banner tests W3 moves are unaffected.
- `04-hook-recorder.md` (W4): the ungated tests that read hook state through Fake agents depend on W4's
  single recorder; land W4 first.
