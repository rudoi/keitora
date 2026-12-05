//! The perf runs' measurement core, shared by the app's typing probe, the harness's runners
//! and the perf runner: the typing latency run's state machine with per-hop statistics and
//! the high-resolution key injector (ported from the spike so the focus view's numbers
//! compare with its baseline), the scrubbed results writer, and the folder the perf runs'
//! private homes live in.

pub mod inject;
pub mod scrub;
pub mod typing;

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder under `%TEMP%` every isolated home lives in, one `<run>` each.
pub const PERF_DIR: &str = "keitora-perf";

/// The fork's server image.
pub use keitora_live::server::isolation::FORK_IMAGE;

/// The pinned keitora-herdr build `scripts/herdr-fork-build.py` writes (with its `conpty/`
/// folder beside the binary), the same binary the installer ships: the default private
/// server of the harness's isolated runs and of the perf runner's `--live scale-home`.
/// `<repo>/target/keitora-herdr/<build id>/sidecar/herdr/<keitora-herdr[.exe]>`, the build id
/// from the pin this repo compiles in.
pub fn sidecar_fork_bin() -> PathBuf {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."));
    sidecar_fork_bin_in(repo, keitora_core::herdr_bundle::expected().build_id())
}

/// [`sidecar_fork_bin`] under the repo root `repo` for the build `build_id`.
fn sidecar_fork_bin_in(repo: &Path, build_id: &str) -> PathBuf {
    repo.join("target")
        .join("keitora-herdr")
        .join(build_id)
        .join("sidecar")
        .join(keitora_core::herdr_bundle::BUNDLED_DIR)
        .join(keitora_core::herdr_bundle::BUNDLED_EXE_NAME)
}

/// What a missing default fork binary says: where it was looked for and how to build it.
pub fn missing_fork_bin(path: &Path) -> String {
    format!(
        "no pinned keitora-herdr at {}: run python scripts/herdr-fork-build.py",
        path.display()
    )
}

/// The fork binary a run starts: `flag` (`--herdr-patched-bin`) as given, unchecked (the
/// caller reports a flagged path that is not there), else the pinned sidecar build
/// ([`sidecar_fork_bin`]), which must be a file (`is_file`, faked in tests): a miss is
/// [`missing_fork_bin`].
pub fn pick_fork_bin(
    flag: Option<&Path>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    match flag {
        Some(f) => Ok(f.to_path_buf()),
        None => {
            let bin = sidecar_fork_bin();
            if is_file(&bin) {
                Ok(bin)
            } else {
                Err(missing_fork_bin(&bin))
            }
        }
    }
}

/// The ending of a run's copy of the private server's own trace, beside its report.
pub const FORK_TRACE_SUFFIX: &str = ".fork-trace.txt";

/// Where a run whose report goes to `report` keeps its copy of the fork's trace:
/// `<report stem>.fork-trace.txt` in the report's folder.
pub fn fork_trace_path(report: &Path) -> PathBuf {
    let stem = report.file_stem().unwrap_or_default().to_string_lossy();
    report.with_file_name(format!("{stem}{FORK_TRACE_SUFFIX}"))
}

/// Whether `path` is a run's copy of the fork's trace ([`fork_trace_path`]).
pub fn is_fork_trace(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(FORK_TRACE_SUFFIX))
}

/// Copy the trace the private server wrote at `trace` next to the run's report
/// ([`fork_trace_path`]), before the server's home is left behind. `Ok(None)` when the server
/// wrote none (no trace was asked for); the copy's path otherwise.
pub fn copy_fork_trace(trace: &Path, report: &Path) -> Result<Option<PathBuf>, String> {
    if !trace.is_file() {
        return Ok(None);
    }
    let dest = fork_trace_path(report);
    std::fs::copy(trace, &dest)
        .map(|_| Some(dest))
        .map_err(|e| format!("can't copy the fork trace: {e}"))
}

/// `d` in milliseconds.
pub fn duration_ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// `ms` rounded to `decimals` places, for a report.
pub fn round_ms(ms: f64, decimals: u32) -> f64 {
    let scale = 10f64.powi(i32::try_from(decimals).unwrap_or(9).min(9));
    (ms * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_fork_bin_is_the_pinned_sidecar() {
        let bin = sidecar_fork_bin();
        let id = keitora_core::herdr_bundle::expected().build_id();
        assert_eq!(id.len(), 12);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()), "{id}");
        let tail = Path::new("target")
            .join("keitora-herdr")
            .join(id)
            .join("sidecar")
            .join("herdr")
            .join(keitora_core::herdr_bundle::BUNDLED_EXE_NAME);
        assert!(bin.ends_with(&tail), "{}", bin.display());
        // The repo root: the folder holding this crate's `tools/`.
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap();
        assert_eq!(bin, repo.join(tail));
        assert!(!bin.to_string_lossy().contains("keitora-gpui-poc"));
    }

    #[test]
    fn a_missing_default_names_the_build_script() {
        let bin = sidecar_fork_bin_in(Path::new("/u/me/oss/keitora"), "0123456789ab");
        let e = missing_fork_bin(&bin);
        assert!(e.starts_with("no pinned keitora-herdr at "), "{e}");
        assert!(e.contains(&bin.display().to_string()), "{e}");
        assert!(
            e.ends_with(": run python scripts/herdr-fork-build.py"),
            "{e}"
        );
    }

    #[test]
    fn a_flag_is_taken_as_given_and_the_default_must_be_there() {
        let none = |_: &Path| false;
        let flag = Path::new("D:/scratch/h/keitora-herdr.exe");
        assert_eq!(pick_fork_bin(Some(flag), &none).unwrap(), flag);
        assert_eq!(
            pick_fork_bin(None, &none).unwrap_err(),
            missing_fork_bin(&sidecar_fork_bin())
        );
        let all = |_: &Path| true;
        assert_eq!(pick_fork_bin(None, &all).unwrap(), sidecar_fork_bin());
    }

    #[test]
    fn the_fork_trace_lands_beside_the_report_under_its_stem() {
        let report = Path::new("D:/scratch/out/focus-typing-isolated-redraw-loaded/r0.json");
        let dest = fork_trace_path(report);
        assert_eq!(
            dest,
            Path::new("D:/scratch/out/focus-typing-isolated-redraw-loaded/r0.fork-trace.txt")
        );
        assert!(is_fork_trace(&dest));
        assert!(!is_fork_trace(report));
        assert!(!is_fork_trace(Path::new("r0.log")));
        assert!(!is_fork_trace(Path::new("perf-trace.txt")));
        // A report without an extension keeps its whole name as the stem.
        assert_eq!(
            fork_trace_path(Path::new("out/report")),
            Path::new("out/report.fork-trace.txt")
        );
    }

    #[test]
    fn copy_fork_trace_copies_only_a_trace_the_server_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let out = dir.path().join("out");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let trace = home.join("perf-trace.txt");
        let report = out.join("r1.json");

        // No trace asked for: nothing written, not an error.
        assert_eq!(copy_fork_trace(&trace, &report), Ok(None));
        assert!(!fork_trace_path(&report).exists());

        std::fs::write(
            &trace,
            "freq 10000000
input 12 c1 0
",
        )
        .unwrap();
        let copied = copy_fork_trace(&trace, &report).unwrap();
        assert_eq!(copied, Some(out.join("r1.fork-trace.txt")));
        assert_eq!(
            std::fs::read_to_string(out.join("r1.fork-trace.txt")).unwrap(),
            "freq 10000000
input 12 c1 0
"
        );
        assert!(trace.is_file(), "the original stays in the home");

        // A report folder that does not exist: an error to log, never a panic.
        let gone = dir.path().join("missing").join("r2.json");
        assert!(copy_fork_trace(&trace, &gone).is_err());
    }

    #[test]
    fn milliseconds_and_their_rounding() {
        assert_eq!(duration_ms(Duration::from_micros(1500)), 1.5);
        assert_eq!(round_ms(1.23456, 2), 1.23);
        assert_eq!(round_ms(1.23456, 3), 1.235);
        assert_eq!(round_ms(7.5, 0), 8.0);
        assert_eq!(
            round_ms(duration_ms(Duration::from_nanos(1_234_567)), 3),
            1.235
        );
    }
}
