//! The settings drawer (`SettingsDrawer.tsx`): a left-anchored, full-height panel over the
//! modal backdrop, with the title `Settings`, a ✕ and a scrolling body of sections.
//!
//! It exists only while open (React mounts its content only while open) and is held by
//! the focus shell, which draws it cached at a fixed size (the whole window) inside a
//! `deferred(..)` at [`layers::DRAWER`](crate::layers::DRAWER): above the stage, the
//! banners and the perf overlay, below gpui-component's dialogs, so a dialog the drawer
//! opens sits on top of it. Each section is its own entity, so a section's change
//! re-renders the drawer and that section, never the rail, the board or a pane.
//!
//! Every open reads `get_settings` (`Loading…` until it lands, its error in the urgent
//! tone, in place of the form sections); Project, User and the provider groups seed from it
//! ([`form`]). Appearance, Daemon, Updates, Agent CLI updates, Dependencies and Health draw
//! from their own sources, so they work whatever the read says. The body's order is
//! React's: Project, Appearance, User, one group per provider, the shared restart prompt,
//! Daemon, Updates, Agent CLI updates, Dependencies, Health.
//!
//! **Keyboard:** the drawer takes the keyboard in its own [`KEY_CONTEXT`] (Escape closes
//! it) and the shell gives it back on close, as for the keybinding help. Escape, a click
//! on the backdrop and the ✕ close it. Tab and Shift+Tab stay inside it and reach every
//! control in the order it is drawn: the ✕, then each section's buttons ([`Stops`]),
//! inputs and selects. A control that goes away with the keyboard on it (Remove turning
//! into Confirm / Cancel, say) hands the keyboard to the drawer, never to nothing.
//!
//! **Accessibility:** the panel is a modal dialog named `Settings`; every section title is a
//! level-2 heading. The shell draws the drawer through `a11y::cached_view`, so its nodes
//! are in every frame's tree while a screen reader reads it (and it stays cached, at no
//! per-frame cost, when none does).

pub mod agents;
pub mod appearance;
pub mod controller;
pub mod daemon;
pub mod deps;
pub mod deps_copy;
pub mod dispatch;
pub mod form;
pub mod health;
pub mod health_rows;
pub mod intents;
pub mod project;
pub mod provider;
pub mod updates;
pub mod user;

pub(crate) use crate::a11y::Stops;

use std::sync::Arc;

use crate::theme::color::Rgba;
use gpui_kit::base::{FocusTrapElement, TestTextExt};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, point, px, relative, svg, App, BoxShadow, ClickEvent, Context, Div, Entity, EventEmitter,
    FocusHandle, FontWeight, KeyBinding, MouseButton, MouseDownEvent, Render, Role, ScrollEvent,
    ScrollHandle, SharedString, Stateful, StyleRefinement, Subscription, TestSupportExt,
    WeakFocusHandle, Window,
};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::SettingsSnapshot;
use keitora_surfaces::CLI_KINDS;
use keitora_surfaces::{Keitora, SettingsSection};
use keitora_terminal::font_size::FontZoom;

use crate::a11y::A11yFlagsExt as _;
use crate::assets::{icon, UI_FONT};
use crate::banners::BannerStack;
use crate::deps_ctl::DepsController;
use crate::dialog::frame::CHIP_RADIUS;
use crate::ids;
use crate::model::AppModel;
use crate::state_file::StateFile;
use crate::theme::{hsla, RailTheme};
use agents::AgentsSection;
use appearance::{AppearanceEvent, AppearanceSection};
use daemon::DaemonSection;
use deps::DepsSection;
use form::SettingsForm;
use health::HealthSection;
use project::ProjectSection;
use provider::{ProviderGroup, RestartPrompt};
use updates::UpdatesSection;
use user::UserSection;

/// The drawer's key context: Escape closes it from here.
pub const KEY_CONTEXT: &str = "SettingsDrawer";

/// The panel's width (`w-[420px]`), at most 92 % of the window (`max-w-[92vw]`).
pub const PANEL_W: f32 = 420.;

/// What an archive or log retention days field says to assistive technology while its
/// value isn't a whole number ≥ 1 (React has no `aria-invalid` there; the save refuses it).
pub const DAYS_INVALID: &str = "Invalid: a whole number of days, 1 or more.";
/// What the agent update interval says while its value isn't a whole number (React's
/// `aria-invalid`).
pub const HOURS_INVALID: &str = "Invalid: a whole number of hours, 0 to 168.";

gpui_kit::actions!(settings, [CloseSettings]);

/// The drawer's own keys: Escape closes it (an open select's list takes Escape first);
/// `Alt+Up` / `Alt+Down` move a dispatch step.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseSettings, Some(KEY_CONTEXT))]);
    dispatch::bind_keys(cx);
}

/// The style the shell draws the cached drawer at: the whole window. A cached view is
/// laid out at the style it is given, never at its content.
pub fn cached_style() -> StyleRefinement {
    StyleRefinement::default().absolute().inset_0()
}

/// What the drawer asks of the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingsEvent {
    Close,
    /// The font size row: the shell's zoom path (the HUD and the save).
    Zoom(FontZoom),
    /// "Send F6 to terminal" was switched (and saved).
    SendF6(bool),
}

/// What the drawer's sections read and ask, all the shell's.
pub struct Sources {
    pub model: Entity<AppModel>,
    pub deps: Entity<DepsController>,
    /// The app's agent update store (the banners' snapshot and run outcomes).
    pub banners: Entity<BannerStack>,
    pub keitora: Keitora,
    /// The app's own state file (the Updates section's auto-check toggle).
    pub state: StateFile,
}

/// A section the drawer's body holds at its top (re-applied on every render, so it holds
/// while the sections above it load and grow) until the user scrolls: the one the drawer
/// opened at (Health or Dependencies), or a screenshot's (`--settings-demo
/// providers|daemon`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsScroll {
    /// The first provider group (only a screenshot scrolls to it).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    Providers,
    /// The Daemon section (then Updates and Agent CLI updates; only a screenshot scrolls
    /// to it).
    #[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
    Daemon,
    Deps,
    Health,
}

impl SettingsScroll {
    /// The section a drawer opened at `section` brings into view (General: none).
    fn opened_at(section: SettingsSection) -> Option<SettingsScroll> {
        match section {
            SettingsSection::General => None,
            SettingsSection::Deps => Some(SettingsScroll::Deps),
            _ => Some(SettingsScroll::Health),
        }
    }
}

/// The `get_settings` read behind the form sections.
#[derive(Clone, Debug, PartialEq)]
pub enum Load {
    Loading,
    Loaded(Box<SettingsSnapshot>),
    Failed(String),
}

pub struct SettingsDrawer {
    focus: FocusHandle,
    /// The ✕'s keyboard stop.
    close_focus: FocusHandle,
    previous: Option<WeakFocusHandle>,
    scroll: ScrollHandle,
    /// The section the drawer was last opened at.
    section: SettingsSection,
    /// The section held at the body's top until the user scrolls.
    anchor: Option<SettingsScroll>,
    form: Entity<SettingsForm>,
    project: Entity<ProjectSection>,
    appearance: Entity<AppearanceSection>,
    user: Entity<UserSection>,
    providers: ByCli<Entity<ProviderGroup>>,
    restart: Entity<RestartPrompt>,
    daemon: Entity<DaemonSection>,
    updates: Entity<UpdatesSection>,
    agents: Entity<AgentsSection>,
    deps: Entity<DepsSection>,
    health: Entity<HealthSection>,
    _subs: Vec<Subscription>,
    /// Puts the keyboard back on the drawer when the control that had it went away.
    _focus_lost: Subscription,
    #[cfg(test)]
    renders: u64,
}

impl EventEmitter<SettingsEvent> for SettingsDrawer {}

impl SettingsDrawer {
    /// Read the settings, remember what had the keyboard, and take it.
    pub fn new(
        src: Sources,
        section: SettingsSection,
        font_size: f32,
        send_f6: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Sources {
            model,
            deps,
            banners,
            keitora,
            state,
        } = src;
        let (model, deps) = (&model, &deps);
        let focus = cx.focus_handle();
        let previous = window.focused(cx).map(|h| h.downgrade());
        window.focus(&focus, cx);
        // A control that goes away with the keyboard on it (a confirm replacing its
        // button, a row that left) leaves nothing focused: the drawer takes it back, so
        // Escape and Tab keep working.
        let focus_lost = cx.on_focus_lost(window, |d, window, cx| {
            if window.focus_lost_restore_target(cx).as_ref() == Some(&d.focus) {
                window.focus(&d.focus, cx);
            }
        });
        let form = cx.new(|cx| SettingsForm::new(model, keitora.clone(), window, cx));
        let project = cx.new(|cx| ProjectSection::new(&form, cx));
        let appearance =
            cx.new(|cx| AppearanceSection::new(font_size, send_f6, state.clone(), window, cx));
        let user = cx.new(|cx| UserSection::new(&form, cx));
        let providers = ByCli::from_fn(|cli| cx.new(|cx| ProviderGroup::new(cli, &form, cx)));
        let restart = cx.new(|cx| RestartPrompt::new(&form, cx));
        let sessions = Arc::clone(&keitora.sessions);
        let daemon = cx.new(|cx| DaemonSection::new(model, sessions, cx));
        let updates = cx.new(|cx| UpdatesSection::new(state, cx));
        let agent_updates = Arc::clone(&keitora.agent_updates);
        let agents = cx.new(|cx| AgentsSection::new(agent_updates, &banners, &form, window, cx));
        let deps = cx.new(|cx| DepsSection::new(deps, cx));
        let health = cx.new(|cx| HealthSection::new(model, cx));
        let subs = vec![
            cx.subscribe(&appearance, |_, _, ev: &AppearanceEvent, cx| match ev {
                AppearanceEvent::Zoom(z) => cx.emit(SettingsEvent::Zoom(*z)),
                AppearanceEvent::SendF6(on) => cx.emit(SettingsEvent::SendF6(*on)),
            }),
            // The load line and the restart prompt come and go with the form.
            cx.observe(&form, |_, _, cx| cx.notify()),
        ];
        SettingsDrawer {
            focus,
            close_focus: cx.focus_handle().tab_stop(true),
            previous,
            scroll: ScrollHandle::new(),
            section,
            anchor: SettingsScroll::opened_at(section),
            form,
            project,
            appearance,
            user,
            providers,
            restart,
            daemon,
            updates,
            agents,
            deps,
            health,
            _subs: subs,
            _focus_lost: focus_lost,
            #[cfg(test)]
            renders: 0,
        }
    }

    /// Opened again while open: only the section it is opened at changes (Health or
    /// Dependencies scrolls into view).
    pub fn open_at(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.section = section;
        if let Some(anchor) = SettingsScroll::opened_at(section) {
            self.anchor = Some(anchor);
            cx.notify();
        }
    }

    /// Bring a section to the body's top (`--settings-demo providers|daemon`).
    #[cfg(feature = "screenshot")]
    pub fn scroll_to(&mut self, to: SettingsScroll, cx: &mut Context<Self>) {
        self.anchor = Some(to);
        cx.notify();
    }

    /// The shell's font size changed (a zoom chord, or the row): the row follows.
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.appearance
            .update(cx, |a, cx| a.set_font_size(size, cx));
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// What had the keyboard when the drawer opened.
    pub fn previous(&self) -> Option<&WeakFocusHandle> {
        self.previous.as_ref()
    }

    /// What should get the keyboard back on close, when something took over meanwhile (a
    /// backend event showed another pane under the drawer).
    pub fn set_previous(&mut self, handle: WeakFocusHandle) {
        self.previous = Some(handle);
    }

    /// The section the drawer was last opened at.
    #[cfg(test)]
    pub fn section(&self) -> SettingsSection {
        self.section
    }

    /// The settings read, and the active project the Project section was seeded from.
    #[cfg(test)]
    pub fn seeded(&self, cx: &App) -> (Load, Option<String>) {
        let f = self.form.read(cx);
        (f.load().clone(), f.seeded_key().map(str::to_string))
    }

    #[cfg(test)]
    pub fn form(&self) -> &Entity<SettingsForm> {
        &self.form
    }

    #[cfg(test)]
    pub fn appearance(&self) -> &Entity<AppearanceSection> {
        &self.appearance
    }

    #[cfg(test)]
    pub fn health(&self) -> &Entity<HealthSection> {
        &self.health
    }

    #[cfg(test)]
    pub fn agents(&self) -> &Entity<AgentsSection> {
        &self.agents
    }

    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    #[cfg(test)]
    pub fn scroll_handle(&self) -> &ScrollHandle {
        &self.scroll
    }

    fn close(&mut self, _: &CloseSettings, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Close);
    }

    /// `Loading…` or the read's error, where the form sections go.
    fn load_line(&self, t: &RailTheme, cx: &App) -> Option<gpui_kit::AnyElement> {
        let (text, size, color): (SharedString, f32, _) = match self.form.read(cx).load() {
            Load::Loading => ("Loading…".into(), 12., t.tx3),
            Load::Failed(e) => (e.clone().into(), 11., t.urgent),
            Load::Loaded(_) => return None,
        };
        Some(
            div()
                .id(ids::SETTINGS_LOAD)
                .text_size(px(size))
                .text_color(hsla(color))
                .child(text.clone())
                .test_text(text)
                .test_support()
                .into_any_element(),
        )
    }
}

/// The panel as React's Radix `Dialog.Content`: a modal dialog named by its title.
fn as_dialog(panel: Stateful<Div>) -> crate::a11y::A11yFlags<Stateful<Div>> {
    panel.role(Role::Dialog).aria_label("Settings").a11y_modal()
}

/// A section: its title, then its rows 12 px apart.
pub(crate) fn section(id: impl Into<gpui_kit::ElementId>) -> Stateful<Div> {
    div().id(id).flex().flex_col().gap(px(12.))
}

/// A section in the body: every one after the first has a top line and 24 px above its
/// title (`border-t border-line pt-6`).
fn divided(first: bool, section: impl IntoElement, t: &RailTheme) -> Div {
    div()
        .when(!first, |d| {
            d.border_t_1().border_color(hsla(t.line)).pt(px(24.))
        })
        .child(section)
}

/// A section's title (`sectionTitle`): 12 px, semibold, uppercase, `tx-2`; a level-2
/// heading named by `text` as written (the uppercase is only drawn), its id from the
/// section's (`section`).
pub(crate) fn section_title(
    section: &str,
    text: impl Into<SharedString>,
    t: &RailTheme,
) -> impl IntoElement {
    let text = text.into();
    div()
        .id(ids::settings_heading(section))
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(text.clone())
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(t.tx2))
        .child(text.to_uppercase())
        .test_text(text)
        .test_support()
}

/// A field's label: 10.5 px, uppercase, `tx-3`.
pub(crate) fn field_label(text: impl Into<SharedString>, t: &RailTheme) -> impl IntoElement {
    let text = text.into();
    div()
        .text_size(px(10.5))
        .text_color(hsla(t.tx3))
        .child(text.to_uppercase())
        .test_text(text)
}

/// A label over its field, 6 px apart (`flex flex-col gap-1.5`).
pub(crate) fn labeled(
    label: impl Into<SharedString>,
    field: impl IntoElement,
    t: &RailTheme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(field_label(label, t))
        .child(field)
}

/// A text field (`field`): `bg-3`, a line border, the chip radius, 13 px.
pub(crate) fn field(state: &Entity<InputState>, t: &RailTheme) -> Input {
    field_look(Input::new(state), t)
}

/// The `field` look on any control: React draws its selects with the same class as its
/// inputs, so a `Select` takes this too (gpui-component's own select background and text
/// size differ from the inputs').
pub(crate) fn field_look<S: Styled>(s: S, t: &RailTheme) -> S {
    s.bg(hsla(t.bg3))
        .border_color(hsla(t.line))
        .rounded(px(CHIP_RADIUS))
        .text_size(px(13.))
}

/// A label on the left and its control on the right, 12 px apart
/// (`flex items-center justify-between gap-3`).
pub(crate) fn labeled_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    t: &RailTheme,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(field_label(label, t))
        .child(control)
}

/// A line of `text`, `size` px in `color`.
pub(crate) fn line(text: impl Into<SharedString>, size: f32, color: Rgba) -> impl IntoElement {
    let text = text.into();
    div()
        .text_size(px(size))
        .text_color(hsla(color))
        .child(text.clone())
        .test_text(text)
}

/// A bordered box: the chip radius, a line border, `bg-2`, 12 px across (the caller sets
/// its height's padding).
pub(crate) fn panel(t: &RailTheme) -> Div {
    div()
        .rounded(px(CHIP_RADIUS))
        .border_1()
        .border_color(hsla(t.line))
        .bg(hsla(t.bg2))
        .px(px(12.))
}

/// A read-only value in a field's shape (`fieldRo`): `bg-2`, `tx-3`. To assistive
/// technology a read-only text field named `label` with `text` as its value; never a
/// keyboard stop (React's `tabIndex={-1}`). `key` names it among the drawer's ids.
pub(crate) fn readonly(
    key: &str,
    label: impl Into<SharedString>,
    text: impl Into<SharedString>,
    t: &RailTheme,
) -> impl IntoElement {
    let text = text.into();
    panel(t)
        .id(ids::settings_readonly(key))
        .role(Role::TextInput)
        .aria_label(label.into())
        .aria_value(text.clone())
        .w_full()
        .truncate()
        .py(px(8.))
        .text_size(px(13.))
        .text_color(hsla(t.tx3))
        .child(text.clone())
        .test_text(text)
        .a11y_read_only()
        .test_support()
}

/// A warning line: the alert triangle, then `text`, 11 px in `color`.
pub(crate) fn warn(text: impl Into<SharedString>, color: Rgba) -> impl IntoElement {
    let text = text.into();
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        .text_size(px(11.))
        .text_color(hsla(color))
        .child(
            svg()
                .path(icon("triangle-alert"))
                .flex_none()
                .mt(px(2.))
                .size(px(13.))
                .text_color(hsla(color)),
        )
        // `min_w_0` lets a long line wrap inside the panel instead of running past it.
        .child(div().flex_1().min_w_0().child(text.clone()).test_text(text))
}

/// How loud a status reads: muted, a warning or an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Muted,
    Warn,
    Error,
}

/// A status's colour (`tx-3`, `busy`, `urgent`): the deps rows' details and the health
/// dots.
pub(crate) fn level_color(level: Level, t: &RailTheme) -> Rgba {
    match level {
        Level::Muted => t.tx3,
        Level::Warn => t.busy,
        Level::Error => t.urgent,
    }
}

/// A muted note under a field: 11 px, `tx-3`.
pub(crate) fn note(text: impl Into<SharedString>, t: &RailTheme) -> impl IntoElement {
    line(text, 11., t.tx3)
}

/// An on/off setting's button (React's `aria-pressed` button), a switch named by its row's
/// label `name`: "Enabled" in the primary tone, else "Disabled", a keyboard stop from
/// `stops`.
pub(crate) fn switch(
    id: &'static str,
    name: &'static str,
    on: bool,
    stops: &mut Stops,
    cx: &App,
) -> crate::dialog::frame::Button {
    use crate::dialog::frame::{Button, Tone};
    let (label, tone) = if on {
        ("Enabled", Tone::Primary)
    } else {
        ("Disabled", Tone::Ghost)
    };
    Button::new(id, label, tone)
        .a11y(Role::Switch, name)
        .toggled(on)
        .focus(stops.of(id, cx))
}

/// Flip a switch's saved value: `save` stores the flipped value; on success `on` takes it
/// and it is returned, on failure `on` keeps the old one and a toast says so. Redraws.
pub(crate) fn flip_switch<V: 'static>(
    on: &mut bool,
    save: impl FnOnce(bool) -> std::io::Result<()>,
    cx: &mut Context<V>,
) -> Option<bool> {
    let next = !*on;
    let saved = match save(next) {
        Ok(()) => {
            *on = next;
            Some(next)
        }
        Err(e) => {
            crate::toast::error(cx, format!("Could not save setting: {e}"));
            None
        }
    };
    cx.notify();
    saved
}

impl Render for SettingsDrawer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = *RailTheme::of(cx);
        let load = self.load_line(&t, cx);
        let loaded = load.is_none();
        let restart = self.form.read(cx).restart_prompt;
        // React's order; without a snapshot the load line stands where the form sections
        // go.
        let mut sections: Vec<gpui_kit::AnyElement> = Vec::new();
        match load {
            Some(line) => sections.push(line),
            None => sections.push(divided(true, self.project.clone(), &t).into_any_element()),
        }
        // Something always precedes Appearance: Project, or the load line in its place.
        sections.push(divided(false, self.appearance.clone(), &t).into_any_element());
        let providers_at = sections.len() + 1;
        if loaded {
            sections.push(divided(false, self.user.clone(), &t).into_any_element());
            for cli in CLI_KINDS {
                let group = self.providers.get(cli).clone();
                sections.push(divided(false, group, &t).into_any_element());
            }
            if restart {
                sections.push(self.restart.clone().into_any_element());
            }
        }
        let daemon_at = sections.len();
        sections.push(divided(false, self.daemon.clone(), &t).into_any_element());
        sections.push(divided(false, self.updates.clone(), &t).into_any_element());
        sections.push(divided(false, self.agents.clone(), &t).into_any_element());
        let deps_at = sections.len();
        sections.push(divided(false, self.deps.clone(), &t).into_any_element());
        let health_at = sections.len();
        sections.push(divided(false, self.health.clone(), &t).into_any_element());
        // The providers come with the read: until then there is nothing to hold.
        let at = match self.anchor {
            Some(SettingsScroll::Providers) if loaded => Some(providers_at),
            Some(SettingsScroll::Daemon) => Some(daemon_at),
            Some(SettingsScroll::Deps) => Some(deps_at),
            Some(SettingsScroll::Health) => Some(health_at),
            Some(SettingsScroll::Providers) | None => None,
        };
        if let Some(at) = at {
            self.scroll.scroll_to_top_of_item(at);
        }
        let close = div()
            .id(ids::SETTINGS_CLOSE)
            .role(Role::Button)
            .aria_label("Close settings")
            .rounded(px(4.))
            .cursor_pointer()
            .text_color(hsla(t.tx3))
            .hover(|s| s.text_color(hsla(t.tx1)))
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::Close)))
            .child(svg().path(icon("x")).size(px(16.)).text_color(hsla(t.tx3)))
            .test_support()
            .map(|d| crate::a11y::tab_stop(d, &self.close_focus, hsla(t.accent_text)))
            .test_text("Close settings");
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(hsla(t.line))
            .px(px(20.))
            .py(px(14.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla(t.tx1))
                    .child("Settings")
                    .test_text("Settings"),
            )
            .child(close);
        let body = div()
            .id(ids::SETTINGS_BODY)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // The user scrolls: the body is theirs from here.
            .on_scroll(cx.listener(|d, _: &ScrollEvent, _, _| d.anchor = None))
            .px(px(20.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(28.))
            .children(sections)
            .test_support();
        let panel = as_dialog(div().id(ids::SETTINGS_PANEL))
            .absolute()
            .top_0()
            .left_0()
            .bottom_0()
            .w(px(PANEL_W))
            .max_w(relative(0.92))
            .flex()
            .flex_col()
            .bg(hsla(t.bg1))
            .border_r_1()
            .border_color(hsla(t.line))
            .shadow(vec![BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.4),
                offset: point(px(8.), px(0.)),
                blur_radius: px(30.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_color(hsla(t.tx1))
            // A click in the panel never reaches the backdrop.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(head)
            .child(body)
            .test_support();
        let backdrop = div()
            .id(ids::SETTINGS_BACKDROP)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .size_full()
            .font_family(UI_FONT)
            .text_size(px(13.))
            // `bg-black/55`, as the dialogs' backdrop.
            .bg(crate::dialog::backdrop())
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(SettingsEvent::Close)),
            )
            .child(panel)
            .test_support();
        // Tab and Shift+Tab cycle inside the drawer, never into the rail or a pane under
        // it (Radix's focus trap). A wrapper, so the backdrop keeps its test observation.
        div()
            .size_full()
            .child(backdrop)
            .focus_trap("settings-drawer", &self.focus)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::accesskit;

    use super::*;

    /// The node an element writes (`a11y.rs`'s own `node_of`).
    fn node_of(element: impl IntoElement) -> accesskit::Node {
        let element = element.into_element();
        let mut node = accesskit::Node::new(element.a11y_role().unwrap_or(Role::Unknown));
        element.write_a11y_info(&mut node);
        node
    }

    /// The panel is a modal dialog named `Settings` (Radix's `aria-modal`).
    #[test]
    fn the_panel_is_a_named_modal_dialog() {
        let node = node_of(as_dialog(div().id(ids::SETTINGS_PANEL)));
        assert_eq!(node.role(), Role::Dialog);
        assert_eq!(node.label(), Some("Settings"));
        assert!(node.is_modal());
    }

    /// A section title is a level-2 heading named as written, drawn in uppercase.
    #[test]
    fn a_section_title_is_a_level_2_heading() {
        let theme = RailTheme::dark();
        let node = node_of(section_title(
            ids::SETTINGS_PROJECT,
            "Project · proj",
            &theme,
        ));
        assert_eq!(node.role(), Role::Heading);
        assert_eq!(node.level(), Some(2));
        assert_eq!(node.label(), Some("Project · proj"));
    }

    /// The drawer's cached box is the whole window: absolute, every inset zero.
    #[test]
    fn the_cached_style_covers_the_window() {
        let s = cached_style();
        assert_eq!(s.position, Some(gpui_kit::Position::Absolute));
        for edge in [s.inset.top, s.inset.right, s.inset.bottom, s.inset.left] {
            assert_eq!(edge, Some(px(0.).into()));
        }
    }
}
