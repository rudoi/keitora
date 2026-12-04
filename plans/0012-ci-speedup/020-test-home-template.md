# Stage 020 — cheaper Test homes via a copied template (lever C)

> **IMPLEMENTED.** The PR's green run confirmed the gate: Windows test execution is the wall
> (~86 test-CPU-minutes), `keitora-live` is 49 of them (902 tests, avg 3.29 s), and that time is
> Test-home git seeding — process spawns, which are the slowest thing on a Windows runner. Sharding
> (lever E) was tried first but hit an archive-portability wall (`keitora-app` reads its Lucide icons
> from the cargo registry at runtime, which archive-run shard runners lack), so C — cutting the work
> itself rather than throwing more runners at it — is the fix. The design below shipped, with one
> change: git links are repaired with `git worktree repair` (robust, cross-platform) rather than
> hand-rewriting the pointer files.
>
> **Local note:** on macOS the win is invisible (process spawns are cheap there); the payoff is on
> Windows, where each avoided `git init/add/commit/worktree-add` spawn saves ~50–200 ms under Defender.
> Per home, git spawns drop from ~6–10 (full seed) to ~1 (one `worktree repair` per project that has
> linked worktrees) plus a cheap directory copy, with the seed itself paid once per distinct `World`.

## Goal
Stop every `TestHome::create` re-running `git init/add/commit/worktree add`. Seed the git repos once per
`World` into a cross-process template dir, then copy + repair per test. Signatures unchanged.

## Prerequisites
Stage 010 landed (nextest gives per-test processes, so the template must be cross-process, not a
`OnceLock`). Read `tools/keitora-test-home/src/{home.rs,seed.rs}`.

## Implementation (as shipped)
1. New module `tools/keitora-test-home/src/template.rs`:
   - `template_dir(world)`: `temp_dir()/keitora-th-template/<key>`, `<key>` = 16-hex `DefaultHasher`
     (deterministic across processes) over (`format!("{world:?}")` — `World` is `Debug`, not
     `Serialize`), `include_str!("seed.rs")`, `include_str!("template.rs")`, and `git --version`.
   - `ensure_template(world)`: return the dir if it holds a `.ready` marker; else seed the git **repos
     only** into a unique `.staging-<pid>-<nanos>` sibling, write `.ready`, and atomically `rename` it
     into place; if the rename loses the race, discard the staging copy and use the ready template.
   - `clone_repos_into(th, template, world)`: recursively copy `template/repos` → `th.root/repos`, then
     `git worktree repair <abs worktree paths>` once per project with linked worktrees. (Git's own
     repair is used instead of rewriting pointer files — it is correct across slash conventions and
     layouts; validated that it fixes links even when the template's internal paths point at the
     already-renamed-away staging dir.)
2. Refactored `seed.rs` `build`: the path-independent repo creation (`create_project` + `write_workflows`,
   now `pub(crate)`) is seeded into the template; `build` copies it in, then runs the cheap,
   path-dependent part against the real root (home dirs, `registry.register`, task/session writes,
   marker) exactly as before. A world with no projects skips the template (nothing to copy).
3. No `from_template` flag: the bin (`keitora-test-home`, `scripts/test-home.ps1`) goes through the same
   `build`. Using the shared template for a one-off real home is harmless (it is copied from, never run
   in place), so the test/bin split the design anticipated proved unnecessary.

## Validation (unit tests in `tools/keitora-test-home`, `#[cfg(test)]`)
- a template-built home is equivalent to a scratch-seeded one: per worktree `git status --porcelain`
  and `git log --oneline` match; `git worktree list` resolves; registry paths are all inside the new root.
- changing the `World` changes the key (two different worlds → two template dirs).
- two threads calling `ensure_template` on the same world converge on one dir (no error, both usable).
- `cargo nextest run -p keitora-test-home` green; then `cargo nextest run --workspace` green.

## Commit
`perf(test-home): seed a git template once and copy it per test`
