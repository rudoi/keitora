use std::sync::Arc;

use futures::executor::block_on;
use keitora_core::locks::lock;
use keitora_surfaces::Sessions as _;

use super::super::fake::FakeHost;
use super::super::tests::{
    backend, claude_projects, fake_conversation, key, on_transcripts, probe_lists,
    resume_as_runner, test_home, transcript_dir, worktree_dir, write_transcript, P, W,
};
use super::*;
use crate::migrate::journal::{Kind, SavedSession};
use crate::real::Live;

const LIVE: Flag = Flag {
    live: true,
    terminated: false,
};

fn agent(id: &str) -> SavedLaunch {
    SavedLaunch::Agent {
        cli: CliKind::Claude,
        session_id: id.into(),
    }
}

/// Save `launch` for `W`, live, as the move writes it.
fn save(b: &Live, launch: Option<SavedLaunch>) {
    let se = b.sessions_for_test().unwrap();
    se.write_flags(|f| {
        f.set("proj", W, LIVE);
        f.set_launch("proj", W, launch);
    })
    .unwrap();
}

fn saved(b: &Live) -> Option<SavedLaunch> {
    let se = b.sessions_for_test().unwrap();
    se.store.flags().launch("proj", W).cloned()
}

fn resume(b: &Live) -> ResumeOutcomeKind {
    let mode = ResumeMode::Stored;
    resume_as_runner(b, W, mode).expect("not skipped").outcome
}

fn failed(o: ResumeOutcomeKind) -> String {
    match o {
        ResumeOutcomeKind::Failed(why) => why,
        other => panic!("{other:?}"),
    }
}

/// The agent lines the host ran.
fn lines(host: &FakeHost) -> Vec<String> {
    host.runs()
}

#[test]
fn a_saved_shell_opens_a_shell_though_an_agent_could_launch() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let se = b.sessions_for_test().unwrap();
    assert!(se.launcher().can_launch());
    save(&b, Some(SavedLaunch::Shell));
    assert_eq!(resume(&b), ResumeOutcomeKind::StartedFresh);
    assert!(lines(&host).is_empty(), "{:?}", lines(&host));
    assert_eq!(saved(&b), None);
    assert_eq!(se.moved_result("proj", W), Some(MovedResult::Reopened));
}

/// A newer transcript is in the projects folder: the saved conversation still reopens, and
/// the newer one isn't observed.
#[test]
fn a_saved_agent_runs_that_exact_conversation() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let dir = worktree_dir(&b);
    block_on(b.stop_all_sessions()).unwrap();
    let id = fake_conversation(1);
    write_transcript(&sb, &dir, "newer-1", 60);
    save(&b, Some(agent(&id)));
    host.clear();
    assert_eq!(resume(&b), ResumeOutcomeKind::Resumed);
    assert!(lines(&host)[0].ends_with(&format!("--resume {id}")));
    assert_eq!(saved(&b), None);
    let se = b.sessions_for_test().unwrap();
    let row = se.resume_store().row(&key(W));
    assert!(row.is_none_or(|r| r.session_id.as_deref() != Some("newer-1")));
}

/// The conversation's transcript is gone, so its resume exits at once: nothing weaker runs,
/// nothing is lost, and the person is asked.
#[test]
fn a_saved_agent_that_exits_early_never_becomes_another_conversation() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    save(&b, Some(agent("gone-1")));
    host.clear();
    let why = failed(resume(&b));
    assert!(why.contains("did not start"), "{why}");
    assert_eq!(lines(&host).len(), 1, "{:?}", lines(&host));
    assert!(host.panes().is_empty());
    assert_eq!(saved(&b), Some(agent("gone-1")));
    let se = b.sessions_for_test().unwrap();
    assert_eq!(se.flag("proj", W), LIVE);
    assert_eq!(
        block_on(b.moved_waiting()).unwrap(),
        [MovedWaiting {
            project: P.into(),
            worktree: W.into(),
            why: why.clone(),
            can_retry: true,
        }]
    );
    // Tried again: still that conversation only.
    block_on(b.moved_choose(P, W, MovedChoice::TryAgain)).unwrap_err();
    assert_eq!(saved(&b), Some(agent("gone-1")));
    assert!(lines(&host).iter().all(|l| l.ends_with("--resume gone-1")));
    // Its transcript is back.
    let dir = se.target_key(b.state(), "proj", W).unwrap().dir;
    write_transcript(&sb, &dir, "gone-1", 0);
    block_on(b.moved_choose(P, W, MovedChoice::TryAgain)).unwrap();
    assert_eq!(saved(&b), None);
    assert!(block_on(b.moved_waiting()).unwrap().is_empty());
    block_on(b.moved_choose(P, W, MovedChoice::TryAgain)).unwrap_err();
    assert!(claude_projects(&sb).is_dir());
}

/// The saved conversation's agent is seen and bound, then exits within the window: it is
/// unbound, nothing weaker runs, nothing is lost, and the person is asked.
#[test]
fn a_saved_agent_that_exits_after_its_bind_gives_up_and_keeps_it() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    let id = "kept-1";
    save(&b, Some(agent(id)));
    let se = b.sessions_for_test().unwrap();
    let dir = se.target_key(b.state(), "proj", W).unwrap().dir;
    write_transcript(&sb, &dir, id, 0);
    // Seen running at the first list read, gone at the next.
    host.exit_after_lists_in(&dir, [1]);
    let seen = probe_lists(&b, &host);
    host.clear();
    let why = failed(resume(&b));
    *lock(&host.on_every_list) = None;
    assert!(why.contains("did not start"), "{why}");
    assert!(
        why.contains(&format!("exited at once (tried: resume {id})")),
        "{why}"
    );
    assert!(
        lock(&seen).contains(&(Some(1), true)),
        "bound while pending: {:?}",
        lock(&seen)
    );
    let map = b.session_map().unwrap();
    assert!(map.get("proj", W).is_none());
    assert!(host.panes().is_empty(), "{:?}", host.panes());
    assert_eq!(saved(&b), Some(agent(id)));
    assert_eq!(se.flag("proj", W), LIVE);
    assert_eq!(
        block_on(b.moved_waiting()).unwrap(),
        [MovedWaiting {
            project: P.into(),
            worktree: W.into(),
            why: why.clone(),
            can_retry: true,
        }]
    );
}

#[test]
fn a_new_conversation_starts_only_when_the_person_chooses_it() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    save(&b, Some(agent("gone-1")));
    failed(resume(&b));
    host.clear();
    block_on(b.moved_choose(P, W, MovedChoice::StartNew)).unwrap();
    let ran = lines(&host);
    assert!(!ran[0].contains("--resume") && !ran[0].contains("--continue"));
    assert_eq!(saved(&b), None);
}

#[test]
fn a_choice_that_fails_keeps_the_saved_conversation() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    save(&b, Some(agent("gone-1")));
    failed(resume(&b));
    let no = HostError::Refused("no".into());
    *lock(&host.refuse_create) = Some(no);
    for choice in [MovedChoice::StartNew, MovedChoice::Shell] {
        block_on(b.moved_choose(P, W, choice)).unwrap_err();
        assert_eq!(saved(&b), Some(agent("gone-1")), "{choice:?}");
    }
}

#[test]
fn an_unknown_conversation_starts_nothing_and_asks() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let ask = SavedLaunch::Ask {
        cli: CliKind::Claude,
    };
    save(&b, Some(ask.clone()));
    host.clear();
    assert_eq!(failed(resume(&b)), UNKNOWN_CONVERSATION);
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    assert_eq!(saved(&b), Some(ask));
    assert!(!block_on(b.moved_waiting()).unwrap()[0].can_retry);
    block_on(b.moved_choose(P, W, MovedChoice::TryAgain)).unwrap_err();
    block_on(b.moved_choose(P, W, MovedChoice::Shell)).unwrap();
    assert!(lines(&host).is_empty());
    assert_eq!(saved(&b), None);
}

/// Panes whose shell starts no agent: a saved conversation is kept, never a plain shell.
#[test]
fn a_saved_agent_never_opens_a_plain_shell_in_its_place() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    *lock(&host.no_agent_shell) = Some("nu starts no agent".into());
    save(&b, Some(agent("a-1")));
    assert_eq!(failed(resume(&b)), "nu starts no agent");
    assert!(host.panes().is_empty());
    assert_eq!(saved(&b), Some(agent("a-1")));
}

/// Without a saved launch a resume falls back as it always did.
#[test]
fn a_session_without_a_saved_launch_still_falls_back() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let dir = transcript_dir(&sb, &b);
    b.sessions_for_test().unwrap().map().clear();
    *lock(&host.on_create) = Some(Box::new(move || {
        std::fs::remove_dir_all(&dir).unwrap();
    }));
    host.clear();
    save(&b, None);
    assert_eq!(resume(&b), ResumeOutcomeKind::StartedFresh);
    assert!(lines(&host).len() > 1);
}

/// A brought-over session's resume whose run went under it mid-create (the generation
/// moved and the server, gone, refused the create) is cancelled, as any stopped resume is:
/// not a failure, and nothing is recorded for the person to choose from.
#[test]
fn a_brought_over_resume_stopped_mid_create_on_a_dead_server_is_cancelled() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    save(&b, Some(SavedLaunch::Shell));
    let se = Arc::clone(b.sessions_for_test().unwrap());
    let (went, refusing) = (Arc::clone(&se), Arc::clone(&host));
    *lock(&host.on_create) = Some(Box::new(move || {
        went.bump_generation();
        *lock(&refusing.refuse_create) = Some(HostError::Down("the server went".into()));
    }));
    assert_eq!(resume(&b), ResumeOutcomeKind::Cancelled);
    assert!(host.panes().is_empty());
    assert_eq!(se.moved_result("proj", W), None, "nothing recorded");
    assert_eq!(saved(&b), Some(SavedLaunch::Shell), "kept for the next run");
}

#[test]
fn ending_the_session_clears_what_was_saved() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    save(&b, Some(agent("a-1")));
    block_on(b.session_terminate(P, W)).unwrap();
    assert_eq!(saved(&b), None);
}

fn old(wt: &str, kind: Kind, conversation: Option<&str>) -> SavedSession {
    SavedSession {
        key: "proj".into(),
        project: P.into(),
        worktree: wt.into(),
        dir: std::path::PathBuf::new(),
        kind,
        cli: matches!(kind, Kind::Agent).then_some(CliKind::Claude),
        conversation: conversation.map(Into::into),
    }
}

fn flags_of(b: &Live, wt: &str) -> (Flag, Option<SavedLaunch>) {
    let se = b.sessions_for_test().unwrap();
    let f = se.store.flags();
    (f.get("proj", wt), f.launch("proj", wt).cloned())
}

#[test]
fn moved_sessions_are_written_as_they_were_and_twice_is_once() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let se = b.sessions_for_test().unwrap();
    let lanes = se.moved_lanes(b.state());
    let names: Vec<&str> = lanes.iter().map(|l| l.worktree.as_str()).collect();
    assert!(names.contains(&W), "{names:?}");
    let sessions = [
        old(W, Kind::Agent, Some("c-1")),
        old("x-shell", Kind::Shell, None),
        old("x-ask", Kind::Agent, None),
        old("x-quit", Kind::Quit, None),
        old("x-ended", Kind::Ended, None),
    ];
    let before = se.moved_fingerprints(&sessions);
    assert!(before.values().all(|h| h.len() == 16 && !h.contains("c-1")));
    se.moved_write(&sessions, &before).unwrap();
    let file = sb.herdr_home().join("sessions.json");
    let first = std::fs::read(&file).unwrap();
    se.moved_write(&sessions, &before).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), first, "twice is once");
    let ended = Flag {
        live: false,
        terminated: true,
    };
    assert_eq!(flags_of(&b, W), (LIVE, Some(agent("c-1"))));
    assert_eq!(flags_of(&b, "x-shell"), (LIVE, Some(SavedLaunch::Shell)));
    let ask = SavedLaunch::Ask {
        cli: CliKind::Claude,
    };
    assert_eq!(flags_of(&b, "x-ask"), (LIVE, Some(ask)));
    assert_eq!(flags_of(&b, "x-quit"), (Flag::default(), None));
    assert_eq!(flags_of(&b, "x-ended"), (ended, None));
    let row = se.resume_store().row(&key(W)).unwrap();
    assert_eq!(row.session_id.as_deref(), Some("c-1"));
}

#[test]
fn what_this_app_knows_already_wins() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let se = b.sessions_for_test().unwrap();
    let sessions = [
        old(W, Kind::Agent, Some("c-1")),
        old("x-live", Kind::Shell, None),
        old("x-ended", Kind::Agent, Some("c-2")),
    ];
    let before = se.moved_fingerprints(&sessions);
    // Since the save: a conversation of its own, a live session and an ended one.
    se.resume_store()
        .replace(&key(W), CliKind::Codex, "mine-1")
        .unwrap();
    let ended = Flag {
        live: false,
        terminated: true,
    };
    se.write_flags(|f| {
        f.set("proj", "x-live", LIVE);
        f.set("proj", "x-ended", ended);
    })
    .unwrap();
    se.moved_write(&sessions, &before).unwrap();
    let ask = SavedLaunch::Ask {
        cli: CliKind::Claude,
    };
    assert_eq!(flags_of(&b, W), (LIVE, Some(ask)));
    let row = se.resume_store().row(&key(W)).unwrap();
    assert_eq!(row.session_id.as_deref(), Some("mine-1"));
    assert_eq!(flags_of(&b, "x-live"), (LIVE, None));
    assert_eq!(flags_of(&b, "x-ended"), (ended, None));
}

#[test]
fn the_resume_store_copies_whole() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let se = b.sessions_for_test().unwrap();
    se.resume_store()
        .replace(&key(W), CliKind::Codex, "c-1")
        .unwrap();
    let to = sb.herdr_home().join("copy.db");
    se.resume_store().copy_into(&to).unwrap();
    assert!(std::fs::read(&to)
        .unwrap()
        .starts_with(b"SQLite format 3\0"));
    assert!(se.moved_server_ready());
    assert!(se.moved_cleared(&se.moved_lanes(b.state())).is_empty());
}
