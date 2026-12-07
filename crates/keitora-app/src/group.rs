//! One project group (`ProjectGroup.tsx` + `Lane.tsx`): the hue card with its header
//! (monogram tile, name, health glyph, needs-input ring, driven count, work dot, live
//! count, subtitle, collapsed dot strip) and, while open, its lanes.
//!
//! Each group is its own entity, drawn by the rail as a cached view at the height the
//! model's `group_height` gives, so every row here has a fixed height that matches
//! `RailMetrics`. Only a notified group re-renders, and a render reads what it can from
//! the view's `Cache` (brought up to date when the props arrive): the palette, the
//! header view, and every id and label as a `SharedString`. New props keep the group's
//! ids and every lane whose labels read nothing that changed.
//!
//! Interactions go to the rail (`RailView`) through a weak handle: the header toggles
//! the group and carries the project menu (right-click, or the ⋯ hover button, whose
//! popup this view owns so focus can return to the button), and a lane selects on click
//! and carries the worktree menu. Both menus are built from the store when they open.
//! The needs-input block, the header's needs-input ring and the work dots pulse
//! (`motion`), unless motion is reduced; their static glow is the reduced-motion look.
//! A pulsing element is a stack of SVG sprites (`assets::pulse`: the glow under the
//! shape) that GPUI animates in the scene, so a pulse never re-renders its group.
//!
//! The header is also the drag handle for reordering groups: GPUI's `on_drag` lifts a
//! `DragPreview` (a one-row copy of the header) once the pointer moves past its
//! threshold, and the rail tracks it from there. While dragged, the group stays in
//! place, dimmed.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use crate::a11y::labels;
use crate::board::lane_state::{block_animates, DotState};
use crate::rail::activity::{
    format_actions, format_eta, stage_chip_text, stage_chip_tone, StageTone,
};
use crate::rail::drive_badge::{drive_tag, DriveKind, DriveTag, DriveTagStyle};
use crate::rail::group_view::{
    group_aria_label, header_view, lane_hint_badges, HeaderView, WorkDot,
};
use crate::rail::groups::{GroupModel, LaneModel};
use crate::rail::layout::{header_height, lane_height, lane_rows, RailMetrics};
use crate::rail::menus::ProjectMenuItem;
use crate::rail::titles::{
    ago_title, driven_title, lane_name_title, live_count_title, stage_title, work_title,
    TERMINATED_LABEL, WAITING_LABEL,
};
use crate::settings::health_rows::{GlyphTone, GlyphView};
use crate::theme::color::{Rgba, TRANSPARENT};
use crate::theme::project_hue::project_monogram;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    anchored, deferred, div, linear_color_stop, linear_gradient, point, px, relative, svg,
    AnyElement, App, Background, BoxShadow, Context, DismissEvent, Div, ElementId, Entity,
    FocusHandle, Focusable, FontWeight, Hsla, IntoElement, MouseButton, Render, Role, SharedString,
    Stateful, Subscription, Svg, TestSupportExt, TimedTransformation, Transformation, WeakEntity,
    Window,
};
use keitora_surfaces::{BuildProgress, BuildState, CliKind, WorkflowState, WorktreeStatus};
use keitora_terminal::themes::ThemeKey;

use crate::a11y;
use crate::assets::pulse::{self, Glow};
use crate::assets::{icon, MONO_FONT};
use crate::counters;
use crate::drag::GroupDrag;
use crate::ids;
use crate::marquee::{self, HeldMarquee, MarqueeClock};
use crate::menu::{fill, OnPick};
use crate::model::AppModel;
use crate::motion::{
    self, block_pulses, sprite_motion, PulseClock, BLOCK_GLOW, BLOCK_SHAPE, WORK_DOT,
};
use crate::rail::{
    KeyReorder, ReorderCancel, ReorderDown, ReorderDrop, ReorderPickUp, ReorderUp, REORDER_CONTEXT,
};
use crate::rail::{OpenTarget, OpenedMenu, RailView};
use crate::store::{rail_metrics, GroupProps};
use crate::theme::{hsla, Derived, ProjectPalette, RailTheme};
use keitora_surfaces::WorktreeStatus as LaneStatus;

/// `--radius-chip`.
const RADIUS: f32 = 8.0;
/// A lane status block's width (`.wt-block`).
const BLOCK_W: f32 = 14.0;

/// A fractional border width on every side; the style methods only go in whole pixels.
fn border_px<E: Styled>(mut d: E, w: f32) -> E {
    let b = &mut d.style().border_widths;
    for side in [&mut b.top, &mut b.right, &mut b.bottom, &mut b.left] {
        *side = Some(px(w).into());
    }
    d
}

fn glow(color: Rgba, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(color),
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

/// An inset edge on the left (`box-shadow: inset Npx 0 0 color`).
fn inset_left(color: Rgba, width: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(color),
        offset: point(px(width), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// An inset hairline ring (`box-shadow: inset 0 0 0 Npx color`).
fn inset_ring(color: Rgba, width: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(color),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset: true,
    }
}

/// A block / dot state's colour (`.wt-block.*`, `.rail-dot.*`).
pub fn state_color(t: &RailTheme, s: DotState) -> Rgba {
    match s {
        DotState::Idle => t.idle,
        DotState::Busy => t.busy,
        DotState::Waiting | DotState::Brokered => t.waiting,
        DotState::Offline | DotState::Terminated => t.offline,
        DotState::Working => t.accent2,
    }
}

/// The text shown for a lane whose path is not a usable worktree (`STATUS_LABEL`).
pub use crate::rail::titles::status_label;

/// A provider's glyph asset.
pub fn provider_glyph(cli: CliKind) -> SharedString {
    format!("keitora/{}.svg", cli.as_str()).into()
}

/// The group header's hover group (its action buttons show while it is hovered).
const HEAD_GROUP: &str = "rail-group-head";
/// A lane row's hover group (its card lifts while it is hovered).
const LANE_GROUP: &str = "rail-lane";
/// The header and lane action buttons (`.rail-group-act`, `.lane-diff-btn`).
const ACT_SIZE: f32 = 22.0;

/// The way back to the rail (its UI) and the App model (its actions) from a group's
/// handlers.
#[derive(Clone)]
struct Hooks {
    rail: WeakEntity<RailView>,
    model: WeakEntity<AppModel>,
}

impl Hooks {
    fn run(&self, cx: &mut App, f: impl FnOnce(&mut RailView, &mut Context<RailView>)) {
        let _ = self.rail.update(cx, f);
    }

    /// A click handler that runs `f` on the App model and stops the click there.
    fn act(
        &self,
        f: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let model = self.model.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            let _ = model.update(cx, &f);
        }
    }

    /// A click handler that runs `f` on the rail and stops the click there, so a button
    /// inside a lane or header does not also select or toggle.
    fn click(
        &self,
        f: impl Fn(&mut RailView, &mut Context<RailView>) + 'static,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        let h = self.clone();
        move |_, _, cx| {
            cx.stop_propagation();
            h.run(cx, &f);
        }
    }

    fn project_pick(&self, key: &str) -> OnPick<ProjectMenuItem> {
        let (h, key) = (self.clone(), key.to_string());
        Rc::new(move |item, _, cx| h.run(cx, |r, cx| r.pick_project_item(&key, item, cx)))
    }

    /// The project menu as it is now, recorded on the rail.
    fn project_menu(&self, menu: PopupMenu, key: &str, cx: &mut App) -> PopupMenu {
        let Some(rail) = self.rail.upgrade() else {
            return menu;
        };
        let Some(rows) = self
            .model
            .upgrade()
            .and_then(|m| m.read(cx).store().project_menu(key))
        else {
            return menu;
        };
        let opened = OpenedMenu::Project {
            key: key.to_string(),
            rows: rows.clone(),
        };
        rail.update(cx, |r, cx| r.menu_opened(opened, cx));
        fill(menu, &rows, self.project_pick(key))
    }

    /// The worktree menu for a lane as it is now, recorded on the rail.
    fn worktree_menu(&self, menu: PopupMenu, key: &str, name: &str, cx: &mut App) -> PopupMenu {
        let Some(rail) = self.rail.upgrade() else {
            return menu;
        };
        let Some(rows) = self
            .model
            .upgrade()
            .and_then(|m| m.read(cx).store().worktree_menu(key, name))
        else {
            return menu;
        };
        let opened = OpenedMenu::Worktree {
            key: key.to_string(),
            name: name.to_string(),
            rows: rows.clone(),
        };
        rail.update(cx, |r, cx| r.menu_opened(opened, cx));
        let (h, key, name) = (self.clone(), key.to_string(), name.to_string());
        let on_pick: OnPick<_> =
            Rc::new(move |item, _, cx| h.run(cx, |r, cx| r.pick_lane_item(&key, &name, item, cx)));
        fill(menu, &rows, on_pick)
    }
}

/// A group's element ids.
struct GroupIds {
    card: SharedString,
    /// The lane list (`role="group"` in React).
    body: SharedString,
    head: SharedString,
    toggle: SharedString,
    grip: SharedString,
    add: SharedString,
    more: SharedString,
    /// The header's needs-input ring: static, and as pulse sprites.
    ring: SharedString,
    ring_pulse: SharedString,
    /// The header's work dot: static, and as pulse sprites.
    dot: SharedString,
    dot_pulse: SharedString,
    /// The hover targets carrying the header's tooltips.
    tips: HeadTips,
}

/// The ids of the header's elements that carry React's titles.
struct HeadTips {
    name: SharedString,
    wait: SharedString,
    driven: SharedString,
    work: SharedString,
    count: SharedString,
    path: SharedString,
    ago: SharedString,
}

/// One lane's ids and labels.
#[cfg_attr(test, derive(Debug, PartialEq))]
struct LaneLabels {
    name: SharedString,
    /// `#12`, the task's number.
    task_id: Option<SharedString>,
    task_title: Option<SharedString>,
    /// `⎇ branch`.
    branch: Option<SharedString>,
    /// The stage chip's text, upper-cased.
    stage: Option<SharedString>,
    /// Its Ctrl-held jump number (the active group, while Ctrl is held).
    hint: Option<usize>,
    row: SharedString,
    body: SharedString,
    folder: SharedString,
    shell: SharedString,
    diff: SharedString,
    health: SharedString,
    hint_id: SharedString,
    /// The lane buttons' accessible names (`Lane.tsx`).
    folder_name: SharedString,
    shell_name: SharedString,
    diff_name: SharedString,
    /// The status block: static, and as pulse sprites.
    block: SharedString,
    block_pulse: SharedString,
    /// The work dot: static, and as pulse sprites.
    dot: SharedString,
    dot_pulse: SharedString,
    /// The hover targets carrying the lane's titles: its name, status block, work dot,
    /// drive chip and stage chip.
    name_tip: SharedString,
    status_tip: SharedString,
    work_tip: SharedString,
    drive_tip: SharedString,
    stage_tip: SharedString,
    /// The stage chip's title, when it has one.
    stage_title: Option<SharedString>,
}

impl LaneLabels {
    /// Whether labels built from `a` are the ones `b` needs (with the same hint): the
    /// name, task and activity branch and workflow are everything `new` reads.
    fn same_source(a: &LaneModel, b: &LaneModel) -> bool {
        fn read(l: &LaneModel) -> Option<(&Option<String>, &Option<WorkflowState>)> {
            l.activity.as_ref().map(|x| (&x.branch, &x.workflow))
        }
        a.name == b.name && a.task == b.task && read(a) == read(b)
    }

    fn new(key: &str, l: &LaneModel, hint: Option<usize>) -> Self {
        let n = l.name.as_str();
        let act = l.activity.as_ref();
        LaneLabels {
            name: l.name.clone().into(),
            task_id: l.task.as_ref().map(|t| format!("#{}", t.id).into()),
            task_title: l.task.as_ref().map(|t| t.title.clone().into()),
            branch: act
                .and_then(|a| a.branch.as_ref())
                .map(|b| format!("⎇ {b}").into()),
            stage: act
                .and_then(|a| a.workflow.as_ref())
                .map(|w| stage_chip_text(w).to_uppercase().into()),
            hint,
            row: ids::lane(key, n),
            body: ids::lane_row(key, n),
            folder: ids::lane_folder(key, n),
            shell: ids::lane_shell(key, n),
            diff: ids::lane_diff(key, n),
            health: ids::lane_health(key, n),
            hint_id: ids::lane_hint(key, n),
            folder_name: labels::lane_folder(n).into(),
            shell_name: labels::lane_shell(n).into(),
            diff_name: labels::lane_diff(n).into(),
            block: ids::lane_block(key, n),
            block_pulse: ids::pulse_block(key, n),
            dot: ids::lane_dot(key, n),
            dot_pulse: ids::pulse_lane_dot(key, n),
            name_tip: ids::lane_name(key, n),
            status_tip: ids::lane_status(key, n),
            work_tip: ids::lane_work(key, n),
            drive_tip: ids::lane_drive(key, n),
            stage_tip: ids::lane_stage(key, n),
            stage_title: act
                .and_then(|a| a.workflow.as_ref())
                .and_then(stage_title)
                .map(Into::into),
        }
    }
}

/// What a group view derives from its props, kept between renders: rebuilt when new
/// props arrive (and the palette again if the theme mode changes).
struct Cache {
    /// The look the palette was mixed for.
    theme: ThemeKey,
    pal: ProjectPalette,
    head: HeaderView,
    key: SharedString,
    monogram: SharedString,
    path: SharedString,
    ago: Option<SharedString>,
    ids: GroupIds,
    lanes: Vec<LaneLabels>,
    names: GroupNames,
}

/// The header's and the lane list's accessible names (`ProjectGroup.tsx`).
#[cfg_attr(test, derive(Debug, PartialEq))]
struct GroupNames {
    /// The project and its counts (`groupAriaLabel`); re-derived with the stats.
    toggle: SharedString,
    reorder: SharedString,
    add: SharedString,
    more: SharedString,
    body: SharedString,
}

impl GroupNames {
    fn new(g: &GroupModel) -> Self {
        let k = g.key.as_str();
        GroupNames {
            toggle: group_aria_label(k, &g.summary_stats).into(),
            reorder: labels::reorder(k).into(),
            add: labels::new_worktree(k).into(),
            more: labels::group_actions(k).into(),
            body: labels::group_body(k).into(),
        }
    }
}

/// Each lane's Ctrl-held jump number (the active group, while Ctrl is held).
fn lane_hints(p: &GroupProps) -> impl Fn(&str) -> Option<usize> {
    let badges = if p.hints {
        lane_hint_badges(&p.group.lanes)
    } else {
        Vec::new()
    };
    move |name: &str| {
        badges
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| *b)
            .filter(|b| *b <= 9)
    }
}

impl Cache {
    /// Re-mix the project palette when the look changed since it was mixed. True when it
    /// did.
    fn follow_theme(&mut self, group_key: &str, t: &RailTheme) -> bool {
        if self.theme == t.key {
            return false;
        }
        self.pal = ProjectPalette::for_key(group_key, t);
        self.theme = t.key;
        true
    }

    fn new(p: &GroupProps, t: &RailTheme) -> Self {
        let g = &p.group;
        let k = g.key.as_str();
        let hint = lane_hints(p);
        Cache {
            theme: t.key,
            pal: ProjectPalette::for_key(k, t),
            head: header_view(&g.summary_stats, p.expanded),
            key: g.key.clone().into(),
            monogram: project_monogram(k).into(),
            path: p.path.clone().into(),
            ago: p.ago.clone().map(Into::into),
            ids: GroupIds {
                card: ids::group(k),
                body: ids::group_body(k),
                head: ids::group_head(k),
                toggle: ids::group_toggle(k),
                grip: ids::group_grip(k),
                add: ids::group_add(k),
                more: ids::group_more(k),
                ring: ids::group_ring(k),
                ring_pulse: ids::pulse_ring(k),
                dot: ids::group_dot(k),
                dot_pulse: ids::pulse_group_dot(k),
                tips: HeadTips {
                    name: ids::group_name(k),
                    wait: ids::group_wait(k),
                    driven: ids::group_driven(k),
                    work: ids::group_work(k),
                    count: ids::group_count(k),
                    path: ids::group_path(k),
                    ago: ids::group_ago(k),
                },
            },
            lanes: g
                .lanes
                .iter()
                .map(|l| LaneLabels::new(k, l, hint(&l.name)))
                .collect(),
            names: GroupNames::new(g),
        }
    }

    /// Bring a cache built from `old` up to `new` (the same group): the ids, monogram and
    /// palette stay (a view's key never changes; the palette follows the theme at
    /// render), the header and subtitle are re-derived, and a lane's labels are kept
    /// when everything they read is unchanged. Returns how many lanes were rebuilt.
    fn update(&mut self, old: &GroupProps, new: &GroupProps) -> usize {
        let g = &new.group;
        let k = g.key.as_str();
        self.head = header_view(&g.summary_stats, new.expanded);
        if new.group.summary_stats != old.group.summary_stats {
            self.names.toggle = group_aria_label(k, &g.summary_stats).into();
        }
        if new.path != old.path {
            self.path = new.path.clone().into();
        }
        if new.ago != old.ago {
            self.ago = new.ago.clone().map(Into::into);
        }
        let olds = &old.group.lanes;
        let mut kept: Vec<Option<LaneLabels>> = if self.lanes.len() == olds.len() {
            std::mem::take(&mut self.lanes)
                .into_iter()
                .map(Some)
                .collect()
        } else {
            Vec::new()
        };
        let hint = lane_hints(new);
        let mut built = 0;
        self.lanes = g
            .lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let h = hint(&l.name);
                // Lanes rarely move: try the same index before searching.
                let at = if olds.get(i).is_some_and(|o| o.name == l.name) {
                    Some(i)
                } else {
                    olds.iter().position(|o| o.name == l.name)
                };
                let reused = at
                    .filter(|&j| LaneLabels::same_source(&olds[j], l))
                    .and_then(|j| kept.get_mut(j)?.take_if(|labels| labels.hint == h));
                reused.unwrap_or_else(|| {
                    built += 1;
                    LaneLabels::new(k, l, h)
                })
            })
            .collect();
        built
    }
}

/// A group's render cache outside a view, for the tick profile: built once, then
/// brought up to date as `set_props` does.
#[cfg(test)]
pub(crate) struct BenchCache(Cache);

#[cfg(test)]
impl BenchCache {
    pub(crate) fn new(p: &GroupProps) -> Self {
        BenchCache(Cache::new(
            p,
            RailTheme::for_mode(gpui_kit::component::ThemeMode::Dark),
        ))
    }

    /// From `old` to `new`, as `set_props` does; the lanes rebuilt.
    pub(crate) fn update(&mut self, old: &GroupProps, new: &GroupProps) -> usize {
        self.0.update(old, new)
    }
}

/// Everything a render's helpers read, besides the props.
struct Ctx<'a> {
    t: &'static RailTheme,
    x: &'static Derived,
    m: &'static RailMetrics,
    c: &'a Cache,
    h: &'a Hooks,
    /// How the pulses move; `None` under reduced motion (the static look).
    clock: Option<PulseClock>,
    /// This group, for the lanes' hover.
    me: WeakEntity<GroupView>,
    /// Whether marquees run in this window (motion on, the switch not off).
    marquees: bool,
    /// The lane whose title and branch run as a marquee, and how; `None` when none does.
    marquee: Option<MarqueeLane>,
    /// The lane buttons' focus handles, while the keyboard is in the rail (they're keyboard
    /// stops only then, so a frame elsewhere tracks none of them); and the focus ring.
    lane_focus: Option<&'a HashMap<String, LaneFocus>>,
    ring: Hsla,
}

/// The lane whose title and branch run as a marquee.
struct MarqueeLane {
    lane: SharedString,
    clock: MarqueeClock,
}

/// A group's header stop the rail can remember: ⋯, the grip, the toggle or +.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStop {
    More,
    Grip,
    Toggle,
    Add,
}

/// A lane's buttons' focus handles (keyboard stops while the keyboard is in the rail).
pub struct LaneFocus {
    health: FocusHandle,
    folder: FocusHandle,
    shell: FocusHandle,
    diff: FocusHandle,
}

impl LaneFocus {
    fn new(cx: &mut App) -> Self {
        LaneFocus {
            health: cx.focus_handle().tab_stop(true),
            folder: cx.focus_handle().tab_stop(true),
            shell: cx.focus_handle().tab_stop(true),
            diff: cx.focus_handle().tab_stop(true),
        }
    }

    fn holds_focus(&self, window: &Window) -> bool {
        [&self.health, &self.folder, &self.shell, &self.diff]
            .iter()
            .any(|h| h.is_focused(window))
    }
}

pub struct GroupView {
    props: GroupProps,
    cache: Cache,
    hooks: Hooks,
    /// The ⋯ button's focus, which the project menu hands back when it closes.
    more_focus: FocusHandle,
    /// The grip's focus: a Tab stop, where the reorder keys work. A pointer press never
    /// takes it (the header is the drag handle and the toggle).
    grip_focus: FocusHandle,
    /// The toggle's and the + button's focus: Tab stops.
    toggle_focus: FocusHandle,
    add_focus: FocusHandle,
    /// Each lane's buttons' focus, by lane name: made when the lane first shows, dropped
    /// with it.
    lane_focus: HashMap<String, LaneFocus>,
    /// The rail's root focus: while it contains the keyboard, the lane buttons are stops.
    rail_focus: FocusHandle,
    /// Whether one of this group's controls had the keyboard at the last render (where the
    /// rail puts the keyboard back when a focused lane button goes away).
    focus_within: bool,
    /// The handles of lanes dropped since the last render.
    retired_focus: Vec<LaneFocus>,
    /// Whether the header's actions showed for the keyboard at the last render.
    header_focused: bool,
    /// The project menu opened from the ⋯ button.
    more_menu: Option<(Entity<PopupMenu>, Subscription)>,
    /// How far the header is pushed down to stay at the top of the rail's view (the
    /// sticky header); `None` while it isn't pinned.
    pin: Option<f32>,
    /// The hovered available lane and when the hover began on the animation clock: its
    /// title and branch run as a marquee while motion is on.
    hovered: Option<(SharedString, Duration)>,
    /// How many times this group has rendered.
    #[cfg(test)]
    renders: u64,
}

impl GroupView {
    pub fn new(
        props: GroupProps,
        rail: WeakEntity<RailView>,
        model: WeakEntity<AppModel>,
        rail_focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut v = GroupView {
            cache: Cache::new(&props, RailTheme::of(cx)),
            props,
            hooks: Hooks { rail, model },
            more_focus: cx.focus_handle().tab_stop(true),
            grip_focus: cx.focus_handle().tab_stop(true),
            toggle_focus: cx.focus_handle().tab_stop(true),
            add_focus: cx.focus_handle().tab_stop(true),
            lane_focus: HashMap::new(),
            rail_focus,
            focus_within: false,
            retired_focus: Vec::new(),
            header_focused: false,
            more_menu: None,
            pin: None,
            hovered: None,
            #[cfg(test)]
            renders: 0,
        };
        v.sync_lane_focus(cx);
        v
    }

    /// One set of lane button handles per lane shown, made and dropped with the lanes.
    fn sync_lane_focus(&mut self, cx: &mut App) {
        let lanes = &self.props.group.lanes;
        let gone: Vec<String> = self
            .lane_focus
            .keys()
            .filter(|name| !lanes.iter().any(|l| &l.name == *name))
            .cloned()
            .collect();
        for name in gone {
            if let Some(f) = self.lane_focus.remove(&name) {
                self.retired_focus.push(f);
            }
        }
        for l in lanes {
            if !self.lane_focus.contains_key(&l.name) {
                self.lane_focus.insert(l.name.clone(), LaneFocus::new(cx));
            }
        }
    }

    /// The toggle's focus (where the keyboard goes back to when a focused lane button goes).
    pub fn toggle_focus(&self) -> &FocusHandle {
        &self.toggle_focus
    }

    /// Whether one of this group's controls had the keyboard at the last render.
    pub fn focus_within(&self) -> bool {
        self.focus_within
    }

    /// Which of this group's stops `is` picks out: a header control, the ⋯ for its open
    /// menu, and the toggle for a lane button (lane buttons come and go, so they are never
    /// remembered themselves).
    pub fn stop_part(&self, is: &dyn Fn(&FocusHandle) -> bool, cx: &App) -> Option<GroupStop> {
        if let Some((part, _)) = self.header_stops().into_iter().find(|(_, h)| is(h)) {
            return Some(part);
        }
        if self
            .more_menu
            .as_ref()
            .is_some_and(|(m, _)| is(&m.focus_handle(cx)))
        {
            return Some(GroupStop::More);
        }
        let lane = self
            .lane_focus
            .values()
            .chain(&self.retired_focus)
            .any(|l| {
                [&l.health, &l.folder, &l.shell, &l.diff]
                    .into_iter()
                    .any(is)
            });
        lane.then_some(GroupStop::Toggle)
    }

    /// The handle of one of this group's header stops.
    pub fn stop_handle(&self, part: GroupStop) -> Option<&FocusHandle> {
        self.header_stops()
            .into_iter()
            .find_map(|(p, h)| (p == part).then_some(h))
    }

    /// The header's stops by name: the one table both directions read.
    fn header_stops(&self) -> [(GroupStop, &FocusHandle); 4] {
        [
            (GroupStop::More, &self.more_focus),
            (GroupStop::Grip, &self.grip_focus),
            (GroupStop::Toggle, &self.toggle_focus),
            (GroupStop::Add, &self.add_focus),
        ]
    }

    /// Close the project menu, if it is open.
    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.more_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Whether the header's actions showed for the keyboard at the last render.
    #[cfg(test)]
    pub fn header_focused(&self) -> bool {
        self.header_focused
    }

    /// The header's handles: toggle, grip, +, ⋯.
    #[cfg(test)]
    pub fn header_focus(&self) -> [&FocusHandle; 4] {
        [
            &self.toggle_focus,
            &self.grip_focus,
            &self.add_focus,
            &self.more_focus,
        ]
    }

    /// Lane `name`'s buttons' handles: health, folder, shell, diff.
    #[cfg(test)]
    pub fn lane_focus(&self, name: &str) -> Option<[&FocusHandle; 4]> {
        self.lane_focus
            .get(name)
            .map(|f| [&f.health, &f.folder, &f.shell, &f.diff])
    }

    /// Pin the header `pin` px down its card (the rail's scroll moved), or unpin it.
    pub fn set_pin(&mut self, pin: Option<f32>, cx: &mut Context<Self>) {
        if self.pin != pin {
            self.pin = pin;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn pin(&self) -> Option<f32> {
        self.pin
    }

    /// The grip's focus (a keyboard drag ends when it leaves).
    pub fn grip_focus(&self) -> &FocusHandle {
        &self.grip_focus
    }

    /// A reorder key on the focused grip, handed to the rail; a key it doesn't use
    /// passes on (Tab moves the focus, Escape reaches whoever else wants it).
    fn reorder(&mut self, k: KeyReorder, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rail) = self
            .hooks
            .rail
            .upgrade()
            .filter(|r| r.read(cx).wants_reorder_key(&k, cx))
        else {
            cx.propagate();
            return;
        };
        // After this update: the rail re-renders this group as it moves.
        window.defer(cx, move |window, cx| {
            rail.update(cx, |r, cx| r.key_reorder(k, window, cx));
        });
    }

    /// New props from the store; re-renders this group only. A hover whose lane is no
    /// longer shown (the group collapsed, the lane gone or no longer available) is dropped:
    /// its row stops painting, so no leave would ever clear it.
    pub fn set_props(&mut self, props: GroupProps, cx: &mut Context<Self>) {
        self.cache.update(&self.props, &props);
        self.props = props;
        if self
            .hovered
            .as_ref()
            .is_some_and(|(lane, _)| !self.shows_available(lane))
        {
            self.hovered = None;
        }
        self.sync_lane_focus(cx);
        cx.notify();
    }

    /// Whether `lane` is shown as an available lane: the group is expanded and lists it.
    fn shows_available(&self, lane: &SharedString) -> bool {
        self.props.expanded
            && self
                .props
                .group
                .lanes
                .iter()
                .any(|l| l.name.as_str() == lane.as_ref() && l.status == LaneStatus::Available)
    }

    /// The pointer entered (`on`) or left the available lane `lane`. A leave clears only its
    /// own lane's hover; nothing changes, and nothing renders, when nothing moved.
    fn lane_hover(&mut self, lane: &SharedString, on: bool, cx: &mut Context<Self>) {
        let mine = self.hovered.as_ref().is_some_and(|(n, _)| n == lane);
        if on == mine {
            return;
        }
        self.hovered = on.then(|| (lane.clone(), cx.animation_time()));
        cx.notify();
    }

    /// The lane whose marquee runs now, and how: a held screenshot lane, else the hovered
    /// one while it is still shown as available and nothing is being dragged. `None` while
    /// marquees are off.
    fn marquee_lane(&self, cx: &App) -> Option<MarqueeLane> {
        if !marquee::enabled(cx) || !self.props.expanded {
            return None;
        }
        if let Some(held) = cx.try_global::<HeldMarquee>() {
            return (held.group.as_ref() == self.props.group.key).then(|| MarqueeLane {
                lane: held.lane.clone(),
                clock: MarqueeClock::Held(held.pose),
            });
        }
        if cx.has_active_drag() {
            return None;
        }
        let (lane, since) = self.hovered.as_ref()?;
        self.shows_available(lane).then(|| MarqueeLane {
            lane: lane.clone(),
            clock: MarqueeClock::Scene { since: *since },
        })
    }

    /// The hovered lane, if any.
    #[cfg(test)]
    pub fn hovered_lane(&self) -> Option<SharedString> {
        self.hovered.as_ref().map(|(n, _)| n.clone())
    }

    /// How many times this group has rendered (each render is its whole subtree).
    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    #[cfg(test)]
    pub fn props(&self) -> &GroupProps {
        &self.props
    }

    #[cfg(test)]
    pub fn more_focus(&self) -> &FocusHandle {
        &self.more_focus
    }

    #[cfg(test)]
    pub fn more_menu_open(&self) -> bool {
        self.more_menu.is_some()
    }

    /// The ⋯ button: the project menu, anchored under the button. Closing it (a pick,
    /// Escape or a click outside) returns focus to the button.
    fn open_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.more_menu.take().is_some() {
            cx.notify();
            return;
        }
        let key = self.props.group.key.clone();
        let hooks = self.hooks.clone();
        let focus = self.more_focus.clone();
        let menu = PopupMenu::build(window, cx, move |menu, _, cx| {
            hooks.project_menu(menu.action_context(focus), &key, cx)
        });
        if menu.read(cx).is_empty() {
            return;
        }
        menu.focus_handle(cx).focus(window, cx);
        let sub = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.more_menu = None;
            cx.notify();
        });
        self.more_menu = Some((menu, sub));
        cx.notify();
    }
}

impl Render for GroupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        counters::group_rendered();
        let t = RailTheme::of(cx);
        self.cache.follow_theme(&self.props.group.key, t);
        // A focus change refreshes the whole window, so these are read fresh each time.
        let keyboard_in_rail = self.rail_focus.contains_focused(window, cx);
        // The ⋯ takes focus from a press too (its menu hands it back on close), so it
        // reveals the actions only when the keyboard put it there.
        let header_focused = [&self.toggle_focus, &self.grip_focus, &self.add_focus]
            .iter()
            .any(|h| h.is_focused(window))
            || (self.more_focus.is_focused(window) && window.last_input_was_keyboard());
        // A lane that left since the last render still counts once: the rail's focus-lost
        // fallback reads this after the frame in which its button vanished.
        let retired = std::mem::take(&mut self.retired_focus)
            .iter()
            .any(|l| l.holds_focus(window));
        self.header_focused = header_focused;
        self.focus_within = header_focused
            || retired
            || self.more_focus.is_focused(window)
            || self.lane_focus.values().any(|l| l.holds_focus(window));
        let c = Ctx {
            t,
            x: t.derived(),
            m: rail_metrics(),
            c: &self.cache,
            h: &self.hooks,
            clock: motion::pulse_clock(cx),
            me: cx.entity().downgrade(),
            marquees: marquee::enabled(cx),
            marquee: self.marquee_lane(cx),
            lane_focus: keyboard_in_rail.then_some(&self.lane_focus),
            ring: hsla(t.accent_text),
        };
        let p = &self.props;
        let g = &p.group;
        let pal = &c.c.pal;
        let menu = self.more_menu.as_ref().map(|(m, _)| m.clone());
        let pin = self.pin.filter(|_| p.expanded);
        let grip_focused = self.grip_focus.is_focused(window);
        let head = header(
            p,
            &c,
            menu,
            Focus {
                toggle: &self.toggle_focus,
                add: &self.add_focus,
                more: &self.more_focus,
                grip: &self.grip_focus,
                grip_focused,
                header_focused,
            },
            pin.is_some(),
            cx,
        );
        // A pinned header leaves its height in place and draws last, over the lanes it
        // has scrolled past, and takes the pointer from them.
        let (head, pinned) = match pin {
            None => (Some(head.into_any_element()), None),
            Some(y) => (
                None,
                Some(
                    div()
                        .absolute()
                        .top(px(y))
                        .left_0()
                        .right_0()
                        .occlude()
                        .child(head),
                ),
            ),
        };
        let spacer = pin.map(|_| {
            div()
                .flex_none()
                .h(px(header_height(&g.summary_stats, p.expanded, c.m)))
        });
        div()
            .id(c.c.ids.card.clone())
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .rounded(px(RADIUS))
            .border_1()
            .border_color(hsla(if g.is_active { t.sel_edge } else { pal.border }))
            .bg(hsla(pal.card_bg))
            .children(head)
            .children(spacer)
            .when(p.expanded, |d| {
                d.child(
                    body(p, &c)
                        .when(p.dragging, |d| d.opacity(0.4))
                        .test_support(),
                )
            })
            .children(pinned)
            .test_support()
    }
}

// ── Header ───────────────────────────────────────────────────────────────────

/// A header or lane action button: a 22px square with an icon, a tooltip, and a lift on
/// hover (or while its menu is open).
fn act_button(
    id: SharedString,
    icon_name: &str,
    size: f32,
    tooltip: &'static str,
    lit: bool,
    t: &'static RailTheme,
) -> Stateful<Div> {
    act_button_tinted(id, icon_name, size, tooltip, lit, lit, t)
}

/// `act_button`, with the icon in the accent colour when `accent_icon` (the grip of a
/// dragged group) independently of the lit background.
fn act_button_tinted(
    id: SharedString,
    icon_name: &str,
    size: f32,
    tooltip: &'static str,
    lit: bool,
    accent_icon: bool,
    t: &'static RailTheme,
) -> Stateful<Div> {
    let hover_border = t.derived().act_hover_border;
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(ACT_SIZE))
        .rounded(px(6.))
        .border_1()
        .border_color(hsla(TRANSPARENT))
        .cursor_pointer()
        .when(lit, |d| d.bg(hsla(t.bg3)).border_color(hsla(hover_border)))
        .hover(move |s| s.bg(hsla(t.bg3)).border_color(hsla(hover_border)))
        .tooltip(move |w, cx| Tooltip::new(tooltip).build(w, cx))
        .child(
            svg()
                .path(icon(icon_name))
                .size(px(size))
                .text_color(hsla(if accent_icon { t.accent_text } else { t.tx3 })),
        )
}

/// The project's monogram tile (the header's and the lifted copy's), on `fill`.
fn monogram_tile(monogram: SharedString, fill: Rgba, pal: &ProjectPalette, m: &RailMetrics) -> Div {
    div()
        .flex_none()
        .size(px(m.head_row))
        .rounded(px(6.))
        .bg(hsla(fill))
        .shadow(vec![inset_ring(pal.tile_ring, 1.0)])
        .flex()
        .items_center()
        .justify_center()
        .text_color(hsla(pal.proj))
        .text_size(px(11.5))
        .line_height(px(11.5))
        .font_weight(FontWeight::BOLD)
        .child(monogram)
}

/// The header's tile (`.rail-group-tile`): the monogram, which turns into the open/close
/// chevron while the header is hovered (`ChevronRight`, turned down while the group is
/// open). Both share the tile; the swap is by opacity, so nothing moves.
fn head_tile(
    id: SharedString,
    monogram: SharedString,
    fill: Rgba,
    pal: &ProjectPalette,
    m: &RailMetrics,
    open: bool,
) -> Div {
    let chevron = svg()
        .path(icon("chevron-right"))
        .size(px(13.))
        .text_color(hsla(pal.proj))
        .when(open, |s| {
            s.with_transformation(Transformation::rotate(gpui_kit::radians(
                std::f32::consts::FRAC_PI_2,
            )))
        });
    div()
        .relative()
        .flex_none()
        .size(px(m.head_row))
        .rounded(px(6.))
        .bg(hsla(fill))
        .shadow(vec![inset_ring(pal.tile_ring, 1.0)])
        .text_color(hsla(pal.proj))
        .text_size(px(11.5))
        .line_height(px(11.5))
        .font_weight(FontWeight::BOLD)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .group_hover(HEAD_GROUP, |s| s.opacity(0.))
                .child(monogram),
        )
        .child(
            div()
                .id(id)
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover(HEAD_GROUP, |s| s.opacity(1.))
                .child(chevron)
                .test_support(),
        )
}

/// `d` with React's `title` tooltip `text`, hovered by `id` (the tip's text is test-visible).
fn titled(d: Div, id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    d.id(id)
        .tooltip(crate::banners::tip(text.into()))
        .test_support()
}

/// A rendered element with its tooltip, in a box that takes no space of its own and
/// stretches it (a status block has no height of its own).
fn titled_box(
    el: AnyElement,
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
) -> impl IntoElement {
    titled(div().flex_none().flex().child(el), id, text)
}

/// The project's name (the header's and the lifted copy's), heavier when active.
fn project_name(name: SharedString, active: bool, color: Rgba) -> Div {
    div()
        .min_w_0()
        .flex_shrink(1.)
        .truncate()
        .text_size(px(13.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(hsla(color))
        .child(name)
}

/// The active project's pill beside the tile, echoing the focused lane's bar.
fn active_pill(top: f32, m: &RailMetrics, t: &RailTheme) -> Div {
    div()
        .absolute()
        .left(px(3.))
        .top(px(top))
        .h(px(m.head_row))
        .w(px(3.))
        .rounded(px(2.))
        .bg(hsla(t.sel_mark))
}

/// A header's focusable buttons: the ⋯ button and the grip, and whether the grip has the
/// keyboard (its actions then show, as React's do on `:focus-within`).
struct Focus<'a> {
    toggle: &'a FocusHandle,
    add: &'a FocusHandle,
    more: &'a FocusHandle,
    grip: &'a FocusHandle,
    grip_focused: bool,
    /// One of the header's controls has the keyboard: its actions show (`:focus-within`).
    header_focused: bool,
}

/// The header: the clickable, draggable toggle, its hover actions, and the ⋯ menu.
fn header(
    p: &GroupProps,
    c: &Ctx<'_>,
    more_menu: Option<Entity<PopupMenu>>,
    focus: Focus<'_>,
    stuck: bool,
    cx: &mut Context<GroupView>,
) -> impl IntoElement {
    let m = c.m;
    // Pinned, it is opaque over the list behind it (`--card-bg-pinned`).
    let head_bg = if p.group.is_active {
        c.x.active_head_bg
    } else if stuck {
        c.c.pal.card_bg_pinned
    } else {
        c.c.pal.card_bg
    };
    let popup = more_menu.as_ref().map(|menu| {
        div()
            .absolute()
            .top(px(m.head_border + m.head_pad_t + m.head_row))
            .right(px(5. + ACT_SIZE))
            .child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .child(div().mt(px(2.)).child(menu.clone())),
                )
                .with_priority(1),
            )
    });
    // Pinned: the lift shadow over the lanes below (`[data-stuck]`).
    let lift = stuck.then(|| BoxShadow {
        color: if c.t.dark {
            gpui_kit::hsla(0., 0., 0., 0.5)
        } else {
            gpui_kit::hsla(160. / 360., 0.33, 0.09, 0.18)
        },
        offset: point(px(0.), px(6.)),
        blur_radius: px(8.),
        spread_radius: px(-6.),
        inset: false,
    });
    div()
        .id(c.c.ids.head.clone())
        .relative()
        .group(HEAD_GROUP)
        // Unpinned, the toggle's own rounded fill shows the card through its corners;
        // pinned, the header is opaque and flat-topped over the lanes behind it.
        .when(stuck, |d| d.bg(hsla(head_bg)))
        .shadow(lift.into_iter().collect())
        .child(head_toggle(p, c, head_bg, stuck, focus.toggle))
        .child(head_actions(p, c, head_bg, more_menu.is_some(), focus, cx))
        .children(popup)
        .test_support()
}

/// The header's toggle: tile, text, the active pill and the open hairline. A click
/// toggles the group, a drag past the threshold reorders it, a right-click opens the
/// project menu.
fn head_toggle(
    p: &GroupProps,
    c: &Ctx<'_>,
    head_bg: Rgba,
    stuck: bool,
    focus: &FocusHandle,
) -> impl IntoElement {
    let (g, t, m, pal, h) = (&p.group, c.t, c.m, &c.c.pal, c.h);
    let tile_bg = if g.is_active {
        pal.tile_on_active
    } else {
        pal.tile_on_card
    };
    let edges = if c.c.head.waiting {
        vec![inset_left(t.waiting, 2.0)]
    } else {
        Vec::new()
    };
    let tile = head_tile(
        ids::group_chevron(&c.c.key),
        c.c.monogram.clone(),
        tile_bg,
        pal,
        m,
        p.expanded,
    );
    let key = c.c.key.clone();
    let toggle = div()
        .id(c.c.ids.toggle.clone())
        .role(Role::Button)
        .aria_label(c.c.names.toggle.clone())
        .aria_expanded(p.expanded)
        // React's `aria-current`: AccessKit has no "current"; readers speak Selected.
        .aria_selected(g.is_active)
        .relative()
        .flex()
        .items_start()
        .gap(px(10.))
        .pt(px(m.head_pad_t))
        .pb(px(m.head_pad_b))
        .pl(px(12.))
        .pr(px(10.))
        .border_1()
        .border_color(hsla(TRANSPARENT))
        .rounded(px(RADIUS - 1.))
        .bg(hsla(head_bg))
        .shadow(edges)
        .cursor_pointer()
        .on_click(h.act({
            let key = key.clone();
            move |m, cx| m.toggle_group(&key, cx)
        }))
        // Past GPUI's drag threshold the press becomes a reorder drag, and the click
        // (the toggle) never fires.
        .on_drag(
            GroupDrag {
                key: key.to_string(),
            },
            {
                let h = h.clone();
                move |drag, offset, _, cx| {
                    let preview = h
                        .rail
                        .upgrade()
                        .map(|rail| rail.update(cx, |r, cx| r.begin_drag(&drag.key, offset, cx)));
                    cx.new(|_| preview.unwrap_or_default())
                }
            },
        )
        .child(tile.when(p.dragging, |d| d.opacity(0.4)))
        .child(head_text(p, c).when(p.dragging, |d| d.opacity(0.4)))
        .when(g.is_active, |d| d.child(active_pill(m.head_pad_t, m, t)))
        // An open, non-active group: a hairline between the header and its lanes (a
        // pinned header lifts off them instead).
        .when(p.expanded && !g.is_active && !stuck, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(8.))
                    .right(px(8.))
                    .bottom(px(-1.))
                    .h(px(1.))
                    .bg(hsla(t.line)),
            )
        });
    a11y::tab_stop(toggle.test_support(), focus, c.ring).context_menu({
        let h = h.clone();
        move |menu, _, cx| h.project_menu(menu, &key, cx)
    })
}

/// The header's text column: the title row, the subtitle and (collapsed) the dot strip.
fn head_text(p: &GroupProps, c: &Ctx<'_>) -> Div {
    let (g, t, m, view) = (&p.group, c.t, c.m, &c.c.head);
    let title = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .h(px(m.head_row))
        .child(titled(
            project_name(
                c.c.key.clone(),
                g.is_active,
                if g.is_active { t.tx1 } else { t.tx2 },
            ),
            c.c.ids.tips.name.clone(),
            c.c.key.clone(),
        ))
        .when_some(p.glyph.as_ref(), |d, v| d.child(health_glyph(v, t)))
        .when(view.waiting, |d| {
            let ids = (&c.c.ids.ring, &c.c.ids.ring_pulse);
            d.child(titled_box(
                wait_ring(c.clock, ids, t, c.x),
                c.c.ids.tips.wait.clone(),
                WAITING_LABEL,
            ))
        })
        .child(head_meta(p, c));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(m.head_gap))
        .child(title)
        .child(head_subtitle(c))
        .when(view.show_dots, |d| d.child(dot_strip(p, t, m)))
}

/// The title row's right end: the driven count, the work dot and the live count.
fn head_meta(p: &GroupProps, c: &Ctx<'_>) -> Div {
    let (t, view) = (c.t, &c.c.head);
    let work_color = match view.work {
        Some(WorkDot::Working) => Some(t.accent2),
        Some(WorkDot::Busy) => Some(t.busy),
        None => None,
    };
    div()
        .flex()
        .flex_none()
        .ml_auto()
        .items_center()
        .gap(px(8.))
        .when(view.driven > 0, |d| {
            d.child(titled(
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(hsla(t.tx3))
                    .child(format!("{} driven", view.driven)),
                c.c.ids.tips.driven.clone(),
                driven_title(view.driven),
            ))
        })
        .child({
            let dot = work_dot(
                work_color,
                view.work == Some(WorkDot::Working),
                c.clock,
                (&c.c.ids.dot, &c.c.ids.dot_pulse),
                t,
            );
            match view.work {
                Some(w) => titled_box(
                    dot,
                    c.c.ids.tips.work.clone(),
                    work_title(w == WorkDot::Working),
                )
                .into_any_element(),
                None => dot,
            }
        })
        .child({
            let count = div()
                .min_w(px(14.))
                .flex()
                .justify_end()
                .text_size(px(11.))
                .line_height(px(11.))
                .text_color(hsla(t.tx3))
                .child(view.count.clone());
            match live_count_title(&view.count, p.group.summary_stats.live) {
                Some(title) => titled(count, c.c.ids.tips.count.clone(), title).into_any_element(),
                None => count.into_any_element(),
            }
        })
}

/// The subtitle: the project's path, then its last activity.
fn head_subtitle(c: &Ctx<'_>) -> Div {
    let (t, m) = (c.t, c.m);
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_w_0()
        .h(px(m.head_sub))
        .text_size(px(10.5))
        .line_height(px(m.head_sub))
        .text_color(hsla(t.tx3))
        .child(titled(
            div()
                .min_w_0()
                .flex_shrink(1.)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .font_family(MONO_FONT)
                .text_size(px(10.))
                .child(c.c.path.clone()),
            c.c.ids.tips.path.clone(),
            c.c.path.clone(),
        ))
        .when_some(c.c.ago.clone(), |d, ago| {
            let color = if ago == "active" { t.accent2 } else { t.tx3 };
            let title = ago_title(&ago);
            d.child(titled(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(6.))
                    .text_color(hsla(color))
                    .child("·")
                    .child(ago),
                c.c.ids.tips.ago.clone(),
                title,
            ))
        })
}

/// The hover actions, over the header's right end on a fade of its background: the
/// grip, "New worktree" and the ⋯ menu button.
/// Whether a header's actions show without a hover: its menu is open, it is dragged, or one
/// of its controls has the keyboard (React's `:focus-within`).
fn actions_shown(menu_open: bool, dragging: bool, header_focused: bool) -> bool {
    menu_open || dragging || header_focused
}

/// The fade under the header actions, so the title runs out beneath them: clear to the
/// header's colour. Starting from transparent black would blend through grey.
fn head_fade(head_bg: Rgba) -> Background {
    linear_gradient(
        90.,
        linear_color_stop(hsla(head_bg.with_alpha(0.0)), 0.),
        linear_color_stop(hsla(head_bg), 0.15),
    )
}

fn head_actions(
    p: &GroupProps,
    c: &Ctx<'_>,
    head_bg: Rgba,
    menu_open: bool,
    focus: Focus<'_>,
    cx: &mut Context<GroupView>,
) -> Div {
    let (t, m, h, ids) = (c.t, c.m, c.h, &c.c.ids);
    let key = c.c.key.clone();
    div()
        .absolute()
        .top(px(m.head_border + m.head_pad_t))
        .right(px(5.))
        .h(px(m.head_row))
        .flex()
        .items_center()
        .gap(px(2.))
        .pl(px(14.))
        .bg(head_fade(head_bg))
        .when(
            !actions_shown(menu_open, p.dragging, focus.header_focused),
            |d| d.opacity(0.),
        )
        .group_hover(HEAD_GROUP, |s| s.opacity(1.))
        // While dragged only the grip shows, in the accent colour, on no fade.
        .when(p.dragging, |d| d.bg(hsla(TRANSPARENT)))
        // The grip marks the header as the drag handle; it drags along with it. It is
        // also a Tab stop for keyboard reorder, ringed while it has the keyboard.
        .child(
            act_button_tinted(
                ids.grip.clone(),
                "grip-vertical",
                12.,
                "Drag to reorder",
                focus.grip_focused,
                p.dragging,
                t,
            )
            .role(Role::Button)
            .aria_label(c.c.names.reorder.clone())
            // Observed before it tracks its focus, so a test sees the focus.
            .test_support()
            .track_focus(focus.grip)
            .key_context(REORDER_CONTEXT)
            // A press is the header's (toggle or drag), never a focus change.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_action({
                let key = c.c.key.to_string();
                cx.listener(move |this, _: &ReorderPickUp, window, cx| {
                    this.reorder(KeyReorder::PickUp(key.clone()), window, cx)
                })
            })
            .on_action(cx.listener(|this, _: &ReorderUp, window, cx| {
                this.reorder(KeyReorder::Step(-1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReorderDown, window, cx| {
                this.reorder(KeyReorder::Step(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReorderDrop, window, cx| {
                this.reorder(KeyReorder::Drop, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ReorderCancel, window, cx| {
                this.reorder(KeyReorder::Cancel, window, cx)
            })),
        )
        .child(a11y::tab_stop(
            act_button(ids.add.clone(), "plus", 13., "New worktree", false, t)
                .role(Role::Button)
                .aria_label(c.c.names.add.clone())
                .when(p.dragging, |d| d.invisible())
                .on_click(h.act(move |m, cx| m.new_worktree(&key, cx)))
                .test_support(),
            focus.add,
            c.ring,
        ))
        .child(
            act_button(
                ids.more.clone(),
                "ellipsis",
                13.,
                "Project actions",
                menu_open,
                t,
            )
            .role(Role::Button)
            .aria_label(c.c.names.more.clone())
            .aria_expanded(menu_open)
            .when(p.dragging, |d| d.invisible())
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.open_more(window, cx);
            }))
            .test_support()
            // A press takes the keyboard here (the menu hands it back on close).
            .track_focus(focus.more)
            .focus_visible(move |s| s.border_color(c.ring)),
        )
}

/// One pulse sprite: `path` tinted `color`, moving with `motion`, laid out absolutely
/// at `x, y` from its element's corner, `w` x `h`.
fn sprite(
    path: impl Into<SharedString>,
    color: Rgba,
    motion: TimedTransformation,
    (x, y, w, h): (f32, f32, f32, f32),
) -> Svg {
    svg()
        .path(path)
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .text_color(hsla(color))
        .with_timed_transformation(motion)
}

/// A glow sprite, laid out at its padded size and centred on its shape, so its box
/// covers the whole glow.
fn glow_sprite(
    path: impl Into<SharedString>,
    color: Rgba,
    motion: TimedTransformation,
    g: &Glow,
) -> Svg {
    let ((w, h), p) = (g.size(), g.pad());
    sprite(path, color, motion, (-p, -p, w, h))
}

/// A pulsing shape's sprites, bottom to top, for a `size` box: its glow (laid out around
/// the shape by the glow's spec), its edge (`width` px outside the shape, moving with
/// it), and the shape at the box's origin. The work dot, the ring dot and the status
/// block all draw through it.
struct PulseSprites<'a> {
    size: (f32, f32),
    shape: (SharedString, Rgba),
    motion: TimedTransformation,
    glow: Option<(SharedString, Rgba, TimedTransformation, &'a Glow)>,
    edge: Option<(SharedString, Rgba, f32)>,
}

impl PulseSprites<'_> {
    fn sprites(self) -> impl Iterator<Item = Svg> {
        let (w, h) = self.size;
        let motion = self.motion;
        let glow = self
            .glow
            .map(|(path, color, m, g)| glow_sprite(path, color, m, g));
        let edge = self.edge.map(|(path, color, e)| {
            sprite(path, color, motion, (-e, -e, w + 2.0 * e, h + 2.0 * e))
        });
        let (path, color) = self.shape;
        let shape = sprite(path, color, motion, (0., 0., w, h));
        glow.into_iter().chain(edge).chain(std::iter::once(shape))
    }
}

/// The 7px work dot; an empty slot (kept for width) when nothing is working. With a
/// pulse clock it pulses (`laneWorkDotPulse`: opacity 1 → 0.4 → 1), glow and all, as
/// sprites; `ids` are its static and its pulsing element's.
fn work_dot(
    color: Option<Rgba>,
    glowing: bool,
    clock: Option<PulseClock>,
    ids: (&SharedString, &SharedString),
    t: &RailTheme,
) -> AnyElement {
    let d = div().flex_none().size(px(pulse::DOT_SIZE));
    let Some(col) = color else {
        return d.rounded_full().invisible().into_any_element();
    };
    let Some(clock) = clock else {
        return d
            .id(ids.0.clone())
            .rounded_full()
            .bg(hsla(col))
            .when(glowing, |d| d.shadow(vec![glow(t.accent2, 6.0, 0.0)]))
            .test_support()
            .into_any_element();
    };
    let motion = sprite_motion(WORK_DOT, clock);
    let sprites = PulseSprites {
        size: (pulse::DOT_SIZE, pulse::DOT_SIZE),
        shape: (pulse::DOT.into(), col),
        motion,
        glow: glowing.then(|| {
            (
                pulse::DOT_GLOW.into(),
                t.accent2,
                motion,
                &pulse::DOT_GLOW_SPEC,
            )
        }),
        edge: None,
    };
    d.id(ids.1.clone())
        .relative()
        .children(sprites.sprites())
        .test_support()
        .into_any_element()
}

/// The needs-input ring dot after the name. With a pulse clock it pulses like a block
/// (`blockPulse`) as sprites; otherwise its glow is static. `ids` are its static and
/// its pulsing element's.
fn wait_ring(
    clock: Option<PulseClock>,
    ids: (&SharedString, &SharedString),
    t: &RailTheme,
    x: &Derived,
) -> AnyElement {
    let waiting = t.waiting;
    let size = pulse::RING_SIZE;
    let d = div().flex_none().size(px(size)).ml(px(-2.));
    let Some(clock) = clock else {
        return d
            .id(ids.0.clone())
            .rounded_full()
            .bg(hsla(waiting))
            .shadow(vec![glow(x.wait_ring, 0.0, 2.0), glow(waiting, 10.0, 0.0)])
            .test_support()
            .into_any_element();
    };
    let sprites = PulseSprites {
        size: (size, size),
        shape: (pulse::RING.into(), waiting),
        motion: sprite_motion(BLOCK_SHAPE, clock),
        glow: Some((
            pulse::RING_GLOW.into(),
            waiting,
            sprite_motion(BLOCK_GLOW, clock),
            &pulse::RING_GLOW_SPEC,
        )),
        edge: Some((pulse::RING_EDGE.into(), x.wait_ring, pulse::RING_EDGE_WIDTH)),
    };
    d.id(ids.1.clone())
        .relative()
        .children(sprites.sprites())
        .test_support()
        .into_any_element()
}

/// The health monitor's `!` badge.
fn health_glyph(v: &GlyphView, t: &RailTheme) -> Div {
    let bg = match v.tone {
        GlyphTone::Warn => t.busy,
        GlyphTone::Error => t.urgent,
    };
    div()
        .flex_none()
        .size(px(13.))
        .rounded_full()
        .bg(hsla(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.5))
        .line_height(px(9.5))
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(hsla(t.bg0))
        .child("!")
}

/// The collapsed header's per-worktree dots, then "+N".
fn dot_strip(p: &GroupProps, t: &RailTheme, m: &RailMetrics) -> Div {
    let stats = &p.group.summary_stats;
    let dots = stats.dots.iter().enumerate().map(|(i, s)| {
        let focused = stats.focused_dot == Some(i);
        summary_dot(*s, focused, t)
    });
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(m.dots_row))
        .mt(px(m.dots_margin_t))
        .pl(px(1.))
        .children(dots)
        .when(stats.overflow > 0, |d| {
            d.child(
                div()
                    .ml(px(2.))
                    .text_size(px(10.))
                    .line_height(px(10.))
                    .text_color(hsla(t.tx3))
                    .child(format!("+{}", stats.overflow)),
            )
        })
}

fn summary_dot(s: DotState, focused: bool, t: &RailTheme) -> Div {
    let size = if focused { 8.0 } else { 6.0 };
    let color = state_color(t, s);
    let d = div().relative().flex_none().size(px(size)).rounded_full();
    let d = match s {
        DotState::Brokered => d.border_1().border_dashed().border_color(hsla(t.waiting)),
        DotState::Terminated => d.bg(hsla(color)).opacity(0.45),
        _ => d.bg(hsla(color)),
    };
    if !focused {
        return d;
    }
    // "You are here": a ring 2px outside the dot (an outline in the CSS, so it takes no
    // layout space).
    d.mx(px(2.)).child(
        div()
            .absolute()
            .left(px(-3.5))
            .top(px(-3.5))
            .size(px(15.))
            .rounded_full()
            .map(|d| border_px(d, 1.5))
            .border_color(hsla(t.sel_ring)),
    )
}

// ── Body and lanes ───────────────────────────────────────────────────────────

fn body(p: &GroupProps, c: &Ctx<'_>) -> Stateful<Div> {
    let (g, t, m) = (&p.group, c.t, c.m);
    let wash = if g.is_active {
        c.x.active_body_wash
    } else {
        TRANSPARENT
    };
    let content: Vec<AnyElement> = if g.lanes.is_empty() {
        vec![div()
            .h(px(m.empty_row))
            .pt(px(2.))
            .pb(px(8.))
            .pl(px(4.))
            .text_size(px(11.5))
            .line_height(px(m.empty_row - 10.))
            .text_color(hsla(t.tx3))
            .child(if g.loading {
                "Loading…"
            } else {
                "No worktrees"
            })
            .into_any_element()]
    } else {
        g.lanes
            .iter()
            .zip(&c.c.lanes)
            .enumerate()
            .map(|(i, (lane, labels))| {
                let row = LaneRow {
                    lane,
                    labels,
                    selected: p.selected.as_deref() == Some(lane.name.as_str()),
                    glyph: p.lane_glyphs.get(i).and_then(Option::as_ref),
                };
                lane_row(&row, c)
            })
            .collect()
    };
    div()
        .id(c.c.ids.body.clone())
        .role(Role::List)
        .aria_label(c.c.names.body.clone())
        .relative()
        .flex()
        .flex_col()
        .pt(px(m.lanes_pad_t))
        .pb(px(m.lanes_pad_b))
        .pl(px(17.))
        .pr(px(4.))
        .rounded_b(px(RADIUS))
        .bg(hsla(wash))
        // The spine in the project's hue down the left of its lanes.
        .child(
            div()
                .absolute()
                .left(px(4.))
                .top(px(6.))
                .bottom(px(6.))
                .w(px(3.))
                .rounded(px(2.))
                .bg(hsla(c.c.pal.spine)),
        )
        .children(content)
}

/// The status-light block (`.wt-block`). A lane that needs input glows; with a pulse
/// clock it pulses instead (`blockPulse`: opacity 1 → 0.55 and the glow fading in, then
/// back), as sprites that replace the static glow as the CSS animation does. While Ctrl
/// is held it carries the lane's jump number, above the sprites.
fn status_block(
    lane: &LaneModel,
    labels: &LaneLabels,
    clock: Option<PulseClock>,
    c: &Ctx<'_>,
) -> AnyElement {
    let t = c.t;
    let s = lane.block_state;
    let color = state_color(t, s);
    let hint = labels.hint.map(|n| {
        div()
            .id(labels.hint_id.clone())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            // Bold digits from the UI font: only JetBrains Mono Regular is bundled, and
            // a bold mono falls back to a system face.
            .text_size(px(10.))
            .line_height(px(10.))
            .font_weight(FontWeight::BOLD)
            .text_color(hsla(t.bg0))
            .child(n.to_string())
            .test_support()
    });
    let attn = !lane.terminated && block_animates(lane.attn);
    let pulsing = !matches!(
        s,
        DotState::Offline | DotState::Terminated | DotState::Brokered | DotState::Working
    ) && attn;
    if let (true, Some(clock)) = (pulsing, clock) {
        // The block stretches with its lane card, whose height the metrics fix.
        let h = lane_height(lane, c.m);
        let g = pulse::block_glow_spec(BLOCK_W, h);
        let sprites = PulseSprites {
            size: (BLOCK_W, h),
            shape: (pulse::block(BLOCK_W, h), color),
            motion: sprite_motion(BLOCK_SHAPE, clock),
            glow: Some((
                pulse::block_glow(BLOCK_W, h),
                color,
                sprite_motion(BLOCK_GLOW, clock),
                &g,
            )),
            edge: None,
        };
        return div()
            .id(labels.block_pulse.clone())
            .relative()
            .flex_none()
            .w(px(BLOCK_W))
            .children(sprites.sprites())
            .children(hint)
            // The stale dim composes with the pulse's alpha (a CSS filter there).
            .when(lane.stale, |d| d.opacity(0.5))
            .test_support()
            .into_any_element();
    }
    let d = div()
        .id(labels.block.clone())
        .relative()
        .flex_none()
        .w(px(BLOCK_W))
        .rounded(px(pulse::BLOCK_RADIUS))
        .children(hint);
    let mut d = match s {
        DotState::Offline => d.bg(hsla(color)),
        DotState::Terminated => d.bg(hsla(color)).opacity(0.45),
        DotState::Brokered => d
            .bg(hsla(c.x.waiting_wash))
            .map(|d| border_px(d, 1.5))
            .border_dashed()
            .border_color(hsla(t.waiting)),
        DotState::Working => d.bg(hsla(color)).shadow(vec![glow(t.accent2, 9.0, -1.0)]),
        _ => {
            let shadow = if attn {
                glow(color, 10.0, 0.0)
            } else {
                glow(color, 8.0, -2.0)
            };
            d.bg(hsla(color)).shadow(vec![shadow])
        }
    };
    if lane.stale {
        d = d.opacity(0.5);
    }
    d.test_support().into_any_element()
}

/// One lane as its group shows it.
struct LaneRow<'a> {
    lane: &'a LaneModel,
    labels: &'a LaneLabels,
    selected: bool,
    glyph: Option<&'a GlyphView>,
}

/// A lane's open-folder, shell and diff buttons (`.lane-actions`): named for assistive
/// technology, and keyboard stops while the keyboard is in the rail.
fn lane_actions(row: &LaneRow<'_>, c: &Ctx<'_>) -> Div {
    let shell = labels::shell_label();
    let (t, h, l) = (c.t, c.h, row.labels);
    let (k, n) = (c.c.key.clone(), l.name.clone());
    let focus = c.lane_focus.and_then(|f| f.get(n.as_ref()));
    let button = |id: &SharedString, icon_name, tooltip, name: &SharedString| {
        act_button(id.clone(), icon_name, 13., tooltip, false, t)
            .role(Role::Button)
            .aria_label(name.clone())
    };
    let stop = |e, handle: Option<&FocusHandle>| match handle {
        Some(h) => a11y::tab_stop(e, h, c.ring),
        None => e,
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(1.))
        .child(stop(
            button(&l.folder, "folder-open", "Open folder", &l.folder_name)
                .on_click(h.act({
                    let (k, n) = (k.clone(), n.clone());
                    move |m, cx| m.open_lane(&k, &n, OpenTarget::Folder, cx)
                }))
                .test_support(),
            focus.map(|f| &f.folder),
        ))
        .child(stop(
            button(&l.shell, "square-terminal", shell, &l.shell_name)
                .on_click(h.act({
                    let (k, n) = (k.clone(), n.clone());
                    move |m, cx| m.open_lane(&k, &n, OpenTarget::Shell, cx)
                }))
                .test_support(),
            focus.map(|f| &f.shell),
        ))
        .child(stop(
            button(&l.diff, "file-diff", "View diff", &l.diff_name)
                .on_click(h.click(move |r, cx| r.open_diff(&k, &n, cx)))
                .test_support(),
            focus.map(|f| &f.diff),
        ))
}

/// A lane: its status block beside its card. Only an available worktree selects, and
/// only it has a menu (there is nothing to restart behind a missing path).
fn lane_row(row: &LaneRow<'_>, c: &Ctx<'_>) -> AnyElement {
    let (lane, l) = (row.lane, row.labels);
    let ok = lane.status == WorktreeStatus::Available;
    // The selected lane never pulses: you are already looking at it.
    let block_clock = c.clock.filter(|_| block_pulses(lane, row.selected));
    let body = div()
        .id(l.body.clone())
        .flex()
        .gap(px(9.))
        .group(LANE_GROUP)
        .when(!ok, |d| d.opacity(0.6))
        .child({
            let block = status_block(lane, l, block_clock, c);
            if lane.terminated {
                titled_box(block, l.status_tip.clone(), TERMINATED_LABEL).into_any_element()
            } else {
                block
            }
        })
        .child(lane_card(row, c));
    let body = if ok {
        let (k, n) = (c.c.key.clone(), l.name.clone());
        let (h2, k2, n2) = (c.h.clone(), k.clone(), n.clone());
        let (me, hovered) = (c.me.clone(), l.name.clone());
        body.cursor_pointer()
            // Only an available lane runs a marquee, so only it tracks the hover, and only
            // while marquees run at all.
            .when(c.marquees, |d| {
                d.on_hover(move |on, _, cx| {
                    let _ = me.update(cx, |g, cx| g.lane_hover(&hovered, *on, cx));
                })
            })
            .on_click(c.h.act(move |m, cx| m.select_lane(&k, &n, cx)))
            .context_menu(move |menu, _, cx| h2.worktree_menu(menu, &k2, &n2, cx))
            .into_any_element()
    } else {
        body.into_any_element()
    };
    // A list item named by its worktree (GPUI exposes no plain text, so the lane needs a
    // node to be read at all); its body is the click target.
    div()
        .id(l.row.clone())
        .role(Role::ListItem)
        .aria_label(l.name.clone())
        .aria_selected(row.selected)
        .mb(px(c.m.lane_margin_b))
        .child(body)
        .test_support()
        .into_any_element()
}

/// A lane's card: the head row, then the meta, task, branch and build rows it has.
fn lane_card(row: &LaneRow<'_>, c: &Ctx<'_>) -> Div {
    let (lane, l, t, m) = (row.lane, row.labels, c.t, c.m);
    let ok = lane.status == WorktreeStatus::Available;
    let rows = lane_rows(lane);
    let act = lane.activity.as_ref();
    let mut card = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(m.lane_gap))
        .border_1()
        .rounded(px(RADIUS))
        .px(px(11.))
        .py(px(m.lane_pad_y));
    card = if row.selected {
        card.bg(hsla(t.bg3))
            .border_color(hsla(c.x.lane_sel_border))
            .shadow(vec![inset_left(t.sel_mark, 3.0)])
    } else {
        card.bg(hsla(t.bg2)).border_color(hsla(t.line))
    };
    // A hovered lane lifts (only the interactive ones).
    if ok {
        let lift = c.x.lane_hover_border;
        card = card.group_hover(LANE_GROUP, move |s| {
            s.bg(hsla(t.bg3)).border_color(hsla(lift))
        });
    }
    if lane.terminated {
        card = card.opacity(0.6);
    }
    card = card.child(lane_head(row, c));
    if rows.meta {
        let tag = drive_tag(lane.drive.as_ref(), lane.session_state);
        let stage = act
            .and_then(|a| a.workflow.as_ref())
            .zip(l.stage.clone())
            .filter(|_| ok);
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(m.lane_meta_row))
                .min_w_0()
                .when_some(tag, |d, tag| {
                    d.child(titled(
                        drive_chip(&tag, c),
                        l.drive_tip.clone(),
                        tag.title.clone(),
                    ))
                })
                .when_some(stage, |d, (w, text)| {
                    let chip = stage_chip(w, text, c);
                    d.child(match &l.stage_title {
                        Some(title) => {
                            titled(chip, l.stage_tip.clone(), title.clone()).into_any_element()
                        }
                        None => chip.into_any_element(),
                    })
                }),
        );
    }
    // This lane's marquee, when its title and branch run as one; every other lane's rows
    // stay ellipsized exactly as they were.
    let mq = c
        .marquee
        .as_ref()
        .filter(|m| m.lane == l.name)
        .map(|m| m.clock);
    if let Some(title) = l.task_title.clone().filter(|_| rows.task) {
        let row = div()
            .h(px(m.lane_task_row))
            .line_height(px(m.lane_task_row))
            .text_size(px(11.5))
            .text_color(hsla(t.tx1));
        card = card.child(match mq {
            Some(clock) => row.min_w_0().child(marquee::marquee(title, clock)),
            None => row.truncate().child(title),
        });
    }
    if let Some(branch) = l.branch.clone().filter(|_| rows.branch) {
        let row = div()
            .h(px(m.lane_branch_row))
            .line_height(px(m.lane_branch_row))
            .font_family(MONO_FONT)
            .text_size(px(9.5))
            .text_color(hsla(t.tx3))
            .opacity(0.9);
        card = card.child(match mq {
            Some(clock) => row.min_w_0().child(marquee::marquee(branch, clock)),
            None => row.truncate().child(branch),
        });
    }
    if let Some(build) = act.and_then(|a| a.build.as_ref()).filter(|_| rows.build) {
        card = card.child(build_bar(build, t));
    }
    card
}

/// A lane card's head row: provider glyph, name, health glyph, task number, status,
/// work dot and the open buttons.
fn lane_head(row: &LaneRow<'_>, c: &Ctx<'_>) -> Div {
    let (lane, l, t, m) = (row.lane, row.labels, c.t, c.m);
    let ok = lane.status == WorktreeStatus::Available;
    let working = lane.activity.as_ref().is_some_and(|a| a.working);
    div()
        .flex()
        .items_center()
        .gap(px(9.))
        .h(px(m.lane_head_row))
        .min_w_0()
        .child(
            svg()
                .flex_none()
                .path(provider_glyph(lane.cli))
                .size(px(14.))
                .text_color(hsla(t.tx1)),
        )
        .child(titled(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(t.tx1))
                .child(l.name.clone()),
            l.name_tip.clone(),
            lane_name_title(lane),
        ))
        .when_some(row.glyph, |d, v| {
            // On a lane the glyph is a button: Settings at its Health section.
            let glyph = div()
                .id(l.health.clone())
                .role(Role::Button)
                .aria_label(crate::settings::health_rows::glyph_label(v.count))
                .flex_none()
                .rounded_full()
                .cursor_pointer()
                .tooltip({
                    let title: SharedString = v.title.clone().into();
                    move |w, cx| Tooltip::new(title.clone()).build(w, cx)
                })
                .on_click(c.h.click(|r, cx| r.open_health(cx)))
                .child(health_glyph(v, t))
                .test_support();
            let focus = c
                .lane_focus
                .and_then(|f| f.get(l.name.as_ref()))
                .map(|f| &f.health);
            d.child(match focus {
                Some(h) => a11y::tab_stop(glyph, h, c.ring),
                None => glyph,
            })
        })
        .when_some(l.task_id.clone(), |d, id| {
            d.child(
                div()
                    .flex_none()
                    .font_family(MONO_FONT)
                    .text_size(px(10.))
                    .text_color(hsla(t.tx3))
                    .child(id),
            )
        })
        .when(lane.session_state.is_none() && !ok, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(hsla(t.tx3))
                    .child(status_label(lane.status)),
            )
        })
        .when(working, |d| {
            let color = if lane.building { t.accent2 } else { t.busy };
            let dot = work_dot(
                Some(color),
                lane.building,
                c.clock,
                (&row.labels.dot, &row.labels.dot_pulse),
                t,
            );
            d.child(titled_box(
                dot,
                l.work_tip.clone(),
                work_title(lane.building),
            ))
        })
        .when(ok, |d| d.child(lane_actions(row, c)))
}

/// The lane's drive badge (driven) or chip (driver).
fn drive_chip(tag: &DriveTag, c: &Ctx<'_>) -> Div {
    let (t, x, pal) = (c.t, c.x, &c.c.pal);
    let base = div()
        .flex_none()
        .max_w(relative(0.45))
        .h_full()
        .flex()
        .items_center()
        .px(px(7.))
        .rounded(px(4.))
        .border_1()
        .text_size(px(9.5))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .child(tag.text.clone());
    match tag.style {
        DriveTagStyle::Chip => base.text_color(hsla(t.tx2)).border_color(hsla(t.line)),
        DriveTagStyle::Badge { kind, paused } => {
            let d = match kind {
                DriveKind::Driven => base
                    .text_color(hsla(pal.proj))
                    .bg(hsla(pal.badge_bg))
                    .border_color(hsla(pal.badge_border)),
                DriveKind::Deciding => base
                    .text_color(hsla(t.waiting))
                    .border_dashed()
                    .border_color(hsla(x.deciding_border)),
                DriveKind::Escalated => base
                    .text_color(hsla(t.waiting))
                    .bg(hsla(x.waiting_wash))
                    .border_color(hsla(t.waiting)),
            };
            // `dotted` has no GPUI border style; paused reads through the fade.
            if paused {
                d.opacity(0.75).border_dashed()
            } else {
                d
            }
        }
    }
}

/// The workflow stage chip (`.lane-stage` and its tones); `text` is its upper-cased
/// label.
fn stage_chip(w: &WorkflowState, text: SharedString, c: &Ctx<'_>) -> Div {
    let (t, x) = (c.t, c.x);
    let (fg, bg, border, dashed) = match stage_chip_tone(Some(w)) {
        StageTone::Gate => (t.urgent, x.gate_bg, x.gate_border, false),
        StageTone::Done => (t.tx3, TRANSPARENT, t.line, false),
        StageTone::Warn => (t.busy, x.warn_bg, x.warn_border, false),
        StageTone::Stale => (t.tx3, TRANSPARENT, t.line, true),
        StageTone::Default | StageTone::None => {
            (t.accent_text, t.accent_dim, x.stage_border, false)
        }
    };
    div()
        .flex_shrink(1.)
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .px(px(7.))
        .rounded(px(4.))
        .border_1()
        .when(dashed, |d| d.border_dashed())
        .border_color(hsla(border))
        .bg(hsla(bg))
        .text_color(hsla(fg))
        .text_size(px(9.5))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        // `text-transform: uppercase`; GPUI has no letter-spacing, so the 0.05em is lost.
        .child(text)
}

/// The UBT build bar: label and percent, the track, then actions and ETA.
fn build_bar(b: &BuildProgress, t: &RailTheme) -> Div {
    let failed = b.state == BuildState::Failed;
    let fill = match b.state {
        BuildState::Failed => t.urgent,
        BuildState::Succeeded => t.idle,
        BuildState::Running => t.accent2,
    };
    let eta = format_eta(b.eta_secs.map(f64::from))
        .map(|e| format!("{e} left"))
        .unwrap_or_default();
    let row = || {
        div()
            .flex()
            .justify_between()
            .gap(px(6.))
            .h(px(12.))
            .text_size(px(10.))
            .line_height(px(12.))
            .text_color(hsla(t.tx3))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .mt(px(1.))
        .w_full()
        .min_w_0()
        .child(
            row()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(hsla(t.tx2))
                        .font_weight(FontWeight::MEDIUM)
                        .child(b.label.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(if failed { t.urgent } else { t.accent2 }))
                        .child(format!("{}%", b.percent)),
                ),
        )
        .child(
            div()
                .h(px(5.))
                .rounded(px(3.))
                .bg(hsla(t.bg3))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(f32::from(b.percent.min(100)) / 100.0))
                        .rounded(px(3.))
                        .bg(hsla(fill)),
                ),
        )
        .child(row().child(format_actions(b.done, b.total)).child(eta))
}

// ── Drag preview ─────────────────────────────────────────────────────────────

// ── Drag preview ─────────────────────────────────────────────────────────────

/// The lifted copy of a dragged group's header (`ProjectGroupOverlay`): a one-row chip
/// (tile and name) raised a surface on a soft shadow, centred in a box the size of the
/// grabbed header so its centre is the header's. GPUI draws it at the pointer, offset by
/// where the header was grabbed.
///
/// GPUI paints the active drag after everything else, so a line drawn in the list would
/// sit under the copy, which often hovers right over the gap. The earlier TypeScript line sat above
/// it; to match, the copy draws the line again, on top, at the same window position.
#[derive(Default)]
pub struct DragPreview {
    pub group: Option<Arc<GroupModel>>,
    /// The grabbed header's size.
    pub width: f32,
    pub height: f32,
    /// Where the header was grabbed, from its top-left (GPUI's cursor offset).
    pub grab: (f32, f32),
    pub rail: Option<WeakEntity<RailView>>,
}

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(g) = self.group.clone() else {
            return div().id(ids::DRAG_PREVIEW).test_support();
        };
        let t = RailTheme::of(cx);
        // The line, from the copy's own origin (the pointer less the grab offset).
        let line = self
            .rail
            .as_ref()
            .and_then(|r| r.upgrade())
            .and_then(|rail| rail.read(cx).drop_line_in_window(cx))
            .map(|(y, left, width)| {
                let mouse = window.mouse_position();
                let origin = (
                    f32::from(mouse.x) - self.grab.0,
                    f32::from(mouse.y) - self.grab.1,
                );
                crate::rail::drop_line_bar(t)
                    .id(ids::DROP_LINE_OVER)
                    .top(px(y - origin.1 - 1.))
                    .left(px(left + 4. - origin.0))
                    .w(px((width - 8.).max(0.)))
                    .test_support()
            });
        let m = rail_metrics();
        let pal = ProjectPalette::for_key(&g.key, t);
        let (bg, border) = if g.is_active {
            (t.derived().preview_active_bg, t.sel_edge)
        } else {
            (t.bg3, t.line)
        };
        let lift = if t.dark {
            Rgba::new(0.0, 0.0, 0.0, 0.45)
        } else {
            Rgba::new(15.0 / 255.0, 30.0 / 255.0, 25.0 / 255.0, 0.16)
        };
        let chip_h = m.head_row + 14.0;
        let chip = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(chip_h))
            .pl(px(12.))
            .pr(px(10.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(hsla(border))
            .bg(hsla(bg))
            .shadow(vec![BoxShadow {
                color: hsla(lift),
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .cursor_grabbing()
            .child(monogram_tile(
                project_monogram(&g.key).into(),
                pal.tile_bg(bg),
                &pal,
                m,
            ))
            .child(project_name(g.key.clone().into(), g.is_active, t.tx1))
            // The active project's pill, centred on the chip's one row.
            .when(g.is_active, |d| {
                d.child(active_pill((chip_h - 2.0 - m.head_row) / 2.0, m, t))
            });
        div()
            .id(ids::DRAG_PREVIEW)
            .flex()
            .flex_col()
            .justify_center()
            .w(px(self.width))
            .h(px(self.height))
            .font_family(crate::assets::UI_FONT)
            .child(chip)
            .children(line)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use gpui_kit::component::ThemeMode;
    use keitora_demo::Demo;
    use keitora_surfaces::clock::FixedClock;
    use keitora_surfaces::ManualTimer;
    use keitora_surfaces::TaskRef;

    use crate::store::{initial_reads, load_all, RailStore};

    /// The large scenario's active group (twelve lanes), as the store gives it.
    fn active_props() -> GroupProps {
        let m = Demo::named("large", Arc::new(ManualTimer::new())).unwrap();
        let mut s = RailStore::new(Arc::new(FixedClock::new(m.now_ms())), m.user_home());
        s.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        s.props()
            .iter()
            .find(|p| p.group.is_active)
            .unwrap()
            .clone()
    }

    /// `p` with its group edited.
    fn edit(p: &GroupProps, f: impl FnOnce(&mut GroupModel)) -> GroupProps {
        let mut g = (*p.group).clone();
        f(&mut g);
        GroupProps {
            group: Arc::new(g),
            ..p.clone()
        }
    }

    /// A cache brought up to `new` holds what a fresh one would.
    fn assert_fresh(c: &Cache, new: &GroupProps) {
        let fresh = Cache::new(new, RailTheme::for_mode(ThemeMode::Dark));
        assert_eq!(c.lanes, fresh.lanes);
        assert_eq!(c.head, fresh.head);
        assert_eq!((&c.path, &c.ago), (&fresh.path, &fresh.ago));
    }

    #[test]
    fn new_props_rebuild_only_the_lanes_whose_labels_changed() {
        let a = active_props();
        let n = a.group.lanes.len();
        assert!(n >= 8, "{n} lanes");
        let mut c = Cache::new(&a, RailTheme::for_mode(ThemeMode::Dark));
        // What the labels don't read (a lane starts working): none rebuilt.
        let b = edit(&a, |g| g.lanes[0].working = !g.lanes[0].working);
        assert_eq!(c.update(&a, &b), 0);
        assert_fresh(&c, &b);
        // One lane's task changes: that lane alone.
        let d = edit(&b, |g| {
            g.lanes[2].task = Some(TaskRef {
                id: 99,
                title: "renamed".into(),
            })
        });
        assert_eq!(c.update(&b, &d), 1);
        assert_fresh(&c, &d);
        // The lane numbers show: every lane given a number.
        let e = GroupProps {
            hints: true,
            ..d.clone()
        };
        let numbered = lane_hint_badges(&e.group.lanes)
            .iter()
            .filter(|(_, b)| *b <= 9)
            .count();
        assert!(numbered > 0);
        assert_eq!(c.update(&d, &e), numbered);
        assert_fresh(&c, &e);
        // A lane gone and two swapped: the rest are found by name and kept.
        let f = edit(&e, |g| {
            g.lanes.remove(n - 1);
            g.lanes.swap(n - 3, n - 2);
        });
        let moved = c.update(&e, &f);
        assert_fresh(&c, &f);
        assert!(moved <= 2, "{moved} rebuilt");
        // An expand and a new subtitle re-derive the header and subtitle.
        let g = GroupProps {
            expanded: !f.expanded,
            ago: Some("9h".into()),
            path: "~/x/proj".into(),
            ..f.clone()
        };
        assert_eq!(c.update(&f, &g), 0);
        assert_fresh(&c, &g);
    }

    #[test]
    fn header_actions_show_on_menu_drag_or_keyboard() {
        assert!(!actions_shown(false, false, false), "hidden until hovered");
        assert!(actions_shown(true, false, false));
        assert!(actions_shown(false, true, false));
        assert!(
            actions_shown(false, false, true),
            "a focused control shows them"
        );
    }

    #[test]
    fn group_names_follow_react_and_the_stats() {
        let p = active_props();
        let n = GroupNames::new(&p.group);
        let k = p.group.key.as_str();
        assert_eq!(
            n.toggle.as_ref(),
            group_aria_label(k, &p.group.summary_stats)
        );
        assert_eq!(n.reorder.as_ref(), format!("Reorder {k}"));
        assert_eq!(n.add.as_ref(), format!("New worktree in {k}"));
        assert_eq!(n.more.as_ref(), format!("{k} actions"));
        assert_eq!(n.body.as_ref(), format!("{k} worktrees"));
        // The toggle's name is re-derived when the counts change.
        let mut c = Cache::new(
            &p,
            RailTheme::for_mode(gpui_kit::component::ThemeMode::Dark),
        );
        let busier = edit(&p, |g| g.summary_stats.busy += 3);
        c.update(&p, &busier);
        assert_eq!(
            c.names.toggle.as_ref(),
            group_aria_label(k, &busier.group.summary_stats)
        );
    }

    #[test]
    fn the_palette_cache_follows_every_change_of_look() {
        let a = active_props();
        let key = a.group.key.clone();
        for from in ThemeKey::ALL {
            for to in ThemeKey::ALL {
                let mut c = Cache::new(&a, RailTheme::for_key(from));
                let t = RailTheme::for_key(to);
                assert_eq!(c.follow_theme(&key, t), from != to, "{from:?} -> {to:?}");
                assert_eq!(c.theme, to);
                assert_eq!(
                    c.pal,
                    ProjectPalette::for_key(&key, t),
                    "{from:?} -> {to:?}"
                );
                assert!(
                    !c.follow_theme(&key, t),
                    "a second look at {to:?} is a no-op"
                );
            }
        }
    }

    #[test]
    fn states_map_to_the_css_colours() {
        let t = RailTheme::dark();
        assert_eq!(state_color(&t, DotState::Working), t.accent2);
        assert_eq!(state_color(&t, DotState::Brokered), t.waiting);
        assert_eq!(state_color(&t, DotState::Terminated), t.offline);
        assert_eq!(state_color(&t, DotState::Idle), t.idle);
    }

    #[test]
    fn status_labels_and_glyphs() {
        assert_eq!(status_label(WorktreeStatus::NotGit), "not a git worktree");
        assert_eq!(status_label(WorktreeStatus::Available), "");
        assert_eq!(
            provider_glyph(CliKind::Antigravity).as_ref(),
            "keitora/antigravity.svg"
        );
    }
}
