# #152: one sandbox fake agent, and the live home kept off the sandbox profile

Small, after #104 (base gpui-poc 57990fa5). Sandbox only: no live herdr, no live smoke.

## What #104 left

1. **Profile block.** #104 put the sandbox profile (`sandbox_profile_env`, the system variables,
   the pane-env carrier, and the cleared inherited env) in `SandboxHome::new`, after `assemble`.
   `SandboxHome::live_shell` calls `assemble` alone, so the live shell's server never gets it.
   That is the design #151 recorded. A test pins the carrier half
   (`the_pane_env_carrier_reaches_a_sandbox_server_only`). Nothing pins the profile half.
2. **Two fakes.** A sandbox session runs the CLI's per-CLI fake (`bin\claude.exe` or
   `bin\codex.exe`, the compiled `keitora-sandbox-fake`, vetted by the flow guard) when it is
   installed. Otherwise it falls back to #103's generic `bin\keitora-fake-agent.cmd`, which
   `Sandbox::create` writes. The orchestrator asked for one fake everywhere.

## Change

**A. Pin the live home off the profile block** (`gpui/terminal/src/sandbox_server/tests.rs`).
A characterization test: the live shell's server env sets none of the values
`sandbox_profile_env` gives its root, and its `remove` list is not the whole inherited env.
Mutation proof: run the block in `live_shell`, and the test fails.

**B. The compiled fake is the only fake** (`gpui/backend-real`).
- `sandbox.rs`:
  - drop `FAKE_AGENT`, `fake_agent_script` and `Sandbox::fake_agent`;
  - `create` writes no `.cmd`;
  - `FAKE_AGENT_BANNER` stays: it is the first words of the per-CLI fake's banner, and the session
    smoke and a test use it.
- `sessions/mod.rs`:
  - `SessionMode::Sandbox { root }` has no `agent`;
  - `Agent::Generic` is gone;
  - `agent_for` refuses with `Unavailable` when the CLI's fake is missing. The message names the
    exe and says how to get it: build `keitora-sandbox-fake`, then rebuild the sandbox
    (`scripts/gpui-sandbox.ps1 -Reset`).
- `real.rs`: `Home::sandbox` drops `agent`.
- `bin/gpui-sandbox.rs`:
  - a new sandbox without the built fake is now an error, not a skipped note, since its sessions
    couldn't launch;
  - `scripts/gpui-sandbox.ps1` builds `keitora-sandbox-fake` (`-j 4`) before running it.
- Tests:
  - the sessions tests' sandbox installs a stand-in fake and vets against it
    (`Home::with_fake_source`), so their launches run `bin\claude.exe`;
  - the flows test `generic_fake_binding_is_never_sendable` goes, since there is no generic agent;
  - the "names both missing files" test now names the one missing fake;
  - the sandbox tests drop the script's checks.
- Untouched:
  - the terminal crate's `run_agent` path tests, which use a path string through fake ops and run
    nothing;
  - `LaunchSeen` and the unsendable bookkeeping. `Launched.cli` stays an `Option` (the live
    shell's `None`).

## Red first
1. B's red: a sessions test, "a launch in a sandbox without its CLI's fake is refused before any
   pane, naming the fake and how to build it". It fails today because the generic agent runs.
2. A: characterization, proven by mutation.

## Commits (as first planned; see the revision below)
1. `test(gpui-terminal)`: pin that the live shell's server never gets the sandbox profile.
2. `refactor(gpui-backend-real)`: run the compiled sandbox fake only, and drop the generic agent script.
   This covers the script and the binary too.

## Out of scope (backlog if wanted)
- Renaming the terminal tests' `keitora-fake-agent.cmd` path strings.
- Any live-home behavior change.

## Refine (one adversarial pass) and revision

The review found three things that changed the plan:

1. **The live shell's server was spawned from a cleared env (a #104 regression).**
   - 079b6d93 made `SandboxHome::server_command` call `env_clear` for every home, including the
     live shell. That commit's message says "other homes keep HerdrEnv's usual env", but the code
     didn't. So the live shell's server, and every pane it opens, got only the herdr, XDG and
     Keitora paths, with no `PATH`, `SystemRoot` or profile.
   - The characterization test planned for A would have pinned that broken state, so A is now a
     fix with a red test:
     - only a sandbox scope clears the env and sets the allowlist;
     - the live shell inherits the app's env, minus its removals;
     - the test checks that the live shell's spawn removes its scrubbed variables and sets no
       sandbox-profile value.
   - #132's live smoke ran before #104 landed, so it never saw this.
2. **The contract fixture `real()` in `real_tests.rs` launches sessions on a bare sandbox.**
   - A shared `#[cfg(test)] sandbox::install_stand_in_fake` installs a stand-in fake for vetting.
   - The sessions tests and `real()` use it.
3. **`gpui-sandbox` must not leave a sandbox without its fakes.**
   - It resolves the fake before any reset or build.
   - A missing fake refuses, and nothing is touched.

Wording: an Antigravity worktree has no fake, so its refusal says so instead of pointing at a
build. I also fixed the comments the review listed.

Commits as landed: B (`refactor(gpui-backend-real)`), then A (`fix(gpui-terminal)`).

## Quality pass (`/code-review high` and `/simplify`)

**Fixed**

The first two items came from the code review and are listed as important:

- **`gpui-sandbox` and an existing sandbox.** On a sandbox that already existed, it reported success
  without the fakes. It now resolves the fake first and refreshes an existing sandbox's fakes. It
  also refuses a `--fake` that isn't a file (instead of asking for a build) and a `--fake` inside
  the sandbox being reset. All four cases were checked by hand in a scratch folder.
- **How the server's env is chosen.**
  - The cleared env was chosen by matching on `HomeScope`. It is now a `cleared` flag that only
    `SandboxHome::new` sets.
  - The `server_env` doc now says the from-scratch guarantee holds for a sandbox only.
- **Antigravity worktrees.**
  - The refusal tells the user to switch back to Claude or Codex, and it has a test.
  - The Antigravity resume arm, which could no longer run, is gone.
- **`Launched.cli`** is no longer an `Option`.
- **Shared code.**
  - There is one `fake_not_built` message.
  - There is one stand-in fake path and helper, which `real_tests::fixture` uses too.
  - The tests use `cli_exe` and `LIVE_ENV`.
  - Two test names no longer say "generic".

**Skipped**

- **Launch tests fail off Windows** (code review, important). On any OS but Windows, `vet_exe`
  always refuses, so sessions and contract launches with the compiled fake fail there.
  - #104's flows launch tests already fail off Windows for the same reason.
  - The cross-OS check only builds; it never runs tests.
  - Gating every launching test behind `cfg(windows)` is scope growth, so this goes to backlog.
- **Every sessions test installs four fake copies** (efficiency). This costs a few milliseconds
  per test, and most of those tests launch.
- **The script makes two cargo calls** (efficiency). Minor.
- **Antigravity checked against `FAKE_NAMES`** (altitude). Optional; the check by name is correct
  today.
