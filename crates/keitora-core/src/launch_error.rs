//! `launch_error` — the free text a failed agent launch carries to the pane's spawn-failed
//! screen, kept clear of the exact tokens that screen reads as error kinds.

/// The most characters of a failure's reason a launch error quotes.
pub const REASON_CAP: usize = 300;

/// Lowercase the exact tokens the pane reads as spawn-error kinds (`Recovering`,
/// `Terminated`, `AgentUpdatePrompt`), so free text can never be mistaken for them.
pub(crate) fn sanitize_ui_tokens(text: &str) -> String {
    text.replace("Recovering", "recovering")
        .replace("Terminated", "terminated")
        .replace("AgentUpdatePrompt", "agentupdateprompt")
}

/// `text` as a launch error quotes it: whitespace-collapsed, capped at [`REASON_CAP`]
/// characters and clear of the pane's error tokens ([`sanitize_ui_tokens`]).
pub fn clean_reason(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = collapsed.chars().take(REASON_CAP).collect();
    sanitize_ui_tokens(&capped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_collapsed_capped_and_clear_of_the_error_tokens() {
        assert_eq!(
            clean_reason("  the pane\n never\tran  "),
            "the pane never ran"
        );
        assert_eq!(
            clean_reason("AgentUpdatePrompt: codex Terminated Recovering"),
            "agentupdateprompt: codex terminated recovering"
        );
        assert_eq!(sanitize_ui_tokens("RECOVERING"), "RECOVERING");
        let long = "é".repeat(REASON_CAP + 5);
        assert_eq!(clean_reason(&long).chars().count(), REASON_CAP);
    }
}
