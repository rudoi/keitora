# 0277 — Keep the terminal server running across installs when its build is unchanged

Task #277. Branch `llm/andrew/keitora/0277-keep-server-across-installs`.

Reading convention: **Decision** lines are binding. **Assumption** lines state something the
design relies on. **Checked** lines say where an assumption was verified. **Open** lines are what
this document can't decide. Code never carries task numbers or stage names (`AGENTS.md`), and
no real project, person or machine names appear in code, tests, fixtures or commits (use the
placeholders in `AGENTS.md`).

Line numbers below were read on this branch. Each comes with the function or item name; if a
number has moved, search for the name.

## Goal

Today every install and every in-app update stops the managed terminal server. That kills every
pane, including agents mid-turn, shells and builds running in panes. It happens even when the
keitora-herdr build that ships is byte-for-byte the one already running, which is the case for
most releases: the fork pin moves far less often than the app.

After this change:

1. An install or update whose keitora-herdr build matches the installed one **leaves the server
   running and leaves `herdr\` alone**. The new app adopts the running server on its first
   start, on Windows and macOS.
2. A changed build still stops the server and replaces `herdr\`, as today.
3. If the binaries match but the new app would **start** the server differently (a different
   `config.toml`, or a different set of Keitora's own server environment rules), the app adopts
   the server anyway and **offers a restart** the person can take when convenient.
4. An installer **without** keitora-herdr can't be built by accident. If one is built on purpose,
   it never touches the installed `herdr\` or stops the server. This prevents a repeat of the
   2026-12-06 incident, where a sidecar-less installer half-deleted `herdr\` and the server then
   exited with code 101 on every start.

## Scope

**In**

- A **build fingerprint** for the keitora-herdr build, shipped inside `herdr\` on both platforms.
- The **NSIS installer**: compare fingerprints and skip the stop and the `herdr\` rewrite when
  they match. Never stop the server or touch `herdr\` when the installer carries no sidecar.
- **keitora-bundle**:
  - compute and write the fingerprint;
  - render the installer template with the fingerprint and an explicit herdr file block;
  - refuse a Windows bundle without a sidecar unless `--no-sidecar` is given.
  - The same opt-out on `scripts/bundle.ps1` (`-NoSidecar`), passed through by
    `scripts/release-dry-run.ps1 -NoSidecar` and by `release.yml`'s `windows-build` job when the
    fork isn't hosted.
- A **launch record** written at every fresh detached server spawn on both platforms. It holds
  the build fingerprint and the start-inputs digest, tied to the server's PID and start time.
- **Adoption** (`crates/keitora-live/src/server/lifecycle.rs`) decides "same build" by
  fingerprint. This makes the macOS `.app` swap adoptable and gives Windows a "replaced build"
  safety net, which it lacks today.
- **In-app updater**:
  - On macOS, compare the staged bundle's fingerprint with the running server's before stopping
    it.
  - On Windows, stop nothing in the app and let the new installer decide.
- **Start-inputs drift**: if the digest differs on adopt, offer a restart through the existing
  user restart (`Sessions::daemon_restart`).
- The update banner wording: "Installing may restart the terminals" on both platforms.
- Tests for all of the above. Update `packaging/README.md`'s "Updates" and "One unit" text.

**Out**

- Side-by-side versioned `herdr\<build id>\` folders, so that a *changed* build doesn't force a
  restart either (option B).
- A fingerprint in the release metadata, which would let the banner say exactly whether an
  update restarts the terminals.
- Applying config changes live through the fork's `reload_config` (`src/app/mod.rs:812` in the
  fork). The running server reads `config.session.resume_agents_on_restore` once, when it builds
  its state (`:440`), and `onboarding` is not reloaded, so a restart is needed anyway.
- The uninstaller. It keeps stopping the server and deleting `herdr\`.
- The ambiguous exit code 2 from `--stop-managed-server`. The installer reads it as "none runs",
  but it also means a settings or argument error (`crates/keitora-app/src/main.rs`, `main`,
  lines 30-40: `e.report()` and `return 2`). This is pre-existing; a follow-up task gets filed.
- Re-verifying installed file contents at app start (see Risks).
- Launch records for `ServerLife::KillOnClose` servers. They end with the app and never get
  adopted. Only `ServerLife::Detached` (the default) writes one.

## Architecture

```
 build (keitora-bundle)                    install / update                     app start
 ──────────────────────                    ────────────────                     ─────────
 sidecar build-info.json ─► fingerprint ─► herdr\build-fingerprint (installed) ─► bundled fp
                                 │
                                 └─► rendered installer template: !define HERDR_FP + herdr File block
                                                │
                         installed fp == HERDR_FP and every herdr file present?
                           yes → no stop, no RMDir, no herdr files
                           no  → stop server, RMDir herdr\, install files       (as today)

 fresh spawn: write <herdr home>\server-launch.json {pid, start_time, fingerprint, inputs}
 adopt:       launch record names this server?
                fp == bundled fp → adopt  (inputs differ → "restart available")
                fp != bundled fp → retire_old_build, start fresh
              no record that names it → today's behaviour (Windows: + version safety net)
```

The fingerprint names the **build**, not the signed bytes. Authenticode signing with a timestamp
changes `keitora-herdr.exe` on every bundle, so hashing what ships would make two releases of the
same fork build look different.

## Technical design

### 1. The fingerprint (keitora-bundle only)

**Files**

- New: `tools/keitora-bundle/src/fingerprint.rs` (declared `pub mod fingerprint;` in `lib.rs`),
  with its own `#[cfg(test)] mod tests`.
- Changed: `tools/keitora-bundle/src/plan.rs` (`sidecar`, `Sidecar`, `stage_sidecar`),
  `tools/keitora-bundle/src/run.rs` (write the file after staging).
- Changed tests: `tools/keitora-bundle/src/plan/tests.rs` (the fixtures that write
  `build-info.json` at lines 434 and 514, in `sidecar_dir` and `mac_sidecar_dir`).

- **Why hashes taken before signing are enough.** Only `keitora-herdr.exe` is re-signed by the bundle.
  The ConPTY files (`conpty.dll`, `OpenConsole.exe`) are Microsoft-signed, hash-pinned and never
  re-signed, so their pre-signing hashes are exactly what ships.
- **Why the signing is hashed too.** An unsigned bundle and a signed release of the same build
  have the same pre-signing hashes but ship different `keitora-herdr.exe` bytes. Without a
  `signed` line, installing the signed release over the unsigned one would find the same
  fingerprint, keep `herdr\` and leave the unsigned exe in place. Whether the bundle
  Authenticode-signs `keitora-herdr.exe` is a canonical line of its own, so the two differ.

**Source data.** `scripts/herdr-fork-build.py` (`main`, the `files = {...}` and `info = {...}`
lines, 316-336) writes `<sidecar>/build-info.json` with `indent=2`:
`version` (string, e.g. `0.9.5-keitora.<12 hex>`), `build_id`, `commit`, `protocol` (integer),
`zig`, and `files`: an object whose keys are `/`-separated paths **relative to the sidecar
root**, always starting `herdr/` (e.g. `herdr/keitora-herdr.exe`,
`herdr/conpty/conpty.dll`), and whose values are lowercase hex SHA-256 of the file. The hashes
are taken **before** keitora-bundle signs anything, so signing doesn't change them.

**Decision: the canonical text.** The fingerprint is the lowercase hex SHA-256 (64 characters) of
this text, encoded UTF-8, with `\n` (LF) line endings, **every line ending in `\n` including the
last**, and no BOM:

```
keitora-herdr-build 2
version <version>
protocol <protocol>
signed <true|false>
file <path> <sha256>
file <path> <sha256>
...
```

- `<version>` is `build-info.json`'s `version`, verbatim.
- `<protocol>` is `protocol` as a decimal integer, no sign, no leading zeros.
- `signed` is `true` when the bundle Authenticode-signs the staged `keitora-herdr.exe` (it has
  Authenticode settings), else `false`. It is the bundle's own setting, not read from
  `build-info.json`.
- One `file` line per entry of `files`, sorted ascending by `<path>` compared as UTF-8 bytes
  (what `BTreeMap<String, String>` gives). Separator is a single ASCII space. `<path>` and
  `<sha256>` are verbatim from the JSON.
- `build_id`, `commit` and `zig` are not hashed: `version` already carries the build id.
- The header line `keitora-herdr-build 2` is the format version (`1` had no `signed` line). A
  future change to this text bumps it, which changes every fingerprint once (one restart).

**Decision: the file `herdr/build-fingerprint`.** Exactly two lines joined by a single `\n`,
no trailing newline, ASCII, no BOM:

```
<64 lowercase hex>\n<version>
```

Example shape (values are placeholders): `0123…abcd` on line 1 and `0.9.5-keitora.0123456789ab` on
line 2. keitora-bundle writes it into the **staged** sidecar copy
(`target\keitora-bundle\bin\sidecar\herdr\build-fingerprint`, staged in `run.rs`
`plan::stage_sidecar` call at line 173), never into the fork build's own folder.

**New functions** (`tools/keitora-bundle/src/fingerprint.rs`):

```rust
pub const FILE: &str = "build-fingerprint";          // inside the sidecar's herdr/ folder
pub struct BuildInfo { pub version: String, pub protocol: u64, pub files: BTreeMap<String, String> }
pub fn parse_build_info(json: &str) -> Result<BuildInfo, String>;
pub fn canonical_text(info: &BuildInfo, signed: bool) -> String;  // the text above
pub fn fingerprint(info: &BuildInfo, signed: bool) -> String;     // sha256 of canonical_text
pub fn file_text(info: &BuildInfo, signed: bool) -> String;       // "<fingerprint>\n<version>"
pub fn write_into(staged_sidecar: &Path, info: &BuildInfo, signed: bool) -> Result<(), String>;
                                                      // writes <staged>/herdr/build-fingerprint
```

`parse_build_info` refuses: a missing or empty `files`; a path not starting `herdr/`, or
containing `\` or `..`; a hash that isn't 64 lowercase hex; a non-integer `protocol`; an empty
`version`.

**Changes to `plan.rs`.**

- `Sidecar` (`plan.rs:350`) gains `pub info: BuildInfo` (the parsed file) and
  `pub fingerprint: String`.
- `plan::sidecar` (`plan.rs:370-410`) today reads only `version` (through `pinned_version`). It
  now calls `fingerprint::parse_build_info` on `build-info.json`, still checks `version == want`,
  and then **verifies the folder against `files`**: every key exists under `dir` and hashes to
  its value, and the set of files under `dir/herdr` equals the set of keys. A mismatch is an
  error ("the sidecar's build-info.json doesn't match its files"). This runs on the unsigned
  copy in the fork build's output, before staging.
- `stage_sidecar` (`plan.rs:416`) takes `signed` (whether the bundle has Authenticode settings,
  the same condition that signs the staged `keitora-herdr.exe`) and sets the staged `Sidecar`'s
  fingerprint for it; `plan::sidecar` gives the unsigned one. `run.rs` calls
  `fingerprint::write_into` with the same `signed` on the staged copy right after it, **before**
  signing (the fingerprint file is not signed).

**Checked:** an extra file at the root of `herdr\` is safe. The fork's ConPTY check enumerates
only `conpty\` (`vendor/portable-pty/src/win/psuedocon.rs`, `app_local_conpty_path`, lines
173-203; the exact-set check is `:196-201`).

**Checked:** on macOS the updater's whole-bundle check (`crates/keitora-updater/src/bundle.rs`,
`check_whole`, `KEPT_DIRS`) requires the staged bundle to hold every file the installed bundle
has under `Contents/Resources/herdr`. The new file ships in every new bundle, so this holds. A
bundle from before this change has no such file, which is fine in the other direction.

**Tests** (`fingerprint.rs` tests unless noted):

- `the_fingerprint_is_a_sha256_of_the_pinned_canonical_text` (a fixed `BuildInfo`, the expected
  hex computed once and pinned).
- `file_order_in_the_json_does_not_change_the_fingerprint`.
- `a_different_version_protocol_or_file_hash_changes_the_fingerprint`.
- `build_id_commit_and_zig_do_not_change_the_fingerprint`.
- `the_file_text_is_two_lines_with_no_trailing_newline_or_bom`.
- `a_build_info_with_no_files_or_a_bad_hash_or_a_foreign_path_is_refused`.
- `plan/tests.rs`: `a_sidecar_whose_files_differ_from_its_build_info_is_refused` and
  `a_sidecar_lists_its_files_and_a_fingerprint`; the two fixtures grow `protocol` and `files`
  (hashes of the empty fixture files).
- `run.rs`/`plan/tests.rs`: `the_staged_sidecar_gets_a_fingerprint_file_and_the_source_does_not`.

### 2. Windows installer

**Files**

- Changed: `packaging/nsis/installer.nsi` (the vendored template), `tools/keitora-bundle/src/plan.rs`
  (`config`, `Paths`, new `render_installer`), `tools/keitora-bundle/src/run.rs` (render and
  write before packaging).
- Unchanged: `packaging/nsis/installer.upstream.nsi`.
- Changed tests: `tools/keitora-bundle/src/plan/tests.rs` (the marked-additions test at line 562,
  `the_installer_template_is_upstream_plus_the_marked_additions`),
  `tools/keitora-bundle/src/plan/installer_tests.rs` (its `render` helper reads
  `nsis.template`, lines 163-164; the identity test asserts the template path at line 336).

cargo-packager offers no custom template data (its `NsisConfig` is fixed and has
`deny_unknown_fields`), and its `resources` loop renders every mapped file the same way.

**Decision: render a per-bundle copy.** keitora-bundle reads `packaging/nsis/installer.nsi`,
replaces **one marker line** with generated text, writes the result, and points the packager at
it.

- **The marker line** in `packaging/nsis/installer.nsi` is exactly this line (two leading
  spaces, inside `Section Install`):

  ```
    ;@keitora-herdr-block@
  ```

  It sits in its own marked block, so the "upstream plus marked additions" check still holds:

  ```
    ; keitora: herdr stop and files (keitora-bundle replaces the next line with the generated block)
    ;@keitora-herdr-block@
    ; keitora: end
  ```

  This replaces the existing stop-and-`RMDir` lines (now `installer.nsi:476-486`). The
  keitora-cli.exe rename lines that follow (`:487-496`) stay, as their own `; keitora:` … `;
  keitora: end` block. The vendored (unrendered) template therefore has **one**
  `--stop-managed-server` and **one** `RMDir /r "$INSTDIR\herdr"`: the uninstall section's
  (`:609-619`).
- **`plan::render_installer(template: &str, herdr: Option<&HerdrBlock>) -> Result<String, String>`**
  (pure; in `plan.rs`). Errors unless the marker line occurs exactly once. `HerdrBlock` is
  `{ fingerprint: String, files: Vec<String> }`: `files` are the `/`-separated paths **relative
  to the sidecar root**, sorted, listing everything under the staged `herdr/` including
  `herdr/build-fingerprint`. It refuses a path containing `$`, `"`, `{{` or `\`.
- **Where it is written.** New `Paths::nsis_template(&self) -> PathBuf` =
  `<target>/keitora-bundle/installer.nsi` (`Paths::root().join("installer.nsi")`; `fresh_dir`
  only clears `bin/` and `out/`, and only the published `<version>/` folder is uploaded).
  `plan::config` (`plan.rs:540`) sets `nsis.template = Some(paths.nsis_template())` instead of
  `paths.repo.join(NSIS_TEMPLATE)` (line 582). `run.rs` writes the rendered file after
  `check_installer_template` (line 187) and before `plan::config` (line 192).
- **Sidecar variant** replaces the marker with the text below. `$R5`-`$R8` are unused elsewhere
  in `Section Install` (`CheckIfAppIsRunning` uses `$R0` and `$0`). `<fp>` is the fingerprint,
  and the `${IfNot}`/`StrCpy` pair repeats once per entry of `files`, in order:

  ```
    !define HERDR_FP "<fp>"
    StrCpy $R7 ""
    ${If} ${FileExists} "$INSTDIR\herdr\build-fingerprint"
      FileOpen $R8 "$INSTDIR\herdr\build-fingerprint" r
      FileRead $R8 $R7
      FileClose $R8
      ; line 1 keeps its terminator: strip trailing CR/LF
      ${Do}
        StrCpy $R6 $R7 1 -1
        ${If} $R6 == "$\n"
        ${OrIf} $R6 == "$\r"
          StrCpy $R7 $R7 -1
        ${Else}
          ${ExitDo}
        ${EndIf}
      ${Loop}
    ${EndIf}
    ; HerdrSame: the same build, and every file of it is there
    StrCpy $R5 "1"
    ${IfNot} ${FileExists} "$INSTDIR\herdr\keitora-herdr.exe"
      StrCpy $R5 "0"
    ${EndIf}
    ; ... one ${IfNot} ${FileExists} block per file in `files`
    ${If} $R5 == "1"
    ${AndIf} $R7 == "${HERDR_FP}"
      ; same build: no stop, no clear, no herdr files
    ${Else}
      ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
        nsExec::Exec '"$INSTDIR\${MAINBINARYNAME}.exe" --stop-managed-server'
        Pop $R0
        ${If} $R0 == 1
          Abort "${PRODUCTNAME}'s terminal server is still running and could not be stopped. Close ${PRODUCTNAME} and try again."
        ${EndIf}
      ${EndIf}
      RMDir /r "$INSTDIR\herdr"
      CreateDirectory "$INSTDIR\herdr"
      CreateDirectory "$INSTDIR\herdr\conpty"
      ; ... one CreateDirectory per distinct parent folder, parents first
      File /a "/oname=herdr\keitora-herdr.exe" "<absolute staged path>"
      ; ... one File line per entry of `files`
    ${EndIf}
  ```

  The stop text and the abort message are the ones in the current template, moved verbatim.
  `<absolute staged path>` is the staged sidecar's file (the packager copies them from there at
  compile time), with Windows separators.
- **No-sidecar variant** replaces the marker with `!define HERDR_KEEP` and a comment line. No
  stop, no `RMDir`, no herdr files, and nothing else reads `HERDR_KEEP`.
- **Decision:** `herdr` leaves the packager's `resources` (`plan.rs:571-579` keeps only
  `licenses`: delete the `mapped(SIDECAR_DIR, SIDECAR_DIR)` entry). On macOS the packager still
  needs `herdr` in `resources` (`config` is shared, and the Mac bundle has no template), so the
  entry is dropped **only when `host == Host::Windows`**. Uninstall is unaffected: it already
  runs `RMDir /r "$INSTDIR\herdr"` (`installer.nsi:619`).
- `licenses\` stays in `resources` and is always rewritten.
- **Ordering** inside `Section Install`: `CheckIfAppIsRunning` first (as today), then the
  generated block, then the keitora-cli rename block, then the packager's `File` lines.
- The existence check catches a half-deleted install like the 2026-12-06 one, where the
  fingerprint file could survive while other files are gone. Content is trusted to match the
  fingerprint (NSIS can't hash files).

**Decision: the in-process check replaces "open the installer".** No tool in this repo reads an
NSIS installer's file list. After rendering, `run.rs` asserts that the rendered script holds one
`File /a "/oname=herdr\…"` line for every file in the staged `herdr/` folder and that the
marker is gone. The same assertion runs in the dry run, since it is part of every Windows
bundle.

**Tests**

- `plan/tests.rs`, changed `the_installer_template_is_upstream_plus_the_marked_additions`: the
  vendored template has `--stop-managed-server` once and `RMDir /r "$INSTDIR\herdr"` once, and
  the marker line exactly once.
- `plan/tests.rs`, changed config test (line ~566): the template is `paths().nsis_template()`.
- `plan/installer_tests.rs`, changed identity test (line 336): same path.
- New in `plan/installer_tests.rs` (its `render` helper takes the rendered text instead of the
  vendored file; add `fn rendered(herdr: Option<&HerdrBlock>) -> String`):
  - `a_sidecar_installer_compares_the_fingerprint_before_any_clear_and_stop`: `HERDR_FP` is
    defined with the fingerprint; the `FileExists` checks come before `--stop-managed-server`,
    which comes before `RMDir /r "$INSTDIR\herdr"`.
  - `a_sidecar_installer_checks_every_herdr_file_and_installs_every_herdr_file`: one
    `FileExists` and one `File /a "/oname=herdr\…"` per listed file, `conpty` folders created.
  - `a_sidecar_less_installer_never_stops_the_server_or_clears_herdr_in_the_install_section`:
    `HERDR_KEEP` defined; the install section has no `--stop-managed-server` and no `RMDir`
    of `herdr`; the uninstall section still has both.
  - `the_marker_must_occur_exactly_once` (in `plan/tests.rs`, on `render_installer`).
  - `a_herdr_path_with_a_dollar_sign_or_quote_is_refused`.
- The packager's handlebars still parses the rendered text (the existing `render` helper
  covers this).

### 3. Launch record and adoption

The existing start record (`crates/keitora-live/src/server/start_record.rs`, file
`server-start.json`) is an ownership guard. It is written only on macOS (`by_peers()` paths),
forgotten only there (`forget_record` returns early on Windows, `lifecycle.rs:1354`), and
pinned by tests to its exact JSON. Extending it would change its meaning and break those
guarantees.

**Files**

- New: `crates/keitora-live/src/server/build_id.rs` (reads the bundled `build-fingerprint`),
  `crates/keitora-live/src/server/launch_record.rs`. Declare both in
  `crates/keitora-live/src/server/mod.rs` beside `pub mod start_record;`. They must not call
  `Command::new` (the `choke_points` test in `server/mod.rs` scans for it).
- Changed: `crates/keitora-live/src/server/lifecycle.rs`; Windows `RealServerOps` in the same file
  (`mod real`, line 2560); `crates/keitora-live/Cargo.toml` (add `sha2 = "0.10"`; the
  lockfile already has it through keitora-bundle).
- Changed tests: `crates/keitora-live/src/server/lifecycle/mac_tests.rs` (`cfg(all(test,
  unix))`, runs on Linux CI) for adoption logic, `lifecycle/tests.rs` (`cfg(all(test, windows))`)
  for the Windows twins, and a platform-neutral `#[cfg(test)] mod tests` in each new file.

**The file `<herdr home>\server-launch.json`.** `<herdr home>` is `ServerHome::home()`
(`lifecycle.rs:613`), the same folder as `server-start.json`. One JSON object on one line (the
output of `serde_json::to_string`), UTF-8, no trailing newline, at most 4096 bytes:

```
{"version":1,"pid":<u32>,"start_time":<u64>,"fingerprint":"<64 hex>","inputs":"<64 hex>"}
```

| field | type | meaning |
|---|---|---|
| `version` | u32 | `1`. Any other value reads as "unknown", never an error. |
| `pid` | u32 | the spawned server's PID, greater than 1. |
| `start_time` | u64 | the same `ProcessFacts::start_time` the ownership checks read: Windows FILETIME ticks (100 ns since 1601); macOS microseconds since 1970 (`mac/process.rs`, `start_time`). Never 0. |
| `fingerprint` | string, optional | line 1 of the bundled `build-fingerprint`; omitted when the build has none (dev and pinned builds). |
| `inputs` | string, optional | the start-inputs digest (§5), 64 lowercase hex. |

Field order is as above. Unknown fields are ignored on read.

**New items** (`launch_record.rs`; mirror `start_record.rs`):

```rust
pub const FILE: &str = "server-launch.json";
pub const MAX: usize = 4096;
pub fn path(home: &Path) -> PathBuf;
pub struct Launch { pub id: ProcessId, pub fingerprint: Option<String>, pub inputs: Option<String> }
pub enum LaunchRecord { None, Names(Launch), Unknown(String) }   // Unknown: unreadable, too big, bad version
impl LaunchRecord { pub fn of(read: io::Result<String>) -> LaunchRecord; }
pub fn text(l: &Launch) -> String;
pub fn inputs_digest(config: &str, env: &[(&str, &OsStr)], rules: &[&str]) -> String;   // §5
```

`build_id.rs`:

```rust
pub const FILE: &str = "build-fingerprint";
pub struct BuildId { pub fingerprint: String, pub version: String }
pub fn parse(text: &str) -> Option<BuildId>;  // two lines; line 1 is 64 lowercase hex; line 2 non-empty, no control characters;
                                               // one trailing "\n" or "\r\n" is tolerated
```

`ServerHome` (`lifecycle.rs`) gains `pub fn launch_record(&self) -> PathBuf` (beside
`start_record`, line 583) and `fn bundled_build(&self, ops: &dyn ServerOps) -> Option<BuildId>`,
which reads `build_id::FILE` from `self.bin().parent()`.

**Decision: where it is written.** One place. In `spawn_and_verify` (`lifecycle.rs:1197`), in
the `ServerLife::Detached` arm, in the `Ok(started)` branch of `verify_detached`'s result
(`:1249`), call the new `fn write_launch(&self, id: ProcessId)` with `started.id()`. This
covers both platforms with no per-platform code: the Mac path has the `ProcessId` from
`spawned_id` (`:1655`) and the Windows path has the start time from
`check_detached(pid, None)` (`:1683`), and both end in `Started`. It is written **after**
verification succeeds, so a failed start leaves nothing. A failure to write is **logged
(`log::warn!`) and ignored**: the record is advisory, and its absence means "unknown".

- `write_launch` builds `Launch { id, fingerprint: bundled_build().map(|b| b.fingerprint),
  inputs: Some(self.home.start_inputs_digest()) }` and writes it with
  `ops.replace_file(&self.home.launch_record(), &launch_record::text(&launch))`.
- **Windows atomic write.** `ServerOps::replace_file` defaults to `write_file`
  (`ops.rs:93-95`), and the Windows `RealServerOps` doesn't override it. **Decision:** add
  `replace_file` to the Windows `RealServerOps` (`lifecycle.rs`, `mod real`): write
  `<path>.tmp` with `std::fs::write`, then `std::fs::rename(tmp, path)` (Rust's Windows rename
  replaces an existing file). The Mac one is `mac/socket.rs` `replace_file` (private mode).
- **Test fakes.** The Mac `Fake` (`mac_tests.rs:403`) logs `replace <path>` and stores the file.
  The Windows `Fake` (`tests.rs:283`) has no `replace_file`, so the default logs
  `write <path>`. **Decision:** give the Windows `Fake` a `replace_file` that logs
  `replace <path>` and stores the file, as the Mac one does. Tests that assert exact `Fake` logs
  on a Detached start now see one more line (`replace …server-launch.json`) before the start
  returns; update them.
- **Where it is deleted.** `forget_record` (`lifecycle.rs:1353`) is already the one function
  every stop, retire and failed start calls (`:1233, :1287, :1301, :1525, :2041, :2068`).
  **Decision:** extend it so that, **before** its `if !self.home.by_peers() { return; }`, it
  removes `server-launch.json` when the launch record names a process for which `gone(id)` is
  true. Also, `prepare()` (`:1595`) removes the launch record unconditionally, next to the
  session files: a fresh start follows, so any old one is stale. Both platforms; unlike the
  start record, which stays Mac-only.
- **It never proves ownership.** It is read only after the existing checks have adopted the
  process, and it counts only if its `pid` and `start_time` equal that process's. A record that
  doesn't match is "unknown".

**The bundled fingerprint** comes from `build-fingerprint` beside the bundled exe
(`ServerHome::bin()`'s folder). Dev and pinned builds (`--herdr-bin`, `--herdr-patched-bin`)
have no file. Then it is "unknown" and never counts as a mismatch.

**macOS: Checked, and a Decision (a change to the earlier design).**

The path the code compares is `facts.image` from `mac/process.rs` `facts` (`program_path` →
`proc_pidpath`, lines 44-55 and 208), against `ops.kernel_path(bin)` with `same_image`, which on
a Mac is exact string equality (`platform/mac_rules.rs:118`). `check_program`
(`lifecycle.rs:1472`) returns `Err` when the image is empty (`moved`) or differs. Only past that
does it call `runs_file` (`mac/process.rs:99`), which compares the device and inode of the
file mapped into the process with the one at the bundled path.

The updater swaps the `.app` with `renamex_np(RENAME_SWAP)` and then `remove_dir_all` on the old
bundle (`keitora-updater/src/bundle.rs`, `swap`, lines 83-101). The running server's executable
file therefore **moves** to the hidden staging path (`.Keitora.app.update`) and is then
**unlinked** while the process still runs. What `proc_pidpath` answers for a renamed, then
unlinked, running executable can't be read from the code or from a Windows machine. The
`runs_file` doc says the system keeps naming the old path after another file takes its place,
which is the case it was written for (a file replaced in place); a rename or an unlink may
change the answer to the new name or to nothing.

- **Checked:** the design must not rely on `same_image` passing after a swap. Either an empty
  or a renamed path ends `check_program` in `Err`, and `check_peers` then refuses with
  `NotOurs` ("quit its sessions, then end process N"), so the new app could not adopt the
  server it was built to keep.
- **Decision:** `check_program` recognises a same-build server by its records, not by its
  image. It adds a pre-check, `fn same_build_by_record(&self, id: ProcessId) -> bool`, true
  when the bundled build has a fingerprint, the launch record names `id` (same `pid` and
  `start_time`), and its fingerprint equals the bundled one. Then, in `check_program`:
  1. `uid` and `start_time` checks stay as they are.
  2. `same = !facts.image.is_empty() && same_image(facts.image, bin)`.
  3. If `!same`: when `same_build_by_record(...)` **and** (`facts.image` is empty **or** its
     last path component equals the bundled file's last path component), carry on as current.
     Otherwise return the same `Err` as today. (The file-name test keeps
     `a_replaced_server_running_another_program_is_refused_as_before` true: a server running
     `/usr/local/bin/herdr` is still refused.)
  4. `current = same && runs_file(...)`; if `!current && same_build_by_record(...)`, `current =
     true`.
  5. Return `Ok(current)`.

  Ownership stays proved by what proves it today: the private socket folders, both sockets
  served by one PID, the same user, the start record naming the process
  (`start_record::agrees` runs when `current`, `lifecycle.rs:1449-1452`), and a start time that
  hasn't changed. The image check was a fifth proof; the launch record's PID and start time
  plus the start record replace it only for a process whose build is already shown to be this
  one.
- A swap to a **different** build still reaches `Replaced` → `retire_old_build` when the old path
  survives (`recorded` by the start record, as today). If the system gives a renamed or empty
  path, it refuses as "moved", as today. That cannot happen in the in-app flow, because §4 stops
  the server before swapping when the fingerprints differ.
- **Owed:** one real macOS update with a matching build, to see the server survive and be
  adopted. Listed under Risks.
- **Checked:** the server re-executes `current_exe()` later (daemon spawn, unix handoff:
  `src/server/autodetect.rs:205-215`, `spawn_server_daemon`; `src/server/handoff.rs:68-112`,
  `spawn_handoff_import`, unix only; both in the fork). After a matching swap the file at that
  path is the identical build, so this is safe. After a non-matching swap the server is retired
  anyway.

**Windows.** `runs_file` always returns `true` (`ops.rs:74-77`), so no build is ever seen as
replaced. **Decision:** add `fn build_verdict(&self, id: ProcessId, version: Option<&str>) ->
Build` where `enum Build { Current, Replaced }`, called in `adopt` (`lifecycle.rs:1699`) in the
non-peers path **after** `verify_status` (the call at `:1744`, where the version is in hand):

1. `bundled = bundled_build()`. If `None`, `Current`.
2. If the launch record names `id` and has a `fingerprint`: `Current` if it equals
   `bundled.fingerprint`, else `Replaced`.
3. Otherwise (no record, or one without a fingerprint): if the server's reported `version` is
   `Some(v)` and `v != bundled.version`, `Replaced`; else `Current`.

`Replaced` goes through `retire_old_build(id)` and the home is then empty (`Ok(None)`, as the
Mac arm does at `:1706-1708`). With the installer change this should rarely fire. It's the
safety net for a stop that failed but returned 2, or for a hand copy.

- The "Mac only" doc comments on `adopt` (`:1692-1698`) and `retire_old_build` (`:1494-1497`)
  are updated to say both platforms.
- **Risk:** the new bundled exe sends `server stop` to an old server. If their protocols
  differ, the stop can fail. That surfaces as today's `NotOurs` ("quit its sessions, then end
  process N"). It never kills by PID.
- `--stop-managed-server` goes through `stop_found` → `adopt()` (`lifecycle.rs:2003-2017`), so a
  mismatch there retires and reports `Stopped`. That's the intended behaviour. A **match** there
  stops the server the usual way (`stop_detached`): `stop_found` is the explicit stop, and it is
  never skipped.

**Tests**

- `launch_record.rs`: `the_launch_text_is_one_line_with_the_fields_in_order`,
  `a_record_with_another_version_or_unknown_fields_reads_as_expected`,
  `a_record_over_4096_bytes_or_naming_no_process_is_unknown`,
  `an_absent_fingerprint_or_inputs_is_left_out_of_the_text`.
- `build_id.rs`: `a_two_line_file_parses`, `a_trailing_newline_is_tolerated`,
  `a_short_or_uppercase_or_one_line_file_is_not_a_build`.
- `mac_tests.rs` (module `an earlier build's server` area, lines ~1184-1320):
  - `a_swapped_server_whose_record_matches_the_bundled_fingerprint_is_adopted` (the fake's
    `same_file = false`, and again with its image empty, and again with another path ending in
    the same file name).
  - `a_swapped_server_whose_fingerprint_differs_is_retired_and_started_afresh`.
  - `a_swapped_server_with_no_launch_record_is_refused_as_before`.
  - `an_unreadable_or_foreign_image_is_refused_even_when_the_records_match` (image
    `/usr/local/bin/herdr`).
  - `a_fresh_start_writes_the_launch_record_and_a_stop_deletes_it` (check the `replace` log
    line and the stored text).
  - `a_start_writes_no_launch_record_when_it_fails`.
- `tests.rs` (Windows twins): `a_server_of_another_build_by_record_is_retired`,
  `a_server_of_another_version_with_no_record_is_retired`,
  `an_adopt_with_no_bundled_fingerprint_never_retires`,
  `a_detached_start_writes_and_a_stop_deletes_the_launch_record`.
- `lifecycle.rs`: `prepare` removes a stale launch record (either platform's fake).

### 4. In-app updater

**Files**

- Changed: `crates/keitora-app/src/updates.rs` (`ManagedServer`, `UpdateQuit::commit`),
  `crates/keitora-app/src/managed_stop.rs` (`HomeServer`),
  `crates/keitora-updater/src/install.rs` (`Pending`), `crates/keitora-updater/src/bundle.rs`
  (one public constant), `crates/keitora-live/src/host.rs` and
  `crates/keitora-live/src/server/installed.rs` (read the running build).
- Docs: the `ManagedServer` doc (`updates.rs:114-120`), `managed_stop.rs:1-5`,
  `shell/close.rs:51-63` (`quit_for_update`).

**New items**

```rust
// keitora-updater/src/bundle.rs
pub const HERDR_DIR: &str = "Contents/Resources/herdr";      // replaces the literal in KEPT_DIRS

// keitora-updater/src/install.rs, on Pending (reads the staged slot; never changes it)
pub fn staged_bundle(&self) -> Option<PathBuf>;   // Some(command.swap.staged) on macOS; None on Windows or when nothing is staged

// keitora-app/src/updates.rs
pub enum StagedHerdr {
    Installer,            // Windows: an installer program runs; it decides about the server
    Unknown,              // macOS: the staged bundle has no readable build-fingerprint
    Build(String),        // macOS: the staged bundle's fingerprint
}
impl StagedHerdr { pub fn of(pending: &Pending) -> StagedHerdr; }
pub trait ManagedServer {
    /// Stop the server for an update, or leave it when the staged build is the one it runs.
    fn stop_for_update(&self, staged: &StagedHerdr) -> Result<(), String>;
}
```

`StagedHerdr::of` calls `pending.staged_bundle()`: `None` → `Installer`; `Some(dir)` → read
`dir.join(HERDR_DIR).join("build-fingerprint")` through `keitora_live::server::build_id::parse`:
`Some(b)` → `Build(b.fingerprint)`, else `Unknown`.

`UpdateQuit::commit` (`updates.rs:146`) becomes: check staged (as today), `let staged =
StagedHerdr::of(&self.pending);`, `self.server.stop_for_update(&staged)?;`, `self.pending.commit()`.
`NoManagedServer` (`updates.rs:124`) and the test `Server` (`focus/tests/shell.rs:698`) take the
new parameter.

**Decision: `HomeServer::stop_for_update(&self, staged)`** (`managed_stop.rs:47`):

- `Installer` → `Ok(())`, nothing stopped. The new installer decides (below).
- `Build(fp)` → read the running build; if it is `Some(r)` and `r == fp`, `Ok(())` and log
  `update: the terminal server keeps running (same build)`. Otherwise stop as today.
- `Unknown` → stop as today.

"Stop as today" is the existing body: `host.stop_for_update()` when this run has a host, else
`stop_installed(...)`.

**The running build.** Two new read-only functions, both returning
`Option<String>` (the launch record's fingerprint) only when the record names a process that
runs now (`ops.process(pid)` alive with the same `start_time`):

- `LiveHost::running_build(&self) -> Option<String>` (`host.rs`, next to `stop_for_update` at
  `:165`), for a run with a host. It reads through its server's ops and home.
- `keitora_live::server::installed::running_build(settings: &RunSettings, pin: Option<PathBuf>)
  -> Option<String>` (next to `stop_installed`, `installed.rs:62`), for the `host: None` path
  (`managed_stop.rs:47-56`). It builds the installed server's home the way `stop_installed`
  does, and reads the record.

- **Windows:** the installer is opaque, so the app stops nothing. The installer's own check (§2)
  runs after `CheckIfAppIsRunning` and calls the installed exe's `--stop-managed-server` only
  when the build changed. That's the path a manual install already takes
  (`installer.nsi:478-484`).
  **Assumption:** `--stop-managed-server` from the installed exe works with the app closed.
  It runs today on every manual install, after `CheckIfAppIsRunning` has closed the app. To be
  confirmed in Testing with an in-app update on a Test home where the build changed.
- **macOS:** the staged `.app` sits at `staging_path(installed)` (`bundle.rs:64`) once Install is
  clicked; the swap itself runs after the quit (`SpawnDetached::run`, `install.rs:172`). If the
  stop is skipped, the swap replaces the bundle under the running server and §3 adopts it.
- **Decision (Refine 1):** the banner says "Installing may restart the terminals" on both
  platforms. `restarts_terminals` is set at window open (`boot.rs`, the `if detached_server`
  block at line 812-814), and nothing is staged until Install is clicked, so an exact statement
  isn't possible without release metadata (Out). The text changes in `banners/update.rs:200-203`
  (`banner_of`) to `Keitora {version} is available. Installing may restart the terminals.`
- Docs and tests that assume the app always stops first are updated:
  - `focus/tests/shell.rs`: `the_server_stops_then_the_install_is_committed` (line 743) splits
    into a Windows case (`StagedHerdr::Installer`: `stops == 0`, committed) and a macOS case
    (stops unless the staged fingerprint equals the running one); the other two
    (`a_server_that_won_t_stop_keeps_the_app_open`, line 764;
    `a_failed_quit_after_an_apply_can_be_retried`, line 784) use a staged macOS-shaped bundle so
    the stop still runs;
  - `banners/update.rs:543` (the `restarts_terminals: true` fixture) and `banners/tests.rs:345`
    (`server: Box::new(updates::NoManagedServer)`).

**Tests**

- `install.rs` (module at line ~453): `the_staged_bundle_is_the_swap_s_staged_path_and_an_installer_has_none`,
  `nothing_staged_has_no_staged_bundle`.
- `updates.rs` (new `#[cfg(test)] mod tests`): `an_installer_stages_installer`,
  `a_staged_bundle_with_a_fingerprint_file_is_a_build`,
  `a_staged_bundle_without_one_is_unknown`.
- `managed_stop.rs`: `an_installer_stage_stops_nothing`,
  `a_staged_build_equal_to_the_running_one_stops_nothing`,
  `a_staged_build_different_from_the_running_one_stops_it`,
  `an_unknown_stage_or_unknown_running_build_stops_it` (the existing
  `a_run_without_a_home_has_nothing_to_stop_for_an_update` is updated to pass a stage).
- `keitora-live`, `host_tests.rs`: `running_build_reads_the_launch_record_of_a_live_server`,
  `running_build_ignores_a_record_of_another_or_a_dead_process`.

### 5. Start-inputs drift

The digest must cover only inputs that are fixed for a given app build and home. Anything taken
from the launching process would drift on every launch.

**Files**

- Changed: `crates/keitora-live/src/server/launch_record.rs` (the digest),
  `crates/keitora-live/src/server/lifecycle.rs` (`ServerHome::start_inputs_digest`, `Started`,
  the adopt arm of `spawn_and_verify`),
  `crates/keitora-live/src/host.rs` and `crates/keitora-live/src/sessions/host.rs`
  (`HostStatus`), `crates/keitora-live/src/sessions/mod.rs` (`Server`, `start_step`, `view_of`,
  `stopped`), `crates/keitora-surfaces/src/types.rs` (`DaemonInfo`),
  `crates/keitora-app/src/banner_store.rs`, `crates/keitora-app/src/banners/mod.rs`,
  `crates/keitora-app/src/banners/recovery.rs` (or a sibling), `crates/keitora-app/src/ids.rs`.

**Decision: the digest.** `inputs` is the lowercase hex SHA-256 of this text, UTF-8:

```
keitora-server-inputs 1\n
config <N>\n
<the config.toml text exactly as prepare() writes it, N bytes>\n
env <NAME>=<value>\n          (one line per name in INPUT_ENV that is set, in INPUT_ENV order)
scrub <rule>\n                (one line per entry of SCRUB_RULES, in order)
```

- The config text is `rules.server_config(shell)` (`lifecycle.rs:1611`). `N` is its byte length,
  in decimal, so the text can't be confused with what follows. It includes the resolved default
  shell, which is stable per machine, and a changed shell is a real config change.
- `INPUT_ENV` is this constant, in this order (`launch_record.rs`):

  ```rust
  pub const INPUT_ENV: [&str; 6] = [
      "XDG_CONFIG_HOME", "XDG_STATE_HOME", "HERDR_CONFIG_PATH", "HERDR_SOCKET_PATH",
      "KEITORA_PANE_ENV", "HERDR_MACOS_SERVER_CONTEXT",
  ];
  ```

  Values come from `ServerHome::server_env()` (`lifecycle.rs:651`, the `HerdrEnv::set` list) by
  exact name; `HERDR_MACOS_SERVER_CONTEXT` comes from `MAC_CONTEXT` (`:108`) when
  `by_peers() && life == Detached` (it is set on the command, not in `set`, `:665-667`).
  `KEITORA_PANE_ENV` is present only when the settings ask for `PaneEnv::Process` (`:520`). A
  value is `OsStr::to_string_lossy`. Names not set are skipped.
- `SCRUB_RULES` is this constant, in this order:

  ```rust
  pub const SCRUB_RULES: [&str; 5] = [
      "HERDR_*", "KEITORA_PERF_*", "KEITORA_*", "GIT_*",
      "XDG_DATA_HOME,XDG_CACHE_HOME,XDG_RUNTIME_DIR under the keitora home",
  ];
  ```

  They mirror `is_stripped_var` (`herdr.rs:137`), `PERF_VAR_PREFIX` (`herdr.rs:132`),
  `is_scrubbed` (`lifecycle.rs:328`) and the `other_xdg` rule (`herdr.rs:207-215`). A test
  compares each constant entry with the function it mirrors, so a rule change can't skip the
  digest.
- **Excluded:**
  - values copied from the launching process: `KEITORA_PANE_XDG_*` (`hand_user_xdg`,
    `lifecycle.rs:317-324`), macOS `SHELL` (`:529-531`), `PATH` from the login shell (`None`
    until the first start), the working directory, and the **remove list computed from the
    inherited environment** (`herdr.rs:208-218`, `lifecycle.rs:513-518`);
  - per-pane values (the managed CLI folder on PATH, `NoDefaultCurrentDirectoryInExePath`). An
    adopted server's **new** panes get the new app's values (`lifecycle.rs:2235-2310`,
    `create`); existing panes keep theirs.

**New functions**

```rust
// launch_record.rs
pub const INPUT_ENV: [&str; 6];  pub const SCRUB_RULES: [&str; 5];
pub fn inputs_digest(config: &str, env: &[(&str, &OsStr)]) -> String;   // uses SCRUB_RULES inside
// lifecycle.rs
impl ServerHome { pub fn start_inputs_digest(&self) -> String; }        // config text + the INPUT_ENV values
```

**Decision: how drift is detected and where it lives.**

- `Started` (`lifecycle.rs:909`) gains `pub inputs_changed: bool`. Every `Started { … }` literal
  gets `inputs_changed: false` (`check_peers` `:1462`, the Windows arm of `adopt` `:1745`,
  `verify_start` `:1647`, `verify_detached` `:1685`, and the test fixtures).
- In `spawn_and_verify`'s adopt arm (`:1207`), after `adopt()` returns `Some(s)`, set
  `s.inputs_changed = true` when the launch record names `s.id()`, has `inputs`, and the stored
  `inputs` differs from `self.home.start_inputs_digest()`. A missing `inputs`, a record that
  doesn't name the process, or an unreadable one counts as no drift, so the first launch after
  this ships doesn't prompt.
- `HostStatus` (`sessions/host.rs:34`, derives `Default`) gains `pub restart_advised: bool`.
  `LiveHost::start` (`host.rs:218`) sets it from `started.inputs_changed`; `status()` (`:249`)
  and the fakes leave it `false`.
- `Server` (`sessions/mod.rs:195`) stores it: `start_step` (`:728`) copies
  `status.restart_advised` in the `Ok` arm; `stopped()` (`:1138`) and the `Err` arm clear it.
  `view_of` (`:1207`) sets `DaemonInfo.restart_advised` in the connected arm.
- `DaemonInfo` (`keitora-surfaces/src/types.rs:387`) gains
  `#[serde(default)] pub restart_advised: bool`, set `false` in `never_started()` (`:424`).
  Constructors that don't use `..DaemonInfo::never_started()` get the field: `keitora-demo/src/scenario.rs:470`,
  `keitora-live/src/sessions/dock.rs:109` (test), `keitora-app/src/banners/recovery.rs:324` (test).
  It reaches the app as `Event::DaemonStatus(DaemonInfo)`, which `start_step` already sends
  (`sessions/mod.rs:752`).

**UI.** A dismissible banner strip, drawn **after** the recovery strip (`banners/mod.rs`,
`strips.extend(self.recovery_strip(...))` at line 812; add `restart_strip` beside it):

- Text: **"The terminal server can restart to apply new settings. Agent sessions resume; other
  terminal programs end."** Buttons: **Restart** and a dismiss (x).
- State: `BannerStore` (`banner_store.rs:45`) gains `pub restart_advised: bool` and
  `pub restart_dismissed: bool`. `BannerStore::hears` (`:100`) also accepts
  `Event::DaemonStatus(_)`; `apply_event` sets `restart_advised` from it (and clears
  `restart_dismissed` when it goes `false`). `BannerController::seeds` (`:219`) also returns
  `keitora.sessions.daemon_status()` as a third seed, applied like `seed_recovery`.
- Dismiss is **not persisted**: it hides the strip for this app run. If the server is still
  stale at the next app start, the strip shows again.
- Visible when `restart_advised && !restart_dismissed` and the daemon state is `Connected`.
  Restart is **disabled** while `!can_restart_now(phase, false)` (`banners/recovery.rs:13`),
  the same rule the Settings button follows. New ids in `ids.rs`: `RESTART_ADVISED` (the
  Restart button) and `RESTART_ADVISED_DISMISS`; `landing_id` (`banners/mod.rs:178`) lists the
  strip's first button after recovery's resume and before the update notes.
- **Decision (a change to the earlier design):** Restart emits a new
  `BannerStackEvent::RestartServer` (`banners/mod.rs:71`, beside `AgentUpdate`). The shell, which
  owns the model, answers it with `model.update(cx, |m, cx| m.restart_daemon(true, cx))`
  (`model.rs:1011`), the same call and confirm the Settings drawer's Restart uses
  (`settings/daemon.rs:94-97`). That keeps one restart path and one confirm. The rail's Restart
  button stays offline-only.
- **Checked (assumption resolved): what `Sessions::daemon_restart` does on a healthy server.**
  `RealBackend::daemon_restart` (`keitora-live/src/real/surface/sessions.rs:118`) refuses when
  there is no home server, when held (`refuse_held`), or when recovery is `Restarting`,
  `Reconciling` or `Resuming`; otherwise it calls `Sessions::user_restart`
  (`sessions/mod.rs:2356`), which issues a new generation and sends `Event::UserRestart` to
  recovery. In `Healthy` the machine runs `process_user_restart`
  (`keitora-core/src/recovery/machine.rs:1491`): it freezes who was mid-turn, clears the queue,
  sets the gate bypass (no breaker, no memory check) and emits
  `StartServer { stop_first: true, how: Restart }`. The executor calls
  `Sessions::recovery_start` (`sessions/mod.rs:766`):
  1. `host.stop()`: the server's `server stop`, so **every pane in the server ends**: agents
     (mid-turn too), plain shells, running builds. The pane map is cleared.
  2. `start_step` → `host.start()` → `Server::ensure` → `spawn_and_verify`: nothing answers, the
     home is empty, `prepare()` rewrites `config.toml` and deletes the session files, and a new
     server spawns (writing a fresh launch record, so the strip goes away).
  3. Recovery reconciles (`Sessions::reconcile`, `:790`): the new server isn't an adopted one, so
     `take_back` forgets the recorded panes and everything in `recovery_plan` (the flags'
     `to_resume()`: sessions marked `live` and not terminated, `flags.rs:177`) is owed a resume.
     Each is launched again through the ordinary launch path in its worktree's conversation
     (`resume_one`, `:931`), the active project's first.
  - **So:** agent sessions that were running are **resumed** (not continued mid-turn: the turn
    in progress is cut). Shell-only panes and anything running in a pane that isn't a flagged
    agent session (builds, servers, a plain terminal) **end and are not restored**. The banner
    text says so.

**Tests**

- `launch_record.rs`: `the_inputs_digest_is_a_sha256_of_the_pinned_text` (fixed config and env,
  expected hex pinned), `the_digest_changes_with_the_config_or_a_fixed_env_value`,
  `the_digest_ignores_values_copied_from_the_launching_process`,
  `the_scrub_rules_mirror_the_scrub_functions`.
- `mac_tests.rs` and `tests.rs`: `an_adopt_of_a_server_started_with_the_same_inputs_raises_nothing`
  (including with different inherited `XDG_*`, `GIT_*`, `KEITORA_*` and `PATH` values),
  `an_adopt_after_the_config_text_changed_raises_restart_advised`,
  `an_adopt_with_an_older_record_without_inputs_raises_nothing`,
  `a_fresh_start_raises_nothing`.
- `host_tests.rs`: `the_status_of_a_start_carries_restart_advised`.
- `sessions` tests (the module that already tests `view_of`/`start_step`):
  `the_daemon_info_says_restart_advised_after_an_adopt_with_drift_and_clears_on_stop`.
- `keitora-surfaces/src/types.rs` tests (near line 994): `a_daemon_info_without_restart_advised_reads_false`.
- `keitora-app/src/banners/tests.rs`: `the_restart_strip_shows_only_while_advised_and_connected`,
  `its_restart_is_disabled_while_recovery_is_busy`, `dismiss_hides_it_for_the_run_and_a_new_false_status_clears_the_dismissal`,
  `restart_emits_the_stack_event`. A shell test in `focus/tests/` that the event reaches
  `restart_daemon`.

### 6. Sidecar-less bundles

**Decision:** on Windows, `keitora-bundle` refuses to bundle without `--sidecar-dir` /
`KEITORA_SIDECAR_DIR` unless `--no-sidecar` is given. The macOS bundle already refuses
(`require_sidecar`, `plan.rs:327-336`).

**keitora-bundle** (`tools/keitora-bundle`; the arguments are parsed by hand in `main.rs`
`parse`, lines 22-41, not by clap):

- `run.rs` `Options` (line 13) gains `pub no_sidecar: bool` (default `false`).
- `main.rs` `parse` gains the arm `"--no-sidecar" => o.no_sidecar = true,` (a flag with no
  value). The module doc (line 1) and the usage text mention it.
- `plan::require_sidecar` (`plan.rs:327`) becomes
  `require_sidecar(host: Host, given: Option<Sidecar>, no_sidecar: bool)`:
  - `given.is_some() && no_sidecar` → error "`--no-sidecar` and a sidecar folder were both given".
  - `given.is_none() && host == MacOs` → the existing error (a macOS bundle can't opt out; if
    `--no-sidecar` was given the text adds "`--no-sidecar` is for Windows dry runs only").
  - `given.is_none() && host == Windows && !no_sidecar` → new error: "a Windows bundle must ship
    keitora-herdr: build it with `python3 scripts/herdr-fork-build.py` and pass
    `--sidecar-dir` (or set `KEITORA_SIDECAR_DIR`), or pass `--no-sidecar` for a dry run that
    ships none".
  - otherwise `Ok(given)`.
- `run.rs` (`:114`) passes `o.no_sidecar`. A no-sidecar Windows bundle renders `HERDR_KEEP` (§2).
- The error is raised in `run`'s first step (`:99-114`), before anything is built.

**Scripts**

- `scripts/bundle.ps1` (param block at line 16): add `[switch]$NoSidecar`; after the
  `$SidecarDir` line (28) add `if ($NoSidecar) { $bundleArgs += '--no-sidecar' }`. Update the
  header comment (lines 1-12) with `pwsh scripts/bundle.ps1 -NoSidecar   # bundle without
  keitora-herdr (a dry run only)`.
- `scripts/release-dry-run.ps1` already has `-NoSidecar` (line 26) and skips the sidecar build
  (`:72`). Add, in the `$bundleArgs` hashtable (line 69): after the `if (-not $NoSidecar) {…}`
  block, `if ($NoSidecar) { $bundleArgs.NoSidecar = $true }` (a hashtable splat passes a switch).
- `.github/workflows/release.yml`, job `windows-build` (lines 241-293), step **Bundle the app
  (unsigned)** (`:265-270`). Today:

  ```
            $sidecar = @()
            if (Test-Path sidecar) { $sidecar = @('-SidecarDir', (Resolve-Path sidecar).Path) }
            pwsh scripts/bundle.ps1 -Jobs 4 @sidecar
  ```

  becomes:

  ```
            $sidecar = @('-NoSidecar')
            if (Test-Path sidecar) { $sidecar = @('-SidecarDir', (Resolve-Path sidecar).Path) }
            pwsh scripts/bundle.ps1 -Jobs 4 @sidecar
  ```

  The `sidecar` folder exists only when the `sidecar` job reported `hosted == 'true'`
  (`:259-263`), so an unhosted fork gets `-NoSidecar`. Tag builds are unchanged: the
  `windows-release` job (`:369`, `bundle.ps1` at `:439`) always has a sidecar, since the
  `sidecar` job refuses a tag without a hosted fork (`:121-124`).
- `release-dry-run.ps1`'s own check (`:86`) is unchanged.

**Tests** (`tools/keitora-bundle/src/main.rs` tests, lines 166-243; `plan/tests.rs`)

- `main.rs`: `the_no_sidecar_flag_is_read` (extends `flags_are_read_and_unknown_ones_refused`
  and `the_defaults_build_at_four_jobs_without_a_sidecar`, which also asserts
  `no_sidecar == false`).
- `plan/tests.rs`: `a_windows_bundle_without_a_sidecar_is_refused_unless_it_opts_out`,
  `a_macos_bundle_cannot_opt_out`, `opting_out_and_giving_a_sidecar_together_is_refused`.
- `plan/installer_tests.rs`: covered by `a_sidecar_less_installer_never_stops_…` (§2).
- The `release.yml` change has no test; the CI dry run exercises it.

## Dependencies

- None on open tasks. No fork change, no pin bump.
- New crate dependency: `sha2 = "0.10"` in `crates/keitora-live/Cargo.toml` (already in the
  lockfile).

## Risks

- **Windows file locks on a changed build** are unchanged from today. The stop runs before
  `RMDir /r`, and a server that won't stop aborts the install (exit 1).
- **Windows without a launch record** (an older build's server): the safety net compares the
  server's reported version with the bundled one. A server whose version differs is retired,
  which is right: it is a different build. The same version keeps it.
- **Installed content trusted by name.** NSIS checks the fingerprint and that each file exists,
  not their bytes, and the app doesn't re-hash at start. Hashing about 27 MB on every start
  costs time for a very rare case. A corrupted exe with an intact fingerprint survives installs
  until someone deletes `herdr\`, which is no worse than today between installs.
- **The protocol of a retire on Windows** (§3): a failed stop is refused and explained, never
  forced.
- **Drift false positives.** If the digest picks up anything per-launch, every start prompts.
  Tests pin the digest's inputs. An adopt with nothing changed must show no prompt, including
  with different inherited `XDG_*`, `GIT_*` and `KEITORA_*` values.
- **The first upgrade into this build restarts once**: there's no installed `build-fingerprint`
  and no launch record yet. After that, matching builds keep the server running.
- **Template rendering** moves herdr out of cargo-packager's generic loop. A rendering bug could
  ship an installer missing herdr files. The in-process check (§2) asserts that every staged
  file has a `File` line, on every Windows bundle, including the dry run.
- **macOS swap, unverified on hardware.** What the kernel reports for a running executable after
  `RENAME_SWAP` and removal of the old bundle can't be checked here. §3 doesn't depend on it.
  Owed: one macOS update between two builds with the same fingerprint, checking that the server
  PID is unchanged and the new app adopts it.
- **Launch record loss.** If the record can't be written, the build is "unknown" and a later
  install on macOS stops the server as today. The failure costs a restart, never a wrong adopt.

## Refine log

1. **2026-12-07, pass 1** (automated reference check, fork/packager check, logs):
   - **Old question 3 answered: adoption already works on Windows.** On Dec 3, app starts at
     17:02, 17:04, 17:16 and 17:57 UTC logged no fresh server start. Every fresh start since
     fits a reboot (Dec 7 9:06 AM), an install, or the Dec 6 crash loop.
   - **Old question 2 decided: no `reload_config`.** It doesn't apply
     `session.resume_agents_on_restore` or `onboarding` live (fork `app/mod.rs:440`, `:852-1055`).
   - **Old question 1 decided: "may restart" on both platforms.** On macOS too: nothing is
     staged until Install is clicked.
   - **Launch record:** extending `server-start.json` became a separate `server-launch.json`,
     because the start record is Mac-only, ownership-bearing and pinned by tests.
   - **Fingerprint:** a shared function became keitora-bundle-only. The app only reads the file.
   - **Installer:** splitting `resources` became a rendered template, because cargo-packager has
     no custom data.
   - **Inputs digest:** narrowed to fixed rules. The computed remove list and the XDG, SHELL and
     PATH carriers drift per launch.
   - **`release.yml`'s sidecar-less `windows-build` path** was added to scope.
   - **The `plan::sidecar` statement** was corrected: requiring `files` is new work.
   - **The Windows record-vs-version rule** made consistent.
2. **2026-12-07, pass 2** (hardening for implementation): references re-read against the
   branch; the two open assumptions resolved (see "Singletonize changes"); file formats, names
   and signatures, test names and script and workflow text written out.

## Open questions

None blocking. One check is owed on hardware, not a design question: the macOS update with a
matching build (Risks).

## Singletonize changes

Adjustments to the earlier design made while resolving its two assumptions and filling gaps:

1. **macOS adoption no longer depends on the process's image path after a swap** (§3). The
   earlier design kept `check_program`'s `same_image` check and only reached the inode
   comparison on a match. That path is not safe after `RENAME_SWAP` plus removal of the old
   bundle: the image may be renamed or empty, and either makes `check_program` return `Err`.
   `check_program` now accepts a same-build server by the launch record (fingerprint, PID and
   start time), with the start record still proving ownership.
2. **`user_restart` on a healthy server** (§5) stops it, starts it with a fresh `prepare()` and
   resumes only flagged agent sessions. Shell-only panes and other running programs end. The
   restart banner's text says so, and the earlier text ("restart to apply new settings") is
   replaced.
3. **The banner's Restart goes through the shell and the model's `restart_daemon`** (§5), not a
   direct backend call, so the confirm and the watched-restart toasts stay the same as in
   Settings.
4. **Windows `RealServerOps` gains an atomic `replace_file`** (§3) (temp file and rename). The
   default was a plain write.
5. **One write site for the launch record** (after verification in the detached arm), and
   deletion through the existing `forget_record` plus `prepare()` (§3). `KillOnClose` servers
   write none.
6. **`plan::sidecar` verifies the sidecar's files against `build-info.json`'s hashes** (§1),
   and `Sidecar` carries the parsed info and the fingerprint. The earlier text only asked it to
   read `files`.
7. **`herdr` leaves the packager's `resources` on Windows only** (§2). The Mac bundle still
   needs it there.
8. **The "open the installer's file list" check is replaced by an in-process check of the
   rendered script** (§2), because no tool here reads an NSIS installer.
9. **`keitora-live` gains the `sha2` dependency** (§Dependencies).

## Complexity

**Medium-to-large.** About 20 files:
- keitora-bundle (fingerprint, template rendering, refusal, `plan::sidecar`);
- the NSIS template;
- keitora-live (launch record, build id, adopt on both platforms, inputs digest, host status,
  Windows `replace_file`);
- keitora-surfaces (`DaemonInfo`);
- keitora-app (updater stop decision, banners, banner store, restart-available strip);
- keitora-updater (`Pending::staged_bundle`, `HERDR_DIR`);
- the scripts, `release.yml` and `packaging/README.md` ("Updates" and "One unit": the sentence
  "The app stops its own managed server before the installer runs." becomes "On macOS the app
  stops its managed server before swapping the bundle unless the new bundle carries the same
  keitora-herdr build; on Windows the installer stops it only when the build changed.");
- tests in each.

Skip Fracture. Keep Singletonize. Run a light Loss check.
