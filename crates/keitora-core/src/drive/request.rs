//! The gate-free helpers of the drive request runner: payload parsing, the read clamps
//! and cap, the common gates, and recording a request's outcome. The runner itself (its
//! send gate, the window events, the passes) lives with the host.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use keitora_tasks::dispatch::unknown_worktree_refusal;
use keitora_tasks::{
    Drive, DriveRequest, LocalStore, DRIVE_READ_LINES_DEFAULT, DRIVE_READ_LINES_MAX,
};

/// Prefix of a `read` result whose head was cut to fit the cap.
pub const TRUNCATED_MARKER: &str = "[... earlier output truncated ...]\n";

/// What a `drive://restart` asks of the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartMode {
    /// Kill the running session and start again (a `reset`).
    Reset,
    /// Start an agent that isn't running: launch a terminated session, spawn an ended
    /// one; a running one is left alone (a `wake`).
    Wake,
}

impl RestartMode {
    /// What the window failed to do, in a timeout message.
    pub fn verb(self) -> &'static str {
        match self {
            RestartMode::Reset => "restart",
            RestartMode::Wake => "wake",
        }
    }

    /// The request's name in a failure message.
    pub fn label(self) -> &'static str {
        match self {
            RestartMode::Reset => "reset",
            RestartMode::Wake => "wake",
        }
    }
}

/// How a request ends: `applied` with a result, or `refused` with a reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub status: &'static str,
    pub reason: String,
    pub result: String,
}

impl Outcome {
    pub fn applied(result: impl Into<String>) -> Self {
        Outcome {
            status: "applied",
            reason: String::new(),
            result: result.into(),
        }
    }

    pub fn refused(reason: impl Into<String>) -> Self {
        Outcome {
            status: "refused",
            reason: reason.into(),
            result: String::new(),
        }
    }

    /// A queued send put back to `pending` at the last moment; `reason` is why it waits.
    /// Never recorded on the row as an outcome.
    pub fn deferred(reason: impl Into<String>) -> Self {
        Outcome {
            status: "deferred",
            reason: reason.into(),
            result: String::new(),
        }
    }
}

/// A request's parsed payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// `wake`: start the agent first when it isn't running.
    Send {
        text: String,
        wake: bool,
    },
    Read {
        lines: u32,
    },
    /// A `reset` row: a fresh restart, or in wake mode a start of an agent that isn't
    /// running (resuming unless `fresh`).
    Restart {
        to: Option<String>,
        mode: RestartMode,
        fresh: bool,
    },
    Swap {
        to: String,
    },
}

#[derive(Deserialize)]
struct SendPayload {
    text: String,
    /// Absent on rows from a CLI that predates waking: never wake for those.
    #[serde(default)]
    wake: bool,
}

#[derive(Deserialize)]
struct ReadPayload {
    #[serde(default)]
    lines: Option<i64>,
}

#[derive(Deserialize)]
struct ResetPayload {
    #[serde(default)]
    to: Option<String>,
    /// `reset` (the default), or `wake` on a row from an older CLI that filed a wake
    /// as a reset.
    #[serde(default)]
    mode: Option<String>,
    /// Wake mode only: start a new conversation instead of resuming.
    #[serde(default)]
    fresh: bool,
}

#[derive(Deserialize)]
struct WakePayload {
    #[serde(default)]
    to: Option<String>,
    /// Start a new conversation instead of resuming.
    #[serde(default)]
    fresh: bool,
}

#[derive(Deserialize)]
struct SwapPayload {
    to: String,
}

fn bad_payload(e: serde_json::Error) -> String {
    format!("bad request payload: {e}")
}

/// Parse a row's payload for its kind.
pub fn parse_request(kind: &str, payload: &str) -> Result<Parsed, String> {
    match kind {
        "send" => serde_json::from_str::<SendPayload>(payload)
            .map(|p| Parsed::Send {
                text: p.text,
                wake: p.wake,
            })
            .map_err(bad_payload),
        "read" => serde_json::from_str::<ReadPayload>(payload)
            .map(|p| Parsed::Read {
                lines: clamp_lines(p.lines),
            })
            .map_err(bad_payload),
        "reset" => {
            let p = serde_json::from_str::<ResetPayload>(payload).map_err(bad_payload)?;
            let (mode, fresh) = match p.mode.as_deref() {
                None | Some("reset") => (RestartMode::Reset, true),
                Some("wake") => (RestartMode::Wake, p.fresh),
                Some(other) => return Err(format!("unknown reset mode `{other}`")),
            };
            Ok(Parsed::Restart {
                to: p.to,
                mode,
                fresh,
            })
        }
        "wake" => serde_json::from_str::<WakePayload>(payload)
            .map(|p| Parsed::Restart {
                to: p.to,
                mode: RestartMode::Wake,
                fresh: p.fresh,
            })
            .map_err(bad_payload),
        "swap" => serde_json::from_str::<SwapPayload>(payload)
            .map(|p| Parsed::Swap { to: p.to })
            .map_err(bad_payload),
        // Refused, never guessed at: a kind from a newer CLI.
        other => Err(format!("unknown request kind `{other}`")),
    }
}

/// History lines to read: the default when absent, clamped to the allowed range.
pub fn clamp_lines(lines: Option<i64>) -> u32 {
    lines
        .unwrap_or(DRIVE_READ_LINES_DEFAULT)
        .clamp(1, DRIVE_READ_LINES_MAX) as u32
}

/// Facts the common gates check, gathered after begin.
pub struct GateFacts<'a> {
    pub open: &'a HashSet<String>,
    pub configured: &'a [String],
    pub drive: Option<&'a Drive>,
    /// The transfer refusal text when the worktree is mid-transfer.
    pub transfer: Option<String>,
    pub terminated: bool,
}

/// Pure: the first common gate that refuses a request, in order. `read` is allowed on
/// a paused drive and during a transfer.
pub fn common_refusal(
    kind: &str,
    project: &str,
    worktree: &str,
    requested_by: &str,
    facts: &GateFacts<'_>,
) -> Option<String> {
    if !facts.open.contains(project) {
        return Some("project not open in Keitora".to_string());
    }
    if let Some(r) = unknown_worktree_refusal(worktree, facts.configured) {
        return Some(r);
    }
    let Some(drive) = facts.drive.filter(|d| d.driver == requested_by) else {
        return Some(format!("@{worktree} is not driven by @{requested_by}"));
    };
    let changes_pane = kind != "read";
    if changes_pane && drive.paused {
        return Some(format!(
            "drive of @{worktree} is paused; resume it before sending"
        ));
    }
    if changes_pane {
        if let Some(r) = &facts.transfer {
            return Some(r.clone());
        }
    }
    if facts.terminated {
        return Some(format!(
            "@{worktree} is terminated; launch it from the rail first"
        ));
    }
    None
}

/// Pure: keep at most the last `max` bytes of `text`, cut at a char boundary. A cut
/// text starts with [`TRUNCATED_MARKER`], which counts inside the cap.
pub fn tail_cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let budget = max.saturating_sub(TRUNCATED_MARKER.len());
    let mut start = text.len() - budget;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("{TRUNCATED_MARKER}{}", &text[start..])
}

/// Record `outcome` on request `req` of `project` and log it; a failed write is logged.
pub fn resolve_row(local: &LocalStore, req: &DriveRequest, project: &str, outcome: &Outcome) {
    log::info!(
        "drive request {} ({project}: {} @{} by @{}): {} {}",
        req.id,
        req.kind,
        req.worktree,
        req.requested_by,
        outcome.status,
        outcome.reason
    );
    if let Err(e) =
        local.drive_request_resolve(req.id, outcome.status, &outcome.reason, &outcome.result)
    {
        log::warn!("drive request {}: cannot record outcome: {e}", req.id);
    }
}

#[cfg(test)]
mod tests {
    use keitora_tasks::DRIVE_READ_RESULT_MAX;

    use super::*;

    #[test]
    fn payloads_parse_per_kind_and_bad_json_is_refused() {
        assert_eq!(
            parse_request("send", r#"{"text":"hi"}"#),
            Ok(Parsed::Send {
                text: "hi".into(),
                wake: false
            })
        );
        let reset = Parsed::Restart {
            to: None,
            mode: RestartMode::Reset,
            fresh: true,
        };
        assert_eq!(parse_request("reset", "{}"), Ok(reset.clone()));
        assert_eq!(
            parse_request("send", r#"{"text":"hi","wake":true}"#),
            Ok(Parsed::Send {
                text: "hi".into(),
                wake: true
            })
        );
        assert_eq!(parse_request("reset", r#"{"mode":"reset"}"#), Ok(reset));
        let woke = Parsed::Restart {
            to: None,
            mode: RestartMode::Wake,
            fresh: false,
        };
        assert_eq!(parse_request("wake", "{}"), Ok(woke.clone()));
        assert_eq!(
            parse_request("wake", r#"{"fresh":true,"to":"codex"}"#),
            Ok(Parsed::Restart {
                to: Some("codex".into()),
                mode: RestartMode::Wake,
                fresh: true
            })
        );
        // A row from an older CLI that filed a wake as a reset.
        assert_eq!(parse_request("reset", r#"{"mode":"wake"}"#), Ok(woke));
        assert_eq!(
            parse_request("reset", r#"{"mode":"wake","fresh":true,"to":"codex"}"#),
            Ok(Parsed::Restart {
                to: Some("codex".into()),
                mode: RestartMode::Wake,
                fresh: true
            })
        );
        assert_eq!(
            parse_request("reset", r#"{"mode":"nap"}"#),
            Err("unknown reset mode `nap`".to_string())
        );
        assert_eq!(
            parse_request("swap", r#"{"to":"codex"}"#),
            Ok(Parsed::Swap { to: "codex".into() })
        );
        for (kind, payload) in [
            ("send", "{"),
            ("send", "{}"),
            ("swap", "{}"),
            ("read", r#"{"lines":"x"}"#),
            ("wake", r#"{"fresh":"yes"}"#),
        ] {
            let e = parse_request(kind, payload).unwrap_err();
            assert!(
                e.starts_with("bad request payload: "),
                "{kind} {payload}: {e}"
            );
        }
        assert_eq!(
            parse_request("dance", "{}"),
            Err("unknown request kind `dance`".to_string())
        );
    }

    #[test]
    fn read_lines_default_and_clamp() {
        assert_eq!(clamp_lines(None), 200);
        assert_eq!(clamp_lines(Some(0)), 1);
        assert_eq!(clamp_lines(Some(-5)), 1);
        assert_eq!(clamp_lines(Some(50)), 50);
        assert_eq!(clamp_lines(Some(5000)), 2000);
        assert_eq!(
            parse_request("read", r#"{"lines":9999}"#),
            Ok(Parsed::Read { lines: 2000 })
        );
    }

    #[test]
    fn read_results_keep_the_tail_on_a_char_boundary() {
        assert_eq!(tail_cap("short", 64), "short");
        let text = format!("{}{}", "a".repeat(100), "é".repeat(50)); // 200 bytes
        let cut = tail_cap(&text, 60);
        assert!(cut.len() <= 60, "{}", cut.len());
        assert!(cut.starts_with(TRUNCATED_MARKER));
        assert!(cut.ends_with("éé"));
        assert!(text.ends_with(&cut[TRUNCATED_MARKER.len()..]));
        // The real cap.
        let big = "z".repeat(DRIVE_READ_RESULT_MAX * 2);
        let cut = tail_cap(&big, DRIVE_READ_RESULT_MAX);
        assert_eq!(cut.len(), DRIVE_READ_RESULT_MAX);
    }

    fn drive_row(driver: &str, paused: bool) -> Drive {
        Drive {
            driven: "bravo".into(),
            driver: driver.into(),
            since: "now".into(),
            forced_from: None,
            paused,
            escalate_after_s: 300,
            awaiting_turn: None,
        }
    }

    #[test]
    fn common_gates_refuse_in_order_with_exact_reasons() {
        let open: HashSet<String> = ["proj".to_string()].into();
        let configured = vec!["alpha".to_string(), "bravo".to_string()];
        let driven = drive_row("alpha", false);
        let paused = drive_row("alpha", true);
        let other = drive_row("charlie", false);
        let transfer = Some(
            "a transfer or switch is in progress for worktree `bravo`; try again when it finishes"
                .to_string(),
        );
        let check = |kind: &str,
                     project: &str,
                     wt: &str,
                     drive: Option<&Drive>,
                     transfer: Option<String>,
                     terminated: bool| {
            common_refusal(
                kind,
                project,
                wt,
                "alpha",
                &GateFacts {
                    open: &open,
                    configured: &configured,
                    drive,
                    transfer,
                    terminated,
                },
            )
        };
        assert_eq!(
            check("send", "proj", "bravo", Some(&driven), None, false),
            None
        );
        assert_eq!(
            check("send", "other-proj", "bravo", Some(&driven), None, false).unwrap(),
            "project not open in Keitora"
        );
        assert_eq!(
            check("send", "proj", "zulu", Some(&driven), None, false).unwrap(),
            "unknown worktree `zulu`; expected one of: alpha, bravo"
        );
        assert_eq!(
            check("send", "proj", "bravo", None, None, false).unwrap(),
            "@bravo is not driven by @alpha"
        );
        assert_eq!(
            check("send", "proj", "bravo", Some(&other), None, false).unwrap(),
            "@bravo is not driven by @alpha"
        );
        for kind in ["send", "reset", "swap"] {
            assert_eq!(
                check(kind, "proj", "bravo", Some(&paused), None, false).unwrap(),
                "drive of @bravo is paused; resume it before sending"
            );
            assert_eq!(
                check(
                    kind,
                    "proj",
                    "bravo",
                    Some(&driven),
                    transfer.clone(),
                    false
                ),
                transfer.clone()
            );
        }
        // A read is allowed while paused and mid-transfer.
        assert_eq!(
            check(
                "read",
                "proj",
                "bravo",
                Some(&paused),
                transfer.clone(),
                false
            ),
            None
        );
        for kind in ["send", "read", "reset", "swap"] {
            assert_eq!(
                check(kind, "proj", "bravo", Some(&driven), None, true).unwrap(),
                "@bravo is terminated; launch it from the rail first"
            );
        }
    }
}
