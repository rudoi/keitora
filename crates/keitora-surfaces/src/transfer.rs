//! The CLI transfer's wire types (`src/lib/transferPhase.ts`): the `transfer://progress`
//! payload, what a transfer produced and its mode.

use serde::{Deserialize, Serialize};

use crate::CliKind;

/// A `transfer://progress` phase.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TransferPhase {
    Preflight,
    StartingCodex,
    Initializing,
    Importing,
    AwaitingCompletion,
    ReadingLedger,
    Persisting,
    Cancelling,
}

/// The advisory `transfer://progress` payload.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub project: String,
    pub worktree: String,
    pub phase: TransferPhase,
    #[serde(default)]
    pub message: Option<String>,
    pub elapsed_ms: u64,
    pub deadline_ms: u64,
}

/// What a transfer or switch produced (`TransferOutcome`). React's `fresh.reason` code is
/// not ported: the UI reads only its text.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TransferOutcome {
    Imported { thread_id: String },
    Fresh { reason_text: String },
    Done,
    Cancelled,
    Switched { from: CliKind, to: CliKind },
}

/// The live Claude transcript a Claude to Codex transfer would import, as its confirm shows
/// it before the irreversible import starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferPreview {
    /// The transcript's full path, as the transfer is handed it once confirmed.
    pub path: String,
    /// Its file name, `<session id>.jsonl`.
    pub filename: String,
    /// When it was last written (RFC 3339): the newest is the one picked.
    pub mtime: String,
    /// The conversation's first line the user typed, cut for display.
    pub first_user_line: String,
}

/// A transfer carries the conversation over; a switch starts the new agent fresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransferMode {
    Transfer,
    Switch,
}

#[cfg(test)]
mod tests {
    use super::*;
    use CliKind::{Antigravity, Claude};

    fn switched() -> TransferOutcome {
        TransferOutcome::Switched {
            from: Claude,
            to: Antigravity,
        }
    }

    // Field names are camelCase and values snake_case, as the wire carries them.
    #[test]
    fn the_wire_types_read_the_backends_spelling() {
        let p: TransferProgress = serde_json::from_value(serde_json::json!({
            "project": "proj", "worktree": "alpha", "phase": "starting_codex",
            "message": null, "elapsedMs": 1500, "deadlineMs": 150000
        }))
        .unwrap();
        assert_eq!(p.phase, TransferPhase::StartingCodex);
        assert_eq!((p.elapsed_ms, p.deadline_ms), (1500, 150_000));
        let o: TransferOutcome = serde_json::from_value(serde_json::json!({
            "kind": "imported", "threadId": "t-1"
        }))
        .unwrap();
        assert_eq!(
            o,
            TransferOutcome::Imported {
                thread_id: "t-1".into()
            }
        );
        let f: TransferOutcome = serde_json::from_value(serde_json::json!({
            "kind": "fresh", "reason": {"kind": "other"}, "reasonText": "slow"
        }))
        .unwrap();
        assert_eq!(
            f,
            TransferOutcome::Fresh {
                reason_text: "slow".into()
            }
        );
        let s: TransferOutcome = serde_json::from_value(serde_json::json!({
            "kind": "switched", "from": "claude", "to": "antigravity"
        }))
        .unwrap();
        assert_eq!(s, switched());
    }
}
