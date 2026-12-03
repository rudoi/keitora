//! The perf overlay (`PerfOverlay.tsx`): a panel over the stage breaking CPU, memory and
//! disk IO down by project, worktree and process, live from the backend sampler.
//!
//! It exists only while open (React mounts it only while open), so sort, collapse and
//! expansion reset on close, and dropping it drops its lease guard. It reads the snapshot
//! once on open and again on every `Event::PerfSnapshot`, notifying once per sample; the
//! shell draws it cached, so nothing else re-renders it.
//!
//! **Departure:** GPUI has no `position: sticky`, so the title row, the machine stats and
//! the column header are a fixed head outside the scrolling rows (React scrolls the head
//! away and keeps only the column header sticky).

pub mod view;

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::perf_overlay::view::{
    build_perf_view, mem_fraction, name_of, next_sort, sparkline_points, toggle_in_set, PerfSort,
    PerfSortDir, PerfSortKey, PerfView, DEFAULT_PERF_SORT,
};
use futures::StreamExt;
use gpui_kit::base::TestTextExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    canvas, div, percentage, point, px, relative, svg, AnyElement, BoxShadow, ClickEvent, Context,
    ElementId, EventEmitter, FontWeight, Hsla, PathBuilder, Render, ScrollHandle, SharedString,
    StyleRefinement, Task, TestSupportExt, Transformation, Window,
};
use keitora_surfaces::format::{format_bytes, format_cpu, format_rate};
use keitora_surfaces::perf::{
    PerfMachine, PerfProc, PerfRow, PerfRowKind, PerfSnapshot, HISTORY_LEN,
};
use keitora_surfaces::{Event, Keitora, PerfLease};

use crate::assets::{icon, MONO_FONT};
use crate::ids;
use crate::theme::{hsla, RailTheme};

const SPARK_W: f32 = 64.;
const SPARK_H: f32 = 18.;
/// CPU sparklines never scale below 5 %, so an idle row reads flat rather than noisy.
const CPU_SPARK_FLOOR: f32 = 5.;
const INFERRED_TITLE: &str = "attributed by path, not by pane";
const SHARE_TITLE: &str = "Share of CPU attributed to a known owner (not Other)";
/// The metric columns' widths (`minmax(0,1fr) 118px 118px 64px`).
const METRIC_W: f32 = 118.;
const IO_W: f32 = 64.;

const COLUMNS: [(PerfSortKey, &str, &str); 4] = [
    (PerfSortKey::Name, "name", "Name"),
    (PerfSortKey::Cpu, "cpu", "CPU"),
    (PerfSortKey::Mem, "mem", "Mem"),
    (PerfSortKey::Io, "io", "IO"),
];

pub struct PerfOverlay {
    _lease: PerfLease,
    snapshot: Option<PerfSnapshot>,
    sort: PerfSort,
    /// Collapsed project row keys; empty means every project is open.
    collapsed: BTreeSet<String>,
    /// Worktree and `other` row keys showing their processes.
    expanded: BTreeSet<String>,
    scroll: ScrollHandle,
    _events: Task<()>,
    #[cfg(test)]
    renders: u64,
}

/// What the overlay asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PerfOverlayEvent {
    Close,
    /// Focus a Session by its resolved project name and worktree name.
    FocusSession {
        project: String,
        worktree: String,
    },
}

impl EventEmitter<PerfOverlayEvent> for PerfOverlay {}

/// The style the shell draws the cached overlay with: an absolute layer over the body.
pub fn cached_style() -> StyleRefinement {
    StyleRefinement::default().absolute().inset_0()
}

impl PerfOverlay {
    /// Take a perf lease, held while the overlay lives, then read the snapshot once
    /// (React's mount read). An earlier close's lease was released when it dropped, so the
    /// first read can't see its samples.
    pub fn new(keitora: Keitora, cx: &mut Context<Self>) -> Self {
        let perf = Arc::clone(&keitora.perf);
        let lease = perf.perf_watch();
        let mut events = keitora.subscribe();
        let events = cx.spawn(async move |this, cx| {
            if let Ok(s) = perf.perf_snapshot().await {
                if this.update(cx, |o, cx| o.set_snapshot(s, cx)).is_err() {
                    return;
                }
            }
            while let Some(ev) = events.next().await {
                if !matches!(ev, Event::PerfSnapshot) {
                    continue;
                }
                let Ok(s) = perf.perf_snapshot().await else {
                    continue;
                };
                if this.update(cx, |o, cx| o.set_snapshot(s, cx)).is_err() {
                    return;
                }
            }
        });
        PerfOverlay {
            _lease: lease,
            snapshot: None,
            sort: DEFAULT_PERF_SORT,
            collapsed: BTreeSet::new(),
            expanded: BTreeSet::new(),
            scroll: ScrollHandle::new(),
            _events: events,
            #[cfg(test)]
            renders: 0,
        }
    }

    fn set_snapshot(&mut self, s: Option<PerfSnapshot>, cx: &mut Context<Self>) {
        if self.snapshot != s {
            self.snapshot = s;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    #[cfg(test)]
    pub fn sort(&self) -> PerfSort {
        self.sort
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> Option<&PerfSnapshot> {
        self.snapshot.as_ref()
    }

    /// The expanded screenshot's state, in the drawn order: the second project collapsed,
    /// and Other's processes shown with the first project's first worktree that has
    /// processes attributed by path (so the `inferred` badge shows), else its first
    /// worktree. Needs a snapshot with two projects.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn demo_expand(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let snap = self.snapshot.as_ref().ok_or("no perf snapshot yet")?;
        let view = build_perf_view(&snap.rows, self.sort);
        let [first, second, ..] = view.groups.as_slice() else {
            return Err("the expanded demo needs two projects".into());
        };
        let worktree = first
            .worktrees
            .iter()
            .find(|w| w.inferred_count > 0)
            .or(first.worktrees.first())
            .ok_or("the first project has no worktree")?;
        self.collapsed = BTreeSet::from([second.project.key.clone()]);
        self.expanded = BTreeSet::from([worktree.key.clone(), "other".to_string()]);
        cx.notify();
        Ok(())
    }

    fn sort_by(&mut self, key: PerfSortKey, cx: &mut Context<Self>) {
        self.sort = next_sort(self.sort, key);
        cx.notify();
    }

    fn toggle_collapsed(&mut self, key: &str, cx: &mut Context<Self>) {
        self.collapsed = toggle_in_set(&self.collapsed, key);
        cx.notify();
    }

    fn toggle_expanded(&mut self, key: &str, cx: &mut Context<Self>) {
        self.expanded = toggle_in_set(&self.expanded, key);
        cx.notify();
    }
}

/// `{n} process(es)`, plus `, {m} attributed by path` when some were inferred.
fn row_title(row: &PerfRow) -> String {
    let procs = format!(
        "{} process{}",
        row.proc_count,
        if row.proc_count == 1 { "" } else { "es" }
    );
    if row.inferred_count > 0 {
        format!("{procs}, {} attributed by path", row.inferred_count)
    } else {
        procs
    }
}

/// A bar's width share: clamped to 0..1, non-finite as 0.
fn bar_fraction(f: f32) -> f32 {
    if f.is_finite() {
        f.clamp(0., 1.)
    } else {
        0.
    }
}

fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut gpui_kit::App) -> gpui_kit::AnyView {
    let text: SharedString = text.into();
    move |w, cx| Tooltip::new(text.clone()).build(w, cx)
}

/// How a row's values read: worktree and pinned rows dim to `tx-2`, processes to `tx-3`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    Project,
    Worktree,
    Proc,
    Pinned,
}

impl Tier {
    fn value(self, t: &RailTheme) -> Hsla {
        match self {
            Tier::Project => hsla(t.tx1),
            Tier::Worktree | Tier::Pinned => hsla(t.tx2),
            Tier::Proc => hsla(t.tx3),
        }
    }

    fn height(self) -> f32 {
        match self {
            Tier::Project => 32.,
            Tier::Proc => 22.,
            Tier::Worktree | Tier::Pinned => 28.,
        }
    }
}

/// A polyline of `values` in `color`, scaled to `max(values) ∨ floor`; nothing with
/// fewer than two points.
fn sparkline(values: Vec<f32>, floor: f32, color: Hsla) -> AnyElement {
    let max = values.iter().copied().fold(floor, f32::max);
    canvas(
        move |_, _, _| sparkline_points(&values, SPARK_W, SPARK_H, max, HISTORY_LEN),
        move |bounds, points, window, _| {
            if points.len() < 2 {
                return;
            }
            let mut path = PathBuilder::stroke(px(1.5));
            for (i, (x, y)) in points.into_iter().enumerate() {
                let p = bounds.origin + point(px(x), px(y));
                if i == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .w(px(SPARK_W))
    .h(px(SPARK_H))
    .flex_none()
    .into_any_element()
}

/// A metric cell: the sparkline (or an empty slot), the value, and a 2 px share bar under
/// both (process rows have neither sparkline nor bar).
fn metric_cell(
    text: String,
    fraction: f32,
    spark: Option<(Vec<f32>, f32)>,
    fill: Hsla,
    tier: Tier,
    t: &RailTheme,
) -> AnyElement {
    let proc = tier == Tier::Proc;
    let slot = match spark {
        Some((values, floor)) => sparkline(values, floor, fill),
        None => div()
            .w(px(SPARK_W))
            .h(px(if proc { 16. } else { SPARK_H }))
            .flex_none()
            .into_any_element(),
    };
    let top = div().flex().items_center().gap(px(6.)).child(slot).child(
        div()
            .flex_1()
            .min_w_0()
            .text_right()
            .whitespace_nowrap()
            .text_color(tier.value(t))
            .child(text.clone())
            .test_text(text),
    );
    let bar = (!proc).then(|| {
        div()
            .h(px(2.))
            .w_full()
            .rounded(px(1.))
            .bg(hsla(t.bg3))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(bar_fraction(fraction)))
                    .rounded(px(1.))
                    .bg(fill),
            )
    });
    div()
        .w(px(METRIC_W))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(top)
        .children(bar)
        .into_any_element()
}

/// IO: `read + write` as a rate, or `—` when idle, titled with the split.
fn io_cell(id: ElementId, read: u64, write: u64, tier: Tier, t: &RailTheme) -> AnyElement {
    let sum = read + write;
    let text = if sum > 0 {
        format_rate(sum as f64)
    } else {
        "—".to_string()
    };
    let title = format!(
        "read {} · write {}",
        format_rate(read as f64),
        format_rate(write as f64)
    );
    let color = if tier == Tier::Proc {
        hsla(t.tx3)
    } else {
        hsla(t.tx2)
    };
    div()
        .id(id)
        .w(px(IO_W))
        .flex_none()
        .text_right()
        .whitespace_nowrap()
        .text_color(color)
        .tooltip(tooltip(title))
        .child(text.clone())
        .test_text(text)
        .into_any_element()
}

/// One table row: the name cell, then CPU, Mem and IO.
fn grid_row(
    id: ElementId,
    tier: Tier,
    title: Option<String>,
    t: &RailTheme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let row = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(6.))
        .min_h(px(tier.height()))
        .rounded(px(6.))
        .hover(|s| s.bg(hsla(t.bg2)));
    let row = if tier == Tier::Proc {
        row.text_size(px(11.))
    } else {
        row
    };
    match title {
        Some(title) => row.tooltip(tooltip(title)),
        None => row,
    }
}

fn name_cell(indent: f32) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_hidden()
        .pl(px(indent))
}

fn name_text(text: &str, color: Hsla, weight: Option<FontWeight>) -> AnyElement {
    let el = div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(color)
        .child(text.to_string())
        .test_text(text.to_string());
    match weight {
        Some(w) => el.font_weight(w).into_any_element(),
        None => el.into_any_element(),
    }
}

/// A 10.5 px aside (a count, a pid, `resolving…`); callers attach its test text.
fn small(text: &str, color: Hsla) -> gpui_kit::Div {
    div()
        .flex_none()
        .text_size(px(10.5))
        .text_color(color)
        .child(text.to_string())
}

impl PerfOverlay {
    fn chevron(
        &self,
        key: &str,
        open: bool,
        label: String,
        t: &RailTheme,
        cx: &mut Context<Self>,
        on_click: fn(&mut Self, &str, &mut Context<Self>),
    ) -> AnyElement {
        let glyph = svg()
            .path(icon("chevron-right"))
            .size(px(12.))
            .text_color(hsla(t.tx3));
        let glyph = if open {
            glyph.with_transformation(Transformation::rotate(percentage(0.25)))
        } else {
            glyph
        };
        let owned = key.to_string();
        div()
            .id(ids::perf_chevron(key))
            .flex_none()
            .size(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(hsla(t.bg3)))
            .tooltip(tooltip(label.clone()))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| on_click(this, &owned, cx)))
            .child(glyph)
            .test_support()
            .test_text(label)
            .into_any_element()
    }

    fn metrics(
        &self,
        row: &PerfRow,
        machine: &PerfMachine,
        tier: Tier,
        t: &RailTheme,
    ) -> [AnyElement; 3] {
        let cpu_fill = hsla(t.accent2);
        let mem_fill = hsla(t.accent_text);
        [
            metric_cell(
                format_cpu(row.cpu_percent as f64),
                row.cpu_percent / 100.,
                Some((row.history.cpu.clone(), CPU_SPARK_FLOOR)),
                cpu_fill,
                tier,
                t,
            ),
            metric_cell(
                format_bytes(row.mem_bytes as f64),
                mem_fraction(row.mem_bytes, machine),
                Some((row.history.mem.iter().map(|&m| m as f32).collect(), 0.)),
                mem_fill,
                tier,
                t,
            ),
            io_cell(
                format!("perf-io:{}", row.key).into(),
                row.disk_read_bps,
                row.disk_write_bps,
                tier,
                t,
            ),
        ]
    }

    fn proc_rows(
        &self,
        owner: &str,
        procs: &[PerfProc],
        machine: &PerfMachine,
        t: &RailTheme,
    ) -> Vec<AnyElement> {
        if procs.is_empty() {
            return vec![div()
                .pl(px(60.))
                .pr(px(6.))
                .py(px(4.))
                .italic()
                .text_size(px(11.))
                .text_color(hsla(t.tx3))
                .child("no processes")
                .test_text("no processes")
                .into_any_element()];
        }
        procs
            .iter()
            .map(|p| {
                let pid = p.pid.to_string();
                let badge = p.inferred.then(|| {
                    div()
                        .id(SharedString::from(format!("perf-inferred:{owner}/{pid}")))
                        .flex_none()
                        .px(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(hsla(t.busy).opacity(0.45))
                        .text_size(px(9.5))
                        .font_weight(FontWeight(650.))
                        .line_height(px(14.))
                        .text_color(hsla(t.busy))
                        .tooltip(tooltip(INFERRED_TITLE))
                        .child("INFERRED")
                        .test_text("inferred")
                });
                let name = name_cell(54.)
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(MONO_FONT)
                            .text_color(hsla(t.tx2))
                            .child(p.name.clone())
                            .test_text(p.name.clone()),
                    )
                    .child(small(&pid, hsla(t.tx3)).test_text(pid.clone()))
                    .children(badge);
                let [cpu, mem] = [
                    metric_cell(
                        format_cpu(p.cpu_percent as f64),
                        0.,
                        None,
                        hsla(t.accent2),
                        Tier::Proc,
                        t,
                    ),
                    metric_cell(
                        format_bytes(p.mem_bytes as f64),
                        mem_fraction(p.mem_bytes, machine),
                        None,
                        hsla(t.accent_text),
                        Tier::Proc,
                        t,
                    ),
                ];
                grid_row(
                    ids::perf_proc(owner, &pid).into(),
                    Tier::Proc,
                    Some(format!("{} (pid {})", p.name, p.pid)),
                    t,
                )
                .child(name)
                .child(cpu)
                .child(mem)
                .child(io_cell(
                    format!("perf-io:{owner}/{pid}").into(),
                    p.disk_read_bps,
                    p.disk_write_bps,
                    Tier::Proc,
                    t,
                ))
                .test_support()
                .into_any_element()
            })
            .collect()
    }

    fn head(&self, view: Option<&PerfView>, t: &RailTheme, cx: &mut Context<Self>) -> AnyElement {
        let title = div()
            .flex()
            .items_center()
            .gap(px(7.))
            .child(
                svg()
                    .path(icon("activity"))
                    .size(px(14.))
                    .flex_none()
                    .text_color(hsla(t.accent2)),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight(650.))
                    .text_color(hsla(t.tx1))
                    .child("Performance")
                    .test_text("Performance"),
            )
            .child(
                div()
                    .id(ids::PERF_CLOSE)
                    .ml_auto()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(hsla(t.tx3))
                    .hover(|s| s.text_color(hsla(t.tx1)).bg(hsla(t.bg3)))
                    .tooltip(tooltip("Close"))
                    .on_click(
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PerfOverlayEvent::Close)),
                    )
                    .child(svg().path(icon("x")).size(px(14.)).text_color(hsla(t.tx3)))
                    .test_support()
                    .test_text("Close"),
            );
        let machine = self.snapshot.as_ref().map(|s| {
            let m = &s.machine;
            let share = view.and_then(|v| v.attributed_share);
            let stat = |label: &'static str, value: AnyElement| {
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(5.))
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(hsla(t.tx3))
                            .child(label)
                            .test_text(label),
                    )
                    .child(value)
            };
            let value = |text: String| {
                div()
                    .text_color(hsla(t.tx1))
                    .child(text.clone())
                    .test_text(text)
                    .into_any_element()
            };
            let mem = div()
                .flex()
                .text_color(hsla(t.tx1))
                .child(format_bytes(m.mem_used as f64))
                .child(
                    div()
                        .text_color(hsla(t.tx3))
                        .child(format!(" / {}", format_bytes(m.mem_total as f64))),
                )
                .test_text(format!(
                    "{} / {}",
                    format_bytes(m.mem_used as f64),
                    format_bytes(m.mem_total as f64)
                ))
                .into_any_element();
            let share = share.map(|f| {
                stat(
                    "Attributed",
                    value(format!("{}%", (f * 100.).round() as i64)),
                )
                .id("perf-share")
                .ml_auto()
                .tooltip(tooltip(SHARE_TITLE))
            });
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(14.))
                .gap_y(px(2.))
                .text_size(px(11.))
                .child(stat("CPU", value(format_cpu(m.cpu_percent as f64))))
                .child(stat("Mem", mem))
                .child(stat(
                    "Disk",
                    value(format!(
                        "↓ {} ↑ {}",
                        format_rate(m.disk_read_bps as f64),
                        format_rate(m.disk_write_bps as f64)
                    )),
                ))
                .children(share)
        });
        let colhead = self.snapshot.is_some().then(|| {
            let cells = COLUMNS.map(|(key, id, label)| {
                let active = self.sort.key == key;
                let arrow = match (active, self.sort.dir) {
                    (false, _) => "",
                    (true, PerfSortDir::Asc) => "▲",
                    (true, PerfSortDir::Desc) => "▼",
                };
                let text = if arrow.is_empty() {
                    label.to_string()
                } else {
                    format!("{label} {arrow}")
                };
                let button = div()
                    .id(ids::perf_sort(id))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .py(px(2.))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .font_weight(FontWeight(650.))
                    .text_color(hsla(if active { t.tx1 } else { t.tx3 }))
                    .hover(|s| s.text_color(hsla(t.tx1)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.sort_by(key, cx)))
                    .child(label.to_uppercase())
                    .child(
                        div()
                            .w(px(7.))
                            .text_size(px(7.))
                            .text_color(hsla(t.accent_text))
                            .child(arrow),
                    )
                    .test_support()
                    .test_text(text);
                let cell = div().flex().items_center();
                match key {
                    PerfSortKey::Name => cell.flex_1().min_w_0().pl(px(22.)).child(button),
                    PerfSortKey::Io => cell.w(px(IO_W)).flex_none().justify_end().child(button),
                    _ => cell.w(px(METRIC_W)).flex_none().justify_end().child(button),
                }
            });
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .min_h(px(26.))
                .border_b_1()
                .border_color(hsla(t.line))
                .children(cells)
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(10.))
                    .px(px(12.))
                    .pb(px(9.))
                    .border_b_1()
                    .border_color(hsla(t.line))
                    .child(title)
                    .children(machine),
            )
            .children(colhead)
            .into_any_element()
    }

    fn body(&self, view: Option<&PerfView>, t: &RailTheme, cx: &mut Context<Self>) -> AnyElement {
        let (Some(snap), Some(view)) = (&self.snapshot, view) else {
            return div()
                .py(px(18.))
                .px(px(12.))
                .text_color(hsla(t.tx3))
                .child("Sampling…")
                .test_text("Sampling…")
                .into_any_element();
        };
        let machine = &snap.machine;
        let mut rows: Vec<AnyElement> = Vec::new();
        if view.groups.is_empty() {
            rows.push(
                div()
                    .pl(px(60.))
                    .py(px(4.))
                    .italic()
                    .text_color(hsla(t.tx3))
                    .child("No sessions running")
                    .test_text("No sessions running")
                    .into_any_element(),
            );
        }
        for (gi, g) in view.groups.iter().enumerate() {
            let name = name_of(&g.project).to_string();
            let open = !self.collapsed.contains(&g.project.key);
            let label = format!("{} {name}", if open { "Collapse" } else { "Expand" });
            let count = (!open).then(|| {
                let n = g.worktrees.len().to_string();
                small(&n, hsla(t.tx3))
                    .id(ids::perf_count(&g.project.key))
                    .test_support()
                    .test_text(n)
            });
            let name_el = name_cell(0.)
                .child(self.chevron(&g.project.key, open, label, t, cx, Self::toggle_collapsed))
                .child(name_text(&name, hsla(t.tx1), Some(FontWeight(650.))))
                .children(count);
            let [cpu, mem, io] = self.metrics(&g.project, machine, Tier::Project, t);
            let mut group = div()
                .flex()
                .flex_col()
                .when(gi > 0, |d| d.mt(px(2.)))
                .child(
                    grid_row(
                        ids::perf_row(&g.project.key).into(),
                        Tier::Project,
                        Some(row_title(&g.project)),
                        t,
                    )
                    .child(name_el)
                    .child(cpu)
                    .child(mem)
                    .child(io)
                    .test_support(),
                );
            if open {
                for w in &g.worktrees {
                    let wname = name_of(w).to_string();
                    let procs_open = self.expanded.contains(&w.key);
                    let label = format!(
                        "{} processes for {wname}",
                        if procs_open { "Hide" } else { "Show" }
                    );
                    let focus_target = w.project.clone().map(|p| (p, wname.clone()));
                    let focus = div()
                        .id(ids::perf_focus(&w.key))
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .cursor_pointer()
                        .text_color(hsla(t.tx2))
                        .hover(|s| s.text_color(hsla(t.tx1)).underline())
                        .tooltip(tooltip(format!("Focus {name} / {wname}")))
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            if let Some((project, worktree)) = focus_target.clone() {
                                cx.emit(PerfOverlayEvent::FocusSession { project, worktree });
                            }
                        }))
                        .child(wname.clone())
                        .test_support()
                        .test_text(wname.clone());
                    let resolving = w.resolving.then(|| {
                        small("resolving…", hsla(t.tx3))
                            .italic()
                            .test_text("resolving…")
                    });
                    let name_el = name_cell(16.)
                        .child(self.chevron(
                            &w.key,
                            procs_open,
                            label,
                            t,
                            cx,
                            Self::toggle_expanded,
                        ))
                        .child(focus)
                        .children(resolving);
                    let [cpu, mem, io] = self.metrics(w, machine, Tier::Worktree, t);
                    group = group.child(
                        grid_row(
                            ids::perf_row(&w.key).into(),
                            Tier::Worktree,
                            Some(row_title(w)),
                            t,
                        )
                        .child(name_el)
                        .child(cpu)
                        .child(mem)
                        .child(io)
                        .test_support(),
                    );
                    if procs_open {
                        group = group.children(self.proc_rows(&w.key, &w.top_procs, machine, t));
                    }
                }
            }
            rows.push(group.into_any_element());
        }
        if !view.pinned.is_empty() {
            let mut pinned = div()
                .flex()
                .flex_col()
                .mt(px(8.))
                .pt(px(6.))
                .border_t_1()
                .border_color(hsla(t.line));
            for p in &view.pinned {
                let r = &p.row;
                let expandable = r.kind == PerfRowKind::Other;
                let procs_open = expandable && self.expanded.contains(&r.key);
                let lead = if expandable {
                    let label =
                        format!("{} top processes", if procs_open { "Hide" } else { "Show" });
                    self.chevron(&r.key, procs_open, label, t, cx, Self::toggle_expanded)
                } else {
                    div().size(px(16.)).flex_none().into_any_element()
                };
                let color = hsla(if expandable { t.tx3 } else { t.tx2 });
                let name_el = name_cell(0.).child(lead).child(name_text(
                    p.label,
                    color,
                    Some(FontWeight(600.)),
                ));
                let [cpu, mem, io] = self.metrics(r, machine, Tier::Pinned, t);
                pinned = pinned.child(
                    grid_row(
                        ids::perf_row(&r.key).into(),
                        Tier::Pinned,
                        Some(row_title(r)),
                        t,
                    )
                    .child(name_el)
                    .child(cpu)
                    .child(mem)
                    .child(io)
                    .test_support(),
                );
                if procs_open {
                    pinned = pinned.children(self.proc_rows(&r.key, &r.top_procs, machine, t));
                }
            }
            rows.push(pinned.into_any_element());
        }
        div()
            .id(ids::PERF_ROWS)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(6.))
            .pt(px(2.))
            .pb(px(8.))
            .children(rows)
            .into_any_element()
    }
}

impl Render for PerfOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = *RailTheme::of(cx);
        // One view per render, shared by the head's share stat and the body's rows.
        let view = self
            .snapshot
            .as_ref()
            .map(|s| build_perf_view(&s.rows, self.sort));
        let head = self.head(view.as_ref(), &t, cx);
        let body = self.body(view.as_ref(), &t, cx);
        // A transparent layer over the body (inset 12) that places the panel top-right;
        // only the panel takes the mouse.
        div()
            .absolute()
            .inset_0()
            .p(px(12.))
            .flex()
            .justify_end()
            .items_start()
            .child(
                div()
                    .id(ids::PERF_OVERLAY)
                    .occlude()
                    .w(px(560.))
                    .max_w_full()
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(hsla(t.bg1))
                    .border_1()
                    .border_color(hsla(t.line))
                    .rounded(px(10.))
                    .shadow(vec![BoxShadow {
                        color: gpui_kit::hsla(0., 0., 0., 0.45),
                        offset: point(px(0.), px(16.)),
                        blur_radius: px(48.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .text_size(px(12.))
                    .line_height(relative(1.3))
                    .text_color(hsla(t.tx2))
                    .child(head)
                    .child(body)
                    .test_support(),
            )
    }
}

#[cfg(test)]
mod tests;
