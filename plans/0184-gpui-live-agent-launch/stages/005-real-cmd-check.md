# 005: real check of a typed .cmd line

## Goal
Settle the `.cmd` risk: in a real sandbox server, a pane's interactively typed `"<dir>\x.cmd" arg & exit` runs the batch and
then the pane exits. Use the fork sidecar at the current pin (for example
`target/keitora-herdr/<pin>/sidecar/herdr/keitora-herdr.exe`).

## Rules
- Use a neutral batch name, not a CLI name, in a temp dir. The batch only `echo`es a marker to a temp file.
- Strip every HERDR_* variable first. Never touch the live herdr. Stop your server by your own PIDs only.
- Use the existing real-server test pattern (`gpui/sandbox-fake` / `real_server` tests). If it fits as a gated test, add one;
  otherwise record the manual result in the proposal.

## Outcome
- If the tail runs: done.
- If cmd drops `& exit` after a batch: the live line for `.cmd` becomes `call "<x>.cmd" … & exit`, and the grammar admits a
  leading `call` for `.cmd` only. Implement that with tests.

## Commit (only if code changes)
`fix(gpui-terminal): call a .cmd agent so the pane still exits after it`
