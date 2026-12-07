//! Recording one agent hook event: the turn's reply (when the event ends a turn) and
//! then the worktree's session row. The `keitora session` CLI and the Fake agents both
//! record through [`LocalStore::record_hook_event`], so the two cannot drift apart.

use crate::local_store::LocalStore;
use crate::{model, Error, Result};

/// What one agent hook reports about a worktree's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEvent<'a> {
    /// One of `SESSION_STATES`.
    pub state: &'a str,
    /// The agent session that sent the event, when its payload named one. Written to the
    /// session row and, with `reply`, to the reply row. `None` clears the stored id.
    pub session_id: Option<&'a str>,
    /// The finished turn, when the event ends one.
    pub reply: Option<HookReply<'a>>,
}

/// A turn's end: the reply text (the store truncates it to `SESSION_REPLY_MAX`) and the
/// agent's own id for the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookReply<'a> {
    pub message: &'a str,
    pub turn_id: Option<&'a str>,
}

impl LocalStore {
    /// Record `event` for `worktree`: the reply first (when `event.reply` is set), then the
    /// session row. Returns the reply's turn number when one was recorded, else `None`.
    ///
    /// An invalid state is rejected before anything is written. The reply goes first so a
    /// reader that sees the new state already sees the turn; the two writes are separate
    /// transactions, and a failed reply write leaves the session row untouched.
    pub fn record_hook_event(&self, worktree: &str, event: &HookEvent<'_>) -> Result<Option<i64>> {
        if !model::SESSION_STATES.contains(&event.state) {
            return Err(Error::Conflict(format!(
                "invalid session state: {}",
                event.state
            )));
        }
        let turn = match event.reply {
            Some(reply) => Some(self.session_reply_record_for_turn(
                worktree,
                reply.message,
                reply.turn_id,
                event.session_id,
            )?),
            None => None,
        };
        // A failed lookup records the state without a task rather than dropping the event.
        let current = self.active_task_id(worktree).ok().flatten();
        self.session_upsert_with_id(worktree, event.state, current, None, event.session_id)?;
        Ok(turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::TempDb;
    use crate::{SqliteBackend, TaskBackend};

    fn stop<'a>(message: &'a str, turn_id: Option<&'a str>, sid: Option<&'a str>) -> HookEvent<'a> {
        HookEvent {
            state: "idle",
            session_id: sid,
            reply: Some(HookReply { message, turn_id }),
        }
    }

    fn rows(ls: &LocalStore, table: &str) -> i64 {
        ls.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn reply_and_state_are_both_recorded() {
        let db = TempDb::new();
        let ls = db.open();
        let turn = ls
            .record_hook_event("alpha", &stop("done", Some("t1"), Some("s1")))
            .unwrap();
        assert_eq!(turn, Some(1));
        let reply = ls.session_reply_get("alpha").unwrap().unwrap();
        assert_eq!((reply.turn, reply.last_message.as_str()), (1, "done"));
        assert_eq!(
            ls.session_state_get("alpha").unwrap().as_deref(),
            Some("idle")
        );
        assert_eq!(ls.session_ids().unwrap()["alpha"], "s1");
    }

    #[test]
    fn invalid_state_writes_nothing() {
        let db = TempDb::new();
        let ls = db.open();
        let event = HookEvent {
            state: "bogus",
            ..stop("done", Some("t1"), Some("s1"))
        };
        assert!(matches!(
            ls.record_hook_event("alpha", &event).unwrap_err(),
            Error::Conflict(m) if m == "invalid session state: bogus"
        ));
        assert_eq!(rows(&ls, "session_replies"), 0, "no reply before the check");
        assert_eq!(rows(&ls, "worktree_sessions"), 0);
    }

    #[test]
    fn failed_reply_write_leaves_no_session_row() {
        let db = TempDb::new();
        let ls = db.open();
        ls.conn
            .execute_batch("DROP TABLE session_replies;")
            .unwrap();
        assert!(ls
            .record_hook_event("alpha", &stop("done", None, None))
            .is_err());
        assert_eq!(
            rows(&ls, "worktree_sessions"),
            0,
            "the state is written only after the reply"
        );
    }

    #[test]
    fn repeated_turn_id_does_not_bump() {
        let db = TempDb::new();
        let ls = db.open();
        let rec = |msg: &str, id: &str| {
            ls.record_hook_event("alpha", &stop(msg, Some(id), Some("s1")))
                .unwrap()
        };
        assert_eq!(rec("", "t1"), Some(1));
        assert_eq!(rec("filled", "t1"), Some(1), "a repeat keeps the turn");
        assert_eq!(
            ls.session_reply_get("alpha").unwrap().unwrap().last_message,
            "filled",
            "a non-empty repeat fills an empty message"
        );
        assert_eq!(rec("next", "t2"), Some(2));
        let reply = ls.session_reply_get("alpha").unwrap().unwrap();
        assert_eq!((reply.turn, reply.last_message.as_str()), (2, "next"));
    }

    #[tokio::test]
    async fn event_without_reply_only_writes_the_state() {
        let db = TempDb::new();
        let ls = db.open();
        let b = SqliteBackend::open(&db.path).unwrap();
        let t = b
            .create("alpha", "work", "", "normal", &[], None)
            .await
            .unwrap();
        b.claim(t.id, "alpha").await.unwrap();

        let event = HookEvent {
            state: "busy",
            session_id: Some("s1"),
            reply: None,
        };
        assert_eq!(ls.record_hook_event("alpha", &event).unwrap(), None);
        assert_eq!(ls.session_reply_get("alpha").unwrap(), None);
        assert_eq!(ls.session_ids().unwrap()["alpha"], "s1");
        let row = ls
            .sessions_list()
            .unwrap()
            .into_iter()
            .find(|s| s.worktree == "alpha")
            .unwrap();
        assert_eq!(row.state, "busy");
        assert_eq!(row.current_task_id, Some(t.id));
        assert_eq!(row.pid, None);
    }

    #[test]
    fn no_session_id_clears_the_stored_id() {
        let db = TempDb::new();
        let ls = db.open();
        let busy = |sid| HookEvent {
            state: "busy",
            session_id: sid,
            reply: None,
        };
        ls.record_hook_event("alpha", &busy(Some("s1"))).unwrap();
        assert_eq!(ls.session_ids().unwrap()["alpha"], "s1");
        ls.record_hook_event("alpha", &busy(None)).unwrap();
        assert!(ls.session_ids().unwrap().is_empty());
    }
}
