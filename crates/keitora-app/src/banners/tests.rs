//! Headless tests for the banner stack and the app's updates store under a bare root view
//! (the stack drawn cached, as the shell draws it, over the toast layer), on the mock
//! backend with its script driver on the test executor and a manual mock clock; and the
//! recovery strip once over the real backend, its sessions on the Test home's fake server.

use std::sync::Arc;
use std::time::Duration;

use crate::banners::update::UpdatesState;
use gpui::{size, AnyWindowHandle, Bounds, Point, TestAppContext, WindowBounds, WindowOptions};
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    div, px, App, AppContext, Context, Entity, Render, StyleRefinement, TestSupportExt, Window,
};
use keitora_demo::{Action, ActionKind, Demo, DOWNLOAD_STEP};
use keitora_surfaces::agent_updates::{
    AgentUpdateEntry, AgentUpdateState, InstallKind, RunOutcome,
};
use keitora_surfaces::updates::UpdateStatus;
use keitora_surfaces::{
    CliKind, DaemonRecovery, RecoveryItemState, RecoveryPhase, RecoveryQueueItem,
};
use keitora_surfaces::{Keitora, ManualTimer, Timer, UpdatesOff};
use keitora_term::links::OpenError;
use keitora_term::links::Opened;

use super::{BannerStack, BannerStackEvent};
use crate::focus::links::LinkOpeners;
use crate::ids;
use crate::toast::{self, Region, Toast, ToastKind, ToastLayer};
use crate::updates;

const URL: &str = "https://example.com/releases/0.6.0";
const ELSEWHERE: &str = "elsewhere";

struct Host {
    stack: Entity<BannerStack>,
    toasts: Entity<ToastLayer>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                self.stack
                    .clone()
                    .cached(StyleRefinement::default().w_full()),
            )
            .child(div().id(ELSEWHERE).flex_1().test_support())
            .child(self.toasts.clone())
    }
}

pub(super) struct Rig {
    handle: AnyWindowHandle,
    pub stack: Entity<BannerStack>,
    pub mock: Demo,
    pub timer: ManualTimer,
    pub links: LinkOpeners,
}

pub(super) fn open(cx: &mut TestAppContext) -> Rig {
    open_scenario(cx, "normal")
}

pub(super) fn open_scenario(cx: &mut TestAppContext, scenario: &str) -> Rig {
    open_with(cx, scenario, None, None)
}

/// The stack over `updater` instead of the mock's simulation, and over `stack_backend`
/// instead of the mock (the updates store and the perf lease stay on the mock).
fn open_with(
    cx: &mut TestAppContext,
    scenario: &str,
    updater: Option<Arc<dyn keitora_surfaces::Updates>>,
    stack: Option<Keitora>,
) -> Rig {
    cx.update(gpui_kit::init);
    let timer = ManualTimer::new();
    let mock = Demo::named(scenario, Arc::new(timer.clone())).unwrap();
    let stack_keitora = stack.unwrap_or_else(|| mock.keitora());
    let updater = updater.unwrap_or_else(|| Arc::new(mock.clone()));
    let driver: Arc<dyn Timer> = Arc::new(timer.clone());
    cx.background_executor.spawn(mock.scripts(driver)).detach();
    let links = LinkOpeners::recording();
    let stack_links = links.clone();
    let (handle, stack) = cx.update(|cx| {
        let (handle, host) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(1000.), px(500.)),
                })),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let toasts = toast::host(window, cx);
                updates::init(updater, cx);
                let stack = cx.new(|cx| BannerStack::new(stack_keitora, stack_links, cx));
                cx.new(|_| Host { stack, toasts })
            },
        )
        .unwrap();
        let stack = host.read(cx).stack.clone();
        (handle, stack)
    });
    // Test windows start inactive, which pauses every toast.
    cx.update_window(handle, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    Rig {
        handle,
        stack,
        mock,
        timer,
        links,
    }
}

impl Rig {
    pub fn win<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let r = cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        r
    }

    /// A plain frame of the dirty views only (no refresh), as the platform draws.
    pub fn draw(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    pub fn exists(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> bool {
        let id = id.into();
        self.win(cx, |w, _| w.try_find(id).is_some())
    }

    pub fn texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .map(|t| t.text().to_string())
                .collect()
        })
    }

    pub fn has_text(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.texts(cx).iter().any(|t| t == text)
    }

    pub fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.win(cx, |w, cx| w.click(id, cx));
    }

    pub fn hover(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) {
        let id = id.into();
        self.win(cx, |w, cx| w.hover(id, cx));
    }

    pub fn actions(&self) -> Vec<Action> {
        self.mock
            .action_log()
            .into_iter()
            .map(|a| a.action)
            .collect()
    }

    /// One download step on the mock's clock.
    pub fn step(&self, cx: &mut TestAppContext) {
        self.timer.advance(DOWNLOAD_STEP);
        cx.run_until_parked();
    }

    pub fn renders(&self, cx: &mut TestAppContext) -> u64 {
        cx.read(|cx| self.stack.read(cx).renders())
    }

    pub fn offer(&self, cx: &mut TestAppContext) {
        self.mock.set_update_available("0.6.0", URL);
        cx.run_until_parked();
    }
}

fn shown(cx: &mut TestAppContext) -> Option<Toast> {
    cx.read(|cx| toast::shown(cx, Region::Notices))
}

fn state(cx: &mut TestAppContext) -> UpdatesState {
    cx.read(|cx| updates::store(cx).read(cx).state().clone())
}

/// Nothing to announce: the stack draws no strip, at zero height.
#[gpui::test]
fn no_banner_by_default(cx: &mut TestAppContext) {
    let r = open(cx);
    assert!(!r.exists(cx, ids::UPDATE_BANNER));
    let top = r.win(cx, |w, _| w.find(ELSEWHERE).bounds().top());
    assert_eq!(top, px(0.), "an empty stack has no height");
}

/// Install runs the download (its progress in the label), then the apply, then asks the
/// shell to quit; the button is disabled and Dismiss gone while busy.
#[gpui::test]
fn install_downloads_then_applies_then_asks_to_quit(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    assert!(r.has_text(
        cx,
        "Keitora 0.6.0 is available. Your sessions keep running."
    ));
    assert!(r.has_text(cx, "Install & restart"));
    assert!(r.exists(cx, ids::UPDATE_DISMISS));
    r.mock.clear_log();
    r.click(cx, ids::UPDATE_INSTALL);
    assert!(r.has_text(cx, "Downloading 0%…"));
    assert!(r.exists(cx, ids::UPDATE_SPINNER), "busy shows the spinner");
    assert!(!r.exists(cx, ids::UPDATE_DISMISS), "no Dismiss while busy");
    // A disabled install starts nothing.
    r.click(cx, ids::UPDATE_INSTALL);
    for pct in ["25", "50", "75"] {
        r.step(cx);
        assert!(r.has_text(cx, &format!("Downloading {pct}%…")), "{pct}");
    }
    r.step(cx);
    assert!(r.has_text(cx, "Restarting…"));
    assert!(!r.exists(cx, ids::UPDATE_DISMISS));
    assert_eq!(
        r.actions(),
        vec![Action::UpdateDownload, Action::UpdateApply]
    );
    assert!(
        cx.update(|cx| crate::shell::close::QuitLatch::of(cx).get()),
        "the app quits for the update"
    );
}

/// Runs an updater's calls to completion on the calling thread and relays its events from
/// there: the release updater works on its own threads, and GPUI's test scheduler refuses a
/// wake from another thread (the app's real executor doesn't).
struct OnTestThread {
    inner: Arc<dyn keitora_surfaces::Updates>,
    events: std::sync::Mutex<keitora_surfaces::UpdateEventReceiver>,
    subscribers: keitora_surfaces::Subscribers<keitora_surfaces::UpdateEvent>,
}

impl OnTestThread {
    fn new(inner: Arc<dyn keitora_surfaces::Updates>) -> Self {
        OnTestThread {
            events: std::sync::Mutex::new(inner.subscribe_updates()),
            inner,
            subscribers: keitora_surfaces::Subscribers::default(),
        }
    }

    /// Pass on what the updater sent.
    fn relay(&self) {
        let mut events = self.events.lock().unwrap();
        let sent: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        self.subscribers.emit(&sent);
    }

    fn finish<T: Send + 'static>(
        &self,
        f: keitora_surfaces::BackendFuture<T>,
    ) -> keitora_surfaces::BackendFuture<T> {
        use futures::FutureExt;
        let r = futures::executor::block_on(f);
        self.relay();
        futures::future::ready(r).boxed()
    }
}

impl keitora_surfaces::Updates for OnTestThread {
    fn subscribe_updates(&self) -> keitora_surfaces::UpdateEventReceiver {
        self.subscribers.subscribe()
    }
    fn update_status(
        &self,
    ) -> keitora_surfaces::BackendFuture<keitora_surfaces::updates::UpdateSnapshot> {
        self.finish(self.inner.update_status())
    }
    fn update_check(&self) -> keitora_surfaces::BackendFuture<UpdateStatus> {
        self.finish(self.inner.update_check())
    }
    fn update_download(&self) -> keitora_surfaces::BackendFuture<()> {
        self.finish(self.inner.update_download())
    }
    fn update_apply(&self) -> keitora_surfaces::BackendFuture<()> {
        self.finish(self.inner.update_apply())
    }
    fn update_check_background(&self) -> keitora_surfaces::BackendFuture<()> {
        self.finish(self.inner.update_check_background())
    }
    fn update_cancel(&self) {
        self.inner.update_cancel();
        self.relay();
    }
    fn update_abort(&self) {
        self.inner.update_abort();
        self.relay();
    }
}

/// End to end over the release updater and a local mock release server: a check offers the
/// published version, Install downloads and verifies it, the apply stages the installer and
/// the quit commits it for `main`. Nothing runs (the dry-run installer, no runner called).
#[gpui::test]
fn install_from_the_release_channel_commits_the_verified_installer(cx: &mut TestAppContext) {
    use keitora_updater::install::InstallCommand;
    use keitora_updater::manifest::Platform;
    use keitora_updater::release::DryRunInstaller;
    use keitora_updater::testing::{RecordingRunner, ReleaseRig};

    let ReleaseRig {
        server,
        key,
        updater: release,
        pending,
        dir,
    } = ReleaseRig::new(Arc::new(DryRunInstaller), Some(Platform::WindowsX64));
    let r = open_with(
        cx,
        "normal",
        Some(Arc::new(OnTestThread::new(Arc::new(release)))),
        None,
    );
    let runner = Arc::new(RecordingRunner::default());
    let quit_pending = pending.clone();
    let quit_runner = runner.clone();
    cx.update(|cx| {
        cx.set_global(updates::UpdateQuit {
            pending: quit_pending,
            server: Box::new(updates::NoManagedServer),
            runner: quit_runner,
        })
    });
    server.publish(&key, "0.2.0", b"the 0.2.0 installer");
    cx.update(|cx| updates::store(cx).update(cx, |s, cx| s.check(cx)));
    cx.run_until_parked();
    assert!(!state(cx).checking);
    assert!(r.has_text(
        cx,
        "Keitora 0.2.0 is available. Your sessions keep running."
    ));
    r.click(cx, ids::UPDATE_INSTALL);
    assert!(!state(cx).installing);
    assert_eq!(state(cx).error, None);
    let installer = dir
        .path()
        .join("updates")
        .join("Keitora_0.2.0_x64-setup.exe");
    assert_eq!(std::fs::read(&installer).unwrap(), b"the 0.2.0 installer");
    // macOS runs it as the app quits (its loop never returns to `main`); elsewhere it is
    // committed for `main` to start after the quit.
    if cfg!(target_os = "macos") {
        assert_eq!(pending.take_committed(), None);
        assert_eq!(runner.runs(), vec![InstallCommand::reopen(&installer)]);
    } else {
        assert_eq!(
            pending.take_committed(),
            Some(InstallCommand::nsis(&installer)),
            "committed for main to start after the quit"
        );
        assert!(runner.runs().is_empty());
    }
    assert!(
        cx.update(|cx| crate::shell::close::QuitLatch::of(cx).get()),
        "the app quits for the update"
    );
}

/// A failed download shows the error tone's text and Retry, with Dismiss back.
#[gpui::test]
fn a_failed_download_shows_the_error_tone_and_retry(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.mock.fail_next(ActionKind::UpdateDownload);
    r.click(cx, ids::UPDATE_INSTALL);
    assert!(r.has_text(cx, "Update failed: injected failure: UpdateDownload"));
    assert!(r.has_text(cx, "Retry"));
    assert!(r.exists(cx, ids::UPDATE_DISMISS));
    assert!(!r.exists(cx, ids::UPDATE_SPINNER));
    let b = cx.read(|cx| updates::store(cx).read(cx).banner()).unwrap();
    assert_eq!(b.tone, crate::banners::update::BannerTone::Error);
}

/// After a failed apply the phase stays Ready, so Retry applies without downloading again.
#[gpui::test]
fn retry_after_a_failed_apply_skips_the_download(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.mock.fail_next(ActionKind::UpdateApply);
    r.click(cx, ids::UPDATE_INSTALL);
    for _ in 0..4 {
        r.step(cx);
    }
    assert!(r.has_text(cx, "Update failed: injected failure: UpdateApply"));
    assert!(r.has_text(cx, "Retry"));
    r.mock.clear_log();
    // No clock advance: a download in Ready resolves at once.
    r.click(cx, ids::UPDATE_INSTALL);
    assert!(r.has_text(cx, "Restarting…"));
    assert_eq!(
        r.actions(),
        vec![Action::UpdateDownload, Action::UpdateApply]
    );
    assert!(
        cx.update(|cx| crate::shell::close::QuitLatch::of(cx).get()),
        "the app quits for the update"
    );
}

/// Dismiss hides that version only: a newer one shows, and a manual check that finds one
/// clears the dismissal.
#[gpui::test]
fn dismiss_hides_only_that_version(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.click(cx, ids::UPDATE_DISMISS);
    assert!(!r.exists(cx, ids::UPDATE_BANNER));
    r.mock.set_update_available("0.6.1", URL);
    cx.run_until_parked();
    assert!(r.has_text(
        cx,
        "Keitora 0.6.1 is available. Your sessions keep running."
    ));
    r.click(cx, ids::UPDATE_DISMISS);
    assert!(!r.exists(cx, ids::UPDATE_BANNER));
    // The same version from a background check stays hidden.
    r.mock.set_update_available("0.6.1", URL);
    cx.run_until_parked();
    assert!(!r.exists(cx, ids::UPDATE_BANNER));
    let found = UpdateStatus::Available {
        version: "0.6.1".into(),
        notes: String::new(),
        release_url: URL.into(),
        published_at: None,
    };
    r.mock.set_update_status(found, true);
    cx.run_until_parked();
    assert!(
        r.exists(cx, ids::UPDATE_BANNER),
        "a manual find shows it again"
    );
}

/// Every reader gets the one store, and a second install while one runs starts nothing.
#[gpui::test]
fn updates_store_is_the_one_owner(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    let (a, b) = cx.read(|cx| (updates::store(cx), updates::store(cx)));
    assert_eq!(a.entity_id(), b.entity_id());
    let banner_store = cx.read(|cx| r.stack.read(cx).updates.clone());
    assert_eq!(banner_store.entity_id(), a.entity_id());
    r.mock.clear_log();
    r.mock
        .delay(ActionKind::UpdateDownload, Duration::from_secs(3600));
    a.update(cx, |s, cx| s.install(cx));
    b.update(cx, |s, cx| s.install(cx));
    cx.run_until_parked();
    assert_eq!(r.actions(), vec![Action::UpdateDownload]);
    assert!(state(cx).installing);
    assert_eq!(
        cx.read(|cx| a.read(cx).state().clone()),
        cx.read(|cx| b.read(cx).state().clone())
    );
}

/// A manual check's result toasts: up to date as info, a failure as an error.
#[gpui::test]
fn a_manual_status_toasts(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock.set_update_status(UpdateStatus::UpToDate, true);
    cx.run_until_parked();
    let t = shown(cx).expect("a toast");
    assert_eq!(
        (t.kind, t.body.as_str()),
        (ToastKind::Info, "Keitora is up to date.")
    );
    r.mock.set_update_status(
        UpdateStatus::Failed {
            message: "offline".into(),
        },
        true,
    );
    cx.run_until_parked();
    let t = shown(cx).expect("a toast");
    assert_eq!(
        (t.kind, t.body.as_str()),
        (ToastKind::Error, "Update check failed: offline")
    );
}

/// A background check's result doesn't toast.
#[gpui::test]
fn a_background_status_does_not_toast(cx: &mut TestAppContext) {
    let r = open(cx);
    r.mock.set_update_status(UpdateStatus::UpToDate, false);
    cx.run_until_parked();
    assert!(shown(cx).is_none());
}

/// Release notes go through the run's opener, which records the URL.
#[gpui::test]
fn release_notes_are_recorded_by_the_opener(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.click(cx, ids::UPDATE_NOTES);
    assert_eq!(r.links.recording.calls(), vec![Opened::Url(URL.into())]);
    assert!(shown(cx).is_none());
}

/// An opener failure toasts as an error.
#[gpui::test]
fn a_failed_release_notes_open_toasts(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.links
        .recording
        .fail_next_url(OpenError::Refused("no browser".into()));
    r.click(cx, ids::UPDATE_NOTES);
    let t = shown(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Error);
    assert!(
        t.body.starts_with("Could not open release notes: "),
        "{}",
        t.body
    );
    assert!(t.body.contains("no browser"), "{}", t.body);
}

/// `check` asks the backend, marks the store checking until it answers, and toasts a
/// failure.
#[gpui::test]
fn check_asks_the_backend_and_toasts_a_failure(cx: &mut TestAppContext) {
    let r = open(cx);
    let store = cx.read(updates::store);
    r.mock
        .delay(ActionKind::UpdateCheck, Duration::from_secs(1));
    store.update(cx, |s, cx| s.check(cx));
    cx.run_until_parked();
    assert!(state(cx).checking);
    r.timer.advance(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(!state(cx).checking);
    assert_eq!(r.actions(), vec![Action::UpdateCheck]);
    r.mock.clear_delay(ActionKind::UpdateCheck);
    r.mock.fail_next(ActionKind::UpdateCheck);
    store.update(cx, |s, cx| s.check(cx));
    cx.run_until_parked();
    let t = shown(cx).expect("a toast");
    assert_eq!(
        (t.kind, t.body.as_str()),
        (
            ToastKind::Error,
            "Update check failed: injected failure: UpdateCheck"
        )
    );
    assert!(!state(cx).checking);
}

/// The cached stack renders on its own changes only: backend events it doesn't read (the
/// mock world's ticks) leave it alone.
#[gpui::test]
fn the_stack_renders_only_on_its_own_changes(cx: &mut TestAppContext) {
    let r = open(cx);
    r.draw(cx);
    r.draw(cx);
    let base = r.renders(cx);
    for _ in 0..3 {
        r.mock.tick();
    }
    cx.run_until_parked();
    r.draw(cx);
    assert_eq!(r.renders(cx), base, "nothing it shows changed");
    r.offer(cx);
    r.draw(cx);
    assert_eq!(r.renders(cx), base + 1, "one render for the new banner");
}

// ── Agent update rows ────────────────────────────────────────────────────────

/// An available update of `cli` from `installed` to `latest`; `command` lets Keitora run it.
fn available(
    cli: CliKind,
    installed: &str,
    latest: &str,
    command: Option<&str>,
) -> AgentUpdateEntry {
    AgentUpdateEntry {
        state: AgentUpdateState::Available {
            installed: installed.into(),
            latest: latest.into(),
            command: command.map(str::to_string),
        },
        installed: Some(installed.into()),
        latest: Some(latest.into()),
        command: command.map(str::to_string),
        ..AgentUpdateEntry::unchecked(cli)
    }
}

fn claude_available() -> AgentUpdateEntry {
    available(CliKind::Claude, "2.0.9", "2.1.0", Some("claude update"))
}

fn codex_guidance() -> AgentUpdateEntry {
    AgentUpdateEntry {
        install_kind: Some(InstallKind::Unknown),
        guidance: Some("npm install -g codex@latest".into()),
        ..available(CliKind::Codex, "0.40.0", "0.41.0", None)
    }
}

const CLAUDE_ROW: &str = "Claude 2.1.0 is available (you have 2.0.9)";
const CLAUDE_UPDATED: &str =
    "Claude updated to 2.1.0 — running sessions keep the old version until restarted";

fn recovering(phase: RecoveryPhase) -> DaemonRecovery {
    DaemonRecovery {
        phase,
        ..DaemonRecovery::healthy()
    }
}

impl Rig {
    fn agent(&self, cx: &mut TestAppContext, entry: AgentUpdateEntry) {
        self.mock.set_agent_update(entry);
        cx.run_until_parked();
    }

    /// Whether `text` shows as a tooltip after hovering `id` past the show delay.
    fn tooltip_shows(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
        text: &str,
    ) -> bool {
        self.hover(cx, id);
        cx.executor().advance_clock(Duration::from_millis(600));
        cx.run_until_parked();
        self.has_text(cx, text)
    }

    fn updated(&self, cx: &mut TestAppContext, cli: CliKind) {
        self.mock.finish_agent_run(
            cli,
            RunOutcome::Updated {
                from: Some("2.0.9".into()),
                to: "2.1.0".into(),
            },
        );
        cx.run_until_parked();
    }
}

/// The strips stack recovery, then update, then agent, and the agent rows hide while the
/// app update banner shows.
#[gpui::test]
fn strips_stack_recovery_then_update_then_agent(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    assert!(r.exists(cx, ids::agent_banner("claude")));
    r.offer(cx);
    assert!(r.exists(cx, ids::UPDATE_BANNER));
    assert!(
        !r.exists(cx, ids::agent_banner("claude")),
        "hidden while the update shows"
    );
    r.updated(cx, CliKind::Claude);
    assert!(
        !r.exists(cx, ids::AGENT_OUTCOME),
        "the outcome row hides too"
    );
    r.recover(
        cx,
        recovery(RecoveryPhase::Down, Some("herdr server exited"), true),
    );
    let (recovery_top, update_top) = (
        r.top(cx, ids::RECOVERY_BANNER),
        r.top(cx, ids::UPDATE_BANNER),
    );
    assert_eq!(recovery_top, px(0.), "recovery first");
    assert!(update_top > recovery_top, "then the update");
    r.click(cx, ids::UPDATE_DISMISS);
    let outcome_top = r.top(cx, ids::AGENT_OUTCOME);
    let agent_top = r.top(cx, ids::agent_banner("claude"));
    assert!(outcome_top > px(0.), "under the recovery strip");
    assert!(
        agent_top > outcome_top,
        "the outcome row, then the agent rows"
    );
}

/// Dismissing the app update brings the agent rows back.
#[gpui::test]
fn the_agent_banner_returns_once_the_update_is_dismissed(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    r.offer(cx);
    assert!(!r.exists(cx, ids::agent_banner("claude")));
    r.click(cx, ids::UPDATE_DISMISS);
    assert!(r.exists(cx, ids::agent_banner("claude")));
    assert!(r.has_text(cx, CLAUDE_ROW));
}

/// `update` is disabled with its reason while recovery runs or without a command, and
/// otherwise asks the shell for the AgentUpdate dialog (no stub reaches the backend).
#[gpui::test]
fn agent_update_is_disabled_while_recovering_or_without_a_command(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    r.agent(cx, codex_guidance());
    r.mock.clear_log();
    assert!(r.tooltip_shows(
        cx,
        ids::agent_update("codex"),
        "Keitora can't update this Codex install itself"
    ));
    r.click(cx, ids::agent_update("codex"));
    assert!(r.actions().is_empty(), "a disabled update records nothing");

    r.mock.set_recovery(recovering(RecoveryPhase::Restarting));
    cx.run_until_parked();
    assert!(r.tooltip_shows(
        cx,
        ids::agent_update("claude"),
        "Wait for session recovery to finish"
    ));
    r.click(cx, ids::agent_update("claude"));
    assert!(r.actions().is_empty());

    r.mock.set_recovery(DaemonRecovery::healthy());
    cx.run_until_parked();
    assert!(r.tooltip_shows(
        cx,
        ids::agent_update("claude"),
        "Update Claude in a terminal pane"
    ));
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = asked.clone();
    cx.update(|cx| {
        cx.subscribe(&r.stack, move |_, ev: &BannerStackEvent, _| {
            seen.borrow_mut().push(*ev)
        })
        .detach()
    });
    r.click(cx, ids::agent_update("claude"));
    assert_eq!(
        *asked.borrow(),
        vec![BannerStackEvent::AgentUpdate(CliKind::Claude)]
    );
    assert!(r.actions().is_empty(), "no stub any more");
}

/// `skip this version` asks the backend, and the row goes (the fold is
/// `banner_store::tests::skip_replaces_the_snapshot`).
#[gpui::test]
fn the_skip_button_asks_the_backend_and_the_row_goes(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    r.mock.clear_log();
    r.click(cx, ids::agent_skip("claude"));
    assert_eq!(
        r.actions(),
        vec![Action::AgentUpdateSkip {
            cli: CliKind::Claude,
            version: "2.1.0".into()
        }]
    );
    assert!(!r.exists(cx, ids::agent_banner("claude")));
}

/// A failed skip shows its toast and keeps the row (its text is
/// `banner_store::tests::a_failed_skip_toasts`).
#[gpui::test]
fn a_failed_skip_keeps_the_row(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    r.mock.fail_next(ActionKind::AgentUpdateSkip);
    r.click(cx, ids::agent_skip("claude"));
    let t = shown(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Error);
    assert!(r.exists(cx, ids::agent_banner("claude")));
}

/// `later` hides the row until a newer release appears, and only that CLI's row.
#[gpui::test]
fn later_hides_until_a_newer_release(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, claude_available());
    r.agent(cx, codex_guidance());
    r.mock.clear_log();
    r.click(cx, ids::agent_later("claude"));
    assert!(!r.exists(cx, ids::agent_banner("claude")));
    assert!(r.exists(cx, ids::agent_banner("codex")));
    assert!(r.actions().is_empty(), "later asks nothing of the backend");
    // The same release again stays hidden; a newer one shows.
    r.agent(cx, claude_available());
    assert!(!r.exists(cx, ids::agent_banner("claude")));
    r.agent(
        cx,
        available(CliKind::Claude, "2.0.9", "2.1.1", Some("claude update")),
    );
    assert!(r.has_text(cx, "Claude 2.1.1 is available (you have 2.0.9)"));
}

/// A row Keitora can't run shows the guidance; copy puts it on the clipboard and toasts.
#[gpui::test]
fn copy_writes_the_guidance_and_toasts_copied(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, codex_guidance());
    assert!(r.has_text(
        cx,
        "Keitora couldn't tell how Codex was installed. Run this in your own terminal:"
    ));
    assert!(r.has_text(cx, "npm install -g codex@latest"));
    assert!(r.tooltip_shows(cx, ids::agent_copy("codex"), "Copy the command"));
    r.click(cx, ids::agent_copy("codex"));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("npm install -g codex@latest"));
    let t = shown(cx).expect("a toast");
    assert_eq!((t.kind, t.body.as_str()), (ToastKind::Success, "Copied"));
}

/// Restart hides the outcome row, asks the backend and shows its reply (how the reply
/// reads is `banner_store::tests::a_restart_reply_names_how_many_sessions_it_restarts`).
#[gpui::test]
fn the_outcome_row_restarts_and_hides(cx: &mut TestAppContext) {
    let r = open(cx);
    r.updated(cx, CliKind::Antigravity);
    assert!(r.has_text(cx, "restart antigravity sessions"));
    r.mock.clear_log();
    r.click(cx, ids::AGENT_OUTCOME_RESTART);
    assert!(!r.exists(cx, ids::AGENT_OUTCOME), "the row hides");
    assert_eq!(
        r.actions(),
        vec![Action::AgentUpdateRestart {
            cli: CliKind::Antigravity
        }]
    );
    let t = shown(cx).expect("a toast");
    assert_eq!(t.kind, ToastKind::Info);
    // The next update's row names it.
    r.updated(cx, CliKind::Claude);
    assert!(r.has_text(cx, CLAUDE_UPDATED));
}

/// A dismissed outcome row comes back with the next run; a run that didn't update shows
/// no row.
#[gpui::test]
fn a_new_run_brings_the_outcome_row_back(cx: &mut TestAppContext) {
    let r = open(cx);
    r.updated(cx, CliKind::Claude);
    r.click(cx, ids::AGENT_OUTCOME_DISMISS);
    assert!(!r.exists(cx, ids::AGENT_OUTCOME));
    r.updated(cx, CliKind::Claude);
    assert!(r.exists(cx, ids::AGENT_OUTCOME));
    r.mock
        .finish_agent_run(CliKind::Claude, RunOutcome::TimedOut);
    cx.run_until_parked();
    assert!(!r.exists(cx, ids::AGENT_OUTCOME));
}

// ── Recovery strip ───────────────────────────────────────────────────────────

fn suspended(project: &str, worktree: &str) -> RecoveryQueueItem {
    RecoveryQueueItem {
        project: project.into(),
        worktree: worktree.into(),
        state: RecoveryItemState::Suspended,
    }
}

fn recovery(phase: RecoveryPhase, reason: Option<&str>, can_resume_now: bool) -> DaemonRecovery {
    DaemonRecovery {
        phase,
        reason: reason.map(str::to_string),
        can_resume_now,
        ..DaemonRecovery::healthy()
    }
}

impl Rig {
    fn recover(&self, cx: &mut TestAppContext, r: DaemonRecovery) {
        self.mock.set_recovery(r);
        cx.run_until_parked();
    }

    fn top(&self, cx: &mut TestAppContext, id: impl Into<gpui::ElementId>) -> gpui::Pixels {
        let id = id.into();
        self.win(cx, |w, _| w.find(id).bounds().top())
    }

    fn text_of(&self, cx: &mut TestAppContext, id: &'static str) -> Vec<String> {
        self.win(cx, |w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .filter(|t| t.path().iter().any(|p| *p == gpui::ElementId::from(id)))
                .map(|t| t.text().to_string())
                .collect()
        })
    }
}

/// Each phase of the recovery state machine draws its copy, its spinner, its count and its
/// button label (or none).
#[gpui::test]
fn each_phase_has_its_copy_spinner_count_and_label(cx: &mut TestAppContext) {
    use RecoveryPhase::*;
    struct Case {
        r: DaemonRecovery,
        spinner: bool,
        count: Option<&'static str>,
        label: Option<&'static str>,
    }
    let paused = DaemonRecovery {
        queue: vec![suspended("proj", "alpha")],
        ..recovery(
            Paused,
            Some("Recovery paused after repeated failures"),
            true,
        )
    };
    let cases = [
        Case {
            r: paused.clone(),
            spinner: false,
            count: None,
            label: Some("Resume now"),
        },
        Case {
            r: DaemonRecovery {
                reason_code: Some("headroom_cap".into()),
                ..paused
            },
            spinner: false,
            count: None,
            label: Some("Resume now (ignore memory check)"),
        },
        Case {
            r: recovery(Restarting, Some("herdr server exited"), true),
            spinner: true,
            count: None,
            label: Some("Resume now"),
        },
        Case {
            r: recovery(Reconciling, Some("Reconciling sessions"), false),
            spinner: true,
            count: None,
            label: None,
        },
        Case {
            r: DaemonRecovery {
                total: 3,
                resumed: 1,
                failed: 1,
                ..recovery(Resuming, Some("herdr server exited"), false)
            },
            spinner: true,
            count: Some("2 / 3"),
            label: None,
        },
        Case {
            r: recovery(AwaitHeadroom, Some("Waiting for memory headroom"), true),
            spinner: false,
            count: None,
            label: Some("Resume now (ignore memory check)"),
        },
        Case {
            r: recovery(Down, Some("herdr server exited"), true),
            spinner: false,
            count: None,
            label: Some("Resume now"),
        },
        Case {
            r: DaemonRecovery {
                queue: vec![suspended("proj", "main")],
                ..recovery(Healthy, Some("1 session suspended"), true)
            },
            spinner: false,
            count: None,
            label: Some("Resume all"),
        },
    ];
    let r = open(cx);
    assert!(!r.exists(cx, ids::RECOVERY_BANNER), "healthy: hidden");
    for case in cases {
        let what = format!("{:?}", case.r.phase);
        let reason = case.r.reason.clone().unwrap();
        r.recover(cx, case.r);
        assert!(r.exists(cx, ids::RECOVERY_BANNER), "{what}");
        assert_eq!(r.text_of(cx, ids::RECOVERY_TEXT), vec![reason], "{what}");
        assert_eq!(r.exists(cx, ids::RECOVERY_SPINNER), case.spinner, "{what}");
        assert_eq!(
            r.text_of(cx, ids::RECOVERY_COUNT),
            case.count
                .map(str::to_string)
                .into_iter()
                .collect::<Vec<_>>(),
            "{what}"
        );
        assert_eq!(
            r.text_of(cx, ids::RECOVERY_RESUME),
            case.label
                .map(str::to_string)
                .into_iter()
                .collect::<Vec<_>>(),
            "{what}"
        );
    }
    r.recover(cx, DaemonRecovery::healthy());
    assert!(!r.exists(cx, ids::RECOVERY_BANNER), "healthy again: hidden");
}

/// A recovery without a reason still shows its count and its button.
#[gpui::test]
fn a_missing_reason_still_shows_count_and_button(cx: &mut TestAppContext) {
    let r = open(cx);
    r.recover(
        cx,
        DaemonRecovery {
            total: 2,
            resumed: 1,
            ..recovery(RecoveryPhase::Resuming, None, true)
        },
    );
    assert!(
        r.exists(cx, ids::RECOVERY_TEXT),
        "the spacer holds the place"
    );
    assert!(r.text_of(cx, ids::RECOVERY_TEXT).is_empty());
    assert_eq!(
        r.text_of(cx, ids::RECOVERY_COUNT),
        vec!["1 / 2".to_string()]
    );
    assert_eq!(
        r.text_of(cx, ids::RECOVERY_RESUME),
        vec!["Resume now".to_string()]
    );
    // The button still sits at the right edge.
    let (strip, button) = r.win(cx, |w, _| {
        (
            w.find(ids::RECOVERY_BANNER).bounds(),
            w.find(ids::RECOVERY_RESUME).bounds(),
        )
    });
    assert_eq!(button.right(), strip.right() - px(16.));
}

/// Paused draws the solid style; every other phase the tinted one.
#[gpui::test]
fn paused_uses_the_solid_style(cx: &mut TestAppContext) {
    let r = open(cx);
    r.recover(
        cx,
        recovery(
            RecoveryPhase::Paused,
            Some("Recovery paused after repeated failures"),
            true,
        ),
    );
    let (drawn, theme) = cx.read(|cx| {
        (
            r.stack.read(cx).recovery_style(cx),
            *crate::theme::RailTheme::of(cx),
        )
    });
    let solid = super::recovery_style(true, &theme);
    assert_eq!(drawn, Some(solid));
    assert_eq!(solid.bg, crate::theme::hsla(theme.busy), "solid warn");
    assert_eq!(solid.text, theme.derived().board.on_accent);
    assert_eq!(solid.weight, gpui_kit::FontWeight(650.));
    assert_eq!(solid.button, solid.text, "outlined in on-accent");
    r.recover(
        cx,
        recovery(RecoveryPhase::Down, Some("herdr server exited"), true),
    );
    let drawn = cx.read(|cx| r.stack.read(cx).recovery_style(cx));
    let tinted = super::recovery_style(false, &theme);
    assert_eq!(drawn, Some(tinted));
    assert_eq!(tinted.bg, crate::theme::hsla(theme.busy).opacity(0.15));
    assert_eq!(tinted.text, crate::theme::hsla(theme.tx1));
}

/// Resume asks the backend, whose release into Resuming the strip then shows.
#[gpui::test]
fn the_resume_button_resumes_and_the_strip_shows_it(cx: &mut TestAppContext) {
    let r = open(cx);
    r.recover(
        cx,
        DaemonRecovery {
            queue: vec![suspended("proj", "alpha")],
            total: 1,
            ..recovery(
                RecoveryPhase::Paused,
                Some("Recovery paused after repeated failures"),
                true,
            )
        },
    );
    r.mock.clear_log();
    r.click(cx, ids::RECOVERY_RESUME);
    assert_eq!(r.actions(), vec![Action::RecoveryResumeNow]);
    assert!(r.exists(cx, ids::RECOVERY_SPINNER), "resuming");
    assert!(!r.exists(cx, ids::RECOVERY_RESUME));
    assert!(shown(cx).is_none());
}

/// Without herdr there is nothing to recover: the strip stays hidden whatever the phase.
#[gpui::test]
fn herdr_not_found_hides_the_strip(cx: &mut TestAppContext) {
    let r = open(cx);
    r.recover(
        cx,
        DaemonRecovery {
            reason_code: Some(crate::banners::recovery::HERDR_NOT_FOUND.into()),
            ..recovery(RecoveryPhase::Down, Some("herdr was not found"), true)
        },
    );
    assert!(!r.exists(cx, ids::RECOVERY_BANNER));
}

/// The recovering scenario's seed shows the Paused strip with no event at all.
#[gpui::test]
fn the_recovering_scenario_shows_the_paused_strip(cx: &mut TestAppContext) {
    let r = open_scenario(cx, "recovering");
    assert!(r.has_text(cx, "Recovery paused after repeated failures"));
    assert_eq!(
        r.text_of(cx, ids::RECOVERY_RESUME),
        vec!["Resume now".to_string()]
    );
    let paused = cx.read(|cx| r.stack.read(cx).recovery_style(cx).map(|s| s.weight));
    assert_eq!(paused, Some(gpui_kit::FontWeight(650.)));
}

// ── Keyboard stops ───────────────────────────────────────────────────────────

impl Rig {
    /// The keyboard stop of the button `id`, once drawn.
    fn stop(&self, cx: &mut TestAppContext, id: &str) -> gpui_kit::FocusHandle {
        self.win(cx, |_, _| ());
        cx.read(|cx| self.stack.read(cx).stop(id))
            .unwrap_or_else(|| panic!("no stop for {id}"))
    }

    fn focus(&self, cx: &mut TestAppContext, id: &str) {
        let h = self.stop(cx, id);
        self.win(cx, |w, cx| w.focus(&h, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.win(cx, |w, cx| w.press(key, cx));
    }

    fn has_keyboard(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let h = self.stop(cx, id);
        self.win(cx, |w, _| h.is_focused(w))
    }

    /// Where F6 lands in the stack now (no frame first).
    fn landing(&self, cx: &mut TestAppContext) -> Option<gpui_kit::FocusHandle> {
        cx.update(|cx| self.stack.update(cx, |s, cx| s.landing(cx)))
    }

    fn node(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<gpui::ElementId>,
    ) -> gpui_kit::test::ElementSnapshot {
        let id = id.into();
        self.win(cx, |w, _| w.find(id))
    }
}

/// Tab goes through the update banner's buttons in order and Shift+Tab comes back; the
/// stack knows it has the keyboard.
#[gpui::test]
fn tab_goes_through_the_banner_buttons(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.focus(cx, ids::UPDATE_NOTES);
    assert!(r.win(cx, |w, cx| r.stack.read(cx).has_keyboard(w)));
    r.press(cx, "tab");
    assert!(r.has_keyboard(cx, ids::UPDATE_INSTALL));
    r.press(cx, "tab");
    assert!(r.has_keyboard(cx, ids::UPDATE_DISMISS));
    r.press(cx, "shift-tab");
    assert!(r.has_keyboard(cx, ids::UPDATE_INSTALL));
}

/// Enter and Space press a focused banner button, as a click does.
#[gpui::test]
fn enter_and_space_press_a_banner_button(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.focus(cx, ids::UPDATE_NOTES);
    r.press(cx, "space");
    assert_eq!(
        r.links.recording.calls(),
        vec![Opened::Url(URL.into())],
        "space opened the notes"
    );
    r.focus(cx, ids::UPDATE_DISMISS);
    r.press(cx, "enter");
    assert!(!r.exists(cx, ids::UPDATE_BANNER), "enter dismissed it");
}

/// A disabled button keeps its stop (a focused one keeps the keyboard) but leaves the Tab
/// order, says it's disabled, and is described by its reason.
#[gpui::test]
fn a_disabled_button_leaves_tab_and_says_why(cx: &mut TestAppContext) {
    let r = open(cx);
    r.agent(cx, available(CliKind::Codex, "0.40.0", "0.41.0", None));
    let update = r.node(cx, ids::agent_update("codex"));
    assert_eq!(update.disabled(), Some(true));
    assert_eq!(
        update.description(),
        Some("Keitora can't update this Codex install itself")
    );
    let skip = r.node(cx, ids::agent_skip("codex"));
    assert_ne!(skip.disabled(), Some(true));
    assert_eq!(
        skip.description(),
        None,
        "an enabled button's tooltip isn't a description"
    );
    r.focus(cx, &ids::agent_later("codex"));
    r.press(cx, "shift-tab");
    assert!(r.has_keyboard(cx, &ids::agent_skip("codex")));
    r.press(cx, "shift-tab");
    assert!(
        !r.has_keyboard(cx, &ids::agent_update("codex")),
        "Tab passes the disabled update by"
    );

    // Pressed from the keyboard, Install goes busy (disabled) and keeps the keyboard.
    let r = open(cx);
    r.offer(cx);
    r.focus(cx, ids::UPDATE_INSTALL);
    r.press(cx, "enter");
    assert!(r.exists(cx, ids::UPDATE_SPINNER), "busy");
    assert!(r.has_keyboard(cx, ids::UPDATE_INSTALL));
    assert_eq!(r.node(cx, ids::UPDATE_INSTALL).disabled(), Some(true));
}

/// F6 lands on the first enabled button, top strip first.
#[gpui::test]
fn the_landing_is_the_first_enabled_button(cx: &mut TestAppContext) {
    let r = open(cx);
    assert_eq!(r.landing(cx), None, "no banner, nowhere to land");
    r.agent(cx, available(CliKind::Codex, "0.40.0", "0.41.0", None));
    let skip = r.stop(cx, &ids::agent_skip("codex"));
    assert_eq!(
        r.landing(cx),
        Some(skip),
        "the disabled update is passed by"
    );
    r.offer(cx);
    let notes = r.stop(cx, ids::UPDATE_NOTES);
    assert_eq!(
        r.landing(cx),
        Some(notes),
        "the update banner replaced the row"
    );
    r.recover(
        cx,
        recovery(RecoveryPhase::Down, Some("herdr server exited"), true),
    );
    let resume = r.stop(cx, ids::RECOVERY_RESUME);
    assert_eq!(r.landing(cx), Some(resume), "the top strip first");

    let r = open(cx);
    r.agent(cx, codex_guidance());
    let copy = r.stop(cx, &ids::agent_copy("codex"));
    assert_eq!(r.landing(cx), Some(copy), "the row's copy icon comes first");
    r.updated(cx, CliKind::Claude);
    let restart = r.stop(cx, ids::AGENT_OUTCOME_RESTART);
    assert_eq!(r.landing(cx), Some(restart), "the outcome row's restart");
}

/// The landing follows the state, not the last frame: a banner dismissed before the next
/// frame isn't landed on.
#[gpui::test]
fn the_landing_follows_a_change_not_yet_drawn(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    let notes = r.stop(cx, ids::UPDATE_NOTES);
    assert_eq!(r.landing(cx), Some(notes));
    // Dismissed and asked in one update, so no frame comes between.
    let landing = cx.update(|cx| {
        updates::store(cx).update(cx, |u, cx| u.dismiss(cx));
        r.stack.update(cx, |s, cx| s.landing(cx))
    });
    assert_eq!(landing, None, "dismissed, though still drawn");
}

/// The agent row's copy icon is a named button and a stop: Enter copies the command.
#[gpui::test]
fn the_copy_icon_is_a_named_stop(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx);
    r.agent(cx, codex_guidance());
    let copy = r.node(cx, ids::agent_copy("codex"));
    assert_eq!(
        (copy.role(), copy.label()),
        (
            Some(Role::Button),
            Some("Copy command: npm install -g codex@latest")
        )
    );
    r.focus(cx, &ids::agent_copy("codex"));
    r.press(cx, "enter");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("npm install -g codex@latest"));
}

/// The stack is the "Notices" region while a strip shows.
#[gpui::test]
fn the_stack_is_the_notices_region(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let r = open(cx);
    r.offer(cx);
    let stack = r.node(cx, ids::BANNERS);
    assert_eq!(
        (stack.role(), stack.label()),
        (Some(Role::Region), Some("Notices"))
    );
}

/// The cached stack re-renders when the keyboard moves among its buttons (a focus change
/// refreshes the window), so its focus ring is drawn, and not on frames that change nothing.
#[gpui::test]
fn the_cached_stack_draws_the_ring_when_focus_moves(cx: &mut TestAppContext) {
    let r = open(cx);
    r.offer(cx);
    r.draw(cx);
    r.draw(cx);
    let base = r.renders(cx);
    let notes = cx
        .read(|cx| r.stack.read(cx).stop(ids::UPDATE_NOTES))
        .unwrap();
    cx.update_window(r.handle, |_, w, cx| w.focus(&notes, cx))
        .unwrap();
    r.draw(cx);
    assert!(r.renders(cx) > base, "the focus move re-rendered the stack");
    let focused = r.renders(cx);
    r.draw(cx);
    assert_eq!(r.renders(cx), focused, "an idle frame reuses it");
}

// ── Recovery strip over the real backend ─────────────────────────────────────

impl Rig {
    /// Run the executor until the stack's recovery snapshot satisfies `pred`: the real
    /// backend's recovery runs on its own threads, so this waits on the wall clock too.
    fn until_recovery(&self, cx: &mut TestAppContext, pred: impl Fn(&DaemonRecovery) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            cx.run_until_parked();
            let r = cx.read(|cx| self.stack.read(cx).store.recovery.clone());
            if pred(&r) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "recovery never got there; the strip has {r:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The real backend over a fresh Test home whose sessions run on the fake home server
/// (playing Claude over the Test home's own Claude home), with quick recovery over a memory
/// headroom the test switches, and no session running yet.
struct RealRig {
    backend: Arc<keitora_live::Live>,
    host: Arc<keitora_live::FakeHost>,
    switch: Arc<keitora_live::SwitchHeadroom>,
    tmp: tempfile::TempDir,
}

fn real_rig() -> RealRig {
    use keitora_live::{
        quick_tuning, FakeHost, Home, HostParts, Live, RecordingOpener, SwitchHeadroom,
    };
    use keitora_test_home::{FakeSource, TestHome};
    let tmp = tempfile::TempDir::new().unwrap();
    let world = keitora_surfaces::World {
        sessions: Vec::new(),
        ..keitora_surfaces::World::standard()
    };
    let sb = TestHome::create(&tmp.path().join("sb"), &world).unwrap();
    sb.install_fake_agents(FakeSource::Placeholder).unwrap();
    let projects = sb.user().join(".claude").join("projects");
    let host = Arc::new(FakeHost::with_claude_projects(projects));
    let switch = Arc::new(SwitchHeadroom::default());
    let backend = Arc::new(Live::with_tuned_sessions(
        Home::new(&sb.run_settings().unwrap()).unwrap(),
        Arc::new(RecordingOpener::default()),
        Some(HostParts::of(host.clone())),
        quick_tuning(Arc::clone(&switch)),
    ));
    // The server's start is the session worker's first job.
    futures::executor::block_on(backend.wait_for_sessions()).unwrap();
    RealRig {
        backend,
        host,
        switch,
        tmp,
    }
}

/// A crash of the real backend's server turns the strip on in the phase recovery is in
/// (waiting for memory here, so it holds), the strip's Resume reaches the backend and
/// ends the wait, and the strip goes once recovery reads healthy again.
#[gpui::test]
fn the_recovery_strip_follows_the_real_backend(cx: &mut TestAppContext) {
    use futures::executor::block_on;
    // The backend's own threads wake the stack's event loop.
    cx.executor().allow_parking();
    let real = real_rig();
    let keitora = real.backend.keitora(Arc::new(UpdatesOff::new("0.0.0")));
    let r = open_with(cx, "normal", None, Some(keitora.clone()));
    assert!(!r.exists(cx, ids::RECOVERY_BANNER), "healthy: hidden");

    block_on(keitora.sessions.session_launch("proj-core", "alpha", false)).unwrap();
    real.switch.starve_after(1);
    real.host.crash("test crash");
    r.until_recovery(cx, |s| {
        s.phase == RecoveryPhase::AwaitHeadroom && s.can_resume_now
    });
    let snapshot = block_on(keitora.sessions.daemon_recovery()).unwrap();
    assert_eq!(snapshot.phase, RecoveryPhase::AwaitHeadroom, "it holds");
    assert!(
        r.exists(cx, ids::RECOVERY_BANNER),
        "the crash shows the strip"
    );
    assert_eq!(
        r.text_of(cx, ids::RECOVERY_TEXT),
        snapshot.reason.into_iter().collect::<Vec<_>>()
    );
    assert_eq!(
        r.text_of(cx, ids::RECOVERY_RESUME),
        vec!["Resume now (ignore memory check)".to_string()]
    );

    // Still starved: only the click can end the wait.
    r.click(cx, ids::RECOVERY_RESUME);
    r.until_recovery(cx, |s| s.phase == RecoveryPhase::Healthy);
    assert!(!r.exists(cx, ids::RECOVERY_BANNER), "healthy again: hidden");
    let after = block_on(keitora.sessions.daemon_recovery()).unwrap();
    assert_eq!(
        (after.phase, after.resumed),
        (RecoveryPhase::Healthy, 1),
        "{after:?}"
    );

    // The window (and the stack with it) goes before the backend, and the backend (which
    // quiets itself as it drops) before its Test home.
    let handle = r.handle;
    drop((r, keitora));
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    let RealRig {
        backend,
        host,
        switch,
        tmp,
    } = real;
    let holders = Arc::strong_count(&backend);
    drop((backend, host, switch));
    if holders != 1 {
        // Never delete a Test home a live backend may still read.
        std::mem::forget(tmp);
        panic!("the app still holds the backend ({holders} holders)");
    }
}

// ---- the restart strip ---------------------------------------------------------------

impl Rig {
    /// The server says whether its restart is advised.
    fn advise(&self, cx: &mut TestAppContext, advised: bool) {
        self.mock.set_restart_advised(advised);
        cx.run_until_parked();
    }

    /// What the stack told the shell from now on.
    fn told(
        &self,
        cx: &mut TestAppContext,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<BannerStackEvent>>> {
        let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = told.clone();
        cx.update(|cx| {
            cx.subscribe(&self.stack, move |_, ev: &BannerStackEvent, _| {
                if *ev != BannerStackEvent::Resized {
                    seen.borrow_mut().push(*ev);
                }
            })
            .detach()
        });
        told
    }

    fn restart_shown(&self, cx: &mut TestAppContext) -> bool {
        let shown = cx.read(|cx| self.stack.read(cx).restart_shown());
        assert_eq!(shown, self.exists(cx, ids::RESTART_ADVISED_BANNER));
        shown
    }
}

/// The strip shows its text, Restart and a dismiss while the restart is advised and the
/// server connected, under the recovery strip; it goes with the advice or the server.
#[gpui::test]
fn the_restart_strip_shows_only_while_advised_and_connected(cx: &mut TestAppContext) {
    let r = open(cx);
    assert!(!r.restart_shown(cx), "not advised");
    r.advise(cx, true);
    assert!(r.restart_shown(cx));
    // The agreed copy.
    assert_eq!(
        r.text_of(cx, ids::RESTART_ADVISED_TEXT),
        [
            "The terminal server can restart to apply new settings. Agent sessions resume; \
          other terminal programs end."
        ]
    );
    assert_eq!(r.text_of(cx, ids::RESTART_ADVISED), ["Restart"]);
    assert_eq!(r.text_of(cx, ids::RESTART_ADVISED_DISMISS), ["×"]);
    assert_eq!(
        r.node(cx, ids::RESTART_ADVISED_DISMISS).label(),
        Some("Dismiss")
    );
    assert_eq!(
        r.top(cx, ids::RESTART_ADVISED_BANNER),
        px(0.),
        "alone, on top"
    );
    // Under the recovery strip, above the update banner.
    r.offer(cx);
    r.recover(cx, recovery(RecoveryPhase::Paused, Some("paused"), true));
    let (recovery_top, restart_top, update_top) = (
        r.top(cx, ids::RECOVERY_BANNER),
        r.top(cx, ids::RESTART_ADVISED_BANNER),
        r.top(cx, ids::UPDATE_BANNER),
    );
    assert!(recovery_top < restart_top && restart_top < update_top);
    // The advice goes.
    r.advise(cx, false);
    assert!(!r.restart_shown(cx));
    // A server that stops takes it along, and a stopped server is never told.
    r.advise(cx, true);
    assert!(r.restart_shown(cx));
    futures::executor::block_on(r.mock.keitora().sessions.daemon_shutdown()).unwrap();
    cx.run_until_parked();
    assert!(!r.restart_shown(cx));
    r.advise(cx, true);
    assert!(!r.restart_shown(cx));
}

/// The strip seeds from the daemon status the stack starts with.
#[gpui::test]
fn the_restart_strip_seeds_from_the_daemon_status(cx: &mut TestAppContext) {
    let r = open(cx);
    r.advise(cx, true);
    let links = r.links.clone();
    let keitora = r.mock.keitora();
    let again = cx.new(|cx| BannerStack::new(keitora, links, cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| again.read(cx).restart_shown()));
}

/// While recovery restarts the server or resumes sessions, Restart is disabled with its
/// reason and a click asks nothing; F6 lands on the dismiss instead.
#[gpui::test]
fn its_restart_is_disabled_while_recovery_is_busy(cx: &mut TestAppContext) {
    let r = open(cx);
    r.advise(cx, true);
    let told = r.told(cx);
    for phase in [
        RecoveryPhase::Restarting,
        RecoveryPhase::Reconciling,
        RecoveryPhase::Resuming,
    ] {
        r.recover(cx, recovering(phase));
        assert!(r.restart_shown(cx), "{phase:?}");
        assert_eq!(
            r.node(cx, ids::RESTART_ADVISED).disabled(),
            Some(true),
            "{phase:?}"
        );
        r.click(cx, ids::RESTART_ADVISED);
        assert!(told.borrow().is_empty(), "{phase:?}");
        // Recovery's own strip is on top: F6 lands on its resume, else this dismiss.
        let landing = r.landing(cx);
        let resume = r.exists(cx, ids::RECOVERY_RESUME);
        let want = match resume {
            true => r.stop(cx, ids::RECOVERY_RESUME),
            false => r.stop(cx, ids::RESTART_ADVISED_DISMISS),
        };
        assert_eq!(landing, Some(want), "{phase:?}");
    }
    assert!(r.tooltip_shows(
        cx,
        ids::RESTART_ADVISED,
        "Wait for session recovery to finish"
    ));
    // Idle again: enabled, and F6 lands on it.
    r.recover(cx, DaemonRecovery::healthy());
    assert_ne!(r.node(cx, ids::RESTART_ADVISED).disabled(), Some(true));
    let restart = r.stop(cx, ids::RESTART_ADVISED);
    assert_eq!(r.landing(cx), Some(restart));
    r.click(cx, ids::RESTART_ADVISED);
    assert_eq!(*told.borrow(), [BannerStackEvent::RestartServer]);
}

/// The dismiss hides the strip for the run, whatever the same advice says again; once the
/// advice goes, advice raised again shows it.
#[gpui::test]
fn dismiss_hides_it_for_the_run_and_a_new_false_status_clears_the_dismissal(
    cx: &mut TestAppContext,
) {
    let r = open(cx);
    r.advise(cx, true);
    r.mock.clear_log();
    r.click(cx, ids::RESTART_ADVISED_DISMISS);
    assert!(!r.restart_shown(cx));
    assert!(
        r.actions().is_empty(),
        "a dismissal asks the backend nothing"
    );
    assert_eq!(r.top(cx, ELSEWHERE), px(0.), "the stack is empty again");
    r.advise(cx, true);
    assert!(!r.restart_shown(cx), "still dismissed");
    r.advise(cx, false);
    assert!(!r.restart_shown(cx));
    r.advise(cx, true);
    assert!(r.restart_shown(cx), "new advice shows again");
}

/// Restart asks the shell, which owns the model's one restart path; the stack itself calls
/// nothing.
#[gpui::test]
fn restart_emits_the_stack_event(cx: &mut TestAppContext) {
    let r = open(cx);
    r.advise(cx, true);
    let told = r.told(cx);
    r.mock.clear_log();
    r.click(cx, ids::RESTART_ADVISED);
    assert_eq!(*told.borrow(), [BannerStackEvent::RestartServer]);
    assert!(r.actions().is_empty(), "no backend call from the stack");
    // Enter on its keyboard stop does the same.
    r.focus(cx, ids::RESTART_ADVISED);
    r.press(cx, "enter");
    assert_eq!(
        *told.borrow(),
        [
            BannerStackEvent::RestartServer,
            BannerStackEvent::RestartServer
        ]
    );
    assert!(
        r.restart_shown(cx),
        "it stays until the restarted server says otherwise"
    );
}
