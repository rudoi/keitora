# 0225 — Lift the live Antigravity refusal

#193 folded every live refusal of Antigravity (a switch or transfer to it, and its agent
update) into one function, `refuse_live_antigravity` in `gpui/backend-real/src/flows/guard.rs`
(message `LIVE_ANTIGRAVITY`). #218 already launches agy on live lanes: `RealCliLauncher::exe_for`
vets it, `keitora_core::resume::agent_args` builds its line, `fill_for_launch`/`fill_checked`
write the global agy hook key and the worktree's trust before any pane, `SessionPaths::agy_brain`
feeds resume, and `LivePaths::discover` gives the agy targets. This task lifts the refusal.

## Changes

1. **Guard:** `refuse_live_antigravity` and `LIVE_ANTIGRAVITY` are removed.
2. **Switch** (`RealBackend::transfer`, switch mode): no refusal. The target goes through the
   lane's launcher (`live_env` → `exe_for`), the registry gets `cli = agy` through the narrow
   write, and the relaunch is the ordinary live launch, which fills agy's global hook key and
   trust before any pane and runs agy's `agent_args` line.
3. **Transfer** (`RealBackend::transfer`, transfer mode): no live refusal. A transfer only
   carries a conversation between Claude and Codex (`check_transfer_pair`), on the desktop app
   and the sandbox alike. On a live lane that pair check now runs first in `live_env`, before
   any exe is vetted, so a transfer to or from agy answers the core's own "use Switch" refusal
   (not a missing-Codex one), and nothing is vetted, held or written.
4. **Agent update** (`State::require_update_home`, `State::live_update_exe`): no refusal, and
   `live_update_exe` no longer answers `None` for agy, so the update targets the agy install
   the lanes running it share (the launcher's answer). agy's update is its own updater by path
   (`agy update`, native), so `LIVE_UPDATE_STEMS` gains `agy`. Like `claude update`, it
   replaces its own file, so its hold ends once the line is submitted.
5. **Wording:** the transfer module doc and the update-line comment stop naming the refusal.

## Tests

- `the_live_antigravity_refusal_refuses_only_antigravity` (`flows/tests.rs`) goes. The live
  update guard test in `flows/guard.rs` gains `agy.exe update`: vetted, held, and released
  once submitted; `agy` with another program's update args is refused.
- `antigravity_is_refused_on_a_live_lane` (`sessions/live_flow_tests.rs`) is replaced by tests
  on the live-shaped harness (temp registry, temp user home, temp agy hook and trust files
  under `<tmp>\gemini`, `agy.exe` in `<tmp>\live-bin`):
  - a live switch to agy asks the launcher for agy, writes only the lane's `cli`, and the
    relaunch writes the global hook key and the worktree's trust before the pane, then runs
    agy's `agent_args` line fresh;
  - with a hooks file that isn't JSON, the relaunch after the switch is refused before any
    pane, the file left as it was;
  - a live transfer to agy (and from agy) answers the pair refusal; nothing is vetted or
    written;
  - a live agy update types `"<agy.exe>" update` in the user's home and restarts the lane
    on agy.

## Decisions for the human

- A transfer with agy on either end stays refused, by the core's pair check (as on the
  desktop app). Only switch carries a lane to agy.

## Rebase onto the live drive swap (#226)

#226 landed after this branch's base. It added a shared `live_refusal` in `flows/drive_swap.rs`
that runs a live swap's up-front refusals in order: `refuse_live_antigravity(to)`, then the live
pair text (`live_swap_refusal`), then the transfer's vet (`transfer::live_ready`). It also moved
the live lane's construction into `live_env` and added `live_ready`. The rebase onto `076a1c58`
keeps that design:

- `live_refusal` drops its first step. It is now `live_swap_refusal`, then `live_ready`, in the
  same order.
- `live_swap_refusal` keeps #226's swap-from-Antigravity text. It is there because a live lane
  runs no `reset` (R1's Q5), not because agy was refused. A swap *to* Antigravity used to stop
  at the refusal. It now gets the same kind of live-only text, naming the switch in the app
  (which now runs to agy) and never `reset`: "swap can't carry context to antigravity; switch
  @wt's agent to antigravity in Keitora instead". The sandbox keeps the desktop app's text.
- `transfer.rs`: the pair check stays first in `live_env`, now #226's form that builds the lane
  itself, so `live_ready` checks the pair too.
- `a_live_swap_to_antigravity_is_refused_without_an_ask` now pins the new text: still no ask and
  nothing written.

## Validation (2026-12-02, land prep, before the rebase)

All at `-j 2`, each run gated on a quiet minute: `cargo fmt --check`; workspace clippy
`--all-targets` (pre-commit hook); clippy on `keitora-gpui` with `perf,screenshot` and with
`main-identity`; `cargo test -p keitora-ui-backend-real` (657 lib + 68 others); `cargo test -p
keitora-gpui` (1259, 1 ignored); main-identity filtered backend-real (156) and app (16) tests;
`cargo test -p keitora` (1346, 12 ignored); `cargo test --workspace --exclude keitora` (6301).
No failures, and neither known flake showed up.

## Validation after the rebase (2026-12-02, light)

Each at `-j 2` after a quiet minute: `cargo fmt --check`, workspace clippy `--all-targets`,
clippy on `keitora-gpui` with `perf,screenshot` and with `main-identity`, `cargo test -p
keitora-ui-backend-real`, and the filtered main-identity backend-real tests. No app file
changed, so `keitora-gpui`'s tests weren't re-run.
