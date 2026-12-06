//! The stream client's contract: `PipePort` against an isolated keitora-herdr
//! server behaves like `MemServer` for the same scripted scenario (open,
//! write, resize, take over, exit).
//!
//! Ignored by default. It runs only with `KEITORA_STREAM_CONTRACT_BIN` naming a
//! built `keitora-herdr.exe` (with its `conpty\` folder beside it), and skips
//! when that is unset. The server is started only through the isolated guards
//! (`keitora_harness::isolated`): its own home under
//! `<temp>\keitora-perf\kgp-<id>`, its own Job, the live server's identity
//! and shared state checked before and after. Teardown terminates that Job and
//! kills by PID only this run's processes. The live server is never touched.

#![cfg(windows)]

use std::panic::AssertUnwindSafe;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use keitora_harness::isolated::{live_herdr_env, new_run_id, Guards, IsolatedServer, PERF_DIR};
use keitora_harness::perf::typing::Stats;
use keitora_live::server::herdr::HerdrClient;
use keitora_live::server::owned::OwnedPanes;
use keitora_term::stream::{
    derive_client_socket, ByteStream, EndReason, HistoryChunk, LinkError, MemServer, Out, PaneId,
    PipePort, Pump, Screen, Size, Snapshot, StreamEvent, StreamPort,
};

const BIN_ENV: &str = "KEITORA_STREAM_CONTRACT_BIN";
const WAIT: Duration = Duration::from_secs(15);
/// Typed one at a time; each one's echo is timed.
const ECHO_CHARS: &[u8] = b"zjxkvzjxkvzjxkvz";
const FIRST: Size = Size { cols: 80, rows: 24 };
const RESIZED: Size = Size {
    cols: 100,
    rows: 30,
};

/// What the scenario observes, in order, per stream.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Reset,
    Echoed,
    Resized(u16, u16),
    Ended(EndReason),
}

/// The far end's part of the scenario. The real server does all of it on
/// its own (the shell echoes, the second hello takes over, `exit` exits); the
/// scripted server is told.
trait Far {
    fn echo(&self, input: &[u8]);
    fn takeover(&self);
    fn exit(&self);
}

struct Scripted(MemServer);

impl Far for Scripted {
    fn echo(&self, input: &[u8]) {
        self.0.push(input);
    }
    fn takeover(&self) {
        self.0.takeover();
    }
    fn exit(&self) {
        self.0.exit();
    }
}

struct Real;

impl Far for Real {
    fn echo(&self, _input: &[u8]) {}
    fn takeover(&self) {}
    fn exit(&self) {}
}

#[derive(Default)]
struct Rec {
    resets: usize,
    /// Bytes fed since the last reset.
    fed: Vec<u8>,
    /// Every byte fed, and when the last feed came.
    last_feed: Option<Instant>,
    events: Vec<StreamEvent>,
    ended: Option<EndReason>,
}

impl Screen for Rec {
    fn reset(&mut self, _snapshot: &Snapshot) {
        self.resets += 1;
        self.fed.clear();
    }
    fn feed(&mut self, bytes: &[u8]) {
        self.fed.extend_from_slice(bytes);
        self.last_feed = Some(Instant::now());
    }
    fn event(&mut self, event: &StreamEvent) {
        self.events.push(event.clone());
    }
    fn history(&mut self, _chunk: &HistoryChunk) {}
}

struct Client {
    name: &'static str,
    stream: ByteStream,
    screen: Rec,
    woken: mpsc::Receiver<()>,
    trace: Vec<Step>,
}

impl Client {
    fn connect(name: &'static str, port: Arc<dyn StreamPort>, pane: &PaneId, size: Size) -> Self {
        let (tx, woken) = mpsc::channel();
        let tx = Mutex::new(tx);
        let stream = ByteStream::connect(
            port,
            pane.clone(),
            size,
            0,
            Arc::new(move || {
                let _ = tx.lock().unwrap().send(());
            }),
        );
        Self {
            name,
            stream,
            screen: Rec::default(),
            woken,
            trace: Vec::new(),
        }
    }

    /// Pumps until `done` holds; panics with the diagnostics after `WAIT`.
    fn pump_until(&mut self, what: &str, mut done: impl FnMut(&Rec) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            let pump = self.stream.pump(&mut self.screen);
            if let Pump::Ended(reason) = &pump {
                self.screen.ended = Some(reason.clone());
            }
            if done(&self.screen) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{}: timed out waiting for {what}; ended {:?}, {:?}",
                self.name,
                self.screen.ended,
                self.stream.diagnostics()
            );
            if !matches!(pump, Pump::Changed { more: true }) {
                let _ = self.woken.recv_timeout(Duration::from_millis(20));
            }
        }
    }

    fn until_reset(&mut self) {
        let before = self.screen.resets;
        self.pump_until("a reset", |s| s.resets > before);
        self.trace.push(Step::Reset);
    }

    /// Pumps until no bytes have arrived for `quiet` (a shell finishing its
    /// prompt); returns early on an end.
    fn settle(&mut self, quiet: Duration) {
        let start = Instant::now();
        self.pump_until("output to settle", |s| {
            s.ended.is_some() || s.last_feed.unwrap_or(start).elapsed() >= quiet
        });
    }

    /// Types `chars` one at a time and times each echo: from the send until a
    /// feed after it holds the character. Returns the times.
    fn echo(&mut self, far: &dyn Far, chars: &[u8]) -> Vec<Duration> {
        let mut times = Vec::new();
        for &c in chars {
            let from = self.screen.fed.len();
            let sent = Instant::now();
            self.stream.send(Out::Input(vec![c])).expect("send");
            far.echo(&[c]);
            self.pump_until("an echo", |s| s.fed[from.min(s.fed.len())..].contains(&c));
            times.push(sent.elapsed());
        }
        // Clear the typed line (Escape, in PSReadLine and cmd alike).
        self.stream.send(Out::Input(vec![0x1b])).expect("send");
        far.echo(&[0x1b]);
        self.trace.push(Step::Echoed);
        times
    }

    fn resize(&mut self, size: Size) {
        self.stream.send(Out::Resize(size)).expect("send");
        self.pump_until("the resize event", |s| {
            s.events.iter().any(|e| {
                matches!(e, StreamEvent::Resize { cols, rows, .. }
                    if *cols == size.cols && *rows == size.rows)
            })
        });
        self.trace.push(Step::Resized(size.cols, size.rows));
    }

    fn until_ended(&mut self) {
        self.pump_until("the end", |s| s.ended.is_some());
        let reason = self.screen.ended.clone().unwrap();
        self.trace.push(Step::Ended(reason));
        // Sticky.
        assert!(matches!(self.stream.pump(&mut self.screen), Pump::Ended(_)));
    }
}

/// The scenario, on any server: A opens, types, resizes; B takes over (A
/// ends), types, exits. Returns both traces and A's echo times.
fn scenario(
    far: &dyn Far,
    port: Arc<dyn StreamPort>,
    pane: &PaneId,
    quiet: Duration,
) -> (Vec<Step>, Vec<Step>, Vec<Duration>) {
    let mut a = Client::connect("A", port.clone(), pane, FIRST);
    a.until_reset();
    a.settle(quiet);
    let echoes = a.echo(far, ECHO_CHARS);
    a.resize(RESIZED);
    a.settle(quiet);

    far.takeover();
    let mut b = Client::connect("B", port, pane, RESIZED);
    b.until_reset();
    a.until_ended();
    b.settle(quiet);
    b.echo(far, b"z");
    b.settle(quiet);
    b.stream.send(Out::Input(b"exit\r".to_vec())).expect("send");
    far.exit();
    b.until_ended();

    for c in [&a, &b] {
        let d = c.stream.diagnostics();
        assert_eq!(
            (d.epoch, d.resyncs),
            (1, 0),
            "{}: one reset, no recovery: {d:?}",
            c.name
        );
    }
    (a.trace, b.trace, echoes)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// The real half: a pane on the isolated server, the scenario over
/// `PipePort`, and a refused non-takeover hello while B holds the pane.
fn real_half(server: &IsolatedServer, guards: &Guards) -> (Vec<Step>, Vec<Step>, Vec<Duration>) {
    let sockets = guards.iso_sockets();
    assert_eq!(
        derive_client_socket(&sockets.api),
        sockets.client,
        "the port derives the client socket the guards checked"
    );
    let client = HerdrClient::new(Arc::new(server.runner()), OwnedPanes::new());
    let cwd = guards.target().home.join("scratch");
    std::fs::create_dir_all(&cwd).expect("scratch dir under the isolated home");
    let pane = client
        .workspace_create(&cwd.to_string_lossy())
        .expect("workspace create on the isolated server");
    eprintln!(
        "isolated pane {} (terminal {})",
        pane.pane_id, pane.terminal_id
    );
    let target = PaneId(pane.terminal_id.clone());
    let port: Arc<dyn StreamPort> = Arc::new(PipePort::new(sockets.client.clone()));

    // A pane that does not exist ends the hello with NotFound.
    assert_eq!(
        port.open(&PaneId("no-such-pane".into()), FIRST, 0).err(),
        Some(LinkError::NotFound)
    );
    // A non-takeover hello while a Controller holds the pane is refused.
    let holder = port.open(&target, FIRST, 0).expect("holder");
    let polite = PipePort::new(sockets.client.clone()).with_takeover(false);
    match polite.open(&target, FIRST, 0) {
        Err(LinkError::Refused(msg)) => assert!(msg.contains("controller"), "{msg}"),
        other => panic!("expected Refused, got {:?}", other.err()),
    }
    holder.close();
    drop(holder);

    scenario(&Real, port, &target, Duration::from_millis(700))
}

#[test]
#[ignore = "starts an isolated keitora-herdr server; needs KEITORA_STREAM_CONTRACT_BIN"]
#[allow(clippy::disallowed_methods)] // a test reads its own environment
fn pipe_port_matches_mem_server_against_an_isolated_server() {
    let Some(bin) = std::env::var_os(BIN_ENV) else {
        eprintln!("skipped: {BIN_ENV} is not set");
        return;
    };

    let mem = MemServer::new(FIRST);
    let (mem_a, mem_b, _) = scenario(
        &Scripted(mem.clone()),
        mem.port(),
        &PaneId("mem".into()),
        Duration::from_millis(50),
    );

    let home = std::env::temp_dir().join(PERF_DIR).join(new_run_id());
    let vars: Vec<_> = std::env::vars_os().collect();
    let live_env = live_herdr_env(&vars).ok();
    let guards =
        Arc::new(Guards::for_process(bin.into(), home, Vec::new(), live_env).expect("guards"));
    let server = guards.clone().start().expect("isolated start");
    if let Some(r) = &server.start_report {
        eprintln!(
            "isolated server pid {} evidence {:?} live_leaks {} shared_state_changes {}",
            server.pid, r.evidence, r.live_leaks, r.shared_state_changes
        );
    }
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| real_half(&server, &guards)));
    let teardown = server.teardown();
    match &teardown {
        Ok(r) => eprintln!(
            "teardown: killed {:?} job_left {} left_running {} live_changes {} \
             shared_state_changes {} live_leaks {} evidence {:?}",
            r.killed,
            r.job_left,
            r.left_running,
            r.live_changes,
            r.shared_state_changes,
            r.live_leaks,
            r.evidence
        ),
        Err(e) => eprintln!("teardown FAILED: {e}"),
    }
    let (real_a, real_b, echoes) = match outcome {
        Ok(v) => v,
        Err(panic) => std::panic::resume_unwind(panic),
    };
    let report = teardown.expect("a clean teardown");
    assert_eq!(
        (
            report.job_left,
            report.left_running,
            report.live_changes,
            report.shared_state_changes,
            report.live_leaks
        ),
        (0, 0, 0, 0, 0)
    );

    let s = Stats::of(&echoes.iter().copied().map(ms).collect::<Vec<_>>());
    eprintln!(
        "input-to-echo over PipePort ({} chars): min {:.3} ms p50 {:.3} ms p95 {:.3} ms max {:.3} ms",
        s.n, s.min, s.p50, s.p95, s.max
    );

    let want_a = vec![
        Step::Reset,
        Step::Echoed,
        Step::Resized(RESIZED.cols, RESIZED.rows),
        Step::Ended(EndReason::TakenOver),
    ];
    let want_b = vec![
        Step::Reset,
        Step::Echoed,
        Step::Ended(EndReason::PaneExited),
    ];
    assert_eq!(mem_a, want_a, "MemServer, stream A");
    assert_eq!(mem_b, want_b, "MemServer, stream B");
    assert_eq!(real_a, mem_a, "PipePort and MemServer disagree on stream A");
    assert_eq!(real_b, mem_b, "PipePort and MemServer disagree on stream B");
}
