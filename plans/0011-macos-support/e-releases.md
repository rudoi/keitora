# Phase E: Mac releases, updates, docs and the hands-on checklist

This phase makes `release.yml` build, sign, notarize and publish a Mac release next to the
Windows one, and makes every place that assumes "two files" know about five. It ends with the
docs and a fresh checklist for a person to fill in.

Read `proposal.md` section 7 first. Phase A (`a-safe-base.md`) already did these, so do not
repeat them: replace the DMG step with our own `hdiutil` step, make the bundle refuse a release
without the helper, check the executable permission in the bundler and the updater, set macOS
12.0, and add a Mac build to `release-check.yml`. Before you start, read `a-safe-base.md` and
write down the names Phase A gave its new functions. You will call them below. If a name is
missing, stop and ask.

## Hard rules for this phase

- **No step publishes, tags, pushes or runs a workflow.** You edit files and run local tests.
  Nothing here needs a secret. Steps that need the release secrets are in "Steps for the user".
- Never print, read or paste a secret value. Only secret and variable *names* appear in files.
- No plan or task ids in code, comments or commit messages. Use plain Conventional Commits.
- Placeholder names only in tests and docs: `Example Co`, `ABCDE12345`, `x`, `proj`.
- Windows behaviour must not change. Every Windows test that passes now must still pass.

## What exists today (checked in the files)

| Fact | Where |
|---|---|
| `release.yml` has jobs `version`, `sidecar` (Windows runner), `windows-build`, `windows-release`, `publish`. `publish` needs `[version, windows-release]` and requires exactly two files. | `.github/workflows/release.yml` |
| v0.5.2 had Mac jobs `build-macos` and `build-macos-release`. `git show v0.5.2:.github/workflows/release.yml` shows them (lines 184 to 420). | git history |
| The bundle already makes the Mac app, DMG and `Keitora.app.tar.gz`, signs the app with `APPLE_SIGNING_IDENTITY`, notarizes the DMG when `APPLE_API_KEY`, `APPLE_API_ISSUER` and `APPLE_API_KEY_PATH` are all set, and signs the published payloads with `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`). | `tools/keitora-bundle/src/plan.rs` (`signing`, `env`), `run.rs` |
| `mac_checks` runs only when an identity is set. `verify_app` checks `codesign --verify --deep --strict`, that the requirement names the bundle id, and (if notarized) `spctl` and `stapler validate`. It does not check who signed. | `tools/keitora-bundle/src/mac.rs` |
| `publish_name` gives `Keitora_<v>_aarch64.dmg` and `Keitora.app.tar.gz` on Mac. `is_updater_payload` signs `-setup.exe` and `.app.tar.gz`. | `plan.rs`, `release.rs` |
| `keitora-bundle check-release` checks only the Windows installer and its `.sig`. | `src/release_check.rs`, `src/main.rs` |
| `keitora-bundle keygen --out <dir>` writes `updater.key` and `updater.pub`; the password is `dry-run`. | `src/main.rs` |
| `scripts/herdr-fork-build.py` already builds on macOS Apple silicon (host `macos-aarch64`, macOS 12.0) and writes `target/keitora-herdr/<build_id>/sidecar/herdr/keitora-herdr`. | `scripts/herdr-fork-build.py`, `scripts/herdr-fork.json` |
| The updater requires `Contents/Info.plist` and `Contents/MacOS/keitora-app`, and every file the installed app has in `Contents/MacOS` and `Contents/Resources/herdr`. | `crates/keitora-updater/src/bundle.rs` |
| The Mac secrets of v0.5.2 (names only): secrets `MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_P8`, `APPLE_API_KEY`, `APPLE_API_ISSUER`; variables `MACOS_SIGNING_SHA1`, `MACOS_SIGNING_IDENTITY`. The updater secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` already work for Windows. | v0.5.2 `release.yml`, `CONTRIBUTING.md` at v0.5.2 |
| The "two files" assumption lives in: `release.yml` (`publish`), `scripts/release-version.lib.ts` (`windowsAssets`, `releaseAssets`), its test file, `scripts/release-version.ts` (`checkRelease`), `tools/keitora-bundle/src/release_check.rs`, `tools/keitora-bundle/tests/tauri_updater.rs` (`the_release_job_s_mixed_release_serves_both_platforms`), and text in `.claude/commands/release.md`. | those files |

## What the proposal says that the code contradicts

1. The proposal puts `scripts/release.ts` on the "two-file rule" list. It has no such rule. It
   has one comment (line 3) that already says "Windows and macOS installers", and
   `release.lib.ts` prints "builds and publishes the installers". Both stay true. Step 9 only
   reviews the comment.
2. The proposal says the release environment "still has settings with the names the old Mac job
   used". Nothing in the repo can show that. Only `git show v0.5.2:...` shows the names. Treat
   it as unknown until the user checks (see "Steps for the user").
3. `scripts/macos-signing-secrets.sh` and `scripts/build-dmg.sh` were deleted from the tree. The
   `CONTRIBUTING.md` of today has no Mac signing section at all, so the docs step writes one.
4. The proposal says "require Apple's chain and our team", but no Team ID is stored anywhere in
   the repo. This phase adds one new setting for it (decision 3).
5. `tauri_updater.rs` already builds a Mac tarball fixture in `publish()`, but its release-job
   test says "macOS releases are paused". That test must change from "Windows only" to five files.

## Decisions (already made, do not reopen)

1. **Job names.** Keep `sidecar` (Windows) and `windows-build`/`windows-release` as they are.
   Add `sidecar-macos`, `macos-build` (no secrets, not a tag) and `macos-release` (tag only,
   `environment: release`). Same two-job split as Windows, for the same reason.
2. **Runner.** `macos-latest`, as v0.5.2 used. Each Mac job's first step fails unless
   `uname -m` is `arm64`, because the published DMG name uses the host's architecture.
3. **Team check.** One new repository variable, `MACOS_TEAM_ID` (the 10-character Apple Team
   ID). The workflow passes it to the bundle as `KEITORA_MAC_TEAM_ID`. Do not use
   `APPLE_TEAM_ID`: the bundle deliberately clears that name before the packager runs.
4. **When the signer check runs.** Only when the bundle notarizes (a release). A local build
   signed with a self-signed identity keeps today's checks. A release now needs a Developer ID
   Application identity. The v0.5.2 branch that trusted a self-signed certificate on the runner
   is dropped, not copied.
5. **Passing the helper between jobs.** One tar file, never a folder. `upload-artifact` can drop
   the executable bit; a tar keeps it.
6. **PR build.** Unsigned app, throwaway updater key from `keitora-bundle keygen`, checked with
   that key's public half. It calls `cargo run -p keitora-bundle` directly, not `bundle.ps1`,
   so it needs no PowerShell on the runner.
7. **Publish.** Needs `version`, `windows-release` and `macos-release`, all `success`, and
   exactly five files. A Windows-only release can no longer publish.
8. **Time limits.** `sidecar-macos` 90 minutes. `macos-build` 120. `macos-release` 150 for the
   job and 110 for the bundle step (it does two notarizations back to back, each allowed 30
   minutes by `--timeout 30m` in `mac.rs`, plus a cold build). Certificate import step 5.
   Every other step keeps the job limit.
9. **Where the check lives.** `keitora-bundle check-release` and
   `scripts/release-version.ts --check-release` both gain a `--platform windows|macos|all`
   choice. Default `all`. Each build job checks its own platform; `publish` checks `all`.

## Steps

Do them in this order. Run the step's checks before the next step. A "per-crate check" is the
three commands under "Check commands" below for the crate you touched.

### Step 1: the file list in the TypeScript library

Files: `scripts/release-version.lib.ts`, `scripts/release-version.lib.test.ts`.

- Add `macAssets(version)` returning `Keitora_<v>_aarch64.dmg`, `Keitora.app.tar.gz` and
  `Keitora.app.tar.gz.sig`, in that order.
- Add a type `Platform = "windows" | "macos" | "all"` and make `releaseAssets(version,
  platform = "all")` return Windows then Mac for `all`, and one list for the others. The
  default is all five files.
- Fix the header comment: remove "macOS releases are paused".
- Tests (same file):
  - `macAssets("0.6.0")` equals the three names above.
  - `releaseAssets("0.6.0")` has five names, no duplicates, and `releaseAssets("0.6.0",
    "windows")` equals `windowsAssets("0.6.0")`.
  - The Mac tarball name has no version in it (the updater looks for the exact name
    `Keitora.app.tar.gz`; ADR 0002 says so).
- Do not touch the `release.yml` tests yet; step 10 does that. They will fail on the "ships
  Windows only" and `publish` tests until then, which is fine, but run only the lib tests now.

Check: `yarn vitest run scripts/release-version.lib.test.ts -t "release's files"`, then
`yarn typecheck` and `yarn lint`.

### Step 2: the TypeScript command

Files: `scripts/release-version.ts`.

- Accept `--check-release <dir> --version <v> [--platform windows|macos|all]`. Refuse any
  other platform word with exit code 2 and the usage line.
- `checkRelease` loops over `releaseAssets(version, platform)`.
- Update the usage text at the top of the file.
- Tests: there is no test file for the command itself. Put the argument parsing in a small pure
  function in `release-version.lib.ts` (`parsePlatform(word)`) and test it in the lib test file:
  accepts the three words, rejects `linux`, rejects the empty string.

Check: `yarn vitest run scripts/release-version.lib.test.ts -t "platform"`.

### Step 3: `check-release` knows the Mac files

Files: `tools/keitora-bundle/src/release_check.rs`, `src/main.rs`.

- Give `check_release` a `Platforms` argument (`Windows`, `MacOs`, `All`), parsed from
  `--platform`. Default `All`.
- Windows part: unchanged.
- Mac part, in order:
  1. The three published Mac files exist (`publish_name(Host::MacOs, version, "aarch64", ...)`
     gives the DMG and tarball names).
  2. The tarball's `.sig` verifies with `check_signature` for the name `Keitora.app.tar.gz`
     and the version.
  3. The tarball unpacks with the updater's own code: call
     `keitora_updater::bundle::stage(tarball, <temp>/staged, <temp>/installed)` where
     `<temp>/installed` is an empty folder. That runs the same path and link guards and the
     `REQUIRED` check the real update runs. Then run Phase A's executable-permission check on
     the staged folder (the name is in `a-safe-base.md`). Clean the temp folder.
  4. Also confirm `Contents/Resources/herdr/keitora-herdr` is in the staged bundle (the helper
     must travel inside the update).
- The returned list of names grows to match what was checked.
- Update the `main.rs` header text and the `check-release` usage string.
- Tests, in `release_check.rs` (build the fixtures with `tempfile` and a throwaway key, like
  the existing tests; build the tarball with the `tar` and `flate2` crates the updater uses,
  adding them to `[dev-dependencies]` of `keitora-bundle` only if not already there):
  - A good Mac folder passes and the returned names are the five (with `All`).
  - A tarball signed for another version fails. Signed with another key fails.
  - A tarball with no helper fails with a message naming the helper.
  - A tarball whose helper has mode `0644` fails (Unix only: `#[cfg(unix)]`).
  - A tarball with a path that climbs out (`../x`) fails (the updater's guard).
  - A folder missing the DMG fails.
  - `--platform windows` ignores a missing Mac file and `--platform macos` ignores a missing
    Windows file.
- `main.rs` tests: the new flag parses; `linux` is refused.

Per-crate check: `keitora-bundle`.

### Step 4: update the frozen updater test

File: `tools/keitora-bundle/tests/tauri_updater.rs`.

- Rewrite `the_release_job_s_mixed_release_serves_both_platforms` so it builds all five
  published files (reuse `publish()`), reads the publish job's `files=(` list with
  `release_job_files`, and asserts it lists exactly those five. Remove the "macOS is told, not
  broken" assertion. Replace it with: `tauri_installs(&p, MacArm64)` succeeds and returns the
  `Keitora.app.tar.gz` URL, and the app's own `latest::assess` for `Platform::MacArm64` returns
  the same asset name.
- Fix the doc comment above it (it says "Windows only ... paused").
- Add one test, `a_windows_only_release_is_refused_for_mac_users_not_called_up_to_date`: build a
  release with only the two Windows files and assert the Tauri path for `MacArm64` gives an
  error containing "release has no macOS arm64 installer". It documents why publish must need
  both platforms. (The proposal notes v0.5.2 Mac users would see an update error; this keeps
  that fact in a test.)
- `release_job_files` finds `\n  publish:\n` and the first `files=(`. It needs the five-glob
  list to keep that exact shape (step 9 does).
- Add a comment on the test file's header: this test uses fake file contents, so it proves the
  names and signatures only. The real unpack-and-start check is the hands-on checklist item
  "update from v0.5.2".

This step cannot pass until step 9 edits `release.yml`. Write it now, run it after step 7.

### Step 5: stricter signer check in `mac.rs`

Files: `tools/keitora-bundle/src/mac.rs`, `plan.rs`, `run.rs`.

Design: pure functions that read text, so they test on every host, plus the existing thin
command wrappers.

- `plan.rs`: add `pub const MAC_TEAM_ID: &str = "KEITORA_MAC_TEAM_ID";` to the `env` module and
  a field `mac_team: Option<String>` on `Signing`. `signing()` reads it. When `notarize` is
  true and the team is missing or not exactly 10 characters of `A-Z0-9`, return an error naming
  `KEITORA_MAC_TEAM_ID`. Add the field to the `Debug` output as a bool (never the value).
- `mac.rs`: add
  - `pub fn signer_problem(dv: &str, team: &str) -> Option<String>`: reads the text of
    `codesign -dvv` (it prints on stderr; `cmd::output` already joins both streams). Returns a
    message when any of these is false: `TeamIdentifier=<team>` is present and equal; the
    first `Authority=` line starts with `Developer ID Application:` and ends with `(<team>)`;
    an `Authority=Developer ID Certification Authority` line is present; an `Authority=Apple
    Root CA` line is present; the code directory flags include `runtime` (hardened runtime,
    which Apple needs for notarization).
  - `pub fn requirement_problem(dr: &str, team: &str) -> Option<String>`: the requirement
    from `codesign -dr -` must contain `anchor apple generic` and `certificate
    leaf[subject.OU] = ` followed by the team (with or without quotes).
  - `verify_app(app, notarized)` becomes `verify_app(app, check: &Check)` where `Check` holds
    `notarized: bool` and `team: Option<String>`. When a team is set, run both new checks on:
    the app, `Contents/MacOS/keitora-cli`, and `Contents/Resources/herdr/keitora-herdr`.
    (`plan::CLI_BUNDLED` and `plan::SIDECAR_DIR`/`SIDECAR` hold those names; use them.) Skip a
    path that does not exist only for the helper when no sidecar was bundled; with a team set a
    missing helper is an error.
  - Update `verify_dmg_app`, `verify_tarball_app` and `mac_checks` in `run.rs` to pass the
    `Check` through. `mac_checks` builds it from `signing.notarize` and `signing.mac_team`.
- Samples for the tests: write them in the shape of Apple's output, with the placeholders
  `Example Co` and `ABCDE12345`. The shapes below are from memory; the hands-on checklist item
  "capture a real `codesign -dvv`" must confirm them. If a real sample differs, fix the parser
  and the sample together.

```
Identifier=com.keitora.dispatch
CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=30+7 location=embedded
Authority=Developer ID Application: Example Co (ABCDE12345)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
TeamIdentifier=ABCDE12345
```

- Tests, in `mac.rs`:
  - The sample above passes with team `ABCDE12345`.
  - Each of these fails with a message naming what is wrong: a different team; a missing
    `TeamIdentifier`; an `Authority=Apple Development:` leaf (not Developer ID); a self-signed
    leaf (`Authority=Keitora Local Signing`, no Apple root); no `runtime` flag; an authority
    list in the wrong order (leaf not first).
  - `requirement_problem` passes on a real-shaped Developer ID requirement and fails on
    `identifier "com.keitora.dispatch"` alone, on a cdhash requirement, and on the wrong OU.
  - A team string is never found in an error that prints a secret: errors may print the team
    (it is public) but never any env var other than names.
- Tests, in `plan/tests.rs` (the existing tests live there): notarize with no team errors;
  team lower case errors; team of 9 characters errors; no notarize and no team is fine; the
  `Debug` output holds no team value.

Per-crate check: `keitora-bundle`.

### Step 6: the helper job for macOS in `release.yml`

File: `.github/workflows/release.yml`.

Add `sidecar-macos` after `sidecar`:

- `runs-on: macos-latest`, `timeout-minutes: 90`, first step fails unless `uname -m` is
  `arm64`.
- Reuse the same "Read the fork pin" and "Require a hosted fork" steps. Do not copy the Python
  pin reader by hand twice: the Windows job already outputs `hosted` and `id`; have the Mac job
  `needs: sidecar` and read `needs.sidecar.outputs.hosted` and a new output `id` (add `id` to
  the `sidecar` job's `outputs`, it is already printed to `$GITHUB_OUTPUT`). If the fork is not
  hosted the Windows job already failed a tag; on other runs the Mac job is skipped by `if:
  needs.sidecar.outputs.hosted == 'true'`.
- Cache: same shape as the Windows job, with the key `keitora-herdr-${{ runner.os }}-${{
  hashFiles('scripts/herdr-fork.json') }}`. `runner.os` differs, so the entries do not clash.
  Same rule for saving (`SAVE_RELEASE_CACHE`).
- Build: `python3 scripts/herdr-fork-build.py --jobs 4`.
- Pack: `tar -C target/keitora-herdr/$ID/sidecar -cf "$RUNNER_TEMP/keitora-macos-sidecar.tar" .`
  then run `tar -tvf` on it and fail unless the line for `herdr/keitora-herdr` shows an
  executable mode (starts with `-rwx`). Upload that one file as the artifact
  `keitora-macos-sidecar`, `if-no-files-found: error`, `retention-days: 14`.
- Comment above the job: why a tar (upload-artifact can lose the executable bit).

### Step 7: the Mac PR build in `release.yml`

Add `macos-build`:

- `if: ${{ !startsWith(github.ref, 'refs/tags/v') }}`, `needs: sidecar-macos`, `runs-on:
  macos-latest`, `timeout-minutes: 120`. No `environment:`, no `secrets.` anywhere in the job
  (a test in step 10 checks this).
- Steps: checkout, arm64 check, `setup-rust` with `key-prefix: cargo-release`, `setup-node-yarn`,
  download the `keitora-macos-sidecar` artifact, unpack with `mkdir sidecar && tar -xf
  keitora-macos-sidecar.tar -C sidecar`.
- Make a throwaway key: `cargo run -q --locked -p keitora-bundle -- keygen --out
  "$RUNNER_TEMP/dry-key"`.
- Bundle, unsigned: with `TAURI_SIGNING_PRIVATE_KEY="$RUNNER_TEMP/dry-key/updater.key"`,
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD=dry-run` (the bundle accepts a file path as the key; see
  `plan::key_material`), run `cargo run -q --locked -j 4 -p keitora-bundle -- --jobs 4
  --sidecar-dir sidecar --updater-pubkey "$RUNNER_TEMP/dry-key/updater.pub"`. None of the
  `APPLE_*` variables are set, so the bundle is unsigned, and the bundle's own refusal of a
  missing helper and its permission check (Phase A) run here.
- Check the result with the two commands: `cargo run -q --locked -p keitora-bundle --
  check-release target/keitora-bundle/$VERSION $VERSION --platform macos --updater-pubkey
  "$RUNNER_TEMP/dry-key/updater.pub"` and the TypeScript `--check-release ... --platform macos`.
  Read `$VERSION` from the bundle folder: the job has no `version` output on non-tag runs, so
  read it with `yarn --silent tsx scripts/release-version.ts --app-version` (add that small
  mode in step 2 (a `--app-version` flag, with a test): it prints `version=<crate version>` for any ref). If you prefer not to add a
  mode, use the single directory found under `target/keitora-bundle/` and fail when there is
  not exactly one.
- Upload `target/keitora-bundle/<version>` as `keitora-macos-unsigned` (14 days). It carries a
  throwaway signature, so never reuse the artifact name `keitora-macos`.
- Save the cargo cache only on `SAVE_RELEASE_CACHE`, trim `target/keitora-bundle`, like
  `windows-build`.
- Add the PR path filters this needs to the `pull_request.paths` list: `scripts/release-version.ts`
  (not listed today) and `scripts/herdr-fork-build.py` is already there. Keep the list in
  sorted groups as it is.

### Step 8: the Mac release job in `release.yml`

Add `macos-release`. Copy the shape from v0.5.2 (`git show v0.5.2:.github/workflows/release.yml`)
but with these changes:

- `if: startsWith(github.ref, 'refs/tags/v')`, `needs: [version, sidecar-macos]`, `runs-on:
  macos-latest`, `timeout-minutes: 150`, `environment: release`.
- Do not copy v0.5.2's "Check the tag matches the app version" step: the `version` job does it.
- Keep v0.5.2's "Require the signing configuration" step, with these names only:
  secrets `MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_P8`,
  `APPLE_API_KEY`, `APPLE_API_ISSUER`, `TAURI_SIGNING_PRIVATE_KEY`; variables
  `MACOS_SIGNING_SHA1`, `MACOS_TEAM_ID` (new). Each check is an expression that gives a bare
  `true` or `false`, so no secret reaches the shell. The error text for a missing name points
  to the new CONTRIBUTING section (step 12).
- Keep "Import and trust the signing identity" (5-minute limit) but cut the self-signed branch
  (decision 4): only the Apple-issued branch stays, with its intermediate-certificate download.
  An unsupported issuer already exits 1; keep that. Keep the 40-character SHA-1 check and the
  `security find-identity ... | grep` pin. Keep `KEITORA_KEYCHAIN` written to `$GITHUB_ENV`
  (path only).
- Download and unpack the helper tar as in step 7.
- The bundle step (`timeout-minutes: 110`), env from v0.5.2 plus the new team:
  `APPLE_SIGNING_IDENTITY: ${{ vars.MACOS_SIGNING_SHA1 }}` (codesign accepts the hash),
  `KEITORA_MAC_TEAM_ID: ${{ vars.MACOS_TEAM_ID }}`, `TAURI_SIGNING_PRIVATE_KEY` and
  `_PASSWORD`, `APPLE_API_KEY_P8`, `APPLE_API_KEY`, `APPLE_API_ISSUER`. In the script, keep
  v0.5.2's notary-key handling: `export APPLE_API_KEY_PATH="$RUNNER_TEMP/notary/AuthKey_${APPLE_API_KEY}.p8"`,
  a `trap` that removes `$RUNNER_TEMP/notary`, `mkdir -m 700`, write the file under `umask
  077`, then `unset APPLE_API_KEY_P8`. Replace the old `bash scripts/build-dmg.sh` line with
  `cargo run -q --locked -j 4 -p keitora-bundle -- --jobs 4 --sidecar-dir sidecar`. Never set
  Tauri's certificate-import variable (v0.5.2's comment explains why; keep it).
- Collect: copy the DMG, `Keitora.app.tar.gz` and its `.sig` from `target/keitora-bundle/$VERSION`
  (not from `target/release/bundle`; that was the old layout) into `$RUNNER_TEMP/keitora-macos`.
  `VERSION` comes from `needs.version.outputs.version`. Then run both check commands from step 7
  with `--platform macos` and no `--updater-pubkey` (so the app's embedded key is used).
- Keep v0.5.2's "Check the updater signature's key" step on `Keitora.app.tar.gz.sig`
  (`scripts/check-updater-sig.ts`).
- Upload as artifact `keitora-macos`, `if-no-files-found: error`.
- Keep the final `Delete the signing keychain` step with `if: always()`.
- Never save the cache here (same rule as `windows-release`).

### Step 9: publish needs both platforms

In `publish`:

- `needs: [version, windows-release, macos-release]`; the `if:` also requires
  `needs.macos-release.result == 'success'`. Update the comment (it says "the signed Windows
  build" only).
- Download `keitora-windows` into `windows` and `keitora-macos` into `macos`.
- `files=(` lists, in this order, one glob per line:
  `windows/Keitora_*_x64-setup.exe`, `windows/Keitora_*_x64-setup.exe.sig`,
  `macos/Keitora_*_aarch64.dmg`, `macos/Keitora.app.tar.gz`, `macos/Keitora.app.tar.gz.sig`.
  The count test becomes `-ne 5` and the message "Expected exactly five release files".
- Before uploading, run `yarn --silent tsx scripts/release-version.ts --check-release` on a
  folder holding all five (copy them flat into `$RUNNER_TEMP/all`) with `--platform all`, and
  `cargo run -p keitora-bundle -- check-release ... --platform all` too. That needs checkout,
  Rust and Node in `publish`; add them. The publish job then also proves the pair together.
- Keep the create/upload/edit logic and flags exactly as they are (`--latest`,
  `--draft=false`, `--prerelease=false`).
- Update the header comment of the whole file (it says Windows only and "macOS releases are
  paused"). Mention five files and the two environments' jobs.

Now run the frozen updater test from step 4: `cargo test -p keitora-bundle --locked --test tauri_updater`.

### Step 10: tests that read `release.yml`

File: `scripts/release-version.lib.test.ts`.

- Replace "ships Windows only" with "ships both platforms": jobs `sidecar-macos`, `macos-build`
  and `macos-release` exist; `route` and the old `build-macos` names do not.
- Extend the "signs only on a tag" test to the Mac pair: `macos-release` has `environment:
  release`, `startsWith(github.ref, 'refs/tags/v')`, the names `MACOS_CERTIFICATE_P12`,
  `APPLE_API_KEY_P8`, `MACOS_TEAM_ID`, `secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and
  `--check-release`; `macos-build` has the negated condition, no `environment:` and no
  `secrets.`.
- Add: `macos-release` never uses `actions/cache/save` or `save-rust-cache`; its bundle step
  and import step both carry `timeout-minutes`; no job uses a runner label other than the three
  expected ones; every `uses:` line starts with `actions/` or `./` (the file's own rule).
- Add: both Mac jobs and `sidecar-macos` refer to the tar (`.tar`), and none uploads a folder
  that holds `keitora-herdr` (search for the artifact paths).
- Rewrite "publishes the installer and its signature..." to "publishes all five files": the
  globs match `releaseAssets("0.6.0")` one to one, the count is 5, and `needs` lists both
  release jobs and checks both `result == 'success'`.
- Update the `needs` assertions in "checks the tag against the app crate".
- Names and secrets are checked as text only. No secret value is read.

Check: `yarn test`, `yarn typecheck`, `yarn lint`, `yarn format:check`.

### Step 11: other places with the old rule

- `scripts/release.ts`: line 3 already says "Windows and macOS installers". Leave it. Read the
  header once and fix anything that says Windows only. `scripts/release.lib.ts` text
  ("publishes the installers") stays true; do not change it, so its tests keep passing.
- `.claude/commands/release.md`: replace "publishes the Windows installer" with "publishes the
  Windows installer and the Mac DMG and update file, and only publishes when both platforms
  build"; delete the note "macOS releases are paused ..."; add a note: the run takes
  about two hours because the Mac job notarizes twice, and a tag whose Mac job fails publishes
  nothing (re-run the failed jobs on that tag).
- `scripts/release-dry-run.ps1` is Windows-only by design and stays. Add one line to its header
  saying the Mac dry run is the PR build's steps (step 7), run by hand on a Mac.

### Step 12: docs

Make these edits. Plain words. Remove every "macOS releases are paused" sentence.

- `README.md`: Setup (line 35) says Windows only and paused; say Windows and Mac (Apple
  silicon), link the Releases page, and note the DMG is signed and notarized. Line 70 says
  "Apple Silicon and Intel" for herdr installs; leave it. The `macOS` bullet near line 101
  becomes "Download the DMG from the Releases page, drag Keitora to Applications. Intel Macs
  are not supported." Keep the build-from-source line.
- `CONTRIBUTING.md`:
  - "Releases" section: the `release.yml` paragraph lists the new jobs and five files; remove
    the paused sentence; say a tag publishes only when both platforms built.
  - "One-time signing setup": add the Mac names to the table: secrets `MACOS_CERTIFICATE_P12`,
    `MACOS_CERTIFICATE_PASSWORD`, `APPLE_API_KEY_P8`, `APPLE_API_KEY`, `APPLE_API_ISSUER`;
    variables `MACOS_SIGNING_SHA1`, `MACOS_SIGNING_IDENTITY` (the full name; no workflow reads
    it now, so say it is for people), `MACOS_TEAM_ID`.
  - Add a short "Notarization" section (what the key is, where to make it in App Store Connect,
    that Apple shows the `.p8` once, the three `gh secret set` lines with placeholders for the
    values) and a line on how to rotate the certificate. Take the facts from `git show
    v0.5.2:CONTRIBUTING.md`, lines 186 to 280, but not the self-signed text.
  - Restore the upload helper: `git show v0.5.2:scripts/macos-signing-secrets.sh >
    scripts/macos-signing-secrets.sh`, read it once, and check it only sets the names in the
    table. If it sets a name not in the table, update the table or the script. The user runs it.
  - Say the `MACOS_TEAM_ID` is the 10-character Team ID shown in the Apple Developer account and
    in the certificate's subject.
- `packaging/README.md`: the published-names row (line 22) drops "macOS releases are paused";
  the build text says `create-dmg` (line 50): Phase A removed it, so check what it says now and
  keep it true; the Signing table (lines 61 to 71) drops "the release workflow builds Windows
  only while macOS releases are paused" and gets a row for `KEITORA_MAC_TEAM_ID` (needed when
  notarizing; checks the signer); describe the signer checks (Apple chain, Team ID, hardened
  runtime on the app, the CLI and the helper) next to the three-copies paragraph (line 78);
  replace the "What isn't automated" bullet (line 216) with: the release itself, installing
  and the hands-on checklist are by hand.
- `docs/architecture.md` (lines 193 to 202): replace "(Windows only)" with both platforms and
  five files, add the two Mac jobs, remove the paused bullet.
- `docs/adr/0002-gpui-preview-identity-and-update-channel.md`: do not rewrite history. Add an
  "Amendment (Mac release)" block at the end: a release now carries five files; the Mac
  update file is `Keitora.app.tar.gz`; the paused line is superseded. Delete the old paused
  bullet from the previous amendment.
- A repo check, not a new test: `git grep -n -i "paused"` must show nothing about macOS
  releases afterwards. `git grep -nE '#[0-9]{3,4}' -- <changed files>` must be empty (plan
  files are exempt).

### Step 13: the hands-on checklist

New file: `plans/0011-macos-support/checklist.md`. Use `plans/0107-gpui-macos-linux/smoke.md`
as the source, but write it fresh. That file uses names that no longer exist
(`keitora-gpui`, `KEITORA_GPUI_DATA_DIR`, `keitora-gpui-bundle`, `Keitora Preview`,
`gpui-v`, `gpui/packaging/README.md`, `cargo run -p keitora-gpui`, `--terminals managed`), and
a Linux section that is out of scope. Do not copy those.

Keep, in new words, the checks that still apply: Metal first frame; dark and light; reduced
motion; typing feel; Dock badge and its count past nine; the menu bar items; Cmd-Q with live
sessions; Cmd-W then Dock relaunch; second launch hands off to the first; login shell `PATH`
when launched from the Dock; app from a mounted DMG is refused for managed terminals with a
message; app dragged to Applications works; updater swap and reopen without the single-instance
lock turning the new copy away.

Add what this plan needs (each as a checkbox with room for "pass / fail + notes", and a header
that says who ran it, on which macOS and Mac, and from which build):

1. Setup: always use a throwaway Keitora home; never the live one; a Mac without developer
   tools for the DMG install test (a second user account or a clean machine).
2. Install: DMG from the release, drag, first open shows only the normal download prompt.
3. Terminals, agents and quit/reopen items from the proposal's "Done when" list, one line each.
4. A copy of real data: run the upgrade on a throwaway home holding a copy of real sessions
   (the user supplies the copy; scrub names before pasting any output).
5. **Update from v0.5.2:** install v0.5.2 from its release, open it, let it find the new
   release (or point it at a test server), install, confirm: it reopens; settings carried over;
   the old sessions restarted on the new server; no old process left; the helper is in the new
   app and runs.
6. **Update from the new version to a later one**, and the helper survives.
7. **Signing facts**, with the exact commands in the checklist:
   `codesign -dvv` and `codesign -dr -` on the app, the CLI and the helper (paste scrubbed
   output into step 5's test samples if they differ from the samples there); `spctl --assess
   --type execute --verbose`; `xcrun stapler validate` on the app and the DMG; `spctl
   --assess --type open --context context:primary-signature -v` on the DMG.
8. Screen recording permission survives an update (the designated requirement is stable).
9. The by-hand list from the proposal section 5: menus, shortcuts, copy and paste, other
   languages, Dock badge, notifications, full screen, dark mode, reduced motion, several
   displays, screen capture permission, sleep and wake, VoiceOver, Option keys.
10. Another herdr server on the machine is never touched.
11. Result table at the bottom: a line per item, a total, and the build it was run on.

Do not run anything to produce the file. Do not claim any item passed.

### Step 14: the end of the phase

Run once, in this order, from the repo root:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets --locked -- -D warnings`
3. `cargo test --workspace --locked`
4. `yarn typecheck && yarn lint && yarn format:check && yarn test`
5. `git grep -nE '#[0-9]{3,4}' -- <every file you changed outside plans/>` is empty.
6. `git grep -n -i "macOS releases are paused"` is empty outside `plans/`.
7. Read your own diff for secret values (there should be only names).

Windows must also pass the same on the Windows CI leg. Note which tests cannot run on this Mac
(the Windows-only ones) and say so in the commit message body.

## Check commands (per crate and for scripts)

| What you touched | Run |
|---|---|
| `tools/keitora-bundle` | `cargo fmt -p keitora-bundle --check`, `cargo clippy -p keitora-bundle --all-targets --locked -- -D warnings`, `cargo test -p keitora-bundle --locked` |
| `scripts/*.ts` | `yarn typecheck`, `yarn lint`, `yarn format:check`, `yarn vitest run scripts/release-version.lib.test.ts` |
| `release.yml` or any workflow | `yarn vitest run scripts/release-version.lib.test.ts` and `cargo test -p keitora-bundle --locked --test tauri_updater`. If `actionlint` is on your PATH, run it on the changed file (do not install it). |
| Docs and plans | the two `git grep` checks in step 14 |

## What cannot be tested without the release secrets

These can only be proved by a tag run, in the `release` environment, by the user:

- That the certificate and its password import, and `MACOS_SIGNING_SHA1` matches it.
- That the certificate is a Developer ID Application one (the signer check refuses anything
  else), and that `MACOS_TEAM_ID` is its Team ID.
- That Apple accepts the App Store Connect key, and that both notarizations (the app inside the
  packager, then the DMG) are accepted. Whether the packager notarizes the app on its own
  depends on its `APPLE_API_*` handling; the first tag run shows it.
- That the nested helper and the CLI carry the hardened runtime and a secure timestamp.
- That `TAURI_SIGNING_PRIVATE_KEY` signs the Mac tarball with the key installed copies trust.
- That the real `codesign -dvv` text matches the samples in the signer-check tests.
- The five-file publish itself.

## Steps for the user (nothing here is done by the agent)

1. Check the `release` environment has the names listed in "What exists today" (the settings
   page shows names, not values). Add `MACOS_TEAM_ID` as a repository variable. Confirm the
   `release` environment is still limited to `v*` tags.
2. Confirm the certificate is a Developer ID Application one. If it is the old self-signed
   one, make a Developer ID certificate first and re-run `scripts/macos-signing-secrets.sh`.
3. Merge Phase E, then open a pull request that touches a release file and watch the three PR
   jobs (`sidecar-macos`, `macos-build`, plus the Windows ones). This needs no secrets.
4. Cut a release when ready (`yarn release`). It tags and pushes, so only the user does it.
5. After the run: fill in `checklist.md` from a real install of the DMG.
6. If the first tag run fails in signing or notarization, fix forward and re-run the failed
   jobs on that tag (nothing is published until all of them pass).

## Open decisions for the user

- Is a Developer ID certificate available, or must it be made? (Decision 4 assumes yes.)
- `MACOS_TEAM_ID` as the new variable name (decision 3). Change it if you prefer another.
- Whether to keep `macos-latest` or pin an exact Mac image so a runner update cannot change
  the toolchain between releases.
