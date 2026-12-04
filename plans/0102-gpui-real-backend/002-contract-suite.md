# 002 — Backend contract suite

**Goal.** One suite, two backends (P5).

**Implementation.** `keitora-ui-backend` feature `contract` (on under `cfg(test)`): `contract::World` (projects with key, resolved name, worktrees with status; order; active), `World::scenario()` (cold ticks 0, no knobs), `World::standard()`, and `backend_contract!(make)` expanding the contracts listed in the proposal (with R13 corrections and decided Q2/Q3). Align the mock: removing the active project clears it (`ProjectChanged(None)`, `WorktreesChanged`, `SessionsChanged`, then `ProjectsReordered`). The mock's own tests invoke the macro.

**Commit.** `feat(gpui): add the backend contract suite and run it on the mock`
