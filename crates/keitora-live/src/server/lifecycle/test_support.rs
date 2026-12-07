//! Test data the Windows and the Mac lifecycle tests share: the builds and the launch records
//! they write. Each platform's fakes and processes stay in its own tests.

use crate::server::isolation::ProcessId;
use crate::server::launch_record::{self, Launch};

/// The bundled build's fingerprint, another build's, and the version both builds report.
pub(crate) const FP: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
pub(crate) const OTHER_FP: &str =
    "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
pub(crate) const BUILD: &str = "0.9.5-keitora.0123456789ab";

/// The record of a launch of the process `id` with `fingerprint` and `inputs`.
pub(crate) fn launch_text(
    id: ProcessId,
    fingerprint: Option<&str>,
    inputs: Option<String>,
) -> String {
    launch_record::text(&Launch {
        id,
        fingerprint: fingerprint.map(Into::into),
        inputs,
    })
}

/// Where `what` is in `log`; panics, showing the log, when it isn't there.
pub(crate) fn position(log: &[String], what: &str) -> usize {
    log.iter()
        .position(|l| l == what)
        .unwrap_or_else(|| panic!("{what}: {log:?}"))
}
