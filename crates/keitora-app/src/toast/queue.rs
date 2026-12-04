//! The toast queue behind the app's toasts (`Toast.tsx` and `AttentionBanners.tsx`,
//! both Radix Toast), as a pure state machine on a millisecond clock.
//!
//! - **Regions.** Attention toasts show top-right, every other kind bottom-right, and each
//!   region shows one toast at a time.
//! - **Replacement.** A push replaces the region's toast and restarts its timer, as each
//!   React call re-mounts its Radix toast.
//! - **De-duplication.** A push whose key matches the shown toast's keeps that toast's id,
//!   so the view updates it in place, and restarts the timer.
//! - **Timing.** 5 s, 15 s with an action, 6 s for attention. A region's timer pauses
//!   while the pointer is over it or the keyboard is on one of its buttons, and every timer
//!   pauses while the window is inactive (Radix pauses on hover, focus and window blur); a
//!   resume keeps the time left. The keyboard stays on a region's slot when a newer toast
//!   replaces the focused one, so the newer toast waits too; the view reports the keyboard
//!   leaving (a dismissed card's focus goes elsewhere), so a dismissal leaves the flag be.

/// What a toast says about itself: its region, border and text colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToastKind {
    /// A neutral note (a queued dispatch).
    Info,
    /// A confirmation ("Removed … from the registry.").
    Success,
    /// A failure: React's urgent toast.
    Error,
    /// A worktree that needs input (`AttentionBanners.tsx`), clickable to jump to it.
    Attention,
}

/// Where a toast shows. Each region shows one toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Region {
    /// Bottom-right: info, success and error.
    Notices,
    /// Top-right: attention.
    Attention,
}

pub const REGIONS: [Region; 2] = [Region::Notices, Region::Attention];

impl Region {
    /// The region's slot in per-region arrays (`REGIONS` order).
    pub fn index(self) -> usize {
        match self {
            Region::Notices => 0,
            Region::Attention => 1,
        }
    }
}

impl ToastKind {
    pub fn region(self) -> Region {
        match self {
            ToastKind::Attention => Region::Attention,
            _ => Region::Notices,
        }
    }
}

/// How long a toast stays (React's provider `duration`).
pub const NOTICE_MS: u64 = 5_000;
/// How long a toast with an action stays, so the action can be clicked.
pub const ACTION_MS: u64 = 15_000;
/// How long an attention toast stays.
pub const ATTENTION_MS: u64 = 6_000;

/// One toast's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub kind: ToastKind,
    /// Toasts with the same key are one toast: a push updates it in place.
    pub key: Option<String>,
    pub title: Option<String>,
    pub body: String,
    /// The action button's label.
    pub action: Option<String>,
}

impl Toast {
    pub fn new(kind: ToastKind, body: impl Into<String>) -> Self {
        Toast {
            kind,
            key: None,
            title: None,
            body: body.into(),
            action: None,
        }
    }

    pub fn info(body: impl Into<String>) -> Self {
        Toast::new(ToastKind::Info, body)
    }

    pub fn success(body: impl Into<String>) -> Self {
        Toast::new(ToastKind::Success, body)
    }

    pub fn error(body: impl Into<String>) -> Self {
        Toast::new(ToastKind::Error, body)
    }

    pub fn attention(title: impl Into<String>, body: impl Into<String>) -> Self {
        Toast::new(ToastKind::Attention, body).title(title)
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn action(mut self, label: impl Into<String>) -> Self {
        self.action = Some(label.into());
        self
    }

    /// How long it stays before it hides itself.
    pub fn duration_ms(&self) -> u64 {
        match (self.kind, &self.action) {
            (ToastKind::Attention, _) => ATTENTION_MS,
            (_, Some(_)) => ACTION_MS,
            (_, None) => NOTICE_MS,
        }
    }
}

pub type ToastId = u64;

/// The toast a region shows, with its timer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub id: ToastId,
    pub toast: Toast,
    /// The push that showed or last updated it: the larger, the newer.
    seq: u64,
    /// Time left when the timer last stopped (or started).
    remaining_ms: u64,
    /// Running since this instant; `None` while paused.
    since: Option<u64>,
}

impl Shown {
    /// When it hides itself, while its timer runs.
    pub fn deadline(&self) -> Option<u64> {
        self.since.map(|s| s + self.remaining_ms)
    }

    fn pause(&mut self, now: u64) {
        if let Some(s) = self.since.take() {
            self.remaining_ms = self.remaining_ms.saturating_sub(now.saturating_sub(s));
        }
    }

    fn resume(&mut self, now: u64) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }
}

/// What a push did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    /// A new toast, replacing whatever the region showed.
    New(ToastId),
    /// The shown toast with the same key, updated in place.
    Updated(ToastId),
}

impl Pushed {
    pub fn id(self) -> ToastId {
        match self {
            Pushed::New(id) | Pushed::Updated(id) => id,
        }
    }
}

/// Every region's toast and the pause state.
#[derive(Clone, Debug, Default)]
pub struct ToastStack {
    next: ToastId,
    /// Pushes so far, updates included.
    pushes: u64,
    slots: [Option<Shown>; 2],
    hovered: [bool; 2],
    /// The keyboard is on one of the region's buttons.
    focused: [bool; 2],
    inactive: bool,
}

impl ToastStack {
    pub fn new() -> Self {
        ToastStack::default()
    }

    fn paused(&self, region: Region) -> bool {
        self.inactive || self.hovered[region.index()] || self.focused[region.index()]
    }

    /// Show `toast` in its region at `now`.
    pub fn push(&mut self, toast: Toast, now: u64) -> Pushed {
        let region = toast.kind.region();
        let paused = self.paused(region);
        let slot = &mut self.slots[region.index()];
        let same = slot
            .as_ref()
            .filter(|s| toast.key.is_some() && s.toast.key == toast.key)
            .map(|s| s.id);
        let pushed = match same {
            Some(id) => Pushed::Updated(id),
            None => {
                self.next += 1;
                Pushed::New(self.next)
            }
        };
        self.pushes += 1;
        *slot = Some(Shown {
            id: pushed.id(),
            seq: self.pushes,
            remaining_ms: toast.duration_ms(),
            toast,
            since: (!paused).then_some(now),
        });
        pushed
    }

    /// Hide toast `id`; false when it no longer shows. Its region is no longer hovered:
    /// the card under the pointer is gone, and no hover-off will come for it.
    pub fn dismiss(&mut self, id: ToastId) -> bool {
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|s| s.id == id) {
                *slot = None;
                self.hovered[i] = false;
                return true;
            }
        }
        false
    }

    /// The pointer entered or left a region's toast.
    pub fn set_hovered(&mut self, region: Region, hovered: bool, now: u64) {
        self.hovered[region.index()] = hovered;
        self.sync(region, now);
    }

    /// The keyboard came to or left a region's toast.
    pub fn set_focused(&mut self, region: Region, focused: bool, now: u64) {
        self.focused[region.index()] = focused;
        self.sync(region, now);
    }

    /// The window became active or inactive.
    pub fn set_window_active(&mut self, active: bool, now: u64) {
        self.inactive = !active;
        for r in REGIONS {
            self.sync(r, now);
        }
    }

    fn sync(&mut self, region: Region, now: u64) {
        let paused = self.paused(region);
        if let Some(s) = &mut self.slots[region.index()] {
            if paused {
                s.pause(now);
            } else {
                s.resume(now);
            }
        }
    }

    /// Hide every toast whose time is up at `now`; their ids.
    pub fn expire(&mut self, now: u64) -> Vec<ToastId> {
        let mut gone = Vec::new();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot
                .as_ref()
                .and_then(Shown::deadline)
                .is_some_and(|d| d <= now)
            {
                if let Some(s) = slot.take() {
                    gone.push(s.id);
                    self.hovered[i] = false;
                }
            }
        }
        gone
    }

    /// The region's toast.
    pub fn shown(&self, region: Region) -> Option<&Shown> {
        self.slots[region.index()].as_ref()
    }

    /// The shown toast pushed last, an update by key included.
    pub fn newest(&self) -> Option<&Shown> {
        self.slots.iter().flatten().max_by_key(|s| s.seq)
    }

    /// The toast with this id.
    pub fn get(&self, id: ToastId) -> Option<&Shown> {
        self.slots.iter().flatten().find(|s| s.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_follow_react() {
        assert_eq!(Toast::error("x").duration_ms(), 5_000);
        assert_eq!(Toast::info("x").action("Undo").duration_ms(), 15_000);
        assert_eq!(Toast::attention("t", "b").duration_ms(), 6_000);
        assert_eq!(Toast::attention("t", "b").action("Go").duration_ms(), 6_000);
    }

    #[test]
    fn attention_shows_apart_from_the_rest() {
        assert_eq!(ToastKind::Attention.region(), Region::Attention);
        for k in [ToastKind::Info, ToastKind::Success, ToastKind::Error] {
            assert_eq!(k.region(), Region::Notices);
        }
        let mut s = ToastStack::new();
        let a = s.push(Toast::error("e"), 0).id();
        let b = s.push(Toast::attention("t", "b"), 0).id();
        assert_eq!(s.shown(Region::Notices).unwrap().id, a);
        assert_eq!(s.shown(Region::Attention).unwrap().id, b);
    }

    #[test]
    fn a_push_replaces_the_region_toast_and_restarts_the_timer() {
        let mut s = ToastStack::new();
        let a = s.push(Toast::error("one"), 0);
        let b = s.push(Toast::error("two"), 4_000);
        assert!(matches!(a, Pushed::New(_)) && matches!(b, Pushed::New(_)));
        assert_ne!(a.id(), b.id());
        let shown = s.shown(Region::Notices).unwrap();
        assert_eq!(shown.toast.body, "two");
        assert_eq!(shown.deadline(), Some(9_000));
        assert!(s.get(a.id()).is_none());
    }

    #[test]
    fn the_same_key_updates_in_place() {
        let mut s = ToastStack::new();
        let a = s.push(Toast::info("Queued #2").key("q"), 0);
        let b = s.push(Toast::info("Queued #3").key("q"), 1_000);
        assert_eq!(b, Pushed::Updated(a.id()));
        let shown = s.shown(Region::Notices).unwrap();
        assert_eq!(shown.toast.body, "Queued #3");
        assert_eq!(shown.deadline(), Some(6_000));
        // Another key, or none, is a new toast.
        assert!(matches!(
            s.push(Toast::info("x").key("r"), 0),
            Pushed::New(_)
        ));
        assert!(matches!(s.push(Toast::info("x"), 0), Pushed::New(_)));
        assert!(matches!(s.push(Toast::info("x"), 0), Pushed::New(_)));
    }

    #[test]
    fn toasts_expire_at_their_deadline() {
        let mut s = ToastStack::new();
        let a = s.push(Toast::error("e"), 100).id();
        assert!(s.expire(5_099).is_empty());
        assert_eq!(s.expire(5_100), vec![a]);
        assert!(s.is_empty());
    }

    #[test]
    fn hover_pauses_its_region_and_resume_keeps_the_time_left() {
        let mut s = ToastStack::new();
        let n = s.push(Toast::error("e"), 0).id();
        let a = s.push(Toast::attention("t", "b"), 0).id();
        s.set_hovered(Region::Notices, true, 2_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), None);
        // The other region keeps running.
        assert_eq!(s.expire(60_000), vec![a]);
        s.set_hovered(Region::Notices, false, 60_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(63_000));
        assert_eq!(s.expire(63_000), vec![n]);
    }

    #[test]
    fn an_inactive_window_pauses_every_region() {
        let mut s = ToastStack::new();
        s.push(Toast::error("e"), 0);
        s.push(Toast::attention("t", "b"), 0);
        s.set_window_active(false, 1_000);
        assert!(s.expire(100_000).is_empty());
        // A toast pushed meanwhile waits too.
        s.push(Toast::info("i").key("k"), 100_000);
        assert!(s.expire(200_000).is_empty());
        s.set_window_active(true, 200_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(205_000));
        assert_eq!(
            s.shown(Region::Attention).unwrap().deadline(),
            Some(205_000)
        );
        // Hovered and inactive: only both clearing resumes it.
        s.set_hovered(Region::Notices, true, 201_000);
        s.set_window_active(false, 202_000);
        s.set_window_active(true, 203_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), None);
        s.set_hovered(Region::Notices, false, 203_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(207_000));
    }

    #[test]
    fn a_dismissed_hovered_toast_does_not_pause_the_next_one() {
        // The × (or an attention body click) removes the card under the pointer, so no
        // hover-off arrives; the next toast in that corner must still run its timer.
        let mut s = ToastStack::new();
        let a = s.push(Toast::error("e"), 0).id();
        s.set_hovered(Region::Notices, true, 1_000);
        assert!(s.dismiss(a));
        let b = s.push(Toast::error("next"), 2_000).id();
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(7_000));
        assert_eq!(s.expire(7_000), vec![b]);
        // The same for the attention corner.
        let c = s.push(Toast::attention("t", "b"), 0).id();
        s.set_hovered(Region::Attention, true, 0);
        assert!(s.dismiss(c));
        s.push(Toast::attention("t", "b2"), 10_000);
        assert_eq!(s.shown(Region::Attention).unwrap().deadline(), Some(16_000));
    }

    #[test]
    fn the_keyboard_on_a_toast_pauses_its_region_until_it_leaves() {
        let mut s = ToastStack::new();
        let n = s.push(Toast::error("e"), 0).id();
        let a = s.push(Toast::attention("t", "b"), 0).id();
        s.set_focused(Region::Notices, true, 1_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), None);
        // The other region keeps running.
        assert_eq!(s.expire(60_000), vec![a]);
        // A toast replacing the focused one waits too: the keyboard stays on its slot.
        let m = s.push(Toast::error("next"), 60_000).id();
        assert_ne!(m, n);
        assert!(s.expire(120_000).is_empty());
        s.set_focused(Region::Notices, false, 120_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(125_000));
        // Focused and hovered: only both clearing resumes it.
        s.set_focused(Region::Notices, true, 121_000);
        s.set_hovered(Region::Notices, true, 121_000);
        s.set_focused(Region::Notices, false, 122_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), None);
        s.set_hovered(Region::Notices, false, 122_000);
        assert_eq!(s.shown(Region::Notices).unwrap().deadline(), Some(126_000));
        assert_eq!(s.expire(126_000), vec![m]);
    }

    #[test]
    fn the_newest_is_the_last_pushed_counting_updates_by_key() {
        let mut s = ToastStack::new();
        assert_eq!(s.newest(), None);
        let a = s.push(Toast::attention("t", "b").key("a"), 0).id();
        let n = s.push(Toast::error("e"), 0).id();
        assert_eq!(s.newest().map(|t| t.id), Some(n));
        // An update keeps its id but is the newest push.
        assert_eq!(
            s.push(Toast::attention("t", "c").key("a"), 0),
            Pushed::Updated(a)
        );
        assert_eq!(s.newest().map(|t| t.id), Some(a));
        s.dismiss(a);
        assert_eq!(s.newest().map(|t| t.id), Some(n));
    }

    #[test]
    fn dismiss_hides_only_a_shown_toast() {
        let mut s = ToastStack::new();
        let a = s.push(Toast::error("e"), 0).id();
        assert!(s.dismiss(a));
        assert!(!s.dismiss(a));
        assert!(s.is_empty());
    }
}
