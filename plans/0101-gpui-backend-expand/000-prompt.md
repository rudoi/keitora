# 0101 — implementation entry point

Proposal: `proposal.md` (binding refine revisions inside). Branch:
`llm/andrew/keitora/0101-gpui-backend-expand`, from `gpui-poc`.

Sequential stages; each one builds, passes its tests, and is committed before the next. New logic is
built red → green (`/tdd`); moved logic carries its existing tests with it. Every stage leaves
`cargo check -p keitora` and `cargo test -p keitora-core` green; the full validation runs at testing.

1. `001-core-crate.md` — crate skeleton; `EmitSink`, `locks`, `project_stores` move; `AppSink`.
2. `002-project-views.md` — summaries, worktree views, overview, `SessionSource`/`HostSessions`, open.
3. `003-registry-writes.md` — reorder / set active / onboard / legacy / worktree writes + event helpers.
