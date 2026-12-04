//! `keitora-bundle [--jobs N] [--skip-build] [--sidecar-dir DIR] [--updater-pubkey KEY]`: bundle
//! the app for release on this machine (the NSIS installer on Windows; the app and DMG on
//! macOS) as the installed Keitora (its names, folder, version and channel), signed as far as
//! the environment's signing settings allow, into `target/keitora-bundle/<version>/`. See
//! `packaging/README.md`. `scripts/bundle.ps1`
//! runs it. The release's other steps:
//!
//! - `keitora-bundle check-release <dir> <version> [--updater-pubkey KEY]`: check a release
//!   folder's Windows installer and its signature with the updater's own code.
//! - `keitora-bundle keygen --out <dir>`: a throwaway updater key pair for a dry run
//!   (`updater.key`, `updater.pub`; the password is `dry-run`). Never a release key.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::path::PathBuf;

use keitora_bundle::run::{run, Options};

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        jobs: 4,
        ..Options::default()
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--jobs" => {
                o.jobs = value()?
                    .parse()
                    .map_err(|_| "--jobs wants a number".to_string())?
            }
            "--skip-build" => o.skip_build = true,
            "--sidecar-dir" => o.sidecar_dir = Some(PathBuf::from(value()?)),
            "--updater-pubkey" => o.updater_pubkey = Some(key_arg(value()?)),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(o)
}

/// A public key given as its text or as the file holding it.
fn key_arg(v: &str) -> String {
    let read = |p: &std::path::Path| std::fs::read_to_string(p).ok().filter(|_| p.is_file());
    keitora_bundle::plan::key_material(v, &read)
}

/// The password of the keys `keygen` makes.
const DRY_RUN_PASSWORD: &str = "dry-run";

/// `keitora-bundle <subcommand> ...`, or `None` when `cmd` is not one (a bundle run).
fn subcommand(cmd: &str, rest: &[String]) -> Option<Result<(), String>> {
    Some(match (cmd, rest) {
        ("check-release", [dir, version]) => check_release(dir, version, None),
        ("check-release", [dir, version, flag, key]) if flag == "--updater-pubkey" => {
            check_release(dir, version, Some(key_arg(key)))
        }
        ("check-release", _) => {
            Err("check-release wants <dir> <version> [--updater-pubkey KEY]".into())
        }
        ("keygen", [flag, out]) if flag == "--out" => keygen(out),
        ("keygen", _) => Err("keygen wants --out <dir>".into()),
        _ => return None,
    })
}

fn keygen(out: &str) -> Result<(), String> {
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let (secret, public) = keitora_bundle::release::throwaway_key(DRY_RUN_PASSWORD)?;
    std::fs::write(out.join("updater.key"), secret).map_err(|e| e.to_string())?;
    std::fs::write(out.join("updater.pub"), public).map_err(|e| e.to_string())?;
    println!(
        "keitora-bundle: a throwaway updater key pair in {}",
        out.display()
    );
    Ok(())
}

fn check_release(dir: &str, version: &str, key: Option<String>) -> Result<(), String> {
    let check = keitora_bundle::release::check_key(key.as_deref())?;
    let files = keitora_bundle::release_check::check_release(
        PathBuf::from(dir).as_path(),
        version,
        &check,
    )?;
    println!(
        "keitora-bundle: the release's {} check out",
        files.join(" and ")
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(result) = args.first().and_then(|cmd| subcommand(cmd, &args[1..])) {
        if let Err(e) = result {
            eprintln!("keitora-bundle: {e}");
            std::process::exit(1);
        }
        return;
    }
    let opts = match parse(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("keitora-bundle: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(&opts) {
        eprintln!("keitora-bundle: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_defaults_build_at_four_jobs_without_a_sidecar() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.jobs, o.skip_build, o.sidecar_dir), (4, false, None));
    }

    #[test]
    fn flags_are_read_and_unknown_ones_refused() {
        let o = parse(&args(&[
            "--jobs",
            "2",
            "--skip-build",
            "--sidecar-dir",
            "D:/sc",
        ]))
        .unwrap();
        assert_eq!(o.jobs, 2);
        assert!(o.skip_build);
        assert_eq!(o.sidecar_dir, Some(PathBuf::from("D:/sc")));
        assert!(parse(&args(&["--jobs"])).is_err());
        assert!(parse(&args(&["--jobs", "many"])).is_err());
        assert!(parse(&args(&["--sign"])).is_err());
        // The dry run's public key, given as text (or as the file holding it).
        let o = parse(&args(&["--updater-pubkey", "UFVCS0VZ"])).unwrap();
        assert_eq!(o.updater_pubkey.as_deref(), Some("UFVCS0VZ"));
    }
}
