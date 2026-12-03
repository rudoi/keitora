# 100 — quality pass and land prep

1. `/code-review high gpui-poc...HEAD`, then `/simplify` on the diff. Verify each finding; fix the
   real ones with tests (`fix(..)` / `refactor(..)` commits); record skips with reasons in
   `WORKFLOW_STATE.json` `quality_pass`.
2. `git rebase gpui-poc`; resolve conflicts (notably the self-updater's `Updates` seam and the
   deps/agent-updates slice's call shapes).
3. Full validation on the rebased tree: `cargo fmt --check`; clippy `-D warnings` plain and with
   `keitora-gpui/perf,keitora-gpui/screenshot`; `cargo test --workspace -j 4` (env-isolated);
   `yarn test`; perf suites the change targets if the harness is free, else "perf deferred to
   orchestrator quiet pass".
4. State → `staging`, `stage_detail` "handed to orchestrator", `head_sha`.
