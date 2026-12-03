//! The keybinding help (`KeybindingHelp.tsx`): a modal cheatsheet over the keymap's table
//! (`crate::keymap::bindings::DEFAULT_BINDINGS`), in table order, `Global` then `Board`
//! (an empty group is not drawn), the nine lane chords as one `Ctrl 1 – 9` row.
//!
//! It exists only while open and paints as a deferred modal at [`layers::MODAL`]: above
//! the perf overlay and gpui-component's popups, below the toasts. The backdrop occludes
//! everything under it; a click on it closes the help, a click on the card doesn't.
//!
//! **Departure:** React leaves focus where it is and catches Esc with a window listener.
//! GPUI routes keys through the focused element's context chain, so the help takes the
//! keyboard in its own [`KEY_CONTEXT`] (Esc and `?` close it from there) and the shell
//! gives it back on close. GPUI has no backdrop blur; the dim backdrop is drawn without it.

use crate::keymap::bindings::{
    help_entries, help_rows, key_chips, Chip, HelpGroup, HelpRow, HelpSection,
};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    deferred, div, point, px, relative, AnyElement, BoxShadow, ClickEvent, Context, EventEmitter,
    FocusHandle, FontWeight, MouseButton, MouseDownEvent, Render, Role, ScrollHandle,
    TestSupportExt, WeakFocusHandle, Window,
};

use crate::a11y::A11yFlagsExt as _;
use crate::ids;
use crate::layers;
use crate::theme::{hsla, RailTheme};

/// The help's key context: Esc and `?` close it from here.
pub const KEY_CONTEXT: &str = "KeybindingHelp";

/// The keys column's width.
const KEYS_W: f32 = 130.;

pub struct HelpOverlay {
    focus: FocusHandle,
    previous: Option<WeakFocusHandle>,
    sections: Vec<HelpSection>,
    scroll: ScrollHandle,
    #[cfg(test)]
    card_downs: u64,
}

/// What the help asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelpEvent {
    Close,
}

impl EventEmitter<HelpEvent> for HelpOverlay {}

impl HelpOverlay {
    /// Build the rows, remember what had the keyboard, and take it.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let previous = window.focused(cx).map(|h| h.downgrade());
        window.focus(&focus, cx);
        HelpOverlay {
            focus,
            previous,
            sections: sections(cfg!(target_os = "macos")),
            scroll: ScrollHandle::new(),
            #[cfg(test)]
            card_downs: 0,
        }
    }

    #[cfg(test)]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// What had the keyboard when the help opened.
    pub fn previous(&self) -> Option<&WeakFocusHandle> {
        self.previous.as_ref()
    }

    /// What should get the keyboard back on close, when something took over meanwhile (a
    /// chord showed another pane or the diff view under the help).
    pub fn set_previous(&mut self, handle: WeakFocusHandle) {
        self.previous = Some(handle);
    }

    /// Mouse-downs the card took (the paint-order test).
    #[cfg(test)]
    pub fn card_downs(&self) -> u64 {
        self.card_downs
    }
}

/// The table's sections, with the app's own keys (`keymap::ADDITIONS`, which React's table
/// doesn't have) after the Global rows.
fn sections(mac: bool) -> Vec<HelpSection> {
    let mut sections = help_rows(&help_entries(), mac);
    if let Some(global) = sections.iter_mut().find(|s| s.group == HelpGroup::Global) {
        // App additions: not in React's table.
        global
            .rows
            .extend(crate::keymap::ADDITIONS.iter().map(|a| HelpRow {
                id: a.id,
                chips: key_chips(a.keys, mac),
                label: a.label.into(),
            }));
    }
    sections
}

/// One `<kbd>` chip.
fn chip(text: &str, t: &RailTheme) -> AnyElement {
    div()
        .min_w(px(18.))
        .px(px(5.))
        .py(px(1.))
        .flex()
        .justify_center()
        .text_size(px(11.))
        .line_height(relative(1.4))
        .text_color(hsla(t.tx1))
        .bg(hsla(t.bg3))
        .border_1()
        .border_b_2()
        .border_color(hsla(t.line))
        .rounded(px(4.))
        .child(text.to_string())
        .test_text(text.to_string())
        .into_any_element()
}

fn chips(chips: &[Chip], t: &RailTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .children(chips.iter().map(|c| match c {
            Chip::Key(k) => chip(k, t),
            Chip::Dash => div().child("–").test_text("–").into_any_element(),
        }))
        .into_any_element()
}

fn row(r: &HelpRow, t: &RailTheme) -> AnyElement {
    div()
        .id(ids::help_row(r.id))
        .flex()
        .items_center()
        .py(px(4.))
        .child(
            div()
                .w(px(KEYS_W))
                .flex_none()
                .whitespace_nowrap()
                .child(chips(&r.chips, t)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .text_color(hsla(t.tx2))
                .child(r.label.clone())
                .test_text(r.label.clone()),
        )
        .test_support()
        .into_any_element()
}

impl Render for HelpOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let head = div()
            .flex()
            .items_center()
            .mb(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight(650.))
                    .text_color(hsla(t.tx1))
                    .child("Keyboard shortcuts")
                    .test_text("Keyboard shortcuts"),
            )
            .child(
                div()
                    .id(ids::HELP_CLOSE)
                    .role(Role::Button)
                    .aria_label("Close")
                    .ml_auto()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(hsla(t.tx3))
                    .hover(|s| s.text_color(hsla(t.tx1)))
                    .tooltip(|w, cx| Tooltip::new("Close").build(w, cx))
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(HelpEvent::Close)))
                    .child("✕")
                    .test_support()
                    .test_text("Close"),
            );
        let sections = self.sections.iter().map(|s| {
            div()
                .mb(px(12.))
                .child(
                    div()
                        .mb(px(4.))
                        .text_size(px(10.5))
                        .text_color(hsla(t.tx3))
                        .child(s.group.label().to_uppercase())
                        .test_text(s.group.label()),
                )
                .children(s.rows.iter().map(|r| row(r, &t)))
        });
        let foot = div()
            .mt(px(4.))
            .pt(px(8.))
            .border_t_1()
            .border_color(hsla(t.line))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .text_color(hsla(t.tx3))
            .child("Press")
            .child(chip("?", &t))
            .child("or")
            .child(chip("Esc", &t))
            .child("to close")
            .test_text("Press ? or Esc to close");
        // React's help is a plain panel; GPUI has no plain-text fallback, so it's a named,
        // modal dialog for assistive technology.
        let card = div()
            .id(ids::HELP_CARD)
            .role(Role::Dialog)
            .aria_label("Keyboard shortcuts")
            .w(px(480.))
            .max_w(relative(0.9))
            .max_h(relative(0.8))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(hsla(t.bg2))
            .border_1()
            .border_color(hsla(t.line))
            .rounded(px(10.))
            .shadow(vec![BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.5),
                offset: point(px(0.), px(16.)),
                blur_radius: px(48.),
                spread_radius: px(0.),
                inset: false,
            }])
            .pt(px(16.))
            .px(px(18.))
            .pb(px(12.))
            .text_color(hsla(t.tx1))
            // A click on the card never reaches the backdrop.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _: &MouseDownEvent, _, cx| {
                    #[cfg(test)]
                    {
                        _this.card_downs += 1;
                    }
                    cx.stop_propagation();
                }),
            )
            .child(head)
            .children(sections)
            .child(foot)
            .a11y_modal()
            .test_support();
        deferred(
            div()
                .id(ids::HELP_BACKDROP)
                .key_context(KEY_CONTEXT)
                .track_focus(&self.focus)
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::rgba(0x0a0c109e))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(HelpEvent::Close)),
                )
                .child(card)
                .test_support(),
        )
        .with_priority(layers::MODAL)
    }
}

#[cfg(test)]
#[path = "help_tests.rs"]
mod tests;
