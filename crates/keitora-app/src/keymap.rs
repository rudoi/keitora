//! The GPUI side of the keymap: for each row of the model's table
//! (`crate::keymap::bindings::DEFAULT_BINDINGS`, React's `keybindings.ts`) the keystrokes,
//! the key context and the action, and [`bind_keys`], which binds them all.
//!
//! - **Global rows** (React's `global`) are bound in the shell's context, so they match over
//!   a focused pane and over text fields. A text field's own deeper binding still wins for
//!   the chords it uses itself (gpui_base's `Input` moves by word on Ctrl+Left/Right).
//! - **`?`** opens the help only outside panes and text fields, and **`d`** dispatches only
//!   on the board outside text fields: typed there, they stay text.
//! - **Directly handled rows** (Shift+PageUp/PageDown, End) are keys the pane takes in its
//!   own key handler; React lists them for the help only.
//!
//! [`gpui_binding`] is an exhaustive match, so a command can't exist without its GPUI form,
//! and the coverage tests check every keystroke is bound where the table says and spelled as
//! the help shows it. Nothing here binds Tab, Shift+Tab, Enter, Space, Escape, plain arrows
//! or Home: focus traversal stays the window root's.
//!
//! [`ADDITIONS`] are the app's own keys, which React's table doesn't have (F6 / Shift+F6
//! cycle the regions). They are bound beside the table and listed by the help after the
//! Global rows; the table itself stays React's.

pub mod bindings;

use std::rc::Rc;

use crate::keymap::bindings::{Command, DEFAULT_BINDINGS};
use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate};

use crate::board::DispatchSelected;
use crate::focus::pane::search::OpenSearch;
use crate::focus::{
    chord, CloseHelp, NextProject, NextRegion, NextWorktree, OpenDiffView, PrevProject, PrevRegion,
    PrevWorktree, ToggleHelp, TogglePerf, ZoomIn, ZoomOut, ZoomReset, CONTEXT as SHELL,
};
use crate::rail::{
    SelectLane1, SelectLane2, SelectLane3, SelectLane4, SelectLane5, SelectLane6, SelectLane7,
    SelectLane8, SelectLane9,
};

/// The pane's key context.
const TERMINAL: &str = crate::focus::pane::CONTEXT;
/// Where `?` opens the help: in the shell, unless typed into a terminal or an input.
pub const HELP_CONTEXT: &str = "FocusShell && !Terminal && !Input";
/// Where `d` dispatches: on the board, unless typed into an input (the tag filter's field).
pub const BOARD_CONTEXT: &str = "Board && !Input";

/// How the app handles a row's key (the coverage tests split on it).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    /// Through a key binding to [`GpuiBinding::action`].
    Binding,
    /// In the pane's key handler, with no binding.
    Directly,
}

/// A row's GPUI form.
#[derive(Clone, Copy)]
pub struct GpuiBinding {
    /// GPUI keystrokes (Ctrl on Windows/Linux, Cmd on macOS); each is bound.
    pub keystrokes: &'static [&'static str],
    /// The context predicate the binding lives in (the pane's, for a directly handled row).
    pub context: &'static str,
    /// The action; `None` for a row the pane handles directly.
    pub action: Option<fn() -> Box<dyn Action>>,
}

#[cfg(test)]
impl GpuiBinding {
    pub fn handled(&self) -> Handled {
        if self.action.is_some() {
            Handled::Binding
        } else {
            Handled::Directly
        }
    }
}

/// The nine lane actions, for `Command::WorktreeSelect(1..=9)`.
pub const SELECT_ACTIONS: [fn() -> Box<dyn Action>; 9] = [
    || Box::new(SelectLane1),
    || Box::new(SelectLane2),
    || Box::new(SelectLane3),
    || Box::new(SelectLane4),
    || Box::new(SelectLane5),
    || Box::new(SelectLane6),
    || Box::new(SelectLane7),
    || Box::new(SelectLane8),
    || Box::new(SelectLane9),
];

const SELECT_KEYS: [&[&str]; 9] = [
    &[chord!("1")],
    &[chord!("2")],
    &[chord!("3")],
    &[chord!("4")],
    &[chord!("5")],
    &[chord!("6")],
    &[chord!("7")],
    &[chord!("8")],
    &[chord!("9")],
];

/// A `'static` keystroke list (`KeyBinding::new` wants `&'static str`).
macro_rules! keys {
    ($($k:expr),* $(,)?) => {{
        const K: &[&str] = &[$($k),*];
        K
    }};
}

fn bound(
    keystrokes: &'static [&'static str],
    context: &'static str,
    action: fn() -> Box<dyn Action>,
) -> GpuiBinding {
    GpuiBinding {
        keystrokes,
        context,
        action: Some(action),
    }
}

fn direct(keystrokes: &'static [&'static str]) -> GpuiBinding {
    GpuiBinding {
        keystrokes,
        context: TERMINAL,
        action: None,
    }
}

/// The GPUI form of a command.
pub fn gpui_binding(cmd: Command) -> GpuiBinding {
    match cmd {
        Command::WorktreePrev => bound(keys![chord!("up")], SHELL, || Box::new(PrevWorktree)),
        Command::WorktreeNext => bound(keys![chord!("down")], SHELL, || Box::new(NextWorktree)),
        Command::DiffOpen => bound(keys![chord!("shift-d")], SHELL, || Box::new(OpenDiffView)),
        Command::SearchOpen => bound(keys![chord!("f")], TERMINAL, || Box::new(OpenSearch)),
        Command::TerminalScrollUp => direct(keys!["shift-pageup"]),
        Command::TerminalScrollDown => direct(keys!["shift-pagedown"]),
        Command::TerminalScrollToLive => direct(keys!["end"]),
        Command::FontIncrease => bound(keys![chord!("="), chord!("+")], SHELL, || Box::new(ZoomIn)),
        Command::FontDecrease => bound(keys![chord!("-")], SHELL, || Box::new(ZoomOut)),
        Command::FontReset => bound(keys![chord!("0")], SHELL, || Box::new(ZoomReset)),
        Command::PerfToggle => bound(keys![chord!("shift-p")], SHELL, || Box::new(TogglePerf)),
        // `?` as typed: GPUI matches a keystroke's `key_char` first, so no `shift-/`.
        Command::HelpToggle => bound(keys!["?"], HELP_CONTEXT, || Box::new(ToggleHelp)),
        Command::BoardDispatch => bound(keys!["d"], BOARD_CONTEXT, || Box::new(DispatchSelected)),
        Command::WorktreeSelect(n) => {
            let i = usize::from(n.clamp(1, 9)) - 1;
            bound(SELECT_KEYS[i], SHELL, SELECT_ACTIONS[i])
        }
        Command::ProjectPrev => bound(keys![chord!("left")], SHELL, || Box::new(PrevProject)),
        Command::ProjectNext => bound(keys![chord!("right")], SHELL, || Box::new(NextProject)),
    }
}

/// A key the app binds that React's table doesn't have.
#[derive(Clone, Copy)]
pub struct Addition {
    /// The help row's id.
    pub id: &'static str,
    /// The keys in the table's notation (what the help draws).
    pub keys: &'static str,
    /// GPUI keystrokes; each is bound.
    pub keystrokes: &'static [&'static str],
    /// The context predicate the binding lives in.
    pub context: &'static str,
    pub action: fn() -> Box<dyn Action>,
    /// The help row's label.
    pub label: &'static str,
}

/// The app's additions to React's table, in the help's order.
pub const ADDITIONS: [Addition; 2] = [
    Addition {
        id: "region.next",
        keys: "F6",
        keystrokes: &["f6"],
        context: SHELL,
        action: || Box::new(NextRegion),
        label: "Next region",
    },
    Addition {
        id: "region.prev",
        keys: "Shift+F6",
        keystrokes: &["shift-f6"],
        context: SHELL,
        action: || Box::new(PrevRegion),
        label: "Previous region",
    },
];

/// Bind every row the app handles through a binding, the app's additions, and the help's
/// own Esc and `?`.
/// `search.open` is left to `search::bind_keys`, beside the search field's keys.
pub fn bind_keys(cx: &mut App) {
    let mut bindings = Vec::new();
    for row in DEFAULT_BINDINGS {
        if row.command == Command::SearchOpen {
            continue;
        }
        let g = gpui_binding(row.command);
        let Some(action) = g.action else { continue };
        let context =
            Rc::new(KeyBindingContextPredicate::parse(g.context).expect("a keymap context parses"));
        for keystroke in g.keystrokes {
            bindings.push(
                KeyBinding::load(keystroke, action(), Some(context.clone()), false, None, cx)
                    .expect("a keymap keystroke parses"),
            );
        }
    }
    for a in ADDITIONS {
        let context =
            Rc::new(KeyBindingContextPredicate::parse(a.context).expect("a keymap context parses"));
        for keystroke in a.keystrokes {
            bindings.push(
                KeyBinding::load(
                    keystroke,
                    (a.action)(),
                    Some(context.clone()),
                    false,
                    None,
                    cx,
                )
                .expect("a keymap keystroke parses"),
            );
        }
    }
    bindings.push(KeyBinding::new(
        "escape",
        CloseHelp,
        Some(crate::help::KEY_CONTEXT),
    ));
    bindings.push(KeyBinding::new(
        "?",
        CloseHelp,
        Some(crate::help::KEY_CONTEXT),
    ));
    cx.bind_keys(bindings);
}

#[cfg(test)]
#[path = "keymap_tests.rs"]
mod tests;
