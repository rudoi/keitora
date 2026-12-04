//! Accessible names for the rail, the board and the pane, as the earlier TypeScript app spelled them
//! (`ProjectGroup.tsx`, `Lane.tsx`, `LaneHeader.tsx`, `Inspector.tsx`, `TerminalPane.tsx`).
//! The group header's own name is `group_aria_label` (the app's `rail::group_view`); a health
//! glyph's is [`crate::settings::health_rows::glyph_label`].

/// The lane shell button's verb: React's `SHELL_LABEL` (`Lane.tsx`).
pub fn shell_label() -> &'static str {
    if cfg!(windows) {
        "Open PowerShell"
    } else {
        "Open terminal"
    }
}

/// A group header's drag grip: `Reorder {key}`.
pub fn reorder(key: &str) -> String {
    format!("Reorder {key}")
}

/// A group header's +: `New worktree in {key}`.
pub fn new_worktree(key: &str) -> String {
    format!("New worktree in {key}")
}

/// A group header's ⋯ (it opens the project menu): `{key} actions`.
pub fn group_actions(key: &str) -> String {
    format!("{key} actions")
}

/// A group's lane list (`role="group"`): `{key} worktrees`.
pub fn group_body(key: &str) -> String {
    format!("{key} worktrees")
}

/// A lane's folder button: `Open folder for {name}`.
pub fn lane_folder(name: &str) -> String {
    format!("Open folder for {name}")
}

/// A lane's shell button: `{SHELL_LABEL} in {name}`.
pub fn lane_shell(name: &str) -> String {
    format!("{} in {name}", shell_label())
}

/// A lane's diff button: `View diff for {name}`.
pub fn lane_diff(name: &str) -> String {
    format!("View diff for {name}")
}

/// A board side lane's collapse toggle (`LaneHeader.tsx`).
pub fn lane_collapse(collapsed: bool) -> &'static str {
    if collapsed {
        "Expand lane"
    } else {
        "Collapse lane"
    }
}

/// The task inspector's collapse toggle (`Inspector.tsx`).
pub fn inspector_toggle(collapsed: bool) -> &'static str {
    if collapsed {
        "Expand inspector"
    } else {
        "Collapse inspector"
    }
}

/// A terminal pane, so a screen reader says which one has the keyboard: `{worktree}
/// terminal, {project}` (React's xterm says only "Terminal input"; the GPUI pane names its
/// lane). A lane key without a project (`main`) is just `{worktree} terminal`.
pub fn pane(lane: &str) -> String {
    match lane.split_once('/') {
        Some((project, worktree)) => format!("{worktree} terminal, {project}"),
        None => format!("{lane} terminal"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_controls_name_their_project() {
        assert_eq!(reorder("my-game"), "Reorder my-game");
        assert_eq!(new_worktree("my-game"), "New worktree in my-game");
        assert_eq!(group_actions("my-game"), "my-game actions");
        assert_eq!(group_body("my-game"), "my-game worktrees");
    }

    #[test]
    fn lane_buttons_name_their_worktree() {
        assert_eq!(lane_folder("alpha"), "Open folder for alpha");
        assert_eq!(lane_diff("alpha"), "View diff for alpha");
        let shell = lane_shell("alpha");
        if cfg!(windows) {
            assert_eq!(shell, "Open PowerShell in alpha");
        } else {
            assert_eq!(shell, "Open terminal in alpha");
        }
    }

    #[test]
    fn toggles_say_what_a_press_does() {
        assert_eq!(lane_collapse(true), "Expand lane");
        assert_eq!(lane_collapse(false), "Collapse lane");
        assert_eq!(inspector_toggle(true), "Expand inspector");
        assert_eq!(inspector_toggle(false), "Collapse inspector");
    }

    #[test]
    fn a_pane_says_its_worktree_then_its_project() {
        assert_eq!(pane("proj/main"), "main terminal, proj");
        assert_eq!(pane("my-game/feature/x"), "feature/x terminal, my-game");
        assert_eq!(pane("main"), "main terminal");
    }
}
