# Contributing to Keitora

This covers building Keitora from source, running a development build safely, and the checks a
change has to pass. If you use an AI coding agent, point it at [AGENTS.md](AGENTS.md) as well.

## Setup

You need Rust (`rust-toolchain.toml` pins the version, and rustup installs it automatically), and
Node.js and Yarn for the release scripts and the commit hook. On macOS, also install the Xcode
Command Line Tools (`xcode-select --install`). On Windows you need Git for Windows, PowerShell 7
(`pwsh`) and the MSVC Rust toolchain; [packaging/README.md](packaging/README.md) has the Windows
packaging specifics.

```sh
yarn install    # the release-script tooling, and installs the pre-commit hook
```

## How it fits together

Keitora is one Rust workspace; [docs/architecture.md](docs/architecture.md) has the full map.

- `crates/keitora-app` is the app: a GPUI window whose views reach Keitora only through the
  Surfaces in `crates/keitora-surfaces`, one trait per thing acted on, bundled in the `Keitora`
  handle.
- `crates/keitora-live` implements every Surface on a real home: sessions on its herdr server, the
  registry and the task stores.
- `crates/keitora-demo` is the Demo world, an in-memory stand-in for demos, screenshots and UI
  tests. A shared contract suite runs against both worlds.
- `crates/keitora-term` is the general terminal crate: the terminal model, keitora-herdr's byte-stream
  client, keys, selection and links. `crates/keitora-terminal` is the app's pane crate on top of it.
- `crates/keitora-core` holds the domain logic. Task logic lives in one place,
  `crates/keitora-tasks`, which both the app and the `keitora` CLI (`crates/keitora-cli`) use, so
  the two always agree on how tasks behave.

## Running a development build

A build that isn't installed (`cargo run -p keitora-app`, the harness) never opens your real home.
It refuses to start until it's told which home to use. Give it a Test home:

```sh
pwsh scripts/test-home.ps1                # create (or refresh) one and print how to launch on it
pwsh scripts/test-home.ps1 -Launch app    # then start the app on it
pwsh scripts/test-home.ps1 -Reset         # delete and rebuild it first
```

A Test home is a throwaway home under one folder (`%TEMP%\keitora-test-home` by default; `-Dir`
moves it): placeholder git projects with their own registry, Keitora home, herdr server and fake
agent CLIs. The app runs its real code there, and nothing it does reaches your real projects,
`~/.claude` or `~/.codex`. You can also name a home yourself with `--home DIR` (or one flag per
path; `cargo run -p keitora-app -- --help` lists them). Pointing those flags at your real folders
gets your real home.

The demo, screenshots and perf runs live in the harness: `cargo run -p keitora-harness` shows the
Demo world, and `pwsh scripts/test-home.ps1 -Launch harness screenshot out.png --view rail` takes a
screenshot on a Test home.

If you ever have to stop a stray Keitora or herdr process, stop it by PID. Killing by image name
also takes down any copy of Keitora you're actually using.

## How Keitora finds herdr

Keitora uses the first of these that is an executable file:

1. `[pty] herdr_bin` in `keitora.toml`
2. `KEITORA_HERDR_BIN`
3. `herdr` (`herdr.exe`) on Keitora's own process `PATH`
4. macOS and Linux: `/opt/homebrew/bin/herdr`, `/usr/local/bin/herdr`, then `~/.local/bin/herdr`
5. the newest `~/.herdr/packages/standalone/releases/<version>-<triple>/herdr`, chosen by version
6. macOS and Linux: the first `herdr` on your login-shell `PATH`. An app launched from the Dock or
   Finder gets a minimal `PATH`, so this is how installs in places like `~/.cargo/bin` are found.
   It only runs when steps 1 to 5 found nothing, and it runs in the background so a slow shell
   doesn't delay the window.

If none of these exist, Keitora still tries a bare `herdr` when it starts the server. A herdr server
that's already running is recognised by name, not path, so it stays recognised when herdr updates
itself into a new directory.

Panes get your login-shell `PATH` first (so asdf, mise, nvm or pyenv shims still win), then the
step 4 directories, then Keitora's own `PATH`.

If herdr can't be found, the app still opens and the sidebar shows where it looked (the full list is
in `keitora.log`). Install herdr (the card's **Install herdr** does it for you) or set `herdr_bin`,
then press **Restart** on that card.

Every install or upgrade Keitora runs, and every herdr picked with **Browse**, writes the binary's
path to `[pty] herdr_bin`. That is step 1 above, so the new herdr wins over an older one still on
`PATH`. **Settings > Dependencies > Clear (use discovery)** removes the pin and goes back to steps 2
to 6. If the herdr server is still running the old version when the pin changes, the sidebar offers
**Restart to finish**.

Keitora picks how to install herdr itself: the vendor script (which installs into `~/.herdr` and
`~/.local/bin`) when it can, which is only ever on a release build, otherwise a direct download of
a checksummed release into `<KEITORA_HOME>/bin/herdr/<version>/`. A dev home (`KEITORA_HOME` or `KEITORA_HERDR_BIN` set, as
a Test home (`scripts/test-home.ps1`) does) never runs the vendor script, so it never touches your
real herdr. The
dependency tests use fakes and temp directories only: they never touch the real home directory,
spawn a shell, download anything, or talk to a running herdr.

On macOS and Linux herdr's sockets live under `$KEITORA_HOME/herdr/config/herdr/`, and unix socket
paths are capped at 103 bytes on macOS (107 on Linux). A `KEITORA_HOME` long
enough to exceed that is rejected at startup with a message naming the path and the limit.

### Upgrading from ptyd

Older builds ran terminals in a bundled `keitora-ptyd` daemon, which is gone. You can delete
`~/.keitora/ptyd.sock`, `ptyd.lock`, `ptyd-state.json` and `ptyd.log`. If an old `keitora-ptyd` is
still running, stop it by PID.

## Commands

| Command | What it does |
| --- | --- |
| `pwsh scripts/test-home.ps1` | Create a Test home (see above) |
| `pwsh scripts/bundle.ps1 -SidecarDir <sidecar>` | Build the installer (Windows needs the keitora-herdr sidecar or `-NoSidecar`) |
| `pwsh scripts/perf.ps1` | Perf regression gate |
| `cargo test --workspace` | Rust tests |
| `yarn test` | Release-script tests (Vitest) |
| `yarn lint` | Biome on `scripts/` |
| `yarn format` | Format `scripts/` with Biome |
| `yarn lint:rust` | `cargo fmt --check` and Clippy across the workspace |

`./keitora` at the repo root runs the CLI from source. It uses a built binary if there is one, and
falls back to `cargo run -p keitora-cli`.

## Checks

- New Rust logic comes with `#[cfg(test)]` tests in the same change. `cargo test --workspace` and
  `yarn test` (the release scripts) must pass.
- The build has zero warnings. The release scripts are checked by Biome (`noExplicitAny` is an
  error) and `tsc --noEmit`. Rust uses `rustfmt` and Clippy with `clippy::all` and rustc `warnings` denied
  workspace-wide.
- CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`, Clippy with warnings as errors and
  `cargo test` on Windows, macOS and Linux, Clippy and the tests of the harness's `perf` and
  `screenshot` features on Windows, and Biome, `tsc` and `yarn test` for the scripts.
  `rust-toolchain.toml` pins the Rust version; rustup installs it automatically.
- The pre-commit hook (husky + lint-staged) formats and lints staged files, runs Clippy when Rust
  changed, and `tsc` when a script changed. It installs on `yarn install` and does nothing in a
  worktree that hasn't run it. It formats the staged version of a file, so stage the whole file
  before committing.
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/).
- This repo is public. Use placeholder names in tests, fixtures, docs and commit messages, never
  real projects, people or machines. [AGENTS.md](AGENTS.md) has the list of placeholders.

Recommended editor setup: VS Code with the
[rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
extension.

## Releases

Releases are cut by tagging. `yarn release` bumps the app's version in
`crates/keitora-app/Cargo.toml` and `Cargo.lock`, commits, tags `v<version>` and pushes; the tag
push runs `.github/workflows/release.yml`, which builds, signs and publishes the Windows installer.
The script never builds or uploads anything itself.

```sh
yarn release --patch        # or --minor, --major, or --set X.Y.Z
yarn release --dry-run      # print every step and change nothing (works from any branch)
```

`--set X.Y.Z` must be greater than the current version. `--skip-ci-check` releases without a passing
CI run for `HEAD`, for example while Actions is down.

The script refuses to run unless:

- you are on `main`, with a clean working tree that isn't behind `origin/main`;
- the tag doesn't exist yet and the version files agree with each other;
- the latest `ci.yml` run for `HEAD` passed (unless `--skip-ci-check`).

It then commits `chore(release): vX.Y.Z`, tags it and pushes `main` and the tag in one atomic push.
If the push fails nothing reaches the remote, and the script undoes the local commit and tag. Only
admins can run it: `main`'s ruleset requires pull requests from everyone else.

`release.yml` builds Windows and Mac (Apple silicon). Its `version` job checks the tag against the
app crate. `sidecar` and `sidecar-macos` build keitora-herdr from the fork `scripts/herdr-fork.json`
pins; the Mac one hands it on as a tar file, which keeps its "can run" permission. On a tag,
`windows-release` bundles and signs `Keitora_<v>_x64-setup.exe` and its updater signature (`.sig`),
and `macos-release` bundles, signs and notarizes `Keitora_<v>_aarch64.dmg`, `Keitora.app.tar.gz` and
its `.sig`. Then `publish` checks all five files together and makes the release on the repo's
[Releases page](https://github.com/rudoi/keitora/releases). A tag publishes only when both platforms
built. Those are the names the Tauri updater looks for, so installed copies of the old Tauri app,
on Windows and on Mac, update into it (see [packaging/README.md](packaging/README.md)). The
release's notes start with `packaging/release-notes.md`, then GitHub's generated notes.

Pull requests that touch the release files run `windows-build` and `macos-build`: the same build,
unsigned, with no secrets, publishing nothing. A weekly scheduled run keeps the build cache warm
and catches runner drift. The whole tag run takes about two hours, because the Mac job notarizes
twice.

If a tag's build fails, the tag exists but there is no release. Fix the cause and re-run the failed
jobs on that tag; publishing replaces any assets already uploaded. Or fix forward and release a new
patch version.

### One-time signing setup

Tag runs use the `release` environment. It holds:

| Name | Kind | Value |
| --- | --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | `release` environment secret | the updater's private key (see below) |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | `release` environment secret | its password |
| `MACOS_CERTIFICATE_P12` | `release` environment secret | base64 of the Developer ID Application `.p12` |
| `MACOS_CERTIFICATE_PASSWORD` | `release` environment secret | its export password |
| `APPLE_API_KEY_P8` | `release` environment secret | the App Store Connect key's `.p8` file (see "Mac signing and notarization") |
| `APPLE_API_KEY` | `release` environment secret | that key's Key ID |
| `APPLE_API_ISSUER` | `release` environment secret | its Issuer ID |
| `MACOS_SIGNING_SHA1` | `release` environment variable | the certificate's 40-character SHA-1 |
| `MACOS_SIGNING_IDENTITY` | `release` environment variable | the identity's full name; for people, no workflow needs it |
| `MACOS_TEAM_ID` | `release` environment variable | the 10-character Apple Team ID |
| `WINDOWS_CERTIFICATE_PFX` | `release` environment secret | optional: base64 of an Authenticode `.pfx` |
| `WINDOWS_CERTIFICATE_PASSWORD` | `release` environment secret | optional: its password |
| `KEITORA_WINDOWS_SIGN_COMMAND` | repository variable | optional: a signing command, for a cloud signer |

The updater secrets keep their `TAURI_*` names because the key itself must stay the one installed
Tauri copies trust; renaming the secrets in the repo settings is optional. A tag run fails while
the updater key or any Mac setting is missing; Authenticode runs only when its secrets are set.
Variables may also be repository variables; the workflow reads either.

The `release` environment must exist first, restricted to `v*` tags so no other ref can read the
key:

```sh
gh api -X PUT repos/{owner}/{repo}/environments/release --input - <<'EOF'
{"deployment_branch_policy": {"protected_branches": false, "custom_branch_policies": true}}
EOF
gh api -X POST repos/{owner}/{repo}/environments/release/deployment-branch-policies -f name='v*' -f type=tag
```

### Mac signing and notarization

A Mac release is signed with a **Developer ID Application** certificate. macOS ties a Screen
Recording grant to the app's designated requirement, which for a Developer ID signature is the
bundle id plus the Team ID. So a renewed certificate from the same team keeps everyone's grant,
while any other kind of signature resets it. The release job refuses any certificate that Apple's
Developer ID authority didn't issue, and the bundle refuses an app, CLI or helper that isn't signed
by the team in `MACOS_TEAM_ID` with the hardened runtime.

`MACOS_TEAM_ID` is the 10-character Team ID. It is shown in the Apple Developer account
(Membership details) and at the end of the certificate's name: `Developer ID Application: <name>
(<Team ID>)`. If it is unset, the release job reads it from `MACOS_SIGNING_IDENTITY`.

Upload the identity from the Mac that holds it, in your own terminal:

```sh
security find-identity -v -p codesigning           # copy the identity's 40-character SHA-1
bash scripts/macos-signing-secrets.sh <SHA-1>
```

The script puts a random export password on the clipboard and walks you through exporting that one
identity from Keychain Access to `~/keitora-signing-export/signing.p12`. The GUI exports only that
identity; `security export -t identities` would export every identity in the keychain. The script
checks that the `.p12` holds the certificate you named and uploads it with `gh secret set` over
stdin, so neither the key nor the password is printed or passed as an argument. It sets
`MACOS_CERTIFICATE_P12`, `MACOS_CERTIFICATE_PASSWORD`, `MACOS_SIGNING_SHA1`,
`MACOS_SIGNING_IDENTITY` and `MACOS_TEAM_ID` in the `release` environment, then shreds the `.p12`
and clears the clipboard. It refuses an identity that isn't Developer ID Application.

**Rotating the certificate:** when it is renewed or replaced, re-run the script with the new
SHA-1. Keep the same team, or every user's Screen Recording grant resets.

**Notarization.** Gatekeeper opens a downloaded app without the **Open Anyway** step only if Apple
has notarized that exact build. Tag runs notarize with an App Store Connect API key: the packager
submits and staples the app, then the bundle submits and staples the DMG and checks Gatekeeper's
verdict. A rejected submission prints Apple's log.

1. In App Store Connect, open **Users and Access → Integrations → App Store Connect API → Team
   Keys**. The Account Holder has to request access before the first key.
2. Generate a key with the **Developer** role. Note its **Key ID** and the **Issuer ID**, and
   download `AuthKey_<KEYID>.p8`. Apple shows the download only once.
3. Store it in the `release` environment, then back up the `.p8` offline and delete it:

```sh
gh secret set APPLE_API_KEY_P8 --env release < ~/Downloads/AuthKey_<KEYID>.p8
gh secret set APPLE_API_KEY --env release --body <KEYID>
gh secret set APPLE_API_ISSUER --env release --body <ISSUER-UUID>
```

**The signed trial.** Before the first Mac tag, prove the settings without publishing: in Actions,
open **Release → Run workflow** and tick `signed-trial`. It runs the Mac release job in the
`release` environment: signed, notarized and checked, at the app crate's version. Its files go only
to the run's `keitora-macos-trial` artifact; it never tags or publishes. The environment allows only
`v*` tags, so first add a deployment rule for the branch you run it on (for example `main`), and
remove that rule when the trial is done.

### Updater signing

Keitora checks `https://api.github.com/repos/rudoi/keitora/releases/latest` (30 s after launch, then
every 6 h, unless *Automatically check for updates* is off in Settings) and installs a newer release
in place. herdr is left running, so sessions survive. The app installs only files signed with the
updater key whose **public** half is committed in `crates/keitora-updater/updater-key.pub` (the app
embeds it).

The private key and its password are secrets in the `release` environment:

```sh
bash scripts/updater-signing-key.sh     # from the repo root, in your own terminal
```

The script generates the key with a random password, which it puts on the clipboard for the
`tauri signer` prompts so the password is never shown or typed. It writes the public key into
`crates/keitora-updater/updater-key.pub` and proves the pair by signing a scratch file and checking
it with `scripts/check-updater-sig.ts`. Then it uploads the key and password over stdin. Finally it
hands you the password and `~/keitora-updater/keitora-updater.key` to back up offline before
deleting the local copy. If anything fails before the upload, the public key file is put back as it
was. Commit it afterwards.

- **Losing the key strands every installed copy.** Installed apps can only verify updates signed
  with the key they trust, so a release signed by a new key must be installed by hand.
- **Rotating** means shipping a release, signed with the old key, whose key file holds the new
  public key. Every release after that is signed with the new key. Installed Tauri copies embed the
  old key, so they need that bridging release too.
- Tag builds fail without the key, and fail (`UPDATER_PUBKEY_PLACEHOLDER`) if the pubkey is still
  the `REPLACE_WITH_UPDATER_PUBKEY` placeholder. `scripts/check-updater-sig.ts` also fails a tag build
  whose `.sig` was made by a key other than the configured pubkey.
- `KEITORA_UPDATE_URL` points a development build's updater at a test server. Downloads still
  have to verify against the embedded public key.

Windows installers are unsigned for now, so SmartScreen warns on first install.
