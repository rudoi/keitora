//! The deps controller's calls as intents: [`run`] is the one place a deps action
//! becomes a Surface call, and [`settle`] says, as plain code, what each answer asks of
//! the controller: a snapshot to write back into the store, the doctor rows, the toasts,
//! or text for the clipboard. The controller keeps its own dialog state (the rows it
//! shows, `checking`, `forced`, `hidden`).

use futures::future::BoxFuture;
use futures::FutureExt;
use keitora_surfaces::{BackendError, DepsStatus, DepsTier, DoctorRow, Settings};

use crate::intent::Notice;
use crate::toast::Toast;

/// Copy details' success toast.
pub const DETAILS_COPIED: &str = "Details copied";
/// The failure toasts' prefixes, one per call that says why it failed.
pub const INSTALL_FAILED: &str = "Could not start the install";
pub const RECHECK_FAILED: &str = "Re-check failed";
pub const CLEAR_PIN_FAILED: &str = "Could not clear the herdr path";
pub const PIN_FAILED: &str = "Could not use that herdr";
pub const DETAILS_FAILED: &str = "Could not copy details";

/// Something the deps controller asks the backend to do.
#[derive(Clone, Debug, PartialEq)]
pub enum DepsIntent {
    /// Read the doctor rows.
    Doctor,
    /// Start an install whose questions are answered.
    Install {
        tier: Option<DepsTier>,
        confirm_overwrite: bool,
    },
    /// `Re-check`; `quiet` (the dialog's) drops a failure.
    Recheck { quiet: bool },
    /// Pin the herdr program at `path`, or clear the pin (`None`: use discovery).
    SetHerdrBin { path: Option<String> },
    /// `Copy details`: the backend's report.
    Details,
    /// The upgrade prompt was put off.
    SnoozeUpgrade,
}

/// A deps intent's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum DepsDone {
    Rows(Result<Vec<DoctorRow>, BackendError>),
    Status(Result<Box<DepsStatus>, BackendError>),
    Text(Result<String, BackendError>),
    Unit(Result<(), BackendError>),
}

/// What a settled deps intent asks of the controller.
#[derive(Debug, Default, PartialEq)]
pub struct DepsFolded {
    /// A snapshot the call returned: into the store, which tells every reader.
    pub write_back: Option<DepsStatus>,
    /// The doctor rows to show.
    pub rows: Option<Vec<DoctorRow>>,
    pub notices: Vec<Notice>,
    /// Text for the clipboard.
    pub clipboard: Option<String>,
}

/// Run `intent`'s call on `s`.
pub fn run(s: &dyn Settings, intent: &DepsIntent) -> BoxFuture<'static, DepsDone> {
    let status = |r: Result<DepsStatus, BackendError>| DepsDone::Status(r.map(Box::new));
    match intent {
        DepsIntent::Doctor => s.deps_doctor().map(DepsDone::Rows).boxed(),
        DepsIntent::Install {
            tier,
            confirm_overwrite,
        } => s
            .deps_install(*tier, *confirm_overwrite)
            .map(DepsDone::Unit)
            .boxed(),
        DepsIntent::Recheck { .. } => s.deps_recheck().map(status).boxed(),
        DepsIntent::SetHerdrBin { path } => s.deps_set_herdr_bin(path.clone()).map(status).boxed(),
        DepsIntent::Details => s.deps_details().map(DepsDone::Text).boxed(),
        DepsIntent::SnoozeUpgrade => s.deps_snooze_upgrade().map(DepsDone::Unit).boxed(),
    }
}

/// Fold `done`, the answer to `intent`.
pub fn settle(intent: &DepsIntent, done: DepsDone) -> DepsFolded {
    let mut f = DepsFolded::default();
    let prefix = match intent {
        DepsIntent::Install { .. } => Some(INSTALL_FAILED),
        DepsIntent::Recheck { quiet: false } => Some(RECHECK_FAILED),
        DepsIntent::SetHerdrBin { path: None } => Some(CLEAR_PIN_FAILED),
        DepsIntent::SetHerdrBin { path: Some(_) } => Some(PIN_FAILED),
        DepsIntent::Details => Some(DETAILS_FAILED),
        // A quiet re-check, a doctor read and a snooze fail silently.
        DepsIntent::Recheck { quiet: true } | DepsIntent::Doctor | DepsIntent::SnoozeUpgrade => {
            None
        }
    };
    let error = match done {
        DepsDone::Rows(Ok(rows)) => {
            f.rows = Some(rows);
            None
        }
        DepsDone::Status(Ok(s)) => {
            f.write_back = Some(*s);
            None
        }
        DepsDone::Text(Ok(text)) => {
            f.clipboard = Some(text);
            f.notices
                .push(Notice::Toast(Toast::success(DETAILS_COPIED)));
            None
        }
        DepsDone::Unit(Ok(())) => None,
        DepsDone::Rows(Err(e))
        | DepsDone::Status(Err(e))
        | DepsDone::Text(Err(e))
        | DepsDone::Unit(Err(e)) => Some(e),
    };
    if let (Some(e), Some(prefix)) = (error, prefix) {
        f.notices.push(Notice::failure(Some(prefix), &e));
    }
    f
}

#[cfg(test)]
#[path = "deps_intents_tests.rs"]
mod tests;
