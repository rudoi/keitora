//! One bundle, end to end: build the app, check the exe, package it with cargo-packager,
//! make and notarize the DMG, sign the updater payloads, and publish the set under the identity's
//! names with a summary. What runs is decided by `plan` first.

use std::path::{Path, PathBuf};
use std::process::Command;

use cargo_packager::{PackageFormat, PackageOutput, SigningConfig};

use crate::cmd;
use crate::plan::{self, Host, Paths, Signing};
use crate::summary::{self, File, Summary};

/// What the caller asked for.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Cargo jobs for the release build.
    pub jobs: u32,
    /// Bundle the release build that's already there.
    pub skip_build: bool,
    /// The keitora-herdr sidecar folder `scripts/herdr-fork-build.py` wrote, to ship in the
    /// install's `herdr\` folder. Every bundle needs one, unless `no_sidecar`.
    pub sidecar_dir: Option<PathBuf>,
    /// Bundle a Windows installer without keitora-herdr (a dry run): it never stops the
    /// installed server or touches `herdr\`. Refused with a sidecar, and on macOS.
    pub no_sidecar: bool,
    /// Check the updater signatures against this public key instead of the app's embedded
    /// one (a dry run signing with a throwaway key; a release never passes it).
    pub updater_pubkey: Option<String>,
}

/// Print a step.
fn step(what: impl std::fmt::Display) {
    println!("keitora-bundle: {what}");
}

/// `cargo metadata`, read once.
fn metadata() -> Result<plan::Metadata, String> {
    let json = cmd::stdout(Command::new("cargo").args([
        "metadata",
        "--format-version",
        "1",
        "--no-deps",
    ]))?;
    plan::from_metadata(&json)
}

/// The installer template must be cargo-packager's own plus only the marked additions: the
/// pristine copy is checked against the packager source this build uses, and the vendored one
/// against the pristine copy, so a packager bump can't drift under it.
fn check_installer_template(repo: &Path) -> Result<(), String> {
    let read =
        |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()));
    let json = cmd::stdout(Command::new("cargo").args(["metadata", "--format-version", "1"]))?;
    let meta: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let manifest = meta["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == "cargo-packager"))
        .and_then(|p| p["manifest_path"].as_str())
        .ok_or("cargo-packager is not in the dependency graph")?;
    let source = Path::new(manifest)
        .parent()
        .ok_or("cargo-packager's manifest has no folder")?
        .join("src/package/nsis/installer.nsi");
    let upstream = read(&repo.join(plan::NSIS_UPSTREAM))?;
    if read(&source)?.replace("\r\n", "\n") != upstream.replace("\r\n", "\n") {
        return Err(format!(
            "{} no longer matches cargo-packager's template; update both copies",
            plan::NSIS_UPSTREAM
        ));
    }
    if !plan::template_is_upstream_plus_additions(
        &read(&repo.join(plan::NSIS_TEMPLATE))?,
        &upstream,
    ) {
        return Err(format!(
            "{} differs from the upstream template outside its marked additions",
            plan::NSIS_TEMPLATE
        ));
    }
    Ok(())
}

/// Render the vendored installer template for this bundle's `sidecar` (the staged copy, or
/// none) to [`Paths::nsis_template`], and check the script installs exactly the staged `herdr/`.
fn write_installer_template(paths: &Paths, sidecar: Option<&plan::Sidecar>) -> Result<(), String> {
    let vendored = paths.repo.join(plan::NSIS_TEMPLATE);
    let template = std::fs::read_to_string(&vendored)
        .map_err(|e| format!("read {}: {e}", vendored.display()))?;
    let rendered = render_installer_for(&template, sidecar)?;
    let to = paths.nsis_template();
    std::fs::write(&to, rendered).map_err(|e| format!("write {}: {e}", to.display()))?;
    step(format!(
        "rendered the installer template to {}",
        to.display()
    ));
    Ok(())
}

/// The installer `template` rendered for `sidecar`, checked against the files the staged
/// `herdr/` holds (listed again from disk, not from the block it was rendered from).
pub(crate) fn render_installer_for(
    template: &str,
    sidecar: Option<&plan::Sidecar>,
) -> Result<String, String> {
    let block = sidecar.map(plan::HerdrBlock::of_staged);
    let rendered = plan::render_installer(template, block.as_ref())?;
    let staged = sidecar.map_or_else(Vec::new, |s| plan::staged_herdr_files(&s.dir));
    plan::check_rendered_installer(&rendered, &staged)?;
    Ok(rendered)
}

/// A fresh copy of the checked sidecar `s` at `to`, with the build's fingerprint written into
/// its `herdr/` folder. It runs before anything is signed: the fingerprint names the build and
/// whether the bundle signs its `keitora-herdr.exe` (`signed`), not the signed bytes. The
/// build's own folder is never written.
pub(crate) fn stage_sidecar(
    s: &plan::Sidecar,
    to: &Path,
    signed: bool,
) -> Result<plan::Sidecar, String> {
    let staged = plan::stage_sidecar(s, to, signed)?;
    crate::fingerprint::write_into(&staged.dir, &staged.info, signed)?;
    Ok(staged)
}

/// Empty `dir`, then make it.
fn fresh_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("clear {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("make {}: {e}", dir.display()))
}

/// Bundle the app.
pub fn run(o: &Options) -> Result<Summary, String> {
    let host = Host::current().ok_or("bundles are made on Windows or macOS")?;
    let plan::Metadata {
        root,
        target,
        version,
    } = metadata()?;
    let paths = Paths { repo: root, target };
    let signing = plan::signing(&|k| std::env::var(k).ok())?;
    step(format!("{} {version}: {signing:?}", plan::PRODUCT_NAME));

    // First: a bundle that can't ship is refused before anything is built.
    let sidecar_dir = o
        .sidecar_dir
        .clone()
        .or_else(|| std::env::var_os(plan::env::SIDECAR_DIR).map(PathBuf::from));
    let sidecar = match sidecar_dir {
        Some(dir) => {
            let pin = std::fs::read_to_string(paths.repo.join("scripts/herdr-fork.json"))
                .map_err(|e| format!("read the herdr fork pin: {e}"))?;
            Some(plan::sidecar(&dir, host, &plan::pinned_version(&pin)?)?)
        }
        None => None,
    };
    let sidecar = plan::require_sidecar(host, sidecar, o.no_sidecar)?;

    if !o.skip_build {
        step("building the release app");
        let mut build = Command::new("cargo");
        build.args([
            "build",
            "--release",
            "--locked",
            "-p",
            plan::BINARY,
            "-p",
            plan::CLI_PACKAGE,
            "-j",
            &o.jobs.max(1).to_string(),
        ]);
        build.envs(plan::build_env(host));
        cmd::run(&mut build)?;
    }
    let built = paths.built_exe(host);
    if !built.is_file() {
        return Err(format!("no release build at {}", built.display()));
    }
    #[cfg(windows)]
    {
        let info = crate::resources::read(&built).map_err(|e| format!("read the exe: {e}"))?;
        // A build with other names or another version (`--skip-build` over it) is refused here.
        crate::resources::check(&info, plan::PRODUCT_NAME, &version)?;
        step("the exe carries the icon and the app's version, and opens no console");
    }

    // The packager signs the binary it packs in place: give it a copy.
    for dir in [paths.bin_dir(), paths.out_dir()] {
        fresh_dir(&dir)?;
    }
    let copy = paths
        .bin_dir()
        .join(built.file_name().expect("an exe name"));
    std::fs::copy(&built, &copy).map_err(|e| format!("copy the exe: {e}"))?;
    let cli = paths.built_cli(host);
    if !cli.is_file() {
        return Err(format!("no release build of the CLI at {}", cli.display()));
    }
    let staged_cli = paths.staged_cli(host);
    std::fs::copy(&cli, &staged_cli).map_err(|e| format!("copy the CLI: {e}"))?;
    // cargo-packager signs only the app, the installer and the uninstaller on Windows.
    if let Some(auth) = signing
        .authenticode
        .as_ref()
        .filter(|_| host == Host::Windows)
    {
        step("signing the bundled keitora CLI");
        crate::authenticode::sign_file(auth, &signing.timestamp_url, &staged_cli)?;
    }

    // The bundled keitora-herdr ships from a copy, signed with the app's own settings
    // (cargo-packager signs only the app, the installer and the uninstaller). The copy gets its
    // fingerprint file before it is signed, and the fingerprint says whether it will be.
    let sidecar = match sidecar {
        Some(s) => {
            let signs = signing.authenticode.as_ref();
            let staged = stage_sidecar(&s, &paths.bin_dir().join("sidecar"), signs.is_some())?;
            if let Some(auth) = signs {
                step("signing the bundled keitora-herdr");
                crate::authenticode::sign_file(
                    auth,
                    &signing.timestamp_url,
                    &staged.dir.join(host.sidecar_exe()),
                )?;
            }
            Some(staged)
        }
        None => None,
    };
    if host == Host::Windows {
        check_installer_template(&paths.repo)?;
        write_installer_template(&paths, sidecar.as_ref())?;
    }

    // The packager reads its own Apple variables; only the plan's choices may reach it.
    for var in plan::vars_to_clear(&signing) {
        std::env::remove_var(var);
    }
    let config = plan::config(host, &version, &paths, &signing, sidecar.as_ref());
    step(format!("packaging {:?}", host.formats()));
    let outputs = cargo_packager::package(&config).map_err(|e| format!("package: {e}"))?;
    // The DMG is made from the checked (and signed) app, and stapled before anything is
    // signed for the updater or checked.
    let dmg = if host == Host::MacOs {
        let app = packaged_app(&outputs)?;
        step("checking the packaged app's parts and macOS target");
        crate::mac::check_layout(&app)?;
        step("making the DMG");
        let identity = signing.mac_identity.as_deref();
        let dmg = crate::dmg::make(&app, &paths.icns(), &paths.out_dir(), identity)?;
        if signing.notarize {
            step("notarizing the DMG");
            crate::mac::notarize_dmg(&dmg)?;
        }
        Some(dmg)
    } else {
        None
    };
    let mut published = updater_payloads(&outputs, &signing, dmg.as_slice())?;
    published.sort();
    if let Some(dmg) = &dmg {
        mac_checks(&paths, &outputs, dmg, &published, &signing)?;
    }
    publish(
        host,
        &version,
        &paths,
        &signing,
        &published,
        sidecar.as_ref(),
        o.updater_pubkey.as_deref(),
    )
}

/// The first path of a format's output that `pick` accepts.
fn first_of(
    outputs: &[PackageOutput],
    format: PackageFormat,
    pick: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    outputs
        .iter()
        .filter(|o| o.format == format)
        .flat_map(|o| o.paths.iter())
        .find(|p| pick(p))
        .cloned()
}

/// The files to publish: the installer and `made` (the DMG), and, with the updater key, the app archived
/// to `.app.tar.gz` (cargo-packager makes the archive only while signing; its `.sig` is left
/// out, since `publish` signs the published copies). The DMG is never an updater file.
fn updater_payloads(
    outputs: &[PackageOutput],
    signing: &Signing,
    made: &[PathBuf],
) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = outputs
        .iter()
        .filter(|o| o.format == PackageFormat::Nsis)
        .flat_map(|o| o.paths.clone())
        .chain(made.iter().cloned())
        .collect();
    let Some(key) = &signing.updater else {
        return Ok(files);
    };
    let mut to_sign: Vec<PackageOutput> = outputs
        .iter()
        .filter(|o| o.format == PackageFormat::App)
        .map(|o| PackageOutput::new(o.format, o.paths.clone()))
        .collect();
    let read = |p: &Path| std::fs::read_to_string(p).ok().filter(|_| p.is_file());
    let config = SigningConfig::new()
        .private_key(plan::key_material(&key.key, &read))
        .password(key.password.clone());
    if to_sign.is_empty() {
        return Ok(files);
    }
    step("archiving the app");
    cargo_packager::sign_outputs(&config, &mut to_sign)
        .map_err(|e| format!("archive the app: {e}"))?;
    // The `.app.tar.gz` the signing made.
    files.extend(
        to_sign
            .iter()
            .filter(|o| o.format == PackageFormat::App)
            .flat_map(|o| o.paths.iter().filter(|p| p.is_file()).cloned()),
    );
    Ok(files)
}

/// Copy the files under their published names, hash them and write the summary.
#[allow(clippy::too_many_arguments)]
fn publish(
    host: Host,
    version: &str,
    paths: &Paths,
    signing: &Signing,
    files: &[PathBuf],
    sidecar: Option<&plan::Sidecar>,
    updater_pubkey: Option<&str>,
) -> Result<Summary, String> {
    let dir = paths.publish_dir(version);
    fresh_dir(&dir)?;
    let mut names = Vec::new();
    for f in files {
        let Some(name) = plan::publish_name(host, version, std::env::consts::ARCH, f) else {
            continue;
        };
        std::fs::copy(f, dir.join(&name)).map_err(|e| format!("copy {}: {e}", f.display()))?;
        names.push(name);
    }
    if let Some(key) = &signing.updater {
        step("signing the published updater files");
        let read = |p: &Path| std::fs::read_to_string(p).ok().filter(|_| p.is_file());
        let sk =
            crate::release::SigningKey::open(&plan::key_material(&key.key, &read), &key.password)?;
        let check = crate::release::check_key(updater_pubkey)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for sig in crate::release::sign_published(
            plan::PRODUCT_NAME,
            &dir,
            &names,
            version,
            &sk,
            &check,
            now,
        )? {
            names.push(
                sig.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    let mut listed = Vec::new();
    for name in names {
        let to = dir.join(&name);
        let bytes = std::fs::metadata(&to)
            .map_err(|e| format!("{}: {e}", to.display()))?
            .len();
        let sha256 =
            summary::sha256_file(&to).map_err(|e| format!("hash {}: {e}", to.display()))?;
        listed.push(File {
            name,
            bytes,
            sha256,
        });
    }
    // The CLI the packager packed beside the app: named only when it was staged.
    let cli_staged = paths.staged_cli(host).is_file();
    let s = summary::summary(host, version, signing, listed, sidecar, cli_staged);
    let json = serde_json::to_string_pretty(&s).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("bundle-summary.json"), json)
        .map_err(|e| format!("write the summary: {e}"))?;
    for f in &s.files {
        step(format!("{}  {} bytes  {}", f.name, f.bytes, f.sha256));
    }
    for n in &s.notes {
        step(format!("note: {n}"));
    }
    step(format!("published to {}", dir.display()));
    Ok(s)
}

/// The app the packager made.
fn packaged_app(outputs: &[PackageOutput]) -> Result<PathBuf, String> {
    first_of(outputs, PackageFormat::App, |p| p.is_dir())
        .ok_or_else(|| "the packager made no app".into())
}

/// On macOS: the copies of the app inside the DMG and the updater archive are whole. With the app signed,
/// also the app as packaged, the copy inside the (stapled) DMG and the archive's, each with a
/// stable designated requirement, and Gatekeeper's verdict when notarized.
fn mac_checks(
    paths: &Paths,
    outputs: &[PackageOutput],
    dmg: &Path,
    published: &[PathBuf],
    signing: &Signing,
) -> Result<(), String> {
    let app = packaged_app(outputs)?;
    let scratch = paths.out_dir().join("checks");
    fresh_dir(&scratch)?;
    let archived = published
        .iter()
        .find(|p| p.to_string_lossy().ends_with(".app.tar.gz"))
        .map(|tarball| crate::mac::extract_tarball_app(tarball, &scratch))
        .transpose()?;
    step("checking the DMG's app and the updater archive's app");
    crate::mac::with_dmg_app(dmg, crate::mac::check_whole)?;
    if let Some(archived) = &archived {
        crate::mac::check_whole(archived)?;
    }
    if signing.mac_identity.is_some() {
        step("verifying the app, the DMG's app and the updater archive's app");
        // Only a notarized build (a release) must be signed by the team's Developer ID; a
        // local build signed with its own certificate keeps the checks above.
        let check = crate::mac::Check {
            notarized: signing.notarize,
            team: signing.mac_team.clone().filter(|_| signing.notarize),
        };
        crate::mac::verify_app(&app, &check)?;
        crate::mac::with_dmg_app(dmg, |app| crate::mac::verify_app(app, &check))?;
        if let Some(archived) = &archived {
            crate::mac::verify_app(archived, &check)?;
        }
    }
    Ok(())
}
