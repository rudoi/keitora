# M17: do `status` and `pane list` write under the live home?

**No.** Checked on 2026-11-29.

**Source** (the keitora-herdr fork, which has the same CLI as stock):
- File logging is set up only by the interactive client (`client/config_reload.rs` →
  `herdr-client.log`) and the server bootstrap (`server/headless/bootstrap.rs` →
  `herdr-server.log`).
- `status server --json` and `pane list` are API subcommands. They connect to the existing
  socket (`api/client.rs` `connect`) and set up no logging.

**Run.** The attempt meant for a scratch home reached the live herdr instead. It was run from a
shell inside a live herdr pane, which inherits `HERDR_SOCKET_PATH`, `HERDR_CONFIG_PATH` and the
other `HERDR_*` variables, and herdr obeys those over `XDG_CONFIG_HOME`. The two calls are the
allowed read-only ones, and nothing was started, stopped or attached. Afterwards:
- the live `herdr-client.log` was last written when the user's Keitora started, hours earlier;
- `herdr-server.log` was last written before the calls.

Neither call wrote a log.

**Consequences for #132:**
- Neither call writes under the live home. Per the orchestrator, the herdr client log stays on
  the expected-noise list anyway.
- Any process meant to reach a scratch or preview herdr must drop every inherited `HERDR_*`
  variable. The live server's env scrub (M2) already does. `live-smoke.ps1` adds a pre-flight
  that strips them from the app's environment and refuses to start if any remain.
