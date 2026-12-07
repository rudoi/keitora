//! The generated installer script, without building or running an
//! installer: the vendored template is rendered for a bundle ([`render_installer`]), then as
//! cargo-packager renders it (its handlebars, its escape function and helpers, and the data it
//! builds from our [`Config`]), then the defines, the registry keys, the install folder, the herdr
//! block and the uninstall keep-list are read back from the script.

use std::collections::BTreeMap;
use std::path::Path;

use cargo_packager::Config;
use serde_json::{json, Value};

use super::*;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn paths() -> Paths {
    Paths {
        repo: repo(),
        target: repo().join("target"),
    }
}

/// The packager config at the app's version.
fn config_of() -> Config {
    config(Host::Windows, "0.6.0", &paths(), &Signing::default(), None)
}

const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A sidecar's herdr block: the build, its ConPTY set and its fingerprint file.
fn block() -> HerdrBlock {
    let mut files: Vec<String> = ["herdr/keitora-herdr.exe", "herdr/build-fingerprint"]
        .iter()
        .map(|f| f.to_string())
        .chain(CONPTY_SET.iter().map(|f| format!("herdr/{f}")))
        .collect();
    files.sort();
    HerdrBlock {
        fingerprint: FP.into(),
        files,
        source: repo().join("target/keitora-bundle/bin/sidecar"),
    }
}

/// The installer script for a bundle that ships `herdr` (or none): the vendored template
/// rendered by the bundle, then by the packager.
fn rendered(herdr: Option<&HerdrBlock>) -> String {
    let vendored = std::fs::read_to_string(repo().join(NSIS_TEMPLATE)).unwrap();
    render(&config_of(), &render_installer(&vendored, herdr).unwrap())
}

fn helper_param(h: &handlebars::Helper<'_>, i: usize) -> String {
    h.param(i).map(|p| p.render()).unwrap_or_default()
}

fn handlebars_or(
    h: &handlebars::Helper<'_>,
    _: &handlebars::Handlebars<'_>,
    _: &handlebars::Context,
    _: &mut handlebars::RenderContext<'_, '_>,
    out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
    let (a, b) = (helper_param(h, 0), helper_param(h, 1));
    out.write(if a.is_empty() { &b } else { &a })?;
    Ok(())
}

fn unescape_newlines(
    h: &handlebars::Helper<'_>,
    _: &handlebars::Handlebars<'_>,
    _: &handlebars::Context,
    _: &mut handlebars::RenderContext<'_, '_>,
    out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
    out.write(&helper_param(h, 0).replace("$\\n", "\n"))?;
    Ok(())
}

fn unescape_dollar_sign(
    h: &handlebars::Helper<'_>,
    _: &handlebars::Handlebars<'_>,
    _: &handlebars::Context,
    _: &mut handlebars::RenderContext<'_, '_>,
    out: &mut dyn handlebars::Output,
) -> handlebars::HelperResult {
    out.write(&helper_param(h, 0).replace("$$", "$"))?;
    Ok(())
}

/// cargo-packager's `build_nsis_app_installer`, up to the rendered script: the same data keys
/// from the same config fields, and the same escape function and helpers, over `template` (the
/// text at the config's `nsis.template`).
fn render(c: &Config, template: &str) -> String {
    let nsis = c.nsis.as_ref().expect("an NSIS config");
    let identifier = c.identifier.clone().unwrap_or_default();
    let manufacturer = c.publisher.clone().unwrap_or_else(|| {
        identifier
            .split('.')
            .nth(1)
            .unwrap_or(&identifier)
            .to_string()
    });
    let main = c.binaries.iter().find(|b| b.main).expect("a main binary");
    let bin_dir = c.binaries_dir.clone().expect("a binaries folder");
    let exe = |b: &cargo_packager::config::Binary| bin_dir.join(&b.path).with_extension("exe");
    let binaries: BTreeMap<String, String> = c
        .binaries
        .iter()
        .filter(|b| !b.main)
        .map(|b| {
            let p = exe(b);
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (p.to_string_lossy().into_owned(), name)
        })
        .collect();
    let appdata: Vec<String> = nsis
        .appdata_paths
        .clone()
        .unwrap_or_default()
        .iter()
        .map(|p| {
            p.replace("$PUBLISHER", &manufacturer)
                .replace("$PRODUCTNAME", &c.product_name)
                .replace("$IDENTIFIER", &identifier)
        })
        .collect();
    let mut data = serde_json::Map::new();
    let mut put = |k: &str, v: Value| {
        data.insert(k.into(), v);
    };
    put("arch", json!("x64"));
    put("identifier", json!(identifier));
    put("manufacturer", json!(manufacturer));
    put("product_name", json!(c.product_name));
    put("short_description", json!(c.description));
    put("copyright", json!(c.copyright));
    put("version", json!(c.version));
    put("version_with_build", json!(c.version));
    put(
        "allow_downgrades",
        json!(c.windows.as_ref().map(|w| w.allow_downgrades)),
    );
    put(
        "display_language_selector",
        json!(nsis.display_language_selector),
    );
    put("installer_icon", json!(nsis.installer_icon));
    if let Some(section) = &nsis.preinstall_section {
        put("preinstall_section", json!(section));
    }
    put("appdata_paths", json!(appdata));
    put(
        "install_mode",
        serde_json::to_value(nsis.install_mode).unwrap(),
    );
    put("languages", json!(nsis.languages));
    put("language_files", json!(["English.nsh"]));
    put("main_binary_name", json!(main.path.to_string_lossy()));
    put("main_binary_path", json!(exe(main)));
    put("out_file", json!("nsis-output.exe"));
    put("resources_dirs", json!(Vec::<String>::new()));
    put("resources", json!(BTreeMap::<String, String>::new()));
    put("binaries", json!(binaries));
    put("estimated_size", json!("0x1000"));

    let mut hb = handlebars::Handlebars::new();
    hb.register_helper("or", Box::new(handlebars_or));
    hb.register_helper("unescape_newlines", Box::new(unescape_newlines));
    hb.register_helper("unescape_dollar_sign", Box::new(unescape_dollar_sign));
    hb.register_escape_fn(|s| {
        let mut o = String::new();
        for ch in s.chars() {
            match ch {
                '"' => o.push_str("$\\\""),
                '$' => o.push_str("$$"),
                '`' => o.push_str("$\\`"),
                '\n' => o.push_str("$\\n"),
                '\t' => o.push_str("$\\t"),
                '\r' => o.push_str("$\\r"),
                _ => o.push(ch),
            }
        }
        o
    });
    assert!(nsis.template.is_some(), "a template");
    hb.register_template_string("installer.nsi", template)
        .expect("the template parses");
    hb.render("installer.nsi", &Value::Object(data))
        .expect("the template renders")
}

/// The script's top-level `!define NAME "value"`s, each value with the earlier ones expanded.
fn defines(script: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in script.lines() {
        let Some(rest) = line.trim().strip_prefix("!define ") else {
            continue;
        };
        let Some((name, value)) = rest.split_once(' ') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        let expanded = expand(&value, &out);
        out.insert(name.to_string(), expanded);
    }
    out
}

/// `text` with every `${NAME}` the defines know replaced.
fn expand(text: &str, defs: &BTreeMap<String, String>) -> String {
    let mut s = text.to_string();
    for (k, v) in defs {
        s = s.replace(&format!("${{{k}}}"), v);
    }
    s
}

/// The lines of the section that starts with `header`, up to its `SectionEnd`.
fn section<'a>(script: &'a str, header: &str) -> Vec<&'a str> {
    script
        .lines()
        .skip_while(|l| l.trim() != header)
        .take_while(|l| l.trim() != "SectionEnd")
        .collect()
}

/// The Tauri NSIS installer's keys for the installed Keitora (tauri-bundler 2.10's template:
/// `MANUFACTURER` is the identifier's second segment, as tauri.conf.json names no publisher).
const TAURI_UNINSTKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Keitora";
const TAURI_MANUPRODUCTKEY: &str = r"Software\keitora\Keitora";

#[test]
fn the_main_installer_is_the_tauri_install_s_names_keys_and_folder() {
    let script = rendered(Some(&block()));
    let d = defines(&script);
    assert_eq!(d["PRODUCTNAME"], "Keitora");
    assert_eq!(d["IDENTIFIER"], "com.keitora.dispatch");
    assert_eq!(d["VERSION"], "0.6.0");
    assert_eq!(d["INSTALLMODE"], "currentUser");
    assert_eq!(d["MAINBINARYNAME"], "keitora-app");
    // The same uninstall entry, and the same install-folder key (the registry ignores case).
    assert_eq!(d["UNINSTKEY"], TAURI_UNINSTKEY);
    assert!(d["MANUPRODUCTKEY"].eq_ignore_ascii_case(TAURI_MANUPRODUCTKEY));
    // Per user, in %LOCALAPPDATA%\Keitora, or wherever the Tauri install recorded it.
    let default_dir = script
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("StrCpy $INSTDIR \"$LOCALAPPDATA"))
        .expect("a per-user default folder");
    assert_eq!(
        expand(default_dir, &d),
        r#"StrCpy $INSTDIR "$LOCALAPPDATA\Keitora""#
    );
    let restore: Vec<&str> = script
        .lines()
        .skip_while(|l| l.trim() != "Function RestorePreviousInstallLocation")
        .take_while(|l| l.trim() != "FunctionEnd")
        .collect();
    assert!(
        restore.iter().any(|l| expand(l.trim(), &d)
            == format!(r#"ReadRegStr $4 SHCTX "{}" """#, d["MANUPRODUCTKEY"])),
        "{restore:?}"
    );
    // A Tauri install's entry is replaced, under the same names.
    let install = section(&script, "Section Install");
    for value in [
        "DisplayName",
        "DisplayVersion",
        "UninstallString",
        "MainBinaryName",
    ] {
        assert!(
            install
                .iter()
                .any(|l| l.contains(r#"WriteRegStr SHCTX "${UNINSTKEY}""#) && l.contains(value)),
            "{value}"
        );
    }
}

/// The installer defines nothing before its sections, and names its executable in the
/// uninstall entry the way the Tauri installer does.
#[test]
fn the_installer_names_its_exe_and_defines_nothing_up_front() {
    assert_eq!(config_of().nsis.unwrap().preinstall_section, None);
    let script = rendered(Some(&block()));
    assert!(!script.contains("KEITORA_REPLACES"));
    let install = section(&script, "Section Install");
    assert!(install.iter().any(|l| l.trim()
        == r#"WriteRegStr SHCTX "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe""#));
}

/// The uninstaller removes only what it names: `herdr\` recursively, its files, shortcuts and
/// keys, then the install folder **without** `/r`, so `bin\` (the managed CLI) stays; its
/// "delete app data" box names only the identifier folders, never the Keitora home.
#[test]
fn the_uninstaller_keeps_bin_and_the_keitora_home() {
    {
        let script = rendered(Some(&block()));
        let d = defines(&script);
        let un = section(&script, "Section Uninstall");
        assert!(!un.is_empty());
        let removals: Vec<String> = un
            .iter()
            .map(|l| expand(l.trim(), &d))
            .filter(|l| l.to_ascii_lowercase().starts_with("rmdir /r"))
            .collect();
        let mut allowed = vec![r#"RMDir /r "$INSTDIR\herdr""#.to_string()];
        allowed.extend(
            appdata_paths()
                .iter()
                .map(|p| format!(r#"RmDir /r "{}""#, p.replace("$IDENTIFIER", IDENTIFIER))),
        );
        for r in &removals {
            assert!(allowed.contains(r), "{r}");
        }
        assert!(un.iter().any(|l| l.trim() == r#"RMDir "$INSTDIR""#));
        // Nothing under the install folder but `herdr\` is removed by name, and no line that
        // reaches into the user's folders names the Keitora or herdr home.
        for line in script.lines() {
            let lower = line.to_ascii_lowercase();
            assert!(!lower.contains(r"$instdir\bin"), "{line}");
            let user_folder = ["$appdata", "$localappdata", "$profile"]
                .iter()
                .any(|v| lower.contains(v));
            if user_folder {
                for home in [
                    r"\.keitora",
                    r"$appdata\keitora\",
                    r#"$appdata\keitora""#,
                    r"\.herdr",
                ] {
                    assert!(!lower.contains(home), "names {home}: {line}");
                }
            }
        }
    }
    let main = config_of().nsis.unwrap().appdata_paths.unwrap();
    assert_eq!(
        main,
        [r"$APPDATA\$IDENTIFIER", r"$LOCALAPPDATA\$IDENTIFIER"]
    );
}

#[test]
fn the_config_carries_the_keitora_identity() {
    let c = config_of();
    assert_eq!(c.product_name, "Keitora");
    assert_eq!(c.identifier.as_deref(), Some("com.keitora.dispatch"));
    assert_eq!(c.version, "0.6.0");
    assert_eq!(c.publisher.as_deref(), Some("Keitora"));
    assert_eq!(c.description.as_deref(), Some("Keitora"));
    let nsis = c.nsis.unwrap();
    assert_eq!(
        nsis.install_mode,
        cargo_packager::config::NSISInstallerMode::CurrentUser
    );
    assert_eq!(nsis.template, Some(paths().nsis_template()));
}

/// Where `needle` first appears among `lines` (trimmed, exact).
fn index_of(lines: &[&str], needle: &str) -> usize {
    lines
        .iter()
        .position(|l| l.trim() == needle)
        .unwrap_or_else(|| panic!("no {needle:?} in {lines:#?}"))
}

#[test]
fn a_sidecar_installer_compares_the_fingerprint_before_any_clear_and_stop() {
    let script = rendered(Some(&block()));
    assert_eq!(defines(&script)["HERDR_FP"], FP);
    let install = section(&script, "Section Install");
    let first_check = install
        .iter()
        .position(|l| l.contains("${FileExists} \"$INSTDIR\\herdr\\"))
        .expect("a herdr check");
    let last_check = install
        .iter()
        .rposition(|l| {
            l.trim()
                .starts_with("${IfNot} ${FileExists} \"$INSTDIR\\herdr\\")
        })
        .expect("the file checks");
    let same = index_of(&install, r#"${AndIf} $R7 == "${HERDR_FP}""#);
    let stop = install
        .iter()
        .position(|l| l.contains("--stop-managed-server"))
        .expect("a stop");
    let clear = index_of(&install, r#"RMDir /r "$INSTDIR\herdr""#);
    let app_check = index_of(&install, "!insertmacro CheckIfAppIsRunning");
    let cli = install
        .iter()
        .position(|l| l.contains("keitora-cli.exe.old"))
        .expect("the CLI rename");
    let packager_files = index_of(&install, r#"File "${MAINBINARYSRCPATH}""#);
    assert!(app_check < first_check, "the app is closed first");
    assert!(first_check < last_check && last_check < same && same < stop && stop < clear);
    assert!(clear < cli && cli < packager_files);
    // The same build skips the stop and the clear: both sit in the `${Else}` arm.
    let else_arm = install[same..]
        .iter()
        .position(|l| l.trim() == "${Else}")
        .map(|i| i + same)
        .unwrap();
    assert!(else_arm < stop);
    assert_eq!(
        install
            .iter()
            .filter(|l| l.contains("--stop-managed-server"))
            .count(),
        1
    );
    // The stop and its abort are the ones the template always had.
    assert!(install.iter().any(|l| l.trim()
        == r#"Abort "${PRODUCTNAME}'s terminal server is still running and could not be stopped. Close ${PRODUCTNAME} and try again.""#));
    assert!(!script.contains("HERDR_KEEP"));
}

#[test]
fn a_sidecar_installer_checks_every_herdr_file_and_installs_every_herdr_file() {
    let b = block();
    let script = rendered(Some(&b));
    let install = section(&script, "Section Install");
    let source = b.source.to_string_lossy().replace('/', "\\");
    for f in &b.files {
        let win = f.replace('/', "\\");
        let checks = install
            .iter()
            .filter(|l| l.trim() == format!(r#"${{IfNot}} ${{FileExists}} "$INSTDIR\{win}""#))
            .count();
        assert_eq!(checks, 1, "{f}");
        let files = install
            .iter()
            .filter(|l| l.trim() == format!(r#"File /a "/oname={win}" "{source}\{win}""#))
            .count();
        assert_eq!(files, 1, "{f}");
    }
    // Folders are made parents first.
    let dirs: Vec<&str> = install
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.starts_with(r#"CreateDirectory "$INSTDIR\herdr"#))
        .collect();
    assert_eq!(
        dirs,
        [
            r#"CreateDirectory "$INSTDIR\herdr""#,
            r#"CreateDirectory "$INSTDIR\herdr\conpty""#,
            r#"CreateDirectory "$INSTDIR\herdr\conpty\arm64""#,
            r#"CreateDirectory "$INSTDIR\herdr\conpty\x64""#,
        ]
    );
    assert_eq!(check_rendered_installer(&script, &b.files), Ok(()));
}

/// The fingerprint file is written after every other herdr file, so an install that stops
/// partway never leaves a matching fingerprint beside a missing or truncated file.
#[test]
fn a_sidecar_installer_writes_the_fingerprint_file_last() {
    let b = block();
    // Sorted, the fingerprint file is not the last one listed.
    assert_ne!(
        b.files.last().map(String::as_str),
        Some("herdr/build-fingerprint")
    );
    let script = rendered(Some(&b));
    let install = section(&script, "Section Install");
    let written: Vec<&str> = install
        .iter()
        .map(|l| l.trim())
        .filter_map(|l| l.strip_prefix(r#"File /a "/oname="#))
        .filter_map(|rest| rest.split_once('"').map(|(name, _)| name))
        .filter(|name| name.starts_with(r"herdr\"))
        .collect();
    assert_eq!(written.len(), b.files.len(), "{written:?}");
    assert_eq!(written.last(), Some(&r"herdr\build-fingerprint"));
    assert_eq!(
        written
            .iter()
            .filter(|n| **n == r"herdr\build-fingerprint")
            .count(),
        1
    );
    assert_eq!(check_rendered_installer(&script, &b.files), Ok(()));
}

#[test]
fn a_sidecar_less_installer_never_stops_the_server_or_clears_herdr_in_the_install_section() {
    let script = rendered(None);
    let install = section(&script, "Section Install");
    assert!(install.iter().any(|l| l.trim() == "!define HERDR_KEEP"));
    assert!(!script.contains("HERDR_FP"));
    assert!(!install.is_empty());
    for l in &install {
        assert!(!l.contains("--stop-managed-server"), "{l}");
        assert!(
            !l.to_ascii_lowercase()
                .contains(r#"rmdir /r "$instdir\herdr"#),
            "{l}"
        );
        assert!(!l.contains(r"\herdr\"), "{l}");
    }
    // The CLI is still moved aside.
    assert!(install.iter().any(|l| l.contains("keitora-cli.exe.old")));
    // The uninstaller still stops it and clears herdr\.
    let un = section(&script, "Section Uninstall");
    assert!(un.iter().any(|l| l.contains("--stop-managed-server")));
    assert!(un
        .iter()
        .any(|l| l.trim() == r#"RMDir /r "$INSTDIR\herdr""#));
    assert_eq!(check_rendered_installer(&script, &[]), Ok(()));
}

#[test]
fn published_names_are_the_tauri_release_s() {
    let name = |h, arch, f: &str| publish_name(h, "0.6.0", arch, Path::new(f));
    assert_eq!(
        name(Host::Windows, "x86_64", "/o/Keitora_0.6.0_x64-setup.exe").as_deref(),
        Some("Keitora_0.6.0_x64-setup.exe")
    );
    assert_eq!(
        name(Host::MacOs, "aarch64", "/o/Keitora.app.tar.gz").as_deref(),
        Some("Keitora.app.tar.gz")
    );
    assert_eq!(
        name(Host::MacOs, "aarch64", "/o/Keitora_0.6.0_aarch64.dmg").as_deref(),
        Some("Keitora_0.6.0_aarch64.dmg")
    );
    // And what the updater asks for.
    use keitora_updater::manifest::Platform;
    let v = semver::Version::new(0, 6, 0);
    assert_eq!(
        name(Host::Windows, "x86_64", "/o/x-setup.exe"),
        Some(Platform::WindowsX64.asset_name(&v))
    );
    assert_eq!(
        name(Host::MacOs, "aarch64", "/o/x.app.tar.gz"),
        Some(Platform::MacArm64.asset_name(&v))
    );
}

/// Nothing the installer or uninstaller shows says "Preview": every string it shows comes from
/// the identity's names (comments aside, which it never shows).
#[test]
fn the_installer_never_says_preview() {
    let main = rendered(Some(&block()));
    for line in main.lines() {
        let shown = line.split(" ;").next().unwrap_or("").trim();
        if shown.starts_with(';') {
            continue;
        }
        assert!(
            !shown.to_ascii_lowercase().contains("preview"),
            "the installer says preview: {line}"
        );
    }
}
