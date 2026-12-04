# 0127 — Diff watch release and worktree-name safety (#127 + #128)

One run for two diff-target fixes, both found by the diff backend review. They share core
code that the Tauri app and the GPUI backend both use.

## #128 — a worktree name is a name, never a path (safety)

**The problem.** The Tauri diff commands resolve the folder of their `worktree` argument
with `config.worktree_path(name)`. For an unknown name, that joins the name onto the
worktrees root. So `../x` resolves outside the project, and diff, watch and invalidate all
run there.

**The fix.** Core's `projects::open::configured_worktree_path` becomes the one resolver:
1. It first refuses any name that isn't a single folder name: empty, `.`, `..`, anything
   with `/`, `\` or `:` (a drive), and anything absolute or rooted.
2. It then accepts only the main worktree or a configured one, as it already does.

It's made public and used by:
- the Tauri diff glue;
- the GPUI real backend's `diff::target`;
- core's "open folder / shell" path, which already used it.

The name check runs first, so a bad entry in the registry's own list is refused too.

**Tests.**
- **Core:** every bad shape is refused, even when it's listed; a configured name and the
  main worktree resolve.
- **Tauri:** the glue's pure `active_in(config, worktree)` refuses `../x`.
- **Both GPUI backends:** a contract case that `../alpha`, `alpha/../bravo` and an absolute
  path are NotFound on the mock and the real backend.

## #127 — watch_stop releases what watch_start acquired

**The problem.** `worktree_diff_watch_stop(worktree)` resolves the folder again from the
*active* project. After a project switch it releases the new project's folder and leaks
the old one's watcher.

**The fix.** Core's `DiffWatchers` gains `acquire_for(key, dir)` and `release_for(key)`.
They record which folder each acquire under a caller's key took, and a release takes back
the most recent one for that key, with no re-resolution. The Tauri commands use the
worktree name as the key, so the IPC doesn't change. The GPUI backend already releases
through its `WatchSlot`.

**Tests.**
- **Core:** an acquire for `alpha` at folder A, then a release for `alpha`, releases A and
  never touches folder B. A release with nothing held does nothing.
- **Nested acquires:** two acquires under one key release in reverse order.

## Review outcomes (`/code-review high`)

- **Fixed: name-keyed release replaced by a token.** Pairing stops to starts by worktree
  name, newest first, broke in two ways:
  - it could release another view's watcher (two projects' `alpha`, with the async calls
    out of order);
  - it could let a stop overtake its own start, now that the stop resolves nothing, and
    leak the hold.

  Now `worktree_diff_watch_start` returns a token for the folder it took, and
  `worktree_diff_watch_stop(token)` releases exactly that folder. In `DiffView`, the cleanup
  waits for its start's promise, so the stop can't overtake it. Core's
  `acquire_token`/`release_token` replace `acquire_for`/`release_for`.
- **Fixed (pre-existing, same safety scope):**
  - the Tauri `set_worktree_diff_base` resolves the name through the checked resolver
    before writing, so an unknown name is no longer added to the registry;
  - terminal-link opening uses the same resolver in place of its own copy of the check.
- **Fixed: a doc comment** moved by the insertion is back on `holders`.
