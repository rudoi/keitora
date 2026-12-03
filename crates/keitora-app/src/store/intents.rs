//! The rail's intent fold: `begin` sets the pending state before a call and says whether
//! it runs; `settle` folds the call's result into the store and returns the notices, the
//! follow-up intents and the pane overlay work for the view. Events keep their own fold
//! (`route_event` and `apply_all`).

use keitora_surfaces::keys::transfer_key;
use keitora_surfaces::CliKind;

use super::{Changes, RailStore, Update};
use crate::dialog::copy::SessionKill;
use crate::intent::Notice;
use crate::rail::drive_badge::{drive_action_toast, DriveMenuItem};
use crate::rail::expand::forget;
use crate::rail::order::Submit;
use crate::rail_controller::{Done, RailIntent, Settled};
use crate::toast::Toast;

/// Whether an intent runs, and what beginning it changed.
#[derive(Debug, Default, PartialEq)]
pub struct Begun {
    pub changes: Changes,
    /// False: the intent was refused or coalesced; do not call.
    pub run: bool,
    /// Pane overlay store work to do before the call.
    pub launch: Option<LaunchEffect>,
}

/// What a settled intent changed and asks the view to do.
#[derive(Debug, Default, PartialEq)]
pub struct Folded {
    pub changes: Changes,
    pub notices: Vec<Notice>,
    /// Intents to dispatch next (a refused start fresh asks for a fresh restart; a save that
    /// waited runs once the one before it settles).
    pub follow: Vec<RailIntent>,
    /// Pane overlay store work.
    pub launch: Option<LaunchEffect>,
    /// A restart's outcome: whether it went through.
    pub restarted: Option<bool>,
}

/// What the pane overlay store hears about a session launch.
#[derive(Clone, Debug, PartialEq)]
pub enum LaunchEffect {
    /// A launch, restart or terminate started: forget the last failed launch.
    Clear { key: String },
    /// A launch or restart failed: its pane shows why.
    Failed {
        key: String,
        cli: CliKind,
        message: String,
        fresh: bool,
    },
}

impl RailStore {
    /// Start `intent`: set what is pending while it runs, or refuse it.
    pub fn begin(&mut self, intent: &RailIntent) -> Begun {
        let run = Begun {
            run: true,
            ..Begun::default()
        };
        match intent {
            RailIntent::SaveOrder { waited: true, .. } => run,
            RailIntent::SaveOrder { order, .. } => match self.reorder.submit(order.clone()) {
                Submit::RunNow(..) => run,
                Submit::Queued { .. } => Begun::default(),
            },
            RailIntent::SessionRun {
                resolved, worktree, ..
            }
            | RailIntent::Launch {
                resolved, worktree, ..
            } => Begun {
                launch: Some(LaunchEffect::Clear {
                    key: transfer_key(resolved, worktree),
                }),
                ..run
            },
            RailIntent::RestartDaemon { .. } => {
                // A restart that can no longer help (one is under way) is dropped.
                if !self.dock().can_restart {
                    self.ui.restart_pending = false;
                    return Begun::default();
                }
                Begun {
                    changes: self.set_restart_requesting(true),
                    ..run
                }
            }
            _ => run,
        }
    }

    /// Fold a settled intent's result.
    pub fn settle(&mut self, settled: Settled) -> Folded {
        let Settled { intent, done } = settled;
        let mut f = Folded::default();
        match intent {
            RailIntent::SwitchProject { key, quiet } => match done.error() {
                None if !quiet => f.notices.push(Notice::Toast(Toast::info(
                    crate::rail::titles::switched_to(&key),
                ))),
                None => {}
                Some(e) => {
                    self.drop_pending(&key);
                    f.notices.push(Notice::failure(None, e));
                }
            },
            RailIntent::SaveOrder { order, .. } => {
                if let Some(e) = done.error() {
                    // The order save toasts the error with its kind.
                    let message = e.to_string();
                    f.notices.push(Notice::Toast(Toast::error(message.clone())));
                    self.reorder_error = Some(message);
                    f.changes = self.rollback_order(&order);
                }
                // The waiting order is already the queue's next run.
                if let Some((_, next)) = self.reorder.finish() {
                    f.follow.push(RailIntent::SaveOrder {
                        order: next,
                        waited: true,
                    });
                }
            }
            RailIntent::SessionRun {
                kind,
                resolved,
                worktree,
            } => {
                if let Some(e) = done.error() {
                    if kind == SessionKill::Terminate {
                        let prefix = format!("Could not terminate {worktree}");
                        f.notices.push(Notice::failure(Some(&prefix), e));
                    } else {
                        f.notices.push(Notice::failure(None, e));
                        let fresh = kind == SessionKill::Fresh;
                        f.launch = self.launch_failed(&resolved, &worktree, e.message(), fresh);
                    }
                }
            }
            RailIntent::Launch {
                resolved,
                worktree,
                fresh,
            } => {
                if let Some(e) = done.error() {
                    f.notices.push(Notice::failure(None, e));
                    f.launch = self.launch_failed(&resolved, &worktree, e.message(), fresh);
                }
            }
            RailIntent::StartFresh { resolved, worktree } => {
                if done != Done::Fresh(Ok(true)) {
                    f.follow.push(RailIntent::SessionRun {
                        kind: SessionKill::Fresh,
                        resolved,
                        worktree,
                    });
                }
            }
            RailIntent::RecoveryFocus { worktree, .. } => {
                if let Some(e) = done.error() {
                    let prefix = format!("Could not resume {worktree}");
                    f.notices.push(Notice::failure(Some(&prefix), e));
                }
            }
            RailIntent::Drive {
                item,
                driven,
                driver,
                ..
            } => match done {
                // Nothing was taken: a note, not a confirmation.
                Done::Count(Ok(0)) if item == DriveMenuItem::TakeOver => f.notices.push(
                    Notice::Toast(Toast::info(drive_action_toast(item, &driven, &driver, 0))),
                ),
                Done::Count(Ok(n)) => {
                    f.notices
                        .push(Notice::Toast(Toast::success(drive_action_toast(
                            item, &driven, &driver, n,
                        ))))
                }
                other => f
                    .notices
                    .extend(other.error().map(|e| Notice::failure(None, e))),
            },
            RailIntent::RemoveProject { key } => match done.error() {
                None => {
                    f.changes = self.update_expanded(|s| forget(s, &key).into_owned());
                    f.notices.push(Notice::Toast(Toast::success(format!(
                        "Removed {key} from the registry."
                    ))));
                }
                Some(e) => f.notices.push(Notice::failure(None, e)),
            },
            RailIntent::TransferPreview { .. }
            | RailIntent::TransferDirect { .. }
            | RailIntent::RevealProject { .. }
            | RailIntent::OpenLane { .. } => {
                f.notices
                    .extend(done.error().map(|e| Notice::failure(None, e)));
            }
            RailIntent::RestartDaemon { finish } => {
                match &done {
                    Done::Deps(Ok(deps)) => {
                        f.changes = self.apply_all([Update::Deps((**deps).clone())]);
                    }
                    other => {
                        if let Some(e) = other.error() {
                            let prefix = if finish {
                                "Could not restart herdr"
                            } else {
                                "Could not restart daemon"
                            };
                            f.notices.push(Notice::failure(Some(prefix), e));
                        }
                    }
                }
                self.ui.restart_pending = false;
                f.changes.merge(self.set_restart_requesting(false));
                f.restarted = Some(done.error().is_none());
            }
        }
        f
    }

    /// A launch of `worktree` failed: what its pane shows, when its lane is still there.
    fn launch_failed(
        &self,
        resolved: &str,
        worktree: &str,
        message: &str,
        fresh: bool,
    ) -> Option<LaunchEffect> {
        let key = self.key_for_resolved(resolved)?;
        let cli = self.lane(&key, worktree)?.cli;
        Some(LaunchEffect::Failed {
            key: transfer_key(resolved, worktree),
            cli,
            message: message.to_string(),
            fresh,
        })
    }

    /// Ask for a restart: false when none can start (nothing to restart, or one is already
    /// being asked about or run). Otherwise it is pending until it settles or is declined.
    pub fn ask_restart(&mut self) -> bool {
        if !self.dock().can_restart || self.ui.restart_pending {
            return false;
        }
        self.ui.restart_pending = true;
        true
    }

    /// The restart's confirm was declined.
    pub fn drop_restart(&mut self) {
        self.ui.restart_pending = false;
    }

    /// The last failed order save's message.
    #[cfg(test)]
    pub fn reorder_error(&self) -> Option<&str> {
        self.reorder_error.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::executor::block_on;
    use keitora_demo::{Action, ActionKind, Demo};
    use keitora_surfaces::clock::FixedClock;
    use keitora_surfaces::ManualTimer;

    use super::*;
    use crate::rail_controller::RailController;
    use crate::store::{initial_reads, load_all};
    use crate::toast::ToastKind;

    fn rig() -> (Demo, RailController, RailStore) {
        let m = Demo::named("normal", Arc::new(ManualTimer::new())).expect("scenario");
        let mut store = RailStore::new(Arc::new(FixedClock::new(m.now_ms())), m.user_home());
        store.apply_all(block_on(load_all(&m.keitora(), initial_reads())));
        m.clear_log();
        let ctl = RailController::new(m.keitora());
        (m, ctl, store)
    }

    fn keys(store: &RailStore) -> Vec<String> {
        store.keys().map(str::to_string).collect()
    }

    fn v(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    fn saves(m: &Demo) -> Vec<Vec<String>> {
        m.action_log()
            .into_iter()
            .filter_map(|l| match l.action {
                Action::ReorderProjects { order } => Some(order),
                _ => None,
            })
            .collect()
    }

    fn save(order: &[String]) -> RailIntent {
        RailIntent::SaveOrder {
            order: order.to_vec(),
            waited: false,
        }
    }

    /// Drop group `key` at slot `slot`, as a pointer drop leaves it.
    fn pointer_drop(store: &mut RailStore, key: &str, slot: usize) -> Vec<String> {
        store.begin_drag(key, 0.0);
        store.ui.drag.as_mut().unwrap().slot = slot;
        store.drop_drag().0.expect("a new order")
    }

    /// Drop group `key` `steps` slots further down, from the keyboard.
    fn keyboard_drop(store: &mut RailStore, key: &str, steps: usize) -> Vec<String> {
        store.begin_keyboard_drag(key);
        for _ in 0..steps {
            store.step_keyboard_drag(1);
        }
        store.drop_drag().0.expect("a new order")
    }

    /// Save as the view does: begin, then the call and its fold.
    fn run_save(m: &RailController, store: &mut RailStore, intent: RailIntent) -> Folded {
        assert!(store.begin(&intent).run);
        store.settle(block_on(m.run(intent)))
    }

    #[test]
    fn a_failed_order_save_restores_the_backends_order_and_reports_the_error() {
        let (m, ctl, mut store) = rig();
        let before = keys(&store);
        let order = pointer_drop(&mut store, "other-proj", 0);
        assert_eq!(keys(&store), order, "the drop shows at once");
        m.fail_next(ActionKind::ReorderProjects);
        let f = run_save(&ctl, &mut store, save(&order));
        assert_eq!(saves(&m), [order]);
        assert_eq!(keys(&store), before, "rolled back to the backend's order");
        assert_eq!(store.order_override(), None);
        assert!(f.changes.list_changed);
        let err = store.reorder_error().expect("the error is kept");
        assert!(err.contains("injected failure"), "{err}");
        let [n] = f.notices.as_slice() else {
            panic!("one notice: {:?}", f.notices)
        };
        let t = n.toast();
        assert_eq!((t.kind, t.body.as_str()), (ToastKind::Error, err));
        assert!(f.follow.is_empty());
    }

    #[test]
    fn a_failed_order_save_reports_the_same_whether_the_drop_came_from_pointer_or_keyboard() {
        let fold = |keyboard: bool| {
            let (m, ctl, mut store) = rig();
            let order = if keyboard {
                keyboard_drop(&mut store, "my-game", 2)
            } else {
                pointer_drop(&mut store, "my-game", 3)
            };
            m.fail_next(ActionKind::ReorderProjects);
            let f = run_save(&ctl, &mut store, save(&order));
            let err = store.reorder_error().map(str::to_string);
            (order, keys(&store), err, f)
        };
        let (pointer, keyboard) = (fold(false), fold(true));
        assert_eq!(
            pointer.0,
            v(&["shared-tools", "proj", "my-game", "other-proj"])
        );
        assert_eq!(pointer, keyboard);
    }

    #[test]
    fn a_second_drop_while_a_save_runs_replaces_the_waiting_order_and_only_the_latest_runs() {
        let (m, ctl, mut store) = rig();
        let a = pointer_drop(&mut store, "other-proj", 0);
        let first = save(&a);
        assert!(
            store.begin(&first).run,
            "nothing runs: the first save starts"
        );
        let b = pointer_drop(&mut store, "proj", 0);
        let c = pointer_drop(&mut store, "shared-tools", 0);
        assert!(!store.begin(&save(&b)).run, "a save runs: it waits");
        assert!(!store.begin(&save(&c)).run, "and replaces the waiting one");
        let f = store.settle(block_on(ctl.run(first)));
        // The latest waiting order runs next, already counted as running.
        let next = RailIntent::SaveOrder {
            order: c.clone(),
            waited: true,
        };
        assert_eq!(f.follow, vec![next.clone()]);
        let f = run_save(&ctl, &mut store, next);
        assert!(f.follow.is_empty() && f.notices.is_empty());
        assert_eq!(saves(&m), [a, c.clone()], "b never ran");
        // The queue is idle again: a new drop runs at once.
        assert!(store.begin(&save(&c)).run);
    }
}
