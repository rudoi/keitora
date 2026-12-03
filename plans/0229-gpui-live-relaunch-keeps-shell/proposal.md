# 0229 — GPUI live lanes: a refused relaunch keeps the lane's shell

## Problem

`Sessions::launch_steps` closes a lane's old pane first, then creates the new one. On a live lane
the create is where the terminal server's live gate vets the pane and the agent it is made for.
The gate refuses, for example, a lane the user's own Keitora already has a pane in. A refused
relaunch (rail Restart, or a drive's reset or wake through `launch_agent`) therefore left the
lane with no shell at all.

## Change

- **Live lanes:** the new pane is created first. Only once the create passed the gate does the
  old pane go (`Sessions::close`). If the old close fails, the new pane is closed too and the
  error returned.
- **Retries:** an agent that exits at once is retried one step weaker. On those attempts the old
  pane is already gone, so the close is a no-op.
- **Sandbox lanes:** unchanged. The old pane goes first and the hook row is reset, before the
  create.
- **Out of scope:** an agent that fails after the gate (not seen, or exits at every step) still
  ends with no shell, as before. Keeping the old shell there would need the old agent and the new
  one running in one worktree at once, with the same conversation.

## Tests

`sessions::tests::live_agents::a_refused_relaunch_of_a_running_live_lane_keeps_its_shell`:
- **Setup:** a running live lane, and a gate refusal.
- **Rail Restart and drive reset (`launch_agent`):** each refuses with the gate's text and keeps
  the same bound, open pane, never closed.
- **Gate lets it through:** the old pane closes and a new one is bound.
- **Red check:** without the fix, the test fails with "rail restart: no shell".

## Quality pass

- **`/code-review high`:** four findings, all fixed.
  - **Old pane won't close:** when a live lane's old pane won't close after the new one passed
    the gate, a pane already gone (the close ran, its answer lost) is unbound, and the launch goes
    on in the new pane.
  - **New pane won't close either:** if the old pane is still there, the new pane is closed, and
    a new pane that won't close either is named in the error rather than leaked unheard
    (`Sessions::close_failed`).
  - **Test for that branch:** an old pane that won't close keeps its binding and the error names
    the new pane.
  - **Separate checks:** the refusal test calls each relaunch right before its own assertions.
- **`/simplify`:**
  - Fixed:
    - the existing `unlisted` helper is used for the "old pane gone" check;
    - the close handling is flattened with `or_else`;
    - the comment says why a sandbox keeps its order (its hook row is reset while no pane is
      bound);
    - the tests are tidied.
  - Skipped:
    - one combined mode match;
    - a shared test setup helper;
    - a once-only flag for the old-pane close (on a retry it is a map lookup with no server
      call).

## Validation

Rebased onto gpui-poc 804df451. Every step ran after a minute clear of UBT, cl.exe and
link.exe, with test temp files on D:. All green:
- every commit builds; fmt and three clippy runs are clean, and so is the main-identity clippy;
- `cargo test --workspace`, the bins with perf and screenshot, and `yarn test` pass;
- the macOS and Linux cross-checks with clippy pass;
- the gated real-server smokes pass on the `ff4c425` sidecar.
