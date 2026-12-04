//! Lane state shared by the rail's lane rows, group summaries and the worktree menu
//! (`src/lib/laneState.ts`).

use crate::rail::drive_badge::{drive_menu_items, is_quiet_waiting, DriveMenuItem, LaneDrive};
use keitora_surfaces::providers::{cli_title, switch_targets, transfer_targets, ByCli};
use keitora_surfaces::types::{AttentionKind, CliKind, SessionState, WorktreeSession};

/// A lane block's (and summary dot's) colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DotState {
    Idle,
    Busy,
    Waiting,
    Brokered,
    Offline,
    Working,
    Terminated,
}

impl DotState {
    /// The CSS class name: `idle`, `busy`, … `terminated`.
    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            DotState::Idle => "idle",
            DotState::Busy => "busy",
            DotState::Waiting => "waiting",
            DotState::Brokered => "brokered",
            DotState::Offline => "offline",
            DotState::Working => "working",
            DotState::Terminated => "terminated",
        }
    }
}

impl From<SessionState> for DotState {
    fn from(s: SessionState) -> Self {
        match s {
            SessionState::Idle => DotState::Idle,
            SessionState::Busy => DotState::Busy,
            SessionState::Waiting => DotState::Waiting,
            SessionState::Offline => DotState::Offline,
        }
    }
}

/// The colour of a worktree's status block. Terminated wins over everything, then a
/// brokered (quiet) wait, then a `waiting` attention, then a running build, then the live
/// session state, then the filesystem status. A `finished` attention deliberately falls
/// through to the live state.
pub fn block_state_cls(
    attn: Option<AttentionKind>,
    session: Option<&WorktreeSession>,
    available: bool,
    building: bool,
    terminated: bool,
) -> DotState {
    if terminated {
        return DotState::Terminated;
    }
    if is_quiet_waiting(session) {
        return DotState::Brokered;
    }
    if attn == Some(AttentionKind::Waiting) {
        return DotState::Waiting;
    }
    if building {
        return DotState::Working;
    }
    if let Some(s) = session {
        return s.state.into();
    }
    if available {
        DotState::Idle
    } else {
        DotState::Offline
    }
}

/// Whether a status block animates: only for a blocking `waiting` attention.
pub fn block_animates(attn: Option<AttentionKind>) -> bool {
    attn == Some(AttentionKind::Waiting)
}

/// The class list of a lane's status block (kept for parity with the earlier CSS).
#[cfg(test)]
pub fn block_class_name(block_state: DotState, animates: bool, pulse: bool, stale: bool) -> String {
    let mut parts = vec!["wt-block", block_state.as_str()];
    if animates {
        parts.push("attn");
    }
    if animates && pulse {
        parts.push("pulse");
    }
    if stale {
        parts.push("is-stale");
    }
    parts.join(" ")
}

/// One entry of the worktree context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorktreeMenuItem {
    Focus,
    Restart,
    Fresh,
    Terminate,
    Launch,
    LaunchFresh,
    Transfer(CliKind),
    Switch(CliKind),
    Drive(DriveMenuItem),
}

impl WorktreeMenuItem {
    /// The TS `kind`.
    #[cfg(test)]
    pub fn kind(self) -> &'static str {
        match self {
            WorktreeMenuItem::Focus => "focus",
            WorktreeMenuItem::Restart => "restart",
            WorktreeMenuItem::Fresh => "fresh",
            WorktreeMenuItem::Terminate => "terminate",
            WorktreeMenuItem::Launch => "launch",
            WorktreeMenuItem::LaunchFresh => "launch-fresh",
            WorktreeMenuItem::Transfer(_) => "transfer",
            WorktreeMenuItem::Switch(_) => "switch",
            WorktreeMenuItem::Drive(d) => d.as_str(),
        }
    }
}

/// A stable key for a menu entry (also its element id): `kind:to` for transfer and
/// switch, else the kind.
#[cfg(test)]
pub fn menu_item_key(item: WorktreeMenuItem) -> String {
    match item {
        WorktreeMenuItem::Transfer(to) | WorktreeMenuItem::Switch(to) => {
            format!("{}:{}", item.kind(), to.as_str())
        }
        _ => item.kind().to_string(),
    }
}

/// The worktree context menu for a worktree running `cli`, in order. A terminated session
/// can only be launched; a live one offers restart, fresh, its transfers, its switches and
/// terminate. An inactive project's lane leads with focus; a driven lane ends with its
/// drive entries.
pub fn worktree_menu_items(
    cli: CliKind,
    terminated: bool,
    inactive: bool,
    drive: Option<&LaneDrive>,
) -> Vec<WorktreeMenuItem> {
    let mut items = Vec::new();
    if inactive {
        items.push(WorktreeMenuItem::Focus);
    }
    if terminated {
        items.extend([WorktreeMenuItem::Launch, WorktreeMenuItem::LaunchFresh]);
    } else {
        items.extend([WorktreeMenuItem::Restart, WorktreeMenuItem::Fresh]);
        items.extend(
            transfer_targets(cli)
                .into_iter()
                .map(WorktreeMenuItem::Transfer),
        );
        items.extend(
            switch_targets(cli)
                .into_iter()
                .map(WorktreeMenuItem::Switch),
        );
        items.push(WorktreeMenuItem::Terminate);
    }
    items.extend(
        drive_menu_items(drive)
            .into_iter()
            .map(WorktreeMenuItem::Drive),
    );
    items
}

/// The lane action a menu entry (or another surface) asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PendingAction {
    Restart { fresh: bool },
    Transfer { to: CliKind },
    Switch { to: CliKind },
    Terminate,
    Launch { fresh: bool },
    Diff,
    NewWorktree,
}

impl PendingAction {
    /// The TS `kind`.
    #[cfg(test)]
    pub fn kind(self) -> &'static str {
        match self {
            PendingAction::Restart { .. } => "restart",
            PendingAction::Transfer { .. } => "transfer",
            PendingAction::Switch { .. } => "switch",
            PendingAction::Terminate => "terminate",
            PendingAction::Launch { .. } => "launch",
            PendingAction::Diff => "diff",
            PendingAction::NewWorktree => "new-worktree",
        }
    }
}

/// The lane action a menu entry runs; `None` for focus (it only selects the lane) and the
/// drive entries (they write the task store without touching the pane).
pub fn lane_menu_action(item: WorktreeMenuItem) -> Option<PendingAction> {
    match item {
        WorktreeMenuItem::Focus | WorktreeMenuItem::Drive(_) => None,
        WorktreeMenuItem::Restart => Some(PendingAction::Restart { fresh: false }),
        WorktreeMenuItem::Fresh => Some(PendingAction::Restart { fresh: true }),
        WorktreeMenuItem::Transfer(to) => Some(PendingAction::Transfer { to }),
        WorktreeMenuItem::Switch(to) => Some(PendingAction::Switch { to }),
        WorktreeMenuItem::Terminate => Some(PendingAction::Terminate),
        WorktreeMenuItem::Launch => Some(PendingAction::Launch { fresh: false }),
        WorktreeMenuItem::LaunchFresh => Some(PendingAction::Launch { fresh: true }),
    }
}

/// A worktree menu action that moves the worktree to another provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LaneAction {
    Transfer,
    Switch,
}

/// Why a transfer or switch entry targeting `to` is disabled, or `None` when enabled. One
/// already in flight wins over a missing install.
pub fn action_disabled_reason(
    action: LaneAction,
    to: CliKind,
    available: &ByCli<bool>,
    busy: bool,
) -> Option<String> {
    if busy {
        return Some(
            match action {
                LaneAction::Transfer => "A transfer is already in progress",
                LaneAction::Switch => "A switch is already in progress",
            }
            .to_string(),
        );
    }
    if !available.get(to) {
        return Some(format!("{} isn't installed", cli_title(to)));
    }
    None
}

/// Why a session-killing entry (restart, start fresh, terminate) is disabled, or `None`:
/// the pane ignores those while a transfer or switch owns it.
pub fn session_item_disabled_reason(
    item: WorktreeMenuItem,
    transfer_busy: bool,
) -> Option<&'static str> {
    let kills = matches!(
        item,
        WorktreeMenuItem::Restart | WorktreeMenuItem::Fresh | WorktreeMenuItem::Terminate
    );
    (kills && transfer_busy).then_some("A transfer or switch is in progress")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::drive_badge::DrivenSummary;
    use crate::rail::drive_badge::DrivenVisual;
    use keitora_surfaces::types::CLI_KINDS;
    use std::collections::HashSet;
    use AttentionKind::{Finished, Waiting};
    use CliKind::*;
    use WorktreeMenuItem as M;

    fn session(state: SessionState) -> WorktreeSession {
        WorktreeSession::new("p", "w", state)
    }

    fn cls(
        attn: Option<AttentionKind>,
        s: Option<SessionState>,
        ok: bool,
        building: bool,
        terminated: bool,
    ) -> DotState {
        let s = s.map(session);
        block_state_cls(attn, s.as_ref(), ok, building, terminated)
    }

    const STATES: [SessionState; 4] = [
        SessionState::Idle,
        SessionState::Busy,
        SessionState::Waiting,
        SessionState::Offline,
    ];

    // blockStateCls
    #[test]
    fn renders_a_finished_worktree_as_idle() {
        assert_eq!(
            cls(Some(Finished), Some(SessionState::Idle), true, false, false),
            DotState::Idle
        );
    }

    #[test]
    fn keeps_a_waiting_worktree_on_its_own_colour() {
        assert_eq!(
            cls(Some(Waiting), Some(SessionState::Idle), true, false, false),
            DotState::Waiting
        );
        assert_eq!(
            cls(Some(Waiting), Some(SessionState::Busy), true, false, false),
            DotState::Waiting
        );
    }

    #[test]
    fn uses_the_live_session_state_without_attention() {
        assert_eq!(
            cls(None, Some(SessionState::Busy), true, false, false),
            DotState::Busy
        );
        assert_eq!(
            cls(None, Some(SessionState::Idle), true, false, false),
            DotState::Idle
        );
        assert_eq!(
            cls(None, Some(SessionState::Offline), true, false, false),
            DotState::Offline
        );
    }

    #[test]
    fn falls_back_to_filesystem_availability_without_a_session() {
        assert_eq!(cls(None, None, true, false, false), DotState::Idle);
        assert_eq!(cls(None, None, false, false, false), DotState::Offline);
    }

    #[test]
    fn tints_working_while_building_even_without_a_session() {
        assert_eq!(cls(None, None, true, true, false), DotState::Working);
        assert_eq!(
            cls(None, Some(SessionState::Idle), true, true, false),
            DotState::Working
        );
        assert_eq!(
            cls(None, Some(SessionState::Busy), true, true, false),
            DotState::Working
        );
    }

    #[test]
    fn keeps_a_waiting_prompt_above_a_build() {
        assert_eq!(
            cls(Some(Waiting), Some(SessionState::Idle), true, true, false),
            DotState::Waiting
        );
    }

    #[test]
    fn terminated_takes_precedence_over_every_other_state() {
        assert_eq!(
            cls(Some(Waiting), Some(SessionState::Busy), true, true, true),
            DotState::Terminated
        );
        assert_eq!(cls(None, None, true, true, true), DotState::Terminated);
        for s in STATES {
            assert_eq!(cls(None, Some(s), true, false, true), DotState::Terminated);
        }
        assert_eq!(cls(None, None, false, false, true), DotState::Terminated);
    }

    #[test]
    fn never_returns_the_orange_done_class() {
        for attn in [None, Some(Waiting), Some(Finished)] {
            for s in STATES {
                for ok in [true, false] {
                    assert_ne!(cls(attn, Some(s), ok, false, false).as_str(), "done");
                }
            }
            assert_ne!(cls(attn, None, true, false, false).as_str(), "done");
            assert_ne!(cls(attn, None, false, false, false).as_str(), "done");
        }
    }

    // blockAnimates
    #[test]
    fn animates_only_for_a_waiting_attention() {
        assert!(block_animates(Some(Waiting)));
    }

    #[test]
    fn does_not_animate_a_finished_worktree() {
        assert!(!block_animates(Some(Finished)));
    }

    #[test]
    fn does_not_animate_without_attention() {
        assert!(!block_animates(None));
    }

    // blockClassName
    #[test]
    fn class_is_the_colour_alone_by_default() {
        assert_eq!(
            block_class_name(DotState::Idle, false, false, false),
            "wt-block idle"
        );
    }

    #[test]
    fn class_adds_is_stale_for_a_stale_lane() {
        assert_eq!(
            block_class_name(DotState::Busy, false, false, true),
            "wt-block busy is-stale"
        );
    }

    #[test]
    fn class_pulses_only_an_animated_block() {
        assert_eq!(
            block_class_name(DotState::Waiting, false, true, false),
            "wt-block waiting"
        );
        assert_eq!(
            block_class_name(DotState::Waiting, true, true, true),
            "wt-block waiting attn pulse is-stale"
        );
        assert_eq!(
            block_class_name(DotState::Waiting, true, false, false),
            "wt-block waiting attn"
        );
    }

    // worktreeMenuItems
    #[test]
    fn claude_transfers_to_codex_and_switches_to_antigravity() {
        assert_eq!(
            worktree_menu_items(Claude, false, false, None),
            [
                M::Restart,
                M::Fresh,
                M::Transfer(Codex),
                M::Switch(Antigravity),
                M::Terminate
            ]
        );
    }

    #[test]
    fn codex_transfers_to_claude_and_switches_to_antigravity() {
        assert_eq!(
            worktree_menu_items(Codex, false, false, None),
            [
                M::Restart,
                M::Fresh,
                M::Transfer(Claude),
                M::Switch(Antigravity),
                M::Terminate
            ]
        );
    }

    #[test]
    fn antigravity_only_switches() {
        assert_eq!(
            worktree_menu_items(Antigravity, false, false, None),
            [
                M::Restart,
                M::Fresh,
                M::Switch(Claude),
                M::Switch(Codex),
                M::Terminate
            ]
        );
    }

    #[test]
    fn terminated_offers_only_launch_and_launch_fresh() {
        for cli in CLI_KINDS {
            assert_eq!(
                worktree_menu_items(cli, true, false, None),
                [M::Launch, M::LaunchFresh]
            );
        }
    }

    #[test]
    fn leads_with_focus_for_a_live_session_in_an_inactive_project() {
        assert_eq!(
            worktree_menu_items(Claude, false, true, None),
            [
                M::Focus,
                M::Restart,
                M::Fresh,
                M::Transfer(Codex),
                M::Switch(Antigravity),
                M::Terminate
            ]
        );
    }

    #[test]
    fn leads_with_focus_for_a_terminated_session_in_an_inactive_project() {
        assert_eq!(
            worktree_menu_items(Claude, true, true, None),
            [M::Focus, M::Launch, M::LaunchFresh]
        );
    }

    #[test]
    fn omits_focus_when_the_project_is_active() {
        assert_eq!(
            worktree_menu_items(Codex, false, false, None)[0],
            M::Restart
        );
        assert_eq!(
            worktree_menu_items(Claude, true, false, None),
            [M::Launch, M::LaunchFresh]
        );
    }

    // menuItemKey
    #[test]
    fn key_names_transfer_and_switch_by_target() {
        assert_eq!(menu_item_key(M::Switch(Claude)), "switch:claude");
        assert_eq!(menu_item_key(M::Transfer(Codex)), "transfer:codex");
        assert_eq!(menu_item_key(M::Restart), "restart");
    }

    #[test]
    fn key_is_unique_within_every_providers_menu() {
        for cli in CLI_KINDS {
            for terminated in [false, true] {
                let keys: Vec<_> = worktree_menu_items(cli, terminated, true, None)
                    .into_iter()
                    .map(menu_item_key)
                    .collect();
                let set: HashSet<_> = keys.iter().collect();
                assert_eq!(set.len(), keys.len());
            }
        }
    }

    // laneMenuAction
    #[test]
    fn maps_each_menu_entry_to_its_lane_action() {
        assert_eq!(
            lane_menu_action(M::Restart),
            Some(PendingAction::Restart { fresh: false })
        );
        assert_eq!(
            lane_menu_action(M::Fresh),
            Some(PendingAction::Restart { fresh: true })
        );
        assert_eq!(
            lane_menu_action(M::Terminate),
            Some(PendingAction::Terminate)
        );
        assert_eq!(
            lane_menu_action(M::Launch),
            Some(PendingAction::Launch { fresh: false })
        );
        assert_eq!(
            lane_menu_action(M::LaunchFresh),
            Some(PendingAction::Launch { fresh: true })
        );
    }

    #[test]
    fn transfers_to_the_given_cli() {
        assert_eq!(
            lane_menu_action(M::Transfer(Codex)),
            Some(PendingAction::Transfer { to: Codex })
        );
        assert_eq!(
            lane_menu_action(M::Transfer(Claude)),
            Some(PendingAction::Transfer { to: Claude })
        );
    }

    #[test]
    fn switches_to_the_given_cli() {
        assert_eq!(
            lane_menu_action(M::Switch(Antigravity)),
            Some(PendingAction::Switch { to: Antigravity })
        );
    }

    #[test]
    fn runs_nothing_for_focus() {
        assert_eq!(lane_menu_action(M::Focus), None);
    }

    #[test]
    fn only_produces_pending_action_kinds() {
        let kinds = [
            "restart",
            "transfer",
            "switch",
            "terminate",
            "launch",
            "diff",
            "new-worktree",
        ];
        for cli in CLI_KINDS {
            for terminated in [false, true] {
                for item in worktree_menu_items(cli, terminated, true, None) {
                    if let Some(a) = lane_menu_action(item) {
                        assert!(kinds.contains(&a.kind()));
                    }
                }
            }
        }
    }

    // actionDisabledReason
    const ALL: ByCli<bool> = ByCli {
        claude: true,
        codex: true,
        antigravity: true,
    };

    #[test]
    fn a_busy_action_wins_over_a_missing_install() {
        let no_codex = ByCli {
            codex: false,
            ..ALL
        };
        assert_eq!(
            action_disabled_reason(LaneAction::Transfer, Codex, &no_codex, true).as_deref(),
            Some("A transfer is already in progress")
        );
        assert_eq!(
            action_disabled_reason(LaneAction::Switch, Antigravity, &ALL, true).as_deref(),
            Some("A switch is already in progress")
        );
    }

    #[test]
    fn names_a_missing_target_claude_included() {
        let no_agy = ByCli {
            antigravity: false,
            ..ALL
        };
        assert_eq!(
            action_disabled_reason(LaneAction::Switch, Antigravity, &no_agy, false).as_deref(),
            Some("Antigravity isn't installed")
        );
        let no_claude = ByCli {
            claude: false,
            ..ALL
        };
        assert_eq!(
            action_disabled_reason(LaneAction::Transfer, Claude, &no_claude, false).as_deref(),
            Some("Claude isn't installed")
        );
    }

    #[test]
    fn enabled_when_installed_and_nothing_in_flight() {
        assert_eq!(
            action_disabled_reason(LaneAction::Transfer, Codex, &ALL, false),
            None
        );
        assert_eq!(
            action_disabled_reason(LaneAction::Switch, Antigravity, &ALL, false),
            None
        );
    }

    // sessionItemDisabledReason
    #[test]
    fn disables_session_killers_only_while_a_transfer_is_in_flight() {
        for item in [M::Restart, M::Fresh, M::Terminate] {
            assert_eq!(session_item_disabled_reason(item, false), None);
            assert_eq!(
                session_item_disabled_reason(item, true),
                Some("A transfer or switch is in progress")
            );
        }
        for item in [
            M::Focus,
            M::Transfer(Codex),
            M::Switch(Antigravity),
            M::Launch,
            M::LaunchFresh,
        ] {
            assert_eq!(session_item_disabled_reason(item, true), None);
        }
    }

    // driving
    fn driven_session(state: SessionState, brokered: bool) -> WorktreeSession {
        WorktreeSession {
            driven_by: Some("alpha".into()),
            brokered,
            ..session(state)
        }
    }

    fn drive() -> LaneDrive {
        LaneDrive {
            driven_by: Some("alpha".into()),
            drives: Vec::new(),
            pending_prompts: 0,
            paused: false,
            brokered: false,
            escalated_reason: None,
        }
    }

    fn live() -> Vec<WorktreeMenuItem> {
        worktree_menu_items(Claude, false, false, None)
    }

    fn d(items: &[DriveMenuItem]) -> Vec<WorktreeMenuItem> {
        items.iter().copied().map(M::Drive).collect()
    }

    #[test]
    fn colours_a_driven_brokered_waiting_session_brokered() {
        let s = driven_session(SessionState::Waiting, true);
        assert_eq!(
            block_state_cls(None, Some(&s), true, false, false),
            DotState::Brokered
        );
        assert_eq!(
            block_state_cls(Some(Waiting), Some(&s), true, false, false),
            DotState::Brokered
        );
    }

    #[test]
    fn colours_an_escalated_driven_session_waiting() {
        let s = driven_session(SessionState::Waiting, false);
        assert_eq!(
            block_state_cls(Some(Waiting), Some(&s), true, false, false),
            DotState::Waiting
        );
    }

    #[test]
    fn terminated_wins_over_brokered() {
        let s = driven_session(SessionState::Waiting, true);
        assert_eq!(
            block_state_cls(None, Some(&s), true, false, true),
            DotState::Terminated
        );
    }

    #[test]
    fn never_animates_a_brokered_lane() {
        assert!(!block_animates(None));
    }

    #[test]
    fn appends_the_drive_items_only_for_a_driven_lane() {
        use DriveMenuItem::*;
        assert_eq!(worktree_menu_items(Claude, false, false, None), live());
        let driver = LaneDrive {
            driven_by: None,
            drives: vec![DrivenSummary {
                name: "bravo".into(),
                visual: DrivenVisual::Idle,
                pending: 0,
            }],
            ..drive()
        };
        assert_eq!(
            worktree_menu_items(Claude, false, false, Some(&driver)),
            live()
        );
        let mut want = live();
        want.extend(d(&[TakeOver, PauseDriver, Release]));
        assert_eq!(
            worktree_menu_items(Claude, false, false, Some(&drive())),
            want
        );
    }

    #[test]
    fn keeps_the_drive_items_on_a_terminated_and_an_inactive_lane() {
        use DriveMenuItem::*;
        let mut want = vec![M::Launch, M::LaunchFresh];
        want.extend(d(&[TakeOver, PauseDriver, Release]));
        assert_eq!(
            worktree_menu_items(Claude, true, false, Some(&drive())),
            want
        );
        let mut want = vec![M::Focus];
        want.extend(live());
        want.extend(d(&[TakeOver, PauseDriver, Release]));
        assert_eq!(
            worktree_menu_items(Claude, false, true, Some(&drive())),
            want
        );
    }

    #[test]
    fn offers_resume_instead_of_pause_while_paused() {
        use DriveMenuItem::*;
        let paused = LaneDrive {
            paused: true,
            ..drive()
        };
        let mut want = vec![M::Launch, M::LaunchFresh];
        want.extend(d(&[TakeOver, ResumeDriver, Release]));
        assert_eq!(
            worktree_menu_items(Claude, true, false, Some(&paused)),
            want
        );
    }

    #[test]
    fn runs_no_lane_action_for_the_drive_items() {
        for item in crate::rail::drive_badge::DRIVE_MENU_ITEMS {
            assert_eq!(lane_menu_action(M::Drive(item)), None);
        }
    }

    #[test]
    fn never_disables_a_drive_item_for_a_transfer() {
        assert_eq!(
            session_item_disabled_reason(M::Drive(DriveMenuItem::Release), true),
            None
        );
    }
}
