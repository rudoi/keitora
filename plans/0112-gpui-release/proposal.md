# #112 — Release pipeline parity for the GPUI app

**Task:** #112 (lane C). **Branch:** `llm/<user>/keitora/0112-gpui-release` from `gpui-poc` `97d3b060`.
**Depends on:** #106 (bundle), #110 (CI), #111 (updater), #126 (bundled keitora-herdr). **ADR:** 0002 (preview
identity and channel).

## Goal

A GitHub Actions release for the GPUI app that mirrors the Tauri app's `release.yml`: a tag builds,
bundles and signs on Windows and macOS, signs the updater artifacts and a `latest.json` with the same
minisign key, and makes a **draft** GitHub release, with the bundled keitora-herdr sidecar on Windows.
Validated locally by a dry run that makes every artifact and verifies every signature with a throwaway
key. Nothing is published, tagged or pushed by this task.

## What exists (verified on `gpui-poc` `97d3b060`)

- **`release.yml` (Tauri):** tags `v*`; secret-free `build-windows`/`build-macos` for PRs, schedules and
  dispatches, and tag-only `build-*-release` jobs in the `release` environment (secrets detected as bare
  `true`/`false`, never echoed); macOS identity import + trust + SHA-1 pin; `check-updater-sig.ts`
  against the committed pubkey; a `publish` job (tag push only) that creates or updates the release
  from the artifacts. `actions/*` only; release cache saved only by scheduled/manual runs on `main`.
- **`gpui-release-check.yml` (#110):** a non-gating Windows release build of the GPUI app on pushes to
  `main`; `scripts/ci-local.ps1` runs pinned actionlint 1.7.12 over every workflow.
- **The bundle tool (`gpui-bundle`, #106/#126):** builds, packages (NSIS; app + DMG on macOS), signs as
  far as the env allows (Authenticode by thumbprint or command; codesign + notarization), signs the
  updater payloads **through cargo-packager before the publish rename** (so the `.sig` names the built
  file and no version), publishes `KeitoraPreview_<v>_x64-setup.exe`, `KeitoraPreview_<v>_aarch64.dmg`,
  `KeitoraPreview.app.tar.gz` with a summary, and ships the sidecar from `-SidecarDir`.
- **The updater (#111):** reads `latest.json` from the rolling **published prerelease** `gpui-preview`;
  every signature must carry `file:<published name>\tversion:<v>` in its trusted comment, verified after
  the signature (`keitora_gpui_updater::verify`); `latest.json` is uploaded last.
- **The sidecar (#126):** `scripts/herdr-fork-build.py` builds the pinned fork (`scripts/herdr-fork.json`;
  `repo` empty: the fork isn't hosted) with Zig 0.16.0 pinned by sha256; the bundle refuses a sidecar
  that isn't the pinned build; Authenticode on `keitora-herdr.exe` was left to this task.

## Design

### D1. A workflow of its own: `.github/workflows/gpui-release.yml`

- **Triggers:** tags `gpui-v*` (the Tauri `v*` pattern never matches them, and `release.yml`'s `v*`
  doesn't match `gpui-v*`), `workflow_dispatch`, and `pull_request` on the GPUI release's own files (a
  PR proves the build without secrets). No schedule (the GPUI release cache is kept warm by
  `gpui-release-check.yml`'s pushes; recorded).
- **Jobs**, after `release.yml`'s split:
  - `sidecar` (Windows): checks out the fork at the pinned commit from `scripts/herdr-fork.json`'s
    `repo`; restores the Zig toolchain and caches (`actions/cache`, keyed on the Zig version and the
    fork's `vendor/libghostty-vt.vendor.json`); runs `herdr-fork-build.py`; uploads the sidecar. With
    no `repo` it fails on a tag with a clear message ("host the fork …") and is skipped otherwise.
  - `build-windows` (no secrets) and `build-windows-release` (tag, `release` environment): download the
    sidecar when there is one; on the tag job, Authenticode-sign `herdr\keitora-herdr.exe` and verify
    (not re-sign) the ConPTY files when Windows signing secrets exist, refresh `build-info.json`'s hash;
    run `gpui-bundle --sidecar-dir`; on the tag job, sign the updater artifact and check its key.
  - `build-macos` / `build-macos-release`: the same as Tauri's (identity import, trust, SHA-1 pin,
    notarization key file), running `gpui-bundle`; no sidecar on macOS yet (#107).
  - `draft` (tag push only, both release builds succeeded): downloads the artifacts, writes
    `latest.json` (D3) and creates or updates a **draft** release named after the tag.
  - Tag/version check: `gpui-v<version>` must equal `gpui/app/Cargo.toml`'s version.
- Secrets: the same layout (`TAURI_SIGNING_PRIVATE_KEY*`, `MACOS_*`, `APPLE_API_*`, vars
  `MACOS_SIGNING_*`) plus the Windows Authenticode inputs #106 already reads
  (`KEITORA_WINDOWS_CERT_THUMBPRINT` / `KEITORA_WINDOWS_SIGN_COMMAND`, with a PFX secret imported into the
  runner's store for the thumbprint route). Detected as bare `true`/`false`; never printed.

### D2. Updater signatures the updater accepts

`gpui-bundle` signs the **published** files itself, after the rename, with the minisign key
(`TAURI_SIGNING_PRIVATE_KEY`, text or path, + password), writing `<published>.sig` = base64 of the
minisign signature with the trusted comment `timestamp:<unix>\tfile:<published>\tversion:<v>`. It then
verifies each with `keitora_gpui_updater::verify` against the app's embedded public key (or
`KEITORA_UPDATER_PUBKEY` for a dry run), so a wrong key fails the bundle, the way
`check-updater-sig.ts` does for Tauri. cargo-packager still makes the `.app.tar.gz`; its own `.sig` files
are dropped.

### D3. `latest.json` and the channel

- Written in the draft job from the published names and their `.sig` files: `version`, `notes` (the
  release notes file or a default line), `pub_date` (RFC 3339), and `platforms.windows-x86_64` /
  `darwin-aarch64` with `url` = `https://github.com/rudoi/keitora/releases/download/gpui-preview/<asset>`.
  A small TypeScript module with tests (`scripts/gpui-release.lib.ts`, like `release.lib.ts`).
- The draft release carries the installer, the dmg, the tarball, the `.sig` files and `latest.json`.
- **Publishing stays the human's:** a documented promotion copies the draft's assets onto the rolling
  `gpui-preview` **published prerelease**, `latest.json` last (a `workflow_dispatch` job `promote`,
  in the `release` environment, given the tag; the human runs it). This task never runs it.

### D4. The fork's location is one value

`scripts/herdr-fork.json`'s `repo` is the fork's clone URL. Empty (today) means "not hosted": the
workflow's `sidecar` job fails on a tag with "the keitora-herdr fork is not hosted: set `repo` in
scripts/herdr-fork.json", and `herdr-fork-build.py` gains `--fork` defaulting to that `repo`, with the
same message when both are missing and a clear one when the clone fails.

### D5. Local dry run: `scripts/gpui-release-dry-run.ps1`

Runs the same steps as the workflow on this machine, into `target\gpui-release-dry-run\`:
1. a throwaway minisign key pair in a temp dir (`gpui-bundle keygen`, a dev-only subcommand), never in
   the repo;
2. the sidecar (`herdr-fork-build.py --fork <checkout>`; skipped with `-NoSidecar`);
3. `gpui-bundle` with the sidecar and the throwaway key (`KEITORA_UPDATER_PUBKEY` = its public key);
   Authenticode skipped (no secrets);
4. `latest.json` from the published set;
5. every signature verified again against the throwaway public key, and `latest.json` read back through
   the updater's own manifest parser.
It never installs, tags, pushes or publishes, and deletes the key with its temp dir.

## Owed to the human

Hosting the fork (sets `repo`); the Windows Authenticode certificate and secrets; the first real tag
run and the promotion to `gpui-preview`; a check that the draft's assets match the dry run's.

## Sequence

1. `gpui-bundle` signs the published updater files (D2) + verify + `keygen`; tests with throwaway keys.
2. `herdr-fork.json` `repo` + the build script's default and messages (D4).
3. `latest.json` builder (TS + tests) and its CLI (D3).
4. `gpui-release.yml` (D1) + actionlint.
5. The dry run script (D5); run it.
6. Docs: packaging README, CONTRIBUTING's release notes for the preview, owed list.

## Revisions after the refine review (binding; they replace D1–D5 where they conflict)

- **V1. The workflow runs once the GPUI app is on `main`.** `main` has no `gpui/`, `workflow_dispatch`
  only works from the default branch, and a `gpui-v*` tag on a `gpui-poc` commit would publish that
  history. So: the workflow is written and linted here and first runs after the human lands the GPUI app
  on `main` (owed, and it gates every other owed release item). Builds are cold until then: timeouts are
  generous (Windows 120 min, macOS 150 min). **Promotion** to `gpui-preview` is its own
  `workflow_dispatch` workflow, `gpui-promote.yml`, which likewise only runs from `main`.
- **V2. One `.sig` per payload.** cargo-packager makes `KeitoraPreview.app.tar.gz` only while signing
  it (`sign_outputs`), and its `.sig` carries no version. The bundle keeps calling `sign_outputs` when it
  has the key (to get the tarball), **deletes the packager's `.sig` files before publishing**, then signs
  the published copies (D2). A test checks exactly one `.sig` per payload, with the `file:`/`version:`
  comment.
- **V3. The fork's location is a URL passed straight to the build script.** No `actions/checkout` step:
  `herdr-fork-build.py --fork <repo>` clones a path or URL itself. The fork must be readable without a
  token (public); a private host would need a read secret, owed with the hosting decision.
- **V4. Zig and cargo caches keyed on the pin.** `actions/cache` on `target/keitora-herdr/<id>/work/{zig,
  zig-cache,target}` with the key `hashFiles('scripts/herdr-fork.json')` (the commit, Zig version and sha
  are all in it); the script's default `--out` is that fixed folder.
- **V5. Sidecar Authenticode through the bundle's own plan.** A new `gpui-bundle sign-file <path>` signs
  one file with the same Authenticode choice the bundle uses (thumbprint or command), finding `signtool`
  under the Windows Kits folder; the release job imports the PFX secret into `Cert:\CurrentUser\My` for
  the thumbprint route. The summary records whether the sidecar was signed (the old "shipped as given"
  note changes). The ConPTY files are verified with `signtool verify /pa`, never re-signed.
- **V6. The dry run is Windows-only, and checks with the updater's own code.** It makes the Windows
  artifacts (installer, `.sig`, sidecar) and a `latest.json` with the Windows entry; macOS is proven by
  CI. A `gpui-bundle check-release <dir> --updater-pubkey <key>` subcommand reads `latest.json` with the
  updater's manifest parser and verifies every listed signature with its verifier.
- **V7. The draft can never become the Tauri channel's "latest".** `gh release create --draft
  --prerelease --latest=false --verify-tag`.
- **V8. GPUI's own conditions and group.** Job conditions test `refs/tags/gpui-v`; concurrency is
  `gpui-release-${{ github.ref }}`.
- **V9. Cache prefix `cargo-gpui-release`** (never the Tauri `cargo-release` entry).
- **V10. Sidecar availability as a step output.** The `sidecar` job's first step reads `repo` from the pin
  and sets an output; the release jobs require it on a tag, the others continue without a sidecar; the
  downstream conditions check `needs.sidecar.result` explicitly, like `release.yml`'s `publish`.
- **V11. minisign directly.** `minisign = "0.7"` (already in the lock) becomes a normal dependency of the
  bundle tool, to write the custom trusted comment; the key is always opened with `Some(password)` (with
  `None` minisign prompts on stdin and would hang CI).
- **V12. The public-key override is a flag, not an env var:** `--updater-pubkey`, only the dry run passes
  it; CI checks against the app's embedded key.
- **V13. Release notes** come from `gpui/release-notes/<version>.md` when present, else
  "Keitora Preview <version>.".
- **V14. Tags** are created by a human (`git tag gpui-v<version>` matching `gpui/app/Cargo.toml`); no
  helper here.

Refine was one cycle: the review changed mechanisms (how files are signed, named and cached), not the
design's shape, so a second review wasn't needed.

## Sequence (replaces the one above)

1. `gpui-bundle`: sign the published updater files (V2, V11), verify against the embedded key or the
   flag (V12), `keygen`, `sign-file` (V5), `check-release` (V6); tests with throwaway keys.
2. Pin `repo` + the build script's default and messages (V3, V4).
3. `latest.json` builder (TS + tests) and its CLI (V13).
4. `gpui-release.yml` + `gpui-promote.yml` (V1, V7–V10) + actionlint.
5. The dry run script (V6); run it.
6. Docs and the owed list.
