# 0159 — A live pick's reseed never depends on a second registry read

Branch `llm/andrew/keitora/0159-reseed-reread-failure`, off gpui-poc `da27835e`. Small: one file,
plus its tests.

## Goal

When `State::load` takes a forgotten live pick, it calls `registry::emit_project_reseed(self)`.
That call sends `PROJECT_CHANGED`, and `State`'s `EmitSink` handles it by reading the registry
again (`self.load()`). If that second read fails, the handler logs and returns without
announcing. This happens, for example, when the user's own Keitora is mid-write. The mark is
already taken, so the rail stays on the gone project.

## Choice

The orchestrator offered two fixes: `emit` reports failure and the mark is put back, or the
reseed carries the user already loaded. The second is smaller and closes the gap entirely:
- `State::load` already holds the user it just loaded, and the mark was taken from that load.
- It sends the reseed's four events itself, in `emit_project_reseed`'s order:
  1. `ProjectChanged`, with that user's active project;
  2. `WorktreesChanged`;
  3. `TasksChanged`;
  4. `SessionsChanged`.
- There is no second read, so there is no failure to undo.
- The core crate's `emit_project_reseed` and `State`'s `EmitSink` are unchanged for their other
  callers.

## Tests (red first)

- A test-only read count on `RegistryView`: a backend load that takes a forgotten pick reads the
  registry once and still emits `ProjectChanged` naming the registry's own active project. Today
  it reads twice, so the test is red.
- The existing reseed tests keep passing:
  - `a_forgotten_pick_reseeds_the_rail_even_when_settings_read_first`;
  - the live-registry test's forgotten-pick `current_project` check.

## Validation

- fmt and clippy in four configurations.
- The workspace tests (sandboxed env, with `HERDR_*`, `KEITORA_*` and `GIT_*` stripped).
- yarn tests, and every commit builds.
- Nothing touches the live herdr.

## Revision after code review (binding)

The code review found a gap in announcing from the load's own read. The forgotten mark may have
been set by another reader, such as a settings service, that read a newer registry than this
load. This load may then still list the project as active, and the mark is used up, so the rail
would be told a project that's gone. The final design combines the two offered fixes:
- If this load forgot the pick (`Loaded.forgot_pick`), its read shows the project gone, so it
  announces from that read. There is no second read.
- If another reader forgot it, the load reads afresh and announces from that. If the fresh read
  fails, the mark is put back (`put_back_pick_forgotten`; a pick made since supersedes it), and a
  later load tells.
- `project_event(user)` is the one source of the rail's `ProjectChanged`. A test holds the told
  reseed's events to the core's `emit_project_reseed`.

Tests, red first:
- `a_pick_another_reader_forgot_is_announced_from_a_fresh_read`: two reads, the fresh project.
- `a_reseed_whose_fresh_read_fails_waits_for_the_next_load`: nothing told, then told. A
  test-only switch on `RegistryView` makes a read fail.
- `the_told_reseed_is_the_cores_reseed`.

Follow-ups, not done here:
- `set_active_project` and `remove_project` still reseed through the re-reading handler, so a
  failed read there tells nothing. The user can retry, unlike a forgotten pick.
- `active_summary` returns `None` when the active project's config can't be read, so the rail
  can be told "no project" on a read failure. This predates the change.
