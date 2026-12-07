//! The first-run word about the `keitora` CLI, on the user's real projects.
//!
//! Session hooks run the CLI by its absolute path, so they work whether or not `keitora`
//! is on PATH: they fall back to the copy shipped beside this app. What PATH changes is
//! whether the user can type `keitora` in a terminal. So, once per launch and only when
//! it isn't there:
//! - on Windows, a toast says where the shipped CLI is (`keitora-cli.exe`) and that
//!   adding that folder to PATH makes it typeable as `keitora-cli`. Nothing is copied: the
//!   managed copy under
//!   `%LOCALAPPDATA%\keitora\bin` is its own, and a second writer would leave it stale
//!   (a build with the installed Keitora's identity owns that copy instead, and its health
//!   monitor refreshes it when PATH resolves it: `crate::managed_cli`);
//! - elsewhere, a toast offers to link `~/.local/bin/keitora` to it, but never over a link that already points at a CLI.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// What to tell the user (nothing at all when `keitora` is on PATH, or this build ships
/// no CLI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliNotice {
    /// Windows: the shipped CLI's folder, to add to PATH.
    AddToPath { dir: PathBuf },
    /// Elsewhere: offer to link `link` to the shipped CLI at `src`.
    OfferLink { src: PathBuf, link: PathBuf },
}

/// Whether a `keitora` executable (as this OS searches PATH), or the shipped CLI's own
/// folder, is on `path`. The process PATH, not a login shell's: a needless offer is the
/// worst case, and startup never waits on a shell.
fn on_path(path: Option<&OsStr>, shipped_dir: Option<&Path>) -> bool {
    let Some(path) = path else {
        return false;
    };
    keitora_core::run::tools::keitora_in_path(&path.to_string_lossy()).is_some()
        || std::env::split_paths(path).any(|dir| {
            shipped_dir.is_some_and(|s| keitora_core::run::tools::same_file_name(&dir, s))
        })
}

/// The notice for a build shipping its CLI at `bundled` (`None`: none), with the process
/// `path` and the user's `home`.
pub fn decide(
    windows: bool,
    bundled: Option<&Path>,
    path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<CliNotice> {
    let src = bundled.filter(|p| p.is_file())?;
    if on_path(path, src.parent()) {
        return None;
    }
    if windows {
        return src.parent().map(|dir| CliNotice::AddToPath {
            dir: dir.to_path_buf(),
        });
    }
    let link = home?.join(".local").join("bin").join("keitora");
    // A link (or file) that already resolves belongs to whoever made it.
    (!link.exists()).then(|| CliNotice::OfferLink {
        src: src.to_path_buf(),
        link,
    })
}

/// [`decide`] for this app: its own shipped CLI (none in a dev or translocated build), and
/// the `PATH` and the user's home the Run settings `settings` give. The app asks only when
/// the settings turn the notice on ([`keitora_core::run::Homes::cli_notice`]).
pub fn for_this_app(settings: &keitora_core::run::RunSettings) -> Option<CliNotice> {
    let bundled = crate::hooks::shipped_cli();
    decide(
        cfg!(windows),
        bundled.as_deref(),
        settings.spawn_env.path(),
        settings.homes.as_ref().map(|h| h.user.home.as_path()),
    )
}

/// The toast's text and its action's label.
pub fn toast_text(notice: &CliNotice) -> (String, Option<&'static str>) {
    match notice {
        CliNotice::AddToPath { dir } => (
            format!(
                "Session hooks use the keitora CLI in {}. Add that folder to PATH to run \
                 it as `keitora-cli` in a terminal.",
                dir.display()
            ),
            None,
        ),
        CliNotice::OfferLink { link, .. } => (
            format!(
                "`keitora` isn't on PATH. Link {} to the CLI shipped with {}?",
                link.display(),
                keitora_surfaces::brand::APP_NAME
            ),
            Some("Link"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::create_dir_all(dir).unwrap();
        keitora_core::hooks::claude::write_executable(&p, "#!/bin/sh\n");
        p
    }

    #[test]
    fn a_dev_build_or_a_cli_on_path_says_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = exe(&tmp.path().join("app"), "keitora-cli.exe");
        assert_eq!(decide(true, None, None, None), None);
        assert_eq!(
            decide(true, Some(&tmp.path().join("missing")), None, None),
            None
        );
        let bin = tmp.path().join("bin");
        exe(&bin, "keitora.exe");
        exe(&bin, "keitora");
        let path = std::env::join_paths([tmp.path().join("other"), bin]).unwrap();
        assert_eq!(decide(true, Some(&cli), Some(&path), None), None);
        assert_eq!(
            decide(false, Some(&cli), Some(&path), Some(tmp.path())),
            None
        );
    }

    #[test]
    fn windows_names_the_folder_and_copies_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Keitora");
        let cli = exe(&app, "keitora-cli.exe");
        let path = std::env::join_paths([tmp.path().join("elsewhere")]).unwrap();
        assert_eq!(
            decide(true, Some(&cli), Some(&path), Some(tmp.path())),
            Some(CliNotice::AddToPath { dir: app.clone() })
        );
        let (text, action) = toast_text(&CliNotice::AddToPath { dir: app.clone() });
        assert!(
            text.contains("Keitora") && text.contains("`keitora-cli`"),
            "{text}"
        );
        // Once the user has added the folder, the toast stops coming back.
        let added = std::env::join_paths([app]).unwrap();
        assert_eq!(decide(true, Some(&cli), Some(&added), None), None);
        assert_eq!(action, None, "an informational toast");
    }

    #[test]
    fn elsewhere_offers_a_link_only_where_none_resolves() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = exe(&tmp.path().join("app"), "keitora-cli");
        let home = tmp.path().join("home");
        let link = home.join(".local").join("bin").join("keitora");
        assert_eq!(
            decide(false, Some(&cli), None, Some(&home)),
            Some(CliNotice::OfferLink {
                src: cli.clone(),
                link: link.clone()
            })
        );
        // Something already there (another app's link, the user's file): left alone.
        exe(link.parent().unwrap(), "keitora");
        assert_eq!(decide(false, Some(&cli), None, Some(&home)), None);
        #[cfg(unix)]
        {
            // A link that works is left alone; once the app moved away, it is offered again.
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&cli, &link).unwrap();
            assert_eq!(decide(false, Some(&cli), None, Some(&home)), None);
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(tmp.path().join("old-app/keitora-cli"), &link).unwrap();
            assert_eq!(
                decide(false, Some(&cli), None, Some(&home)),
                Some(CliNotice::OfferLink {
                    src: cli.clone(),
                    link: link.clone()
                })
            );
        }
        let (_, action) = toast_text(&CliNotice::OfferLink { src: cli, link });
        assert_eq!(action, Some("Link"));
    }
}
