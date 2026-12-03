# 0137 — relative home overrides, and the deps doctor's blank rule

Task #137, the two follow-ups from #133 (`plans/0133-empty-home-override/`).

## Goal

1. A non-blank but **relative** `KEITORA_HOME` / `KEITORA_CONFIG_HOME` (an unexpanded `~/.keitora-dev`
   from a `.env` file or a launcher that does no shell expansion, or a bare `keitora-home`) no longer
   puts Keitora's state under whatever the process's current directory happens to be.
2. `keitora-core`'s deps service decides "is this override set?" by the same rule the resolvers use,
   so its upgrade-tier choice agrees with where Keitora actually lives.

## Today (gpui-poc `b4f81087`)

| Reader | Blank | Relative, non-blank |
|---|---|---|
| `keitora_tasks::home::keitora_home` (`env_override` → `keitora_home_from`) | unset + warn once (#133) | **joined to the cwd** |
| `keitora_tasks::config::user_config_dir` → `user_config_path`, sidecar DBs | unset + warn once | **`<cwd>/<value>/keitora`** |
| `live_guard::enforce` / `inherited()` (guarded builds) | refused "unset or empty" | refused "outside the temp dir" (misleading) |
| `keitora_terminal::herdr::keitora_home_var` → herdr home, `IsolatedTarget` deny-list | unset | **relative herdr home** |
| `gpui/app` `shell::identity::data_dir` `abs("KEITORA_HOME")` (live-home deny-list) | unset | **ignored** (`is_absolute` filter) |
| `gpui/app` `identity` own override `KEITORA_GPUI_DATA_DIR` | unset | refused: runs without saved state, reason shown |
| `keitora_core::deps` `DepsContext::env_set` (`keitora_home_set`, `herdr_bin_env_set`) | `""` unset, **whitespace = set** | **set** |

So today the GPUI app's deny-list already treats a relative `KEITORA_HOME` as "no override" while the
resolvers honour it. The two disagree about where the live home is.

## Design

### keitora-tasks: one "usable override" rule

- `home.rs` gains `pub fn usable_override(value: Option<OsString>) -> Option<OsString>`: `None` when the
  value is blank (the #133 rule) **or not an absolute path** (`Path::is_absolute`, the host's rule);
  otherwise the value verbatim. It replaces `non_blank` in `keitora_home_from`, `user_config_dir_from`
  and `live_guard::inherited`. `is_blank` becomes `pub` (re-exported) for the deps service.
- `env_override(var)` warns once per variable with the reason: `"{var} is set but blank (…)"` or
  `"{var} is not an absolute path (…)"`, then `using the default path`. Same logger gate as #133.
- The guard's unset message becomes `"{var} is unset, blank or not absolute"` (it sees the normalized
  value, so a relative override in a guarded build is refused for the right reason).

### keitora-terminal: herdr agrees

`keitora_home_var` also requires an absolute value. The check must give the same answer on every host
for the Windows-style fixtures the crate's tests use, so it is `Path::is_absolute || is_absolute_windows`
(the latter moves from `isolated/target.rs` to `herdr.rs` and is shared).

### keitora-core deps

- `env_set(key)` uses `keitora_tasks::is_blank`: a whitespace-only value is not set. This also covers
  `KEITORA_HERDR_BIN`, whose resolver picks the first candidate that exists on disk, so a blank value
  there is junk that is skipped anyway.
- `keitora_home_set` asks whether the `KEITORA_HOME` override is **usable** (`usable_override`), so it
  is true exactly when `keitora_home()` honours it. A relative or blank value no longer withholds the
  script upgrade tier from a home that is the default one.

## Decision: ignore with a warning (not refuse)

A relative override is ignored, with a one-time warning, and the default is used.

- **Parity with the GPUI data-dir resolver.** It treats a relative `KEITORA_HOME` as no override
  (`abs()` filters on `is_absolute`). After this change its live-home deny-list and the resolvers agree
  on where the live home is. Refusing in the resolvers while the GPUI deny-list ignores the value would
  keep them apart.
- **Consistency with #133.** Blank already means "use the default, warn once". One rule for "this
  override is not usable" is easier to reason about than two outcomes.
- **Refusing has no good home.** `keitora_home()` is infallible with ~40 callers. A startup check in the
  three binaries would need a user-visible error path in two GUI apps that have no console at that
  point. `KEITORA_GPUI_DATA_DIR`'s refusal works only because that app can run without saved state;
  Keitora cannot run without a home.
- **The cwd outcome is the worst option.** It scatters `status.db`, logs and a herdr home into
  whichever folder launched the process, differently per launch.
- Risk accepted: a hand-written isolation launch with a relative `KEITORA_HOME` now reaches the live
  home instead of a cwd folder. Keitora's own launchers pass absolute paths (`dev-herdr.mjs`, the
  sandbox, `IsolatedTarget` requires an absolute home); the warning names the ignored value; guarded
  test builds refuse it.
- `~` is not expanded: no other reader does, and the shell owns expansion. The warning text names the
  raw value, so `~/…` is obvious in the log.

## Tests

- Unguarded: `usable_override` (blank, relative incl. `~/x` and `.`, absolute, absolute with spaces,
  non-Unicode); `keitora_home_from` / `user_config_dir_from` fall back on a relative value; herdr
  `keitora_home_var` ignores `rel\home` and `~/x`, keeps `D:\kh` and `\srv\share`; deps `env_set` on
  `""`, `"  "`, a value; `keitora_home_set` false for blank/relative, true for absolute.
- Guarded: the #133 child-process probe gains relative cases (`KEITORA_HOME=rel/home`,
  `KEITORA_CONFIG_HOME=~/cfg`), asserting the abort names the var with "unset, blank or not absolute".

## Scope

In: the above, plus the snapshot script `Get-KeitoraHome` (it mirrors herdr's resolver). Out: `~`
expansion; other env vars.

## Complexity

Small (about 6 files, one concern). Fracture / Singletonize / Loss check skipped.

## Refine cycle 1 — binding revisions

An adversarial fact-check agent read the proposal against the code. Findings and what changed:

1. **herdr absolute rule.** `is_absolute_windows` accepts `X:\…` and `\\…` only (after `/` becomes
   `\`), so `\foo` (root-relative) and `C:foo` (drive-relative) are rejected on purpose, as
   `Path::is_absolute` does on Windows. Fixtures use `\\srv\share`. The rule is not claimed to equal
   `Path::is_absolute` (the helper also takes a bare `\\x` and strips `\\?\`). Cross-host skew is
   acknowledged: on unix herdr accepts `D:\kh` where keitora-tasks would not. That only matters for
   herdr's Windows-shaped tests; herdr's resolver falls back to `USERPROFILE` and is Windows-only in
   practice.
2. **`keitora_home_set` vs `keitora_home()`.** The deps env snapshot (`utf8_env`) drops non-UTF-8
   entries, and `env_set` matched names case-sensitively. Binding: the lookup matches names
   case-insensitively on Windows, as Windows does. Deriving the flag from `ctx.keitora_home` against the
   default home was considered and rejected: `DepsContext` is injected in tests with a temp
   `keitora_home`, and the flag describes the environment, not the path. Residual: a non-UTF-8 absolute
   `KEITORA_HOME` reads as unset in the snapshot (the snapshot drops it for every key today). Recorded,
   not fixed.
3. **Readers missing from the table**: `backend-real` `LiveHomes::from_env` and
   `scripts/herdr-fork-build.py` filter only empty values. Both are deny-lists: a relative or whitespace
   value adds an extra denied path, which fails safe. Left as they are. `identity.rs` parity holds for
   `KEITORA_HOME` only; `KEITORA_CONFIG_HOME` has no GPUI counterpart.
4. **Nothing passes a relative override on purpose** (`dev-herdr.mjs` resolves its home; `test_env`,
   the sandbox and `live_canary` use absolute temp paths; `.github` has no `KEITORA_*`). Ignoring it
   breaks no one.
5. **Decision reconfirmed: ignore with a warning.** Resolving against a fixed anchor (the start cwd) was
   considered and rejected: still cwd-dependent. `~` is not expanded. Warning reach: the #133 logger
   gate defers the warning to the first resolution after a logger is installed (the Tauri app resolves
   the home many times after startup), so it reaches the app log. The CLI installs no logger and stays
   quiet, like every other `log::warn!` in keitora-tasks. Recorded.
6. **Snapshot script**: `Get-KeitoraHome` mirrors herdr: a value that is blank or does not match
   `^([A-Za-z]:[\\/]|[\\/]{2})` is ignored; fallback `Join-Path $env:USERPROFILE '.keitora'`.
7. The existing guard test asserting "is unset or empty" moves to the new wording.

The design did not change materially, so one cycle is enough.

### Decisions (final)

- A blank **or relative** `KEITORA_HOME` / `KEITORA_CONFIG_HOME` is not a usable override: ignored with a
  one-time warning, and the default is used. Guarded test builds refuse it ("unset, blank or not
  absolute").
- herdr's resolver, the isolated deny-list and the snapshot script follow the same rule.
- deps `env_set` uses the shared blank rule and Windows-insensitive names; `keitora_home_set` uses the
  usable-override rule.

## Quality pass — outcomes

`/code-review high` and `/simplify` (four angles) over `gpui-poc...HEAD`.

Fixed:
- **Extended-length `KEITORA_HOME` (review, important).** `\?\UNC\…` / `\?\Volume{…}` lost the
  leading `\` to `normalize_path`, so herdr ignored an override keitora-tasks honours. Any `\`
  prefix now counts as absolute, judged before normalizing; tests cover `\?\UNC\srv\share\kh` and
  `\?\C:\kh`.
- **Silent CLI fallback (review).** With no logger installed (the CLI), the ignored-override note goes
  to stderr once per variable; it does not use up the log warning the app writes once its logger is up.
- **Comment overclaim (review).** `keitora_home_var` now states the Unix gap (it also takes a
  Windows-shaped `D:\kh`).
- **Redundant blank check (simplify).** herdr's resolver drops its trim check: a blank value is never
  absolute. This also removes the duplicate of `keitora_tasks::is_blank` there.

Skipped, with reason:
- Non-UTF-8 `KEITORA_HOME` reads as unset in the deps snapshot (review, pre-existing): recorded in
  refine; the snapshot drops non-UTF-8 entries for every key.
- Forwarding methods `DepsContext::env_set` / `home_override_set`: kept so `upgrade.rs` reads the
  context, as before; the free functions exist to be unit-tested without building a `DepsContext`.
- One absolute-path rule shared by keitora-tasks, herdr and the script: keitora-terminal does not
  depend on keitora-tasks, herdr needs a host-independent rule for its Windows-shaped environments,
  and PowerShell cannot call Rust. The script's rule is pinned by a manual vector (see Testing notes
  in the final report).
- `env_value` folds case only on Windows while herdr's `lookup` folds everywhere: each matches its
  input (a live OS snapshot vs. a Windows-shaped captured env).
- Warn-once lock on every resolve with an unusable override; one child process per probe value: the
  lock is taken only while the configuration is wrong, and each probe child aborts on its first
  resolution, so one child cannot test several values.
- Merged warn-once channels into one / stderr only: would lose the app-log warning.
