# 0002 — The GPUI app ships under its own identity and update channel until cutover

**Status:** accepted (gpui-poc, 2026-11-28); cutover path corrected 2026-12-01. Amended by the
architecture sweep (2026-12-02): the preview identity and the gpui-preview channel are retired;
there is one identity (the main one), the exe is keitora-app, and the cutover path below is the live
release path.

**Context.** The GPUI build has to be installable and updatable for testing without touching the installed
Tauri Keitora, its data or its update stream. A later cutover should also not need a migration release.

**Decision.**
- Until cutover, the GPUI app uses its own app id, install folder, data folder and update channel
  (`gpui-preview`).
- Its signatures and minisign public key stay compatible with today's Tauri updater. A cutover is then a
  GPUI build under the main identity, published the way the Tauri updater discovers releases (see "The
  cutover path" below). Whether and when to do that is the user's decision.

**Consequences.**
- Both apps can be installed at once.
- Migrating user data at cutover is a separate decision, recorded as open.
- The signing key's custody is unchanged.

**Notes (the self-updater, 2026-11-29).**
- The channel is a static `latest.json` on a rolling, published prerelease tagged `gpui-preview`,
  in the Tauri updater's format, signed with the same key. The preview never reads GitHub's
  "latest release" (the Tauri channel's).
- The preview's signatures also bind the published file name and the version in the trusted
  comment, and the updater refuses an installer that isn't the preview's (`KeitoraPreview_…`), so
  a Tauri installer can't be installed through the preview, and the preview only ever replaces
  its own install folder or bundle. The Tauri updater ignores the file name. It checks the signed
  version: when the trusted comment carries one, it must equal the announced version.

**The cutover path (corrected 2026-12-01).** This record used to say a cutover publishes "a manifest on
the main channel". That is wrong: the main channel has no manifest.

How the installed Tauri app finds and installs an update (`src-tauri/src/updater/release.rs` and
`source.rs`):

These steps are frozen as test fixtures in `tools/keitora-bundle/tests` (the oracle).

1. It reads GitHub's `https://api.github.com/repos/rudoi/keitora/releases/latest`. Drafts and
   prereleases never count as latest.
2. It parses the tag (`v<version>`, with one optional `v`) as semver. It goes on only when that version
   is newer than the running build.
3. It takes the asset named exactly `Keitora_<version>_x64-setup.exe` (Windows) or
   `Keitora.app.tar.gz` (macOS arm64), and the `<name>.sig` beside it.
4. It builds its own manifest for `tauri-plugin-updater`: `version`, `url`, and the `.sig` text as
   `signature`.
5. The plugin verifies with the `tauri.conf.json` key and checks the signed version.
6. On Windows it runs the installer with `/P /UPDATE /R`.

So the cutover is:
- build the GPUI app (`keitora-bundle`); it carries the main identity. That gives app id `com.keitora.dispatch`, the name "Keitora", the per-user install folder
  `%LOCALAPPDATA%\Keitora`, the uninstall key "Keitora", and a version above the last Tauri release;
- publish its `Keitora_<v>_x64-setup.exe` and `Keitora.app.tar.gz`, each with the `.sig` the bundle
  writes (same key), as a published, non-prerelease GitHub release tagged `v<v>`.

The GPUI installer then replaces the Tauri install in place. It keeps `%LOCALAPPDATA%\Keitora\bin`
(the managed CLI) and the user's data. Taskbar pins that point at the Tauri app's `keitora-app.exe`
keep working: the exe keeps its name (see `packaging/README.md`). The main-identity app reads the
same `v*` releases for its own updates. The details, and what is deferred, are in
`plans/0188-gpui-cutover-release.md`.

**Amendment (architecture sweep).**
- One identity: `com.keitora.dispatch`, named "Keitora". There is no preview identity.
- No `gpui-preview` channel, no `gpui-v*` tags, no promote workflow and no `latest.json`.
- The updater reads GitHub's latest `v*` release (`LATEST_RELEASE_URL`, repo `rudoi/keitora`,
  unchanged).
- The exe is `keitora-app.exe`, the Tauri app's own name, so taskbar pins and the uninstall key
  survive the upgrade.
- Tauri-updater compatibility is proved by the frozen oracle in `tools/keitora-bundle`
  (`tests/tauri_updater.rs`).

**Amendment (Mac release).**
- A release now carries five files: `Keitora_<v>_x64-setup.exe` and its `.sig`,
  `Keitora_<v>_aarch64.dmg`, and `Keitora.app.tar.gz` and its `.sig`.
- The Mac update file is `Keitora.app.tar.gz`, with no version in its name, as the Tauri updater
  looks for it. Installed Tauri copies on a Mac update into the new app through it.
- A release publishes only when both platforms built, so a Mac copy is never shown a release
  without its file.
- This supersedes the earlier line that macOS releases were paused.
