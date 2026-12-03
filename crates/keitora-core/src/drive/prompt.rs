//! A drive `send`'s prompt as an app types it, and why a session can't take one now:
//! one place, so every caller refuses and types the same way.

use keitora_tasks::dispatch::collapse;
use keitora_tasks::DRIVE_SEND_TEXT_MAX;

/// A sanitised prompt: one line (submitted with `write_line`), or a block that keeps
/// its newlines (pasted, then submitted with a lone Enter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    Line(String),
    Block(String),
}

/// Pure: sanitise a `send` text. Line endings become `\n`; a single line is collapsed
/// (no control char can submit early or smuggle an escape); a multi-line text keeps
/// `\n` only (tabs become spaces, other controls are dropped).
pub fn sanitize_prompt(text: &str) -> Result<Prompt, String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.trim().is_empty() {
        return Err("empty prompt".to_string());
    }
    if text.len() > DRIVE_SEND_TEXT_MAX {
        return Err("prompt too long (max 32 KiB)".to_string());
    }
    let text = text.trim_end();
    if !text.contains('\n') {
        let line = collapse(text);
        if line.is_empty() {
            return Err("empty prompt".to_string());
        }
        return Ok(Prompt::Line(line));
    }
    let body: String = text
        .chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    let body = body.trim_end().to_string();
    if body.trim().is_empty() {
        return Err("empty prompt".to_string());
    }
    Ok(Prompt::Block(body))
}

/// Pure: why a `send` can't go to a session in `state`; `None` when idle. The
/// offline and busy texts end with `detail` (see [`refusal_detail`]), so the refusal
/// stored in the request says what each source saw.
pub fn state_refusal(state: &str, worktree: &str, detail: &str) -> Option<String> {
    match state {
        "idle" => None,
        "busy" => Some(format!(
            "@{worktree} is busy; send only goes to an idle session (use --queue to wait for \
             it) {detail}"
        )),
        "waiting" => Some(format!(
            "@{worktree} is waiting on a prompt; answer it first (or use --queue)"
        )),
        "offline" => Some(format!(
            "@{worktree} is offline; start its session first {detail}"
        )),
        other => Some(format!("@{worktree} is {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_collapsed_and_a_block_keeps_its_newlines() {
        assert_eq!(sanitize_prompt("go\r\n"), Ok(Prompt::Line("go".into())));
        assert_eq!(
            sanitize_prompt("first\r\nsecond\tthird\n"),
            Ok(Prompt::Block("first\nsecond third".into()))
        );
        assert!(sanitize_prompt("  ").is_err());
    }

    #[test]
    fn only_an_idle_session_takes_a_send() {
        assert_eq!(state_refusal("idle", "alpha", ""), None);
        assert!(state_refusal("busy", "alpha", "")
            .unwrap()
            .contains("--queue"));
    }
}
