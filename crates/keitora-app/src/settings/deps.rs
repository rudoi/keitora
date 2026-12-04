//! The drawer's Dependencies section (`DepsSection.tsx`, `deps.ts` `settingsModel`): what
//! Keitora found for herdr, git and each agent CLI, with the row's action (Install,
//! Upgrade, Browse…, Restart to finish or Resolve) and Browse… beside herdr; the running
//! install, a failure with Try direct download and Copy details, the manual commands, the
//! pinned herdr path with `Clear (use discovery)`, and Re-check.
//!
//! Everything is the shell's [`DepsController`]'s: this only draws it and asks it.

use crate::settings::deps_copy::{RowActionKind, RowTone, SettingsRow};
use crate::theme::color::Rgba;
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, App, Context, Entity, FontWeight, Render, Role, SharedString, Subscription,
    TestSupportExt, WeakEntity, Window,
};
use keitora_surfaces::providers::{cli_title, parse_cli_kind};
use keitora_surfaces::{DepsTier, ManualRoute};

use super::{field_label, level_color, line, note, section, section_title, Level, Stops};
use crate::a11y::A11yFlagsExt as _;
use crate::assets::MONO_FONT;
use crate::deps_ctl::DepsController;
use crate::dialog::frame::{on, Button, Tone};
use crate::ids;
use crate::spinner::busy_line;
use crate::theme::{hsla, RailTheme};

pub const TITLE: &str = "Dependencies";
/// Before the doctor's rows land.
pub const CHECKING: &str = "Checking…";
pub const FOUND_AUTOMATICALLY: &str = "Found automatically";
pub const CLEAR_PIN: &str = "Clear (use discovery)";
pub const INSTALL_GUIDE: &str = "Install guide";

pub struct DepsSection {
    deps: Entity<DepsController>,
    stops: Stops,
    _sub: Subscription,
    /// Going away stops the controller's rows following the snapshot.
    _release: Subscription,
}

impl DepsSection {
    pub fn new(deps: &Entity<DepsController>, cx: &mut Context<Self>) -> Self {
        deps.update(cx, |d, cx| d.want_rows(cx));
        let sub = cx.observe(deps, |_, _, cx| cx.notify());
        let release = cx.on_release(|s: &mut Self, cx| {
            s.deps.update(cx, |d, _| d.release_rows());
        });
        DepsSection {
            deps: deps.clone(),
            stops: Stops::default(),
            _sub: sub,
            _release: release,
        }
    }
}

/// A doctor row's name: the provider's title for an agent CLI, else the tool.
pub fn tool_title(tool: &str) -> String {
    parse_cli_kind(Some(tool)).map_or_else(|| tool.to_string(), |c| cli_title(c).to_string())
}

/// A row's detail colour (`TONE`).
fn tone_color(tone: RowTone, t: &RailTheme) -> Rgba {
    level_color(
        match tone {
            RowTone::Ok | RowTone::Muted => Level::Muted,
            RowTone::Warn => Level::Warn,
            RowTone::Error => Level::Error,
        },
        t,
    )
}

/// What a row's action does.
fn act(kind: RowActionKind, d: &mut DepsController, cx: &mut Context<DepsController>) {
    match kind {
        RowActionKind::Install => d.install(None, cx),
        RowActionKind::Upgrade => d.open_upgrade(cx),
        RowActionKind::Browse => d.browse(cx),
        RowActionKind::RestartToFinish => d.restart_to_finish(cx),
    }
}

fn mono_line(text: impl Into<SharedString>, t: &RailTheme) -> gpui_kit::Div {
    let text = text.into();
    div()
        .font_family(MONO_FONT)
        .text_size(px(10.5))
        .text_color(hsla(t.tx3))
        .child(div().child(text.clone()).test_text(text))
}

fn row(
    r: &SettingsRow,
    busy: bool,
    deps: &WeakEntity<DepsController>,
    stops: &mut Stops,
    t: &RailTheme,
    cx: &App,
) -> impl IntoElement {
    let title = tool_title(&r.tool);
    let action = r.action.as_ref().map(|a| {
        let kind = a.kind;
        let id = ids::settings_deps_action(&r.tool);
        Button::new(
            id.clone(),
            a.label.clone(),
            if kind == RowActionKind::Browse {
                Tone::Ghost
            } else {
                Tone::Primary
            },
        )
        .a11y(
            Role::Button,
            format!("{} {title}", a.label.trim_end_matches('…')),
        )
        .focus(stops.of(id, cx))
        .disabled(busy)
        .on_click(on(deps, move |d, cx| act(kind, d, cx)))
    });
    let browse = (r.tool == "herdr"
        && r.action
            .as_ref()
            .is_none_or(|a| a.kind != RowActionKind::Browse))
    .then(|| {
        Button::new(ids::SETTINGS_DEPS_BROWSE, "Browse…", Tone::Ghost)
            .a11y(Role::Button, "Browse for herdr…")
            .focus(stops.of(ids::SETTINGS_DEPS_BROWSE, cx))
            .disabled(busy)
            .on_click(on(deps, |d, cx| d.browse(cx)))
    });
    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(t.tx1))
                .child(title.clone())
                .test_text(title),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hsla(tone_color(r.tone, t)))
                        .child(r.detail.clone())
                        .test_text(r.detail.clone()),
                )
                .children(action)
                .children(browse),
        );
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(head)
        .children(r.path.clone().map(|p| mono_line(p, t).truncate()))
        .children(
            r.hint
                .clone()
                .filter(|_| r.detail == "not found")
                .map(|h| mono_line(h, t).whitespace_normal()),
        )
}

/// The manual route's commands (`ManualCommands`): each under its shell's name, then
/// the guide link.
fn manual_commands(
    m: &ManualRoute,
    deps: &WeakEntity<DepsController>,
    stops: &mut Stops,
    t: &RailTheme,
    cx: &App,
) -> impl IntoElement {
    let commands = m.commands.iter().map(|c| {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(hsla(t.tx3))
                    .child(c.shell.clone())
                    .test_text(c.shell.clone()),
            )
            .child(
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(hsla(t.line))
                    .bg(hsla(t.bg2))
                    .px(px(8.))
                    .py(px(6.))
                    .font_family(MONO_FONT)
                    .text_size(px(11.))
                    .text_color(hsla(t.tx1))
                    .whitespace_normal()
                    .child(c.command.clone())
                    .test_text(c.command.clone()),
            )
    });
    let link = m.link.clone();
    let guide_focus = stops.of(ids::SETTINGS_DEPS_GUIDE, cx);
    let ring = hsla(t.accent_text);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(commands)
        .child(
            div()
                .id(ids::SETTINGS_DEPS_GUIDE)
                .role(Role::Link)
                .aria_label(INSTALL_GUIDE)
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(11.))
                // React draws `--accent` here, unreadable on light; `accent-text` is the
                // accent as text (equal to it in every dark theme).
                .text_color(hsla(t.accent_text))
                .on_click({
                    let open = on(deps, move |d, cx| d.open_guide(&link, cx));
                    move |_, window, cx| open(window, cx)
                })
                .child(INSTALL_GUIDE)
                .test_support()
                .map(|d| crate::a11y::tab_stop(d, &guide_focus, ring))
                .test_text(INSTALL_GUIDE),
        )
}

impl Render for DepsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *RailTheme::of(cx);
        let deps = self.deps.downgrade();
        let d = self.deps.read(cx);
        let model = d.settings_model();
        let checking = d.checking();
        let busy = model.running.is_some();
        let stops = &mut self.stops;
        let rows: Vec<_> = model
            .rows
            .iter()
            .map(|r| row(r, busy, &deps, stops, &t, cx).into_any_element())
            .collect();
        let empty = rows.is_empty().then(|| note(CHECKING, &t));
        // The install's progress, spoken as it moves (a polite live region).
        let running = model.running.clone().map(|label| {
            div()
                .id(ids::SETTINGS_DEPS_RUNNING)
                .role(Role::Status)
                .aria_label(label.clone())
                .child(busy_line(
                    ids::SETTINGS_DEPS_SPINNER,
                    label,
                    11.,
                    hsla(t.tx2),
                ))
                .a11y_live()
                .test_support()
        });
        let failure = model.failure.clone().map(|f| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(line(f.text.clone(), 11., t.urgent))
                .when(!f.message.is_empty(), |el| {
                    el.child(mono_line(f.message.clone(), &t).whitespace_normal())
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(f.try_direct.then(|| {
                            Button::new(
                                ids::SETTINGS_DEPS_TRY_DIRECT,
                                "Try direct download",
                                Tone::Primary,
                            )
                            .focus(stops.of(ids::SETTINGS_DEPS_TRY_DIRECT, cx))
                            .on_click(on(&deps, |d, cx| d.install(Some(DepsTier::Direct), cx)))
                        }))
                        .child(
                            Button::new(ids::SETTINGS_DEPS_COPY, "Copy details", Tone::Ghost)
                                .focus(stops.of(ids::SETTINGS_DEPS_COPY, cx))
                                .on_click(on(&deps, |d, cx| d.copy_details(cx))),
                        ),
                )
        });
        let manual = (model.manual.as_ref()).map(|m| manual_commands(m, &deps, stops, &t, cx));
        let pinned = model.pinned.clone();
        let path_text: SharedString = pinned
            .clone()
            .unwrap_or_else(|| FOUND_AUTOMATICALLY.to_string())
            .into();
        let herdr_path = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(field_label("herdr path", &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .when(pinned.is_some(), |el| {
                                el.font_family(MONO_FONT).text_color(hsla(t.tx2))
                            })
                            .when(pinned.is_none(), |el| el.text_color(hsla(t.tx3)))
                            .child(path_text.clone())
                            .test_text(path_text),
                    )
                    .children(pinned.is_some().then(|| {
                        Button::new(ids::SETTINGS_DEPS_CLEAR, CLEAR_PIN, Tone::Ghost)
                            .focus(stops.of(ids::SETTINGS_DEPS_CLEAR, cx))
                            .disabled(busy)
                            .on_click(on(&deps, |d, cx| d.clear_pin(cx)))
                    })),
            );
        let recheck = Button::new(
            ids::SETTINGS_DEPS_RECHECK,
            if checking { CHECKING } else { "Re-check" },
            Tone::Ghost,
        )
        .busy(checking)
        .disabled(busy)
        .focus(stops.of(ids::SETTINGS_DEPS_RECHECK, cx))
        .on_click(on(&deps, |d, cx| d.recheck(false, cx)));
        section(ids::SETTINGS_DEPS)
            .child(section_title(ids::SETTINGS_DEPS, TITLE, &t))
            .children(empty)
            .children(rows)
            .children(running)
            .children(failure)
            .children(manual)
            .child(herdr_path)
            .child(div().flex().child(recheck))
            .test_support()
    }
}
