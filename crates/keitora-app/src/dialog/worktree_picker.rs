//! The worktree picker (`WorktreePicker.tsx`): a view any dialog can hold. It discovers
//! a project root's git worktrees, shows them all checked, and tracks the chosen ones in
//! the project. Its states: discovering, a failed discovery (with Retry), none found, and
//! the list with "Track N worktrees" (disabled at none, "Saving…" while it saves, a save
//! error inline). Both ways out (done and dismissed) call `on_done`.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use crate::dialog::copy::{track_label, PickerVariant};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, svg, App, Context, FontWeight, Render, Role, SharedString, Task, TestSupportExt,
    Window,
};
use keitora_surfaces::Projects;
use keitora_surfaces::{WorktreeCandidate, WorktreeEntry};

use super::frame::{error_line, frame, heading, on, Button, Frame, Size, Tone, CHIP_RADIUS};
use super::{Host, Keys};
use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::ids;
use crate::theme::{hsla, RailTheme};

pub const DISCOVERING: &str = "Discovering worktrees…";
pub const FAILED: &str = "Could not discover worktrees";
pub const NONE_FOUND: &str = "No worktrees found";
pub const NONE_FOUND_DETAIL: &str =
    "No additional git worktrees were discovered under this project root.";
pub const PICK: &str = "Pick worktrees to track";
pub const PICK_DETAIL: &str = "Select the worktrees you want Keitora to manage.";

/// Called when the picker is done (tracked, or dismissed).
pub type OnDone = Rc<dyn Fn(&mut App)>;

enum Load {
    Loading,
    Failed(SharedString),
    Loaded(Vec<WorktreeCandidate>),
}

/// Open the picker on its own over project `key`'s root (the settings drawer's
/// `Re-discover worktrees`, React's modal variant): Escape, the backdrop and Cancel close
/// it; `on_done` runs once it is done (tracked or cancelled by its button).
pub fn open(
    host: &Host,
    projects: Arc<dyn Projects>,
    key: String,
    root: String,
    on_done: OnDone,
    cx: &mut App,
) {
    host.open(
        Box::new(move |ctl, window, cx| {
            let done: OnDone = {
                let ctl = ctl.clone();
                Rc::new(move |cx| {
                    ctl.close(cx);
                    on_done(cx);
                })
            };
            let keys = Keys::new();
            let k = keys.clone();
            let picker =
                cx.new(|cx| Picker::new(projects, key, root, PickerVariant::Modal, done, k, cx));
            keys.open_dialog(window, cx, move |dialog, _, cx| {
                // The picker draws its own heading.
                let f = Frame::untitled(super::add_project::WIDTH);
                frame(
                    dialog,
                    &f,
                    &ctl,
                    Some(picker.clone().into_any_element()),
                    None,
                    cx,
                )
            });
        }),
        cx,
    );
}

pub struct Picker {
    projects: Arc<dyn Projects>,
    /// The project's registry key, which the tracked list is written to.
    key: String,
    root: String,
    variant: PickerVariant,
    load: Load,
    chosen: BTreeSet<String>,
    saving: bool,
    save_error: Option<SharedString>,
    on_done: OnDone,
    /// The discovery in flight; a new one (Retry) drops the old, so a stale answer never
    /// lands.
    discovery: Option<Task<()>>,
    /// The keyboard of the dialog it is drawn in.
    keys: Keys,
}

impl Picker {
    /// A picker over project `key`'s root, discovering at once.
    pub fn new(
        projects: Arc<dyn Projects>,
        key: String,
        root: String,
        variant: PickerVariant,
        on_done: OnDone,
        keys: Keys,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut p = Picker {
            projects,
            key,
            root,
            variant,
            load: Load::Loading,
            chosen: BTreeSet::new(),
            saving: false,
            save_error: None,
            on_done,
            discovery: None,
            keys,
        };
        p.discover(cx);
        p
    }

    fn discover(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        cx.notify();
        let found = self.projects.discover_worktrees(&self.root);
        self.discovery = Some(cx.spawn(async move |this, cx| {
            let result = found.await;
            let _ = this.update(cx, |p, cx| {
                match result {
                    Ok(list) => {
                        // Everything starts checked (React's product decision).
                        p.chosen = list.iter().map(|c| c.name.clone()).collect();
                        p.load = Load::Loaded(list);
                    }
                    Err(e) => p.load = Load::Failed(e.message().to_string().into()),
                }
                cx.notify();
            });
        }));
    }

    fn toggle(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if !self.chosen.remove(name) {
            self.chosen.insert(name.to_string());
        }
        cx.notify();
    }

    fn track(&mut self, cx: &mut Context<Self>) {
        let Load::Loaded(list) = &self.load else {
            return;
        };
        if self.saving || self.chosen.is_empty() {
            return;
        }
        let entries: Vec<WorktreeEntry> = list
            .iter()
            .filter(|c| self.chosen.contains(&c.name))
            .map(|c| WorktreeEntry {
                name: c.name.clone(),
                path: c.path.clone(),
            })
            .collect();
        self.saving = true;
        self.save_error = None;
        cx.notify();
        let save = self.projects.set_worktrees(&self.key, entries);
        cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |p, cx| {
                p.saving = false;
                match result {
                    Ok(()) => (p.on_done.clone())(cx),
                    Err(e) => p.save_error = Some(e.message().to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let this = cx.weak_entity();
        let keys = self.keys.clone();
        let done = self.on_done.clone();
        let dismiss = move |_: &mut Window, cx: &mut App| done(cx);
        let col = div()
            .id(ids::PICKER)
            .flex()
            .flex_col()
            .gap(px(10.))
            .w_full()
            .font_family(UI_FONT)
            .test_support();
        match &self.load {
            Load::Loading => col.items_center().child(
                div()
                    .text_size(px(12.))
                    .text_color(hsla(t.tx2))
                    .child(DISCOVERING)
                    .test_text(DISCOVERING),
            ),
            Load::Failed(e) => col
                .child(heading(FAILED, None, cx))
                .child(error_line(ids::PICKER_ERROR, e.clone(), cx))
                .child(
                    Button::new(ids::PICKER_RETRY, "Retry", Tone::Primary)
                        .size(Size::Wide)
                        .stop(&keys, cx)
                        .on_click(on(&this, |p, cx| p.discover(cx))),
                )
                .child(
                    Button::new(
                        ids::PICKER_DISMISS,
                        self.variant.dismiss_label(),
                        Tone::Quiet,
                    )
                    .size(Size::Wide)
                    .stop(&keys, cx)
                    .on_click(dismiss),
                ),
            Load::Loaded(list) if list.is_empty() => col
                .child(heading(NONE_FOUND, Some(NONE_FOUND_DETAIL), cx))
                .child(
                    Button::new(
                        ids::PICKER_DISMISS,
                        self.variant.empty_label(),
                        Tone::Primary,
                    )
                    .size(Size::Wide)
                    .stop(&keys, cx)
                    .on_click(dismiss),
                ),
            Load::Loaded(list) => {
                let rows = list.iter().map(|c| {
                    let checked = self.chosen.contains(&c.name);
                    let name = c.name.clone();
                    let check = div()
                        .flex_none()
                        .mt(px(2.))
                        .size(px(14.))
                        .rounded(px(3.))
                        .border_1()
                        .border_color(hsla(if checked { t.accent } else { t.line }))
                        .bg(hsla(if checked { t.accent } else { t.bg3 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| {
                            d.child(
                                svg()
                                    .path(icon("check"))
                                    .size(px(10.))
                                    .text_color(hsla(t.bg0)),
                            )
                        });
                    div()
                        .id(ids::picker_row(&c.name))
                        .role(Role::CheckBox)
                        .aria_label(c.name.clone())
                        .flex()
                        .items_start()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(CHIP_RADIUS))
                        .border_1()
                        .border_color(hsla(t.line))
                        .bg(hsla(t.bg2))
                        .when(!self.saving, |d| {
                            let toggle = on(&this, move |p, cx| p.toggle(&name, cx));
                            d.cursor_pointer().on_click(move |_, w, cx| toggle(w, cx))
                        })
                        .child(check)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(hsla(t.tx1))
                                        .child(c.name.clone())
                                        .test_text(c.name.clone()),
                                )
                                .children(c.branch.clone().map(|b| {
                                    div()
                                        .text_size(px(11.))
                                        .text_color(hsla(t.tx3))
                                        .child(b.clone())
                                        .test_text(b)
                                }))
                                .child(
                                    div()
                                        .font_family(MONO_FONT)
                                        .text_size(px(10.5))
                                        .text_color(hsla(t.tx3))
                                        .child(c.path.clone())
                                        .test_text(c.path.clone()),
                                ),
                        )
                        .test_support()
                });
                let count = self.chosen.len();
                let label = track_label(count, self.saving);
                col.child(heading(PICK, Some(PICK_DETAIL), cx))
                    .child(div().flex().flex_col().gap(px(6.)).children(rows))
                    .children(
                        self.save_error
                            .clone()
                            .map(|e| error_line(ids::PICKER_ERROR, e, cx)),
                    )
                    .child(
                        Button::new(ids::PICKER_TRACK, label, Tone::Primary)
                            .size(Size::Wide)
                            .stop(&keys, cx)
                            .disabled(self.saving || count == 0)
                            .on_click(on(&this, |p, cx| p.track(cx))),
                    )
                    .child(
                        Button::new(
                            ids::PICKER_DISMISS,
                            self.variant.dismiss_label(),
                            Tone::Quiet,
                        )
                        .size(Size::Wide)
                        .disabled(self.saving)
                        .stop(&keys, cx)
                        .on_click(dismiss),
                    )
            }
        }
    }
}
