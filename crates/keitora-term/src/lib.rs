//! A UI-free terminal core: a terminal model fed by a byte stream, and the input and text logic
//! around it.
//!
//! [`stream`] is the client for keitora-herdr's terminal stream mode, and [`model`] is the
//! terminal model it feeds. Around them: key encoding ([`keys`]), bracketed paste ([`paste`]),
//! wheel routing ([`wheel`]) and sizing maths ([`term_fit`]), a reader over a terminal's rows
//! ([`rows`], [`buffer_text`]), selection ([`selection`], [`selection_text`]), links
//! ([`links`]), history search ([`history_search`]) and the local history archive
//! ([`archive`]).
//!
//! The crate starts no process. The `herdr` feature (on by default) adds keitora-herdr's wire
//! codec, its pipe client and the paste chunking for its transport.

pub mod archive;
pub mod buffer_text;
pub mod cursor_hold;
pub mod history_search;
pub mod keys;
pub mod links;
pub mod model;
pub mod paste;
pub mod render;
pub mod rows;
pub mod selection;
pub mod selection_text;
pub mod stream;
pub mod term_fit;
pub mod wheel;

#[cfg(test)]
mod no_processes {
    //! The crate starts no process.

    use std::path::{Path, PathBuf};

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

    #[test]
    fn the_term_crate_builds_no_process() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        assert!(files.len() > 25, "found the sources");
        let pattern = ["Command", "::new("].concat();
        let found: Vec<_> = files
            .iter()
            .filter(|f| std::fs::read_to_string(f).unwrap().contains(&pattern))
            .collect();
        assert!(found.is_empty(), "{found:?}");
    }
}
