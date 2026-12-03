---
status: accepted (direction); the build is named keitora-herdr; the client parser engine is still open
---

# Keitora renders Pane output itself, over its own build of herdr

herdr renders every Pane on the server, re-encodes it as ANSI Frames, and sends them through a CLI child
process. Keitora then parses those Frames again. The server's 16 ms render gate costs 20–34 ms of the
keystroke-to-echo time on Windows, and render work grows with the number of attached Controllers.

We decided to run a Keitora-owned build of herdr. It adds a Byte stream client mode: a Snapshot, then
ordered bytes with Stream offsets. The GPUI app parses and renders that stream itself. herdr keeps the
PTYs, its own terminal state, persistence, agent detection, and the CLI/API that Keitora's backend uses.

We chose this over a patched herdr renderer because removing the server render, the re-encode and the
second parse lowers the floor further, and stops server cost from growing with the number of panes.
We chose it over Keitora owning the PTYs because that would mean rebuilding persistence, resume,
detection and cross-worktree driving.

## Consequences

- Keitora carries a fork:
  - rebasing on each herdr release
  - Zig in CI
  - signing the extra binary
  - its own binary and product name, `keitora-herdr`. Apache-2.0 grants no trademark rights, so the name
    should be confirmed with outside counsel before distribution (general information, not legal advice)
- Scrollback, scroll routing and the Windows cursor-hold behaviour move into Keitora's pane.
- Keitora's terminal parser can disagree with herdr's (libghostty). Using herdr's own engine on the
  client is the fallback.
- The Tauri app keeps using Frames. The build serves both modes, and the change is meant to go upstream
  later.
