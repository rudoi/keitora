//! The drawer's form: the `get_settings` snapshot and everything the Project, User and
//! provider sections edit (`SettingsDrawer.tsx`'s form state), with their saves.
//!
//! - **Seeding.** The open reads the snapshot and seeds both sections. A save re-reads and
//!   re-seeds only its own section, so unsaved edits in the other survive.
//! - **Project switch while open.** The form remembers the active project it seeded the
//!   Project section from. On `ProjectChanged` (or a registry change) it re-reads the
//!   snapshot; when the active project changed it re-seeds the Project section and, if that
//!   section had edits, says they were discarded (React would silently save them to the new
//!   project).
//! - **Saves run detached** and toast through the toast host, so closing the drawer
//!   mid-save is fine: only the re-seed needs the form.
//! - **Errors are per section.** A failed read leaves the form unseeded (the drawer shows
//!   the error in place of Project, User and the providers).
//! - **One restart path.** The restart prompt's `Restart daemon` is the rail's own restart.
//! - **The restart prompt** shows while any provider's persisted autonomy differs from what
//!   the running sessions use: the values at the drawer's open, or at the last restart from
//!   here. A re-seed never hides it; Restart, Later or a fresh open do. An autonomy click
//!   while that provider's set is in flight is ignored.

pub mod rules;

use std::rc::Rc;
use std::sync::Arc;

use crate::settings::form::rules::{
    build_diff_base, build_provider_saves, diff_base_seed, nz, pos_int, seed_project_forms,
    seed_user_forms, DiffBaseKind, ProviderForm, ProviderForms, POS_INT_TOAST,
};
use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::IndexPath;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncWindowContext, Context, Entity, SharedString, Subscription, Task, WeakEntity, Window,
};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::settings::{ProjectSettingsSave, SettingsSnapshot, UserSettingsSave};
use keitora_surfaces::{BackendError, BackendFuture, Event, Keitora};
use keitora_surfaces::{CliKind, CLI_KINDS};

use super::dispatch::DispatchEditor;
use super::Load;
use crate::dialog::{self, worktree_picker};
use crate::rail::RailView;
use crate::toast::{self, Toast};

pub const PROJECT_SAVED: &str = "Project settings saved.";
pub const USER_SAVED: &str = "User settings saved.";
pub const COMMITTED: &str = "Settings committed to keitora.toml.";
pub const RESTARTING: &str = "Restarting herdr — sessions will resume";
/// The active project changed under the drawer while the Project section had edits.
pub const PROJECT_EDITS_DISCARDED: &str = "Project changed — unsaved project edits were discarded.";

pub type KindSelect = SelectState<SearchableVec<&'static str>>;
pub type ProjectSelect = SelectState<SearchableVec<SharedString>>;

/// Which form section a read re-seeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// The open: both.
    Both,
    Project,
    User,
    /// A backend change: the Project section only when the active project changed.
    IfProjectChanged,
    /// Only the snapshot (the read-only lines and the registry), no section.
    Snapshot,
}

/// The Project section's fields.
pub struct ProjectFields {
    pub worktrees_dir: Entity<InputState>,
    pub archive_days: Entity<InputState>,
    pub log_days: Entity<InputState>,
    pub diff_kind: Entity<KindSelect>,
    pub diff_text: Entity<InputState>,
    pub saving: bool,
    pub committing: bool,
}

/// The User section's fields.
pub struct UserFields {
    pub default_cli: CliKind,
    pub saving: bool,
    /// The registered project whose Remove asks Confirm / Cancel.
    pub confirm_remove: Option<String>,
    pub active: Entity<ProjectSelect>,
}

/// One provider's fields.
pub struct ProviderFields {
    pub user_path: Entity<InputState>,
    pub proj_path: Entity<InputState>,
    pub steps: Entity<DispatchEditor>,
    pub autonomy: bool,
    /// Its autonomy set is in flight: clicks wait for it.
    pub setting_autonomy: bool,
}

/// What the Project section holds, to tell an edit from the seed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectValues {
    dir: String,
    archive: String,
    log: String,
    kind: DiffBaseKind,
    text: String,
    paths: ByCli<String>,
    steps: ByCli<Vec<String>>,
}

pub struct SettingsForm {
    keitora: Keitora,
    rail: WeakEntity<RailView>,
    load: Load,
    /// The snapshot's worktrees as the Project section lists them (`—` for none).
    worktrees_line: SharedString,
    /// The active project the Project section was seeded from.
    seeded_key: Option<String>,
    project_seed: Option<ProjectValues>,
    pub project: ProjectFields,
    pub user: UserFields,
    pub providers: ByCli<ProviderFields>,
    /// The shared restart prompt: an autonomy toggle persisted a value other than the
    /// running sessions use.
    pub restart_prompt: bool,
    /// Every provider's autonomy as the running sessions have it: the first seed's, then
    /// the values at each restart from here. Re-seeds leave it.
    autonomy_baseline: Option<ByCli<bool>>,
    _subs: Vec<Subscription>,
    _events: Task<()>,
}

fn text_input(placeholder: &'static str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

fn set_value(input: &Entity<InputState>, v: &str, window: &mut Window, cx: &mut App) {
    if value(input, cx) != v {
        input.update(cx, |s, cx| s.set_value(v.to_string(), window, cx));
    }
}

impl SettingsForm {
    /// The empty form, reading the settings at once (both sections seed when it lands).
    pub fn new(
        rail: &Entity<RailView>,
        keitora: Keitora,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kinds = SearchableVec::new(
            DiffBaseKind::ALL
                .iter()
                .map(|k| k.label())
                .collect::<Vec<_>>(),
        );
        let diff_kind = cx.new(|cx| KindSelect::new(kinds, Some(IndexPath::new(0)), window, cx));
        let project = ProjectFields {
            worktrees_dir: text_input("~/.keitora/<project> (default)", window, cx),
            archive_days: text_input("", window, cx),
            log_days: text_input("", window, cx),
            diff_kind,
            diff_text: text_input("", window, cx),
            saving: false,
            committing: false,
        };
        let active =
            cx.new(|cx| ProjectSelect::new(SearchableVec::new(Vec::new()), None, window, cx));
        let providers = ByCli::from_fn(|cli| ProviderFields {
            user_path: text_input("(auto-discovered when empty)", window, cx),
            proj_path: text_input("(uses the user default when empty)", window, cx),
            steps: cx.new(|cx| DispatchEditor::new(cli, &[], window, cx)),
            autonomy: false,
            setting_autonomy: false,
        });
        let subs = vec![
            // The directory's warning and the base's text field follow these.
            cx.subscribe(&project.worktrees_dir, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &project.diff_kind,
                window,
                |f, _, ev: &SelectEvent<_>, window, cx| {
                    let SelectEvent::Confirm(Some(_)) = ev else {
                        return;
                    };
                    let kind = f.diff_kind(cx);
                    if let Some(p) = kind.placeholder() {
                        f.project
                            .diff_text
                            .update(cx, |s, cx| s.set_placeholder(p, window, cx));
                    }
                    cx.notify();
                },
            ),
            cx.subscribe(
                &active,
                |f, _, ev: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    if let SelectEvent::Confirm(Some(name)) = ev {
                        f.switch_active(name.as_ref(), cx);
                    }
                },
            ),
        ];
        // A registry or active-project change refreshes the snapshot.
        let mut events = keitora.subscribe();
        let pump = cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = events.next().await {
                if !matches!(
                    ev,
                    Event::ProjectChanged(_) | Event::ProjectsReordered(_) | Event::ProjectsChanged
                ) {
                    continue;
                }
                let alive = this.update_in(cx, |f, window, cx| {
                    f.refresh(Seed::IfProjectChanged, window, cx)
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        let mut form = SettingsForm {
            keitora,
            rail: rail.downgrade(),
            load: Load::Loading,
            worktrees_line: SharedString::default(),
            seeded_key: None,
            project_seed: None,
            project,
            user: UserFields {
                default_cli: CliKind::Claude,
                saving: false,
                confirm_remove: None,
                active,
            },
            providers,
            restart_prompt: false,
            autonomy_baseline: None,
            _subs: subs,
            _events: pump,
        };
        form.refresh(Seed::Both, window, cx);
        form
    }

    pub fn load(&self) -> &Load {
        &self.load
    }

    /// The snapshot, once read.
    pub fn snapshot(&self) -> Option<&SettingsSnapshot> {
        match &self.load {
            Load::Loaded(s) => Some(s),
            _ => None,
        }
    }

    /// The active project the Project section was seeded from.
    #[cfg(test)]
    pub fn seeded_key(&self) -> Option<&str> {
        self.seeded_key.as_deref()
    }

    /// The diff base kind the select shows.
    pub fn diff_kind(&self, cx: &App) -> DiffBaseKind {
        let label = self.project.diff_kind.read(cx).selected_value().copied();
        DiffBaseKind::ALL
            .into_iter()
            .find(|k| Some(k.label()) == label)
            .unwrap_or(DiffBaseKind::Auto)
    }

    /// The snapshot's worktrees, comma-separated (`—` for none).
    pub fn worktrees_line(&self) -> &SharedString {
        &self.worktrees_line
    }

    /// The worktrees directory differs from the saved one (the warning shows).
    pub fn dir_changed(&self, cx: &App) -> bool {
        self.snapshot().is_some_and(|s| {
            let dir = self.project.worktrees_dir.read(cx).value();
            let dir = dir.trim();
            (!dir.is_empty()).then_some(dir) != s.project.worktrees_dir.as_deref()
        })
    }

    /// Every provider's form as edited.
    pub fn forms(&self, cx: &App) -> ProviderForms {
        ByCli::from_fn(|c| {
            let p = self.providers.get(c);
            ProviderForm {
                user_path: value(&p.user_path, cx),
                proj_path: value(&p.proj_path, cx),
                steps: p.steps.read(cx).steps(),
                autonomy: p.autonomy,
            }
        })
    }

    fn project_values(&self, cx: &App) -> ProjectValues {
        let forms = self.forms(cx);
        ProjectValues {
            dir: value(&self.project.worktrees_dir, cx),
            archive: value(&self.project.archive_days, cx),
            log: value(&self.project.log_days, cx),
            kind: self.diff_kind(cx),
            text: value(&self.project.diff_text, cx),
            paths: ByCli::from_fn(|c| forms.get(c).proj_path.clone()),
            steps: ByCli::from_fn(|c| forms.get(c).steps.clone()),
        }
    }

    /// The Project section differs from what it was seeded with.
    pub fn project_edited(&self, cx: &App) -> bool {
        self.project_seed
            .as_ref()
            .is_some_and(|seed| *seed != self.project_values(cx))
    }

    /// Read the settings again and re-seed `which`.
    pub fn refresh(&mut self, which: Seed, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.keitora.settings.get_settings();
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |f, window, cx| f.read_landed(read, which, window, cx));
        })
        .detach();
    }

    fn read_landed(
        &mut self,
        read: Result<SettingsSnapshot, BackendError>,
        which: Seed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snap = match read {
            Ok(s) => s,
            Err(e) => {
                if self.snapshot().is_some() {
                    // The form stays; the failed refresh says why.
                    toast::failure(cx, None, &e);
                } else {
                    self.load = Load::Failed(e.to_string());
                }
                cx.notify();
                return;
            }
        };
        let (project, user) = match which {
            Seed::Both => (true, true),
            Seed::Project => (true, false),
            Seed::User => (false, true),
            Seed::Snapshot => (false, false),
            Seed::IfProjectChanged => {
                let changed = self.seeded_key.is_some() && snap.user.active != self.seeded_key;
                if changed && self.project_edited(cx) {
                    toast::show(cx, Toast::info(PROJECT_EDITS_DISCARDED));
                }
                (changed, false)
            }
        };
        // A form never seeded (its first read failed) seeds both at its first good read.
        let unseeded = self.project_seed.is_none();
        let (project, user) = (project || unseeded, user || unseeded);
        self.sync_active(&snap, window, cx);
        if project {
            self.seed_project(&snap, window, cx);
        }
        if user {
            self.seed_user(&snap, window, cx);
        }
        self.worktrees_line = if snap.project.worktrees.is_empty() {
            "—".into()
        } else {
            snap.project.worktrees.join(", ").into()
        };
        self.load = Load::Loaded(Box::new(snap));
        cx.notify();
    }

    fn seed_project(&mut self, s: &SettingsSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        let p = &self.project;
        set_value(
            &p.worktrees_dir,
            s.project.worktrees_dir.as_deref().unwrap_or(""),
            window,
            cx,
        );
        set_value(
            &p.archive_days,
            &s.project.archive_days.to_string(),
            window,
            cx,
        );
        set_value(
            &p.log_days,
            &s.project.log_retention_days.to_string(),
            window,
            cx,
        );
        let (kind, text) = diff_base_seed(s.project.diff_base.as_ref());
        let index = DiffBaseKind::ALL
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(0);
        p.diff_kind.update(cx, |sel, cx| {
            sel.set_selected_index(Some(IndexPath::new(index)), window, cx)
        });
        let placeholder = kind.placeholder().unwrap_or("");
        p.diff_text
            .update(cx, |i, cx| i.set_placeholder(placeholder, window, cx));
        set_value(&p.diff_text, &text, window, cx);
        let seeded = seed_project_forms(&self.forms(cx), s);
        for cli in CLI_KINDS {
            let (seed, f) = (seeded.get(cli), self.providers.get(cli));
            set_value(&f.proj_path, &seed.proj_path, window, cx);
            f.steps
                .update(cx, |e, cx| e.reseed(&seed.steps, window, cx));
        }
        self.seeded_key = s.user.active.clone();
        self.project_seed = Some(self.project_values(cx));
    }

    fn seed_user(&mut self, s: &SettingsSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        let seeded = seed_user_forms(&self.forms(cx), s);
        for cli in CLI_KINDS {
            let (seed, f) = (seeded.get(cli), self.providers.get_mut(cli));
            f.autonomy = seed.autonomy;
            let input = f.user_path.clone();
            set_value(&input, &seed.user_path, window, cx);
        }
        self.user.default_cli = s.user.default_cli;
        self.user.confirm_remove = None;
        // The first seed is what the running sessions use; a re-seed keeps the prompt.
        if self.autonomy_baseline.is_none() {
            self.autonomy_baseline = Some(self.autonomy());
        }
    }

    /// Every provider's autonomy as persisted.
    fn autonomy(&self) -> ByCli<bool> {
        ByCli::from_fn(|c| self.providers.get(c).autonomy)
    }

    /// Any provider's persisted autonomy differs from what the sessions use.
    fn autonomy_differs(&self) -> bool {
        self.autonomy_baseline.as_ref().is_some_and(|base| {
            CLI_KINDS
                .into_iter()
                .any(|c| base.get(c) != self.autonomy().get(c))
        })
    }

    /// The Active project select follows the registry: its projects, the active one
    /// selected (none, under the `(none)` placeholder, when the active isn't listed).
    fn sync_active(&mut self, s: &SettingsSnapshot, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<SharedString> = s
            .user
            .projects
            .iter()
            .map(|p| SharedString::from(p.name.clone()))
            .collect();
        let index = s
            .user
            .active
            .as_deref()
            .and_then(|a| names.iter().position(|n| n.as_ref() == a));
        self.user.active.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(names), window, cx);
            sel.set_selected_index(index.map(IndexPath::new), window, cx);
        });
    }

    // ── Actions ──────────────────────────────────────────────────────────────

    /// `Save project`: the whole-number check, then the save; a saved project re-seeds
    /// its section.
    pub fn save_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.saving || self.snapshot().is_none() {
            return;
        }
        let archive = pos_int(&value(&self.project.archive_days, cx));
        let log = pos_int(&value(&self.project.log_days, cx));
        let (Some(archive_days), Some(log_retention_days)) = (archive, log) else {
            toast::show(cx, Toast::error(POS_INT_TOAST));
            return;
        };
        let save = ProjectSettingsSave {
            archive_days,
            log_retention_days,
            worktrees_dir: nz(&value(&self.project.worktrees_dir, cx)),
            providers: build_provider_saves(&self.forms(cx)).project,
            diff_base: Some(build_diff_base(
                self.diff_kind(cx),
                &value(&self.project.diff_text, cx),
            )),
        };
        self.project.saving = true;
        cx.notify();
        let saved = self.keitora.settings.save_project_settings(save);
        self.run(
            saved,
            PROJECT_SAVED,
            Seed::Project,
            Busy::Project,
            window,
            cx,
        );
    }

    /// `Save user`: every provider's user path and the default CLI.
    pub fn save_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.user.saving || self.snapshot().is_none() {
            return;
        }
        let save = UserSettingsSave {
            providers: build_provider_saves(&self.forms(cx)).user,
            default_cli: self.user.default_cli,
        };
        self.user.saving = true;
        cx.notify();
        let saved = self.keitora.settings.save_user_settings(save);
        self.run(saved, USER_SAVED, Seed::User, Busy::User, window, cx);
    }

    /// `Commit to project file` / `Update project file`.
    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project.committing || self.snapshot().is_none() {
            return;
        }
        self.project.committing = true;
        cx.notify();
        let done = self.keitora.settings.commit_settings_to_project();
        self.run(done, COMMITTED, Seed::Project, Busy::Commit, window, cx);
    }

    /// A save in the background: its toast, then (while the form lives) the busy flag
    /// off and `seed` re-read.
    fn run(
        &mut self,
        call: BackendFuture<()>,
        saved: &'static str,
        seed: Seed,
        busy: Busy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
            let result = call.await;
            let ok = result.is_ok();
            let _ = cx.update(|_, cx| match &result {
                Ok(()) => {
                    toast::show(cx, Toast::success(saved));
                }
                Err(e) => {
                    toast::failure(cx, None, e);
                }
            });
            let _ = this.update_in(cx, |f, window, cx| {
                match busy {
                    Busy::Project => f.project.saving = false,
                    Busy::Commit => f.project.committing = false,
                    Busy::User => f.user.saving = false,
                }
                if ok {
                    f.refresh(seed, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A default CLI button (a disabled one never calls this).
    pub fn set_default_cli(&mut self, cli: CliKind, cx: &mut Context<Self>) {
        if self.user.default_cli != cli {
            self.user.default_cli = cli;
            cx.notify();
        }
    }

    /// A provider's autonomy toggle: persisted at once (a click while its set is in
    /// flight is ignored); the restart prompt shows while any provider's persisted value
    /// differs from what the sessions use.
    pub fn toggle_autonomy(&mut self, cli: CliKind, cx: &mut Context<Self>) {
        if self.snapshot().is_none() || self.providers.get(cli).setting_autonomy {
            return;
        }
        let next = !self.providers.get(cli).autonomy;
        self.providers.get_mut(cli).setting_autonomy = true;
        let set = self.keitora.settings.set_skip_permissions(cli, next);
        cx.spawn(async move |this, cx| {
            let ok = match set.await {
                Ok(()) => true,
                Err(e) => {
                    cx.update(|cx| {
                        toast::failure(cx, None, &e);
                    });
                    false
                }
            };
            let _ = this.update(cx, |f, cx| {
                f.providers.get_mut(cli).setting_autonomy = false;
                if ok {
                    f.providers.get_mut(cli).autonomy = next;
                    f.restart_prompt = f.autonomy_differs();
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The restart prompt's `Restart daemon`: the rail's restart (its pending state and
    /// the dock's "Restarting…"); the prompt clears once the restart went through, so a
    /// failed one can be retried from here.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self
            .rail
            .upgrade()
            .and_then(|rail| rail.update(cx, |r, cx| r.restart_now(cx)))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if task.await {
                cx.update(|cx| {
                    toast::show(cx, Toast::success(RESTARTING));
                });
                let _ = this.update(cx, |f, cx| {
                    // The restarted sessions run with what is persisted now.
                    f.autonomy_baseline = Some(f.autonomy());
                    f.restart_prompt = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The restart prompt's `Later`.
    pub fn dismiss_restart(&mut self, cx: &mut Context<Self>) {
        self.restart_prompt = false;
        cx.notify();
    }

    /// A registered project's `Remove` asks Confirm / Cancel in place (`None`: Cancel).
    pub fn ask_remove(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.user.confirm_remove = name;
        cx.notify();
    }

    /// `Confirm`: remove the project from the registry, then re-read both sections.
    pub fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let removed = self.keitora.projects.remove_project(&name);
        cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
            let result = removed.await;
            let ok = result.is_ok();
            let _ = cx.update(|_, cx| match &result {
                Ok(()) => {
                    toast::show(
                        cx,
                        Toast::success(format!("Removed {name} from the registry.")),
                    );
                }
                Err(e) => {
                    toast::failure(cx, None, e);
                }
            });
            let _ = this.update_in(cx, |f, window, cx| {
                f.user.confirm_remove = None;
                if ok {
                    f.refresh(Seed::Both, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Active project select: switch through the rail (the backend's `ProjectChanged`
    /// re-seeds the Project section).
    fn switch_active(&mut self, name: &str, cx: &mut Context<Self>) {
        let current = self.snapshot().and_then(|s| s.user.active.as_deref());
        if name.is_empty() || current == Some(name) {
            return;
        }
        if let Some(rail) = self.rail.upgrade() {
            rail.update(cx, |r, cx| r.switch_project_quietly(name, cx));
        }
    }

    /// `Re-discover worktrees`: the worktree picker over the drawer; once it is done the
    /// snapshot is read again, so the Worktrees line follows (the fields keep their edits).
    pub fn rediscover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.snapshot() else {
            return;
        };
        let (key, root) = (s.project.name.clone(), s.project.root.clone());
        let host = dialog::Host::for_window(window, cx);
        let this = cx.weak_entity();
        let handle = window.window_handle();
        let done: worktree_picker::OnDone = Rc::new(move |cx| {
            let this = this.clone();
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |f, cx| f.refresh(Seed::Snapshot, window, cx));
            });
        });
        let projects = Arc::clone(&self.keitora.projects);
        worktree_picker::open(&host, projects, key, root, done, cx);
    }

    /// `Add project…`: the rail's add-project flow (the registry change refreshes the
    /// list).
    pub fn add_project(&mut self, cx: &mut Context<Self>) {
        if let Some(rail) = self.rail.upgrade() {
            rail.update(cx, |r, cx| r.add_project(cx));
        }
    }
}

/// Which busy flag a background save clears.
#[derive(Clone, Copy)]
enum Busy {
    Project,
    Commit,
    User,
}
