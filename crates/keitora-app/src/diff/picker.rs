//! The header's diff-base picker (`DiffBasePicker` in `DiffView.tsx`): `vs {label} ▾` opens
//! a menu of Project default, Auto, Upstream, a ref's tip and a fork point; the last two
//! open a text step (Back, Apply; Enter applies an entry that isn't empty).
//!
//! Escape is layered (a deliberate departure: React's Escape in the text step also closes
//! the whole view): in the text step it goes back to the menu, on the menu it closes the
//! menu, and only then does it close the view.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    deferred, div, px, svg, App, Context, Entity, Focusable, IntoElement, KeyBinding, MouseButton,
    SharedString, Subscription, TestSupportExt, Window,
};
use keitora_surfaces::diff::{base_label, DiffBase};

use super::{DiffView, Tt};
use crate::assets::icon;
use crate::ids;
use crate::theme::DiffColors;

/// The picker's key context (its text field inside it is `"Input"`).
pub const PICKER_CONTEXT: &str = "DiffBasePicker";

gpui_kit::actions!(
    diff_base_picker,
    [
        /// Leave the text step for the menu (Escape in the field).
        PickerBack,
    ]
);

/// The field takes Escape itself, so it is bound again deeper.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        PickerBack,
        Some("DiffBasePicker > Input"),
    )]);
}

/// Which text step is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A ref to compare against at its tip.
    Ref,
    /// A parent branch whose fork point is the base.
    ForkPoint,
}

impl Entry {
    fn prompt(self) -> &'static str {
        match self {
            Entry::Ref => "Ref to diff against (tip)",
            Entry::ForkPoint => "Parent branch (fork point)",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Entry::Ref => "origin/release-5.2",
            Entry::ForkPoint => "develop",
        }
    }

    fn base(self, text: &str) -> Option<DiffBase> {
        let v = text.trim();
        if v.is_empty() {
            return None;
        }
        Some(match self {
            Entry::Ref => DiffBase::Ref { name: v.into() },
            Entry::ForkPoint => DiffBase::ForkPoint { parent: v.into() },
        })
    }
}

#[derive(Default)]
pub struct Picker {
    pub open: bool,
    /// The pointer is over the trigger: its own click toggles the menu, so the menu's
    /// outside-click close leaves it alone.
    trigger_hovered: bool,
    pub entry: Option<Entry>,
    input: Option<Entity<InputState>>,
    _input_events: Option<Subscription>,
}

impl DiffView {
    #[cfg(test)]
    pub fn picker_open(&self) -> bool {
        self.picker.open
    }

    #[cfg(test)]
    pub fn picker_entry(&self) -> Option<Entry> {
        self.picker.entry
    }

    pub fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.open {
            self.close_picker(window, cx);
        } else {
            self.picker.open = true;
            self.picker.entry = None;
            cx.notify();
        }
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.open = false;
        self.picker_back(window, cx);
    }

    /// Escape from inside the picker: the text step goes back to the menu, the menu closes.
    pub fn picker_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.entry.is_some() {
            self.picker_back(window, cx);
        } else {
            self.close_picker(window, cx);
        }
    }

    pub fn picker_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.entry = None;
        self.focus(window, cx);
        cx.notify();
    }

    /// Pick a base (or the project default, `None`) and close.
    pub fn choose_base(
        &mut self,
        base: Option<DiffBase>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_picker(window, cx);
        self.apply_base(base, cx);
    }

    /// Open a text step, with an empty field that takes the keyboard.
    pub fn start_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(entry.placeholder()));
        let events = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_entry(window, cx);
            }
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.picker.input = Some(input);
        self.picker._input_events = Some(events);
        self.picker.entry = Some(entry);
        cx.notify();
    }

    /// Set the text step's field (tests and demos).
    #[cfg(test)]
    pub fn set_entry_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.picker.input {
            let text = text.to_string();
            input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
    }

    /// Apply the text step; an empty field does nothing.
    pub fn submit_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(entry), Some(input)) = (self.picker.entry, &self.picker.input) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if let Some(base) = entry.base(&text) {
            self.choose_base(Some(base), window, cx);
        }
    }

    /// The trigger and, while open, the menu below it.
    pub(super) fn render_picker(
        &self,
        c: &'static DiffColors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label: SharedString = format!("vs {}", base_label(self.base.as_ref())).into();
        let broken = self.base.as_ref().is_some_and(|b| b.error.is_some());
        let tone = if broken { c.urgent } else { c.tx3 };
        let trigger = div()
            .id(ids::DIFF_BASE_TRIGGER)
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .rounded(px(4.))
            .text_size(px(12.))
            .text_color(tone)
            .cursor_pointer()
            .hover(|s| s.bg(c.bg3))
            .on_hover(cx.listener(|v, hovered: &bool, _, _| v.picker.trigger_hovered = *hovered))
            .on_click(cx.listener(|v, _, window, cx| v.toggle_picker(window, cx)))
            .child(label.clone())
            .child(
                svg()
                    .path(icon("chevron-down"))
                    .size(px(11.))
                    .text_color(tone),
            )
            .test_support()
            .tt(|| label);
        let menu = self.picker.open.then(|| {
            let body = match (self.picker.entry, &self.picker.input) {
                (Some(entry), Some(input)) => entry_step(entry, input, c, cx).into_any_element(),
                _ => menu_items(c, cx).into_any_element(),
            };
            deferred(
                div()
                    .id(ids::DIFF_BASE_MENU)
                    .key_context(PICKER_CONTEXT)
                    .on_action(
                        cx.listener(|v, _: &PickerBack, window, cx| v.picker_back(window, cx)),
                    )
                    .on_mouse_down_out(cx.listener(|v, _, window, cx| {
                        if !v.picker.trigger_hovered {
                            v.close_picker(window, cx);
                        }
                    }))
                    .occlude()
                    .absolute()
                    .top(px(22.))
                    .left_0()
                    .w(px(224.))
                    .p(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(c.line)
                    .bg(c.bg2)
                    .shadow_lg()
                    .text_size(px(12.))
                    .child(body)
                    .test_support(),
            )
            .with_priority(1)
        });
        div().relative().child(trigger).children(menu)
    }
}

fn item(
    id: &'static str,
    label: &'static str,
    c: &'static DiffColors,
    cx: &mut Context<DiffView>,
    on: impl Fn(&mut DiffView, &mut Window, &mut Context<DiffView>) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(4.))
        .text_color(c.tx2)
        .cursor_pointer()
        .hover(|s| s.bg(c.bg3).text_color(c.tx1))
        .on_click(cx.listener(move |v, _, window, cx| on(v, window, cx)))
        .child(label)
        .test_support()
        .tt(|| label)
}

fn menu_items(c: &'static DiffColors, cx: &mut Context<DiffView>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .child(item(
            ids::DIFF_BASE_DEFAULT,
            "Project default",
            c,
            cx,
            |v, w, cx| v.choose_base(None, w, cx),
        ))
        .child(item(
            ids::DIFF_BASE_AUTO,
            "Auto (origin/main \u{2192} main)",
            c,
            cx,
            |v, w, cx| v.choose_base(Some(DiffBase::Auto), w, cx),
        ))
        .child(item(
            ids::DIFF_BASE_UPSTREAM,
            "Upstream (@{upstream})",
            c,
            cx,
            |v, w, cx| v.choose_base(Some(DiffBase::Upstream), w, cx),
        ))
        .child(item(
            ids::DIFF_BASE_REF,
            "Compare to a ref's tip\u{2026}",
            c,
            cx,
            |v, w, cx| v.start_entry(Entry::Ref, w, cx),
        ))
        .child(item(
            ids::DIFF_BASE_FORK,
            "Fork point of\u{2026}",
            c,
            cx,
            |v, w, cx| v.start_entry(Entry::ForkPoint, w, cx),
        ))
}

fn entry_step(
    entry: Entry,
    input: &Entity<InputState>,
    c: &'static DiffColors,
    cx: &mut Context<DiffView>,
) -> impl IntoElement {
    let button = |id: &'static str,
                  label: &'static str,
                  primary: bool,
                  click: fn(&mut DiffView, &mut Window, &mut Context<DiffView>)| {
        div()
            .id(id)
            .on_click(cx.listener(move |v, _, w, cx| click(v, w, cx)))
            .px(px(8.))
            .py(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .when(primary, |d| d.bg(c.accent_dim).text_color(c.accent_text))
            .when(!primary, |d| d.text_color(c.tx2).hover(|s| s.bg(c.bg3)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label)
            .test_support()
            .tt(|| label)
    };
    div()
        .p(px(4.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_color(c.tx3)
                .child(entry.prompt())
                .tt(|| entry.prompt()),
        )
        .child(Input::new(input).font_family(crate::assets::MONO_FONT))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(4.))
                .child(button(ids::DIFF_BASE_BACK, "Back", false, |v, w, cx| {
                    v.picker_back(w, cx)
                }))
                .child(button(ids::DIFF_BASE_APPLY, "Apply", true, |v, w, cx| {
                    v.submit_entry(w, cx)
                })),
        )
}
