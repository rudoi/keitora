//! Starting the move from the app: the real parts over a backend opened held, run on a
//! thread of its own. The hold ends when the thread does, however it ends.

use super::driver::{Ask, Report};

/// What the app gives the move.
pub struct AppHooks {
    pub ask: Box<dyn Ask>,
    /// Another app with this app's bundle id runs (the app asks the system).
    pub bundle_running: Box<dyn Fn() -> bool + Send + Sync>,
    /// Told how the move ended, on the move's thread.
    pub done: Box<dyn FnOnce(Report) + Send>,
}

#[cfg(target_os = "macos")]
impl crate::real::exec::Exec {
    /// Start the move on a thread of its own. False (the hold released) when this backend
    /// has no sessions or no Keitora home to move from.
    pub fn start_move(&self, hooks: AppHooks) -> bool {
        use std::sync::Arc;

        use super::apply::LiveNew;
        use super::client::RealCli;
        use super::driver::{Move, Parts};
        use super::files::Disk;
        use super::mac::{other_app_running, MacOldApp, MacProcs, MacSockets, SystemClock};
        use crate::server::isolation::SocketPaths;
        use crate::sessions::recovery::WorkerLink;

        let hold = self.move_hold();
        let (Some((se, worker)), Some(hold)) = (&self.sessions, hold) else {
            return false;
        };
        let home = self.state.home();
        let (Some(kh), Some(data)) = (
            home.tools().keitora_home.clone(),
            home.data_dir().map(std::path::Path::to_path_buf),
        ) else {
            drop(hold);
            return false;
        };
        let state = Arc::downgrade(&self.state);
        let parts = Parts {
            data,
            old_herdr: kh.join("herdr"),
            files: Box::new(Disk),
            old_app: Box::new(MacOldApp {
                bundle_running: hooks.bundle_running,
                named_running: Box::new(other_app_running),
                data_free: Box::new(move || {
                    state
                        .upgrade()
                        .is_some_and(|s| s.home().status_db_is_free_or_ours())
                }),
            }),
            sockets: Box::new(MacSockets {
                paths: SocketPaths::live(&kh),
            }),
            procs: Box::new(MacProcs),
            cli: Box::new(RealCli {
                keitora_home: kh.clone(),
                vars: home.host().spawn.pairs().to_vec(),
                login_path: se.host().login_path().map(|p| p.get().to_os_string()),
            }),
            clock: Box::new(SystemClock),
            new: Box::new(LiveNew {
                link: WorkerLink {
                    sessions: Arc::downgrade(se),
                    state: Arc::downgrade(&self.state),
                    worker: worker.sender(),
                },
                sessions_file: se.paths().herdr_home.join(crate::sessions::flags::FILE),
            }),
            ask: hooks.ask,
            hold: Some(Box::new(hold)),
        };
        let done = hooks.done;
        let spawned = std::thread::Builder::new()
            .name("keitora-move".into())
            .spawn(move || {
                if let Some(report) = Move::new(parts).run() {
                    done(report);
                }
            });
        // A thread that didn't start dropped the parts, and the hold with them.
        spawned.is_ok()
    }
}

#[cfg(target_os = "macos")]
impl crate::real::Live {
    /// Start the move on a thread of its own (see [`Exec::start_move`](crate::real::exec::Exec)).
    pub fn start_move(&self, hooks: AppHooks) -> bool {
        self.exec.start_move(hooks)
    }
}
