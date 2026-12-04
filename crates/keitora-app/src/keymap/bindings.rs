//! The keymap (`keybindings.ts`): React's binding table ([`DEFAULT_BINDINGS`]) with its
//! `when`/`run` rules as [`Command::when`] and [`Command::run`] over a [`KeyCtx`], the
//! worktree and project cycles, and the keybinding help's row rules (`KeybindingHelp.tsx`):
//! sections per group in table order, the nine worktree-select chords collapsed into one
//! row, and `keys` strings in React's notation (`Cmd+Shift+P`) split into key chips.

use crate::rail::attention::ShellView;

/// A help section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpGroup {
    Global,
    Board,
}

/// The sections, in drawing order.
pub const HELP_GROUPS: [HelpGroup; 2] = [HelpGroup::Global, HelpGroup::Board];

impl HelpGroup {
    /// `Global`, `Board`.
    pub fn label(self) -> &'static str {
        match self {
            HelpGroup::Global => "Global",
            HelpGroup::Board => "Board",
        }
    }
}

/// One binding as the help lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub id: &'static str,
    /// React's notation: `Cmd+Shift+P`, `Shift+PageUp`, `?`.
    pub keys: &'static str,
    pub label: &'static str,
    pub group: HelpGroup,
}

/// One drawn key chip, or the plain dash of a range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    Key(String),
    Dash,
}

/// One drawn row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpRow {
    pub id: &'static str,
    pub chips: Vec<Chip>,
    pub label: String,
}

/// One drawn section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpSection {
    pub group: HelpGroup,
    pub rows: Vec<HelpRow>,
}

/// The row the nine worktree-select chords collapse into.
const WORKTREE_SELECT_FIRST: &str = "worktree.select.1";
const WORKTREE_SELECT_PREFIX: &str = "worktree.select.";

/// The platform's main modifier chip: `⌘` on macOS, `Ctrl` elsewhere.
fn mod_label(mac: bool) -> &'static str {
    if mac {
        "⌘"
    } else {
        "Ctrl"
    }
}

/// Whether `id` is one of the worktree-select chords drawn only through the first.
fn is_folded_select(id: &str) -> bool {
    id.strip_prefix(WORKTREE_SELECT_PREFIX)
        .is_some_and(|n| matches!(n, "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
}

/// Sections in [`HELP_GROUPS`] order, rows in table order; `worktree.select.2..9` dropped
/// and `worktree.select.1` drawn as `[mod, 1, –, 9]` / `Select worktree (1–9)`; empty
/// groups dropped.
pub fn help_rows(entries: &[HelpEntry], mac: bool) -> Vec<HelpSection> {
    HELP_GROUPS
        .into_iter()
        .filter_map(|group| {
            let rows: Vec<HelpRow> = entries
                .iter()
                .filter(|e| e.group == group && !is_folded_select(e.id))
                .map(|e| {
                    if e.id == WORKTREE_SELECT_FIRST {
                        HelpRow {
                            id: e.id,
                            chips: vec![
                                Chip::Key(mod_label(mac).into()),
                                Chip::Key("1".into()),
                                Chip::Dash,
                                Chip::Key("9".into()),
                            ],
                            label: "Select worktree (1–9)".into(),
                        }
                    } else {
                        HelpRow {
                            id: e.id,
                            chips: key_chips(e.keys, mac),
                            label: e.label.into(),
                        }
                    }
                })
                .collect();
            (!rows.is_empty()).then_some(HelpSection { group, rows })
        })
        .collect()
}

/// `keys` split on `+`, trimmed, through the symbol map; `Cmd` is `⌘` when `mac`, else
/// `Ctrl`.
pub fn key_chips(keys: &str, mac: bool) -> Vec<Chip> {
    keys.split('+')
        .map(str::trim)
        .map(|part| {
            let shown = match part {
                "Cmd" => mod_label(mac),
                "Up" => "↑",
                "Down" => "↓",
                "Left" => "←",
                "Right" => "→",
                "Plus" => "+",
                "Minus" => "−",
                other => other,
            };
            Chip::Key(shown.to_string())
        })
        .collect()
}

/// A cycle's direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Prev,
    Next,
}

/// The index `dir` moves to from `i` in a list of `len`, wrapping; from an unknown position
/// (`None`), forward is the first and backward the last.
fn step(i: Option<usize>, len: usize, dir: Dir) -> usize {
    match (i, dir) {
        (None, Dir::Next) => 0,
        (None, Dir::Prev) => len - 1,
        (Some(i), Dir::Next) => (i + 1) % len,
        (Some(i), Dir::Prev) => (i + len - 1) % len,
    }
}

/// React's `cycle`: the next or previous entry of `list` after `current`, wrapping. `None`
/// for an empty list.
pub fn cycle<'a>(list: &'a [String], current: Option<&str>, dir: Dir) -> Option<&'a str> {
    if list.is_empty() {
        return None;
    }
    let i = current.and_then(|c| list.iter().position(|n| n == c));
    Some(list[step(i, list.len(), dir)].as_str())
}

/// React's `cycleProject`: the next or previous project after `active`, wrapping; `None` with
/// fewer than two projects.
pub fn cycle_project<'a>(names: &'a [String], active: &str, dir: Dir) -> Option<&'a str> {
    if names.len() < 2 {
        return None;
    }
    let i = names.iter().position(|n| n == active);
    Some(names[step(i, names.len(), dir)].as_str())
}

/// What a binding does (React's `run`, one variant per row; the nine worktree jumps share one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    WorktreePrev,
    WorktreeNext,
    DiffOpen,
    SearchOpen,
    TerminalScrollUp,
    TerminalScrollDown,
    TerminalScrollToLive,
    FontIncrease,
    FontDecrease,
    FontReset,
    PerfToggle,
    HelpToggle,
    BoardDispatch,
    /// Jump to the `n`th available worktree, 1..=9.
    WorktreeSelect(u8),
    ProjectPrev,
    ProjectNext,
}

/// One row of the keymap (`keybindings.ts`'s `Keybinding`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub id: &'static str,
    /// React's notation: `Cmd+Shift+D`.
    pub keys: &'static str,
    pub label: &'static str,
    pub group: HelpGroup,
    /// Fires over a focused terminal or text field (React's `global`).
    pub global: bool,
    pub command: Command,
}

const fn row(
    id: &'static str,
    keys: &'static str,
    label: &'static str,
    global: bool,
    command: Command,
) -> Binding {
    Binding {
        id,
        keys,
        label,
        group: HelpGroup::Global,
        global,
        command,
    }
}

const fn select(n: u8, id: &'static str, keys: &'static str, label: &'static str) -> Binding {
    row(id, keys, label, true, Command::WorktreeSelect(n))
}

/// React's `DEFAULT_BINDINGS`, in its order, with its ids, keys and labels.
pub static DEFAULT_BINDINGS: &[Binding] = &[
    row(
        "worktree.prev",
        "Cmd+Up",
        "Previous worktree",
        true,
        Command::WorktreePrev,
    ),
    row(
        "worktree.next",
        "Cmd+Down",
        "Next worktree",
        true,
        Command::WorktreeNext,
    ),
    row(
        "diff.open",
        "Cmd+Shift+D",
        "Open diff view",
        true,
        Command::DiffOpen,
    ),
    row(
        "search.open",
        "Cmd+F",
        "Terminal search",
        false,
        Command::SearchOpen,
    ),
    row(
        "terminal.scrollUp",
        "Shift+PageUp",
        "Scroll terminal history up a page",
        false,
        Command::TerminalScrollUp,
    ),
    row(
        "terminal.scrollDown",
        "Shift+PageDown",
        "Scroll terminal history down a page",
        false,
        Command::TerminalScrollDown,
    ),
    row(
        "terminal.scrollToLive",
        "End",
        "Back to the live output (while scrolled into history)",
        false,
        Command::TerminalScrollToLive,
    ),
    row(
        "font.increase",
        "Cmd+Plus",
        "Increase font size",
        true,
        Command::FontIncrease,
    ),
    row(
        "font.decrease",
        "Cmd+Minus",
        "Decrease font size",
        true,
        Command::FontDecrease,
    ),
    row(
        "font.reset",
        "Cmd+0",
        "Reset font size",
        true,
        Command::FontReset,
    ),
    row(
        "perf.toggle",
        "Cmd+Shift+P",
        "Performance overlay",
        true,
        Command::PerfToggle,
    ),
    row(
        "help.toggle",
        "?",
        "Show keybinding help",
        false,
        Command::HelpToggle,
    ),
    Binding {
        group: HelpGroup::Board,
        ..row(
            "board.dispatch",
            "d",
            "Dispatch selected card",
            false,
            Command::BoardDispatch,
        )
    },
    select(1, "worktree.select.1", "Cmd+1", "Select worktree 1"),
    select(2, "worktree.select.2", "Cmd+2", "Select worktree 2"),
    select(3, "worktree.select.3", "Cmd+3", "Select worktree 3"),
    select(4, "worktree.select.4", "Cmd+4", "Select worktree 4"),
    select(5, "worktree.select.5", "Cmd+5", "Select worktree 5"),
    select(6, "worktree.select.6", "Cmd+6", "Select worktree 6"),
    select(7, "worktree.select.7", "Cmd+7", "Select worktree 7"),
    select(8, "worktree.select.8", "Cmd+8", "Select worktree 8"),
    select(9, "worktree.select.9", "Cmd+9", "Select worktree 9"),
    row(
        "project.prev",
        "Cmd+Left",
        "Previous project",
        true,
        Command::ProjectPrev,
    ),
    row(
        "project.next",
        "Cmd+Right",
        "Next project",
        true,
        Command::ProjectNext,
    ),
];

/// The row `id`.
#[cfg(test)]
pub fn binding(id: &str) -> Option<&'static Binding> {
    DEFAULT_BINDINGS.iter().find(|b| b.id == id)
}

/// What the rules read (React's `KeyCtx` data; its callbacks are [`Effect`]s).
#[derive(Clone, Copy, Debug)]
pub struct KeyCtx<'a> {
    pub view: ShellView,
    /// The selected worktree of the active project.
    pub selected: Option<&'a str>,
    /// The active project's available worktrees, in rail order.
    pub available: &'a [String],
    /// A board card is selected.
    pub has_selected_card: bool,
    /// Registry keys, in registry order.
    pub projects: &'a [String],
    /// The active project's registry key (`""` when none).
    pub active_project: &'a str,
}

/// What running a binding asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Select a worktree of the active project; the view stays.
    Select(String),
    /// Select a worktree of the active project and show Focus.
    SelectAndFocus(String),
    /// Open the diff view for a worktree of the active project.
    OpenDiff(String),
    /// Make a project (registry key) the active one.
    SwitchProject(String),
    FontIncrease,
    FontDecrease,
    FontReset,
    TogglePerf,
    ToggleHelp,
    /// Toggle the selected card's "Dispatch to…" menu.
    OpenCardMenu,
}

fn terminal_view(view: ShellView) -> bool {
    matches!(view, ShellView::Focus | ShellView::Grid)
}

impl Command {
    /// React's `when`: whether the binding applies now.
    pub fn when(self, c: &KeyCtx) -> bool {
        match self {
            Command::WorktreePrev | Command::WorktreeNext => c.available.len() > 1,
            Command::DiffOpen => terminal_view(c.view) && c.selected.is_some(),
            Command::SearchOpen => terminal_view(c.view),
            // Listed for the help only: the pane handles these keys itself.
            Command::TerminalScrollUp
            | Command::TerminalScrollDown
            | Command::TerminalScrollToLive => false,
            Command::FontIncrease
            | Command::FontDecrease
            | Command::FontReset
            | Command::PerfToggle
            | Command::HelpToggle => true,
            Command::BoardDispatch => c.view == ShellView::Board && c.has_selected_card,
            Command::WorktreeSelect(n) => c.available.len() >= usize::from(n),
            Command::ProjectPrev | Command::ProjectNext => c.projects.len() > 1,
        }
    }

    /// React's `run`: what the binding asks for, or `None` when it does nothing.
    pub fn run(self, c: &KeyCtx) -> Option<Effect> {
        let cycle_to = |dir| cycle(c.available, c.selected, dir).map(|n| Effect::Select(n.into()));
        let project = |dir| {
            cycle_project(c.projects, c.active_project, dir)
                .map(|k| Effect::SwitchProject(k.into()))
        };
        match self {
            Command::WorktreePrev => cycle_to(Dir::Prev),
            Command::WorktreeNext => cycle_to(Dir::Next),
            Command::DiffOpen => c.selected.map(|s| Effect::OpenDiff(s.into())),
            Command::SearchOpen
            | Command::TerminalScrollUp
            | Command::TerminalScrollDown
            | Command::TerminalScrollToLive => None,
            Command::FontIncrease => Some(Effect::FontIncrease),
            Command::FontDecrease => Some(Effect::FontDecrease),
            Command::FontReset => Some(Effect::FontReset),
            Command::PerfToggle => Some(Effect::TogglePerf),
            Command::HelpToggle => Some(Effect::ToggleHelp),
            Command::BoardDispatch => Some(Effect::OpenCardMenu),
            Command::WorktreeSelect(n) => usize::from(n)
                .checked_sub(1)
                .and_then(|i| c.available.get(i))
                .map(|name| Effect::SelectAndFocus(name.clone())),
            Command::ProjectPrev => project(Dir::Prev),
            Command::ProjectNext => project(Dir::Next),
        }
    }
}

/// React's notation (`Cmd+Shift+D`) in GPUI's keystroke spelling (`ctrl-shift-d`; `cmd-` when
/// `mac`). `Plus` is both `=` and `+`, React's "+ or =" rule.
#[cfg(test)]
pub fn keys_to_keystrokes(keys: &str, mac: bool) -> Vec<String> {
    let mut mods = String::new();
    let mut key = Vec::new();
    for part in keys.split('+').map(str::trim) {
        match part {
            "Cmd" => mods.push_str(if mac { "cmd-" } else { "ctrl-" }),
            "Shift" => mods.push_str("shift-"),
            "Plus" => key = vec!["=".to_string(), "+".to_string()],
            "Minus" => key = vec!["-".to_string()],
            other => key = vec![other.to_ascii_lowercase()],
        }
    }
    key.into_iter().map(|k| format!("{mods}{k}")).collect()
}

/// The help's entries: every row of [`DEFAULT_BINDINGS`], in order.
pub fn help_entries() -> Vec<HelpEntry> {
    DEFAULT_BINDINGS
        .iter()
        .map(|b| HelpEntry {
            id: b.id,
            keys: b.keys,
            label: b.label,
            group: b.group,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Chip {
        Chip::Key(s.into())
    }

    fn global(id: &'static str, keys: &'static str, label: &'static str) -> HelpEntry {
        HelpEntry {
            id,
            keys,
            label,
            group: HelpGroup::Global,
        }
    }

    fn selects() -> Vec<HelpEntry> {
        const IDS: [&str; 9] = [
            "worktree.select.1",
            "worktree.select.2",
            "worktree.select.3",
            "worktree.select.4",
            "worktree.select.5",
            "worktree.select.6",
            "worktree.select.7",
            "worktree.select.8",
            "worktree.select.9",
        ];
        IDS.into_iter()
            .map(|id| global(id, "Cmd+1", "Select worktree"))
            .collect()
    }

    fn ids(sections: &[HelpSection]) -> Vec<&'static str> {
        sections
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.id))
            .collect()
    }

    /// The nine chords draw as one range row where the first one sits.
    #[test]
    fn collapses_worktree_select_into_one_row_at_its_position() {
        let mut entries = vec![global("font.reset", "Cmd+0", "Reset font size")];
        entries.extend(selects());
        entries.push(global("help.toggle", "?", "Show keybinding help"));
        let sections = help_rows(&entries, false);
        assert_eq!(
            ids(&sections),
            ["font.reset", "worktree.select.1", "help.toggle"]
        );
        let row = &sections[0].rows[1];
        assert_eq!(row.chips, [key("Ctrl"), key("1"), Chip::Dash, key("9")]);
        assert_eq!(row.label, "Select worktree (1–9)");
    }

    /// Rows keep the table's order, not a sorted one; Global draws before Board.
    #[test]
    fn keeps_table_order() {
        let entries = [
            HelpEntry {
                id: "board.dispatch",
                keys: "Cmd+Enter",
                label: "Dispatch",
                group: HelpGroup::Board,
            },
            global("perf.toggle", "Cmd+Shift+P", "Performance overlay"),
            global("font.increase", "Cmd+Plus", "Increase font size"),
        ];
        let sections = help_rows(&entries, false);
        assert_eq!(
            sections.iter().map(|s| s.group).collect::<Vec<_>>(),
            [HelpGroup::Global, HelpGroup::Board]
        );
        assert_eq!(
            ids(&sections),
            ["perf.toggle", "font.increase", "board.dispatch"]
        );
        assert_eq!(sections[0].rows[0].label, "Performance overlay");
    }

    /// A group with no rows is not drawn.
    #[test]
    fn drops_an_empty_group() {
        let sections = help_rows(&[global("help.toggle", "?", "Show keybinding help")], false);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].group, HelpGroup::Global);
        assert!(help_rows(&[], false).is_empty());
    }

    /// Arrows, Plus and Minus draw as symbols; other keys as written.
    #[test]
    fn maps_symbols() {
        assert_eq!(key_chips("Cmd+Up", false), [key("Ctrl"), key("↑")]);
        assert_eq!(
            key_chips("Down + Left+Right", false),
            [key("↓"), key("←"), key("→")]
        );
        assert_eq!(key_chips("Cmd+Plus", false), [key("Ctrl"), key("+")]);
        assert_eq!(key_chips("Cmd+Minus", false), [key("Ctrl"), key("−")]);
        assert_eq!(
            key_chips("Shift+PageUp", false),
            [key("Shift"), key("PageUp")]
        );
        assert_eq!(key_chips("?", false), [key("?")]);
    }

    /// `Cmd` is the platform's main modifier, in chips and in the collapsed range row.
    #[test]
    fn uses_the_platform_modifier() {
        assert_eq!(
            key_chips("Cmd+Shift+P", true),
            [key("⌘"), key("Shift"), key("P")]
        );
        assert_eq!(
            key_chips("Cmd+Shift+P", false),
            [key("Ctrl"), key("Shift"), key("P")]
        );
        let mac = help_rows(&selects(), true);
        assert_eq!(mac[0].rows[0].chips[0], key("⌘"));
    }

    #[test]
    fn groups_have_their_labels() {
        assert_eq!(HelpGroup::Global.label(), "Global");
        assert_eq!(HelpGroup::Board.label(), "Board");
    }
}

/// Ports of `keybindings.test.ts`: `cycleProject`, the worktree-select, diff and perf rows,
/// the removed view rows, and the pane-key rows the window keymap never claims.
#[cfg(test)]
mod port_tests {
    use super::*;

    fn names() -> Vec<String> {
        ["alpha", "bravo", "charlie"].map(String::from).to_vec()
    }

    #[test]
    fn cycle_project_forward_wraps_last_to_first() {
        assert_eq!(cycle_project(&names(), "charlie", Dir::Next), Some("alpha"));
    }

    #[test]
    fn cycle_project_backward_wraps_first_to_last() {
        assert_eq!(cycle_project(&names(), "alpha", Dir::Prev), Some("charlie"));
    }

    #[test]
    fn cycle_project_forward_from_middle() {
        assert_eq!(cycle_project(&names(), "alpha", Dir::Next), Some("bravo"));
    }

    #[test]
    fn cycle_project_backward_from_middle() {
        assert_eq!(cycle_project(&names(), "charlie", Dir::Prev), Some("bravo"));
    }

    #[test]
    fn cycle_project_single_is_none() {
        let only = vec!["only".to_string()];
        assert_eq!(cycle_project(&only, "only", Dir::Next), None);
        assert_eq!(cycle_project(&only, "only", Dir::Prev), None);
    }

    #[test]
    fn cycle_project_empty_is_none() {
        assert_eq!(cycle_project(&[], "", Dir::Next), None);
    }

    #[test]
    fn cycle_project_unknown_forward_is_first() {
        assert_eq!(cycle_project(&names(), "unknown", Dir::Next), Some("alpha"));
    }

    #[test]
    fn cycle_project_unknown_backward_is_last() {
        assert_eq!(
            cycle_project(&names(), "unknown", Dir::Prev),
            Some("charlie")
        );
    }

    /// A context with nothing selected, no worktrees and no projects, in Focus.
    struct Ctx {
        view: ShellView,
        selected: Option<&'static str>,
        available: Vec<String>,
        has_selected_card: bool,
        projects: Vec<String>,
        active_project: &'static str,
    }

    impl Ctx {
        fn new() -> Self {
            Ctx {
                view: ShellView::Focus,
                selected: None,
                available: Vec::new(),
                has_selected_card: false,
                projects: Vec::new(),
                active_project: "",
            }
        }

        fn get(&self) -> KeyCtx<'_> {
            KeyCtx {
                view: self.view,
                selected: self.selected,
                available: &self.available,
                has_selected_card: self.has_selected_card,
                projects: &self.projects,
                active_project: self.active_project,
            }
        }
    }

    fn row(id: &str) -> &'static Binding {
        binding(id).unwrap_or_else(|| panic!("no binding {id}"))
    }

    /// `perf.toggle` is a global Ctrl/Cmd+Shift+P row.
    #[test]
    fn perf_toggle_is_a_global_ctrl_shift_p_row() {
        let b = row("perf.toggle");
        assert!(b.global);
        assert_eq!(b.keys, "Cmd+Shift+P");
        assert_eq!(keys_to_keystrokes(b.keys, false), ["ctrl-shift-p"]);
    }

    /// Running `perf.toggle` toggles the overlay.
    #[test]
    fn perf_toggle_runs_toggle_perf() {
        let c = Ctx::new();
        assert_eq!(
            row("perf.toggle").command.run(&c.get()),
            Some(Effect::TogglePerf)
        );
    }

    /// `diff.open` opens the selected worktree's diff.
    #[test]
    fn diff_open_opens_the_selected_worktree() {
        let mut c = Ctx::new();
        c.selected = Some("bravo");
        let cmd = row("diff.open").command;
        assert!(cmd.when(&c.get()));
        assert_eq!(cmd.run(&c.get()), Some(Effect::OpenDiff("bravo".into())));
    }

    /// `diff.open` is off with no selection, or outside Focus and Grid.
    #[test]
    fn diff_open_needs_a_selection_and_a_terminal_view() {
        let cmd = row("diff.open").command;
        let c = Ctx::new();
        assert!(!cmd.when(&c.get()));
        let mut c = Ctx::new();
        c.view = ShellView::Board;
        c.selected = Some("bravo");
        assert!(!cmd.when(&c.get()));
        c.view = ShellView::Grid;
        assert!(cmd.when(&c.get()));
    }

    fn three() -> Ctx {
        let mut c = Ctx::new();
        c.available = names();
        c
    }

    /// Ctrl+2 selects the second worktree and shows Focus.
    #[test]
    fn select_two_selects_the_second_and_focuses() {
        let c = three();
        assert_eq!(
            row("worktree.select.2").command.run(&c.get()),
            Some(Effect::SelectAndFocus("bravo".into()))
        );
    }

    /// Ctrl+1 selects the first.
    #[test]
    fn select_one_selects_the_first_and_focuses() {
        let c = three();
        assert_eq!(
            row("worktree.select.1").command.run(&c.get()),
            Some(Effect::SelectAndFocus("alpha".into()))
        );
    }

    /// Ctrl+4 is off with three worktrees.
    #[test]
    fn select_four_is_off_with_three_worktrees() {
        assert!(!row("worktree.select.4").command.when(&three().get()));
    }

    /// Ctrl+3 is on with three worktrees.
    #[test]
    fn select_three_is_on_with_three_worktrees() {
        assert!(row("worktree.select.3").command.when(&three().get()));
    }

    /// The table has all nine select rows.
    #[test]
    fn all_nine_select_rows_exist() {
        for n in 1..=9 {
            let b = row(&format!("worktree.select.{n}"));
            assert_eq!(b.command, Command::WorktreeSelect(n));
        }
    }

    #[test]
    fn no_view_board_row() {
        assert!(binding("view.board").is_none());
    }

    #[test]
    fn no_view_focus_row() {
        assert!(binding("view.focus").is_none());
    }

    #[test]
    fn no_view_grid_row() {
        assert!(binding("view.grid").is_none());
    }

    const VIEWS: [ShellView; 3] = [ShellView::Focus, ShellView::Grid, ShellView::Board];

    fn listed_never_on(id: &str) {
        let b = row(id);
        assert!(!b.global, "{id}");
        for view in VIEWS {
            let mut c = Ctx::new();
            c.view = view;
            assert!(!b.command.when(&c.get()), "{id} in {view:?}");
            assert_eq!(b.command.run(&c.get()), None);
        }
    }

    /// The page keys are listed, not global, and never on: the pane takes them.
    #[test]
    fn page_rows_are_listed_not_global_and_never_on() {
        listed_never_on("terminal.scrollUp");
        listed_never_on("terminal.scrollDown");
    }

    /// End is listed, not global, and never on.
    #[test]
    fn end_row_is_listed_not_global_and_never_on() {
        assert_eq!(row("terminal.scrollToLive").keys, "End");
        listed_never_on("terminal.scrollToLive");
    }
}

/// The table and the binding rules beyond the ports.
#[cfg(test)]
mod table_tests {
    use super::*;

    fn ids() -> Vec<&'static str> {
        DEFAULT_BINDINGS.iter().map(|b| b.id).collect()
    }

    /// React's 24 rows, in order.
    #[test]
    fn the_table_is_reacts_in_order() {
        let mut want = vec![
            "worktree.prev",
            "worktree.next",
            "diff.open",
            "search.open",
            "terminal.scrollUp",
            "terminal.scrollDown",
            "terminal.scrollToLive",
            "font.increase",
            "font.decrease",
            "font.reset",
            "perf.toggle",
            "help.toggle",
            "board.dispatch",
        ];
        let selects: Vec<String> = (1..=9).map(|n| format!("worktree.select.{n}")).collect();
        want.extend(selects.iter().map(String::as_str));
        want.extend(["project.prev", "project.next"]);
        assert_eq!(ids(), want);
    }

    /// Keys, labels, groups and the global flag, verbatim from React.
    #[test]
    fn rows_carry_reacts_keys_labels_and_flags() {
        let b = |id| binding(id).unwrap();
        let cases = [
            ("worktree.prev", "Cmd+Up", "Previous worktree", true),
            ("worktree.next", "Cmd+Down", "Next worktree", true),
            ("diff.open", "Cmd+Shift+D", "Open diff view", true),
            ("search.open", "Cmd+F", "Terminal search", false),
            ("font.increase", "Cmd+Plus", "Increase font size", true),
            ("font.decrease", "Cmd+Minus", "Decrease font size", true),
            ("font.reset", "Cmd+0", "Reset font size", true),
            ("help.toggle", "?", "Show keybinding help", false),
            ("board.dispatch", "d", "Dispatch selected card", false),
            ("worktree.select.7", "Cmd+7", "Select worktree 7", true),
            ("project.prev", "Cmd+Left", "Previous project", true),
            ("project.next", "Cmd+Right", "Next project", true),
        ];
        for (id, keys, label, global) in cases {
            assert_eq!(
                (b(id).keys, b(id).label, b(id).global),
                (keys, label, global),
                "{id}"
            );
        }
        for r in DEFAULT_BINDINGS {
            let want = if r.id == "board.dispatch" {
                HelpGroup::Board
            } else {
                HelpGroup::Global
            };
            assert_eq!(r.group, want, "{}", r.id);
        }
    }

    fn ctx<'a>(available: &'a [String], selected: Option<&'a str>) -> KeyCtx<'a> {
        KeyCtx {
            view: ShellView::Focus,
            selected,
            available,
            has_selected_card: false,
            projects: &[],
            active_project: "",
        }
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// Ctrl+Up/Down cycle the available worktrees (with more than one), wrapping, and only
    /// select: the view stays.
    #[test]
    fn worktree_cycle_selects_without_changing_the_view() {
        let wts = list(&["alpha", "bravo", "charlie"]);
        let c = ctx(&wts, Some("charlie"));
        assert!(Command::WorktreeNext.when(&c));
        assert_eq!(
            Command::WorktreeNext.run(&c),
            Some(Effect::Select("alpha".into()))
        );
        assert_eq!(
            Command::WorktreePrev.run(&c),
            Some(Effect::Select("bravo".into()))
        );
        let none = ctx(&wts, None);
        assert_eq!(
            Command::WorktreeNext.run(&none),
            Some(Effect::Select("alpha".into()))
        );
        assert_eq!(
            Command::WorktreePrev.run(&none),
            Some(Effect::Select("charlie".into()))
        );
        let one = list(&["alpha"]);
        assert!(!Command::WorktreeNext.when(&ctx(&one, Some("alpha"))));
        assert!(!Command::WorktreePrev.when(&ctx(&[], None)));
    }

    /// Ctrl+Left/Right switch project with more than one, wrapping.
    #[test]
    fn project_cycle_switches_with_two_or_more() {
        let projects = list(&["proj", "other-proj"]);
        let c = KeyCtx {
            projects: &projects,
            active_project: "other-proj",
            ..ctx(&[], None)
        };
        assert!(Command::ProjectNext.when(&c));
        assert_eq!(
            Command::ProjectNext.run(&c),
            Some(Effect::SwitchProject("proj".into()))
        );
        assert_eq!(
            Command::ProjectPrev.run(&c),
            Some(Effect::SwitchProject("proj".into()))
        );
        let one = list(&["proj"]);
        let c = KeyCtx {
            projects: &one,
            active_project: "proj",
            ..ctx(&[], None)
        };
        assert!(!Command::ProjectNext.when(&c));
    }

    /// `d` opens the card menu only on the board with a card selected.
    #[test]
    fn board_dispatch_needs_the_board_and_a_selected_card() {
        let mut c = ctx(&[], None);
        assert!(!Command::BoardDispatch.when(&c));
        c.has_selected_card = true;
        assert!(!Command::BoardDispatch.when(&c));
        c.view = ShellView::Board;
        assert!(Command::BoardDispatch.when(&c));
        assert_eq!(Command::BoardDispatch.run(&c), Some(Effect::OpenCardMenu));
    }

    /// The help, font and perf rows are always on.
    #[test]
    fn help_font_and_perf_are_always_on() {
        let c = ctx(&[], None);
        for (cmd, effect) in [
            (Command::HelpToggle, Effect::ToggleHelp),
            (Command::FontIncrease, Effect::FontIncrease),
            (Command::FontDecrease, Effect::FontDecrease),
            (Command::FontReset, Effect::FontReset),
            (Command::PerfToggle, Effect::TogglePerf),
        ] {
            assert!(cmd.when(&c), "{cmd:?}");
            assert_eq!(cmd.run(&c), Some(effect));
        }
    }

    /// Search is on in Focus and Grid, but the pane does the work: nothing to run.
    #[test]
    fn search_is_on_in_terminal_views_and_runs_nothing() {
        let mut c = ctx(&[], None);
        assert!(Command::SearchOpen.when(&c));
        assert_eq!(Command::SearchOpen.run(&c), None);
        c.view = ShellView::Board;
        assert!(!Command::SearchOpen.when(&c));
    }

    /// React's `cycle`, which (unlike `cycleProject`) cycles a single entry onto itself.
    #[test]
    fn cycle_handles_empty_single_and_unknown() {
        assert_eq!(cycle(&[], None, Dir::Next), None);
        let one = list(&["alpha"]);
        assert_eq!(cycle(&one, Some("alpha"), Dir::Next), Some("alpha"));
        let wts = list(&["alpha", "bravo"]);
        assert_eq!(cycle(&wts, Some("gone"), Dir::Prev), Some("bravo"));
    }

    /// React's notation in GPUI's spelling, per platform.
    #[test]
    fn keys_convert_to_gpui_keystrokes() {
        let k = |keys| keys_to_keystrokes(keys, false);
        assert_eq!(k("Cmd+Up"), ["ctrl-up"]);
        assert_eq!(k("Cmd+Down"), ["ctrl-down"]);
        assert_eq!(k("Cmd+Left"), ["ctrl-left"]);
        assert_eq!(k("Cmd+Right"), ["ctrl-right"]);
        assert_eq!(k("Cmd+Shift+D"), ["ctrl-shift-d"]);
        assert_eq!(k("Cmd+F"), ["ctrl-f"]);
        assert_eq!(k("Shift+PageUp"), ["shift-pageup"]);
        assert_eq!(k("Shift+PageDown"), ["shift-pagedown"]);
        assert_eq!(k("End"), ["end"]);
        assert_eq!(k("Cmd+Plus"), ["ctrl-=", "ctrl-+"]);
        assert_eq!(k("Cmd+Minus"), ["ctrl--"]);
        assert_eq!(k("Cmd+0"), ["ctrl-0"]);
        assert_eq!(k("?"), ["?"]);
        assert_eq!(k("d"), ["d"]);
        assert_eq!(keys_to_keystrokes("Cmd+Shift+P", true), ["cmd-shift-p"]);
        assert_eq!(keys_to_keystrokes("Cmd+Plus", true), ["cmd-=", "cmd-+"]);
    }

    /// The help lists every row, in table order, the Board row last in its own group.
    #[test]
    fn help_entries_follow_the_table() {
        let entries = help_entries();
        assert_eq!(entries.len(), 24);
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), ids());
        let sections = help_rows(&entries, false);
        assert_eq!(
            sections.iter().map(|s| s.group).collect::<Vec<_>>(),
            [HelpGroup::Global, HelpGroup::Board]
        );
        assert_eq!(sections[0].rows.len(), 15);
        assert_eq!(sections[1].rows[0].id, "board.dispatch");
        assert_eq!(sections[1].rows[0].chips, [Chip::Key("d".into())]);
    }
}
