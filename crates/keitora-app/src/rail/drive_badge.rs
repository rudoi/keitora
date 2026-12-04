//! The driving facts a rail lane shows (`src/lib/drive.ts`, the rail's part): a lane's
//! drive, its badge or chip, and its drive menu entries. The swap's wire types are in
//! `keitora_surfaces::drive`.

use keitora_surfaces::format::{cut_chars, plural};
use keitora_surfaces::types::{DriveView, SessionState, WorktreeActivity, WorktreeSession};

/// How a driver lane shows one of the worktrees it drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrivenVisual {
    Idle,
    Busy,
    Deciding,
    NeedsYou,
    Offline,
}

impl DrivenVisual {
    /// The TS spelling: `idle`, `busy`, `deciding`, `needs-you`, `offline`.
    pub fn as_str(self) -> &'static str {
        match self {
            DrivenVisual::Idle => "idle",
            DrivenVisual::Busy => "busy",
            DrivenVisual::Deciding => "deciding",
            DrivenVisual::NeedsYou => "needs-you",
            DrivenVisual::Offline => "offline",
        }
    }
}

/// What a driver lane shows about one driven worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrivenSummary {
    pub name: String,
    pub visual: DrivenVisual,
    pub pending: u32,
}

/// A lane's drive relationship.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneDrive {
    /// This lane is driven by that worktree.
    pub driven_by: Option<String>,
    /// Worktrees this lane drives (empty unless it is a driver).
    pub drives: Vec<DrivenSummary>,
    /// Brokered prompts pending for this lane.
    pub pending_prompts: u32,
    pub paused: bool,
    /// The session is waiting on a pending driver decision.
    pub brokered: bool,
    /// Why a prompt was escalated; only while waiting and not brokered.
    pub escalated_reason: Option<String>,
}

/// A lane's drive facts, or `None` when it neither drives nor is driven. The session fills
/// in first; the activity covers what it lacks. `drives` entries are placeholders until
/// the rail fills them from sibling lanes.
pub fn build_lane_drive(
    s: Option<&WorktreeSession>,
    a: Option<&WorktreeActivity>,
) -> Option<LaneDrive> {
    let driven_by = s
        .and_then(|s| s.driven_by.clone())
        .or_else(|| a.and_then(|a| a.driven_by.clone()));
    let drives: Vec<DrivenSummary> = a
        .map(|a| {
            a.drives
                .iter()
                .map(|name| DrivenSummary {
                    name: name.clone(),
                    visual: DrivenVisual::Idle,
                    pending: 0,
                })
                .collect()
        })
        .unwrap_or_default();
    if driven_by.is_none() && drives.is_empty() {
        return None;
    }
    let brokered = s.is_some_and(|s| s.brokered) && driven_by.is_some();
    let escalated_reason = match s {
        Some(s) if s.state == SessionState::Waiting && !brokered => s.escalated_reason.clone(),
        _ => None,
    };
    Some(LaneDrive {
        driven_by,
        drives,
        pending_prompts: a.map_or(0, |a| a.pending_prompts),
        paused: a.is_some_and(|a| a.drive_paused),
        brokered,
        escalated_reason,
    })
}

/// Fold the active project's `drives_list` binding for a lane into its drive facts. The
/// binding is event-fresh (`DrivesChanged`), so its pending prompts and paused flag win
/// over the activity poll's copies (`paneDrive` reads them the same way), and a binding
/// the activity has not caught up with yet still marks the lane driven. No binding:
/// unchanged.
pub fn with_drive_view(d: Option<LaneDrive>, v: Option<&DriveView>) -> Option<LaneDrive> {
    let Some(v) = v else {
        return d;
    };
    let mut d = d.unwrap_or(LaneDrive {
        driven_by: None,
        drives: Vec::new(),
        pending_prompts: 0,
        paused: false,
        brokered: false,
        escalated_reason: None,
    });
    if d.driven_by.is_none() {
        d.driven_by = Some(v.driver.clone());
    }
    d.pending_prompts = v.pending.len() as u32;
    d.paused = v.paused;
    Some(d)
}

/// A driven session waiting while its driver decides: the human is not needed.
pub fn is_quiet_waiting(s: Option<&WorktreeSession>) -> bool {
    s.is_some_and(|s| {
        s.state == SessionState::Waiting
            && s.driven_by.as_deref().is_some_and(|d| !d.is_empty())
            && s.brokered
    })
}

/// How a driven lane's badge reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveKind {
    Deciding,
    Escalated,
    Driven,
}

impl DriveKind {
    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            DriveKind::Deciding => "deciding",
            DriveKind::Escalated => "escalated",
            DriveKind::Driven => "driven",
        }
    }
}

/// How a driven lane's badge reads; `None` when the lane is not driven.
pub fn drive_kind(d: Option<&LaneDrive>, state: Option<SessionState>) -> Option<DriveKind> {
    let d = d.filter(|d| d.driven_by.is_some())?;
    if state == Some(SessionState::Waiting) {
        return Some(if d.brokered {
            DriveKind::Deciding
        } else {
            DriveKind::Escalated
        });
    }
    Some(DriveKind::Driven)
}

/// The driven lane's badge: `⇠ alpha · 1 · paused`.
pub fn drive_badge_text(d: &LaneDrive) -> String {
    let mut text = format!("⇠ {}", d.driven_by.as_deref().unwrap_or(""));
    if d.pending_prompts > 0 {
        text.push_str(&format!(" · {}", d.pending_prompts));
    }
    if d.paused {
        text.push_str(" · paused");
    }
    text
}

/// The driven lane's badge tooltip. An escalation reason wins over paused, which wins
/// over the plain driven/deciding wording.
pub fn drive_badge_title(d: &LaneDrive, kind: DriveKind) -> String {
    let driver = d.driven_by.as_deref().unwrap_or("");
    if kind == DriveKind::Escalated {
        return match d.escalated_reason.as_deref().filter(|r| !r.is_empty()) {
            Some(reason) => format!("{driver} escalated: {reason}"),
            None => format!("{driver} escalated a prompt to you."),
        };
    }
    if d.paused {
        return format!("Driven by {driver} (paused): prompts come to you.");
    }
    if kind == DriveKind::Deciding {
        let n = d.pending_prompts.max(1);
        return format!("{driver} is deciding {n} {}.", plural(n.into(), "prompt"));
    }
    format!("Driven by {driver}. Anything you type here mixes with its prompts.")
}

/// The driver lane's chip: `drives 2`.
pub fn drive_chip_text(d: &LaneDrive) -> String {
    format!("drives {}", d.drives.len())
}

fn driven_label(s: &DrivenSummary) -> String {
    match s.visual {
        DrivenVisual::Deciding => {
            let k = s.pending.max(1);
            format!("deciding {k} {}", plural(k.into(), "prompt"))
        }
        DrivenVisual::NeedsYou => "needs you".to_string(),
        other => other.as_str().to_string(),
    }
}

/// The driver chip's tooltip: a header line, then one line per driven worktree.
pub fn drive_chip_title(d: &LaneDrive) -> String {
    let n = d.drives.len();
    let mut lines = vec![format!("Drives {n} {}:", plural(n as u64, "worktree"))];
    lines.extend(
        d.drives
            .iter()
            .map(|s| format!("{}: {}", s.name, driven_label(s))),
    );
    lines.join("\n")
}

/// How a drive tag is styled: a badge on a driven lane, a chip on a driver lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveTagStyle {
    Badge { kind: DriveKind, paused: bool },
    Chip,
}

/// A lane's drive tag: its style, tooltip and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveTag {
    pub style: DriveTagStyle,
    pub title: String,
    pub text: String,
}

impl DriveTag {
    /// The class list this tag stands for (`lane-drive-badge deciding paused`).
    #[cfg(test)]
    pub fn class_name(&self) -> String {
        match self.style {
            DriveTagStyle::Chip => "lane-drive-chip".to_string(),
            DriveTagStyle::Badge { kind, paused } => {
                let mut parts = vec!["lane-drive-badge"];
                if kind != DriveKind::Driven {
                    parts.push(kind.as_str());
                }
                if paused {
                    parts.push("paused");
                }
                parts.join(" ")
            }
        }
    }
}

/// A lane's drive tag: the badge on a driven lane, the chip on a driver lane, else `None`.
pub fn drive_tag(d: Option<&LaneDrive>, state: Option<SessionState>) -> Option<DriveTag> {
    let d = d?;
    if let Some(kind) = drive_kind(Some(d), state) {
        return Some(DriveTag {
            style: DriveTagStyle::Badge {
                kind,
                paused: d.paused,
            },
            title: drive_badge_title(d, kind),
            text: drive_badge_text(d),
        });
    }
    if !d.drives.is_empty() {
        return Some(DriveTag {
            style: DriveTagStyle::Chip,
            title: drive_chip_title(d),
            text: drive_chip_text(d),
        });
    }
    None
}

/// A lane menu's drive entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveMenuItem {
    TakeOver,
    PauseDriver,
    ResumeDriver,
    Release,
}

/// Every drive menu entry.
#[cfg(test)]
pub const DRIVE_MENU_ITEMS: [DriveMenuItem; 4] = [
    DriveMenuItem::TakeOver,
    DriveMenuItem::PauseDriver,
    DriveMenuItem::ResumeDriver,
    DriveMenuItem::Release,
];

impl DriveMenuItem {
    /// The TS spelling: `take-over`, `pause-driver`, `resume-driver`, `release`.
    pub fn as_str(self) -> &'static str {
        match self {
            DriveMenuItem::TakeOver => "take-over",
            DriveMenuItem::PauseDriver => "pause-driver",
            DriveMenuItem::ResumeDriver => "resume-driver",
            DriveMenuItem::Release => "release",
        }
    }
}

/// The lane menu's drive entries: none unless the lane is driven.
pub fn drive_menu_items(d: Option<&LaneDrive>) -> Vec<DriveMenuItem> {
    match d {
        Some(d) if d.driven_by.is_some() => vec![
            DriveMenuItem::TakeOver,
            if d.paused {
                DriveMenuItem::ResumeDriver
            } else {
                DriveMenuItem::PauseDriver
            },
            DriveMenuItem::Release,
        ],
        _ => Vec::new(),
    }
}

/// `i` as a drive menu entry, when it names one.
#[cfg(test)]
pub fn parse_drive_menu_item(i: &str) -> Option<DriveMenuItem> {
    DRIVE_MENU_ITEMS.into_iter().find(|m| m.as_str() == i)
}

/// Why a drive menu entry is disabled, or `None` when it is enabled.
pub fn drive_menu_disabled_reason(i: DriveMenuItem, d: &LaneDrive) -> Option<&'static str> {
    (i == DriveMenuItem::TakeOver && d.pending_prompts == 0).then_some("No pending prompts")
}

/// The toast after a drive action on `driven` succeeded (`runDriveAction`): `taken` is
/// how many prompts a take-over took. A failure toasts the error verbatim.
pub fn drive_action_toast(item: DriveMenuItem, driven: &str, driver: &str, taken: u32) -> String {
    match item {
        DriveMenuItem::TakeOver if taken == 0 => "No pending prompts to take over.".to_string(),
        DriveMenuItem::TakeOver => format!(
            "Took over {taken} {} in {driven}.",
            plural(u64::from(taken), "prompt")
        ),
        DriveMenuItem::PauseDriver => format!("Paused {driver}'s drive of {driven}."),
        DriveMenuItem::ResumeDriver => format!("Resumed {driver}'s drive of {driven}."),
        DriveMenuItem::Release => format!("Released {driven}."),
    }
}

/// Lanes that are driven by another worktree.
pub fn driven_count<'a>(drives: impl IntoIterator<Item = Option<&'a LaneDrive>>) -> u32 {
    drives
        .into_iter()
        .filter(|d| d.is_some_and(|d| d.driven_by.is_some()))
        .count() as u32
}

// ── The pane banner (`paneDrive`, `driveBannerView`) ────────────────────────

/// The pane banner's facts, or `None` when the worktree isn't driven (`paneDrive`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneDrive {
    pub driver: String,
    pub paused: bool,
    pub pending_count: u32,
    /// The oldest pending prompt `(tool_name, summary)`; known only from a drive view.
    pub first_pending: Option<(String, String)>,
    pub escalated_reason: Option<String>,
    pub forced_from: Option<String>,
}

/// The pane banner's facts for a worktree (`paneDrive`).
pub fn pane_drive(
    a: Option<&WorktreeActivity>,
    s: Option<&WorktreeSession>,
    v: Option<&DriveView>,
) -> Option<PaneDrive> {
    let driver = s
        .and_then(|s| s.driven_by.clone())
        .or_else(|| a.and_then(|a| a.driven_by.clone()))
        .filter(|d| !d.is_empty())?;
    let escalated_reason = s
        .filter(|s| s.state == SessionState::Waiting && !s.brokered)
        .and_then(|s| s.escalated_reason.clone())
        .filter(|r| !r.is_empty());
    Some(PaneDrive {
        driver,
        // The activity row always carries the flag, so it wins when there is one.
        paused: a
            .map(|a| a.drive_paused)
            .or(v.map(|v| v.paused))
            .unwrap_or(false),
        pending_count: v.map_or_else(
            || a.map_or(0, |a| a.pending_prompts),
            |v| v.pending.len() as u32,
        ),
        first_pending: v
            .and_then(|v| v.pending.first())
            .map(|p| (p.tool_name.clone(), p.summary.clone())),
        escalated_reason,
        forced_from: v.and_then(|v| v.forced_from.clone()),
    })
}

/// A driven pane banner's button (`DriveBannerAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DriveBannerAction {
    TakeOver,
    Resume,
    Release,
}

impl DriveBannerAction {
    /// `Take over`, `Resume`, `Release`.
    pub fn label(self) -> &'static str {
        match self {
            DriveBannerAction::TakeOver => "Take over",
            DriveBannerAction::Resume => "Resume",
            DriveBannerAction::Release => "Release",
        }
    }

    /// `take-over`, `resume`, `release` (element ids).
    pub fn id(self) -> &'static str {
        match self {
            DriveBannerAction::TakeOver => "take-over",
            DriveBannerAction::Resume => "resume",
            DriveBannerAction::Release => "release",
        }
    }

    /// The lane-menu action it runs.
    pub fn menu_item(self) -> DriveMenuItem {
        match self {
            DriveBannerAction::TakeOver => DriveMenuItem::TakeOver,
            DriveBannerAction::Resume => DriveMenuItem::ResumeDriver,
            DriveBannerAction::Release => DriveMenuItem::Release,
        }
    }
}

/// One banner button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveBannerButton {
    pub action: DriveBannerAction,
    pub disabled: bool,
    /// Set only to explain a disabled button.
    pub title: Option<&'static str>,
}

/// Row 2: `{lead} <code>{summary}</code>{more}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingLine {
    pub lead: String,
    pub summary: String,
    pub more: String,
}

/// Everything the driven-pane banner renders (`DriveBannerView`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveBannerView {
    /// Row 1: who drives the pane and what that means for typing here.
    pub text: String,
    /// The driver escalated a prompt to the human (waiting colours).
    pub escalated: bool,
    /// The driver is deciding a pending prompt (waiting colours, row 2 shown).
    pub deciding: bool,
    pub buttons: Vec<DriveBannerButton>,
    pub pending_line: Option<PendingLine>,
    /// `Took over from …` when this drive replaced another driver's.
    pub note: Option<String>,
}

/// How long a pending prompt's summary may run in the banner before it is cut.
pub const BANNER_SUMMARY_MAX: usize = 80;

/// The driven-pane banner's content for `d` (`driveBannerView`).
pub fn drive_banner_view(d: &PaneDrive) -> DriveBannerView {
    let driver = &d.driver;
    let escalated = d.escalated_reason.as_deref().filter(|r| !r.is_empty());
    let text = match escalated {
        Some(reason) => format!("{driver} escalated: {reason}"),
        None if d.paused => format!(
            "Driven by {driver} (paused) — prompts come to you, and {driver} can't send until resumed."
        ),
        None => format!("Driven by {driver} — what you type here mixes with {driver}'s prompts."),
    };
    let none = d.pending_count == 0;
    let mut buttons = vec![DriveBannerButton {
        action: DriveBannerAction::TakeOver,
        disabled: none,
        title: none.then_some("No pending prompts"),
    }];
    if d.paused {
        buttons.push(DriveBannerButton {
            action: DriveBannerAction::Resume,
            disabled: false,
            title: None,
        });
    }
    buttons.push(DriveBannerButton {
        action: DriveBannerAction::Release,
        disabled: false,
        title: None,
    });
    let pending_line = d.first_pending.as_ref().map(|(tool, summary)| PendingLine {
        lead: format!("{driver} is deciding: {tool}"),
        summary: cut_chars(summary, BANNER_SUMMARY_MAX),
        more: if d.pending_count > 1 {
            format!(" (+{} more)", d.pending_count - 1)
        } else {
            String::new()
        },
    });
    DriveBannerView {
        text,
        escalated: escalated.is_some(),
        deciding: pending_line.is_some(),
        buttons,
        pending_line,
        note: d
            .forced_from
            .as_ref()
            .map(|f| format!("Took over from {f}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(paused: bool, pending: usize) -> DriveView {
        DriveView {
            driven: "bravo".into(),
            driver: "alpha".into(),
            since: "2026-10-16 11:00:00".into(),
            forced_from: None,
            paused,
            escalate_after_s: 60,
            awaiting_turn: None,
            pending: vec![
                keitora_surfaces::types::PendingPromptView {
                    id: 1,
                    kind: keitora_surfaces::types::PromptKind::Question,
                    tool_name: "AskUserQuestion".into(),
                    summary: "Keep it?".into(),
                    created_at: "2026-10-16 11:00:01".into(),
                };
                pending
            ],
        }
    }

    #[test]
    fn a_drive_binding_wins_over_the_activity_copy() {
        let polled = LaneDrive {
            driven_by: Some("alpha".into()),
            drives: Vec::new(),
            pending_prompts: 0,
            paused: false,
            brokered: true,
            escalated_reason: None,
        };
        let d = with_drive_view(Some(polled.clone()), Some(&binding(true, 3))).unwrap();
        assert_eq!((d.pending_prompts, d.paused, d.brokered), (3, true, true));
        // No binding: unchanged, including no drive at all.
        assert_eq!(with_drive_view(Some(polled.clone()), None), Some(polled));
        assert_eq!(with_drive_view(None, None), None);
        // A binding the activity hasn't reported yet still marks the lane driven.
        let fresh = with_drive_view(None, Some(&binding(false, 1))).unwrap();
        assert_eq!(fresh.driven_by.as_deref(), Some("alpha"));
        assert_eq!(fresh.pending_prompts, 1);
        assert_eq!(drive_badge_text(&fresh), "⇠ alpha · 1");
    }

    fn sess(state: SessionState) -> WorktreeSession {
        WorktreeSession::new("my-game", "bravo", state)
    }

    fn sess_with(
        state: SessionState,
        driven_by: Option<&str>,
        brokered: bool,
        reason: Option<&str>,
    ) -> WorktreeSession {
        WorktreeSession {
            driven_by: driven_by.map(String::from),
            brokered,
            escalated_reason: reason.map(String::from),
            ..sess(state)
        }
    }

    fn act() -> WorktreeActivity {
        WorktreeActivity::new("my-game", "bravo")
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

    fn summary(name: &str, visual: DrivenVisual, pending: u32) -> DrivenSummary {
        DrivenSummary {
            name: name.into(),
            visual,
            pending,
        }
    }

    // buildLaneDrive
    #[test]
    fn lane_drive_is_none_when_neither_driving_nor_driven() {
        assert_eq!(build_lane_drive(None, None), None);
        assert_eq!(
            build_lane_drive(Some(&sess(SessionState::Idle)), Some(&act())),
            None
        );
    }

    #[test]
    fn lane_drive_prefers_the_sessions_driver() {
        let s = sess_with(SessionState::Idle, Some("alpha"), false, None);
        let a = WorktreeActivity {
            driven_by: Some("charlie".into()),
            ..act()
        };
        assert_eq!(
            build_lane_drive(Some(&s), Some(&a))
                .unwrap()
                .driven_by
                .as_deref(),
            Some("alpha")
        );
        assert_eq!(
            build_lane_drive(None, Some(&a))
                .unwrap()
                .driven_by
                .as_deref(),
            Some("charlie")
        );
    }

    #[test]
    fn lane_drive_reads_pending_paused_and_placeholder_drives() {
        let a = WorktreeActivity {
            drives: vec!["bravo".into(), "charlie".into()],
            ..act()
        };
        assert_eq!(
            build_lane_drive(None, Some(&a)),
            Some(LaneDrive {
                driven_by: None,
                drives: vec![
                    summary("bravo", DrivenVisual::Idle, 0),
                    summary("charlie", DrivenVisual::Idle, 0),
                ],
                pending_prompts: 0,
                paused: false,
                brokered: false,
                escalated_reason: None,
            })
        );
        let a = WorktreeActivity {
            driven_by: Some("alpha".into()),
            pending_prompts: 2,
            drive_paused: true,
            ..act()
        };
        let p = build_lane_drive(None, Some(&a)).unwrap();
        assert_eq!(p.pending_prompts, 2);
        assert!(p.paused);
    }

    #[test]
    fn lane_drive_needs_a_driver_for_brokered() {
        let s = sess_with(SessionState::Waiting, None, true, None);
        let a = WorktreeActivity {
            drives: vec!["charlie".into()],
            ..act()
        };
        assert!(!build_lane_drive(Some(&s), Some(&a)).unwrap().brokered);
        let s = sess_with(SessionState::Waiting, Some("alpha"), true, None);
        assert!(build_lane_drive(Some(&s), None).unwrap().brokered);
    }

    #[test]
    fn lane_drive_keeps_the_escalation_reason_only_while_waiting_unbrokered() {
        let reason = Some("needs prod credentials");
        let s = sess_with(SessionState::Waiting, Some("alpha"), false, reason);
        assert_eq!(
            build_lane_drive(Some(&s), None)
                .unwrap()
                .escalated_reason
                .as_deref(),
            reason
        );
        let s = sess_with(SessionState::Waiting, Some("alpha"), true, reason);
        assert_eq!(
            build_lane_drive(Some(&s), None).unwrap().escalated_reason,
            None
        );
        let s = sess_with(SessionState::Busy, Some("alpha"), false, reason);
        assert_eq!(
            build_lane_drive(Some(&s), None).unwrap().escalated_reason,
            None
        );
    }

    // isQuietWaiting
    #[test]
    fn quiet_waiting_only_for_driven_brokered_waiting() {
        use SessionState::*;
        assert!(is_quiet_waiting(Some(&sess_with(
            Waiting,
            Some("alpha"),
            true,
            None
        ))));
        assert!(!is_quiet_waiting(Some(&sess_with(
            Waiting,
            Some("alpha"),
            false,
            None
        ))));
        assert!(!is_quiet_waiting(Some(&sess_with(
            Waiting, None, true, None
        ))));
        assert!(!is_quiet_waiting(Some(&sess_with(
            Busy,
            Some("alpha"),
            true,
            None
        ))));
        assert!(!is_quiet_waiting(None));
    }

    // driveKind
    #[test]
    fn kind_is_none_unless_driven() {
        assert_eq!(drive_kind(None, Some(SessionState::Waiting)), None);
        let d = LaneDrive {
            driven_by: None,
            ..drive()
        };
        assert_eq!(drive_kind(Some(&d), Some(SessionState::Waiting)), None);
    }

    #[test]
    fn kind_splits_waiting_into_deciding_and_escalated() {
        let brokered = LaneDrive {
            brokered: true,
            ..drive()
        };
        assert_eq!(
            drive_kind(Some(&brokered), Some(SessionState::Waiting)),
            Some(DriveKind::Deciding)
        );
        let d = drive();
        assert_eq!(
            drive_kind(Some(&d), Some(SessionState::Waiting)),
            Some(DriveKind::Escalated)
        );
        assert_eq!(
            drive_kind(Some(&d), Some(SessionState::Idle)),
            Some(DriveKind::Driven)
        );
        assert_eq!(
            drive_kind(Some(&d), Some(SessionState::Busy)),
            Some(DriveKind::Driven)
        );
        assert_eq!(drive_kind(Some(&d), None), Some(DriveKind::Driven));
    }

    // badge text and title
    #[test]
    fn badge_shows_driver_pending_and_paused() {
        let with = |pending, paused| LaneDrive {
            pending_prompts: pending,
            paused,
            ..drive()
        };
        assert_eq!(drive_badge_text(&drive()), "⇠ alpha");
        assert_eq!(drive_badge_text(&with(1, false)), "⇠ alpha · 1");
        assert_eq!(drive_badge_text(&with(2, true)), "⇠ alpha · 2 · paused");
        assert_eq!(drive_badge_text(&with(0, true)), "⇠ alpha · paused");
    }

    #[test]
    fn badge_titles_each_kind() {
        let pending = |n| LaneDrive {
            pending_prompts: n,
            ..drive()
        };
        assert_eq!(
            drive_badge_title(&drive(), DriveKind::Driven),
            "Driven by alpha. Anything you type here mixes with its prompts."
        );
        assert_eq!(
            drive_badge_title(&pending(1), DriveKind::Deciding),
            "alpha is deciding 1 prompt."
        );
        assert_eq!(
            drive_badge_title(&pending(3), DriveKind::Deciding),
            "alpha is deciding 3 prompts."
        );
        assert_eq!(
            drive_badge_title(&drive(), DriveKind::Deciding),
            "alpha is deciding 1 prompt."
        );
        let reason = LaneDrive {
            escalated_reason: Some("needs prod credentials".into()),
            ..drive()
        };
        assert_eq!(
            drive_badge_title(&reason, DriveKind::Escalated),
            "alpha escalated: needs prod credentials"
        );
        assert_eq!(
            drive_badge_title(&drive(), DriveKind::Escalated),
            "alpha escalated a prompt to you."
        );
    }

    #[test]
    fn paused_wins_over_driven_and_deciding_but_not_an_escalation() {
        let paused = LaneDrive {
            paused: true,
            pending_prompts: 1,
            ..drive()
        };
        let text = "Driven by alpha (paused): prompts come to you.";
        assert_eq!(drive_badge_title(&paused, DriveKind::Driven), text);
        assert_eq!(drive_badge_title(&paused, DriveKind::Deciding), text);
        let why = LaneDrive {
            escalated_reason: Some("why".into()),
            ..paused
        };
        assert_eq!(
            drive_badge_title(&why, DriveKind::Escalated),
            "alpha escalated: why"
        );
    }

    // driver chip
    fn summaries() -> Vec<DrivenSummary> {
        vec![
            summary("bravo", DrivenVisual::Idle, 0),
            summary("charlie", DrivenVisual::Busy, 0),
            summary("delta", DrivenVisual::Deciding, 1),
            summary("echo", DrivenVisual::Deciding, 2),
            summary("foxtrot", DrivenVisual::NeedsYou, 0),
            summary("golf", DrivenVisual::Offline, 0),
        ]
    }

    fn driver(drives: Vec<DrivenSummary>) -> LaneDrive {
        LaneDrive {
            driven_by: None,
            drives,
            ..drive()
        }
    }

    #[test]
    fn chip_counts_the_driven_worktrees() {
        assert_eq!(
            drive_chip_text(&driver(summaries()[..2].to_vec())),
            "drives 2"
        );
    }

    #[test]
    fn chip_title_lists_each_driven_worktree() {
        assert_eq!(
            drive_chip_title(&driver(summaries())),
            [
                "Drives 6 worktrees:",
                "bravo: idle",
                "charlie: busy",
                "delta: deciding 1 prompt",
                "echo: deciding 2 prompts",
                "foxtrot: needs you",
                "golf: offline",
            ]
            .join("\n")
        );
        assert_eq!(
            drive_chip_title(&driver(summaries()[..1].to_vec())),
            "Drives 1 worktree:\nbravo: idle"
        );
    }

    // driveTag
    #[test]
    fn tag_is_none_for_a_lane_neither_driving_nor_driven() {
        assert_eq!(drive_tag(None, Some(SessionState::Idle)), None);
        assert_eq!(
            drive_tag(Some(&driver(Vec::new())), Some(SessionState::Idle)),
            None
        );
    }

    #[test]
    fn tag_is_the_badge_on_a_driven_lane() {
        let t = drive_tag(Some(&drive()), Some(SessionState::Idle)).unwrap();
        assert_eq!(t.class_name(), "lane-drive-badge");
        assert_eq!(
            t.title,
            "Driven by alpha. Anything you type here mixes with its prompts."
        );
        assert_eq!(t.text, "⇠ alpha");
        let d = LaneDrive {
            brokered: true,
            paused: true,
            ..drive()
        };
        assert_eq!(
            drive_tag(Some(&d), Some(SessionState::Waiting))
                .unwrap()
                .class_name(),
            "lane-drive-badge deciding paused"
        );
        assert_eq!(
            drive_tag(Some(&drive()), Some(SessionState::Waiting))
                .unwrap()
                .class_name(),
            "lane-drive-badge escalated"
        );
    }

    #[test]
    fn tag_is_the_chip_on_a_driver_lane() {
        let d = driver(vec![summary("bravo", DrivenVisual::Idle, 0)]);
        assert_eq!(
            drive_tag(Some(&d), Some(SessionState::Idle)),
            Some(DriveTag {
                style: DriveTagStyle::Chip,
                title: "Drives 1 worktree:\nbravo: idle".into(),
                text: "drives 1".into(),
            })
        );
        assert_eq!(
            drive_tag(Some(&d), Some(SessionState::Idle))
                .unwrap()
                .class_name(),
            "lane-drive-chip"
        );
    }

    // drive menu
    #[test]
    fn menu_offers_nothing_unless_driven() {
        assert!(drive_menu_items(None).is_empty());
        assert!(drive_menu_items(Some(&driver(Vec::new()))).is_empty());
    }

    #[test]
    fn menu_offers_take_over_pause_or_resume_and_release() {
        use DriveMenuItem::*;
        assert_eq!(
            drive_menu_items(Some(&drive())),
            [TakeOver, PauseDriver, Release]
        );
        let paused = LaneDrive {
            paused: true,
            ..drive()
        };
        assert_eq!(
            drive_menu_items(Some(&paused)),
            [TakeOver, ResumeDriver, Release]
        );
    }

    #[test]
    fn menu_recognises_drive_items() {
        assert_eq!(
            parse_drive_menu_item("take-over"),
            Some(DriveMenuItem::TakeOver)
        );
        assert_eq!(
            parse_drive_menu_item("resume-driver"),
            Some(DriveMenuItem::ResumeDriver)
        );
        assert_eq!(parse_drive_menu_item("restart"), None);
    }

    #[test]
    fn menu_disables_take_over_only_with_no_pending_prompts() {
        use DriveMenuItem::*;
        assert_eq!(
            drive_menu_disabled_reason(TakeOver, &drive()),
            Some("No pending prompts")
        );
        let one = LaneDrive {
            pending_prompts: 1,
            ..drive()
        };
        assert_eq!(drive_menu_disabled_reason(TakeOver, &one), None);
        assert_eq!(drive_menu_disabled_reason(Release, &drive()), None);
        assert_eq!(drive_menu_disabled_reason(PauseDriver, &drive()), None);
    }

    // drivenCount
    #[test]
    fn driven_count_counts_lanes_with_a_driver() {
        let charlie = LaneDrive {
            driven_by: Some("charlie".into()),
            ..drive()
        };
        let d = drive();
        let chip = driver(vec![summary("x", DrivenVisual::Idle, 0)]);
        assert_eq!(
            driven_count([None, Some(&d), Some(&chip), Some(&charlie)]),
            2
        );
    }

    // ── runDriveAction's toasts ──────────────────────────────────────────────

    #[test]
    fn drive_actions_toast_like_the_rail_menu() {
        let t = |i| drive_action_toast(i, "bravo", "alpha", 2);
        assert_eq!(t(DriveMenuItem::TakeOver), "Took over 2 prompts in bravo.");
        assert_eq!(
            t(DriveMenuItem::PauseDriver),
            "Paused alpha's drive of bravo."
        );
        assert_eq!(
            t(DriveMenuItem::ResumeDriver),
            "Resumed alpha's drive of bravo."
        );
        assert_eq!(t(DriveMenuItem::Release), "Released bravo.");
    }

    #[test]
    fn a_take_over_toasts_zero_and_one_prompt_distinctly() {
        let t = |n| drive_action_toast(DriveMenuItem::TakeOver, "bravo", "alpha", n);
        assert_eq!(t(0), "No pending prompts to take over.");
        assert_eq!(t(1), "Took over 1 prompt in bravo.");
    }

    // ── paneDrive ────────────────────────────────────────────────────────────

    fn prompt(id: i64, tool: &str, summary: &str) -> keitora_surfaces::types::PendingPromptView {
        keitora_surfaces::types::PendingPromptView {
            id,
            kind: keitora_surfaces::types::PromptKind::Permission,
            tool_name: tool.into(),
            summary: summary.into(),
            created_at: String::new(),
        }
    }

    fn view(pending: Vec<keitora_surfaces::types::PendingPromptView>) -> DriveView {
        DriveView {
            pending,
            ..binding(false, 0)
        }
    }

    // Not driven: no banner.
    #[test]
    fn pane_drive_is_none_when_the_worktree_is_not_driven() {
        assert_eq!(
            pane_drive(Some(&act()), Some(&sess(SessionState::Idle)), None),
            None
        );
        assert_eq!(pane_drive(None, None, None), None);
    }

    // The drive view is event-fresh: its oldest prompt and its count win.
    #[test]
    fn pane_drive_takes_the_oldest_pending_prompt_and_the_count_from_the_drive_view() {
        let v = view(vec![
            prompt(1, "Bash", "rm -rf build"),
            prompt(2, "AskUserQuestion", "which?"),
        ]);
        let a = WorktreeActivity {
            driven_by: Some("alpha".into()),
            pending_prompts: 5,
            ..act()
        };
        let p = pane_drive(Some(&a), Some(&sess(SessionState::Waiting)), Some(&v));
        assert_eq!(
            p,
            Some(PaneDrive {
                driver: "alpha".into(),
                paused: false,
                pending_count: 2,
                first_pending: Some(("Bash".into(), "rm -rf build".into())),
                escalated_reason: None,
                forced_from: None,
            })
        );
    }

    // Without a view the activity's count and paused flag stand in.
    #[test]
    fn pane_drive_falls_back_to_the_activitys_count_without_a_drive_view() {
        let a = WorktreeActivity {
            driven_by: Some("alpha".into()),
            pending_prompts: 3,
            drive_paused: true,
            ..act()
        };
        let p = pane_drive(Some(&a), None, None).unwrap();
        assert_eq!(p.pending_count, 3);
        assert_eq!(p.first_pending, None);
        assert!(p.paused);
    }

    // A view with nothing pending counts zero, whatever the activity's stale count says.
    #[test]
    fn pane_drive_counts_an_empty_view_as_zero() {
        let a = WorktreeActivity {
            driven_by: Some("alpha".into()),
            pending_prompts: 4,
            ..act()
        };
        let p = pane_drive(Some(&a), None, Some(&view(Vec::new()))).unwrap();
        assert_eq!(p.pending_count, 0);
    }

    // The activity row always carries its paused flag, so it wins; without a row the view's.
    #[test]
    fn pane_drive_reads_paused_from_the_activity_row_then_the_view() {
        let paused = DriveView {
            paused: true,
            ..view(Vec::new())
        };
        let a = WorktreeActivity {
            driven_by: Some("alpha".into()),
            ..act()
        };
        assert!(!pane_drive(Some(&a), None, Some(&paused)).unwrap().paused);
        let s = sess_with(SessionState::Busy, Some("alpha"), false, None);
        assert!(pane_drive(None, Some(&s), Some(&paused)).unwrap().paused);
    }

    // The steal note and an escalation (waiting, not brokered) are carried.
    #[test]
    fn pane_drive_carries_the_steal_note_and_an_escalation_reason() {
        let s = sess_with(
            SessionState::Waiting,
            Some("alpha"),
            false,
            Some("needs prod credentials"),
        );
        let v = DriveView {
            forced_from: Some("charlie".into()),
            ..view(Vec::new())
        };
        let p = pane_drive(None, Some(&s), Some(&v)).unwrap();
        assert_eq!(p.forced_from.as_deref(), Some("charlie"));
        assert_eq!(
            p.escalated_reason.as_deref(),
            Some("needs prod credentials")
        );
        assert_eq!(p.pending_count, 0);
        // A brokered wait is the driver deciding, not an escalation.
        let brokered = sess_with(SessionState::Waiting, Some("alpha"), true, Some("x"));
        assert_eq!(
            pane_drive(None, Some(&brokered), None)
                .unwrap()
                .escalated_reason,
            None
        );
    }

    // ── driveBannerView ──────────────────────────────────────────────────────

    fn pd() -> PaneDrive {
        PaneDrive {
            driver: "alpha".into(),
            paused: false,
            pending_count: 0,
            first_pending: None,
            escalated_reason: None,
            forced_from: None,
        }
    }

    fn labels(v: &DriveBannerView) -> Vec<&'static str> {
        v.buttons.iter().map(|b| b.action.label()).collect()
    }

    // Typing mixes with the driver; Take over is disabled with nothing pending.
    #[test]
    fn drive_banner_default_warns_that_typing_mixes_and_take_over_is_disabled_at_zero() {
        let v = drive_banner_view(&pd());
        assert_eq!(
            v.text,
            "Driven by alpha — what you type here mixes with alpha's prompts."
        );
        assert!(!v.escalated && !v.deciding);
        assert_eq!(v.pending_line, None);
        assert_eq!(v.note, None);
        assert_eq!(labels(&v), ["Take over", "Release"]);
        assert_eq!(
            v.buttons[0],
            DriveBannerButton {
                action: DriveBannerAction::TakeOver,
                disabled: true,
                title: Some("No pending prompts"),
            }
        );
    }

    // Paused: prompts come to the human, and Resume is offered.
    #[test]
    fn drive_banner_paused_says_prompts_come_to_the_human_and_offers_resume() {
        let v = drive_banner_view(&PaneDrive {
            paused: true,
            ..pd()
        });
        assert_eq!(
            v.text,
            "Driven by alpha (paused) — prompts come to you, and alpha can't send until resumed."
        );
        assert_eq!(labels(&v), ["Take over", "Resume", "Release"]);
    }

    // Deciding: the first prompt, its summary cut, the rest counted.
    #[test]
    fn drive_banner_deciding_shows_the_first_prompt_cut_and_the_rest_counted() {
        let long = "x".repeat(BANNER_SUMMARY_MAX + 5);
        let v = drive_banner_view(&PaneDrive {
            pending_count: 3,
            first_pending: Some(("Bash".into(), long)),
            ..pd()
        });
        assert!(v.deciding);
        assert!(!v.buttons[0].disabled && v.buttons[0].title.is_none());
        assert_eq!(
            v.pending_line,
            Some(PendingLine {
                lead: "alpha is deciding: Bash".into(),
                summary: format!("{}…", "x".repeat(BANNER_SUMMARY_MAX)),
                more: " (+2 more)".into(),
            })
        );
        let one = drive_banner_view(&PaneDrive {
            pending_count: 1,
            first_pending: Some(("Bash".into(), "rm -rf build".into())),
            ..pd()
        });
        assert_eq!(
            one.pending_line,
            Some(PendingLine {
                lead: "alpha is deciding: Bash".into(),
                summary: "rm -rf build".into(),
                more: String::new(),
            })
        );
    }

    // The cut counts characters, never bytes.
    #[test]
    fn drive_banner_cuts_the_summary_on_characters() {
        let emoji = "😀".repeat(BANNER_SUMMARY_MAX);
        let v = drive_banner_view(&PaneDrive {
            pending_count: 1,
            first_pending: Some(("Bash".into(), emoji.clone())),
            ..pd()
        });
        assert_eq!(v.pending_line.unwrap().summary, emoji);
    }

    // An escalation names its reason and wins over paused; an empty one is none.
    #[test]
    fn drive_banner_escalated_names_the_reason_and_wins_over_paused() {
        let v = drive_banner_view(&PaneDrive {
            escalated_reason: Some("needs prod credentials".into()),
            paused: true,
            ..pd()
        });
        assert_eq!(v.text, "alpha escalated: needs prod credentials");
        assert!(v.escalated);
        let empty = drive_banner_view(&PaneDrive {
            escalated_reason: Some(String::new()),
            ..pd()
        });
        assert!(!empty.escalated);
        assert!(empty.text.starts_with("Driven by alpha —"));
    }

    // A drive that replaced another driver's says so.
    #[test]
    fn drive_banner_forced_from_adds_the_take_over_note() {
        let v = drive_banner_view(&PaneDrive {
            forced_from: Some("charlie".into()),
            ..pd()
        });
        assert_eq!(v.note.as_deref(), Some("Took over from charlie."));
    }

    // Each button runs the lane menu's matching action, and has a stable id.
    #[test]
    fn drive_banner_buttons_map_to_the_lane_menu_actions() {
        use DriveBannerAction::*;
        assert_eq!(TakeOver.menu_item(), DriveMenuItem::TakeOver);
        assert_eq!(Resume.menu_item(), DriveMenuItem::ResumeDriver);
        assert_eq!(Release.menu_item(), DriveMenuItem::Release);
        assert_eq!(
            [TakeOver.id(), Resume.id(), Release.id()],
            ["take-over", "resume", "release"]
        );
    }
}
