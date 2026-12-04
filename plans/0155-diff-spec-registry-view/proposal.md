# 0155 — The diff base reads the registry through the home's view

Branch `llm/andrew/keitora/0155-diff-spec-registry-view`, off gpui-poc `9276534d`. Small: one
subsystem, three files.

## Goal

`diff::spec` (`gpui/backend-real/src/diff.rs`) re-reads the registry on each base-cache miss, so
a base set after a call resolved its target is not cached stale. It reads the file raw, with
`UserConfig::load_from`, skipping the sandbox filter and the live shell lane's scope that every
other registry read now gets through `RegistryView`.

On a sandbox, an entry edited after the target resolved can point outside the sandbox. `spec`
then resolves that project's `keitora.toml` and its worktree overrides outside the sandbox. On
the live lane, a project other than the lane's could be resolved the same way.

## Scope

In:
- `RegistryView::project(key)`: `key`'s entry, read afresh, with the lane scope applied (live) or
  the sandbox filter applied (sandbox). `None` when the entry is gone or out of view.
- It does not apply the preview's project pick. The pick only changes which project is active,
  and applying it here would consume a forgotten-pick signal on a diff-pool thread (the
  shared-pick issue).
- `RegistryView::load` and `project` share one scoped read.
- `diff::Target` keeps a clone of the home's view instead of the registry path, and `diff::target`
  takes the view.
- `spec` reads through `view.project(key)`. An entry that is gone or out of view falls back to the
  config the target was resolved with, which was in view when resolved: the existing fallback for
  an unreadable registry.

Out:
- The shared live pick's reseed is #156.
- `write_base` already writes only through `State::writable_registry`, so it is unchanged.

## Tests (written first)

1. Sandbox: a target is resolved, then the registry's entry is moved outside the sandbox, with a
   base override set for the worktree under the outside root. `spec` keeps the resolved base and
   never returns the outside one. Today it returns the outside one.
2. `RegistryView::project`:
   - a sandbox drops an entry outside it;
   - the lane gives its own project, with the inert DB, and `None` for any other;
   - live without a lane gives the entry;
   - none of these touch the pick.
3. The live lane: a diff call on a project outside the lane is `NotFound`; it never resolves.
4. The existing `a_base_set_after_a_call_resolved_is_read_afresh_on_a_cache_miss` keeps passing.

## Validation

- fmt and clippy in four configurations (all-targets, bins, +perf, +perf,screenshot).
- The workspace tests, sandboxed: `KEITORA_CONFIG_HOME` and `KEITORA_HOME` point at temp dirs,
  with `HERDR_*`, `KEITORA_*` and `GIT_*` stripped.
- yarn tests, and every commit builds.
- Nothing touches the live herdr.
