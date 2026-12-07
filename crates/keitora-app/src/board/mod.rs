//! The board (`Board.tsx` and `board/LaneLayout.tsx`): a header (Board, the inline error,
//! "show done" and "+ New"), then the Open lane, the scrolling worktree
//! rows, and the Done lane while show done is on.
//!
//! `BoardView` owns the `BoardStore`, reads its inputs (the active project, its worktrees
//! and sessions, and the actor) from the App model whenever the model reports them changed, and
//! reads the board itself when the view is entered and on every `TasksChanged` while it
//! shows. It draws the header itself; each side lane (`lane::SideLaneView`) and each
//! worktree row (`row::RowView`) is its own cached entity, notified only when its props
//! change.
//!
//! The board is drawn uncached in the shell: GPUI re-renders every cached view nested in
//! a cached view that re-renders, and a row's notify dirties the board above it, so a
//! cached board would re-render every row on any row's change. Uncached, a row's change
//! re-renders the row and this view's thin root, and the lanes and other rows are reused.
//!
//! Actions follow React's `act`: clear the error, call the backend, then read the board
//! again; a failure lands in the inline error. A dispatch that injects flies the card in
//! on its row (cleared after 4 s, or as soon as the agent claims it); one that queues
//! says so in a toast. A failed dispatch or release toasts as well as landing in the
//! inline error (`useDispatchActions`).
//!
//! **Drag** (`DndContext` in `Board.tsx`): a card's `on_drag` picks it up in the store,
//! which gives every lane its `decide_lane` decision (each row and lane is notified
//! once). One `on_drag_move` on the board's root finds the lane under the pointer from
//! the bounds recorded at prepaint, and only the lane it left and the one it entered
//! change. A drop dispatches, queues or releases through the backend, or does nothing
//! (the card was never moved, so it is already back). GPUI has no drag-cancel callback:
//! as in the rail, `on_drop` sits on the root, a render that finds our drag without
//! GPUI's cancels it, and Escape cancels. Held near an edge of the rows area, the rows
//! scroll.
//!
//! **The "Dispatch to…" menu** is a `PopupMenu` the board owns and the card draws under
//! its caret; it opens from the caret or with `d` on the selected card (not while a text
//! field has the keyboard).

pub mod card;
pub mod card_nav;
pub mod controller;
pub mod dispatch_menu;
pub mod drop;
pub mod inspector;
pub mod inspector_rows;
pub mod lane;
pub mod lane_state;
pub mod lanes;
pub mod row;
pub mod store;
pub mod tag_filter;
pub mod task_calls;

#[cfg(test)]
mod inspector_tests;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod shell_rail_tests;
#[cfg(test)]
mod task_form_tests;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use crate::board::card_nav::{LaneKind, Move, NavBoard, NavCard, NavLane};
use crate::board::dispatch_menu::{
    Decision, DispatchMenuModel, BLOCKED_NOTE, DISPATCH_MENU_LABEL, RELEASE_ITEM,
};
use crate::board::lanes::{DONE_LANE, OPEN_LANE};
use crate::rail::drop::VSpan;
use crate::theme::color::Rgba;
use futures::StreamExt;
use gpui_kit::base::TestTextExt;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, point, px, svg, App, Bounds, Context, DismissEvent, DragMoveEvent, Entity, FocusHandle,
    Focusable, FontWeight, IntoElement, KeyDownEvent, Pixels, Point, Render, Role, ScrollHandle,
    SharedString, StyleRefinement, Subscription, Task, TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::SessionState;
use keitora_surfaces::{Event, Keitora};

use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::board::tag_filter::available_tags;
use crate::dialog::{self, task_form};
use crate::drag::{autoscroll_step, cancel_orphan_drag, scrolled_offset, AutoScroll};
use crate::ids;
use crate::model::{AppModel, ModelEvent};
use crate::state_file::StateFile;
use crate::theme::{hsla, BoardColors, RailTheme};

use card::{CardDrag, CardHooks, CardPreview, CardView, MenuSlot, Primary, WindowMeasure};
use controller::{BoardController, BoardDone, BoardIntent};
use drop::{DropGeometry, Rect, Target};
use inspector::{InspectorEvent, InspectorProps, InspectorView};
use lane::{side_lane_width, width_changed, LaneProps, SideLaneView};
use row::{RowView, ROW_HEIGHT};
use store::{BoardChanges, BoardStore, FlyIn};

/// Test text for an element, made only in builds whose tests read it: elsewhere the text
/// is never built, so a render allocates nothing for it.
#[cfg(any(test, feature = "screenshot"))]
pub fn test_text<E: IntoElement>(e: E, text: impl FnOnce() -> SharedString) -> impl IntoElement {
    e.test_text(text())
}

/// Test text for an element, made only in builds whose tests read it: elsewhere the text
/// is never built, so a render allocates nothing for it.
#[cfg(not(any(test, feature = "screenshot")))]
pub fn test_text<E: IntoElement>(e: E, _: impl FnOnce() -> SharedString) -> impl IntoElement {
    e
}

gpui_kit::actions!(
    board,
    [
        /// Toggle the selected card's "Dispatch to…" menu (`d`, bound by `crate::keymap`).
        DispatchSelected,
    ]
);

/// The board's keys: the tag filter's field takes Escape itself, so it is bound again.
pub fn bind_keys(cx: &mut App) {
    lane::bind_keys(cx);
}

/// The board's key context.
pub const CONTEXT: &str = "Board";
/// The key of the queued-dispatch toast: a newer queue updates it in place.
pub const QUEUED_TOAST: &str = "board-queued";
/// How long a fly-in lasts when the agent never claims the card.
pub const FLY_IN_TIME: Duration = Duration::from_secs(4);

pub struct BoardView {
    store: BoardStore,
    /// Runs the board's intents (the store folds their results) and the inspector's and
    /// task form's task calls.
    controller: BoardController,
    state: StateFile,
    rows: HashMap<SharedString, Entity<RowView>>,
    open: Entity<SideLaneView>,
    done: Entity<SideLaneView>,
    /// The side lanes' widths, worked out from their text when they change.
    open_width: Option<f32>,
    done_width: Option<f32>,
    hooks: Rc<CardHooks>,
    focus: FocusHandle,
    /// The header's "show done" and "+ New": keyboard stops.
    show_done_focus: FocusHandle,
    new_focus: FocusHandle,
    /// The cards region's keyboard stop: the arrows move the selection while it has it.
    cards_focus: FocusHandle,
    /// Where the keyboard goes back to when the open menu closes: the cards region when
    /// it was opened from there, else the board.
    menu_return: Option<FocusHandle>,
    /// The board is the view on screen.
    shown: bool,
    /// The board read in flight (a newer one replaces it).
    load: Option<Task<()>>,
    fly_task: Option<Task<()>>,
    /// The drop targets as laid out at the last prepaint.
    geom: DropGeometry,
    /// The worktree rows' scroll position (auto-scrolled while dragging).
    rows_scroll: ScrollHandle,
    /// The last pointer position seen during a drag.
    pointer: Option<(f32, f32)>,
    autoscroll: AutoScroll,
    /// The open "Dispatch to…" menu, shared with the card that draws it.
    menu_slot: MenuSlot,
    menu_sub: Option<Subscription>,
    /// The targets the open menu was built from.
    menu_model: Option<DispatchMenuModel>,
    /// The open menu's targets changed: it is rebuilt at the next render (building
    /// one needs the window).
    menu_stale: bool,
    /// The store dropped the open menu: its focus handle, so the board can take the
    /// keyboard back at the next render if the menu had it.
    /// A menu the store dropped, and where the keyboard goes if it had it.
    refocus: Option<(FocusHandle, FocusHandle)>,
    /// The task inspector beside the board.
    inspector: Entity<InspectorView>,
    _inspector_sub: Subscription,
    _model_sub: Subscription,
    _events: Task<()>,
}

impl BoardView {
    pub fn new(
        model: Entity<AppModel>,
        keitora: Keitora,
        state: StateFile,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut store = BoardStore::new(state.load_show_done());
        let controller = BoardController::new(keitora);
        let inspector = {
            let (controller, state) = (controller.clone(), state.clone());
            cx.new(|cx| InspectorView::new(controller, state, cx))
        };
        let inspector_sub = cx.subscribe(&inspector, |this, _, ev: &InspectorEvent, cx| match ev {
            InspectorEvent::Resized => cx.notify(),
            InspectorEvent::Reload => this.reload(cx),
            InspectorEvent::Deselect => this.deselect(cx),
            InspectorEvent::Claim(id) => this.claim(*id, cx),
        });
        store.set_inputs(model.read(cx).store().board_inputs());
        let model_sub = cx.subscribe(&model, |this, model, ev: &ModelEvent, cx| {
            if let ModelEvent::Changed { slices, .. } = ev {
                if !slices.board {
                    return;
                }
                let inputs = model.read(cx).store().reported_board_inputs().clone();
                let ch = this.store.set_inputs(inputs);
                this.sync(ch, cx);
            }
        });
        let mut events = controller.subscribe();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                if ev != Event::TasksChanged {
                    continue;
                }
                if this.update(cx, |b, cx| b.tasks_changed(cx)).is_err() {
                    break;
                }
            }
        });
        let weak = cx.weak_entity();
        let menu_slot = MenuSlot::default();
        let cards_focus = cx.focus_handle().tab_stop(true);
        let hooks = Rc::new(card_hooks(
            weak.clone(),
            menu_slot.clone(),
            cards_focus.clone(),
        ));
        let (open, done) = lane_props(&store);
        let open = {
            let (hooks, weak) = (hooks.clone(), weak.clone());
            cx.new(|cx| SideLaneView::new(open, hooks, weak, cx))
        };
        let done = {
            let hooks = hooks.clone();
            cx.new(|cx| SideLaneView::new(done, hooks, weak, cx))
        };
        let mut view = BoardView {
            store,
            controller,
            state,
            rows: HashMap::new(),
            open,
            done,
            open_width: None,
            done_width: None,
            hooks,
            focus: cx.focus_handle(),
            show_done_focus: cx.focus_handle().tab_stop(true),
            new_focus: cx.focus_handle().tab_stop(true),
            cards_focus,
            menu_return: None,
            shown: false,
            load: None,
            fly_task: None,
            geom: DropGeometry::default(),
            rows_scroll: ScrollHandle::new(),
            pointer: None,
            autoscroll: AutoScroll::default(),
            menu_slot,
            menu_sub: None,
            menu_model: None,
            menu_stale: false,
            refocus: None,
            inspector,
            _inspector_sub: inspector_sub,
            _model_sub: model_sub,
            _events: pump,
        };
        let all = BoardChanges {
            rows: view
                .store
                .rows()
                .iter()
                .map(|r| r.key.to_string())
                .collect(),
            list: true,
            ..BoardChanges::default()
        };
        view.sync(all, cx);
        view
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The board went on or off screen. Entering it reads the board.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown == self.shown {
            return;
        }
        self.shown = shown;
        if shown {
            self.reload(cx);
        }
    }

    /// A hidden board is read again when it is entered.
    fn tasks_changed(&mut self, cx: &mut Context<Self>) {
        if self.shown {
            self.reload(cx);
        }
    }

    /// Read the board (the latest read wins; an older one in flight is dropped).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let project = self.store.inputs().project.clone();
        if let Some(load) = self.run(BoardIntent::Reload { project }, cx) {
            self.load = Some(load);
        }
    }

    /// Run an intent: the store begins it (or refuses it), the controller makes its call,
    /// and [`Self::settled`] folds the result. The call's task, while it runs.
    fn run(&mut self, intent: BoardIntent, cx: &mut Context<Self>) -> Option<Task<()>> {
        let begun = self.store.begin(&intent);
        if !begun.changes.is_empty() {
            self.sync(begun.changes, cx);
        }
        if !begun.run {
            return None;
        }
        let run = self.controller.run(intent);
        Some(cx.spawn(async move |this, cx| {
            let (intent, done) = run.await;
            let _ = this.update(cx, |b, cx| b.settled(intent, done, cx));
        }))
    }

    /// Run an intent to its end, whoever is listening.
    fn act(&mut self, intent: BoardIntent, cx: &mut Context<Self>) {
        if let Some(t) = self.run(intent, cx) {
            t.detach();
        }
    }

    /// Fold an intent's result: notify what changed, raise its toasts, fly a fresh inject
    /// in, and read the board again when asked.
    fn settled(&mut self, intent: BoardIntent, done: BoardDone, cx: &mut Context<Self>) {
        let f = self.store.settle(intent, done);
        self.sync(f.changes, cx);
        for n in f.notices {
            n.show(cx);
        }
        if let Some((id, worktree)) = f.fly_in {
            self.fly_in(id, worktree, cx);
        }
        if f.reload {
            self.reload(cx);
        }
    }

    /// Notify exactly what changed: each changed row, and the board itself when the
    /// header, a side lane or the row list changed.
    fn sync(&mut self, ch: BoardChanges, cx: &mut Context<Self>) {
        // A new project's board is read now when it shows, or when it is entered.
        if ch.project && self.shown {
            self.reload(cx);
        }
        // The store forgets a menu whose card went (or a project switch, or a drag); the
        // board takes the keyboard back if the menu had it. A menu whose targets changed
        // (a session went busy, the card was claimed) is rebuilt.
        match self.store.menu() {
            None => {
                let dropped = self.menu_slot.borrow_mut().take();
                if let Some((_, menu)) = dropped {
                    self.refocus = Some((menu.read(cx).focus_handle(cx), self.return_focus()));
                    self.menu_return = None;
                    self.menu_sub = None;
                    self.menu_model = None;
                    cx.notify();
                }
            }
            Some(id) => {
                if self.menu_model.is_some() && self.store.menu_model(id) != self.menu_model {
                    self.menu_stale = true;
                    cx.notify();
                }
            }
        }
        self.push_inspector(cx);
        if ch.is_empty() {
            return;
        }
        if ch.open || ch.done || ch.board {
            // A lane's width is worked out again only when something it depends on
            // changed: not for a drag's decision or hover, a selection or the menu.
            let (open, done) = lane_props(&self.store);
            let old = self.open.read(cx).props();
            if old != &open {
                if width_changed(old, &open) {
                    self.open_width = None;
                }
                self.open.update(cx, |l, cx| l.set_props(open, cx));
            }
            let old = self.done.read(cx).props();
            if old != &done {
                if width_changed(old, &done) {
                    self.done_width = None;
                }
                self.done.update(cx, |l, cx| l.set_props(done, cx));
            }
        }
        for p in self.store.rows() {
            match self.rows.get(&p.key) {
                Some(view) => {
                    if ch.rows.contains(&*p.key) {
                        let p = p.clone();
                        view.update(cx, |r, cx| r.set_props(p, cx));
                    }
                }
                None => {
                    let key = p.key.clone();
                    let (p, hooks) = (p.clone(), self.hooks.clone());
                    let view = cx.new(|cx| RowView::new(p, hooks, cx));
                    self.rows.insert(key, view);
                }
            }
        }
        if ch.list {
            let present: HashSet<&str> = self.store.rows().iter().map(|r| &*r.key).collect();
            self.rows.retain(|k, _| present.contains(&**k));
        }
        if ch.board || ch.list {
            cx.notify();
        }
    }

    /// Tell the inspector what it shows.
    fn push_inspector(&mut self, cx: &mut Context<Self>) {
        let inputs = self.store.inputs();
        let props = InspectorProps {
            selected: self.store.selected(),
            actor: inputs.actor.clone(),
            project: inputs.project.clone(),
            revision: self.store.revision(),
        };
        self.inspector.update(cx, |v, cx| v.set_props(props, cx));
    }

    #[cfg(test)]
    pub fn inspector(&self) -> &Entity<InspectorView> {
        &self.inspector
    }

    // ── Actions ──────────────────────────────────────────────────────────────

    /// Select a card (a click on it).
    pub fn select(&mut self, id: i64, cx: &mut Context<Self>) {
        let ch = self.store.select(Some(id));
        self.sync(ch, cx);
    }

    /// Select nothing (the inspector's task was deleted).
    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        let ch = self.store.select(None);
        self.sync(ch, cx);
    }

    /// Claim a task as the actor (the rail's selected worktree).
    /// A second claim of the same task while one is in flight is ignored.
    pub fn claim(&mut self, id: i64, cx: &mut Context<Self>) {
        let actor = self.store.inputs().actor.clone().unwrap_or_default();
        self.act(BoardIntent::Claim { id, actor }, cx);
    }

    /// Release a task back to Open. A second release (or dispatch) of the same task
    /// while one is in flight is ignored.
    pub fn release(&mut self, id: i64, cx: &mut Context<Self>) {
        self.act(BoardIntent::Release { id }, cx);
    }

    /// Dispatch a task to a worktree: a fresh inject flies it in; a queue says so in a
    /// toast. A second dispatch of the same task while one is in flight is ignored.
    pub fn dispatch(&mut self, worktree: &str, id: i64, cx: &mut Context<Self>) {
        let worktree = worktree.to_string();
        self.act(BoardIntent::Dispatch { worktree, id }, cx);
    }

    /// The ready card's `Dispatch ↵`: to the row it sits in.
    fn dispatch_in_place(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(wt) = self.store.task(id).and_then(|t| t.assigned_to.clone()) else {
            return;
        };
        self.dispatch(&wt, id, cx);
    }

    fn fly_in(&mut self, id: i64, worktree: String, cx: &mut Context<Self>) {
        let ch = self.store.set_fly_in(Some(FlyIn { id, worktree }));
        self.sync(ch, cx);
        self.fly_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FLY_IN_TIME).await;
            let _ = this.update(cx, |b, cx| {
                if b.store.fly_in().is_some_and(|f| f.id == id) {
                    let ch = b.store.set_fly_in(None);
                    b.sync(ch, cx);
                }
            });
        }));
    }

    pub fn toggle_show_done(&mut self, cx: &mut Context<Self>) {
        let on = !self.store.show_done();
        let ch = self.store.set_show_done(on);
        if let Err(e) = self.state.save_show_done(on) {
            eprintln!("keitora-app: could not save the board state: {e}");
        }
        self.sync(ch, cx);
    }

    fn toggle_done_collapsed(&mut self, cx: &mut Context<Self>) {
        let ch = self.store.toggle_done_collapsed();
        self.sync(ch, cx);
    }

    /// "+ New": the task form, offering the project's tags; the board reads again once
    /// the task is saved.
    pub fn new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = dialog::Host::for_window(window, cx);
        let seed = task_form::Seed::New {
            tag_options: available_tags(self.store.tasks()),
        };
        let saved = task_form::ask(&host, self.controller.clone(), seed, cx);
        cx.spawn(async move |this, cx| {
            if saved.await {
                let _ = this.update(cx, |b, cx| b.reload(cx));
            }
        })
        .detach();
    }

    // ── Tag filter ───────────────────────────────────────────────────────────

    pub fn toggle_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let ch = self.store.toggle_tag(tag);
        self.sync(ch, cx);
    }

    pub fn clear_filter(&mut self, cx: &mut Context<Self>) {
        let ch = self.store.clear_filter();
        self.sync(ch, cx);
    }

    // ── Dispatch menu ────────────────────────────────────────────────────────

    /// Open the "Dispatch to…" menu on a card, or close it if it is open there (the
    /// caret, or `d` on the selected card). Closing it (a pick, Escape or a click
    /// outside) gives the keyboard back to the board.
    pub fn toggle_menu(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.menu() == Some(id) {
            // Closed from inside (`d` with the menu focused): the board takes the keyboard
            // back, as when Escape dismisses it.
            let had_keys = self
                .menu_slot
                .borrow()
                .as_ref()
                .is_some_and(|(_, m)| m.focus_handle(cx).contains_focused(window, cx));
            let back = self.return_focus();
            self.close_menu(cx);
            if had_keys {
                window.focus(&back, cx);
            }
            return;
        }
        let Some(model) = self.store.menu_model(id) else {
            return;
        };
        // Where the keyboard returns while this menu lives (cleared as it closes); with one
        // already open the keyboard is in it, and that menu's answer holds.
        if self.menu_return.is_none() {
            self.menu_return = Some(if self.cards_focus.is_focused(window) {
                self.cards_focus.clone()
            } else {
                self.focus.clone()
            });
        }
        let menu = self.build_menu(id, model, window, cx);
        menu.focus_handle(cx).focus(window, cx);
        // The slot first: the card's row re-renders on the store change and draws it.
        *self.menu_slot.borrow_mut() = Some((id, menu));
        let ch = self.store.set_menu(Some(id));
        self.sync(ch, cx);
    }

    /// A "Dispatch to…" menu for card `id` over `model`, closing on dismiss. It becomes
    /// the open menu's model and subscription.
    fn build_menu(
        &mut self,
        id: i64,
        model: DispatchMenuModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PopupMenu> {
        let board = cx.weak_entity();
        let focus = self.return_focus();
        let items = model.clone();
        let menu = PopupMenu::build(window, cx, move |menu, _, cx| {
            dispatch_menu(menu.action_context(focus), &items, id, &board, cx)
        });
        self.menu_sub = Some(
            cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
                this.close_menu(cx)
            }),
        );
        self.menu_model = Some(model);
        menu
    }

    /// The open menu's targets changed: build it again from the store, keeping the
    /// keyboard in it if it had it, and redraw the card that draws it.
    fn rebuild_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.store.menu() else {
            return;
        };
        let Some(model) = self.store.menu_model(id) else {
            return;
        };
        if self.menu_model.as_ref() == Some(&model) {
            return;
        }
        let had_focus = self
            .menu_slot
            .borrow()
            .as_ref()
            .is_some_and(|(_, m)| m.read(cx).focus_handle(cx).contains_focused(window, cx));
        let menu = self.build_menu(id, model, window, cx);
        if had_focus {
            menu.focus_handle(cx).focus(window, cx);
        }
        *self.menu_slot.borrow_mut() = Some((id, menu));
        self.notify_card(id, cx);
    }

    /// The lane holding card `id`: a side lane (shown), or the row at this index.
    fn lane_of(&self, id: i64) -> Option<CardLane> {
        let has = |cards: &[CardView]| cards.iter().any(|c| c.id == id);
        let s = &self.store;
        if s.open_lane().is_some_and(|l| has(&l.cards)) {
            return Some(CardLane::Open);
        }
        if let Some(ix) = s.rows().iter().position(|r| has(&r.cards)) {
            return Some(CardLane::Row(ix));
        }
        s.done_lane()
            .is_some_and(|l| has(&l.cards))
            .then_some(CardLane::Done)
    }

    /// Redraw the lane that holds card `id` (its row, or a side lane).
    fn notify_card(&mut self, id: i64, cx: &mut Context<Self>) {
        match self.lane_of(id) {
            Some(CardLane::Open) => self.open.update(cx, |_, cx| cx.notify()),
            Some(CardLane::Done) => self.done.update(cx, |_, cx| cx.notify()),
            Some(CardLane::Row(ix)) => {
                let key = &self.store.rows()[ix].key;
                if let Some(view) = self.rows.get(key) {
                    view.update(cx, |_, cx| cx.notify());
                }
            }
            None => {}
        }
    }

    /// Close the "Dispatch to…" menu and the Open lane's tag filter, whichever is open
    /// (F6 leaving the board: neither would have anything holding it).
    pub fn close_open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.menu().is_some() {
            self.close_menu(cx);
        }
        self.open
            .update(cx, |l, cx| l.close_filter_if_open(window, cx));
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        *self.menu_slot.borrow_mut() = None;
        self.menu_sub = None;
        self.menu_model = None;
        self.menu_return = None;
        let ch = self.store.set_menu(None);
        self.sync(ch, cx);
    }

    /// A menu pick: dispatch only if the lane still takes the card now (the menu may
    /// have been drawn from older sessions).
    pub fn menu_dispatch(&mut self, worktree: &str, id: i64, cx: &mut Context<Self>) {
        if self
            .store
            .decision(id, worktree)
            .is_some_and(Decision::applies_dispatch)
        {
            self.dispatch(worktree, id, cx);
        }
    }

    /// "Release to Open": only if the card can still be released.
    pub fn menu_release(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.store.decision(id, OPEN_LANE) == Some(Decision::Release) {
            self.release(id, cx);
        }
    }

    /// A key on the board: Escape cancels a drag.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && self.store.drag().is_some() {
            cx.stop_propagation();
            self.cancel_drag(window, cx);
        }
    }

    /// A card is selected (what `d` acts on).
    pub fn has_selected_card(&self) -> bool {
        self.store.selected().is_some()
    }

    /// `d`: toggle the selected card's menu (nothing with no card selected).
    pub fn dispatch_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only a shown card with a caret draws its menu: one opened for another (a Done
        // card, a filtered one) would take the keyboard into nothing.
        if let Some(id) = self.store.selected().filter(|&id| self.can_toggle_menu(id)) {
            self.toggle_menu(id, window, cx);
        }
    }

    // ── The cards region (keyboard) ──────────────────────────────────────────

    /// Where the keyboard goes back to when the menu closes.
    fn return_focus(&self) -> FocusHandle {
        self.menu_return
            .clone()
            .unwrap_or_else(|| self.focus.clone())
    }

    /// The card shown with id `id` (in a shown, expanded lane).
    fn shown_card(&self, id: i64) -> Option<&CardView> {
        let s = &self.store;
        let cards = match self.lane_of(id)? {
            CardLane::Open => &s.open_lane()?.cards,
            CardLane::Done if s.done_collapsed() => return None,
            CardLane::Done => &s.done_lane()?.cards,
            CardLane::Row(ix) => &s.rows()[ix].cards,
        };
        cards.iter().find(|c| c.id == id)
    }

    /// `d` or the menu key may toggle card `id`'s menu: close it when it is open, open it
    /// only for a shown card with a caret (where it draws).
    fn can_toggle_menu(&self, id: i64) -> bool {
        self.store.menu() == Some(id) || self.shown_card(id).is_some_and(|c| c.content.state.caret)
    }

    /// The recorded row spans are the store's rows (a row without its view yet, or a
    /// layout from before the rows changed, would put them out of step).
    fn rows_measured(&self) -> bool {
        self.geom.rows.len() == self.store.rows().len()
    }

    /// The board as keyboard navigation sees it: the shown lanes' cards, with each row's
    /// card centres, and the first row the rows area shows.
    fn nav_board(&self, cx: &App) -> NavBoard {
        let s = &self.store;
        let side = |cards: &[CardView]| NavLane {
            kind: LaneKind::Side,
            cards: cards.iter().map(|c| NavCard::new(c.id)).collect(),
        };
        let mut lanes = Vec::new();
        if let Some(open) = s.open_lane() {
            lanes.push(side(&open.cards));
        }
        let first_row = lanes.len();
        for r in s.rows() {
            let centres = self
                .rows
                .get(&r.key)
                .map(|v| v.read(cx).card_centres())
                .unwrap_or_default();
            lanes.push(NavLane {
                kind: LaneKind::Row,
                cards: r
                    .cards
                    .iter()
                    .enumerate()
                    .map(|(ix, c)| NavCard {
                        id: c.id,
                        x: centres.get(ix).copied().flatten(),
                    })
                    .collect(),
            });
        }
        if let Some(done) = s.done_lane().filter(|_| !s.done_collapsed()) {
            lanes.push(side(&done.cards));
        }
        let top_row = self
            .rows_measured()
            .then(|| self.geom.top_row(self.rows_scroll_y()))
            .flatten()
            .map(|ix| first_row + ix);
        NavBoard { lanes, top_row }
    }

    /// A key in the cards region: the arrows, Home and End move the selection, Enter acts
    /// on the selected card, Shift+F10 or the menu key opens its menu. Only while the
    /// region itself has the keyboard (not a control inside it) and no card is dragged.
    fn cards_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cards_focus.is_focused(window) || self.store.drag().is_some() {
            return;
        }
        let k = &e.keystroke;
        let m = k.modifiers;
        let menu_key = (k.key == "f10" && m.shift && !m.control && !m.alt && !m.platform)
            || (k.key == "menu" && !m.modified());
        if menu_key {
            cx.stop_propagation();
            self.dispatch_selected(window, cx);
            return;
        }
        if m.modified() {
            return;
        }
        if k.key == "enter" {
            cx.stop_propagation();
            if !e.is_held {
                self.enter_selected(cx);
            }
            return;
        }
        let Some(mv) = Move::from_key(&k.key) else {
            return;
        };
        cx.stop_propagation();
        if let Some(id) = self.nav_board(cx).next(self.store.selected(), mv) {
            self.select(id, cx);
            self.reveal(id, cx);
        }
    }

    /// Enter on the selected card: what its visible primary action does (Dispatch on a
    /// ready card, its `Dispatch ↵`; Claim where Claim shows), else nothing. Release is
    /// never on Enter (it stays in the menu).
    fn enter_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.store.selected() else {
            return;
        };
        match self.shown_card(id).and_then(|c| c.content.state.primary()) {
            Some(Primary::Dispatch) => self.dispatch_in_place(id, cx),
            Some(Primary::Claim) => self.claim(id, cx),
            None => {}
        }
    }

    /// Scroll card `id` into view: its side lane's body, or its row's box and the rows
    /// area (to the row's recorded span, the least scroll that shows it whole).
    fn reveal(&mut self, id: i64, cx: &mut Context<Self>) {
        let ix = match self.lane_of(id) {
            Some(CardLane::Open) => return self.open.update(cx, |v, cx| v.reveal(id, cx)),
            Some(CardLane::Done) => return self.done.update(cx, |v, cx| v.reveal(id, cx)),
            Some(CardLane::Row(ix)) => ix,
            None => return,
        };
        if let Some(view) = self.rows.get(&self.store.rows()[ix].key) {
            view.update(cx, |v, cx| v.reveal(id, cx));
        }
        let off = self.rows_scroll.offset();
        if !self.rows_measured() {
            return;
        }
        if let Some(y) = self.geom.reveal_row(ix, f32::from(off.y)) {
            let max = f32::from(self.rows_scroll.max_offset().y);
            self.rows_scroll
                .set_offset(point(off.x, px(y.clamp(-max, 0.0))));
            cx.notify();
        }
    }

    // ── Drag ─────────────────────────────────────────────────────────────────

    /// GPUI picked a card up (past its drag threshold): every lane shows its decision.
    fn begin_drag(&mut self, id: i64, cx: &mut Context<Self>) -> Entity<CardPreview> {
        if let Some(ch) = self.store.begin_drag(id) {
            self.sync(ch, cx);
        }
        let title = self
            .store
            .task(id)
            .map(|t| SharedString::from(t.title.clone()))
            .unwrap_or_default();
        cx.new(|_| CardPreview::new(id, title))
    }

    /// The visible rows area, as a vertical span (once laid out).
    fn rows_view(&self) -> Option<VSpan> {
        let b = self.rows_scroll.bounds();
        let (top, bottom) = (f32::from(b.top()), f32::from(b.bottom()));
        (bottom > top).then(|| VSpan::new(top, bottom))
    }

    fn rows_scroll_y(&self) -> f32 {
        f32::from(self.rows_scroll.offset().y)
    }

    /// Mark the lane under the pointer (only the old and the new lane change).
    fn retarget(&mut self, cx: &mut Context<Self>) {
        let target = self
            .pointer
            .and_then(|(x, y)| self.geom.target(x, y, self.rows_scroll_y()))
            .and_then(|t| match t {
                Target::Open => Some(OPEN_LANE.to_string()),
                Target::Done => Some(DONE_LANE.to_string()),
                Target::Row(i) => self.store.rows().get(i).map(|r| r.key.to_string()),
            });
        let ch = self.store.set_over(target);
        self.sync(ch, cx);
    }

    /// The pointer moved during a card drag: retarget, and scroll the rows while it is
    /// held near their top or bottom edge.
    fn drag_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.store.drag().is_none() {
            return;
        }
        self.pointer = Some((x, y));
        self.retarget(cx);
        if self.autoscroll_step() != 0.0 {
            self.autoscroll
                .start(cx, |b| &mut b.autoscroll, Self::autoscroll_tick);
        }
    }

    /// How far one auto-scroll step moves now: only over the rows area's columns.
    fn autoscroll_step(&self) -> f32 {
        let (Some((x, y)), Some(view), Some(r)) =
            (self.pointer, self.rows_view(), self.geom.rows_view)
        else {
            return 0.0;
        };
        if x < r.left || x >= r.right {
            return 0.0;
        }
        autoscroll_step(y, view)
    }

    /// One auto-scroll step; false once the pointer has left the edge band or the drag
    /// is over (the loop then ends).
    fn autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let step = if self.store.drag().is_some() {
            self.autoscroll_step()
        } else {
            0.0
        };
        if step == 0.0 {
            return false;
        }
        let off = self.rows_scroll.offset();
        let max = f32::from(self.rows_scroll.max_offset().y);
        let y = scrolled_offset(f32::from(off.y), step, max);
        if y != f32::from(off.y) {
            self.rows_scroll.set_offset(point(off.x, px(y)));
            // The rows moved under a still pointer.
            self.retarget(cx);
            cx.notify();
        }
        true
    }

    fn stop_autoscroll(&mut self) {
        self.autoscroll.stop();
    }

    /// The drag was dropped at `at`: dispatch, queue or release on the lane under it, or
    /// do nothing (an invalid lane, or none: the card never moved, so it is back).
    fn drop_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.stop_autoscroll();
        self.pointer = Some((f32::from(at.x), f32::from(at.y)));
        self.retarget(cx);
        let target = self.store.drop_target();
        self.end_drag(cx);
        match target {
            Some((key, d, id)) if d.applies_dispatch() => self.dispatch(&key, id, cx),
            Some((_, Decision::Release, id)) => self.release(id, cx),
            _ => {}
        }
    }

    /// Put the card back: Escape, or the drag ended without a drop.
    fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_active_drag(window);
        self.stop_autoscroll();
        self.end_drag(cx);
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.pointer = None;
        let ch = self.store.end_drag();
        self.sync(ch, cx);
    }

    /// The columns were laid out (the board body's prepaint): the side lanes and the
    /// rows area, in that order, as they show.
    fn record_columns(&mut self, bounds: &[Bounds<Pixels>], open: bool, done: bool) {
        let rect = |b: &Bounds<Pixels>| {
            Rect::new(
                f32::from(b.left()),
                f32::from(b.top()),
                f32::from(b.right()),
                f32::from(b.bottom()),
            )
        };
        let mut it = bounds.iter();
        self.geom.open = if open { it.next().map(rect) } else { None };
        self.geom.rows_view = it.next().map(rect);
        self.geom.done = if done { it.next().map(rect) } else { None };
    }

    /// The rows were laid out (the rows area's prepaint), at the current scroll: kept
    /// by index, and copied only when they moved.
    fn record_rows(&mut self, bounds: &[Bounds<Pixels>]) {
        let scroll = self.rows_scroll_y();
        let spans = bounds
            .iter()
            .map(|b| VSpan::new(f32::from(b.top()), f32::from(b.bottom())));
        self.geom.record_rows(spans, scroll);
    }
}

/// What the perf runs, the screenshots and the tests read and drive.
#[cfg(any(test, feature = "screenshot", feature = "perf"))]
impl BoardView {
    pub fn store(&self) -> &BoardStore {
        &self.store
    }

    /// The cards region's keyboard stop.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn cards_focus(&self) -> &FocusHandle {
        &self.cards_focus
    }

    /// The rows area's scroll offset (`<= 0`).
    #[cfg(test)]
    pub fn rows_scroll_offset(&self) -> f32 {
        self.rows_scroll_y()
    }

    /// The active project's board has been read.
    pub fn loaded(&self) -> bool {
        self.store.loaded()
    }

    pub fn open_lane(&self) -> &Entity<SideLaneView> {
        &self.open
    }

    pub fn geometry(&self) -> &DropGeometry {
        &self.geom
    }

    /// Each row's key and span as last laid out.
    pub fn row_spans(&self) -> Vec<(String, VSpan)> {
        self.store
            .rows()
            .iter()
            .zip(&self.geom.rows)
            .map(|(r, s)| (r.key.to_string(), *s))
            .collect()
    }
}

/// What the perf runs and the tests read and drive.
#[cfg(any(test, feature = "perf"))]
impl BoardView {
    pub fn row(&self, key: &str) -> Option<&Entity<RowView>> {
        self.rows.get(key)
    }

    /// Apply a board read now, as a `TasksChanged` read does, and say what changed (the
    /// perf run times the store and the draw apart).
    pub fn apply_snapshot_now(
        &mut self,
        snap: keitora_surfaces::tasks::BoardSnapshot,
        cx: &mut Context<Self>,
    ) -> BoardChanges {
        let ch = self.store.apply_snapshot(snap).unwrap_or_default();
        self.sync(ch.clone(), cx);
        ch
    }

    /// Retarget a live drag as if the pointer were at (`x`, `y`), without a pointer
    /// event: what a drag move costs when only the board's own notifications apply.
    pub fn hover_at(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if self.store.drag().is_some() {
            self.pointer = Some((x, y));
            self.retarget(cx);
        }
    }
}

/// What only the tests read.
#[cfg(test)]
impl BoardView {
    pub fn done_lane(&self) -> &Entity<SideLaneView> {
        &self.done
    }

    pub fn rows_scroll(&self) -> &ScrollHandle {
        &self.rows_scroll
    }

    /// The open "Dispatch to…" menu.
    pub fn menu(&self) -> Option<Entity<PopupMenu>> {
        self.menu_slot.borrow().as_ref().map(|(_, m)| m.clone())
    }
}

/// The session dot's colour in the menu.
fn state_color(state: SessionState, t: &RailTheme) -> Rgba {
    match state {
        SessionState::Idle => t.idle,
        SessionState::Busy => t.busy,
        SessionState::Waiting => t.waiting,
        SessionState::Offline => t.offline,
    }
}

/// One "Dispatch to…" entry's element id.
pub fn menu_item_id(label: &str) -> SharedString {
    crate::menu::item_id(label)
}

/// The "Dispatch to…" menu (`DispatchMenu.tsx`): its label, then the targets in tiers
/// (idle, busy or waiting, offline) with separators between them, offline ones and any
/// `decide_lane` refuses disabled; a blocked card says so instead. "Release to Open"
/// follows an assigned card's targets. Every entry is an element item, for the board's
/// type scale and for tests (its label and text).
fn dispatch_menu(
    menu: PopupMenu,
    model: &DispatchMenuModel,
    id: i64,
    board: &WeakEntity<BoardView>,
    cx: &mut App,
) -> PopupMenu {
    let t = RailTheme::of(cx);
    let mut menu = menu.min_w(px(180.)).item(
        PopupMenuItem::element(move |_, _| {
            let label = DISPATCH_MENU_LABEL.to_uppercase();
            div()
                .text_size(px(10.))
                .text_color(hsla(t.tx3))
                .child(label.clone())
                .test_text(label)
        })
        .accessibility_label(DISPATCH_MENU_LABEL.to_uppercase())
        .accessibility_role(gpui_kit::Role::Heading)
        .disabled(true),
    );
    if model.blocked {
        menu = menu.item(
            PopupMenuItem::element(move |_, _| {
                div()
                    .id(menu_item_id(BLOCKED_NOTE))
                    .text_size(px(11.))
                    .text_color(hsla(t.urgent))
                    .child(BLOCKED_NOTE)
                    .test_support()
                    .test_text(BLOCKED_NOTE)
            })
            .accessibility_label(BLOCKED_NOTE)
            .disabled(true),
        );
    }
    for target in &model.targets {
        if target.separator_before {
            menu = menu.separator();
        }
        let label = format!("@{}", target.worktree);
        let text = format!("{label} {}", target.verb);
        let (verb, state, accent, enabled) =
            (target.verb, target.state, target.accent, target.enabled);
        let wt = target.worktree.clone();
        let board = board.clone();
        let name: SharedString = text.clone().into();
        menu = menu.item(
            PopupMenuItem::element(move |_, _| {
                div()
                    .id(menu_item_id(&label))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .text_color(hsla(if accent { t.accent_text } else { t.tx2 }))
                    .when(!enabled, |d| d.opacity(0.45))
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(hsla(state_color(state, t))),
                    )
                    .child(div().font_family(MONO_FONT).child(label.clone()))
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(10.))
                            .text_color(hsla(t.tx3))
                            .child(verb),
                    )
                    .test_support()
                    .test_text(text.clone())
            })
            .accessibility_label(name)
            .disabled(!enabled)
            .on_click(move |_, _, cx| {
                let _ = board.update(cx, |b, cx| b.menu_dispatch(&wt, id, cx));
            }),
        );
    }
    if model.release {
        let board = board.clone();
        menu = menu.separator().item(
            PopupMenuItem::element(move |_, _| {
                div()
                    .id(menu_item_id(RELEASE_ITEM))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .text_color(hsla(t.tx2))
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(hsla(t.tx3)),
                    )
                    .child(RELEASE_ITEM)
                    .test_support()
                    .test_text(RELEASE_ITEM)
            })
            .accessibility_label(RELEASE_ITEM)
            .on_click(move |_, _, cx| {
                let _ = board.update(cx, |b, cx| b.menu_release(id, cx));
            }),
        );
    }
    menu
}

/// Which lane a card is in: a side lane, or the row at this index of the store's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardLane {
    Open,
    Done,
    Row(usize),
}

/// The card hooks, each going to the board through a weak handle.
fn card_hooks(
    board: WeakEntity<BoardView>,
    menu_slot: MenuSlot,
    cards_focus: FocusHandle,
) -> CardHooks {
    let run = |f: fn(&mut BoardView, i64, &mut Context<BoardView>)| {
        let board = board.clone();
        Rc::new(move |id: i64, cx: &mut App| {
            let _ = board.update(cx, |b, cx| f(b, id, cx));
        }) as card::CardHook
    };
    let menu = {
        let board = board.clone();
        Rc::new(move |id: i64, window: &mut Window, cx: &mut App| {
            let _ = board.update(cx, |b, cx| b.toggle_menu(id, window, cx));
        }) as card::CardWindowHook
    };
    let drag = {
        let board = board.clone();
        Rc::new(
            move |id: i64, _: Point<Pixels>, _: &mut Window, cx: &mut App| -> Entity<CardPreview> {
                match board.upgrade() {
                    Some(b) => b.update(cx, |b, cx| b.begin_drag(id, cx)),
                    None => cx.new(|_| CardPreview::new(id, SharedString::default())),
                }
            },
        ) as card::DragHook
    };
    CardHooks {
        select: run(BoardView::select),
        claim: run(BoardView::claim),
        release: run(BoardView::release),
        dispatch: run(BoardView::dispatch_in_place),
        menu,
        drag,
        menu_slot,
        cards_focus,
    }
}

/// The count chip.
fn count_chip(n: usize, b: &BoardColors) -> gpui_kit::Div {
    div()
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(b.line)
        .bg(b.bg3)
        .px(px(8.))
        .text_size(px(10.))
        .line_height(px(14.))
        .text_color(b.tx3)
        .child(n.to_string())
}

/// The side lanes' props from the store.
fn lane_props(s: &BoardStore) -> (LaneProps, LaneProps) {
    let empty = |key: &'static str| store::SideLane {
        key: key.into(),
        ..store::SideLane::default()
    };
    (
        LaneProps {
            lane: s.open_lane().cloned().unwrap_or_else(|| empty("open")),
            collapsed: None,
        },
        LaneProps {
            lane: s.done_lane().cloned().unwrap_or_else(|| empty("done")),
            collapsed: Some(s.done_collapsed()),
        },
    )
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A drag released outside the board, or ended by the platform, is put back.
        cancel_orphan_drag(
            self,
            window,
            cx,
            |b, _| b.store.drag().is_some(),
            Self::cancel_drag,
        );
        // Menu work that needs the window: a rebuild, or the keyboard back from a menu
        // the store dropped.
        if std::mem::take(&mut self.menu_stale) {
            cx.defer_in(window, |this, window, cx| this.rebuild_menu(window, cx));
        }
        if let Some((old, back)) = self.refocus.take() {
            cx.defer_in(window, move |this, window, cx| {
                let lost = old.contains_focused(window, cx) || window.focused(cx).is_none();
                if this.shown && lost {
                    window.focus(&back, cx);
                }
            });
        }
        let b = &RailTheme::of(cx).derived().board;
        let s = &self.store;
        let error = s.error().map(|e| {
            div()
                .id(ids::BOARD_ERROR)
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .text_size(px(11.))
                .text_color(b.urgent)
                .child(e.to_string())
                .test_support()
                .test_text(e.to_string())
        });
        let on = s.show_done();
        let check = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(14.))
            .rounded(px(3.))
            .border_1()
            .border_color(if on { b.accent } else { b.tx3 })
            .when(on, |d| d.bg(b.accent))
            .when(on, |d| {
                d.child(
                    svg()
                        .path(icon("check"))
                        .size(px(11.))
                        .text_color(b.on_accent),
                )
            });
        // React's labelled checkbox.
        let show_done = div()
            .id(ids::BOARD_SHOW_DONE)
            .role(Role::CheckBox)
            .aria_label("show done")
            .aria_toggled(crate::a11y::toggled(on))
            .rounded(px(4.))
            .ml_auto()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(px(11.))
            .text_color(b.tx2)
            .on_click(cx.listener(|b, _, _, cx| b.toggle_show_done(cx)))
            .child(check)
            .child("show done")
            .test_support()
            .map(|d| crate::a11y::tab_stop(d, &self.show_done_focus, b.accent_text))
            .test_text(if on {
                "show done: on"
            } else {
                "show done: off"
            });
        let new = div()
            .id(ids::BOARD_NEW)
            .role(Role::Button)
            .aria_label("New")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(b.accent_pill_border)
            .bg(b.accent_dim)
            .px(px(10.))
            .py(px(4.))
            .cursor_pointer()
            .text_size(px(11.5))
            .text_color(b.accent_text)
            .on_click(cx.listener(|b, _, window, cx| b.new_task(window, cx)))
            .child(
                svg()
                    .path(icon("plus"))
                    .size(px(13.))
                    .text_color(b.accent_text),
            )
            .child("New")
            .test_support()
            .map(|d| crate::a11y::tab_stop(d, &self.new_focus, b.accent_text));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(b.line)
            .px(px(14.))
            .py(px(10.))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(b.tx1)
                    .child("Board"),
            )
            .children(error)
            .child(show_done)
            .child(new);

        let show_open = s.open_lane().is_some();
        let show_done = s.done_lane().is_some();
        let collapsed = s.done_collapsed();
        let measure = WindowMeasure(window);
        let open_width = *self.open_width.get_or_insert_with(|| {
            side_lane_width(&self.open.read(cx).props().lane, false, &measure)
        });
        let done_width = *self.done_width.get_or_insert_with(|| {
            side_lane_width(&self.done.read(cx).props().lane, collapsed, &measure)
        });
        let lane_style = |w: f32| StyleRefinement::default().w(px(w)).h_full().flex_none();
        // Uncached only when a reused view would drop its nodes (`crate::a11y::uncached`).
        let a11y = crate::a11y::uncached(window, cx);
        let cached = |view: gpui_kit::AnyView, style| crate::a11y::cached_view(view, style, a11y);
        let open = show_open.then(|| cached(self.open.clone().into(), lane_style(open_width)));
        let done = show_done.then(|| cached(self.done.clone().into(), lane_style(done_width)));
        let rows: Vec<_> = self
            .store
            .rows()
            .iter()
            .filter_map(|r| {
                let view = self.rows.get(&r.key)?.clone();
                Some(cached(
                    view.into(),
                    StyleRefinement::default()
                        .w_full()
                        .flex_none()
                        .h(px(ROW_HEIGHT)),
                ))
            })
            .collect();
        let board = cx.weak_entity();
        let rows = div()
            .id(ids::BOARD_ROWS)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.rows_scroll)
            .rounded(px(12.))
            .border_1()
            .border_color(b.line)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    // The rows' bounds as laid out this frame: what a card drag
                    // targets.
                    .on_children_prepainted({
                        let board = board.clone();
                        move |bounds, _, cx| {
                            let _ = board.update(cx, |b, _| b.record_rows(&bounds));
                        }
                    })
                    .children(rows),
            )
            .test_support();
        let (has_open, has_done) = (open.is_some(), done.is_some());
        let cards_focus = self.cards_focus.clone();
        let inspector_width = if self.inspector.read(cx).collapsed() {
            inspector::COLLAPSED_WIDTH
        } else {
            inspector::WIDTH
        };
        div()
            .id(ids::BOARD)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|b, e: &KeyDownEvent, window, cx| b.key_down(e, window, cx)))
            // The one drag listener: every pointer move of a card drag, wherever it is.
            .on_drag_move(cx.listener(|b, e: &DragMoveEvent<CardDrag>, _, cx| {
                let p = e.event.position;
                b.drag_move(f32::from(p.x), f32::from(p.y), cx)
            }))
            // Dropped anywhere on the board: act on the lane under the pointer.
            .on_drop(
                cx.listener(|b, _: &CardDrag, window, cx| b.drop_drag(window.mouse_position(), cx)),
            )
            .flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(b.bg0)
            .font_family(UI_FONT)
            .text_size(px(13.))
            .text_color(b.tx1)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(header)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .gap(px(14.))
                            .p(px(14.))
                            .overflow_hidden()
                            // The columns' bounds: the side lanes and the rows area.
                            .on_children_prepainted(move |bounds, _, cx| {
                                let _ = board.update(cx, |b, _| {
                                    b.record_columns(&bounds, has_open, has_done)
                                });
                            })
                            // The cards region: one keyboard stop, its lanes' lists inside;
                            // the arrows move the selection while it has the keyboard.
                            .id(ids::BOARD_CARDS)
                            .role(Role::Group)
                            .aria_label("Tasks")
                            .on_key_down(cx.listener(|b, e: &KeyDownEvent, window, cx| {
                                b.cards_key(e, window, cx)
                            }))
                            .children(open)
                            .child(rows)
                            .children(done)
                            .test_support()
                            // A press in it (a card about to be dragged, too) gives it the
                            // keyboard, so Escape reaches the board (a drag's cancel).
                            .map(|d| crate::a11y::tab_stop_region(d, &cards_focus, b.accent_text)),
                    ),
            )
            // Beside the whole board, header included, as React's.
            .child(cached(
                self.inspector.clone().into(),
                lane_style(inspector_width),
            ))
            .test_support()
    }
}
