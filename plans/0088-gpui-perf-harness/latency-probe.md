# Owed to the user: Keitora's `KEITORA_LATENCY_PROBE` numbers

The GPUI app's typing numbers need a counterpart from the installed Tauri app before the
two can be compared UI to UI. Only the user collects these, in their own Session. An
agent must not: it would mean restarting the user's Keitora and typing into a live
Session.

## What the probe records

When `KEITORA_LATENCY_PROBE=1` is set at app start, the app logs one line per hop for
every 200 keystrokes (`src-tauri/src/latency_probe.rs`):

```
latency-probe hop=<hop> n=200 p50=<ms> p95=<ms> p99=<ms>
```

| Hop | Where it is logged | From → to |
|---|---|---|
| `ipc_queue` | `keitora.log` | keystroke stamp → the `pty_write` command runs |
| `t0_to_stdin` | `keitora.log` | keystroke stamp → written to the pane's stdin |
| `stdin_to_first_frame` | `keitora.log` | stdin write → the next herdr frame read |
| `t0_to_frame_received` | webview console | keystroke stamp → the frame reaches the frontend |
| `t0_to_write_done` | webview console | keystroke stamp → xterm's `write` callback (not paint) |

## Steps

1. **Quit Keitora and keep the sessions.** Quit, then choose **Quit anyway (sessions
   keep running)**. Don't pick "Stop all & quit": that stops every Session.
2. **Restart it with the probe on.** In PowerShell, from a fresh window:

   ```powershell
   $env:KEITORA_LATENCY_PROBE = '1'
   Remove-Item Env:RUST_LOG -ErrorAction SilentlyContinue   # the probe logs at info
   & "$env:LOCALAPPDATA\Keitora\keitora-app.exe"
   ```

   The variable lives only in that PowerShell window and the app it starts.
3. **Type into a plain shell Session.** Use a Session at a bare prompt, not an agent.
   Type steadily: at least 200 keys for one line per hop, and 600 or more for three.
   Typing anything harmless is fine, for example a long `echo` that you never run.
   Clear the line afterwards with Ctrl+C.
4. **Read the lines** from `%USERPROFILE%\.keitora\logs\keitora.log` (or
   `$KEITORA_HOME\logs` if you set it):

   ```powershell
   Select-String -Path "$env:USERPROFILE\.keitora\logs\keitora.log*" -Pattern 'latency-probe'
   ```

5. **Restart normally** (quit with the sessions kept, then open Keitora from the Start
   menu), so the probe is off again.

The two frontend hops print to the webview's console, and the installed release build
has no developer tools. That leaves the three `keitora.log` hops as what the installed
app can give.

## How to compare

- **Backend round trip:** Keitora's `stdin_to_first_frame` compares directly with the
  GPUI app's `stdin_to_first_frame` (the `--live scratch` typing suite, or
  `gpui/results/perf-focus-typing-stock.json`).
- **The UI share:** the GPUI app measures frame read → painted (`frame_read_to_painted`,
  about 6.5 ms p50 at 240 Hz). For Keitora the fair counterpart is
  `t0_to_write_done − stdin_to_first_frame`, which needs a developer build to see the
  console hops. xterm's `write` callback also comes before paint, so Keitora's figure
  is a lower bound.

Paste the lines (they hold no paths or names) into the task note for the
keystroke-latency work.
