# 0013 — implementation entry point

Proposal: `plans/0013-rail-header-fixes.md`. Branch: `llm/<user>/keitora/0013-rail-header-fixes`.

Stages run in order, each tested before the next:

1. `001-header-fade.md`: fade from a transparent `head_bg`.
2. `002-overscroll-clamp.md`: clamp the rail's scroll offset before pinning.

Test rigor: new logic ships with `#[cfg(test)]` coverage in the same commit. Each stage
runs `cargo test -p keitora-app`. The full workspace and `yarn test` run once in Testing.
