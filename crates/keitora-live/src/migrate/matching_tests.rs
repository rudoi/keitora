use std::path::{Path, PathBuf};

use super::super::panes::AgentSession;
use super::*;

struct Rig {
    dir: tempfile::TempDir,
    lanes: Vec<Lane>,
    stored: Stored,
    keymap: Option<Keymap>,
}

impl Rig {
    /// `proj` with the worktrees `alpha` and `bravo`.
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let mut r = Rig {
            dir,
            lanes: Vec::new(),
            stored: Stored::default(),
            keymap: None,
        };
        r.lane("proj", "proj", "alpha");
        r.lane("proj", "proj", "bravo");
        r
    }

    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    fn lane(&mut self, key: &str, project: &str, worktree: &str) {
        let dir = self.path(&format!("{key}/{worktree}"));
        std::fs::create_dir_all(&dir).unwrap();
        self.lanes.push(Lane {
            key: key.into(),
            project: project.into(),
            worktree: worktree.into(),
            dir,
        });
    }

    fn pane(&self, id: &str, cwd: &str) -> OldPane {
        OldPane {
            workspace_id: "w1".into(),
            pane_id: id.into(),
            terminal_id: format!("t-{id}"),
            cwd: self.path(cwd).to_string_lossy().into_owned(),
            agent: None,
            agent_session: None,
        }
    }

    fn agent(&self, id: &str, cwd: &str, agent: &str, conversation: Option<&str>) -> OldPane {
        OldPane {
            agent: Some(agent.into()),
            agent_session: conversation.map(|value| AgentSession {
                source: format!("herdr:{agent}"),
                kind: "id".into(),
                value: value.into(),
            }),
            ..self.pane(id, cwd)
        }
    }

    /// Put `pane` in the keymap as `project`/`worktree`.
    fn map(&mut self, pane: &OldPane, project: &str, worktree: &str) {
        let k = self.keymap.get_or_insert_with(Keymap::default);
        k.entries.push(Entry {
            project: project.into(),
            worktree: worktree.into(),
            workspace_id: pane.workspace_id.clone(),
            pane_id: pane.pane_id.clone(),
            terminal_id: pane.terminal_id.clone(),
            cwd: pane.cwd.clone(),
        });
        k.wanted.push((project.into(), worktree.into()));
    }

    fn row(&mut self, worktree: &str, cli: CliKind, id: Option<&str>, present: bool) {
        self.stored.rows.insert(
            ("proj".into(), worktree.into()),
            ResumeRow {
                cli,
                session_id: id.map(Into::into),
                source: "herdr:x".into(),
                agent_present: present,
                cleared_id: None,
                observed_at: 1,
            },
        );
    }

    fn plan(&self, panes: &[OldPane]) -> Plan {
        plan(
            &PaneList(panes.to_vec()),
            self.keymap.as_ref(),
            &self.lanes,
            &self.stored,
        )
    }

    /// The plan's sessions as `worktree kind cli conversation`, and its unmatched panes.
    fn read(&self, panes: &[OldPane]) -> (Vec<String>, Vec<String>) {
        lines(&self.plan(panes))
    }
}

fn lines(p: &Plan) -> (Vec<String>, Vec<String>) {
    let sessions = p.sessions.iter().map(|s| {
        let cli = s.cli.map_or("-", |c| c.spec().config_key);
        let id = s.conversation.as_deref().unwrap_or("-");
        format!("{}/{} {:?} {cli} {id}", s.key, s.worktree, s.kind)
    });
    let unmatched = p
        .unmatched
        .iter()
        .map(|u| format!("{} {}", u.pane_id, u.what));
    (sessions.collect(), unmatched.collect())
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn is(got: (Vec<String>, Vec<String>), sessions: &[&str], unmatched: &[&str]) {
    assert_eq!(got, (strings(sessions), strings(unmatched)));
}

#[test]
fn a_pane_in_a_worktree_s_folder_is_its_session() {
    let r = Rig::new();
    let panes = [
        r.pane("p1", "proj/alpha"),
        r.agent("p2", "proj/bravo", "claude", Some("c-1")),
    ];
    let p = r.plan(&panes);
    assert_eq!((p.restarts(), p.needs_asking()), (2, false));
    is(
        lines(&p),
        &["proj/alpha Shell - -", "proj/bravo Agent claude c-1"],
        &[],
    );
}

#[test]
fn a_folder_that_is_no_worktree_is_unmatched() {
    let r = Rig::new();
    std::fs::create_dir_all(r.path("proj/alpha/src")).unwrap();
    std::fs::remove_dir_all(r.path("proj/bravo")).unwrap();
    let panes = [
        r.pane("p1", "proj/alpha/src"),
        r.pane("p2", "proj/bravo"),
        r.pane("p3", "elsewhere"),
        OldPane {
            cwd: String::new(),
            ..r.pane("p4", "x")
        },
    ];
    is(
        r.read(&panes),
        &[],
        &["p1 shell", "p2 shell", "p3 shell", "p4 shell"],
    );
}

#[test]
fn the_keymap_names_a_pane_in_a_subfolder_but_never_one_elsewhere() {
    let mut r = Rig::new();
    std::fs::create_dir_all(r.path("proj/alpha/src")).unwrap();
    let sub = r.pane("p1", "proj/alpha/src");
    let away = r.pane("p2", "elsewhere");
    r.map(&sub, "proj", "alpha");
    r.map(&away, "proj", "bravo");
    is(
        r.read(&[sub, away]),
        &["proj/alpha Shell - -"],
        &["p2 shell"],
    );
}

#[test]
fn a_keymap_entry_counts_only_with_its_pane_terminal_and_folder() {
    for field in 0..3 {
        let mut r = Rig::new();
        std::fs::create_dir_all(r.path("proj/alpha/src")).unwrap();
        let pane = r.pane("p1", "proj/alpha/src");
        r.map(&pane, "proj", "alpha");
        let e = &mut r.keymap.as_mut().unwrap().entries[0];
        match field {
            0 => e.pane_id = "p9".into(),
            1 => e.terminal_id = "t9".into(),
            _ => e.cwd = "/elsewhere".into(),
        }
        is(r.read(&[pane]), &[], &["p1 shell"]);
    }
}

#[test]
fn of_two_panes_in_one_worktree_the_keymap_s_wins() {
    let mut r = Rig::new();
    let panes = [r.pane("p1", "proj/alpha"), r.pane("p2", "proj/alpha")];
    is(r.read(&panes), &[], &["p1 shell", "p2 shell"]);
    r.map(&panes[1], "proj", "alpha");
    is(r.read(&panes), &["proj/alpha Shell - -"], &["p1 shell"]);
    r.map(&panes[0], "proj", "alpha");
    is(r.read(&panes), &[], &["p1 shell", "p2 shell"]);
}

#[test]
fn an_unregistered_or_shared_project_name_is_unmatched() {
    let mut r = Rig::new();
    let panes = [r.pane("p1", "proj/alpha"), r.pane("p2", "proj/bravo")];
    r.map(&panes[0], "gone", "alpha");
    is(r.read(&panes), &["proj/bravo Shell - -"], &["p1 shell"]);
    r.keymap = None;
    r.lane("other-proj", "proj", "charlie");
    is(r.read(&panes), &[], &["p1 shell", "p2 shell"]);
}

#[test]
fn a_folder_two_worktrees_share_is_unmatched() {
    let mut r = Rig::new();
    let mut twin = r.lanes[0].clone();
    twin.worktree = "charlie".into();
    r.lanes.push(twin);
    is(r.read(&[r.pane("p1", "proj/alpha")]), &[], &["p1 shell"]);
}

#[test]
fn the_agent_update_pane_is_named_and_unmatched() {
    let mut r = Rig::new();
    let pane = r.pane("p1", "proj/alpha");
    r.map(&pane, RESERVED_PROJECT_NAME, "update");
    is(r.read(&[pane]), &[], &["p1 agent update"]);
}

#[test]
fn an_agent_keitora_does_not_know_is_unmatched() {
    let r = Rig::new();
    let pane = r.agent("p1", "proj/alpha", "someone", None);
    is(r.read(&[pane]), &[], &["p1 someone"]);
}

#[cfg(unix)]
#[test]
fn paths_compare_by_where_they_are() {
    let r = Rig::new();
    std::os::unix::fs::symlink(r.path("proj"), r.path("linked")).unwrap();
    is(
        r.read(&[r.pane("p1", "linked/alpha")]),
        &["proj/alpha Shell - -"],
        &[],
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn paths_compare_without_case() {
    let r = Rig::new();
    is(
        r.read(&[r.pane("p1", "PROJ/Alpha")]),
        &["proj/alpha Shell - -"],
        &[],
    );
}

#[test]
fn a_conversation_is_the_live_one_then_the_stored_one() {
    let mut r = Rig::new();
    r.row("alpha", CliKind::Claude, Some("stored-1"), true);
    let one = |r: &Rig, pane: OldPane| r.read(&[pane]).0;
    let live = r.agent("p1", "proj/alpha", "claude", Some("live-1"));
    assert_eq!(one(&r, live.clone()), ["proj/alpha Agent claude live-1"]);
    let with = |f: &dyn Fn(&mut AgentSession)| {
        let mut p = live.clone();
        f(p.agent_session.as_mut().unwrap());
        p
    };
    // A live one that can't be trusted: the stored one.
    for p in [
        with(&|a| a.source = "claude".into()),
        with(&|a| a.source = "herdr:codex".into()),
        with(&|a| a.kind = "path".into()),
        with(&|a| a.value = "../x".into()),
        with(&|a| a.value = "-x".into()),
        r.agent("p1", "proj/alpha", "claude", None),
    ] {
        assert_eq!(one(&r, p), ["proj/alpha Agent claude stored-1"]);
    }
    // A stored one that can't be trusted: none.
    let bare = r.agent("p1", "proj/alpha", "claude", None);
    for (cli, id, present) in [
        (CliKind::Codex, Some("s-1"), true),
        (CliKind::Claude, Some("s-1"), false),
        (CliKind::Claude, Some("a b"), true),
        (CliKind::Claude, None, true),
    ] {
        r.row("alpha", cli, id, present);
        assert_eq!(one(&r, bare.clone()), ["proj/alpha Agent claude -"]);
    }
}

#[test]
fn a_cleared_conversation_is_never_used() {
    let mut r = Rig::new();
    let pane = r.agent("p1", "proj/alpha", "claude", Some("c-1"));
    r.row("alpha", CliKind::Claude, None, true);
    let name = ("proj".to_string(), "alpha".to_string());
    r.stored.rows.get_mut(&name).unwrap().cleared_id = Some("c-1".into());
    is(
        r.read(std::slice::from_ref(&pane)),
        &["proj/alpha Agent claude -"],
        &[],
    );
    r.stored.rows.clear();
    let cleared = ("proj".into(), "alpha".into(), "c-1".into());
    r.stored.cleared.insert(cleared);
    is(r.read(&[pane]), &["proj/alpha Agent claude -"], &[]);
}

#[test]
fn an_agent_that_quit_does_not_come_back_and_one_not_seen_is_a_shell() {
    let mut r = Rig::new();
    r.row("alpha", CliKind::Claude, Some("c-1"), false);
    r.row("bravo", CliKind::Claude, Some("c-2"), true);
    let panes = [r.pane("p1", "proj/alpha"), r.pane("p2", "proj/bravo")];
    let p = r.plan(&panes);
    is(
        lines(&p),
        &["proj/alpha Quit - -", "proj/bravo Shell - -"],
        &[],
    );
    assert_eq!(p.restarts(), 1);
}

#[test]
fn an_ended_session_stays_ended_and_its_pane_is_listed() {
    let mut r = Rig::new();
    for w in ["alpha", "bravo", "gone"] {
        r.stored.ended.insert(("proj".into(), w.into()));
    }
    let p = r.plan(&[r.agent("p1", "proj/alpha", "claude", Some("c-1"))]);
    is(
        lines(&p),
        &["proj/alpha Ended - -", "proj/bravo Ended - -"],
        &[],
    );
    assert_eq!(p.closing.len(), 1);
    assert_eq!((p.closing[0].pane_id.as_str(), p.restarts()), ("p1", 0));
    assert!(p.needs_asking());
}

#[test]
fn without_a_server_only_agents_with_a_stored_conversation_come_back() {
    let mut r = Rig::new();
    for w in ["charlie", "main", "wt"] {
        r.lane("proj", "proj", w);
    }
    for w in ["alpha", "bravo", "charlie", "main", "gone"] {
        let k = r.keymap.get_or_insert_with(Keymap::default);
        k.wanted.push(("proj".into(), w.into()));
    }
    r.row("alpha", CliKind::Codex, Some("c-1"), true);
    r.row("charlie", CliKind::Claude, Some("c-2"), false);
    r.row("main", CliKind::Claude, Some("c-3"), true);
    r.row("gone", CliKind::Claude, Some("c-4"), true);
    r.row("wt", CliKind::Claude, Some("c-5"), true);
    r.stored.ended.insert(("proj".into(), "main".into()));
    let p = plan_without_server(r.keymap.as_ref(), &r.lanes, &r.stored);
    is(
        lines(&p),
        &["proj/alpha Agent codex c-1", "proj/main Ended - -"],
        &[],
    );
    assert_eq!(
        plan_without_server(None, &r.lanes, &Stored::default()),
        Plan::default()
    );
    assert!(Path::new(&r.lanes[0].dir).is_dir());
}
