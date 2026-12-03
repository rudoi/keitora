# 0119 — core registry bugfixes (#119, #120, #121)

Three pre-existing bugs the #101 review found in `keitora-core::projects`, fixed together. They change
shared-core behaviour, so the Tauri app gets the fixes too; `src-tauri` stays green. Each fix is
regression-test-first (`/diagnosing-bugs` style): a test that reproduces the bug goes red, then the fix.

## #119 — onboarding a second clone with the same project name replaces the registered one

**Bug.** `registry::onboard_at` derives the project name (committed `[project].name`, or the folder
basename) and calls `UserConfig::register(name, root)`. When `name` is already registered for a
*different* folder, `register` re-points that entry at the new folder and resets its per-machine
overrides (worktrees, db path, …): the first project silently disappears from the rail.

**Why it matters beyond the rail.** Sessions, activity and the herdr namespace key on the **resolved
name**, not the registry key. Two registered projects with the same resolved name share session keys,
so even registering the clone under a different key (`proj-2`) would mix their sessions.

**Decision (proposed): refuse, with one exception.**
- Refuse when another registered project, at a folder that **still exists** and is not this folder
  (canonical compare), has the same registry key **or** the same resolved name. The error names the
  other project and says how to resolve it: *"A different project named 'proj' is already registered
  at D:/repos/proj. Rename one in its keitora.toml ([project] name) or remove the other first."*
- **Exception — a moved repo:** when the registered folder no longer exists, onboarding the new
  folder under that name re-points the entry, as today (the user moved or re-cloned the repo).
- Re-onboarding the same folder stays idempotent.
- Disambiguating (`proj-2`) is rejected: the resolved name would still collide (above).

Parity: the React flow shows onboarding errors inline (`AddProjectFlow.tsx` `setErrorMsg`), so the
refusal reaches the user with no frontend change.

**Out of scope:** the legacy-migration branch (`keitora_tasks::migrate_legacy`) registers inside
`keitora-tasks` before the core sees the name; it is noted, not changed.

## #120 — a failed onboarding summary leaves the project active, watchers not moved

**Bug.** `onboard_at` saves the registry (registered **and active**) and returns; the Tauri glue then
runs `on_project_activated`, and only then builds the summary (`registered_summary`), which can fail
(`effective_config` error). On failure the command returns `Err` with the project already active, hooks
and repair already kicked off, but `restart_project_watchers` / `start_bg_notifier` skipped.

**Decision (proposed): make it atomic in the core.** `onboard_at` builds the summary from the
to-be-saved registry *inside* the `update_at` closure; if it fails, the closure refuses and nothing is
saved. `onboard_at` returns the summary with the name, root and registry, so the glue has no fallible
step after activation. The Tauri command keeps its side-effect order.

## #121 — `set_worktrees` reads its "before" list outside the registry lock

**Bug.** `worktrees::set_worktrees` resolves the active project and reads its worktree list, then calls
`keitora_tasks::set_project_worktrees`, which takes the lock. A write between the two (another app
thread, the CLI) makes `before` stale, so `removed_worktrees` misses a worktree and recovery keeps
resuming it.

**Decision (proposed): snapshot under the lock in `keitora-tasks`.** `set_project_worktrees_at(registry,
root, entries) -> Vec<WorktreeEntry>` loads, reads the effective list (registry entry's
`effective_config`, or the committed file for an unregistered project), writes, and returns the
before-list, all under one `write_lock`. `set_project_worktrees` delegates (unchanged signature). The
core's `set_worktrees` uses it; the active project is still resolved first (its root and name only).
A concurrency test runs two writers in parallel threads many times and asserts each saw the other's
write or the original — never a lost update.

## Tests (red first)
- #119: same key at another existing folder → refused, registry byte-identical; same resolved name
  under another key → refused; registered folder gone → re-pointed; same folder → idempotent.
- #120: a registry whose new entry can't resolve (an override that breaks `effective_config`) →
  `onboard_at` errs and the registry is unchanged (not active, not registered).
- #121: concurrent `set_project_worktrees_at` → no stale before-list; unregistered project → committed
  file written and its old list returned.

## Risks
- #119 refuses a case that used to "work" (by replacing). Mitigated by the moved-repo exception and an
  actionable message.

## Open questions (Refine)
1. Refuse vs disambiguate (#119) — proposed refuse.
2. Should the resolved-name check include projects whose config fails to resolve? (Proposed: no — they
   can't be compared; the key check still applies.)
3. Where the #121 snapshot lives: `keitora-tasks` (owns the lock) vs. `keitora-core`.

## Refine cycle 1 — binding revisions (supersede the text above where they differ)

A read-only fact-check + adversarial review agent checked the proposal against the code: 3 facts wrong,
4 risks, 5 gaps. All folded in; the design changed (a shared check, the CLI, worktree folders), so a
second cycle ran.

- **R1. Stronger case for refusing (#119).** Same-named file-less projects also share
  `~/.keitora/<name>` (worktrees) and `~/.keitora/<name>/shared/tasks.db`, not only session keys.
- **R2. One shared check in `keitora-tasks`** — `registration_conflict(&UserConfig, name, root)` —
  used by the core's onboarding **and** the CLI's `config init` (which calls `register` directly).
- **R3. Names compare case-insensitively** (`Proj` and `proj` share `~/.keitora/proj` on Windows and
  macOS); a registered entry whose config fails to resolve is compared by its registry key (the
  existing `resolved_project_name` fallback).
- **R4. Messages fit the case:** a file-less folder → "rename the folder, or add a keitora.toml with
  `[project] name`"; a committed name → "change `[project] name` in its keitora.toml"; both end
  "or remove the other project first".
- **R5. Moved repo only when its parent exists.** A registered folder that is missing *and* whose
  parent is missing (unplugged drive, offline share) is "unavailable": refused, not re-pointed.
  Re-pointing also needs the same registry key.
- **R6. A linked worktree folder opens its project.** Picking a linked worktree of a registered
  project (its `.git` is a file; `git rev-parse --git-common-dir` names the main checkout) activates
  that project instead of registering a new one (least surprise; today it hijacked the entry).
- **R7. Errors out of the registry closure.** `UserConfig::try_update_at(path, f)` saves only when `f`
  returns `Ok`, and hands back its error; `update_at` is built on it.
- **R8. #120 is a race** (`effective_config` only fails if `keitora.toml` changes between naming and
  registering), so the red test injects a failing summary step through `onboard_with` (the seam
  `onboard_at` passes `registered_summary` to). Building the summary inside the closure takes no lock.
- **R9. #121 closes in-process races only** (`write_lock` is a process-local mutex; the CLI is a
  separate process). Stated as such.
- **R10. `set_project_worktrees_at` saves to the given path** (a non-saving
  `set_project_worktrees_by_root_in` underneath), and reads "before" without failing the write: the
  registry entry's list if set, else the committed list best-effort (empty if unreadable) — so a broken
  `keitora.toml` never blocks a write that succeeds today. `create_worktree` and the repair pass read
  outside the lock too: noted as follow-ups, not changed.
- **R11. Deterministic concurrency test:** the test holds `write_lock`, starts the writer, rewrites the
  registry, releases; the writer's before-list must be the test's write. Plus a two-writer `Barrier`
  run asserting the writes chain.
- **R12. Legacy migration stays out of scope** (follow-up): `keitora_tasks::migrate_legacy` registers
  through the process registry before the core sees the name, so the check can't run first without an
  `_at` migration; it needs its own task.

### Open questions — decided
1. **Refuse, don't disambiguate** — a second key would still share the resolved name, DB and worktrees
   folder (R1); the React flow already shows the error (P1, no frontend change); linked worktrees open
   their project (R6).
2. **Unresolvable entries are compared by key** (R3) — least surprise: fixing the broken file later
   mustn't reveal a collision; reuses `resolved_project_name` (P5).
3. **The snapshot lives in `keitora-tasks`** (owns the lock and save path; other callers can adopt it).

## Refine cycle 2 — binding (supersedes R5, R6, R8, R10 wording where they differ)

A second read-only review checked R1–R12 against the code (and the #121 code already written). It found
R6's git-based detection unreliable (submodules, `--separate-git-dir`, bare repos, git < 2.31
`--path-format`, a moved main checkout) and three smaller gaps. Decisions:

- **C1 (replaces R6). No git detection.** A picked folder that is the root **or a configured worktree**
  (resolved worktree path) of a registered project activates that project — a registry lookup, no git
  call. Anything else goes through naming and the collision check; its refusal says "if this folder is
  a worktree of that project, open the project instead". Linked-worktree discovery through git is a
  follow-up, not this fix.
- **C2. Same folder → its existing key.** Re-onboarding a registered folder (canonical compare, any
  typed case) re-activates its key instead of adding a second key: truly idempotent.
- **C3 (tightens R5).** Presence uses `try_exists`: an error, or a missing folder whose parent is also
  missing (or that has no parent, a drive root), is *unavailable* → refused. *Gone* (missing, parent
  present) re-points the **same key** only. Missing folders are compared by key only (their scaffold
  name says nothing). Re-pointing goes through `register`, which resets that entry's overrides
  (worktrees, db path, …): stated in the plan, as before.
- **C4 (R2 for the CLI).** `config init` runs the shared check **before** writing `keitora.toml`, then
  registers under `try_update_at`; a refusal is an error (exit 1, `{ok:false,error}` in `--json`).
- **C5.** The resolved-name fallback (`resolved_project_name`) moves to `keitora-tasks` so the shared
  check uses it; the core's version delegates.
- **C6 (R8 wording).** `onboard_with` is a new private helper taking the summary function;
  `onboard_at` passes `registered_summary`.
- **C7 (R10 wording).** "Before" is the registry entry's own list when set, else its effective list
  (the scaffold `[name]` for a file-less project), empty only when unreadable.
- **C8.** Case-insensitive name comparison also refuses `Proj` vs `proj` on Linux; accepted (they'd
  share `~/.keitora/proj` on Windows and macOS, the shipping targets).
- **C9.** The lock-held race test relies on a short sleep before the registry change: it can pass by
  accident but never fails falsely; accepted, with the two-writer chain test alongside.

The remaining changes narrow scope rather than add design, so no third cycle.

## Quality pass (code review high + simplify) — outcome

**Code review — fixed (with tests where it is logic):**
- The collision check did per-project disk I/O under the process-wide registry lock (an offline share
  could freeze every registry writer). `keitora_tasks::register_checked` now runs the check on a
  snapshot before the lock and repeats it under the lock only if the registered projects changed.
- `config init` in a configured worktree registered the owning project and scaffolded a stray file:
  now refused with "run it in the project".
- `config init` wrote `keitora.toml` before the locked registration, so a refusal left it behind and
  blocked a retry: it now registers first and writes after.
- Picking a worktree of a project whose folder is missing activated that broken project: now refused.
- A moved repo whose key differs only in case wasn't re-pointed: `Moved` now carries the existing key
  and names compare with Unicode-aware lowercasing.
- The refusal named the other project's resolved name even when only the key collided: it now names
  what collided.
- **Pre-existing, documented:** legacy migration still registers before the check (the `onboard_at`
  doc says so); follow-up.

**Simplify:** applied — one shared `register_checked` for the core and the CLI (the check and the
registration can't be separated); `Onboarded.registry` dropped (unused). Skipped — memoizing/narrowing
the registry scan (now outside the lock; onboarding is rare), a key-returning `project_ref_by_root`
(5 lines), removing the `resolved_project_name` wrapper (core API used by `src-tauri`).
