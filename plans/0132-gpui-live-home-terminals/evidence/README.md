# Evidence: the live home's shell lane

## Dry run (sandbox registry, the real live herdr)

This was rerun on the final, rebased code, after the review fixes. The #103 sandbox E2E was
rerun alongside it and came back clean: every step, the background step's notification, and no
live file change.

`dry-run-session-smoke.json` is the app's scrubbed report from `live-smoke.ps1 -DryRunSandbox`. The
whole live path ran with the app's registry pointed at a fresh sandbox (`KEITORA_CONFIG_HOME`), and
the lane was the sandbox's `proj/alpha` worktree. The report scrubs it to `proj/main`. Everything
else ran as it will live:

- the live gate read the user's real herdr through its markers, a process check, the pipe probe
  (never opened), `status` and `pane list` (38 live panes, herdr 0.9.5, protocol 22);
- the lane's pane ran on the preview's own keitora-herdr in the run's throwaway data folder
  (`<data>\live-herdr`);
- the lane was a plain cmd: launch, its prompt, an echo (6.7 ms), the gate re-checked mid-run
  (`still_exclusive`), terminate, the flag on disk, stop all, and the server stopped with its PID
  gone and its Job empty.

What the guard found:
- the live herdr server: same PID and start time before and after;
- `gpui-live-snapshot` compare: "live servers, the Keitora home and herdr folders unchanged". It
  noted only the user's Keitora's own `herdr\resume.db-wal` and `logs\keitora.log` writes, which
  are expected noise;
- hashes of every task DB's main file and of both registries (the live one and the sandbox's):
  unchanged;
- the lane worktree's git state (`--no-optional-locks`, ignored files included), its gitdir
  index, HEAD and reflog, and its `.claude`/`.codex`: unchanged;
- cmd's AutoRun and the preview's AUMID registry values: unchanged;
- the lane's `worktree_sessions` rows, read from copies: unchanged;
- no keitora-herdr left running from the build;
- no findings.

The run folder, its backups and its data folder were deleted afterwards, as was the dry-run sandbox.

## Live run (2026-11-30, the user's live home)

`live-run-session-smoke.json` is the app's scrubbed report from `live-smoke.ps1` on the live
home, run at the moment the orchestrator confirmed with the human. The lane was the root checkout
of one of the user's registered projects, which the human picked. The report scrubs it to
`proj/proj`.

The first two attempts were refused by the live gate before any pane was made: the live herdr
still had a pane (an idle shell prompt, no agent) in that worktree. Each refusal left no pane,
and the same guard checks as below all came back unchanged. Those two run folders were kept until
a clean run, then deleted. The human closed that pane, and the third attempt ran:

- the gate passed: herdr 0.9.5, protocol 22, 40 live panes, none in or above the lane;
- the lane ran as a plain cmd on the preview's own keitora-herdr, in a throwaway data folder:
  launch, its prompt, an echo (12.1 ms), the gate re-checked mid-run (`still_exclusive`, 40 live
  panes), terminate, the flag on disk, stop all, and the server stopped with its PID gone and its
  Job empty;
- no agent CLI ran.

What the guard found:
- the live herdr server: same PID and start time before and after; the set of herdr servers was
  unchanged;
- `gpui-live-snapshot` compare: "live servers, the Keitora home and herdr folders unchanged". It
  noted only the user's Keitora's own `logs\keitora.log`, which is expected noise;
- hashes of the registry and every task DB's main file: unchanged; the registry's mtime was the
  same before and after;
- the lane worktree's git state, its gitdir index, HEAD and reflog, and its `.claude`/`.codex`:
  unchanged;
- cmd's AutoRun and the preview's AUMID registry values: unchanged;
- the lane's `worktree_sessions` rows, read from copies: unchanged;
- the Tauri Keitora: still running, with no new `ERROR` lines in its log;
- no keitora-herdr or preview app left running;
- no findings.

The script then deleted the run folder, its backups and its data folder.
