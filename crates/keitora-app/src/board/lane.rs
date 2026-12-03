//! A side lane of the board (`board/Lane.tsx`): the Open lane, and the Done lane while
//! show done is on. Its header has the label, the plain-language status line, the
//! decision chip while a card is dragged, the Open lane's tag filter, the count chip
//! (and, on Done, the collapse toggle); its body scrolls the full cards, or shows "—"
//! when empty.
//!
//! Each side lane is its own entity, drawn by the board as a cached view, so a rail pulse
//! (which re-renders the shell and the board around it) never re-renders its cards. A
//! cached view must have a definite size, so the lane's `w-fit` width (224–272 px) is
//! worked out from its cards' text (`side_lane_width`) whenever the lane changes.
//!
//! **The tag filter** (`LaneTagFilter.tsx`, Open only, hidden without tags) is a
//! gpui-component `Popover`, not a `PopupMenu`, which closes on every click: a Funnel
//! button with the selection's count opens a search field ("Search tags…", focused on
//! open) over checkbox rows that scroll past 240 px. Toggling a tag keeps it open; the
//! selected tags stay listed whatever the search; "Clear filter" clears and closes.
//! Closing resets the search. The selection lives in the board's store; the field and
//! whether the popover is open are this lane's own. The field is made when the filter
//! first opens, and the list is built only while it is open.

use std::rc::Rc;

use crate::a11y::labels;
use crate::board::dispatch_menu::Decision;
use crate::board::lanes::OPEN_LANE;
use crate::board::tag_filter::filter_tags;
use gpui_kit::base::{Selectable, TestTextExt};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, svg, Anchor, App, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyBinding, Render, RenderOnce, Role, ScrollHandle, SharedString, Subscription, TestSupportExt,
    WeakEntity, Window,
};

use super::card::{
    decision_chip, decision_look, same_contents, task_card, CardHooks, CardLook, HoverHook, Measure,
};
use super::row::hover_next;
use super::store::SideLane;
use super::{test_text, BoardView};
use crate::assets::icon;
use crate::ids;
use crate::theme::{BoardColors, RailTheme};

/// The side lanes' width range (`min-w-[224px] max-w-[272px]`).
pub const SIDE_MIN: f32 = 224.0;
pub const SIDE_MAX: f32 = 272.0;
/// The tag list's height cap (`max-h-[240px]`).
pub const TAG_LIST_MAX: f32 = 240.0;
/// The tag filter's key context (the search field inside it is `"Input"`).
pub const FILTER_CONTEXT: &str = "BoardTagFilter";

gpui_kit::actions!(
    board_tag_filter,
    [
        /// Close the tag filter (Escape in its search field).
        CloseTagFilter,
    ]
);

/// The search field takes Escape itself, so it is bound again deeper.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CloseTagFilter,
        Some("BoardTagFilter > Input"),
    )]);
}

/// A side lane's width: its widest card (or its header), plus the body's 2 px right
/// padding and its 1 px border a side, kept within 224–272 px. A collapsed lane is its
/// header alone.
pub fn side_lane_width(lane: &SideLane, collapsed: bool, m: &dyn Measure) -> f32 {
    let label = m.width(&lane.label, 12.0, false);
    let status = if collapsed {
        0.0
    } else {
        m.width(&lane.status, 10.0, false)
    };
    let chip = m.width(&lane.count.to_string(), 10.0, false) + 18.0;
    // 4 px padding a side, an 8 px gap, the chip, and the 20 px toggle on Done.
    let toggle = if lane.key == "done" { 28.0 } else { 0.0 };
    // The funnel and, with a selection, its count badge.
    let filter = if lane.tags.is_empty() {
        0.0
    } else if lane.filtered() {
        8.0 + 13.0 + 4.0 + m.width(&lane.selected_tags.len().to_string(), 9.0, false) + 12.0
    } else {
        8.0 + 13.0
    };
    let header = label.max(status) + 8.0 + chip + filter + toggle + 8.0;
    let cards = if collapsed {
        0.0
    } else {
        lane.cards
            .iter()
            .map(|c| c.natural_width(false, m))
            .fold(0.0f32, f32::max)
            + 4.0
    };
    header.max(cards).clamp(SIDE_MIN, SIDE_MAX)
}

/// Whether a lane's width could differ between `a` and `b`: its text, its cards'
/// contents, its filter and its collapse. A drag's decision and hover, a selection or
/// the menu don't count.
pub fn width_changed(a: &LaneProps, b: &LaneProps) -> bool {
    let (x, y) = (&a.lane, &b.lane);
    a.collapsed != b.collapsed
        || x.label != y.label
        || x.status != y.status
        || x.count != y.count
        || x.tags.is_empty() != y.tags.is_empty()
        || x.selected_tags.len() != y.selected_tags.len()
        || !same_contents(&x.cards, &y.cards)
}

/// The tags the filter lists for `query`: the matches, plus every selected tag (so a
/// selection can always be undone from the list), in the lane's order.
pub fn visible_tags(tags: &[String], selected: &[String], query: &str) -> Vec<String> {
    let matched = filter_tags(tags, query);
    tags.iter()
        .filter(|t| matched.contains(t) || selected.contains(t))
        .cloned()
        .collect()
}

/// What a side lane renders from.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneProps {
    pub lane: SideLane,
    /// `Some(collapsed)` on a lane that collapses (Done).
    pub collapsed: Option<bool>,
}

/// The Open lane's filter field and its subscription.
struct Search {
    input: Entity<InputState>,
    _events: Subscription,
}

pub struct SideLaneView {
    props: LaneProps,
    hooks: Rc<CardHooks>,
    board: WeakEntity<BoardView>,
    /// The card under the pointer, and the hook its cards report it through.
    hovered: Option<i64>,
    hover: HoverHook,
    /// The lane's element ids, made once.
    ids: LaneIds,
    /// The body's scroll, for revealing a card the keyboard selected.
    scroll: ScrollHandle,
    /// The tag filter is open.
    filter_open: bool,
    /// The filter's search field (made when the filter first opens), and what is typed
    /// in it.
    search: Option<Search>,
    query: SharedString,
    /// The Done lane's collapse toggle: a keyboard stop.
    toggle_focus: FocusHandle,
    /// The Open lane's tag filter trigger: a keyboard stop (the popover gives the
    /// keyboard back to it on close).
    tag_filter_focus: FocusHandle,
    #[cfg(any(test, feature = "perf"))]
    renders: u64,
}

struct LaneIds {
    lane: SharedString,
    body: SharedString,
    chip: SharedString,
}

impl SideLaneView {
    /// Scroll card `id` into view (the keyboard selected it), and draw.
    pub fn reveal(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(ix) = self.props.lane.cards.iter().position(|c| c.id == id) {
            self.scroll.scroll_to_item(ix);
            cx.notify();
        }
    }

    pub fn new(
        props: LaneProps,
        hooks: Rc<CardHooks>,
        board: WeakEntity<BoardView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = cx.weak_entity();
        let hover: HoverHook = Rc::new(move |id, on, cx| {
            let _ = me.update(cx, |l, cx| {
                let next = hover_next(l.hovered, id, on);
                if next != l.hovered {
                    l.hovered = next;
                    cx.notify();
                }
            });
        });
        let key = &props.lane.key;
        SideLaneView {
            scroll: ScrollHandle::new(),
            ids: LaneIds {
                lane: ids::board_lane(key),
                body: format!("{key}-body").into(),
                chip: ids::decision_chip(key),
            },
            props,
            hooks,
            board,
            hovered: None,
            hover,
            filter_open: false,
            search: None,
            query: SharedString::default(),
            toggle_focus: cx.focus_handle().tab_stop(true),
            tag_filter_focus: cx.focus_handle().tab_stop(true),
            #[cfg(any(test, feature = "perf"))]
            renders: 0,
        }
    }

    pub fn props(&self) -> &LaneProps {
        &self.props
    }

    /// New props; re-renders this lane only (when they differ). A lane that loses all
    /// its tags closes its filter, so it can't spring open again when one returns.
    pub fn set_props(&mut self, props: LaneProps, cx: &mut Context<Self>) {
        if props != self.props {
            if props.lane.tags.is_empty() {
                self.filter_open = false;
                self.search = None;
                self.query = SharedString::default();
            }
            self.props = props;
            cx.notify();
        }
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn filter_open(&self) -> bool {
        self.filter_open
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn query(&self) -> &str {
        &self.query
    }

    #[cfg(test)]
    pub fn tag_filter_focus(&self) -> &FocusHandle {
        &self.tag_filter_focus
    }

    #[cfg(test)]
    pub fn search_input(&self) -> Option<Entity<InputState>> {
        self.search.as_ref().map(|s| s.input.clone())
    }

    /// Open the filter (the trigger, or a screenshot's demo); its field is made now, or
    /// at the next render without a window.
    pub fn open_filter(&mut self, cx: &mut Context<Self>) {
        if !self.props.lane.tags.is_empty() && !self.filter_open {
            self.filter_open = true;
            cx.notify();
        }
    }

    fn open_filter_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_filter(cx);
        if self.filter_open {
            self.ensure_search(window, cx);
        }
    }

    /// Close the filter and reset its search.
    pub fn close_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter_open = false;
        self.query = SharedString::default();
        if let Some(s) = &self.search {
            s.input.update(cx, |i, cx| i.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Close the filter if it is open (the keyboard is leaving the board).
    pub fn close_filter_if_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter_open {
            self.close_filter(window, cx);
        }
    }

    #[cfg(any(test, feature = "perf"))]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    /// The filter's field, made the first time the filter opens (it needs the window).
    fn ensure_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() || self.props.lane.key != OPEN_LANE {
            return;
        }
        if self.props.lane.tags.is_empty() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search tags…"));
        let events = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.query = input.read(cx).value();
                cx.notify();
            }
        });
        // The popover gives the keyboard to the field it tracked when it was opened;
        // the first time, the field is newer than that, so it takes the keyboard here.
        let focus = input.read(cx).focus_handle(cx);
        cx.defer_in(window, move |this, window, cx| {
            if this.filter_open {
                focus.focus(window, cx);
            }
        });
        self.search = Some(Search {
            input,
            _events: events,
        });
    }

    /// The tag filter: its trigger, and the popover while open. The list is built in
    /// the popover's content, which only runs while it is open.
    fn tag_filter(&self, b: &'static BoardColors, cx: &mut Context<Self>) -> Option<Popover> {
        let lane = &self.props.lane;
        if lane.key != OPEN_LANE || lane.tags.is_empty() {
            return None;
        }
        let selected = lane.selected_tags.clone();
        let board = self.board.clone();
        let me = cx.weak_entity();
        let on_change = {
            let me = me.clone();
            move |open: &bool, window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |l, cx| {
                    if *open {
                        l.open_filter_in(window, cx);
                    } else {
                        l.close_filter(window, cx);
                    }
                });
            }
        };
        let mut popover = Popover::new(ids::TAG_FILTER)
            .anchor(Anchor::TopRight)
            .offset(px(4.))
            .trigger(FilterTrigger {
                count: selected.len(),
                open: self.filter_open,
                focus: self.tag_filter_focus.clone(),
            })
            .open(self.filter_open)
            .on_open_change(on_change)
            .min_w(px(180.))
            .p(px(4.))
            .rounded(px(12.))
            .border_1()
            .border_color(b.line)
            .bg(b.bg2);
        if let Some(search) = &self.search {
            let input = search.input.clone();
            popover = popover.track_focus(&input.read(cx).focus_handle(cx));
            let (tags, query) = (lane.tags.clone(), self.query.clone());
            popover = popover.content(move |_: &mut _, _: &mut Window, _: &mut Context<_>| {
                let visible: Vec<(String, bool)> = visible_tags(&tags, &selected, &query)
                    .into_iter()
                    .map(|tag| {
                        let on = selected.contains(&tag);
                        (tag, on)
                    })
                    .collect();
                filter_content(&input, &visible, !selected.is_empty(), &board, &me, b)
            });
        }
        Some(popover)
    }
}

/// The filter's trigger: the Funnel, accented with the selection's count when a filter
/// is on. A press on it doesn't reach the lane below. A keyboard stop: the popover binds
/// Enter and Space to open it, and gives the keyboard back to it on close.
#[derive(IntoElement)]
struct FilterTrigger {
    count: usize,
    open: bool,
    focus: FocusHandle,
}

impl Selectable for FilterTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for FilterTrigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let b = &RailTheme::of(cx).derived().board;
        let active = self.count > 0;
        let color = if active || self.open {
            b.accent_text
        } else {
            b.tx3
        };
        let count = self.count;
        test_text(
            div()
                .id(ids::TAG_FILTER_BUTTON)
                .role(Role::Button)
                .aria_label("Filter by tag")
                .aria_expanded(self.open)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(color)
                .when(!active, |d| d.hover(|s| s.text_color(b.tx1)))
                .child(svg().path(icon("funnel")).size(px(13.)).text_color(color))
                .when(active, |d| {
                    d.child(
                        div()
                            .rounded_full()
                            .bg(b.filter_badge)
                            .px(px(6.))
                            .text_size(px(9.))
                            .line_height(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(b.accent_text)
                            .child(count.to_string()),
                    )
                })
                .test_support()
                .map(|d| crate::a11y::tab_stop(d, &self.focus, b.accent_text)),
            move || format!("filter: {count}").into(),
        )
    }
}

/// The popover's content: the label, the search field, the checkbox rows (or "No tags
/// match") and, with a selection, "Clear filter".
fn filter_content(
    input: &Entity<InputState>,
    visible: &[(String, bool)],
    active: bool,
    board: &WeakEntity<BoardView>,
    lane: &WeakEntity<SideLaneView>,
    t: &'static BoardColors,
) -> impl IntoElement {
    let rows: Vec<_> = visible
        .iter()
        .map(|(tag, on)| {
            let board = board.clone();
            let toggled = tag.clone();
            div()
                .id(ids::tag_option(tag))
                .w_full()
                .rounded(px(8.))
                .px(px(8.))
                .py(px(6.))
                .hover(|s| s.bg(t.bg3))
                .child(
                    Checkbox::new(SharedString::from(format!("tag-check:{tag}")))
                        .w_full()
                        .xsmall()
                        .checked(*on)
                        .label(SharedString::from(tag.clone()))
                        .on_click(move |_, _, cx| {
                            let _ = board.update(cx, |b, cx| b.toggle_tag(&toggled, cx));
                        }),
                )
                .test_support()
                .test_text(format!("{tag}: {}", if *on { "on" } else { "off" }))
        })
        .collect();
    let empty = visible.is_empty().then(|| {
        div()
            .id(ids::TAG_FILTER_EMPTY)
            .px(px(8.))
            .py(px(6.))
            .text_size(px(11.5))
            .text_color(t.tx3)
            .child("No tags match")
            .test_support()
            .test_text("No tags match")
    });
    let clear = active.then(|| {
        let board = board.clone();
        let lane = lane.clone();
        div()
            .flex()
            .flex_col()
            .child(div().my(px(4.)).h(px(1.)).bg(t.line))
            .child(
                div()
                    .id(ids::TAG_FILTER_CLEAR)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(8.))
                    .px(px(8.))
                    .py(px(6.))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(t.tx2)
                    .hover(|s| s.bg(t.bg3))
                    .on_click(move |_, window, cx| {
                        let _ = board.update(cx, |b, cx| b.clear_filter(cx));
                        let _ = lane.update(cx, |l, cx| l.close_filter(window, cx));
                    })
                    .child(div().flex_none().size(px(14.)))
                    .child("Clear filter")
                    .test_support()
                    .test_text("Clear filter"),
            )
    });
    let close = lane.clone();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(8.))
                .py(px(4.))
                .text_size(px(10.))
                .text_color(t.tx3)
                .child("FILTER BY TAG"),
        )
        .child(
            div()
                .id(ids::TAG_FILTER_SEARCH)
                .key_context(FILTER_CONTEXT)
                .on_action(move |_: &CloseTagFilter, window, cx| {
                    let _ = close.update(cx, |l, cx| l.close_filter(window, cx));
                })
                .mx(px(4.))
                .mb(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.line)
                .bg(t.bg3)
                .px(px(8.))
                .py(px(2.))
                .child(
                    svg()
                        .path(icon("search"))
                        .flex_none()
                        .size(px(12.))
                        .text_color(t.tx3),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.5))
                        .child(Input::new(input).appearance(false).xsmall()),
                )
                .test_support(),
        )
        .child(
            div()
                .id("tag-filter-list")
                .flex()
                .flex_col()
                .max_h(px(TAG_LIST_MAX))
                .overflow_y_scroll()
                .children(rows)
                .children(empty),
        )
        .children(clear)
}

impl Render for SideLaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(any(test, feature = "perf"))]
        {
            self.renders += 1;
        }
        if self.filter_open {
            self.ensure_search(window, cx);
        }
        let b = &RailTheme::of(cx).derived().board;
        let filter = self.tag_filter(b, cx);
        let lane = &self.props.lane;
        let is_collapsed = self.props.collapsed == Some(true);
        let toggle_focus = self.toggle_focus.clone();
        let toggle = self.props.collapsed.map(|c| {
            let board = self.board.clone();
            div()
                .id(ids::BOARD_DONE_TOGGLE)
                .role(Role::Button)
                .aria_label(labels::lane_collapse(c))
                .aria_expanded(!c)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(b.tx3)
                .hover(|s| s.text_color(b.tx1))
                .on_click(move |_, _, cx| {
                    let _ = board.update(cx, |b, cx| b.toggle_done_collapsed(cx));
                })
                .child(if c { "›" } else { "‹" })
                .test_support()
                .map(|d| crate::a11y::tab_stop(d, &toggle_focus, b.accent_text))
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .px(px(4.))
            .pt(px(4.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(b.tx1)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(lane.label.clone()),
                    )
                    .when(!is_collapsed, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .line_height(px(13.))
                                .text_color(b.tx3)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(lane.status.clone()),
                        )
                    }),
            )
            .children(
                lane.decision
                    .map(|d| decision_chip(self.ids.chip.clone(), d, b)),
            )
            .children(filter)
            .child(super::count_chip(lane.count, b))
            .children(toggle);
        // Only Open is a drop target: its body shows the decision while a card is
        // dragged (Done's header still shows its chip).
        let affordance = lane
            .decision
            .filter(|_| lane.key == OPEN_LANE)
            .map(|d| (d, decision_look(d, lane.over, b)));
        let body = (!is_collapsed).then(|| {
            let empty = lane.cards.is_empty().then(|| {
                div()
                    .flex()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_dashed()
                    .border_color(b.empty_border)
                    .px(px(10.))
                    .py(px(12.))
                    .text_size(px(11.))
                    .text_color(b.tx3)
                    .child(if lane.filtered() {
                        "no tasks match"
                    } else {
                        "—"
                    })
            });
            let n = lane.cards.len();
            let cards = lane.cards.iter().enumerate().map(|(ix, c)| {
                let look = CardLook {
                    compact: false,
                    fill: false,
                    anim_opacity: 1.0,
                    hovered: self.hovered == Some(c.id),
                    width: None,
                    set: (ix + 1, n),
                };
                task_card(c, look, &self.hooks, &self.hover, b, window)
            });
            div()
                .id(self.ids.body.clone())
                // The lane's cards as a list (the board's cards region moves through them).
                .role(Role::ListBox)
                .aria_label(lane.label.clone())
                .aria_orientation(gpui_kit::accesskit::Orientation::Vertical)
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(8.))
                .pr(px(2.))
                .rounded(px(8.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .when_some(affordance, |d, (dec, l)| {
                    d.border_color(l.border)
                        .when(l.dashed, |d| d.border_dashed())
                        .bg(l.fill)
                        .when(l.opacity < 1.0, |d| d.opacity(l.opacity))
                        .when(dec != Decision::Invalid, |d| d.p(px(4.)))
                })
                .overflow_y_scroll()
                .children(cards)
                .children(empty)
        });
        let text = (lane.label.clone(), lane.status.clone());
        test_text(
            div()
                .id(self.ids.lane.clone())
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .child(header)
                .children(body)
                .test_support(),
            move || format!("{} {}", text.0, text.1).into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(f32);

    impl Measure for Fixed {
        fn width(&self, text: &str, _: f32, _: bool) -> f32 {
            text.chars().count() as f32 * self.0
        }
    }

    fn lane(key: &str, status: &str) -> SideLane {
        SideLane {
            key: key.to_string().into(),
            label: "Open".into(),
            status: status.to_string().into(),
            ..SideLane::default()
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_side_lane_stays_within_its_range() {
        let l = lane("open", "unassigned · drag to a worktree");
        assert_eq!(side_lane_width(&l, false, &Fixed(0.0)), SIDE_MIN);
        assert_eq!(side_lane_width(&l, false, &Fixed(5.0)), SIDE_MIN);
        assert_eq!(side_lane_width(&l, false, &Fixed(20.0)), SIDE_MAX);
        // Collapsed, only the header counts: the label and the chip.
        assert_eq!(side_lane_width(&l, true, &Fixed(20.0)), SIDE_MIN);
    }

    #[test]
    fn the_filter_widens_the_header() {
        let mut l = lane("open", "x");
        l.label = "x".repeat(40).into();
        let plain = side_lane_width(&l, false, &Fixed(5.0));
        l.tags = strings(&["bug"]).into();
        let with = side_lane_width(&l, false, &Fixed(5.0));
        assert_eq!(with - plain, 21.0);
        l.selected_tags = strings(&["bug"]).into();
        assert!(side_lane_width(&l, false, &Fixed(5.0)) > with);
    }

    #[test]
    fn a_lanes_width_ignores_the_drag_and_the_selection() {
        let props = |l: SideLane| LaneProps {
            lane: l,
            collapsed: None,
        };
        let a = props(lane("open", "x"));
        let mut b = a.clone();
        b.lane.decision = Some(Decision::Dispatch);
        b.lane.over = true;
        assert!(!width_changed(&a, &b));
        b.lane.status = "y".into();
        assert!(width_changed(&a, &b));
        let mut c = a.clone();
        c.collapsed = Some(true);
        assert!(width_changed(&a, &c));
        let mut d = a.clone();
        d.lane.selected_tags = strings(&["bug"]).into();
        assert!(width_changed(&a, &d));
    }

    #[test]
    fn the_search_keeps_selected_tags_listed() {
        let tags = strings(&["bug", "crash", "ui"]);
        assert_eq!(visible_tags(&tags, &[], ""), tags);
        assert_eq!(visible_tags(&tags, &[], "U"), ["bug", "ui"]);
        assert_eq!(
            visible_tags(&tags, &strings(&["crash"]), "ui"),
            ["crash", "ui"]
        );
        assert!(visible_tags(&tags, &[], "zzz").is_empty());
    }
}
