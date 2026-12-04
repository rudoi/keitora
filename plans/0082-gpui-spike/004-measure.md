# Stage 4 — measurement wiring

**Goal:** `gpui-term --run <typing|burst|switch|typing-under-load|all>` and `gpui-term --measure-start`
run unattended and write scrubbed JSON to `spikes/gpui-term/results/`.

## Implementation
- **Paint stamps:** while a run is active, `TerminalElement::paint` records the model version it drew,
  and `window.on_next_frame` stamps `painted(t)` for that version.
- **Driver (app):** it feeds the core state machines.
  - **Typing:** 500 synthesised keys at 20/s through the same `PaneView` key path, 5 runs, idle.
  - **Burst-all:**
    1. Run the status-latency guard (time `server_up`; abort if it takes over 1 s).
    2. Run 1 MB × 4 panes, 3 runs, and record pane 1's Frame stream to `results/raw/burst.frames`.
  - **Typing under load:** replay the recorded stream into the 3 hidden models while typing into the
    visible one.
  - **Switch:** 50 switches through the select action, first idle and then under replay. Measure from
    the action to the new pane's `on_next_frame`.
  - **Cold start:** `--measure-start` stamps `main` entry, panes created, first Frame read and first
    painted, then exits.
  - Between runs, run the gate again, send Ctrl+C, and wait 2 s.
- **Results:** a JSON file with the environment (OS build, GPU name, herdr version, gpui-kit version),
  scrubbed (D16).
- **`memsample`** (binary crate):
  1. Snapshot the processes with ToolHelp.
  2. Build the tree from a root, chosen by PID, or by name plus a path substring.
  3. Exclude the herdr server PID and its subtree. The PID comes from a `herdr.exe` whose command line
     contains `server`, or from `status server`.
  4. Sum the private working set and the commit charge (`GetProcessMemoryInfo` with
     `PROCESS_MEMORY_COUNTERS_EX`), and count `herdr.exe` Controller children.
  5. Sample at given offsets and write JSON.

  Everything is read-only. The tree logic is a pure function over a snapshot list, so it's unit-tested.

## Validation
- Unit tests for memsample's tree and exclude logic, and for the driver's pure pieces.
- One short live dry run, `--run typing --keys 50 --runs 1`, writes valid JSON with no drops, and
  `pane list` shows no leftovers afterwards.

**Commit:** `feat(spike): add workload driver, replay and memory sampler`
