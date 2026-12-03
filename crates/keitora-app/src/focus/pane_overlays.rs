//! The overlays drawn over the shown terminal pane (`TerminalPane.tsx`): the drive banner,
//! the agent update hint and the transfer overlay, from a [`PaneOverlaySpec`] the shell
//! composes. The shell holds this view only while the
//! spec isn't empty and draws it cached, as the stage pane's last child: with nothing to
//! show the stage gains no child at all, and pane output never re-renders it.
//!
//! The container is full-size but takes no events (no listeners, no occlusion), so the
//! terminal under it keeps its clicks, wheel and hover; each overlay occludes only its own
//! box. The transfer overlay covers the whole pane and holds the keyboard (its Cancel when
//! it has one, else itself; the shell moves it there), so nothing reaches the terminal while
//! it shows. While an import shows its elapsed time, one task re-renders the view once a
//! second; nothing else ticks.

pub mod compose;

use std::sync::Arc;
use std::time::Duration;

use crate::banners::agent_update::{restart_notice_copy, update_prompt_hint};
use crate::focus::pane_overlays::compose::{PaneOverlaySpec, UpdateHint};
use crate::focus::transfer_phase::{transfer_overlay_view, TransferEntry};
use crate::rail::drive_badge::{DriveBannerAction, DriveBannerView};
use gpui_kit::base::TestTextExt;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, AnyElement, App, Context, EventEmitter, FocusHandle, FontWeight, Render, Role,
    SharedString, StyleRefinement, Task, TestSupportExt, Window,
};
use keitora_surfaces::clock::Clock;
use keitora_surfaces::CliKind;

use crate::a11y::A11yFlagsExt as _;
use crate::assets::MONO_FONT;
use crate::banners::Button;
use crate::ids;
use crate::spinner::spinner;
use crate::theme::{hsla, mix, RailTheme};

/// What a click asks of the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneOverlaysEvent {
    Drive(DriveBannerAction),
    /// The prompt hint's `update {cli}`: the AgentUpdate dialog.
    UpdateNow(CliKind),
    DismissPrompt,
    /// The restart notice's `restart`.
    RestartNow,
    DismissRestart,
    /// The transfer overlay's Cancel.
    CancelTransfer,
}

impl EventEmitter<PaneOverlaysEvent> for PaneOverlays {}

pub struct PaneOverlays {
    /// The shown lane's key (the ids).
    lane: String,
    spec: PaneOverlaySpec,
    /// The transfer overlay's elapsed clock (the store's).
    clock: Arc<dyn Clock>,
    /// The transfer overlay itself: it holds the keyboard when there is no Cancel.
    root_focus: FocusHandle,
    /// The transfer overlay's Cancel.
    cancel_focus: FocusHandle,
    /// Re-renders once a second while an import shows its elapsed time.
    ticker: Option<Task<()>>,
    #[cfg(test)]
    renders: u64,
}

/// The cached view's style: over the whole stage pane.
pub fn cached_style() -> StyleRefinement {
    StyleRefinement::default()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

impl PaneOverlays {
    pub fn new(
        lane: String,
        spec: PaneOverlaySpec,
        clock: Arc<dyn Clock>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut v = PaneOverlays {
            lane,
            spec: PaneOverlaySpec::default(),
            clock,
            root_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            ticker: None,
            #[cfg(test)]
            renders: 0,
        };
        v.set_spec(spec, cx);
        v
    }

    /// What it shows.
    pub fn spec(&self) -> &PaneOverlaySpec {
        &self.spec
    }

    /// Where the keyboard goes while the transfer overlay shows: its Cancel when it has
    /// one, else the overlay.
    pub fn transfer_focus(&self) -> Option<&FocusHandle> {
        let e = self.spec.transfer.as_ref()?;
        let view = transfer_overlay_view(e, self.clock.now_ms());
        Some(if view.cancel.is_some() {
            &self.cancel_focus
        } else {
            &self.root_focus
        })
    }

    /// Whether the keyboard is on the transfer overlay (or what it last drew inside it).
    pub fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.root_focus.contains_focused(window, cx) || self.cancel_focus.is_focused(window)
    }

    /// Whether the Cancel has the keyboard.
    #[cfg(test)]
    pub fn cancel_focused(&self, window: &Window) -> bool {
        self.cancel_focus.is_focused(window)
    }

    /// The lane it draws over.
    #[cfg(test)]
    pub fn lane(&self) -> &str {
        &self.lane
    }

    /// Show `spec`; notifies only when it changed.
    pub fn set_spec(&mut self, spec: PaneOverlaySpec, cx: &mut Context<Self>) {
        if spec == self.spec {
            return;
        }
        let ticking = spec
            .transfer
            .as_ref()
            .is_some_and(|e| transfer_overlay_view(e, 0).ticking);
        if !ticking {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }));
        }
        self.spec = spec;
        cx.notify();
    }

    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    fn drive_banner(
        &self,
        d: &DriveBannerView,
        t: &RailTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lane = self.lane.as_str();
        let (bg, edge) = if d.escalated || d.deciding {
            (mix(t.waiting, 14.0, t.bg2), mix(t.waiting, 55.0, t.line))
        } else {
            (mix(t.accent2, 14.0, t.bg2), mix(t.accent2, 40.0, t.line))
        };
        let buttons: Vec<AnyElement> = d
            .buttons
            .iter()
            .map(|b| {
                let action = b.action;
                let mut btn = Button::new(
                    ids::pane_drive_button(lane, action.id()),
                    action.label(),
                    hsla(t.line),
                )
                .padding_x(8.)
                .enabled(!b.disabled)
                .disabled_opacity(0.45);
                if let Some(title) = b.title {
                    btn = btn.tooltip(title);
                }
                btn.render(
                    t,
                    cx.listener(move |_, _, _, cx| cx.emit(PaneOverlaysEvent::Drive(action))),
                )
                .into_any_element()
            })
            .collect();
        let pending = d.pending_line.as_ref().map(|p| {
            div()
                .id(ids::pane_drive_pending(lane))
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .text_color(hsla(t.tx2))
                .child(SharedString::from(p.lead.clone()))
                .child(
                    div()
                        .font_family(MONO_FONT)
                        .text_color(hsla(t.tx1))
                        .child(SharedString::from(p.summary.clone())),
                )
                .when(!p.more.is_empty(), |d| {
                    d.child(SharedString::from(p.more.trim_start().to_string()))
                })
                .test_text(format!("{} {}{}", p.lead, p.summary, p.more))
                .test_support()
        });
        let note = d.note.as_ref().map(|n| {
            div()
                .id(ids::pane_drive_note(lane))
                .w_full()
                .text_color(hsla(t.tx2))
                .child(SharedString::from(n.clone()))
                .test_text(n.clone())
                .test_support()
        });
        div()
            .id(ids::pane_drive_banner(lane))
            .role(Role::Status)
            .aria_label(d.text.clone())
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .gap_y(px(4.))
            .px(px(8.))
            .py(px(4.))
            .text_size(px(12.))
            .text_color(hsla(t.tx1))
            .bg(hsla(bg))
            .border_b_1()
            .border_color(hsla(edge))
            // A click on the banner is the banner's, not the terminal's.
            .occlude()
            .child(
                div()
                    .id(ids::pane_drive_text(lane))
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(d.text.clone()))
                    .test_text(d.text.clone())
                    .test_support(),
            )
            .children(buttons)
            .children(pending)
            .children(note)
            .test_support()
            .into_any_element()
    }
}

impl PaneOverlays {
    fn hint(&self, h: &UpdateHint, t: &RailTheme, cx: &mut Context<Self>) -> AnyElement {
        let lane = self.lane.as_str();
        let (text, label, which, act, dismiss) = match h {
            UpdateHint::Prompt(cli) => (
                update_prompt_hint(*cli),
                format!("update {}", cli.as_str()),
                "update",
                PaneOverlaysEvent::UpdateNow(*cli),
                PaneOverlaysEvent::DismissPrompt,
            ),
            UpdateHint::Restart { cli, version } => (
                restart_notice_copy(*cli, version.as_deref()),
                "restart".to_string(),
                "restart",
                PaneOverlaysEvent::RestartNow,
                PaneOverlaysEvent::DismissRestart,
            ),
        };
        let action = Button::new(ids::pane_hint_button(lane, which), label, hsla(t.line))
            .padding_x(8.)
            .render(t, cx.listener(move |_, _, _, cx| cx.emit(act)));
        let close = Button::new(ids::pane_hint_button(lane, "dismiss"), "×", hsla(t.line))
            .padding_x(8.)
            .aria_label("Dismiss")
            .render(t, cx.listener(move |_, _, _, cx| cx.emit(dismiss)));
        div()
            .id(ids::pane_update_hint(lane))
            .role(Role::Status)
            .aria_label(text.clone())
            // React's `max-width: calc(100% - 32px)`: the wrapper's 16px gutters.
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(6.))
            .py(px(4.))
            .rounded(px(8.))
            .text_size(px(12.))
            .text_color(hsla(t.tx1))
            .bg(hsla(t.bg2))
            .border_1()
            .border_color(hsla(mix(t.accent, 50.0, t.line)))
            .shadow(vec![gpui_kit::BoxShadow {
                color: gpui_kit::hsla(0., 0., 0., 0.35),
                offset: gpui_kit::point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
                inset: false,
            }])
            // A click on the hint is the hint's, not the terminal's.
            .occlude()
            // The text shrinks and wraps; the buttons keep their size.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(SharedString::from(text.clone()))
                    .test_text(text),
            )
            .child(action)
            .child(close)
            .test_support()
            .into_any_element()
    }
}

impl PaneOverlays {
    fn transfer(&self, e: &TransferEntry, t: &RailTheme, cx: &mut Context<Self>) -> AnyElement {
        let lane = self.lane.as_str();
        let v = transfer_overlay_view(e, self.clock.now_ms());
        // Over a pane that isn't running, opaque: the pane's own overlay is hidden under it.
        let backdrop = if self.spec.pane_down {
            hsla(t.bg0)
        } else {
            hsla(mix(t.bg0, 82.0, crate::theme::color::TRANSPARENT))
        };
        let line = |text: String, size: f32, color| {
            div()
                .max_w(px(420.))
                .text_size(px(size))
                .text_color(color)
                .child(SharedString::from(text.clone()))
                .test_text(text)
        };
        let ring = hsla(t.accent_text);
        let cancel = v.cancel.map(|(label, enabled)| {
            let base = div()
                .id(ids::pane_transfer_cancel(lane))
                .role(Role::Button)
                .aria_label(label)
                .track_focus(&self.cancel_focus)
                // A visible ring while the keyboard is on it (the rail's ring).
                .focus_visible(move |s| s.border_color(ring))
                .px(px(14.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(hsla(t.line))
                .text_size(px(12.))
                .font_weight(FontWeight(650.))
                .text_color(hsla(t.tx2))
                .child(label)
                .test_text(label);
            let base = if enabled {
                base.cursor_pointer()
                    .hover(|s| s.bg(hsla(t.bg1)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PaneOverlaysEvent::CancelTransfer)))
            } else {
                base.opacity(0.45)
            };
            base.a11y_disabled(!enabled).test_support()
        });
        div()
            .id(ids::pane_transfer(lane))
            .role(Role::Status)
            .aria_label(v.title.clone())
            .track_focus(&self.root_focus)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .bg(backdrop)
            .text_color(hsla(t.tx2))
            // The overlay is the hit-test target, not the terminal beneath.
            .occlude()
            .child(
                div()
                    .id(ids::pane_transfer_spinner(lane))
                    .role(Role::ProgressIndicator)
                    .aria_label(v.spinner_label)
                    .child(spinner(
                        SharedString::from(format!("{lane}/spin")),
                        22.,
                        hsla(t.accent),
                    ))
                    .test_support(),
            )
            .child(line(v.title, 13., hsla(t.tx2)))
            .children(v.progress.map(|p| line(p.to_string(), 13., hsla(t.tx2))))
            .children(v.details.into_iter().map(|d| line(d, 12., hsla(t.tx3))))
            .children(cancel)
            .a11y_live()
            .test_support()
            .into_any_element()
    }
}

impl Render for PaneOverlays {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = *RailTheme::of(cx);
        let spec = self.spec.clone();
        let drive = spec.drive.as_ref().map(|d| self.drive_banner(d, &t, cx));
        let transfer = spec.transfer.as_ref().map(|e| self.transfer(e, &t, cx));
        // Centred under the top edge, or 8px under the banner.
        let hint = spec.hint.as_ref().map(|h| {
            div()
                .w_full()
                .flex()
                .justify_center()
                .px(px(16.))
                .child(self.hint(h, &t, cx))
        });
        // No listeners and no occlusion: the terminal keeps everything outside the boxes.
        div()
            .id(ids::pane_overlays(&self.lane))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(spec.drive.is_none(), |d| d.pt(px(8.)))
            .children(drive)
            .children(hint)
            .children(transfer)
            .test_support()
    }
}
