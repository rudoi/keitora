//! The new app's side of the move, over its own sessions: every read and write runs as a job
//! on the session worker, so nothing else changes the sessions' files meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::driver::NewSide;
use super::journal::{SavedSession, SessionResult};
use super::matching::Lane;
use crate::sessions::moved::MovedResult;
use crate::sessions::recovery::WorkerLink;

pub struct LiveNew {
    pub(crate) link: WorkerLink,
    pub(crate) sessions_file: PathBuf,
}

impl LiveNew {
    fn on<T: Send + 'static>(
        &self,
        f: impl FnOnce(&crate::sessions::Sessions, &crate::real::State) -> T + Send + 'static,
    ) -> Option<T> {
        self.link.on_worker(move |se, s| f(se, s))
    }
}

const GONE: &str = "Keitora is closing";

impl NewSide for LiveNew {
    fn server_ready(&self) -> bool {
        self.on(|se, _| se.moved_server_ready()).unwrap_or(false)
    }

    fn server_pids(&self) -> Vec<u32> {
        self.on(|se, _| se.server_pid())
            .flatten()
            .into_iter()
            .collect()
    }

    fn lanes(&self) -> Result<Vec<Lane>, String> {
        self.on(|se, s| se.moved_lanes(s))
            .ok_or_else(|| GONE.into())
    }

    fn cleared(&self) -> BTreeSet<(String, String, String)> {
        self.on(|se, s| se.moved_cleared(&se.moved_lanes(s)))
            .unwrap_or_default()
    }

    fn sessions_file(&self) -> PathBuf {
        self.sessions_file.clone()
    }

    fn copy_resume(&self, to: &Path) -> Result<(), String> {
        let to = to.to_path_buf();
        self.on(move |se, _| se.resume_store().copy_into(&to))
            .unwrap_or_else(|| Err(GONE.into()))
    }

    fn fingerprints(&self, sessions: &[SavedSession]) -> BTreeMap<String, String> {
        let sessions = sessions.to_vec();
        self.on(move |se, _| se.moved_fingerprints(&sessions))
            .unwrap_or_default()
    }

    fn write(
        &self,
        sessions: &[SavedSession],
        before: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let (sessions, before) = (sessions.to_vec(), before.clone());
        self.on(move |se, _| {
            se.moved_write(&sessions, &before)
                .map_err(|e| e.message().to_string())
        })
        .unwrap_or_else(|| Err(GONE.into()))
    }

    fn results(&self, sessions: &[SavedSession]) -> BTreeMap<String, SessionResult> {
        let sessions = sessions.to_vec();
        self.on(move |se, _| {
            sessions
                .iter()
                .map(|x| {
                    let r = match se.moved_result(&x.key, &x.worktree) {
                        Some(MovedResult::Reopened) => SessionResult::Resumed,
                        Some(MovedResult::Failed(why)) => SessionResult::Failed(why),
                        None => SessionResult::Waiting,
                    };
                    (format!("{}/{}", x.key, x.worktree), r)
                })
                .collect()
        })
        .unwrap_or_default()
    }
}
