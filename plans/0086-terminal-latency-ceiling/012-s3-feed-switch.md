# 012 — S3a: the pane's one feed entry point

**BLOCKED until 0085b merges into `gpui-poc`.** Another session messages when that happens; do not infer
it. Sequential: after 011, before 013. Rules: `000-prompt.md`.

## Goal

The GPUI pane is fed **only** by `ByteStream::pump(&mut model)`: one entry point, `Ready` detected on the
pane's own model, input and resize through the stream, no replies from the client parser. The four old
feed sites are gone.

## Prerequisites

- **Precondition (blocking):** 0085b is merged into `gpui-poc` and the session told you so. Then rebase
  this branch on `gpui-poc`, and re-find every symbol in `04-pane-switch.md` by name (its line numbers
  are from the 0085b branch head and will have drifted). If a symbol no longer exists, stop and fix the
  doc first.
- 011 committed; the S0 engine verdict is recorded. If the verdict is ghostty-vt (b), this stage and
  013/014 need the client side designed for that engine: **stop and report** instead of improvising.
- Fork `keitora-herdr.exe` with stream mode available for the (optional, guarded) live-ish check below.

## Implementation

Follow `04-pane-switch.md`, S3 sections "One entry point", "Ready detection on the pane's own model",
"No replies and no effects from the client parser" and "Unchanged":
1. `impl Screen for TermModel` in `terminal` (`reset(&Snapshot)`, `feed`, `event`), with the dependency
   direction `keitora-terminal` -> `keitora-stream`; `version += 1` and the selection hook after each
   `Changed`.
2. The pane owns one `ByteStream`; map `Opening`/attached/`Closed` onto `connect` and `Pump::Ended(reason)`
   with a banner text per reason (`TakenOver`, `PaneExited`, `PaneGone`, `Detached`, `Incompatible(msg)`,
   `Unreachable`) and the existing retry for the last two.
3. Input: keystrokes and pastes through `ByteStream::send(Out::Input(..))`; compose pastes in the pane
   (`paste::sanitize`, `PASTE_LIMIT`, `paste_block`, `local_paste_refusal`); add
   `TermModel::bracketed_paste()` and bracket only when the model reports the mode; sending anything
   scrolls to live. Resize through `send(Out::Resize)` with `impl From<PaneSize> for keitora_stream::Size`.
4. `ReadyGate` (or the gate inside the pane): same behavior and constants as today (`CMD_SWITCH`,
   `gate_cmd(n)` at `GateTiming.first`/`.second`, deadline `Failed`, `find_output_row`, then
   `CLEAR_AFTER_GATE`), driven after each `Changed` pump and by a timer; the hidden second model
   (`shadow`) deleted; `scratch.rs`'s `forward` reduced to what herdr still owns.
5. Delete `Feed`, `Pane::feed`'s two arms, `TermModel::apply`/`apply_parts`/`adopt_size`; the mock source
   becomes a `MemServer` script (same scenario API), with its tests ported.
6. Tests: `terminal/tests/no_replies.rs` exactly as specified (DSR, DA, XTVERSION, kitty keyboard query,
   OSC 52 `?`, OSC 10/11 queries, title, BEL through `ByteStream` over `MemPort` into a `TermModel`;
   `MemServer::input()` empty; compile-time `Term<VoidListener>` assertion); the pane tests for bracketed
   on/off, an embedded `ESC[201~` stripped, oversize refusal; the ready-gate tests ported from the shadow
   model's; `Screen` impl tests (reset replays a Snapshot, an unrecognized event is ignored, the model
   keeps `version` monotonic across `reset`); the mock-through-`MemServer` scenarios replacing the old
   mock tests.

## Validation

At the repo root, after the tasklist check:
```powershell
cargo test -j 4 -p keitora-stream
cargo test -j 4 -p keitora-terminal
cargo test -j 4 -p keitora-gpui
cargo clippy -j 4 -p keitora-stream -p keitora-terminal -p keitora-gpui --all-targets
git grep -nE "Feed::|apply_parts|adopt_size|shadow" -- gpui    # no live references remain
```
Expected: all pass, no warnings, the grep empty (apart from comments you rewrote). If `keitora-gpui` tests
are too heavy for the machine, run `-p keitora-terminal` and `cargo check -j 4 -p keitora-gpui` and state
it. The app is run only in its mock mode (`--terminals mock`) or `isolated-patched` with the fork build,
**never** `--terminals scratch` (live server) for this work; a screenshot run uses mock only.

## Commit

```
feat(gpui): feed the terminal pane from one byte stream and detect readiness on its own model

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
