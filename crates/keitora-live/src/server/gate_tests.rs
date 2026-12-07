use super::*;
use crate::server::live_fakes::{FakeLive, LANE, MARKED, PID, START};
use crate::server::platform::WindowsRules;

/// One way to spoil a healthy machine.
type Spoil = Box<dyn Fn(&mut FakeLive)>;

fn refused(f: &FakeLive) -> String {
    lane_gate(&WindowsRules, f, Path::new(LANE)).expect_err("refused")
}

#[test]
fn a_healthy_server_with_panes_elsewhere_passes_with_its_count() {
    let f = FakeLive::healthy();
    let facts = lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap();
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

// The steps the gate shares with the harness's guards: each refusal by name, a stale marker
// as no server, and the caller's own image rule.
#[test]
fn marked_server_names_each_refusal_and_takes_the_callers_image_rule() {
    let f = FakeLive::healthy();
    let process = |pid| f.process(pid);
    let any = |_: &str| true;
    let served = || PipeProbe::Present;
    let found = marked_server(f.markers(), &process, &any, &served)
        .unwrap()
        .unwrap();
    assert_eq!((found.api.pid, found.client.pid), (PID, PID));
    assert_eq!(
        marked_server(f.markers(), &process, &|_| false, &served),
        Err(MarkedRefusal::Image {
            pid: PID,
            image: found.facts.image.clone()
        })
    );
    let m = |pid| Some(Marker { pid, nanos: MARKED });
    assert_eq!(
        marked_server((None, None), &process, &any, &served),
        Ok(None)
    );
    for one in [(m(PID), None), (None, m(PID))] {
        assert_eq!(
            marked_server(one, &process, &any, &served),
            Err(MarkedRefusal::OneMarker)
        );
    }
    assert_eq!(
        marked_server((m(PID), m(PID + 1)), &process, &any, &served),
        Err(MarkedRefusal::Disagree {
            api: PID,
            client: PID + 1
        })
    );
    let late = |pid| {
        f.process(pid).map(|mut p| {
            p.start_time = START + 20_000_000;
            p
        })
    };
    assert_eq!(
        marked_server(f.markers(), &late, &any, &served),
        Err(MarkedRefusal::ReusedPid { pid: PID })
    );
}

// A PID that can't be opened is gone or not ours to read: only the pipe tells which.
#[test]
fn an_unopenable_marker_pid_is_stale_only_while_its_pipe_is_absent() {
    let f = FakeLive::healthy();
    let process = |pid| f.process(pid);
    let any = |_: &str| true;
    let m = |pid| Some(Marker { pid, nanos: MARKED });
    let gone = (m(PID + 7), m(PID + 7));
    assert_eq!(
        marked_server(gone, &process, &any, &|| PipeProbe::Absent),
        Ok(None)
    );
    for probe in [PipeProbe::Present, PipeProbe::Other(5)] {
        assert_eq!(
            marked_server(gone, &process, &any, &|| probe),
            Err(MarkedRefusal::Unopenable {
                pid: PID + 7,
                probe
            }),
            "{probe:?}"
        );
    }
    // A dead process is stale whatever the pipe says: no probe is needed.
    let dead = |pid| {
        f.process(pid).map(|mut p| {
            p.alive = false;
            p
        })
    };
    let unprobed = || -> PipeProbe { panic!("a dead process needs no probe") };
    assert_eq!(marked_server(f.markers(), &dead, &any, &unprobed), Ok(None));
}

// A leftover marker whose PID another program took started after the marker was written:
// that is judged before the image, so with no pipe it is no server, not a refusal forever.
#[test]
fn a_reused_marker_pid_is_judged_before_the_image_and_by_the_pipe() {
    let f = FakeLive::healthy();
    let reused = |pid| {
        f.process(pid).map(|mut p| {
            p.start_time = START + 20_000_000;
            p.image = r"C:\x\notepad.exe".into();
            p
        })
    };
    let herdr_only = |image: &str| is_herdr_image(image);
    assert_eq!(
        marked_server(f.markers(), &reused, &herdr_only, &|| PipeProbe::Absent),
        Ok(None)
    );
    for probe in [PipeProbe::Present, PipeProbe::Other(5)] {
        assert_eq!(
            marked_server(f.markers(), &reused, &herdr_only, &|| probe),
            Err(MarkedRefusal::ReusedPid { pid: PID }),
            "{probe:?}"
        );
    }
}

// The gate itself: a reused PID, or one that can't be opened, with no live pipe is no
// server (and no call); with the pipe there it refuses, still before any call.
#[test]
fn the_gate_reads_a_leftover_marker_with_no_pipe_as_no_server() {
    let spoil: Vec<(&str, Spoil)> = vec![
        (
            "a reused pid",
            Box::new(|f| {
                let p = f.old_process();
                p.start_time = START + 20_000_000;
                p.image = r"C:\x\notepad.exe".into();
            }),
        ),
        ("not to be opened", Box::new(|f| f.processes.clear())),
    ];
    for (what, spoil) in spoil {
        let mut f = FakeLive::healthy();
        spoil(&mut f);
        let e = live_server(&f).expect_err(what);
        assert!(e.contains("pipe"), "{what}: {e}");
        f.pipe = PipeProbe::Other(5);
        let e = live_server(&f).expect_err(what);
        assert!(e.contains("pipe"), "{what}: {e}");
        f.pipe = PipeProbe::Absent;
        assert_eq!(live_server(&f), Ok(None), "{what}");
        assert!(old_herdr_is_down(&f), "{what}");
        assert_eq!(
            lane_gate(&WindowsRules, &f, Path::new(LANE))
                .unwrap()
                .server,
            None,
            "{what}"
        );
        assert_eq!(f.calls(), 0, "{what}");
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
    assert!(lane_gate(&WindowsRules, &f, Path::new(LANE)).is_ok());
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
        let r = lane_gate(&WindowsRules, &f, Path::new(LANE));
        assert!(r.is_err(), "{what} passed: {r:?}");
    }
}

#[test]
fn no_live_server_reads_as_none_with_no_call_but_the_gate_refuses_while_herdr_runs() {
    let mut f = FakeLive::healthy();
    (f.api, f.client) = (None, None);
    assert_eq!(live_server(&f), Ok(None));
    assert!(lane_gate(&WindowsRules, &f, Path::new(LANE)).is_err());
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
        assert!(
            lane_gate(&WindowsRules, &f, Path::new(LANE)).is_err(),
            "{what}"
        );
        assert_eq!(f.calls(), 0, "{what}");
    }
}

#[test]
fn a_running_server_with_no_panes_is_clear() {
    let mut f = FakeLive::healthy();
    f.panes = Ok((0, Vec::new()));
    let facts = lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap();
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
            uid: None,
        },
    )
}

#[test]
fn a_stock_herdr_in_another_home_is_ignored() {
    let mut f = FakeLive::stopped();
    f.processes.push(other_home_herdr());
    assert!(old_herdr_is_down(&f));
    let facts = lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap();
    assert_eq!((facts.server, facts.pane_count), (None, 0));
    assert_eq!(f.calls(), 0);
}

#[test]
fn a_stock_herdr_in_another_home_does_not_hide_a_running_old_herdr() {
    let mut f = FakeLive::healthy();
    f.processes.push(other_home_herdr());
    assert!(!old_herdr_is_down(&f));
    // The five steps run: a pane elsewhere passes with the count ...
    let facts = lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap();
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
    assert!(lane_gate(&WindowsRules, &f, Path::new(LANE)).is_err());
    assert_eq!(f.calls(), 0);
}

#[test]
fn the_client_marker_alone_naming_a_live_herdr_is_not_down() {
    let mut f = FakeLive::healthy();
    (f.api, f.pipe) = (None, PipeProbe::Absent);
    assert!(!old_herdr_is_down(&f));
    assert!(lane_gate(&WindowsRules, &f, Path::new(LANE)).is_err());
    assert_eq!(f.calls(), 0);
}

#[test]
fn a_pipe_that_is_there_or_unprobeable_is_not_down() {
    for pipe in [PipeProbe::Present, PipeProbe::Other(5)] {
        let mut f = FakeLive::stopped();
        f.pipe = pipe;
        assert!(!old_herdr_is_down(&f), "{pipe:?}");
        assert!(
            lane_gate(&WindowsRules, &f, Path::new(LANE)).is_err(),
            "{pipe:?}"
        );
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
        let facts =
            lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap_or_else(|e| panic!("{what}: {e}"));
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
        let r = lane_gate(&WindowsRules, &f, Path::new(LANE));
        assert!(r.is_err(), "{what} passed: {r:?}");
    }
    let f = FakeLive::healthy();
    let facts = lane_gate(&WindowsRules, &f, Path::new(LANE)).unwrap();
    assert_eq!(facts.pane_count, 2);
    assert_eq!(facts.server.map(|s| s.pid), Some(PID));
}

/// The gate with socket peers, on every system.
mod peers {
    use std::sync::atomic::Ordering;

    use super::super::*;
    use crate::server::live_fakes::{pane, FakePeers, PID};

    const LANE: &str = "/r/proj-wt/main";

    fn gate(f: &FakePeers) -> Result<LaneFacts, String> {
        lane_gate(&MacRules, f, Path::new(LANE))
    }

    fn proc(f: &mut FakePeers) -> &mut ProcessFacts {
        f.process[0].as_mut().unwrap()
    }

    #[test]
    fn a_healthy_server_with_panes_elsewhere_passes_with_its_count() {
        let f = FakePeers::healthy();
        let facts = gate(&f).unwrap();
        assert_eq!(facts.pane_count, 2);
        let server = facts.server.unwrap();
        assert_eq!(
            (server.pid, server.start_time, server.protocol),
            (PID, 77, 22)
        );
        assert_eq!(f.live.calls(), 2, "one status, one pane list");
        assert!(!old_herdr_is_down(&f));
    }

    #[test]
    fn a_doubtful_server_is_refused_before_any_herdr_call() {
        type Spoil = fn(&mut FakePeers);
        let spoil: [(&str, Spoil); 16] = [
            ("a silent API socket", |f| f.probes[0] = PipeProbe::Absent),
            ("a silent client socket", |f| {
                f.probes[1] = PipeProbe::Absent
            }),
            ("an API error", |f| f.probes[0] = PipeProbe::Other(13)),
            ("a client error", |f| f.probes[1] = PipeProbe::Other(13)),
            ("no API peer", |f| f.peers[0] = None),
            ("no client peer", |f| f.peers[1] = None),
            ("two peers", |f| {
                f.peers[1] = Some(Peer {
                    pid: PID + 1,
                    uid: Some(501),
                })
            }),
            ("another user's socket", |f| {
                f.peers[1] = Some(Peer {
                    pid: PID,
                    uid: Some(0),
                })
            }),
            ("this user unknown", |f| f.user = None),
            ("the process gone", |f| f.process[0] = None),
            ("another user's process", |f| proc(f).uid = Some(0)),
            ("the process dead", |f| proc(f).alive = false),
            ("not herdr", |f| proc(f).image = "/b/keitora-herdr".into()),
            ("another case of herdr", |f| {
                proc(f).image = "/b/Herdr".into()
            }),
            ("no start time", |f| proc(f).start_time = 0),
            ("a process that changes", |f| {
                let mut next = f.process[0].clone().unwrap();
                next.start_time += 1;
                f.process.push(Some(next));
            }),
        ];
        for (what, spoil) in spoil {
            let mut f = FakePeers::healthy();
            spoil(&mut f);
            let e = gate(&f).expect_err(what);
            assert_eq!(f.live.calls(), 0, "{what}: {e}");
            assert!(!old_herdr_is_down(&f), "{what}");
            f.reads.store(0, Ordering::SeqCst);
            assert!(live_server(&f).is_err(), "{what}");
        }
    }

    #[test]
    fn a_status_must_vouch_for_exactly_the_live_socket() {
        for socket in [
            None,
            Some("/Users/x/.keitora/other.sock"),
            Some("/users/x/.keitora/herdr/config/herdr/herdr.sock"),
        ] {
            let mut f = FakePeers::healthy();
            f.live.status.as_mut().unwrap().socket = socket.map(str::to_string);
            assert!(gate(&f).is_err(), "{socket:?}");
            assert_eq!(f.live.calls(), 1);
        }
    }

    #[test]
    fn a_pane_in_above_or_under_the_lane_is_refused() {
        for cwd in [LANE, "/r/proj-wt", "/r/proj-wt/main/src"] {
            let mut f = FakePeers::healthy();
            f.live.panes = Ok((1, vec![pane("p1", Some(cwd))]));
            assert!(gate(&f).unwrap_err().contains("p1"), "{cwd}");
        }
        // Wrongly refusing is safe, so case never tells two folders apart here.
        let mut f = FakePeers::healthy();
        f.live.panes = Ok((1, vec![pane("p1", Some("/R/Proj-WT/Main"))]));
        assert!(gate(&f).is_err());
    }

    /// With no socket file at all, another home's herdr is never looked for.
    #[test]
    fn no_socket_files_leave_a_lane_clear_with_nothing_listed() {
        let mut f = FakePeers::stopped();
        f.stock = Ok(Some(99));
        assert_eq!(gate(&f).unwrap().server, None);
        assert_eq!(live_server(&f), Ok(None));
        assert!(old_herdr_is_down(&f));
        assert_eq!(f.listed.load(Ordering::SeqCst), 0);
        assert_eq!(f.live.calls(), 0);
    }

    /// A busy server's socket reads as a leftover file: any stock herdr server may be it.
    #[test]
    fn leftover_socket_files_are_clear_only_while_no_stock_herdr_server_runs() {
        let mut f = FakePeers::stopped();
        f.missing = false;
        assert!(gate(&f).is_ok());
        assert_eq!(f.listed.load(Ordering::SeqCst), 1);
        f.stock = Ok(Some(99));
        assert!(gate(&f).unwrap_err().contains("process 99"));
        assert!(!old_herdr_is_down(&f));
        f.stock = Err("no list".into());
        assert!(gate(&f).unwrap_err().contains("no list"));
        assert_eq!(f.live.calls(), 0);
    }

    #[test]
    fn a_stock_herdr_is_told_by_each_systems_own_spelling() {
        use crate::server::platform::WindowsRules;
        assert!(is_stock_herdr_image(r"C:\x\HERDR.exe", &WindowsRules));
        assert!(!is_stock_herdr_image("/b/herdr", &WindowsRules));
        assert!(is_stock_herdr_image("/b/herdr", &MacRules));
        for not in [
            "",
            "/b/herdr/",
            "/b/HERDR",
            "/b/herdr.exe",
            "/b/keitora-herdr",
        ] {
            assert!(!is_stock_herdr_image(not, &MacRules), "{not}");
        }
    }
}
