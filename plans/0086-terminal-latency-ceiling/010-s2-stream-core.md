# 010 — S2a: `keitora-stream` core, `MemPort` and the fault-mix property test

**Sequential.** After 009 (the wire types it mirrors are final); before 011. Not blocked by 0085b: it
adds new files only, plus one line in the root `Cargo.toml`. Rules: `000-prompt.md`.

## Goal

The stream client's deep module with its small interface, proven against an in-memory scripted server:
`ByteStream::{connect, pump, send, diagnostics}`, the `Screen` sink, recovery that surfaces as a single
`reset`, sticky end reasons, and the `StreamPort`/`Link` seam with `MemPort` and `MemServer`.

## Prerequisites

- 009 committed in the fork (the wire sections of `02-fork-stream-mode.md` are the source of the
  `Snapshot`, `StreamEvent` and end-reason shapes). If building the real wire types changed any field
  from the doc, take the code as truth and fix the doc in a separate `plan(perf)` commit first.
- On the Keitora branch; no 0085b dependency (do not edit existing `gpui/terminal` files here).

## Implementation

Follow `03-stream-client.md`, "Where the code goes", "The interface" and "Recovery rules", and the
`MemPort`/`MemServer` part of "Port at the seam":
1. Crate `gpui/stream` (`keitora-stream`, edition 2021, `[lints] workspace = true`, std only in this
   stage), `"gpui/stream"` added to the root `Cargo.toml` `members` next to `gpui/terminal`. It must not
   depend on `keitora-terminal`.
2. Public interface exactly as written (`PaneId`, `Size`, `Wake`, `ByteStream`, `Screen`, `Pump`,
   `EndReason`, `Out`, `SendError`, `StreamDiagnostics`, `StreamPort`, `Link`, `LinkError`, `LinkMsg`,
   `ClientMsg`), plus `Snapshot` and `StreamEvent` decoded forms written from the wire section of 02.
   One reader thread and one writer thread per `ByteStream`; coalesced `wake`; ordered local queue; the
   256 KiB per-`pump` budget with `more`; Snapshot discards earlier queued work; the 8 MiB local cap
   (drop, close, resubscribe); the exact-next-offset check; backoff 50..2000 ms through an injected
   `Sleeper`; the 10-consecutive-failure `Unreachable` budget; the 64 KiB pre-Snapshot input queue; the
   1 MiB `TooLarge` rule; resize dedupe; sticky `Ended`.
3. `MemPort`/`MemServer` with `push`, `event`, `gap`, `overflow`, `takeover`, `restart(keep_pane)`,
   `exit`, `fail_opens`, `input()`, keeping the true byte sequence and producing a toy Snapshot.
4. The seeded `XorShift` copied into `gpui/stream/tests/common/rng.rs`; no `proptest`/`rand`.
5. Tests exactly as listed under "Tests" in 03, except `derive_client_socket`, `Replay` and the
   contract test (011): the fault-mix property test over seeds `0..256` (seed printed on failure), one
   unit test per `EndReason` with the stickiness assertions, budget and `more`, local overflow, Snapshot
   discards earlier work, resize dedupe, input (`QueueFull`, ordered flush, `TooLarge`, exactly 1 MiB
   sent whole), backoff sequence 50, 100, 200, 400, 800, 1600, 2000, 2000, 2000, and that `Screen`
   cannot reach the stream (a doc-test or compile-fail style note is enough; the trait takes no stream
   handle).

## Validation

At the repo root, after the tasklist check:
```powershell
cargo test -j 4 -p keitora-stream
cargo clippy -j 4 -p keitora-stream --all-targets
cargo metadata --no-deps --format-version 1 | Select-String '"name":"keitora-stream"'   # present
cargo check -j 4 -p keitora-terminal                                                      # untouched crate still builds
```
Expected: all pass, no warnings; the fault-mix property test passes for all 256 seeds in a few seconds
at most (if it takes longer than 60 s, shrink chunk sizes rather than seed count, and say so); run the
whole `keitora-stream` suite 5 times to catch thread-timing flakes. `git status` shows only new
`gpui/stream/**`, `Cargo.toml` and `Cargo.lock`.

## Commit

```
feat(gpui): add the keitora-stream crate with a recovering byte stream client and an in-memory server

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
