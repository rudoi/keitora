# 0133 — implementation entry point

Proposal: `proposal.md` (decisions final under "Refine cycle 1"). Branch
`llm/andrew/keitora/0133-empty-home-override`. Sequential: test each stage before the next, red-green
with `/tdd`. Every test runs with `KEITORA_HOME` and `KEITORA_CONFIG_HOME` on fresh temp dirs.

1. `010-tasks-resolvers.md` — keitora-tasks: `non_blank`, both resolvers, the guard, warn-once.
2. `020-herdr-home.md` — keitora-terminal: blank `KEITORA_HOME` in the herdr resolver and deny-list.
