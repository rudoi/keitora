//! The app's chrome on gpui-component's `Dialog`, after the earlier TypeScript dialogs: `bg-1`, a line
//! border, the card radius, 20 px padding and a shadow; a 15 px semibold title, a 12 px
//! description, and a right-aligned footer of the app's own buttons (`buttonStyles.ts`).
//!
//! **Keyboard.** A dialog's buttons are keyboard stops ([`Button::stop`], handles from the
//! dialog's [`Keys`]). This reverses the earlier choice of plain, unfocusable buttons, which
//! left a keyboard user only Enter's one default. Focus still starts on the surface, which is
//! not a stop, so Enter there keeps the dialog's safe default; Tab reaches the buttons. Enter
//! on a focused button presses that button and can't also confirm: the button's key context
//! ([`super::BUTTON_CONTEXT`]) suppresses the dialog's Enter binding, since both firing would
//! answer twice (a focused Remove would also run the default, Cancel). A disabled or busy
//! button stays tracked but leaves the Tab order. The ✕ is not a stop (Escape does its job).
//! Outside a dialog (the settings drawer) a [`Button`] given a handle ([`Button::focus`]) is a
//! keyboard stop that stays one while disabled.

use std::rc::Rc;

use crate::theme::color::TRANSPARENT;
use gpui_kit::base::TestTextExt;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, point, px, svg, AnyElement, App, BoxShadow, Context, FocusHandle, FontWeight, Hsla, Role,
    SharedString, TestSupportExt, WeakEntity, Window,
};

use super::{Ctl, Keys, BUTTON_CONTEXT};
use crate::a11y::A11yFlagsExt as _;
use crate::assets::{icon, MONO_FONT, UI_FONT};
use crate::ids;
use crate::theme::{hsla, mix, RailTheme};

/// `--radius-card`.
pub const CARD_RADIUS: f32 = 11.;
/// `--radius-chip`.
pub const CHIP_RADIUS: f32 = 8.;

/// What a dialog's surface says and how it behaves.
pub struct Frame {
    /// `None`: no title row (a body that draws its own heading), unless it has a ✕.
    pub title: Option<SharedString>,
    pub description: Option<SharedString>,
    /// The surface's width (gpui-component clamps it to the window).
    pub width: f32,
    /// A busy dialog ignores Escape and the backdrop (React blocks both while it works).
    pub busy: bool,
    /// A ✕ beside the title, and what it does (only AddProject has one).
    pub close: Option<OnClick>,
}

impl Frame {
    pub fn new(title: impl Into<SharedString>, width: f32) -> Self {
        Frame {
            title: Some(title.into()),
            description: None,
            width,
            busy: false,
            close: None,
        }
    }

    /// A surface with no title row.
    pub fn untitled(width: f32) -> Self {
        Frame {
            title: None,
            ..Frame::new("", width)
        }
    }

    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }

    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.close = Some(Rc::new(f));
        self
    }
}

/// `dialog` with the app's chrome, `body` under the title, and `footer` at the bottom,
/// wired to its host: Escape and the backdrop close it (its answer reads as cancelled) and
/// the host hears that it went. Enter does nothing until the dialog sets its own `on_ok`.
pub fn frame(
    dialog: Dialog,
    f: &Frame,
    ctl: &Ctl,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
    cx: &App,
) -> Dialog {
    let t = RailTheme::of(cx);
    let shadow = BoxShadow {
        color: gpui_kit::hsla(0., 0., 0., if t.dark { 0.4 } else { 0.18 }),
        offset: point(px(0.), px(8.)),
        blur_radius: px(30.),
        spread_radius: px(0.),
        inset: false,
    };
    let title = div()
        .id(ids::DIALOG_TITLE)
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(t.tx1))
        .child(f.title.clone().unwrap_or_default())
        .test_text(f.title.clone().unwrap_or_default())
        .test_support();
    let close = f.close.clone().map(|on_close| {
        div()
            .id(ids::DIALOG_CLOSE)
            .role(Role::Button)
            .aria_label("Close")
            .cursor_pointer()
            .on_click(move |_, window, cx| on_close(window, cx))
            .child(svg().path(icon("x")).size(px(16.)).text_color(hsla(t.tx3)))
            .test_support()
    });
    let head = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .font_family(UI_FONT)
        // A body that draws its own heading (the picker on its own) has no title row.
        .when(f.title.is_some() || close.is_some(), |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(title)
                    .children(close),
            )
        })
        .children(f.description.clone().map(|d| {
            div()
                .id(ids::DIALOG_DESCRIPTION)
                .text_size(px(12.))
                .line_height(px(19.5))
                .text_color(hsla(t.tx3))
                .whitespace_normal()
                .child(d.clone())
                .test_text(d)
                .test_support()
        }))
        .children(body);
    let closed = ctl.clone();
    // Named by its title and described by its description (Radix's `aria-labelledby` and
    // `aria-describedby`), through the patched gpui-component.
    let dialog = match f.title.clone() {
        Some(t) => dialog.accessibility_label(t),
        None => dialog,
    };
    let dialog = match f.description.clone() {
        Some(d) => dialog.accessibility_description(d),
        None => dialog,
    };
    dialog
        .w(px(f.width))
        // Centred, as React's are; gpui-component's own ✕ is off (the frame draws one
        // when a dialog has it).
        .centered()
        .close_button(false)
        .keyboard(!f.busy)
        .overlay_closable(!f.busy)
        .bg(hsla(t.bg1))
        .border_1()
        .border_color(hsla(t.line))
        .rounded(px(CARD_RADIUS))
        .p(px(20.))
        .shadow(vec![shadow])
        .child(head)
        .when_some(footer, |d, footer| d.footer(footer))
        .on_ok(|_, _, _| false)
        .on_cancel(|_, _, _| true)
        .on_close(move |_, _, cx| closed.closed(cx))
}

/// A right-aligned row of buttons, 8 px apart.
pub fn footer(buttons: impl IntoIterator<Item = Button>) -> AnyElement {
    div()
        .flex()
        .justify_end()
        .gap(px(8.))
        .font_family(UI_FONT)
        .children(buttons)
        .into_any_element()
}

/// A centred heading and its line (React's `msg-card` `<b>` and `<p>`).
pub fn heading(title: &'static str, detail: Option<&'static str>, cx: &App) -> AnyElement {
    let t = RailTheme::of(cx);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(t.tx1))
                .child(title)
                .test_text(title),
        )
        .children(detail.map(|d| {
            div()
                .text_size(px(12.))
                .text_color(hsla(t.tx2))
                .text_center()
                .child(d)
                .test_text(d)
        }))
        .into_any_element()
}

/// A field or section's label: uppercase, 10.5 px, `tx-3`, with an optional muted note
/// after it and `below` px under it (the forms' and the inspector's labels).
pub fn section_label(
    text: &'static str,
    note: Option<&'static str>,
    below: f32,
    cx: &App,
) -> impl IntoElement {
    let t = RailTheme::of(cx);
    div()
        .mb(px(below))
        .flex()
        .gap(px(4.))
        .text_size(px(10.5))
        .text_color(hsla(t.tx3))
        .child(text.to_uppercase())
        .children(note.map(|n| div().opacity(0.7).child(n)))
        .test_text(text)
}

/// A backend's refusal, inline: mono, urgent.
pub fn error_line(id: &'static str, text: SharedString, cx: &App) -> AnyElement {
    div()
        .id(id)
        .font_family(MONO_FONT)
        .text_size(px(11.))
        .text_color(hsla(RailTheme::of(cx).urgent))
        .child(text.clone())
        .test_text(text)
        .test_support()
        .into_any_element()
}

/// A click that updates the view `this` (a dialog's flow), for a [`Button`].
pub fn on<V: 'static>(
    this: &WeakEntity<V>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, cx| {
        let _ = this.update(cx, |v, cx| f(v, cx));
    }
}

/// [`on`], for a click that also needs the window (an input's update, a dialog it opens).
pub fn on_in<V: 'static>(
    this: &WeakEntity<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |window, cx| {
        let _ = this.update(cx, |v, cx| f(v, window, cx));
    }
}

/// How a button looks (`buttonStyles.ts` and the confirm's own classes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// `btnGhost`: `bg-3`, line border, `tx-1`.
    Ghost,
    /// The confirm's button: outlined in accent, accent text, semibold.
    Accent,
    /// The confirm's danger button: outlined in urgent, urgent text, semibold.
    Danger,
    /// `btnPrimary`: an accent fill.
    Primary,
    /// A quiet way out (`pane-btn` made transparent): line border, `tx-2`.
    Quiet,
    /// `btnGhost` with urgent text (the inspector's Delete).
    GhostUrgent,
    /// An urgent fill, white text (the inspector's "Confirm delete?").
    Urgent,
}

/// How a button is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// A footer button, as wide as its label.
    Compact,
    /// Full width, label centred, 12 px (the add-project flow's buttons).
    Wide,
    /// A full-width choice row: left-aligned, 12 px, taller (QuitConfirm's choices).
    Row,
    /// An even share of its row, label centred, 11.5 px (the inspector's footer).
    Share,
    /// A small square-ish button, 24 px tall and at least 26 px wide (the font size row's).
    Small,
}

pub type OnClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// One of a dialog's buttons.
#[derive(IntoElement)]
pub struct Button {
    id: SharedString,
    label: SharedString,
    tone: Tone,
    bold: bool,
    disabled: bool,
    /// Work is in flight: dimmed and inert, a spinner before the label.
    busy: bool,
    size: Size,
    /// Muted text after the label (QuitConfirm's "(sessions keep running)").
    suffix: Option<SharedString>,
    /// A tooltip (React's `title`).
    title: Option<SharedString>,
    on_click: Option<OnClick>,
    /// The keyboard stop it is, when it has one ([`Button::focus`], [`Button::stop`]).
    focus: Option<FocusHandle>,
    /// A dialog's stop ([`Button::stop`]): out of the Tab order while disabled, and in the
    /// dialog button key context.
    in_dialog: bool,
    /// What it is to assistive technology, when not a plain button named by its label
    /// ([`Button::a11y`]).
    a11y: Option<(Role, SharedString)>,
    /// Pressed or on (`aria-pressed`, a switch's state), when it is a two-state control.
    toggled: Option<bool>,
}

impl Button {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, tone: Tone) -> Self {
        Button {
            id: id.into(),
            label: label.into(),
            tone,
            bold: matches!(
                tone,
                Tone::Accent | Tone::Danger | Tone::Primary | Tone::Urgent
            ),
            disabled: false,
            busy: false,
            size: Size::Compact,
            suffix: None,
            title: None,
            on_click: None,
            focus: None,
            in_dialog: false,
            a11y: None,
            toggled: None,
        }
    }

    /// A keyboard stop on `focus` (a handle made with `.tab_stop(true)`), through
    /// [`crate::a11y::tab_stop`]: Tab reaches it, Enter and Space click it, a mouse press
    /// leaves the keyboard where it was. A disabled one stays a stop, saying it's disabled.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// A dialog's keyboard stop, its handle from the dialog's `keys` by its id: Tab reaches it
    /// while it is enabled, Enter and Space press it (not the dialog's default), a mouse press
    /// leaves the keyboard where it was. Disabled or busy, it keeps its handle (one that has
    /// the keyboard keeps it, so the keyboard stays in the dialog) but Tab passes it by.
    pub fn stop(mut self, keys: &Keys, cx: &App) -> Self {
        self.focus = Some(keys.of(self.id.clone(), cx));
        self.in_dialog = true;
        self
    }

    /// Its role and accessible name, when it isn't a plain button named by its label (a
    /// switch named by its row's label, say).
    pub fn a11y(mut self, role: Role, name: impl Into<SharedString>) -> Self {
        self.a11y = Some((role, name.into()));
        self
    }

    /// A two-state control: pressed (a toggle button) or on (a switch).
    pub fn toggled(mut self, on: bool) -> Self {
        self.toggled = Some(on);
        self
    }

    /// A tooltip on hover (React's `title`), disabled or not.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    /// Dimmed and inert.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Its work is in flight (React's disabled button with the `Loader2` spinner): dimmed
    /// and inert, the spinner (`{id}-spinner`) before the label.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    pub fn suffix(mut self, suffix: impl Into<SharedString>) -> Self {
        self.suffix = Some(suffix.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = RailTheme::of(cx);
        let (bg, border, text): (Hsla, Hsla, Hsla) = match self.tone {
            Tone::Ghost => (hsla(t.bg3), hsla(t.line), hsla(t.tx1)),
            Tone::Accent => (
                hsla(t.bg3),
                hsla(mix(t.accent, 60., TRANSPARENT)),
                hsla(t.accent_text),
            ),
            Tone::Danger => (
                hsla(t.bg3),
                hsla(mix(t.urgent, 60., TRANSPARENT)),
                hsla(t.urgent),
            ),
            Tone::Primary => (hsla(t.accent), hsla(t.accent), t.derived().board.on_accent),
            Tone::Quiet => (hsla(TRANSPARENT), hsla(t.line), hsla(t.tx2)),
            Tone::GhostUrgent => (hsla(t.bg3), hsla(t.line), hsla(t.urgent)),
            Tone::Urgent => (hsla(t.urgent), hsla(t.urgent), gpui_kit::white()),
        };
        let muted = hsla(t.tx3);
        let disabled = self.disabled || self.busy;
        let spinner = self.busy.then(|| {
            crate::spinner::spinner(
                SharedString::from(format!("{}-spinner", self.id)),
                12.,
                text,
            )
        });
        let on_click = self.on_click.filter(|_| !disabled);
        let label = self.label.clone();
        let (role, name) = self.a11y.unwrap_or_else(|| (Role::Button, label.clone()));
        let ring = hsla(t.accent_text);
        div()
            .id(self.id)
            .role(role)
            .aria_label(name)
            .when_some(self.toggled, |d, on| {
                d.aria_toggled(crate::a11y::toggled(on))
            })
            .flex()
            .items_center()
            .px(px(14.))
            .map(|d| match self.size {
                Size::Row => d.w_full().gap(px(4.)).py(px(8.)).text_size(px(12.)),
                Size::Wide => d.w_full().justify_center().py(px(6.)).text_size(px(12.)),
                Size::Share => d
                    .flex_1()
                    .justify_center()
                    .whitespace_nowrap()
                    .py(px(6.))
                    .text_size(px(11.5)),
                Size::Compact => d
                    .flex_none()
                    .justify_center()
                    .py(px(6.))
                    .text_size(px(11.5)),
                Size::Small => d
                    .flex_none()
                    .justify_center()
                    .min_w(px(26.))
                    .h(px(24.))
                    .px(px(8.))
                    .text_size(px(11.5)),
            })
            .rounded(px(CHIP_RADIUS))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(text)
            .when(self.bold, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(disabled, |d| d.opacity(0.6))
            .when_some(self.title, |d, title| {
                d.tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
            })
            .when_some(on_click, |d, f| {
                d.cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .on_click(move |_, window, cx| f(window, cx))
            })
            .when_some(spinner, |d, s| d.gap(px(6.)).child(s))
            .child(label.clone())
            .when_some(self.suffix, |d, s| {
                d.child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(muted)
                        .child(s.clone())
                        .test_text(s),
                )
            })
            .a11y_disabled(disabled)
            .test_text(label)
            .test_support()
            .when_some(self.focus, |d, f| {
                if self.in_dialog {
                    let f = f.tab_stop(!disabled);
                    crate::a11y::tab_stop(d.key_context(BUTTON_CONTEXT), &f, ring)
                } else {
                    crate::a11y::tab_stop(d, &f, ring)
                }
            })
    }
}
