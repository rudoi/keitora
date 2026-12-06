//! The sessions running on the host's server: one pane per (registry key, worktree), and
//! the generation the rail matches its pane against. The Sessions surface's pane source
//! reads it as its [`BindingFeed`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::stream::BoxStream;
use futures::StreamExt;
use keitora_core::locks::lock;
use keitora_surfaces::pane_source::{BindingFeed, PaneBinding};

use super::host::HostPane;

/// One session's pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub pane_id: String,
    pub terminal_id: String,
    /// Bumped by every launch of the session.
    pub gen: u64,
    pub cwd: PathBuf,
    /// The project's resolved name (the rail's session namespace).
    pub resolved: String,
    /// The pane was kept though its agent was never confirmed running (see
    /// [`super::LaunchSeen::KeepUnsendable`]): nothing is ever typed into it.
    pub unsendable: bool,
    /// The pane's agent was launched through a batch shim (an npm `.cmd` or `.bat`), so it runs under
    /// some interpreter, never as its own image: any foreground process besides the pane's
    /// shell is its agent ([`super::pane_io::runs_agent_cli`]).
    pub via_shim: bool,
}

/// How a launch left its pane: what a [`Binding`] records of it besides the pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchMark {
    /// See [`Binding::unsendable`].
    pub(crate) unsendable: bool,
    /// See [`Binding::via_shim`].
    pub(crate) via_shim: bool,
}

impl Binding {
    pub fn pane(&self) -> HostPane {
        HostPane {
            pane_id: self.pane_id.clone(),
            terminal_id: self.terminal_id.clone(),
        }
    }
}

type Key = (String, String);

#[derive(Default)]
struct MapInner {
    bindings: HashMap<Key, Binding>,
    gens: HashMap<Key, u64>,
    pending: HashSet<Key>,
    subscribers: Vec<UnboundedSender<Key>>,
}

/// The running sessions, keyed by (registry key, worktree).
#[derive(Clone, Default)]
pub struct SessionMap(Arc<Mutex<MapInner>>);

fn k(key: &str, wt: &str) -> Key {
    (key.to_string(), wt.to_string())
}

impl SessionMap {
    /// The binding of `key`/`wt` once its launch has settled: a lane whose launch is still
    /// under way answers `None`, as if it had no binding (its pane may yet exit and be
    /// replaced). Every reader uses this but the launch path itself and the pane feed, which
    /// take [`SessionMap::get_raw`].
    pub fn get(&self, key: &str, wt: &str) -> Option<Binding> {
        self.read_one(key, wt, false)
    }

    /// The binding of `key`/`wt`, whether or not its launch is still under way.
    pub fn get_raw(&self, key: &str, wt: &str) -> Option<Binding> {
        self.read_one(key, wt, true)
    }

    /// Whether a launch of `key`/`wt` is under way.
    pub fn pending(&self, key: &str, wt: &str) -> bool {
        lock(&self.0).pending.contains(&k(key, wt))
    }

    /// Every running session, as `((key, worktree), binding)`, in key order, leaving out the
    /// lanes whose launch is still under way (see [`SessionMap::get`]).
    pub fn all(&self) -> Vec<(Key, Binding)> {
        self.read_all(false)
    }

    /// [`SessionMap::all`] with the lanes whose launch is still under way.
    pub fn all_raw(&self) -> Vec<(Key, Binding)> {
        self.read_all(true)
    }

    /// One lane's binding, the binding and the launch flag read under one lock.
    fn read_one(&self, key: &str, wt: &str, with_pending: bool) -> Option<Binding> {
        let inner = lock(&self.0);
        let key = k(key, wt);
        if !with_pending && inner.pending.contains(&key) {
            return None;
        }
        inner.bindings.get(&key).cloned()
    }

    /// Every binding in key order, under one lock.
    fn read_all(&self, with_pending: bool) -> Vec<(Key, Binding)> {
        let inner = lock(&self.0);
        let mut v: Vec<_> = inner
            .bindings
            .iter()
            .filter(|(k, _)| with_pending || !inner.pending.contains(*k))
            .map(|(k, b)| (k.clone(), b.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    pub fn len(&self) -> usize {
        lock(&self.0).bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Hears `(key, worktree)` each time that session's binding changes.
    pub fn subscribe(&self) -> UnboundedReceiver<Key> {
        let (tx, rx) = unbounded();
        lock(&self.0).subscribers.push(tx);
        rx
    }

    fn tell(inner: &mut MapInner, key: Key) {
        inner
            .subscribers
            .retain(|tx| tx.unbounded_send(key.clone()).is_ok());
    }

    /// Mark a launch of `key`/`wt` as under way or settled. Subscribers hear both, so a
    /// pane waiting on the launch learns at once when it settled without a pane.
    pub(crate) fn set_pending(&self, key: &str, wt: &str, pending: bool) {
        let mut inner = lock(&self.0);
        let changed = if pending {
            inner.pending.insert(k(key, wt))
        } else {
            inner.pending.remove(&k(key, wt))
        };
        if changed {
            Self::tell(&mut inner, k(key, wt));
        }
    }

    /// Tell subscribers `key`/`wt` settled with no change to its binding (a launch or a
    /// restart refused before it began).
    pub(crate) fn settled(&self, key: &str, wt: &str) {
        Self::tell(&mut lock(&self.0), k(key, wt));
    }

    /// Record a new pane for `key`/`wt` with the next generation, and give that generation.
    #[cfg(test)]
    pub(crate) fn bind(
        &self,
        key: &str,
        wt: &str,
        pane: HostPane,
        cwd: PathBuf,
        resolved: &str,
    ) -> u64 {
        self.bind_as(key, wt, pane, cwd, resolved, LaunchMark::default())
    }

    /// [`SessionMap::bind`], recording how the launch left the pane (`mark`).
    pub(crate) fn bind_as(
        &self,
        key: &str,
        wt: &str,
        pane: HostPane,
        cwd: PathBuf,
        resolved: &str,
        mark: LaunchMark,
    ) -> u64 {
        let mut inner = lock(&self.0);
        let gen = {
            let g = inner.gens.entry(k(key, wt)).or_insert(0);
            *g += 1;
            *g
        };
        inner.bindings.insert(
            k(key, wt),
            Binding {
                pane_id: pane.pane_id,
                terminal_id: pane.terminal_id,
                gen,
                cwd,
                resolved: resolved.to_string(),
                unsendable: mark.unsendable,
                via_shim: mark.via_shim,
            },
        );
        Self::tell(&mut inner, k(key, wt));
        gen
    }

    /// Record `pane`, taken back from a server an earlier run of the app left, for
    /// `key`/`wt` under the generation it had (`gen`): the rail's pane keeps matching it, and
    /// the next launch's generation is greater.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn adopt(
        &self,
        key: &str,
        wt: &str,
        pane: HostPane,
        cwd: PathBuf,
        resolved: &str,
        gen: u64,
        mark: LaunchMark,
    ) {
        let mut inner = lock(&self.0);
        let g = inner.gens.entry(k(key, wt)).or_insert(0);
        *g = (*g).max(gen);
        inner.bindings.insert(
            k(key, wt),
            Binding {
                pane_id: pane.pane_id,
                terminal_id: pane.terminal_id,
                gen,
                cwd,
                resolved: resolved.to_string(),
                unsendable: mark.unsendable,
                via_shim: mark.via_shim,
            },
        );
        Self::tell(&mut inner, k(key, wt));
    }

    pub(crate) fn unbind(&self, key: &str, wt: &str) -> Option<Binding> {
        let mut inner = lock(&self.0);
        let b = inner.bindings.remove(&k(key, wt));
        if b.is_some() {
            Self::tell(&mut inner, k(key, wt));
        }
        b
    }

    /// Forget every binding: the server went away with its panes.
    pub(crate) fn clear(&self) {
        let mut inner = lock(&self.0);
        let keys: Vec<Key> = inner.bindings.drain().map(|(k, _)| k).collect();
        for key in keys {
            Self::tell(&mut inner, key);
        }
    }
}

/// The map as the pane source reads it.
impl BindingFeed for SessionMap {
    fn binding(&self, key: &str, worktree: &str) -> Option<PaneBinding> {
        // The pane attaches as soon as its launch binds it, before the launch settles.
        self.get_raw(key, worktree).map(|b| PaneBinding {
            terminal_id: b.terminal_id,
            generation: b.gen,
            cwd: b.cwd,
        })
    }

    fn pending(&self, key: &str, worktree: &str) -> bool {
        SessionMap::pending(self, key, worktree)
    }

    fn changes(&self) -> BoxStream<'static, (String, String)> {
        self.subscribe().boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_demo::panes::{demo_feed, demo_terminal};
    use keitora_surfaces::pane_source::contract::{self, FeedRig, StaticRig};
    use keitora_surfaces::World;

    /// The live map as a feed rig, changed as the launcher changes it.
    #[derive(Default)]
    struct MapRig(SessionMap);

    impl FeedRig for MapRig {
        fn feed(&self) -> Arc<dyn BindingFeed> {
            Arc::new(self.0.clone())
        }
        fn bind(&self, key: &str, worktree: &str, terminal_id: &str) -> u64 {
            let pane = HostPane {
                pane_id: format!("p-{terminal_id}"),
                terminal_id: terminal_id.to_string(),
            };
            self.0.bind(key, worktree, pane, "proj".into(), "proj")
        }
        fn unbind(&self, key: &str, worktree: &str) {
            self.0.unbind(key, worktree);
        }
        fn set_pending(&self, key: &str, worktree: &str, pending: bool) {
            self.0.set_pending(key, worktree, pending);
        }
    }

    #[test]
    fn the_session_map_keeps_the_feed_contract() {
        assert_eq!(contract::transcript(&MapRig::default()), contract::EXPECTED);
    }

    #[test]
    fn demo_feed_and_live_feed_agree() {
        // The same world, as the Demo feed binds it and as the live map would after
        // launching each of its sessions on its Demo terminal.
        let world = World::standard();
        let demo = demo_feed(&world);
        let live = SessionMap::default();
        for s in &world.sessions {
            let pane = HostPane {
                pane_id: format!("p-{}", s.worktree),
                terminal_id: demo_terminal(&s.key, &s.worktree),
            };
            live.bind(
                &s.key,
                &s.worktree,
                pane,
                PathBuf::from(&s.worktree),
                &s.key,
            );
        }
        assert!(!world.sessions.is_empty());
        for s in &world.sessions {
            let lane = format!("{}/{}", s.key, s.worktree);
            assert_eq!(
                BindingFeed::binding(&live, &s.key, &s.worktree),
                demo.binding(&s.key, &s.worktree),
                "{lane}"
            );
            assert_eq!(
                BindingFeed::pending(&live, &s.key, &s.worktree),
                demo.pending(&s.key, &s.worktree),
                "{lane}"
            );
        }
        // And a pane source over either reads the same through one scripted run.
        let demo_off = StaticRig(demo_feed(&World::standard().without_server()));
        assert_eq!(
            contract::transcript(&MapRig::default()),
            contract::transcript(&demo_off)
        );
    }

    fn pane(n: u32) -> HostPane {
        HostPane {
            pane_id: format!("p{n}"),
            terminal_id: format!("t{n}"),
        }
    }

    #[test]
    fn every_bind_bumps_the_generation_and_tells_subscribers() {
        let map = SessionMap::default();
        let mut rx = map.subscribe();
        assert_eq!(
            map.bind("proj", "alpha", pane(1), "C:/x".into(), "proj-core"),
            1
        );
        assert_eq!(
            map.bind("proj", "alpha", pane(2), "C:/x".into(), "proj-core"),
            2
        );
        assert_eq!(
            map.bind("proj", "bravo", pane(3), "C:/x".into(), "proj-core"),
            1
        );
        assert_eq!(map.get("proj", "alpha").unwrap().pane_id, "p2");
        assert_eq!(map.len(), 2);
        assert_eq!(map.unbind("proj", "alpha").unwrap().gen, 2);
        assert!(map.unbind("proj", "alpha").is_none());
        map.clear();
        assert!(map.is_empty());
        let mut heard = Vec::new();
        while let Ok(k) = rx.try_recv() {
            heard.push(k.1);
        }
        assert_eq!(heard, ["alpha", "alpha", "bravo", "alpha", "bravo"]);
        // A launch under way is visible until it settles.
        map.set_pending("proj", "alpha", true);
        assert!(map.pending("proj", "alpha"));
        map.set_pending("proj", "alpha", false);
        assert!(!map.pending("proj", "alpha"));
    }

    #[test]
    fn a_launch_starting_or_settling_tells_subscribers() {
        let map = SessionMap::default();
        let mut rx = map.subscribe();
        map.set_pending("proj", "alpha", true);
        map.set_pending("proj", "alpha", false);
        // Settling twice is one change.
        map.set_pending("proj", "alpha", false);
        map.settled("proj", "bravo");
        let mut heard = Vec::new();
        while let Ok(k) = rx.try_recv() {
            heard.push(k.1);
        }
        assert_eq!(heard, ["alpha", "alpha", "bravo"]);
    }

    #[test]
    fn reads_leave_out_a_lane_whose_launch_is_under_way_unless_raw() {
        let map = SessionMap::default();
        map.bind("proj", "alpha", pane(1), "C:/x".into(), "proj-core");
        map.bind("proj", "bravo", pane(2), "C:/x".into(), "proj-core");
        let names = |v: Vec<((String, String), Binding)>| -> Vec<String> {
            v.into_iter().map(|((_, wt), _)| wt).collect()
        };
        assert_eq!(map.get("proj", "alpha").unwrap().pane_id, "p1");
        assert_eq!(names(map.all()), ["alpha", "bravo"]);
        map.set_pending("proj", "alpha", true);
        // The raw reads still see the binding; the others act as if it had none.
        assert_eq!(map.get_raw("proj", "alpha").unwrap().pane_id, "p1");
        assert_eq!(names(map.all_raw()), ["alpha", "bravo"]);
        assert!(map.get("proj", "alpha").is_none());
        assert_eq!(map.get("proj", "bravo").unwrap().pane_id, "p2");
        assert_eq!(names(map.all()), ["bravo"]);
        // A pending lane with no binding stays absent either way.
        map.set_pending("proj", "charlie", true);
        assert!(map.get("proj", "charlie").is_none());
        map.set_pending("proj", "alpha", false);
        assert_eq!(map.get("proj", "alpha").unwrap().pane_id, "p1");
        assert_eq!(names(map.all()), ["alpha", "bravo"]);
    }
}
