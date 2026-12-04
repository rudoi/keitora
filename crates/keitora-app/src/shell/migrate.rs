//! The move from the old app, as the person sees it: its questions as dialogs, and how it
//! went as a toast. The move itself runs on its own thread in `keitora_live::migrate`.
// Only a Mac starts the move; its tests run everywhere.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use gpui_kit::SharedString;
use keitora_live::migrate::driver::RestartAnswer;
use keitora_live::migrate::machine::Outcome;
use keitora_live::migrate::matching::Plan;

use crate::dialog::confirm::{Choice, ConfirmOptions};

/// What a start needs for the move to run. Any one false and it never starts.
#[derive(Clone, Copy, Debug)]
pub struct Applies {
    pub mac: bool,
    /// Started plainly, not by a script or a test.
    pub plain: bool,
    pub installed: bool,
    /// The data is in the usual folder.
    pub local: bool,
    /// This is the one running copy of the app.
    pub primary: bool,
    /// The new terminal server is ready to start.
    pub host_ok: bool,
    /// The home has real projects.
    pub real: bool,
}

impl Applies {
    pub fn all(self) -> bool {
        let Applies {
            mac,
            plain,
            installed,
            local,
            primary,
            host_ok,
            real,
        } = self;
        mac && plain && installed && local && primary && host_ok && real
    }
}

/// One question the move asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    OldAppOpen,
    /// Some old terminals can't be reopened here; the list says which.
    Unmatched(String),
    /// The old server is gone; restart this many of its sessions?
    RestartOld(usize),
    /// A program under the old server still runs.
    ProcessLeft(String),
}

/// The person's answer. Cancel, Escape and Enter always give the safe one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Never,
}

pub fn options(q: &Question) -> ConfirmOptions {
    let (title, body, yes): (&str, String, &str) = match q {
        Question::OldAppOpen => (
            "Quit the old Keitora",
            "The old Keitora app is still open. Quit it, then press Check again. \
             Your old sessions keep running until then."
                .into(),
            "Check again",
        ),
        Question::Unmatched(list) => (
            "Some old terminals can't be reopened",
            format!(
                "These old terminals are in folders this app doesn't know:\n\n{list}\n\n\
                 Moving stops them. Leave everything running to keep them all."
            ),
            "Move the rest",
        ),
        Question::RestartOld(n) => (
            "Restart your old sessions?",
            format!(
                "The old terminal server isn't running. Keitora can start {n} of its \
                 sessions again here."
            ),
            "Restart them",
        ),
        Question::ProcessLeft(what) => (
            "A program is still running",
            format!(
                "{what} was started by the old terminal server and is still running. \
                 Keitora did not stop it. Close it, then press Check again. Or stop for \
                 now: Keitora tries again the next time it starts."
            ),
            "Check again",
        ),
    };
    let mut o = ConfirmOptions::new(title, body, yes);
    o.cancel_label = SharedString::from(match q {
        Question::RestartOld(_) => "Not now",
        Question::ProcessLeft(_) => "Stop for now",
        _ => "Leave everything running",
    });
    if matches!(q, Question::RestartOld(_)) {
        o = o.alt("Don't ask again");
    }
    o
}

pub fn answer(q: &Question, c: Choice) -> Answer {
    match (q, c) {
        (_, Choice::Confirm) => Answer::Yes,
        (Question::RestartOld(_), Choice::Alt) => Answer::Never,
        _ => Answer::No,
    }
}

pub fn restart_answer(a: Answer) -> RestartAnswer {
    match a {
        Answer::Yes => RestartAnswer::Restart,
        Answer::No => RestartAnswer::NotNow,
        Answer::Never => RestartAnswer::Never,
    }
}

/// The old terminals the move can't reopen, one per line.
pub fn unmatched_list(plan: &Plan) -> String {
    plan.unmatched
        .iter()
        .map(|u| format!("{} in {}", u.what, u.folder))
        .chain(
            plan.closing
                .iter()
                .map(|u| format!("{} in {} (you had ended it)", u.what, u.folder)),
        )
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the toast says at the end, and whether it is a problem. `None`: say nothing.
pub fn outcome_text(outcome: &Outcome, moved: usize) -> Option<(String, bool)> {
    match outcome {
        Outcome::Done if moved == 0 => None,
        Outcome::Done if moved == 1 => Some(("1 session moved.".into(), false)),
        Outcome::Done => Some((format!("{moved} sessions moved."), false)),
        Outcome::LeftAlone(why) => Some((
            format!(
                "Your old sessions were left as they were. ({why}) Restart Keitora to try \
                 again."
            ),
            true,
        )),
        Outcome::Stuck(why) => Some((
            format!("Moving your old sessions didn't finish. ({why}) It goes on next start."),
            true,
        )),
    }
}

#[cfg(target_os = "macos")]
pub use mac::start;

#[cfg(target_os = "macos")]
mod mac {
    use std::sync::mpsc;

    use gpui_kit::App;
    use keitora_live::migrate::driver::{Ask, Report, RestartAnswer};
    use keitora_live::migrate::matching::Plan;
    use keitora_live::migrate::start::AppHooks;
    use keitora_live::Live;

    use super::{answer, options, outcome_text, restart_answer, unmatched_list, Answer, Question};
    use crate::dialog::confirm::{confirm, Choice};
    use crate::dialog::Host;
    use crate::toast;

    enum Msg {
        Ask(Question, mpsc::Sender<Answer>),
        Working,
        Done(Report),
    }

    /// The move's questions, sent to the window and waited for. A window that has gone
    /// gives the safe answer.
    struct Asker(async_channel::Sender<Msg>);

    impl Asker {
        fn ask(&self, q: Question) -> Answer {
            let (tx, rx) = mpsc::channel();
            if self.0.send_blocking(Msg::Ask(q, tx)).is_err() {
                return Answer::No;
            }
            rx.recv().unwrap_or(Answer::No)
        }
    }

    impl Ask for Asker {
        fn old_app_open(&self) -> bool {
            self.ask(Question::OldAppOpen) == Answer::Yes
        }
        fn unmatched(&self, plan: &Plan) -> bool {
            self.ask(Question::Unmatched(unmatched_list(plan))) == Answer::Yes
        }
        fn restart_old(&self, count: usize) -> RestartAnswer {
            restart_answer(self.ask(Question::RestartOld(count)))
        }
        fn process_left(&self, what: &str) -> bool {
            self.ask(Question::ProcessLeft(what.into())) == Answer::Yes
        }
        fn working(&self) {
            let _ = self.0.send_blocking(Msg::Working);
        }
    }

    /// Whether another app with this app's bundle id runs (the old app shares it).
    fn other_bundle_running() -> bool {
        use objc2_app_kit::NSRunningApplication;
        use objc2_foundation::NSString;
        let me = std::process::id() as libc::pid_t;
        objc2::rc::autoreleasepool(|_| {
            let id = NSString::from_str(crate::shell::identity::APP_ID);
            let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&id);
            apps.iter()
                .any(|a| !a.isTerminated() && a.processIdentifier() != me)
        })
    }

    /// Start the move over `live`, which was opened held.
    pub fn start(live: &Live, cx: &mut App) {
        let (tx, rx) = async_channel::unbounded();
        let done = tx.clone();
        let hooks = AppHooks {
            ask: Box::new(Asker(tx)),
            bundle_running: Box::new(other_bundle_running),
            done: Box::new(move |r| {
                let _ = done.send_blocking(Msg::Done(r));
            }),
        };
        if !live.start_move(hooks) {
            return;
        }
        cx.spawn(async move |cx| {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    Msg::Ask(q, reply) => {
                        let host = cx.update(|cx| Host::active_or_any(cx));
                        let choice = match host {
                            Some(host) => cx.update(|cx| confirm(&host, options(&q), cx)).await,
                            None => Choice::Cancel,
                        };
                        let _ = reply.send(answer(&q, choice));
                    }
                    Msg::Working => cx.update(|cx| {
                        toast::show(cx, toast::Toast::info("Moving your old sessions…"));
                    }),
                    Msg::Done(r) => {
                        if let Some((text, bad)) = outcome_text(&r.outcome, r.moved) {
                            cx.update(|cx| {
                                if bad {
                                    toast::error(cx, text);
                                } else {
                                    toast::show(cx, toast::Toast::info(text));
                                }
                            });
                        }
                    }
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "migrate_tests.rs"]
mod tests;
