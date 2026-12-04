//! How a launch came back, in words (`resumeNotice.ts`): the dim line a pane shows after
//! the backend resumed (or could not resume) a conversation.

use keitora_surfaces::ResumeOutcome;

/// What the agent came back as, in words (no surrounding dashes).
fn outcome_words(outcome: ResumeOutcome) -> &'static str {
    match outcome {
        ResumeOutcome::Resumed => "resumed previous conversation",
        ResumeOutcome::Continued => "continued most recent conversation",
        ResumeOutcome::Fresh => "started a new conversation",
    }
}

/// The notice line for a launch that came back as `outcome`, or `None` when there is
/// nothing to say (a plain fresh start).
pub fn resume_notice_line(outcome: ResumeOutcome, fell_back: bool) -> Option<String> {
    let words = outcome_words(outcome);
    if fell_back {
        return Some(format!(
            "\u{2014} could not resume that session; {words} \u{2014}"
        ));
    }
    if outcome == ResumeOutcome::Fresh {
        return None;
    }
    Some(format!("\u{2014} {words} \u{2014}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ResumeOutcome::{Continued, Fresh, Resumed};

    #[test]
    fn every_outcome_without_a_fallback() {
        assert_eq!(
            resume_notice_line(Resumed, false).as_deref(),
            Some("\u{2014} resumed previous conversation \u{2014}")
        );
        assert_eq!(
            resume_notice_line(Continued, false).as_deref(),
            Some("\u{2014} continued most recent conversation \u{2014}")
        );
        assert_eq!(
            resume_notice_line(Fresh, false),
            None,
            "a plain fresh start"
        );
    }

    #[test]
    fn every_outcome_after_a_fallback() {
        assert_eq!(
            resume_notice_line(Fresh, true).as_deref(),
            Some("\u{2014} could not resume that session; started a new conversation \u{2014}")
        );
        assert_eq!(
            resume_notice_line(Continued, true).as_deref(),
            Some(
                "\u{2014} could not resume that session; continued most recent conversation \u{2014}"
            )
        );
        assert_eq!(
            resume_notice_line(Resumed, true).as_deref(),
            Some("\u{2014} could not resume that session; resumed previous conversation \u{2014}")
        );
    }

    #[test]
    fn the_dashes_are_react_s_em_dashes() {
        let line = resume_notice_line(Resumed, false).unwrap();
        assert!(line.starts_with("— ") && line.ends_with(" —"), "{line}");
    }
}
