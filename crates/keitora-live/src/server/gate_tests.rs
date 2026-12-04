use super::*;
use crate::server::live_fakes::{FakeLive, LANE, MARKED, PID, START};

/// One way to spoil a healthy machine.
type Spoil = Box<dyn Fn(&mut FakeLive)>;

fn refused(f: &FakeLive) -> String {
    lane_gate(f, Path::new(LANE)).expect_err("refused")
}

#[test]
fn a_healthy_server_with_panes_elsewhere_passes_with_its_count() {
    let f = FakeLive::healthy();
    let facts = lane_gate(&f, Path::new(LANE)).unwrap();
    assert_eq!(facts.pane_count, 2);
    assert_eq!(facts.server.as_ref().map(|s| s.pid), Some(PID));
    assert_eq!(facts.server.as_ref().map(|s| s.protocol), Some(22));
    assert_eq!(f.calls(), 2, "one status, one pane list");
}

#[test]
fn a_doubtful_server_is_refused_before_any_herdr_call() {
    let spoil: Vec<(&str, Spoil)> = vec![
        ("no markers", Box::new(|f| (f.api, f.client) = (None, None))),
        ("one marker", Box::new(|f| f.client = None)),
        (
            "markers disagree",
            Box::new(|f| {
                f.client = Some(Marker {
                    pid: PID + 1,
                    nanos: MARKED,
                })
            }),
        ),
        ("process gone", Box::new(|f| f.processes.clear())),
        ("process dead", Box::new(|f| f.old_process().alive = false)),
        (
            "not herdr",
            Box::new(|f| f.old_process().image = r"C:\x\notepad.exe".into()),
        ),
        (
            "a reused pid",
            Box::new(|f| f.old_process().start_time = START + 20_000_000),
        ),
        ("no pipe", Box::new(|f| f.pipe = PipeProbe::Absent)),
        ("pipe error", Box::new(|f| f.pipe = PipeProbe::Other(5))),
    ];
    for (what, spoil) in spoil {
        let mut f = FakeLive::healthy();
        spoil(&mut f);
        let e = refused(&f);
        assert_eq!(f.calls(), 0, "{what}: {e}");
    }
}

#[test]
fn a_status_that_doesnt_vouch_for_the_live_socket_is_refused_before_the_pane_list() {
    let spoil: Vec<(&str, Spoil)> = vec![
        ("an error", Box::new(|f| f.status = Err("down".into()))),
        (
            "not running",
            Box::new(|f| f.status.as_mut().unwrap().running = false),
        ),
        (
            "another socket",
            Box::new(|f| f.status.as_mut().unwrap().socket = Some(r"C:\x\other\herdr.sock".into())),
        ),
        (
            "no socket",
            Box::new(|f| f.status.as_mut().unwrap().socket = None),
        ),
        (
            "no protocol",
            Box::new(|f| f.status.as_mut().unwrap().protocol = None),
        ),
    ];
    for (what, spoil) in spoil {
        let mut f = FakeLive::healthy();
        spoil(&mut f);
        let e = refused(&f);
        assert_eq!(f.calls(), 1, "{what}: only the status ran: {e}");
    }
}

#[test]
fn a_status_socket_spelled_differently_still_matches() {
    let mut f = FakeLive::healthy();
    f.status.as_mut().unwrap().socket =
        Some(r"\\?\c:/users/x/.keitora/herdr/config/herdr/herdr.sock\".into());
    assert!(lane_gate(&f, Path::new(LANE)).is_ok());
}

#[test]
fn a_pane_list_that_isnt_plainly_clear_is_refused() {
    let lane_spellings = [
        LANE.to_string(),
        r"d:\REPOS\proj-wt\main".into(),
        r"\\?\D:\repos\proj-wt\main".into(),
        "D:/repos/proj-wt/main".into(),
        format!(r"{LANE}\"),
        format!(r"{LANE}\src"),
        r"D:\repos\proj-wt".into(),
    ];
    let mut cases: Vec<(String, FakeLive)> = Vec::new();
    for cwd in &lane_spellings {
        let mut f = FakeLive::healthy();
        f.panes.as_mut().unwrap().1[1].cwd = Some(cwd.clone());
        cases.push((format!("a pane at {cwd}"), f));
    }
    let mut f = FakeLive::healthy();
    f.panes = Err("unparsable".into());
    cases.push(("unparsable".into(), f));
    let mut f = FakeLive::healthy();
    f.panes.as_mut().unwrap().0 = 3;
    cases.push(("an entry dropped".into(), f));
    let mut f = FakeLive::healthy();
    f.panes.as_mut().unwrap().1[0].cwd = None;
    cases.push(("a pane with no folder".into(), f));
    let mut f = FakeLive::healthy();
    f.unresolvable.push(r"D:\repos\other-proj".into());
    cases.push(("a pane folder that can't be resolved".into(), f));
    let mut f = FakeLive::healthy();
    f.unresolvable.push(LANE.into());
    cases.push(("a lane that can't be resolved".into(), f));
    for (what, f) in cases {
        let r = lane_gate(&f, Path::new(LANE));
        assert!(r.is_err(), "{what} passed: {r:?}");
    }
}

#[test]
fn no_live_server_reads_as_none_with_no_call_but_the_gate_refuses_while_herdr_runs() {
    let mut f = FakeLive::healthy();
    (f.api, f.client) = (None, None);
    assert_eq!(live_server(&f), Ok(None));
    assert!(lane_gate(&f, Path::new(LANE)).is_err());
    assert_eq!(f.calls(), 0);
}

#[test]
fn autorun_must_be_clear_and_readable() {
    let mut f = FakeLive::healthy();
    assert!(autorun_clear(&f).is_ok());
    f.autorun = Ok(vec![r"HKCU\Software\Microsoft\Command Processor".into()]);
    assert!(autorun_clear(&f).unwrap_err().contains("HKCU"));
    f.autorun = Err("access denied".into());
    assert!(autorun_clear(&f).is_err());
}

// ---- a running herdr with no panes, or one that reads as down ---------------------------

#[test]
fn a_live_herdr_that_reads_as_down_while_herdr_runs_is_refused_with_no_call() {
    let down: Vec<(&str, Spoil)> = vec![
        ("no markers", Box::new(|f| (f.api, f.client) = (None, None))),
        ("process gone", Box::new(|f| f.processes.clear())),
        ("process dead", Box::new(|f| f.old_process().alive = false)),
    ];
    for (what, spoil) in down {
        let mut f = FakeLive::healthy();
        spoil(&mut f);
        assert!(lane_gate(&f, Path::new(LANE)).is_err(), "{what}");
        assert_eq!(f.calls(), 0, "{what}");
    }
}

#[test]
fn a_running_server_with_no_panes_is_clear() {
    let mut f = FakeLive::healthy();
    f.panes = Ok((0, Vec::new()));
    let facts = lane_gate(&f, Path::new(LANE)).unwrap();
    assert_eq!(facts.pane_count, 0);
    assert_eq!(facts.server.as_ref().map(|s| s.pid), Some(PID));
}

// ---- the old herdr, down or running -------------------------------------------------------

/// A stock `herdr.exe` the markers don't name.
fn other_home_herdr() -> (u32, ProcessFacts) {
    (
        PID + 100,
        ProcessFacts {
            alive: true,
            image: r"D:\tools\herdr\herdr.exe".into(),
            start_time: START,
        },
    )
}

#[test]
fn a_stock_herdr_in_another_home_is_ignored() {
    let mut f = FakeLive::stopped();
    f.processes.push(other_home_herdr());
    assert!(old_herdr_is_down(&f));
    let facts = lane_gate(&f, Path::new(LANE)).unwrap();
    assert_eq!((facts.server, facts.pane_count), (None, 0));
    assert_eq!(f.calls(), 0);
}

#[test]
fn a_stock_herdr_in_another_home_does_not_hide_a_running_old_herdr() {
    let mut f = FakeLive::healthy();
    f.processes.push(other_home_herdr());
    assert!(!old_herdr_is_down(&f));
    // The five steps run: a pane elsewhere passes with the count ...
    let facts = lane_gate(&f, Path::new(LANE)).unwrap();
    assert_eq!(facts.server.map(|s| s.pid), Some(PID));
    assert_eq!(f.calls(), 2);
    // ... and a pane in the worktree refuses.
    f.panes.as_mut().unwrap().1[1].cwd = Some(LANE.into());
    assert!(refused(&f).contains("already has a pane there"));
}

#[test]
fn a_marker_naming_a_live_stock_herdr_is_not_down_even_with_its_pipe_gone() {
    let mut f = FakeLive::healthy();
    f.pipe = PipeProbe::Absent;
    f.client = None;
    assert!(!old_herdr_is_down(&f));
    assert!(lane_gate(&f, Path::new(LANE)).is_err());
    assert_eq!(f.calls(), 0);
}

#[test]
fn the_client_marker_alone_naming_a_live_herdr_is_not_down() {
    let mut f = FakeLive::healthy();
    (f.api, f.pipe) = (None, PipeProbe::Absent);
    assert!(!old_herdr_is_down(&f));
    assert!(lane_gate(&f, Path::new(LANE)).is_err());
    assert_eq!(f.calls(), 0);
}

#[test]
fn a_pipe_that_is_there_or_unprobeable_is_not_down() {
    for pipe in [PipeProbe::Present, PipeProbe::Other(5)] {
        let mut f = FakeLive::stopped();
        f.pipe = pipe;
        assert!(!old_herdr_is_down(&f), "{pipe:?}");
        assert!(lane_gate(&f, Path::new(LANE)).is_err(), "{pipe:?}");
        assert_eq!(f.calls(), 0, "{pipe:?}");
    }
}

#[test]
fn a_marker_naming_a_dead_or_reused_pid_is_down() {
    let spoil: Vec<(&str, Spoil)> = vec![
        ("dead", Box::new(|f| f.old_process().alive = false)),
        (
            "another program",
            Box::new(|f| f.old_process().image = r"C:\Windows\notepad.exe".into()),
        ),
        ("not to be opened", Box::new(|f| f.processes.clear())),
    ];
    for (what, spoil) in spoil {
        let mut f = FakeLive::healthy();
        f.pipe = PipeProbe::Absent;
        spoil(&mut f);
        assert!(old_herdr_is_down(&f), "{what}");
    }
}

/// No stock herdr runs beside the installed Keitora once it has replaced the Tauri app: an
/// old herdr that is provably down (its pipe gone, and no marker naming a live herdr) leaves
/// the lane clear, with no herdr call.
#[test]
fn a_provably_down_old_herdr_leaves_the_lane_clear_with_no_call() {
    let down: Vec<(&str, Spoil)> = vec![
        ("no markers", Box::new(|f| (f.api, f.client) = (None, None))),
        (
            "no api marker, the client's pid gone",
            Box::new(|f| {
                f.api = None;
                f.processes.clear();
            }),
        ),
        ("process gone", Box::new(|f| f.processes.clear())),
        ("process dead", Box::new(|f| f.old_process().alive = false)),
        (
            "the pid is another program",
            Box::new(|f| f.old_process().image = r"C:\Windows\notepad.exe".into()),
        ),
    ];
    for (what, spoil) in down {
        let mut f = FakeLive::healthy();
        f.pipe = PipeProbe::Absent;
        spoil(&mut f);
        let facts = lane_gate(&f, Path::new(LANE)).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!((facts.server, facts.pane_count), (None, 0), "{what}");
        assert_eq!(f.calls(), 0, "{what}");
    }
}

/// Anything short of proof goes through the five steps: a running old herdr with a pane in
/// or above the worktree refuses, and so does every doubt (its pipe there while it reads as
/// down, a herdr on a reused marker PID, a pane list that doesn't parse). Panes elsewhere
/// pass with their count.
#[test]
fn a_running_old_herdr_with_a_pane_in_or_above_the_worktree_refuses() {
    let mut cases: Vec<(&str, FakeLive)> = Vec::new();
    let mut f = FakeLive::healthy();
    f.panes.as_mut().unwrap().1[1].cwd = Some(format!(r"{LANE}\src"));
    cases.push(("a pane in the worktree", f));
    let mut f = FakeLive::healthy();
    f.panes.as_mut().unwrap().1[1].cwd = Some(r"D:\repos\proj-wt".into());
    cases.push(("a pane above it", f));
    let mut f = FakeLive::healthy();
    f.api = None;
    cases.push(("no api marker, but its pipe is there", f));
    let mut f = FakeLive::healthy();
    f.old_process().start_time = START + 20_000_000;
    f.pipe = PipeProbe::Absent;
    cases.push(("a herdr on a reused pid", f));
    let mut f = FakeLive::healthy();
    f.panes = Err("unparsable".into());
    cases.push(("unparsable", f));
    for (what, f) in cases {
        let r = lane_gate(&f, Path::new(LANE));
        assert!(r.is_err(), "{what} passed: {r:?}");
    }
    let f = FakeLive::healthy();
    let facts = lane_gate(&f, Path::new(LANE)).unwrap();
    assert_eq!(facts.pane_count, 2);
    assert_eq!(facts.server.map(|s| s.pid), Some(PID));
}
