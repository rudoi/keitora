# 0105 app shell — implementation sequence

Proposal: `plans/0105-gpui-app-shell.md` (D1–D7 as revised by V1–V17). Branch
`llm/andrew/keitora/0105-gpui-app-shell`. Sequential: each stage is built test-first (`/tdd`) and
committed green (`cargo test -p keitora-ui-model -p keitora-ui-backend -p keitora-gpui -j 4`).

1. **Model rules** (`keitora_ui_model::{quit, badge, window_state, app_identity}`, attention route
   and notification tag): pure, fully unit-tested.
2. **Backend** `stop_all_sessions` on the trait and the mock (action log, fail_next).
3. **Identity + data dir** (`shell/identity.rs`), the state file's move and one-time copy.
4. **Single instance** (`shell/instance.rs`, Windows mutex + pipe; elsewhere primary).
5. **Window state** save on accepted close, placement at open.
6. **OS notifications** routing + response handler.
7. **Badge** (store field + `RailEvent::Badge` + Windows overlay icon).
8. **Close guard** (busy latch, native prompt seam, keep/stop/cancel).
9. Validation, perf (`focus-startup-large` covers the shell path), quality pass, land prep.
