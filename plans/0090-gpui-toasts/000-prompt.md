# 0090 — toasts and notices: implementation entry point

Proposal: `plans/0090-gpui-toasts.md` (D1–D13, then the binding revisions V1–V11).
Branch: `llm/andrew/keitora/0090-gpui-toasts` (from local trunk `gpui-poc`; local only).

Sequential: each stage builds, passes its tests and is committed before the next.
New logic ships with tests in the same commit (`#[cfg(test)]` in the model, headless GPUI tests on
`MockBackend` with fixed metrics in the app). Builds use `-j 4`. No herdr.

| Stage | Goal | Commit |
|---|---|---|
| 001 model | `toast.rs` (ToastStack), `attention.rs` (AttentionWatch + the ported focus/suppress/escalation rules), `drive_action_toast` | `feat(gpui-model): toast queue, attention watch and drive confirmations` |
| 002 layer | `gpui/app/src/toast.rs`: global layer, cards, timers, hover and window pause; drawn by `FocusShell` and the rail when root; tests | `feat(gpui): a toast layer at parity with the React toasts` |
| 003 routing | rail (`call`, reorder, switch, removal, restarts, drive confirmations), board (queued, dispatch/release failures; notice line removed), pane (banner strip removed; paste, image and link failures) | `feat(gpui): route rail, board and pane notices through toasts` |
| 004 attention | `MockBackend::set_attention`; the shell's attention toasts with the jump (V1, V8) | `feat(gpui): attention toasts that jump to the worktree` |
| 005 checks | `--toast-demo` screenshots (dark/light), `parity.md`, FRICTION notes, perf run | `docs(gpui): toast parity, screenshots and friction notes` |

Validation per stage: `cargo test -j 4 -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui`,
`cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings`; at the end the root
`cargo test --workspace -j 4` and `pwsh scripts/gpui-perf.ps1 --runs 3`.
