# 0201: a bracketed paste verb in the GPUI pane IO

## Goal

Today the preview's pane IO can only type one control-free line of at most 8 KiB
(`PaneIo::send_text`, which is `herdr pane send-text`). A drive `send` of a multi-line block is
refused (`NO_BLOCK`), and so is a line over 8 KiB or a line starting with `-`. The CLI allows sends
up to 32 KiB (`DRIVE_SEND_TEXT_MAX`).

This adds a paste verb and uses it for those sends on the sandbox, so they are delivered the way the
desktop app delivers them: one bracketed block, a short pause, then Enter.

## What the desktop app does

`HerdrBackend::paste` (`src-tauri/src/backend/herdr/mod.rs`) works like this:
- it sanitises the text (`paste::sanitize` strips every embedded `ESC[200~` / `ESC[201~` marker and
  every NUL, including markers spliced back together by a deletion);
- it wraps the result in exactly one `ESC[200~ … ESC[201~` block;
- it refuses an over-size block instead of truncating it;
- with no attach bridge, it falls back to one `pane send-text <pane> <block>`.

The drive's block path (`src-tauri/src/drive.rs`, `Prompt::Block`) pastes the body, sleeps
`SUBMIT_DELAY`, then sends Enter with `write_line("")`. herdr never forwards `?2004`, so the sender
does the bracketing itself.

## Facts about the bundled fork

- **`pane send-text`:** `keitora-herdr pane send-text <pane> <text>` (`src/cli/pane.rs`) sends
  `PaneSendText`. Its handler (`src/app/api/panes.rs`) writes the text's bytes to the pane's PTY as
  is: no wrapping and no key encoding. So a block we bracket ourselves reaches the PTY byte for byte.
- **Splitting a block:** several `send-text` calls in a row reach the PTY in order, as one byte
  stream. One bracketed block split into chunks is therefore the same input as the whole block.
  Each chunk is one CLI argument, so it stays well under the Windows command-line limit (32,767
  UTF-16 units). That limit is why the desktop app's single-call fallback stops at 24 KiB.
- **`keitora_terminal::paste`** already has `sanitize`, `bracketed` and `bracketed_len`, the same
  rules as the desktop app's (the focus pane uses them).

## Design

1. **`keitora_terminal::paste::paste_chunks(text, max_payload) -> Result<Vec<String>, PasteRefusal>`**
   (pure):
   - sanitise the text and refuse an empty result;
   - refuse a payload over `max_payload` bytes;
   - bracket it, then split it into chunks of at most `CHUNK_MAX` bytes (4 KiB) at char boundaries.
     A boundary never splits a marker, since the markers sit only at the two ends and the start
     marker stays whole in the first chunk. No chunk starts with `-`: a boundary that would start
     one with `-` moves back one char.
2. **`SandboxServer::paste(pane_id, text)`**:
   - refuses when the pane isn't this server's;
   - refuses when the payload is over `PASTE_TEXT_MAX` (32 KiB, the CLI's own cap);
   - otherwise makes one `pane send-text` per chunk, in order.

   (Superseded by V1–V3 and V6 below: the server sends one validated chunk per call, and the loop
   and its recovery live in `SessionPanes`.)
3. **`PaneIo::paste(pane, text)`**: the server verb. It is implemented by the app's `SandboxHost`,
   the live-dispatch test host and the sandbox-dispatch test host; `FakeHost` records the pastes.
4. **`PaneControl::paste_line`** (keitora-core):
   - signature `paste_line(&self, key, text, submit_delay_ms) -> Result<(), PaneError>`: paste
     `text` as one block, wait, then submit;
   - the default impl refuses (`PaneError::Refused("pasting isn't supported here")`), so the
     desktop app's and the tests' `PaneControl`s don't change.

   `SessionPanes` implements it behind the same guards as `write_line`: a live binding, confirmed,
   whose pane takes lines. It then runs `io.paste`, sleeps the delay and presses Enter; when the
   Enter fails it presses Escape. When the paste itself fails part-way, it presses Escape too.
5. **Drive send** (`drive_serve.rs`): `typeable` becomes `deliverable`, which returns
   `Typed::Line(line)` or `Typed::Paste(text)`:
   - a `Prompt::Line` of at most 8 KiB that doesn't start with `-` → `Line`;
   - a `Prompt::Block`, a longer line, or one starting with `-` → `Paste`, refused only when over
     32 KiB (the CLI's cap, so it never trips in practice) or empty once sanitised.

   `send()` types a `Line` with `write_line` and a `Paste` with `paste_line`. The restore,
   panic-counts-as-applied and settle-hold rules stay the same. `NO_BLOCK` goes away.

## Tests

- **`paste_chunks`:**
  - a block comes back whole when it is small;
  - the chunks of a large block join back into exactly `bracketed(sanitize(text))`;
  - no chunk is over `CHUNK_MAX` or starts with `-`;
  - multi-byte chars are never split;
  - embedded markers and NULs are stripped;
  - empty or markers-only text is refused, and so is a payload over the cap.
- **`SandboxServer::paste`:** one `send-text` per chunk, in order, against the fake herdr; a pane
  that isn't ours is refused with nothing sent; an over-size paste is refused with nothing sent.
- **`SessionPanes::paste_line` (FakeHost):**
  - a paste then Enter;
  - Escape after a failed Enter;
  - refused on a binding that doesn't take lines.
- **Drive send (sandbox, FakeHost):**
  - a multi-line send is pasted, then submitted, and recorded as a delivery;
  - a 12 KiB line is pasted;
  - a line starting with `-` is pasted;
  - a failed paste restores the delivery.

## Out of scope

- **Live serving:** #199.
- **The sandbox fake reading pasted input:** #202. Its hook rows and replies are that task's job.
  Whether the fake handles the markers is checked there, in the end-to-end smoke.
- **Pastes from the focus pane:** it already pastes over its own byte stream.

## Refine

A Sonnet fact-check and an Opus adversarial review ran on this plan. The fork facts held, but two
design claims were wrong:
- **The allow-list:** every sandbox CLI call goes through `classify_sandbox`, whose `send-text` shape
  (`typed_text`) refuses any control character. Every chunk carrying a marker or a `\n` would be
  refused before herdr ran.
- **Markers can't be split:** wrong. A byte boundary can fall inside the end marker, and a run of
  dashes longer than a chunk can't be split under the leading-`-` rule.

They also found that copying the desktop app's fallback loses mode-awareness. The desktop's main path
is the attach bridge, and there herdr re-wraps a paste per the pane's real `?2004` mode. Raw
`send-text` brackets even for an app that never asked for it. The fork's mode-aware verbs don't fit
this task:
- `pane run` presses Enter in the same write;
- `agent prompt` needs a herdr-detected agent and still takes one argument;
- no raw API call is exposed on the CLI.

### Binding revisions

- **V1: a paste-chunk call shape.** `classify_sandbox` gets `SandboxCall::PasteChunk` for
  `pane send-text <pane> <chunk>` when the chunk isn't plain text. `typed_text` is unchanged. A chunk
  passes when all of these hold:
  - it may open with exactly `ESC[200~` and may end with exactly `ESC[201~`;
  - between those it has only non-control chars and `\n`;
  - it isn't empty and doesn't start with `-`;
  - it is at most `PASTE_CHUNK_MAX` (12 KiB) bytes, which is under 25k UTF-16 units even with every
    char quoted, so it stays below the Windows command line.

  A lone end marker passes, for recovery. The call's log label names the pane and the byte count,
  never the text.
- **V2: markers stay whole.** `paste_chunks` splits the sanitised payload, then prepends the start
  marker to the first chunk and appends the end marker to the last, with the markers counted in the
  cap. A boundary that would start a chunk with `-` walks back to the start of that run of dashes. If
  that would empty a chunk, the paste is refused ("a run of dashes too long to paste").
- **V3: the loop lives in `SessionPanes::paste_line`.** `PaneIo` gets `paste_chunk(pane, chunk)`, a
  single call. Before every chunk, `paste_line` checks again that the binding is live and takes lines,
  and the server checks `owns()` on every chunk.
- **V4: sandbox only.** `paste_line` refuses unless the home is `SessionMode::Sandbox`, until #199
  designs live pasting. Mode-blind bracketing is acceptable there because the sandbox's agent is our
  own fake: #202 makes it turn on `?2004` and read a bracketed paste the way real agents do. #199 must
  revisit this: a mode-aware fork verb (send-input text without keys), the Codex-on-Windows paste
  boundary, and live shells, where a stray `\n` runs a command.
- **V5: the text contract.** `paste_line` accepts only what `sanitize_prompt` hands a Block: no
  control char but `\n`. The trait takes any caller's text, so it checks this itself.
- **V6: partial failure.**
  - A chunk that fails after the first one is sent: send a lone end marker, then press Escape, both
    best effort.
  - The paste error says what was sent: nothing, or a part.
  - An Enter that fails after a full paste presses Escape.
  - Drive `send` refuses both. When anything was sent, the reason says text may be left in @wt's
    input box, as the desktop app's does. It restores the delivery, also as the desktop app's does.
- **V7: delay.** Enter follows a paste after 300 ms, the fork's own `AGENT_PROMPT_SUBMIT_DELAY`, not
  the 60 ms used for a typed line. The interleave risk while a paste is in flight (the user typing in
  the focus pane) is accepted on the sandbox: there are at most three calls for 32 KiB.
- **V8: the `PaneControl` defaults.**
  - `NoPanes::paste_line` answers `NO_PANES`.
  - `FakePaneControl` records `paste …` and can be scripted to fail.
  - The `NO_BLOCK` assertions are rewritten in the same change.
- **V9: out of scope.** Dispatch steps and the handoff prompt stay on `write_line`: one capped line
  each.
- **V10: tests.** Besides the list above:
  - a `classify_sandbox` table for the new shape: markers and `\n` pass; a stray ESC, `\x03`, a
    leading `-` and an over-cap chunk are refused;
  - a partial failure (end marker, then Escape);
  - an Enter failing after a full paste;
  - a dash run of `PASTE_CHUNK_MAX + 1`.

  The isolated smoke against the fork that bytes reach the PTY as one paste is owed to #202, whose
  fake reads them.

## Built

- **`keitora_terminal::paste`:**
  - `paste_chunks` (12 KiB chunks, markers whole, no chunk opening on `-`, refusing control
    characters and a dash run longer than a chunk);
  - `is_paste_chunk`, the allow-list's rule.
- **`classify_sandbox`:** passes `SandboxCall::PasteChunk` under the `send-text` argv shape.
  `SandboxServer::send_text` now checks `typed_text` itself, because the shape is shared.
  `SandboxServer::paste_chunk` labels its call by size.
- **`PaneIo::paste_chunk`:** on the app's host, both real-server test hosts, and `FakeHost`, which
  records chunks and can fail the nth.
- **`PaneControl::paste_line`:** refuses by default, `NoPanes` answers `NO_PANES`, and
  `FakePaneControl` records it. `SessionPanes::paste_line` is sandbox only: it re-checks the binding
  before each chunk, closes a cut-short paste, and clears a failed Enter.
- **Drive `send`:** `deliverable` sends a `Line` through `write_line` with a 60 ms Enter, and a
  `Paste` through `paste_line` with a 300 ms Enter. `NO_BLOCK` is gone.
- **Tests:**
  - chunking, including the dash run;
  - the allow-list table;
  - the server verb;
  - paste then Enter, cut short, failed Enter, and control characters refused (`SessionPanes`);
  - refused off a sandbox where a line is still typed;
  - drive sends of a block, a 12 KiB line and a `--` line pasted, and a cut-short paste refused
    with its delivery put back.

  A mutation that skipped the end marker turns the cut-short test red.
- **Owed:** an isolated smoke that a chunked paste reaches the fake as one paste (#202).

## Quality pass and land prep

- **`/code-review high`:** five findings, all fixed.
  - A first chunk whose call ran and failed (or timed out) may have typed part of its chunk. It is
    now closed with an end marker and Escape, and reported as partial.
  - Each chunk re-checks that the binding is still confirmed.
  - A lone start marker is no paste chunk.
  - The paste cap is tied to the drive CLI's cap by a test.
  - The fake's failure-index doc is corrected.

  Kept as is: the allow-list passes unmarked multi-line text as a middle chunk. A middle chunk
  carries no marker, so only the server's ownership check and the sessions' guards stand behind it,
  as they do for every pane call.
- **`/simplify`:**
  - Fixed:
    - one `ready_binding` guard and one `submit` (Enter, Escape on failure) shared by typing and
      pasting;
    - chunks built in one pass;
    - `PASTE_SUBMIT_DELAY` moved into `keitora_terminal::paste`;
    - one match in drive `send`;
    - `FakeHost::pasted_chunks` and a shared fake recorder.
  - Skipped:
    - vetting the fake once per paste instead of per chunk (at most three chunks);
    - making `classify_sandbox` hand back the call it matched, so `send_text` needn't re-check
      `typed_text`;
    - moving `paste_line` off the core `PaneControl` onto a backend-real trait. The desktop app can
      implement it over its own paste, so the seam stays in core.
- **Validation** (rebased onto gpui-poc 6fe9ba7f):
  - every commit builds; fmt and three clippy runs are clean;
  - `cargo test --workspace` is green;
  - the bins with perf and screenshot and `yarn test` are green;
  - the macOS and Linux cross-checks with clippy are green once the Windows-only tests' long-paste
    helper was gated to Windows (they had flagged it unused).
