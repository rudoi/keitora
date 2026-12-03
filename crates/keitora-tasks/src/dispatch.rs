//! Pure rendering for custom dispatch steps, plus the pure dispatch preconditions
//! ([`task_refusal`], [`session_refusal`]) that a CLI dispatch request is checked
//! against.
//!
//! A dispatched task's prompt lines (configured in `[dispatch].steps`, see
//! [`crate::DispatchConfig`]) are templates with a fixed placeholder set. This
//! module turns a template + a [`DispatchContext`] into the final text
//! ([`interpolate`], [`render_steps`]), and holds the injection's shared decisions: the
//! step loop over an app's own line writer ([`inject_steps`]), its timing
//! ([`SUBMIT_DELAY`], [`INTER_STEP_DELAY`]) and what its result means for the audit log
//! and the caller ([`injection_outcome`]). It is deliberately app-free and fully
//! unit-tested; the app supplies the writer into its own
//! sessions.

use std::time::Duration;

use crate::{Task, TaskWithDeps};

/// Pause between a step's text and its submit byte. The pause matters: a contiguous
/// `text\r` burst reads to the TUI as a paste (embedded newline, no submit), so the Enter
/// must arrive as a distinct, later keystroke. Empirically tunable; raise it if the TUI
/// still fails to submit.
pub const SUBMIT_DELAY: Duration = Duration::from_millis(60);

/// Delay between dispatch steps so the target TUI finishes processing one submitted line
/// before the next arrives. Empirically tunable.
pub const INTER_STEP_DELAY: Duration = Duration::from_millis(80);

/// The detail recorded when a dispatch found the worktree's session terminated: how to
/// recover.
pub const TERMINATED_DETAIL: &str = "session is terminated; launch it to dispatch";

/// Why a dispatch into `worktree` is refused while a transfer or switch runs in it
/// (before anything is reserved).
pub fn transfer_refusal(worktree: &str) -> String {
    format!(
        "a transfer or switch is in progress for worktree `{worktree}`; try again when it finishes"
    )
}

/// How old a pending CLI dispatch request may be before the app refuses it rather than
/// acting on it: a request made while the app was closed shouldn't fire whenever it next
/// opens.
pub const REQUEST_MAX_AGE_SECS: i64 = 600;

/// Pure: why a CLI dispatch request for `task_id` onto `worktree` (whose session is in
/// `state`) must be refused before anything is reserved, or `None` to go ahead.
/// `configured` is the project's worktree list; an empty list doesn't restrict. Task-side,
/// these are the board's lane checks; session-side, only an idle session passes.
pub fn request_refusal(
    task: Option<&TaskWithDeps>,
    task_id: i64,
    worktree: &str,
    configured: &[String],
    state: &str,
) -> Option<String> {
    if let Some(reason) = unknown_worktree_refusal(worktree, configured) {
        return Some(reason);
    }
    let Some(task) = task else {
        return Some(format!("task #{task_id} not found"));
    };
    task_refusal(task, worktree).or_else(|| session_refusal(state, worktree))
}

/// A request's refusal for a session whose status is stale (`link` names herdr's link).
pub fn stale_refusal(worktree: &str, link: &str) -> String {
    format!("@{worktree}: herdr status is stale ({link}); try again shortly")
}

/// A request's refusal for an agent not ready for input yet (`why`: `starting`,
/// `settling`, `a send to it is still settling`, ...).
pub fn not_ready_refusal(worktree: &str, why: &str) -> String {
    format!("@{worktree} is not ready for input yet ({why}); try again shortly")
}

/// Pure: the refusal reason for a request whose inject sent nothing. `detail` is the
/// write error (may be empty); `reserved_before` says the card was already queued on that
/// lane, so it stays there rather than being released.
pub fn request_miss_reason(worktree: &str, detail: &str, reserved_before: bool) -> String {
    let why = if detail.is_empty() {
        String::new()
    } else {
        format!(" ({detail})")
    };
    let left = if reserved_before {
        "it stays queued on the board as before"
    } else {
        "nothing is left reserved"
    };
    format!("could not send to @{worktree}{why}; {left}")
}

/// Pure: the `(status, reason)` a dispatch request resolves to, from its apply result
/// (`Ok((dispatched, reason))`, or the refusal). An inject (or an idempotent re-apply) is
/// `applied`; anything else is `refused`: an error (nothing was reserved) or an inject that
/// sent nothing (its reserve was undone).
pub fn request_outcome(result: Result<(bool, Option<String>), String>) -> (&'static str, String) {
    match result {
        Ok((true, reason)) => ("applied", reason.unwrap_or_default()),
        Ok((false, reason)) => (
            "refused",
            reason.unwrap_or_else(|| "nothing was sent".to_string()),
        ),
        Err(e) => ("refused", e),
    }
}

/// Pure: map every control char (incl. ESC, BEL, newline, tab) to a space, THEN
/// collapse whitespace runs — so an interpolated title/description can't submit the
/// line early or smuggle an escape sequence. `split_whitespace` alone leaves
/// non-whitespace C0 controls like ESC intact, hence the explicit map first.
pub fn collapse(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pure: Keitora's built-in dispatch prompt, used when no custom `[dispatch].steps`
/// are configured. The submit byte is appended separately at injection time.
pub fn default_line(ctx: &DispatchContext) -> String {
    let id = ctx.task.id;
    format!(
        "Please pick up Keitora task #{id}. Run `./keitora task claim {id}` to claim it, then implement it: {title}. {desc}. When finished, run `./keitora task done {id}`.",
        title = ctx.task.title,
        desc = ctx.task.description,
    )
}

/// Pure: the ordered lines to inject for a dispatch, given the already-selected per-CLI
/// step list ([`crate::DispatchConfig::steps_for`]). It carries no CLI-awareness itself.
/// Each step is interpolated against `ctx`, then control-char/whitespace collapsed, and
/// lines that render empty are dropped (no blank submits). If nothing remains — no steps
/// configured, or every configured step rendered blank — falls back to the built-in
/// [`default_line`], so a dispatch ALWAYS injects at least one line (a misconfigured
/// all-blank list can't silently produce a no-op that still reports success). The submit
/// byte is appended per line at injection time, NOT here.
pub fn render_steps(steps: &[String], ctx: &DispatchContext) -> Vec<String> {
    let rendered: Vec<String> = steps
        .iter()
        .map(|s| collapse(&interpolate(s, ctx)))
        .filter(|l| !l.is_empty())
        .collect();
    if rendered.is_empty() {
        vec![collapse(&default_line(ctx))]
    } else {
        rendered
    }
}

/// Inject each rendered step through `write` (which types one line and submits it),
/// sleeping `inter_step` between steps. Returns the AUTHORITATIVE final write result and
/// whether at least one step's text+submit reached the pane (`sent_any`). Stops at the
/// first failed step: nothing more should land.
pub fn inject_steps<E>(
    steps: &[String],
    inter_step: Duration,
    mut write: impl FnMut(&str) -> Result<(), E>,
) -> (Result<(), E>, bool) {
    let mut result: Result<(), E> = Ok(());
    let mut sent_any = false;
    for (i, line) in steps.iter().enumerate() {
        result = write(line);
        if result.is_err() {
            break;
        }
        sent_any = true; // text + submit reached the pane
        if i + 1 < steps.len() {
            std::thread::sleep(inter_step);
        }
    }
    (result, sent_any)
}

/// What an injection's final write result means: the dispatch audit decision to record,
/// whether the caller is told the task was dispatched, and why when it wasn't (or was only
/// partly).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injection {
    pub decision: &'static str,
    pub dispatched: bool,
    pub reason: Option<String>,
}

/// Pure: map an injection's final write result (`delivered`: the last step's text and
/// submit reached the pane) into the audit decision and the caller's answer. `sent_any`
/// records whether at least one earlier step reached the pane; `detail` is the write
/// error's text.
///
/// NB: the task is already reserved, so this NEVER yields an error (a retry would
/// re-inject). A partial inject reports `dispatched` (the agent has input and may be
/// acting); a clean miss reports `queued` (safe to retry).
pub fn injection_outcome(
    delivered: bool,
    sent_any: bool,
    worktree: &str,
    detail: &str,
) -> Injection {
    if delivered {
        return Injection {
            decision: "dispatched",
            dispatched: true,
            reason: None,
        };
    }
    if sent_any {
        // Partial: earlier lines already reached the pane (the agent may be acting).
        // Report dispatched so the caller doesn't re-dispatch; record for diagnostics.
        return Injection {
            decision: "dispatched",
            dispatched: true,
            reason: Some(format!("{worktree}: partially injected ({detail})")),
        };
    }
    // Nothing reached the pane: safe to leave reserved/queued for retry.
    Injection {
        decision: "queued",
        dispatched: false,
        reason: Some(format!(
            "{worktree}: reserved — could not inject ({detail})"
        )),
    }
}

/// Everything a dispatch step can interpolate: the reserved task plus the
/// worktree it is being dispatched into (authoritative — equals `assigned_to`
/// once the task is reserved, but passed explicitly so rendering never depends on
/// read-after-write ordering).
pub struct DispatchContext<'a> {
    pub task: &'a Task,
    pub worktree: &'a str,
}

/// The 4-digit zero-padded work number for a task id: `19` → `"0019"`. Ids with
/// more than four digits render at full width (`12345` → `"12345"`).
pub fn work_number(id: i64) -> String {
    format!("{id:04}")
}

pub use crate::rules::{queued_reason, unknown_worktree_refusal};

/// Substitute the fixed placeholder set into `template`:
///
/// | placeholder          | source                                |
/// |----------------------|---------------------------------------|
/// | `{task_number}`      | [`work_number`] of the task id        |
/// | `{task_id}`          | the raw task id                       |
/// | `{task_title}`       | the task title                        |
/// | `{task_description}` | the task description                  |
/// | `{branch}`           | the task branch, or `""` when unset   |
/// | `{worktree}`         | the dispatch target worktree          |
///
/// Unknown `{...}` tokens are left literal so templates can contain stray braces
/// without surprises. Substitution is SINGLE-PASS: a substituted value is appended
/// to the output and never re-scanned, so a task title/description that happens to
/// contain a placeholder token (e.g. a title literally `"{worktree}"`) is emitted
/// verbatim rather than being recursively expanded.
pub fn interpolate(template: &str, ctx: &DispatchContext) -> String {
    let resolve = |key: &str| -> Option<String> {
        Some(match key {
            "task_number" => work_number(ctx.task.id),
            "task_id" => ctx.task.id.to_string(),
            "task_title" => ctx.task.title.clone(),
            "task_description" => ctx.task.description.clone(),
            "branch" => ctx.task.branch.clone().unwrap_or_default(),
            "worktree" => ctx.worktree.to_string(),
            _ => return None,
        })
    };

    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        // Look for the matching close brace for this token.
        match rest[open + 1..].find('}') {
            Some(close_off) => {
                let close = open + 1 + close_off;
                let key = &rest[open + 1..close];
                match resolve(key) {
                    Some(val) => out.push_str(&val),
                    None => out.push_str(&rest[open..=close]), // unknown → literal
                }
                rest = &rest[close + 1..];
            }
            // Unbalanced `{` with no closing brace: emit the remainder verbatim.
            None => {
                out.push_str(&rest[open..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Pure: a dispatch is a redundant re-apply (skip the inject) iff the task is still
/// reserved to THIS worktree (open + assigned here) and its most recent dispatch
/// decision into this worktree was already `dispatched`.
pub fn already_dispatched(
    status: &str,
    assigned_to: Option<&str>,
    worktree: &str,
    latest_decision: Option<&str>,
) -> bool {
    status == "open" && assigned_to == Some(worktree) && latest_decision == Some("dispatched")
}

/// Pure: why `task` can't be dispatched onto `worktree`, judged from the task alone,
/// or `None` when it can. The task-side half of the board's lane rule (`decideLane`):
/// terminal and blocked cards are refused, and so is anything `assign` would reject
/// (backlog, active, reserved to another worktree), worded so a CLI caller knows what
/// to do. A task already reserved to `worktree` passes: re-dispatching it there sends
/// a card queued on that lane once the session is idle, and an already-sent one no-ops.
pub fn task_refusal(task: &TaskWithDeps, worktree: &str) -> Option<String> {
    let t = &task.task;
    let id = t.id;
    match t.status.as_str() {
        "done" | "cancelled" => return Some(format!("task #{id} is {}", t.status)),
        "backlog" => return Some(format!("task #{id} is in the backlog; reopen it first")),
        "active" => {
            let who = t.assigned_to.as_deref().unwrap_or("someone");
            return Some(format!("task #{id} is already active on @{who}"));
        }
        _ => {}
    }
    if !task.blocked_by.is_empty() {
        let ids = task
            .blocked_by
            .iter()
            .map(|b| format!("#{b}"))
            .collect::<Vec<_>>()
            .join(", ");
        return Some(format!("task #{id} is blocked by {ids}"));
    }
    match t.assigned_to.as_deref() {
        Some(other) if other != worktree => Some(format!(
            "task #{id} is reserved for @{other}; release it first"
        )),
        _ => None,
    }
}

/// Pure: why a session in `state` can't take a CLI dispatch, or `None` when it can.
/// Only an `idle` session takes one. A `busy` or `waiting` session is refused rather
/// than queued: the board's lanes are the queue, and a CLI request is a "send it now"
/// that either lands or doesn't. `offline` is refused too, since dispatch only types
/// into a live session and never starts one.
pub fn session_refusal(state: &str, worktree: &str) -> Option<String> {
    match state {
        "idle" => None,
        "busy" | "waiting" => Some(format!(
            "@{worktree} is {state}; dispatch only sends to an idle session (queue it on the board instead)"
        )),
        other => Some(format!(
            "@{worktree} is {other}; start its session first (dispatch never launches an agent)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> Task {
        Task {
            id: 19,
            title: "custom dispatch".to_string(),
            description: "wire it up".to_string(),
            status: "active".to_string(),
            priority: "high".to_string(),
            assigned_to: Some("sol".to_string()),
            created_by: None,
            tags: vec![],
            branch: Some("llm/user/keitora/0019".to_string()),
            pr_url: None,
            created_at: "2026-06-21".to_string(),
            updated_at: "2026-06-21".to_string(),
        }
    }

    #[test]
    fn work_number_pads_to_four_then_overflows() {
        assert_eq!(work_number(1), "0001");
        assert_eq!(work_number(19), "0019");
        assert_eq!(work_number(1234), "1234");
        assert_eq!(work_number(12345), "12345");
    }

    #[test]
    fn each_placeholder_substitutes() {
        let t = task();
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(interpolate("{task_number}", &ctx), "0019");
        assert_eq!(interpolate("{task_id}", &ctx), "19");
        assert_eq!(interpolate("{task_title}", &ctx), "custom dispatch");
        assert_eq!(interpolate("{task_description}", &ctx), "wire it up");
        assert_eq!(interpolate("{branch}", &ctx), "llm/user/keitora/0019");
        assert_eq!(interpolate("{worktree}", &ctx), "sol");
    }

    #[test]
    fn all_placeholders_in_one_template() {
        let t = task();
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(
            interpolate(
                "/workflow #{task_number} ({task_id}) {task_title} -> {worktree}",
                &ctx
            ),
            "/workflow #0019 (19) custom dispatch -> sol"
        );
    }

    #[test]
    fn branch_is_empty_when_none() {
        let mut t = task();
        t.branch = None;
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(interpolate("b=[{branch}]", &ctx), "b=[]");
    }

    #[test]
    fn unknown_token_left_literal_and_plain_text_unchanged() {
        let t = task();
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(interpolate("{nope} stays", &ctx), "{nope} stays");
        assert_eq!(interpolate("/clear", &ctx), "/clear");
    }

    #[test]
    fn substituted_values_are_not_re_expanded() {
        // A title that literally contains a placeholder token must be emitted
        // verbatim, NOT recursively expanded into the worktree/branch value.
        let mut t = task();
        t.title = "{worktree} and {branch}".to_string();
        t.branch = Some("BR".to_string());
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(
            interpolate("title={task_title}; wt={worktree}", &ctx),
            "title={worktree} and {branch}; wt=sol"
        );
    }

    #[test]
    fn unbalanced_open_brace_is_literal() {
        let t = task();
        let ctx = DispatchContext {
            task: &t,
            worktree: "sol",
        };
        assert_eq!(interpolate("a {task_id} b {oops", &ctx), "a 19 b {oops");
    }

    #[test]
    fn already_dispatched_truth_table() {
        // True ONLY when open + assigned to this worktree + latest decision == dispatched.
        assert!(already_dispatched(
            "open",
            Some("feng"),
            "feng",
            Some("dispatched")
        ));

        // Non-open status → false.
        assert!(!already_dispatched(
            "active",
            Some("feng"),
            "feng",
            Some("dispatched")
        ));
        assert!(!already_dispatched(
            "done",
            Some("feng"),
            "feng",
            Some("dispatched")
        ));

        // Wrong assignee → false.
        assert!(!already_dispatched(
            "open",
            Some("sayo"),
            "feng",
            Some("dispatched")
        ));

        // None assignee → false.
        assert!(!already_dispatched(
            "open",
            None,
            "feng",
            Some("dispatched")
        ));

        // Latest decision is not dispatched → false.
        assert!(!already_dispatched(
            "open",
            Some("feng"),
            "feng",
            Some("queued")
        ));
        assert!(!already_dispatched(
            "open",
            Some("feng"),
            "feng",
            Some("suggested")
        ));
        assert!(!already_dispatched("open", Some("feng"), "feng", None));
    }

    fn card(status: &str, assigned_to: Option<&str>, blocked_by: Vec<i64>) -> TaskWithDeps {
        let mut t = task();
        t.status = status.to_string();
        t.assigned_to = assigned_to.map(str::to_string);
        TaskWithDeps {
            task: t,
            blocked_by,
            blocks: vec![],
        }
    }

    #[test]
    fn task_refusal_passes_open_unassigned_and_reserved_here() {
        assert_eq!(task_refusal(&card("open", None, vec![]), "alpha"), None);
        // Reserved to this worktree: re-dispatch sends a queued task / no-ops a sent one.
        assert_eq!(
            task_refusal(&card("open", Some("alpha"), vec![]), "alpha"),
            None
        );
    }

    #[test]
    fn task_refusal_rejects_what_the_board_or_assign_would() {
        let refuse = |c: TaskWithDeps| task_refusal(&c, "alpha").expect("refused");
        assert_eq!(refuse(card("done", None, vec![])), "task #19 is done");
        assert_eq!(
            refuse(card("cancelled", None, vec![])),
            "task #19 is cancelled"
        );
        assert_eq!(
            refuse(card("backlog", None, vec![])),
            "task #19 is in the backlog; reopen it first"
        );
        assert_eq!(
            refuse(card("active", Some("bravo"), vec![])),
            "task #19 is already active on @bravo"
        );
        assert_eq!(
            refuse(card("open", None, vec![3, 4])),
            "task #19 is blocked by #3, #4"
        );
        assert_eq!(
            refuse(card("open", Some("bravo"), vec![])),
            "task #19 is reserved for @bravo; release it first"
        );
        // Terminal beats blocked, matching the board's order of checks.
        assert_eq!(refuse(card("done", None, vec![3])), "task #19 is done");
    }

    fn task_fixture(id: i64, title: &str, desc: &str) -> Task {
        let mut t = task();
        t.id = id;
        t.title = title.to_string();
        t.description = desc.to_string();
        t.branch = None;
        t
    }

    fn steps_of(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn render_steps_empty_config_uses_default_line() {
        let task = task_fixture(42, "Fix\tthe   parser", "It crashes\non  empty\n\ninput");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let steps = render_steps(&[], &ctx);
        assert_eq!(
            steps.len(),
            1,
            "empty config yields exactly the default line"
        );
        let line = &steps[0];
        // Embedded newlines/tabs/multi-spaces collapse to single spaces.
        assert!(
            line.contains("Fix the parser"),
            "title not collapsed: {line}"
        );
        assert!(
            line.contains("It crashes on empty input"),
            "desc not collapsed: {line}"
        );
        // Built-in claim/done guidance preserved.
        assert!(line.contains("./keitora task claim 42"));
        assert!(line.contains("./keitora task done 42"));
        // The submit byte is NOT carried in-band — it is written separately.
        assert!(
            !line.chars().any(|c| c.is_control()),
            "no control byte: {line:?}"
        );
    }

    #[test]
    fn the_default_line_is_the_desktop_apps_wording() {
        let task = task_fixture(7, "Fix it", "It broke");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        assert_eq!(
            render_steps(&[], &ctx),
            vec![
                "Please pick up Keitora task #7. Run `./keitora task claim 7` to claim it, then \
                 implement it: Fix it. It broke. When finished, run `./keitora task done 7`."
                    .to_string()
            ]
        );
    }

    #[test]
    fn render_steps_default_line_strips_control_bytes() {
        // ESC/ANSI in the title and a BEL in the desc must both be neutralised.
        let task = task_fixture(7, "a\u{1b}[31mb", "x\x07y");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let line = &render_steps(&[], &ctx)[0];
        assert!(line.contains("a [31mb"), "title: {line:?}");
        assert!(line.contains("x y"), "desc: {line:?}");
        assert!(!line.chars().any(|c| c.is_control()), "{line:?}");
    }

    #[test]
    fn render_steps_interpolates_configured_steps_in_order() {
        let task = task_fixture(19, "custom dispatch", "wire it up");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let steps = steps_of(&[
            "/clear",
            "/park",
            "/workflow pick up {task_number}: {task_title}",
        ]);
        assert_eq!(
            render_steps(&steps, &ctx),
            steps_of(&["/clear", "/park", "/workflow pick up 0019: custom dispatch"])
        );
    }

    #[test]
    fn render_steps_drops_blank_steps() {
        let task = task_fixture(1, "t", "d");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let steps = steps_of(&["/clear", "   ", "/park"]);
        assert_eq!(render_steps(&steps, &ctx), steps_of(&["/clear", "/park"]));
    }

    #[test]
    fn render_steps_all_blank_config_falls_back_to_default() {
        // A misconfigured all-blank list must NOT yield an empty injection (reported as a
        // successful no-op): it falls back to the built-in default line.
        let task = task_fixture(42, "the title", "the desc");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let steps = render_steps(&steps_of(&["   ", "\t"]), &ctx);
        assert_eq!(steps.len(), 1, "must fall back to one default line");
        assert!(
            steps[0].contains("./keitora task claim 42"),
            "{:?}",
            steps[0]
        );
    }

    #[test]
    fn render_steps_collapses_interpolated_control_chars() {
        let task = task_fixture(5, "line1\nline2\u{1b}[0m", "d");
        let ctx = DispatchContext {
            task: &task,
            worktree: "sol",
        };
        let line = &render_steps(&steps_of(&["go {task_title}"]), &ctx)[0];
        assert!(!line.chars().any(|c| c.is_control()), "{line:?}");
        assert!(line.starts_with("go line1 line2"), "collapsed: {line:?}");
    }

    #[test]
    fn inject_steps_writes_every_step_in_order() {
        let mut wrote = Vec::new();
        let steps = steps_of(&["/clear", "/go"]);
        let (result, sent_any) = inject_steps(&steps, Duration::ZERO, |l| {
            wrote.push(l.to_string());
            Ok::<(), String>(())
        });
        assert!(result.is_ok() && sent_any);
        assert_eq!(wrote, steps);
    }

    #[test]
    fn inject_steps_stops_at_the_first_failed_step() {
        let mut wrote = Vec::new();
        let (result, sent_any) = inject_steps(&steps_of(&["a", "b", "c"]), Duration::ZERO, |l| {
            wrote.push(l.to_string());
            if l == "b" {
                Err("gone")
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("gone"), "the failing step's result is final");
        assert!(sent_any, "step one reached the pane");
        assert_eq!(wrote, steps_of(&["a", "b"]), "step three never runs");

        let (result, sent_any) =
            inject_steps(&steps_of(&["a", "b"]), Duration::ZERO, |_| Err("down"));
        assert_eq!(result, Err("down"));
        assert!(!sent_any);
    }

    #[test]
    fn injection_outcome_never_fails_after_the_reserve() {
        assert_eq!(
            injection_outcome(true, true, "sayo", ""),
            Injection {
                decision: "dispatched",
                dispatched: true,
                reason: None
            }
        );
        assert_eq!(
            injection_outcome(false, true, "sayo", "gone"),
            Injection {
                decision: "dispatched",
                dispatched: true,
                reason: Some("sayo: partially injected (gone)".into())
            }
        );
        assert_eq!(
            injection_outcome(false, false, "sayo", TERMINATED_DETAIL),
            Injection {
                decision: "queued",
                dispatched: false,
                reason: Some(
                    "sayo: reserved — could not inject (session is terminated; launch it to dispatch)"
                        .into()
                )
            }
        );
    }

    #[test]
    fn request_refusal_checks_worktree_then_task_then_session() {
        let wts = vec!["alpha".to_string(), "bravo".to_string()];
        let open = card("open", None, vec![]);
        assert_eq!(
            request_refusal(Some(&open), 19, "alpha", &wts, "idle"),
            None
        );
        for state in ["busy", "waiting", "offline"] {
            let msg = request_refusal(Some(&open), 19, "alpha", &wts, state).expect(state);
            assert!(msg.starts_with(&format!("@alpha is {state}")), "{msg}");
        }
        assert_eq!(
            request_refusal(Some(&open), 19, "zulu", &wts, "idle"),
            Some("unknown worktree `zulu`; expected one of: alpha, bravo".to_string())
        );
        assert_eq!(
            request_refusal(None, 9, "alpha", &wts, "idle"),
            Some("task #9 not found".to_string())
        );
        assert_eq!(
            request_refusal(
                Some(&card("open", None, vec![2])),
                19,
                "alpha",
                &wts,
                "busy"
            ),
            Some("task #19 is blocked by #2".to_string()),
            "the task's refusal comes before the session's"
        );
        assert_eq!(request_refusal(Some(&open), 19, "zulu", &[], "idle"), None);
    }

    #[test]
    fn a_request_refuses_a_stale_or_unready_session_in_the_desktop_apps_words() {
        assert_eq!(
            stale_refusal("alpha", "recovering"),
            "@alpha: herdr status is stale (recovering); try again shortly"
        );
        assert_eq!(
            not_ready_refusal("alpha", "settling"),
            "@alpha is not ready for input yet (settling); try again shortly"
        );
    }

    #[test]
    fn request_miss_reason_says_what_was_left() {
        assert_eq!(
            request_miss_reason("alpha", "no live session", false),
            "could not send to @alpha (no live session); nothing is left reserved"
        );
        assert_eq!(
            request_miss_reason("alpha", "", true),
            "could not send to @alpha; it stays queued on the board as before"
        );
    }

    #[test]
    fn request_outcome_maps_apply_results() {
        assert_eq!(
            request_outcome(Ok((true, None))),
            ("applied", String::new())
        );
        assert_eq!(
            request_outcome(Ok((true, Some("already dispatched".into())))),
            ("applied", "already dispatched".to_string())
        );
        assert_eq!(
            request_outcome(Ok((false, Some("gone".into())))),
            ("refused", "gone".to_string())
        );
        assert_eq!(
            request_outcome(Ok((false, None))),
            ("refused", "nothing was sent".to_string())
        );
        assert_eq!(
            request_outcome(Err("task #5 is done".into())),
            ("refused", "task #5 is done".to_string())
        );
        assert_eq!(REQUEST_MAX_AGE_SECS, 600);
    }

    #[test]
    fn a_mid_transfer_worktree_is_refused_in_the_desktop_apps_words() {
        assert_eq!(
            transfer_refusal("alpha"),
            "a transfer or switch is in progress for worktree `alpha`; try again when it finishes"
        );
    }

    #[test]
    fn session_refusal_truth_table() {
        assert_eq!(session_refusal("idle", "alpha"), None);
        // Busy and waiting are refused, not queued: the board is the queue.
        for state in ["busy", "waiting"] {
            let msg = session_refusal(state, "alpha").expect("refused");
            assert!(msg.starts_with(&format!("@alpha is {state}")), "{msg}");
            assert!(msg.contains("only sends to an idle session"), "{msg}");
        }
        let msg = session_refusal("offline", "alpha").expect("refused");
        assert!(msg.starts_with("@alpha is offline"), "{msg}");
        assert!(session_refusal("", "alpha").is_some());
    }
}
