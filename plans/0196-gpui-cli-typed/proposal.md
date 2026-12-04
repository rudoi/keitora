# 0196 — GPUI command line: typed values and one run kind

## Goal

Finish the clap move:
- Every flag value is parsed and checked by clap (`ValueEnum`, typed value parsers), not by
  `apply`'s per-flag string matching.
- The nine exclusive run switches become one `RunKind`.
- The perf runner (`gpui/perf`, `gpui-perf`) parses with clap too.

The result is a much smaller `gpui/app/src/cli.rs` (2,911 lines today), where clap does the
validation and refusals stay as clear as now.

## Design

### Typed values

- **Choice enums** derive `clap::ValueEnum`; the arg structs hold them directly:
  - `ViewChoice`, `UpdaterChoice`, `InjectorChoice`;
  - `PaneDemo`, `BoardDemo`, `DiffDemo`, `DialogDemo`, `ToastDemo`, `PulsePose`.

  `--help` lists their values, and clap's "invalid value … [possible values: …]" replaces each
  hand-written "unknown X (a, b or c)".
- **Terminals.** The flag differs per subcommand. Three small cli-only `ValueEnum`s map into
  `TerminalsChoice`:
  - all of them, for the plain run;
  - mock or managed, for `sandbox`;
  - mock or isolated-patched, for `smoke` and `perf typing`.

  A hidden `scratch` value on the plain, smoke and typing lists keeps the "use
  isolated-patched" refusal.
- **`--settings-demo`** gets a `ValueEnum` (general, providers, daemon, health, deps) that maps
  to the section and scroll.
- **Names from a table** use `PossibleValuesParser` over the table, so help lists them:
  - `--scenario` (`SCENARIOS`);
  - `--theme` (theme modes);
  - `--terminal-theme` (`THEMES` keys);
  - `--present` (eager/vsync).

  Each is mapped to its type once.
- **Numbers** use one generic `ranged(lo, hi)` parser, closure-typed, so the field is the
  number itself. Its error keeps today's "wants LO to HI" wording:
  - `--font-size`, `--width`, `--height`, `--seconds`, `--marquee-pose` (finite floats);
  - `--keys`, `--runs`, `--load-panes`.

  `--tick-ms` (0, or 50 to 60000) keeps a small parser of its own.
- **Structured strings** get typed fn parsers:
  - `--demo` (`Demo::parse`);
  - `--marquee-lane` (`group/lane`);
  - `--lane` (group/lane split on the last `/`).

  `--expanded` stays a string split into keys.
- **`apply` goes**, and `Feed` with it. Each subcommand writes its typed fields straight into
  `Options` through small shared helpers for the LOOK, TERM and UPDATER groups.

### One run kind

```rust
pub enum RunKind {
    App,               // plain, live, sandbox
    Screenshot(PathBuf),
    Perf(PerfRun),     // Startup | Live | Drag | Board | Diff | Typing
    Smoke,
    SessionSmoke,
}
```

It replaces these fields:
- `drag_perf`, `live_perf`, `startup_perf`, `board_perf`, `diff_perf`;
- `perf_typing`, `smoke`, `session_smoke`;
- `screenshot`.

`Options` gets small readers in their place: `perf()`, `perf_run()`, `focus_drive()`,
`screenshot()`. `main.rs` (22 reads) and `shell` (1) switch to them. The shell's own
`RunKind` struct is renamed `ShellRun`, so the two never share a name.

`check` keeps only the rules between flags that the tree can't express (view vs run, demos
vs backend, and so on). It matches on `RunKind` instead of the bools.

### The perf runner on clap

`gpui/perf/src/cli.rs` becomes a clap `Parser` with the same flags and ranges:
- `--live` is a `ValueEnum` with a hidden `scratch` that keeps its refusal;
- `--herdr-patched-bin` stays checked against `--live`;
- `--help` and usage come from clap;
- the exit code stays 2 for bad usage and 0 for `--help`.

`USAGE`'s prose (build first, the exit codes) moves into clap's `about` and `after_help`.

### What stays the same

- Every command line that parses today parses to the same `Options` (the existing tests
  stay, adjusted only where they compared a hand-written message).
- Every refusal still names the flag and what it wants.
- No new flags or behaviour.

## Tests

The existing cli tests stay. Their message assertions move to what clap prints:
- the flag name;
- the bad value;
- the allowed values or range.

New tests:
- a table test that every `ValueEnum` value round-trips through the command line into
  `Options`;
- `RunKind` readers (`view()`, `persists()`, `run_mode()`) for each kind;
- the perf runner's parse cases (ranges, `--live scratch`, `--herdr-patched-bin` without
  `--live`, `--help` exit 0, unknown flag exit 2).

## Out of scope

- Behaviour changes, new flags, renamed flags.
- Shared arg structs for the repeated `view` / `diff` / `herdr_patched_bin` fields (their help
  differs per subcommand).

## Refine (adversarial review)

Changed by the review:
- **Names.** The run enum is `cli::Run`, with `Run::Measure(Measure)` for the perf runs. This
  avoids both the shell's `RunKind` (which other lanes edit, so no rename) and
  `live_perf::PerfRun`. Run-specific switches move into their variant:
  - `Run::Screenshot { out, drag_demo }`
  - `Measure::Startup { all_surfaces }`

  Their "only with" rules become unrepresentable.
- **Custom parser messages say only what is wanted** ("wants 8 to 32"). clap already prints
  "invalid value 'x' for '--flag'", so repeating the flag and value would say it twice.
- **`--terminal-theme` stays case-insensitive** (`ignore_case`), as `theme()` is today. The other
  choices stay exact.
- **Value help.** Variant doc comments written for code readers would show in `--help`.
  Where they do, `#[value(help = …)]` gives a short user-facing line. Hand-written value
  lists in the arg docs go, since clap lists the values.
- **The perf runner:**
  - `args_override_self` keeps "the last repeated flag wins";
  - built-in `value_parser!(u32).range(..)` for whole numbers;
  - the app's `CliError` pattern (clap prints help and version itself, exit 0, or the error
    with exit 2);
  - `Cargo.lock` changes in the same commit (CI builds `--locked`);
  - the perf runner's error and usage text change: that is the one visible difference.
- The `run_mode` test that set the bools directly is rewritten over `Run`.

Confirmed fine:
- The run switches are exclusive today.
- `#[value(hide = true)]` works.
- `SCENARIOS`, the theme keys and the mode names are `'static`.
- No value accepted today is refused, apart from case on `--terminal-theme`, which is kept.

## As built

- **`Run` keeps the run-specific switches outside it.** `Run::Screenshot(PathBuf)` and
  `Measure::Startup` carry no fields; `drag_demo` and `all_surfaces` stay on `Options`.
  `Measure` stays `Copy`, so readers are `o.measuring(Measure::Board)`, and the two "only
  with" rules stay in `check`. Each switch is only on its subcommand, so the tree already
  keeps them apart.
- **Shared groups.** `AppArgs` (view, diff, LOOK, TERM, UPDATER) is shared by the plain run,
  `live` and `sandbox`. `DrivenArgs` (report, LOOK, TERM) is shared by every perf run, `smoke`
  and `session-smoke`. Each has one `apply` into `Options`.
- **Demo names come from clap.** `--demo`'s `surface:variant` names are the two enums'
  kebab-case `ValueEnum` names, not a hand-written table.
- **Size.** `cli.rs`'s code (before the tests) went from 1,702 to 1,563 lines, and `apply`'s
  270 lines of string matching are gone. What remains is mostly declarations clap reads (each
  value's help line) and the rules between flags. The tests grew by the new coverage.

## Quality pass (`/code-review high` and `/simplify`)

The code review found no correctness bugs: every reader, value set, range and the perf
runner's exits match the old parser.

Fixed:
- **Stale docs.** The module doc no longer points at the deleted `apply` (code review, nit).
- **clap keeps the presence rules:**
  - `--marquee-pose` and `--marquee-lane` require each other;
  - `--pulse-pose` and `--marquee-pose` conflict with `--reduced-motion`;
  - `--diff-demo` requires `--diff`;
  - a session smoke needs exactly one place (`--sandbox`, or `--live-home` with `--lane`);
  - the perf runner's `--herdr-patched-bin` requires `--live`.

  `--real-account` without `--sandbox` stays a rule in `check`, because clap's `requires`
  didn't refuse it there.
- **The view rules for each perf run** live on `Measure::refuses(view)`, one match in place of
  four checks.
- **Unreachable rules removed:**
  - managed terminals on a scripted run (no scripted subcommand offers them);
  - the isolated server on a sandbox (sandbox only offers mock or managed);
  - `run_mode`'s demo arm and `persists`'s demo checks (the demos are screenshot-only).
- **Reuse:**
  - `PresentMode` derives `ValueEnum`; its `parse` is gone.
  - The whole-number flags use clap's own ranges; `ranged` stays for floats.
  - Thin parser wrappers are inlined.
  - The perf runner's exit code is clap's own.

Skipped:
- **One `TerminalsChoice` ValueEnum for every subcommand.** Each subcommand's `--help` would
  list terminals it refuses.
- **Dropping the `scratch` hint.** It names the replacement, which an orchestrator asked to
  keep.
- **Dropping `--view` from `perf board` / `perf drag`.** The perf runner's suites pass it, so
  that would change behaviour.
- **`Options`'s defaults in clap's `default_value_t`.** `main`'s real-projects fallback relies
  on `Options::default()`.
- **One shared `CliError` for both binaries, or clap errors for the rules.** It changes every
  rule's wording and adds a shared crate for about 30 lines.
- **Fields into `Run` variants**, and one `match opts.run` in `main`. A larger reshaping of
  `main.rs`'s readers; on the backlog.
- **`Demo` through `PossibleValuesParser`.** Its names are built at runtime, and clap's
  `string` feature would be a new dependency feature.
- **Trimming the tests that check clap's derive.** They pin the names scripts use.

After the pass, `cli.rs` has 1,489 lines before its tests (was 1,702) and the perf runner's
parser is about 40 lines shorter.
