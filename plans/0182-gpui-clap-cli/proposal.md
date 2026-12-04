# #182: the GPUI app's command line on clap, with subcommands

Base: gpui-poc 717a692c. This is a refactor of `gpui/app/src/cli.rs` (about 2,480 lines, a hand-rolled
`parse_args`) and its callers. No behaviour changes, except where this plan says so.

## Today (research)
- `parse_args(&[String]) -> Result<Options, String>` reads about 60 flags in one loop, then applies
  about 40 cross-flag rules (`cli.rs:990-1155`, `session_smoke_rules`, `real_backend_rules`).
- Only `main.rs` and `shell/mod.rs` read `Options` (fields plus methods such as `view()`,
  `measures()` and `os_attention()`).
- **Callers that pass arguments:**
  - the perf runner's suites (`gpui/perf/src/suites.rs`, run by CI's perf smoke), which append
    `--perf-out`;
  - the NSIS installer's `--stop-managed-server` (`installer.nsi:479,605`, pinned by the bundle
    test);
  - messages and docs that name flags.
- **Callers that pass none:** the updater relaunch, the shortcuts and the single-instance hand-off.
- **There is no `--version`.** The installer doesn't need one.
- **Console attach (#168)** runs before parsing and doesn't look at the arguments. clap's
  help/version/errors reach the parent console as long as parsing stays after it.

## Design

### D1. The command tree
```
keitora-gpui [RUN]                  a plain run; no arguments = the Settings opt-in (real projects), else the demo data
keitora-gpui live [--read-only]     real projects (`--live` still works); --read-only = the old --backend real --live-home
keitora-gpui sandbox [DIR] [--terminals mock|managed] [--real-account] [RUN]
keitora-gpui screenshot <OUT> [--drag-demo|--pane-demo|--board-demo|--dialog-demo|--toast-demo|--settings-demo|--demo S:V|--diff WT --diff-demo]
                              [--pulse-pose] [--marquee-pose --marquee-lane] LOOK TERM
keitora-gpui perf startup|live|drag|board|diff|typing [kind flags] LOOK --perf-out
keitora-gpui smoke [--terminals mock|isolated-patched] [--herdr-patched-bin] [--perf-out]
keitora-gpui session-smoke (--sandbox DIR [--real-account] | --live-home --lane G/L) [--herdr-patched-bin] [--perf-out]
keitora-gpui --stop-managed-server [--herdr-patched-bin]   the installer's spelling, unchanged
keitora-gpui --version | --help     new (clap): the app's version, CARGO_PKG_VERSION
```
- **Flag groups**, flattened where they apply:
  - RUN: `--view --terminals --herdr-patched-bin --diff`, plus UPDATER and LOOK and TERM;
  - LOOK: `--scenario --theme --reduced-motion --tick-ms --expanded --hints --width --height`;
  - TERM: `--terminal-theme --font-size --present`;
  - UPDATER: `--updater --update-url --update-dry-run`.
- **The demos live on `screenshot`.** Every demo already needs a screenshot (`RunMode::Demo` can't be
  reached today), so a separate `demo` subcommand would only be an alias. `screenshot --demo S:V` is
  the demo.
- **Real backend:**
  - `--backend real` with a sandbox is the `sandbox` subcommand.
  - `--live` keeps working (`live`, with `long_flag`), and so does `--stop-managed-server`.
  - Nothing else keeps its old spelling: every other caller is in the repo and is updated.

### D2. The parse
- `Cli` (clap derive, `args_override_self`, `args_conflicts_with_subcommands`) is turned into the
  same `Options` by `into_options`.
- Then the existing cross-flag rules run unchanged, over `Options`. A rule that clap's structure now
  enforces is kept anyway, as defence in depth, unless it becomes dead code.
- `parse_args(&[String]) -> Result<Options, ParseOutcome>` stays the entry point:
  - help or version is printed and exits 0;
  - an error exits 2, as today;
  - a plain launch still checks the raw arguments being empty, for the Settings opt-in.
- `Options`, its methods, `main.rs`'s reads of it and `shell` are untouched, apart from the opted-in
  path. That path builds the live options directly, instead of re-parsing `--live`.

### D3. Callers
- **`gpui/perf/src/suites.rs` and its tests:** the new spellings (`perf startup --view …`,
  `perf typing …`, `smoke …`). `--perf-out` goes last, as today, on every measuring subcommand. This
  goes in the same commit as the parser, so CI's perf smoke never sees a mismatch.
- **Messages naming flags:** `gpui-sandbox.rs`, `launch.rs`, `focus/sandbox.rs`, `real_projects.rs`,
  `main.rs`, `perf.rs`, `screenshot.rs`.
- **Docs:** the cli/main module docs, `gpui/packaging/README.md`, `gpui/perf/README.md`,
  `gpui/dialogs.md`, `perf/herdr-patches/README.md`, the `gpui/app/Cargo.toml` feature comments, the
  `scripts/gpui-sandbox.ps1` comment and the local install guide.
- **The installer and the bundle check:** no change.

## Tests
- The 42 `cli.rs` tests are ported to the new spellings.
- Structural refusals become `parse` errors.
- Rule texts that survive keep their `contains` checks.
- **New:** `--version` and `--help` exit 0; a plain launch parses to the defaults; `--live` and
  `--stop-managed-server` keep their spellings; a repeated flag still means the last one wins.
- The perf runner's argument tests are updated.

## Commits
1. `refactor(gpui)`: parse the command line with clap subcommands. This covers the parser, the tests,
   `main.rs`, and the perf runner's suites with their tests.
2. `fix(gpui)`: name the new commands in the app's messages.
3. `docs(gpui)`: document the commands. This covers the docs, the script comment and the feature
   comments.

## Coordination
- #177 (stella) adds no flags. Its later stages touch `main.rs`'s pre-read and the managed boot through
  `Options` methods.
- #179 has not answered about flags.

## Refine (one adversarial pass) and revision
The first tree narrowed what runs accept today. The revision:

- **One shared `Common` group on every subcommand:** `--view --terminals --herdr-patched-bin --diff
  --perf-out`, plus LOOK, TERM and UPDATER. No run loses a flag it takes today: sandbox
  screenshots, `--view` on `screenshot`, live with view/diff/updater/herdr, `perf typing
  --present`, and `--diff` / `--updater` on perf and smoke. The value rules over `Options` still
  refuse the combinations they refuse today.
- **Mode-specific flags stay on their mode:**
  - `screenshot` takes the demo flags (combinable, as today) and `--sandbox DIR`;
  - `perf <kind>` takes `--all-surfaces --seconds --keys --runs --injector --load-panes`;
  - `session-smoke` takes `--sandbox --live-home --lane --real-account`. `--smoke-lane` is renamed
    `--lane`, keeping its split on the last `/`;
  - `sandbox` takes `DIR` and `--real-account`; `live` takes `--read-only`.
- **Rules.** Each is classified:
  - rules that clap's structure now makes unreachable are deleted, with their tests;
  - the rest are kept, reworded to the new spellings;
  - the live session smoke's forced updater-off stays at the end of the parse.
- **Errors.** `parse_args` returns clap's error, and `main` prints it and exits with its code (0 for
  help/version, 2 otherwise). Tests can therefore check help/version in-process.
- **Env fallbacks stay out of clap** (`KEITORA_GPUI_SANDBOX`, `KEITORA_GPUI_UPDATE_URL`), and no
  subcommand is feature-gated. A build without a feature still parses the subcommand and then refuses
  it, naming the feature, as today.
- **Help on Windows.** In PowerShell, a GUI exe's `--help` prints after the prompt (documented);
  clap's colour is off.
- **More callers:** `perf/herdr-patches/build.ps1`, `focus/*`, the perf module docs, `real.rs` and
  `lib.rs` docs, `settings/mod.rs`, `shell/mod.rs` and `console.rs` docs. `gpui/FRICTION.md` is a
  historical log and is left as it is.
- **Perf runner `--app` against an older build:** the runner speaks the new spellings, so it can't
  drive a build from before this change. Noted in `gpui/perf/README.md`.
- **`demo`:** no separate subcommand, because every demo needs a screenshot. `RunMode::Demo` stays
  unreachable, as today. Raised with the orchestrator.

## Quality pass (`/code-review high` and `/simplify`)

**Orchestrator ruling on flag groups:** no catch-all group. Each subcommand takes only the flags it
uses; LOOK, and TERM where terminals show, are the only shared groups. That narrows what some runs
accept, on purpose:
- The updater flags are only on the plain run, `live` and `sandbox`.
- `smoke`, `session-smoke` and `perf typing` take no `--view`; they always drive the focus view.
- `screenshot` shows a sandbox only with `--sandbox DIR`, not from `KEITORA_GPUI_SANDBOX`.

**Fixed:**
- **A sandbox `session-smoke` takes `--lane` again** (code review, important); only the live home
  requires one.
- **`apply` lost the arms clap can't reach** (`--backend`, `--screenshot`, the old perf flags,
  `--smoke`, `--session-smoke`, `--live`, …). Path fields are set directly instead of round-tripping
  through lossy UTF-8.
- **`--help` lists allowed values** for views, narrower terminals, `--present`, `--updater` and
  `--injector`. `scratch` stays a hidden value on the narrower terminal lists, so its "use
  isolated-patched" hint survives.
- **Refusals reworded** where they named flags the subcommand doesn't take (the patched bin, real
  terminals in the rail).
- **Stale `--smoke-lane` / `--session-smoke` names** removed.
- **Pre-existing:** a build without the perf feature now refuses `perf diff` like the other perf
  runs, instead of opening a window that never measures.

**Backlog:**
- A `RunKind` enum in place of the nine exclusive run bools, and clap `ValueEnum` /
  `value_parser!().range()` in place of `apply`'s string dispatch. About 300 lines and many
  `main.rs` readers, which #179 is rebasing; do it after #179.
- The perf runner's own hand-rolled parser on clap.
- Shared arg structs for the repeated `view` / `diff` / `herdr_patched_bin` fields. Their help
  texts differ per subcommand, so this is optional.
