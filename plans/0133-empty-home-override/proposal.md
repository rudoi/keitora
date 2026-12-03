# 0133 — treat an empty KEITORA_HOME / KEITORA_CONFIG_HOME as unset

Task #133. Small, safety-relevant fix.

## Goal

An override variable that is set but empty (or whitespace-only) means "not set", in every resolver
of a per-user Keitora path. Today `KEITORA_HOME=` resolves Keitora's home to `PathBuf::from("")`, a
relative path, so every file under the home (logs, `status.db`, the herdr home, the managed CLI copy)
lands in whatever the process's current directory is. `KEITORA_CONFIG_HOME=` does the same for the
user registry (`./keitora/keitora.toml`). The live-path guard catches this only in a guarded test
build, and only as an "outside the temp dir" refusal, which hides the real cause.

## Inventory

| Resolver | Reads | Empty today | Whitespace today |
|---|---|---|---|
| `keitora_tasks::home::keitora_home` (`keitora_home_from`) | `KEITORA_HOME` | **cwd** (bug) | relative `"  "` (bug) |
| `keitora_tasks::config::user_config_dir` (`user_config_dir_from`) → `user_config_path`, sidecar DBs | `KEITORA_CONFIG_HOME` | **`./keitora`** (bug) | relative (bug) |
| `live_guard::enforce` (guarded builds) | the raw override | refused as "outside the temp dir" | same |
| `live_guard::inherited` | raw values | compared raw | compared raw |
| Task-DB resolver: `normalize_db_path` → `expand_tilde` | `~/.keitora` goes through `keitora_home()` in guarded builds only; production uses `dirs::home_dir()` and never reads `KEITORA_HOME` | fixed by fixing `keitora_home` | same |
| `keitora_terminal::herdr::keitora_home` (GPUI) via `lookup` | `KEITORA_HOME` | already unset (`!v.is_empty()`) | relative `"  "` (bug) |
| `keitora_core::deps` `env_set("KEITORA_HOME")` | snapshot | already unset | counts as set (conservative: only skips self-upgrade) |
| `gpui/app` `shell::identity::data_dir` `abs()` | `KEITORA_HOME` etc. | already unset | not absolute → unset |
| `KEITORA_PROJECT` (`resolve_env_project`) | | already unset | not a home; out of scope |
| `keitora_terminal::isolated::target` forbidden list via `lookup` | `KEITORA_HOME` | already skipped | relative path that never matches (harmless) |
| `backend-real::sandbox::LiveHomes::from_env` | `KEITORA_HOME`, `KEITORA_CONFIG_HOME`, `HERDR_HOME` | already skipped | relative path that never matches (harmless) |

src-tauri has no resolver of its own: it calls `keitora_tasks::keitora_home` / `user_config_path`,
so it picks up the fix with no code change.

## Design

1. One pure helper in `keitora_tasks::home`: `non_blank(Option<OsString>) -> Option<OsString>`, which
   maps an empty or whitespace-only value (judged on its lossy string, so non-UTF-8 bytes are never
   "blank") to `None` and passes every other value through verbatim (no trimming of a real path).
   Plus `env_override(var)` = `non_blank(std::env::var_os(var))`.
2. `keitora_home()` and `user_config_dir()` read through `env_override` and pass the *normalized*
   value to both the pure `_from` resolver and `live_guard::enforce`. So in a guarded build a blank
   override is refused with "is unset or empty" rather than a misleading "outside the temp dir".
3. `live_guard::inherited()` records normalized values, so "inherited" compares like with like.
4. `keitora_terminal::herdr::keitora_home` treats a whitespace-only `KEITORA_HOME` as unset too, so
   the GPUI herdr home and the keitora-tasks home cannot disagree (that crate does not depend on
   keitora-tasks; a local trim check is enough).

## Decision: fall back, not refuse

An explicitly empty override falls back to the default (`<home>/.keitora`, the OS config dir).
Reasons:

- **Least surprise / convention.** The XDG Base Directory spec says "if `$XDG_CONFIG_HOME` is either
  not set or empty, a default … should be used"; shells and most tools treat `VAR=` as unset. A user
  who clears a variable with `set KEITORA_HOME=` / `KEITORA_HOME= cmd` means "use the default".
- **Parity.** Every other reader in the tree already treats empty as unset: the GPUI herdr resolver
  (`lookup`), the deps doctor (`env_set`), the GPUI data-dir resolver (`abs`), and `KEITORA_PROJECT`.
  The Tauri app reaches the shared resolvers, so it and the GPUI app now agree on one home.
- **Safety is unchanged where it matters.** Refusal is the guard's job, and it is armed exactly where a
  fallback to the live path would be dangerous (test builds): a blank override there is refused like
  an unset one. In production, the default *is* the live path the user expects.
- Refusing would need a new error path through `keitora_home()` (infallible, ~40 callers) for a value
  nobody sets on purpose.

## Tests

- Unguarded (pure resolver): `keitora_home_from` / `user_config_dir_from` with `Some("")` and
  `Some("  \t")` fall back to the default; a path with inner spaces passes through; `non_blank` cases
  including non-UTF-8 bytes (unix only, or via `OsString` from wide on Windows).
- Guarded: a child-process test re-runs the test binary on an `#[ignore]`d probe test with
  `KEITORA_HOME=""` (and, separately, `KEITORA_CONFIG_HOME=""`) set only in the child's environment,
  the other variable on a fresh temp dir; it asserts the child aborted and its stderr names the var
  as "unset or empty". A refusal aborts the process, so it cannot be tested in-process.
- `check()` message: an unset override says "unset or empty".
- herdr: whitespace-only `KEITORA_HOME` falls back to `USERPROFILE`.

## Scope

In: the items above. Out: `env_set` whitespace handling (also used for `KEITORA_HERDR_BIN`, whose
resolver lives elsewhere; today's behaviour is the conservative direction), making production
`expand_tilde` honour `KEITORA_HOME` (a behaviour change for the Tauri app, separate task if wanted).

## Risks

- Someone relying on `KEITORA_HOME=` meaning "current directory": undocumented, and the guard already
  refused it in tests. Accepted.
- The child-process test must never resolve a live path for real: the probe only computes a path and
  the guard aborts before it is returned; nothing is written.

## Complexity

Small (4 files, one subsystem). Fracture / Singletonize / Loss check skipped.

## Refine cycle 1 — binding revisions

An adversarial fact-check agent read the proposal against the code. Findings and what changed:

1. **Inventory gaps** (`isolated/target.rs` forbidden list, `sandbox.rs` `LiveHomes::from_env`): added
   to the table. Both are deny-lists, not resolvers; a whitespace value adds a relative entry that
   never matches. The herdr crate gets one helper, `keitora_home_var(vars)`, used by both
   `herdr::keitora_home` and the isolated-target deny-list, so the two cannot drift. `LiveHomes` is
   left alone (no resolution, harmless).
2. **Child-process test, blocking:** libtest captures `eprintln!`, so the child runs with
   `--exact --ignored --nocapture --test-threads=1`. Binding test rules:
   - the probe is `#[ignore]` and a no-op unless a marker env var is set, so `cargo test -- --ignored`
     never aborts the run;
   - the parent holds `EnvOverride::lock()` while spawning (no race with other tests' env changes) and
     the `Command` removes both overrides, then sets only the blank one (the other var set on the
     child would read as "inherited" and the probe resolves only the blank var anyway);
   - assert `!status.success()` and the stderr text; never an exit code (Windows `0xC0000409`,
     unix SIGABRT); find the binary with `current_exe()`.
3. **Decision challenged ("fall back" is only safe in tests).** Reconsidered. The realistic blank
   value is an isolation launcher whose variable expanded to nothing. But that launcher is already
   exactly as exposed when the variable is *omitted*: an unset override resolves the live home
   today, silently, in every production build. A blank-means-unset rule adds no new failure mode;
   protecting an isolated run is the launcher's own job, and Keitora's launchers do it (the sandbox
   and `dev-herdr.mjs` pass real absolute paths; `IsolatedTarget` requires an absolute home outside
   the live one). Refusing at binary startup (`allow_live_paths` call sites) was considered and
   rejected: the CLI and app would refuse to start on a value that every other reader in the tree
   (herdr, deps, identity, `KEITORA_PROJECT`) already treats as unset. **Binding revision:** fall
   back, and `log::warn!` once per variable when a blank override is ignored, so the fallback is
   visible in the app log. Also corrected: on Windows `set X=` / `$env:X=""` delete the variable, so
   a blank value only comes from programmatic launches; the XDG precedent stands for unix shells.
4. `inherited()` normalization confirmed safe; no caller sets an empty override on purpose; no other
   task-DB resolver exists (all go through `keitora_home()` / `user_config_path()`).

The design did not change materially (only the warning and the herdr helper), so one cycle is enough.

### Decisions (final)

- Blank (empty or whitespace-only) `KEITORA_HOME` / `KEITORA_CONFIG_HOME` = unset, everywhere they
  are resolved. A non-blank value is used verbatim.
- Production falls back to the default with a one-time warning; guarded test builds refuse it as
  "unset or empty".

## Quality pass — outcomes

`/simplify` (four angles) and `/code-review high` over `gpui-poc...HEAD`.

Fixed:
- `env_override` cloned the value and `non_blank` allocated a lossy string on every resolve: blankness
  is now checked on the borrowed `OsStr` (`to_str`), no clone.
- The guard probe held the env lock until the child exited: it now drops it once the child is spawned.
- The warning was spent before the Tauri app installs its logger (`logging::init` resolves the log
  folder through `keitora_home()` first): it now waits for `log_enabled!(Warn)`, and says "blank" with
  the value.
- `scripts/gpui-live-snapshot.ps1` `Get-KeitoraHome` mirrors the herdr resolver; it now treats a
  whitespace-only `KEITORA_HOME` as unset (`IsNullOrWhiteSpace`).

Skipped, with reason:
- Blank rule applied in both `env_override` and the pure `_from` resolvers: kept on purpose. The pure
  resolvers stay total over raw input (that is the unguarded path the tests pin), and the env path
  needs the normalized value for the guard.
- herdr's `keitora_home_var` mirrors `non_blank`: `keitora-terminal` does not depend on
  `keitora-tasks`; a test pins the mirror.
- Collapse the per-resolver blank tests / drop the child-process probe: both are the coverage the task
  asks for (unguarded and guarded paths); four short child runs.
- `deps` `env_set` treating whitespace as set (nit): it is shared with `KEITORA_HERDR_BIN`, and the
  divergence is the conservative direction (only withholds the script upgrade tier). Follow-up.
- A relative, non-blank override still resolves under the cwd (pre-existing): follow-up.
