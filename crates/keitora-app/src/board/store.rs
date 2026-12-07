//! `BoardStore`: plain data, no GPUI. It holds the active project's board (tasks and
//! the dispatched reservations), the board's own UI state (the inline error, the
//! selected card, show done, the Done lane's collapse, the tag filter and the
//! fly-in), and what it reads from the rail (`BoardInputs`: the active project, its
//! worktree names and sessions, and the actor). From those it derives the lanes
//! (`build_lanes`) and, per worktree row, a `RowProps`: everything that row renders. A
//! row is "changed" exactly when its props differ, so a task change re-renders only the
//! rows it touches.
//!
//! Snapshots are stamped with their project (`tasks_for_project`): one for another
//! project is dropped. A project switch seeds the board from a per-project cache, so a
//! switch back shows the last board at once while the fresh read is in flight.
//!
//! A card drag lives here too: the dragged card, each lane's `decide_lane` decision for
//! it, and the lane under the pointer. Starting or ending a drag changes every row's
//! props once (their decision chips); moving between lanes changes only the old and the
//! new lane's `over` flag, patched in place without a rebuild.
//!
//! **Sharing.** A lane's cards are an `Rc<[CardView]>`, each card's content an
//! `Rc<CardContent>` built only when what the card shows changes: a rebuild reuses the
//! last content of every card it would draw the same, and a lane's slice when all its
//! cards are the same. So props compare by pointer, and handing them to a view is a
//! refcount bump. A selection, the menu and a drag's start and end patch the flags of the
//! cards they touch (and the lanes' decisions) in place, without a rebuild.

pub mod intents;
mod task_cache;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::SharedString;

use crate::board::dispatch_menu::{
    decide_lane, dispatch_menu_targets, Decision, DispatchMenuModel,
};
use crate::board::lanes::{
    build_lanes, card_decorators, dispatched_set, front_reserved_by_worktree, lane_status_text,
    Lane, LaneKind, DONE_LANE, OPEN_LANE,
};
use crate::board::store::task_cache::{tasks_for_project, TaskCache};
use crate::board::tag_filter::{active_selection, available_tags, filter_tasks_by_tags};
use keitora_surfaces::tasks::{BoardSnapshot, Reservation, TaskStatus, TaskWithDeps};
use keitora_surfaces::{SessionState, WorktreeSession};

use super::card::{
    card_state, fly_for, same_cards, CardContent, CardContext, CardFlags, CardView, Cards,
};

/// What the board reads from the rail.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardInputs {
    /// The active project's resolved name, once its worktrees are loaded.
    pub project: Option<String>,
    /// The active project's worktrees, in the rail's order.
    pub worktree_names: Vec<String>,
    /// The active project's sessions, by worktree.
    pub sessions: HashMap<String, WorktreeSession>,
    /// The selected worktree: who claims a task.
    pub actor: Option<String>,
}

/// A card that was just injected into a worktree: its fly-in line and fade, and the
/// row's header flash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlyIn {
    pub id: i64,
    pub worktree: String,
}

/// A card being dragged: each lane's decision for it, and the lane under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct CardDragState {
    pub id: i64,
    /// By lane key: every worktree row, `open` and `done`.
    pub decisions: HashMap<String, Decision>,
    /// The lane under the pointer.
    pub over: Option<String>,
}

/// A side lane (Open or Done) as the board view draws it.
#[derive(Clone, Debug)]
pub struct SideLane {
    pub key: SharedString,
    pub label: SharedString,
    pub status: SharedString,
    /// The cards shown (on Open, those the tag filter lets through).
    pub count: usize,
    pub cards: Cards,
    /// The lane's decision for the card being dragged.
    pub decision: Option<Decision>,
    /// The dragged card is over this lane (Open only: Done is never a target).
    pub over: bool,
    /// Open only: every tag on the lane's cards (no filter control without any).
    pub tags: Rc<[String]>,
    /// Open only: the selected tags still present on the lane.
    pub selected_tags: Rc<[String]>,
}

impl Default for SideLane {
    fn default() -> Self {
        SideLane {
            key: SharedString::default(),
            label: SharedString::default(),
            status: SharedString::default(),
            count: 0,
            cards: Rc::new([]),
            decision: None,
            over: false,
            tags: Rc::new([]),
            selected_tags: Rc::new([]),
        }
    }
}

impl PartialEq for SideLane {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
            && self.label == o.label
            && self.status == o.status
            && self.count == o.count
            && self.decision == o.decision
            && self.over == o.over
            && same_cards(&self.cards, &o.cards)
            && self.tags == o.tags
            && self.selected_tags == o.selected_tags
    }
}

impl SideLane {
    /// The tag filter narrows the lane.
    pub fn filtered(&self) -> bool {
        !self.selected_tags.is_empty()
    }
}

/// Everything one worktree row renders from.
#[derive(Clone, Debug)]
pub struct RowProps {
    pub key: SharedString,
    pub label: SharedString,
    pub state: SessionState,
    /// No tasks, and its session is absent or offline: the row is dimmed.
    pub empty_offline: bool,
    pub cards: Cards,
    /// A card was just injected here: the name column flashes.
    pub flash: bool,
    /// The last row draws no divider under it.
    pub last: bool,
    /// The row's decision for the card being dragged.
    pub decision: Option<Decision>,
    /// The dragged card is over this row.
    pub over: bool,
}

impl PartialEq for RowProps {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
            && self.label == o.label
            && self.state == o.state
            && self.empty_offline == o.empty_offline
            && self.flash == o.flash
            && self.last == o.last
            && self.decision == o.decision
            && self.over == o.over
            && same_cards(&self.cards, &o.cards)
    }
}

/// What an update changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardChanges {
    /// Rows whose props changed (new rows included).
    pub rows: BTreeSet<String>,
    /// The rows changed in order or membership.
    pub list: bool,
    /// Something the board view itself draws changed (the header, or which lanes show).
    pub board: bool,
    /// The Open lane changed.
    pub open: bool,
    /// The Done lane changed (its cards, or its collapse).
    pub done: bool,
    /// The active project changed: the board must be read again.
    pub project: bool,
}

impl BoardChanges {
    /// Both changes.
    pub fn merge(mut self, o: BoardChanges) -> BoardChanges {
        self.rows.extend(o.rows);
        self.list |= o.list;
        self.board |= o.board;
        self.open |= o.open;
        self.done |= o.done;
        self.project |= o.project;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
            && !self.list
            && !self.board
            && !self.open
            && !self.done
            && !self.project
    }
}

#[derive(Default)]
pub struct BoardStore {
    /// Moves on every applied board read (identical or not): what the inspector reads
    /// its task again on.
    revision: u64,
    inputs: BoardInputs,
    tasks: Vec<TaskWithDeps>,
    reservations: Vec<Reservation>,
    /// The last board seen per project, to seed a switch back.
    cache: TaskCache,
    reservation_cache: HashMap<String, Vec<Reservation>>,
    /// The project whose snapshot has landed.
    loaded_for: Option<String>,
    error: Option<String>,
    selected: Option<i64>,
    show_done: bool,
    done_collapsed: bool,
    /// The Open lane's selected tags (as chosen; pruned to the tags present).
    filter: Vec<String>,
    fly_in: Option<FlyIn>,
    /// The card being dragged.
    drag: Option<CardDragState>,
    /// The card whose "Dispatch to…" menu is open.
    menu: Option<i64>,
    /// Tasks with a claim, release or dispatch in flight: a second one is ignored.
    inflight: HashSet<i64>,
    // Derived.
    open: Option<SideLane>,
    done: Option<SideLane>,
    rows: Vec<RowProps>,
}

impl BoardStore {
    pub fn new(show_done: bool) -> Self {
        let mut s = BoardStore {
            show_done,
            ..BoardStore::default()
        };
        s.recompute();
        s
    }

    pub fn inputs(&self) -> &BoardInputs {
        &self.inputs
    }

    /// The project's tasks, as last read.
    pub fn tasks(&self) -> &[TaskWithDeps] {
        &self.tasks
    }

    pub fn task(&self, id: i64) -> Option<&TaskWithDeps> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// The active project's snapshot has landed.
    #[cfg(any(test, feature = "screenshot", feature = "perf"))]
    pub fn loaded(&self) -> bool {
        self.inputs.project.is_some() && self.loaded_for == self.inputs.project
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn selected(&self) -> Option<i64> {
        self.selected
    }

    pub fn show_done(&self) -> bool {
        self.show_done
    }

    pub fn done_collapsed(&self) -> bool {
        self.done_collapsed
    }

    pub fn fly_in(&self) -> Option<&FlyIn> {
        self.fly_in.as_ref()
    }

    pub fn open_lane(&self) -> Option<&SideLane> {
        self.open.as_ref()
    }

    /// The Done lane, while show done is on.
    pub fn done_lane(&self) -> Option<&SideLane> {
        self.done.as_ref().filter(|_| self.show_done)
    }

    pub fn rows(&self) -> &[RowProps] {
        &self.rows
    }

    pub fn row(&self, key: &str) -> Option<&RowProps> {
        self.rows.iter().find(|r| r.key == key)
    }

    /// Every lane's cards: the rows', Open's and Done's (shown or not).
    fn lanes_cards(&self) -> impl Iterator<Item = &Cards> {
        self.rows
            .iter()
            .map(|r| &r.cards)
            .chain(self.open.iter().map(|l| &l.cards))
            .chain(self.done.iter().map(|l| &l.cards))
    }

    /// A card's flags from the selection, the drag and the menu.
    fn flags(&self, id: i64) -> CardFlags {
        flags_for(
            id,
            self.selected,
            self.drag.as_ref().map(|d| d.id),
            self.menu,
        )
    }

    // ── Inputs ───────────────────────────────────────────────────────────────

    /// New inputs from the rail. A change of project seeds the board from the cache
    /// (empty for a project not seen yet) and forgets the old project's selection,
    /// messages and fly-in.
    pub fn set_inputs(&mut self, inputs: BoardInputs) -> BoardChanges {
        if inputs == self.inputs {
            return BoardChanges::default();
        }
        let project_changed = inputs.project != self.inputs.project;
        self.inputs = inputs;
        if project_changed {
            let p = self.inputs.project.clone().unwrap_or_default();
            self.tasks = self.cache.get(&p).map(<[_]>::to_vec).unwrap_or_default();
            self.reservations = self.reservation_cache.get(&p).cloned().unwrap_or_default();
            self.selected = None;
            self.error = None;
            self.fly_in = None;
            self.drag = None;
            self.menu = None;
            // The new project's board isn't read yet, even when the cache seeds it.
            self.loaded_for = None;
        }
        let mut ch = self.recompute();
        ch.project = project_changed;
        ch.board |= project_changed;
        ch
    }

    /// A snapshot read. One stamped with another project than the active one is
    /// dropped (`None`); otherwise it replaces the board, is cached for the project, and
    /// clears the inline error (the board is readable again).
    pub fn apply_snapshot(&mut self, snap: BoardSnapshot) -> Option<BoardChanges> {
        let tasks = tasks_for_project(Some(&snap), self.inputs.project.as_deref())?.clone();
        let first = self.loaded_for.as_deref() != Some(snap.project.as_str());
        self.cache.set(&snap.project, &tasks);
        self.reservation_cache
            .insert(snap.project.clone(), snap.reservations.clone());
        self.tasks = tasks;
        self.reservations = snap.reservations;
        self.loaded_for = Some(snap.project);
        self.revision += 1;
        if self.selected.is_some_and(|id| self.task(id).is_none()) {
            self.selected = None;
        }
        if self.menu.is_some_and(|id| self.task(id).is_none()) {
            self.menu = None;
        }
        let mut ch = self.recompute();
        ch.board |= first | self.error.take().is_some();
        Some(ch)
    }

    /// How many board reads have applied.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    // ── UI state ─────────────────────────────────────────────────────────────

    /// Select a card (`None` clears): only the old and the new card's lanes change.
    pub fn select(&mut self, id: Option<i64>) -> BoardChanges {
        if self.selected == id {
            return BoardChanges::default();
        }
        let old = std::mem::replace(&mut self.selected, id);
        self.patch_flags(&[old, id])
    }

    pub fn set_show_done(&mut self, on: bool) -> BoardChanges {
        if self.show_done == on {
            return BoardChanges::default();
        }
        self.show_done = on;
        BoardChanges {
            board: true,
            ..BoardChanges::default()
        }
    }

    pub fn toggle_done_collapsed(&mut self) -> BoardChanges {
        self.done_collapsed = !self.done_collapsed;
        BoardChanges {
            done: true,
            ..BoardChanges::default()
        }
    }

    /// Set (or clear) the inline error.
    pub fn set_error(&mut self, e: Option<String>) -> BoardChanges {
        if self.error == e {
            return BoardChanges::default();
        }
        self.error = e;
        BoardChanges {
            board: true,
            ..BoardChanges::default()
        }
    }

    /// A board read for `project` failed. Its error shows only while that project is
    /// still the active one: a read issued before a switch says nothing about this board.
    pub fn read_failed(&mut self, project: Option<&str>, message: String) -> BoardChanges {
        if self.inputs.project.as_deref() != project {
            return BoardChanges::default();
        }
        self.set_error(Some(message))
    }

    /// A fresh inject: fly the card in on its row.
    pub fn set_fly_in(&mut self, fly: Option<FlyIn>) -> BoardChanges {
        if self.fly_in == fly {
            return BoardChanges::default();
        }
        self.fly_in = fly;
        self.recompute()
    }

    // ── Drag ─────────────────────────────────────────────────────────────────

    pub fn drag(&self) -> Option<&CardDragState> {
        self.drag.as_ref()
    }

    /// Each lane's decision for dropping `id` (`None` for a task not on the board).
    fn decisions_for(&self, id: i64) -> Option<HashMap<String, Decision>> {
        let t = self.task(id)?;
        let s = &self.inputs.sessions;
        let mut out: HashMap<String, Decision> = self
            .inputs
            .worktree_names
            .iter()
            .map(|w| (w.clone(), decide_lane(t, w, true, s)))
            .collect();
        out.insert(OPEN_LANE.into(), decide_lane(t, OPEN_LANE, false, s));
        out.insert(DONE_LANE.into(), decide_lane(t, DONE_LANE, false, s));
        Some(out)
    }

    /// Pick up a card: every lane shows its decision. `None` for a terminal card or one
    /// not on the board (neither can be dragged).
    pub fn begin_drag(&mut self, id: i64) -> Option<BoardChanges> {
        if self.task(id)?.status.is_terminal() {
            return None;
        }
        let decisions = self.decisions_for(id)?;
        let old = self.drag.as_ref().map(|d| d.id);
        self.drag = Some(CardDragState {
            id,
            decisions,
            over: None,
        });
        // A drag closes the card menu, as a press outside it would.
        let menu = self.menu.take();
        let ch = self.patch_flags(&[Some(id), old, menu]);
        Some(ch.merge(self.patch_decisions()))
    }

    /// The pointer is now over `key` (or no lane). Only the old and the new lane change:
    /// their `over` flag is patched in place.
    pub fn set_over(&mut self, key: Option<String>) -> BoardChanges {
        let Some(drag) = self.drag.as_mut() else {
            return BoardChanges::default();
        };
        if drag.over == key {
            return BoardChanges::default();
        }
        let old = std::mem::replace(&mut drag.over, key.clone());
        let mut ch = BoardChanges::default();
        for (k, on) in [(old, false), (key, true)] {
            let Some(k) = k else { continue };
            if k == OPEN_LANE {
                if let Some(l) = self.open.as_mut() {
                    l.over = on;
                    ch.open = true;
                }
            } else if let Some(r) = self.rows.iter_mut().find(|r| r.key == k) {
                r.over = on;
                ch.rows.insert(k);
            }
        }
        ch
    }

    /// Where the card would land now: the lane under the pointer, its decision, and the
    /// card.
    pub fn drop_target(&self) -> Option<(String, Decision, i64)> {
        let d = self.drag.as_ref()?;
        let key = d.over.clone()?;
        let decision = *d.decisions.get(&key)?;
        Some((key, decision, d.id))
    }

    /// The drag is over (dropped or cancelled): every lane loses its decision.
    pub fn end_drag(&mut self) -> BoardChanges {
        let Some(d) = self.drag.take() else {
            return BoardChanges::default();
        };
        self.patch_flags(&[Some(d.id)])
            .merge(self.patch_decisions())
    }

    /// Each lane's decision and `over` from the drag as it is now, patched in place.
    fn patch_decisions(&mut self) -> BoardChanges {
        let drag = self.drag.as_ref();
        let decision = |key: &str| drag.and_then(|d| d.decisions.get(key).copied());
        let over = |key: &str| drag.is_some_and(|d| d.over.as_deref() == Some(key));
        let mut ch = BoardChanges::default();
        for r in &mut self.rows {
            let (d, o) = (decision(&r.key), over(&r.key));
            if (r.decision, r.over) != (d, o) {
                (r.decision, r.over) = (d, o);
                ch.rows.insert(r.key.to_string());
            }
        }
        for (lane, changed) in [
            (&mut self.open, &mut ch.open),
            (&mut self.done, &mut ch.done),
        ] {
            if let Some(l) = lane.as_mut() {
                let (d, o) = (decision(&l.key), over(&l.key));
                if (l.decision, l.over) != (d, o) {
                    (l.decision, l.over) = (d, o);
                    *changed = true;
                }
            }
        }
        ch
    }

    /// The flags of cards `ids` from the store as it is now, patched in place: only the
    /// lanes holding one of them get a new slice, and only those change.
    fn patch_flags(&mut self, ids: &[Option<i64>]) -> BoardChanges {
        let (sel, drag, menu) = (self.selected, self.drag.as_ref().map(|d| d.id), self.menu);
        let touched = |c: &CardView| ids.contains(&Some(c.content.id));
        let patch = |cards: &mut Cards| -> bool {
            let stale = |c: &CardView| touched(c) && c.flags != flags_for(c.id, sel, drag, menu);
            if !cards.iter().any(stale) {
                return false;
            }
            *cards = cards
                .iter()
                .map(|c| CardView {
                    content: c.content.clone(),
                    flags: flags_for(c.id, sel, drag, menu),
                })
                .collect();
            true
        };
        let mut ch = BoardChanges::default();
        for r in &mut self.rows {
            if patch(&mut r.cards) {
                ch.rows.insert(r.key.to_string());
            }
        }
        if let Some(l) = self.open.as_mut() {
            ch.open = patch(&mut l.cards);
        }
        if let Some(l) = self.done.as_mut() {
            ch.done = patch(&mut l.cards);
        }
        ch
    }

    /// What dropping (or picking) `id` on lane `key` would do now, from the board and
    /// the sessions as they are: a menu built earlier may have gone stale.
    pub fn decision(&self, id: i64, key: &str) -> Option<Decision> {
        let t = self.task(id)?;
        let worktree = key != OPEN_LANE && key != DONE_LANE;
        Some(decide_lane(t, key, worktree, &self.inputs.sessions))
    }

    // ── Dispatch menu ────────────────────────────────────────────────────────

    pub fn menu(&self) -> Option<i64> {
        self.menu
    }

    /// Open the "Dispatch to…" menu on a card (`None` closes it): only the old and the
    /// new card's lanes change.
    pub fn set_menu(&mut self, id: Option<i64>) -> BoardChanges {
        if self.menu == id {
            return BoardChanges::default();
        }
        let old = std::mem::replace(&mut self.menu, id);
        self.patch_flags(&[old, id])
    }

    /// The menu's targets for a card, from the rail's worktrees and sessions.
    pub fn menu_model(&self, id: i64) -> Option<DispatchMenuModel> {
        let t = self.task(id)?;
        Some(dispatch_menu_targets(
            t,
            &self.inputs.worktree_names,
            &self.inputs.sessions,
        ))
    }

    // ── Tag filter ───────────────────────────────────────────────────────────

    #[cfg(test)]
    pub fn filter(&self) -> &[String] {
        &self.filter
    }

    /// Select a tag, or deselect it.
    pub fn toggle_tag(&mut self, tag: &str) -> BoardChanges {
        match self.filter.iter().position(|t| t == tag) {
            Some(i) => {
                self.filter.remove(i);
            }
            None => self.filter.push(tag.to_string()),
        }
        self.recompute()
    }

    pub fn clear_filter(&mut self) -> BoardChanges {
        if self.filter.is_empty() {
            return BoardChanges::default();
        }
        self.filter.clear();
        self.recompute()
    }

    // ── Derivation ───────────────────────────────────────────────────────────

    /// Rebuild the lanes and every row's props; report what changed.
    pub fn recompute(&mut self) -> BoardChanges {
        // The fly-in ends when its card leaves `open` (the agent claimed it) or goes.
        if let Some(f) = &self.fly_in {
            let open = self
                .task(f.id)
                .is_some_and(|t| t.status == TaskStatus::Open);
            if !open {
                self.fly_in = None;
            }
        }
        let lanes = build_lanes(
            &self.tasks,
            &self.inputs.worktree_names,
            &self.inputs.sessions,
        );
        let front = front_reserved_by_worktree(&lanes);
        let dispatched = dispatched_set(&self.reservations);
        // A drag in flight follows the board: its decisions are worked out again from
        // the card as it is now (gone: no lane takes it).
        if let Some(id) = self.drag.as_ref().map(|d| d.id) {
            let decisions = self.decisions_for(id).unwrap_or_default();
            if let Some(d) = self.drag.as_mut() {
                d.decisions = decisions;
            }
        }
        let drag = self.drag.as_ref();
        let decision = |key: &str| drag.and_then(|d| d.decisions.get(key).copied());
        let over = |key: &str| drag.is_some_and(|d| d.over.as_deref() == Some(key));
        // The contents built last time, by card: reused when they would show the same.
        let old: HashMap<i64, &Rc<CardContent>> = self
            .lanes_cards()
            .flat_map(|cards| cards.iter())
            .map(|c| (c.content.id, &c.content))
            .collect();
        // A lane's cards; its last slice when every card is the same.
        let cards = |lane: &Lane, tasks: &[TaskWithDeps], last: Option<&Cards>| -> Cards {
            let c = CardContext {
                lane_key: &lane.key,
                worktree_lane: lane.kind == LaneKind::Worktree,
                fly_in: self.fly_in.as_ref(),
                actor: self.inputs.actor.is_some(),
            };
            let built: Vec<CardView> = tasks
                .iter()
                .map(|t| {
                    let deco = card_decorators(t, lane, &front, &self.inputs.sessions, &dispatched);
                    let state = card_state(t, &c, deco);
                    let fly = fly_for(t, &c);
                    let content = match old.get(&t.id) {
                        Some(o) if o.matches(t, state, fly) => Rc::clone(o),
                        _ => Rc::new(CardContent::new(t, state, fly)),
                    };
                    CardView {
                        content,
                        flags: self.flags(t.id),
                    }
                })
                .collect();
            match last {
                Some(l) if **l == *built => l.clone(),
                _ => built.into(),
            }
        };
        let text = |last: Option<&SharedString>, s: &str| match last {
            Some(l) if **l == *s => l.clone(),
            _ => SharedString::from(s.to_string()),
        };
        let list = |last: Option<&Rc<[String]>>, v: Vec<String>| -> Rc<[String]> {
            match last {
                Some(l) if **l == *v => l.clone(),
                _ => v.into(),
            }
        };
        let mut open = None;
        let mut done = None;
        let mut pruned = None;
        let mut rows = Vec::with_capacity(lanes.len());
        for lane in &lanes {
            match lane.kind {
                LaneKind::Unassigned => {
                    // The tag filter narrows the Open lane only; the chip counts what shows.
                    let tags = available_tags(&lane.tasks);
                    let active = active_selection(&self.filter, &tags);
                    let shown = filter_tasks_by_tags(&lane.tasks, &active);
                    if active.len() != self.filter.len() {
                        pruned = Some(active.clone());
                    }
                    let last = self.open.as_ref();
                    open = Some(SideLane {
                        key: text(last.map(|l| &l.key), &lane.key),
                        label: text(last.map(|l| &l.label), &lane.label),
                        status: text(last.map(|l| &l.status), &lane_status_text(lane)),
                        count: shown.len(),
                        cards: cards(lane, &shown, last.map(|l| &l.cards)),
                        decision: decision(&lane.key),
                        over: over(&lane.key),
                        tags: list(last.map(|l| &l.tags), tags),
                        selected_tags: list(last.map(|l| &l.selected_tags), active),
                    });
                }
                LaneKind::Done => {
                    let last = self.done.as_ref();
                    done = Some(SideLane {
                        key: text(last.map(|l| &l.key), &lane.key),
                        label: text(last.map(|l| &l.label), &lane.label),
                        status: text(last.map(|l| &l.status), &lane_status_text(lane)),
                        count: lane.count,
                        cards: cards(lane, &lane.tasks, last.map(|l| &l.cards)),
                        decision: decision(&lane.key),
                        ..SideLane::default()
                    });
                }
                LaneKind::Worktree => rows.push(RowProps {
                    key: text(self.row(&lane.key).map(|r| &r.key), &lane.key),
                    label: text(self.row(&lane.key).map(|r| &r.label), &lane.label),
                    state: lane.state(),
                    empty_offline: lane.is_empty_offline,
                    cards: cards(lane, &lane.tasks, self.row(&lane.key).map(|r| &r.cards)),
                    flash: self.fly_in.as_ref().is_some_and(|f| f.worktree == lane.key),
                    last: false,
                    decision: decision(&lane.key),
                    over: over(&lane.key),
                }),
            }
        }
        // A selected tag that left the lane is forgotten, so it can't come back by
        // itself when a card carrying it returns.
        if let Some(active) = pruned {
            self.filter = active;
        }
        if let Some(r) = rows.last_mut() {
            r.last = true;
        }
        let mut ch = BoardChanges {
            list: rows.len() != self.rows.len()
                || rows.iter().zip(&self.rows).any(|(a, b)| a.key != b.key),
            open: open != self.open,
            done: done != self.done,
            ..BoardChanges::default()
        };
        for r in &rows {
            if self.row(&r.key) != Some(r) {
                ch.rows.insert(r.key.to_string());
            }
        }
        self.open = open;
        self.done = done;
        self.rows = rows;
        ch
    }
}

/// A card's flags from the selected card, the dragged card and the menu's card.
fn flags_for(
    id: i64,
    selected: Option<i64>,
    dragging: Option<i64>,
    menu: Option<i64>,
) -> CardFlags {
    CardFlags {
        selected: selected == Some(id),
        dragging: dragging == Some(id),
        menu_open: menu == Some(id),
    }
}

/// The board inputs from the rail's snapshot: only the active project's, once its
/// worktrees are loaded.
pub fn board_inputs(
    active: Option<&str>,
    ready: bool,
    worktrees: &[String],
    sessions: &[WorktreeSession],
    actor: Option<&str>,
) -> BoardInputs {
    let Some(project) = active.filter(|_| ready) else {
        return BoardInputs::default();
    };
    BoardInputs {
        project: Some(project.to_string()),
        worktree_names: worktrees.to_vec(),
        sessions: sessions
            .iter()
            .filter(|s| s.project == project)
            .map(|s| (s.worktree.clone(), s.clone()))
            .collect(),
        actor: actor.map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::{Priority, Task};

    fn session(project: &str, wt: &str, state: SessionState) -> WorktreeSession {
        serde_json::from_value(serde_json::json!({
            "project": project, "worktree": wt, "state": state,
        }))
        .unwrap()
    }

    fn task(id: i64, status: TaskStatus, assigned: Option<&str>) -> TaskWithDeps {
        let mut t = Task::new(id, &format!("task {id}"), status);
        t.assigned_to = assigned.map(str::to_string);
        TaskWithDeps::new(t)
    }

    fn inputs(project: &str, actor: Option<&str>) -> BoardInputs {
        board_inputs(
            Some(project),
            true,
            &["main".to_string(), "alpha".into(), "bravo".into()],
            &[
                session(project, "main", SessionState::Busy),
                session(project, "alpha", SessionState::Idle),
                session("other-proj", "bravo", SessionState::Idle),
            ],
            actor,
        )
    }

    fn snap(project: &str, tasks: Vec<TaskWithDeps>) -> BoardSnapshot {
        BoardSnapshot {
            project: project.into(),
            tasks,
            reservations: Vec::new(),
        }
    }

    fn loaded(project: &str, tasks: Vec<TaskWithDeps>) -> BoardStore {
        let mut s = BoardStore::new(false);
        s.set_inputs(inputs(project, Some("main")));
        s.apply_snapshot(snap(project, tasks)).unwrap();
        s
    }

    impl BoardStore {
        /// The Done lane whether or not show done is on.
        fn done_lane_any(&self) -> &SideLane {
            self.done.as_ref().unwrap()
        }
    }

    fn row_ids(s: &BoardStore, key: &str) -> Vec<i64> {
        s.row(key).unwrap().cards.iter().map(|c| c.id).collect()
    }

    #[test]
    fn inputs_keep_only_the_active_projects_sessions_and_wait_for_ready() {
        let i = inputs("proj", Some("main"));
        assert_eq!(i.project.as_deref(), Some("proj"));
        assert_eq!(
            i.sessions.len(),
            2,
            "the other project's session is left out"
        );
        assert_eq!(
            board_inputs(Some("proj"), false, &[], &[], Some("main")),
            BoardInputs::default()
        );
    }

    #[test]
    fn a_snapshot_builds_one_row_per_worktree_and_the_side_lanes() {
        let s = loaded(
            "proj",
            vec![
                task(1, TaskStatus::Open, None),
                task(2, TaskStatus::Active, Some("main")),
                task(3, TaskStatus::Done, Some("main")),
            ],
        );
        assert!(s.loaded());
        let keys: Vec<_> = s.rows().iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["main", "alpha", "bravo"]);
        assert_eq!(row_ids(&s, "main"), [2]);
        assert_eq!(s.open_lane().unwrap().count, 1);
        assert!(s.done_lane().is_none(), "Done shows only with show done on");
        assert!(s.row("bravo").unwrap().empty_offline);
        assert_eq!(s.row("main").unwrap().state, SessionState::Busy);
    }

    #[test]
    fn a_snapshot_stamped_with_another_project_is_dropped() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        assert!(s
            .apply_snapshot(snap("other-proj", vec![task(9, TaskStatus::Open, None)]))
            .is_none());
        assert_eq!(s.tasks().len(), 1);
        assert_eq!(s.tasks()[0].id, 1);
    }

    #[test]
    fn a_switch_back_seeds_from_the_cache() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        s.select(Some(1));
        let ch = s.set_inputs(inputs("other-proj", Some("main")));
        assert!(ch.project && ch.board);
        assert!(s.tasks().is_empty(), "an unseen project starts empty");
        assert!(!s.loaded());
        assert_eq!(
            s.selected(),
            None,
            "the selection belongs to the old project"
        );
        s.apply_snapshot(snap("other-proj", vec![task(5, TaskStatus::Open, None)]))
            .unwrap();
        s.set_inputs(inputs("proj", Some("main")));
        assert_eq!(s.tasks()[0].id, 1, "seeded at once from the cache");
        assert!(
            !s.loaded(),
            "but not counted as loaded until the fresh read lands"
        );
    }

    #[test]
    fn a_switch_back_is_not_loaded_until_its_own_read_lands() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        s.set_inputs(inputs("other-proj", Some("main")));
        s.set_inputs(inputs("proj", Some("main")));
        assert!(!s.loaded(), "the old read was for an earlier visit");
        let ch = s
            .apply_snapshot(snap("proj", vec![task(1, TaskStatus::Open, None)]))
            .unwrap();
        assert!(s.loaded());
        assert!(ch.board, "the first read of a visit redraws the header");
    }

    #[test]
    fn a_snapshot_that_applies_clears_the_error() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        s.set_error(Some("boom".into()));
        assert!(s.apply_snapshot(snap("other-proj", vec![])).is_none());
        assert_eq!(s.error(), Some("boom"), "a dropped read leaves it");
        let ch = s
            .apply_snapshot(snap("proj", vec![task(1, TaskStatus::Open, None)]))
            .unwrap();
        assert_eq!(s.error(), None);
        assert!(ch.board);
    }

    #[test]
    fn a_failed_read_for_another_project_is_ignored() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        assert!(s.read_failed(Some("other-proj"), "boom".into()).is_empty());
        assert_eq!(s.error(), None);
        assert!(s.read_failed(Some("proj"), "boom".into()).board);
        assert_eq!(s.error(), Some("boom"));
    }

    #[test]
    fn a_decision_follows_the_sessions_as_they_are_now() {
        let mut s = drag_board();
        assert_eq!(s.decision(1, "alpha"), Some(Decision::Dispatch));
        assert_eq!(s.decision(1, "main"), Some(Decision::Queue));
        assert_eq!(s.decision(2, "open"), Some(Decision::Release));
        assert_eq!(s.decision(99, "alpha"), None);
        let mut i = inputs("proj", Some("main"));
        i.sessions.get_mut("alpha").unwrap().state = SessionState::Offline;
        s.set_inputs(i);
        assert_eq!(s.decision(1, "alpha"), Some(Decision::Invalid));
    }

    #[test]
    fn unchanged_inputs_change_nothing() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        assert!(s.set_inputs(inputs("proj", Some("main"))).is_empty());
        assert!(s
            .apply_snapshot(snap("proj", vec![task(1, TaskStatus::Open, None)]))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_task_change_marks_only_its_row() {
        let mut s = loaded(
            "proj",
            vec![
                task(1, TaskStatus::Open, Some("main")),
                task(2, TaskStatus::Open, Some("alpha")),
            ],
        );
        let ch = s
            .apply_snapshot(snap(
                "proj",
                vec![
                    task(1, TaskStatus::Open, Some("main")),
                    task(2, TaskStatus::Active, Some("alpha")),
                ],
            ))
            .unwrap();
        assert_eq!(ch.rows, BTreeSet::from(["alpha".to_string()]));
        assert!(!ch.list && !ch.board && !ch.open && !ch.done);
    }

    #[test]
    fn a_session_change_that_keeps_the_state_marks_nothing() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, Some("main"))]);
        let mut i = inputs("proj", Some("main"));
        i.sessions.get_mut("main").unwrap().last_heartbeat = "2026-10-16 12:00:00".into();
        let ch = s.set_inputs(i);
        assert!(ch.is_empty());
    }

    #[test]
    fn selection_marks_the_old_and_new_rows() {
        let mut s = loaded(
            "proj",
            vec![
                task(1, TaskStatus::Open, Some("main")),
                task(2, TaskStatus::Open, Some("alpha")),
                task(3, TaskStatus::Open, None),
            ],
        );
        let ch = s.select(Some(1));
        assert_eq!(ch.rows, BTreeSet::from(["main".to_string()]));
        let ch = s.select(Some(2));
        assert_eq!(
            ch.rows,
            BTreeSet::from(["alpha".to_string(), "main".to_string()])
        );
        let ch = s.select(Some(3));
        assert!(ch.open && ch.rows.contains("alpha"));
        assert!(s.open_lane().unwrap().cards[0].flags.selected);
        assert!(s.select(Some(3)).is_empty());
    }

    #[test]
    fn a_selected_task_that_goes_is_forgotten() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, None)]);
        s.select(Some(1));
        s.apply_snapshot(snap("proj", vec![])).unwrap();
        assert_eq!(s.selected(), None);
    }

    #[test]
    fn the_fly_in_flashes_its_row_and_ends_when_the_card_leaves_open() {
        let mut s = loaded("proj", vec![task(1, TaskStatus::Open, Some("alpha"))]);
        let ch = s.set_fly_in(Some(FlyIn {
            id: 1,
            worktree: "alpha".into(),
        }));
        assert_eq!(ch.rows, BTreeSet::from(["alpha".to_string()]));
        assert!(s.row("alpha").unwrap().flash);
        assert_eq!(
            s.row("alpha").unwrap().cards[0].fly_in.as_deref(),
            Some("alpha")
        );
        s.apply_snapshot(snap(
            "proj",
            vec![task(1, TaskStatus::Active, Some("alpha"))],
        ))
        .unwrap();
        assert_eq!(s.fly_in(), None, "the agent's claim clears it");
        assert!(!s.row("alpha").unwrap().flash);
    }

    #[test]
    fn show_done_and_collapse_are_the_boards_own() {
        let mut s = loaded("proj", vec![task(3, TaskStatus::Done, None)]);
        assert!(s.done_lane().is_none());
        assert!(s.set_show_done(true).board);
        assert_eq!(s.done_lane().unwrap().count, 1);
        assert!(s.set_show_done(true).is_empty());
        assert!(!s.done_collapsed());
        assert!(s.toggle_done_collapsed().done);
        assert!(s.done_collapsed());
    }

    #[test]
    fn messages_report_a_change_only_when_they_change() {
        let mut s = BoardStore::new(false);
        assert!(s.set_error(Some("boom".into())).board);
        assert!(s.set_error(Some("boom".into())).is_empty());
        assert_eq!(s.error(), Some("boom"));
        assert!(s.set_error(None).board);
    }

    #[test]
    fn the_open_lane_counts_what_the_filter_shows() {
        let mut t1 = task(1, TaskStatus::Open, None);
        t1.task.tags = vec!["bug".into()];
        let mut s = loaded("proj", vec![t1, task(2, TaskStatus::Open, None)]);
        assert_eq!(s.open_lane().unwrap().count, 2);
        s.filter = vec!["bug".into()];
        s.recompute();
        assert_eq!(s.open_lane().unwrap().count, 1);
        // A selected tag that disappears no longer filters.
        s.filter = vec!["gone".into()];
        s.recompute();
        assert_eq!(s.open_lane().unwrap().count, 2);
    }

    fn drag_board() -> BoardStore {
        let mut blocked = task(4, TaskStatus::Open, None);
        blocked.blocked_by = vec![1];
        loaded(
            "proj",
            vec![
                task(1, TaskStatus::Open, None),
                task(2, TaskStatus::Open, Some("main")),
                task(3, TaskStatus::Active, Some("alpha")),
                blocked,
                task(5, TaskStatus::Done, None),
            ],
        )
    }

    #[test]
    fn a_drag_gives_every_lane_its_decision_once() {
        let mut s = drag_board();
        let ch = s.begin_drag(1).unwrap();
        // Every row's props change (their chips), and both side lanes.
        assert_eq!(ch.rows.len(), 3);
        assert!(ch.open && ch.done);
        let d = |s: &BoardStore, k: &str| s.row(k).unwrap().decision;
        // main is busy, alpha idle, bravo another project's (offline here).
        assert_eq!(d(&s, "main"), Some(Decision::Queue));
        assert_eq!(d(&s, "alpha"), Some(Decision::Dispatch));
        assert_eq!(d(&s, "bravo"), Some(Decision::Invalid));
        assert_eq!(
            s.open_lane().unwrap().decision,
            Some(Decision::Invalid),
            "an unassigned card has nothing to release"
        );
        assert_eq!(s.done_lane_any().decision, Some(Decision::Invalid));
        assert!(s.open_lane().unwrap().cards[0].flags.dragging);
        // The end clears every decision.
        let ch = s.end_drag();
        assert_eq!(ch.rows.len(), 3);
        assert!(s.rows().iter().all(|r| r.decision.is_none() && !r.over));
        assert!(!s.open_lane().unwrap().cards[0].flags.dragging);
        assert!(s.end_drag().is_empty());
    }

    #[test]
    fn refused_cards_are_invalid_everywhere_the_store_refuses() {
        let mut s = drag_board();
        // Reserved on main: every other worktree refuses it; main (busy) takes it as the
        // store would (a no-op re-apply); Open releases.
        s.begin_drag(2).unwrap();
        let d = |s: &BoardStore, k: &str| s.row(k).unwrap().decision;
        assert_eq!(d(&s, "main"), Some(Decision::Queue));
        assert_eq!(d(&s, "alpha"), Some(Decision::Invalid));
        assert_eq!(d(&s, "bravo"), Some(Decision::Invalid));
        assert_eq!(s.open_lane().unwrap().decision, Some(Decision::Release));
        // Active, and blocked.
        for id in [3, 4] {
            s.begin_drag(id).unwrap();
            assert!(
                s.rows()
                    .iter()
                    .all(|r| r.decision == Some(Decision::Invalid)),
                "#{id}"
            );
        }
        // A terminal card, or one not on the board, can't be picked up.
        assert!(s.begin_drag(5).is_none());
        assert!(s.begin_drag(99).is_none());
    }

    #[test]
    fn hovering_changes_only_the_old_and_the_new_lane() {
        let mut s = drag_board();
        s.begin_drag(1).unwrap();
        let ch = s.set_over(Some("main".into()));
        assert_eq!(ch.rows, BTreeSet::from(["main".to_string()]));
        assert!(!ch.open && !ch.list && !ch.board);
        let ch = s.set_over(Some("alpha".into()));
        assert_eq!(
            ch.rows,
            BTreeSet::from(["alpha".to_string(), "main".to_string()])
        );
        assert!(s.row("alpha").unwrap().over && !s.row("main").unwrap().over);
        assert!(s.set_over(Some("alpha".into())).is_empty());
        let ch = s.set_over(Some("open".into()));
        assert!(ch.open && ch.rows.contains("alpha"));
        assert!(s.open_lane().unwrap().over);
        // Done is never marked; leaving every lane unmarks the last.
        let ch = s.set_over(Some("done".into()));
        assert!(ch.open && ch.rows.is_empty());
        assert_eq!(
            s.drop_target(),
            Some(("done".to_string(), Decision::Invalid, 1))
        );
        s.set_over(None);
        assert_eq!(s.drop_target(), None);
        // The patch is what a rebuild gives.
        s.set_over(Some("alpha".into()));
        let patched = s.rows().to_vec();
        s.recompute();
        assert_eq!(s.rows(), patched.as_slice());
    }

    /// Every lane as it stands, to compare a patch with a rebuild.
    fn lanes(s: &BoardStore) -> (Vec<RowProps>, Option<SideLane>, Option<SideLane>) {
        (s.rows().to_vec(), s.open.clone(), s.done.clone())
    }

    #[test]
    fn flag_patches_are_what_a_rebuild_gives() {
        let mut s = drag_board();
        let steps: [fn(&mut BoardStore) -> BoardChanges; 6] = [
            |s| s.select(Some(2)),
            |s| s.set_menu(Some(1)),
            |s| s.select(Some(1)),
            |s| s.begin_drag(4).unwrap(),
            |s| s.end_drag(),
            |s| s.set_menu(Some(2)),
        ];
        for (i, step) in steps.iter().enumerate() {
            let ch = step(&mut s);
            assert!(!ch.is_empty(), "step {i} changed something");
            let patched = lanes(&s);
            let rebuilt = s.recompute();
            assert!(
                rebuilt.is_empty(),
                "step {i}: a rebuild finds nothing to change"
            );
            assert_eq!(lanes(&s), patched, "step {i}");
        }
    }

    #[test]
    fn a_selection_touches_only_the_lanes_of_its_cards() {
        let mut s = drag_board();
        let before = lanes(&s);
        let ch = s.select(Some(2));
        assert_eq!(ch.rows, BTreeSet::from(["main".to_string()]));
        assert!(!ch.open && !ch.done);
        let after = lanes(&s);
        for (a, b) in before.0.iter().zip(&after.0) {
            assert_eq!(Rc::ptr_eq(&a.cards, &b.cards), a.key != "main", "{}", a.key);
        }
        assert!(Rc::ptr_eq(
            &before.1.unwrap().cards,
            &after.1.unwrap().cards
        ));
        // The content is shared; only the flags moved.
        let (old, new) = (&before.0[0].cards[0], &after.0[0].cards[0]);
        assert!(Rc::ptr_eq(&old.content, &new.content));
        assert!(new.flags.selected && !old.flags.selected);
    }

    #[test]
    fn a_rebuild_reuses_every_card_it_would_draw_the_same() {
        let mut s = loaded(
            "proj",
            vec![
                task(1, TaskStatus::Open, Some("main")),
                task(2, TaskStatus::Open, Some("alpha")),
                task(3, TaskStatus::Open, None),
            ],
        );
        let before = lanes(&s);
        let mut changed = task(2, TaskStatus::Active, Some("alpha"));
        changed.task.title = "renamed".into();
        s.apply_snapshot(snap(
            "proj",
            vec![
                task(1, TaskStatus::Open, Some("main")),
                changed,
                task(3, TaskStatus::Open, None),
            ],
        ))
        .unwrap();
        let after = lanes(&s);
        let row = |l: &(Vec<RowProps>, _, _), k: &str| {
            l.0.iter().find(|r| r.key == k).unwrap().cards.clone()
        };
        assert!(
            Rc::ptr_eq(&row(&before, "main"), &row(&after, "main")),
            "untouched row"
        );
        assert!(Rc::ptr_eq(
            &before.1.as_ref().unwrap().cards,
            &after.1.as_ref().unwrap().cards
        ));
        let (a, b) = (row(&before, "alpha"), row(&after, "alpha"));
        assert!(!Rc::ptr_eq(&a[0].content, &b[0].content));
        assert_eq!(&*b[0].title, "renamed");
    }

    #[test]
    fn changes_merge() {
        let a = BoardChanges {
            rows: BTreeSet::from(["main".to_string()]),
            open: true,
            ..BoardChanges::default()
        };
        let b = BoardChanges {
            rows: BTreeSet::from(["alpha".to_string()]),
            board: true,
            ..BoardChanges::default()
        };
        let m = a.merge(b);
        assert_eq!(m.rows.len(), 2);
        assert!(m.open && m.board && !m.done && !m.list && !m.project);
    }

    #[test]
    fn a_drop_target_carries_the_lanes_decision() {
        let mut s = drag_board();
        assert_eq!(s.drop_target(), None, "no drag");
        assert!(s.set_over(Some("alpha".into())).is_empty());
        s.begin_drag(1).unwrap();
        s.set_over(Some("alpha".into()));
        assert_eq!(
            s.drop_target(),
            Some(("alpha".to_string(), Decision::Dispatch, 1))
        );
    }

    #[test]
    fn a_drag_follows_the_board_and_ends_on_a_project_switch() {
        let mut s = drag_board();
        s.begin_drag(1).unwrap();
        // The card was claimed meanwhile: every worktree now refuses it.
        s.apply_snapshot(snap(
            "proj",
            vec![task(1, TaskStatus::Active, Some("main"))],
        ))
        .unwrap();
        assert_eq!(s.row("alpha").unwrap().decision, Some(Decision::Invalid));
        s.set_inputs(inputs("other-proj", Some("main")));
        assert!(s.drag().is_none());
    }

    #[test]
    fn the_menu_marks_its_card_and_closes_when_the_card_goes() {
        let mut s = drag_board();
        let ch = s.set_menu(Some(2));
        assert_eq!(ch.rows, BTreeSet::from(["main".to_string()]));
        assert!(s.row("main").unwrap().cards[0].flags.menu_open);
        assert!(s.set_menu(Some(2)).is_empty());
        let m = s.menu_model(2).unwrap();
        assert!(m.release && !m.blocked);
        // A drag closes it.
        s.begin_drag(1).unwrap();
        assert_eq!(s.menu(), None);
        s.end_drag();
        s.set_menu(Some(1));
        s.apply_snapshot(snap("proj", vec![task(2, TaskStatus::Open, None)]))
            .unwrap();
        assert_eq!(s.menu(), None);
        assert!(s.menu_model(1).is_none());
    }

    #[test]
    fn the_tag_filter_toggles_clears_and_prunes() {
        let tagged = |id: i64, tags: &[&str]| {
            let mut t = task(id, TaskStatus::Open, None);
            t.task.tags = tags.iter().map(|s| s.to_string()).collect();
            t
        };
        let mut s = loaded(
            "proj",
            vec![
                tagged(1, &["bug"]),
                tagged(2, &["ui", "Bug"]),
                tagged(3, &[]),
            ],
        );
        let open = |s: &BoardStore| s.open_lane().unwrap().clone();
        assert_eq!(*open(&s).tags, ["Bug", "bug", "ui"]);
        assert!(!open(&s).filtered());
        let ch = s.toggle_tag("ui");
        assert!(ch.open);
        assert_eq!(open(&s).count, 1);
        assert_eq!(*open(&s).selected_tags, ["ui"]);
        s.toggle_tag("bug");
        assert_eq!(open(&s).count, 2, "tags OR together");
        s.toggle_tag("ui");
        assert_eq!(s.filter(), ["bug"]);
        assert!(s.clear_filter().open);
        assert!(s.clear_filter().is_empty());
        assert_eq!(open(&s).count, 3);
        // A selected tag whose cards leave is forgotten.
        s.toggle_tag("ui");
        s.apply_snapshot(snap("proj", vec![tagged(1, &["bug"])]))
            .unwrap();
        assert!(s.filter().is_empty());
        assert!(!open(&s).filtered());
        assert_eq!(open(&s).count, 1);
        s.apply_snapshot(snap("proj", vec![tagged(1, &["bug"]), tagged(2, &["ui"])]))
            .unwrap();
        assert_eq!(open(&s).count, 2, "it doesn't come back by itself");
    }

    #[test]
    fn the_four_card_cases_of_a_row() {
        let mut queued = task(1, TaskStatus::Open, Some("main"));
        queued.task.priority = Priority::Low;
        let mut s = BoardStore::new(false);
        s.set_inputs(inputs("proj", Some("main")));
        s.apply_snapshot(BoardSnapshot {
            project: "proj".into(),
            tasks: vec![
                queued,
                task(2, TaskStatus::Open, Some("alpha")),
                task(3, TaskStatus::Open, Some("alpha")),
                task(4, TaskStatus::Active, Some("main")),
            ],
            reservations: vec![Reservation {
                task_id: 3,
                worktree: "alpha".into(),
            }],
        })
        .unwrap();
        let card = |key: &str, id: i64| {
            s.row(key)
                .unwrap()
                .cards
                .iter()
                .find(|c| c.id == id)
                .unwrap()
                .clone()
        };
        // Queued on a busy row.
        assert!(card("main", 1).state.queued && !card("main", 1).state.ready);
        // Front reserved on an idle row: ready (it outranks the sent one by id).
        assert!(card("alpha", 2).state.ready);
        // Sent.
        assert!(card("alpha", 3).state.sent && !card("alpha", 3).state.queued);
        // Active: neither reserved nor badged.
        let active = card("main", 4);
        let a = active.state;
        assert!(!a.reserved && !a.queued && !a.claim && !a.release);
    }
}
