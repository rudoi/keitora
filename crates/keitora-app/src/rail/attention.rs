//! The attention rules from `attention.ts`: when a worktree needs the human (a prompt, or a
//! finished turn latched from its busy/waiting→idle transition: `latchIdleFromTurn`,
//! `needsInput`, `classifyAttention`), when the user has seen it (`nextAcknowledged`), when
//! its need is news (`AttentionLatch`, `useAttention` without React), which
//! worktree never toasts because the user is looking at it (`isWorktreeFocused`,
//! `shouldSuppressNotification`), and what a driven session's escalation says
//! (`escalationBody`).

use std::collections::{HashMap, HashSet};

use crate::toast::queue::Toast;
use keitora_surfaces::types::{AgentPresence, AttentionKind, SessionState, WorktreeSession};

/// The shell's view, as `attention.ts` sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellView {
    Focus,
    Grid,
    Board,
}

/// The single worktree the user is looking at: only `selected`, and only in a view that
/// shows terminals (the board shows none).
pub fn is_worktree_focused(view: ShellView, selected: Option<&str>, worktree: &str) -> bool {
    matches!(view, ShellView::Focus | ShellView::Grid) && selected == Some(worktree)
}

/// Suppress a toast only for the worktree the user is actively viewing.
pub fn should_suppress_notification(
    app_has_focus: bool,
    view: ShellView,
    selected: Option<&str>,
    worktree: &str,
) -> bool {
    app_has_focus && is_worktree_focused(view, selected, worktree)
}

/// The finished-turn latch: was this worktree working (busy or waiting) and is it now idle?
/// Work resuming (`→busy`) or the session going away (`→offline`) clears it; a fresh idle
/// (no prior state, or `idle→idle`) leaves it as it was.
pub fn latch_idle_from_turn(prev: Option<SessionState>, next: SessionState, was: bool) -> bool {
    use SessionState::{Busy, Idle, Offline, Waiting};
    match (prev, next) {
        (_, Busy | Offline) => false,
        (Some(Busy | Waiting), Idle) => true,
        _ => was,
    }
}

/// The state a session feeds the latch: a launching agent reads busy but runs no turn, so
/// it feeds offline, and the idle after its launch never latches "finished".
pub fn latch_state(s: &WorktreeSession) -> SessionState {
    if s.agent == Some(AgentPresence::Starting) {
        SessionState::Offline
    } else {
        s.state
    }
}

/// The facts of a session's drive that decide whether it needs the human.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveFacts {
    pub driven_by: String,
    pub brokered: bool,
}

/// The session's drive facts; `None` when it is not driven.
pub fn drive_facts(s: Option<&WorktreeSession>) -> Option<DriveFacts> {
    let s = s?;
    Some(DriveFacts {
        driven_by: s.driven_by.clone()?,
        brokered: s.brokered,
    })
}

/// The ball is in the user's court: a prompt, or an idle latched from a finished turn. A
/// driven worktree is quieter: its driver decides a brokered prompt and reads its finished
/// turns; an escalated prompt (driven, waiting, not brokered) still needs the human.
pub fn needs_input(state: SessionState, idle_from_turn: bool, drive: Option<&DriveFacts>) -> bool {
    if let Some(d) = drive {
        if (state == SessionState::Waiting && d.brokered) || state == SessionState::Idle {
            return false;
        }
    }
    state == SessionState::Waiting || (state == SessionState::Idle && idle_from_turn)
}

/// Which kind of attention a worktree needs: `Some` exactly when [`needs_input`] holds; a
/// prompt is `Waiting`, a finished turn `Finished`.
pub fn classify_attention(
    state: SessionState,
    idle_from_turn: bool,
    drive: Option<&DriveFacts>,
) -> Option<AttentionKind> {
    needs_input(state, idle_from_turn, drive).then_some(if state == SessionState::Waiting {
        AttentionKind::Waiting
    } else {
        AttentionKind::Finished
    })
}

/// Whether the user has seen the worktree's current need for input: a new turn or the
/// session going away re-arms it, no longer needing input drops it, looking at it
/// acknowledges it, and otherwise it stays as it was. An acknowledged worktree leaves the
/// badge until it re-arms.
pub fn next_acknowledged(
    prev_ack: bool,
    state: SessionState,
    needs_input_now: bool,
    focused: bool,
) -> bool {
    match state {
        SessionState::Busy | SessionState::Offline => false,
        _ if !needs_input_now => false,
        _ => focused || prev_ack,
    }
}

/// The active project changed, so attention tracking resets and seeds again.
pub fn project_changed(prev: Option<&str>, next: Option<&str>) -> bool {
    prev != next
}

/// Longest escalation reason (in chars) a notification body carries before it is cut.
const BODY_REASON_MAX: usize = 140;

/// The body for a driven session waiting on an escalated prompt with a reason
/// (`alpha escalated: reason`), or `None` when the usual task-title body applies.
pub fn escalation_body(s: &WorktreeSession) -> Option<String> {
    let (driver, reason) = (s.driven_by.as_ref()?, s.escalated_reason.as_ref()?);
    if s.state != SessionState::Waiting {
        return None;
    }
    Some(format!(
        "{driver} escalated: {}",
        keitora_surfaces::format::cut_chars(reason, BODY_REASON_MAX)
    ))
}

/// The toast for a worktree that newly needs input (`useAttention`'s `fire`): one per
/// worktree, so a repeat updates it in place.
pub fn attention_toast(worktree: &str, body: impl Into<String>) -> Toast {
    Toast::attention(notification_title(worktree), body).key(format!("attention-{worktree}"))
}

/// The title of a worktree's attention notification, in-app or from the OS.
pub fn notification_title(worktree: &str) -> String {
    format!("Keitora — {worktree}")
}

/// The toast for a worktree of a background project (`key`) that newly needs input: titled
/// with the project too, and keyed by it, so it never replaces the toast of the active
/// project's worktree of the same name.
pub fn background_attention_toast(key: &str, worktree: &str, body: impl Into<String>) -> Toast {
    Toast::attention(background_notification_title(key, worktree), body)
        .key(format!("attention-{key}/{worktree}"))
}

/// The title of a background project's attention notification (`bg_notifier.rs`'s
/// `Keitora — {key}/{worktree}`).
pub fn background_notification_title(key: &str, worktree: &str) -> String {
    format!("Keitora — {key}/{worktree}")
}

/// Where an attention notification shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The app's own attention toast.
    InApp,
    /// The operating system's notification.
    Os,
}

/// Route an attention notification (`attention.ts`): a focused app on macOS shows it
/// in-app, since macOS hides a foreground app's banners; everywhere else it goes to the
/// OS, focused or not. A run without OS notifications (`os_enabled` false) keeps them all
/// in-app.
pub fn route(is_macos: bool, app_focused: bool, os_enabled: bool) -> Route {
    if !os_enabled || (is_macos && app_focused) {
        Route::InApp
    } else {
        Route::Os
    }
}

/// Where one piece of attention news shows, if anywhere. The active project's goes per
/// [`route`] unless `suppressed` (its worktree is on screen). A background project's is
/// never on screen, and shows only where OS notifications are on (a mock or root-rail run
/// would otherwise toast every turn another project finishes).
pub fn news_route(
    background: bool,
    suppressed: bool,
    is_macos: bool,
    app_focused: bool,
    os_enabled: bool,
) -> Option<Route> {
    if background {
        os_enabled.then(|| route(is_macos, app_focused, true))
    } else {
        (!suppressed).then(|| route(is_macos, app_focused, os_enabled))
    }
}

/// The OS notification tag's prefix and field separator (a unit separator, which no
/// registry key or worktree name contains).
const TAG_PREFIX: &str = "attention";
const TAG_SEP: char = '\u{1f}';

/// The OS notification tag for a worktree of project `key`: a later one for the same
/// worktree replaces it, and a click hands it back to say where to jump.
pub fn notification_tag(key: &str, worktree: &str) -> String {
    format!("{TAG_PREFIX}{TAG_SEP}{key}{TAG_SEP}{worktree}")
}

/// The project key and worktree of an attention notification's tag; `None` for any other
/// tag.
pub fn parse_notification_tag(tag: &str) -> Option<(String, String)> {
    let mut parts = tag.split(TAG_SEP);
    let (prefix, key, worktree) = (parts.next()?, parts.next()?, parts.next()?);
    if prefix != TAG_PREFIX || key.is_empty() || worktree.is_empty() || parts.next().is_some() {
        return None;
    }
    Some((key.to_string(), worktree.to_string()))
}

/// What the attention tracker derives from one look at the active project's sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttentionView {
    /// The worktrees that need the human, by kind (the rail and the news read this).
    pub kinds: HashMap<String, AttentionKind>,
    /// Worktrees needing input that the user hasn't seen: the taskbar badge.
    pub badge: usize,
    /// Worktrees that newly need input and that the user isn't viewing (`useAttention`'s
    /// `fire`), in session order: what toasts or notifies.
    pub news: Vec<String>,
}

/// `useAttention`'s state without React: per worktree, the state it last fed the latch,
/// the latch, its drive facts then, and whether the user has seen its need. Each
/// [`AttentionLatch::update`] looks at the active project's sessions:
/// - a project change, or no sessions, resets it, and the next look seeds silently (only a
///   prompt shows; a finished turn can't be known from one look);
/// - a worktree first seen after the seed is a baseline, with no transition;
/// - a stale row proves nothing, so it keeps the last state's kind;
/// - otherwise the latch steps, the worktree the user is viewing is acknowledged, and a
///   worktree that newly needs input is news unless the user is viewing it;
/// - a worktree that goes away is forgotten.
///
/// Seeds, baselines and resets are decided here once, so the news can never disagree
/// with the kinds.
#[derive(Clone, Debug, Default)]
pub struct AttentionLatch {
    project: Option<String>,
    /// `None` until the first non-empty look seeds it.
    prev: Option<HashMap<String, SessionState>>,
    latch: HashMap<String, bool>,
    drive: HashMap<String, Option<DriveFacts>>,
    acknowledged: HashSet<String>,
}

impl AttentionLatch {
    pub fn new() -> Self {
        AttentionLatch::default()
    }

    /// Look at `sessions` (the active project's, keyed by worktree) for `project`, which
    /// is `ready` once its worktrees and sessions belong to it (until then the tracker
    /// resets, so nothing carries across a switch); `viewing` is the worktree the user is
    /// looking at with the window focused (the selected one in Focus or Grid), if any.
    pub fn update<'a>(
        &mut self,
        project: Option<&str>,
        ready: bool,
        sessions: impl IntoIterator<Item = &'a WorktreeSession>,
        viewing: Option<&str>,
    ) -> AttentionView {
        let sessions: Vec<&WorktreeSession> = sessions.into_iter().collect();
        let project = project.filter(|_| ready);
        if project_changed(self.project.as_deref(), project) {
            self.project = project.map(str::to_string);
            self.reset();
        }
        if project.is_none() || sessions.is_empty() {
            self.reset();
            return AttentionView::default();
        }
        let mut kinds = HashMap::new();
        let Some(prev) = self.prev.as_mut() else {
            let mut seed = HashMap::new();
            for s in &sessions {
                seed.insert(s.worktree.clone(), latch_state(s));
                self.latch.insert(s.worktree.clone(), false);
                let facts = drive_facts(Some(s));
                if let Some(kind) = classify_attention(s.state, false, facts.as_ref()) {
                    kinds.insert(s.worktree.clone(), kind);
                }
                self.drive.insert(s.worktree.clone(), facts);
            }
            self.prev = Some(seed);
            return AttentionView {
                badge: self.badge(&kinds),
                kinds,
                news: Vec::new(),
            };
        };
        let mut news = Vec::new();
        for s in &sessions {
            let name = &s.worktree;
            let latch_in = latch_state(s);
            let facts = drive_facts(Some(s));
            let Some(&prev_state) = prev.get(name) else {
                // A baseline, not a transition.
                prev.insert(name.clone(), latch_in);
                self.latch.insert(name.clone(), false);
                self.acknowledged.remove(name);
                if let Some(kind) = classify_attention(s.state, false, facts.as_ref()) {
                    kinds.insert(name.clone(), kind);
                }
                self.drive.insert(name.clone(), facts);
                continue;
            };
            let was = self.latch.get(name).copied().unwrap_or(false);
            let prev_drive = self.drive.get(name).and_then(Option::as_ref);
            if s.stale {
                if let Some(kind) = classify_attention(prev_state, was, prev_drive) {
                    kinds.insert(name.clone(), kind);
                }
                continue;
            }
            let before = needs_input(prev_state, was, prev_drive);
            let next = latch_idle_from_turn(Some(prev_state), latch_in, was);
            let now = needs_input(s.state, next, facts.as_ref());
            self.latch.insert(name.clone(), next);
            prev.insert(name.clone(), latch_in);
            if let Some(kind) = classify_attention(s.state, next, facts.as_ref()) {
                kinds.insert(name.clone(), kind);
            }
            self.drive.insert(name.clone(), facts);
            let focused = viewing == Some(name.as_str());
            if next_acknowledged(self.acknowledged.contains(name), s.state, now, focused) {
                self.acknowledged.insert(name.clone());
            } else {
                self.acknowledged.remove(name);
            }
            if !before && now && !focused && !self.acknowledged.contains(name) {
                news.push(name.clone());
            }
        }
        let present: HashSet<&str> = sessions.iter().map(|s| s.worktree.as_str()).collect();
        prev.retain(|w, _| present.contains(w.as_str()));
        self.latch.retain(|w, _| present.contains(w.as_str()));
        self.drive.retain(|w, _| present.contains(w.as_str()));
        self.acknowledged.retain(|w| present.contains(w.as_str()));
        AttentionView {
            badge: self.badge(&kinds),
            kinds,
            news,
        }
    }

    fn reset(&mut self) {
        self.prev = None;
        self.latch.clear();
        self.drive.clear();
        self.acknowledged.clear();
    }

    /// Worktrees that need input and aren't acknowledged: the lanes' kinds less the seen
    /// ones, so a stale row (which keeps its last kind) counts as its lane shows.
    fn badge(&self, kinds: &HashMap<String, AttentionKind>) -> usize {
        kinds
            .keys()
            .filter(|w| !self.acknowledged.contains(*w))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ShellView::{Board, Focus, Grid};

    // ── isWorktreeFocused ────────────────────────────────────────────────────

    #[test]
    fn is_focused_only_for_the_selected_worktree_in_a_non_board_view() {
        assert!(is_worktree_focused(Focus, Some("a"), "a"));
        assert!(is_worktree_focused(Grid, Some("a"), "a"));
    }

    #[test]
    fn is_not_focused_for_a_non_selected_worktree() {
        assert!(!is_worktree_focused(Grid, Some("a"), "b"));
        assert!(!is_worktree_focused(Focus, Some("a"), "b"));
    }

    #[test]
    fn is_not_focused_in_board_view() {
        assert!(!is_worktree_focused(Board, Some("a"), "a"));
    }

    // ── shouldSuppressNotification ───────────────────────────────────────────

    #[test]
    fn does_not_suppress_a_non_selected_worktree_in_grid_view() {
        assert!(!should_suppress_notification(true, Grid, Some("a"), "b"));
    }

    #[test]
    fn suppresses_the_selected_worktree_when_the_app_is_focused() {
        assert!(should_suppress_notification(true, Grid, Some("a"), "a"));
        assert!(should_suppress_notification(true, Focus, Some("a"), "a"));
    }

    #[test]
    fn does_not_suppress_when_the_app_is_not_focused() {
        assert!(!should_suppress_notification(false, Grid, Some("a"), "a"));
        assert!(!should_suppress_notification(false, Focus, Some("a"), "a"));
        assert!(!should_suppress_notification(false, Board, Some("a"), "a"));
    }

    #[test]
    fn never_suppresses_in_board_view() {
        assert!(!should_suppress_notification(true, Board, Some("a"), "a"));
    }

    // ── escalationBody ───────────────────────────────────────────────────────

    fn sess(driven_by: Option<&str>, reason: Option<&str>, state: SessionState) -> WorktreeSession {
        let mut s = WorktreeSession::new("proj", "main", state);
        s.driven_by = driven_by.map(str::to_string);
        s.escalated_reason = reason.map(str::to_string);
        s
    }

    #[test]
    fn names_the_driver_and_the_reason_for_an_escalated_waiting_session() {
        let s = sess(
            Some("alpha"),
            Some("needs prod credentials"),
            SessionState::Waiting,
        );
        assert_eq!(
            escalation_body(&s).as_deref(),
            Some("alpha escalated: needs prod credentials")
        );
    }

    #[test]
    fn no_escalation_without_a_driver_a_reason_or_a_waiting_state() {
        assert_eq!(
            escalation_body(&sess(None, Some("why"), SessionState::Waiting)),
            None
        );
        assert_eq!(
            escalation_body(&sess(Some("alpha"), None, SessionState::Waiting)),
            None
        );
        assert_eq!(
            escalation_body(&sess(Some("alpha"), Some("why"), SessionState::Idle)),
            None
        );
    }

    #[test]
    fn cuts_a_long_reason_at_140_characters_without_splitting_a_character() {
        let reason = format!("{}{}", "a".repeat(139), "\u{2603}".repeat(5));
        let s = sess(Some("alpha"), Some(&reason), SessionState::Waiting);
        assert_eq!(
            escalation_body(&s),
            Some(format!(
                "alpha escalated: {}\u{2603}\u{2026}",
                "a".repeat(139)
            ))
        );
        let exact = "b".repeat(140);
        let s = sess(Some("alpha"), Some(&exact), SessionState::Waiting);
        assert_eq!(
            escalation_body(&s),
            Some(format!("alpha escalated: {exact}"))
        );
    }

    #[test]
    fn the_attention_toast_is_keyed_by_worktree() {
        let t = attention_toast("bravo", "Fix the flaky login test");
        assert_eq!(t.title.as_deref(), Some("Keitora — bravo"));
        assert_eq!(t.key.as_deref(), Some("attention-bravo"));
        assert_eq!(t.body, "Fix the flaky login test");
    }

    #[test]
    fn a_focused_mac_shows_attention_in_app() {
        assert_eq!(route(true, true, true), Route::InApp);
    }

    #[test]
    fn an_unfocused_mac_posts_an_os_notification() {
        assert_eq!(route(true, false, true), Route::Os);
    }

    #[test]
    fn windows_and_linux_post_os_notifications_even_when_focused() {
        assert_eq!(route(false, true, true), Route::Os);
        assert_eq!(route(false, false, true), Route::Os);
    }

    #[test]
    fn a_run_without_os_notifications_shows_everything_in_app() {
        assert_eq!(route(false, false, false), Route::InApp);
        assert_eq!(route(true, false, false), Route::InApp);
    }

    #[test]
    fn a_notification_tag_round_trips_its_project_and_worktree() {
        let tag = notification_tag("proj", "alpha");
        assert_eq!(
            parse_notification_tag(&tag),
            Some(("proj".to_string(), "alpha".to_string()))
        );
        // Names with spaces, colons and slashes survive.
        let tag = notification_tag("D:/repos/my game", "wt: two");
        assert_eq!(
            parse_notification_tag(&tag),
            Some(("D:/repos/my game".to_string(), "wt: two".to_string()))
        );
    }

    #[test]
    fn a_foreign_or_malformed_tag_is_not_attention() {
        assert_eq!(parse_notification_tag("update-ready"), None);
        assert_eq!(parse_notification_tag("attention"), None);
        assert_eq!(parse_notification_tag(&notification_tag("", "alpha")), None);
        assert_eq!(parse_notification_tag(&notification_tag("proj", "")), None);
    }

    #[test]
    fn the_notification_title_names_the_worktree() {
        assert_eq!(notification_title("alpha"), "Keitora — alpha");
    }
}

/// `attention.test.ts`'s latch, drive and acknowledgement cases.
#[cfg(test)]
mod latch_tests {
    use super::*;
    use SessionState::{Busy, Idle, Offline, Waiting};

    const STATES: [SessionState; 4] = [Idle, Busy, Waiting, Offline];

    // ── latchIdleFromTurn ────────────────────────────────────────────────────

    #[test]
    fn latches_on_busy_to_idle() {
        assert!(latch_idle_from_turn(Some(Busy), Idle, false));
    }

    #[test]
    fn latches_on_waiting_to_idle() {
        assert!(latch_idle_from_turn(Some(Waiting), Idle, false));
    }

    #[test]
    fn does_not_latch_a_fresh_idle() {
        assert!(!latch_idle_from_turn(None, Idle, false));
    }

    #[test]
    fn preserves_the_latch_on_idle_to_idle() {
        assert!(latch_idle_from_turn(Some(Idle), Idle, true));
        assert!(!latch_idle_from_turn(Some(Idle), Idle, false));
    }

    #[test]
    fn clears_the_latch_when_work_resumes() {
        assert!(!latch_idle_from_turn(Some(Idle), Busy, true));
    }

    #[test]
    fn clears_the_latch_when_the_session_goes_offline() {
        assert!(!latch_idle_from_turn(Some(Idle), Offline, true));
    }

    // ── the latch guard (latch_state into latch_idle_from_turn) ──────────────

    fn ws(state: SessionState, starting: bool) -> WorktreeSession {
        let mut s = WorktreeSession::new("my-game", "bravo", state);
        if starting {
            s.agent = Some(AgentPresence::Starting);
        }
        s
    }

    /// Step the latch across states, as the tracker does after its seed.
    fn run(steps: &[WorktreeSession]) -> bool {
        let (mut prev, mut latch) = (None, false);
        for s in steps {
            latch = latch_idle_from_turn(prev, latch_state(s), latch);
            prev = Some(latch_state(s));
        }
        latch
    }

    #[test]
    fn maps_a_starting_agent_to_offline_and_leaves_the_rest_alone() {
        assert_eq!(latch_state(&ws(Busy, true)), Offline);
        assert_eq!(latch_state(&ws(Busy, false)), Busy);
        let mut present = ws(Busy, false);
        present.agent = Some(AgentPresence::Present);
        assert_eq!(latch_state(&present), Busy);
        assert_eq!(latch_state(&ws(Idle, false)), Idle);
    }

    #[test]
    fn a_first_seen_idle_only_seeds() {
        assert!(!latch_idle_from_turn(None, Idle, false));
        assert!(!run(&[ws(Idle, false)]));
    }

    #[test]
    fn an_offline_to_idle_lift_does_not_latch() {
        assert!(!latch_idle_from_turn(Some(Offline), Idle, false));
        assert!(!run(&[ws(Offline, false), ws(Idle, false)]));
    }

    #[test]
    fn starting_to_idle_does_not_latch() {
        assert!(!run(&[ws(Busy, true), ws(Busy, true), ws(Idle, false)]));
    }

    #[test]
    fn a_stale_view_keeps_its_last_state_so_it_causes_no_transition() {
        assert!(!run(&[ws(Idle, false), ws(Idle, false), ws(Idle, false)]));
        assert!(!run(&[ws(Busy, false), ws(Busy, false), ws(Busy, false)]));
    }

    #[test]
    fn a_real_busy_to_idle_of_a_started_agent_still_latches() {
        assert!(run(&[ws(Busy, true), ws(Busy, false), ws(Idle, false)]));
        assert!(run(&[ws(Busy, false), ws(Idle, false)]));
    }

    // ── needsInput ───────────────────────────────────────────────────────────

    #[test]
    fn waiting_needs_input_regardless_of_the_latch() {
        assert!(needs_input(Waiting, false, None));
        assert!(needs_input(Waiting, true, None));
    }

    #[test]
    fn idle_needs_input_only_when_latched_from_a_turn() {
        assert!(needs_input(Idle, true, None));
        assert!(!needs_input(Idle, false, None));
    }

    #[test]
    fn busy_and_offline_never_need_input() {
        assert!(!needs_input(Busy, true, None));
        assert!(!needs_input(Offline, true, None));
    }

    // ── classifyAttention ────────────────────────────────────────────────────

    #[test]
    fn classifies_waiting_regardless_of_the_latch() {
        assert_eq!(
            classify_attention(Waiting, false, None),
            Some(AttentionKind::Waiting)
        );
        assert_eq!(
            classify_attention(Waiting, true, None),
            Some(AttentionKind::Waiting)
        );
    }

    #[test]
    fn classifies_idle_as_finished_only_when_latched_from_a_turn() {
        assert_eq!(
            classify_attention(Idle, true, None),
            Some(AttentionKind::Finished)
        );
        assert_eq!(classify_attention(Idle, false, None), None);
    }

    #[test]
    fn classifies_busy_and_offline_as_nothing() {
        assert_eq!(classify_attention(Busy, true, None), None);
        assert_eq!(classify_attention(Offline, true, None), None);
    }

    #[test]
    fn a_kind_exactly_when_input_is_needed() {
        for state in STATES {
            for latch in [false, true] {
                assert_eq!(
                    classify_attention(state, latch, None).is_some(),
                    needs_input(state, latch, None),
                    "{state:?} {latch}"
                );
            }
        }
    }

    // ── nextAcknowledged ─────────────────────────────────────────────────────

    #[test]
    fn acknowledges_a_worktree_the_user_views_while_it_needs_input() {
        assert!(next_acknowledged(false, Waiting, true, true));
        assert!(next_acknowledged(false, Idle, true, true));
    }

    #[test]
    fn re_arms_on_a_new_turn_even_if_acknowledged() {
        assert!(!next_acknowledged(true, Busy, false, false));
        assert!(!next_acknowledged(true, Busy, false, true));
    }

    #[test]
    fn re_arms_when_the_session_goes_offline() {
        assert!(!next_acknowledged(true, Offline, false, false));
    }

    #[test]
    fn drops_the_ack_once_no_input_is_needed() {
        assert!(!next_acknowledged(true, Idle, false, true));
    }

    #[test]
    fn keeps_the_ack_of_an_unviewed_worktree_still_needing_input() {
        assert!(next_acknowledged(true, Waiting, true, false));
        assert!(!next_acknowledged(false, Waiting, true, false));
    }

    // ── projectChanged ───────────────────────────────────────────────────────

    #[test]
    fn a_project_from_none_is_a_change() {
        assert!(project_changed(None, Some("a")));
    }

    #[test]
    fn the_same_project_is_no_change() {
        assert!(!project_changed(Some("a"), Some("a")));
    }

    #[test]
    fn another_project_is_a_change() {
        assert!(project_changed(Some("a"), Some("b")));
    }

    #[test]
    fn back_to_no_project_is_a_change() {
        assert!(project_changed(Some("a"), None));
    }

    // ── the seed path's invariant ────────────────────────────────────────────

    #[test]
    fn a_seeded_idle_is_never_finished() {
        assert_eq!(classify_attention(Idle, false, None), None);
    }

    #[test]
    fn a_seeded_waiting_is_still_waiting() {
        assert_eq!(
            classify_attention(Waiting, false, None),
            Some(AttentionKind::Waiting)
        );
    }

    // ── driven sessions ──────────────────────────────────────────────────────

    fn brokered() -> DriveFacts {
        DriveFacts {
            driven_by: "alpha".into(),
            brokered: true,
        }
    }

    fn escalated() -> DriveFacts {
        DriveFacts {
            driven_by: "alpha".into(),
            brokered: false,
        }
    }

    type Row = (
        &'static str,
        SessionState,
        bool,
        Option<DriveFacts>,
        bool,
        Option<AttentionKind>,
    );

    #[test]
    fn a_drive_quiets_what_its_driver_handles() {
        use AttentionKind::{Finished, Waiting as W};
        let rows: [Row; 7] = [
            ("not driven, waiting", Waiting, false, None, true, Some(W)),
            (
                "driven, waiting, brokered",
                Waiting,
                false,
                Some(brokered()),
                false,
                None,
            ),
            (
                "driven, waiting, escalated",
                Waiting,
                false,
                Some(escalated()),
                true,
                Some(W),
            ),
            (
                "driven, idle after a turn",
                Idle,
                true,
                Some(escalated()),
                false,
                None,
            ),
            ("driven, busy", Busy, true, Some(escalated()), false, None),
            (
                "driven, offline",
                Offline,
                false,
                Some(escalated()),
                false,
                None,
            ),
            (
                "not driven, idle after a turn",
                Idle,
                true,
                None,
                true,
                Some(Finished),
            ),
        ];
        for (label, state, latch, drive, needs, kind) in rows {
            assert_eq!(needs_input(state, latch, drive.as_ref()), needs, "{label}");
            assert_eq!(
                classify_attention(state, latch, drive.as_ref()),
                kind,
                "{label}"
            );
        }
    }

    #[test]
    fn a_kind_exactly_when_input_is_needed_with_and_without_a_drive() {
        for drive in [None, Some(brokered()), Some(escalated())] {
            for state in STATES {
                for latch in [false, true] {
                    assert_eq!(
                        classify_attention(state, latch, drive.as_ref()).is_some(),
                        needs_input(state, latch, drive.as_ref()),
                        "{state:?} {latch} {drive:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_driven_idle_is_never_finished_even_latched() {
        assert_eq!(classify_attention(Idle, true, Some(&brokered())), None);
        assert_eq!(classify_attention(Idle, true, Some(&escalated())), None);
    }

    #[test]
    fn a_brokered_waiting_session_seeds_without_attention() {
        assert_eq!(classify_attention(Waiting, false, Some(&brokered())), None);
        assert_eq!(
            classify_attention(Waiting, false, Some(&escalated())),
            Some(AttentionKind::Waiting)
        );
    }

    #[test]
    fn brokered_without_a_driver_is_no_drive() {
        let mut s = WorktreeSession::new("my-game", "bravo", Waiting);
        s.brokered = true;
        assert_eq!(drive_facts(Some(&s)), None);
        assert!(needs_input(Waiting, false, drive_facts(Some(&s)).as_ref()));
    }

    // ── driveFacts ───────────────────────────────────────────────────────────

    #[test]
    fn no_drive_facts_for_a_missing_or_undriven_session() {
        assert_eq!(drive_facts(None), None);
        let s = WorktreeSession::new("my-game", "bravo", Waiting);
        assert_eq!(drive_facts(Some(&s)), None);
        let mut brokered_only = s.clone();
        brokered_only.brokered = true;
        assert_eq!(drive_facts(Some(&brokered_only)), None);
    }

    #[test]
    fn drive_facts_carry_the_driver_and_whether_a_prompt_is_brokered() {
        let mut s = WorktreeSession::new("my-game", "bravo", Waiting);
        s.driven_by = Some("alpha".into());
        s.brokered = true;
        assert_eq!(drive_facts(Some(&s)), Some(brokered()));
        s.brokered = false;
        assert_eq!(drive_facts(Some(&s)), Some(escalated()));
    }
}

/// `attention.hook.test.ts`'s cases, and the tracker's seeding, news and acknowledgement.
#[cfg(test)]
mod tracker_tests {
    use super::*;
    use SessionState::{Busy, Idle, Offline, Waiting};

    fn ws(state: SessionState, agent: Option<AgentPresence>) -> WorktreeSession {
        let mut s = WorktreeSession::new("proj", "bravo", state);
        s.agent = agent;
        s
    }

    /// The tracker over one ready project, keeping what it notified and badged.
    #[derive(Default)]
    struct Rig {
        latch: AttentionLatch,
        notified: Vec<String>,
        badges: Vec<usize>,
    }

    impl Rig {
        fn look(&mut self, sessions: &[WorktreeSession], viewing: Option<&str>) -> AttentionView {
            let view = self.latch.update(Some("proj"), true, sessions, viewing);
            self.notified.extend(view.news.iter().cloned());
            self.badges.push(view.badge);
            view
        }

        fn render(&mut self, s: WorktreeSession) -> AttentionView {
            self.look(&[s], None)
        }
    }

    const PRESENT: Option<AgentPresence> = Some(AgentPresence::Present);
    const STARTING: Option<AgentPresence> = Some(AgentPresence::Starting);

    #[test]
    fn a_rowless_idle_agent_shown_twice_needs_no_input() {
        let mut r = Rig::default();
        let mut idle = ws(Idle, PRESENT);
        idle.herdr_status = Some("idle".into());
        r.render(idle.clone());
        let v = r.render(idle);
        assert!(r.notified.is_empty());
        assert!(r.badges.iter().all(|b| *b == 0));
        assert!(v.kinds.is_empty());
    }

    #[test]
    fn an_offline_to_idle_lift_needs_no_input() {
        let mut r = Rig::default();
        r.render(ws(Offline, Some(AgentPresence::Absent)));
        r.render(ws(Idle, PRESENT));
        assert!(r.notified.is_empty());
        assert!(r.badges.iter().all(|b| *b == 0));
    }

    #[test]
    fn a_launch_that_becomes_ready_is_not_a_finished_turn() {
        let mut r = Rig::default();
        r.render(ws(Busy, STARTING));
        r.render(ws(Busy, STARTING));
        r.render(ws(Idle, PRESENT));
        assert!(r.notified.is_empty());
        assert!(r.badges.iter().all(|b| *b == 0));
    }

    #[test]
    fn a_real_busy_to_idle_of_a_started_agent_notifies_once_and_badges() {
        let mut r = Rig::default();
        r.render(ws(Busy, STARTING));
        r.render(ws(Busy, PRESENT));
        r.render(ws(Idle, PRESENT));
        let v = r.render(ws(Idle, PRESENT));
        assert_eq!(r.notified, ["bravo"]);
        assert_eq!(r.badges.last(), Some(&1));
        assert_eq!(v.kinds.get("bravo"), Some(&AttentionKind::Finished));
    }

    #[test]
    fn a_stale_row_between_fresh_waiting_views_notifies_once() {
        let mut r = Rig::default();
        r.render(ws(Busy, PRESENT));
        r.render(ws(Waiting, PRESENT));
        let mut stale = ws(Busy, PRESENT);
        stale.stale = true;
        let kept = r.render(stale);
        assert_eq!(kept.kinds.get("bravo"), Some(&AttentionKind::Waiting));
        r.render(ws(Waiting, PRESENT));
        assert_eq!(r.notified, ["bravo"]);
    }

    #[test]
    fn viewing_a_finished_worktree_acknowledges_it_until_its_next_turn() {
        let mut r = Rig::default();
        r.render(ws(Busy, PRESENT));
        assert_eq!(r.render(ws(Idle, PRESENT)).badge, 1);
        // Looking at it (the same sessions again, now viewed) clears the badge, not the kind.
        let seen = r.look(&[ws(Idle, PRESENT)], Some("bravo"));
        assert_eq!(
            (seen.badge, seen.kinds.get("bravo")),
            (0, Some(&AttentionKind::Finished))
        );
        assert_eq!(r.render(ws(Idle, PRESENT)).badge, 0, "it stays seen");
        // Its next turn re-arms it.
        r.render(ws(Busy, PRESENT));
        assert_eq!(r.render(ws(Idle, PRESENT)).badge, 1);
    }

    #[test]
    fn a_seeded_prompt_badges_but_the_seed_never_notifies() {
        let mut r = Rig::default();
        let v = r.render(ws(Waiting, PRESENT));
        assert_eq!(
            (v.badge, v.kinds.get("bravo")),
            (1, Some(&AttentionKind::Waiting))
        );
        assert!(r.notified.is_empty());
    }

    #[test]
    fn a_project_change_or_no_sessions_reseeds() {
        let mut latch = AttentionLatch::new();
        latch.update(Some("proj"), true, &[ws(Busy, PRESENT)], None);
        // Another project's idle is a seed there, not a finished turn here.
        let other = latch.update(Some("other-proj"), true, &[ws(Idle, PRESENT)], None);
        assert!(other.kinds.is_empty());
        latch.update(Some("other-proj"), true, &[ws(Busy, PRESENT)], None);
        assert_eq!(
            latch.update(Some("other-proj"), true, &[], None),
            AttentionView::default()
        );
        // After emptying, the next look seeds: busy -> idle across the gap doesn't latch.
        let after = latch.update(Some("other-proj"), true, &[ws(Idle, PRESENT)], None);
        assert!(after.kinds.is_empty());
    }

    #[test]
    fn a_new_worktree_is_a_baseline_and_a_gone_one_is_forgotten() {
        let mut latch = AttentionLatch::new();
        let mut alpha = WorktreeSession::new("proj", "alpha", Busy);
        latch.update(Some("proj"), true, &[alpha.clone()], None);
        // bravo arrives idle: a baseline, so not finished.
        let bravo = WorktreeSession::new("proj", "bravo", Idle);
        let v = latch.update(Some("proj"), true, &[alpha.clone(), bravo.clone()], None);
        assert!(v.kinds.is_empty());
        // alpha leaves, then comes back idle: a baseline again, not a finished turn.
        latch.update(Some("proj"), true, std::slice::from_ref(&bravo), None);
        alpha.state = Idle;
        let back = latch.update(Some("proj"), true, &[alpha, bravo], None);
        assert!(back.kinds.is_empty());
    }

    #[test]
    fn a_viewed_worktree_never_notifies_and_a_seen_one_stays_quiet() {
        let mut r = Rig::default();
        r.render(ws(Busy, PRESENT));
        // Finishing while viewed: no news, and it is seen.
        let v = r.look(&[ws(Idle, PRESENT)], Some("bravo"));
        assert!(v.news.is_empty());
        assert_eq!(v.badge, 0);
        // Finished (seen) straight to a prompt keeps the acknowledgement and is no rising
        // edge, as `nextAcknowledged` and `useAttention`'s `fire` have it; a turn between
        // re-arms it.
        assert_eq!(
            r.render(ws(Waiting, PRESENT)).news,
            Vec::<String>::new(),
            "waiting from finished is not a rising edge"
        );
        r.render(ws(Busy, PRESENT));
        assert_eq!(r.render(ws(Waiting, PRESENT)).news, ["bravo"]);
    }

    #[test]
    fn an_unready_project_resets_so_nothing_carries_across_a_switch() {
        let mut latch = AttentionLatch::new();
        let busy = ws(Busy, PRESENT);
        latch.update(Some("proj"), true, std::slice::from_ref(&busy), None);
        // A switch away that never became ready, then back: the old busy is forgotten.
        assert_eq!(
            latch.update(Some("other-proj"), false, std::slice::from_ref(&busy), None),
            AttentionView::default()
        );
        let back = latch.update(Some("proj"), true, &[ws(Idle, PRESENT)], None);
        assert!(back.kinds.is_empty() && back.news.is_empty());
        // Unready on the same project resets too.
        latch.update(Some("proj"), true, std::slice::from_ref(&busy), None);
        latch.update(Some("proj"), false, std::slice::from_ref(&busy), None);
        let again = latch.update(Some("proj"), true, &[ws(Idle, PRESENT)], None);
        assert!(again.kinds.is_empty() && again.news.is_empty());
    }

    #[test]
    fn a_seed_a_baseline_or_an_empty_reset_never_notifies() {
        let mut latch = AttentionLatch::new();
        let waiting = ws(Waiting, PRESENT);
        assert!(latch
            .update(Some("proj"), true, std::slice::from_ref(&waiting), None)
            .news
            .is_empty());
        // Emptied, then the same waiting: a fresh seed, not news.
        latch.update(Some("proj"), true, &[], None);
        assert!(latch
            .update(Some("proj"), true, std::slice::from_ref(&waiting), None)
            .news
            .is_empty());
        // A worktree first seen waiting is a baseline.
        let mut alpha = WorktreeSession::new("proj", "alpha", Waiting);
        alpha.agent = PRESENT;
        assert!(latch
            .update(Some("proj"), true, &[waiting, alpha], None)
            .news
            .is_empty());
    }
}

#[cfg(test)]
mod badge_tests {
    use super::*;

    #[test]
    fn a_stale_row_badges_as_its_lane_shows() {
        let mut latch = AttentionLatch::new();
        let mut s = WorktreeSession::new("proj", "bravo", SessionState::Busy);
        latch.update(Some("proj"), true, std::slice::from_ref(&s), None);
        s.state = SessionState::Waiting;
        assert_eq!(
            latch
                .update(Some("proj"), true, std::slice::from_ref(&s), None)
                .badge,
            1
        );
        // A stale busy row keeps the waiting kind, and the badge with it.
        let mut stale = s.clone();
        stale.state = SessionState::Busy;
        stale.stale = true;
        let v = latch.update(Some("proj"), true, std::slice::from_ref(&stale), None);
        assert_eq!((v.badge, v.kinds.len()), (1, 1));
    }
}

#[cfg(test)]
mod background_tests {
    use super::*;

    #[test]
    fn a_background_notification_names_its_project() {
        assert_eq!(
            background_notification_title("other-proj", "alpha"),
            "Keitora — other-proj/alpha"
        );
        let t = background_attention_toast("other-proj", "alpha", "needs attention");
        assert_eq!(t.title.as_deref(), Some("Keitora — other-proj/alpha"));
        // Its own key: never the active project's `alpha` toast.
        assert_ne!(t.key, attention_toast("alpha", "x").key);
        assert_eq!(t.key.as_deref(), Some("attention-other-proj/alpha"));
    }

    #[test]
    fn a_background_notification_shows_only_where_os_notifications_are_on() {
        // (background, suppressed, macos, focused, os)
        assert_eq!(news_route(true, false, false, false, false), None);
        assert_eq!(news_route(true, false, true, true, false), None);
        assert_eq!(news_route(true, true, false, true, true), Some(Route::Os));
        assert_eq!(
            news_route(true, false, true, true, true),
            Some(Route::InApp)
        );
        assert_eq!(news_route(true, false, true, false, true), Some(Route::Os));
        // The active project's: suppressed is nowhere, else in-app without OS ones.
        assert_eq!(news_route(false, true, false, false, true), None);
        assert_eq!(
            news_route(false, false, false, false, false),
            Some(Route::InApp)
        );
    }
}

/// The latch over the Demo's sessions: a launched lane starts, then its turns read as turns.
#[cfg(test)]
mod demo_tests {
    use std::sync::Arc;

    use futures::executor::block_on;
    use keitora_demo::Demo;
    use keitora_surfaces::{AgentPresence, ManualTimer, SessionState, WorktreeSession};

    use super::latch_state;

    fn session(m: &Demo, resolved: &str, wt: &str) -> WorktreeSession {
        block_on(m.keitora().projects.projects_overview())
            .unwrap()
            .into_iter()
            .find(|o| o.resolved_name == resolved)
            .unwrap()
            .sessions
            .into_iter()
            .find(|s| s.worktree == wt)
            .unwrap()
    }

    #[test]
    fn a_launched_lane_starts_then_its_turns_read_as_turns() {
        let m = Demo::named("normal", Arc::new(ManualTimer::new())).unwrap();
        block_on(
            m.keitora()
                .sessions
                .session_launch("proj-core", "main", false),
        )
        .unwrap();
        let main = session(&m, "proj-core", "main");
        assert_eq!(main.agent, Some(AgentPresence::Starting));
        assert_eq!(latch_state(&main), SessionState::Offline);

        let mut saw_busy = false;
        for _ in 0..20 {
            m.tick();
            let s = session(&m, "proj-core", "main");
            if s.state == SessionState::Busy {
                saw_busy = true;
                assert_eq!(s.agent, Some(AgentPresence::Present), "a turn is speech");
            } else if saw_busy {
                assert_eq!(
                    latch_state(&s),
                    SessionState::Idle,
                    "its turn's end latches"
                );
                return;
            }
        }
        panic!("the launched lane never ran a turn (busy seen: {saw_busy})");
    }
}
