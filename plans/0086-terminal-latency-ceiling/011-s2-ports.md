# 011 — S2b: `PipePort`, `ReplayPort` and the contract test

**Sequential.** After 010; the last stage that is not blocked. Rules: `000-prompt.md`.

## Goal

The production port that speaks the fork's wire protocol to a real server, the replay adapter that plays
S0's recorded streams, and an ignored contract test proving `PipePort` and `MemServer` agree against an
isolated fork server.

## Prerequisites

- 010 committed. The fork's `keitora-herdr.exe` built from `keitora` (after 009's fast-forward), with
  `conpty\` beside it.
- 02's open points settled by the code: which id the hello carries, the Windows transport of the client
  socket (named pipe assumed), and the end reasons on the wire. Read the fork's
  `src/server/socket_paths.rs` and handshake code first and, if the assumption in 03 is wrong, correct
  the doc in a separate `plan(perf)` commit before coding (name the correction in the commit body).

## Implementation

Follow `03-stream-client.md`, "Port at the seam" (adapters `PipePort` and `ReplayPort`), "Open points
that depend on 02" and the Tests entries `derive_client_socket`, Replay and Contract:
1. `PipePort`: all bincode and hello knowledge; `PipePort::new(path)`, `from_env()` (first two rules),
   `derive_client_socket(&Path)`, no hardcoded user paths; named pipe opened overlapped through `tokio`'s
   `ClientOptions` on a dedicated runtime thread (no hand-written `unsafe`; a synchronous `OpenOptions`
   handle stalls a write behind a blocked read, see the correction in 03 under `PipePort`). Add `bincode = { version = "2", features = ["serde"] }`
   (the major version the fork pins) and `serde` to `gpui/stream`, mirroring the fork's wire types and
   `config::standard()`. A **frozen-bytes test**: encode each client message and decode each server
   message from fixed byte arrays copied from the fork's wire tests (`[21, ...]` style), so a wire drift
   fails here.
2. `ReplayPort`: plays a recorded stream file in S0's `.kstream` format (a length-prefixed list of
   `Bytes` frames with timing); a small **checked-in** fixture (placeholder content only, no real
   output) under `gpui/stream/tests/fixtures/`, and a test that replaying it reproduces the bytes.
3. Contract test `gpui/terminal/tests/stream_contract.rs`, `#[ignore]`: add `keitora-stream` as a
   dev-dependency of `keitora-terminal` only (the `Screen` impl is the blocked 012). It starts an isolated
   fork server through the maintained guards (`gpui/terminal/src/isolated/`), takes the binary path from
   an environment variable and **skips (does not fail) when it is unset**, runs the same scripted
   scenario as `MemServer` (open, write, resize, take over, exit), and kills only the PID it launched.
   Never against the live server.
4. Tests: `derive_client_socket` with placeholder paths (`D:/scratch/herdr.sock` becomes
   `D:/scratch/herdr-client.sock`), `from_env` precedence, the frozen-bytes test, the replay test, and
   hello-rejection mapping (`LinkError::Incompatible` / `NotFound` / `Refused`) from canned server
   replies through a loopback pipe or an in-process stand-in.

## Validation

At the repo root, after the tasklist check:
```powershell
cargo test -j 4 -p keitora-stream
cargo clippy -j 4 -p keitora-stream -p keitora-terminal --all-targets
cargo test -j 4 -p keitora-terminal --test stream_contract --no-run
```
Expected: all pass, no warnings, contract test compiles. Then run the contract test **once** under the
guards, with the machine quiet, the live server untouched, and nothing started by hand:
```powershell
$env:KEITORA_STREAM_CONTRACT_BIN = "<...\target-stream\release\keitora-herdr.exe>"
cargo test -j 4 -p keitora-terminal --test stream_contract -- --ignored --nocapture
Remove-Item Env:KEITORA_STREAM_CONTRACT_BIN
```
Expected: the scenario passes with the same observable sequence as `MemServer`; the isolated server and
its panes are gone afterwards (`tasklist`: no process launched by the run); the live server's marker and
start time unchanged. If the contract test fails because the fork and the plan disagree, fix the fork in
a new stage on `keitora-stream`/`keitora` or the doc, never the test's isolation.

## Commit

```
feat(gpui): add the named pipe and replay ports and a contract test against an isolated server

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

After this commit, **stop and report** unless the 0085b unblock message has arrived (`000-prompt.md`,
Blocked stages).
