//! The per-OS backends, behind one trait: containment (set up before any worker starts) and
//! how a churn child is started; and a folder's free space, which sysinfo reads on every OS.

use std::path::Path;
use std::process::Command;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// What every OS provides.
pub trait Backend: Sized {
    /// Contain this process and everything it starts, so nothing outlives it: a Job object
    /// with kill-on-close on Windows, its own process group elsewhere. An error means the
    /// load must not start.
    fn contain() -> std::io::Result<Self>;

    /// Prepare a churn child's command (Linux: the parent-death signal).
    fn configure_child(cmd: &mut Command);
}

#[cfg(unix)]
pub use unix::Unix as Os;
#[cfg(windows)]
pub use windows::Windows as Os;

/// The bytes free to this user on the volume holding the existing folder `dir`: the
/// available space of the longest mount point that prefixes it. `None` when `dir` can't
/// be resolved or no listed volume holds it.
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let want = mount_key(&std::fs::canonicalize(dir).ok()?);
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .filter(|d| holds(&mount_key(d.mount_point()), &want))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(sysinfo::Disk::available_space)
}

/// `p` as a comparable key: forward slashes, no verbatim `//?/` prefix, no trailing slash,
/// and case-folded on Windows.
fn mount_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s).trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// Whether the mount keyed `mount` holds the path keyed `path`.
fn holds(mount: &str, path: &str) -> bool {
    path == mount || path.starts_with(&format!("{mount}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mount_holds_itself_and_paths_under_it_only() {
        assert!(holds("", "/home/me"), "the root holds everything");
        assert!(holds("/data", "/data"));
        assert!(holds("/data", "/data/scratch"));
        assert!(!holds("/data", "/database"));
    }

    #[test]
    fn mount_keys_drop_the_verbatim_prefix_and_trailing_slash() {
        assert_eq!(mount_key(Path::new("/")), "");
        assert_eq!(mount_key(Path::new("/data/")), "/data");
        if cfg!(windows) {
            assert_eq!(mount_key(Path::new(r"\\?\D:\Scratch\a")), "d:/scratch/a");
            assert_eq!(mount_key(Path::new("D:\\")), "d:");
        }
    }

    #[test]
    fn the_temp_folder_has_free_space() {
        assert!(free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
    }
}
