//! UI-free terminal core for the app.
//!
//! It starts no process and talks to no server: a pane's output and input travel on its
//! byte stream ([`keitora_stream`]), and the pane sources ([`source`]) are the seam the
//! server side (`keitora-live`'s server module) implements. [`herdr::HerdrError`] is what a
//! herdr call reported, for the sources and the attach errors.
//!
//! The rest is pure pane logic, ported from the earlier TypeScript app with its tests: sizing
//! and wheel maths, wheel routing by terminal mode, the pane's status, paste,
//! clipboard chords, file drops, the Windows cursor hold, themes and the font
//! size, plus a [`rows::RowReader`] that
//! reads a terminal's rows the way the TS code reads xterm's buffer. Over it
//! sit selection text and the selection model, prompt chrome, terminal links
//! (with the file checks and the [`opener::Opener`] that only records unless a
//! plain interactive run allows a real one) and history search.

pub mod archive;
pub mod attach_errors;
pub mod buffer_text;
pub mod clip_image;
pub mod clipboard_keys;
pub mod cursor_hold;
pub mod file_drop;
pub mod file_validation;
pub mod font_size;
pub mod herdr;
pub mod history_search;
pub mod keys;
pub mod model;
pub mod opener;
pub mod pane_keys;
pub mod pane_status;
pub mod paste;
pub mod prompt_chrome;
pub mod ready_gate;
pub mod render;
pub mod rows;
pub mod selection;
pub mod selection_text;
pub mod source;
pub mod temp;
pub mod term_fit;
pub mod terminal_links;
pub mod terminal_paste;
pub mod text;
pub mod themes;
pub mod wheel;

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
        assert!(files.len() > 20, "found the sources");
        let pattern = ["Command", "::new("].concat();
        let found: Vec<_> = files
            .iter()
            .filter(|f| std::fs::read_to_string(f).unwrap().contains(&pattern))
            .collect();
        assert!(found.is_empty(), "{found:?}");
    }
}
