# 0122 — implementation entry point

Read `proposal.md` (its "Refine cycle 1 — binding revisions" section supersedes the earlier sections).
Four stages, each one commit (or a few), each building and testing green on its own.

1. `010-explicit-persistence.md`: no hidden saves.
2. `020-test-build-guard.md`: the abort guard, `EnvOverride`, the dev-dep feature, the binary
   disarms, `~/.keitora` through `keitora_home()`, and the test fix-ups.
3. `030-lints.md`: the backend-real clippy bans and `LiveHomes` `APP_ID`.
4. `040-canary.md`: the backend-real live canary.

Test-run safety until stage 2 lands: `KEITORA_CONFIG_HOME` and `KEITORA_HOME` are set to a fresh
temp dir, and keitora-tasks runs with `--test-threads=1`. From stage 2 on, runs use unset vars.
