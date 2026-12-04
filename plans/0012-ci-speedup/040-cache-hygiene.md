# Stage 040 — cache hygiene (lever F)

## Goal
Stop the repo's Actions cache exceeding its ~10 GB quota and evicting the Windows cargo entry. Make the
yarn cache stop growing; drop superseded entries on main.

## Implementation
1. **IN PR 1 — `.github/actions/setup-node-yarn/action.yml`**: remove the `restore-keys` fallback, so a
   `yarn.lock` change starts from an empty cache and saves a small entry (current deps only) instead of
   restoring the old whole cache and re-saving it bigger. The exact key still hits on an unchanged
   lockfile (no re-download). Keep main-only save. This bounds the worst offender's growth.
2. **DEFERRED — automated prune.** A `main`-only step that deletes superseded same-prefix entries via
   `gh cache delete` (scoped `actions: write`) can't be validated here without risking live caches.
   Hold it; for now the PR body documents the one-off manual reclaim (below).
3. **Manual reclaim (document in PR, user runs once):** `gh cache list -R rudoi/keitora` then
   `gh cache delete <id>` for stale `yarn-*` entries that aren't the current lockfile's. That frees the
   ~1.3 GB duplicates immediately; bounded growth keeps it down after.
4. Keep "PRs only restore, main saves" everywhere.

## Validation
- `actionlint` clean.
- After merge, watch `gh cache list -R rudoi/keitora`: total under ~8 GB, one entry per family, Windows
  cargo entry present and restored on the next PR (check a PR run's `setup-rust` log for a cache hit).

## Commit
`ci(cache): stop the yarn cache growing and prune superseded entries on main`
