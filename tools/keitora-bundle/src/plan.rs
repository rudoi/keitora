//! What a bundle run does, decided before anything runs: the packager config, which
//! signing steps the environment allows, the herdr sidecar, and the published names. Pure
//! over an injected environment, so every decision is tested.

use std::path::{Path, PathBuf};

use cargo_packager::config::{Binary, MacOsConfig, NsisConfig, Resource, WindowsConfig};
use cargo_packager::{Config, PackageFormat};

use crate::fingerprint::{self, BuildInfo};

pub use brand::PUBLISHER;

/// The app's own names, shared with it and its `build.rs`.
#[path = "../../../crates/keitora-app/src/shell/brand.rs"]
mod brand;

/// The installed Keitora's names, which a bundle is made under: it replaces a Tauri install in
/// place and is the Tauri updater's next version. The installer's folder, uninstall key and
/// shortcuts all follow the product name, and the shortcuts' AppUserModelID is the identifier,
/// the app's own `shell::identity::APP_ID`.
///
/// The product name (the install folder, the uninstall key, the `.app`).
pub const PRODUCT_NAME: &str = brand::MAIN.app_name;
/// The identifier (the AUMID, the macOS bundle identifier).
pub const IDENTIFIER: &str = brand::MAIN.app_id;
/// The published files' prefix, after the Tauri updater's `Keitora_…` pattern.
pub const ARTIFACT_PREFIX: &str = brand::MAIN.artifact_prefix;
/// What the installer says the app is.
pub const DESCRIPTION: &str = "Keitora";

/// The folders the uninstaller's "delete app data" box removes: the Tauri uninstaller's own
/// pair. Never the install folder (whose `bin\` holds the managed CLI) and never the Keitora
/// home.
pub fn appdata_paths() -> Vec<String> {
    vec![
        "$APPDATA\\$IDENTIFIER".into(),
        "$LOCALAPPDATA\\$IDENTIFIER".into(),
    ]
}

/// The app's binary (its Cargo package and bin name).
pub const BINARY: &str = "keitora-app";
/// The `keitora` CLI's Cargo package; it builds as [`CLI_BUILT`].
pub const CLI_PACKAGE: &str = "keitora-cli";
/// The CLI's built binary name.
pub const CLI_BUILT: &str = "keitora";
/// The CLI's name beside the app exe: the Tauri app's sidecar name, so the CLI is found
/// the same way (`keitora_core::run::tools::bundled_cli`) and session hooks embed one path shape.
pub const CLI_BUNDLED: &str = "keitora-cli";
/// The bundled keitora-herdr's executable, in the install's [`SIDECAR_DIR`] folder.
pub const SIDECAR: &str = "keitora-herdr";
/// The folder the bundled build sits in (`<install>\herdr` on Windows,
/// `Contents/Resources/herdr` in a macOS app): only it goes on a pane's `PATH`, never the folder
/// with the app and its uninstaller.
pub const SIDECAR_DIR: &str = "herdr";
/// The exact ConPTY set the build needs beside it on Windows (any other set stops it).
pub const CONPTY_SET: [&str; 4] = [
    "conpty/arm64/OpenConsole.exe",
    "conpty/conpty.dll",
    "conpty/herdr-conpty.json",
    "conpty/x64/OpenConsole.exe",
];
/// The installer template: cargo-packager's, plus the herdr block's marker (see
/// [`render_installer`]), stopping the managed server and clearing `herdr\` before an uninstall,
/// and naming its exe in the uninstall entry as a Tauri install does (`packaging/nsis`). A bundle
/// renders it to [`Paths::nsis_template`] and packages that copy.
pub const NSIS_TEMPLATE: &str = "packaging/nsis/installer.nsi";
/// The line of [`NSIS_TEMPLATE`]'s install section that [`render_installer`] replaces.
pub const NSIS_HERDR_MARKER: &str = "  ;@keitora-herdr-block@";
/// The template it is made from, kept as published to check the additions against.
pub const NSIS_UPSTREAM: &str = "packaging/nsis/installer.upstream.nsi";
/// The timestamp server when none is named.
pub const DEFAULT_TIMESTAMP_URL: &str = "http://timestamp.digicert.com";

/// The oldest macOS the app runs on (GPUI's Metal shaders target it, gpui-pre-apple).
pub const MACOS_MINIMUM: &str = "12.0";

/// The environment variables a bundle reads (names only; values never leave `Signing`).
pub mod env {
    pub const WINDOWS_CERT_THUMBPRINT: &str = "KEITORA_WINDOWS_CERT_THUMBPRINT";
    pub const WINDOWS_SIGN_COMMAND: &str = "KEITORA_WINDOWS_SIGN_COMMAND";
    pub const WINDOWS_TIMESTAMP_URL: &str = "KEITORA_WINDOWS_TIMESTAMP_URL";
    pub const APPLE_SIGNING_IDENTITY: &str = "APPLE_SIGNING_IDENTITY";
    pub const APPLE_API_KEY: &str = "APPLE_API_KEY";
    pub const APPLE_API_ISSUER: &str = "APPLE_API_ISSUER";
    pub const APPLE_API_KEY_PATH: &str = "APPLE_API_KEY_PATH";
    pub const UPDATER_KEY: &str = "TAURI_SIGNING_PRIVATE_KEY";
    pub const UPDATER_KEY_PASSWORD: &str = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD";
    pub const SIDECAR_DIR: &str = "KEITORA_SIDECAR_DIR";
    /// The Apple Team ID a notarized release must be signed by (10 characters, A-Z and 0-9).
    /// Not `APPLE_TEAM_ID`: the packager reads that one itself, so the bundle clears it.
    pub const MAC_TEAM_ID: &str = "KEITORA_MAC_TEAM_ID";
    /// The App Store Connect key that notarizes (Tauri's release uses the same).
    pub const APPLE_API: [&str; 3] = [APPLE_API_KEY, APPLE_API_ISSUER, APPLE_API_KEY_PATH];
    /// Variables cargo-packager reads on its own for macOS signing and notarization; the
    /// bundle clears the ones its plan didn't choose, so the plan and the packager agree.
    pub const PACKAGER_APPLE: &[&str] = &[
        "APPLE_CERTIFICATE",
        "APPLE_CERTIFICATE_PASSWORD",
        "APPLE_KEYCHAIN_PROFILE",
        "APPLE_ID",
        "APPLE_PASSWORD",
        "APPLE_TEAM_ID",
    ];
}

/// The machine a bundle is made on: each makes only its own formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Windows,
    MacOs,
}

impl Host {
    /// This machine, when it can bundle (Linux packages are another task).
    pub fn current() -> Option<Host> {
        if cfg!(windows) {
            Some(Host::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Host::MacOs)
        } else {
            None
        }
    }

    /// The bundled build's exe within a sidecar folder.
    pub fn sidecar_exe(self) -> String {
        format!("{SIDECAR_DIR}/{SIDECAR}{}", self.exe_suffix())
    }

    /// An executable's file extension here.
    pub fn exe_suffix(self) -> &'static str {
        match self {
            Host::Windows => ".exe",
            Host::MacOs => "",
        }
    }

    /// The formats the packager makes here: the NSIS installer (never MSI), or the app
    /// (its DMG is made by [`crate::dmg`]).
    pub fn formats(self) -> Vec<PackageFormat> {
        match self {
            Host::Windows => vec![PackageFormat::Nsis],
            Host::MacOs => vec![PackageFormat::App],
        }
    }

    /// The architecture as the published names spell it (Tauri's: `x64` on both, `arm64`
    /// on Windows, `aarch64` on macOS).
    pub fn arch_label(self, arch: &str) -> String {
        match (self, arch) {
            (_, "x86_64") => "x64".into(),
            (Host::Windows, "aarch64") => "arm64".into(),
            (_, a) => a.into(),
        }
    }
}

/// How the Windows exe and installer are Authenticode-signed.
#[derive(Clone, PartialEq, Eq)]
pub enum Authenticode {
    /// A certificate in the user's store, by SHA-1 thumbprint (signtool from the SDK).
    Thumbprint(String),
    /// A command run per file, `%1` standing for the file.
    Command(String),
}

impl Authenticode {
    /// What kind of signing it is, for logs and the summary (never the value).
    pub fn label(&self) -> &'static str {
        match self {
            Authenticode::Thumbprint(_) => "certificate thumbprint",
            Authenticode::Command(_) => "sign command",
        }
    }
}

/// Names the kind only: a command or thumbprint is never printed.
impl std::fmt::Debug for Authenticode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The updater signing key: the Tauri channel's minisign key (ADR 0002).
#[derive(Clone, PartialEq, Eq)]
pub struct UpdaterKey {
    pub key: String,
    /// Empty when the key has none (never prompted).
    pub password: String,
}

/// Which signing steps run. Its `Debug` names the steps, never the values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Signing {
    pub authenticode: Option<Authenticode>,
    pub timestamp_url: String,
    pub mac_identity: Option<String>,
    /// Notarize with an App Store Connect API key (the three `APPLE_API_*` variables).
    pub notarize: bool,
    /// The Apple Team ID the signature must name; always set when notarizing.
    pub mac_team: Option<String>,
    pub updater: Option<UpdaterKey>,
}

impl std::fmt::Debug for Signing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signing")
            .field("authenticode", &self.authenticode_step())
            .field("mac_identity", &self.mac_identity.is_some())
            .field("notarize", &self.notarize)
            .field("mac_team", &self.mac_team.is_some())
            .field("updater", &self.updater.is_some())
            .finish()
    }
}

impl Signing {
    /// What the Authenticode step is, for the summary.
    pub fn authenticode_step(&self) -> &'static str {
        self.authenticode
            .as_ref()
            .map_or("unsigned", Authenticode::label)
    }
}

/// Decide the signing steps from the environment. A sign command must hold a standalone
/// `%1` (cargo-packager splits it on spaces and substitutes only that token); with both a
/// command and a thumbprint, the command wins (as in cargo-packager).
pub fn signing(env: &dyn Fn(&str) -> Option<String>) -> Result<Signing, String> {
    let get = |k: &str| env(k).filter(|v| !v.trim().is_empty());
    let authenticode = match (
        get(env::WINDOWS_SIGN_COMMAND),
        get(env::WINDOWS_CERT_THUMBPRINT),
    ) {
        (Some(cmd), _) => {
            // The packager trims it and runs its first token; `%1` must be a later one.
            let cmd = cmd.trim().to_string();
            if !cmd.split(' ').skip(1).any(|t| t == "%1") {
                return Err(format!(
                    "{} needs a program, then a standalone %1 for the file to sign",
                    env::WINDOWS_SIGN_COMMAND
                ));
            }
            Some(Authenticode::Command(cmd))
        }
        (None, Some(thumb)) => {
            // As pasted from the certificate dialog: spaces, an invisible mark, a newline.
            let hex: String = thumb.chars().filter(char::is_ascii_hexdigit).collect();
            if hex.len() != 40
                || thumb
                    .chars()
                    .any(|c| c.is_ascii_alphanumeric() && !c.is_ascii_hexdigit())
            {
                return Err(format!(
                    "{} must be a certificate's 40-digit SHA-1 thumbprint",
                    env::WINDOWS_CERT_THUMBPRINT
                ));
            }
            Some(Authenticode::Thumbprint(hex))
        }
        (None, None) => None,
    };
    let mac_identity = get(env::APPLE_SIGNING_IDENTITY);
    let notarize = env::APPLE_API.iter().all(|k| get(k).is_some());
    // The packager signs (and notarizes) the app only with an identity: without one, Apple
    // would be sent an unsigned DMG.
    if notarize && mac_identity.is_none() {
        return Err(format!(
            "notarizing needs {} as well as the App Store Connect key",
            env::APPLE_SIGNING_IDENTITY
        ));
    }
    let mac_team = get(env::MAC_TEAM_ID).map(|t| t.trim().to_string());
    if notarize && !mac_team.as_deref().is_some_and(is_team_id) {
        return Err(format!(
            "notarizing needs {} set to the Apple Team ID the release is signed by \
             (10 characters, A-Z and 0-9)",
            env::MAC_TEAM_ID
        ));
    }
    Ok(Signing {
        authenticode,
        timestamp_url: get(env::WINDOWS_TIMESTAMP_URL)
            .unwrap_or_else(|| DEFAULT_TIMESTAMP_URL.into()),
        mac_identity,
        notarize,
        mac_team,
        updater: get(env::UPDATER_KEY).map(|key| UpdaterKey {
            key,
            password: env(env::UPDATER_KEY_PASSWORD).unwrap_or_default(),
        }),
    })
}

/// Whether `team` has the shape of an Apple Team ID: 10 characters, each A-Z or 0-9.
pub fn is_team_id(team: &str) -> bool {
    team.len() == 10
        && team
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// The updater key's text: `value` itself, or the file it names (the Tauri CLI takes either).
pub fn key_material(value: &str, read: &dyn Fn(&Path) -> Option<String>) -> String {
    read(Path::new(value))
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|| value.to_string())
}

/// The variables to remove from the process before the packager runs: every one of its own
/// Apple variables, and the API key trio too when the plan doesn't notarize.
pub fn vars_to_clear(s: &Signing) -> Vec<&'static str> {
    let mut v = env::PACKAGER_APPLE.to_vec();
    if !s.notarize {
        v.extend(env::APPLE_API);
    }
    v
}

/// What the release build's environment sets on `host`: the macOS the binaries target.
pub fn build_env(host: Host) -> Vec<(&'static str, &'static str)> {
    match host {
        Host::Windows => Vec::new(),
        Host::MacOs => vec![("MACOSX_DEPLOYMENT_TARGET", MACOS_MINIMUM)],
    }
}

/// The sidecar `given` for a bundle on `host`. A bundle without one is refused unless it opts
/// out (`no_sidecar`, Windows dry runs only): a macOS bundle can't start a terminal without one,
/// and a Windows installer without one can't replace the installed build. An installer made
/// without one leaves the installed `herdr\` and its running server alone.
pub fn require_sidecar(
    host: Host,
    given: Option<Sidecar>,
    no_sidecar: bool,
) -> Result<Option<Sidecar>, String> {
    if given.is_some() && no_sidecar {
        return Err("`--no-sidecar` and a sidecar folder were both given".into());
    }
    if given.is_none() && host == Host::MacOs {
        let mut e = format!(
            "a macOS bundle must ship the helper: build it with \
             `python3 scripts/herdr-fork-build.py` and pass `--sidecar-dir` (or set `{}`)",
            env::SIDECAR_DIR
        );
        if no_sidecar {
            e.push_str("; `--no-sidecar` is for Windows dry runs only");
        }
        return Err(e);
    }
    if given.is_none() && host == Host::Windows && !no_sidecar {
        return Err(format!(
            "a Windows bundle must ship keitora-herdr: build it with \
             `python3 scripts/herdr-fork-build.py` and pass `--sidecar-dir` (or set `{}`), \
             or pass `--no-sidecar` for a dry run that ships none",
            env::SIDECAR_DIR
        ));
    }
    Ok(given)
}

/// Whether `path` is a file that can run: on Unix one with an execute bit (elsewhere the bit
/// doesn't exist).
pub(crate) fn is_runnable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| {
        #[cfg(unix)]
        let runs = std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let runs = true;
        m.is_file() && runs
    })
}

/// A checked keitora-herdr sidecar: the folder `scripts/herdr-fork-build.py` writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidecar {
    pub dir: PathBuf,
    /// The build it is (`build-info.json`).
    pub version: String,
    /// Its `build-info.json`, whose file hashes the folder was checked against.
    pub info: BuildInfo,
    /// The build's fingerprint ([`fingerprint::fingerprint`] of `info`): as an unsigned bundle
    /// ships it, until [`stage_sidecar`] sets the one of the bundle's own signing.
    pub fingerprint: String,
}

/// The version `scripts/herdr-fork.json` pins: the only sidecar this app may ship.
pub fn pinned_version(pin_json: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(pin_json).map_err(|e| e.to_string())?;
    v.get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "the pin has no version".into())
}

/// Check the sidecar folder `dir` for `host`: the build (`host.sidecar_exe()`), on Windows with
/// exactly [`CONPTY_SET`] beside it and on macOS runnable with no ConPTY at all, its licenses, and a
/// `build-info.json` naming `want` (the pinned build) whose `files` are exactly the files under
/// `herdr/`, each with its listed hash. This runs on the unsigned build, before it is staged.
pub fn sidecar(dir: &Path, host: Host, want: &str) -> Result<Sidecar, String> {
    let herdr = dir.join(SIDECAR_DIR);
    let exe = dir.join(host.sidecar_exe());
    if !exe.is_file() {
        return Err(format!("no sidecar at {}", exe.display()));
    }
    if host == Host::MacOs && !is_runnable(&exe) {
        return Err(format!("the sidecar {} can't be run", exe.display()));
    }
    let mut conpty = Vec::new();
    list_files(&herdr.join("conpty"), &herdr, &mut conpty);
    conpty.sort();
    let want_conpty: &[&str] = match host {
        Host::Windows => &CONPTY_SET,
        Host::MacOs => &[],
    };
    if conpty != want_conpty {
        return Err(format!(
            "{} must hold exactly {want_conpty:?}, not {conpty:?}",
            herdr.join("conpty").display()
        ));
    }
    for f in [
        "licenses/keitora-herdr/LICENSE",
        "licenses/keitora-herdr/NOTICE",
    ] {
        if !dir.join(f).is_file() {
            return Err(format!("the sidecar has no {f}"));
        }
    }
    let json = std::fs::read_to_string(dir.join("build-info.json"))
        .map_err(|e| format!("the sidecar's build-info.json: {e}"))?;
    let info = fingerprint::parse_build_info(&json)?;
    if info.version != want {
        return Err(format!(
            "the sidecar is keitora-herdr {}, but this app pins {want}",
            info.version
        ));
    }
    check_build_files(dir, &info)?;
    Ok(Sidecar {
        dir: dir.to_path_buf(),
        version: info.version.clone(),
        fingerprint: fingerprint::fingerprint(&info, false),
        info,
    })
}

/// Whether the files under `dir/herdr` are exactly `info.files`, each with its listed hash.
fn check_build_files(dir: &Path, info: &BuildInfo) -> Result<(), String> {
    let mismatch =
        |what: String| format!("the sidecar's build-info.json doesn't match its files: {what}");
    let mut found = Vec::new();
    list_files(&dir.join(SIDECAR_DIR), dir, &mut found);
    found.sort();
    let listed: Vec<String> = info.files.keys().cloned().collect();
    if found != listed {
        return Err(mismatch(format!(
            "herdr/ holds {found:?}, build-info.json lists {listed:?}"
        )));
    }
    for (path, want) in &info.files {
        let got = crate::summary::sha256_file(&dir.join(path))
            .map_err(|e| mismatch(format!("{path}: {e}")))?;
        if &got != want {
            return Err(mismatch(format!("{path} hashes to {got}, not {want}")));
        }
    }
    Ok(())
}

/// A fresh copy of `s` at `to`, to be signed and packed there, with the fingerprint of a bundle
/// that Authenticode-signs its `keitora-herdr.exe` (`signed`) or not: the build's own folder
/// stays as it was built.
pub fn stage_sidecar(s: &Sidecar, to: &Path, signed: bool) -> Result<Sidecar, String> {
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    copy_dir(&s.dir, to).map_err(|e| format!("copy the sidecar to {}: {e}", to.display()))?;
    Ok(Sidecar {
        dir: to.to_path_buf(),
        fingerprint: fingerprint::fingerprint(&s.info, signed),
        ..s.clone()
    })
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

/// Every file under `dir`, as a `/`-separated path relative to `base`.
fn list_files(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            list_files(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// Whether the vendored installer template is the upstream one plus only the marked
/// additions: drop every `; keitora:` … `; keitora: end` block and compare.
pub fn template_is_upstream_plus_additions(vendored: &str, upstream: &str) -> bool {
    let mut kept = String::new();
    let mut skipping = false;
    for line in vendored.lines() {
        let t = line.trim();
        if t == "; keitora: end" {
            skipping = false;
            continue;
        }
        if t.starts_with("; keitora:") {
            skipping = true;
            continue;
        }
        if !skipping {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    let norm = |s: &str| s.lines().map(|l| format!("{l}\n")).collect::<String>();
    !skipping && kept == norm(upstream) && vendored != upstream
}

/// What the installer's herdr block installs: the bundled build, by fingerprint and file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HerdrBlock {
    /// The build's fingerprint, as `herdr/build-fingerprint`'s first line holds it.
    pub fingerprint: String,
    /// Every file under the staged `herdr/`, `/`-separated and relative to the sidecar root,
    /// sorted (`herdr/build-fingerprint` among them).
    pub files: Vec<String>,
    /// The staged sidecar folder the installer compiler copies the files from.
    pub source: PathBuf,
}

impl HerdrBlock {
    /// The block for the staged (fingerprinted) sidecar `s`: the files are listed from disk.
    pub fn of_staged(s: &Sidecar) -> HerdrBlock {
        HerdrBlock {
            fingerprint: s.fingerprint.clone(),
            files: staged_herdr_files(&s.dir),
            source: s.dir.clone(),
        }
    }
}

/// Every file under `sidecar_dir/herdr`, `/`-separated and relative to `sidecar_dir`, sorted.
pub fn staged_herdr_files(sidecar_dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    list_files(&sidecar_dir.join(SIDECAR_DIR), sidecar_dir, &mut files);
    files.sort();
    files
}

/// Characters that would change an NSIS line or the packager's handlebars rendering.
fn nsis_unsafe(s: &str) -> bool {
    s.contains('$') || s.contains('"') || s.contains("{{") || s.contains("}}")
}

/// A herdr path as the installer writes it: relative to the install folder, `\`-separated.
fn install_path(rel: &str) -> String {
    rel.replace('/', "\\")
}

/// The vendored installer `template` with its [`NSIS_HERDR_MARKER`] line replaced, for a bundle
/// that ships `herdr` (a sidecar) or none.
///
/// With a sidecar, the install compares the installed `herdr\build-fingerprint` with this build's
/// and checks that every file of it is there. When both hold, it neither stops the managed server
/// nor touches `herdr\`: the running server is this build and the new app adopts it. Otherwise it
/// stops the server, clears `herdr\` and installs every file, as before. A server that won't stop
/// still aborts the install before `herdr\` is cleared, so a changed build's locked files are
/// never half-replaced. Only the file names are checked, never their bytes (NSIS can't hash).
///
/// Without one, it defines `HERDR_KEEP` and never stops the server or touches `herdr\`.
///
/// Refused: a marker that isn't there exactly once; a fingerprint that isn't 64 lowercase hex;
/// no files; a file outside `herdr/`, or with `$`, `"`, `{{` or `\`; a source folder with
/// `$`, `"` or `{{`.
pub fn render_installer(template: &str, herdr: Option<&HerdrBlock>) -> Result<String, String> {
    let lines: Vec<&str> = template.split_inclusive('\n').collect();
    let is_marker = |l: &str| l.trim_end_matches(['\r', '\n']) == NSIS_HERDR_MARKER;
    let found = lines.iter().filter(|l| is_marker(l)).count();
    if found != 1 {
        return Err(format!(
            "the installer template must hold the line {NSIS_HERDR_MARKER:?} once, not {found} times"
        ));
    }
    let block = match herdr {
        Some(h) => herdr_block(h)?,
        None => vec![
            "  ; This installer ships no keitora-herdr: the installed herdr\\ and its running server are left alone.".into(),
            "  !define HERDR_KEEP".into(),
        ],
    };
    let mut out = String::with_capacity(template.len() + 4096);
    for line in lines {
        if !is_marker(line) {
            out.push_str(line);
            continue;
        }
        let eol = if line.ends_with("\r\n") {
            "\r\n"
        } else if line.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        for (i, generated) in block.iter().enumerate() {
            out.push_str(generated);
            if i + 1 < block.len() || !eol.is_empty() {
                out.push_str(if eol.is_empty() { "\n" } else { eol });
            }
        }
    }
    Ok(out)
}

/// The sidecar variant of the installer's herdr block, one line each.
fn herdr_block(h: &HerdrBlock) -> Result<Vec<String>, String> {
    if !fingerprint::is_sha256_hex(&h.fingerprint) {
        return Err(format!(
            "the herdr fingerprint {:?} is not a SHA-256",
            h.fingerprint
        ));
    }
    if h.files.is_empty() {
        return Err("the installer's herdr block lists no files".into());
    }
    let prefix = format!("{SIDECAR_DIR}/");
    for f in &h.files {
        if !f.starts_with(&prefix) || f.contains('\\') || f.contains("..") || nsis_unsafe(f) {
            return Err(format!(
                "the herdr file {f:?} can't be written into the installer"
            ));
        }
    }
    let source = h.source.to_string_lossy().replace('/', "\\");
    if nsis_unsafe(&source) {
        return Err(format!(
            "the staged sidecar folder {source:?} can't be written into the installer"
        ));
    }
    let source = source.trim_end_matches('\\');
    let mut b: Vec<String> = vec![
        format!("  !define HERDR_FP \"{}\"", h.fingerprint),
        "  StrCpy $R7 \"\"".into(),
        "  ${If} ${FileExists} \"$INSTDIR\\herdr\\build-fingerprint\"".into(),
        "    FileOpen $R8 \"$INSTDIR\\herdr\\build-fingerprint\" r".into(),
        "    FileRead $R8 $R7".into(),
        "    FileClose $R8".into(),
        "    ; line 1 keeps its terminator: strip trailing CR/LF".into(),
        "    ${Do}".into(),
        "      StrCpy $R6 $R7 1 -1".into(),
        "      ${If} $R6 == \"$\\n\"".into(),
        "      ${OrIf} $R6 == \"$\\r\"".into(),
        "        StrCpy $R7 $R7 -1".into(),
        "      ${Else}".into(),
        "        ${ExitDo}".into(),
        "      ${EndIf}".into(),
        "    ${Loop}".into(),
        "  ${EndIf}".into(),
        "  ; HerdrSame: the same build, and every file of it is there".into(),
        "  StrCpy $R5 \"1\"".into(),
    ];
    for f in &h.files {
        b.push(format!(
            "  ${{IfNot}} ${{FileExists}} \"$INSTDIR\\{}\"",
            install_path(f)
        ));
        b.push("    StrCpy $R5 \"0\"".into());
        b.push("  ${EndIf}".into());
    }
    b.extend([
        "  ${If} $R5 == \"1\"".to_string(),
        "  ${AndIf} $R7 == \"${HERDR_FP}\"".into(),
        "    ; same build: no stop, no clear, no herdr files".into(),
        "  ${Else}".into(),
        "    ; stop this install's managed terminal server (the bundled keitora-herdr holds herdr\\".into(),
        "    ; locked while it runs) and clear herdr\\, so no stale file is left beside it. A server".into(),
        "    ; that won't stop aborts the install here, before herdr\\ is cleared.".into(),
        "    ${If} ${FileExists} \"$INSTDIR\\${MAINBINARYNAME}.exe\"".into(),
        "      nsExec::Exec '\"$INSTDIR\\${MAINBINARYNAME}.exe\" --stop-managed-server'".into(),
        "      Pop $R0".into(),
        "      ; 1: it runs and could not be stopped (2 is an older build without the flag: none runs).".into(),
        "      ${If} $R0 == 1".into(),
        "        Abort \"${PRODUCTNAME}'s terminal server is still running and could not be stopped. Close ${PRODUCTNAME} and try again.\"".into(),
        "      ${EndIf}".into(),
        "    ${EndIf}".into(),
        "    RMDir /r \"$INSTDIR\\herdr\"".into(),
    ]);
    let mut dirs = std::collections::BTreeSet::new();
    for f in &h.files {
        let mut parent = Path::new(f).parent();
        while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
            dirs.insert(p.to_string_lossy().replace('\\', "/"));
            parent = p.parent();
        }
    }
    // Sorted, a folder comes before the folders inside it.
    for d in &dirs {
        b.push(format!(
            "    CreateDirectory \"$INSTDIR\\{}\"",
            install_path(d)
        ));
    }
    // The fingerprint file goes last: an install that stops partway must not leave a matching
    // fingerprint beside a missing or truncated file, or the next install of this build would
    // take it for whole and skip the repair.
    let fingerprint_file = format!("{SIDECAR_DIR}/{}", fingerprint::FILE);
    let (last, rest): (Vec<&String>, Vec<&String>) =
        h.files.iter().partition(|f| **f == fingerprint_file);
    for f in rest.into_iter().chain(last) {
        let to = install_path(f);
        b.push(format!("    File /a \"/oname={to}\" \"{source}\\{to}\""));
    }
    b.push("  ${EndIf}".into());
    Ok(b)
}

/// Whether the `rendered` installer script installs exactly `staged` (the files under the staged
/// `herdr/`, as [`staged_herdr_files`] lists them; empty for a bundle without a sidecar): one
/// `File /a "/oname=herdr\…"` line per file and no other, and no marker left. No tool here reads
/// a built installer's file list, so every Windows bundle checks the script it compiles.
pub fn check_rendered_installer(rendered: &str, staged: &[String]) -> Result<(), String> {
    if rendered
        .lines()
        .any(|l| l.trim_end_matches('\r') == NSIS_HERDR_MARKER)
    {
        return Err("the rendered installer still holds the herdr marker".into());
    }
    let prefix = format!("File /a \"/oname={SIDECAR_DIR}\\");
    let mut installed: Vec<String> = rendered
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix(prefix.as_str()))
        .filter_map(|rest| rest.split_once('"').map(|(name, _)| name))
        .map(|name| format!("{SIDECAR_DIR}/{}", name.replace('\\', "/")))
        .collect();
    installed.sort();
    let mut want = staged.to_vec();
    want.sort();
    if installed != want {
        return Err(format!(
            "the rendered installer installs {installed:?} into herdr\\, but the staged sidecar holds {want:?}"
        ));
    }
    if staged.is_empty() && !rendered.lines().any(|l| l.trim() == "!define HERDR_KEEP") {
        return Err("an installer without keitora-herdr must define HERDR_KEEP".into());
    }
    Ok(())
}

/// Where a bundle's files go, all absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// The repo root.
    pub repo: PathBuf,
    /// Cargo's target folder.
    pub target: PathBuf,
}

impl Paths {
    fn root(&self) -> PathBuf {
        self.target.join("keitora-bundle")
    }

    /// The release exe's copy the packager signs and packs (the build's own stays untouched).
    pub fn bin_dir(&self) -> PathBuf {
        self.root().join("bin")
    }

    /// The packager's output.
    pub fn out_dir(&self) -> PathBuf {
        self.root().join("out")
    }

    /// The installer template rendered for this bundle ([`render_installer`]); the packager
    /// compiles it. Outside `bin/` and `out/` (which each bundle clears) and the published set.
    pub fn nsis_template(&self) -> PathBuf {
        self.root().join("installer.nsi")
    }

    /// The published set for `version`.
    pub fn publish_dir(&self, version: &str) -> PathBuf {
        self.root().join(version)
    }

    /// The release build's exe.
    pub fn built_exe(&self, host: Host) -> PathBuf {
        self.target
            .join("release")
            .join(format!("{BINARY}{}", host.exe_suffix()))
    }

    /// The release build's `keitora` CLI.
    pub fn built_cli(&self, host: Host) -> PathBuf {
        self.target
            .join("release")
            .join(format!("{CLI_BUILT}{}", host.exe_suffix()))
    }

    /// The CLI's copy as it ships, beside the app's in [`Paths::bin_dir`].
    pub fn staged_cli(&self, host: Host) -> PathBuf {
        self.bin_dir()
            .join(format!("{CLI_BUNDLED}{}", host.exe_suffix()))
    }

    /// The app's macOS icon, also its DMG's volume icon.
    pub fn icns(&self) -> PathBuf {
        self.icons().join("icon.icns")
    }

    fn icons(&self) -> PathBuf {
        self.repo.join("packaging").join("icons")
    }
}

/// The packager config for a bundle on `host`.
pub fn config(
    host: Host,
    version: &str,
    paths: &Paths,
    signing: &Signing,
    sidecar: Option<&Sidecar>,
) -> Config {
    let icons = paths.icons();
    let icon = |f: &str| icons.join(f).to_string_lossy().into_owned();
    let mut c = Config::default();
    c.product_name = PRODUCT_NAME.into();
    c.version = version.into();
    c.identifier = Some(IDENTIFIER.into());
    c.publisher = Some(PUBLISHER.into());
    c.description = Some(DESCRIPTION.into());
    // The CLI lands beside the app exe: in the install folder on Windows, in
    // `Contents/MacOS` on macOS (signed there with the app).
    c.binaries = vec![Binary::new(BINARY).main(true), Binary::new(CLI_BUNDLED)];
    c.formats = Some(host.formats());
    c.out_dir = paths.out_dir();
    c.binaries_dir = Some(paths.bin_dir());
    c.icons = Some(vec![
        icon("32x32.png"),
        icon("128x128.png"),
        icon("128x128@2x.png"),
        icon("icon.icns"),
        icon("icon.ico"),
    ]);
    // The bundled build and its licenses land as `herdr/…` and `licenses/…`: in the install
    // folder on Windows, under `Contents/Resources` in a macOS app (where the packager signs
    // every executable it finds, deepest first, before the app). On Windows `herdr/` is
    // installed by the rendered template's own block instead (`render_installer`), which skips
    // it when the installed build is this one; the licenses are always rewritten.
    c.resources = sidecar.map(|s| {
        let mapped = |from: &str, to: &str| Resource::Mapped {
            src: s.dir.join(from).to_string_lossy().into_owned(),
            target: PathBuf::from(to),
        };
        let mut r = Vec::new();
        if host != Host::Windows {
            r.push(mapped(SIDECAR_DIR, SIDECAR_DIR));
        }
        r.push(mapped("licenses", "licenses"));
        r
    });
    let mut nsis = NsisConfig::new();
    nsis.template = Some(paths.nsis_template());
    nsis.installer_icon = Some(icons.join("icon.ico"));
    nsis.languages = Some(vec!["English".into()]);
    // Removed only when the user ticks the uninstaller's box.
    nsis.appdata_paths = Some(appdata_paths());
    c.nsis = Some(nsis);
    let mut windows = WindowsConfig::new();
    match &signing.authenticode {
        Some(Authenticode::Thumbprint(t)) => windows.certificate_thumbprint = Some(t.clone()),
        Some(Authenticode::Command(cmd)) => windows.sign_command = Some(cmd.clone()),
        None => {}
    }
    if signing.authenticode.is_some() {
        windows.digest_algorithm = Some("sha256".into());
        windows.timestamp_url = Some(signing.timestamp_url.clone());
        windows.tsp = true;
    }
    c.windows = Some(windows);
    let mut macos = MacOsConfig::new();
    macos.minimum_system_version = Some(MACOS_MINIMUM.into());
    macos.signing_identity = signing.mac_identity.clone();
    c.macos = Some(macos);
    c
}

/// The name a packaged file is published under, or `None` for one that isn't published.
pub fn publish_name(host: Host, version: &str, arch: &str, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let arch = host.arch_label(arch);
    let prefix = ARTIFACT_PREFIX;
    match host {
        Host::Windows if name.ends_with("-setup.exe") => {
            Some(format!("{prefix}_{version}_{arch}-setup.exe"))
        }
        Host::MacOs if name.ends_with(".dmg") => Some(format!("{prefix}_{version}_{arch}.dmg")),
        Host::MacOs if name.ends_with(".app.tar.gz") => Some(format!("{prefix}.app.tar.gz")),
        _ => None,
    }
}

/// What a bundle reads from `cargo metadata --format-version 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    /// The workspace root (the repo).
    pub root: PathBuf,
    pub target: PathBuf,
    /// The app's version.
    pub version: String,
}

/// Read `cargo metadata --format-version 1`'s JSON.
pub fn from_metadata(json: &str) -> Result<Metadata, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("cargo metadata: {e}"))?;
    let path = |k: &str| {
        v[k].as_str()
            .map(PathBuf::from)
            .ok_or_else(|| format!("cargo metadata: no {k}"))
    };
    let version = v["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == BINARY))
        .and_then(|p| p["version"].as_str())
        .ok_or_else(|| format!("cargo metadata: no {BINARY} package"))?;
    Ok(Metadata {
        root: path("workspace_root")?,
        target: path("target_directory")?,
        version: version.to_string(),
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod installer_tests;
