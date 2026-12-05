//! The keitora-herdr build an app bundles: where it sits, which build it must be, and how it
//! is found before any other herdr.
//!
//! The app ships the fork in a `herdr` folder of its own: on Windows
//! `<install>\herdr\keitora-herdr.exe` with its ConPTY runtime in `<install>\herdr\conpty\`; on
//! macOS `<App>.app/Contents/Resources/herdr/keitora-herdr`; elsewhere (Linux, and a development
//! run outside an app bundle) `<exe dir>/herdr/keitora-herdr`. Only that folder is put on a pane's
//! `PATH`, so nothing else from the install (the app, its uninstaller) reaches an agent.
//!
//! The build is pinned in `scripts/herdr-fork.json`: the fork commit, and from it the build id
//! and the version string the server reports (`<base>-keitora.<build id>`). A bundled server is
//! accepted only on an exact match ([`judge_bundled`]): a pre-release version sorts *below* its
//! base in semver, so the stock floor would call it too old.
//!
//! Self-contained: nothing here reads the deps floor. The app's managed server checks a
//! running server with [`judge_bundled`], and the deps gate's bundled arm
//! (`deps::floor::HerdrGate::Bundled`) judges by [`BundledBuild::judge`], reporting another
//! build as a mismatch to reinstall.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

/// The bundled build's executable.
pub const BUNDLED_EXE_NAME: &str = if cfg!(windows) {
    "keitora-herdr.exe"
} else {
    "keitora-herdr"
};
/// The folder that holds it (see [`bundled_dir_for`] for where it sits).
pub const BUNDLED_DIR: &str = "herdr";
/// The exact ConPTY set the build needs beside it on Windows (`/`-separated, sorted): the fork
/// refuses any other set.
pub const CONPTY_FILES: [&str; 4] = [
    "conpty/arm64/OpenConsole.exe",
    "conpty/conpty.dll",
    "conpty/herdr-conpty.json",
    "conpty/x64/OpenConsole.exe",
];

const PIN_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/herdr-fork.json"
));

/// What the bundled build is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundledBuild {
    /// What `status server --json` reports: `<base>-keitora.<build id>`.
    pub version: String,
    /// The herdr protocol it speaks.
    pub protocol: u64,
    /// The first 12 characters of the pinned fork commit, as the pin names it. The fork
    /// build script names its output folder after it (`target/keitora-herdr/<build id>`).
    pub build_id: String,
}

#[derive(Deserialize)]
struct Pin {
    commit: String,
    base_version: String,
    build_channel: String,
    build_id: String,
    version: String,
    protocol: u64,
}

fn parse_pin(json: &str) -> Result<BundledBuild, String> {
    let pin: Pin = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if pin.commit.len() != 40 || !pin.commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("commit {:?} is not a full hash", pin.commit));
    }
    if pin.build_id != pin.commit[..12] {
        return Err("build_id must be the commit's first 12 characters".into());
    }
    let want = format!(
        "{}-{}.{}",
        pin.base_version, pin.build_channel, pin.build_id
    );
    if pin.version != want {
        return Err(format!("version must be {want:?}, not {:?}", pin.version));
    }
    Ok(BundledBuild {
        version: pin.version,
        protocol: pin.protocol,
        build_id: pin.build_id,
    })
}

/// The build this app bundles, from the pin it was compiled with.
pub fn expected() -> &'static BundledBuild {
    static EXPECTED: OnceLock<BundledBuild> = OnceLock::new();
    EXPECTED.get_or_init(|| parse_pin(PIN_JSON).expect("scripts/herdr-fork.json is a valid pin"))
}

/// What a running server's reported version and protocol say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BundledVerdict {
    Ok,
    /// It speaks another protocol.
    ProtocolMismatch {
        found: u64,
        want: u64,
    },
    /// Another build, a stock herdr included.
    BuildMismatch {
        found: String,
        want: String,
    },
}

/// Judge a server against the bundled build: the protocol first, then the exact version string.
pub fn judge_bundled(found_version: &str, found_protocol: u64) -> BundledVerdict {
    expected().judge(found_version, found_protocol)
}

impl BundledBuild {
    /// The build id: the first 12 characters of the pinned fork commit.
    pub fn build_id(&self) -> &str {
        &self.build_id
    }

    /// Judge a server reporting `found_version` and `found_protocol` against this build.
    pub fn judge(&self, found_version: &str, found_protocol: u64) -> BundledVerdict {
        judge_against(self, found_version, found_protocol)
    }
}

fn judge_against(want: &BundledBuild, found_version: &str, found_protocol: u64) -> BundledVerdict {
    if found_protocol != want.protocol {
        BundledVerdict::ProtocolMismatch {
            found: found_protocol,
            want: want.protocol,
        }
    } else if found_version.trim() != want.version {
        BundledVerdict::BuildMismatch {
            found: found_version.trim().to_string(),
            want: want.version.clone(),
        }
    } else {
        BundledVerdict::Ok
    }
}

/// Where the bundled build's folder is for an app whose executable sits in `exe_dir`: always a
/// `herdr` folder of its own, never the folder with the app. In a macOS app bundle the app is in
/// `Contents/MacOS`, so the build is in `Contents/Resources/herdr` (where the packager puts
/// resources, and signs what it finds); outside a bundle it is `<exe dir>/herdr`, as elsewhere.
pub fn bundled_dir_for(exe_dir: &Path) -> PathBuf {
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f == n);
    let contents = Some(exe_dir)
        .filter(|d| named(d, "MacOS"))
        .and_then(Path::parent)
        .filter(|c| named(c, "Contents"))
        .filter(|c| {
            c.parent()
                .and_then(Path::extension)
                .is_some_and(|e| e == "app")
        });
    match contents {
        Some(contents) => contents.join("Resources").join(BUNDLED_DIR),
        None => exe_dir.join(BUNDLED_DIR),
    }
}

/// The folder holding the bundled build, for the app running as `current_exe`, when the build
/// is there ([`bundled_dir_for`] on this OS).
pub fn bundled_herdr_dir(current_exe: &Path) -> Option<PathBuf> {
    let dir = bundled_dir_for(current_exe.parent()?);
    dir.join(BUNDLED_EXE_NAME).is_file().then_some(dir)
}

/// Where discovery found a herdr, and whether it is the bundled build (which only the exact
/// build gate accepts) or another one (which the stock floor judges).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub exe: PathBuf,
    pub how: FoundHow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundHow {
    /// An override the caller named.
    Explicit,
    /// Beside the app.
    Bundled,
    /// A stock herdr on `PATH` or in a known install folder.
    Stock,
}

/// The bundled build to run: `pin` (an explicit development build) when given, else the one
/// beside the app running as `current_exe`.
pub fn bundled_or_pinned(pin: Option<PathBuf>, current_exe: Option<&Path>) -> Option<PathBuf> {
    pin.filter(|p| !p.as_os_str().is_empty()).or_else(|| {
        current_exe
            .and_then(bundled_herdr_dir)
            .map(|d| d.join(BUNDLED_EXE_NAME))
    })
}

/// Whether the build at `bin` can be run: a plain file, and on Unix one with a run
/// permission. Asked before a server is started, never to find or stop one.
pub fn runnable(bin: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(bin).map_err(|e| format!("{}: {e}", bin.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", bin.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err(format!("{} can't be run (chmod 755)", bin.display()));
        }
    }
    Ok(())
}

/// Find the herdr to run: the explicit override, then **the bundled build**, then the stock
/// candidates in their order (`PATH`, install folders), first hit wins.
pub fn discover(
    override_bin: Option<OsString>,
    current_exe: Option<&Path>,
    stock: impl IntoIterator<Item = PathBuf>,
) -> Option<Found> {
    if let Some(bin) = override_bin.filter(|b| !b.is_empty()) {
        return Some(Found {
            exe: PathBuf::from(bin),
            how: FoundHow::Explicit,
        });
    }
    if let Some(exe) = bundled_or_pinned(None, current_exe) {
        return Some(Found {
            exe,
            how: FoundHow::Bundled,
        });
    }
    stock.into_iter().find(|p| p.is_file()).map(|exe| Found {
        exe,
        how: FoundHow::Stock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(commit: &str, id: &str, version: &str) -> String {
        format!(
            r#"{{"commit":"{commit}","base_version":"0.9.5","build_channel":"keitora","build_id":"{id}","version":"{version}","protocol":22}}"#
        )
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn only_a_file_that_may_run_is_runnable() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join(BUNDLED_EXE_NAME);
        assert!(runnable(&bin).is_err(), "missing");
        assert!(runnable(tmp.path()).unwrap_err().contains("not a file"));
        std::fs::write(&bin, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |m| std::fs::set_permissions(&bin, PermissionsExt::from_mode(m)).unwrap();
            mode(0o644);
            assert!(runnable(&bin).unwrap_err().contains("can't be run"));
            mode(0o755);
        }
        assert_eq!(runnable(&bin), Ok(()));
    }

    #[test]
    fn the_committed_pin_is_valid() {
        let b = expected();
        assert!(b.version.starts_with("0.9.5-keitora."), "{b:?}");
        assert_eq!(b.protocol, 22);
    }

    #[test]
    fn a_pin_derives_its_version_from_the_commit() {
        let b = parse_pin(&pin(COMMIT, "0123456789ab", "0.9.5-keitora.0123456789ab")).unwrap();
        assert_eq!(b.version, "0.9.5-keitora.0123456789ab");
        for bad in [
            pin("0123", "0123", "0.9.5-keitora.0123"),
            pin(COMMIT, "0123456789ac", "0.9.5-keitora.0123456789ac"),
            pin(COMMIT, "0123456789ab", "0.9.5-keitora.typo"),
        ] {
            assert!(parse_pin(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_build_id_is_the_first_12_characters_of_the_pinned_commit() {
        let pin: Pin = serde_json::from_str(PIN_JSON).unwrap();
        assert_eq!(expected().build_id(), &pin.commit[..12]);
        assert_eq!(expected().build_id(), pin.build_id);
        let b = parse_pin(&pin_json_for(COMMIT)).unwrap();
        assert_eq!(b.build_id(), "0123456789ab");
    }

    fn pin_json_for(commit: &str) -> String {
        pin(
            commit,
            &commit[..12],
            &format!("0.9.5-keitora.{}", &commit[..12]),
        )
    }

    #[test]
    fn only_the_exact_build_passes_the_gate() {
        let want = BundledBuild {
            version: "0.9.5-keitora.0123456789ab".into(),
            protocol: 22,
            build_id: "0123456789ab".into(),
        };
        assert_eq!(
            judge_against(&want, "0.9.5-keitora.0123456789ab", 22),
            BundledVerdict::Ok
        );
        // A stock herdr of the same base is another build, not "newer" or "older".
        assert_eq!(
            judge_against(&want, "0.9.5", 22),
            BundledVerdict::BuildMismatch {
                found: "0.9.5".into(),
                want: want.version.clone()
            }
        );
        assert!(matches!(
            judge_against(&want, "0.9.5-keitora.fedcba987654", 22),
            BundledVerdict::BuildMismatch { .. }
        ));
        // The protocol is judged first.
        assert_eq!(
            judge_against(&want, "0.9.5", 23),
            BundledVerdict::ProtocolMismatch {
                found: 23,
                want: 22
            }
        );
    }

    fn install(tmp: &Path, with_bundled: bool) -> PathBuf {
        std::fs::create_dir_all(tmp).unwrap();
        let exe = tmp.join(if cfg!(windows) {
            "keitora-app.exe"
        } else {
            "keitora-app"
        });
        std::fs::write(&exe, b"").unwrap();
        if with_bundled {
            let dir = bundled_dir_for(tmp);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(BUNDLED_EXE_NAME), b"").unwrap();
        }
        exe
    }

    #[test]
    fn each_os_keeps_the_bundled_build_in_its_own_folder_never_beside_the_app() {
        // Windows: `<install>\herdr`, never the install folder with the app and uninstaller.
        assert_eq!(
            bundled_dir_for(Path::new("C:/x/Keitora")),
            Path::new("C:/x/Keitora").join("herdr")
        );
        // macOS: the app bundle's `Contents/Resources/herdr`, never `Contents/MacOS` (the app).
        let mac = Path::new("/Applications/Keitora.app/Contents/MacOS");
        assert_eq!(
            bundled_dir_for(mac),
            Path::new("/Applications/Keitora.app/Contents/Resources/herdr")
        );
        // A development run outside a bundle, Linux, and a `Contents/MacOS` that isn't in an
        // app bundle: `<exe dir>/herdr`.
        assert_eq!(
            bundled_dir_for(Path::new("/u/Contents/MacOS")),
            Path::new("/u/Contents/MacOS/herdr")
        );
        assert_eq!(
            bundled_dir_for(Path::new("/u/proj/target/debug")),
            Path::new("/u/proj/target/debug/herdr")
        );
        assert_eq!(
            bundled_dir_for(Path::new("/opt/keitora")),
            Path::new("/opt/keitora/herdr")
        );
    }

    #[test]
    fn the_bundled_dir_is_found_only_when_the_build_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = install(tmp.path(), false);
        assert_eq!(bundled_herdr_dir(&exe), None);
        let exe = install(tmp.path(), true);
        let dir = bundled_herdr_dir(&exe).unwrap();
        assert!(dir.join(BUNDLED_EXE_NAME).is_file());
        if cfg!(windows) {
            // Only the herdr folder, never the install folder with the app and its uninstaller.
            assert_eq!(dir, tmp.path().join("herdr"));
        }
    }

    #[test]
    fn discovery_takes_the_override_then_the_bundled_build_then_stock() {
        let tmp = tempfile::tempdir().unwrap();
        let stock = tmp.path().join("stock-herdr.exe");
        std::fs::write(&stock, b"").unwrap();
        let exe = install(&tmp.path().join("app"), true);
        let missing = tmp.path().join("missing.exe");

        let found = discover(Some("C:/x/pinned.exe".into()), Some(&exe), [stock.clone()]).unwrap();
        assert_eq!(found.how, FoundHow::Explicit);

        let found = discover(None, Some(&exe), [stock.clone()]).unwrap();
        assert_eq!(found.how, FoundHow::Bundled);
        assert!(found.exe.ends_with(BUNDLED_EXE_NAME));

        let bare = install(&tmp.path().join("bare"), false);
        let found = discover(Some(OsString::new()), Some(&bare), [missing, stock.clone()]).unwrap();
        assert_eq!(
            found,
            Found {
                exe: stock,
                how: FoundHow::Stock
            }
        );
        assert_eq!(discover(None, None, []), None);
    }
}
