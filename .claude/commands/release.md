---
disable-model-invocation: true
---
Cut a release with `yarn release` (`scripts/release.ts`). It bumps the version, commits, tags
`v{version}` and pushes; the tag runs `.github/workflows/release.yml`, which builds, signs and
publishes the Windows installer and the Mac DMG and update file, and only publishes when both
platforms build. The script itself never builds or uploads anything.

## Steps

1. **Preflight** — verify the environment:
   - `gh auth status` — must be authenticated (repo is `rudoi/keitora`, ambient via `origin`).
   - `git status --porcelain` — the release commit touches `crates/keitora-app/Cargo.toml` and
     `Cargo.lock`; the tree must be clean, on `main`, and not behind `origin/main`.

2. **Decide the flags with the user:** exactly one of `--major` / `--minor` / `--patch` /
   `--set X.Y.Z`, plus `--skip-ci-check` only if the user wants to release without a passing
   `ci.yml` run for `HEAD` (for example while Actions is down).

3. **Always dry-run first:** run `yarn release {flags} --dry-run` and show the user the planned
   actions (version writes, the commit, the tag, the push, and anything it would refuse).
   **Wait for confirmation.**

4. **Execute:** run `yarn release {flags}` for real.

5. **Report** the tag and the Actions run (`gh run list --workflow release.yml --limit 1`). The
   release appears on the Releases page when the run's `publish` job finishes.

## Notes
- `--set` to a version not greater than the current one is refused.
- The run takes about two hours, because the Mac job notarizes twice (the app, then the DMG).
- A tag whose Mac or Windows job fails publishes nothing. Fix the cause, then re-run the failed
  jobs on that same tag.
- Before the first Mac tag, run the signed trial (Actions, Release, "Run workflow" with
  `signed-trial` ticked). It signs and notarizes the Mac app without publishing.
