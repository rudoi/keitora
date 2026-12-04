use keitora_live::migrate::journal::Unmatched;

use super::*;

fn every() -> Applies {
    Applies {
        mac: true,
        plain: true,
        installed: true,
        local: true,
        primary: true,
        host_ok: true,
        real: true,
    }
}

#[test]
fn the_move_applies_only_when_every_condition_holds() {
    assert!(every().all());
    let offs: [fn(&mut Applies); 7] = [
        |a| a.mac = false,
        |a| a.plain = false,
        |a| a.installed = false,
        |a| a.local = false,
        |a| a.primary = false,
        |a| a.host_ok = false,
        |a| a.real = false,
    ];
    for off in offs {
        let mut a = every();
        off(&mut a);
        assert!(!a.all(), "{a:?}");
    }
}

fn questions() -> [Question; 4] {
    [
        Question::OldAppOpen,
        Question::Unmatched("shell in /x".into()),
        Question::RestartOld(3),
        Question::ProcessLeft("node (PID 42)".into()),
    ]
}

#[test]
fn cancel_escape_and_enter_leave_everything_alone() {
    // Escape, the backdrop and Enter (which presses Cancel) all give Cancel.
    for q in questions() {
        assert_eq!(answer(&q, Choice::Cancel), Answer::No, "{q:?}");
        assert_eq!(answer(&q, Choice::Confirm), Answer::Yes, "{q:?}");
    }
    let restart = Question::RestartOld(3);
    assert_eq!(answer(&restart, Choice::Alt), Answer::Never);
    assert_eq!(answer(&Question::OldAppOpen, Choice::Alt), Answer::No);
    assert_eq!(restart_answer(Answer::No), RestartAnswer::NotNow);
    assert_eq!(restart_answer(Answer::Never), RestartAnswer::Never);
    assert_eq!(restart_answer(Answer::Yes), RestartAnswer::Restart);
}

#[test]
fn every_question_says_what_it_is_about() {
    for q in questions() {
        let o = options(&q);
        assert!(!o.title.is_empty() && !o.confirm_label.is_empty());
        match &q {
            Question::Unmatched(l) => {
                assert!(o.body.contains(l.as_str()));
                assert_eq!(o.cancel_label.as_ref(), "Leave everything running");
            }
            Question::RestartOld(_) => {
                assert!(o.body.contains('3'));
                assert_eq!(
                    o.alt_label.as_ref().map(|s| s.as_ref()),
                    Some("Don't ask again")
                );
            }
            Question::ProcessLeft(w) => {
                assert!(o.body.contains(w.as_str()) && o.body.contains("did not stop it"));
                // Cancel ends this move; the next start tries again.
                assert_eq!(o.cancel_label.as_ref(), "Stop for now");
                assert!(o.body.contains("next time it starts"));
            }
            Question::OldAppOpen => assert!(o.alt_label.is_none()),
        }
    }
}

#[test]
fn the_list_names_each_terminal_and_its_folder() {
    let u = |what: &str, folder: &str| Unmatched {
        pane_id: "p".into(),
        folder: folder.into(),
        what: what.into(),
    };
    let plan = Plan {
        sessions: Vec::new(),
        unmatched: vec![
            u("shell", "/Users/me/scratch"),
            u("claude", "/Users/me/old"),
        ],
        closing: vec![u("codex", "/Users/me/proj")],
    };
    assert_eq!(
        unmatched_list(&plan),
        "shell in /Users/me/scratch\nclaude in /Users/me/old\ncodex in /Users/me/proj (you had ended it)"
    );
}

#[test]
fn the_end_says_how_it_went() {
    assert_eq!(outcome_text(&Outcome::Done, 0), None);
    assert_eq!(
        outcome_text(&Outcome::Done, 1),
        Some(("1 session moved.".into(), false))
    );
    assert_eq!(
        outcome_text(&Outcome::Done, 4),
        Some(("4 sessions moved.".into(), false))
    );
    let (left, bad) = outcome_text(&Outcome::LeftAlone("why".into()), 0).unwrap();
    assert!(bad && left.contains("(why)") && left.contains("left as they were"));
    let (stuck, bad) = outcome_text(&Outcome::Stuck("w".into()), 0).unwrap();
    assert!(bad && stuck.contains("next start"));
}
