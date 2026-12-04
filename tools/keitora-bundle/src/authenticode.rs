//! Authenticode-signing one file outside the packager (the bundle's copy of keitora-herdr,
//! which cargo-packager doesn't sign), with the same choice the bundle makes: a certificate in the
//! user's store by thumbprint, through the Windows SDK's `signtool`, or the configured command
//! with `%1` standing for the file.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::plan::Authenticode;

/// The program and arguments that sign `file`.
fn sign_command(
    auth: &Authenticode,
    timestamp_url: &str,
    signtool: &Path,
    file: &Path,
) -> (PathBuf, Vec<String>) {
    let file = file.to_string_lossy().into_owned();
    match auth {
        Authenticode::Thumbprint(tp) => (
            signtool.to_path_buf(),
            vec![
                "sign".into(),
                "/sha1".into(),
                tp.clone(),
                "/fd".into(),
                "sha256".into(),
                "/tr".into(),
                timestamp_url.into(),
                "/td".into(),
                "sha256".into(),
                file,
            ],
        ),
        Authenticode::Command(cmd) => {
            // As cargo-packager runs it: split on single spaces, `%1` replaced by the file.
            let mut parts = cmd.split(' ').map(|t| {
                if t == "%1" {
                    file.clone()
                } else {
                    t.to_string()
                }
            });
            let program = PathBuf::from(parts.next().unwrap_or_default());
            (program, parts.collect())
        }
    }
}

/// The newest x64 `signtool.exe` under the Windows Kits folder `kits` (`<kits>\bin\<ver>\x64`).
fn find_signtool(kits: &Path) -> Option<PathBuf> {
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(kits.join("bin"))
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let version: Vec<u32> = name
                .split('.')
                .map(|p| p.parse().ok())
                .collect::<Option<_>>()?;
            let exe = e.path().join("x64").join("signtool.exe");
            exe.is_file().then_some((version, exe))
        })
        .collect();
    found.sort();
    found.pop().map(|(_, exe)| exe)
}

/// The Windows Kits folder on this machine.
fn kits_dir() -> PathBuf {
    let base = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    base.join("Windows Kits").join("10")
}

/// Sign `file` with `auth`, failing with the program's own output.
pub fn sign_file(auth: &Authenticode, timestamp_url: &str, file: &Path) -> Result<(), String> {
    let signtool = match auth {
        Authenticode::Thumbprint(_) => {
            find_signtool(&kits_dir()).ok_or("no signtool.exe under the Windows Kits folder")?
        }
        Authenticode::Command(_) => PathBuf::new(),
    };
    let (program, args) = sign_command(auth, timestamp_url, &signtool, file);
    let out = Command::new(&program)
        .args(&args)
        .output()
        .map_err(|e| format!("run {}: {e}", program.display()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "signing {} failed: {}\n{}",
            file.display(),
            String::from_utf8_lossy(&out.stdout).trim(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbprint_signs_through_signtool_with_a_timestamp() {
        let (program, args) = sign_command(
            &Authenticode::Thumbprint("ab".repeat(20)),
            "http://timestamp.example.com",
            Path::new("C:/kits/signtool.exe"),
            Path::new("D:/out/herdr/keitora-herdr.exe"),
        );
        assert_eq!(program, Path::new("C:/kits/signtool.exe"));
        assert_eq!(args[..3], ["sign", "/sha1", &"ab".repeat(20)]);
        assert!(args
            .windows(2)
            .any(|w| w == ["/tr", "http://timestamp.example.com"]));
        assert_eq!(args.last().unwrap(), "D:/out/herdr/keitora-herdr.exe");
    }

    #[test]
    fn a_command_gets_the_file_for_its_percent_one() {
        let (program, args) = sign_command(
            &Authenticode::Command("C:/x/sign.cmd --profile release %1".into()),
            "unused",
            Path::new(""),
            Path::new("D:/out/a.exe"),
        );
        assert_eq!(program, Path::new("C:/x/sign.cmd"));
        assert_eq!(args, ["--profile", "release", "D:/out/a.exe"]);
    }

    #[test]
    fn the_newest_signtool_is_found() {
        let tmp = tempfile::tempdir().unwrap();
        for v in ["10.0.19041.0", "10.0.22621.0", "notaversion"] {
            let d = tmp.path().join("bin").join(v).join("x64");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("signtool.exe"), b"").unwrap();
        }
        let found = find_signtool(tmp.path()).unwrap();
        assert!(
            found.to_string_lossy().contains("10.0.22621.0"),
            "{found:?}"
        );
        assert_eq!(find_signtool(&tmp.path().join("none")), None);
    }
}
