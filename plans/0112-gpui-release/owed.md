# Owed after the GPUI release pipeline

Nothing here was run against GitHub; every item needs a person or a real run.

## Decisions and setup (the human)

- **Host the fork.** Publish the keitora-herdr fork as a public repository holding commit
  `068a2189d20f…`, then set `repo` in `scripts/herdr-fork.json` to its clone URL. Until then a
  `gpui-v` tag fails in the `sidecar` job by design. A private fork would need a read token in
  the `release` environment and a checkout change (not built).
- **Licensing.** Counsel's naming check for shipping the fork (Apache-2.0 LICENSE and NOTICE are
  carried; no legal conclusion is drawn here).
- **Authenticode.** Buy or choose a code-signing certificate; add `WINDOWS_CERTIFICATE_PFX`
  (base64 PFX) and `WINDOWS_CERTIFICATE_PASSWORD` to the `release` environment. Without them the
  installer ships unsigned (SmartScreen warns). A cloud signer through the
  `KEITORA_WINDOWS_SIGN_COMMAND` variable is not wired yet: its credentials would have to be passed
  to the bundle step of `build-windows-release`.
- **GPUI on `main`.** Both workflows run from `main` (tags must point at commits where
  `gpui/` exists). Nothing runs until the GPUI app lands there.

## First real run

- Push a `gpui-v0.1.0` tag (matching `gpui/app/Cargo.toml`) and watch: the fork build time and
  cache size, the hosted image's `fxc` and Windows SDK `signtool`, the macOS identity import,
  notarization of the preview bundle id, the timeouts (Windows 120 min, macOS 150 min).
- Inspect the draft: six files (installer + `.sig`, DMG, app archive + `.sig`, `latest.json`),
  one `.sig` per payload, `latest.json` URLs under `gpui-preview`.
- Run `gpui-promote.yml` with the tag; then confirm an installed older preview offers the update
  and installs it (the updater's smoke steps), and the Tauri Keitora does **not** see it.
- The macOS leg of the dry run (`check-release` on the app archive) is covered only by this run.
- Warm the caches with a manual run on `main` (`SAVE_RELEASE_CACHE`).

## Known limits

- **A short window on macOS during promotion.** `KeitoraPreview.app.tar.gz` keeps one name across
  versions (the updater's manifest contract), so between its upload and `latest.json`'s a Mac
  checking in sees the old manifest's signature over the new archive, refuses it and retries at
  its next check. `--clobber` also briefly removes `latest.json` before re-adding it. Promotion
  keeps both windows to back-to-back uploads; a versioned archive name, a change to the updater's
  contract, would close the first.
