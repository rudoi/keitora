//! What the real keymap resolves: the ports of `keybindings.test.ts`'s `matchesKey`,
//! `isGlobalAppChord`, `isFindChord` and "never claims" tests, and the table's coverage.
//!
//! React matched `KeyboardEvent`s with its own `matchesKey`; GPUI matches keystrokes against
//! bindings in key contexts. So each port types a keystroke **as Windows delivers it** into a
//! context stack and checks which action the keymap built by `bind_keys` picks (the deepest
//! match, as GPUI dispatches). Windows folds Shift into OEM and digit keys
//! (Ctrl+Shift+= is `ctrl-+`, Ctrl+Shift+- is `ctrl-_`, Ctrl+Shift+1 is `ctrl-!`, Shift+/ is
//! `?`), keeps it on letters (`ctrl-shift-d`), and gives Ctrl+letter no `key_char`.

use crate::keymap::bindings::{keys_to_keystrokes, Command, DEFAULT_BINDINGS};
use gpui::{KeyContext, Keystroke, TestAppContext};

use super::*;

const RAIL: &[&str] = &["Root", "FocusShell", "Rail"];
const PANE: &[&str] = &["Root", "FocusShell", "Terminal"];
const BOARD: &[&str] = &["Root", "FocusShell", "Board"];
const TAG_FIELD: &[&str] = &["Root", "FocusShell", "Board", "BoardTagFilter", "Input"];
const HELP: &[&str] = &["Root", "FocusShell", "KeybindingHelp"];
const SEARCH_FIELD: &[&str] = &["Root", "FocusShell", "Terminal", "TerminalSearch", "Input"];
const STACKS: [&[&str]; 6] = [RAIL, PANE, BOARD, TAG_FIELD, HELP, SEARCH_FIELD];
/// A dialog, drawn by gpui-base's dialog layer under `Root`, outside the shell.
const DIALOG: &[&str] = &["Root", "Dialog"];

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::rail::bind_keys(cx);
        crate::focus::bind_keys(cx);
    });
}

/// A keystroke as typed: `source` in GPUI's spelling, plus the character it produces.
fn typed(source: &str, key_char: Option<&str>) -> Keystroke {
    let mut k = Keystroke::parse(Box::leak(source.to_string().into_boxed_str())).unwrap();
    k.key_char = key_char.map(str::to_string);
    k
}

/// A chord on the main modifier (Ctrl; Cmd on macOS), with no character (Windows' shape).
fn main_mod(key: &str) -> Keystroke {
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    typed(&format!("{m}-{key}"), None)
}

fn name(action: Box<dyn Action>) -> String {
    action.name().to_string()
}

/// The action the keymap picks for `ks` with `stack` focused, if any.
fn resolve(cx: &mut TestAppContext, stack: &[&str], ks: &Keystroke) -> Option<String> {
    cx.update(|cx| {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let stack: Vec<KeyContext> = stack
            .iter()
            .map(|c| KeyContext::parse(c).unwrap())
            .collect();
        let (bindings, _) = keymap.bindings_for_input(std::slice::from_ref(ks), &stack);
        bindings.first().map(|b| b.action().name().to_string())
    })
}

fn zoom_in() -> Option<String> {
    Some(name(Box::new(ZoomIn)))
}

fn diff() -> Option<String> {
    Some(name(Box::new(OpenDiffView)))
}

// ── matchesKey: Plus ────────────────────────────────────────────────────────────────

/// Ctrl+Shift+= as Windows delivers it (Shift folded: key `+`) zooms in.
#[gpui::test]
fn zoom_in_matches_shift_equals_as_windows_delivers_it(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("+")), zoom_in());
}

/// Bare Ctrl+= zooms in.
#[gpui::test]
fn zoom_in_matches_bare_ctrl_equals(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("=")), zoom_in());
}

/// The Ctrl path zooms in; the Windows key (React's `metaKey` on Windows) does not: the
/// main modifier is Ctrl there.
#[gpui::test]
fn zoom_in_matches_on_ctrl_not_the_windows_key(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("=")), zoom_in());
    if !cfg!(target_os = "macos") {
        assert_eq!(resolve(cx, RAIL, &typed("super-=", None)), None);
    }
}

/// A bare `+` (Shift+=) doesn't zoom.
#[gpui::test]
fn bare_plus_does_not_zoom(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &typed("+", Some("+"))), None);
}

// ── matchesKey: Shift ───────────────────────────────────────────────────────────────

/// Ctrl+Shift+D opens the diff.
#[gpui::test]
fn diff_chord_matches_ctrl_shift_d(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("shift-d")), diff());
}

/// Ctrl+Shift+D as Windows sends it (lowercase key, Shift kept, no character), and with
/// the `D` a macOS keystroke carries.
#[gpui::test]
fn diff_chord_matches_the_windows_shape(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, PANE, &main_mod("shift-d")), diff());
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    assert_eq!(
        resolve(cx, PANE, &typed(&format!("{m}-shift-d"), Some("D"))),
        diff()
    );
}

/// Plain Ctrl+D is not the diff chord, so a pane still gets EOF.
#[gpui::test]
fn plain_ctrl_d_is_not_the_diff_chord_and_reaches_the_pane(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, PANE, &typed("ctrl-d", None)), None);
}

/// The diff chord needs its Shift.
#[gpui::test]
fn diff_chord_requires_shift(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("d")), None);
}

// ── matchesKey: Minus ───────────────────────────────────────────────────────────────

#[gpui::test]
fn zoom_out_matches_ctrl_minus(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(
        resolve(cx, RAIL, &main_mod("-")),
        Some(name(Box::new(ZoomOut)))
    );
}

#[gpui::test]
fn bare_minus_does_not_zoom(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &typed("-", Some("-"))), None);
}

/// Ctrl+Shift+- arrives as `ctrl-_` and is its own chord.
#[gpui::test]
fn ctrl_underscore_does_not_zoom_out(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("_")), None);
}

// ── matchesKey: Cmd+0 ───────────────────────────────────────────────────────────────

#[gpui::test]
fn zoom_reset_matches_ctrl_zero(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(
        resolve(cx, RAIL, &main_mod("0")),
        Some(name(Box::new(ZoomReset)))
    );
}

#[gpui::test]
fn bare_zero_does_not_reset(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &typed("0", Some("0"))), None);
}

// ── matchesKey: regressions ─────────────────────────────────────────────────────────

/// Ctrl+1 is still the first lane, from the rail and from a pane.
#[gpui::test]
fn ctrl_one_selects_lane_one(cx: &mut TestAppContext) {
    setup(cx);
    let lane1 = Some(name(Box::new(SelectLane1)));
    assert_eq!(resolve(cx, RAIL, &main_mod("1")), lane1);
    assert_eq!(resolve(cx, PANE, &main_mod("1")), lane1);
}

/// Alt held as well blocks a chord.
#[gpui::test]
fn alt_blocks_a_chord(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("alt-+")), None);
    assert_eq!(resolve(cx, RAIL, &main_mod("alt-=")), None);
}

/// A stray Shift on a digit chord: Windows sends Ctrl+Shift+1 as `ctrl-!`; neither that nor
/// `ctrl-shift-1` selects a lane.
#[gpui::test]
fn stray_shift_blocks_a_digit_chord(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, RAIL, &main_mod("!")), None);
    assert_eq!(resolve(cx, RAIL, &main_mod("shift-1")), None);
}

// ── isGlobalAppChord ────────────────────────────────────────────────────────────────

/// The font chords are global: they resolve with a pane focused (before the terminal).
#[gpui::test]
fn font_chords_are_global_over_a_pane(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, PANE, &main_mod("+")), zoom_in());
    assert_eq!(
        resolve(cx, PANE, &main_mod("-")),
        Some(name(Box::new(ZoomOut)))
    );
    assert_eq!(
        resolve(cx, PANE, &main_mod("0")),
        Some(name(Box::new(ZoomReset)))
    );
}

/// A plain key is not global: over a pane it resolves to nothing and reaches the terminal.
#[gpui::test]
fn a_plain_key_is_not_global_over_a_pane(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, PANE, &typed("+", Some("+"))), None);
    assert_eq!(resolve(cx, PANE, &typed("?", Some("?"))), None);
    assert_eq!(resolve(cx, PANE, &typed("d", Some("d"))), None);
}

// ── pane keys the keymap never claims ───────────────────────────────────────────────

/// Shift+PageUp/PageDown resolve to nothing anywhere: the pane takes them itself.
#[gpui::test]
fn page_keys_resolve_to_nothing_in_any_stack(cx: &mut TestAppContext) {
    setup(cx);
    for stack in STACKS {
        for k in ["shift-pageup", "shift-pagedown"] {
            assert_eq!(
                resolve(cx, stack, &typed(k, None)),
                None,
                "{k} in {stack:?}"
            );
        }
    }
}

/// End resolves to nothing anywhere: the pane takes it while its live pill shows.
#[gpui::test]
fn end_resolves_to_nothing_in_any_stack(cx: &mut TestAppContext) {
    setup(cx);
    for stack in [RAIL, PANE, BOARD, HELP] {
        assert_eq!(resolve(cx, stack, &typed("end", None)), None, "{stack:?}");
    }
}

// ── isFindChord ─────────────────────────────────────────────────────────────────────

/// Ctrl+F opens the pane's search: as Windows sends it (key `f`, no character, CapsLock
/// or not), and with an `F` character.
#[gpui::test]
fn find_chord_matches_ctrl_f_either_case(cx: &mut TestAppContext) {
    setup(cx);
    let search = Some(name(Box::new(OpenSearch)));
    assert_eq!(resolve(cx, PANE, &main_mod("f")), search);
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    assert_eq!(
        resolve(cx, PANE, &typed(&format!("{m}-f"), Some("F"))),
        search
    );
}

/// Shift, Alt, a bare `f` and Ctrl+G are not the find chord.
#[gpui::test]
fn find_chord_leaves_shift_alt_and_bare_f_alone(cx: &mut TestAppContext) {
    setup(cx);
    for k in [
        main_mod("shift-f"),
        main_mod("alt-f"),
        typed("f", Some("f")),
        main_mod("g"),
    ] {
        assert_eq!(resolve(cx, PANE, &k), None, "{k:?}");
    }
}

/// The find chord is the `search.open` row's.
#[test]
fn find_chord_is_the_search_open_row() {
    let row = crate::keymap::bindings::binding("search.open").unwrap();
    assert_eq!(row.keys, "Cmd+F");
    let g = gpui_binding(row.command);
    assert_eq!(g.keystrokes, [chord!("f")]);
    assert_eq!(g.context, TERMINAL);
}

// ── the table ───────────────────────────────────────────────────────────────────────

/// A stack where the row's context holds.
fn stack_for(context: &str) -> &'static [&'static str] {
    match context {
        SHELL | HELP_CONTEXT => RAIL,
        BOARD_CONTEXT => BOARD,
        TERMINAL => PANE,
        other => panic!("no stack for {other}"),
    }
}

/// Every binding row's every keystroke resolves to its action where its context holds, so
/// the help can't list a chord that does nothing.
#[gpui::test]
fn every_binding_row_is_bound_in_its_context(cx: &mut TestAppContext) {
    setup(cx);
    for row in DEFAULT_BINDINGS {
        let g = gpui_binding(row.command);
        let Some(action) = g.action else { continue };
        for k in g.keystrokes {
            assert_eq!(
                resolve(cx, stack_for(g.context), &typed(k, None)),
                Some(name(action())),
                "{} {k}",
                row.id
            );
        }
    }
}

/// Every row's keystrokes are its React keys in GPUI's spelling: what the help draws is
/// what is bound.
#[test]
fn keystrokes_are_the_rows_keys() {
    for row in DEFAULT_BINDINGS {
        let want = keys_to_keystrokes(row.keys, cfg!(target_os = "macos"));
        assert_eq!(gpui_binding(row.command).keystrokes, want, "{}", row.id);
    }
}

/// Global rows are exactly the ones bound in the shell's own context.
#[test]
fn global_rows_are_the_shell_rows() {
    for row in DEFAULT_BINDINGS {
        assert_eq!(
            gpui_binding(row.command).context == SHELL,
            row.global,
            "{}",
            row.id
        );
    }
}

/// A row bound to a key with no Ctrl/Alt/Cmd (it types a character) lives outside text
/// fields and panes, so typed there it stays text, once.
#[test]
fn printable_rows_stay_out_of_text_fields_and_panes() {
    for row in DEFAULT_BINDINGS {
        let g = gpui_binding(row.command);
        if g.handled() != Handled::Binding {
            continue;
        }
        for k in g.keystrokes {
            let ks = Keystroke::parse(k).unwrap();
            let m = ks.modifiers;
            if m.control || m.alt || m.platform {
                continue;
            }
            assert!(g.context.contains("!Input"), "{} {k}", row.id);
            assert!(
                g.context.contains("!Terminal") || g.context.starts_with("Board"),
                "{} {k}",
                row.id
            );
        }
    }
}

/// The keys accessibility's focus navigation needs are not bound by the table, nor by the
/// app's additions. F6 is no longer reserved: the additions bind it to region cycling.
#[test]
fn focus_navigation_keys_are_left_unbound() {
    let reserved = [
        "tab",
        "shift-tab",
        "enter",
        "space",
        "escape",
        "up",
        "down",
        "left",
        "right",
        "home",
        "pageup",
        "pagedown",
    ];
    for row in DEFAULT_BINDINGS {
        let g = gpui_binding(row.command);
        if g.handled() != Handled::Binding {
            continue;
        }
        for k in g.keystrokes {
            assert!(!reserved.contains(k), "{} binds {k}", row.id);
        }
    }
    for a in ADDITIONS {
        for k in a.keystrokes {
            assert!(!reserved.contains(k), "{} binds {k}", a.id);
        }
    }
}

// ── the app's additions ─────────────────────────────────────────────────────────────

/// F6 and Shift+F6 cycle the regions from the rail, a pane, the board and a text field.
#[gpui::test]
fn f6_cycles_regions_from_every_shell_stack(cx: &mut TestAppContext) {
    setup(cx);
    let next = Some(name(Box::new(NextRegion)));
    let prev = Some(name(Box::new(PrevRegion)));
    for stack in [RAIL, PANE, BOARD, TAG_FIELD, SEARCH_FIELD] {
        assert_eq!(resolve(cx, stack, &typed("f6", None)), next, "{stack:?}");
        assert_eq!(
            resolve(cx, stack, &typed("shift-f6", None)),
            prev,
            "{stack:?}"
        );
    }
}

/// A dialog is outside the shell: F6 resolves to nothing there.
#[gpui::test]
fn f6_resolves_to_nothing_in_a_dialog(cx: &mut TestAppContext) {
    setup(cx);
    assert_eq!(resolve(cx, DIALOG, &typed("f6", None)), None);
    assert_eq!(resolve(cx, DIALOG, &typed("shift-f6", None)), None);
}

/// Every addition's keystrokes are its help keys in GPUI's spelling, bound where it says.
#[gpui::test]
fn every_addition_is_bound_as_the_help_shows_it(cx: &mut TestAppContext) {
    setup(cx);
    for a in ADDITIONS {
        let want = keys_to_keystrokes(a.keys, cfg!(target_os = "macos"));
        assert_eq!(a.keystrokes, want, "{}", a.id);
        assert_eq!(a.context, SHELL, "{}", a.id);
        for k in a.keystrokes {
            assert_eq!(
                resolve(cx, RAIL, &typed(k, None)),
                Some(name((a.action)())),
                "{} {k}",
                a.id
            );
        }
    }
}

/// Tab and Shift+Tab stay the window root's focus traversal in the rail, the board and the
/// help; a pane takes them (and Ctrl+C) for the shell; a text field indents.
#[gpui::test]
fn tab_and_copy_resolve_as_the_root_and_the_pane_say(cx: &mut TestAppContext) {
    setup(cx);
    for stack in [RAIL, BOARD, HELP] {
        assert_eq!(
            resolve(cx, stack, &typed("tab", None)).as_deref(),
            Some("root::Tab"),
            "{stack:?}"
        );
        assert_eq!(
            resolve(cx, stack, &typed("shift-tab", None)).as_deref(),
            Some("root::TabPrev"),
            "{stack:?}"
        );
    }
    let send = resolve(cx, PANE, &typed("tab", None)).unwrap();
    assert!(send.starts_with("terminal::SendKey"), "{send}");
    let copy = resolve(cx, PANE, &typed("ctrl-c", None)).unwrap();
    assert!(copy.starts_with("terminal::ClipboardChord"), "{copy}");
    let field = resolve(cx, TAG_FIELD, &typed("tab", None)).unwrap();
    assert_ne!(field, "root::Tab", "an Input keeps Tab");
}

/// In a text field Ctrl+Left/Right move by word (the Input's deeper binding wins); outside
/// one they switch project. (On macOS the project chord is Cmd+Left.)
#[gpui::test]
fn word_movement_wins_in_a_text_field(cx: &mut TestAppContext) {
    setup(cx);
    let prev = Some(name(Box::new(PrevProject)));
    let left = main_mod("left");
    assert_eq!(resolve(cx, RAIL, &left), prev);
    assert_eq!(resolve(cx, PANE, &left), prev);
    if !cfg!(target_os = "macos") {
        let field = resolve(cx, SEARCH_FIELD, &left);
        assert!(field.is_some() && field != prev, "{field:?}");
    }
}

/// An AltGr chord typing `?` matches the help's binding by its character outside text
/// fields, and stays text in a field or a pane.
#[gpui::test]
fn an_altgr_question_mark_follows_the_help_contexts(cx: &mut TestAppContext) {
    setup(cx);
    let altgr = typed("ctrl-alt-ß", Some("?"));
    let expected = if cfg!(target_os = "windows") {
        Some(name(Box::new(ToggleHelp)))
    } else {
        None
    };
    assert_eq!(resolve(cx, RAIL, &altgr), expected);
    assert_eq!(resolve(cx, PANE, &altgr), None);
    assert_eq!(resolve(cx, TAG_FIELD, &altgr), None);
}

/// `?` opens the help outside panes and fields, and closes it from inside; `d` dispatches
/// on the board, not in its tag field.
#[gpui::test]
fn printable_keys_resolve_by_context(cx: &mut TestAppContext) {
    setup(cx);
    let question = typed("?", Some("?"));
    assert_eq!(
        resolve(cx, RAIL, &question),
        Some(name(Box::new(ToggleHelp)))
    );
    assert_eq!(
        resolve(cx, HELP, &question),
        Some(name(Box::new(CloseHelp)))
    );
    assert_eq!(resolve(cx, SEARCH_FIELD, &question), None);
    let d = typed("d", Some("d"));
    assert_eq!(
        resolve(cx, BOARD, &d),
        Some(name(Box::new(DispatchSelected)))
    );
    assert_eq!(resolve(cx, TAG_FIELD, &d), None);
    assert_eq!(resolve(cx, RAIL, &d), None);
    // Shift+D is not `d`.
    assert_eq!(resolve(cx, BOARD, &typed("shift-d", Some("D"))), None);
}

/// All nine lane chords resolve to their own lane action, over a pane too.
#[gpui::test]
fn all_nine_lane_chords_resolve(cx: &mut TestAppContext) {
    setup(cx);
    for n in 1..=9u8 {
        let k = main_mod(&n.to_string());
        let want = Some(name(SELECT_ACTIONS[usize::from(n) - 1]()));
        assert_eq!(resolve(cx, PANE, &k), want, "{n}");
        assert_eq!(
            gpui_binding(Command::WorktreeSelect(n)).keystrokes,
            keys_to_keystrokes(&format!("Cmd+{n}"), cfg!(target_os = "macos"))
        );
    }
}
