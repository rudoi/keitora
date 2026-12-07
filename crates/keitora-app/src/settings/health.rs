//! The drawer's Health section (`HealthSection.tsx`): the app's self-diagnostics. Active
//! findings grouped by project then worktree, the recently cleared ones under a collapsed
//! `recently cleared (n)` group, and `copy as JSON`, which copies what
//! `keitora status --json` prints.
//!
//! It reads the App model's store (the shell's one health source) and follows the model's
//! health slice, building the grouped rows' text once per change; every 30 s
//! while the drawer is open (and something is listed) it re-renders so the ages move on
//! their own.

use std::time::Duration;

use crate::settings::health_rows::{
    active_findings, age_text, clock_text, group_findings, project_label, status_json,
    worktree_label,
};
use crate::theme::color::Rgba;
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, AnyElement, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, FontWeight,
    Render, Role, SharedString, Subscription, Task, TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::{HealthFinding, Severity};

use super::{level_color, line, note, section, section_title, Level};
use crate::assets::MONO_FONT;
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::local_time::local_offset_min_at;
use crate::model::{AppModel, ModelEvent};
use crate::theme::{hsla, RailTheme};
use crate::toast::{self, Toast};

/// How often the ages re-render while the drawer is open.
pub const AGE_TICK: Duration = Duration::from_secs(30);

pub struct HealthSection {
    model: WeakEntity<AppModel>,
    findings: Vec<HealthFinding>,
    /// The active findings' groups and the cleared ones', built from `findings`.
    active: Vec<ProjectRows>,
    cleared: Vec<ProjectRows>,
    cleared_count: usize,
    now: i64,
    /// `recently cleared (n)` is open.
    cleared_open: bool,
    /// The keyboard stops: `recently cleared (n)` and `copy as JSON`.
    cleared_focus: FocusHandle,
    copy_focus: FocusHandle,
    _tick: Task<()>,
    _sub: Subscription,
    #[cfg(test)]
    renders: u64,
}

/// One finding's row, its text built once; only the age moves with the clock.
struct Row {
    id: SharedString,
    severity: Severity,
    check_id: SharedString,
    message: SharedString,
    /// The seen line before and after its age ([`seen_parts`]).
    seen: (String, String),
    last_seen: i64,
    remedy: Option<String>,
}

/// One worktree's rows under its heading (`None`: an app-level group, which has none).
struct WorktreeRows {
    /// The label and the uppercase form drawn.
    heading: Option<(SharedString, SharedString)>,
    rows: Vec<Row>,
}

/// One project's rows.
struct ProjectRows {
    label: SharedString,
    worktrees: Vec<WorktreeRows>,
}

impl HealthSection {
    pub fn new(model: &Entity<AppModel>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(model, |s, _, ev: &ModelEvent, cx| {
            if matches!(ev, ModelEvent::Changed { slices, .. } if slices.health) {
                s.reread(cx);
                cx.notify();
            }
        });
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(AGE_TICK).await;
            let ticked = this.update(cx, |s, cx| s.tick(cx));
            if ticked.is_err() {
                break;
            }
        });
        let mut s = HealthSection {
            model: model.downgrade(),
            findings: Vec::new(),
            active: Vec::new(),
            cleared: Vec::new(),
            cleared_count: 0,
            now: 0,
            cleared_open: false,
            cleared_focus: cx.focus_handle().tab_stop(true),
            copy_focus: cx.focus_handle().tab_stop(true),
            _tick: tick,
            _sub: sub,
            #[cfg(test)]
            renders: 0,
        };
        s.reread(cx);
        s
    }

    /// Take the store's findings and clock again, and build their rows.
    fn reread(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.upgrade() else {
            return;
        };
        let store = model.read(cx).store();
        self.findings = store.health().to_vec();
        self.now = store.now_ms();
        let off: Offset = local_offset_min_at;
        self.active = groups(&active_findings(&self.findings), off);
        let cleared: Vec<HealthFinding> = (self.findings.iter())
            .filter(|f| f.cleared_at.is_some())
            .cloned()
            .collect();
        self.cleared_count = cleared.len();
        self.cleared = groups(&cleared, off);
    }

    /// The ages move: only the clock is read again, and nothing re-renders when nothing is
    /// listed.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.findings.is_empty() {
            return;
        }
        if let Some(model) = self.model.upgrade() {
            self.now = model.read(cx).store().now_ms();
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    /// `copy as JSON`: the clipboard, then a toast.
    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(status_json(&self.findings)));
        toast::show(cx, Toast::success("Copied health findings"));
    }
}

/// A severity's dot (`bg-tx-3`, `bg-busy`, `bg-urgent`).
fn dot_color(s: Severity, t: &RailTheme) -> Rgba {
    level_color(
        match s {
            Severity::Info => Level::Muted,
            Severity::Warn => Level::Warn,
            Severity::Error => Level::Error,
        },
        t,
    )
}

/// A severity's name: the dot's accessible name (React's `aria-label={f.severity}`).
pub fn severity_name(s: Severity) -> &'static str {
    match s {
        Severity::Info => "info",
        Severity::Warn => "warn",
        Severity::Error => "error",
    }
}

/// Minutes east of UTC at an epoch ms ([`local_offset_min_at`] in the app).
pub type Offset = fn(i64) -> i32;

/// Epoch `ms` as `HH:MM:SS`, at `offset`'s offset for that instant.
fn clock(ms: i64, offset: Offset) -> String {
    clock_text(ms, offset(ms))
}

/// The row's seen line before and after its age: `first seen … · last seen ` and
/// ` ago · Nx` (then ` · cleared …` once cleared).
fn seen_parts(f: &HealthFinding, offset: Offset) -> (String, String) {
    let head = format!("first seen {} · last seen ", clock(f.first_seen, offset));
    let mut tail = format!(" ago · {}x", f.occurrences);
    if let Some(at) = f.cleared_at {
        tail.push_str(&format!(" · cleared {}", clock(at, offset)));
    }
    (head, tail)
}

/// The seen line's parts around the age at `now`.
fn seen_at((head, tail): &(String, String), last_seen: i64, now: i64) -> String {
    format!("{head}{}{tail}", age_text(now - last_seen))
}

/// The row's `first seen … · last seen … ago · Nx` line (` · cleared …` once cleared).
#[cfg(test)]
pub fn seen_line(f: &HealthFinding, now: i64, offset: Offset) -> String {
    seen_at(&seen_parts(f, offset), f.last_seen, now)
}

/// The row's `fixed by: …` line (` at …` when the remedy has a time), if it has one.
pub fn remedy_line(f: &HealthFinding, offset: Offset) -> Option<String> {
    (!f.remedy.is_empty()).then(|| match f.remedy_at {
        Some(at) => format!("fixed by: {} at {}", f.remedy, clock(at, offset)),
        None => format!("fixed by: {}", f.remedy),
    })
}

/// A muted 10.5 px line.
fn small(text: String, t: &RailTheme) -> AnyElement {
    line(text, 10.5, t.tx3).into_any_element()
}

fn row(f: &HealthFinding, offset: Offset) -> Row {
    Row {
        id: ids::health_row(&f.project, &f.worktree, &f.check_id),
        severity: f.severity,
        check_id: f.check_id.clone().into(),
        message: f.message.clone().into(),
        seen: seen_parts(f, offset),
        last_seen: f.last_seen,
        remedy: remedy_line(f, offset),
    }
}

/// The findings grouped by project, then worktree (an app-level group has no worktree
/// heading).
fn groups(findings: &[HealthFinding], offset: Offset) -> Vec<ProjectRows> {
    group_findings(findings)
        .into_iter()
        .map(|p| {
            let app = p.project.is_empty();
            ProjectRows {
                label: project_label(&p.project).to_string().into(),
                worktrees: (p.worktrees.into_iter())
                    .map(|w| {
                        let label = worktree_label(&w.worktree);
                        WorktreeRows {
                            heading: (!app)
                                .then(|| (label.clone().into(), label.to_uppercase().into())),
                            rows: w.findings.iter().map(|f| row(f, offset)).collect(),
                        }
                    })
                    .collect(),
            }
        })
        .collect()
}

fn finding_row(r: &Row, now: i64, t: &RailTheme) -> AnyElement {
    let seen = seen_at(&r.seen, r.last_seen, now);
    div()
        .id(r.id.clone())
        .flex()
        .gap(px(8.))
        .child(
            div()
                .id(ids::settings_health_dot(&r.id))
                .role(Role::Image)
                .aria_label(severity_name(r.severity))
                .mt(px(5.))
                .size(px(6.))
                .flex_none()
                .rounded_full()
                .bg(hsla(dot_color(r.severity, t)))
                .test_text(severity_name(r.severity))
                .test_support(),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .font_family(MONO_FONT)
                        .text_size(px(10.5))
                        .text_color(hsla(t.tx3))
                        .child(r.check_id.clone())
                        .test_text(r.check_id.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hsla(t.tx1))
                        .whitespace_normal()
                        .child(r.message.clone())
                        .test_text(r.message.clone()),
                )
                .child(small(seen, t))
                .children(r.remedy.clone().map(|r| small(r, t))),
        )
        .test_support()
        .into_any_element()
}

/// The grouped rows, drawn at `now`.
fn draw_groups(groups: &[ProjectRows], now: i64, t: &RailTheme) -> Vec<AnyElement> {
    groups
        .iter()
        .map(|p| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(t.tx1))
                        .child(p.label.clone())
                        .test_text(p.label.clone()),
                )
                .children(p.worktrees.iter().map(|w| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .pl(px(8.))
                        .when_some(w.heading.clone(), |d, (label, upper)| {
                            d.child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(hsla(t.tx3))
                                    .child(upper)
                                    .test_text(label),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .children(w.rows.iter().map(|r| finding_row(r, now, t))),
                        )
                }))
                .into_any_element()
        })
        .collect()
}

impl Render for HealthSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = *RailTheme::of(cx);
        let ring = hsla(t.accent_text);
        let now = self.now;
        let body: Vec<AnyElement> = if self.active.is_empty() {
            vec![note("no issues", &t).into_any_element()]
        } else {
            draw_groups(&self.active, now, &t)
        };
        let cleared_group = (self.cleared_count > 0).then(|| {
            let summary = format!("recently cleared ({})", self.cleared_count);
            let open = self.cleared_open;
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .id(ids::SETTINGS_HEALTH_CLEARED)
                        .role(Role::Button)
                        .aria_label(summary.clone())
                        .aria_expanded(open)
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(hsla(t.tx2))
                        .on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                            s.cleared_open = !s.cleared_open;
                            cx.notify();
                        }))
                        .child(if open { "▾" } else { "▸" })
                        .child(summary.clone())
                        .test_support()
                        .map(|d| crate::a11y::tab_stop(d, &self.cleared_focus, ring))
                        .test_text(summary),
                )
                .when(open, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .pt(px(6.))
                            .children(draw_groups(&self.cleared, now, &t)),
                    )
                })
        });
        let copy = Button::new(ids::SETTINGS_HEALTH_COPY, "copy as JSON", Tone::Ghost)
            .focus(self.copy_focus.clone())
            .on_click(on(&cx.weak_entity(), |s, cx| s.copy(cx)));
        section(ids::SETTINGS_HEALTH)
            .child(section_title(ids::SETTINGS_HEALTH, "health", &t))
            .children(body)
            .children(cleared_group)
            .child(div().flex().child(copy))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_767_261_600_000; // 2026-01-01T10:00:00Z

    fn finding() -> HealthFinding {
        HealthFinding {
            project: "proj".into(),
            worktree: "bravo".into(),
            check_id: "hooks_vs_herdr".into(),
            severity: Severity::Warn,
            message: "@bravo: hooks have not reported".into(),
            detail: serde_json::json!({}),
            first_seen: T0,
            last_seen: T0 + 60_000,
            occurrences: 3,
            cleared_at: None,
            remedy: String::new(),
            remedy_at: None,
        }
    }

    fn utc(_: i64) -> i32 {
        0
    }

    fn plus_hour(_: i64) -> i32 {
        60
    }

    /// Daylight saving from T0 + 1 h on: +1 h before, +2 h after.
    fn dst_from_t0_plus_hour(ms: i64) -> i32 {
        if ms < T0 + 3_600_000 {
            60
        } else {
            120
        }
    }

    /// React's row: `first seen {clock} · last seen {age} ago · {n}x`, then
    /// ` · cleared {clock}` once cleared; the clock in the local zone.
    #[test]
    fn the_seen_line_reads_as_reacts() {
        let mut f = finding();
        assert_eq!(
            seen_line(&f, T0 + 180_000, utc),
            "first seen 10:00:00 · last seen 2m ago · 3x"
        );
        f.cleared_at = Some(T0 + 3_600_000);
        assert_eq!(
            seen_line(&f, T0 + 180_000, plus_hour),
            "first seen 11:00:00 · last seen 2m ago · 3x · cleared 12:00:00"
        );
    }

    /// Each time takes the offset in force at that instant, not one offset for all.
    #[test]
    fn each_time_takes_its_own_offset() {
        let mut f = finding();
        f.cleared_at = Some(T0 + 7_200_000);
        f.remedy = "restarted the session".into();
        f.remedy_at = Some(T0 + 7_200_000);
        assert_eq!(
            seen_line(&f, T0 + 180_000, dst_from_t0_plus_hour),
            "first seen 11:00:00 · last seen 2m ago · 3x · cleared 14:00:00"
        );
        assert_eq!(
            remedy_line(&f, dst_from_t0_plus_hour).as_deref(),
            Some("fixed by: restarted the session at 14:00:00")
        );
    }

    #[test]
    fn the_remedy_line_shows_only_with_a_remedy() {
        let mut f = finding();
        assert_eq!(remedy_line(&f, utc), None);
        f.remedy = "restarted the session".into();
        assert_eq!(
            remedy_line(&f, utc).as_deref(),
            Some("fixed by: restarted the session")
        );
        f.remedy_at = Some(T0);
        assert_eq!(
            remedy_line(&f, utc).as_deref(),
            Some("fixed by: restarted the session at 10:00:00")
        );
    }
}
