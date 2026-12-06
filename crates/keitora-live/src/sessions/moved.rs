//! Sessions brought over from the old app: each saved launch says how its session comes back
//! ([`SavedLaunch`]), and one whose conversation didn't reopen waits for the person's choice
//! ([`MovedChoice`]). Nothing here starts a new conversation by itself.

use std::collections::BTreeMap;

use crate::migrate::journal::{Kind, SavedSession};

use super::*;

/// How a launch decides what its pane runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchHow {
    /// The worktree's agent in the conversation the stores name, or a plain shell.
    Usual,
    /// A plain shell.
    Shell,
    /// `cli` in exactly the conversation `id`, or not at all.
    Exact { cli: CliKind, id: String },
}

/// What became of a session that was brought over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MovedResult {
    Reopened,
    /// It didn't reopen, for this reason; its saved launch is kept.
    Failed(String),
}

/// What the person chose for a session that didn't reopen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovedChoice {
    /// The same conversation once more.
    TryAgain,
    /// A new conversation.
    StartNew,
    /// A plain shell.
    Shell,
}

/// A session waiting for the person's choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedWaiting {
    /// The project's resolved name.
    pub project: String,
    pub worktree: String,
    pub why: String,
    /// Whether its conversation is known, so it can be tried again.
    pub can_retry: bool,
}

/// Why a session with no known conversation isn't started.
pub(crate) const UNKNOWN_CONVERSATION: &str = "Its conversation isn't known.";

impl Sessions {
    /// Resume a brought-over session as `saved` says, under the resume's `hold`, and record
    /// what came of it. A resume stopped on its way is cancelled.
    pub(super) fn resume_moved(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        saved: SavedLaunch,
        hold: LaneHold,
    ) -> ResumeOutcomeKind {
        let how = match saved {
            SavedLaunch::Shell => LaunchHow::Shell,
            SavedLaunch::Agent { cli, session_id } => LaunchHow::Exact {
                cli,
                id: session_id,
            },
            SavedLaunch::Ask { .. } => {
                self.note_moved(t, wt, MovedResult::Failed(UNKNOWN_CONVERSATION.into()));
                return ResumeOutcomeKind::Failed(UNKNOWN_CONVERSATION.into());
            }
        };
        match self.launch_moved(s, t, wt, how, hold) {
            Ok(l) => l.outcome.into(),
            Err(LaunchFail::Stopped(_)) => ResumeOutcomeKind::Cancelled,
            Err(LaunchFail::Error(e)) => ResumeOutcomeKind::Failed(e.message().to_string()),
        }
    }

    /// Launch `t`'s worktree as `how` says, under `hold`, and record what came of it. A
    /// launch stopped on its way records nothing: the lane was stopped on purpose.
    fn launch_moved(
        &self,
        s: &State,
        t: &Target,
        wt: &str,
        how: LaunchHow,
        hold: LaneHold,
    ) -> Result<LaunchResult, LaunchFail> {
        let launched = self.launch_target(s, t, wt, false, false, false, how, Some(hold));
        match &launched {
            Ok(_) => self.note_moved(t, wt, MovedResult::Reopened),
            Err(LaunchFail::Error(e)) => {
                self.note_moved(t, wt, MovedResult::Failed(e.message().to_string()));
            }
            Err(LaunchFail::Stopped(_)) => {}
        }
        launched
    }

    fn note_moved(&self, t: &Target, wt: &str, result: MovedResult) {
        lock(&self.moved).insert((t.key.clone(), wt.to_string()), result);
    }

    /// What became of the session `key`/`wt` in this process; `None` while it waits.
    pub(crate) fn moved_result(&self, key: &str, wt: &str) -> Option<MovedResult> {
        if self.map.get(key, wt).is_some() {
            return Some(MovedResult::Reopened);
        }
        lock(&self.moved)
            .get(&(key.to_string(), wt.to_string()))
            .cloned()
    }

    /// The brought-over sessions that didn't reopen and wait for a choice.
    pub(crate) fn moved_waiting(&self, s: &State) -> Vec<MovedWaiting> {
        let flags = self.store.flags();
        let failed = lock(&self.moved).clone();
        let mut out: Vec<MovedWaiting> = failed
            .into_iter()
            .filter_map(|((key, wt), result)| {
                let MovedResult::Failed(why) = result else {
                    return None;
                };
                let flag = flags.get(&key, &wt);
                let launch = flags.launch(&key, &wt)?;
                if !flag.live || flag.terminated || self.map.get(&key, &wt).is_some() {
                    return None;
                }
                let t = self.target_key(s, &key, &wt).ok()?;
                Some(MovedWaiting {
                    project: t.resolved,
                    worktree: wt,
                    why,
                    can_retry: !matches!(launch, SavedLaunch::Ask { .. }),
                })
            })
            .collect();
        out.sort_by(|a, b| (&a.project, &a.worktree).cmp(&(&b.project, &b.worktree)));
        out
    }

    /// The person's `choice` for the session that didn't reopen. Whatever it starts clears
    /// the saved launch once it runs; a choice that fails keeps it. The lane's claim comes
    /// first, then everything the choice reads; a claim lost to another launch (a resume of
    /// the lane, while recovery resumes) changes nothing. A choice that starts the lane tells
    /// recovery it took it.
    pub(crate) fn moved_choose(
        &self,
        s: &State,
        resolved: &str,
        wt: &str,
        choice: MovedChoice,
    ) -> Result<u64, BackendError> {
        self.refuse_held()?;
        let t = self.target(s, resolved, wt)?;
        let claim = self
            .map
            .try_claim(&t.key, wt, Holder::Launch)
            .map_err(|lost| lost_refusal(wt, lost))?;
        // A launch's claim takes a lane with a pane; this choice never replaces one.
        if self.map.get_raw(&t.key, wt).is_some() {
            return Err(BackendError::Invalid(format!("@{wt} already runs")));
        }
        let read = self.store.read_lane(&t.key, wt);
        let (true, false, Some(saved)) = (read.flag.live, read.flag.terminated, read.launch) else {
            return Err(BackendError::Invalid(format!(
                "@{wt} has nothing to reopen"
            )));
        };
        if s.holds.held(&session_key(&t, wt)) {
            return Err(BackendError::Unavailable(held_text(wt)));
        }
        let hold = LaneHold {
            claim,
            epoch: read.epoch,
        };
        let launched = match (choice, saved) {
            (MovedChoice::TryAgain, SavedLaunch::Agent { cli, session_id }) => {
                let id = session_id;
                self.launch_moved(s, &t, wt, LaunchHow::Exact { cli, id }, hold)
            }
            (MovedChoice::TryAgain, SavedLaunch::Ask { .. }) => {
                Err(BackendError::Invalid(UNKNOWN_CONVERSATION.into()).into())
            }
            (MovedChoice::Shell, _) | (MovedChoice::TryAgain, SavedLaunch::Shell) => {
                self.launch_moved(s, &t, wt, LaunchHow::Shell, hold)
            }
            (MovedChoice::StartNew, _) => {
                let how = LaunchHow::Usual;
                let l = self.launch_target(s, &t, wt, false, true, false, how, Some(hold));
                if l.is_ok() {
                    self.note_moved(&t, wt, MovedResult::Reopened);
                }
                l
            }
        };
        s.send(Event::SessionsChanged);
        launched.map(|l| l.gen).map_err(|e| e.into_error(wt))
    }

    /// The live lanes, by resolved name; one whose project doesn't resolve to a name of its
    /// own is left out.
    pub(crate) fn moved_lanes(&self, s: &State) -> Vec<crate::migrate::matching::Lane> {
        let lanes = s.home().real_lanes().unwrap_or_default();
        lanes
            .iter()
            .filter_map(|l| {
                let t = self.target_key(s, &l.key, &l.worktree).ok()?;
                Some(crate::migrate::matching::Lane {
                    key: l.key.clone(),
                    project: t.resolved,
                    worktree: l.worktree.clone(),
                    dir: t.dir,
                })
            })
            .collect()
    }

    /// The conversations cleared on `lanes`, by resolved name, worktree and id.
    pub(crate) fn moved_cleared(
        &self,
        lanes: &[crate::migrate::matching::Lane],
    ) -> std::collections::BTreeSet<(String, String, String)> {
        lanes
            .iter()
            .filter_map(|l| {
                let row = self.resume.row(&moved_key(&l.project, &l.worktree))?;
                Some((l.project.clone(), l.worktree.clone(), row.cleared_id?))
            })
            .collect()
    }

    /// Each entry the sessions would change, as it is now: its flags and its resume row,
    /// hashed, by `flag:` or `resume:` and `<key>/<worktree>`.
    pub(crate) fn moved_fingerprints(&self, sessions: &[SavedSession]) -> BTreeMap<String, String> {
        let flags = self.store.flags();
        let mut out = BTreeMap::new();
        for x in sessions {
            let name = format!("{}/{}", x.key, x.worktree);
            let f = flags.get(&x.key, &x.worktree);
            let launch = flags.launch(&x.key, &x.worktree);
            let flag = format!("{} {} {launch:?}", f.live, f.terminated);
            out.insert(format!("flag:{name}"), fingerprint(&flag));
            let row = self.resume.row(&moved_key(&x.project, &x.worktree));
            out.insert(
                format!("resume:{name}"),
                fingerprint(&row_text(row.as_ref())),
            );
        }
        out
    }

    /// Write the sessions brought over into the flags and the resume store: each comes back
    /// as it was, unless this app knows it already (live, or ended) or its resume row
    /// changed since `before`. Writing twice gives the same files.
    pub(crate) fn moved_write(
        &self,
        sessions: &[SavedSession],
        before: &BTreeMap<String, String>,
    ) -> Result<(), BackendError> {
        let mut launches: Vec<(&SavedSession, Option<SavedLaunch>)> = Vec::new();
        for x in sessions {
            let launch = match (x.kind, x.cli, &x.conversation) {
                (Kind::Shell, ..) => Some(SavedLaunch::Shell),
                (Kind::Agent, Some(cli), Some(id)) => {
                    let name = format!("resume:{}/{}", x.key, x.worktree);
                    let seen = before.get(&name);
                    let unchanged = |row: Option<&keitora_tasks::ResumeRow>| {
                        seen.is_some_and(|h| *h == fingerprint(&row_text(row)))
                    };
                    let key = moved_key(&x.project, &x.worktree);
                    let taken = self
                        .resume
                        .import_moved(&key, cli, id, unchanged)
                        .map_err(BackendError::Failed)?;
                    Some(match taken {
                        true => SavedLaunch::Agent {
                            cli,
                            session_id: id.clone(),
                        },
                        false => SavedLaunch::Ask { cli },
                    })
                }
                (Kind::Agent, Some(cli), None) => Some(SavedLaunch::Ask { cli }),
                _ => None,
            };
            launches.push((x, launch));
        }
        self.write_flags(|f| {
            for (x, launch) in &launches {
                let now = f.get(&x.key, &x.worktree);
                if now.live || now.terminated {
                    continue;
                }
                match (x.kind, launch) {
                    (Kind::Ended, _) => f.set(
                        &x.key,
                        &x.worktree,
                        Flag {
                            live: false,
                            terminated: true,
                        },
                    ),
                    (_, Some(launch)) => {
                        f.set(
                            &x.key,
                            &x.worktree,
                            Flag {
                                live: true,
                                terminated: false,
                            },
                        );
                        f.set_launch(&x.key, &x.worktree, Some(launch.clone()));
                    }
                    _ => {}
                }
            }
        })
    }

    /// Whether the server runs, and answers now.
    pub(crate) fn moved_server_ready(&self) -> bool {
        self.connected() && self.host.status().is_ok_and(|st| st.running)
    }

    /// The running server's PID, if it is known.
    pub(crate) fn server_pid(&self) -> Option<u32> {
        lock(&self.server).status.as_ref().and_then(|st| st.pid)
    }

    /// `cli` in exactly the conversation `id`: the launcher's executable and the lane's hooks,
    /// with no store read, written or observed.
    pub(super) fn exact_agent(
        &self,
        s: &State,
        t: &Target,
        cli: CliKind,
        id: String,
        wt: &str,
    ) -> Result<Agent, BackendError> {
        if !crate::server::agent::resume_id(&id) {
            return Err(BackendError::Invalid(
                "its conversation's id can't be typed".into(),
            ));
        }
        let read = s.config_by_key(&t.key);
        let (exe, autonomy) = self.agent_exe(s, t, wt, cli, read.as_ref())?;
        Ok(Agent {
            exe,
            cli,
            decision: ResumeDecision::Resume { cli, id },
            autonomy,
        })
    }
}

fn moved_key(project: &str, worktree: &str) -> SessionKey {
    SessionKey {
        project: project.into(),
        worktree: worktree.into(),
    }
}

fn row_text(row: Option<&keitora_tasks::ResumeRow>) -> String {
    match row {
        None => "none".into(),
        Some(r) => format!(
            "{} {:?} {} {} {:?} {}",
            r.cli.spec().config_key,
            r.session_id,
            r.source,
            r.agent_present,
            r.cleared_id,
            r.observed_at
        ),
    }
}

/// A short, stable hash of `text` (FNV-1a), so the journal names no conversation.
fn fingerprint(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[path = "moved_tests.rs"]
mod tests;
