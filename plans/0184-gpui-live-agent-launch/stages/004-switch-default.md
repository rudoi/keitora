# 004: the live-agents default follows the main identity

## Implementation
- `default_live_agents() -> bool { cfg!(feature = "main-identity") }` in `app/state_file.rs`, used by `load_live_agents`
  (~:212) when nothing is stored. A stored value always wins. Real projects must still be on (`real_projects::applies`).
- Comment it as the one place the default is chosen.

## Validation
- An app test: nothing stored → `default_live_agents()`; stored false/true → that value.
- Build the app with `--features main-identity` (check only) to prove it compiles.

## Commit
`feat(gpui): default live agent launches on under the main identity`
