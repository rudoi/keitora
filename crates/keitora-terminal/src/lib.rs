//! The app's pane crate, on top of [`keitora_term`].
//!
//! It starts no process and talks to no server: a pane's output and input travel on its
//! byte stream ([`keitora_term::stream`]), and the pane sources ([`source`]) are the seam the
//! server side (`keitora-live`'s server module) implements. [`herdr::HerdrError`] is what a
//! herdr call reported, for the sources and the attach errors.
//!
//! The rest is the app's pane policy, with its tests: the pane's status and keys, the Claude
//! Code and Codex prompt chrome, themes and the font size, clipboard chords, file drops and
//! the file checks a link passes, and which opener a run gets ([`opener::OpenerKind`]).

pub mod archive_setting;
pub mod attach_errors;
pub mod clip_image;
pub mod clipboard_keys;
pub mod file_drop;
pub mod file_validation;
pub mod font_size;
pub mod herdr;
pub mod opener;
pub mod pane_keys;
pub mod pane_status;
pub mod prompt_chrome;
pub mod ready_gate;
pub mod source;
pub mod temp;
pub mod terminal_paste;
pub mod text;
pub mod themes;

#[cfg(test)]
mod no_processes {
    //! The terminal crate starts no process: every herdr call and server lives in
    //! `keitora-live`'s server module.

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
    fn the_terminal_crate_builds_no_process() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        assert!(files.len() > 15, "found the sources");
        let pattern = ["Command", "::new("].concat();
        let found: Vec<_> = files
            .iter()
            .filter(|f| std::fs::read_to_string(f).unwrap().contains(&pattern))
            .collect();
        assert!(found.is_empty(), "{found:?}");
    }
}
