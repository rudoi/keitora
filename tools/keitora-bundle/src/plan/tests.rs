use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cargo_packager::PackageFormat;

use super::*;

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |k| map.get(k).cloned()
}

/// An absolute folder on this platform.
fn abs(tail: &str) -> PathBuf {
    let root = if cfg!(windows) {
        "C:/r/proj"
    } else {
        "/r/proj"
    };
    PathBuf::from(root).join(tail)
}

fn paths() -> Paths {
    Paths {
        repo: abs(""),
        target: abs("target"),
    }
}

#[test]
fn nothing_set_signs_nothing() {
    let s = signing(&env_of(&[])).unwrap();
    assert_eq!(s.authenticode, None);
    assert_eq!(s.mac_identity, None);
    assert!(!s.notarize);
    assert!(s.updater.is_none());
    assert_eq!(s.timestamp_url, DEFAULT_TIMESTAMP_URL);
}

const THUMB: &str = "0123456789abcdef0123456789ABCDEF01234567";

#[test]
fn a_thumbprint_signs_with_the_certificate_in_the_store() {
    let s = signing(&env_of(&[(env::WINDOWS_CERT_THUMBPRINT, THUMB)])).unwrap();
    assert_eq!(s.authenticode, Some(Authenticode::Thumbprint(THUMB.into())));
}

#[test]
fn a_pasted_thumbprint_keeps_only_its_hex_digits() {
    // Spaces from the certificate dialog, its invisible leading mark, a trailing newline.
    let spaced: Vec<&str> = THUMB
        .as_bytes()
        .chunks(2)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    let pasted = format!("\u{200e}{} \n", spaced.join(" "));
    let s = signing(&env_of(&[(env::WINDOWS_CERT_THUMBPRINT, &pasted)])).unwrap();
    assert_eq!(s.authenticode, Some(Authenticode::Thumbprint(THUMB.into())));
}

#[test]
fn a_thumbprint_that_isnt_forty_hex_digits_is_refused() {
    for bad in ["ABCD", "0123456789abcdef0123456789ABCDEF0123456Z"] {
        assert!(
            signing(&env_of(&[(env::WINDOWS_CERT_THUMBPRINT, bad)])).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_sign_command_wins_over_a_thumbprint_and_needs_a_standalone_placeholder() {
    let s = signing(&env_of(&[
        (env::WINDOWS_CERT_THUMBPRINT, THUMB),
        (env::WINDOWS_SIGN_COMMAND, "C:/tools/sign.cmd %1"),
    ]))
    .unwrap();
    assert_eq!(
        s.authenticode,
        Some(Authenticode::Command("C:/tools/sign.cmd %1".into()))
    );
    // The packager runs the first token: `%1` must come after it.
    for bad in [
        "sign.cmd",
        "sign.cmd \"%1\"",
        "sign.cmd file=%1",
        "%1 sign.cmd",
        " %1 sign.cmd",
    ] {
        assert!(
            signing(&env_of(&[(env::WINDOWS_SIGN_COMMAND, bad)])).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn blank_values_count_as_unset() {
    let s = signing(&env_of(&[
        (env::WINDOWS_CERT_THUMBPRINT, "  "),
        (env::APPLE_SIGNING_IDENTITY, ""),
        (env::UPDATER_KEY, ""),
    ]))
    .unwrap();
    assert_eq!(s.authenticode, None);
    assert_eq!(s.mac_identity, None);
    assert!(s.updater.is_none());
}

#[test]
fn notarizing_needs_the_whole_api_key_trio() {
    let all = [
        (env::APPLE_SIGNING_IDENTITY, "ID1"),
        (env::APPLE_API_KEY, "KEYID"),
        (env::APPLE_API_ISSUER, "issuer"),
        (env::APPLE_API_KEY_PATH, "/tmp/notary/AuthKey.p8"),
        (env::MAC_TEAM_ID, "ABCDE12345"),
    ];
    assert!(signing(&env_of(&all)).unwrap().notarize);
    for skip in 1..all.len() - 1 {
        let some: Vec<_> = all
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != skip)
            .map(|(_, p)| *p)
            .collect();
        assert!(!signing(&env_of(&some)).unwrap().notarize, "without {skip}");
    }
}

#[test]
fn notarizing_without_a_signing_identity_is_refused() {
    // The packager signs (and notarizes) the app only with an identity: the trio alone
    // would send Apple an unsigned DMG.
    let trio = [
        (env::APPLE_API_KEY, "KEYID"),
        (env::APPLE_API_ISSUER, "issuer"),
        (env::APPLE_API_KEY_PATH, "/tmp/notary/AuthKey.p8"),
    ];
    assert!(signing(&env_of(&trio)).is_err());
}

/// Everything a notarized build needs, with `team` as the Team ID (none when `None`).
fn notarizing_with(team: Option<&'static str>) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![
        (env::APPLE_SIGNING_IDENTITY, "SECRETIDENTITY"),
        (env::APPLE_API_KEY, "SECRETKEYID"),
        (env::APPLE_API_ISSUER, "SECRETISSUER"),
        (env::APPLE_API_KEY_PATH, "/tmp/notary/AuthKey.p8"),
    ];
    v.extend(team.map(|t| (env::MAC_TEAM_ID, t)));
    v
}

#[test]
fn notarizing_needs_a_well_formed_team_id() {
    let s = signing(&env_of(&notarizing_with(Some("ABCDE12345")))).unwrap();
    assert_eq!(s.mac_team.as_deref(), Some("ABCDE12345"));
    for bad in [
        None,
        Some("abcde12345"),
        Some("ABCDE1234"),
        Some("ABCDE123456"),
        Some("ABCDE-1234"),
        Some("  "),
    ] {
        let e = signing(&env_of(&notarizing_with(bad))).unwrap_err();
        assert!(e.contains(env::MAC_TEAM_ID), "{bad:?}: {e}");
        // The error names the variable, never another variable's value.
        for secret in ["SECRETIDENTITY", "SECRETKEYID", "SECRETISSUER"] {
            assert!(!e.contains(secret), "{e}");
        }
    }
    // A build that doesn't notarize needs no team (a local or self-signed build).
    let s = signing(&env_of(&[(env::APPLE_SIGNING_IDENTITY, "ID1")])).unwrap();
    assert_eq!(s.mac_team, None);
    assert!(!s.notarize);
    assert!(is_team_id("ABCDE12345"));
}

#[test]
fn the_debug_form_shows_whether_a_team_is_set_but_not_which() {
    let s = signing(&env_of(&notarizing_with(Some("ABCDE12345")))).unwrap();
    let shown = format!("{s:?}");
    assert!(!shown.contains("ABCDE12345"), "{shown}");
    assert!(shown.contains("mac_team: true"), "{shown}");
}

#[test]
fn the_updater_key_may_be_given_as_its_file() {
    let read = |p: &Path| (p == Path::new("/keys/app.key")).then(|| "KEYTEXT\n".to_string());
    assert_eq!(key_material("/keys/app.key", &read), "KEYTEXT");
    assert_eq!(key_material("dW50cnVzdGVk", &read), "dW50cnVzdGVk");
}

#[test]
fn the_updater_key_is_the_tauri_channel_key_and_never_prompts() {
    let s = signing(&env_of(&[(env::UPDATER_KEY, "k3y")])).unwrap();
    let k = s.updater.unwrap();
    assert_eq!(k.key, "k3y");
    // No password set: an empty one, so the packager never prompts.
    assert_eq!(k.password, "");
    let s = signing(&env_of(&[
        (env::UPDATER_KEY, "k3y"),
        (env::UPDATER_KEY_PASSWORD, "pw"),
    ]))
    .unwrap();
    assert_eq!(s.updater.unwrap().password, "pw");
}

#[test]
fn the_debug_form_never_shows_a_secret() {
    let s = signing(&env_of(&[
        (env::WINDOWS_SIGN_COMMAND, "C:/secret-tool.cmd %1"),
        (env::APPLE_SIGNING_IDENTITY, "SECRETIDENTITY"),
        (env::UPDATER_KEY, "SECRETKEY"),
        (env::UPDATER_KEY_PASSWORD, "SECRETPW"),
    ]))
    .unwrap();
    let shown = format!("{s:?}");
    for secret in ["secret-tool", "SECRETIDENTITY", "SECRETKEY", "SECRETPW"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    assert!(shown.contains("sign command"));
}

#[test]
fn the_packagers_own_apple_variables_are_cleared_unless_the_plan_notarizes() {
    let off = vars_to_clear(&Signing::default());
    for v in env::PACKAGER_APPLE {
        assert!(off.contains(v));
    }
    assert!(off.contains(&env::APPLE_API_KEY));
    let on = vars_to_clear(&Signing {
        notarize: true,
        ..Signing::default()
    });
    assert!(!on.contains(&env::APPLE_API_KEY));
    assert!(on.contains(&"APPLE_ID"));
}

/// The DMG the bundle makes keeps the published name it always had.
#[test]
fn the_published_set_still_names_the_dmg() {
    let made = Path::new("/o").join(crate::dmg::DMG_NAME);
    assert_eq!(
        publish_name(Host::MacOs, "0.6.0", "aarch64", &made).as_deref(),
        Some("Keitora_0.6.0_aarch64.dmg")
    );
}

#[test]
fn each_host_makes_only_its_own_formats_and_never_an_msi() {
    assert_eq!(Host::Windows.formats(), vec![PackageFormat::Nsis]);
    assert_eq!(Host::MacOs.formats(), vec![PackageFormat::App]);
    for h in [Host::Windows, Host::MacOs] {
        assert!(!h.formats().contains(&PackageFormat::Wix));
    }
}

#[test]
fn the_config_carries_absolute_paths() {
    let c = config(Host::Windows, "0.1.0", &paths(), &Signing::default(), None);
    assert_eq!(c.product_name, "Keitora");
    assert_eq!(c.identifier.as_deref(), Some("com.keitora.dispatch"));
    assert_eq!(c.version, "0.1.0");
    assert_eq!(c.formats, Some(vec![PackageFormat::Nsis]));
    assert_eq!(c.out_dir, abs("target/keitora-bundle/out"));
    assert_eq!(c.binaries_dir, Some(abs("target/keitora-bundle/bin")));
    assert!(c.out_dir.is_absolute());
    for i in c.icons.as_ref().unwrap() {
        assert!(Path::new(i).starts_with(abs("packaging/icons")), "{i}");
    }
    let nsis = c.nsis.as_ref().unwrap();
    assert!(nsis.installer_icon.as_ref().unwrap().is_absolute());
    assert_eq!(
        nsis.appdata_paths.as_deref(),
        Some(
            &[
                "$APPDATA\\$IDENTIFIER".to_string(),
                "$LOCALAPPDATA\\$IDENTIFIER".to_string()
            ][..]
        )
    );
    assert_eq!(c.external_binaries, None);
    // Unsigned: nothing for signtool.
    let w = c.windows.as_ref().unwrap();
    assert_eq!(
        (w.certificate_thumbprint.as_ref(), w.sign_command.as_ref()),
        (None, None)
    );
    assert_eq!(
        c.macos.as_ref().unwrap().minimum_system_version.as_deref(),
        Some("12.0")
    );
}

/// The binaries target the macOS that `Info.plist` asks for; Windows builds as it always did.
#[test]
fn the_macos_build_targets_macos_12() {
    assert_eq!(
        build_env(Host::MacOs),
        [("MACOSX_DEPLOYMENT_TARGET", "12.0")]
    );
    assert_eq!(build_env(Host::Windows), []);
    let c = config(Host::MacOs, "0.1.0", &paths(), &Signing::default(), None);
    assert_eq!(
        c.macos.unwrap().minimum_system_version.as_deref(),
        Some(MACOS_MINIMUM)
    );
}

/// A sidecar as `plan::sidecar` returns it, for the refusal rules (its fields aren't read).
fn given_sidecar() -> Sidecar {
    Sidecar {
        dir: abs("sidecar"),
        version: WANT.into(),
        info: Default::default(),
        fingerprint: String::new(),
    }
}

#[test]
fn a_macos_bundle_needs_the_helper() {
    let e = require_sidecar(Host::MacOs, None, false).unwrap_err();
    assert!(e.contains("--sidecar-dir"), "{e}");
    let given = given_sidecar();
    for host in [Host::MacOs, Host::Windows] {
        assert_eq!(
            require_sidecar(host, Some(given.clone()), false),
            Ok(Some(given.clone()))
        );
    }
}

#[test]
fn a_windows_bundle_without_a_sidecar_is_refused_unless_it_opts_out() {
    let e = require_sidecar(Host::Windows, None, false).unwrap_err();
    for says in [
        "keitora-herdr",
        "--sidecar-dir",
        env::SIDECAR_DIR,
        "--no-sidecar",
    ] {
        assert!(e.contains(says), "{says}: {e}");
    }
    assert_eq!(require_sidecar(Host::Windows, None, true), Ok(None));
}

#[test]
fn a_macos_bundle_cannot_opt_out() {
    let e = require_sidecar(Host::MacOs, None, true).unwrap_err();
    assert!(e.contains("--sidecar-dir"), "{e}");
    assert!(e.contains("Windows dry runs only"), "{e}");
    // Without the flag the error doesn't mention it.
    let e = require_sidecar(Host::MacOs, None, false).unwrap_err();
    assert!(!e.contains("--no-sidecar"), "{e}");
}

#[test]
fn opting_out_and_giving_a_sidecar_together_is_refused() {
    for host in [Host::Windows, Host::MacOs] {
        let e = require_sidecar(host, Some(given_sidecar()), true).unwrap_err();
        assert!(e.contains("both given"), "{e}");
    }
}

#[cfg(unix)]
#[test]
fn a_macos_helper_must_be_runnable() {
    use std::os::unix::fs::PermissionsExt as _;
    let mac = mac_sidecar_dir(WANT);
    let exe = mac.path().join(Host::MacOs.sidecar_exe());
    for (mode, ok) in [(0o755, true), (0o644, false)] {
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(mode)).unwrap();
        let checked = sidecar(mac.path(), Host::MacOs, WANT);
        assert_eq!(checked.is_ok(), ok, "{mode:o}: {checked:?}");
    }
}

/// The icons the bundle packs, and the exe embeds, are the app's own: every one is in
/// `packaging/icons` of this repo (the Tauri app's folder is never read).
#[test]
fn the_bundle_icons_are_in_the_packaging_folder() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let c = config(
        Host::Windows,
        "0.1.0",
        &Paths {
            repo: repo.clone(),
            target: repo.join("target"),
        },
        &Signing::default(),
        None,
    );
    let icons = c.icons.unwrap();
    assert_eq!(icons.len(), 5);
    for i in icons {
        assert!(Path::new(&i).is_file(), "{i}");
        assert!(
            Path::new(&i).starts_with(repo.join("packaging").join("icons")),
            "{i}"
        );
    }
}

#[test]
fn the_cli_ships_beside_the_app_under_the_tauri_sidecar_name() {
    for host in [Host::Windows, Host::MacOs] {
        let c = config(host, "0.1.0", &paths(), &Signing::default(), None);
        let names: Vec<(&str, bool)> = c
            .binaries
            .iter()
            .map(|b| (b.path.to_str().unwrap(), b.main))
            .collect();
        assert_eq!(names, [("keitora-app", true), ("keitora-cli", false)]);
    }
    let p = paths();
    assert_eq!(
        p.built_cli(Host::Windows),
        abs("target/release/keitora.exe")
    );
    assert_eq!(
        p.staged_cli(Host::Windows),
        abs("target/keitora-bundle/bin/keitora-cli.exe")
    );
    assert_eq!(
        p.staged_cli(Host::MacOs),
        abs("target/keitora-bundle/bin/keitora-cli")
    );
}

#[test]
fn signing_settings_reach_the_config() {
    let s = signing(&env_of(&[
        (env::WINDOWS_CERT_THUMBPRINT, THUMB),
        (env::WINDOWS_TIMESTAMP_URL, "http://ts.example.com"),
        (env::APPLE_SIGNING_IDENTITY, "ID1"),
    ]))
    .unwrap();
    let c = config(Host::Windows, "0.1.0", &paths(), &s, None);
    let w = c.windows.as_ref().unwrap();
    assert_eq!(w.certificate_thumbprint.as_deref(), Some(THUMB));
    assert_eq!(w.digest_algorithm.as_deref(), Some("sha256"));
    assert_eq!(w.timestamp_url.as_deref(), Some("http://ts.example.com"));
    assert!(w.tsp);
    assert_eq!(
        c.macos.as_ref().unwrap().signing_identity.as_deref(),
        Some("ID1")
    );
}

const WANT: &str = "0.9.5-keitora.0123456789ab";

/// The SHA-256 of an empty file: every fixture's herdr files are empty.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// `build-info.json` as `scripts/herdr-fork-build.py` writes it, listing `files` (paths relative
/// to the sidecar root) as empty files.
fn build_info(version: &str, files: &[String]) -> String {
    let files: serde_json::Map<String, serde_json::Value> = files
        .iter()
        .map(|f| (f.clone(), EMPTY_SHA256.into()))
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({
        "version": version,
        "build_id": "0123456789ab",
        "commit": "0123456789abcdef0123456789abcdef01234567",
        "protocol": 3,
        "zig": "0.14.1",
        "files": files,
    }))
    .unwrap()
}

/// The herdr files of a Windows sidecar, relative to its root.
fn windows_herdr_files() -> Vec<String> {
    std::iter::once("herdr/keitora-herdr.exe".to_string())
        .chain(CONPTY_SET.iter().map(|f| format!("herdr/{f}")))
        .collect()
}

/// A sidecar folder as `scripts/herdr-fork-build.py` writes it.
fn sidecar_dir(version: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let put = |rel: &str, body: &str| {
        let p = tmp.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    };
    for f in windows_herdr_files() {
        put(&f, "");
    }
    put("licenses/keitora-herdr/LICENSE", "Apache-2.0");
    put("licenses/keitora-herdr/NOTICE", "a fork");
    put(
        "build-info.json",
        &build_info(version, &windows_herdr_files()),
    );
    tmp
}

#[test]
fn a_sidecar_lists_its_files_and_a_fingerprint() {
    let tmp = sidecar_dir(WANT);
    let s = sidecar(tmp.path(), Host::Windows, WANT).unwrap();
    let listed: Vec<String> = s.info.files.keys().cloned().collect();
    let mut want = windows_herdr_files();
    want.sort();
    assert_eq!(listed, want);
    assert!(s.info.files.values().all(|h| h == EMPTY_SHA256));
    assert_eq!(s.info.version, WANT);
    assert_eq!(s.info.protocol, 3);
    assert_eq!(
        s.fingerprint,
        crate::fingerprint::fingerprint(&s.info, false)
    );
    assert_eq!(s.fingerprint.len(), 64);
    // The same on macOS: the build alone.
    let mac = mac_sidecar_dir(WANT);
    let m = sidecar(mac.path(), Host::MacOs, WANT).unwrap();
    assert_eq!(
        m.info.files.keys().collect::<Vec<_>>(),
        ["herdr/keitora-herdr"]
    );
    assert_ne!(m.fingerprint, s.fingerprint);
}

#[test]
fn a_sidecar_whose_files_differ_from_its_build_info_is_refused() {
    let refused = |tmp: &tempfile::TempDir| {
        let e = sidecar(tmp.path(), Host::Windows, WANT).unwrap_err();
        assert!(e.contains("doesn't match its files"), "{e}");
    };
    // A file whose bytes aren't the ones hashed.
    let changed = sidecar_dir(WANT);
    std::fs::write(changed.path().join("herdr/keitora-herdr.exe"), b"other").unwrap();
    refused(&changed);
    // A file the build info doesn't list.
    let extra = sidecar_dir(WANT);
    std::fs::write(extra.path().join("herdr/stray.dll"), "").unwrap();
    refused(&extra);
    // A file it lists that isn't there (outside the ConPTY set, which is checked first).
    let missing = sidecar_dir(WANT);
    let mut listed = windows_herdr_files();
    listed.push("herdr/keitora-herdr.pdb".into());
    std::fs::write(
        missing.path().join("build-info.json"),
        build_info(WANT, &listed),
    )
    .unwrap();
    refused(&missing);
    // A build info that lists nothing is refused too.
    let none = sidecar_dir(WANT);
    std::fs::write(none.path().join("build-info.json"), build_info(WANT, &[])).unwrap();
    assert!(sidecar(none.path(), Host::Windows, WANT).is_err());
    // An older build info (no files, no protocol) is no longer a sidecar.
    let old = sidecar_dir(WANT);
    std::fs::write(
        old.path().join("build-info.json"),
        format!(r#"{{"version":"{WANT}"}}"#),
    )
    .unwrap();
    assert!(sidecar(old.path(), Host::Windows, WANT).is_err());
}

#[test]
fn the_staged_sidecar_gets_a_fingerprint_file_and_the_source_does_not() {
    let built = sidecar_dir(WANT);
    let s = sidecar(built.path(), Host::Windows, WANT).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let to = scratch.path().join("sidecar");
    let staged = crate::run::stage_sidecar(&s, &to, false).unwrap();
    assert_eq!(staged.dir, to);
    assert_eq!(staged.fingerprint, s.fingerprint);
    let file = |dir: &Path| dir.join("herdr").join(crate::fingerprint::FILE);
    assert_eq!(
        std::fs::read_to_string(file(&to)).unwrap(),
        format!("{}\n{WANT}", s.fingerprint)
    );
    // A bundle that signs keitora-herdr.exe ships another fingerprint for the same build, in
    // its file and its installer block alike.
    let signed = crate::run::stage_sidecar(&s, &to, true).unwrap();
    assert_ne!(signed.fingerprint, s.fingerprint);
    assert_eq!(
        signed.fingerprint,
        crate::fingerprint::fingerprint(&s.info, true)
    );
    assert_eq!(
        std::fs::read_to_string(file(&to)).unwrap(),
        format!("{}\n{WANT}", signed.fingerprint)
    );
    assert_eq!(
        HerdrBlock::of_staged(&signed).fingerprint,
        signed.fingerprint
    );
    assert!(
        !file(built.path()).exists(),
        "the build's folder is untouched"
    );
    // The source still checks out against its build info.
    assert!(sidecar(built.path(), Host::Windows, WANT).is_ok());
}

#[test]
fn a_sidecar_lands_in_the_install_s_herdr_folder_with_its_licenses() {
    let tmp = sidecar_dir(WANT);
    let s = sidecar(tmp.path(), Host::Windows, WANT).unwrap();
    assert_eq!(s.version, WANT);
    let c = config(
        Host::Windows,
        "0.1.0",
        &paths(),
        &Signing::default(),
        Some(&s),
    );
    let resources = c.resources.unwrap();
    let mapped: Vec<(String, PathBuf)> = resources
        .into_iter()
        .map(|r| match r {
            Resource::Mapped { src, target } => (src, target),
            other => panic!("{other:?}"),
        })
        .collect();
    // `herdr\` is installed by the rendered template's own block (skipped for the same build);
    // the licenses always land through the packager.
    assert_eq!(
        mapped,
        [(
            tmp.path().join("licenses").to_string_lossy().into_owned(),
            PathBuf::from("licenses")
        )]
    );
    assert_eq!(c.external_binaries, None, "never beside the app");
    assert!(
        config(Host::Windows, "0.1.0", &paths(), &Signing::default(), None)
            .resources
            .is_none()
    );
}

#[test]
fn a_sidecar_must_be_whole_and_the_pinned_build() {
    let other = sidecar_dir("0.9.5");
    let e = sidecar(other.path(), Host::Windows, WANT).unwrap_err();
    assert!(e.contains("this app pins"), "{e}");
    let extra = sidecar_dir(WANT);
    std::fs::write(extra.path().join("herdr/conpty/stray.txt"), "").unwrap();
    let e = sidecar(extra.path(), Host::Windows, WANT).unwrap_err();
    assert!(e.contains("exactly"), "{e}");
    let missing = sidecar_dir(WANT);
    std::fs::remove_file(missing.path().join("herdr/conpty/herdr-conpty.json")).unwrap();
    assert!(sidecar(missing.path(), Host::Windows, WANT).is_err());
    let unlicensed = sidecar_dir(WANT);
    std::fs::remove_file(unlicensed.path().join("licenses/keitora-herdr/NOTICE")).unwrap();
    assert!(sidecar(unlicensed.path(), Host::Windows, WANT).is_err());
    assert!(sidecar(sidecar_dir(WANT).path(), Host::MacOs, WANT).is_err());
}

/// A macOS sidecar: the build alone in `herdr/` (no ConPTY), its licenses and build info.
fn mac_sidecar_dir(version: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let put = |rel: &str, body: &str| {
        let p = tmp.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    };
    put("herdr/keitora-herdr", "");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let exe = tmp.path().join("herdr/keitora-herdr");
        std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    put("licenses/keitora-herdr/LICENSE", "Apache-2.0");
    put("licenses/keitora-herdr/NOTICE", "a fork");
    put(
        "build-info.json",
        &build_info(version, &["herdr/keitora-herdr".to_string()]),
    );
    tmp
}

#[test]
fn a_macos_sidecar_is_the_build_alone_and_lands_in_the_bundle_s_resources() {
    assert_eq!(Host::Windows.sidecar_exe(), "herdr/keitora-herdr.exe");
    assert_eq!(Host::MacOs.sidecar_exe(), "herdr/keitora-herdr");
    let mac = mac_sidecar_dir(WANT);
    let s = sidecar(mac.path(), Host::MacOs, WANT).unwrap();
    assert_eq!(s.version, WANT);
    // The packager puts resources under Contents/Resources: `herdr` lands in its own folder.
    let c = config(
        Host::MacOs,
        "0.1.0",
        &paths(),
        &Signing::default(),
        Some(&s),
    );
    let mapped: Vec<PathBuf> = c
        .resources
        .unwrap()
        .into_iter()
        .map(|r| match r {
            Resource::Mapped { target, .. } => target,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(mapped, [PathBuf::from("herdr"), PathBuf::from("licenses")]);
    // A Windows sidecar (ConPTY beside the build) is never shipped in a macOS bundle.
    std::fs::create_dir_all(mac.path().join("herdr/conpty")).unwrap();
    std::fs::write(mac.path().join("herdr/conpty/conpty.dll"), "").unwrap();
    let e = sidecar(mac.path(), Host::MacOs, WANT).unwrap_err();
    assert!(e.contains("conpty"), "{e}");
    // And a macOS one isn't a Windows sidecar.
    assert!(sidecar(mac_sidecar_dir(WANT).path(), Host::Windows, WANT).is_err());
}

#[test]
fn the_pinned_version_is_read_from_the_pin() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pin = std::fs::read_to_string(repo.join("scripts/herdr-fork.json")).unwrap();
    let v = pinned_version(&pin).unwrap();
    assert!(v.starts_with("0.9.5-keitora."), "{v}");
    assert!(pinned_version("{}").is_err());
}

#[test]
fn the_installer_template_is_upstream_plus_the_marked_additions() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |rel: &str| std::fs::read_to_string(repo.join(rel)).unwrap();
    let (vendored, upstream) = (read(NSIS_TEMPLATE), read(NSIS_UPSTREAM));
    assert!(template_is_upstream_plus_additions(&vendored, &upstream));
    // Only the uninstall section stops the server and clears herdr\ as written; the install
    // section's stop is in the block that replaces the marker.
    assert_eq!(vendored.matches("--stop-managed-server").count(), 1);
    assert_eq!(vendored.matches(r#"RMDir /r "$INSTDIR\herdr""#).count(), 1);
    assert_eq!(
        vendored.lines().filter(|l| *l == NSIS_HERDR_MARKER).count(),
        1
    );
    // An unmarked change is caught.
    let drifted = vendored.replace("SetOutPath $INSTDIR", "SetOutPath $TEMP");
    assert!(!template_is_upstream_plus_additions(&drifted, &upstream));
    assert!(!template_is_upstream_plus_additions(&upstream, &upstream));
    // The config uses the copy each bundle renders from it.
    let c = config(Host::Windows, "0.1.0", &paths(), &Signing::default(), None);
    assert_eq!(c.nsis.unwrap().template, Some(paths().nsis_template()));
    assert_eq!(
        paths().nsis_template(),
        abs("target/keitora-bundle/installer.nsi")
    );
}

/// A fingerprint and file list for rendering tests (the source folder is a placeholder).
fn block() -> HerdrBlock {
    HerdrBlock {
        fingerprint: EMPTY_SHA256.into(),
        files: vec![
            "herdr/build-fingerprint".into(),
            "herdr/keitora-herdr.exe".into(),
        ],
        source: abs("target/keitora-bundle/bin/sidecar"),
    }
}

#[test]
fn the_marker_must_occur_exactly_once() {
    let once = format!("Section Install\n{NSIS_HERDR_MARKER}\nSectionEnd\n");
    for herdr in [None, Some(&block())] {
        let r = render_installer(&once, herdr).unwrap();
        assert!(!r.contains(NSIS_HERDR_MARKER), "{r}");
        assert!(
            r.starts_with("Section Install\n") && r.ends_with("\nSectionEnd\n"),
            "{r}"
        );
    }
    let twice = format!("{NSIS_HERDR_MARKER}\n{once}");
    let none = "Section Install\nSectionEnd\n";
    // Indented otherwise, or with trailing text, it isn't the marker.
    let other = once.replace(NSIS_HERDR_MARKER, &format!("  {NSIS_HERDR_MARKER} x"));
    for bad in [twice.as_str(), none, other.as_str()] {
        for herdr in [None, Some(&block())] {
            let e = render_installer(bad, herdr).unwrap_err();
            assert!(e.contains("once"), "{e}");
        }
    }
    // A CRLF template keeps its line endings.
    let crlf = once.replace('\n', "\r\n");
    let r = render_installer(&crlf, Some(&block())).unwrap();
    assert!(!r.replace("\r\n", "").contains('\n'), "{r:?}");
}

#[test]
fn a_herdr_path_with_a_dollar_sign_or_quote_is_refused() {
    let t = format!("{NSIS_HERDR_MARKER}\n");
    for bad in [
        "herdr/a$b.dll",
        "herdr/a\"b.dll",
        "herdr/{{x}}.dll",
        "herdr\\keitora-herdr.exe",
        "herdr/../keitora-app.exe",
        "licenses/LICENSE",
    ] {
        let mut b = block();
        b.files.push(bad.into());
        assert!(render_installer(&t, Some(&b)).is_err(), "{bad}");
    }
    let mut b = block();
    b.source = abs("$PLUGINSDIR/sidecar");
    assert!(render_installer(&t, Some(&b)).is_err());
    let mut b = block();
    b.files.clear();
    assert!(render_installer(&t, Some(&b)).is_err());
    let mut b = block();
    b.fingerprint = EMPTY_SHA256.to_uppercase();
    assert!(render_installer(&t, Some(&b)).is_err());
}

#[test]
fn the_rendered_check_needs_one_file_line_per_staged_file() {
    let t = format!("Section Install\n{NSIS_HERDR_MARKER}\nSectionEnd\n");
    let b = block();
    let ok = render_installer(&t, Some(&b)).unwrap();
    assert_eq!(check_rendered_installer(&ok, &b.files), Ok(()));
    // A File line missing.
    let missing: String = ok
        .lines()
        .filter(|l| !l.contains("/oname=herdr\\keitora-herdr.exe"))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(check_rendered_installer(&missing, &b.files).is_err());
    // A file staged that the script doesn't install.
    let mut more = b.files.clone();
    more.push("herdr/conpty/conpty.dll".into());
    assert!(check_rendered_installer(&ok, &more).is_err());
    // The marker left in.
    assert!(check_rendered_installer(&t, &[]).is_err());
    // Without a sidecar: nothing installed into herdr\, and HERDR_KEEP defined.
    let keep = render_installer(&t, None).unwrap();
    assert_eq!(check_rendered_installer(&keep, &[]), Ok(()));
    assert!(check_rendered_installer(&keep, &b.files).is_err());
    assert!(check_rendered_installer(&ok, &[]).is_err());
}

#[test]
fn a_staged_sidecar_renders_an_installer_that_installs_every_staged_file() {
    let built = sidecar_dir(WANT);
    let s = sidecar(built.path(), Host::Windows, WANT).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let staged = crate::run::stage_sidecar(&s, &scratch.path().join("sidecar"), false).unwrap();
    let b = HerdrBlock::of_staged(&staged);
    let mut want = windows_herdr_files();
    want.push("herdr/build-fingerprint".into());
    want.sort();
    assert_eq!(b.files, want);
    assert_eq!(b.fingerprint, s.fingerprint);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vendored = std::fs::read_to_string(repo.join(NSIS_TEMPLATE)).unwrap();
    let r = crate::run::render_installer_for(&vendored, Some(&staged)).unwrap();
    assert!(r.contains(&format!("!define HERDR_FP \"{}\"", s.fingerprint)));
    // A file appearing in the staged folder after rendering is caught by the check.
    std::fs::write(staged.dir.join("herdr/late.dll"), "").unwrap();
    assert!(check_rendered_installer(&r, &staged_herdr_files(&staged.dir)).is_err());
    // No sidecar: the HERDR_KEEP variant, which installs nothing into herdr\.
    let keep = crate::run::render_installer_for(&vendored, None).unwrap();
    assert!(keep.contains("!define HERDR_KEEP"));
}

#[test]
fn published_names_follow_the_tauri_pattern() {
    let name = |h, arch, f: &str| publish_name(h, "0.1.0", arch, Path::new(f));
    assert_eq!(
        name(
            Host::Windows,
            "x86_64",
            "/o/keitora-app_0.1.0_x64-setup.exe"
        )
        .as_deref(),
        Some("Keitora_0.1.0_x64-setup.exe")
    );
    // An Intel build is `x64` on both, as Tauri names it.
    assert_eq!(
        name(Host::MacOs, "x86_64", "/o/Keitora_0.1.0_x64.dmg").as_deref(),
        Some("Keitora_0.1.0_x64.dmg")
    );
    // Nothing else is published.
    assert_eq!(name(Host::MacOs, "aarch64", "/o/Keitora.app"), None);
    assert_eq!(name(Host::Windows, "x86_64", "/o/keitora-app.exe"), None);
}

#[test]
fn the_metadata_gives_the_target_folder_and_the_apps_version() {
    let json = r#"{"workspace_root":"/r/proj","target_directory":"/r/proj/target","packages":[
        {"name":"keitora-surfaces","version":"0.1.0"},
        {"name":"keitora-app","version":"0.2.3"}]}"#;
    assert_eq!(
        from_metadata(json).unwrap(),
        Metadata {
            root: PathBuf::from("/r/proj"),
            target: PathBuf::from("/r/proj/target"),
            version: "0.2.3".to_string(),
        }
    );
    assert!(
        from_metadata(r#"{"workspace_root":"/r","target_directory":"/t","packages":[]}"#).is_err()
    );
    assert!(from_metadata(
        r#"{"target_directory":"/t","packages":[{"name":"keitora-app","version":"1.0.0"}]}"#
    )
    .is_err());
    assert!(from_metadata("nope").is_err());
}

#[test]
fn the_updater_expects_what_is_published_and_bundled() {
    use keitora_updater::{bundle, install, manifest::Platform};
    let v = semver::Version::new(0, 2, 0);
    let published = |h, arch, f: &str| publish_name(h, "0.2.0", arch, Path::new(f));
    assert_eq!(
        published(
            Host::Windows,
            "x86_64",
            "/o/keitora-app_0.2.0_x64-setup.exe"
        ),
        Some(Platform::WindowsX64.asset_name(&v))
    );
    assert_eq!(
        published(Host::MacOs, "aarch64", "/o/Keitora.app.tar.gz"),
        Some(Platform::MacArm64.asset_name(&v))
    );
    // The bundled app is the one the updater checks for and replaces.
    assert!(bundle::REQUIRED.contains(&format!("Contents/MacOS/{BINARY}").as_str()));
    assert_eq!(install::APP_EXE.trim_end_matches(".exe"), BINARY);
}

/// The bundle keeps its own copies (it doesn't link the app's core); they must be the app's.
#[test]
fn the_sidecar_layout_and_pin_are_the_app_s() {
    use keitora_core::herdr_bundle;
    assert_eq!(SIDECAR_DIR, herdr_bundle::BUNDLED_DIR);
    assert_eq!(CONPTY_SET, herdr_bundle::CONPTY_FILES);
    if cfg!(windows) {
        assert_eq!(format!("{SIDECAR}.exe"), herdr_bundle::BUNDLED_EXE_NAME);
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pin = std::fs::read_to_string(repo.join("scripts/herdr-fork.json")).unwrap();
    assert_eq!(
        pinned_version(&pin).unwrap(),
        herdr_bundle::expected().version
    );
}

/// The fork's location is one value in the pin (its clone URL; empty until it is hosted).
#[test]
fn the_pin_names_the_fork_s_location() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pin: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo.join("scripts/herdr-fork.json")).unwrap(),
    )
    .unwrap();
    assert!(pin["repo"].is_string(), "{pin}");
}

#[test]
fn a_sidecar_ships_from_a_copy_that_can_be_signed_in_place() {
    let built = sidecar_dir(WANT);
    let s = sidecar(built.path(), Host::Windows, WANT).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let to = scratch.path().join("sidecar");
    std::fs::create_dir_all(to.join("stale")).unwrap();
    let staged = stage_sidecar(&s, &to, false).unwrap();
    assert_eq!(staged.dir, to);
    assert_eq!(staged.version, WANT);
    assert!(!to.join("stale").exists(), "a fresh copy");
    // The whole layout, still a valid sidecar.
    assert_eq!(sidecar(&to, Host::Windows, WANT).unwrap().dir, to);
    // Signing the copy leaves the build untouched.
    std::fs::write(to.join("herdr/keitora-herdr.exe"), b"signed").unwrap();
    assert_eq!(
        std::fs::read(built.path().join("herdr/keitora-herdr.exe")).unwrap(),
        b""
    );
}
