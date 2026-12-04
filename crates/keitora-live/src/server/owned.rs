//! What this crate may ask herdr, and about which panes.
//!
//! Two checks guard every call to the live server:
//! - **Shape.** The argv must be one of a short list of exact shapes
//!   ([`classify`]). Anything else, including a known command with an extra or
//!   missing word, is refused before a process is built.
//! - **Ownership.** A shape that names a pane or a terminal is allowed only for
//!   one this process created ([`OwnedPanes`]). The set is filled from the
//!   ledger's `Created` record of a create this run made, nothing else.
//!
//! The one exception is the sweep: a leftover pane from a dead run is granted
//! for `pane close` only, after the ledger and the live listing agree it is a
//! Scratch pane under the scratch root.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::server::herdr::HerdrError;
use crate::server::scratch::{granted_under, LedgerEntry};

/// `pane read --source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadSource {
    /// The visible screen.
    Visible,
    /// Recent history.
    Recent,
}

impl ReadSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ReadSource::Visible => "visible",
            ReadSource::Recent => "recent",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "visible" => Some(ReadSource::Visible),
            "recent" => Some(ReadSource::Recent),
            _ => None,
        }
    }
}

/// `pane read --format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFormat {
    Ansi,
    Text,
}

impl ReadFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            ReadFormat::Ansi => "ansi",
            ReadFormat::Text => "text",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "ansi" => Some(ReadFormat::Ansi),
            "text" => Some(ReadFormat::Text),
            _ => None,
        }
    }
}

/// One allowed herdr call, as [`classify`] reads an argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HerdrCall<'a> {
    /// `status server --json`
    StatusServer,
    /// `workspace create --cwd <p>`
    WorkspaceCreate { cwd: &'a str },
    /// `pane list`
    PaneList,
    /// `pane close <pane>`
    PaneClose { pane: &'a str },
    /// `pane read <pane> --source visible|recent --format ansi|text [--lines N]`
    PaneRead {
        pane: &'a str,
        source: ReadSource,
        format: ReadFormat,
        lines: Option<u32>,
    },
    /// `pane get <pane>`
    PaneGet { pane: &'a str },
    /// `terminal session control <terminal> --takeover --cols C --rows R`
    Control {
        terminal: &'a str,
        cols: u16,
        rows: u16,
    },
    /// `--help`
    Help,
}

fn refused(why: impl Into<String>) -> HerdrError {
    HerdrError::Refused(why.into())
}

/// An id or path argument: non-empty, and not something that reads as a flag.
fn value(s: &str) -> Option<&str> {
    (!s.is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control)).then_some(s)
}

/// A positive decimal count, digits only (no sign, no spaces).
fn count<T: std::str::FromStr + PartialEq + Default>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|n: &T| *n != T::default())
}

/// The call an argv is, when it is one of the exact allowed shapes.
pub fn classify<'a>(args: &[&'a str]) -> Result<HerdrCall<'a>, HerdrError> {
    let call = match *args {
        ["status", "server", "--json"] => Some(HerdrCall::StatusServer),
        ["workspace", "create", "--cwd", cwd] => {
            value(cwd).map(|cwd| HerdrCall::WorkspaceCreate { cwd })
        }
        ["pane", "list"] => Some(HerdrCall::PaneList),
        ["pane", "close", pane] => value(pane).map(|pane| HerdrCall::PaneClose { pane }),
        ["pane", "get", pane] => value(pane).map(|pane| HerdrCall::PaneGet { pane }),
        ["pane", "read", pane, "--source", source, "--format", format, ref rest @ ..] => {
            let lines = match *rest {
                [] => Some(None),
                ["--lines", n] => count::<u32>(n).map(Some),
                _ => None,
            };
            match (
                value(pane),
                ReadSource::parse(source),
                ReadFormat::parse(format),
                lines,
            ) {
                (Some(pane), Some(source), Some(format), Some(lines)) => {
                    Some(HerdrCall::PaneRead {
                        pane,
                        source,
                        format,
                        lines,
                    })
                }
                _ => None,
            }
        }
        ["terminal", "session", "control", terminal, "--takeover", "--cols", cols, "--rows", rows] => {
            match (value(terminal), count::<u16>(cols), count::<u16>(rows)) {
                (Some(terminal), Some(cols), Some(rows)) => Some(HerdrCall::Control {
                    terminal,
                    cols,
                    rows,
                }),
                _ => None,
            }
        }
        ["--help"] => Some(HerdrCall::Help),
        _ => None,
    };
    call.ok_or_else(|| refused(format!("`{}` is not an allowed call", args.join(" "))))
}

/// [`classify`] over OS strings; a non-UTF-8 word is refused.
pub fn classify_os<S: AsRef<OsStr>>(args: &[S]) -> Result<(), HerdrError> {
    let words: Vec<&str> = args
        .iter()
        .map(|a| {
            a.as_ref()
                .to_str()
                .ok_or_else(|| refused("a non-UTF-8 argument"))
        })
        .collect::<Result<_, _>>()?;
    classify(&words).map(|_| ())
}

#[derive(Debug, Default)]
struct Inner {
    /// pane id → terminal id, for panes this run created and has not closed.
    panes: HashMap<String, String>,
    /// Leftover panes the sweep may close (and nothing else).
    sweep: HashSet<String>,
    /// When set, `workspace create` must use a cwd under it.
    create_root: Option<PathBuf>,
}

/// The panes this process created, shared by every handle to it. Every call
/// that names a pane or terminal checks here first ([`OwnedPanes::check`]).
#[derive(Debug, Clone, Default)]
pub struct OwnedPanes(Arc<Mutex<Inner>>);

impl OwnedPanes {
    /// An empty set: only id-free calls pass until a create is admitted.
    pub fn new() -> Self {
        Self::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    /// Require every `workspace create` cwd to lie under `root`.
    pub(crate) fn set_create_root(&self, root: PathBuf) {
        self.with(|i| i.create_root = Some(root));
    }

    /// Admit the pane a `Created` ledger record names, when that record is this
    /// run's. Anything else is ignored. Returns whether it was admitted.
    pub(crate) fn admit(&self, entry: &LedgerEntry, run_id: &str) -> bool {
        match entry {
            LedgerEntry::Created {
                run,
                pane_id,
                terminal_id,
                ..
            } if run == run_id => {
                self.with(|i| i.panes.insert(pane_id.clone(), terminal_id.clone()));
                true
            }
            _ => false,
        }
    }

    /// Admit a pane this process just created on a server it owns, by its ids.
    pub(crate) fn admit_pair(&self, pane_id: &str, terminal_id: &str) {
        self.with(|i| i.panes.insert(pane_id.to_string(), terminal_id.to_string()));
    }

    /// Forget every pane: the server that held them is gone.
    pub(crate) fn clear_panes(&self) {
        self.with(|i| {
            i.panes.clear();
            i.sweep.clear();
        });
    }

    /// Grant `pane close` (only) for a leftover the sweep matched.
    pub(crate) fn grant_sweep(&self, pane_id: &str) {
        self.with(|i| i.sweep.insert(pane_id.to_string()));
    }

    /// Forget a pane once it is closed: herdr may hand its id out again.
    pub(crate) fn release(&self, pane_id: &str) {
        self.with(|i| {
            i.panes.remove(pane_id);
            i.sweep.remove(pane_id);
        });
    }

    /// Whether this run created `pane_id` and has not closed it.
    pub fn owns_pane(&self, pane_id: &str) -> bool {
        self.with(|i| i.panes.contains_key(pane_id))
    }

    /// Whether `terminal_id` belongs to a pane this run owns.
    pub fn owns_terminal(&self, terminal_id: &str) -> bool {
        self.with(|i| i.panes.values().any(|t| t == terminal_id))
    }

    /// How many panes this run owns.
    pub fn len(&self) -> usize {
        self.with(|i| i.panes.len())
    }

    /// Whether this run owns no pane.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Classify `args` and check that any pane or terminal id in it is ours.
    pub fn check<'a>(&self, args: &[&'a str]) -> Result<HerdrCall<'a>, HerdrError> {
        let call = classify(args)?;
        let foreign = |what: &str, id: &str| refused(format!("{what} `{id}` is not ours"));
        self.with(|i| match &call {
            HerdrCall::PaneClose { pane } => {
                if i.panes.contains_key(*pane) || i.sweep.contains(*pane) {
                    Ok(())
                } else {
                    Err(foreign("pane", pane))
                }
            }
            HerdrCall::PaneRead { pane, .. } | HerdrCall::PaneGet { pane } => {
                if i.panes.contains_key(*pane) {
                    Ok(())
                } else {
                    Err(foreign("pane", pane))
                }
            }
            HerdrCall::Control { terminal, .. } => {
                if i.panes.values().any(|t| t == terminal) {
                    Ok(())
                } else {
                    Err(foreign("terminal", terminal))
                }
            }
            HerdrCall::WorkspaceCreate { cwd } => match &i.create_root {
                Some(root) if !granted_under(cwd, &root.to_string_lossy()) => {
                    Err(refused(format!("cwd `{cwd}` is outside the scratch root")))
                }
                _ => Ok(()),
            },
            HerdrCall::StatusServer | HerdrCall::PaneList | HerdrCall::Help => Ok(()),
        })?;
        Ok(call)
    }

    /// [`Self::check`] over owned strings.
    pub fn check_owned(&self, args: &[String]) -> Result<(), HerdrError> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        self.check(&words).map(|_| ())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An owned set holding `(pane id, terminal id)` pairs, admitted the way a
    /// create admits them.
    pub(crate) fn owned_with(pairs: &[(&str, &str)]) -> OwnedPanes {
        let owned = OwnedPanes::new();
        for (pane, terminal) in pairs {
            let entry = LedgerEntry::Created {
                run: "r".into(),
                n: 1,
                cwd: r"C:\t\1".into(),
                workspace_id: "w".into(),
                pane_id: (*pane).into(),
                terminal_id: (*terminal).into(),
            };
            assert!(owned.admit(&entry, "r"));
        }
        owned
    }

    fn owned() -> OwnedPanes {
        owned_with(&[("w1:p1", "term_1")])
    }

    fn ok(args: &[&str]) -> bool {
        owned().check(args).is_ok()
    }

    fn is_refused(args: &[&str]) -> bool {
        matches!(owned().check(args), Err(HerdrError::Refused(_)))
    }

    #[test]
    fn every_allowed_shape_passes() {
        let allowed: &[&[&str]] = &[
            &["status", "server", "--json"],
            &["workspace", "create", "--cwd", r"D:\scratch\1"],
            &["pane", "list"],
            &["pane", "close", "w1:p1"],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "text",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "recent", "--format", "ansi",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "recent", "--format", "text", "--lines",
                "20000",
            ],
            &["pane", "get", "w1:p1"],
            &[
                "terminal",
                "session",
                "control",
                "term_1",
                "--takeover",
                "--cols",
                "80",
                "--rows",
                "24",
            ],
            &["--help"],
        ];
        for args in allowed {
            assert!(ok(args), "{args:?}");
        }
        // Every call the crate itself builds passes too.
        let read = crate::server::herdr::pane_read_args(
            "w1:p1",
            ReadSource::Recent,
            ReadFormat::Text,
            Some(5),
        );
        assert!(owned().check_owned(&read).is_ok());
    }

    #[test]
    fn classify_reads_each_shape() {
        assert_eq!(
            classify(&[
                "pane", "read", "w1:p1", "--source", "recent", "--format", "text", "--lines", "7"
            ]),
            Ok(HerdrCall::PaneRead {
                pane: "w1:p1",
                source: ReadSource::Recent,
                format: ReadFormat::Text,
                lines: Some(7),
            })
        );
        assert_eq!(
            classify(&[
                "terminal",
                "session",
                "control",
                "t",
                "--takeover",
                "--cols",
                "1",
                "--rows",
                "65535"
            ]),
            Ok(HerdrCall::Control {
                terminal: "t",
                cols: 1,
                rows: 65535,
            })
        );
        assert_eq!(
            classify(&["workspace", "create", "--cwd", "c"]),
            Ok(HerdrCall::WorkspaceCreate { cwd: "c" })
        );
    }

    #[test]
    fn every_other_shape_is_refused() {
        let bad: &[&[&str]] = &[
            &[],
            &[""],
            // Server lifecycle, sessions, updates, remotes, clients.
            &["server"],
            &["server", "stop"],
            &["SERVER"],
            &["session", "list"],
            &["update"],
            &["client"],
            &["remote-attach", "x"],
            &["herdr", "pane", "list"],
            // Known commands, wrong shape.
            &["status"],
            &["status", "server"],
            &["status", "server", "--json", "--remote", "h"],
            &["STATUS", "server", "--json"],
            &["workspace", "list"],
            &["workspace", "close", "w1"],
            &["workspace", "create"],
            &["workspace", "create", "--cwd"],
            &["workspace", "create", "--cwd", ""],
            &["workspace", "create", "--cwd", "--session"],
            &["workspace", "create", "--cwd", "c", "--focus"],
            &["workspace", "--help"],
            &["pane", "list", "--session", "s"],
            &["pane", "list", "--session=s"],
            &["pane", "close"],
            &["pane", "close", "w1:p1", "w1:p2"],
            &["pane", "close", "--all"],
            &["pane", "rename", "w1:p1", "scratch"],
            &["pane", "send-text", "w1:p1", "x"],
            &["pane", "split", "w1:p1"],
            &["pane", "get"],
            &["pane", "get", "w1:p1", "--json"],
            &["pane", "read", "w1:p1"],
            &[
                "pane", "read", "w1:p1", "--source", "all", "--format", "ansi",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "html",
            ],
            &[
                "pane", "read", "w1:p1", "--format", "ansi", "--source", "visible",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--lines",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--lines", "0",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--lines", "-5",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--lines", "+5",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--lines", "5",
                "x",
            ],
            &[
                "pane", "read", "w1:p1", "--source", "visible", "--format", "ansi", "--follow",
            ],
            &["terminal", "session", "control", "term_1"],
            &[
                "terminal", "session", "control", "term_1", "--cols", "80", "--rows", "24",
            ],
            &[
                "terminal",
                "session",
                "control",
                "term_1",
                "--takeover",
                "--cols",
                "0",
                "--rows",
                "24",
            ],
            &[
                "terminal",
                "session",
                "control",
                "term_1",
                "--takeover",
                "--cols",
                "80",
                "--rows",
                "70000",
            ],
            &[
                "terminal",
                "session",
                "control",
                "term_1",
                "--takeover",
                "--rows",
                "24",
                "--cols",
                "80",
            ],
            &["terminal", "session", "attach", "term_1"],
            &[
                "terminal",
                "session",
                "control",
                "term_1",
                "--takeover",
                "--cols",
                "80",
                "--rows",
                "24",
                "--session",
                "s",
            ],
            &["--help", "--remote"],
            &["--version"],
        ];
        for args in bad {
            assert!(is_refused(args), "{args:?}");
        }
    }

    #[test]
    fn foreign_ids_are_refused_for_read_get_close_and_control() {
        let o = owned();
        let refused = |args: &[&str]| matches!(o.check(args), Err(HerdrError::Refused(_)));
        assert!(refused(&["pane", "close", "w2:p1"]));
        assert!(refused(&[
            "pane", "read", "w2:p1", "--source", "visible", "--format", "ansi"
        ]));
        assert!(refused(&["pane", "get", "w2:p1"]));
        assert!(refused(&[
            "terminal",
            "session",
            "control",
            "term_2",
            "--takeover",
            "--cols",
            "80",
            "--rows",
            "24"
        ]));
        // A terminal id is not a pane id, and the other way round.
        assert!(refused(&["pane", "get", "term_1"]));
        assert!(refused(&[
            "terminal",
            "session",
            "control",
            "w1:p1",
            "--takeover",
            "--cols",
            "80",
            "--rows",
            "24"
        ]));
        // Ids are compared exactly.
        assert!(refused(&["pane", "get", "W1:P1"]));
        assert!(refused(&["pane", "get", "w1:p10"]));
        // An empty set refuses every id.
        let empty = OwnedPanes::new();
        assert!(empty.check(&["pane", "get", "w1:p1"]).is_err());
        assert!(empty.check(&["pane", "list"]).is_ok());
        assert!(empty.is_empty());
    }

    #[test]
    fn only_this_runs_created_records_are_admitted() {
        let o = OwnedPanes::new();
        let created = |run: &str| LedgerEntry::Created {
            run: run.into(),
            n: 1,
            cwd: "c".into(),
            workspace_id: "w".into(),
            pane_id: "w5:p1".into(),
            terminal_id: "term_5".into(),
        };
        assert!(!o.admit(&created("other-run"), "r"));
        assert!(!o.admit(
            &LedgerEntry::Intent {
                run: "r".into(),
                n: 1,
                cwd: "c".into()
            },
            "r"
        ));
        assert!(!o.admit(
            &LedgerEntry::Closed {
                run: "r".into(),
                pane_id: "w5:p1".into(),
                cwd: "c".into()
            },
            "r"
        ));
        assert!(!o.owns_pane("w5:p1"));
        assert!(o.admit(&created("r"), "r"));
        assert!(o.owns_pane("w5:p1") && o.owns_terminal("term_5"));
        assert_eq!(o.len(), 1);
        // A clone shares the set.
        let c = o.clone();
        c.release("w5:p1");
        assert!(!o.owns_pane("w5:p1") && !o.owns_terminal("term_5"));
        assert!(o.check(&["pane", "close", "w5:p1"]).is_err());
    }

    #[test]
    fn a_sweep_grant_allows_close_and_nothing_else() {
        let o = OwnedPanes::new();
        o.grant_sweep("w9:p1");
        assert!(o.check(&["pane", "close", "w9:p1"]).is_ok());
        assert!(o.check(&["pane", "get", "w9:p1"]).is_err());
        assert!(o
            .check(&["pane", "read", "w9:p1", "--source", "visible", "--format", "text"])
            .is_err());
        assert!(!o.owns_pane("w9:p1"));
        o.release("w9:p1");
        assert!(o.check(&["pane", "close", "w9:p1"]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn create_must_stay_under_the_scratch_root_once_set() {
        let o = OwnedPanes::new();
        assert!(o
            .check(&["workspace", "create", "--cwd", r"D:\repos\proj"])
            .is_ok());
        o.set_create_root(PathBuf::from(
            r"C:\Users\x\AppData\Local\Temp\keitora\scratch",
        ));
        assert!(o
            .check(&[
                "workspace",
                "create",
                "--cwd",
                r"C:\Users\x\AppData\Local\Temp\keitora\scratch\r\1"
            ])
            .is_ok());
        for bad in [
            r"D:\repos\proj",
            r"C:\Users\x\AppData\Local\Temp\keitora\scratch-other\1",
            r"C:\Users\x\.keitora",
        ] {
            assert!(
                o.check(&["workspace", "create", "--cwd", bad]).is_err(),
                "{bad}"
            );
        }
    }

    /// Elsewhere folders are told apart exactly: another case is another folder.
    #[cfg(not(windows))]
    #[test]
    fn create_must_stay_under_the_exact_scratch_root_once_set() {
        let o = owned();
        o.set_create_root(PathBuf::from("/tmp/keitora/scratch"));
        let create = |cwd: &str| o.check(&["workspace", "create", "--cwd", cwd]).is_ok();
        assert!(create("/tmp/keitora/scratch/r/1"));
        for bad in [
            "/repos/proj",
            "/tmp/keitora/scratch-other/1",
            "/tmp/keitora/Scratch/r/1",
            "/TMP/keitora/scratch/r/1",
            "/tmp/keitora/scratch/../../repos",
            r"\tmp\keitora\scratch\r\1",
        ] {
            assert!(!create(bad), "{bad}");
        }
    }

    #[test]
    fn non_utf8_and_shape_checks_without_an_owner() {
        assert!(classify_os(&["pane", "list"]).is_ok());
        assert!(classify_os(&["pane", "close", "w1:p1"]).is_ok());
        assert!(classify_os(&["server", "stop"]).is_err());
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let bad = std::ffi::OsString::from_wide(&[0xD800]);
            assert!(classify_os(&[std::ffi::OsString::from("pane"), bad]).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let bad = std::ffi::OsString::from_vec(vec![0x66, 0xFF]);
            assert!(classify_os(&[std::ffi::OsString::from("pane"), bad]).is_err());
        }
    }
}
