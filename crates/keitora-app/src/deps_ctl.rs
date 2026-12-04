//! The app's dependency state and actions (`DepsProvider.tsx` and the deps parts of
//! `DepsSection.tsx`, `DepsUpgradeDialog.tsx` and `DepsStep.tsx`), owned by the focus shell
//! so it outlives the settings drawer.
//!
//! **One source.** The snapshot and the install progress are the rail's store's (it folds
//! `deps://status` and `deps://progress`); the controller reads them from there and
//! writes what its own calls return back through [`Update::Deps`], never subscribing to
//! the backend's events itself. It follows the store through [`RailEvent::Deps`] and takes
//! the deps line's buttons through [`RailEvent::DepsAction`].
//!
//! **What it does.** The doctor rows (read once the settings section asks, again when the
//! run type, the pin or the floor type changes, until the section goes), an install with its questions (an
//! overwrite choice, then the live-session confirm, through the dialog host when no dialog
//! is open), Re-check, Clear the pin, Browse (the app's [`PathPicker`]), Restart to finish
//! (the rail's own restart), Copy details, and the DepsUpgrade dialog: opened once per
//! backend prompt (`title|body`) and again by an Upgrade button (`forced`).

use std::mem::{discriminant, Discriminant};
use std::rc::Rc;
use std::sync::Arc;

use crate::dialog::copy::RestartCopy;
use crate::settings::deps_copy::{
    asks_overwrite, dialog_model, is_below_floor, overwrite_install, overwrite_question,
    settings_model, upgrade_confirm_copy, CardActionKind, DialogModel, InstallRequest,
    OverwriteChoice, SettingsModel,
};
use gpui_kit::{App, ClipboardItem, Context, Entity, Subscription};
use keitora_surfaces::Settings;
use keitora_surfaces::{
    DepsProgressEvent, DepsRunState, DepsStatus, DepsTier, DoctorRow, FloorState,
};
use keitora_terminal::opener::Opener;

use crate::dialog::confirm::{self, Choice, ConfirmOptions};
use crate::dialog::deps_upgrade::{self, DepsUpgrade};
use crate::dialog::path_picker::PathPicker;
use crate::dialog::{Host, Token};
use crate::focus::links::{LinkOpeners, PaneLinkOpener, Request};
use crate::rail::{RailEvent, RailView};
use crate::store::Update;
use crate::toast::{self, Toast};

/// Copy details' toast.
pub const DETAILS_COPIED: &str = "Details copied";
/// Browse…'s file prompt title.
pub const BROWSE_TITLE: &str = "Choose the herdr program";

/// What the doctor rows were last read for: they go stale when a run ends, the pin
/// changes or the floor moves.
type RowsKey = Option<(
    Discriminant<DepsRunState>,
    Option<String>,
    Discriminant<FloorState>,
)>;

fn rows_key(s: Option<&DepsStatus>) -> RowsKey {
    s.map(|s| {
        (
            discriminant(&s.run),
            s.pinned_bin.clone(),
            discriminant(&s.floor),
        )
    })
}

/// The dialog's identity: one auto-open per backend prompt.
pub fn prompt_key(m: &DialogModel) -> String {
    format!("{}|{}", m.title, m.body)
}

/// The confirm a "Replace existing herdr?" question opens when no dialog is.
fn overwrite_confirm(target: &str) -> ConfirmOptions {
    let q = overwrite_question(target);
    ConfirmOptions::new(q.title, q.body, q.confirm_label).alt(q.alt_label)
}

/// The confirm before an upgrade restarts live sessions.
pub fn live_confirm(live_sessions: usize) -> ConfirmOptions {
    let c = upgrade_confirm_copy(live_sessions);
    ConfirmOptions::restart(RestartCopy {
        title: c.title.to_string(),
        description: c.description,
        confirm_label: c.confirm_label.to_string(),
    })
}

/// A confirm's answer as the overwrite question reads it.
fn overwrite_choice(c: Choice) -> OverwriteChoice {
    match c {
        Choice::Confirm => OverwriteChoice::Replace,
        Choice::Alt => OverwriteChoice::Keep,
        Choice::Cancel => OverwriteChoice::Cancel,
    }
}

pub struct DepsController {
    rail: Entity<RailView>,
    settings: Arc<dyn Settings>,
    /// The window's dialogs; without one nothing that asks first runs.
    host: Option<Host>,
    links: LinkOpeners,
    rows: Vec<DoctorRow>,
    /// Settings sections showing (a reopen may build the next before the last goes): while
    /// any is, the rows follow the snapshot.
    rows_wanted: u32,
    rows_for: RowsKey,
    /// Re-check is running (its button reads `Checking…`).
    checking: bool,
    /// An Upgrade button asked for the dialog (React's `upgradeOpen`).
    forced: bool,
    /// A prompt closed without snoozing (a hard one, or mid-run): not shown again until
    /// an Upgrade button asks.
    hidden: Option<String>,
    /// The prompt last opened on its own.
    auto_key: Option<String>,
    /// The upgrade dialog, open or waiting its turn.
    dialog: Option<(Token, Entity<DepsUpgrade>)>,
    /// What the section and the dialog draw, built once per change (not per render).
    view: View,
    _sub: Subscription,
}

/// What the controller's readers draw: built from the snapshot, the progress, the rows
/// and `forced` whenever one of them changes.
#[derive(Clone, PartialEq)]
struct View {
    settings: Rc<SettingsModel>,
    /// The upgrade dialog's content (`None`: nothing to show).
    dialog: Option<Rc<DialogModel>>,
    /// The herdr an install would replace (the dialog's overwrite question).
    target: Option<String>,
}

impl DepsController {
    pub fn new(
        rail: Entity<RailView>,
        settings: Arc<dyn Settings>,
        host: Option<Host>,
        links: LinkOpeners,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.subscribe(&rail, |c, _, ev: &RailEvent, cx| match ev {
            RailEvent::Deps => c.sync(cx),
            RailEvent::DepsAction(kind) => c.card_action(*kind, cx),
            _ => {}
        });
        let mut c = DepsController {
            rail,
            settings,
            host,
            links,
            rows: Vec::new(),
            rows_wanted: 0,
            rows_for: None,
            checking: false,
            forced: false,
            hidden: None,
            auto_key: None,
            dialog: None,
            view: View {
                settings: Rc::new(settings_model(None, &[], None)),
                dialog: None,
                target: None,
            },
            _sub: sub,
        };
        c.sync(cx);
        c
    }

    // ── Reads ────────────────────────────────────────────────────────────────

    /// The store's snapshot.
    pub fn snapshot<'a>(&self, cx: &'a App) -> Option<&'a DepsStatus> {
        self.rail.read(cx).store().deps()
    }

    /// The store's latest install progress.
    pub fn progress<'a>(&self, cx: &'a App) -> Option<&'a DepsProgressEvent> {
        self.rail.read(cx).store().deps_progress()
    }

    /// The upgrade dialog's content, or `None` when it has nothing to show.
    pub fn dialog_model(&self) -> Option<Rc<DialogModel>> {
        self.view.dialog.clone()
    }

    /// The Dependencies section.
    pub fn settings_model(&self) -> Rc<SettingsModel> {
        self.view.settings.clone()
    }

    /// The herdr an install would replace, if it isn't Keitora's.
    pub fn overwrite_target(&self) -> Option<&str> {
        self.view.target.as_deref()
    }

    /// Build what the readers draw again; true (and observers hear) when it changed.
    fn rebuild(&mut self, cx: &mut Context<Self>) -> bool {
        let (s, p) = (self.snapshot(cx), self.progress(cx));
        let settings = settings_model(s, &self.rows, p);
        let dialog = dialog_model(s, self.forced, p);
        let target = s.and_then(|s| s.overwrite_target.clone());
        let v = &self.view;
        if *v.settings == settings && v.dialog.as_deref() == dialog.as_ref() && v.target == target {
            return false;
        }
        self.view = View {
            settings: Rc::new(settings),
            dialog: dialog.map(Rc::new),
            target,
        };
        cx.notify();
        true
    }

    pub fn checking(&self) -> bool {
        self.checking
    }

    fn dialog_entity(&self) -> Option<&Entity<DepsUpgrade>> {
        let (token, flow) = self.dialog.as_ref()?;
        self.host.as_ref()?.holds(*token).then_some(flow)
    }

    /// The upgrade dialog's flow, while it is up.
    #[cfg(test)]
    pub fn dialog(&self) -> Option<&Entity<DepsUpgrade>> {
        self.dialog_entity()
    }

    // ── Following the store ──────────────────────────────────────────────────

    /// The snapshot or progress changed: reload stale rows, rebuild what the readers draw
    /// (they hear only when it changed), and open or close the dialog.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let below = self.snapshot(cx).is_some_and(|s| is_below_floor(&s.floor));
        // Nothing left to upgrade: an Upgrade button's request lapses.
        if self.forced && !below {
            self.forced = false;
        }
        if self.rows_wanted > 0 && rows_key(self.snapshot(cx)) != self.rows_for {
            self.load_rows(cx);
        }
        self.rebuild(cx);
        let key = self.view.dialog.as_deref().map(prompt_key);
        let open = self.dialog_entity().cloned();
        match (key, open) {
            (None, Some(flow)) => {
                self.dialog = None;
                flow.update(cx, |f, cx| f.close(cx));
            }
            (Some(key), None) => {
                let wanted = self.forced
                    || (self.hidden.as_deref() != Some(key.as_str())
                        && self.auto_key.as_deref() != Some(key.as_str()));
                if wanted {
                    self.auto_key = Some(key);
                    self.open_dialog(cx);
                }
            }
            _ => {}
        }
    }

    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let me = cx.entity();
        self.dialog = Some(deps_upgrade::open(&host, me, cx));
    }

    /// The settings section is showing: read the rows now and whenever they go stale.
    pub fn want_rows(&mut self, cx: &mut Context<Self>) {
        self.rows_wanted += 1;
        self.load_rows(cx);
    }

    /// The settings section went (the drawer closed): the rows stop following.
    pub fn release_rows(&mut self) {
        self.rows_wanted = self.rows_wanted.saturating_sub(1);
    }

    fn load_rows(&mut self, cx: &mut Context<Self>) {
        self.rows_for = rows_key(self.snapshot(cx));
        let rows = self.settings.deps_doctor();
        cx.spawn(async move |this, cx| {
            if let Ok(rows) = rows.await {
                let _ = this.update(cx, |c, cx| {
                    c.rows = rows;
                    c.rebuild(cx);
                });
            }
        })
        .detach();
    }

    /// A snapshot one of the controller's calls returned: into the store, which tells
    /// every reader (and this controller, through `RailEvent::Deps`).
    fn write_back(&self, s: DepsStatus, cx: &mut App) {
        self.rail
            .update(cx, |r, cx| r.apply(vec![Update::Deps(s)], cx));
    }

    // ── Actions ──────────────────────────────────────────────────────────────

    /// The deps line's button.
    pub fn card_action(&mut self, kind: CardActionKind, cx: &mut Context<Self>) {
        match kind {
            CardActionKind::Install => self.install(None, cx),
            CardActionKind::TryDirect => self.install(Some(DepsTier::Direct), cx),
            CardActionKind::Upgrade => self.open_upgrade(cx),
            CardActionKind::RestartToFinish => self.restart_to_finish(cx),
        }
    }

    /// An Upgrade button: the dialog, even for a snoozed or hidden prompt.
    pub fn open_upgrade(&mut self, cx: &mut Context<Self>) {
        self.forced = true;
        self.hidden = None;
        self.sync(cx);
    }

    /// An install started where no dialog is open (the settings row, the deps line): the
    /// overwrite question when it would replace a herdr Keitora didn't install, then the
    /// live-session confirm, each through the dialog host in turn.
    pub fn install(&mut self, tier: Option<DepsTier>, cx: &mut Context<Self>) {
        let (target, live) = self
            .snapshot(cx)
            .map_or((None, 0), |s| (s.overwrite_target.clone(), s.live_sessions));
        let asks = asks_overwrite(target.as_deref(), tier);
        let host = self.host.clone();
        if (asks || live > 0) && host.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let req = match target.filter(|_| asks) {
                Some(target) => {
                    let Some(host) = host.clone() else { return };
                    let ask =
                        cx.update(|cx| confirm::confirm(&host, overwrite_confirm(&target), cx));
                    match overwrite_install(overwrite_choice(ask.await), tier) {
                        Some(req) => req,
                        None => return,
                    }
                }
                None => InstallRequest {
                    tier,
                    confirm_overwrite: false,
                },
            };
            if live > 0 {
                let Some(host) = host else { return };
                let ask = cx.update(|cx| confirm::confirm(&host, live_confirm(live), cx));
                if ask.await != Choice::Confirm {
                    return;
                }
            }
            let _ = this.update(cx, |c, cx| c.start_install(req, cx));
        })
        .detach();
    }

    /// Start an install whose questions are answered; a refusal to start toasts. How the
    /// run goes arrives in the store.
    pub fn start_install(&mut self, req: InstallRequest, cx: &mut Context<Self>) {
        let started = self.settings.deps_install(req.tier, req.confirm_overwrite);
        cx.spawn(async move |_, cx| {
            if let Err(e) = started.await {
                cx.update(|cx| toast::failure(cx, Some("Could not start the install"), &e));
            }
        })
        .detach();
    }

    /// `Re-check`: re-read herdr, then the rows. `quiet` (the dialog's) drops a failure.
    pub fn recheck(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.checking = true;
        cx.notify();
        let checked = self.settings.deps_recheck();
        cx.spawn(async move |this, cx| {
            let result = checked.await;
            let _ = this.update(cx, |c, cx| {
                match result {
                    Ok(s) => c.write_back(s, cx),
                    Err(e) if !quiet => {
                        toast::failure(cx, Some("Re-check failed"), &e);
                    }
                    Err(_) => {}
                }
                c.checking = false;
                if c.rows_wanted > 0 {
                    c.load_rows(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `Clear (use discovery)`: drop the pinned herdr.
    pub fn clear_pin(&mut self, cx: &mut Context<Self>) {
        self.set_herdr_bin(None, "Could not clear the herdr path", cx);
    }

    /// `Browse…`: pick the herdr program and pin it.
    pub fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = PathPicker::file(BROWSE_TITLE, cx);
        cx.spawn(async move |this, cx| {
            let Ok(Some(path)) = picked.await else {
                return;
            };
            let path = path.to_string_lossy().into_owned();
            let _ = this.update(cx, |c, cx| {
                c.set_herdr_bin(Some(path), "Could not use that herdr", cx)
            });
        })
        .detach();
    }

    fn set_herdr_bin(
        &mut self,
        path: Option<String>,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) {
        let set = self.settings.deps_set_herdr_bin(path);
        cx.spawn(async move |this, cx| {
            let result = set.await;
            let _ = this.update(cx, |c, cx| match result {
                Ok(s) => c.write_back(s, cx),
                Err(e) => {
                    toast::failure(cx, Some(prefix), &e);
                }
            });
        })
        .detach();
    }

    /// `Restart to finish`: the rail's one restart path (its confirm when sessions run,
    /// its pending state and its toasts).
    pub fn restart_to_finish(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.rail.update(cx, |r, cx| r.restart_to_finish(cx)) {
            t.detach();
        }
    }

    /// `Copy details`: the backend's report onto the clipboard.
    pub fn copy_details(&mut self, cx: &mut Context<Self>) {
        let details = self.settings.deps_details();
        cx.spawn(async move |_, cx| {
            let result = details.await;
            cx.update(|cx| match result {
                Ok(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    toast::show(cx, Toast::success(DETAILS_COPIED));
                }
                Err(e) => {
                    toast::failure(cx, Some("Could not copy details"), &e);
                }
            });
        })
        .detach();
    }

    /// The manual route's `Install guide`, through the run's link opener.
    pub fn open_guide(&mut self, url: &str, cx: &mut Context<Self>) {
        let opener = PaneLinkOpener::new(&self.links, None);
        match opener.open_url(url) {
            Ok(()) => {
                for req in opener.take() {
                    if let Request::Url(u) = req {
                        cx.open_url(&u);
                    }
                }
            }
            Err(e) => eprintln!("keitora-app: could not open the install guide: {e}"),
        }
    }

    /// The upgrade dialog went away by Later, Hide, Escape or the backdrop (React's
    /// `close`): a soft prompt is snoozed; a hard one, or one closed mid-run, stays hidden
    /// until an Upgrade button asks again.
    pub fn dismissed(&mut self, cx: &mut Context<Self>) {
        let model = self.view.dialog.clone();
        self.forced = false;
        self.dialog = None;
        if let Some(m) = model {
            if m.hard || m.running.is_some() {
                self.hidden = Some(prompt_key(&m));
            } else {
                let snooze = self.settings.deps_snooze_upgrade();
                cx.spawn(async move |_, _| {
                    let _ = snooze.await;
                })
                .detach();
            }
        }
        self.rebuild(cx);
    }
}

/// The deps states the screenshots and tests show (placeholder paths only).
#[cfg(any(test, feature = "screenshot"))]
pub mod fixtures {
    use keitora_surfaces::{
        DepsFailureKind, DepsNextStep, DepsRunState, DepsStatus, FloorState, ManualCommand,
        ManualReason, ManualRoute, UpgradePrompt, UpgradePromptKind, UpgradeRoute,
    };

    /// A herdr older than the floor, as the backend's soft prompt says, with `live`
    /// sessions running.
    pub fn too_old(live: usize) -> DepsStatus {
        DepsStatus {
            herdr_installed: true,
            floor: FloorState::TooOld {
                found: "0.9.2".into(),
            },
            platform: Some("windows-x86_64".into()),
            run: DepsRunState::Idle,
            prompt: Some(UpgradePrompt {
                kind: UpgradePromptKind::TooOld,
                found: "0.9.2".into(),
                hard: false,
            }),
            live_sessions: live,
            route: Some(UpgradeRoute::Direct),
            ..Default::default()
        }
    }

    /// The Dependencies section with everything on it: a herdr below the floor (the
    /// prompt already snoozed), a pinned path, a failed script install that offers the
    /// direct download, and the manual commands.
    pub fn section() -> DepsStatus {
        DepsStatus {
            prompt: None,
            pinned_bin: Some("C:/Users/x/.keitora/herdr/0.9.2/herdr.exe".into()),
            run: DepsRunState::Failed {
                run_id: 3,
                kind: DepsFailureKind::Network,
                message: "error sending request for url (https://example.com/herdr.tar.gz)".into(),
                next: DepsNextStep::TryDirect,
            },
            manual: ManualRoute {
                reason: Some(ManualReason::Offline),
                commands: vec![ManualCommand {
                    shell: "PowerShell".into(),
                    command: "irm https://example.com/herdr/install.ps1 | iex".into(),
                }],
                link: "https://example.com/herdr/install".into(),
            },
            ..too_old(0)
        }
    }
}
