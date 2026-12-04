//! The app's `status.db`: the home's own status file, whose lease the installed Keitora's
//! own build holds (the file is recreated when it is unusable and no live writer holds it).
//! It reports each project's presence, the health findings and, from the turn engine's
//! pass, a session row for every lane and configured worktree, so the `keitora` CLI sees a
//! live app that serves its requests: `keitora status` names the app, a request or dispatch
//! that times out gets the real reason, and the CLI's gate, `task watch`, `drives` and
//! `wait` read the app's session views while they are fresh (the hook rows otherwise).
//! Another build only reads the file, to tell whether an app holds it
//! ([`keitora_tasks::no_live_writer`]).

use std::sync::{Arc, Mutex};

use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::status::presence::PresenceBook;
use keitora_core::status::publisher::{LeaseState, StatusPublisher};
use keitora_core::status::HerdrLink;
use keitora_tasks::{AppProject, StatusSession};

use crate::flows::turns::{Published, TurnEngine};

use keitora_core::status::pending::pending_in;

use crate::real::{State, StatusTarget};

/// The pass trigger the CLI shows: the poll's tick is the app's periodic pass.
const TRIGGER: &str = "sweep";

/// The app's lease on one status file, and the project rows it has written.
pub(crate) struct StatusLink {
    publisher: Arc<StatusPublisher>,
    book: Mutex<PresenceBook>,
    started_at: i64,
}

/// How old a turn engine's last answered `agent list`, and so the published snapshot, may be
/// before the views read as stale (four poll passes): a pass that returned early, panicked or
/// is stuck never answers again, and the publisher's heartbeat then writes the link `down`.
const STALE_READ_MS: i64 = 10_000;

/// The herdr link a status link last published ([`StatusLink::link_facts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinkFacts {
    pub link: HerdrLink,
    /// When the link last changed.
    pub since_ms: i64,
    /// The snapshot the views were last published from.
    pub last_snapshot_at: Option<i64>,
}

/// Whether a session row reads as stale, so the CLI uses the worktree's hook rows: no lane of
/// the app's there (`has_lane` false), an old view, or a turn the app doesn't judge
/// (`unjudged`: a delivery of another server, or no evidence to judge it by). The health
/// checks use the same rule, so they never disagree with `keitora status`.
pub(crate) fn row_stale(view_stale: bool, unjudged: bool, has_lane: bool) -> bool {
    !has_lane || view_stale || unjudged
}

/// The snapshot the views of a pass with `last_read` are fresh from at `now_ms`: the last
/// answered `agent list`, unless it is older than [`STALE_READ_MS`]. `None` after a failed
/// or old read (every view is then stale) or before any read.
pub(crate) fn fresh_read(last_read: Option<&Result<i64, String>>, now_ms: i64) -> Option<i64> {
    match last_read {
        Some(Ok(at)) if now_ms - at <= STALE_READ_MS => Some(*at),
        _ => None,
    }
}

/// `key`'s session row from the hosted lanes' views in `published`, stale by [`row_stale`]
/// (always, without a `fresh` read); `None` when the app has no lane there. The published
/// rows and the health checks both read a lane through this.
pub(crate) fn lane_row(
    published: &Published,
    key: &SessionKey,
    fresh: bool,
) -> Option<StatusSession> {
    let (v, unjudged) = published.views.get(key)?;
    let mut row = v.to_status(key);
    row.stale = row_stale(row.stale || !fresh, *unjudged, true);
    Some(row)
}

impl StatusLink {
    /// Take the lease of `target`'s file when free (the heartbeat thread starts with it),
    /// recreating it when it is unusable and no live writer holds it. The herdr link reads
    /// `unavailable` until the turn engine's first read.
    pub(crate) fn start(target: StatusTarget) -> StatusLink {
        let StatusTarget { db, version } = target;
        let publisher = StatusPublisher::start(db.clone(), &version);
        let now = keitora_tasks::now_ms();
        publisher.set_link(HerdrLink::Unavailable, now);
        // The views come from a periodic pass: once it stops, the link reads down.
        publisher.set_snapshot_ttl(STALE_READ_MS);
        // The publisher logs through `log`, which this app doesn't print: say it here.
        match publisher.lease() {
            LeaseState::Owned => {}
            LeaseState::Standby { pid, version, .. } => eprintln!(
                "keitora-app: {} is held by another Keitora (pid {pid}, v{version}); \
                 standing by",
                db.display()
            ),
            LeaseState::Closed => eprintln!(
                "keitora-app: {} couldn't be opened; retrying with each heartbeat",
                db.display()
            ),
        }
        StatusLink {
            publisher,
            book: Mutex::new(PresenceBook::default()),
            started_at: now,
        }
    }

    /// This app's writer instance in the file.
    pub(crate) fn instance_id(&self) -> &str {
        self.publisher.instance_id()
    }

    /// One pass at `now_ms`: every project `state` serves, as the poll that just ran saw
    /// it. A project whose DB can't be read is still published, with nothing pending. On
    /// real projects a project is open only with a lane (its requests are served there).
    ///
    /// With a turn `engine` (the installed Keitora's real projects), the session views of its
    /// pass go in too ([`StatusLink::publish_views`]).
    pub(crate) fn pass(&self, state: &State, now_ms: i64, engine: Option<&TurnEngine>) {
        let mut book = lock(&self.book);
        // Standing by (another Keitora holds the file) or closed: nothing to read
        // for rows that couldn't be written; the book forgets what it wrote. The views'
        // snapshot ages out meanwhile, so taking the lease back writes them "not ready".
        if self.publisher.lease() != LeaseState::Owned {
            book.publish(std::iter::empty(), &*self.publisher);
            return;
        }
        let Ok(user) = state.load() else {
            return;
        };
        let home = state.home();
        let configs = state.configs_by_key(&user);
        let rows: Vec<AppProject> = configs
            .iter()
            .map(|(key, pc)| {
                // A project's requests are served in its lanes.
                let open = home.has_lane(key);
                let (drive, dispatch) = pending_in(&state.stores, &pc.tasks.db_path);
                AppProject {
                    project: pc.project.name.clone(),
                    registry_key: key.clone(),
                    db_path: pc.tasks.db_path.to_string_lossy().into_owned(),
                    open,
                    open_reported_at: Some(self.started_at),
                    watcher_state: "running".into(),
                    watcher_started_at: Some(self.started_at),
                    watcher_last_event_at: Some(now_ms),
                    last_pass_at: Some(now_ms),
                    last_pass_trigger: Some(TRIGGER.into()),
                    pending_count: drive.count().saturating_add(dispatch),
                    oldest_pending_at: drive.oldest_ms(),
                    restarts: 0,
                    last_error: String::new(),
                    last_error_at: None,
                }
            })
            .collect();
        book.publish(rows, &*self.publisher);
        drop(book);
        if let Some(engine) = engine {
            self.publish_views(&configs, engine, now_ms);
        }
    }

    /// The session views of `engine`'s last pass: one row for every hosted lane and every
    /// configured worktree in `configs`, then the link and the snapshot, in that order (a
    /// reader in between sees "not ready", never fresh with the old rows). A read that failed,
    /// or answered too long ago, sets the link `down` first and every row stale; with no read
    /// yet, nothing is published.
    fn publish_views(
        &self,
        configs: &[(String, keitora_tasks::ProjectConfig)],
        engine: &TurnEngine,
        now_ms: i64,
    ) {
        let published = engine.published();
        if published.last_read.is_none() {
            return;
        }
        let snapshot = fresh_read(published.last_read.as_ref(), now_ms);
        // Every configured worktree, a name two projects share included: with no view of
        // the app's, its row is stale, so the CLI reads its hook rows rather than "offline".
        let mut keys: std::collections::BTreeSet<SessionKey> =
            published.views.keys().cloned().collect();
        for (_, pc) in configs {
            for wt in pc.worktrees() {
                keys.insert(SessionKey {
                    project: pc.project.name.clone(),
                    worktree: wt,
                });
            }
        }
        let rows: Vec<StatusSession> = keys
            .into_iter()
            .map(|key| {
                lane_row(&published, &key, snapshot.is_some())
                    .unwrap_or_else(|| unseen(&key, self.started_at))
            })
            .collect();
        match snapshot {
            Some(at) => {
                self.publisher.publish(rows, now_ms);
                self.publisher.set_link(HerdrLink::Up, now_ms);
                self.publisher.set_last_snapshot(at);
            }
            None => {
                self.publisher.set_link(HerdrLink::Down, now_ms);
                self.publisher.publish(rows, now_ms);
            }
        }
    }

    /// The herdr link this link last published, while it holds the lease (`None` otherwise:
    /// another writer's file says nothing of this app). It stays `unavailable` before the
    /// turn engine's first read.
    pub(crate) fn link_facts(&self) -> Option<LinkFacts> {
        if self.publisher.lease() != LeaseState::Owned {
            return None;
        }
        let (link, since_ms, last_snapshot_at) = self.publisher.link_state();
        Some(LinkFacts {
            link: link_named(link),
            since_ms,
            last_snapshot_at,
        })
    }

    /// One heartbeat now (tests: the heartbeat thread beats every few seconds).
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn beat(&self, now_ms: i64) {
        self.publisher.beat(now_ms);
    }
}

/// The health monitor writes its findings to the same file, under the same lease.
impl keitora_core::health::FindingSink for StatusLink {
    fn lease(&self) -> LeaseState {
        self.publisher.lease()
    }
    fn generation(&self) -> u64 {
        self.publisher.generation()
    }
    fn apply(&self, writes: &[keitora_tasks::FindingWrite]) {
        self.publisher.findings_apply(writes);
    }
}

impl Drop for StatusLink {
    /// Leave nothing of the app's in a file another writer may take over: its rows
    /// and findings go, then the lease.
    fn drop(&mut self) {
        lock(&self.book).clear(&*self.publisher);
        self.publisher.publish(Vec::new(), keitora_tasks::now_ms());
        self.publisher
            .findings_apply(&[keitora_tasks::FindingWrite::Clear]);
        self.publisher.release();
    }
}

/// The [`HerdrLink`] spelled `s` (`unavailable` for anything else).
fn link_named(s: &str) -> HerdrLink {
    [
        HerdrLink::Starting,
        HerdrLink::Up,
        HerdrLink::Recovering,
        HerdrLink::Down,
    ]
    .into_iter()
    .find(|l| l.as_str() == s)
    .unwrap_or(HerdrLink::Unavailable)
}

/// A configured worktree the app has no lane in: a stale row, so the CLI reads its hook rows.
/// `since` is fixed (the link's start), so the row is written once, not every pass.
fn unseen(key: &SessionKey, since: i64) -> StatusSession {
    StatusSession {
        project: key.project.clone(),
        worktree: key.worktree.clone(),
        state: "offline".into(),
        agent: "absent".into(),
        agent_kind: None,
        herdr_status: None,
        settled: false,
        stale: true,
        interactive_ready: None,
        pane_id: None,
        terminal_id: None,
        agent_session: None,
        state_change_seq: None,
        completion_seq: None,
        brokered: false,
        escalated_reason: None,
        last_change_at: since,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One stale rule for the rows and the health checks: no lane, an old view, or a turn the
    /// app doesn't judge.
    #[test]
    fn a_row_is_stale_without_a_lane_an_old_view_or_an_unjudged_turn() {
        assert!(!row_stale(false, false, true));
        assert!(row_stale(true, false, true));
        assert!(row_stale(false, true, true));
        assert!(row_stale(false, false, false));
        let key = SessionKey {
            project: "proj".into(),
            worktree: "alpha".into(),
        };
        let row = unseen(&key, 7);
        assert!(row.stale && row.state == "offline" && row.agent == "absent");
    }
    use keitora_surfaces::contract::World as Spec;
    use keitora_tasks::{ProjectStatus, StatusReader};
    use keitora_test_home::TempHome;

    /// The standard Test home and a backend state over it.
    fn fixture() -> (TempHome, Arc<State>) {
        crate::real::tests::test_state(&Spec::standard())
    }

    /// The standard world's `proj`: its registry key and config.
    fn proj(state: &State) -> (String, keitora_tasks::ProjectConfig) {
        let user = state.load().unwrap();
        state
            .configs_by_key(&user)
            .into_iter()
            .find(|(k, _)| k == "proj")
            .expect("the standard world has proj")
    }

    fn db(th: &TempHome) -> std::path::PathBuf {
        th.home().join("status.db")
    }

    fn link(th: &TempHome) -> StatusLink {
        StatusLink::start(StatusTarget::at(db(th)))
    }

    #[test]
    fn the_app_reads_as_a_live_app_that_is_not_ready() {
        let (th, state) = fixture();
        let link = link(&th);
        link.pass(&state, keitora_tasks::now_ms(), None);
        let reader = StatusReader::open(&db(&th))
            .unwrap()
            .expect("a status file");
        let name = state.load().unwrap().ordered_project_names()[0].clone();
        let ProjectStatus::NotReady { writer, sessions } =
            reader.project_status(&name, keitora_tasks::now_ms())
        else {
            panic!("never a snapshot: the views are never used");
        };
        assert_eq!(writer.version, "0.0.0-test", "the app's own version");
        assert!(sessions.is_empty(), "no session rows");
    }

    #[test]
    fn every_project_is_open_with_its_watcher_running() {
        let (th, state) = fixture();
        let link = link(&th);
        link.pass(&state, keitora_tasks::now_ms(), None);
        let reader = StatusReader::open(&db(&th)).unwrap().unwrap();
        let user = state.load().unwrap();
        for (_, pc) in state.configs_by_key(&user) {
            let row = reader
                .app_project(&pc.project.name)
                .unwrap()
                .expect("a row per project");
            assert!(row.open && row.open_reported_at.is_some());
            assert_eq!(row.watcher_state, "running");
            assert_eq!(row.last_pass_trigger.as_deref(), Some("sweep"));
        }
    }

    #[test]
    fn a_filed_request_counts_as_pending_until_served() {
        let (th, state) = fixture();
        let (key, pc) = proj(&state);
        // The standard world's `proj` drives its `alpha`, as the flows' tests file one.
        th.bind_drive(&key, "proj", "alpha", 0).unwrap();
        th.file_request(
            &key,
            "read",
            "alpha",
            "proj",
            &serde_json::json!({ "lines": 50 }),
        )
        .unwrap();
        let link = link(&th);
        link.pass(&state, keitora_tasks::now_ms(), None);
        let reader = StatusReader::open(&db(&th)).unwrap().unwrap();
        let row = reader.app_project(&pc.project.name).unwrap().unwrap();
        assert_eq!(row.pending_count, 1);
        assert!(row.oldest_pending_at.is_some());
    }

    #[test]
    fn a_filed_dispatch_counts_as_pending_too() {
        let (th, state) = fixture();
        let (key, pc) = proj(&state);
        th.file_dispatch_request(&key, 1, "alpha", "proj").unwrap();
        let link = link(&th);
        link.pass(&state, keitora_tasks::now_ms(), None);
        let reader = StatusReader::open(&db(&th)).unwrap().unwrap();
        let row = reader.app_project(&pc.project.name).unwrap().unwrap();
        assert_eq!(row.pending_count, 1);
    }

    #[test]
    fn dropping_the_link_leaves_nothing_of_the_app() {
        let (th, state) = fixture();
        let link = link(&th);
        link.pass(&state, keitora_tasks::now_ms(), None);
        drop(link);
        let reader = StatusReader::open(&db(&th)).unwrap().unwrap();
        let name = state.load().unwrap().ordered_project_names()[0].clone();
        assert!(reader.app_project(&name).unwrap().is_none(), "rows deleted");
        assert!(reader.writer().unwrap().is_none(), "lease released");
    }

    #[test]
    fn a_held_lease_keeps_the_app_on_standby() {
        let (th, state) = fixture();
        let other = link(&th);
        let ours = link(&th);
        assert!(matches!(
            ours.publisher.lease(),
            keitora_core::status::publisher::LeaseState::Standby { .. }
        ));
        ours.pass(&state, keitora_tasks::now_ms(), None);
        drop(ours);
        // The holder's lease and file stay as they were.
        assert_eq!(
            other.publisher.lease(),
            keitora_core::status::publisher::LeaseState::Owned
        );
    }
}
