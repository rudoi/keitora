//! How user-facing text names the app, for every crate below the app (the backends, the
//! updater) and the app itself.
//!
//! The app's identity table (`keitora-app`'s `shell/brand.rs`, which its `build.rs` and the
//! bundle tool include) names the same product; an app test pins the two together.

/// The product name: "Keitora".
pub const APP_NAME: &str = "Keitora";

/// Whether `s` contains "preview", in any case: no user-facing text may.
pub const fn names_preview(s: &str) -> bool {
    let (s, word) = (s.as_bytes(), b"preview");
    let mut i = 0;
    while i + word.len() <= s.len() {
        let mut j = 0;
        while j < word.len() && s[i + j].to_ascii_lowercase() == word[j] {
            j += 1;
        }
        if j == word.len() {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_installed_keitora_s() {
        assert_eq!(APP_NAME, "Keitora");
        assert!(!names_preview(APP_NAME));
    }

    #[test]
    fn preview_is_found_in_any_case() {
        for s in ["the Preview build", "the preview", "PREVIEW", "preview"] {
            assert!(names_preview(s), "{s}");
        }
        for s in ["Keitora", "", "previe", "review", "pre view"] {
            assert!(!names_preview(s), "{s}");
        }
    }
}
