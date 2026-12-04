# 0218 — Antigravity on live lanes

The desktop app launches Antigravity (`agy`) on live lanes. The GPUI live launcher (#184) refused
it, and so did the sandbox, the terminal server's live grammar and the real-projects drive. This
task ports agy's launch onto #184's launcher and lifts those refusals.

## What the desktop app does (the reference)

- **Args:** `keitora_core::resume::agent_args`. agy gets `--dangerously-skip-permissions` when
  autonomy is on, then its resume words: `--conversation <id>`, `-c`, or nothing. It takes no
  hook-trust flag. The desktop app's tests pin `--conversation <id>` when `brain/<id>/` exists,
  and a fresh start otherwise.
- **Resume:** `resolve` takes an id only when the agy state dir has `brain/<id>/`. With no id it
  starts fresh, never `-c`. A failed or untypeable agy resume falls back to fresh, not continue
  (`next_fallback`).
- **Hooks and trust at launch** (`prepare_worktree` → `antigravity_hooks::sync_worktree`): the
  global `~/.gemini/config/hooks.json` Keitora key (or the one under `ANTIGRAVITY_CLI_CONFIG_DIR`),
  plus the worktree in `trustedWorkspaces` of `~/.gemini/antigravity-cli/settings.json`. Nothing
  is written when `KEITORA_HERDR_NO_INTEGRATION` is set.

## Changes

1. **Terminal server:** `LIVE_AGENT_STEMS` gains `agy`, so `vet_live_agent` and `live_tail_ok` take
   agy's exact `agent_args` lines. The sandbox grammar `tail_ok` gains `-c` and
   `--conversation <id>`.
2. **Fake:** `keitora-sandbox-fake` started as `agy` runs a pane launch like the codex shape, and
   answers `--version`. The sandbox installs it as `bin\agy.exe` (`FAKE_NAMES`).
3. **Launcher:** `LIVE_ANTIGRAVITY_REFUSAL` is gone. agy goes through the same saved-path,
   discovery and `vet_live_agent` checks as claude and codex.
4. **Launch fill:** a live launch's hook lookup (`SessionTuning::hook_live`) is now
   `LivePaths::discover`, which adds the agy targets. `fill_for_launch` passes them for an agy
   launch, so `fill_checked` writes and checks the global hook key and the worktree's trust.
   With the opt-out set there are no targets and nothing global is written, as in the desktop
   app; the launch goes ahead.
5. **Resume:** `SessionPaths::agy_brain` (the sandbox's own `<user>\.gemini\antigravity-cli\brain`;
   on real projects with agents, the user's) feeds `resolve`. `degrade` now follows
   `next_fallback`, so an untypeable agy id starts fresh.
6. **Sandbox:** the session launch's "no fake Antigravity agent" refusal is gone, and so is
   drive's `--to agy` refusal.
7. **Real-projects drive:** `NO_ANTIGRAVITY` is gone. An agy worktree's hooks count as installed
   when the global hooks file holds Keitora's `Stop` handler.

## Left for #193 (not on trunk yet)

#193 is in flight on its own branch. It folds the live switch, transfer and agent-update agy
refusals into one function in `flows/guard.rs`. These files are left untouched here:
`flows/{guard,transfer,agent_update}.rs` and `real.rs`'s transfer and update paths. Lifting that
refusal is a follow-up once #193 lands.

## Tests

- **Args:** agy's live line, every decision × autonomy, is pinned against `agent_args`. The
  terminal accepts each line and refuses reordered or extra words.
- **Exe vetting:** a saved or found `agy.exe`/`agy.cmd` passes. A bad agy exe is refused with
  the vet's reason.
- **Fill:** an agy live launch writes the temp global hook key and trust before any pane is
  made. A fill failure refuses the launch.
- **Sandbox, end to end:** a sandbox agy launch runs `bin\agy.exe` with `--conversation <id>` when
  the brain dir holds the id, and fresh otherwise.
- **Refusals:** the old refusal tests now pin acceptance. Drive and launch behave the same under
  both identities (no identity-picked agy text remains).
