//! The drive views and the human's actions on a project's task store: each binding with
//! its pending brokered prompts, and release, take over and pause. Everything takes an
//! open [`LocalStore`]; finding a project's store is the host's job.
//!
//! - [`request`]: the gate-free helpers of the drive request runner.

use std::collections::HashMap;

use serde::Serialize;

use keitora_tasks::LocalStore;

pub mod prompt;
pub mod request;

/// A pending brokered prompt, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingPromptView {
    pub id: i64,
    /// `permission` or `question`.
    pub kind: String,
    pub tool_name: String,
    pub summary: String,
    pub created_at: String,
}

/// One drive binding with its pending prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DriveView {
    pub driven: String,
    pub driver: String,
    pub since: String,
    pub forced_from: Option<String>,
    pub paused: bool,
    pub escalate_after_s: i64,
    pub awaiting_turn: Option<i64>,
    pub pending: Vec<PendingPromptView>,
}

/// The project's drives, each with its live pending prompts.
pub fn drive_views(local: &LocalStore) -> Result<Vec<DriveView>, String> {
    let drives = local.drives_list().map_err(|e| e.to_string())?;
    let mut by_driven: HashMap<String, Vec<PendingPromptView>> = HashMap::new();
    for p in local
        .drive_prompts_pending(None, None)
        .map_err(|e| e.to_string())?
    {
        by_driven
            .entry(p.driven.clone())
            .or_default()
            .push(PendingPromptView {
                id: p.id,
                kind: p.kind,
                tool_name: p.tool_name,
                summary: p.summary,
                created_at: p.created_at,
            });
    }
    Ok(drives
        .into_iter()
        .map(|d| DriveView {
            pending: by_driven.remove(&d.driven).unwrap_or_default(),
            driven: d.driven,
            driver: d.driver,
            since: d.since,
            forced_from: d.forced_from,
            paused: d.paused,
            escalate_after_s: d.escalate_after_s,
            awaiting_turn: d.awaiting_turn,
        })
        .collect())
}

/// The human ends `driven`'s drive (its pending prompts go to the native dialog).
pub fn release(local: &LocalStore, driven: &str) -> Result<(), String> {
    local
        .drive_end(driven)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The human takes over `driven`'s pending prompts; returns how many.
pub fn take_over(local: &LocalStore, driven: &str) -> Result<u32, String> {
    local
        .drive_take_over(driven)
        .map(|n| n as u32)
        .map_err(|e| e.to_string())
}

/// The human pauses or resumes `driven`'s drive.
pub fn pause(local: &LocalStore, driven: &str, paused: bool) -> Result<(), String> {
    local
        .drive_set_paused(driven, paused)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use keitora_tasks::NewDrivePrompt;

    use super::*;

    /// A bare temp store with `alpha` driving `bravo`.
    struct Fx {
        _dir: tempfile::TempDir,
        db_path: String,
    }

    fn fixture() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("tasks.db").to_string_lossy().into_owned();
        LocalStore::open(&db_path)
            .unwrap()
            .drive_bind("alpha", "bravo", None, false)
            .unwrap();
        Fx { _dir: dir, db_path }
    }

    impl Fx {
        fn store(&self) -> LocalStore {
            LocalStore::open(&self.db_path).unwrap()
        }
        fn prompt(&self, wt: &str) -> i64 {
            self.store()
                .drive_prompt_insert(&NewDrivePrompt {
                    driven: wt.to_string(),
                    provider: "claude".to_string(),
                    kind: "permission".to_string(),
                    tool_name: "Bash".to_string(),
                    tool_input: "{}".to_string(),
                    summary: "ls".to_string(),
                    hook_pid: None,
                })
                .unwrap()
                .id
        }
    }

    #[test]
    fn drive_views_carry_pending_prompts() {
        let fx = fixture();
        fx.store()
            .drive_bind("alpha", "charlie", None, false)
            .unwrap();
        let p = fx.prompt("bravo");
        let views = drive_views(&fx.store()).unwrap();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].driven, "bravo");
        assert_eq!(views[0].driver, "alpha");
        assert_eq!(views[0].pending.len(), 1);
        assert_eq!(views[0].pending[0].id, p);
        assert_eq!(views[0].pending[0].kind, "permission");
        assert_eq!(views[0].pending[0].tool_name, "Bash");
        assert!(views[1].pending.is_empty());
        let v = serde_json::to_value(&views[0]).unwrap();
        for k in [
            "driven",
            "driver",
            "since",
            "forced_from",
            "paused",
            "escalate_after_s",
            "awaiting_turn",
            "pending",
        ] {
            assert!(v.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn take_over_counts_and_marks_prompts_for_the_human() {
        let fx = fixture();
        let p = fx.prompt("bravo");
        let local = fx.store();
        assert_eq!(take_over(&local, "bravo"), Ok(1));
        let row = local.drive_prompt_get(p).unwrap().unwrap();
        assert_eq!(row.status, "escalated");
        assert_eq!(row.decided_by.as_deref(), Some("human"));
        assert!(local.drive_get("bravo").unwrap().is_some(), "binding stays");
        assert_eq!(take_over(&local, "bravo"), Ok(0));
        assert_eq!(
            take_over(&local, "charlie"),
            Ok(0),
            "not driven is not an error"
        );
    }

    #[test]
    fn release_and_pause_escalate_pending_prompts() {
        let fx = fixture();
        let local = fx.store();
        let p = fx.prompt("bravo");
        pause(&local, "bravo", true).unwrap();
        let row = local.drive_prompt_get(p).unwrap().unwrap();
        assert_eq!(row.status, "escalated");
        assert!(local.drive_get("bravo").unwrap().unwrap().paused);
        pause(&local, "bravo", false).unwrap();

        let p = fx.prompt("bravo");
        release(&local, "bravo").unwrap();
        let row = local.drive_prompt_get(p).unwrap().unwrap();
        assert_eq!(row.status, "escalated");
        assert_eq!(row.decided_by.as_deref(), Some("system"));
        assert!(local.drive_get("bravo").unwrap().is_none());
        assert!(release(&local, "bravo").is_err(), "not driven");
        assert!(pause(&local, "bravo", true).is_err(), "not driven");
    }
}
