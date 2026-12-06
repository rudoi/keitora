# 0274 — A reusable terminal crate: keitora-term

Task #274. Branch `llm/<user>/keitora/0274-general-terminal-crate`.

Reading convention: **Decision** lines are binding. **Assumption** lines state something the
design relies on, checked in the source (where named). **Open** lines are still to be decided.
Code never carries task numbers or stage names (`AGENTS.md`). Long lists (file moves, item
splits, import edits) are in the appendix at the end; the body says what they are for.

Line numbers in this plan are for the tree it was written against. If a line has moved, find the
item by name.

## Goal

Keitora's terminal core is already free of the app: `keitora-terminal` starts no process
(`crates/keitora-terminal/src/lib.rs:49-79` tests it) and, among the workspace crates, depends
only on `keitora-stream`. But it mixes the general terminal (model, keys, selection, links) with
Keitora's pane policy (Claude Code and Codex prompt chrome, themes, pane status, file drops), and
nothing outside this workspace can use it.

Split the general part into one crate, `keitora-term`, that any Rust project can depend on by git
tag. It holds the terminal model fed by keitora-herdr's stream mode, plus the input and text logic
around it. Keitora's app crates build on it like any other consumer. The crate boundary keeps app
policy out of the terminal core, which today only a comment and a test guard.

**Done when:**
- `keitora-term` is on `main`, tagged `term-v0.1.0`.
- `keitora-app`, `keitora-live`, `keitora-surfaces` and the tools build on it, and `keitora-stream`
  is gone (its directory deleted, its entry gone from the root `members`).
- A scratch project outside the repo builds against the tag (`git = …, tag = "term-v0.1.0"`), with
  and without default features.

## Scope

**In:**
- New crate `crates/keitora-term`, holding all of `keitora-stream` and the general modules of
  `keitora-terminal` (Appendix A lists every file and where it goes).
- The seams that let those modules leave: a copy filter for selection, the opener split for links,
  the wire split for the `herdr` feature.
- Moving the app-side pieces left behind (`prompt_chrome`, the archive setting, file checks,
  `OpenerKind`) so `keitora-terminal` keeps working as the app's pane crate.
- Import, manifest and doc updates across `crates/`, `tools/` and `docs/` (Appendix F lists every
  import edit).
- A `herdr` feature (on by default) for the keitora-herdr wire codec, pipe client and paste
  chunking.
- The crate's README, version and tag scheme, and CI jobs that build and test it with and without
  default features.

**Out:**
- Any GPUI code. The pane view stays in `keitora-app`.
- Moving the crate to its own repository, or publishing it to crates.io.
- API redesign beyond the seams above. Module names stay as they are, to keep the move reviewable.
  The only renames are the two the **Decision** lines below name (`terminal_links` to `links`,
  and `stream/stream.rs` to `stream/byte_stream.rs`).
- Changes to keitora-herdr or its protocol.
- Renaming `keitora-probe-counters` or its counters.

## Architecture

```
keitora-term                        (new, general, tagged term-vX.Y.Z)
├── stream      ← all of keitora-stream: ByteStream, Pump, StreamPort, Link, Screen,
│                 mem, replay, wire types (Snapshot, StateRecord, HistoryChunk, …);
│                 behind `herdr`: wire codec, pipe client, paste chunking (herdr_paste)
├── model, archive (minus the app setting), cursor_hold, render
├── keys, wheel, term_fit, paste (bracketing + PASTE_LIMIT)
├── rows, buffer_text, selection, selection_text, history_search
└── links       ← terminal_links, plus Opener, RecordingOpener, Opened, OpenError
        │
        └── depends on keitora-probe-counters (path, as today)

keitora-terminal                    (app pane crate, depends on keitora-term)
└── source, ready_gate, herdr, attach_errors, pane_status, pane_keys, prompt_chrome,
    themes, font_size, clip_image, clipboard_keys, file_drop, file_validation,
    opener (OpenerKind only), terminal_paste, text, temp, archive_setting
```

**Decision:** one crate. The stream is a module, `keitora_term::stream`. A consumer gets the model
and the herdr client together, with one dependency and one tag.

**Decision:** the crate stays a member of the Keitora workspace. Consumers pull the repo by tag.
Keitora depends on it by path.

**Decision:** tags are `term-vX.Y.Z`, apart from the app's `vX.Y.Z`. The release workflow runs on
`v*` tags only (`.github/workflows/release.yml:21`, `tags: ["v*"]`), so a `term-` tag starts no
app release; the release scripts match `v<number>.<number>.<number>` exactly
(`scripts/release-version.lib.ts:11`). The crate's `version` matches its latest tag. Whoever
changes the crate's public API bumps the version in the same pull request, and the tag is cut from
`main` after the merge.

### The module tree

`crates/keitora-term/src/lib.rs` declares these modules and nothing else public (the order is
alphabetical):

```rust
pub mod archive;
pub mod buffer_text;
pub mod cursor_hold;
pub mod history_search;
pub mod keys;
pub mod links;
pub mod model;
pub mod paste;
pub mod render;
pub mod rows;
pub mod selection;
pub mod selection_text;
pub mod stream;
pub mod term_fit;
pub mod wheel;
```

**Decision:** every module is `pub`, and `lib.rs` re-exports nothing at the crate root. A path that
was `keitora_terminal::<module>::<item>` becomes `keitora_term::<module>::<item>`, and one that was
`keitora_stream::<item>` becomes `keitora_term::stream::<item>`. Reason: each import edit is then
a crate-name swap, and the public API does not widen.

**Decision:** `terminal_links` is renamed `links`, and the opener items live in it. Reason: the
crate name already says terminal; `keitora_term::terminal_links` would repeat it. The public paths
are:

| Public path | Item |
|---|---|
| `keitora_term::links::{activate_terminal_link, classify_terminal_link, find_file_references, find_web_links, find_line_links, links_at_row, link_at_cell, should_activate, joins_next, logical_line_at}` | the functions of today's `terminal_links.rs` |
| `keitora_term::links::{TerminalDestination, LinkReading, LineLink, RowJoin, LinkRows, BufferLinkRows, LogicalLine, CellPos, LinkRange, RowLink, DragTracker}` | its types |
| `keitora_term::links::DRAG_SLOP_PX` | its one constant |
| `keitora_term::links::{Opener, RecordingOpener, Opened, OpenError}` | the opener items, re-exported from the private module `links::opener` |

The first three rows are the exact `pub` set of `terminal_links.rs` and move unchanged. Nothing is
added or dropped.

**Decision:** `stream/stream.rs` is renamed `stream/byte_stream.rs`. Reason: a module `stream`
inside module `stream` trips `clippy::module_inception`, and the workspace denies `clippy::all`.
`ByteStream` keeps its public path `keitora_term::stream::ByteStream`.

**Assumption:** every `crate::` path inside a moved file of `keitora-stream` gains a `stream::`
segment (`crate::lock` becomes `crate::stream::lock`), and every `keitora_stream::` path inside a
moved file of `keitora-terminal` becomes `crate::stream::`. Paths between moved
`keitora-terminal` modules (`crate::model`, `crate::rows`, …) are unchanged. Appendix E lists
every such line.

## Technical design

### The seams that unblock the move

All paths relative to `crates/keitora-terminal/src/` unless named. Research checked every
`crate::` and `super::` edge, tests included. Three edges leave the moving set for a staying
module, and one moving module (`buffer_text`) has to come along because others read it:

| Edge | Today | Decision |
|---|---|---|
| rows, history_search, selection_text, terminal_links → `buffer_text` | `rows.rs:20` and others | `buffer_text` is plain row-to-text code over `RowReader`. It moves into `keitora-term`. |
| selection → `prompt_chrome` | `SelectionModel::copy_text(&self, buf, is_windows)` calls `strip_prompt_chrome(&text, eol)` unconditionally (`selection.rs:22` import, `:494` signature, `:522` call) | `copy_text(&self, buf, is_windows)` stays the plain form, with no filter. A new `copy_text_with(&self, buf: &dyn RowReader, is_windows: bool, filter: impl FnOnce(String, &str) -> String) -> Option<String>` takes the text by value and the eol, and runs the filter on the non-rectangle branch only, in place of the `strip_prompt_chrome` call (a rectangle still copies its raw rows). Taking the text by value means nothing is copied when the filter does nothing, so there is no identity-filter helper. Keitora's pane has one private helper that calls `copy_text_with(.., |text, eol| strip_prompt_chrome(&text, eol))`, and both its copy command and its perf accessor use it. The test `selection/tests.rs:144` (copy strips the prompt chrome) moves to `prompt_chrome.rs`'s test module in `keitora-terminal`. Callers that want the plain text are unchanged; Appendix E lists the ones that filter. |
| terminal_links → `opener`, `file_validation` | `terminal_links.rs:27-28`; `activate_terminal_link` (`:683`) takes `&dyn Opener` (`:687`) | `opener.rs` splits and `OpenError` moves out of `file_validation.rs`; Appendix D lists the items. `Opener`, `RecordingOpener`, `Opened` and `OpenError` move into `keitora_term::links` (file `links/opener.rs`). `file_validation` imports `OpenError` back from `keitora_term::links`. `OpenerKind` and the path checks stay in the app. |
| archive → app setting | `SNAPSHOT_HISTORY_ROWS_DEFAULT`, `SNAPSHOT_HISTORY_ROWS_KEY` and `snapshot_history_rows_from_stored` (`archive.rs:34-56`) read Keitora's state file | Those three items and their test (`archive.rs:315-330`) move to a new module `keitora-terminal/src/archive_setting.rs`. `keitora-term` then has no `serde_json` dependency. |

**Decision:** the new module is called `archive_setting`. Reason: `archive` is now `keitora_term`'s,
so the old name would read as the wrong crate.

**Decision:** the moved prompt-chrome test builds its screen as `selection/tests.rs:8-24` does (the
`repaint` and `screen` helpers, `COLS = 20`, `ROWS = 5`, copied into the test module), with the
same four rows and `copy_text_with(&buf, false, |t, eol| strip_prompt_chrome(&t, eol))`. Reason: `FixtureRows` wraps
every row by default, which would join the rows and change what the test shows.

**Assumption:** no staying module uses a `pub(crate)` item of a moving one (checked:
`model::row_at`, `row_wrapped`, `view_row`, `headless_term`, `rows::row_text_cells`,
`push_row_text`, `selection_text::row_segment` are used only inside the moving set). The new
crate's public API does not widen.

**Assumption:** the staying modules do use moving ones, through public items only. Those edits
(`pane_keys`, `ready_gate`, `themes`, `source/mock.rs`, `terminal_paste`, `pane_status`,
`source/mod.rs`) are in Appendix E. The earlier plan did not count them.

**Assumption:** apart from `ReplayPort::open_file`, which reads a `.kstream` file the caller names
(`stream/replay.rs:160`), no moving module reads env vars or the filesystem, or spawns anything
outside tests (the only `process::` hits are `std::process::id()` in test names and the pipe's
test and write-test names).

### Defaults that are Keitora's

- `Palette::DEFAULT` (`model.rs:163`) and `impl Default for Palette` (`:171`) already exist and
  stay. Keitora's themes keep overriding them.
- `SCROLLBACK_LINES` (`model.rs:67`) stays a public default.
- **Decision:** `TermModel::find_output_row` (`model.rs:752`) stays in `keitora-term`. It is an
  inherent method, so it cannot live in another crate without an extension trait that would need
  the private `row_chars` (`:701`) made public. It is ten general lines with tests. Its callers
  are `keitora-app/src/focus/probe.rs:99` and `:415`, `ready_gate.rs:85`, `source/mock.rs:1156`
  and `tools/keitora-fake-agents/tests/real_server.rs:333` and `:668`.
- **Decision:** comments in the moving modules that speak of Keitora, the app or agents where the
  code is general get neutral wording, and nothing else about them changes. The exact sites:
  `term_fit.rs:9` ("an agent's TUI"), `term_fit.rs:25` ("sent to herdr"), `rows.rs:66` ("a herdr
  repaint"), `keys.rs:1-2` (the sentence about Keitora having no Rust encoder),
  `terminal_links.rs:400` ("agent TUIs"), `paste.rs:1` ("Keitora's earlier herdr backend") and
  `paste.rs:32` (names `terminal_paste::parse_paste_refusal`, which stays in the app crate).
  Say "the server" for herdr, "a full-screen program" for an agent's TUI, and for `paste.rs:32`
  "the wording a client reads back to detect a refusal". Comments that describe herdr's own
  protocol or provenance (`model.rs:8`, `:678-687`, `cursor_hold.rs:1`, the `paste.rs` limit
  notes) stay as they are.

### The stream module and the `herdr` feature

`keitora-stream`'s files move under `keitora-term/src/stream/`; its `lib.rs` becomes
`stream/mod.rs` and keeps every public re-export it has today (so each `keitora_stream::X` is
`keitora_term::stream::X`).

**Decision:** `wire.rs` splits in two. Appendix B lists every item with its line range.
- `stream::wire` (`stream/wire.rs`, always on): the payload types the rest of the crate uses:
  `Snapshot` (with `impl Snapshot`), `SnapshotReason`, `SnapshotPayload`, `StateRecord`,
  `StreamEvent`, `HistoryChunk`, `WireEndReason`, and the `HISTORY_ROWS_MAX` and
  `HISTORY_CHUNK_ROWS_MAX` limits (`wire.rs:23-151`). `port.rs`, `mem.rs`, `replay.rs`,
  `byte_stream.rs`, `model.rs` and `archive.rs` use them. `serde` stays an unconditional
  dependency for their derives.
- `stream::wire::codec` (`stream/wire/codec.rs`, declared in `wire.rs` as
  `#[cfg(feature = "herdr")] pub(crate) mod codec;`): `RenderEncoding` onward (`wire.rs:153-428`)
  plus `PROTOCOL_VERSION` and `MAX_FRAME_SIZE` (`:17`, `:21`), the `ClientMsg` import (`:14`), the
  codec test module (`:433-675`) and `fixtures`, which becomes
  `stream/wire/codec/fixtures.rs` (declared in `codec.rs` as `#[cfg(test)] pub(crate) mod
  fixtures;`). Only `pipe` uses it. `bincode` becomes optional under `herdr`.

**Decision:** behind `herdr` as well:
- `pipe` (`stream/pipe.rs` and its `tests.rs`, `unix.rs`, `windows.rs`, `windows/write.rs`):
  `PipePort`, `derive_client_socket`, `API_SOCKET_ENV` (`"HERDR_SOCKET_PATH"`) and
  `CLIENT_SOCKET_ENV` (`"HERDR_CLIENT_SOCKET_PATH"`). `mod pipe;` stays private; `stream/mod.rs`
  re-exports those four under `#[cfg(feature = "herdr")]`, so their public paths are unchanged
  (`keitora_term::stream::PipePort`, …). The Windows `tokio` and `windows-sys` dependencies
  become optional and target-specific. The `tokio` dev-dependency the pipe tests use stays a
  plain Windows dev-dependency, because Cargo does not allow an optional dev-dependency; the
  pipe tests are gated by `mod pipe` being behind `herdr`.
- The paste chunking for herdr's transport, in `stream/herdr_paste.rs`, declared in `stream/mod.rs`
  as `#[cfg(feature = "herdr")] pub mod herdr_paste;`: `PASTE_CHUNK_MAX`,
  `PASTE_TEXT_MAX`, `ChunkRefusal` (with its `Display` and `Error` impls), `paste_chunks` and
  `is_paste_chunk` (`paste.rs:106-213`), with the tests at `paste.rs:350-441`. Appendix C lists
  them. `keitora-live` uses them (`server/lifecycle.rs:774`, `flows/drive_serve.rs:202`).
  `herdr_paste` reads `BRACKET_START`, `BRACKET_END` and `MARKERS_LEN` from `crate::paste`.

**Decision:** `MARKERS_LEN` (`paste.rs:17`) becomes `pub`. Reason: `paste_chunks` needs it, and
`keitora-terminal`'s paste path reads it instead of re-deriving the same sum.

**Decision:** `PASTE_LIMIT` stays in `paste`, ungated. The general bracketing code checks against
it (`PasteTooLarge`'s `Display` at `paste.rs:33`, `paste_block` at `:79`, `paste_input` at `:93`,
the check at `:96`), and it matches the stream's own `INPUT_MAX` (1 MiB, `stream.rs:28`). Its doc
says it is the stream's input limit. `terminal_paste.rs:8` keeps importing it, from
`keitora-term`.

With `--no-default-features` the crate still has the model, `StreamPort`, `Link`, `Screen`, the
wire types, `MemServer` and `ReplayPort`, so a consumer can feed it from its own transport or a
recording.

**Assumption:** `pipe` reads no env vars itself; it only names them for its callers (checked at
`pipe.rs:44-46`; there is no `env::` call in the file). The workspace `clippy.toml` ban on
`env::var` keeps it that way.

**Assumption:** `PROTOCOL_VERSION = 22` must match the keitora-herdr build the consumer runs. The
README says so, and names the protocol version per crate version. The constant is `pub` in the
private codec and re-exported as `keitora_term::stream::PROTOCOL_VERSION` under `herdr`, a test
pins it to 22, and the codec stays private otherwise.

### Probes

**Decision:** `keitora-term` keeps depending on `keitora-probe-counters` by path, as
`keitora-stream` does today. It is a std-only leaf crate. Its static `Probe` trait (`const ACTIVE`,
`keitora-probe-counters/src/lib.rs:356`) lets `lock_timed` (`stream.rs:549`) skip the clock reads
entirely when measurement is off, on the send and reader paths that typing latency runs through.
`run_link_probed` (`stream.rs:745`), `send_probed` (`:1062`) and the `Registry` tests
(`:1326-1382`) stay as they are. No construction site changes.

**Decision:** `keitora-term` has a `tracy` feature (`keitora-probe-counters/tracy`), as
`keitora-stream` does. `keitora-app`'s `tracy` feature (`Cargo.toml:18`) switches its
`keitora-stream/tracy` entry to `keitora-term/tracy`. `keitora-harness`'s `tracy`
(`Cargo.toml:21`) forwards to the app's, and CI's `cargo check -p keitora-harness --features tracy`
keeps covering it.

The counters keep Keitora's names (`Hist::StreamSendLockWait`, `Hist::StreamReaderLockWait`).
**Assumption:** the in-flight concurrent-resume branch edits `keitora-probe-counters/src/lib.rs`
and `stamps.rs`; this work changes neither file, so the two merge cleanly.

### Tests

- keitora-stream's four integration binaries (`end_reasons`, `fault_mix`, `stream_rules`,
  `replay`) and `tests/common/{mod,rng}.rs` become modules of one `keitora-term/tests/term/main.rs`
  (Appendix A). Each of the four files replaces its `mod common;` line with `use crate::common;`;
  `main.rs` declares `mod common;` and one `mod` line per test file. The `.kstream` fixture moves
  to `tests/term/fixtures/sample.kstream`, so `replay.rs`'s `include_bytes!("fixtures/sample.kstream")`
  keeps working.
- keitora-terminal's `history_archive` and `no_replies` join that binary; they use only moving
  modules. `posix_quoting` uses `file_drop::quote_path` and stays.
- **Decision:** `keitora-terminal/tests/scrollback_memory.rs` moves as its own binary,
  `keitora-term/tests/scrollback_memory.rs`, and does not join `tests/term/`. It installs a
  process-wide counting `#[global_allocator]` and its own `SERIAL` lock. In one shared binary,
  `cargo test` would count the other tests' allocations against its heap (nextest runs each test
  in its own process, so CI would not see it). A measuring allocator is the one case where a
  second test binary is worth its link step.
- The no-process test is copied into `keitora-term` and stays in `keitora-terminal`. Each
  threshold is set to the crate's real file count minus a margin: **Decision:** the
  `keitora-terminal` copy asserts `files.len() > 15` (it keeps 21 `.rs` files, so the old `> 20`
  would leave a margin of one) and the `keitora-term` copy asserts `files.len() > 25` (it has
  32, counting `herdr_paste.rs` and the two files under `wire/`). The copy in `keitora-term` is a
  `#[cfg(test)] mod no_processes` in its `lib.rs`, with the test named
  `the_term_crate_builds_no_process`.
- Tests for `pipe`, the codec and the paste chunking are gated on `herdr` (they sit in modules that
  are behind the feature).
- The crate doc example in `keitora-stream/src/lib.rs` (the `Screen` example, whose `use` line names
  `keitora_stream::{HistoryChunk, Screen, Snapshot, StreamEvent}`) becomes
  `keitora_term::stream::{…}` in `stream/mod.rs`; CI runs doctests (`cargo test -p keitora-term`
  does, and so does the workspace `cargo test --doc`).

### Manifest

`crates/keitora-term/Cargo.toml` (versions and feature lists copied from today's `keitora-stream`
and `keitora-terminal` manifests):

```toml
[package]
name = "keitora-term"
version = "0.1.0"
edition = "2021"
rust-version = "1.96"
license = "MIT"
publish = false
readme = "README.md"
description = "A UI-free terminal core: a terminal model fed by keitora-herdr's byte stream, plus keys, paste, wheel and sizing maths, selection, links and history search. Starts no process."

[features]
default = ["herdr"]
# keitora-herdr's wire codec, the pipe client and the paste chunking for its transport.
herdr = ["dep:bincode", "dep:tokio", "dep:windows-sys"]
# Zones on the writer and the pump; live only when built with ZTRACING=1.
tracy = ["keitora-probe-counters/tracy"]

[dependencies]
# The terminal model; serde off, nothing serializes alacritty types. Exact pin: the model relies
# on this version's grid behaviour.
alacritty_terminal = { version = "=0.26.0", default-features = false }
# History search and link patterns.
regex = "1"
# Normalising web links the way a browser's URL parser does.
url = "2"
# Derives for the wire payload types.
serde = { version = "1", features = ["derive"] }
# Tracy zone macros and the lock-wait probes (std-only; no features of its own).
keitora-probe-counters = { path = "../keitora-probe-counters" }
# The wire mirror of keitora-herdr's client protocol: same major version and
# `config::standard()` as the server. The derive feature is not needed.
bincode = { version = "2", default-features = false, features = ["std", "serde"], optional = true }

[target.'cfg(windows)'.dependencies]
# The named pipe port's transport: the client socket opened overlapped, its reads driven by one
# current-thread runtime on a dedicated thread.
tokio = { version = "1", default-features = false, features = ["rt", "net", "time", "sync", "macros"], optional = true }
# The pipe's writes: the crate's own overlapped `WriteFile` per frame. The only hand-written
# unsafe, contained in `stream/pipe/windows/write.rs`.
windows-sys = { version = "0.61", features = [
    "Win32_Foundation",
    "Win32_Security",
    "Win32_Storage_FileSystem",
    "Win32_System_IO",
    "Win32_System_Threading",
], optional = true }

[target.'cfg(windows)'.dev-dependencies]
# The loopback pipe server in the port's tests.
tokio = { version = "1", default-features = false, features = ["io-util"] }

[lints]
workspace = true
```

`keitora-term` has no `[dev-dependencies]` besides that one (no moved test uses `tempfile`).

`crates/keitora-terminal/Cargo.toml` keeps `serde_json`, `async-channel`, `unicode-width`, `regex`
(used by `prompt_chrome`), `futures` and `[dev-dependencies] tempfile`, and gains
`keitora-term = { path = "../keitora-term" }` in place of `keitora-stream`. It drops
`alacritty_terminal`, `url` and `serde` (no staying file uses any of them: checked by search for
`alacritty_terminal::`, `url::` and `serde::`), and its `description` is reworded to the app pane
crate (the pane source seam, pane status, prompt chrome, themes, file drops).

- `license = "MIT"`, `version = "0.1.0"`, `edition = "2021"`, `rust-version = "1.96"` (the
  pinned toolchain in `rust-toolchain.toml` is `1.96.1`), explicit dependencies (no workspace
  inheritance), `[lints] workspace = true`.
- **Assumption:** `[lints] workspace = true` resolves when cargo checks out the repo for a git
  dependency, because the crate is still a member of this workspace; cargo also caps lints for
  non-path dependencies, so the workspace's `deny` levels never fail a consumer's build. The
  `file://` git build under "Proof it builds from outside" checks this before the pull request.
- **Decision:** `publish = false` and `readme = "README.md"`. Reason: the crate depends on
  `keitora-probe-counters` by path only (that crate is `publish = false`), so crates.io would
  refuse it anyway; the flag says so up front.
- **Decision:** every Keitora crate that depends on `keitora-term` uses the default features, with
  no `default-features = false`, and the crates that use `herdr` items (`keitora-live`,
  `keitora-harness`, `keitora-fake-agents`: `PipePort`, paste chunks, the protocol version) also
  write `features = ["herdr"]`, so the need is visible on the dependency line. Cargo's feature
  unification turns `herdr` on in every workspace build either way.
- The exact alacritty pin stays, because the model relies on that version's grid behaviour. The
  README says so; a consumer on another alacritty version builds a second copy.
- The root `[patch.crates-io]` (vendored GPUI) does not reach consumers, and `keitora-term` needs
  none of it. `.cargo/config.toml` holds only a `lint` alias; nothing there is relied on.
- `crates/keitora-term/README.md` has these sections, in this order: what the crate is; the
  dependency line (`keitora-term = { git = "<repository URL>", tag = "term-v0.1.0" }`, the URL
  left as a placeholder in the file until the repository's public URL is filled in at the tag);
  the `herdr` and `tracy` features and what `--no-default-features` leaves; the module list above
  in one line each; the minimum Rust version (`1.96`); the exact alacritty pin and why; the herdr
  `PROTOCOL_VERSION` per crate version (`0.1.0` is protocol 22); how to cut a release (bump
  `version` in the pull request that changes the API, tag `term-vX.Y.Z` on `main` after the merge).
- The root `Cargo.lock` changes (the package `keitora-stream` becomes `keitora-term`, with its new
  dependency set). CI builds with `--locked`, so the regenerated `Cargo.lock` is part of the
  change; regenerate it with the first `cargo check -p keitora-term`.

### Downstream changes

Exact files are in Appendix F; the totals are these.

- 76 import lines across 27 files move to `keitora_term::…` (73 code lines and 3 doc-comment
  lines that name a path): `keitora-app` 12 files and 41 lines, `keitora-live` 6 files and 18
  lines, `keitora-surfaces` 2 files and 3 lines, tools 7 files and 14 lines. 18 of the lines are
  today's `keitora_stream` lines. One more file, `keitora-app/src/state_file.rs`, moves its
  archive-setting import to `keitora_terminal::archive_setting`. Imports of `opener` and
  `file_validation` split, since `OpenerKind` and `validate_target` stay.
- Tools that change: `keitora-harness` (4 files: `src/drive.rs`, `src/isolated/session.rs`,
  `src/session_smoke.rs`, `tests/stream_contract.rs`), `keitora-fake-agents` (2 files:
  `src/main.rs`, `tests/real_server.rs`), `keitora-probe` (`src/typing.rs`). `keitora-test-home`
  only has comments: `Cargo.toml:9` names `keitora-stream` and becomes `keitora-term`;
  `src/rails.rs:112` names `keitora_terminal`, which stays, so it does not change.
- Manifests (Appendix G has the exact lines): the root `members` list gains `crates/keitora-term`
  and loses `crates/keitora-stream`; `keitora-app` (with its `tracy` feature), `keitora-live`,
  `keitora-surfaces`, `keitora-fake-agents`, `keitora-harness` and `keitora-probe` switch their
  dependency.
- Docs: `CONTRIBUTING.md:29`, `docs/architecture.md` (`:26-28`, `:57`, `:60`, `:178-179`),
  `docs/build-plan.md:268-269`, `tools/keitora-perf/README.md:400` and `:402` (the zone table,
  `keitora-stream` becomes `keitora-term`). Documents under `plans/` and `docs/history/` are
  history and stay. The wording to put in is in Appendix H.
- **Decision:** no re-export shim in `keitora-terminal`. Every import names its real crate, so the
  boundary is visible.

### CI

PRs run Linux only (`ci.yml`, the `rust-linux` job behind the required `rust` check); Windows and
macOS run on demand in `native-tests.yml`. The workspace jobs build `keitora-term` with `herdr` on
(its dependents ask for it), so none of them builds it without the feature. That is the gap the
new job closes.

**Decision:** `ci.yml` gains this job, between `rust-linux` and `rust`. It needs no Linux
prerequisites (`keitora-term` links no system library) and no nextest.

```yaml
  # keitora-term is a public crate: it must build and test on its own, without its default
  # features. The workspace jobs build it with `herdr` on, because keitora-live, keitora-harness and
  # keitora-fake-agents ask for it. The herdr pipe client has Windows-only code, so a Windows target
  # check type-checks it from Linux.
  rust-term:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: rustup toolchain install
      - run: rustup target add x86_64-pc-windows-msvc
      - uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2.9.3
        with:
          save-if: ${{ github.ref == 'refs/heads/main' }}
      - run: cargo clippy -p keitora-term --no-default-features --all-targets --locked -- -D warnings
      - run: cargo test -p keitora-term --no-default-features --locked
      - run: cargo check -p keitora-term --lib --target x86_64-pc-windows-msvc --locked
      - run: cargo check -p keitora-term --lib --target x86_64-pc-windows-msvc --no-default-features --locked
```

The two `--target` checks type-check the Windows-only pipe code (`pipe/windows.rs`) from Linux, with
and without `herdr`. `scripts/ci-local.ps1` mirrors them. The stream threads are named
`keitora-term-writer`, `keitora-term-reader` and `keitora-term-pipe`; nothing in the repo matches
threads by name.

The clippy line is in the job because the workspace clippy run unifies features, so feature-gated
code is never linted with `herdr` off. `cargo test -p` also runs the doctests. The default-feature build and test are not repeated here: the
workspace jobs already cover them, because `keitora-live` enables `herdr`.

**Decision:** the `rust` aggregate job changes in these places only. Its `if: always()` already
covers every `needs` entry and does not change.
- `needs: [fmt, rust-linux, scripts]` becomes `needs: [fmt, rust-linux, rust-term, scripts]`.
- The step name becomes `Require fmt, the scripts, the Linux suite and the term crate`.
- `env` gains `RUST_TERM_RESULT: ${{ needs.rust-term.result }}`, between `RUST_LINUX_RESULT`
  and `SCRIPTS_RESULT`.
- The `echo` line becomes `echo "fmt: $FMT_RESULT, rust-linux: $RUST_LINUX_RESULT, rust-term:
  $RUST_TERM_RESULT, scripts: $SCRIPTS_RESULT"` and the test line gains
  `&& [ "$RUST_TERM_RESULT" = success ]` before the `SCRIPTS_RESULT` clause.

**Decision:** `native-tests.yml` gets no `keitora-term` step. The Windows-specific code is behind
`herdr`, and the job's workspace test already runs it with the feature on. `macos` gets none
either: `pipe/unix` is covered by the Linux job.

**Decision:** `scripts/ci-local.ps1` gains four rows in its `$steps` list, one per `cargo` line of
`rust-term` (`File = $ci; Job = 'rust-term'; Kind = 'cmd'; Cmd = '<the line>'`).
**Assumption:** that script already disagrees with `ci.yml` (it names a job `rust-os`, which
`ci.yml` no longer has, so its drift guard already refuses to run). Repairing the old rows is out
of scope.

### Proof it builds from outside

A path dependency would still read the Keitora workspace, so the proof uses git URLs.

- Before the pull request, a scratch crate in a temporary folder outside the repo (not committed)
  depends on `keitora-term` with `git = "file:///<local clone>"` at the branch head, and builds
  with and without default features (`default-features = false`). This exercises
  `[lints] workspace = true` and the path dependency on `keitora-probe-counters` as a consumer sees
  them.
- After the merge and the tag, the same scratch crate depends on the pushed tag by its GitHub URL
  and builds. That check is the last line of Done.

## Order of work

The seams change code; the move is mechanical. They land in that order, so each commit builds and
its tests pass.

1. Seams inside `keitora-terminal` and `keitora-stream`, before anything moves: the copy filter
   (`copy_text_with`), the opener split's first half (`OpenError` moves into
   `opener.rs` and `file_validation` imports it from there; step 2 then splits `opener.rs` as
   Appendix D says), the archive setting move to `archive_setting`, the wire
   split, the `herdr` feature and the paste chunking move (`MARKERS_LEN` to `pub`).
2. Create `keitora-term` and move the files, tests and fixtures (Appendix A); update manifests and
   imports (Appendices F, G).
3. Docs, README, CI jobs, the outside build check.

## Dependencies

- None on other open work. `keitora-herdr`'s protocol is unchanged.

## Risks

- **Conflicts with branches in flight.** Checked: the worktree branches for rail-before-activity,
  post-cutover architecture and GPUI health touch neither crate. The concurrent-resume branch
  touches `keitora-probe-counters`, which this work leaves alone. Old local branches with
  changes under these crates are merged history. Recheck just before the move.
- **Hidden app policy in the general modules.** Handled by the neutral wording above; any piece
  found to be app policy during the move goes to `keitora-terminal`.
- **A consumer's git checkout is the whole repo**, vendored GPUI included. That is slow the first
  time, but it works. Moving the crate to its own repo is out of scope.
- **Consumers on an older toolchain.** `rust-version = "1.96"` makes the failure explicit.

## Open questions

None.

## Appendix: file lists

### A. Files that move

Old paths are relative to `crates/`. New paths are relative to `crates/keitora-term/`.

| Old path | New path |
|---|---|
| `keitora-stream/src/lib.rs` | `src/stream/mod.rs` |
| `keitora-stream/src/mem.rs` | `src/stream/mem.rs` |
| `keitora-stream/src/port.rs` | `src/stream/port.rs` |
| `keitora-stream/src/replay.rs` | `src/stream/replay.rs` |
| `keitora-stream/src/stream.rs` | `src/stream/byte_stream.rs` |
| `keitora-stream/src/wire.rs` (always-on half) | `src/stream/wire.rs` |
| `keitora-stream/src/wire.rs` (codec half) | `src/stream/wire/codec.rs` |
| `keitora-stream/src/wire/fixtures.rs` | `src/stream/wire/codec/fixtures.rs` |
| `keitora-stream/src/pipe.rs` | `src/stream/pipe.rs` |
| `keitora-stream/src/pipe/tests.rs` | `src/stream/pipe/tests.rs` |
| `keitora-stream/src/pipe/unix.rs` | `src/stream/pipe/unix.rs` |
| `keitora-stream/src/pipe/windows.rs` | `src/stream/pipe/windows.rs` |
| `keitora-stream/src/pipe/windows/write.rs` | `src/stream/pipe/windows/write.rs` |
| (new, from `keitora-terminal/src/paste.rs`) | `src/stream/herdr_paste.rs` |
| `keitora-stream/tests/common/mod.rs` | `tests/term/common/mod.rs` |
| `keitora-stream/tests/common/rng.rs` | `tests/term/common/rng.rs` |
| `keitora-stream/tests/end_reasons.rs` | `tests/term/end_reasons.rs` |
| `keitora-stream/tests/fault_mix.rs` | `tests/term/fault_mix.rs` |
| `keitora-stream/tests/replay.rs` | `tests/term/replay.rs` |
| `keitora-stream/tests/stream_rules.rs` | `tests/term/stream_rules.rs` |
| `keitora-stream/tests/fixtures/sample.kstream` | `tests/term/fixtures/sample.kstream` |
| `keitora-terminal/tests/history_archive.rs` | `tests/term/history_archive.rs` |
| `keitora-terminal/tests/no_replies.rs` | `tests/term/no_replies.rs` |
| `keitora-terminal/tests/scrollback_memory.rs` | `tests/scrollback_memory.rs` (its own binary; see Tests) |
| (new) | `tests/term/main.rs` |
| `keitora-terminal/src/archive.rs` (minus the setting) | `src/archive.rs` |
| `keitora-terminal/src/buffer_text.rs` | `src/buffer_text.rs` |
| `keitora-terminal/src/cursor_hold.rs` | `src/cursor_hold.rs` |
| `keitora-terminal/src/history_search.rs` | `src/history_search.rs` |
| `keitora-terminal/src/keys.rs` | `src/keys.rs` |
| `keitora-terminal/src/model.rs` | `src/model.rs` |
| `keitora-terminal/src/paste.rs` (minus the chunking) | `src/paste.rs` |
| `keitora-terminal/src/render.rs` | `src/render.rs` |
| `keitora-terminal/src/rows.rs` | `src/rows.rs` |
| `keitora-terminal/src/selection.rs` | `src/selection.rs` |
| `keitora-terminal/src/selection/tests.rs` (minus the prompt-chrome test) | `src/selection/tests.rs` |
| `keitora-terminal/src/selection_text.rs` | `src/selection_text.rs` |
| `keitora-terminal/src/term_fit.rs` | `src/term_fit.rs` |
| `keitora-terminal/src/terminal_links.rs` | `src/links.rs` |
| `keitora-terminal/src/terminal_links/tests.rs` | `src/links/tests.rs` |
| `keitora-terminal/src/opener.rs` (the `Opener`, `Opened`, `RecordingOpener` items and test) plus `OpenError` from `file_validation.rs` | `src/links/opener.rs` |
| `keitora-terminal/src/wheel.rs` | `src/wheel.rs` |
| (new) | `src/lib.rs`, `README.md`, `Cargo.toml` |

`keitora-stream/Cargo.toml` is deleted with the rest of `crates/keitora-stream/`. The files that
stay in `keitora-terminal/src/` are: `attach_errors.rs`, `clip_image.rs`, `clipboard_keys.rs`,
`file_drop.rs`, `file_validation.rs`, `font_size.rs`, `herdr.rs`, `lib.rs`, `opener.rs`
(`OpenerKind` only), `pane_keys.rs`, `pane_status.rs`, `prompt_chrome.rs`, `ready_gate.rs`,
`source/lru.rs`, `source/mock.rs`, `source/mod.rs`, `temp.rs`, `terminal_paste.rs`, `text.rs`,
`themes.rs`, and the new `archive_setting.rs` (21 files). `tests/posix_quoting.rs` stays.

`src/links.rs` declares `mod opener;` and `pub use opener::{OpenError, Opened, Opener,
RecordingOpener};`, and `#[cfg(test)] mod tests;` as `terminal_links.rs` does today.

### B. `wire.rs` split

Always on, stays in `stream/wire.rs` (line numbers in `keitora-stream/src/wire.rs`):

| Items | Lines |
|---|---|
| module doc (reword: the decoded payloads; the mirror is in `codec`), `use serde::{Deserialize, Serialize};` | `1-12` |
| `HISTORY_ROWS_MAX`, `HISTORY_CHUNK_ROWS_MAX` | `23-27` |
| `Snapshot` (`:34`), `SnapshotReason` (`:44`), `SnapshotPayload` (`:53`), `impl Snapshot` with `ansi` and `state` (`:59-73`), `StateRecord` (`:77`), `StreamEvent` (`:114`), `HistoryChunk` (`:132`), `WireEndReason` (`:144`) | `29-151` |

Behind `herdr`, moves to `stream/wire/codec.rs`:

| Items | Lines |
|---|---|
| `use crate::port::ClientMsg;` (becomes `crate::stream::port::ClientMsg`) | `14` |
| `PROTOCOL_VERSION`, `MAX_FRAME_SIZE` | `16-21` |
| `RenderEncoding` | `153-159` |
| `TAG_INPUT`, `TAG_RESIZE`, `TAG_DETACH`, `TAG_STREAM_HELLO`, `TAG_SNAPSHOT_REQUEST`, `TAG_HISTORY_REQUEST` | `163-168` |
| `StreamHello`, `RawBytes` (with its `Serialize` impl), `InputBody`, `ResizeBody`, `SnapshotRequestBody`, `HistoryRequestBody` | `170-216` |
| `config`, `encode_frame`, `encode_hello_frame`, `encode_client_frame` | `218-281` |
| test-only `encode_hello`, `encode_client`, `frame` | `283-301` |
| `TAG_WELCOME`, `TAG_SERVER_SHUTDOWN`, `TAG_STREAM_SNAPSHOT`, `TAG_STREAM_BYTES`, `TAG_STREAM_EVENT`, `TAG_STREAM_ENDED`, `TAG_STREAM_HISTORY_CHUNK` | `305-311` |
| `ServerFrame` | `315-342` |
| `WelcomeBody`, `ShutdownBody`, `BytesBody`, `EventBody`, `EndedBody`, `body`, `decode_server` | `343-428` |
| `#[cfg(test)] pub(crate) mod fixtures;` (declared in `codec.rs`) and the `tests` module (`use super::fixtures::*; use super::*;` and `use crate::Size;` becomes `use crate::stream::Size;`) | `430-675` |

In `codec.rs` the payload types are named through `super::` (`use super::{HistoryChunk, Snapshot,
StreamEvent, WireEndReason};`). The codec items stay `pub(crate)`. `pipe.rs` imports from
`super::wire::codec::{RenderEncoding, ServerFrame, StreamHello, MAX_FRAME_SIZE, PROTOCOL_VERSION,
decode_server, encode_hello_frame, encode_client_frame}` and from `super::wire::{self,
WireEndReason, HISTORY_ROWS_MAX}` as needed (`pipe.rs:28-30`). `pipe/tests.rs:7` imports
`crate::stream::wire::codec::fixtures::*`, and its uses of `wire::frame` and
`wire::encode_client_frame` (`:148`, `:311`, `:467`, `:654`, `:768`, `:840`, `:842`) become
`wire::codec::…` or a `use` of the codec module.

### C. `paste.rs` split

Stays in `paste` (always on): `BRACKET_START` (`:13`), `BRACKET_END` (`:15`), `MARKERS_LEN`
(`:17`, now `pub`), `PASTE_LIMIT` (`:22`), `PasteTooLarge` and its impls (`:25-37`),
`sanitize` (`:43`), `bracketed_len` (`:64`), `bracketed` (`:69`), `paste_block` (`:79`),
`paste_input` (`:93`), and the tests at `:216-348` (`paste_input_brackets_only_in_bracketed_mode…`
through `paste_block_accepts_exactly_the_limit_and_refuses_one_more`, plus the helpers
`has_marker` and `sanitize_by_repeat`).

Moves to `stream::herdr_paste` (`stream/herdr_paste.rs`, behind `herdr`):

| Item | Lines in `paste.rs` |
|---|---|
| `PASTE_CHUNK_MAX` | `106-109` |
| `PASTE_TEXT_MAX` | `115-116` |
| `ChunkRefusal`, its `Display` and `Error` impls | `117-146` |
| `paste_chunks` | `148-198` |
| `is_paste_chunk` | `200-213` |
| tests: helper `joined` and `a_short_text_is_one_bracketed_chunk`, `a_long_text_splits_into_valid_chunks_that_join_to_one_block`, `no_chunk_after_the_first_starts_with_a_dash`, `a_dash_run_longer_than_a_chunk_is_refused`, `bad_texts_are_refused_and_never_altered`, `a_chunk_is_markers_at_its_ends_and_plain_text_between` | `350-441` |

The moved tests keep their `#[cfg(test)] mod tests` in `herdr_paste.rs`, with
`use crate::paste::{…}` for what they read (`BRACKET_START`, `BRACKET_END`, `paste_block` and
whatever else the compiler names).

### D. The `opener` and `file_validation` split

| Item | From | To |
|---|---|---|
| `OpenError` (enum `:14-20`, `is_unavailable` `:22-26`, `Display` `:28-35`, `Error` impl `:37`, doc at `:13`) | `file_validation.rs:13-37` | `links/opener.rs` |
| `use std::fmt;` (`file_validation.rs:8`) | `file_validation.rs` | removed (only `OpenError`'s `Display` used it); `file_validation.rs` gains `use keitora_term::links::OpenError;` |
| `fn refused` (`file_validation.rs:39`) | stays in `file_validation.rs` | |
| `Opener` trait (`opener.rs:13-19`) | `opener.rs` | `links/opener.rs` |
| `Opened` (`opener.rs:30-35`) | `opener.rs` | `links/opener.rs` |
| `RecordingOpener` (struct `:37-44`, private `lock` `:46-48`, `impl` `:50-69`, `impl Opener` `:71-81`) | `opener.rs` | `links/opener.rs` |
| the test `the_recording_opener_records_in_order_and_plays_scripted_failures_once` (`opener.rs:83-109`) | `opener.rs` | `links/opener.rs` |
| the `use std::collections::VecDeque; use std::sync::Mutex;` lines (`opener.rs:8-9`) | `opener.rs` | `links/opener.rs` |
| `pub use crate::file_validation::OpenError;` (`opener.rs:11`) | `opener.rs` | removed |
| `OpenerKind` (`opener.rs:21-28`) | stays in `opener.rs` | |
| module doc of `opener.rs` (`:1-6`) | reworded: "Which opener a run gets"; it names `keitora_term::links::Opener` | |

`terminal_links.rs:27-28` (`use crate::file_validation::OpenError; use crate::opener::Opener;`)
becomes `use self::opener::{OpenError, Opener};` in `links.rs`. `links/tests.rs:12`
(`use crate::opener::{Opened, RecordingOpener};`) becomes `use super::opener::{Opened,
RecordingOpener};`. `OpenError`, `Opener`, `Opened` and `RecordingOpener` have no other users
inside `keitora-terminal`.

### E. Edits inside the crates' own files

**Archive setting** (`archive.rs`): lines `33-56` (`SNAPSHOT_HISTORY_ROWS_DEFAULT` with its doc,
`SNAPSHOT_HISTORY_ROWS_KEY`, `snapshot_history_rows_from_stored`) and the test
`the_setting_is_clamped_and_defaults_when_unusable` (`:315-330`) move to
`keitora-terminal/src/archive_setting.rs`, which imports `keitora_term::stream::HISTORY_ROWS_MAX`.
`archive.rs:30` keeps only `HistoryChunk` (`use crate::stream::HistoryChunk;`). Nothing else in
`archive.rs` uses `serde_json`.

**Moved `keitora-terminal` files** that name `keitora_stream` (each becomes `crate::stream::…`):
`archive.rs:30`, `buffer_text.rs:152`, `history_search.rs:318`, `model.rs:58` and `:1028`,
`rows.rs:273`, `:422` and `:424`, `selection/tests.rs:7`.

**Moved `keitora-terminal` files** that name a module that is renamed: `terminal_links.rs` is
`links.rs` (its `crate::opener::`, `crate::file_validation::` lines per Appendix D);
`links/tests.rs:12` per Appendix D. All other `crate::` paths between moved modules stay.

**`selection.rs`**: the import at `:22` is removed; `copy_text` (`:494`) gains the `filter`
parameter and `:522` becomes `Some(filter(&text, eol))`; the doc at `:490-492` says the text is
run through `filter` instead of "with prompt chrome stripped"; `copy_text` calls `copy_text_with` with a filter that returns the text.
The calls that were given `unfiltered` return to plain `copy_text`, and the pane's calls filter:

| File | Lines | Argument added |
|---|---|---|
| `keitora-term/src/selection/tests.rs` | `:63` (the `copy` helper), `:95`, `:114`, `:259`, `:276`, `:286`, `:302` | none (plain `copy_text`) |
| `keitora-term/src/model.rs` | `:1961` | none (plain `copy_text`) |
| `keitora-term/tests/term/history_archive.rs` | `:115`, `:130`, `:152` | none (plain `copy_text`) |
| `keitora-app/src/focus/pane/pointer.rs` | `:174` (`selection_text`), `:348` (`copy_selection`) | one private pane helper calling `copy_text_with` with `strip_prompt_chrome` (new import); both sites call it |

The test `selection/tests.rs:143-151` (`copy_strips_the_prompt_chrome_a_selection_takes_along`) is
removed there and added to `keitora-terminal/src/prompt_chrome.rs`'s `mod tests` (`:189`), as
decided above.

**Staying `keitora-terminal` files** that name a moving module or `keitora_stream`:

| File | Lines | Edit |
|---|---|---|
| `lib.rs` | module list, docs `:1-17` | remove the 14 moved `pub mod` lines (`archive`, `buffer_text`, `cursor_hold`, `history_search`, `keys`, `model`, `paste`, `render`, `rows`, `selection`, `selection_text`, `term_fit`, `terminal_links`, `wheel`), add `pub mod archive_setting;`, reword the doc to the pane crate that builds on `keitora-term` (it links `keitora_term` and names `opener::OpenerKind`); the `no_processes` threshold per Tests |
| `pane_keys.rs` | `:4` (doc), `:7`, `:8` | `crate::wheel`, `crate::term_fit` become `keitora_term::wheel`, `keitora_term::term_fit` |
| `pane_status.rs` | `:163`, `:164`, `:193` | `keitora_stream::EndReason` becomes `keitora_term::stream::EndReason` |
| `ready_gate.rs` | `:17`, `:118` | `crate::model::TermModel` becomes `keitora_term::model::TermModel`; `keitora_stream::Screen` becomes `keitora_term::stream::Screen` |
| `source/mod.rs` | `:11` (doc), `:28`, `:43` | `keitora_stream::{PaneId, StreamPort}`, `keitora_stream::Size as PaneSize` and the `ByteStream` doc link become `keitora_term::stream::…` |
| `source/mock.rs` | `:8` (doc), `:28`, `:35`, `:623`, `:676` (doc), `:698` (doc), `:882`, `:884`, `:1101`, `:1469` | `keitora_stream::…` becomes `keitora_term::stream::…` (`:8`, `:28`, `:623`, `:676`, `:884`); `crate::paste::{BRACKET_END, BRACKET_START}`, `crate::model`, `crate::rows::RowReader`, `crate::history_search` become `keitora_term::…` |
| `terminal_paste.rs` | `:5` (doc), `:8`, `:225`, `:226` | `crate::paste` becomes `keitora_term::paste` |
| `themes.rs` | `:8`, `:302`, `:303` | `crate::model::{Rgb, Palette}` becomes `keitora_term::model::{Rgb, Palette}` |
| `file_validation.rs` | `:8`, `:13-37` | per Appendix D |
| `opener.rs` | whole file | per Appendix D |

**Moved stream files**: every `crate::` line gains `stream::` (`crate::lock` becomes
`crate::stream::lock`, and so on):

`mem.rs:12`, `:13`, `:17`; `port.rs:8`, `:9`; `replay.rs:18`, `:19`, `:20`; `byte_stream.rs:12`,
`:13`, `:16`, `:17`, `:18`, `:1233`, `:1324`, `:1348`; `pipe.rs:27`, `:28`, `:32`;
`pipe/tests.rs:7` (to `crate::stream::wire::codec::fixtures::*`), `:8`, `:883`, `:888`;
`pipe/unix.rs:54`; `pipe/windows.rs:25` (`super::pipe_name`, unchanged), `:26`;
`pipe/windows/write.rs:45` (`super::closed_error`, unchanged), `:46`, `:58`
(`pub(in crate::pipe)` becomes `pub(in crate::stream::pipe)`); `wire.rs:14` (moves to the codec),
`:437`.

In `stream/mod.rs`, `mod stream;` becomes `mod byte_stream;` and `pub use stream::ByteStream;`
becomes `pub use byte_stream::ByteStream;`; the `mod wire;`, `mod port;`, `mod mem;`, `mod replay;`
lines stay; `mod pipe;` and the `pub use pipe::{…}` line, and `pub mod herdr_paste;`, gain
`#[cfg(feature = "herdr")]`.

**Moved test files** (`keitora_stream::` becomes `keitora_term::stream::`; `keitora_terminal::<moving
module>` becomes `keitora_term::<module>`): `end_reasons.rs:7`; `fault_mix.rs:12`, `:103`;
`replay.rs:8`; `stream_rules.rs:11`, `:556`, `:681`, `:1112`; `common/mod.rs:11`, `:179`;
`history_archive.rs:10-13`, `:67`; `no_replies.rs:11`, `:12`; `scrollback_memory.rs:11-16`. In
`end_reasons.rs:4`, `fault_mix.rs:5`, `replay.rs:3` and `stream_rules.rs:5` replace `mod common;`
by `use crate::common;`. Reword the comment at `common/rng.rs:1-2` (the stream crate no longer
needs a copy to avoid depending on the terminal crate; keep the generator as it is).

### F. Downstream import edits

Rules: `keitora_stream::X` becomes `keitora_term::stream::X`; `keitora_terminal::{model, archive
(not the setting), cursor_hold, render, keys, wheel, term_fit, paste, rows, buffer_text, selection,
selection_text, history_search}::X` becomes `keitora_term::<same module>::X`;
`keitora_terminal::terminal_links::X` becomes `keitora_term::links::X`;
`keitora_terminal::opener::{Opener, RecordingOpener, Opened}` and
`keitora_terminal::file_validation::OpenError` become `keitora_term::links::{…}`; the paste
chunking items (`PASTE_CHUNK_MAX`, `PASTE_TEXT_MAX`, `ChunkRefusal`,
`paste_chunks`, `is_paste_chunk`) become `keitora_term::stream::herdr_paste::X`. Everything else
under `keitora_terminal::` (the staying modules, `OpenerKind`, `validate_target`) is unchanged.

**keitora-app** (`crates/keitora-app/src/`):

| File | Lines and modules used |
|---|---|
| `banners/mod.rs` | `:54` `opener::Opener` |
| `banners/tests.rs` | `:25` `file_validation::OpenError`; `:26` `opener::Opened` |
| `deps_ctl.rs` | `:33` `opener::Opener` |
| `focus/element.rs` | `:28` `model::{CellStyle, GridSnapshot, Rgb}`; `:29` `render::{bg_spans, mix_keys, row_text_runs, Fnv64}`; `:30` `terminal_links::LinkRange`; `:564` `terminal_links::CellPos` |
| `focus/links.rs` | `:21` `file_validation::{validate_target, OpenError}` (split: `validate_target` stays); `:22` `opener::{Opener, OpenerKind, RecordingOpener}` (`OpenerKind` stays); `:116` `opener::Opened`; `:117` `terminal_links::{activate_terminal_link, LinkReading}` |
| `focus/metrics.rs` | `:10` `render::grid_size` |
| `focus/pane.rs` | `:81` `keitora_stream::{ByteStream, EndReason, Out, Pump, SendError}`; `:87` `keys::KeyInput`; `:88` `model::{GridSnapshot, Palette, RowShift, TermModel}`; `:95` `paste::paste_input`; `:97` `render::{route_key, KeyRoute}`; `:98` `selection::SelectionModel`; `:102-104` `term_fit::{size_to_send, wheel_cell, Dims, FitStabilizer, FitStep, WheelDeltaMode}`; `:109-111` `wheel::{page_key_bytes, route_wheel, ScrollDirection, WheelMods, WheelRoute}`; `:1202` `keitora_stream::Wake` |
| `focus/pane/pointer.rs` | `:24` `selection::{pointer_at, Pointer, SelectionMode}`; `:25` `selection_text::ScreenRect`; `:26-29` `terminal_links::{activate_terminal_link, link_at_cell, links_at_row, should_activate, CellPos, DragTracker, LinkRange, LinkReading, RowLink}`; `:178` `selection::SelectionModel`; plus the two `copy_text` calls (Appendix E) |
| `focus/pane/search.rs` | `:34-37` `history_search::{find_in_lines, reanchor_index, step_index, target_offset, Match, SearchError, SearchFlags, SearchLines}`; `:38` `selection::SelPoint` |
| `focus/probe.rs` | `:14` `model::TermModel` |
| `focus/tests/pane_overlays.rs` | `:19` `model::TermModel` |
| `focus/tests.rs` | `:1455` `paste::paste_block`; `:1636`, `:1720` `paste::PASTE_LIMIT`; `:2050`, `:2233` `model::TermModel`; `:2185` `cursor_hold::MAX_HOLD`; `:2681` `buffer_text::buffer_row_text`; `:2765` `selection::SelectionMode`; `:2934`, `:3009`, `:3103` `opener::Opened` (`:2956`'s `OpenerKind` stays) |
| `state_file.rs` | `:20` `archive::{snapshot_history_rows_from_stored, SNAPSHOT_HISTORY_ROWS_KEY}` becomes `keitora_terminal::archive_setting::{…}` (not `keitora_term`) |

**keitora-live** (`crates/keitora-live/src/`):

| File | Lines and modules used |
|---|---|
| `flows/drive_serve.rs` | `:202` `paste::paste_chunks`; `:631` `paste::PASTE_TEXT_MAX` (both to `stream::herdr_paste`) |
| `real/exec.rs` | `:228` `keitora_stream::StreamPort` |
| `server/lifecycle.rs` | `:57` `keitora_stream::{PipePort, StreamPort}`; `:714` (doc) `paste::is_paste_chunk`; `:774` `paste::is_paste_chunk`; `:2362` (doc) `paste::paste_chunks`; `:2380` (doc) and `:2388` `paste::PASTE_TEXT_MAX` (all to `stream::herdr_paste`) |
| `server/lifecycle/tests.rs` | `:863`, `:864`, `:1390`, `:1391` `paste::{BRACKET_START, BRACKET_END}` (to `keitora_term::paste`); `:908` `paste::PASTE_CHUNK_MAX` and `:1380` `paste::PASTE_TEXT_MAX` (to `stream::herdr_paste`); `:1593` `keitora_stream::{LinkError, PaneId, Size}` |
| `server/scratch_source.rs` | `:42` `keitora_stream::{Link, LinkError, PaneId, Size, StreamPort}` |
| `server/scratch_source/tests.rs` | `:13` `keitora_stream::MemServer` |

**keitora-surfaces** (`crates/keitora-surfaces/src/`): `pane_source.rs:35` `keitora_stream::{PaneId,
StreamPort}` and `:449` `keitora_stream::{Link, LinkError, Size}`; `pane_source_tests.rs:4`
`keitora_stream::{Link, LinkError, Size}`.

**Tools:**

| File | Lines and modules used |
|---|---|
| `tools/keitora-fake-agents/src/main.rs` | `:1481`, `:1482` `paste::{BRACKET_START, BRACKET_END}` |
| `tools/keitora-fake-agents/tests/real_server.rs` | `:26` `keitora_stream::{ByteStream, Out, PaneId, Pump, Size}`; `:27` `model::TermModel`; `:612`, `:655` `keitora_stream::EndReason`; `:693`, `:694` `keitora_stream::{StreamPort, PipePort}` |
| `tools/keitora-harness/src/drive.rs` | `:56` `wheel::ScrollDirection` |
| `tools/keitora-harness/src/isolated/session.rs` | `:356` `keitora_stream::{StreamPort, PipePort}` |
| `tools/keitora-harness/src/session_smoke.rs` | `:617` `model::TermModel` |
| `tools/keitora-harness/tests/stream_contract.rs` | `:23-26` `keitora_stream::{derive_client_socket, ByteStream, EndReason, HistoryChunk, LinkError, MemServer, Out, PaneId, PipePort, Pump, Screen, Size, Snapshot, StreamEvent, StreamPort}` |
| `tools/keitora-probe/src/typing.rs` | `:13` `model::TermModel`; `:660` `keitora_stream::Screen` |

No other file in `crates/` or `tools/` names a moving module. `keitora-core`, `keitora-cli`,
`keitora-demo`, `keitora-tasks`, `keitora-updater`, `keitora-perf`, `keitora-bundle` and
`keitora-loadgen` do not depend on either crate. The untracked `src-tauri/` folder is not part of
the workspace and is not touched.

### G. Manifest edits

| File | Edit |
|---|---|
| `Cargo.toml` | `members`: replace `"crates/keitora-stream",` (`:10`) with `"crates/keitora-term",` |
| `crates/keitora-app/Cargo.toml` | `:18` `tracy = ["keitora-probe-counters/tracy", "keitora-stream/tracy"]` becomes `tracy = ["keitora-probe-counters/tracy", "keitora-term/tracy"]`; `:56-57` the comment "The byte stream a terminal pane is fed by." stays and `keitora-stream = { path = "../keitora-stream" }` becomes `keitora-term = { path = "../keitora-term" }` (`[dependencies]`); `keitora-terminal` (`:45`) stays |
| `crates/keitora-live/Cargo.toml` | `:33` `keitora-stream = { path = "../keitora-stream" }` becomes `keitora-term = { path = "../keitora-term" }` (`[dependencies]`); `keitora-terminal` (`:24`) stays |
| `crates/keitora-surfaces/Cargo.toml` | `:14` `keitora-stream = { path = "../keitora-stream" }` becomes `keitora-term = { path = "../keitora-term" }` (`[dependencies]`); `keitora-terminal` (`:13`) stays |
| `tools/keitora-fake-agents/Cargo.toml` | `:42` `keitora-stream = { path = "../../crates/keitora-stream" }` becomes `keitora-term = { path = "../../crates/keitora-term" }` (`[dev-dependencies]`); `keitora-terminal` (`:38`) stays |
| `tools/keitora-harness/Cargo.toml` | `:30` `keitora-stream = { path = "../../crates/keitora-stream" }` becomes `keitora-term = { path = "../../crates/keitora-term" }` (`[dependencies]`); `keitora-terminal` (`:24`) stays; its `tracy` (`:21`) is unchanged |
| `tools/keitora-probe/Cargo.toml` | add `keitora-term = { path = "../../crates/keitora-term" }` to `[dependencies]` (it needs `model::TermModel` in `src`); delete `keitora-stream` (`:28`) from `[dev-dependencies]` (`keitora-term` now covers its test's `Screen`); `keitora-terminal` (`:10`) stays for `text::strip_verbatim` |
| `tools/keitora-test-home/Cargo.toml` | comment at `:9` names `keitora-term` where it named `keitora-stream` |
| `crates/keitora-terminal/Cargo.toml` | per Manifest above |
| `crates/keitora-stream/` | deleted |

### H. Doc edits

| File | Edit |
|---|---|
| `CONTRIBUTING.md:29` | "`crates/keitora-terminal` and `crates/keitora-stream` draw panes from keitora-herdr's byte stream." becomes "`crates/keitora-term` is the general terminal crate: the terminal model, keitora-herdr's byte-stream client, keys, selection and links. `crates/keitora-terminal` is the app's pane crate on top of it." |
| `docs/architecture.md:26-28` | the `keitora-terminal/` entry says "the pane source seam, pane status, prompt chrome, themes, file drops (no process spawning)"; the `keitora-stream/` entry becomes `keitora-term/       the terminal model, the keitora-herdr byte-stream client, keys, paste, selection, links (tagged term-vX.Y.Z)` |
| `docs/architecture.md:57` | `keitora-stream` becomes `keitora-term` in the `keitora-live` line |
| `docs/architecture.md:60` | `keitora-stream` becomes `keitora-term` in the `keitora-surfaces` line; add a line: "`keitora-terminal` → `keitora-term`. `keitora-term` → `keitora-probe-counters` only." |
| `docs/architecture.md:178-179` | "`keitora-stream` reads the Pane's Byte stream and Snapshot, and `keitora-terminal` keeps the terminal model the views render" becomes "`keitora-term` reads the Pane's Byte stream and Snapshot and keeps the terminal model the views render; `keitora-terminal` is the pane crate on top of it" |
| `docs/build-plan.md:268-269` | same two entries as `docs/architecture.md:26-28`, shorter |
| `tools/keitora-perf/README.md:400`, `:402` | `keitora-stream` becomes `keitora-term` in the "Where" column |
