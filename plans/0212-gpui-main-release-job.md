# 0212 — The main-identity release job

On `v*` tags from the cutover version on, `release.yml` ships Windows from the GPUI app. It builds
`gpui-bundle --main-identity` with the bundled keitora-herdr and publishes
`Keitora_<v>_x64-setup.exe` + `.sig`. macOS keeps shipping the Tauri app (`Keitora_<v>_aarch64.dmg`,
`Keitora.app.tar.gz` + `.sig`) on the same release until a macOS keitora-herdr exists.

## Choosing the Windows build: a version threshold

`scripts/release-route.lib.ts` holds `GPUI_WINDOWS_FROM = "0.6.0"`. A new `route` job (no secrets)
runs `scripts/release-route.ts --ref $GITHUB_REF` first:

- A tag at or above 0.6.0 takes the `gpui` route. `sidecar` and `build-windows-gpui-release` run, and
  the Tauri `build-windows-release` is skipped.
- A tag below 0.6.0, and every non-tag run, takes the `tauri` route, which is unchanged.
- Both Windows jobs upload the same `keitora-windows` artifact, so exactly one set of `Keitora_<v>`
  Windows files can reach the release. `publish` requires macOS plus the route's Windows job.

Why a threshold rather than the alternatives:

- **A workflow input** doesn't work: a tag push carries no inputs.
- **A repo variable** lives outside git. It can change between a tag and its re-run, and nothing in
  the tagged commit tells you which build it took.
- **A threshold** makes the route a pure function of the tag and the tagged commit, reviewed like
  code.

**How a maintainer knows the route:** run `yarn --silent tsx scripts/release-route.ts --ref
v<version>`. It prints `windows=gpui|tauri`, and the rule is the single line above. The route job's
log on Actions shows the same output.

## Version checks (fail fast, before anything builds)

On a tag, the route job stops the release when:

- the tag differs from `package.json` (the Tauri macOS build ships at that version, and its own
  check would fail later anyway); or
- on the `gpui` route, the tag differs from `brand.rs`'s `MAIN.version` (the GPUI build's version;
  the bundle also refuses an exe at any other version).

`gpui/app/Cargo.toml`'s version is the preview's and isn't involved.

## The release is published as latest

The publish job creates the release with `--latest` (it never uses `--draft` or `--prerelease`).
On a re-run, it uploads with `--clobber`, then runs `gh release edit --latest --draft=false
--prerelease=false`. That way a release someone drafted by hand still ends up latest, which is the
release every installed copy's updater reads. There is no promote step on this path. The `gpui-v`
pipeline's manual promotion is untouched, and that pipeline stays the preview channel.

## Updater compatibility of the mixed release

`tauri_compat::the_release_job_s_mixed_release_serves_both_platforms` reads `release.yml`'s publish
file globs and resolves them against two sets of files:

- a GPUI main-identity Windows installer with the bundle's signature;
- a Tauri macOS archive with the Tauri CLI's signature, in both forms: with the version (CLI 2.12)
  and without it (older CLIs, accepted because the Tauri app doesn't set `requireSignedVersion`).

It feeds the result to the Tauri app's own `release.rs` and the plugin's verification. Both
platforms install from the one latest release, and the GPUI main channel finds the Windows file.
A release missing the macOS files still serves Windows, and macOS gets "no macOS arm64 installer"
rather than a crash, which matches `assess`, since it looks assets up by name per platform.

## Evidence

- **Dry run:** `scripts/gpui-release-dry-run.ps1 -MainIdentity -NoSidecar` bundles the main
  identity, checks the installer and `.sig` with `gpui-bundle check-main-release` (new: the updater's
  own verification), and prints the route and what publish would upload.
- **Lint:** actionlint 1.7.12, the pinned and hash-verified copy `scripts/ci-local.ps1` vendors into
  `target/` (its shellcheck and pyflakes rules are off without those tools).
- **Tests:**
  - `scripts/release-route.lib.test.ts` covers the route, the version checks, the asset names and
    flags, and `release.yml`'s job gating, artifact names and publish list;
  - the bundle tests above.

## What the human does at release time

1. **Secrets in the `release` environment:**
   - `TAURI_SIGNING_PRIVATE_KEY` and `_PASSWORD` (existing);
   - optionally `WINDOWS_CERTIFICATE_PFX` / `_PASSWORD` for Authenticode;
   - the macOS secrets already used by the Tauri macOS job.
2. **A hosted keitora-herdr fork:** `repo` in `scripts/herdr-fork.json` must be set. Until then the
   `sidecar` job fails the tag on purpose, with that message.
3. **Bump to 0.6.0:** run `yarn release --set 0.6.0 --dry-run` first, then `yarn release --set
   0.6.0` on a clean, up-to-date main. It bumps `package.json`, `tauri.conf.json` and
   `src-tauri/Cargo.toml`, commits, tags `v0.6.0` and pushes. `brand.rs`'s
   `MAIN.version` is already 0.6.0. For later releases (0.6.1…), bump `MAIN.version` in the same
   commit: the route job fails the tag if you don't.
4. **Check the route:** before pushing, run `yarn --silent tsx scripts/release-route.ts --ref v0.6.0`
   and expect `windows=gpui`.
5. **No promote step.** Once the run is green, the release is published as latest and installed
   Tauri copies on both platforms update. Check it shows as "Latest" with five assets.

## Deferred

- macOS still ships the Tauri app until a macOS keitora-herdr exists. That needs a GPUI macOS job,
  and retiring `build-macos-release`, under the same route mechanism.
- `scripts/release.ts` doesn't bump `brand.rs`. The route job catches a forgotten bump, but adding
  `brand.rs` to the bumped files is a small follow-up.
