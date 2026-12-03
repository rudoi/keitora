# Stage 4 — canary

`gpui/backend-real/tests/live_canary.rs`:
- `backend_contract!` with a make-closure that sets `KEITORA_CONFIG_HOME`/`KEITORA_HOME` to an empty
  temp dir behind a `Once`. A Drop guard in `Subject.keep` asserts the dirs are still empty (skipped
  while panicking).
- Extra tests:
  - every registry and diff write on the real backend;
  - onboard a file-less folder, then create a worktree and read the board (the scaffold-default path).
