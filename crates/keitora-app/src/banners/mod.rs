//! The banner stack under the TopBar (`RecoveryBanner.tsx`, `UpdateBanner.tsx`,
//! `AgentUpdateBanner.tsx`): in-flow strips that push the body down, recovery first. Empty, it lays out at zero height, so the shell's layout
//! doesn't change.
//!
//! The stack is drawn as a cached view and re-renders only when its own state changes. A
//! cached view lays out at the style its parent gives it, not at its content's size, so
//! the stack measures its own content each time it renders and emits
//! [`BannerStackEvent::Resized`] when that height changes; the shell lays the view out at
//! [`BannerStack::height`]. It
//! observes the app's `UpdatesStore` and keeps its own event stream for the agent update
//! and recovery events, reading nothing from the rail. Release notes open through the run's
//! link opener, drained as the pane drains it.
//!
//! Under the recovery strip, the restart strip offers a terminal server restart when the
//! server this run adopted was started with other settings ([`restart`]). Its Restart asks
//! the shell ([`BannerStackEvent::RestartServer`]), which restarts through the model, as the
//! Settings drawer's Restart does (one confirm, the same toasts).
//!
//! The agent rows hide while the app update banner shows. Their `update` button asks the
//! shell for the AgentUpdate dialog ([`BannerStackEvent::AgentUpdate`]), and the outcome
//! row's restart is a recorded action with no pane effect until the panes restart
//! themselves; its toast says so.
//!
//! Every button is a keyboard stop (Tab reaches it, Enter and Space press it), the stack the
//! "Notices" region F6 lands in: on the first enabled button, top strip first. A
//! disabled button keeps its stop but leaves the Tab order. A focus move refreshes the
//! window, so the cached stack re-renders and draws the focus ring; a focused button that
//! goes away leaves the keyboard to the shell's focus-lost fallback.
//!
//! It is also the app's agent update store (React's `AgentUpdatesProvider`): the snapshot,
//! the settings section's manual check, and the run outcomes numbered as they arrive, so the
//! AgentUpdate dialog takes only one newer than its own run's start.

pub mod agent_update;
pub mod recovery;
pub mod resume;
pub mod update;

use crate::banners::agent_update::{
    banner_rows, run_outcome_copy, update_disabled_reason, AgentBannerRow, OutcomeCopy,
};
use crate::banners::recovery::{
    banner_busy, banner_count, banner_resume_label, banner_resume_shown, banner_visible,
    can_restart_now,
};
use crate::banners::update::{BannerTone, UpdateBanner};
use futures::StreamExt;
use gpui_kit::base::TestTextExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    canvas, div, px, relative, svg, AnyElement, AnyView, App, ClickEvent, ClipboardItem, Context,
    ElementId, Entity, EventEmitter, FocusHandle, FontWeight, Hsla, Pixels, Render, Role,
    SharedString, Subscription, Task, TestSupportExt, Window,
};
use keitora_surfaces::agent_updates::{AgentRunEvent, AgentUpdatesSnapshot, RunOutcome};
use keitora_surfaces::providers::cli_title;
use keitora_surfaces::Keitora;
use keitora_surfaces::{CliKind, RecoveryPhase, CLI_KINDS};
use keitora_term::links::Opener;

use crate::a11y::{self, A11yFlagsExt, Stops};
use crate::assets::{icon, MONO_FONT};
use crate::banner_store::{BannerController, BannerIntent, BannerStore};
use crate::focus::links::{LinkOpeners, PaneLinkOpener, Request};
use crate::ids;
use crate::spinner::spinner;
use crate::theme::{hsla, RailTheme};
use crate::toast::{self, Toast};
use crate::updates::{self, UpdatesStore};

/// The copy button's hover group.
const COPY_GROUP: &str = "agent-copy";

/// What the stack tells the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerStackEvent {
    /// The strips' height changed: lay the stack out again at [`BannerStack::height`].
    Resized,
    /// An agent row's `update`: open the AgentUpdate dialog for this CLI.
    AgentUpdate(CliKind),
    /// The restart strip's Restart: restart the terminal server through the model (its
    /// confirm, then the watched restart's toasts).
    RestartServer,
}

impl EventEmitter<BannerStackEvent> for BannerStack {}

pub struct BannerStack {
    /// What the strips draw from; it folds the events and the intents' results.
    store: BannerStore,
    /// Runs the stack's intents.
    controller: BannerController,
    links: LinkOpeners,
    updates: Entity<UpdatesStore>,
    /// The content's height as last measured; the shell lays the cached view out at it.
    height: Pixels,
    /// The buttons' keyboard stops, by element id.
    stops: Stops,
    _observe: Subscription,
    _events: Task<()>,
    #[cfg(test)]
    renders: u64,
}

impl BannerStack {
    /// The stack over the app's `UpdatesStore` (`updates::init` must have run).
    pub fn new(keitora: Keitora, links: LinkOpeners, cx: &mut Context<Self>) -> Self {
        let updates = updates::store(cx);
        let observe = cx.observe(&updates, |_, _, cx| cx.notify());
        // Subscribe before the seeds, so nothing between them is missed; a seed applies
        // only if no event of its kind arrived first.
        let controller = BannerController::new(keitora);
        let mut events = controller.subscribe();
        let (recovery_seed, agent_seed, daemon_seed) = controller.seeds();
        cx.spawn(async move |this, cx| {
            if let Ok(r) = recovery_seed.await {
                let _ = this.update(cx, |s, cx| {
                    if s.store.seed_recovery(r) {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            if let Ok(d) = daemon_seed.await {
                let _ = this.update(cx, |s, cx| {
                    if s.store.seed_daemon(d) {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            if let Ok(a) = agent_seed.await {
                let _ = this.update(cx, |s, cx| {
                    if s.store.seed_agent(a) {
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        let events = cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                // Only these reach the store; skip the wake and borrow for the rest.
                if !BannerStore::hears(&ev) {
                    continue;
                }
                let alive = this.update(cx, |s, cx| {
                    if s.store.apply_event(&ev) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        BannerStack {
            store: BannerStore::default(),
            controller,
            links,
            updates,
            height: px(0.),
            stops: Stops::default(),
            _observe: observe,
            _events: events,
            #[cfg(test)]
            renders: 0,
        }
    }

    /// Times the stack rendered (render-count tests).
    #[cfg(test)]
    pub fn renders(&self) -> u64 {
        self.renders
    }

    /// Whether a banner button has the keyboard.
    pub fn has_keyboard(&self, window: &Window) -> bool {
        self.stops.focused(window).is_some()
    }

    /// Where F6 lands in the banners: the first enabled button (top strip first), none
    /// while no banner shows. Read from the state, so a change not yet drawn counts.
    pub fn landing(&mut self, cx: &App) -> Option<FocusHandle> {
        let id = self.landing_id(cx)?;
        Some(self.stops.of(id, cx))
    }

    /// The first enabled button's id, in the order the strips draw them: recovery's resume,
    /// then the restart strip's Restart (or its dismiss), then the update banner's notes,
    /// else the outcome row's restart (or its dismiss), else the first agent row's copy, its
    /// update when enabled, or its skip.
    fn landing_id(&self, cx: &App) -> Option<SharedString> {
        let r = &self.store.recovery;
        if banner_visible(r) && banner_resume_shown(r) {
            return Some(ids::RECOVERY_RESUME.into());
        }
        if self.store.restart_shown() {
            let id = if can_restart_now(r.phase, false) {
                ids::RESTART_ADVISED
            } else {
                ids::RESTART_ADVISED_DISMISS
            };
            return Some(id.into());
        }
        if self.updates.read(cx).banner().is_some() {
            return Some(ids::UPDATE_NOTES.into());
        }
        if let Some((_, copy)) = self.outcome() {
            let id = if copy.can_restart {
                ids::AGENT_OUTCOME_RESTART
            } else {
                ids::AGENT_OUTCOME_DISMISS
            };
            return Some(id.into());
        }
        let row = banner_rows(self.store.agent.as_ref(), &self.store.later)
            .into_iter()
            .next()?;
        let wire = row.cli.as_str();
        Some(if row.guidance.is_some() {
            ids::agent_copy(wire)
        } else if update_disabled_reason(&row, r.phase).is_none() {
            ids::agent_update(wire)
        } else {
            ids::agent_skip(wire)
        })
    }

    /// The outcome row's CLI and copy, while the latest run updated its CLI and the row
    /// isn't dismissed.
    fn outcome(&self) -> Option<(CliKind, OutcomeCopy)> {
        let run = self
            .latest_run()
            .filter(|_| !self.store.outcome_dismissed)?;
        matches!(run.outcome, RunOutcome::Updated { .. })
            .then(|| (run.cli, run_outcome_copy(run.cli, &run.outcome)))
    }

    /// The keyboard stop of the button `id`, once drawn.
    #[cfg(test)]
    pub fn stop(&self, id: &str) -> Option<FocusHandle> {
        self.stops.get(id)
    }

    /// The strips' measured height: zero while empty.
    pub fn height(&self) -> Pixels {
        self.height
    }

    fn set_height(&mut self, height: Pixels, cx: &mut Context<Self>) {
        if height != self.height {
            self.height = height;
            cx.emit(BannerStackEvent::Resized);
        }
    }

    /// Run an intent: the store begins it (or refuses it), the controller makes its call,
    /// and the store folds the result into the strips and the toasts.
    fn dispatch(&mut self, intent: BannerIntent, cx: &mut Context<Self>) {
        if !self.store.begin(&intent) {
            return;
        }
        cx.notify();
        let run = self.controller.run(intent);
        cx.spawn(async move |this, cx| {
            let (intent, done) = run.await;
            let _ = this.update(cx, |s, cx| {
                for n in s.store.settle(intent, done) {
                    n.show(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the release notes through the run's opener; a failure toasts.
    fn open_notes(&mut self, url: &str, cx: &mut Context<Self>) {
        let opener = PaneLinkOpener::new(&self.links, None);
        match opener.open_url(url) {
            Ok(()) => {
                for req in opener.take() {
                    if let Request::Url(u) = req {
                        cx.open_url(&u);
                    }
                }
            }
            Err(e) => {
                toast::error(cx, format!("Could not open release notes: {e}"));
            }
        }
    }

    /// `update`: the shell opens the AgentUpdate dialog.
    fn agent_update(&mut self, cli: CliKind, cx: &mut Context<Self>) {
        cx.emit(BannerStackEvent::AgentUpdate(cli));
    }

    /// The agent update snapshot, once seeded.
    pub fn agent_snapshot(&self) -> Option<&AgentUpdatesSnapshot> {
        self.store.agent.as_ref()
    }

    /// The settings section's manual check is in flight.
    pub fn checking(&self) -> bool {
        self.store.checking
    }

    /// How many update runs have been heard (0 before any): a run started now has a
    /// higher number.
    pub fn run_seq(&self) -> u64 {
        self.store.run_seq
    }

    /// The latest update run, whichever CLI's.
    fn latest_run(&self) -> Option<&AgentRunEvent> {
        CLI_KINDS
            .into_iter()
            .filter_map(|cli| self.store.runs.get(cli).as_ref())
            .max_by_key(|(seq, _)| *seq)
            .map(|(_, run)| run)
    }

    /// `cli`'s latest update run and its number.
    pub fn run_for(&self, cli: CliKind) -> Option<(u64, &AgentRunEvent)> {
        self.store
            .runs
            .get(cli)
            .as_ref()
            .map(|(seq, run)| (*seq, run))
    }

    /// The settings section's `check now` (`agent_updates_check(true)`): the reply
    /// replaces the snapshot; a failure toasts.
    pub fn check_agents(&mut self, cx: &mut Context<Self>) {
        self.dispatch(BannerIntent::CheckAgents, cx);
    }

    /// `skip this version`: the reply replaces the snapshot.
    fn skip(&mut self, cli: CliKind, version: &str, cx: &mut Context<Self>) {
        let version = version.to_string();
        self.dispatch(BannerIntent::SkipAgent { cli, version }, cx);
    }

    /// `later`: hide the row until a newer release (only while one is available).
    fn later(&mut self, cli: CliKind, cx: &mut Context<Self>) {
        if self.store.later(cli) {
            cx.notify();
        }
    }

    /// The outcome row's restart (and the AgentUpdate dialog's): dismiss the row, then ask
    /// the backend to restart `cli`'s stopped and running sessions. Its restart event marks
    /// each one in the pane overlay store, which restarts a shown running session at once and
    /// offers the restart on the others' panes.
    pub fn restart(&mut self, cli: CliKind, cx: &mut Context<Self>) {
        self.dispatch(BannerIntent::RestartAgents { cli }, cx);
    }

    fn dismiss_outcome(&mut self, cx: &mut Context<Self>) {
        self.store.outcome_dismissed = true;
        cx.notify();
    }

    /// Resume suspended and waiting sessions now, ignoring the memory check.
    fn resume(&mut self, cx: &mut Context<Self>) {
        self.dispatch(BannerIntent::ResumeNow, cx);
    }

    /// The restart strip's Restart: the shell restarts the server, unless recovery is busy
    /// (the button is disabled then; this holds for a click that raced the change).
    fn restart_server(&mut self, cx: &mut Context<Self>) {
        if self.store.restart_shown() && can_restart_now(self.store.recovery.phase, false) {
            cx.emit(BannerStackEvent::RestartServer);
        }
    }

    /// Hide the restart strip for this run.
    fn dismiss_restart(&mut self, cx: &mut Context<Self>) {
        if self.store.dismiss_restart() {
            cx.notify();
        }
    }

    /// Whether the restart strip shows (tests read what render draws).
    #[cfg(test)]
    pub fn restart_shown(&self) -> bool {
        self.store.restart_shown()
    }

    /// The recovery strip's style, when it shows (tests read what render draws).
    #[cfg(test)]
    pub fn recovery_style(&self, cx: &App) -> Option<RecoveryStyle> {
        banner_visible(&self.store.recovery).then(|| {
            recovery_style(
                self.store.recovery.phase == RecoveryPhase::Paused,
                RailTheme::of(cx),
            )
        })
    }
}

/// The recovery strip's colours (`.recovery-banner`): tinted `warn` (the theme's busy
/// colour), or solid `warn` with `on-accent` text while Paused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecoveryStyle {
    pub bg: Hsla,
    pub edge: Hsla,
    pub text: Hsla,
    pub weight: FontWeight,
    pub button: Hsla,
    pub button_hover: Hsla,
}

pub fn recovery_style(paused: bool, t: &RailTheme) -> RecoveryStyle {
    let warn = hsla(t.busy);
    if paused {
        let on_accent = t.derived().board.on_accent;
        RecoveryStyle {
            bg: warn,
            edge: warn.opacity(0.4),
            text: on_accent,
            weight: FontWeight(650.),
            button: on_accent,
            button_hover: on_accent.opacity(0.2),
        }
    } else {
        RecoveryStyle {
            bg: warn.opacity(0.15),
            edge: warn.opacity(0.4),
            text: hsla(t.tx1),
            weight: FontWeight::NORMAL,
            button: warn,
            button_hover: warn.opacity(0.25),
        }
    }
}

/// A strip (`.update-banner` geometry) on `bg` with a bottom border in `edge`.
fn strip(
    id: impl Into<ElementId>,
    bg: Hsla,
    edge: Hsla,
    t: &RailTheme,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(16.))
        .py(px(6.))
        .text_size(px(12.))
        .line_height(relative(1.4))
        .text_color(hsla(t.tx1))
        .bg(bg)
        .border_b_1()
        .border_color(edge)
}

/// A strip's text span: it takes the free width, so the buttons sit at the right.
fn strip_text(id: impl Into<ElementId>, text: String) -> gpui_kit::Stateful<gpui_kit::Div> {
    div().id(id).flex_1().min_w_0().child(
        div()
            .child(SharedString::from(text.clone()))
            .test_text(text),
    )
}

/// A tooltip with its text observable in tests: gpui-component's tooltip inside a view
/// that carries the text.
struct Tip {
    text: SharedString,
    inner: AnyView,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.inner.clone()).test_text(self.text.clone())
    }
}

pub(crate) fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        let inner = Tooltip::new(text.clone()).build(window, cx);
        let text = text.clone();
        cx.new(|_| Tip { text, inner }).into()
    }
}

/// A strip button (`.update-banner-btn`): `border` outlines it; a disabled one is dimmed to
/// `disabled_opacity` and takes no clicks. The pane overlays reuse it.
pub(crate) struct Button {
    id: SharedString,
    label: String,
    border: Hsla,
    enabled: bool,
    disabled_opacity: f32,
    busy: Option<AnyElement>,
    tooltip: Option<SharedString>,
    /// Text and hover colours; `None` is `tx1` on `tx1` at 10 %.
    colors: Option<(Hsla, Hsla)>,
    /// Horizontal padding (the banners' 10px; the pane overlays' 8px).
    padding_x: f32,
    aria: Option<SharedString>,
    focus: Option<FocusHandle>,
}

impl Button {
    pub(crate) fn new(id: impl Into<SharedString>, label: impl Into<String>, border: Hsla) -> Self {
        Button {
            id: id.into(),
            label: label.into(),
            border,
            enabled: true,
            disabled_opacity: 0.7,
            busy: None,
            tooltip: None,
            colors: None,
            padding_x: 10.,
            aria: None,
            focus: None,
        }
    }

    /// A keyboard stop on `focus` (a handle made with `.tab_stop(true)`), through
    /// [`a11y::tab_stop`]: Tab reaches it while enabled, Enter and Space press it. Disabled,
    /// it keeps the handle (one that has the keyboard keeps it) but Tab passes it by.
    pub(crate) fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// The accessible name, when the label alone doesn't say it (a `×`).
    pub(crate) fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria = Some(label.into());
        self
    }

    /// The horizontal padding, in px.
    pub(crate) fn padding_x(mut self, px_: f32) -> Self {
        self.padding_x = px_;
        self
    }

    pub(crate) fn colors(mut self, text: Hsla, hover: Hsla) -> Self {
        self.colors = Some((text, hover));
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// An agent row's disabled buttons dim further than the update banner's.
    pub(crate) fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = opacity;
        self
    }

    pub(crate) fn busy(mut self, spinner: Option<AnyElement>) -> Self {
        self.busy = spinner;
        self
    }

    pub(crate) fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub(crate) fn render(
        self,
        t: &RailTheme,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let (text, hover) = self
            .colors
            .unwrap_or((hsla(t.tx1), hsla(t.tx1).opacity(0.1)));
        let enabled = self.enabled;
        // A disabled button's tooltip is the reason it is disabled.
        let reason = self.tooltip.clone().filter(|_| !enabled);
        let ring = hsla(t.accent_text);
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(self.padding_x))
            .py(px(2.))
            .role(gpui_kit::Role::Button)
            .when_some(self.aria, |d, label| d.aria_label(label))
            .when_some(reason, |d, reason| d.aria_description(reason))
            .rounded(px(6.))
            .border_1()
            .border_color(self.border)
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(text)
            .map(|d| {
                if self.enabled {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(on_click)
                } else {
                    d.opacity(self.disabled_opacity)
                }
            })
            .when_some(self.tooltip, |d, text| d.tooltip(tip(text)))
            .children(self.busy)
            .child(SharedString::from(self.label.clone()))
            .a11y_disabled(!enabled)
            .test_text(self.label)
            .test_support()
            .when_some(self.focus, |d, f| {
                a11y::tab_stop(d, &f.tab_stop(enabled), ring)
            })
    }
}

impl BannerStack {
    /// A strip button that is a keyboard stop, on the stack's handle for its id.
    fn button(
        &mut self,
        id: impl Into<SharedString>,
        label: impl Into<String>,
        border: Hsla,
        cx: &App,
    ) -> Button {
        let id = id.into();
        Button::new(id.clone(), label, border).focus(self.stops.of(id, cx))
    }

    /// The recovery strip: a spinner while busy, the reason (or an empty spacer), the
    /// resumed count while resuming, and the resume button when the backend allows it (and
    /// there is something to resume).
    fn recovery_strip(&mut self, t: &RailTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = &self.store.recovery;
        if !banner_visible(r) {
            return None;
        }
        let style = recovery_style(r.phase == RecoveryPhase::Paused, t);
        let busy = banner_busy(r.phase).then(|| spinner(ids::RECOVERY_SPINNER, 12., hsla(t.tx1)));
        let reason = match &r.reason {
            Some(text) => strip_text(ids::RECOVERY_TEXT, text.clone()),
            None => div().id(ids::RECOVERY_TEXT).flex_1().min_w_0(),
        };
        let count = banner_count(r).map(|c| {
            div()
                .id(ids::RECOVERY_COUNT)
                .flex_none()
                .text_color(hsla(t.tx2))
                .child(SharedString::from(c.clone()))
                .test_support()
                .test_text(c)
        });
        // Live lanes that need relaunching have nothing to resume: no button.
        let resume_label = banner_resume_shown(r).then(|| banner_resume_label(r));
        let resume = resume_label.map(|label| {
            self.button(ids::RECOVERY_RESUME, label, style.button, cx)
                .colors(style.text, style.button_hover)
                .render(t, cx.listener(|s, _, _, cx| s.resume(cx)))
        });
        Some(
            strip(ids::RECOVERY_BANNER, style.bg, style.edge, t)
                .text_color(style.text)
                .font_weight(style.weight)
                .children(busy)
                .child(reason.test_support())
                .children(count)
                .children(resume)
                .test_support()
                .into_any_element(),
        )
    }

    /// The restart strip, while the restart is advised, the server connected and the strip
    /// not dismissed: the text, Restart (disabled, with its reason, while recovery is busy)
    /// and a dismiss.
    ///
    /// The terminal server this run adopted was started with other settings than this app
    /// would start it with (its `config.toml` or Keitora's own server environment rules
    /// changed), so a restart would apply them. It is an offer, never forced: dismissed, it
    /// stays hidden for the run. Its Restart is the Settings drawer's (the same confirm and
    /// toasts) and follows the drawer's rule ([`can_restart_now`]).
    fn restart_strip(&mut self, t: &RailTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.store.restart_shown() {
            return None;
        }
        let enabled = can_restart_now(self.store.recovery.phase, false);
        let tint = hsla(t.accent);
        let mut restart_button = self
            .button(ids::RESTART_ADVISED, "Restart", tint, cx)
            .enabled(enabled);
        if !enabled {
            restart_button = restart_button.tooltip("Wait for session recovery to finish");
        }
        let restart_button =
            restart_button.render(t, cx.listener(|s, _, _, cx| s.restart_server(cx)));
        let dismiss = self
            .button(ids::RESTART_ADVISED_DISMISS, "×", hsla(t.line), cx)
            .aria_label("Dismiss")
            .render(t, cx.listener(|s, _, _, cx| s.dismiss_restart(cx)));
        Some(
            strip(
                ids::RESTART_ADVISED_BANNER,
                tint.opacity(0.14),
                tint.opacity(0.4),
                t,
            )
            .child(
                strip_text(
                    ids::RESTART_ADVISED_TEXT,
                    "The terminal server can restart to apply new settings. Agent sessions \
                     resume; other terminal programs end."
                        .to_string(),
                )
                .test_support(),
            )
            .child(restart_button)
            .child(dismiss)
            .test_support()
            .into_any_element(),
        )
    }

    fn update_strip(
        &mut self,
        b: UpdateBanner,
        t: &RailTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (tint, bg) = match b.tone {
            BannerTone::Info => (hsla(t.accent), 0.14),
            BannerTone::Error => (hsla(t.urgent), 0.15),
        };
        let (primary, edge) = (tint, 0.4);
        let url = b.release_url.clone();
        let notes = self
            .button(ids::UPDATE_NOTES, "Release notes", hsla(t.line), cx)
            .render(t, cx.listener(move |s, _, _, cx| s.open_notes(&url, cx)));
        let updates = self.updates.clone();
        let install = self
            .button(ids::UPDATE_INSTALL, b.button_label.clone(), primary, cx)
            .enabled(!b.busy)
            .busy(
                b.busy
                    .then(|| spinner(ids::UPDATE_SPINNER, 11., hsla(t.tx1))),
            )
            .render(t, move |_, _, cx| updates.update(cx, |u, cx| u.install(cx)));
        let dismiss = b.can_dismiss.then(|| {
            let updates = self.updates.clone();
            self.button(ids::UPDATE_DISMISS, "Dismiss", hsla(t.line), cx)
                .render(t, move |_, _, cx| updates.update(cx, |u, cx| u.dismiss(cx)))
        });
        strip(ids::UPDATE_BANNER, tint.opacity(bg), tint.opacity(edge), t)
            .child(strip_text(ids::UPDATE_TEXT, b.text).test_support())
            .child(notes)
            .child(install)
            .children(dismiss)
            .test_support()
            .into_any_element()
    }

    /// The outcome row, while the latest run updated its CLI and the row isn't dismissed.
    fn outcome_row(&mut self, t: &RailTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (cli, copy) = self.outcome()?;
        let restart = copy.can_restart.then(|| {
            let label = format!("restart {} sessions", cli.as_str());
            self.button(ids::AGENT_OUTCOME_RESTART, label, hsla(t.accent), cx)
                .render(t, cx.listener(move |s, _, _, cx| s.restart(cli, cx)))
        });
        let dismiss = self
            .button(ids::AGENT_OUTCOME_DISMISS, "dismiss", hsla(t.line), cx)
            .render(t, cx.listener(|s, _, _, cx| s.dismiss_outcome(cx)));
        Some(
            strip(
                ids::AGENT_OUTCOME,
                hsla(t.accent).opacity(0.14),
                hsla(t.accent).opacity(0.4),
                t,
            )
            .child(strip_text(ids::AGENT_OUTCOME_TEXT, copy.text).test_support())
            .children(restart)
            .child(dismiss)
            .test_support()
            .into_any_element(),
        )
    }

    /// One CLI's row: its text (with the guidance when Keitora can't run the update), then
    /// `update`, `skip this version` and `later`.
    fn agent_row(
        &mut self,
        row: AgentBannerRow,
        t: &RailTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cli = row.cli;
        let wire = cli.as_str();
        let reason = update_disabled_reason(&row, self.store.recovery.phase);
        let guidance = row.guidance.clone().map(|command| {
            let copied = command.clone();
            let copy_id = ids::agent_copy(wire);
            let copy_stop = self.stops.of(copy_id.clone(), cx);
            let copy = div()
                .id(copy_id)
                .role(Role::Button)
                .aria_label(format!("Copy command: {command}"))
                .flex_none()
                .p(px(3.))
                .rounded(px(4.))
                .cursor_pointer()
                .group(COPY_GROUP)
                .hover(|s| s.bg(hsla(t.tx1).opacity(0.1)))
                .tooltip(tip("Copy the command".into()))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    toast::show(cx, Toast::success("Copied"));
                })
                // An svg paints only its own text colour, so the hover lives on it.
                .child(
                    svg()
                        .path(icon("copy"))
                        .size(px(11.))
                        .text_color(hsla(t.tx2))
                        .group_hover(COPY_GROUP, |s| s.text_color(hsla(t.tx1))),
                )
                .test_support();
            let copy = a11y::tab_stop(copy, &copy_stop, hsla(t.accent_text));
            let note = row.guidance_note.clone().unwrap_or_default();
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .ml(px(10.))
                .text_color(hsla(t.tx2))
                .child(
                    div()
                        .child(SharedString::from(note.clone()))
                        .test_text(note),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(hsla(t.tx1).opacity(0.08))
                        .text_color(hsla(t.tx1))
                        .font_family(MONO_FONT)
                        .text_size(px(11.))
                        .child(SharedString::from(command.clone()))
                        .test_text(command),
                )
                .child(copy)
        });
        let text = strip_text(ids::agent_text(wire), row.text.clone())
            .flex()
            .flex_wrap()
            .items_center()
            .children(guidance)
            .test_support();
        let update = self
            .button(ids::agent_update(wire), "update", hsla(t.accent), cx)
            .enabled(reason.is_none())
            .disabled_opacity(0.45)
            .tooltip(
                reason
                    .clone()
                    .unwrap_or_else(|| format!("Update {} in a terminal pane", cli_title(cli))),
            )
            .render(t, cx.listener(move |s, _, _, cx| s.agent_update(cli, cx)));
        let latest = row.latest.clone();
        let skip = self
            .button(ids::agent_skip(wire), "skip this version", hsla(t.line), cx)
            .render(t, cx.listener(move |s, _, _, cx| s.skip(cli, &latest, cx)));
        let later = self
            .button(ids::agent_later(wire), "later", hsla(t.line), cx)
            .render(t, cx.listener(move |s, _, _, cx| s.later(cli, cx)));
        strip(
            ids::agent_banner(wire),
            hsla(t.accent).opacity(0.14),
            hsla(t.accent).opacity(0.4),
            t,
        )
        .child(text)
        .child(update)
        .child(skip)
        .child(later)
        .test_support()
        .into_any_element()
    }
}

impl Render for BannerStack {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.renders += 1;
        }
        let t = *RailTheme::of(cx);
        let mut strips: Vec<AnyElement> = Vec::new();
        strips.extend(self.recovery_strip(&t, cx));
        strips.extend(self.restart_strip(&t, cx));
        match self.updates.read(cx).banner() {
            Some(b) => strips.push(self.update_strip(b, &t, cx)),
            // The agent rows hide entirely while the app update banner shows.
            None => {
                strips.extend(self.outcome_row(&t, cx));
                for row in banner_rows(self.store.agent.as_ref(), &self.store.later) {
                    strips.push(self.agent_row(row, &t, cx));
                }
            }
        }
        // Measure the strips where they were laid out; a change lands after this frame.
        let this = cx.entity().downgrade();
        let drawn = self.height;
        let measure = canvas(
            move |bounds, _, cx| {
                let height = bounds.size.height;
                if height != drawn {
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |s, cx| s.set_height(height, cx));
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        // The "Notices" region while a strip shows (an empty landmark would be noise).
        let shown = !strips.is_empty();
        div()
            .id(ids::BANNERS)
            .when(shown, |d| d.role(Role::Region).aria_label("Notices"))
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .children(strips)
            .child(measure)
            .test_support()
    }
}

#[cfg(test)]
mod tests;
