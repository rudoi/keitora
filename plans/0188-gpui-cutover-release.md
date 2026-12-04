# 0188 — GPUI cutover release build

Scope: code and packaging only. Publishing (tags, releases, secrets) stays the human's job.

## Goal

One build-time switch builds the GPUI app under the **main identity**, the one the installed
Tauri Keitora has, so that:

- an installed Tauri Keitora's own updater discovers the GPUI release and installs it over itself;
- the GPUI installer replaces a Tauri install in place, and its uninstaller keeps
  `%LOCALAPPDATA%\Keitora\bin` (the managed CLI);
- the GPUI app, in the main identity, keeps discovering later `v*` releases the same way.

Without the switch, the build is the preview exactly as today.

## The switch

**A cargo feature, `main-identity`, on `keitora-gpui`** (`cargo build -p keitora-gpui --features
main-identity`). `gpui-bundle --main-identity` turns it on for its release build and bundles under
the matching names.

Why a feature and not an environment variable:

- It is declared in `Cargo.toml`. A misspelt feature fails the build. A misspelt env var silently
  builds the preview, which is the dangerous direction for a release.
- Cargo fingerprints features, so switching identity always rebuilds the app and its `build.rs`
  (the exe's version resource). An env var needs `rerun-if-env-changed` in every reader to stay
  correct.
- `cfg(feature)` is visible to rustc, clippy and `cargo tree -e features`. An env var read through
  `option_env!` is invisible until the binary runs.
- The bundle can't get it wrong without noticing. It reads the built exe's version resource back,
  and refuses a product name or version that doesn't match the identity it was asked for. So
  `--skip-build` over a preview build fails loudly.

The identity tables live in the std-only `gpui/app/src/shell/brand.rs` (shared with `build.rs` and
the bundle), as two values, `PREVIEW` and `MAIN`. Each includer picks one:

- the app picks with `cfg(feature = "main-identity")` (`shell::identity::BRAND`);
- `build.rs` picks with `CARGO_FEATURE_MAIN_IDENTITY`;
- the bundle picks from its `--main-identity` flag (`plan::Identity`). Its tests therefore cover
  both identities in one run.

## Identity table

| | Preview (default) | Main (`main-identity`) | Tauri Keitora today |
|---|---|---|---|
| App id / AUMID / bundle id | `com.keitora.gpui-preview` | `com.keitora.dispatch` | `com.keitora.dispatch` |
| Product name | `Keitora Preview` | `Keitora` | `Keitora` |
| Install folder | `%LOCALAPPDATA%\Keitora Preview` | `%LOCALAPPDATA%\Keitora` | `%LOCALAPPDATA%\Keitora` |
| Uninstall key | `HKCU\…\Uninstall\Keitora Preview` | `HKCU\…\Uninstall\Keitora` | `HKCU\…\Uninstall\Keitora` |
| Install-dir key | `HKCU\Software\Keitora\Keitora Preview` | `HKCU\Software\Keitora\Keitora` | `HKCU\Software\keitora\Keitora` (same key: the registry ignores case) |
| Install mode | currentUser | currentUser | currentUser |
| Version | `keitora-gpui`'s Cargo version (0.1.0) | **0.6.0** (`brand::MAIN.version`) | 0.5.2 |
| Main exe | `keitora-gpui.exe` | `keitora-gpui.exe` | `keitora-app.exe` |
| Published names | `KeitoraPreview_<v>_x64-setup.exe`, `KeitoraPreview.app.tar.gz` | `Keitora_<v>_x64-setup.exe`, `Keitora.app.tar.gz` | same as main |
| Update discovery | `gpui-preview` prerelease's `latest.json` | `api.github.com/repos/rudoi/keitora/releases/latest` (`v*` tags) | same as main |
| Uninstaller "delete app data" | `$LOCALAPPDATA\com.keitora.gpui-preview`, `$LOCALAPPDATA\keitora-gpui-poc` | `$APPDATA\com.keitora.dispatch`, `$LOCALAPPDATA\com.keitora.dispatch` (Tauri's own pair) | `$APPDATA\…`, `$LOCALAPPDATA\com.keitora.dispatch` |

The main version is a constant in `brand.rs`, not the crate version. Bumping `keitora-gpui`'s
Cargo version would change the preview: its channel and `gpui-v` tags follow that version. The
app reports `shell::identity::VERSION` everywhere it reported `CARGO_PKG_VERSION`: the updater's
current version, `--version`, the log's start line and the updates-off status. In the preview
that is still the Cargo version.

## Updater compatibility

### The Tauri app's updater: what it accepts and what we publish

Read from `src-tauri/src/updater/release.rs`, `source.rs` and `tauri-plugin-updater` 2.14.1
(`verify_signature`):

1. `GET https://api.github.com/repos/rudoi/keitora/releases/latest` (`KEITORA_UPDATE_REPO`
   overrides the repo). Drafts and prereleases are never "latest". A 404 means up to date.
2. `tag_name` is parsed with one optional leading `v` as semver. If it isn't newer, the result is
   up to date. That check runs **before** any asset check.
3. It looks for an asset named exactly `Keitora_<version>_x64-setup.exe` (Windows) or
   `Keitora.app.tar.gz` (macOS arm64), and `<that name>.sig` beside it.
4. It downloads the `.sig` text. It hands the plugin a dynamic manifest
   `{version, notes, url, signature: sig.trim(), pub_date}`. **There is no `latest.json`** on the
   main channel.
5. The plugin base64-decodes the signature and minisign-verifies it (legacy allowed) against the
   `tauri.conf.json` key. That key is the same one as `gpui/updater/updater-key.pub`, and a test
   already holds the two equal. Then it reads `version:` from the trusted comment. If present, it
   must equal the announced version (semver equality).
6. Windows runs `<installer> /P /UPDATE /R [/ARGS …]` and exits. macOS replaces the `.app` with
   the tarball's `Keitora.app`.

The GPUI bundle in the main identity publishes `Keitora_<v>_x64-setup.exe` and
`Keitora.app.tar.gz`, each with a `.sig`. Each `.sig` is the base64 of the whole minisign
signature, with the trusted comment `timestamp:…\tfile:<name>\tversion:<v>`. That satisfies
steps 3–5. The release must be a published, non-prerelease GitHub release tagged `v<v>`.

**Evidence (tests in `gpui/bundle`, `src/tauri_compat.rs`):** the test module includes
`src-tauri/src/updater/release.rs` itself. The bundle's `build.rs` copies its items into `OUT_DIR`,
dropping its inner docs and its own test module, which needs the Tauri plugin. The file is pure:
semver and serde only. It
feeds that module's `assess` and `manifest` a GitHub release JSON built from the names the bundle
publishes (`plan::publish_name` under `Identity::Main`). The resulting manifest's `signature` (a
`.sig` made by `release::sign_published`) then goes through a line-for-line copy of the plugin's
`verify_signature` and `verify_signed_version`, using `minisign-verify` (the plugin's own
verifier crate) with `require_signed_version = true`. The preview's names are shown **not** to
match, so a preview can never leak into the main channel.

### The GPUI app's own updater

`keitora-gpui-updater` gains a `Channel` (`Preview` | `Main`):

- `Preview`: unchanged. It reads the `gpui-preview` `latest.json` and expects the `KeitoraPreview_…`
  names.
- `Main`: reads `/releases/latest` with the Tauri rules above (a module `latest` that mirrors
  `assess`, with a test holding the two to the same verdicts on the same JSON). It fetches the
  `.sig` text, then downloads and verifies exactly as the preview does. The file name in the
  trusted comment is the `Keitora_…` name. A 404 means up to date, as in Tauri.
- The transport allows `api.github.com` only on the main channel (`Transport::main_channel()`,
  still https only). The preview's host list is unchanged.
- `Candidate` carries its published file name and release page, so download and the banner stop
  assuming the preview's.

The app picks the channel from its identity. `KEITORA_GPUI_UPDATE_URL` / `--update-url` still
override the address (for the main channel it is the release JSON's address).

## In-place replacement of a Tauri install

Both installers come from the same NSIS lineage (cargo-packager's template is Tauri's fork). The
GPUI template already uses the same `UNINSTKEY`, `MANUPRODUCTKEY`, `$LOCALAPPDATA\${PRODUCTNAME}`
default and currentUser mode. With the main names those resolve to the Tauri install's own folder
and keys. What differs, and how it's handled:

- **Install-dir lookup.** `RestorePreviousInstallLocation` reads `HKCU\Software\Keitora\Keitora`,
  which Tauri wrote, so a Tauri install in a custom folder is found too.
- **Upgrade from the updater** (`/P /UPDATE /R`). In passive mode the reinstall page is skipped,
  so nothing is uninstalled first and the files are overwritten in place. `/R` relaunches
  `keitora-gpui.exe`. `/UPDATE` and `/ARGS` are ignored by the GPUI template, which is harmless.
- **Interactive upgrade.** The reinstall page offers "uninstall before installing" (0.6.0 > 0.5.2).
  That runs Tauri's `uninstall.exe /P _?=<dir>`, which removes only its own files, shortcuts and
  keys. It doesn't delete app data, because the checkbox isn't shown in passive mode. It then calls
  `RMDir` on the folder without `/r`, so `bin\` survives.
- **The old exe.** A new marked block, compiled in only when the plan defines
  `KEITORA_REPLACES` (main identity: `keitora-app.exe`, Tauri's `mainBinaryName`), does three
  things:
  - stops a running `keitora-app.exe` (asks first unless passive or silent; the updater has just
    exited it);
  - deletes it, and fails the install if it can't;
  - removes Tauri's top-level Start-menu shortcut `$SMPROGRAMS\Keitora.lnk`. The GPUI installer
    writes its own under the Start-menu folder, and an existing desktop `Keitora.lnk` is rewritten
    to the new exe.

  It also writes `MainBinaryName` = `keitora-gpui.exe` into the uninstall key, as Tauri does, so a
  Tauri installer run over it later cleans up `keitora-gpui.exe` the same way.
- **`keitora-cli.exe`** has the same name in both (the Tauri sidecar name). The existing block
  moves the old one aside.
- **Preview unchanged.** The plan defines `KEITORA_REPLACES` through cargo-packager's
  `preinstall_section`, and only for the main identity. The preview's config leaves it unset, so
  the block compiles out (`!ifdef`) and the preview's installer does what it did.

## Uninstall keep-list

The uninstaller deletes only named files, `herdr\` (recursively, as today), the shortcuts and its
own keys. It calls `RMDir "$INSTDIR"` without `/r`. Never removed:

- `%LOCALAPPDATA%\Keitora\bin` (the managed CLI): no template line names it, and no recursive
  removal of `$INSTDIR` exists. A test asserts both on the rendered script for both identities;
- `%USERPROFILE%\.keitora`, `%APPDATA%\keitora`, `%USERPROFILE%\.herdr`: never named. The "delete
  app data" list is checked to name only the identifier folders.

## Tests (no installer is ever built or run)

- **Rendered script:** render the vendored template with handlebars and the data cargo-packager
  builds from our `Config` (same keys, same escape function, same helpers), for both identities.
  Assert the defines (`PRODUCTNAME`, `IDENTIFIER`, `MANUFACTURER`, `VERSION`, `INSTALLMODE`,
  `MAINBINARYNAME`), that the uninstall key resolves to `…\Uninstall\Keitora`, the replacement
  block present (main) or absent (preview), and the keep-list.
- **Config:** the packager config per identity: names, version, appdata, `preinstall_section`.
- **Updater, Tauri side:** the Tauri `release.rs` and plugin-verify tests above.
- **Updater, GPUI side:** `Channel::Main` against a loopback release server (the existing
  `testing` support). It checks discovery, signature fetch, download and verify, 404 meaning up to
  date, and that the preview's names are refused.
- **Exe resource check:** `resources::check` with each identity's name and version.

## Deferred / open

- **First-run data migration (#189).** The seam is `shell::identity::data_dir`. Under the main
  identity the data folder is `%LOCALAPPDATA%\com.keitora.dispatch` (Tauri's webview folder), and
  nothing is migrated from `%USERPROFILE%\.keitora`. #189 decides what moves.
- **Publishing.** `release.yml` builds the Tauri app on every `v*` tag. A `v0.6.0` tag would build
  Tauri 0.5.2 and clash. The human must either add a GPUI main-identity job (bundle with
  `--main-identity`, upload the four assets, publish as latest) or upload by hand. No workflow
  is changed here.
- **The version number** (0.6.0) is a proposal for the human.
- **Signing.** The updater key is the existing Tauri key (`TAURI_SIGNING_PRIVATE_KEY`). Nothing new.
  Authenticode stays optional as for the preview.
- **Taskbar pins** to `keitora-app.exe` aren't rewritten (Tauri's own rename path uses a plugin
  cargo-packager's toolset doesn't ship). They break on the first update, and a re-pin fixes them (documented in
  `gpui/packaging/README.md`).
- **Autostart.** Tauri's uninstaller (interactive path only) removes the `Run\Keitora` value. The
  GPUI app has no autostart today.
- **User-facing "Keitora Preview" strings** baked into the UI and the updater's error text stay
  as they are. A copy pass for the main identity is a follow-up.
- **When `src-tauri` is deleted,** the bundle's `build.rs` writes an empty copy and the
  `tauri_compat` tests stop compiling, on purpose. Vendor a frozen copy of `release.rs` then, or
  drop those tests.
- **macOS.** Names and discovery are covered. The main-identity app's signing requirement uses
  `com.keitora.dispatch`, and a real macOS bundle smoke is owed.
