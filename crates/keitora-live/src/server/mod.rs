//! The home's terminal server: the keitora-herdr server a run's sessions live on, and
//! everything that starts, checks, calls and stops it.
//!
//! - [`settings`]: what the server runs with ([`ServerSettings`], [`ServerLife`],
//!   [`PaneEnv`]), from the Run settings.
//! - [`paths`]: where its files are ([`ServerPaths`]).
//! - [`platform`]: what differs between systems, as pure rules.
//! - [`ops`]: every OS call it makes ([`ServerOps`]), so tests run with fakes.
//! - [`herdr`]: the typed herdr CLI and its env; [`owned`]: the call allowlist, the panes
//!   this process created and the allowlisted stream port.
//! - [`isolation`], [`job`], [`winproc`]: the process, pipe, marker and Job ownership on
//!   Windows; `mac`: the process and socket ownership on a Mac.
//! - [`start_record`], [`launch_record`]: what a start wrote of the process it spawned (the
//!   start record, a Mac ownership guard; the launch record, which build it ran). The bundled
//!   build's fingerprint file is `keitora_core::herdr_build`.
//! - [`lifecycle`]: the [`Server`] (its home, ensure, verbs and stop); [`installed`]: the
//!   installer's stop of the home's server ([`stop_installed`]); [`gate`]: the checks against the user's own herdr before a lane's pane is made;
//!   [`agent`]: the vet and launch grammar of the user's own agent CLIs.
//! - [`scratch`], [`scratch_source`]: Scratch panes and the pane source over them.
//! - [`live_shell`]: where the live shell lanes' server and panes keep their files.

pub mod agent;
pub mod gate;
pub mod herdr;
pub mod installed;
pub mod isolation;
pub mod job;
pub mod launch_record;
pub mod lifecycle;
#[cfg(any(test, feature = "test-support"))]
pub mod live_fakes;
pub mod live_shell;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod ops;
pub mod owned;
pub mod paths;
pub mod platform;
pub mod scratch;
pub mod scratch_source;
pub mod settings;
pub mod start_record;
#[cfg(windows)]
pub mod winproc;

pub use installed::stop_installed;
pub use lifecycle::{AdoptReport, Ensured, Server, ServerError, ServerHome, StopFound};
pub use ops::ServerOps;
pub use paths::ServerPaths;
pub use settings::{PaneEnv, ServerLife, ServerSettings};

#[cfg(test)]
mod choke_points {
    //! Every process the server module starts goes through one of its choke points:
    //! `HerdrEnv::build` (the allowlisted CLI calls and the move's own),
    //! [`crate::server::isolation::server_command`] (the server itself) and
    //! [`crate::server::lifecycle::ServerHome::command`] (the home's own calls). A test
    //! may start helper processes of its own; nothing else may.

    use std::path::{Path, PathBuf};

    /// The `.rs` files under `dir`, recursively.
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// The part of a source file outside its test code: a whole `tests.rs`
    /// is test code, and so is everything from the first test-only module on
    /// (a `#[cfg(...test...)]` line right before a `mod` line; test modules
    /// sit at the end of each file). A test-only function elsewhere is still
    /// scanned.
    fn non_test(path: &Path, text: &str) -> String {
        if path.file_name().is_some_and(|n| n == "tests.rs") {
            return String::new();
        }
        let lines: Vec<&str> = text.lines().collect();
        let cut = lines
            .windows(2)
            .position(|w| {
                let (attr, item) = (w[0].trim(), w[1].trim_start());
                attr.starts_with("#[cfg(")
                    && attr.contains("test")
                    && ["mod ", "pub mod ", "pub(crate) mod "]
                        .iter()
                        .any(|m| item.starts_with(m))
            })
            .unwrap_or(lines.len());
        lines[..cut].join("\n")
    }

    #[test]
    fn processes_are_built_only_at_the_three_choke_points() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("server");
        let mut files = Vec::new();
        sources(&root, &mut files);
        assert!(files.len() > 10, "found the sources");
        let mut found: Vec<(String, usize)> = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let code = non_test(f, &text);
            let n = code.matches("Command::new(").count();
            if n > 0 {
                let rel = f
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                found.push((rel, n));
            }
        }
        found.sort();
        assert_eq!(
            found,
            vec![
                ("herdr.rs".to_string(), 1),
                ("isolation/rules.rs".to_string(), 1),
                ("lifecycle.rs".to_string(), 1)
            ],
            "a process built outside HerdrEnv::command, server_command or ServerHome::command"
        );
        // And those three are the choke points themselves.
        let herdr = std::fs::read_to_string(root.join("herdr.rs")).unwrap();
        let at = herdr.find("Command::new(").unwrap();
        let owner = herdr[..at].rfind("fn ").unwrap();
        assert!(herdr[owner..].starts_with("fn build<"));
        let rules = std::fs::read_to_string(root.join("isolation").join("rules.rs")).unwrap();
        let at = rules.find("Command::new(").unwrap();
        let owner = rules[..at].rfind("pub fn ").unwrap();
        assert!(rules[owner..].starts_with("pub fn server_command("));
        let sandbox = std::fs::read_to_string(root.join("lifecycle.rs")).unwrap();
        let at = sandbox.find("Command::new(").unwrap();
        let owner = sandbox[..at].rfind("pub fn ").unwrap();
        assert!(sandbox[owner..].starts_with("pub fn command("));
    }
}
