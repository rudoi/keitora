# Build order

Start here. Branch: `llm/andrew/keitora/0011-macos-support`. Read `proposal.md` first, then the
document for the phase you are building.

| Order | Document | Needs |
|---|---|---|
| A | `a-safe-base.md` | Nothing |
| B | `b-terminals.md` | A |
| C | `c-agents.md` | A, B |
| D | `d-upgrade-and-app.md` | A, B, C |
| E | `e-releases.md` | A |

Build one phase at a time, in this order. When two documents differ, the document of the phase
that owns the code wins: B owns the terminal server, C owns agents.

## Tests

- New logic comes with tests in the same commit.
- After a step, check and test only the crates it changed.
- At the end of a phase, run the full workspace tests and clippy once.
- Windows behavior must not change. Mac-only tests use temporary folders.

## Safety

- Never contact, stop or start a server in the user's real homes.
- Never run `create-dmg`: it can eject the wrong disk.
- Never publish, tag, merge, or start a release.
- If it isn't certain that a process is ours, refuse.

## Decisions

- Installer: no custom window layout; the helper is always required on Mac.
- The Mac app is also built for pull requests that change release files (phase E).
- A server whose program was deleted is left alone, and its process ID is shown.
- The account's shell comes before `SHELL`.
- Agents stay refused on Mac until phase C.
- Agent updates don't ask first on Mac. Windows asks only because it can't replace a running
  program. The proposal listed this as a gap; it is not one.
- A login shell we don't support: the worktree opens a plain shell, with a message.
- Codex flows get `HOME` and the standard proxy and certificate variables.
- "Open shell" uses Terminal. Agent files must be executable.
- Moving old sessions asks first only in the cases listed in `d-upgrade-and-app.md`.

## Corrections (these win over the phase documents)

**Phase A**
- The test home's agent files and CLI are executable on Unix (0755).
- The pull request build question is closed: E adds it, reusing A's CI steps.

**Phase B**
- B step 11 enables only the session tests it names. C owns the rest.
- B also provides a Mac `common::start` (real helper, kill-on-close, temporary folders) in
  `keitora-live/tests/common`.

**Phase C**
- Use B's names: `ServerHome::shell()`, `ServerOps::process`, `rules().same_path`. Do not change
  `normalize_path` or `is_under`.
- Use B's `is_lane`; drop C's own `is_plain_dir` step.
- The launch line rule lives in B's `PlatformRules`; derive `Flavor` from it.
- C3 removes B's refusal of agents in `create` and `run_agent`, and tests that.
- An unsupported login shell opens a plain shell with a message; it is not a refusal.
- C5 sets `update_home` as well as `cli_dir` in `host.rs`.
- Open decisions in C are closed by the list above.

**Phase D**
- First: agent updates, switches and transfers must find `node` and `npm` when the app is opened
  from the Dock. Use the terminal server's login `PATH`, asked once; a Test home never reads the
  real login shell.
- Check that a hook runs our `keitora` even when a login shell puts another one first in `PATH`.
- Add `libc` to `keitora-app` for Mac.
- Step 13 tests image paste with Cmd+V.
- The change to path case must ship in the first Mac release.

**Phase E**
- No skip when the helper is missing on Mac.
- Use `mac::missing_or_unrunnable` for the permission check; don't repeat the updater's.
- Write release notes: what the upgrade ends, and the risk of going back to the old app.
- Add a signed trial, started by hand, that never publishes. The person runs it before the first
  tag.
- Add to the checklist: image paste, and "do not tag until this is merged".

**Accepted gaps**
- `session-smoke` and the private-server harness stay Windows-only: they read the Windows server.
- `bundle.ps1` stays; the documented cargo command is the Mac way.
