//! The board's task inspector (`Inspector.tsx`): a panel beside the board showing the
//! selected task, its dependencies and its activity.
//!
//! It is its own cached view: the board pushes its props (the selection, the actor, the
//! board's revision, the project) on every sync, and the view redraws only for what it
//! shows. It owns whether it is collapsed (a saved preference that a selection
//! overrides) and tells the board, which draws its width. It reads the task's detail (a
//! `TaskCall::Get`) when the selection or the revision changes; the latest read wins, and
//! one issued for another project or task is dropped. The previous task stays on screen until the new one lands,
//! as React's does. Errors are its own: a read or action failure shows in the panel, never
//! in the board's header.

use crate::a11y::labels;
use crate::board::inspector_rows::{
    actions, activity_text, dep_marker, priority_label, short_time, status_line, DepMarker,
    ACTIVITY, CONFIRM_DELETE, EMPTY,
};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, svg, App, Context, EventEmitter, FocusHandle, FontWeight, Hsla, Render, Role,
    SharedString, Task, TestSupportExt, Window,
};
use keitora_surfaces::tasks::{TaskDetail, TaskStatus};

use super::card::priority_color;
use super::controller::BoardController;
use super::task_calls::{fold, TaskCall, TaskOutcome};
use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::dialog::frame::{section_label, Button, Size, Tone};
use crate::dialog::{self, task_form};
use crate::ids;
use crate::state_file::StateFile;
use crate::theme::{hsla, RailTheme};

/// The panel's width, open and collapsed.
pub const WIDTH: f32 = 312.;
pub const COLLAPSED_WIDTH: f32 = 36.;

/// What the board tells the inspector.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InspectorProps {
    pub selected: Option<i64>,
    /// The rail's selected worktree, who the actions act as.
    pub actor: Option<String>,
    /// The project whose board shows (resolved name).
    pub project: Option<String>,
    /// Moves on every applied board read: the detail is read again.
    pub revision: u64,
}

/// What the inspector asks of the board.
#[derive(Clone, Debug, PartialEq)]
pub enum InspectorEvent {
    /// The panel collapsed or expanded: the board draws its width.
    Resized,
    /// An action went through: read the board again.
    Reload,
    /// The task was deleted: nothing is selected now.
    Deselect,
    /// Claim the task as the actor: the board's own claim, so a click while one is in
    /// flight is ignored and a failure shows in the board's error line.
    Claim(i64),
}

pub struct InspectorView {
    controller: BoardController,
    props: InspectorProps,
    /// The last detail read (kept while the next one is in flight).
    detail: Option<TaskDetail>,
    err: Option<String>,
    /// The detail read in flight (a newer one replaces it).
    load: Option<Task<()>>,
    /// Delete was clicked once: the next click deletes.
    confirm_delete: bool,
    /// Collapsed: a selection opens it, none puts the saved preference back.
    collapsed: bool,
    /// The saved preference (`inspectorCollapsed`), set by the toggle.
    pref: bool,
    state: StateFile,
    /// The collapse toggle: a keyboard stop.
    toggle_focus: FocusHandle,
}

impl EventEmitter<InspectorEvent> for InspectorView {}

impl InspectorView {
    pub fn new(controller: BoardController, state: StateFile, cx: &mut App) -> Self {
        let pref = state.load_inspector_collapsed();
        InspectorView {
            controller,
            props: InspectorProps::default(),
            detail: None,
            err: None,
            load: None,
            confirm_delete: false,
            collapsed: pref,
            pref,
            state,
            toggle_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn collapsed(&self) -> bool {
        self.collapsed
    }

    fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if collapsed != self.collapsed {
            self.collapsed = collapsed;
            cx.emit(InspectorEvent::Resized);
            cx.notify();
        }
    }

    /// The toggle: collapse or expand, and remember that as the preference.
    fn toggle_collapsed(&mut self, cx: &mut Context<Self>) {
        let collapsed = !self.collapsed;
        self.pref = collapsed;
        if let Err(e) = self.state.save_inspector_collapsed(collapsed) {
            eprintln!("keitora-app: could not save the board state: {e}");
        }
        self.set_collapsed(collapsed, cx);
    }

    #[cfg(test)]
    pub fn detail(&self) -> Option<&TaskDetail> {
        self.detail.as_ref()
    }

    /// New props from the board: the detail is read again when the selection, the
    /// project or the revision moved; the panel redraws only for what it shows.
    pub fn set_props(&mut self, props: InspectorProps, cx: &mut Context<Self>) {
        if props == self.props {
            return;
        }
        let selection = props.selected != self.props.selected;
        let shown = selection || props.actor != self.props.actor;
        let reread = selection
            || props.project != self.props.project
            || props.revision != self.props.revision;
        self.props = props;
        if selection {
            // A primed delete never carries over to another task.
            self.confirm_delete = false;
            self.set_collapsed(self.props.selected.is_none() && self.pref, cx);
        }
        if reread {
            self.read_detail(cx);
        }
        if shown {
            cx.notify();
        }
    }

    /// Read the selected task's detail. A newer read replaces (and so cancels) the one in
    /// flight: an answer for another task or project never lands.
    fn read_detail(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.props.selected else {
            self.err = None;
            self.detail = None;
            self.load = None;
            return;
        };
        let call = TaskCall::Get { id };
        let fut = self.controller.call(&call);
        self.load = Some(cx.spawn(async move |this, cx| {
            let done = fut.await;
            let _ = this.update(cx, |v, cx| {
                // A failed read (no detail) keeps the one on screen.
                let TaskOutcome { error, detail, .. } = fold(&call, done, true);
                let changed = error != v.err || detail.as_ref().is_some_and(|d| *d != v.detail);
                if let Some(detail) = detail {
                    v.detail = detail;
                }
                v.err = error;
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    /// Run a task call and follow its outcome: clear the error, call, then have the board
    /// read again (and drop the selection after a delete of it); a failure stays in the
    /// panel. No busy state: the buttons never disable.
    fn act(&mut self, call: TaskCall, cx: &mut Context<Self>) {
        self.err = None;
        cx.notify();
        let fut = self.controller.call(&call);
        cx.spawn(async move |this, cx| {
            let done = fut.await;
            let _ = this.update(cx, |v, cx| {
                // A delete's task selected elsewhere meanwhile: that selection stays.
                let still = match &call {
                    TaskCall::Delete { id } => v.props.selected == Some(*id),
                    _ => true,
                };
                let out = fold(&call, done, still);
                if out.reload {
                    cx.emit(InspectorEvent::Reload);
                }
                if out.deselect {
                    cx.emit(InspectorEvent::Deselect);
                }
                if out.error.is_some() {
                    v.err = out.error;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Claim the selected task through the board ([`InspectorEvent::Claim`]).
    fn claim(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.props.selected {
            cx.emit(InspectorEvent::Claim(id));
        }
    }

    /// An action on the selected task as the acting worktree (Done, Unclaim).
    fn as_actor(&mut self, call: fn(i64, String) -> TaskCall, cx: &mut Context<Self>) {
        let (Some(id), Some(actor)) = (self.props.selected, self.props.actor.clone()) else {
            return;
        };
        self.act(call(id, actor), cx);
    }

    /// Edit: the task form on the task's title, priority and description; the board reads
    /// again once it is saved.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.shown() else {
            return;
        };
        let seed = task_form::Seed::Edit {
            id: d.task.id,
            title: d.task.title.clone(),
            priority: d.task.priority,
            description: d.task.description.clone(),
        };
        let host = dialog::Host::for_window(window, cx);
        let saved = task_form::ask(&host, self.controller.clone(), seed, cx);
        cx.spawn(async move |this, cx| {
            if saved.await {
                let _ = this.update(cx, |_, cx| cx.emit(InspectorEvent::Reload));
            }
        })
        .detach();
    }

    fn prime_delete(&mut self, on: bool, cx: &mut Context<Self>) {
        self.confirm_delete = on;
        cx.notify();
    }

    /// The second click: delete, then nothing is selected; a refusal (other tasks depend
    /// on it) keeps the task on screen with the error.
    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.props.selected else {
            return;
        };
        // One delete per confirm: a second click lands on Delete again.
        self.confirm_delete = false;
        self.act(TaskCall::Delete { id }, cx);
    }

    /// The footer: Claim, Done and Unclaim by React's rules, Edit, then Delete (two
    /// clicks).
    fn footer(&self, d: &TaskDetail, t: &RailTheme, cx: &mut Context<Self>) -> impl IntoElement {
        type Handler = fn(&mut InspectorView, &mut Window, &mut Context<InspectorView>);
        let on = actions(&d.task, self.props.actor.as_deref());
        let mut shown: Vec<(&'static str, &'static str, Tone, Handler)> = Vec::new();
        if on.claim {
            shown.push((ids::INSPECTOR_CLAIM, "Claim", Tone::Primary, |v, _, cx| {
                v.claim(cx)
            }));
        }
        if on.mine {
            shown.push((ids::INSPECTOR_DONE, "Done", Tone::Primary, |v, _, cx| {
                v.as_actor(|id, actor| TaskCall::Done { id, actor }, cx)
            }));
            shown.push((
                ids::INSPECTOR_UNCLAIM,
                "Unclaim",
                Tone::Ghost,
                |v, _, cx| v.as_actor(|id, actor| TaskCall::Unclaim { id, actor }, cx),
            ));
        }
        shown.push((ids::INSPECTOR_EDIT, "Edit", Tone::Ghost, |v, w, cx| {
            v.edit(w, cx)
        }));
        if self.confirm_delete {
            shown.push((
                ids::INSPECTOR_CONFIRM_DELETE,
                CONFIRM_DELETE,
                Tone::Urgent,
                |v, _, cx| v.delete(cx),
            ));
            shown.push((
                ids::INSPECTOR_CANCEL_DELETE,
                "Cancel",
                Tone::Ghost,
                |v, _, cx| v.prime_delete(false, cx),
            ));
        } else {
            shown.push((
                ids::INSPECTOR_DELETE,
                "Delete",
                Tone::GhostUrgent,
                |v, _, cx| v.prime_delete(true, cx),
            ));
        }
        let this = cx.weak_entity();
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(8.))
            .border_t_1()
            .border_color(hsla(t.line))
            .px(px(14.))
            .py(px(12.))
            .children(shown.into_iter().map(|(id, label, tone, f)| {
                let this = this.clone();
                Button::new(id, label, tone)
                    .size(Size::Share)
                    .bold(matches!(tone, Tone::Primary | Tone::Urgent))
                    .on_click(move |w, cx| {
                        let _ = this.update(cx, |v, cx| f(v, w, cx));
                    })
            }))
    }

    /// The loaded detail, when it is the selected task's.
    fn shown(&self) -> Option<&TaskDetail> {
        self.props.selected?;
        self.detail.as_ref()
    }
}

/// The collapse toggle (`CollapseToggle`): a chevron pointing where the panel goes.
fn toggle(
    collapsed: bool,
    t: &RailTheme,
    focus: &FocusHandle,
    cx: &mut Context<InspectorView>,
) -> impl IntoElement {
    div()
        .id(ids::INSPECTOR_TOGGLE)
        .role(Role::Button)
        .aria_label(labels::inspector_toggle(collapsed))
        .aria_expanded(!collapsed)
        .rounded(px(4.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .map(|d| {
            if collapsed {
                d.w_full().h(px(44.))
            } else {
                d.size(px(20.)).ml(px(-4.))
            }
        })
        .on_click(cx.listener(|v, _, _, cx| v.toggle_collapsed(cx)))
        .child(
            svg()
                .path(icon(if collapsed {
                    "chevron-left"
                } else {
                    "chevron-right"
                }))
                .size(px(16.))
                .text_color(hsla(t.tx3)),
        )
        .test_support()
        .map(|d| crate::a11y::tab_stop(d, focus, hsla(t.accent_text)))
}

/// A labelled section (`Field`).
fn field(label: &'static str, value: impl IntoElement, cx: &App) -> impl IntoElement {
    let t = RailTheme::of(cx);
    div()
        .mb(px(12.))
        .child(section_label(label, None, 6., cx))
        .child(
            div()
                .text_size(px(12.5))
                .text_color(hsla(t.tx1))
                .child(value),
        )
}

/// The status dot's colour (`STATUS_DOT`).
fn status_color(s: TaskStatus, t: &RailTheme) -> Hsla {
    hsla(match s {
        TaskStatus::Open => t.tx3,
        TaskStatus::Active => t.accent,
        TaskStatus::Backlog | TaskStatus::Cancelled => t.offline,
        TaskStatus::Done => t.idle,
    })
}

impl Render for InspectorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let toggle_focus = self.toggle_focus.clone();
        let b = RailTheme::of(cx).derived().board;
        let panel = div()
            .id(ids::INSPECTOR)
            .flex()
            .flex_col()
            .h_full()
            .border_l_1()
            .border_color(hsla(t.line))
            .bg(hsla(t.bg1))
            .overflow_hidden()
            .font_family(UI_FONT)
            .test_support();
        if self.collapsed {
            return panel
                .w(px(COLLAPSED_WIDTH))
                .items_center()
                .child(toggle(true, &t, &toggle_focus, cx))
                .child(
                    div()
                        .mt(px(4.))
                        .text_size(px(10.))
                        .text_color(hsla(t.tx3))
                        // gpui has no vertical writing mode: the letters stack.
                        .flex()
                        .flex_col()
                        .items_center()
                        .children("INSPECTOR".chars().map(|c| div().child(c.to_string())))
                        .test_text("Inspector"),
                )
                .into_any_element();
        }
        let panel = panel.w(px(WIDTH));
        let Some(d) = self.shown() else {
            let text: SharedString = self.err.clone().unwrap_or_else(|| EMPTY.into()).into();
            return panel
                .child(
                    div()
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(hsla(t.line))
                        .px(px(14.))
                        .py(px(12.))
                        .child(toggle(false, &t, &toggle_focus, cx)),
                )
                .child(
                    div()
                        .id(ids::INSPECTOR_EMPTY)
                        .m_auto()
                        .px(px(24.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(hsla(t.tx3))
                        .child(text.clone())
                        .test_text(text)
                        .test_support(),
                )
                .into_any_element();
        };
        let task = &d.task;
        let pcolor = priority_color(task.priority, &b);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(hsla(t.line))
            .px(px(14.))
            .py(px(12.))
            .child(toggle(false, &t, &toggle_focus, cx))
            .child(
                div()
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .text_color(hsla(t.tx3))
                    .child(format!("#{}", task.id))
                    .test_text(format!("#{}", task.id)),
            )
            .child(
                div()
                    .id(ids::INSPECTOR_PRIORITY)
                    .ml_auto()
                    .rounded_full()
                    .px(px(10.))
                    .py(px(2.))
                    .text_size(px(10.))
                    .bg(pcolor.opacity(0.15))
                    .text_color(pcolor)
                    .child(priority_label(task.priority))
                    .test_text(priority_label(task.priority))
                    .test_support(),
            );
        let status = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .size(px(8.))
                    .rounded_full()
                    .bg(status_color(task.status, &t)),
            )
            .child(status_line(task))
            .test_text(status_line(task));
        let tags = (!task.tags.is_empty()).then(|| {
            field(
                "Tags",
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(task.tags.iter().map(|tag| {
                        div()
                            .rounded_full()
                            .border_1()
                            .border_color(hsla(t.line))
                            .bg(hsla(t.bg3))
                            .px(px(8.))
                            .py(px(1.))
                            .text_size(px(10.))
                            .text_color(hsla(t.tx2))
                            .child(tag.clone())
                            .test_text(tag.clone())
                    })),
                cx,
            )
        });
        let mut listed = std::collections::HashMap::new();
        let deps = (!d.deps.is_empty()).then(|| {
            field(
                "Dependencies",
                div().flex().flex_col().children(d.deps.iter().map(|dep| {
                    // A node reached by two paths is listed twice (as the store lists it).
                    let seen = listed.entry(dep.id).or_insert(0usize);
                    let nth = *seen;
                    *seen += 1;
                    let marker = dep_marker(dep, task);
                    let color = hsla(match marker {
                        DepMarker::Done => t.idle,
                        DepMarker::Blocking => t.urgent,
                        DepMarker::Other => t.tx3,
                    });
                    div()
                        .id(ids::inspector_dep(dep.id, nth))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .py(px(4.))
                        .text_size(px(12.))
                        .text_color(hsla(t.tx2))
                        .child(
                            div()
                                .text_color(color)
                                .child(marker.glyph())
                                .test_text(marker.glyph()),
                        )
                        .child(
                            div()
                                .font_family(MONO_FONT)
                                .text_color(hsla(t.tx3))
                                .child(format!("#{}", dep.id)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(dep.title.clone())
                                .test_text(dep.title.clone()),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .flex_none()
                                .text_color(hsla(t.tx3))
                                .child(format!("({})", dep.status.as_str())),
                        )
                        .test_support()
                })),
                cx,
            )
        });
        let branch = task.branch.clone().map(|br| {
            field(
                "Branch",
                div()
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .text_color(hsla(t.tx2))
                    .child(br.clone())
                    .test_text(br),
                cx,
            )
        });
        let description = (!task.description.is_empty()).then(|| {
            field(
                "Description",
                div()
                    .text_size(px(12.))
                    .line_height(px(19.5))
                    .text_color(hsla(t.tx2))
                    .whitespace_normal()
                    .child(task.description.clone())
                    .test_text(task.description.clone()),
                cx,
            )
        });
        let activity = (!d.logs.is_empty()).then(|| {
            div()
                .id(ids::INSPECTOR_ACTIVITY)
                .mt(px(6.))
                .border_t_1()
                .border_color(hsla(t.line))
                .pt(px(12.))
                .child(section_label(ACTIVITY, None, 8., cx))
                .children(d.logs.iter().map(|l| {
                    let text = activity_text(&l.detail, &l.worktree);
                    div()
                        .flex()
                        .gap(px(10.))
                        .py(px(4.))
                        .text_size(px(11.))
                        .text_color(hsla(t.tx2))
                        .child(
                            div()
                                .flex_none()
                                .font_family(MONO_FONT)
                                .text_color(hsla(t.tx3))
                                .child(short_time(&l.created_at).to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(hsla(t.accent_text))
                                .child(l.action.clone())
                                .test_text(l.action.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(text.clone())
                                .test_text(text),
                        )
                }))
                .test_support()
        });
        let error = self.err.clone().map(|e| {
            div()
                .id(ids::INSPECTOR_ERROR)
                .mt(px(12.))
                .text_size(px(11.))
                .text_color(hsla(t.urgent))
                .child(e.clone())
                .test_text(e)
                .test_support()
        });
        let body = div()
            .id("inspector-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(14.))
            .child(
                div()
                    .mb(px(12.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(20.6))
                    .text_color(hsla(t.tx1))
                    .whitespace_normal()
                    .child(task.title.clone())
                    .test_text(task.title.clone()),
            )
            .child(field("Status", status, cx))
            .children(tags)
            .children(deps)
            .children(branch)
            .children(description)
            .children(activity)
            .children(error);
        // While another task's read is in flight (or failed), the previous task stays on
        // screen but offers nothing: its buttons would act on the new selection.
        let current = self.props.selected == Some(d.task.id);
        let footer = current.then(|| self.footer(d, &t, cx));
        panel
            .child(header)
            .child(body)
            .children(footer)
            .into_any_element()
    }
}
