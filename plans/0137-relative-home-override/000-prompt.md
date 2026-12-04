# 0137 — implementation entry point

Proposal: `proposal.md` (decisions final under "Refine cycle 1"). Branch
`llm/andrew/keitora/0137-relative-home-override`. Sequential, red-green with `/tdd`. Every test runs
with `KEITORA_HOME` and `KEITORA_CONFIG_HOME` on fresh temp dirs.

1. `010-tasks-usable-override.md` — keitora-tasks: `usable_override`, public `is_blank`, warnings, guard.
2. `020-herdr-absolute.md` — keitora-terminal and the snapshot script: the absolute rule.
3. `030-deps-env-set.md` — keitora-core deps: blank rule, Windows-insensitive names, usable home rule.

## 010 — keitora-tasks usable override
`usable_override` (blank or not absolute → `None`) replaces `non_blank`; `is_blank` and
`usable_override` are exported; `env_override` warns with the reason; the guard says "unset, blank or
not absolute". Tests: pure cases plus child-process probes with relative values.
Commit: `fix(tasks): ignore a relative home or config-home override`.

## 020 — herdr resolver and snapshot script
`is_absolute_windows` moves to `herdr.rs`; `keitora_home_var` requires
`Path::is_absolute || is_absolute_windows`; `Get-KeitoraHome` mirrors it.
Tests: `rel\home`, `~/x`, `\foo`, `C:foo` ignored; `D:\kh`, `\\srv\share` kept.
Commit: `fix(terminal): ignore a relative KEITORA_HOME`.

## 030 — deps env_set
`env_set` uses `keitora_tasks::is_blank` and Windows-insensitive names; `keitora_home_set` uses
`keitora_tasks::usable_override`. Tests: unit tests on `DepsContext`.
Commit: `fix(core): judge deps env overrides by the shared rules`.
