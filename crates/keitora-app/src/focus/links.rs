//! Opening a terminal link from a pane, through the run's opener.
//!
//! The run picks its opener once (`boot::link_opener`, from its terminals and its
//! scenario): [`LinkOpeners::kind`] is [`OpenerKind::Recording`] unless the terminals
//! are real and the run (the app's own, or a scripted run that asks) opens links. A
//! recording run sends every request to the shared [`RecordingOpener`] and opens nothing.
//!
//! A click goes through `activate_terminal_link` with a [`PaneLinkOpener`]: web
//! links pass their normalised http(s) URL; file links pass the file validation
//! against the pane's own cwd (a typed `Unavailable` error lets the fallbacks try
//! the link's other readings), and are refused outright on a pane with no real cwd
//! (the mock's paths are fake). The validated path is canonical; on Windows its
//! verbatim `\\?\` prefix is dropped before it is recorded or opened. A real run's
//! requests are only collected here; the pane hands them to the platform afterwards
//! ([`Request`]).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use keitora_term::links::{OpenError, Opener, RecordingOpener};
use keitora_terminal::file_validation::validate_target;
use keitora_terminal::opener::OpenerKind;

/// The run's link opener, shared by every pane.
#[derive(Clone, Debug)]
pub struct LinkOpeners {
    pub kind: OpenerKind,
    pub recording: Arc<RecordingOpener>,
}

impl LinkOpeners {
    /// An opener that only records (tests, screenshots, every automated run).
    pub fn recording() -> Self {
        Self {
            kind: OpenerKind::Recording,
            recording: Arc::new(RecordingOpener::new()),
        }
    }

    /// The opener the run picked; it records unless `kind` is real.
    pub fn for_kind(kind: OpenerKind) -> Self {
        Self {
            kind,
            ..Self::recording()
        }
    }
}

/// What a real run asks the platform to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Url(String),
    File(PathBuf),
}

/// The refusal for a file link on a pane whose paths are not real.
pub const NO_CWD: &str = "File links only open in panes with a real working directory.";

/// One click's opener: validates, then records or collects.
pub struct PaneLinkOpener<'a> {
    openers: &'a LinkOpeners,
    cwd: Option<&'a Path>,
    requests: RefCell<Vec<Request>>,
}

impl<'a> PaneLinkOpener<'a> {
    pub fn new(openers: &'a LinkOpeners, cwd: Option<&'a Path>) -> Self {
        Self {
            openers,
            cwd,
            requests: RefCell::default(),
        }
    }

    /// The requests a real run collected, for the platform.
    pub fn take(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.borrow_mut())
    }
}

impl Opener for PaneLinkOpener<'_> {
    fn open_url(&self, url: &str) -> Result<(), OpenError> {
        match self.openers.kind {
            OpenerKind::Recording => self.openers.recording.open_url(url),
            OpenerKind::Real => {
                self.requests
                    .borrow_mut()
                    .push(Request::Url(url.to_string()));
                Ok(())
            }
        }
    }

    fn open_file(&self, path: &str) -> Result<(), OpenError> {
        let Some(cwd) = self.cwd else {
            return Err(OpenError::Refused(NO_CWD.into()));
        };
        let target = validate_target(cwd, path)?;
        // Canonical paths are verbatim on Windows (`\\?\C:\…`): not every handler
        // takes one, and none needs it.
        let target = dunce::simplified(&target).to_path_buf();
        match self.openers.kind {
            OpenerKind::Recording => self.openers.recording.open_file(&target.to_string_lossy()),
            OpenerKind::Real => {
                self.requests.borrow_mut().push(Request::File(target));
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state_file::tests::TempDir;
    use keitora_term::links::Opened;
    use keitora_term::links::{activate_terminal_link, LinkReading};

    #[test]
    fn a_recording_run_records_the_normalised_url_and_collects_nothing() {
        let o = LinkOpeners::recording();
        let p = PaneLinkOpener::new(&o, None);
        activate_terminal_link("HTTPS://Example.com/a b", false, &[], &p).unwrap_err();
        activate_terminal_link("https://example.com/docs", false, &[], &p).unwrap();
        assert_eq!(
            o.recording.calls(),
            vec![Opened::Url("https://example.com/docs".into())]
        );
        assert!(p.take().is_empty());
    }

    #[test]
    fn a_file_link_without_a_real_cwd_is_refused_before_any_opener() {
        let o = LinkOpeners::recording();
        let p = PaneLinkOpener::new(&o, None);
        let err = activate_terminal_link("src/main.rs:3", false, &[], &p).unwrap_err();
        assert!(err.contains(NO_CWD), "{err}");
        assert!(o.recording.calls().is_empty());
    }

    #[test]
    fn a_file_link_resolves_against_the_cwd_and_falls_back_when_unavailable() {
        let dir = TempDir::new("links");
        std::fs::create_dir_all(dir.0.join("src")).unwrap();
        std::fs::write(dir.0.join("src").join("lib.rs"), "fn main() {}\n").unwrap();
        let o = LinkOpeners::recording();
        let p = PaneLinkOpener::new(&o, Some(&dir.0));
        activate_terminal_link("src/lib.rs:2:1", false, &[], &p).unwrap();
        let want = canonical(&dir.0.join("src").join("lib.rs"));
        assert_eq!(
            o.recording.calls(),
            vec![Opened::File(want.to_string_lossy().into_owned())]
        );
        // A missing reading is unavailable, so the fallback reading opens.
        let fallbacks = [LinkReading {
            text: "src/lib.rs".into(),
            delimited: false,
        }];
        activate_terminal_link("src/lib.rs.missing", false, &fallbacks, &p).unwrap();
        assert_eq!(o.recording.calls().len(), 2);
        // A refusal (an executable) stops there.
        std::fs::write(dir.0.join("run.exe"), b"MZ").unwrap();
        assert!(activate_terminal_link("run.exe", false, &[], &p).is_err());
        assert_eq!(o.recording.calls().len(), 2);
    }

    #[test]
    fn a_real_run_collects_requests_for_the_platform_and_records_nothing() {
        let dir = TempDir::new("links-real");
        std::fs::write(dir.0.join("notes.txt"), "hi").unwrap();
        let o = LinkOpeners::for_kind(OpenerKind::Real);
        let p = PaneLinkOpener::new(&o, Some(&dir.0));
        activate_terminal_link("https://example.com/", false, &[], &p).unwrap();
        activate_terminal_link("notes.txt", false, &[], &p).unwrap();
        assert_eq!(
            p.take(),
            vec![
                Request::Url("https://example.com/".into()),
                Request::File(canonical(&dir.0.join("notes.txt"))),
            ]
        );
        assert!(o.recording.calls().is_empty());
    }

    /// `path` canonical, as a file link records or opens it.
    fn canonical(path: &Path) -> PathBuf {
        dunce::canonicalize(path).unwrap()
    }

    #[test]
    fn a_file_link_never_carries_the_verbatim_prefix() {
        let dir = TempDir::new("links-verbatim");
        std::fs::write(dir.0.join("notes.txt"), "hi").unwrap();
        let recording = LinkOpeners::recording();
        let p = PaneLinkOpener::new(&recording, Some(&dir.0));
        activate_terminal_link("notes.txt", false, &[], &p).unwrap();
        let real = LinkOpeners::for_kind(OpenerKind::Real);
        let q = PaneLinkOpener::new(&real, Some(&dir.0));
        activate_terminal_link("notes.txt", false, &[], &q).unwrap();
        let Ok([Opened::File(recorded)]) = <[Opened; 1]>::try_from(recording.recording.calls())
        else {
            panic!("one file recorded");
        };
        let Ok([Request::File(opened)]) = <[Request; 1]>::try_from(q.take()) else {
            panic!("one file collected");
        };
        for path in [recorded, opened.to_string_lossy().into_owned()] {
            assert!(!path.starts_with(r"\\?\"), "{path}");
            assert!(Path::new(&path).is_absolute(), "{path}");
            assert!(path.ends_with("notes.txt"), "{path}");
        }
    }
}
