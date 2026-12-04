use super::*;

fn all_states() -> Vec<State> {
    use State::*;
    vec![
        Waiting, Found, Saved, Approved, StopSent, Stopped, Written, Resuming, Done, LeftAlone,
    ]
}

fn all_events() -> Vec<Event> {
    use Event::*;
    let mut v = vec![
        Started(Ok(None)),
        Started(Err("bad".into())),
        OldAppGone,
        OldAppRunning("open".into()),
        Found,
        Absent { old_data: true },
        Absent { old_data: false },
        Doubt("doubt".into()),
        SameServer,
        StoppedServerGone,
        StoppedNotGone("left".into()),
        JournalSaved,
        JournalFailed("full".into()),
        Saved { ask: true },
        Saved { ask: false },
        SaveFailed("full".into()),
        Agreed,
        Declined,
        NeverAsk,
        Unchanged,
        Changed,
        Ready,
        StopReturned,
        Gone,
        NotGone("left".into()),
        Written,
        WriteFailed("full".into()),
        Released,
        AllResulted,
    ];
    v.extend(all_states().into_iter().map(|s| Started(Ok(Some(s)))));
    v
}

/// What a run did, checked against the rules as it goes.
#[derive(Default)]
struct Watch {
    /// The journal state last saved.
    on_disk: Option<State>,
    /// The journal state being saved.
    saving: Option<State>,
    releases: u32,
    stopped: bool,
    actions: Vec<Action>,
}

impl Watch {
    fn see(&mut self, a: &Action, started: Option<State>) {
        if self.on_disk.is_none() {
            self.on_disk = started;
        }
        match a {
            Action::Stop => {
                assert_eq!(self.on_disk, Some(State::StopSent), "{:?}", self.actions);
                self.stopped = true;
            }
            Action::Write => {
                assert_eq!(self.on_disk, Some(State::Stopped), "{:?}", self.actions)
            }
            Action::Release => self.releases += 1,
            Action::End(_) => assert_eq!(self.releases, 1, "{:?}", self.actions),
            Action::Journal(s) => self.saving = Some(*s),
            _ => {}
        }
        assert!(self.releases <= 1, "{:?}", self.actions);
        self.actions.push(a.clone());
    }
}

/// The events that answer `a` (any may come).
fn answers(a: &Action) -> Vec<Event> {
    use Event::*;
    match a {
        Action::CheckOldApp => vec![OldAppGone, OldAppRunning("open".into())],
        Action::Identify => vec![
            Found,
            Absent { old_data: true },
            Absent { old_data: false },
            Doubt("d".into()),
        ],
        Action::RecheckStopped => vec![
            SameServer,
            StoppedServerGone,
            StoppedNotGone("l".into()),
            Doubt("d".into()),
        ],
        Action::Journal(_) => vec![JournalSaved, JournalFailed("f".into())],
        Action::Save => vec![
            Saved { ask: true },
            Saved { ask: false },
            SaveFailed("f".into()),
        ],
        Action::Ask => vec![Agreed, Declined, NeverAsk],
        Action::Reread => vec![Unchanged, Changed, Doubt("d".into())],
        Action::FinalCheck => vec![Ready, Doubt("d".into())],
        Action::Stop => vec![StopReturned],
        Action::Confirm | Action::ConfirmAbsent => {
            vec![Gone, NotGone("l".into()), Doubt("d".into())]
        }
        Action::Write => vec![Written, WriteFailed("f".into())],
        Action::Release => vec![Released],
        Action::AwaitResults => vec![AllResulted],
        Action::End(_) => vec![],
    }
}

/// Run from the journal `started` with answers picked by `pick`, checking the rules.
fn run(started: Result<Option<State>, String>, mut pick: impl FnMut(usize) -> usize) -> Watch {
    let first = started.clone().ok().flatten();
    let mut m = Machine::new();
    let mut w = Watch::default();
    let mut a = m.on(Event::Started(started));
    for _ in 0..200 {
        w.see(&a, first);
        if let Action::End(_) = a {
            return w;
        }
        let options = answers(&a);
        let e = options[pick(options.len())].clone();
        if e == Event::JournalSaved {
            w.on_disk = w.saving;
        }
        a = m.on(e);
    }
    panic!("never ended: {:?}", w.actions);
}

/// A fixed-seed generator: the same orders every run.
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

#[test]
fn random_runs_keep_every_rule() {
    let mut rng = Seeded(0x5eed);
    let starts: Vec<Result<Option<State>, String>> = std::iter::once(Ok(None))
        .chain(std::iter::once(Err("bad".into())))
        .chain(all_states().into_iter().map(|s| Ok(Some(s))))
        .collect();
    for _ in 0..5000 {
        let start = starts[rng.below(starts.len())].clone();
        run(start, |n| rng.below(n));
    }
}

#[test]
fn every_event_after_every_action_is_answered_and_keeps_the_rules() {
    // Reach each action, then give it every event.
    let mut rng = Seeded(7);
    let mut reached: Vec<(Machine, Action)> = Vec::new();
    for _ in 0..2000 {
        let mut m = Machine::new();
        let mut a = m.on(Event::Started(Ok(None)));
        while !matches!(a, Action::End(_)) {
            if !reached.iter().any(|(_, r)| *r == a) {
                reached.push((m.clone(), a.clone()));
            }
            let options = answers(&a);
            a = m.on(options[rng.below(options.len())].clone());
        }
    }
    assert!(
        reached.len() >= 12,
        "{:?}",
        reached.iter().map(|r| &r.1).collect::<Vec<_>>()
    );
    for (m, a) in &reached {
        for e in all_events() {
            let mut m = m.clone();
            let next = m.on(e.clone());
            // A stop only ever follows the saved `StopSent`.
            if next == Action::Stop {
                assert_eq!(
                    (a, e),
                    (&Action::Journal(State::StopSent), Event::JournalSaved)
                );
            }
            if next == Action::Write {
                assert!(matches!(a, Action::Journal(State::Stopped)), "{a:?}");
            }
        }
    }
}

fn path(started: Option<State>, events: &[Event]) -> Vec<Action> {
    let mut m = Machine::new();
    let mut out = vec![m.on(Event::Started(Ok(started)))];
    for e in events {
        out.push(m.on(e.clone()));
    }
    out
}

#[test]
fn the_whole_move() {
    use Action as A;
    use Event::*;
    let got = path(
        None,
        &[
            OldAppGone,
            Found,
            JournalSaved,
            Saved { ask: true },
            JournalSaved,
            Agreed,
            Unchanged,
            JournalSaved,
            Ready,
            JournalSaved,
            StopReturned,
            Gone,
            JournalSaved,
            Written,
            JournalSaved,
            Released,
            JournalSaved,
            AllResulted,
            JournalSaved,
        ],
    );
    assert_eq!(
        got,
        [
            A::CheckOldApp,
            A::Identify,
            A::Journal(State::Found),
            A::Save,
            A::Journal(State::Saved),
            A::Ask,
            A::Reread,
            A::Journal(State::Approved),
            A::FinalCheck,
            A::Journal(State::StopSent),
            A::Stop,
            A::Confirm,
            A::Journal(State::Stopped),
            A::Write,
            A::Journal(State::Written),
            A::Release,
            A::Journal(State::Resuming),
            A::AwaitResults,
            A::Journal(State::Done),
            A::End(Outcome::Done),
        ]
    );
}

#[test]
fn with_no_server_nothing_is_stopped() {
    use Action as A;
    use Event::*;
    let got = path(
        None,
        &[
            OldAppGone,
            Absent { old_data: true },
            Saved { ask: true },
            JournalSaved,
            Agreed,
            Gone,
            JournalSaved,
        ],
    );
    assert!(!got.contains(&A::Stop));
    assert_eq!(got.last(), Some(&A::Write));
    let never = path(
        None,
        &[
            OldAppGone,
            Absent { old_data: true },
            Saved { ask: true },
            JournalSaved,
            NeverAsk,
            JournalSaved,
        ],
    );
    assert_eq!(
        never[never.len() - 2..],
        [A::Journal(State::Done), A::Release]
    );
    let nothing = path(
        None,
        &[
            OldAppGone,
            Absent { old_data: false },
            JournalSaved,
            Released,
        ],
    );
    assert_eq!(nothing.last(), Some(&A::End(Outcome::Done)));
}

#[test]
fn a_failed_stop_journal_stops_nothing() {
    use Event::*;
    let got = path(
        Some(State::Approved),
        &[
            OldAppGone,
            Found,
            JournalSaved,
            Saved { ask: false },
            JournalSaved,
            JournalSaved,
            Ready,
            JournalFailed("full".into()),
            JournalSaved,
            Released,
        ],
    );
    assert!(!got.contains(&Action::Stop));
    assert!(matches!(
        got.last(),
        Some(Action::End(Outcome::LeftAlone(_)))
    ));
}

#[test]
fn each_journal_state_starts_where_it_should() {
    use Action as A;
    let first = |s: Option<State>| path(s, &[])[0].clone();
    for s in [
        State::Waiting,
        State::Found,
        State::Saved,
        State::Approved,
        State::LeftAlone,
    ] {
        assert_eq!(first(Some(s)), A::CheckOldApp, "{s:?}");
    }
    assert_eq!(first(None), A::CheckOldApp);
    assert_eq!(first(Some(State::StopSent)), A::RecheckStopped);
    assert_eq!(first(Some(State::Stopped)), A::Write);
    assert_eq!(first(Some(State::Written)), A::Release);
    assert_eq!(first(Some(State::Resuming)), A::Release);
    assert_eq!(first(Some(State::Done)), A::Release);
    let bad = {
        let mut m = Machine::new();
        m.on(Event::Started(Err("bad".into())))
    };
    assert_eq!(bad, A::Release);
}

#[test]
fn a_stop_sent_before_is_sent_again_only_to_the_same_server() {
    use Event::*;
    let again = path(Some(State::StopSent), &[SameServer]);
    assert_eq!(again[1], Action::Save);
    let other = path(
        Some(State::StopSent),
        &[StoppedNotGone("another".into()), Released],
    );
    assert_eq!(
        other.last(),
        Some(&Action::End(Outcome::Stuck("another".into())))
    );
    let gone = path(Some(State::StopSent), &[StoppedServerGone, JournalSaved]);
    assert_eq!(gone.last(), Some(&Action::Write));
}

#[test]
fn changing_panes_are_asked_about_three_times_at_most() {
    use Event::*;
    let mut events = vec![OldAppGone, Found, JournalSaved];
    for _ in 0..3 {
        events.extend([Saved { ask: true }, JournalSaved, Agreed, Changed]);
    }
    let got = path(None, &events);
    assert_eq!(got.last(), Some(&Action::Journal(State::LeftAlone)));
    assert_eq!(got.iter().filter(|a| **a == Action::Ask).count(), 3);
}
