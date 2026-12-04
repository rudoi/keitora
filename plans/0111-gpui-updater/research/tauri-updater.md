# How the Tauri app self-updates (for a plain-Rust port)

Read-only research. Sources are this repo plus the crate sources pinned in `Cargo.lock`
(`tauri-plugin-updater 2.14.1`, `tauri-bundler 2.10.4`, `tauri-cli 2.12.4`, `minisign-verify 0.3.0`,
`minisign 0.7.9`, `cargo-packager 0.11.8`, `tauri 2.12.5`), read from the local cargo registry
(`~/.cargo/registry/src/index.crates.io-*/`). Crate paths below are relative to that folder.

## TL;DR

- **There is no `latest.json`.** Discovery is Keitora's own code: an unauthenticated GET of
  `https://api.github.com/repos/{owner}/{repo}/releases/latest`, then the release's assets are
  matched **by exact name** (`Keitora_{v}_x64-setup.exe` / `Keitora.app.tar.gz`, plus `.sig` for each).
  Keitora then builds a one-platform "dynamic" manifest in memory and gives it to
  `tauri-plugin-updater`'s `restore_update`. The plugin only downloads, verifies and installs.
- The signature is minisign, **prehashed (`ED`, BLAKE2b-512 then Ed25519)**, stored as base64 of the whole
  `.sig` text. Because the app uses `restore_update`, the plugin turns on **`require_signed_version`**: the
  trusted comment must contain `version:<v>` and it must equal the announced version.
- On Windows the NSIS installer runs with `/P /UPDATE /R /ARGS` (`installMode: passive`) via
  `ShellExecuteW`, then the app calls `std::process::exit(0)`. The installer relaunches the app. On macOS
  the `.app` is swapped in place from the `.tar.gz`, then `app.restart()` relaunches it through
  `open -n <bundle> --args …`.
- **Cutover hazard (§5):** cargo-packager's `.sig` files have **no `version:`** in the trusted comment.
  The installed Tauri app would reject them with `MissingSignedVersion`. Its NSIS template also ignores
  `/UPDATE` and `/ARGS`, and in passive mode it re-creates shortcuts unless `/NS` is passed.

---

## 1. Today's Tauri app

### 1.1 Config: `src-tauri/tauri.conf.json`

- `"version": "0.5.2"` (line 4), `"identifier": "com.keitora.dispatch"` (5), `"mainBinaryName": "keitora-app"` (6),
  `"productName": "Keitora"` (3).
- Bundle: `"targets": ["dmg", "nsis"]` (27). NSIS uses `"installMode": "currentUser"` and
  `"displayLanguageSelector": false` (41–46). macOS sets `"minimumSystemVersion": "10.15"` and
  `hardenedRuntime` (35–40).
- Updater plugin (48–55):

```json
"plugins": {
  "updater": {
    "pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDc3MTcxOENBRkU4MDVBNEIKUldSTFdvRCt5aGdYZDJkN3ZIVDU2TVR1dW10SjhnTHBBWWRNS1NVQVNWNGcvamNzZk1UdEM1TU4K",
    "windows": { "installMode": "passive" }
  }
}
```

  The config has **no `endpoints`**. `createUpdaterArtifacts` is not in the committed config. CI adds it
  through an overlay (§2.3).
- `src-tauri/capabilities/default.json`: the webview gets **no `updater:*` permission**. The JS plugin
  is not used, and `@tauri-apps/plugin-updater` is not in `package.json`.

### 1.2 Rust: `src-tauri/src/updater/` (mod.rs, release.rs, source.rs, install.rs, commands.rs)

Plugin registration: `host.rs:2329`, `.plugin(tauri_plugin_updater::Builder::new().build())`, with the
comment "Download + verify + install only; discovery and the flow run from Rust (`updater`), and the
webview gets no `updater:*` capability." (2327–2328). `crate::updater::startup(app.handle())` runs at
`host.rs:2384`. Commands are registered at `host.rs:2527–2530`: `update_status`, `update_check`,
`update_download`, `update_apply`. The persisted setting is `set_update_auto_check` (`host.rs:787`).
It writes `[updates] auto_check` in the user `keitora.toml`
(`crates/keitora-tasks/src/config.rs:403–462`; unset means on).

**Schedule** (`mod.rs:30–32, 441–532`): `FIRST_CHECK_DELAY` = 30 s, `CHECK_INTERVAL` = 6 h,
`PROGRESS_THROTTLE` = 250 ms. The schedule runs only when `!debug_build && platform.is_some()`.
`auto_check` is re-read before each scheduled check (`UserConfig::load()`, and an unreadable config
counts as on). Startup also deletes leftover plugin temp folders in `%TEMP%` whose names match
`{app_name}-*-updater-*` (`is_plugin_leftover`, 463–465). On Windows the process exits mid-install, so
these folders are left behind.

**Platforms** (`release.rs:11–36`): only `WindowsX64` (windows + x86_64) and `MacArm64` (macos + aarch64).
Any other build reports `Unsupported`. The labels are `"Windows x64"` and `"macOS arm64"`.

**Discovery** (`source.rs`):
- The URL is `https://api.github.com/repos/{owner}/{repo}/releases/latest` (109). The default repo is
  `rudoi/keitora` (9–10). The `KEITORA_UPDATE_REPO=owner/repo` env var overrides it in every build (13),
  and a malformed value is ignored with a warning.
- Request headers: `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28`,
  `User-Agent: Keitora/{version}`. The timeout is 30 s. The client is blocking `reqwest` 0.13 with rustls
  and the `ring` provider.
- A 404 means "no release yet", reported as UpToDate (165–167). Status classification (`classify`, 58–65):
  2xx is ok. 429, or 403 with `x-ratelimit-remaining: 0`, is `RateLimited`. Anything else is `Http(code)`.
- Error strings (29–38): `"offline"`, `"rate limited by GitHub, try again later"`, `"HTTP {code}"`,
  `"unreadable response"`, `"HTTP client unavailable"`.
- `/releases/latest` **excludes drafts and prereleases**. This matters for a preview channel (§5).

**Assessment** (`release.rs:93–119`, pure):
1. Parse `{tag_name, body?, published_at?, html_url, assets[{name, browser_download_url}]}`. A parse
   failure is `Failed("malformed release")`.
2. `tag_version`: strip **one** leading `v`, then `semver::Version::parse`. A failure is
   `Failed("bad tag \"<tag>\"")`.
3. If `version <= current`, the result is **UpToDate**. This check runs before any asset check (semver
   order, so 0.10.0 > 0.9.0).
4. Expected asset name (`installer_name`, 83–88): `Keitora_{version}_x64-setup.exe` on Windows, or
   `Keitora.app.tar.gz` on macOS (no version, no arch). A missing asset is
   `Failed("release has no {label} installer")`.
5. A missing `{name}.sig` asset is `Failed("release is not signed")`.
6. The release `body` becomes the notes, cut at 4000 chars on a char boundary with `…` appended.
   `html_url` becomes `release_url`.

**Status / sticky logic** (`mod.rs:169–186`): a failed check after an `available` result keeps
reporting `available`. While the phase is not Idle the candidate is frozen. Overlapping checks
serialize, and a check that waited on another reuses its result (255–304). A background check emits
only when the status changed. A manual check always emits.

**Wire types** (`mod.rs:34–115`). The ported GPUI model mirrors them in `gpui/model/src/updates.rs:12–70`.
- `UpdateStatus`, tagged `type`, snake_case: `unchecked | up_to_date | available{version, notes,
  release_url, published_at} | failed{message} | unsupported`.
- `PhaseKind`: `idle | downloading | ready | applying`.
- Events: `updater://status` carries `{...status, manual}`. `updater://progress` carries
  `{phase, downloaded, total}`.
- `update_status` returns `{status, phase, progress, current_version}`.

**Download** (`install.rs:37–91`):
1. Refuse first if macOS is in an unsafe location (`/Volumes/…` or `…/AppTranslocation/…`) with
   `"Move Keitora to your Applications folder, then try again."` (24, 133–142).
2. `begin_download`. Its errors: `"No update is available."`, `"The update is already downloading."`,
   `"The update is already being applied."`. If the phase is already Ready, it returns `Ok(None)` (a no-op).
3. Fetch the `.sig` text at download time, not at check time, so a re-uploaded asset gets its fresh
   signature. A failure is `"couldn't fetch the update signature: {e}"`.
4. `release::manifest(candidate, sig)` (`release.rs:131–142`) builds the plugin's **dynamic** manifest:
   `{"version": "<semver>", "notes": "...", "url": "<asset url>", "signature": "<sig text trimmed>",
   "pub_date": "<GitHub published_at, RFC 3339>"?}`.
5. `build_updater()` sets the endpoint to `https://updates.invalid/keitora`. It is never requested, but
   the builder demands a non-empty list. `restore_update(manifest)` follows, and `None` becomes
   `"the release is not newer than this version"`.
6. `update.timeout = DOWNLOAD_TIMEOUT` (30 min for the whole download), then
   `update.download(on_chunk, ||{})`. Chunks go to `record_progress` (throttled to 250 ms). The plugin
   checks the signature before returning. The bytes are kept **in memory** (`Phase::Ready(Package{bytes})`).

**Apply** (`install.rs:96–129`):
- A debug build is refused with `"Updates can't be installed from a development build."` (23).
- `begin_apply` errors: `"The update is still downloading."`, `"The update is already being applied."`,
  `"The update hasn't been downloaded yet."`.
- `update.install(bytes)` runs on a blocking thread. On Windows it **never returns** (the process
  exits). On macOS, on `Ok`, the app sets the `Quitting` latch (so the quit-confirm modal doesn't fire)
  and calls `app.restart()`. If the install fails, the phase goes back to Ready so the user can retry.
- While the phase is Applying, the window's `CloseRequested` is prevented (`host.rs:2440–2450`):
  "Closing mid-install could leave a half-swapped app bundle".
- herdr is left running either way (comment at 93–95).

**macOS menu**: a "Check for Updates…" item is inserted at index 1 of the app submenu
(`commands.rs:35–47`). It runs a manual check.

### 1.3 React side

IPC wrappers (`src/lib/ipc.ts:1354–1421`): `updateStatus()`, `updateCheck()`, `updateDownload()`,
`updateApply()`, `onUpdaterStatus`, and `onUpdaterProgress` (`listen("updater://status" | "updater://progress")`).
`setUpdateAutoCheck(enabled)` calls `set_update_auto_check`.

Pure logic in `src/lib/updates.ts`. Strings verbatim:

| Where | String |
|---|---|
| banner text (129–131) | `` `Keitora ${version} is available. Your sessions keep running.` ``; on failure `` `Update failed: ${error}` `` (tone `error`) |
| install label (141–151) | `"Restarting…"` (phase applying, or ready while installing); `` `Downloading ${pct}%…` `` (pct = floor(downloaded/total×100), capped at 100) or `` `Downloading ${formatBytes(downloaded)}…` `` when there's no total; `"Downloading…"` before the first progress; `"Retry"` after an error; else `"Install & restart"` |
| toast, manual checks only (154–166) | `"Keitora is up to date."`, `` `Update check failed: ${message}` ``, `"Updates aren't available on this platform."` |
| settings status line (169–182) | `"Not checked yet"`, `"Up to date"`, `` `Version ${v} is available` ``, `` `Last check failed: ${message}` ``, `"Updates aren't available on this platform."` |

- `isBusy` (107–109) is `installing || phase == downloading || phase == applying`. `ready` alone is not
  busy, because it is also where a failed apply parks the update for a retry.
- Dismissal is per version. A manual `available` event clears it (71–72).
- `installUpdate` runs download then apply. A failed download skips the apply (200–208).

`src/components/UpdateBanner.tsx`: a strip under the title chrome with `role="status"` (`"alert"` when the
tone is error) and `aria-live="polite"`. It has the buttons **"Release notes"** (31; opens `release_url`;
a failure toasts `` `Could not open release notes: ${err}` ``, 18), the primary install button (with a
spinner while busy, disabled while busy) and **"Dismiss"** (44, hidden while busy). It is mounted at
`App.tsx:1470`.

`src/components/UpdatesProvider.tsx`: subscribes to both events **before** reading the
`update_status` seed. The reducer keeps fresher event state over the seed. A manual check that fails
at the invoke level toasts `` `Update check failed: ${err}` `` (92). One install runs at a time (`installingRef`).

Settings (`src/components/SettingsDrawer.tsx:263–345`, mounted at 1038 with
`snap?.user.auto_check_updates ?? true`):
- Section title `"Updates"` (288). Below it `"Keitora {currentVersion|…}"` (289).
- The row `"Automatically check for updates"` has a toggle labelled `"Enabled"` / `"Disabled"` (292–299). It is
  optimistic: a failed save reverts it and toasts `` `Could not save setting: ${err}` ``.
- `"Check now"` / spinner + `"Checking…"` (312–315), next to the status line (red when `failed`).
- When an update is available: the install button (`installLabel`), `"Update failed: {error}"` (340), and the
  release notes in a pre-wrapped box.
- The controls are disabled when the status is `unsupported`.

The GPUI port of all this already exists: `gpui/model/src/updates.rs` (reducer, banner, labels,
toasts) and `gpui/app/src/updates.rs` (store). The backend seam is in `gpui/backend/src/backend.rs:362–373`.
Its `update_apply` contract differs from Tauri's: "stage the downloaded update. `Ok` means ready to
relaunch; it never exits the process (the app quits through its quit-for-update seam)". The real
backend returns `not_yet("the app updater")` for all four (`gpui/backend-real/src/real.rs:691–705`).
`gpui/app/src/shell/close.rs:45–57` (`quit_for_update`) sets the quit latch and records
`UiStub::QuitForUpdate`.

---

## 2. Manifest format and the release pipeline

### 2.1 What `tauri-plugin-updater` 2.14.1 accepts (`tauri-plugin-updater-2.14.1/src/updater.rs`)

`RemoteRelease` deserializes from either of two shapes (1823–1873):

```jsonc
// Static ("latest.json") format
{
  "version": "0.5.3",            // alias "name"; leading 'v's stripped (trim_start_matches('v')), then semver
  "notes": "…",                  // optional
  "pub_date": "2026-11-01T12:00:00Z", // optional, must be RFC 3339 or the whole parse fails
  "platforms": {
    "windows-x86_64":      { "signature": "<base64 .sig text>", "url": "https://…/Keitora_0.5.3_x64-setup.exe" },
    "windows-x86_64-nsis": { … },   // optional, more specific key, tried first
    "darwin-aarch64":      { "signature": "…", "url": "https://…/Keitora.app.tar.gz" },
    "darwin-aarch64-app":  { … }
  }
}
// Dynamic ("server") format: no "platforms"; top-level "url" + "signature" (both required). Keitora uses this one.
{ "version": "0.5.3", "notes": "…", "pub_date": "…", "url": "https://…", "signature": "…" }
```

- **Platform keys** (`get_urls`, 743–773): `{os}-{arch}-{installer}` is tried first, then `{os}-{arch}`.
  `os` ∈ `linux | darwin | windows` (macOS is `darwin`, 1756–1767). `arch` ∈
  `i686 | x86_64 | armv7 | aarch64 | riscv64` (1769–1783). `installer` ∈
  `appimage | deb | rpm | app | msi | nsis` (49–79). It comes from `tauri_utils::platform::bundle_type()`,
  a binary-patched marker (`__TAURI_BUNDLE_TYPE_VAR_NSS` for NSIS; macOS always reports `app`)
  (`tauri-utils-2.10.2/src/platform.rs:353–378`). A plain-Rust app has no such marker, so it should
  just use the `{os}-{arch}` keys.
- **Version comparison** (712–715): `release.version > current_version` (semver, where a prerelease
  ranks below its release). A release that is not newer is `Ok(None)`, even when its platform entry is
  missing.
- **Artifacts**: with `createUpdaterArtifacts: true` (v2 mode), Windows signs **the NSIS `-setup.exe`
  itself**. The `.nsis.zip` / `.msi.zip` wrapping is only for `"v1Compatible"`
  (`tauri-bundler-2.10.4/src/bundle/updater_bundle.rs:117–196`). The plugin still accepts a zip by
  sniffing bytes (`infer::archive::is_zip`) and otherwise expects `is_exe` or `is_msi` (1121–1170). On macOS the
  updater artifact is `<Product>.app.tar.gz` (a gzip tar of the signed `.app`, root folder `<Product>.app/`,
  51–80).
- Download request: `Accept: application/octet-stream` unless overridden, and
  `User-Agent: tauri-plugin-updater/2.14.1`. A non-https URL is only warned about. `Content-Length`, when
  present, is the progress total (819–897).

### 2.2 "The existing GitHub-release code"

- App discovery: `src-tauri/src/updater/source.rs` (`GithubSource`, `/releases/latest`) and
  `src-tauri/src/updater/release.rs` (`assess`, `installer_name`, `manifest`).
- The only `latest.json` in the tree is **herdr's** (`src-tauri/src/deps/manifest.rs:15`,
  `https://herdr.dev/latest.json`, with a host allow-list), which is unrelated to Keitora's own updates. The
  shared blocking client `updater::source::http_client()` is reused by `deps/manifest.rs:389` and
  `agent_updates/probe.rs:107`.
- `gpui/` and `crates/` have no release-discovery code yet. `crates/keitora-tasks/src/github/transport.rs`
  is the task GitHub API, not releases.

### 2.3 How a release is built and published (`.github/workflows/release.yml`)

- Trigger: a push of tag `v*`. The tag must equal `v` + `package.json` `version` (120–126, 241–247).
  `scripts/release.ts` bumps, commits, tags and pushes.
- **Windows tag job** `build-windows-release` (112–182, environment `release`):
  `scripts/bundle-overlay.ts --target windows` writes `{"bundle":{"createUpdaterArtifacts":true}}`
  (`scripts/release.lib.ts:689–704`). On a tag it throws `UPDATER_KEY_MISSING` without the key, or
  `UPDATER_PUBKEY_PLACEHOLDER` while the pubkey is still `REPLACE_WITH_UPDATER_PUBKEY`. Then
  `yarn tauri:bundle --config overlay` runs with `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` (148–152) and
  produces `target/release/bundle/nsis/Keitora_<v>_x64-setup.exe` and `….exe.sig`. Finally
  `scripts/check-updater-sig.ts` fails the job when the `.sig`'s key id ≠ the committed pubkey's key id (168–172).
- **macOS tag job** `build-macos-release` (233–419): the overlay also sets `"targets": ["app","dmg"]`,
  because the bundler only makes `Keitora.app.tar.gz` with the `app` target. `scripts/build-dmg.sh` builds,
  signs, notarizes and verifies, including the tarball's copy of the app. The job collects
  `target/release/bundle/macos/Keitora.app.tar.gz` + `.sig` and runs the same key-id check (401–405).
- **publish** (423–464, `ubuntu-latest`, `contents: write`) uploads exactly five files to the GitHub
  release: `Keitora_*_x64-setup.exe`, `….exe.sig`, `Keitora_*_aarch64.dmg`, `Keitora.app.tar.gz`, `….tar.gz.sig`.
  It runs `gh release create "$TAG" … --title "$TAG" --generate-notes --verify-tag`, or
  `gh release upload --clobber` when the release already exists. Releases are **not** marked prerelease,
  so each one becomes `/releases/latest`.
- The signing CLI comes from npm: `@tauri-apps/cli` `^2.12.4`, locked at 2.12.4 (`yarn.lock:1307–1309`).
  Its `sign_file` writes `version:` into the trusted comment (§3).
- Key tooling: `scripts/updater-signing-key.sh` (generate, write the pubkey into tauri.conf.json, test-sign,
  upload with `gh secret set`) and CONTRIBUTING.md "Updater signing" (224–256). The first release that has
  the updater must be installed by hand.

---

## 3. Minisign

### 3.1 Public key (committed, public)

`plugins.updater.pubkey` is base64 of the whole minisign public-key file. Decoded:

```
untrusted comment: minisign public key: 771718CAFE805A4B
RWRLWoD+yhgXd2d7vHT56MTuumtJ8gLpAYdMKSUASV4g/jcsfMTtC5MN
```

The second line is base64 of 42 bytes: `"Ed"` (0x45 0x64) + an 8-byte key id (little-endian;
`4B 5A 80 FE CA 18 17 77` prints as `771718CAFE805A4B`) + a 32-byte Ed25519 public key. The repo's
parser and key-id checker is `scripts/release.lib.ts:727–770` (`minisignKeyId`, `formatKeyId`
reverses the bytes for display).

### 3.2 `.sig` file

The `.sig` asset is **base64 of the whole minisign signature text** (a single line, no trailing
newline, written by `tauri-cli-2.12.4/src/helpers/updater_signature.rs:131–186`). Decoded:

```
untrusted comment: signature from tauri secret key
<base64 of 74 bytes: "ED" + key id (8, LE) + Ed25519 signature (64)>
trusted comment: timestamp:<unix secs>\tfile:<file name>\tversion:<app version>
<base64 of 64 bytes: global signature>
```

- **Algorithm**: `ED` means *prehashed*. The 64-byte signature is Ed25519 over BLAKE2b-512(file bytes).
  The legacy `Ed` form signs the raw bytes. `minisign 0.7.9` `sign()` always writes `ED`
  (`minisign-0.7.9/src/lib.rs:89`, `constants.rs:35`).
- **Global signature**: Ed25519 over `signature(64) || trusted_comment_text` (the text after
  `trusted comment: `). It authenticates the trusted comment.
- **Trusted comment**: tab-separated `key:value`. Tauri CLI ≥ the version that added `--app-version`
  appends `version:<v>` last (updater_signature.rs:161–171, called with
  `Some(settings.version_string())` at `tauri-cli-2.12.4/src/bundle.rs:312`). cargo-packager writes only
  `timestamp:{secs}\tfile:{name}` with the untrusted comment `signature from cargo-packager secret key`
  (`cargo-packager-0.11.8/src/sign.rs:154–192`).
- **How the plugin verifies** (`updater.rs:1893–1967`):
  1. base64-decode the pubkey and the sig to UTF-8 text.
  2. `PublicKey::decode`, then `Signature::decode`.
  3. `public_key.verify(data, &signature, true)`. The `true` is `allow_legacy`, so non-prehashed signatures are accepted.
  4. Only after that, `verify_signed_version(trusted_comment, announced, require)`. It looks up
     `version:` in the trusted comment. When the field is missing it is an error only if
     `require_signed_version`, which **`restore_update` forces on** (688–696), so Keitora's path always
     requires it. When present, the signed and announced versions are compared as semver after
     stripping leading `v`s, with a literal comparison as fallback. A mismatch is `SignedVersionMismatch`.
  5. Verification runs in `download()` and again in `install()`.

### 3.3 Rust crates for verification

- **`minisign-verify` 0.3.0** is already in `Cargo.lock` (via `tauri-plugin-updater`). It has **zero
  dependencies** (its own BLAKE2b and Ed25519). API: `PublicKey::from_base64(line)` or `PublicKey::decode(text)`,
  `Signature::decode(text)`, `pk.verify(&bytes, &sig, allow_legacy)`, `sig.trusted_comment()`, and the
  streaming `pk.verify_stream(&sig)` with `.update(buf)` / `.finalize()` (prehashed only). Algorithm bytes:
  `(0x45,0x64)` is legacy and `(0x45,0x44)` is prehashed (`minisign-verify-0.3.0/src/lib.rs:255–297`).
  This is the natural pick for the GPUI port. Pass `allow_legacy = false`, since every Tauri-CLI and
  cargo-packager signature is `ED`.
- `minisign` 0.7.9 is also in the lock (via `cargo-packager`, pulling `scrypt`, `rpassword` and
  `getrandom`). It is signing-side and too heavy for the app.
- The other pieces the plugin uses are all in the lock already: `base64`, `semver`, `flate2` + `tar` (macOS
  extract), `zip`, `tempfile`, and `reqwest` 0.13 / `ureq` 2.12.

---

## 4. Install step

### 4.1 Windows (`updater.rs:996–1197`, `config.rs:10–58`)

1. `extract`: if the bytes are a zip, unzip the first `.exe`/`.msi` into the temp dir. Otherwise write
   the bytes to `%TEMP%\{app_name}-{version}-updater-XXXX\{app_name}-{version}-installer.exe`. The
   folder is kept (`.keep()`), which is why Keitora cleans leftovers at startup.
2. Run the `on_before_exit` hook, if set (Keitora sets none).
3. Parameters for NSIS: `install_mode.nsis_args()` + `/UPDATE` + (when `restart_after_install`, which
   defaults to true) `nsis_restart_after_install_args()` + `/ARGS` + the current process args[1..], each
   escaped (quoted when it contains space, tab or `/`). Any configured `installerArgs` follow, and the
   whole list is joined with spaces.
   - `passive` gives `/P`, `quiet` gives `/S`, `basicUi` gives nothing. The restart arg is `/R`, except
     `basicUi` gets none.
   - **Keitora (passive, no args) therefore runs `"<installer>.exe" /P /UPDATE /R /ARGS`.**
   - For an MSI: `msiexec.exe /i "<path>" /passive /promptrestart AUTOLAUNCHAPP=True LAUNCHAPPARGS="…"`. Keitora
     doesn't use this path.
4. `ShellExecuteW(NULL, "open", installer, params, NULL, SW_SHOW)`. A return of ≤ 32 is an error
   (`SE_ERR_ACCESSDENIED` also covers a declined UAC). On success, **`std::process::exit(0)`** runs
   immediately, so `install()` never returns `Ok` on Windows.
5. Tauri's NSIS template (`tauri-bundler-2.10.4/src/bundle/windows/nsis/installer.nsi`):
   - `.onInit` parses `/P` → `PassiveMode` and `/UPDATE` → `UpdateMode` (510–523, 810–817).
   - `CheckIfAppIsRunning` kills a still-running `keitora-app.exe` (690, 827).
   - Update mode skips WebView2 setup (606), shortcut removal and app-data deletion in the old copy's
     uninstall (868, 909–916).
   - Passive mode auto-closes (783–786).
   - `.onInstSuccess` (788–799): in passive or silent mode, when `/R` is present, it runs
     `nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "<value of /ARGS>"`. That relaunch is
     de-elevated.

### 4.2 macOS (`updater.rs:1478–1660`)

1. `extract_path` is the `.app` root, derived from `current_exe()` by going up from `Contents/MacOS`
   (1785–1821).
2. The temp dirs `tauri_current_app*` (backup) and `tauri_updated_app*` (extract) are created on the
   **same volume** as the app: the system temp dir if it shares the app's `dev`, else the app's parent
   folder. If neither does, the install fails with `TempDirNotOnSameMountPoint`.
3. The gzip tar is unpacked with the **first path component dropped**
   (`entry.path().iter().skip(1)`), so the archive's root folder name (`Keitora.app` or
   `Keitora Preview.app`) doesn't matter. The extract dir is then chmodded to `0755`.
4. `renamex_np(staged, app, RENAME_SWAP)` swaps the bundles atomically on APFS. Where the swap isn't
   supported, two renames with a backup run instead (restored on failure). On `PermissionDenied` it
   retries via AppleScript `do shell script … with administrator privileges` on the main thread.
5. `touch <app>` refreshes LaunchServices, then `Ok(())`.
6. The caller relaunches. Keitora calls `app.restart()` (`tauri-2.12.5/src/process.rs:74–125`), which on
   a bundle runs `/usr/bin/open -n <bundle root> --args <args[1..]>` (so launchd owns the new process),
   then `exit(0)`.
7. Keitora's own guard refuses to run from `/Volumes/` (a mounted dmg) or `/AppTranslocation/`.

---

## 5. GPUI preview identity: what the packaging task already provides

**ADR `docs/adr/0002-gpui-preview-identity-and-update-channel.md`:**
- Until cutover, the GPUI app has its own app id, install folder, data folder and update channel
  **`gpui-preview`**.
- "Its update manifest format and minisign public key stay compatible with today's Tauri updater. A
  cutover is then publishing a manifest on the main channel that points at the GPUI installer."
- Key custody is unchanged.
- In fact there is no manifest file today (§2.2). "The main channel" is GitHub `/releases/latest`
  plus exact asset names.

**Identity** (`gpui/app/src/shell/brand.rs`, shared by app, `build.rs` and bundle; table in
`gpui/packaging/README.md:7–15`):

| | Tauri | GPUI preview |
|---|---|---|
| Product | `Keitora` | `Keitora Preview` (`APP_NAME`) |
| Identifier / AUMID | `com.keitora.dispatch` | `com.keitora.gpui-preview` (`APP_ID`) |
| Install folder | `%LOCALAPPDATA%\Keitora` | `%LOCALAPPDATA%\Keitora Preview` (cargo-packager NSIS, `CurrentUser` default) |
| Binary | `keitora-app.exe` | `keitora-gpui` (`gpui/bundle/src/plan.rs:18`) |
| Data | `%USERPROFILE%\.keitora` | `%LOCALAPPDATA%\com.keitora.gpui-preview` |
| Published updater names | `Keitora_<v>_x64-setup.exe`, `Keitora.app.tar.gz` (+`.sig`) | `KeitoraPreview_<v>_x64-setup.exe`, `KeitoraPreview.app.tar.gz` (+`.sig`); DMG `KeitoraPreview_<v>_aarch64.dmg` (`plan.rs:22, 350–366`) |
| Version | 0.5.2 | 0.1.0 (`gpui/app/Cargo.toml:3`) |

**The bundle already produces updater artifacts** (`gpui/bundle/src/run.rs:153–186`). With
`TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` set (the same Tauri key, given as text or as a file path;
`plan.rs:37–38, 218–230`), it calls `cargo_packager::sign_outputs` on the NSIS installer and the `.app`.
That archives the `.app` to `.app.tar.gz` and signs it. The DMG is never signed, because it is stapled
afterwards. The `.sig`s are published under the names above, and `bundle-summary.json` records whether
they exist (`summary.rs:69–72`). On macOS the copy of the app inside the tarball is codesign-verified (`mac.rs:120–131`).
The packaging inspection verified a cargo-packager `.sig` "the way tauri-plugin-updater 2.14.1 does →
verify: ok, a tampered installer rejected, no signed version"
(`plans/0106-gpui-packaging/inspection.md:24–27`, `research/updater-signature-check.md`).

**Compatibility gaps for the port and for cutover** (from the code above and the packaging task's hand-offs,
`plans/0106-gpui-packaging.md:35–37, 150–161, 193–213`):

1. **No signed version.** cargo-packager's trusted comment lacks `version:`. The Tauri app always
   verifies through `restore_update`, which forces `require_signed_version`, so the **installed Tauri
   Keitora would reject a cargo-packager-signed GPUI artifact at cutover** (`MissingSignedVersion`).
   The options are to sign GPUI payloads with the Tauri CLI signer (`tauri signer sign` passes the app
   version), to re-sign with a small minisign step that writes `timestamp:…\tfile:…\tversion:<v>`, or to
   patch around cargo-packager. The GPUI verifier should itself require `version:` = the announced
   version, matching Tauri's restore path.
2. **NSIS flags differ.** cargo-packager's template (`cargo-packager-0.11.8/src/package/nsis/installer.nsi`)
   handles `/P` (380), `/NS` (545) and `/R` (562, `Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'`, no
   `RunAsUser` and no `/ARGS`). It has **no `/UPDATE`**. In passive mode it **creates desktop and Start-menu
   shortcuts on every install unless `/NS`** is passed (540–550). `CheckIfAppIsRunning` kills the app
   without a prompt in passive mode (441–471). A port should run `"<installer>" /P /R /NS` (or `/S`). Tauri's
   `/P /UPDATE /R /ARGS` is harmless there (unknown flags are ignored) but would re-add shortcuts.
   At cutover, the Tauri app would launch the GPUI installer with exactly `/P /UPDATE /R /ARGS`.
3. **Discovery channel.** `/releases/latest` ignores prereleases. A preview release published as a
   normal release in the same repo would become "latest" for installed Tauri Keitora. It would also read as
   up to date (0.1.0 < 0.5.2) and would lack `Keitora_*` assets (`Failed("release has no … installer")`).
   The preview needs its own discovery: prereleases filtered by a tag prefix, a separate repo through the
   `KEITORA_UPDATE_REPO`-style override, or a channel manifest. The GPUI version must exceed the Tauri version for
   cutover (`plans/0106-gpui-packaging.md:210–216`).
4. **Apply contract.** The GPUI backend's `update_apply` must not exit the process
   (`gpui/backend/src/backend.rs:370–373`). On Windows: spawn the installer (detached, `ShellExecuteW` or
   `Command`), return `Ok`, then quit through `close::quit_for_update`. Tauri's equivalent is
   `ShellExecuteW` followed by `exit(0)`. On macOS: swap the bundle as in §4.2, then relaunch with
   `open -n "<…>/Keitora Preview.app"` and quit.
5. **The key-id check** (`scripts/check-updater-sig.ts`) isn't wired for the GPUI bundle yet. That belongs
   to the release task.
