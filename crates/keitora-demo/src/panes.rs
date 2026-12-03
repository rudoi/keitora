//! The Demo world's sessions as a pane feed ([`demo_feed`]): what a
//! [`keitora_surfaces::pane_source::PaneSource`] reads in a demo run, as the live
//! backend's session map is in a real one.

use std::path::PathBuf;
use std::sync::Arc;

use keitora_surfaces::pane_source::StaticFeed;
use keitora_surfaces::World;

/// The terminal a Demo session's pane is named by: its lane, `<key>/<worktree>`.
pub fn demo_terminal(key: &str, worktree: &str) -> String {
    format!("{key}/{worktree}")
}

/// `world`'s sessions as a feed: with its server up, every session bound once, at generation
/// one, to its [`demo_terminal`], in a folder named for its worktree; with none, no session
/// runs. The caller changes it from there as the world moves.
pub fn demo_feed(world: &World) -> Arc<StaticFeed> {
    let feed = Arc::new(StaticFeed::new());
    if world.server {
        for s in &world.sessions {
            feed.bind(
                &s.key,
                &s.worktree,
                &demo_terminal(&s.key, &s.worktree),
                PathBuf::from(&s.worktree),
            );
        }
    }
    feed
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_surfaces::pane_source::contract;
    use keitora_surfaces::pane_source::BindingFeed;

    #[test]
    fn a_world_with_its_server_up_binds_each_session_once() {
        let feed = demo_feed(&World::standard());
        let b = feed.binding("proj", "alpha").unwrap();
        assert_eq!(b.terminal_id, "proj/alpha");
        assert_eq!(b.generation, 1);
        assert!(!feed.pending("proj", "alpha"));
        let off = World::standard().without_server();
        assert!(demo_feed(&off).binding("proj", "alpha").is_none());
    }

    #[test]
    fn the_demo_feed_keeps_the_feed_contract() {
        // A world whose server is down binds nothing: the contract starts from no session.
        let rig = contract::StaticRig(demo_feed(&World::standard().without_server()));
        assert_eq!(contract::transcript(&rig), contract::EXPECTED);
    }
}
