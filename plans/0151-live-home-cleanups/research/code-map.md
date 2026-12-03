# 0151 research: code map of the five cleanups

All references are to gpui-poc `a7d1fdac`. The recommendation is to do items 5, 2, 1 and the
terminal part of 3, and to drop item 4, because folding it would change behaviour.

## 1. One shared registry view

**Current code.** Two readers each apply the scoping on their own:
- `State::load` (`gpui/backend-real/src/real.rs:364-388`) runs `UserConfig::load_from`, then
  `home.lane_scope()` (`real.rs:149-157`), then `LaneScope::apply` (`real.rs:250-264`). It then
  either runs `filter_registry` and logs the dropped entries, or runs `LiveActive::apply`
  (`real.rs:271-293`) and calls `emit_project_reseed` when that returns true.
- Settings' `Registry::load` (`settings.rs:123-145`) does the same steps but drops both the reseed
  flag and the dropped list. It gets four separate parameters through `Settings::new`
  (`settings.rs:479-493`), passed from `RealBackend::with_parts` (`real.rs:719-723`).

Writes are checked in two places, with different messages:
- `Home::writable_registry` (`real.rs:177-182`, message `LIVE_REGISTRY_READ_ONLY` at
  `real.rs:541`);
- `Registry::writable` (`settings.rs:148-153`, message `WRITES_SANDBOX_ONLY` at
  `settings.rs:447`).

Other branches on the same fact:
- `Home::is_live` (`real.rs:185`), used at `real.rs:981`;
- `lane_scope().is_some()` turning the schedule off (`real.rs:675`);
- `self.registry.sandbox` (`settings.rs:644`).

**Proposal.** A `pub(crate)` module `registry_view.rs`:
- `RegistryView { path, scope: Sandbox{root} | Live{pick: LiveActive, lane: Option<LaneScope>} }`;
- `load() -> Loaded{user, dropped, pick_forgotten}`;
- `writable()`, `sandbox_root()`, `is_live()`, `is_lane()`.

`State` holds the view and `Settings::new` takes one view. `LaneScope` and `LiveActive` move into
the module unchanged. The order is kept: the lane scope first, then the pick or the sandbox filter.

**Files:** `real.rs`, `settings.rs`, `lib.rs`, the new module, and imports in `real_tests.rs`.

**Pre-existing issue, kept as is:** the two readers share one `LiveActive`. If the settings reader
is the first to load after the picked project is removed, the pick is forgotten and the backend
never emits the reseed. `diff::spec` (`diff.rs:174`) also reads the registry raw, without the lane
scope. Both stay out of this task.

**Tests today:**
- `real_tests.rs:1302` (`a_live_pick_lies_over_the_registry_until_its_project_goes`);
- the live-registry-untouched test (`real_tests.rs:~1195-1290`);
- `an_unsandboxed_home_serves_no_deps_and_saves_nothing` (`real_tests.rs:1053`);
- `sessions/tests.rs` `the_live_home_reads_only_the_lanes_project_and_opens_no_task_db`.

**New:** a table test of `RegistryView::load`.

## 2. One launch place enum

**Current code.**
- `Launch { home, state_file: Option, sandbox: Option, live_shell: Option }` is defined at
  `launch.rs:30-40` and built at `:109-123` and `:222-232`.
- `main.rs:306-313` branches on `state_file`.
- `main.rs:325-343` passes `sb` and `live_shell` into
  `focus::sandbox::plan(backend, terminals, Option<&Sandbox>, Option<&LiveShellLaunch>)`
  (`focus/sandbox.rs:37-67`). There, `(Some(sb), _)` silently wins.
- `main.rs:518-522` rebuilds `SmokePlace { Sandbox, Live }` (`session_smoke.rs:279-320`) with a
  `_ => None` arm. `SmokePlace` is matched at `session_smoke.rs:581, 715, 738, 813, 896`.
- `cli.rs` `session_smoke_rules` is flag checking at parse time; leave it.

**Proposal.** Put the types in backend-real `launch.rs`. The model crate can't hold them, because
`Sandbox` and `LiveLane` are backend-real types:
- `Launch { home, place: Place }`;
- `Place::{Live, Session(SessionPlace::{Sandbox, LiveShell})}`;
- `Launch::state_file()`;
- `plan(..., Option<&SessionPlace>) -> Plan::{None, Serve(&SessionPlace), Refuse}`.

`SmokePlace` is deleted. It removes these illegal states:
- a sandbox and a live shell lane at once;
- a state file without a sandbox;
- a smoke run on the plain live home.

**Tests today:** the `launch.rs:244-421` tests, which assert on the old fields, need a rewrite.
Also:
- `focus/sandbox.rs` `only_the_real_backend_on_a_sandbox_with_managed_terminals_gets_a_server`;
- `cli.rs` `live_managed_terminals_run_only_as_the_scripted_lane`;
- the `session_smoke` tests.

## 3. Duplicated test fakes

| Duplicate | Where |
|---|---|
| A `LiveReads` fake of a healthy live machine (same image, socket, 0.9.5, protocol 22, pipe present) | `gpui/terminal/src/live_gate_tests.rs:22-102` (`Fake`, `Cell`) and `sandbox_server/tests.rs:1158-1224` (`LiveFake`, `AtomicUsize`) |
| The `LANE` constant | `live_gate_tests.rs:10` and `sandbox_server/tests.rs:1226` |
| A `PaneInfo` builder | `live_gate_tests.rs:12` and inline at `sandbox_server/tests.rs:1206` |
| Building a live-lane home over a sandbox registry | `launch.rs:314-339` (`live_world`, `smoke`) and `sessions/tests.rs:690-708` (`live_smoke`). The second repeats the lane resolution from `launch.rs:164-221` |

Not duplicates:
- `vars()` helpers: they are in different crates and trivial.
- `SandboxOps` fakes (`sandbox_server/tests.rs:116-260` and `focus/sandbox.rs:476-524`): they do
  different jobs.
- The session smoke's fake `Driver`: there is only one.

**Where shared helpers go.** Inside each crate under `#[cfg(test)]`, with no new feature:
- terminal: a `live_fake` module holding `FakeLive::healthy()` (`Send + Sync`), `LANE` and
  `pane()`. `sandbox_server/tests.rs:1363` asserts `Some(1)` panes, so the panes are passed in.
- backend-real: `sessions/tests.rs::live_smoke` goes through
  `launch::live_smoke_launch(LiveSignoff::for_tests(), …)`.

A cross-crate fake would need a terminal `test-support` feature. `signoff_sites.rs:81` only scans
`keitora-ui-model` lines, so widen that scan before adding one.

## 4. Folding `live_server` into `capture_live`: drop

**The overlap.** `gpui/terminal/src/isolated/guards.rs:203-248` (`capture_live`) and
`live_gate.rs:73-132` (`live_server`) both check that the markers name the same PID, that the
process is alive and is herdr, and that `status` reports the live socket.

**The differences:**
- `capture_live` treats missing markers or a dead process as an error, where `live_server`
  returns `Ok(None)`.
- `capture_live` has no PID-reuse check, no pipe probe and no protocol requirement.
- `capture_live` returns `LiveIdentity`, which includes the markers and the image. `pre_checks`
  and `identity_changes` (`guards.rs:380, 644, 765`) depend on that.
- The error types differ.

Folding would make isolated runs stricter, which is a behaviour change, and
`isolated/tests.rs:806-873` would change with it. A shared-helper version saves about 20 lines
but couples a pre-existing module to the new gate. `read_live_server` (`session_smoke.rs:448-460`)
is already a thin wrapper.

## 5. A live server that can't exist without its gate

**Current code.**
- `real_live_host` (`focus/sandbox.rs:424-448`) builds the server in three steps:
  `SandboxHome::live_shell`, then `RealLiveReads::new`, then
  `SandboxServer::new(home, ops).with_live_gate(...)`.
- The gate is an `Option` on the server (`sandbox_server.rs:713`), so a server without a gate can
  be built. It is refused only in `create` (`sandbox_server.rs:741-747`), and the test at
  `tests.rs:1395-1405` checks exactly that.
- `SandboxHome` is `Clone` and `server.home()` is public. Making `live_shell` private wouldn't
  close the hole: a cloned live home can still go to `SandboxServer::new`.

**Proposal.**
- `HomeScope::LiveShell { allowed, gate: LiveGate }`, with a hand-written `Debug` and `PartialEq`
  by `Arc::ptr_eq`;
- `SandboxHome::live_shell(signoff, gate, spec)` and `SandboxServer::live(signoff, gate, spec, ops)`;
- `with_live_gate` and the field are deleted, and `live_check` reads the gate from the scope.

The gate's order and `create`'s order (`sandbox_server.rs:1080-1102`) are unchanged. #104's
`real_account` and profile block go into `SandboxHome::new` after `assemble`, and the live path
never calls `new`.

**Tests today:** `sandbox_server/tests.rs:1283-1406`. The no-gate sub-case becomes impossible to
write and is removed.

**New:** `SandboxServer::live` refuses a bad lane.

## Size and order

About 13 files and roughly 600 changed lines, mostly in tests. The order, each step building on
its own:
1. the terminal fake;
2. the gate in the scope;
3. `Place`;
4. `RegistryView`;
5. the backend-real live-launch test helper.
