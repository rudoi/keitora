//! The drawer's Appearance section: the Theme select over every mode React offers
//! (`THEME_MODES`, `themeLabel`), applied at once and saved by the shell, with React's
//! note; then the terminal font size row, and the "Send F6 to terminal" switch.
//!
//! **Addition:** React has no font size row (only the zoom chords and their HUD). The row's
//! `−`, `+` and `Reset` go through the shell's zoom path, so the HUD shows and the size is
//! saved exactly as for the chords.
//!
//! **Addition:** "Send F6 to terminal" (the app's state file, `terminal.send_f6`): F6 and
//! Shift+F6 in a focused pane go to its program rather than moving between regions. The
//! shell keeps the value; a toggle saves it and tells the shell.

use crate::theme::mode::{ThemeMode, THEME_MODES};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, EventEmitter, FontWeight, Render, Role, SharedString,
    Subscription, TestSupportExt, WeakEntity, Window,
};
use keitora_terminal::font_size::FontZoom;

use super::{field_look, flip_switch, labeled_row, note, section, section_title, switch, Stops};
use crate::dialog::frame::{on, Button, Size, Tone};
use crate::ids;
use crate::state_file::StateFile;
use crate::theme::{hsla, AppTheme, RailTheme};

/// The note under the select.
pub const THEME_NOTE: &str =
    "System follows your OS light/dark setting. The named palettes are all dark.";

/// The F6 switch's row label (its accessible name) and note.
pub const SEND_F6: &str = "Send F6 to terminal";
pub const SEND_F6_NOTE: &str =
    "F6 and Shift+F6 go to the program in a focused pane (mc, htop) instead of moving between regions.";

/// The select's width (`w-44`).
const SELECT_W: f32 = 176.;

type Labels = SearchableVec<&'static str>;
type ThemeSelect = SelectState<Labels>;

/// What the section asks of the drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceEvent {
    Zoom(FontZoom),
    /// "Send F6 to terminal" was switched (and saved).
    SendF6(bool),
}

pub struct AppearanceSection {
    theme: Entity<ThemeSelect>,
    font_size: f32,
    send_f6: bool,
    state: StateFile,
    stops: Stops,
    _sub: Subscription,
}

impl EventEmitter<AppearanceEvent> for AppearanceSection {}

/// The mode a select label names.
pub fn mode_for_label(label: &str) -> Option<ThemeMode> {
    THEME_MODES.iter().copied().find(|m| m.label() == label)
}

impl AppearanceSection {
    /// The select starts on the app's mode (Dark before the theme is set up); a choice is
    /// saved to `state`.
    pub fn new(
        font_size: f32,
        send_f6: bool,
        state: StateFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = cx
            .try_global::<AppTheme>()
            .map_or(ThemeMode::Dark, |a| a.mode);
        let index = THEME_MODES.iter().position(|m| *m == mode);
        let labels = Labels::new(THEME_MODES.iter().map(|m| m.label()).collect::<Vec<_>>());
        let theme = cx.new(|cx| ThemeSelect::new(labels, index.map(IndexPath::new), window, cx));
        let saved = state.clone();
        let sub = cx.subscribe(&theme, move |_, _, ev: &SelectEvent<Labels>, cx| {
            let SelectEvent::Confirm(Some(label)) = ev else {
                return;
            };
            if let Some(mode) = mode_for_label(label) {
                crate::theme::choose_mode(mode, &saved, cx);
            }
        });
        AppearanceSection {
            theme,
            font_size,
            send_f6,
            state,
            stops: Stops::default(),
            _sub: sub,
        }
    }

    /// The F6 switch: save the flipped value and tell the shell; a failed save keeps the
    /// old one and toasts.
    fn toggle_send_f6(&mut self, cx: &mut Context<Self>) {
        let state = &self.state;
        if let Some(on) = flip_switch(&mut self.send_f6, |on| state.save_send_f6(on), cx) {
            cx.emit(AppearanceEvent::SendF6(on));
        }
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        if self.font_size != size {
            self.font_size = size;
            cx.notify();
        }
    }

    /// The size the row shows.
    #[cfg(test)]
    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// The label the select shows.
    #[cfg(test)]
    pub fn selected_label(&self, cx: &gpui_kit::App) -> Option<&'static str> {
        self.theme.read(cx).selected_value().copied()
    }
}

/// One of the font row's small buttons (`btnGhost`, chip radius), a keyboard stop named
/// `name` (its label is a glyph).
fn font_button(
    id: &'static str,
    label: &'static str,
    name: &'static str,
    zoom: FontZoom,
    me: &WeakEntity<AppearanceSection>,
    stops: &mut Stops,
    cx: &App,
) -> Button {
    Button::new(id, label, Tone::Ghost)
        .size(Size::Small)
        .a11y(Role::Button, name)
        .focus(stops.of(id, cx))
        .on_click(on(me, move |_, cx| cx.emit(AppearanceEvent::Zoom(zoom))))
}

impl Render for AppearanceSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let me = cx.weak_entity();
        let size: SharedString = format!("{} px", self.font_size as u32).into();
        let theme_row = labeled_row(
            "Theme",
            div()
                .id(ids::SETTINGS_THEME)
                .w(px(SELECT_W))
                .child(field_look(
                    Select::new(&self.theme).accessibility_label("Theme"),
                    &t,
                ))
                .test_support(),
            &t,
        );
        let font_row = labeled_row(
            "Terminal font size",
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(font_button(
                    ids::SETTINGS_FONT_DOWN,
                    "−",
                    "Decrease terminal font size",
                    FontZoom::Out,
                    &me,
                    &mut self.stops,
                    cx,
                ))
                .child(
                    div()
                        .id(ids::SETTINGS_FONT_SIZE)
                        .min_w(px(40.))
                        .flex()
                        .justify_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla(t.tx1))
                        .child(size.clone())
                        .test_text(size)
                        .test_support(),
                )
                .child(font_button(
                    ids::SETTINGS_FONT_UP,
                    "+",
                    "Increase terminal font size",
                    FontZoom::In,
                    &me,
                    &mut self.stops,
                    cx,
                ))
                .child(font_button(
                    ids::SETTINGS_FONT_RESET,
                    "Reset",
                    "Reset terminal font size",
                    FontZoom::Reset,
                    &me,
                    &mut self.stops,
                    cx,
                )),
            &t,
        );
        let send_f6 = switch(
            ids::SETTINGS_SEND_F6,
            SEND_F6,
            self.send_f6,
            &mut self.stops,
            cx,
        )
        .on_click(on(&me, |s, cx| s.toggle_send_f6(cx)));
        section(ids::SETTINGS_APPEARANCE)
            .child(section_title(ids::SETTINGS_APPEARANCE, "Appearance", &t))
            .child(theme_row)
            .child(note(THEME_NOTE, &t))
            .child(font_row)
            .child(labeled_row(SEND_F6, send_f6, &t))
            .child(note(SEND_F6_NOTE, &t))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every mode's label names it, in React's order.
    #[test]
    fn every_label_names_its_mode() {
        for m in THEME_MODES {
            assert_eq!(mode_for_label(m.label()), Some(m));
        }
        assert_eq!(mode_for_label("Nope"), None);
    }
}
