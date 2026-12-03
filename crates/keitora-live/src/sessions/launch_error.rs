//! How a launch that gave up fails, so the pane's spawn-failed screen (the app's
//! `focus::launch_failure`) reads it:
//!
//! - an agent that never started: `<cli> did not start: <reason> (tried: <a> -> <b> ...)`,
//!   the reason whitespace-collapsed, capped and kept clear of the screen's error tokens
//!   ([`clean_reason`]);
//! - an agent whose hooks could not be written before it started: `<cli> did not start:
//!   Keitora's hooks could not be written for <project>: <why>` (never run, so nothing
//!   tried);
//! - Codex parked on its own update screen: `AgentUpdatePrompt: codex`.

use keitora_core::launch_error::clean_reason;
use keitora_core::resume::ResumeDecision;
use keitora_surfaces::BackendError;
use keitora_tasks::CliKind;

/// The words between the CLI and the reason.
const DID_NOT_START: &str = " did not start: ";

/// The words between "did not start: " and the project when the hooks were not written.
const HOOKS_NOT_WRITTEN: &str = "Keitora's hooks could not be written for ";

/// The token the spawn-failed screen reads as an update screen.
const UPDATE_PROMPT: &str = "AgentUpdatePrompt";

/// Why a live launch gave up, as its launch record keeps it (the health check
/// `agent_start_refused` names it): the pane never showed the agent.
pub(crate) const START_NEVER_RAN: &str = "never_ran";
/// The agent was gone at once, with no weaker step left.
pub(crate) const START_EXITED_AT_ONCE: &str = "exited_at_once";
/// Codex stopped on its own update screen.
pub(crate) const START_UPDATE_PROMPT: &str = "update_prompt";
/// The server refused the run line.
pub(crate) const START_RUN_REFUSED: &str = "run_refused";

/// How a launch step reads in the tried list.
pub(crate) fn step_label(d: &ResumeDecision) -> String {
    match d {
        ResumeDecision::Resume { id, .. } => format!("resume {id}"),
        ResumeDecision::Continue => "continue".into(),
        ResumeDecision::Fresh => "fresh".into(),
    }
}

/// `cli` gave up after the steps in `tried`, the last for `reason`.
pub(crate) fn did_not_start(cli: CliKind, reason: &str, tried: &[String]) -> BackendError {
    BackendError::Unavailable(format!(
        "{}{DID_NOT_START}{} (tried: {})",
        cli.spec().binary,
        clean_reason(reason),
        tried.join(" -> ")
    ))
}

/// `cli` was never run: Keitora's hooks could not be written in its worktree of
/// `project`, for `why`.
pub(crate) fn hooks_not_written(cli: CliKind, project: &str, why: &str) -> BackendError {
    BackendError::Unavailable(format!(
        "{}{DID_NOT_START}{HOOKS_NOT_WRITTEN}{}: {}",
        cli.spec().binary,
        clean_reason(project),
        clean_reason(why)
    ))
}

/// `cli` stopped on its own update screen.
pub(crate) fn update_prompt(cli: CliKind) -> BackendError {
    BackendError::Failed(format!("{UPDATE_PROMPT}: {}", cli.spec().binary))
}

/// Whether `text` is a launch's "did not start" after its agent ran (recovery reads it as
/// a timeout); hooks that could not be written are not one (nothing ran, and nothing about
/// load).
pub(crate) fn is_did_not_start(text: &str) -> bool {
    text.split_once(DID_NOT_START).is_some_and(|(cli, rest)| {
        !rest.starts_with(HOOKS_NOT_WRITTEN) && CliKind::ALL.iter().any(|c| c.spec().binary == cli)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use keitora_core::launch_error::REASON_CAP;
    use keitora_surfaces::launch_error::{spawn_failed_copy, update_prompt_cli_of};
    use keitora_surfaces::CliKind as ModelCli;

    /// The screen's CLI for the backend's.
    fn model(cli: CliKind) -> ModelCli {
        match cli {
            CliKind::Claude => ModelCli::Claude,
            CliKind::Codex => ModelCli::Codex,
            CliKind::Antigravity => ModelCli::Antigravity,
        }
    }

    fn tried(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_launch_that_gave_up_names_the_cli_the_reason_and_every_step() {
        let e = did_not_start(
            CliKind::Codex,
            "the pane  never\nran D:/scratch/codex.exe",
            &tried(&["resume abc-1", "continue", "fresh"]),
        );
        assert_eq!(
            e,
            BackendError::Unavailable(
                "codex did not start: the pane never ran D:/scratch/codex.exe \
                 (tried: resume abc-1 -> continue -> fresh)"
                    .into()
            )
        );
        assert!(is_did_not_start(e.message()));
    }

    #[test]
    fn the_reason_is_capped_and_never_reads_as_an_error_token() {
        let e = did_not_start(
            CliKind::Claude,
            "AgentUpdatePrompt: codex Terminated Recovering",
            &tried(&["fresh"]),
        );
        let m = e.message();
        assert_eq!(
            m,
            "claude did not start: agentupdateprompt: codex terminated recovering \
             (tried: fresh)"
        );
        assert_eq!(update_prompt_cli_of(m), None);
        let long = "x".repeat(REASON_CAP + 50);
        let e = did_not_start(CliKind::Claude, &long, &tried(&["fresh"]));
        assert_eq!(
            e.message(),
            format!(
                "claude did not start: {} (tried: fresh)",
                "x".repeat(REASON_CAP)
            )
        );
    }

    #[test]
    fn the_steps_read_as_the_desktop_apps() {
        let resume = ResumeDecision::Resume {
            cli: CliKind::Claude,
            id: "abc-1".into(),
        };
        assert_eq!(step_label(&resume), "resume abc-1");
        assert_eq!(step_label(&ResumeDecision::Continue), "continue");
        assert_eq!(step_label(&ResumeDecision::Fresh), "fresh");
    }

    #[test]
    fn only_a_cli_s_did_not_start_reads_as_one() {
        assert!(is_did_not_start("agy did not start: x (tried: fresh)"));
        assert!(!is_did_not_start("the server is down"));
        assert!(!is_did_not_start("node did not start: x (tried: fresh)"));
        assert!(!is_did_not_start(update_prompt(CliKind::Codex).message()));
    }

    #[test]
    fn hooks_not_written_names_the_cli_and_project_and_is_no_timeout() {
        let e = hooks_not_written(
            CliKind::Codex,
            "proj-core",
            "D:/repos/proj/.claude/settings.local.json could not be\nread",
        );
        assert_eq!(
            e,
            BackendError::Unavailable(
                "codex did not start: Keitora's hooks could not be written for proj-core: \
                 D:/repos/proj/.claude/settings.local.json could not be read"
                    .into()
            )
        );
        assert!(!is_did_not_start(e.message()), "not a timeout");
        let e = hooks_not_written(CliKind::Claude, "proj", "Terminated");
        assert!(e.message().ends_with(": terminated"), "{}", e.message());
    }

    /// The contract with the spawn-failed screen: the backend's own errors, through the
    /// model's functions, give the CLI-named line and the update screen's line.
    #[test]
    fn the_spawn_failed_screen_reads_these_errors_as_the_desktop_apps() {
        for cli in [CliKind::Claude, CliKind::Codex] {
            let e = did_not_start(cli, "the pane never ran x", &tried(&["continue", "fresh"]));
            let (message, detail) = spawn_failed_copy(model(cli), Some(e.message()));
            assert_eq!(message, e.message(), "{cli:?}: the line as it is");
            assert_eq!(detail, None);
            assert_eq!(update_prompt_cli_of(e.message()), None);
            let e = hooks_not_written(cli, "proj", "no keitora binary was found");
            let (message, detail) = spawn_failed_copy(model(cli), Some(e.message()));
            assert_eq!(message, e.message(), "{cli:?}: CLI-named, as it is");
            assert_eq!(detail, None);
        }
        let e = update_prompt(CliKind::Codex);
        assert!(matches!(&e, BackendError::Failed(m) if m == "AgentUpdatePrompt: codex"));
        assert_eq!(update_prompt_cli_of(e.message()), Some(ModelCli::Codex));
        for cli in [ModelCli::Claude, ModelCli::Codex] {
            assert_eq!(
                spawn_failed_copy(cli, Some(e.message())),
                ("Codex wants to update before it starts".into(), None)
            );
        }
    }
}
