# keitora-term

A terminal core with no UI. It holds a terminal model fed by a byte stream, plus the input and text
logic around it: keys, paste, wheel routing, sizing maths, selection, links and history search. It
starts no process.

## Use it

```toml
keitora-term = { git = "https://github.com/rudoi/keitora", tag = "term-v0.1.0" }
```

## Features

- `herdr` (on by default): the wire codec for keitora-herdr's client protocol, the pipe client
  (`stream::PipePort`) and the paste chunking for that transport (`stream::herdr_paste`).
- `tracy`: zones on the stream's reader and writer threads. They are live only when built with
  `ZTRACING=1`.

With `--no-default-features` you keep the terminal model, the stream types and ports that need no
server (`MemServer`, `ReplayPort`), and every module below. `bincode`, `tokio` and `windows-sys`
are not linked into the library (tokio is still built for the Windows tests).

## Modules

- `archive`: the local history archive.
- `buffer_text`: text from a terminal's rows.
- `cursor_hold`: the cursor hold, a port of herdr's server-side cursor settle.
- `history_search`: search over scrollback.
- `keys`: an xterm-compatible key encoder.
- `links`: web and file links in terminal text, and the opener seam.
- `model`: the terminal model.
- `paste`: bracketed-paste rules.
- `render`: helpers a view uses: cells that fit, styled text spans, key-down routing.
- `rows`: a reader over a terminal's rows.
- `selection`: selection state and gestures.
- `selection_text`: the text of a selection.
- `stream`: the byte-stream client, its ports and the wire types.
- `term_fit`: sizing maths.
- `wheel`: wheel routing.

## Rust version

Rust 1.96 or later.

## Terminal engine pin

`alacritty_terminal` is pinned to `=0.26.0`. The model relies on that version's grid behaviour, so
a newer one is taken only with the model's tests rerun.

## Protocol version

Version 0.1.0 speaks keitora-herdr's client protocol 22.
`keitora_term::stream::PROTOCOL_VERSION` (behind `herdr`) is the source of truth.

## Releases

Bump `version` in `Cargo.toml` in the pull request that changes the API. After the merge, tag the
merge commit on `main` as `term-vX.Y.Z`.
