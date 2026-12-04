//! The macOS release checks: notarize and staple the DMG, then verify the app that actually
//! ships — inside the mounted DMG and inside the updater archive — and that its designated
//! requirement names the bundle id (TCC keys permission grants on it; a cdhash would change
//! every build). Built on every host; the commands only run on macOS.

use std::path::Path;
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

/// Verify one copy of the app: its signature, a stable designated requirement, and (when
/// notarized) Gatekeeper's verdict and the stapled ticket.
pub fn verify_app(app: &Path, notarized: bool) -> Result<(), String> {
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

/// Verify the app inside `dmg`, mounted read-only and detached again whatever happens.
pub fn verify_dmg_app(dmg: &Path, scratch: &Path, notarized: bool) -> Result<(), String> {
    let mount = scratch.join("dmg");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    output(
        Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
            .arg(&mount)
            .arg(dmg),
    )?;
    let checked = verify_app(
        &mount.join(format!("{}.app", plan::PRODUCT_NAME)),
        notarized,
    );
    let _ = output(
        Command::new("hdiutil")
            .args(["detach", "-quiet"])
            .arg(&mount),
    );
    checked
}

/// Verify the app inside the updater archive (what an in-app update installs).
pub fn verify_tarball_app(tarball: &Path, scratch: &Path, notarized: bool) -> Result<(), String> {
    let dir = scratch.join("tarball");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    output(
        Command::new("tar")
            .arg("-xzf")
            .arg(tarball)
            .arg("-C")
            .arg(&dir),
    )?;
    verify_app(&dir.join(format!("{}.app", plan::PRODUCT_NAME)), notarized)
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
