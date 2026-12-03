# 0156 — The live pick's reseed always reaches the rail; Home keeps one copy of its sandbox

Branch `llm/andrew/keitora/0156-live-pick-reseed`, off gpui-poc `e7c5f68f`. Small: one
subsystem, about five files.

## Goal

1. **A forgotten pick always reseeds the rail.** On live data the backend and the settings
   services read the registry through one `RegistryView`, so they share the preview's project pick
   (`LiveActive`). When the picked project leaves the registry, whichever reader loads first
   clears the pick, and only that reader is told (`pick_forgotten`). If the settings services load
   first (the agent-update prober or the providers check), the signal is dropped. The backend
   never emits `emit_project_reseed`, and the rail stays on the gone project until something else
   reseeds it. `registry_view::tests::clones_share_the_pick_so_only_the_first_reader_sees_it_forgotten`
   pins this today.
2. **`Home` keeps its sandbox root once.** `Home.sandbox` always equals the root in
   `sessions.mode = SessionMode::Sandbox { root, .. }`. `Home::sandbox` sets both, and every other
   constructor sets neither.
3. **A live server checks its home before it reads the live machine.** Since the gate moved into
   the live scope (#151), `real_live_host` builds `RealLiveReads` (which resolves the live herdr
   target) before the home's own checks. A bad data folder or lane is then refused with a
   live-herdr error instead of its own, after the live target was looked up.

## Design

1. `LiveActive` holds `{ key: Option<String>, forgotten: bool }`.
   - `apply` clears a gone pick and sets `forgotten`. It reports nothing.
   - `take_forgotten()` returns the mark and clears it.
   - `set` clears both.
   - `RegistryView::take_pick_forgotten()` forwards it (`false` on a sandbox).
   - `Loaded.pick_forgotten` goes away.
   - `State::load` takes the mark after its load and reseeds, so the next backend load reseeds
     whoever cleared the pick. The poller loads every period, so the rail is reseeded within one
     period.
   - Settings never takes the mark.
2. `Home.sandbox` is removed. `Home::sandbox_root()` derives it from `sessions.mode`, and
   `Home::view()` uses it.
3. `SandboxServer::live` / `SandboxHome::live_shell` take the gate as `impl FnOnce() ->
   Result<LiveGate, String>`. It is called only after the lane checks and `assemble` pass. A
   failure is `Refused`. The app passes `|| RealLiveReads::new(pin).map(...)`.

Out:
- The `diff::target(user, view, ..)` tidy-up. Folding the load into it would bypass `State::load`'s
  dropped-entry log, so it doesn't fall out of this work.

## Tests (written first)

1. Settings loads first after the picked project goes. The backend's next load still reseeds,
   and the rail gets `ProjectReseed`. The pinned view test flips: whichever reader cleared the
   pick, the mark waits for `take_pick_forgotten`, and only once.
2. `Home::sandbox_root()`: the sandbox's root on a sandbox home, `None` on the live and lane homes.
3. A bad lane or a data folder inside a live home is refused without the gate closure ever being
   called. A good spec calls it once. A gate error is `Refused`.

## Validation

- fmt and clippy in four configurations.
- The workspace tests (sandboxed env, with `HERDR_*`, `KEITORA_*` and `GIT_*` stripped), yarn,
  and a build of every commit.
- Nothing touches the live herdr.

## Refine cycle 1 (binding revisions)

An adversarial review against the code found no blockers. These revisions override the sections
above.

**Home and its view**
- R1. `Home::view()` is one match on `sessions.mode`: `Sandbox { root }` gives the sandbox view,
  and `LiveShell` or no sessions gives the live view. `Home::sandbox_root()` comes from the same
  match. Test: `Some(sb.root())` on a sandbox home, `None` on the `live_smoke`, `unsandboxed` and
  `live_at` homes. (`Home::live()` needs the user's config path, so it is left out.)

**The gate**
- R2. `assemble`'s last argument is a scope maker, `impl FnOnce() -> Result<HomeScope,
  SandboxError>`, called once every check has passed. No placeholder scope is swapped in. The
  sandbox path passes `|| Ok(HomeScope::Sandbox)`. `live_shell` builds `LiveShell` with the gate
  made in that closure, and a gate error becomes `Refused`.
- R7. A counted gate closure is never called for: no lane, a relative lane, a data folder in a
  live home, or a `live` overlap. A good spec calls it. A gate error comes back `Refused`.
  `real_live_host` itself has no test, because one would read live state. Its gate error text
  gains the `refused:` prefix (nothing in the app matches on it).

**The reseed**
- R3. Its test drives the real chain:
  1. pick a project, remove it from the (sandbox-shaped, unsandboxed) registry, and load through
     the settings' side (a clone of the view) first;
  2. then `poll_sessions_once()` (the poller calls `task_dbs`, which calls `State::load`) emits
     `Event::ProjectChanged`, the event `emit_project_reseed` sends.
- R4. `State::load` takes the mark right after `view.load()?` succeeds, so a failed load never
  consumes it.
- R5. View test: one forget is taken once (`true`, then `false`). `set` clears a pending mark. The
  pinned first-reader test flips.
- R6. The stale docs are fixed: `apply`, `Loaded`, `project()`, settings' `load`, and `Home`'s field
  and `view()` docs.
