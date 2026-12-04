//! Injecting filesystem paths into a pane's input, ported from the earlier TypeScript
//! `terminalFileDrop`: shared by OS file drops and clipboard image paste. Both
//! end in one paste of the quoted paths.
//!
//! The TS pane lookup hit-tested the DOM; here the resolver is any function from
//! a point to what sits there, so the routing logic keeps its tests.

/// Whether `c` is whitespace as JS `\s` sees it.
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// Quote a path for an agent's input line, the way this system's shell reads it (see
/// [`quote_path`]).
pub fn quote_path_for_injection(path: &str) -> String {
    quote_path(path, cfg!(unix))
}

/// Characters a POSIX shell reads as themselves anywhere in a word.
fn posix_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_/.-+,:@%".contains(c)
}

/// Quote a path for an agent's input line. Control characters are stripped first: a
/// newline in a filename would become `\r` in the paste and submit the prompt half-way
/// through the path. Separators are never rewritten.
///
/// `posix: false` (Windows): a path with whitespace is wrapped in double quotes (embedded
/// quotes escaped); anything else passes through.
///
/// `posix: true` (Mac and Linux): C1 controls are stripped too. A path made only of plain
/// characters (letters, digits, `_ / . - + , : @ %`) that doesn't start with `-` passes
/// through; any other is wrapped in single quotes, with `'` written `'\''` and `\` written
/// `'\\'`, which zsh, bash and fish all read back as the same path.
pub fn quote_path(path: &str, posix: bool) -> String {
    let control =
        |c: char| c <= '\u{1f}' || c == '\u{7f}' || (posix && ('\u{80}'..='\u{9f}').contains(&c));
    let safe: String = path.chars().filter(|&c| !control(c)).collect();
    if !posix {
        if !safe.chars().any(is_js_space) {
            return safe;
        }
        return format!("\"{}\"", safe.replace('"', "\\\""));
    }
    if !safe.is_empty() && !safe.starts_with('-') && safe.chars().all(posix_plain) {
        return safe;
    }
    let mut out = String::from("'");
    for c in safe.chars() {
        match c {
            '\'' => out.push_str("'\\''"),
            '\\' => out.push_str("'\\\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// The text to paste for a set of dropped paths: each quoted, space separated,
/// with a trailing space so consecutive drops concatenate. Never a newline: the
/// user reviews the prompt and submits it.
pub fn injection_text_for_paths<S: AsRef<str>>(paths: &[S]) -> String {
    let quoted: Vec<String> = paths
        .iter()
        .map(AsRef::as_ref)
        .filter(|p| !p.is_empty())
        .map(quote_path_for_injection)
        .collect();
    if quoted.is_empty() {
        return String::new();
    }
    format!("{} ", quoted.join(" "))
}

/// A point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Convert a drop position in physical pixels to logical pixels. A
/// non-positive scale is treated as 1 so a bogus one can't zero the point.
pub fn logical_point_from_physical(position: Point, scale_factor: f64) -> Point {
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    Point {
        x: position.x / scale,
        y: position.y / scale,
    }
}

/// A pane's write identity: its project and worktree name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneHit {
    pub project: String,
    pub name: String,
}

/// A pane element as a hit test finds it: its identity fields, if set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneElement {
    pub project: Option<String>,
    pub name: Option<String>,
}

/// Whatever sits at a point: the pane it lies in, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HitElement {
    pub pane: Option<PaneElement>,
}

/// The pane element at a point: what a drop is handed to.
pub fn pane_element_at_point(
    x: f64,
    y: f64,
    resolve: impl FnOnce(f64, f64) -> Option<HitElement>,
) -> Option<PaneElement> {
    resolve(x, y)?.pane
}

/// Which pane sits at a point, or `None`; a pane missing either identity field
/// is no pane to write to.
pub fn pane_at_point(
    x: f64,
    y: f64,
    resolve: impl FnOnce(f64, f64) -> Option<HitElement>,
) -> Option<PaneHit> {
    let pane = pane_element_at_point(x, y, resolve)?;
    let field = |f: Option<String>| f.filter(|s| !s.is_empty());
    Some(PaneHit {
        project: field(pane.project)?,
        name: field(pane.name)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit_on_pane(project: &str, name: &str) -> Option<HitElement> {
        Some(HitElement {
            pane: Some(PaneElement {
                project: Some(project.into()),
                name: Some(name.into()),
            }),
        })
    }

    fn hit_outside_pane() -> Option<HitElement> {
        Some(HitElement { pane: None })
    }

    fn bare() -> Option<HitElement> {
        Some(HitElement {
            pane: Some(PaneElement::default()),
        })
    }

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    // ---- quote_path, Windows

    #[test]
    fn leaves_a_path_without_whitespace_untouched() {
        assert_eq!(
            quote_path(r"C:\repos\proj\shot.png", false),
            r"C:\repos\proj\shot.png"
        );
        assert_eq!(quote_path("/tmp/shot.png", false), "/tmp/shot.png");
    }

    #[test]
    fn wraps_a_path_with_spaces_in_double_quotes() {
        assert_eq!(
            quote_path(r"C:\My Pictures\shot.png", false),
            r#""C:\My Pictures\shot.png""#
        );
    }

    #[test]
    fn keeps_windows_backslashes() {
        assert!(quote_path(r"C:\a b\c.png", false).contains(r"\a b\"));
    }

    #[test]
    fn escapes_embedded_double_quotes() {
        assert_eq!(
            quote_path(r#"/tmp/od"d name.png"#, false),
            r#""/tmp/od\"d name.png""#
        );
    }

    #[test]
    fn strips_an_embedded_newline_rather_than_quoting_it() {
        assert_eq!(quote_path("/tmp/a\nb.png", false), "/tmp/ab.png");
        assert_eq!(quote_path("/tmp/a\rb.png", false), "/tmp/ab.png");
    }

    #[test]
    fn strips_other_control_characters() {
        assert_eq!(quote_path("/tmp/a\u{7}b\u{0}c.png", false), "/tmp/abc.png");
        assert_eq!(quote_path("/tmp/a\u{7f}b.png", false), "/tmp/ab.png");
    }

    #[test]
    fn a_tab_is_stripped_before_quoting_is_decided() {
        assert_eq!(quote_path("/tmp/a\tb.png", false), "/tmp/ab.png");
    }

    // ---- injection_text_for_paths

    #[test]
    fn no_paths_is_empty() {
        assert_eq!(injection_text_for_paths::<&str>(&[]), "");
    }

    #[test]
    fn one_path_gets_a_trailing_space() {
        assert_eq!(injection_text_for_paths(&["/tmp/a.png"]), "/tmp/a.png ");
    }

    #[test]
    fn several_paths_are_space_joined_with_a_trailing_space() {
        assert_eq!(
            injection_text_for_paths(&["/tmp/a.png", "/tmp/b.png"]),
            "/tmp/a.png /tmp/b.png "
        );
    }

    #[test]
    fn only_the_paths_that_need_it_are_quoted() {
        let quoted = if cfg!(unix) {
            "'/tmp/a b.png'"
        } else {
            "\"/tmp/a b.png\""
        };
        assert_eq!(
            injection_text_for_paths(&["/tmp/a b.png", "/tmp/c.png"]),
            format!("{quoted} /tmp/c.png ")
        );
    }

    // ---- quote_path, POSIX

    #[test]
    fn a_plain_posix_path_is_left_alone() {
        for p in ["/tmp/shot.png", "/Users/me/a_b-c+d,e:f@g%h.txt", "rel/x.y"] {
            assert_eq!(quote_path(p, true), p);
        }
    }

    #[test]
    fn a_posix_path_with_anything_else_is_single_quoted() {
        let cases = [
            ("/tmp/a b", "'/tmp/a b'"),
            ("/tmp/$HOME", "'/tmp/$HOME'"),
            ("/tmp/a`b`", "'/tmp/a`b`'"),
            ("/tmp/it's", r"'/tmp/it'\''s'"),
            ("/tmp/say \"hi\"", "'/tmp/say \"hi\"'"),
            (r"/tmp/a\b", r"'/tmp/a'\\'b'"),
            ("/tmp/a;b", "'/tmp/a;b'"),
            ("/tmp/a&b", "'/tmp/a&b'"),
            ("/tmp/*", "'/tmp/*'"),
            ("~/x", "'~/x'"),
            ("/tmp/wow!", "'/tmp/wow!'"),
            ("/tmp/#1", "'/tmp/#1'"),
            ("a=b", "'a=b'"),
            ("-rf", "'-rf'"),
            ("/tmp/café", "'/tmp/café'"),
            ("/tmp/🎉.png", "'/tmp/🎉.png'"),
            ("", "''"),
        ];
        for (path, want) in cases {
            assert_eq!(quote_path(path, true), want, "{path:?}");
        }
    }

    #[test]
    fn posix_quoting_strips_every_control_character() {
        assert_eq!(quote_path("/tmp/a\nb", true), "/tmp/ab");
        assert_eq!(quote_path("/tmp/a\u{7}\u{7f}b", true), "/tmp/ab");
        assert_eq!(quote_path("/tmp/a\u{85}\u{9b}b", true), "/tmp/ab");
        assert_eq!(quote_path("/tmp/a\tb c", true), "'/tmp/ab c'");
    }

    #[test]
    fn windows_quoting_keeps_c1_characters_as_today() {
        assert_eq!(quote_path("/tmp/a\u{9b}b", false), "/tmp/a\u{9b}b");
    }

    #[test]
    fn never_emits_a_newline() {
        assert!(!injection_text_for_paths(&["/tmp/a.png", "/tmp/b.png"]).contains('\n'));
        assert!(!injection_text_for_paths(&["/tmp/a\n.png"]).contains('\n'));
    }

    #[test]
    fn drops_empty_entries() {
        assert_eq!(injection_text_for_paths(&["", "/tmp/a.png"]), "/tmp/a.png ");
        assert_eq!(injection_text_for_paths(&[""]), "");
    }

    // ---- logical_point_from_physical

    #[test]
    fn is_identity_at_a_scale_of_1() {
        assert_eq!(
            logical_point_from_physical(pt(100.0, 200.0), 1.0),
            pt(100.0, 200.0)
        );
    }

    #[test]
    fn divides_by_the_scale_on_a_hidpi_display() {
        assert_eq!(
            logical_point_from_physical(pt(300.0, 150.0), 1.5),
            pt(200.0, 100.0)
        );
        assert_eq!(
            logical_point_from_physical(pt(400.0, 200.0), 2.0),
            pt(200.0, 100.0)
        );
    }

    #[test]
    fn a_non_positive_scale_is_treated_as_1() {
        assert_eq!(
            logical_point_from_physical(pt(100.0, 200.0), 0.0),
            pt(100.0, 200.0)
        );
        assert_eq!(
            logical_point_from_physical(pt(100.0, 200.0), -2.0),
            pt(100.0, 200.0)
        );
    }

    // ---- pane_at_point

    #[test]
    fn returns_the_panes_write_identity() {
        assert_eq!(
            pane_at_point(10.0, 10.0, |_, _| hit_on_pane("proj", "alpha")),
            Some(PaneHit {
                project: "proj".into(),
                name: "alpha".into()
            })
        );
    }

    #[test]
    fn none_when_the_point_is_not_inside_a_pane() {
        assert_eq!(pane_at_point(10.0, 10.0, |_, _| hit_outside_pane()), None);
    }

    #[test]
    fn none_when_nothing_is_at_the_point() {
        assert_eq!(pane_at_point(10.0, 10.0, |_, _| None), None);
    }

    #[test]
    fn none_when_the_pane_is_missing_its_identity() {
        assert_eq!(pane_at_point(10.0, 10.0, |_, _| bare()), None);
        let half = Some(HitElement {
            pane: Some(PaneElement {
                project: Some("proj".into()),
                name: Some(String::new()),
            }),
        });
        assert_eq!(pane_at_point(10.0, 10.0, |_, _| half), None);
    }

    #[test]
    fn passes_the_queried_point_to_the_resolver() {
        let mut seen = Vec::new();
        pane_at_point(42.0, 99.0, |x, y| {
            seen.push((x, y));
            hit_on_pane("proj", "alpha")
        });
        assert_eq!(seen, vec![(42.0, 99.0)]);
    }

    // ---- pane_element_at_point

    #[test]
    fn returns_the_pane_element_a_drop_goes_to() {
        assert_eq!(
            pane_element_at_point(10.0, 10.0, |_, _| hit_on_pane("proj", "alpha")),
            Some(PaneElement {
                project: Some("proj".into()),
                name: Some("alpha".into())
            })
        );
    }

    #[test]
    fn no_element_outside_a_pane_or_at_an_empty_point() {
        assert_eq!(
            pane_element_at_point(10.0, 10.0, |_, _| hit_outside_pane()),
            None
        );
        assert_eq!(pane_element_at_point(10.0, 10.0, |_, _| None), None);
    }

    #[test]
    fn returns_the_element_even_without_its_identity() {
        // pane_at_point rejects it (nothing to write to), but the element exists.
        assert!(pane_element_at_point(10.0, 10.0, |_, _| bare()).is_some());
        assert_eq!(pane_at_point(10.0, 10.0, |_, _| bare()), None);
    }
}
