//! A task card (`board/TaskCard.tsx`): what it shows, built once when its task or lane
//! changes, and its two variants: full for the Open and Done lanes, compact (stretched to
//! the row's height) for the worktree rows.
//!
//! The states: terminal (faded, `✓`), reserved (open and assigned to its row: a dashed
//! rail and border, the priority as a dot), ready (the row's front reserved card on an
//! idle worktree, not yet sent: `Dispatch ↵`), sent (`sent ✓`), queued, emphasized
//! (ready or sent: the brighter accent), selected (the accent ring) and blocked (a
//! "blocked by #a, #b" pill). Claim shows on an open, unblocked, unreserved card once
//! there is an actor; a reserved card offers Release on hover instead. Buttons stop the
//! press, so they never select the card or start a drag.
//!
//! A card that isn't terminal is a drag source (GPUI's `on_drag`, lifting a
//! [`CardPreview`]) and has a caret that opens its "Dispatch to…" menu. While dragged it
//! stays in place at 40%. The open menu is drawn by the card that owns it, anchored
//! under its caret, from the board's [`MenuSlot`].
//!
//! **Cost.** GPUI redraws the whole window on every pointer move of a drag and on every
//! focus change, and a redraw renders every card again, cached views or not. So a card
//! is split into [`CardContent`] (its text, element ids and states, built once and shared
//! through an `Rc`) and [`CardFlags`] (selected, dragged, menu open: `Copy`), and its
//! render only clones `Arc`s and reads colours. It is drawn with as few elements as it
//! can be: the caret and Release exist only while the card is hovered (or the caret's
//! menu is open, or the card is selected), the tags are one element ([`Chips`]), and a
//! compact card takes its width from its text, measured once, so layout never has to.

use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::rc::Rc;

use crate::board::dispatch_menu::{decision_style, Decision, DecisionBorder, DecisionFill};
use crate::board::lanes::CardDecorators;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::prelude::*;
use gpui_kit::{
    anchored, deferred, div, font, point, px, quad, svg, Anchor, App, BorderStyle, BoxShadow,
    Context, Div, Element, ElementId, Entity, FocusHandle, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseButton, Pixels, Point, Refineable, Render,
    Role, ShapedLine, SharedString, Stateful, Style, StyleRefinement, TestSupportExt, TextAlign,
    TextRun, Window,
};
use keitora_surfaces::tasks::{Priority, TaskStatus, TaskWithDeps};

use super::store::FlyIn;
use super::test_text;
use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::ids;
use crate::theme::BoardColors;

/// Tags shown on one line; the rest collapse into "+N more".
pub const MAX_VISIBLE_TAGS: usize = 3;
/// A compact card's width range (`min-w-[188px] max-w-[260px]`).
pub const COMPACT_MIN: f32 = 188.0;
pub const COMPACT_MAX: f32 = 260.0;
/// `--radius-chip`.
const RADIUS: f32 = 8.0;

/// What a lane confers on every card in it.
#[derive(Clone, Copy, Debug)]
pub struct CardContext<'a> {
    pub lane_key: &'a str,
    pub worktree_lane: bool,
    pub fly_in: Option<&'a FlyIn>,
    /// There is an actor to claim as.
    pub actor: bool,
}

/// A card's states, from its task and its lane (`TaskCard`'s derivations).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardState {
    pub open: bool,
    pub terminal: bool,
    /// Open and assigned to the row it is in.
    pub reserved: bool,
    /// The row's front reserved card on an idle worktree, not yet sent.
    pub ready: bool,
    /// Already injected and still reserved here.
    pub sent: bool,
    /// Reserved, neither ready nor sent.
    pub queued: bool,
    /// Ready or sent: the brighter accent.
    pub emphasized: bool,
    pub claim: bool,
    pub release: bool,
    /// Not terminal: it can be dragged and has the menu caret.
    pub caret: bool,
}

/// A card's states in its lane.
pub fn card_state(t: &TaskWithDeps, c: &CardContext, deco: CardDecorators) -> CardState {
    let open = t.status == TaskStatus::Open;
    let terminal = t.status.is_terminal();
    let reserved = c.worktree_lane && open && t.assigned_to.as_deref() == Some(c.lane_key);
    let ready = reserved && deco.is_front_reserved && !deco.already_dispatched;
    let sent = reserved && deco.already_dispatched;
    CardState {
        open,
        terminal,
        reserved,
        ready,
        sent,
        queued: reserved && !ready && !sent,
        emphasized: ready || sent,
        claim: !reserved && open && !t.is_blocked() && c.actor,
        release: reserved,
        caret: !terminal,
    }
}

/// The worktree a card was just injected into, if it is this card.
pub fn fly_for<'a>(t: &TaskWithDeps, c: &CardContext<'a>) -> Option<&'a str> {
    c.fly_in
        .filter(|f| f.id == t.id)
        .map(|f| f.worktree.as_str())
}

/// A card's element ids: the ones its states use (the rest stay empty).
#[derive(Clone, Debug, Default)]
pub struct CardIds {
    pub card: SharedString,
    pub caret: SharedString,
    pub dispatch: SharedString,
    pub claim: SharedString,
    pub release: SharedString,
    pub badge: SharedString,
    pub blocked: SharedString,
    pub fly: SharedString,
}

/// Everything a card shows that a selection, the menu or a drag doesn't change. Built
/// when its task or its lane's view of it changes, shared by every update after that.
#[derive(Debug)]
pub struct CardContent {
    pub id: i64,
    pub priority: Priority,
    pub state: CardState,
    /// `#id`.
    pub id_label: SharedString,
    pub title: SharedString,
    /// The first `MAX_VISIBLE_TAGS` tags.
    pub tags: Box<[SharedString]>,
    /// How many more tags there are, and their chip ("+N more").
    pub more_tags: usize,
    pub more: Option<SharedString>,
    /// The blockers, and their pill ("blocked by #a, #b").
    pub blocked_by: Box<[i64]>,
    pub blocked: Option<SharedString>,
    /// The worktree this card was just injected into, and its line ("dispatched →
    /// @wt", while the card is still open).
    pub fly_in: Option<SharedString>,
    pub fly: Option<SharedString>,
    pub ids: CardIds,
    /// The natural widths (full, compact), measured on first use.
    widths: [Cell<Option<f32>>; 2],
}

impl CardContent {
    pub fn new(t: &TaskWithDeps, state: CardState, fly_in: Option<&str>) -> Self {
        let id = t.id;
        let blocked = t.is_blocked().then(|| {
            let ids: Vec<String> = t.blocked_by.iter().map(|b| format!("#{b}")).collect();
            SharedString::from(format!("blocked by {}", ids.join(", ")))
        });
        let has_blocked = blocked.is_some();
        let more_tags = t.tags.len().saturating_sub(MAX_VISIBLE_TAGS);
        let fly = fly_in
            .filter(|_| state.open)
            .map(|w| SharedString::from(format!("dispatched → @{w}")));
        // The one badge a card can carry besides `Dispatch ↵` and the blocked pill.
        let badge = if state.sent {
            ids::card_badge(id, "sent")
        } else if state.queued {
            ids::card_badge(id, "queued")
        } else if state.terminal {
            ids::card_badge(id, "done")
        } else {
            SharedString::default()
        };
        let when =
            |on: bool, f: fn(i64) -> SharedString| if on { f(id) } else { SharedString::default() };
        CardContent {
            id,
            priority: t.priority,
            state,
            id_label: format!("#{id}").into(),
            title: t.title.clone().into(),
            tags: t
                .tags
                .iter()
                .take(MAX_VISIBLE_TAGS)
                .map(|s| SharedString::from(s.clone()))
                .collect(),
            more_tags,
            more: (more_tags > 0).then(|| format!("+{more_tags} more").into()),
            blocked_by: t.blocked_by.clone().into(),
            blocked,
            fly_in: fly_in.map(|w| SharedString::from(w.to_string())),
            ids: CardIds {
                card: ids::card(id),
                caret: when(state.caret, ids::card_caret),
                dispatch: when(state.ready, ids::card_dispatch),
                claim: when(state.claim, ids::card_claim),
                release: when(state.release, ids::card_release),
                badge,
                blocked: if has_blocked {
                    ids::card_badge(id, "blocked")
                } else {
                    SharedString::default()
                },
                fly: if fly.is_some() {
                    ids::card_badge(id, "fly")
                } else {
                    SharedString::default()
                },
            },
            fly,
            widths: Default::default(),
        }
    }

    /// This content still shows `t` in `state` (compared without allocating): the
    /// recompute reuses it.
    pub fn matches(&self, t: &TaskWithDeps, state: CardState, fly_in: Option<&str>) -> bool {
        self.id == t.id
            && self.state == state
            && self.priority == t.priority
            && *self.title == *t.title
            && self.more_tags == t.tags.len().saturating_sub(MAX_VISIBLE_TAGS)
            && self.tags.iter().map(|s| &**s).eq(t
                .tags
                .iter()
                .take(MAX_VISIBLE_TAGS)
                .map(String::as_str))
            && *self.blocked_by == *t.blocked_by
            && self.fly_in.as_deref() == fly_in
    }

    /// The card's natural width (`w-fit`), full or compact, measured once.
    pub fn natural_width(&self, compact: bool, m: &dyn Measure) -> f32 {
        let cell = &self.widths[usize::from(compact)];
        if let Some(w) = cell.get() {
            return w;
        }
        let w = card_width(self, compact, m);
        cell.set(Some(w));
        w
    }
}

/// What changes as the user interacts: patched in place, never rebuilt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardFlags {
    pub selected: bool,
    /// This card is being dragged: it stays in place, faded.
    pub dragging: bool,
    /// Its "Dispatch to…" menu is open.
    pub menu_open: bool,
}

/// A card as a lane draws it: its shared content and its flags. Two are equal when they
/// share the content and the flags, so comparing a lane's cards is pointer compares.
#[derive(Clone, Debug)]
pub struct CardView {
    pub content: Rc<CardContent>,
    pub flags: CardFlags,
}

impl PartialEq for CardView {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.content, &other.content) && self.flags == other.flags
    }
}

impl Deref for CardView {
    type Target = CardContent;

    fn deref(&self) -> &CardContent {
        &self.content
    }
}

/// A lane's cards, shared between the store and the views that draw them.
pub type Cards = Rc<[CardView]>;

/// The same cards: the one slice, or the same cards in the same order.
pub fn same_cards(a: &Cards, b: &Cards) -> bool {
    Rc::ptr_eq(a, b) || **a == **b
}

/// The same contents in the same order, whatever their flags: what a lane's width
/// depends on.
pub fn same_contents(a: &Cards, b: &Cards) -> bool {
    Rc::ptr_eq(a, b)
        || (a.len() == b.len()
            && a.iter()
                .zip(b.iter())
                .all(|(x, y)| Rc::ptr_eq(&x.content, &y.content)))
}

// ── Width ────────────────────────────────────────────────────────────────────

/// What a text run measures: its width at a font size, in the UI or the mono font.
pub trait Measure {
    fn width(&self, text: &str, size: f32, mono: bool) -> f32;
}

/// Text widths from the window's text system (the bundled Inter and JetBrains Mono).
pub struct WindowMeasure<'a>(pub &'a Window);

impl Measure for WindowMeasure<'_> {
    fn width(&self, text: &str, size: f32, mono: bool) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let run = text_run(
            text.len(),
            if mono { MONO_FONT } else { UI_FONT },
            Hsla::default(),
        );
        let line = self.0.text_system().shape_line(
            SharedString::from(text.to_string()),
            px(size),
            &[run],
            None,
        );
        f32::from(line.width).ceil()
    }
}

fn text_run(len: usize, family: &'static str, color: Hsla) -> TextRun {
    TextRun {
        len,
        font: font(family),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// A pill's width: its text, 8 px padding a side, and a 1 px border when it has one.
fn pill_width(m: &dyn Measure, text: &str, size: f32, bordered: bool) -> f32 {
    m.width(text, size, false) + 16.0 + if bordered { 2.0 } else { 0.0 }
}

/// The type sizes of a full and a compact card.
struct Sizes {
    id: f32,
    badge: f32,
    title: f32,
    pad_x: f32,
}

fn sizes(compact: bool) -> Sizes {
    if compact {
        Sizes {
            id: 10.0,
            badge: 9.0,
            title: 11.0,
            pad_x: 8.0,
        }
    } else {
        Sizes {
            id: 11.0,
            badge: 10.0,
            title: 12.5,
            pad_x: 10.0,
        }
    }
}

/// The natural width of a card (`w-fit`): its widest line (the id and badges, the title
/// (a full card's stops at 200 px), the fly-in line, the single-line tag row, the
/// button), inset 8 px, plus the card's padding and border. A compact card stays within
/// 188–260 px.
pub fn card_width(c: &CardContent, compact: bool, m: &dyn Measure) -> f32 {
    const GAP: f32 = 8.0;
    let z = sizes(compact);
    let s = c.state;
    let mut head = m.width(&c.id_label, z.id, true);
    if s.reserved {
        head += GAP + 6.0;
    }
    if s.caret {
        head += GAP + CARET;
    }
    let mut badges: Vec<f32> = Vec::new();
    if s.ready {
        badges.push(pill_width(m, "Dispatch ↵", z.badge, true));
    }
    if s.sent {
        badges.push(pill_width(m, "sent ✓", z.badge, true));
    }
    if s.queued {
        badges.push(pill_width(m, "queued", z.badge, true));
    }
    if s.terminal {
        badges.push(m.width("✓", 13.0, false));
    }
    if let Some(b) = &c.blocked {
        badges.push(pill_width(m, b, z.badge, false));
    }
    if !badges.is_empty() {
        head += GAP + badges.iter().sum::<f32>() + GAP * (badges.len() - 1) as f32;
    }
    let title = m.width(&c.title, z.title, false);
    let title = if compact { title } else { title.min(200.0) };
    let fly = c.fly.as_ref().map_or(0.0, |l| m.width(l, 10.5, false));
    let chips = Chips::widths(c, z.badge, m);
    let tags = chips.iter().sum::<f32>() + CHIP_GAP * chips.len().saturating_sub(1) as f32;
    let button = if s.release {
        m.width("Release", 11.0, false) + 22.0
    } else if s.claim {
        m.width("Claim", 11.0, false) + 22.0
    } else {
        0.0
    };
    let content = [head, title, fly, tags, button]
        .into_iter()
        .fold(0.0f32, f32::max);
    // 8 px inset, the padding a side, 1 px border a side.
    let w = content + 8.0 + 2.0 * z.pad_x + 2.0;
    if compact {
        w.clamp(COMPACT_MIN, COMPACT_MAX)
    } else {
        w
    }
}

// ── Rendering ────────────────────────────────────────────────────────────────

/// `PRIORITY_BAR`: the priority's colour.
pub fn priority_color(p: Priority, b: &BoardColors) -> Hsla {
    b.priority[match p {
        Priority::Low => 0,
        Priority::Normal => 1,
        Priority::High => 2,
        Priority::Urgent => 3,
    }]
}

/// Something done to a card, by its id.
pub type CardHook = Rc<dyn Fn(i64, &mut App)>;
/// Something done to a card that needs the window (opening its menu).
pub type CardWindowHook = Rc<dyn Fn(i64, &mut Window, &mut App)>;
/// Pick a card up: GPUI's drag constructor, given the grab offset.
pub type DragHook = Rc<dyn Fn(i64, Point<Pixels>, &mut Window, &mut App) -> Entity<CardPreview>>;
/// The pointer entered (`true`) or left a card: the lane that draws it keeps track.
pub type HoverHook = Rc<dyn Fn(i64, bool, &mut App)>;

/// The open "Dispatch to…" menu and its card, shared by the board (which opens and
/// closes it) and the card that draws it. Not an entity, so a cached row reading it
/// isn't invalidated by every board update.
pub type MenuSlot = Rc<RefCell<Option<(i64, Entity<PopupMenu>)>>>;

/// What a card does when clicked, and what its buttons do.
pub struct CardHooks {
    pub select: CardHook,
    pub claim: CardHook,
    pub release: CardHook,
    /// Dispatch to the card's own row (the ready card's `Dispatch ↵`).
    pub dispatch: CardHook,
    /// The caret: open (or close) the card's menu.
    pub menu: CardWindowHook,
    pub drag: DragHook,
    pub menu_slot: MenuSlot,
    /// The board's cards region: the selected card is its active descendant while it has
    /// the keyboard.
    pub cards_focus: FocusHandle,
}

/// What a dragged card carries (GPUI's typed drag payload).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardDrag {
    pub id: i64,
}

/// The caret's size.
const CARET: f32 = 13.0;
/// The lifted copy's scale (`scale-[1.02]`), applied to its sizes: GPUI has no element
/// transform, so neither the scale nor the 1.5° tilt can be drawn as such.
pub const PREVIEW_SCALE: f32 = 1.02;

/// How a card is drawn this frame, besides its content and flags.
#[derive(Clone, Copy, Debug)]
pub struct CardLook {
    pub compact: bool,
    /// Stretch to the parent's height (a worktree row's cards).
    pub fill: bool,
    /// The card's opacity from its animations (the ready pulse, the fly-in fade).
    pub anim_opacity: f32,
    /// The pointer is over it: the caret and Release show.
    pub hovered: bool,
    /// A definite width (a compact card's natural width).
    pub width: Option<f32>,
    /// Its position in its lane (from 1) and the lane's size, for assistive technology.
    pub set: (usize, usize),
}

/// A card's visible primary action, what Enter does on it: Dispatch on a ready card (its
/// `Dispatch ↵`), else Claim where Claim shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Dispatch,
    Claim,
}

impl CardState {
    pub fn primary(&self) -> Option<Primary> {
        if self.ready {
            Some(Primary::Dispatch)
        } else if self.claim {
            Some(Primary::Claim)
        } else {
            None
        }
    }
}

/// What Enter does on a card for assistive technology (its state when Enter does nothing).
pub fn enter_hint(s: &CardState) -> Option<&'static str> {
    match s.primary() {
        Some(Primary::Dispatch) => Some("ready, Enter dispatches"),
        Some(Primary::Claim) => Some("Enter claims"),
        None if s.sent => Some("sent"),
        None if s.queued => Some("queued"),
        None => None,
    }
}

/// A small rounded pill.
fn pill(text: SharedString, size: f32, fg: Hsla, bg: Hsla, border: Option<Hsla>) -> Div {
    let d = div()
        .flex_none()
        .whitespace_nowrap()
        .rounded_full()
        .px(px(8.))
        .font_family(UI_FONT)
        .text_size(px(size))
        .line_height(px(size * 1.4))
        .text_color(fg)
        .bg(bg)
        .child(text);
    match border {
        Some(b) => d.border_1().border_color(b),
        None => d,
    }
}

/// A card button: it acts on click and stops the press from reaching the card.
fn card_button(
    id: SharedString,
    label: &'static str,
    accent: bool,
    b: &BoardColors,
    on: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .self_start()
        .rounded(px(RADIUS))
        .border_1()
        .px(px(10.))
        .py(px(4.))
        .text_size(px(11.))
        .line_height(px(14.))
        .cursor_pointer()
        .when(accent, |d| {
            d.border_color(b.accent)
                .bg(b.accent)
                .text_color(b.on_accent)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!accent, |d| {
            d.border_color(b.line).bg(b.bg3).text_color(b.tx1)
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _: &mut Window, cx| {
            cx.stop_propagation();
            on(cx);
        })
        .child(label)
}

/// The space a hidden Release button keeps, so a card doesn't change height on hover.
const BUTTON_HEIGHT: f32 = 24.0;

/// One card.
pub fn task_card(
    card: &CardView,
    look: CardLook,
    hooks: &CardHooks,
    hover: &HoverHook,
    b: &'static BoardColors,
    window: &Window,
) -> impl IntoElement {
    let c = &*card.content;
    let s = c.state;
    let f = card.flags;
    let id = c.id;
    let compact = look.compact;
    let z = sizes(compact);
    let pc = priority_color(c.priority, b);
    // The border: emphasized, reserved (dashed), selected (a ring), or plain. A selected
    // reserved card still shows it is selected (the ring sits outside).
    let border = if s.emphasized {
        b.card_emph
    } else if s.reserved {
        b.card_reserved
    } else if f.selected {
        b.card_selected
    } else {
        b.line
    };
    let ring = f.selected;

    // Left rail: a dashed accent line for a reserved card, the priority bar otherwise.
    let rail = div().absolute().left_0().top(px(10.)).bottom(px(10.));
    let rail = if s.reserved {
        rail.w(px(0.))
            .border_l_2()
            .border_dashed()
            .border_color(if s.emphasized {
                b.rail_emph
            } else {
                b.rail_reserved
            })
    } else {
        rail.w(px(3.)).rounded(px(2.)).bg(pc)
    };

    // The head: the id (the head's own text), the reserved dot, the caret, then the
    // badges from the right.
    let show_caret = s.caret && (look.hovered || f.selected || f.menu_open);
    let mut head = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .pl(px(8.))
        .font_family(MONO_FONT)
        .text_size(px(z.id))
        .text_color(b.tx3)
        .child(c.id_label.clone())
        .when(s.reserved, |d| {
            d.child(div().flex_none().size(px(6.)).rounded_full().bg(pc))
        })
        .when(show_caret, |d| d.child(caret(c, f, hooks, b)));
    // The first badge takes the free space before it (`ml-auto` on their group).
    let mut first = true;
    let mut at_right = move || std::mem::take(&mut first);
    if s.ready {
        let dispatch = hooks.dispatch.clone();
        head = head.child(test_text(
            div()
                .id(c.ids.dispatch.clone())
                .role(Role::Button)
                .aria_label("Dispatch ↵")
                .when(at_right(), |d| d.ml_auto())
                .flex_none()
                .rounded(px(RADIUS))
                .border_1()
                .border_color(b.accent)
                .bg(b.accent)
                .px(px(8.))
                .font_family(UI_FONT)
                .text_size(px(z.badge))
                .line_height(px(z.badge * 1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(b.on_accent)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    dispatch(id, cx);
                })
                .child("Dispatch ↵")
                .test_support(),
            || "Dispatch ↵".into(),
        ));
    }
    if s.sent || s.queued {
        let label = if s.sent { "sent ✓" } else { "queued" };
        head = head.child(test_text(
            pill(
                label.into(),
                z.badge,
                b.accent_text,
                b.accent_dim,
                Some(b.accent_pill_border),
            )
            .when(at_right(), |d| d.ml_auto())
            .id(c.ids.badge.clone())
            .test_support(),
            || label.into(),
        ));
    }
    if s.terminal {
        head = head.child(test_text(
            div()
                .id(c.ids.badge.clone())
                .when(at_right(), |d| d.ml_auto())
                .flex_none()
                .font_family(UI_FONT)
                .text_size(px(13.))
                .text_color(b.idle)
                .child("✓")
                .test_support(),
            || "✓".into(),
        ));
    }
    if let Some(text) = &c.blocked {
        head = head.child(test_text(
            pill(text.clone(), z.badge, b.urgent, b.blocked_bg, None)
                .when(at_right(), |d| d.ml_auto())
                .id(c.ids.blocked.clone())
                .test_support(),
            || text.clone(),
        ));
    }

    let title = div()
        .pl(px(8.))
        .mt(px(if compact { 4. } else { 6. }))
        .text_size(px(z.title))
        .line_height(px(if compact { 15. } else { 17. }))
        .text_color(if s.reserved { b.tx2 } else { b.tx1 })
        .when(compact, |d| d.line_clamp(2))
        .when(!compact, |d| d.max_w(px(200.)))
        .child(c.title.clone());

    let fly = c.fly.as_ref().map(|line| {
        test_text(
            div()
                .id(c.ids.fly.clone())
                .pl(px(8.))
                .mt(px(if compact { 4. } else { 6. }))
                .text_size(px(10.5))
                .text_color(b.accent_text)
                .child(line.clone())
                .test_support(),
            || line.clone(),
        )
    });

    let tags = (!c.tags.is_empty()).then(|| {
        let chips = Chips {
            content: card.content.clone(),
            size: z.badge,
            fill: look.fill,
            top: if compact { 6. } else { 8. },
            colors: b,
        };
        let more = c.more.clone();
        test_text(chips, move || more.unwrap_or_default())
    });

    let action_mt = px(if compact { 6. } else { 10. });
    let actions = if s.release {
        // Release on a reserved card shows on hover; hidden, its space is kept.
        if look.hovered {
            let release = hooks.release.clone();
            Some(
                test_text(
                    card_button(c.ids.release.clone(), "Release", false, b, move |cx| {
                        release(id, cx)
                    })
                    .ml(px(8.))
                    .mt(action_mt)
                    .test_support(),
                    || "Release".into(),
                )
                .into_any_element(),
            )
        } else {
            Some(
                div()
                    .flex_none()
                    .h(px(BUTTON_HEIGHT))
                    .mt(action_mt)
                    .into_any_element(),
            )
        }
    } else if s.claim {
        let claim = hooks.claim.clone();
        Some(
            test_text(
                card_button(c.ids.claim.clone(), "Claim", true, b, move |cx| {
                    claim(id, cx)
                })
                .ml(px(8.))
                .mt(action_mt)
                .test_support(),
                || "Claim".into(),
            )
            .into_any_element(),
        )
    } else {
        None
    };

    let select = hooks.select.clone();
    let hover = hover.clone();
    let opacity =
        look.anim_opacity * if s.terminal { 0.6 } else { 1.0 } * if f.dragging { 0.4 } else { 1.0 };
    // An option of its lane's list named by its title (a press selects it); React's card
    // is a clickable div, but GPUI has no plain-text fallback, so the card needs a node to
    // be read at all. The selected card is the cards region's active descendant while the
    // region has the keyboard (the board's root is an ancestor too, so the region's own
    // focus is checked).
    let active = f.selected && hooks.cards_focus.is_focused(window);
    div()
        .id(c.ids.card.clone())
        .role(Role::ListBoxOption)
        .aria_label(c.title.clone())
        .aria_selected(f.selected)
        .aria_position_in_set(look.set.0)
        .aria_size_of_set(look.set.1)
        .when_some(enter_hint(&s), |d, hint| d.aria_description(hint))
        .when(active, |d| d.aria_active_descendant())
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(border)
        .when(s.reserved, |d| d.border_dashed())
        .bg(b.bg2)
        .px(px(z.pad_x))
        .py(px(10.))
        .when_some(look.width, |d, w| d.w(px(w)))
        .when(look.fill, |d| d.h_full())
        .when(ring, |d| {
            d.shadow(vec![BoxShadow {
                color: b.card_ring,
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(1.),
                inset: false,
            }])
        })
        .cursor(if s.terminal {
            gpui_kit::CursorStyle::Arrow
        } else {
            gpui_kit::CursorStyle::PointingHand
        })
        .on_click(move |_, _, cx| select(id, cx))
        .on_hover(move |on, _, cx| hover(id, *on, cx))
        .when(s.caret, |d| {
            // Past GPUI's drag threshold the press becomes a drag, and the click (the
            // selection) never fires.
            let drag = hooks.drag.clone();
            d.on_drag(CardDrag { id }, move |c, offset, window, cx| {
                drag(c.id, offset, window, cx)
            })
        })
        .when(opacity < 1.0, |d| d.opacity(opacity))
        .child(rail)
        .child(head)
        .child(title)
        .children(fly)
        .children(tags)
        .children(actions)
        .test_support()
}

/// A lane's chip while a card is dragged (`DecisionChip`): what a drop there does.
pub fn decision_chip(id: SharedString, d: Decision, b: &BoardColors) -> impl IntoElement {
    let clear = gpui_kit::transparent_black();
    let (fg, bg, border) = match d {
        Decision::Dispatch => (b.accent_text, b.chip_dispatch_bg, clear),
        Decision::Queue => (b.chip_queue_fg, clear, b.chip_queue_border),
        Decision::Release => (b.tx2, clear, b.line),
        Decision::Invalid => (b.tx3, clear, b.line),
    };
    let label = d.chip_label();
    test_text(
        div()
            .id(id)
            .flex_none()
            .whitespace_nowrap()
            .rounded_full()
            .border_1()
            .border_color(border)
            .bg(bg)
            .px(px(6.))
            .text_size(px(9.5))
            .line_height(px(13.))
            .text_color(fg)
            .child(label)
            .test_support(),
        || label.into(),
    )
}

/// How a lane body is drawn for its live decision (`decisionClasses`): its border
/// colour and whether it is dashed, its fill, and its opacity.
pub struct DecisionLook {
    pub border: Hsla,
    pub dashed: bool,
    pub fill: Hsla,
    pub opacity: f32,
}

pub fn decision_look(d: Decision, over: bool, b: &BoardColors) -> DecisionLook {
    let s = decision_style(Some(d), over);
    let clear = gpui_kit::transparent_black();
    DecisionLook {
        border: match s.border {
            // `color-mix(accent a%, transparent)` only fades the accent.
            DecisionBorder::Accent(a) => b.accent.opacity(a),
            DecisionBorder::None => clear,
            DecisionBorder::Line => b.line,
        },
        dashed: s.dashed,
        fill: match s.fill {
            DecisionFill::None => clear,
            DecisionFill::AccentStrong => b.drop_strong,
            DecisionFill::AccentDim => b.accent_dim,
            DecisionFill::Raised => b.bg2,
        },
        opacity: s.opacity,
    }
}

/// The caret that opens the card's "Dispatch to…" menu, and the menu while it is open,
/// anchored under it (right-aligned, 4 px below). A press on it neither selects the card
/// nor starts a drag.
fn caret(c: &CardContent, f: CardFlags, hooks: &CardHooks, b: &BoardColors) -> impl IntoElement {
    let id = c.id;
    let menu = hooks.menu.clone();
    let button = div()
        .id(c.ids.caret.clone())
        .role(Role::Button)
        .aria_label("Dispatch to…")
        .aria_expanded(f.menu_open)
        .flex()
        .flex_none()
        .items_center()
        .size(px(CARET))
        .rounded(px(3.))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            menu(id, window, cx);
        })
        .child(
            svg()
                .path(icon("chevron-down"))
                .size(px(CARET))
                .text_color(if f.menu_open { b.tx1 } else { b.tx3 }),
        )
        .test_support();
    let popup = f
        .menu_open
        .then(|| {
            hooks
                .menu_slot
                .borrow()
                .as_ref()
                .filter(|(card, _)| *card == id)
                .map(|(_, menu)| menu.clone())
        })
        .flatten();
    match popup {
        None => button.into_any_element(),
        Some(menu) => div()
            .relative()
            .flex_none()
            .child(button)
            .child(
                div().absolute().top(px(CARET + 4.)).right_0().child(
                    deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.))
                            .child(menu),
                    )
                    .with_priority(1),
                ),
            )
            .into_any_element(),
    }
}

// ── Tag chips ────────────────────────────────────────────────────────────────

/// The gap between two chips.
const CHIP_GAP: f32 = 6.0;
/// A chip's padding a side, and its border.
const CHIP_PAD: f32 = 8.0;
const CHIP_BORDER: f32 = 1.0;
/// The row's inset from the card's edge.
const CHIP_INSET: f32 = 8.0;
/// The gap above the row when it sits at the bottom of a filled card.
const CHIP_FILL_GAP: f32 = 6.0;

/// A card's tags (and "+N more") as one element: a single layout node whose chips are
/// painted as rounded quads and shaped lines, rather than a row div with a div and a
/// text element per chip.
pub struct Chips {
    content: Rc<CardContent>,
    size: f32,
    /// At the bottom of a filled card (`mt-auto`), or below the title.
    fill: bool,
    top: f32,
    colors: &'static BoardColors,
}

impl Chips {
    /// Each chip's text, with whether it is the muted "+N more".
    fn items(c: &CardContent) -> impl Iterator<Item = (&SharedString, bool)> {
        c.tags
            .iter()
            .map(|t| (t, false))
            .chain(c.more.iter().map(|m| (m, true)))
    }

    /// Each chip's width: its text, its padding and its border.
    pub fn widths(c: &CardContent, size: f32, m: &dyn Measure) -> Vec<f32> {
        Chips::items(c)
            .map(|(t, _)| m.width(t, size, false) + 2.0 * (CHIP_PAD + CHIP_BORDER))
            .collect()
    }

    fn line_height(&self) -> f32 {
        self.size * 1.4
    }
}

impl Element for Chips {
    type RequestLayoutState = Vec<ShapedLine>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Vec<ShapedLine>) {
        let b = self.colors;
        let lines: Vec<ShapedLine> = Chips::items(&self.content)
            .map(|(text, muted)| {
                let run = text_run(text.len(), UI_FONT, if muted { b.tx3 } else { b.tx2 });
                window
                    .text_system()
                    .shape_line(text.clone(), px(self.size), &[run], None)
            })
            .collect();
        let width = lines
            .iter()
            .map(|l| f32::from(l.width) + 2.0 * (CHIP_PAD + CHIP_BORDER))
            .sum::<f32>()
            + CHIP_GAP * lines.len().saturating_sub(1) as f32;
        let height = self.line_height() + 2.0 * CHIP_BORDER;
        let refinement = StyleRefinement::default()
            .flex_none()
            .w(px(CHIP_INSET + width))
            .h(px(height + if self.fill { CHIP_FILL_GAP } else { 0.0 }));
        let refinement = if self.fill {
            refinement.mt_auto()
        } else {
            refinement.mt(px(self.top))
        };
        let mut style = Style::default();
        style.refine(&refinement);
        (window.request_layout(style, [], cx), lines)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: gpui_kit::Bounds<Pixels>,
        _: &mut Vec<ShapedLine>,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: gpui_kit::Bounds<Pixels>,
        lines: &mut Vec<ShapedLine>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let b = self.colors;
        let line_h = self.line_height();
        let h = line_h + 2.0 * CHIP_BORDER;
        let mut x = f32::from(bounds.origin.x) + CHIP_INSET;
        let y = f32::from(bounds.origin.y) + if self.fill { CHIP_FILL_GAP } else { 0.0 };
        for line in lines.iter() {
            let w = f32::from(line.width) + 2.0 * (CHIP_PAD + CHIP_BORDER);
            let chip = gpui_kit::Bounds::new(point(px(x), px(y)), gpui_kit::size(px(w), px(h)));
            window.paint_quad(quad(
                chip,
                px(h / 2.0),
                b.bg3,
                px(CHIP_BORDER),
                b.line,
                BorderStyle::Solid,
            ));
            let origin = point(px(x + CHIP_PAD + CHIP_BORDER), px(y + CHIP_BORDER));
            let _ = line.paint(origin, px(line_h), TextAlign::Left, None, window, cx);
            x += w + CHIP_GAP;
        }
    }
}

// ── The lifted copy ──────────────────────────────────────────────────────────

/// The lifted copy of a dragged card (React's `DragOverlay`): its id and title on a
/// raised card, ringed in the accent. It draws at the pointer less the grab offset, so
/// its top-left starts on the card's. The original's size isn't known to GPUI's drag
/// constructor, so the copy takes its content's width within a compact card's range.
pub struct CardPreview {
    pub id_label: SharedString,
    pub title: SharedString,
}

impl CardPreview {
    pub fn new(id: i64, title: SharedString) -> Self {
        CardPreview {
            id_label: format!("#{id}").into(),
            title,
        }
    }
}

impl Render for CardPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let b = &crate::theme::RailTheme::of(cx).derived().board;
        let s = PREVIEW_SCALE;
        let label = (self.id_label.clone(), self.title.clone());
        test_text(
            div()
                .id(ids::CARD_DRAG_PREVIEW)
                .flex()
                .flex_col()
                .min_w(px(COMPACT_MIN * s))
                .max_w(px(COMPACT_MAX * s))
                .rounded(px(RADIUS * s))
                .border_1()
                .border_color(b.preview_ring)
                .bg(b.bg2)
                .px(px(10. * s))
                .py(px(10. * s))
                .font_family(UI_FONT)
                .shadow(vec![
                    BoxShadow {
                        color: b.preview_lift,
                        offset: point(px(0.), px(8.)),
                        blur_radius: px(24.),
                        spread_radius: px(0.),
                        inset: false,
                    },
                    BoxShadow {
                        color: b.preview_ring,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.),
                        inset: false,
                    },
                ])
                .cursor_grabbing()
                .child(
                    div()
                        .pl(px(8. * s))
                        .font_family(MONO_FONT)
                        .text_size(px(11. * s))
                        .text_color(b.tx3)
                        .child(self.id_label.clone()),
                )
                .child(
                    div()
                        .pl(px(8. * s))
                        .mt(px(6. * s))
                        .max_w(px(200. * s))
                        .text_size(px(12.5 * s))
                        .line_height(px(17. * s))
                        .text_color(b.tx1)
                        .child(self.title.clone()),
                )
                .test_support(),
            move || format!("{} {}", label.0, label.1).into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::tasks::Task;

    fn task(id: i64, status: TaskStatus, assigned: Option<&str>) -> TaskWithDeps {
        let mut t = Task::new(id, "t", status);
        t.assigned_to = assigned.map(str::to_string);
        TaskWithDeps::new(t)
    }

    fn ctx(lane: &str, worktree: bool) -> CardContext<'_> {
        CardContext {
            lane_key: lane,
            worktree_lane: worktree,
            fly_in: None,
            actor: true,
        }
    }

    fn content(t: &TaskWithDeps, c: &CardContext, deco: CardDecorators) -> CardContent {
        CardContent::new(t, card_state(t, c, deco), fly_for(t, c))
    }

    const FRONT: CardDecorators = CardDecorators {
        is_front_reserved: true,
        already_dispatched: false,
    };
    const SENT: CardDecorators = CardDecorators {
        is_front_reserved: true,
        already_dispatched: true,
    };
    const NONE: CardDecorators = CardDecorators {
        is_front_reserved: false,
        already_dispatched: false,
    };

    #[test]
    fn a_terminal_card_has_no_caret_and_no_drag() {
        let done = card_state(&task(3, TaskStatus::Done, None), &ctx("done", false), NONE);
        assert!(!done.caret && done.terminal);
        let open = card_state(&task(1, TaskStatus::Open, None), &ctx("open", false), NONE);
        assert!(open.caret);
    }

    #[test]
    fn a_reserved_card_is_ready_sent_or_queued() {
        let t = task(1, TaskStatus::Open, Some("alpha"));
        let ready = card_state(&t, &ctx("alpha", true), FRONT);
        assert!(ready.reserved && ready.ready && ready.emphasized && !ready.queued);
        assert!(
            ready.release && !ready.claim,
            "reserved cards offer Release only"
        );
        let sent = card_state(&t, &ctx("alpha", true), SENT);
        assert!(sent.sent && sent.emphasized && !sent.ready && !sent.queued);
        let queued = card_state(&t, &ctx("alpha", true), NONE);
        assert!(queued.queued && !queued.emphasized);
    }

    #[test]
    fn only_a_worktree_lane_reserves_its_own_cards() {
        let t = task(1, TaskStatus::Open, Some("alpha"));
        assert!(!card_state(&t, &ctx("bravo", true), FRONT).reserved);
        assert!(!card_state(&t, &ctx("open", false), FRONT).reserved);
        let active = task(2, TaskStatus::Active, Some("alpha"));
        let m = card_state(&active, &ctx("alpha", true), NONE);
        assert!(!m.reserved && !m.release && !m.claim);
    }

    #[test]
    fn claim_needs_an_open_unblocked_card_and_an_actor() {
        let t = task(1, TaskStatus::Open, None);
        assert!(card_state(&t, &ctx("open", false), NONE).claim);
        let mut no_actor = ctx("open", false);
        no_actor.actor = false;
        assert!(!card_state(&t, &no_actor, NONE).claim);
        let mut blocked = t.clone();
        blocked.blocked_by = vec![18, 4];
        let c = content(&blocked, &ctx("open", false), NONE);
        assert!(!c.state.claim);
        assert_eq!(c.blocked.as_deref(), Some("blocked by #18, #4"));
    }

    #[test]
    fn terminal_cards_and_the_tag_overflow() {
        let mut t = task(9, TaskStatus::Cancelled, None);
        t.task.tags = ["a", "b", "c", "d", "e"].map(String::from).to_vec();
        let c = content(&t, &ctx("done", false), NONE);
        assert!(c.state.terminal && !c.state.claim);
        assert_eq!(&*c.tags, ["a", "b", "c"].map(SharedString::from));
        assert_eq!(c.more.as_deref(), Some("+2 more"));
        t.task.tags.truncate(3);
        assert_eq!(content(&t, &ctx("done", false), NONE).more, None);
    }

    #[test]
    fn the_fly_in_line_shows_while_the_card_is_open() {
        let fly = FlyIn {
            id: 1,
            worktree: "alpha".into(),
        };
        let mut c = ctx("alpha", true);
        c.fly_in = Some(&fly);
        let t = task(1, TaskStatus::Open, Some("alpha"));
        let m = content(&t, &c, SENT);
        assert_eq!(m.fly.as_deref(), Some("dispatched → @alpha"));
        assert_eq!(&*m.ids.fly, "card-fly:1");
        let other = task(2, TaskStatus::Open, Some("alpha"));
        assert_eq!(content(&other, &c, NONE).fly_in, None);
        let active = task(1, TaskStatus::Active, Some("alpha"));
        assert_eq!(content(&active, &c, NONE).fly, None);
    }

    #[test]
    fn only_the_ids_a_card_uses_are_made() {
        let t = task(4, TaskStatus::Open, Some("alpha"));
        let c = content(&t, &ctx("alpha", true), FRONT);
        assert_eq!(&*c.ids.card, "card:4");
        assert_eq!(&*c.ids.dispatch, "card-dispatch:4");
        assert_eq!(&*c.ids.release, "card-release:4");
        assert!(c.ids.claim.is_empty() && c.ids.badge.is_empty());
        let q = content(&t, &ctx("alpha", true), NONE);
        assert_eq!(&*q.ids.badge, "card-queued:4");
    }

    #[test]
    fn content_matches_its_task_until_something_it_shows_changes() {
        let mut t = task(5, TaskStatus::Open, None);
        t.task.tags = vec!["ui".into()];
        let c = ctx("open", false);
        let state = card_state(&t, &c, NONE);
        let made = CardContent::new(&t, state, None);
        assert!(made.matches(&t, state, None));
        // A field the card doesn't show changes nothing.
        let mut quiet = t.clone();
        quiet.task.description = "more words".into();
        assert!(made.matches(&quiet, state, None));
        let mut renamed = t.clone();
        renamed.task.title = "other".into();
        assert!(!made.matches(&renamed, state, None));
        let mut tagged = t.clone();
        tagged.task.tags.push("bug".into());
        assert!(!made.matches(&tagged, state, None));
        let mut blocked = t.clone();
        blocked.blocked_by = vec![1];
        assert!(!made.matches(&blocked, state, None));
        let mut urgent = t.clone();
        urgent.task.priority = Priority::Urgent;
        assert!(!made.matches(&urgent, state, None));
        assert!(!made.matches(&t, CardState::default(), None));
        assert!(!made.matches(&t, state, Some("alpha")));
    }

    #[test]
    fn card_views_compare_by_content_and_flags() {
        let t = task(1, TaskStatus::Open, None);
        let c = Rc::new(content(&t, &ctx("open", false), NONE));
        let a = CardView {
            content: c.clone(),
            flags: CardFlags::default(),
        };
        let mut b = a.clone();
        assert_eq!(a, b);
        b.flags.selected = true;
        assert_ne!(a, b);
        let other = CardView {
            content: Rc::new(content(&t, &ctx("open", false), NONE)),
            flags: CardFlags::default(),
        };
        assert_ne!(a, other, "an equal content built again is another content");
        let (x, y): (Cards, Cards) = (vec![a.clone()].into(), vec![b.clone()].into());
        assert!(!same_cards(&x, &y));
        assert!(same_contents(&x, &y), "the flags don't count for the width");
        assert!(same_cards(&x, &x.clone()));
    }

    /// 6 px a character, whatever the font.
    struct Fixed;

    impl Measure for Fixed {
        fn width(&self, text: &str, _: f32, _: bool) -> f32 {
            text.chars().count() as f32 * 6.0
        }
    }

    /// Counts what it measures.
    struct Counting(Cell<usize>);

    impl Measure for Counting {
        fn width(&self, text: &str, _: f32, _: bool) -> f32 {
            self.0.set(self.0.get() + 1);
            text.len() as f32
        }
    }

    #[test]
    fn a_cards_width_is_its_widest_line() {
        let mut t = task(19, TaskStatus::Open, None);
        t.task.title = "x".repeat(5);
        let c = |t: &TaskWithDeps| content(t, &ctx("open", false), NONE);
        // The Claim button (5 × 6 + 22 = 52) is the widest line.
        assert_eq!(card_width(&c(&t), false, &Fixed), 52.0 + 30.0);
        // A long title stops at its 200 px cap.
        t.task.title = "x".repeat(100);
        assert_eq!(card_width(&c(&t), false, &Fixed), 200.0 + 30.0);
        // Four tags: three chips and "+1 more", on one line.
        t.task.title = "x".into();
        t.task.tags = ["ui", "input", "polish", "a11y"].map(String::from).to_vec();
        let chips = [2, 5, 6, 7]
            .map(|n| n as f32 * 6.0 + 18.0)
            .iter()
            .sum::<f32>()
            + 18.0;
        assert_eq!(card_width(&c(&t), false, &Fixed), chips + 30.0);
    }

    #[test]
    fn a_compact_cards_width_stays_in_its_range_and_is_measured_once() {
        let mut t = task(19, TaskStatus::Open, Some("alpha"));
        t.task.title = "x".repeat(5);
        let c = content(&t, &ctx("alpha", true), NONE);
        assert_eq!(card_width(&c, true, &Fixed), COMPACT_MIN);
        t.task.title = "x".repeat(100);
        let c = content(&t, &ctx("alpha", true), NONE);
        assert_eq!(card_width(&c, true, &Fixed), COMPACT_MAX, "the title wraps");
        let m = Counting(Cell::new(0));
        let w = c.natural_width(true, &m);
        let n = m.0.get();
        assert!(n > 0);
        assert_eq!(c.natural_width(true, &m), w);
        assert_eq!(m.0.get(), n, "cached");
        c.natural_width(false, &m);
        assert!(m.0.get() > n, "the full width is its own");
    }

    #[test]
    fn priorities_follow_the_css_tokens() {
        use crate::theme::RailTheme;
        let dark = RailTheme::dark().derived().board;
        let light = RailTheme::light().derived().board;
        assert_eq!(priority_color(Priority::Urgent, &dark), dark.urgent);
        assert_eq!(priority_color(Priority::High, &dark), dark.priority[2]);
        assert_eq!(
            priority_color(Priority::Low, &light),
            priority_color(Priority::Low, &dark)
        );
        assert_ne!(
            priority_color(Priority::Normal, &light),
            priority_color(Priority::Normal, &dark)
        );
    }
}
