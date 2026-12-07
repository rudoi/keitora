//! The rail's two menus as rows (`WorktreeMenu` and `ProjectMenu` in
//! `src/components/Rail.tsx`): every entry with its label, separators and heading, and
//! why an entry is disabled. The app draws these rows as a popup menu.

use crate::board::lane_state::{
    action_disabled_reason, session_item_disabled_reason, worktree_menu_items, LaneAction,
    WorktreeMenuItem,
};
use crate::rail::drive_badge::{drive_menu_disabled_reason, LaneDrive};
use keitora_surfaces::providers::{cli_title, ByCli};
use keitora_surfaces::rules;
use keitora_surfaces::types::CliKind;

/// How an entry's label is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emphasis {
    Normal,
    /// The inactive lane's "Focus" (medium weight, primary text).
    Strong,
    /// "Remove project…" (the urgent colour).
    Danger,
}

/// One row of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuRow<I> {
    /// A small upper-cased heading; `title` is its tooltip.
    Heading {
        text: String,
        title: String,
    },
    Separator,
    Entry {
        item: I,
        label: String,
        /// `Some` disables the entry and is its tooltip.
        disabled: Option<String>,
        emphasis: Emphasis,
    },
}

impl<I: Copy> MenuRow<I> {
    /// The entry's item, when the row is an entry.
    #[cfg(test)]
    pub fn item(&self) -> Option<I> {
        match self {
            MenuRow::Entry { item, .. } => Some(*item),
            _ => None,
        }
    }
}

/// A worktree menu entry's label (`WORKTREE_ITEM_LABEL`, plus the provider moves).
pub fn worktree_item_label(item: WorktreeMenuItem) -> String {
    use crate::rail::drive_badge::DriveMenuItem as D;
    match item {
        WorktreeMenuItem::Focus => "Focus".into(),
        WorktreeMenuItem::Restart => "Restart session".into(),
        WorktreeMenuItem::Fresh => "Start fresh conversation".into(),
        WorktreeMenuItem::Terminate => "Terminate session".into(),
        WorktreeMenuItem::Launch => "Launch".into(),
        WorktreeMenuItem::LaunchFresh => "Launch fresh".into(),
        WorktreeMenuItem::Transfer(to) => format!("Transfer to {}", cli_title(to)),
        WorktreeMenuItem::Switch(to) => format!("Switch to {}", cli_title(to)),
        WorktreeMenuItem::Drive(D::TakeOver) => "Take over".into(),
        WorktreeMenuItem::Drive(D::PauseDriver) => "Pause driver".into(),
        WorktreeMenuItem::Drive(D::ResumeDriver) => "Resume driver".into(),
        WorktreeMenuItem::Drive(D::Release) => "Release".into(),
    }
}

/// What the worktree menu is opened on.
#[derive(Clone, Copy, Debug)]
pub struct WorktreeMenuInput<'a> {
    /// The lane's project registry key.
    pub project_key: &'a str,
    pub name: &'a str,
    pub cli: CliKind,
    pub terminated: bool,
    /// The lane's project is not the active one.
    pub inactive: bool,
    pub drive: Option<&'a LaneDrive>,
    /// Which providers are installed.
    pub available: &'a ByCli<bool>,
    /// A transfer or switch is already in flight for this worktree.
    pub transfer_busy: bool,
}

/// Why a worktree menu entry is disabled, or `None`.
pub fn worktree_item_disabled_reason(
    item: WorktreeMenuItem,
    drive: Option<&LaneDrive>,
    available: &ByCli<bool>,
    transfer_busy: bool,
) -> Option<String> {
    match item {
        WorktreeMenuItem::Transfer(to) => {
            action_disabled_reason(LaneAction::Transfer, to, available, transfer_busy)
        }
        WorktreeMenuItem::Switch(to) => {
            action_disabled_reason(LaneAction::Switch, to, available, transfer_busy)
        }
        WorktreeMenuItem::Drive(d) => {
            drive.and_then(|lane| drive_menu_disabled_reason(d, lane).map(str::to_string))
        }
        _ => session_item_disabled_reason(item, transfer_busy).map(str::to_string),
    }
}

/// The worktree menu's rows: a heading naming the lane on an inactive project's lane, then
/// the entries of `worktree_menu_items`, with a separator after "Focus" and before the
/// drive entries.
pub fn worktree_menu_rows(i: &WorktreeMenuInput<'_>) -> Vec<MenuRow<WorktreeMenuItem>> {
    let mut rows = Vec::new();
    if i.inactive {
        let text = format!("{} / {}", i.project_key, i.name);
        rows.push(MenuRow::Heading {
            title: text.clone(),
            text,
        });
    }
    for item in worktree_menu_items(i.cli, i.terminated, i.inactive, i.drive) {
        if matches!(
            item,
            WorktreeMenuItem::Drive(crate::rail::drive_badge::DriveMenuItem::TakeOver)
        ) {
            rows.push(MenuRow::Separator);
        }
        rows.push(MenuRow::Entry {
            item,
            label: worktree_item_label(item),
            disabled: worktree_item_disabled_reason(item, i.drive, i.available, i.transfer_busy),
            emphasis: if item == WorktreeMenuItem::Focus {
                Emphasis::Strong
            } else {
                Emphasis::Normal
            },
        });
        if item == WorktreeMenuItem::Focus {
            rows.push(MenuRow::Separator);
        }
    }
    rows
}

/// One entry of the project menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProjectMenuItem {
    NewWorktree,
    Reveal,
    CollapseOthers,
    ExpandAll,
    Remove,
}

/// The reveal entry's label on each platform (`REVEAL_LABEL`).
pub fn reveal_label(os: &str) -> &'static str {
    match os {
        "macos" => "Reveal in Finder",
        "windows" => "Show in Explorer",
        _ => "Reveal in file manager",
    }
}

/// The project menu's rows: the project's key as a heading (its root as the tooltip),
/// New worktree… and reveal, then Collapse others and Expand all, then Remove project…,
/// disabled with the seam's reason when it would be refused (`active` is the active
/// project's registry key).
pub fn project_menu_rows(
    key: &str,
    root: &str,
    active: Option<&str>,
    os: &str,
) -> Vec<MenuRow<ProjectMenuItem>> {
    let entry = |item, label: &str| MenuRow::Entry {
        item,
        label: label.to_string(),
        disabled: None,
        emphasis: Emphasis::Normal,
    };
    vec![
        MenuRow::Heading {
            text: key.to_string(),
            title: root.to_string(),
        },
        entry(ProjectMenuItem::NewWorktree, "New worktree…"),
        entry(ProjectMenuItem::Reveal, reveal_label(os)),
        MenuRow::Separator,
        entry(ProjectMenuItem::CollapseOthers, "Collapse others"),
        entry(ProjectMenuItem::ExpandAll, "Expand all"),
        MenuRow::Separator,
        MenuRow::Entry {
            item: ProjectMenuItem::Remove,
            label: "Remove project…".into(),
            disabled: rules::remove_project_refusal(key, active),
            emphasis: Emphasis::Danger,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::drive_badge::DriveMenuItem;
    use CliKind::*;
    use WorktreeMenuItem as M;

    fn avail(codex: bool, antigravity: bool) -> ByCli<bool> {
        ByCli {
            claude: true,
            codex,
            antigravity,
        }
    }

    fn input<'a>(cli: CliKind, available: &'a ByCli<bool>) -> WorktreeMenuInput<'a> {
        WorktreeMenuInput {
            project_key: "my-game",
            name: "alpha",
            cli,
            terminated: false,
            inactive: false,
            drive: None,
            available,
            transfer_busy: false,
        }
    }

    /// Rows as `(label, enabled)`, with `---` for a separator and `# text` for a heading.
    fn flat<I>(rows: &[MenuRow<I>]) -> Vec<(String, bool)> {
        rows.iter()
            .map(|r| match r {
                MenuRow::Heading { text, .. } => (format!("# {text}"), false),
                MenuRow::Separator => ("---".into(), false),
                MenuRow::Entry {
                    label, disabled, ..
                } => (label.clone(), disabled.is_none()),
            })
            .collect()
    }

    fn s(v: &[(&str, bool)]) -> Vec<(String, bool)> {
        v.iter().map(|(l, e)| (l.to_string(), *e)).collect()
    }

    #[test]
    fn a_live_claude_lane_offers_restart_moves_and_terminate() {
        let a = avail(true, false);
        let rows = worktree_menu_rows(&input(Claude, &a));
        assert_eq!(
            flat(&rows),
            s(&[
                ("Restart session", true),
                ("Start fresh conversation", true),
                ("Transfer to Codex", true),
                ("Switch to Antigravity", false),
                ("Terminate session", true),
            ])
        );
        let reason = match &rows[3] {
            MenuRow::Entry { disabled, .. } => disabled.clone(),
            _ => None,
        };
        assert_eq!(reason.as_deref(), Some("Antigravity isn't installed"));
    }

    #[test]
    fn a_terminated_lane_offers_only_launch() {
        let a = avail(true, true);
        let i = WorktreeMenuInput {
            terminated: true,
            ..input(Antigravity, &a)
        };
        assert_eq!(
            flat(&worktree_menu_rows(&i)),
            s(&[("Launch", true), ("Launch fresh", true)])
        );
    }

    #[test]
    fn an_inactive_lane_leads_with_a_heading_and_focus() {
        let a = avail(true, true);
        let i = WorktreeMenuInput {
            inactive: true,
            project_key: "shared-tools",
            name: "main",
            ..input(Codex, &a)
        };
        let rows = worktree_menu_rows(&i);
        assert_eq!(
            flat(&rows)[..3],
            s(&[
                ("# shared-tools / main", false),
                ("Focus", true),
                ("---", false)
            ])[..]
        );
        assert!(matches!(
            rows[1],
            MenuRow::Entry {
                emphasis: Emphasis::Strong,
                ..
            }
        ));
        // Codex transfers to Claude and switches to Antigravity.
        assert_eq!(rows[4].item(), Some(M::Fresh));
        assert_eq!(rows[5].item(), Some(M::Transfer(Claude)));
        assert_eq!(rows[6].item(), Some(M::Switch(Antigravity)));
    }

    #[test]
    fn a_driven_lane_ends_with_the_drive_entries_after_a_separator() {
        let a = avail(true, true);
        let drive = LaneDrive {
            driven_by: Some("bravo".into()),
            drives: vec![],
            pending_prompts: 0,
            paused: false,
            brokered: false,
            escalated_reason: None,
        };
        let i = WorktreeMenuInput {
            drive: Some(&drive),
            ..input(Codex, &a)
        };
        let f = flat(&worktree_menu_rows(&i));
        assert_eq!(
            f[f.len() - 4..],
            s(&[
                ("---", false),
                ("Take over", false),
                ("Pause driver", true),
                ("Release", true),
            ])[..]
        );
        assert_eq!(
            worktree_item_disabled_reason(
                M::Drive(DriveMenuItem::TakeOver),
                Some(&drive),
                &a,
                false
            )
            .as_deref(),
            Some("No pending prompts")
        );
        let paused = LaneDrive {
            paused: true,
            pending_prompts: 2,
            ..drive
        };
        let i = WorktreeMenuInput {
            drive: Some(&paused),
            ..input(Codex, &a)
        };
        let f = flat(&worktree_menu_rows(&i));
        assert_eq!(f[f.len() - 3], ("Take over".to_string(), true));
        assert_eq!(f[f.len() - 2], ("Resume driver".to_string(), true));
    }

    #[test]
    fn a_busy_transfer_disables_the_session_killers_and_the_moves() {
        let a = avail(true, true);
        let i = WorktreeMenuInput {
            transfer_busy: true,
            ..input(Claude, &a)
        };
        let rows = worktree_menu_rows(&i);
        assert!(flat(&rows).iter().all(|(_, enabled)| !enabled));
        assert_eq!(
            worktree_item_disabled_reason(M::Transfer(Codex), None, &a, true).as_deref(),
            Some("A transfer is already in progress")
        );
        assert_eq!(
            worktree_item_disabled_reason(M::Terminate, None, &a, true).as_deref(),
            Some("A transfer or switch is in progress")
        );
    }

    #[test]
    fn labels_match_the_react_menu() {
        assert_eq!(worktree_item_label(M::LaunchFresh), "Launch fresh");
        assert_eq!(
            worktree_item_label(M::Transfer(Claude)),
            "Transfer to Claude"
        );
        assert_eq!(
            worktree_item_label(M::Drive(DriveMenuItem::ResumeDriver)),
            "Resume driver"
        );
    }

    #[test]
    fn the_project_menu_lists_every_entry_in_order() {
        let rows = project_menu_rows("proj", "D:/repos/proj", Some("my-game"), "windows");
        assert_eq!(
            flat(&rows),
            s(&[
                ("# proj", false),
                ("New worktree…", true),
                ("Show in Explorer", true),
                ("---", false),
                ("Collapse others", true),
                ("Expand all", true),
                ("---", false),
                ("Remove project…", true),
            ])
        );
        assert!(matches!(
            &rows[0],
            MenuRow::Heading { title, .. } if title == "D:/repos/proj"
        ));
    }

    #[test]
    fn the_active_project_cannot_be_removed() {
        let rows = project_menu_rows("my-game", "D:/repos/my-game", Some("my-game"), "linux");
        match rows.last() {
            Some(MenuRow::Entry {
                disabled, emphasis, ..
            }) => {
                assert_eq!(disabled.as_deref(), Some("Switch to another project first"));
                assert_eq!(*emphasis, Emphasis::Danger);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            matches!(&rows[2], MenuRow::Entry { label, .. } if label == "Reveal in file manager")
        );
    }

    #[test]
    fn reveal_labels_per_platform() {
        assert_eq!(reveal_label("macos"), "Reveal in Finder");
        assert_eq!(reveal_label("windows"), "Show in Explorer");
        assert_eq!(reveal_label("linux"), "Reveal in file manager");
    }
}
