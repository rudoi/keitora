//! The macOS release checks: notarize and staple the DMG, then verify the app that actually
//! ships — inside the mounted DMG and inside the updater archive — and that its designated
//! requirement names the bundle id (TCC keys permission grants on it; a cdhash would change
//! every build). Signed or not, every copy must hold all its parts, runnable, and target the
//! macOS the app promises. Built on every host; the commands only run on macOS.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cmd::output;
use crate::plan;

/// The id and status `xcrun notarytool submit --output-format json` reported.
pub fn notary_result(json: &str) -> Result<(String, String), String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("notarytool output: {e}"))?;
    let field = |k: &str| v[k].as_str().map(str::to_string);
    match (field("id"), field("status")) {
        (Some(id), Some(status)) => Ok((id, status)),
        _ => Err(format!("notarytool output has no id and status: {json}")),
    }
}

/// Whether `codesign -dr -` output names the bundle `identifier` (rather than a cdhash).
pub fn stable_requirement(dr: &str, identifier: &str) -> bool {
    dr.contains(&format!("identifier \"{identifier}\""))
}

/// What is wrong with a release signature, from `codesign -dvv`'s text (`dv`), or `None` when
/// it is a Developer ID Application signature of `team` with Apple's chain and the hardened
/// runtime (which notarization needs). The message quotes only what codesign printed and the
/// team, which is public.
pub fn signer_problem(dv: &str, team: &str) -> Option<String> {
    let value = |key: &str| {
        dv.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    let authorities: Vec<&str> = dv
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("Authority="))
        .map(str::trim)
        .collect();
    let mut problems = Vec::new();
    match value("TeamIdentifier=") {
        None => problems.push("no TeamIdentifier".to_string()),
        Some(t) if t != team => problems.push(format!("signed by team {t}, not {team}")),
        Some(_) => {}
    }
    match authorities.first() {
        Some(leaf)
            if leaf.starts_with("Developer ID Application:")
                && leaf.ends_with(&format!("({team})")) => {}
        Some(leaf) => problems.push(format!(
            "the signing certificate is \"{leaf}\", not \"Developer ID Application: … ({team})\""
        )),
        None => problems.push("no signing certificate (no Authority)".to_string()),
    }
    for ca in ["Developer ID Certification Authority", "Apple Root CA"] {
        if !authorities.contains(&ca) {
            problems.push(format!("no {ca} in the certificate chain"));
        }
    }
    let runtime = dv
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("CodeDirectory "))
        .flat_map(str::split_whitespace)
        .filter_map(|w| w.strip_prefix("flags="))
        .any(|f| {
            f.split_once('(')
                .and_then(|(_, rest)| rest.strip_suffix(')'))
                .is_some_and(|names| names.split(',').any(|n| n.trim() == "runtime"))
        });
    if !runtime {
        problems.push("no hardened runtime (the runtime flag)".to_string());
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

/// What is wrong with a release's designated requirement, from `codesign -dr -`'s text
/// (`dr`), or `None` when it asks for Apple's chain and `team`'s certificate.
pub fn requirement_problem(dr: &str, team: &str) -> Option<String> {
    let mut problems = Vec::new();
    if !dr.contains("anchor apple generic") {
        problems.push("it doesn't ask for Apple's chain (anchor apple generic)".to_string());
    }
    let ou = "certificate leaf[subject.OU] =";
    let names_team = dr.match_indices(ou).any(|(at, _)| {
        let rest = dr[at + ou.len()..].trim_start();
        let word = rest
            .split(|c: char| c.is_whitespace() || c == ')')
            .next()
            .unwrap_or_default();
        word.trim_matches('"') == team
    });
    if !names_team {
        problems.push(format!("it doesn't ask for team {team} ({ou} {team})"));
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

/// The notary credentials, as `notarytool` arguments.
fn notary_auth() -> Vec<String> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    vec![
        "--key".into(),
        var(plan::env::APPLE_API_KEY_PATH),
        "--key-id".into(),
        var(plan::env::APPLE_API_KEY),
        "--issuer".into(),
        var(plan::env::APPLE_API_ISSUER),
    ]
}

/// Notarize and staple `dmg`. `--wait` exits 0 even when Apple rejects the submission, so
/// the reported status decides; a rejection fetches Apple's log first.
pub fn notarize_dmg(dmg: &Path) -> Result<(), String> {
    let auth = notary_auth();
    let json = output(
        Command::new("xcrun")
            .args(["notarytool", "submit"])
            .arg(dmg)
            .args(&auth)
            .args(["--wait", "--timeout", "30m", "--output-format", "json"]),
    )?;
    let (id, status) = notary_result(&json)?;
    if status != "Accepted" {
        let log = output(
            Command::new("xcrun")
                .args(["notarytool", "log", &id])
                .args(&auth),
        )
        .unwrap_or_else(|e| e);
        return Err(format!(
            "notarization of {} was {status}:\n{log}",
            dmg.display()
        ));
    }
    output(Command::new("xcrun").args(["stapler", "staple"]).arg(dmg))?;
    output(Command::new("xcrun").args(["stapler", "validate"]).arg(dmg))?;
    Ok(())
}

/// The app's programs in a bundle: the app and the CLI beside it.
const PROGRAMS: [&str; 2] = [plan::BINARY, plan::CLI_BUNDLED];

/// The macOS a binary targets, from `otool -l`'s output: `minos` in its first
/// `LC_BUILD_VERSION` block.
pub fn minos_of(otool_output: &str) -> Option<String> {
    otool_output
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != "cmd LC_BUILD_VERSION")
        .skip(1)
        .take_while(|l| !l.starts_with("cmd "))
        .find_map(|l| l.strip_prefix("minos "))
        .map(|v| v.trim().to_string())
}

/// What is wrong with the app tree `app`, in words, empty when it is whole: the updater's
/// required files and the CLI are there, and its programs, the terminal helper and every
/// other file in `Contents/MacOS` can run.
pub fn missing_or_unrunnable(app: &Path) -> Vec<String> {
    use keitora_updater::bundle;
    let macos = Path::new("Contents/MacOS");
    let cli = macos.join(plan::CLI_BUNDLED);
    let mut problems = Vec::new();
    for part in bundle::REQUIRED
        .iter()
        .map(PathBuf::from)
        .chain([cli.clone()])
    {
        if !app.join(&part).is_file() {
            problems.push(format!("no {}", part.display()));
        }
    }
    let mut programs: Vec<PathBuf> = bundle::EXECUTABLE.iter().map(PathBuf::from).collect();
    programs.push(cli);
    for e in std::fs::read_dir(app.join(macos))
        .into_iter()
        .flatten()
        .flatten()
    {
        let file = macos.join(e.file_name());
        if e.file_type().is_ok_and(|t| t.is_file()) && !programs.contains(&file) {
            programs.push(file);
        }
    }
    for p in programs {
        let at = app.join(&p);
        if at.is_file() && !plan::is_runnable(&at) {
            problems.push(format!("{} can't be run", p.display()));
        }
    }
    problems
}

/// Refuse the app tree `app` unless [`missing_or_unrunnable`] finds nothing.
pub fn check_whole(app: &Path) -> Result<(), String> {
    let problems = missing_or_unrunnable(app);
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("{}: {}", app.display(), problems.join(", ")))
    }
}

/// Check a packaged app: whole ([`check_whole`]), with `Info.plist` and both programs naming
/// [`plan::MACOS_MINIMUM`].
pub fn check_layout(app: &Path) -> Result<(), String> {
    check_whole(app)?;
    let want = plan::MACOS_MINIMUM;
    let asks = output(
        Command::new("plutil")
            .args(["-extract", "LSMinimumSystemVersion", "raw", "-o", "-"])
            .arg(app.join("Contents/Info.plist")),
    )?;
    if asks.trim() != want {
        return Err(format!(
            "Info.plist asks for macOS {}, not {want}",
            asks.trim()
        ));
    }
    for name in PROGRAMS {
        let load = output(
            Command::new("otool")
                .arg("-l")
                .arg(app.join("Contents/MacOS").join(name)),
        )?;
        let targets = minos_of(&load);
        if targets.as_deref() != Some(want) {
            return Err(format!("{name} targets macOS {targets:?}, not {want}"));
        }
    }
    Ok(())
}

/// What [`verify_app`] checks beyond a good signature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Check {
    /// Gatekeeper's verdict and the stapled ticket.
    pub notarized: bool,
    /// The Apple Team ID the app, its CLI and the terminal helper must be signed by, with a
    /// Developer ID certificate, Apple's chain and the hardened runtime.
    pub team: Option<String>,
}

/// Verify one copy of the app: whole ([`check_whole`]), its signature, a stable designated
/// requirement, then what `check` asks: the signer of the app, the CLI and the helper, and
/// (when notarized) Gatekeeper's verdict and the stapled ticket.
pub fn verify_app(app: &Path, check: &Check) -> Result<(), String> {
    let notarized = check.notarized;
    check_whole(app)?;
    output(
        Command::new("codesign")
            .args(["--verify", "--deep", "--strict", "--verbose=2"])
            .arg(app),
    )?;
    let dr = output(Command::new("codesign").args(["-dr", "-"]).arg(app))?;
    if !stable_requirement(&dr, plan::IDENTIFIER) {
        return Err(format!(
            "the designated requirement of {} doesn't name {}:\n{dr}",
            app.display(),
            plan::IDENTIFIER
        ));
    }
    if let Some(team) = &check.team {
        for part in signed_parts(app) {
            check_signer(&part, team)?;
        }
    }
    if notarized {
        output(
            Command::new("spctl")
                .args(["--assess", "--type", "execute", "--verbose"])
                .arg(app),
        )?;
        output(Command::new("xcrun").args(["stapler", "validate"]).arg(app))?;
    }
    Ok(())
}

/// The signed code in an app that a release's signer check covers: the app, the CLI and the
/// terminal helper. [`check_whole`] has already required all three.
fn signed_parts(app: &Path) -> [PathBuf; 3] {
    [
        app.to_path_buf(),
        app.join("Contents/MacOS").join(plan::CLI_BUNDLED),
        app.join("Contents/Resources")
            .join(plan::SIDECAR_DIR)
            .join(plan::SIDECAR),
    ]
}

/// Refuse `code` unless `codesign` says it is signed as a release of `team` must be.
fn check_signer(code: &Path, team: &str) -> Result<(), String> {
    if !code.exists() {
        return Err(format!(
            "{} is missing, so it can't be checked",
            code.display()
        ));
    }
    let dv = output(Command::new("codesign").arg("-dvv").arg(code))?;
    if let Some(p) = signer_problem(&dv, team) {
        return Err(format!("{} isn't signed for release: {p}", code.display()));
    }
    let dr = output(Command::new("codesign").args(["-dr", "-"]).arg(code))?;
    if let Some(p) = requirement_problem(&dr, team) {
        return Err(format!(
            "the designated requirement of {} is wrong: {p}",
            code.display()
        ));
    }
    Ok(())
}

/// Run `check` on the app inside `dmg`, attached read-only at a private mount point and
/// detached again whatever happens.
pub fn with_dmg_app(
    dmg: &Path,
    check: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    crate::dmg::with_attached(dmg, true, |mount| {
        check(&mount.join(format!("{}.app", plan::PRODUCT_NAME)))
    })
}

/// Extract the updater archive under `scratch`: the app in it (what an in-app update
/// installs).
pub fn extract_tarball_app(tarball: &Path, scratch: &Path) -> Result<PathBuf, String> {
    let dir = scratch.join("tarball");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    output(
        Command::new("tar")
            .arg("-xzf")
            .arg(tarball)
            .arg("-C")
            .arg(&dir),
    )?;
    Ok(dir.join(format!("{}.app", plan::PRODUCT_NAME)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notarytool_json_gives_its_id_and_status() {
        let json = r#"{"id":"2efe2717-52ef-43a5-96dc-0797e4ca1041","message":"Processing complete","status":"Invalid"}"#;
        assert_eq!(
            notary_result(json).unwrap(),
            (
                "2efe2717-52ef-43a5-96dc-0797e4ca1041".to_string(),
                "Invalid".to_string()
            )
        );
        assert!(notary_result(r#"{"message":"no id"}"#).is_err());
        assert!(notary_result("Error: not json").is_err());
    }

    /// `otool -l` lines around a build version block naming `minos`.
    fn otool(minos: &str) -> String {
        format!(
            "Load command 9\n      cmd LC_UUID\n  cmdsize 24\n    uuid 0000\n\
             Load command 10\n      cmd LC_BUILD_VERSION\n  cmdsize 32\n platform 1\n    \
             minos {minos}\n      sdk 26.5\n   ntools 1\n     tool 3\n  version 1.0\n\
             Load command 11\n      cmd LC_SOURCE_VERSION\n  cmdsize 16\n  version 0.0\n"
        )
    }

    #[test]
    fn minos_of_reads_the_build_version_block() {
        assert_eq!(minos_of(&otool("11.0")).as_deref(), Some("11.0"));
        assert_eq!(minos_of(&otool("12.0")).as_deref(), Some("12.0"));
        assert_eq!(minos_of("Load command 9\n      cmd LC_UUID\n"), None);
        // A `minos` elsewhere is another block's.
        let elsewhere = "cmd LC_BUILD_VERSION\n platform 1\ncmd LC_OTHER\n minos 12.0\n";
        assert_eq!(minos_of(elsewhere), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_app_tree_is_checked_for_its_parts_and_execute_bits() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path();
        let chmod = |rel: &str, mode: u32| {
            std::fs::set_permissions(app.join(rel), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let put = |rel: &str, mode: u32| {
            let p = app.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
            chmod(rel, mode);
        };
        let helper = "Contents/Resources/herdr/keitora-herdr";
        put("Contents/Info.plist", 0o644);
        put("Contents/MacOS/keitora-app", 0o755);
        put("Contents/MacOS/keitora-cli", 0o755);
        put(helper, 0o755);
        assert_eq!(missing_or_unrunnable(app), Vec::<String>::new());
        check_whole(app).unwrap();

        for program in [
            "Contents/MacOS/keitora-app",
            "Contents/MacOS/keitora-cli",
            helper,
        ] {
            chmod(program, 0o644);
            let problems = missing_or_unrunnable(app);
            assert_eq!(problems, [format!("{program} can't be run")]);
            assert!(check_whole(app).unwrap_err().contains(program));
            chmod(program, 0o755);
        }
        put("Contents/MacOS/extra", 0o644);
        assert_eq!(
            missing_or_unrunnable(app),
            ["Contents/MacOS/extra can't be run"]
        );
        std::fs::remove_file(app.join("Contents/MacOS/extra")).unwrap();
        for part in ["Contents/Info.plist", "Contents/MacOS/keitora-cli", helper] {
            std::fs::remove_file(app.join(part)).unwrap();
            assert_eq!(missing_or_unrunnable(app), [format!("no {part}")]);
            put(part, 0o755);
        }
    }

    /// `codesign -dvv` text in the shape Apple prints, with placeholder names.
    const DV: &str = "Executable=/x/Keitora.app/Contents/MacOS/keitora-app
Identifier=com.keitora.dispatch
Format=app bundle with Mach-O thin (arm64)
CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=30+7 location=embedded
Signature size=9000
Authority=Developer ID Application: Example Co (ABCDE12345)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
Timestamp=1 Dec 2026 at 10:00:00
Info.plist entries=20
TeamIdentifier=ABCDE12345
Runtime Version=15.0.0
";

    const TEAM: &str = "ABCDE12345";

    #[test]
    fn a_developer_id_signature_of_the_team_passes() {
        assert_eq!(signer_problem(DV, TEAM), None);
        // Other flags beside the runtime are fine.
        let more = DV.replace("flags=0x10000(runtime)", "flags=0x10002(adhoc,runtime)");
        assert_eq!(signer_problem(&more, TEAM), None);
    }

    #[test]
    fn a_signature_is_refused_naming_what_is_wrong() {
        let refused = |dv: &str, team: &str, says: &str| {
            let p = signer_problem(dv, team).unwrap_or_else(|| panic!("passed:\n{dv}"));
            assert!(p.contains(says), "{p}");
        };
        // Another team.
        refused(
            DV,
            "ZYXWV98765",
            "signed by team ABCDE12345, not ZYXWV98765",
        );
        // No TeamIdentifier.
        refused(
            &DV.replace("TeamIdentifier=ABCDE12345\n", ""),
            TEAM,
            "no TeamIdentifier",
        );
        // An Apple Development certificate, not Developer ID.
        refused(
            &DV.replace("Developer ID Application:", "Apple Development:"),
            TEAM,
            "Apple Development: Example Co",
        );
        // A self-signed certificate: no Apple chain.
        let self_signed = "CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+1\n\
                           Authority=Keitora Local Signing\nTeamIdentifier=not set\n";
        refused(self_signed, TEAM, "Keitora Local Signing");
        refused(self_signed, TEAM, "no Apple Root CA");
        refused(self_signed, TEAM, "not set, not ABCDE12345");
        // No hardened runtime.
        refused(
            &DV.replace("flags=0x10000(runtime)", "flags=0x0(none)"),
            TEAM,
            "no hardened runtime",
        );
        // The leaf not first.
        let reordered = DV.replace(
            "Authority=Developer ID Application: Example Co (ABCDE12345)\n\
             Authority=Developer ID Certification Authority\n",
            "Authority=Developer ID Certification Authority\n\
             Authority=Developer ID Application: Example Co (ABCDE12345)\n",
        );
        assert_ne!(reordered, DV);
        refused(
            &reordered,
            TEAM,
            "the signing certificate is \"Developer ID Certification Authority\"",
        );
        // Another team's name in the leaf.
        refused(
            &DV.replace("Example Co (ABCDE12345)", "Example Co (ZYXWV98765)"),
            TEAM,
            "Developer ID Application: Example Co (ZYXWV98765)",
        );
        // Nothing at all.
        refused("", TEAM, "no signing certificate");
    }

    #[test]
    fn a_release_requirement_asks_for_apple_s_chain_and_the_team() {
        let developer_id = r#"designated => identifier "com.keitora.dispatch" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = ABCDE12345"#;
        assert_eq!(requirement_problem(developer_id, TEAM), None);
        let quoted = developer_id.replace("= ABCDE12345", "= \"ABCDE12345\"");
        assert_eq!(requirement_problem(&quoted, TEAM), None);
        let p = requirement_problem(r#"designated => identifier "com.keitora.dispatch""#, TEAM)
            .unwrap();
        assert!(
            p.contains("anchor apple generic") && p.contains(TEAM),
            "{p}"
        );
        let cdhash = r#"designated => cdhash H"0123456789abcdef0123456789abcdef01234567""#;
        assert!(requirement_problem(cdhash, TEAM).is_some());
        let other_ou = developer_id.replace("= ABCDE12345", "= ZYXWV98765");
        assert!(requirement_problem(&other_ou, TEAM).unwrap().contains(TEAM));
        // A team that only starts the same way is another team.
        let longer = developer_id.replace("= ABCDE12345", "= ABCDE123456");
        assert!(requirement_problem(&longer, TEAM).is_some());
    }

    #[test]
    fn signer_messages_quote_only_codesign_and_the_team() {
        // Nothing here reads the environment: the message is built from the text and team given.
        let p = signer_problem("Authority=Keitora Local Signing\n", TEAM).unwrap();
        for word in [
            "APPLE_API",
            "TAURI_SIGNING",
            "MACOS_CERTIFICATE",
            "KEITORA_MAC_TEAM_ID",
        ] {
            assert!(!p.contains(word), "{p}");
        }
    }

    #[test]
    fn a_requirement_naming_the_bundle_id_is_stable_and_a_cdhash_isnt() {
        let named = r#"designated => identifier "dispatch" and anchor apple generic"#;
        assert!(stable_requirement(named, "dispatch"));
        let cdhash = r#"designated => cdhash H"0123456789abcdef0123456789abcdef01234567""#;
        assert!(!stable_requirement(cdhash, "dispatch"));
        // Keitora's own id is not ours.
        let other = r#"designated => identifier "com.keitora.dispatch""#;
        assert!(!stable_requirement(other, "dispatch"));
    }
}
