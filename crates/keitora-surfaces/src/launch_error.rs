//! The backend's launch-error wording the pane reads: the CLI-update-screen token and the
//! spawn-failed copy (`src/lib/transferPhase.ts` `spawnFailedCopy`,
//! `src/lib/agentUpdates.ts` `updatePromptCliOf`).

use crate::providers::{cli_binary, cli_title, parse_cli_kind};
use crate::types::CliKind;

/// The error a launch fails with when the CLI stopped on its own update screen
/// (`AgentUpdatePrompt: <cli>`).
pub const UPDATE_PROMPT_TOKEN: &str = "AgentUpdatePrompt";

/// The CLI a launch error says stopped on its update screen.
pub fn update_prompt_cli_of(error: &str) -> Option<CliKind> {
    let named = error.strip_prefix(UPDATE_PROMPT_TOKEN)?;
    let named = named.trim_start();
    let named = named.strip_prefix(':').unwrap_or(named).trim();
    parse_cli_kind(Some(named))
}

/// The screen's message and detail line for a launch of `cli` that failed with `error`. A
/// failure line that already names the CLI ("claude did not start: …") is the message as it
/// is; a launch stopped by the CLI's update screen gets its own line; any other error goes to
/// the detail line under the generic one.
pub fn spawn_failed_copy(cli: CliKind, error: Option<&str>) -> (String, Option<String>) {
    let generic = format!("Failed to launch {} — is it on PATH?", cli_binary(cli));
    let Some(error) = error.filter(|e| !e.is_empty()) else {
        return (generic, None);
    };
    if let Some(prompted) = update_prompt_cli_of(error) {
        return (
            format!("{} wants to update before it starts", cli_title(prompted)),
            None,
        );
    }
    if error.starts_with(&format!("{} did not start", cli_binary(cli))) {
        return (error.to_string(), None);
    }
    (generic, Some(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_prompt_names_its_cli() {
        assert_eq!(
            update_prompt_cli_of("AgentUpdatePrompt: codex"),
            Some(CliKind::Codex)
        );
        assert_eq!(
            update_prompt_cli_of("AgentUpdatePrompt:claude"),
            Some(CliKind::Claude)
        );
        assert_eq!(
            update_prompt_cli_of("AgentUpdatePrompt codex"),
            Some(CliKind::Codex)
        );
        assert_eq!(update_prompt_cli_of("AgentUpdatePrompt: nope"), None);
        assert_eq!(update_prompt_cli_of("codex did not start"), None);
    }

    #[test]
    fn the_copy_names_the_cli_and_keeps_a_failure_line_that_already_does() {
        assert_eq!(
            spawn_failed_copy(CliKind::Claude, None),
            ("Failed to launch claude — is it on PATH?".into(), None)
        );
        assert_eq!(
            spawn_failed_copy(CliKind::Antigravity, Some("")),
            ("Failed to launch agy — is it on PATH?".into(), None)
        );
        let did_not = "codex did not start: timed out (tried: fresh)";
        assert_eq!(
            spawn_failed_copy(CliKind::Codex, Some(did_not)),
            (did_not.into(), None)
        );
        assert_eq!(
            spawn_failed_copy(CliKind::Claude, Some("AgentUpdatePrompt: codex")),
            ("Codex wants to update before it starts".into(), None)
        );
        assert_eq!(
            spawn_failed_copy(CliKind::Claude, Some("the server is down")),
            (
                "Failed to launch claude — is it on PATH?".into(),
                Some("the server is down".into())
            )
        );
        // Another CLI's failure line is a detail, not this one's message.
        assert_eq!(
            spawn_failed_copy(CliKind::Claude, Some(did_not))
                .1
                .as_deref(),
            Some(did_not)
        );
    }
}
