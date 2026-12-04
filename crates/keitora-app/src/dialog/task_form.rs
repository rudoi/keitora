//! The task form (`TaskFormDialog.tsx`): New task from the board, Edit task from the
//! inspector. Title (with the focus), Priority (a select), Tags (new tasks only: a
//! comma-separated field with the project's tags offered under it, `TagInput.tsx`) and
//! Description (several lines).
//!
//! As React's has no `<form>`, Enter never submits: it is a newline in the description,
//! picks a highlighted tag, opens the priority list, and does nothing in the title. Only
//! the submit button is disabled while saving; Escape, the backdrop and Cancel still close
//! the dialog (the write still lands, and the board follows its change event).
//!
//! The tag list takes the field's own Up, Down, Enter and Escape with `capture_action`
//! while it shows (it is above the dialog in the key dispatch, so a shown list gets Escape
//! before the dialog does), and lets them through when it is hidden.

pub mod rules;

use std::future::Future;
use std::sync::Arc;

use crate::dialog::task_form::rules::{
    apply_tag, current_token, parse_tags, tag_suggestions, validate_title, FormMode,
};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState,
};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::*;
use gpui_kit::{
    anchored, deferred, div, px, App, Context, Entity, Focusable, Render, SharedString,
    Subscription, TestSupportExt, Window,
};
use keitora_surfaces::tasks::{Priority, TaskUpdatePatch};
use keitora_surfaces::Tasks;

use super::frame::{
    error_line, footer, frame, on, section_label, Button, Frame, Tone, CARD_RADIUS, CHIP_RADIUS,
};
use super::{Ctl, Host, Keys, Reply};
use crate::assets::UI_FONT;
use crate::ids;
use crate::theme::{hsla, RailTheme};

/// React's width.
pub const WIDTH: f32 = 460.;
/// The tag list's width: the field's (the dialog's less its padding).
const LIST_WIDTH: f32 = WIDTH - 40.;

/// The priorities, as the select lists them (wire spellings, React's order).
const PRIORITIES: [Priority; 4] = [
    Priority::Low,
    Priority::Normal,
    Priority::High,
    Priority::Urgent,
];

/// What the form opens on.
#[derive(Clone, Debug)]
pub enum Seed {
    /// A new task; the project's tags are offered in the Tags field.
    New { tag_options: Vec<String> },
    /// An existing task's title, priority and description.
    Edit {
        id: i64,
        title: String,
        priority: Priority,
        description: String,
    },
}

impl Seed {
    pub fn mode(&self) -> FormMode {
        match self {
            Seed::New { .. } => FormMode::New,
            Seed::Edit { .. } => FormMode::Edit,
        }
    }
}

/// Open the form; true once the task was saved.
pub fn ask(
    host: &Host,
    tasks: Arc<dyn Tasks>,
    seed: Seed,
    cx: &mut App,
) -> impl Future<Output = bool> {
    let (reply, rx) = Reply::new();
    host.open(
        Box::new(move |ctl, window, cx| {
            reply.release_with(&ctl);
            let mode = seed.mode();
            let keys = Keys::new();
            let k = keys.clone();
            let form = cx.new(|cx| Form::new(tasks, seed, reply, ctl.clone(), k, window, cx));
            let focus = form.read(cx).title.read(cx).focus_handle(cx);
            keys.open_dialog(window, cx, move |dialog, _, cx| {
                let f = Frame::new(mode.title(), WIDTH).description(mode.description());
                frame(
                    dialog,
                    &f,
                    &ctl,
                    Some(form.clone().into_any_element()),
                    None,
                    cx,
                )
            });
            focus.focus(window, cx);
        }),
        cx,
    );
    async move { rx.await.unwrap_or(false) }
}

type PriorityState = SelectState<SearchableVec<&'static str>>;

pub struct Form {
    /// The task an edit saves to (none for a new task).
    edit: Option<i64>,
    title: Entity<InputState>,
    priority: Entity<PriorityState>,
    /// New tasks only.
    tags: Option<Entity<InputState>>,
    description: Entity<TextareaState>,
    tag_options: Vec<String>,
    /// The project's tags to offer for the field as it is now.
    suggestions: Vec<String>,
    /// The tag list is open (it shows when it also has suggestions).
    list_open: bool,
    highlight: Option<usize>,
    busy: bool,
    err: Option<SharedString>,
    tasks: Arc<dyn Tasks>,
    reply: Reply<bool>,
    ctl: Ctl,
    keys: Keys,
    _subs: Vec<Subscription>,
}

impl Form {
    fn new(
        tasks: Arc<dyn Tasks>,
        seed: Seed,
        reply: Reply<bool>,
        ctl: Ctl,
        keys: Keys,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (edit, title, priority, description, tag_options) = match seed {
            Seed::New { tag_options } => (
                None,
                String::new(),
                Priority::Normal,
                String::new(),
                tag_options,
            ),
            Seed::Edit {
                id,
                title,
                priority,
                description,
            } => (Some(id), title, priority, description, Vec::new()),
        };
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("What needs doing?")
                .default_value(title)
        });
        let index = PRIORITIES.iter().position(|p| *p == priority).unwrap_or(1);
        let items = SearchableVec::new(PRIORITIES.iter().map(|p| p.as_str()).collect::<Vec<_>>());
        let priority =
            cx.new(|cx| PriorityState::new(items, Some(IndexPath::new(index)), window, cx));
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder("Details, exit criteria…")
                .default_value(description)
        });
        let mut subs = Vec::new();
        let tags = edit.is_none().then(|| {
            let tags = cx.new(|cx| InputState::new(window, cx).placeholder("ui, backend"));
            subs.push(cx.subscribe(&tags, |f, _, ev: &InputEvent, cx| f.tags_event(ev, cx)));
            tags
        });
        let suggestions = tag_suggestions(&tag_options, "");
        Form {
            edit,
            title,
            priority,
            tags,
            description,
            tag_options,
            suggestions,
            list_open: false,
            highlight: None,
            busy: false,
            err: None,
            tasks,
            reply,
            ctl,
            keys,
            _subs: subs,
        }
    }

    fn mode(&self) -> FormMode {
        if self.edit.is_some() {
            FormMode::Edit
        } else {
            FormMode::New
        }
    }

    fn tags_value(&self, cx: &App) -> String {
        self.tags
            .as_ref()
            .map(|t| t.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// Work the suggestions out again from the field (after an edit or a pick).
    fn refresh_suggestions(&mut self, cx: &App) {
        self.suggestions = tag_suggestions(&self.tag_options, &self.tags_value(cx));
    }

    /// The list shows while open and with something to offer.
    fn list_shown(&self) -> bool {
        self.list_open && !self.suggestions.is_empty()
    }

    /// Focus or an edit opens the list; an edit highlights the first match when a tag is
    /// being typed (none otherwise); losing the focus closes it.
    fn tags_event(&mut self, ev: &InputEvent, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Focus => self.list_open = true,
            InputEvent::Blur => self.list_open = false,
            InputEvent::Change => {
                self.list_open = true;
                self.refresh_suggestions(cx);
                let typing = !current_token(&self.tags_value(cx)).is_empty();
                self.highlight = typing.then_some(0);
            }
            InputEvent::PressEnter { .. } => return,
        }
        cx.notify();
    }

    /// Up or Down: open the list and move the highlight, wrapping; from none, Down goes
    /// to the first and Up to the last.
    fn move_highlight(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let n = self.suggestions.len();
        if n == 0 {
            return false;
        }
        self.list_open = true;
        self.highlight = Some(match (self.highlight, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
        cx.notify();
        true
    }

    /// Put `tag` in place of the one being typed; the list stays open for the next.
    fn pick(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.tags.clone() else {
            return;
        };
        let next = apply_tag(&self.tags_value(cx), tag);
        field.update(cx, |s, cx| s.replace_all(next, window, cx));
        self.list_open = true;
        self.highlight = None;
        self.refresh_suggestions(cx);
        cx.notify();
    }

    fn pick_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.list_shown() {
            return false;
        }
        let Some(tag) = self
            .highlight
            .and_then(|i| self.suggestions.get(i).cloned())
        else {
            return false;
        };
        self.pick(&tag, window, cx);
        true
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let title = match validate_title(&self.title.read(cx).value()) {
            Ok(t) => t,
            Err(e) => {
                self.err = Some(e.into());
                cx.notify();
                return;
            }
        };
        let priority = self
            .priority
            .read(cx)
            .selected_value()
            .and_then(|v| PRIORITIES.iter().find(|p| p.as_str() == *v).copied())
            .unwrap_or_default();
        let description = self.description.read(cx).value().trim().to_string();
        let save = match self.edit {
            None => {
                let tags = parse_tags(&self.tags_value(cx));
                let fut = self.tasks.task_new(&title, &description, priority, tags);
                cx.background_executor()
                    .spawn(async move { fut.await.map(|_| ()) })
            }
            Some(id) => {
                let patch = TaskUpdatePatch {
                    title: Some(title),
                    description: Some(description),
                    priority: Some(priority),
                    ..Default::default()
                };
                let fut = self.tasks.task_update(id, patch);
                cx.background_executor().spawn(fut)
            }
        };
        self.busy = true;
        self.err = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                // Closed meanwhile: the write landed; the board follows its event.
                if !f.ctl.is_current() {
                    return;
                }
                match result {
                    Ok(()) => {
                        f.reply.send(true);
                        f.ctl.close(cx);
                    }
                    Err(e) => {
                        f.err = Some(e.message().to_string().into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let this = cx.weak_entity();
        let ctl = self.ctl.clone();
        let field = |id: &'static str| div().id(id).flex().flex_col().gap(px(6.)).test_support();
        let tags =
            self.tags.clone().map(|input| {
                let shown = self.list_shown();
                let list = shown.then(|| {
                    let highlight = self.highlight;
                    div()
                        .id(ids::TASK_FORM_TAG_LIST)
                        .test_support()
                        .aria_label("Project tags")
                        .w(px(LIST_WIDTH))
                        .mt(px(4.))
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .rounded(px(CARD_RADIUS))
                        .border_1()
                        .border_color(hsla(t.line))
                        .bg(hsla(t.bg2))
                        .p(px(4.))
                        .children(self.suggestions.clone().into_iter().enumerate().map(
                            |(i, tag)| {
                                let on = highlight == Some(i);
                                let pick = tag.clone();
                                div()
                                    .id(ids::task_form_tag(&tag))
                                    .rounded(px(CHIP_RADIUS))
                                    .px(px(8.))
                                    .py(px(6.))
                                    .text_size(px(11.5))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_color(hsla(if on { t.tx1 } else { t.tx2 }))
                                    .when(on, |d| d.bg(hsla(t.bg3)))
                                    .cursor_pointer()
                                    .on_hover(cx.listener(move |f, hovered: &bool, _, cx| {
                                        if *hovered {
                                            f.highlight = Some(i);
                                            cx.notify();
                                        }
                                    }))
                                    // Keep the focus in the field: the list stays for the next tag.
                                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _| {
                                        window.prevent_default()
                                    })
                                    .on_click(cx.listener(move |f, _, window, cx| {
                                        f.pick(&pick, window, cx)
                                    }))
                                    .child(tag.clone())
                                    .test_text(tag)
                                    .test_support()
                            },
                        ))
                });
                field(ids::TASK_FORM_TAGS)
                    .child(section_label("Tags", Some("(comma-separated)"), 0., cx))
                    .child(
                        div()
                            .id(ids::TASK_FORM_TAGS_INPUT)
                            .relative()
                            .capture_action(cx.listener(|f, _: &MoveDown, _, cx| {
                                if f.move_highlight(true, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|f, _: &MoveUp, _, cx| {
                                if f.move_highlight(false, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|f, _: &Enter, window, cx| {
                                if f.pick_highlighted(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|f, _: &Escape, _, cx| {
                                if f.list_shown() {
                                    f.list_open = false;
                                    cx.notify();
                                    cx.stop_propagation();
                                }
                            }))
                            // A click in the field opens the list; the field takes its own
                            // mouse-down, so this listens first.
                            .capture_any_mouse_down(cx.listener(|f, _, _, cx| {
                                f.list_open = true;
                                cx.notify();
                            }))
                            .child(Input::new(&input))
                            // Drawn over the rest of the dialog, so its scroll area can't
                            // clip it.
                            .children(list.map(|list| {
                                div().absolute().top_full().left_0().child(deferred(
                                    anchored().snap_to_window().child(list.occlude()),
                                ))
                            }))
                            .test_support(),
                    )
            });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .mt(px(8.))
            .font_family(UI_FONT)
            .child(
                field(ids::TASK_FORM_TITLE)
                    .child(section_label("Title", None, 0., cx))
                    .child(Input::new(&self.title)),
            )
            .child(
                field(ids::TASK_FORM_PRIORITY)
                    .child(section_label("Priority", None, 0., cx))
                    .child(Select::new(&self.priority)),
            )
            .children(tags)
            .child(
                field(ids::TASK_FORM_DESCRIPTION)
                    .child(section_label("Description", None, 0., cx))
                    .child(Textarea::new(&self.description)),
            )
            .children(
                self.err
                    .clone()
                    .map(|e| error_line(ids::TASK_FORM_ERROR, e, cx)),
            )
            .child(
                div().mt(px(8.)).child(footer([
                    Button::new(ids::TASK_FORM_CANCEL, "Cancel", Tone::Ghost)
                        .stop(&self.keys, cx)
                        .on_click(move |_, cx| ctl.close(cx)),
                    Button::new(
                        ids::TASK_FORM_SUBMIT,
                        self.mode().submit_label(),
                        Tone::Primary,
                    )
                    .disabled(self.busy)
                    .stop(&self.keys, cx)
                    .on_click(on(&this, |f, cx| f.submit(cx))),
                ])),
            )
    }
}
