//! Keitora CLI (`keitora`) — a thin command layer over the `keitora-tasks` library.
//! Task tracking (`keitora task …`), session state (`keitora session …`), project
//! configuration (`keitora config …`) and the driver verbs (`keitora drive`, `send`,
//! `wait`, …) from the terminal.
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

mod drive;
mod gate;
mod hook_log;
mod roots;
mod status;
mod stop_capture;

use std::error::Error;
use std::io::IsTerminal;

use clap::{Parser, Subcommand};
use keitora_tasks::{
    current_worktree, find_legacy_config, migrate_legacy, resolve, BackendError, ClaimOutcome,
    Config, DispatchLogEntry, DispatchRequest, HookEvent, HookReply, ListFilter, LocalStore,
    PathRoots, ProjectConfig, ResolveError, Task, TaskBackend, TaskUpdate, UserConfig,
    WorktreeSession, PRIORITIES, STATUSES,
};
use serde_json::json;

#[cfg(test)]
mod hook_command_tests;
mod hook_payload;

#[derive(Parser)]
#[command(
    name = "keitora",
    about = "Keitora — task tracking, sessions, config, and driving other worktrees",
    version
)]
struct Cli {
    /// Emit machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Cross-worktree task tracking (list, claim, done, …)
    #[command(subcommand)]
    Task(TaskCmd),
    /// Record this worktree's agent session state (used by agent hooks)
    Session {
        /// One of: idle | busy | waiting | offline, or `gate` (the permission hook of a
        /// driven session)
        state: String,
        /// Read the hook's JSON payload from stdin and take the worktree from its
        /// `cwd` (else `workspacePaths[0]`); never fails the hook
        #[arg(long)]
        stdin_payload: bool,
        /// With `--stdin-payload`: do nothing unless the payload has `fullyIdle: true`
        #[arg(long, requires = "stdin_payload")]
        if_fully_idle: bool,
        /// `gate` only: the agent CLI running the hook (claude | codex)
        #[arg(long)]
        provider: Option<String>,
        /// `idle` only (Stop hook): record the turn's last reply from the hook payload
        #[arg(long, conflicts_with = "stdin_payload")]
        stdin: bool,
        /// `idle` only (StopFailure hook): record that the turn ended with an error
        #[arg(long)]
        failed: bool,
        /// Read the hook's JSON payload from stdin and record its `session_id` with
        /// the state; prints nothing
        #[arg(long, conflicts_with = "stdin_payload")]
        payload_session: bool,
    },
    /// Manage project configuration
    #[command(subcommand)]
    Config(ConfigCmd),
    /// Bind this worktree as the driver of another
    #[command(long_about = drive::DRIVE_GUIDANCE)]
    Drive(drive::DriveArgs),
    /// End a drive binding
    Release(drive::ReleaseArgs),
    /// List drive bindings in this project
    Drives,
    /// Send a prompt to a driven worktree
    Send(drive::SendArgs),
    /// Block until a driven worktree finishes its turn, needs a decision, stalls, or has a send refused
    Wait(drive::WaitArgs),
    /// Read a driven worktree's pane tail or last reply
    Read(drive::ReadArgs),
    /// List pending brokered prompts
    Prompts(drive::PromptsArgs),
    /// Decide a brokered prompt
    Answer(drive::AnswerArgs),
    /// Start a fresh conversation in a driven worktree, optionally on another provider
    Reset(drive::ResetArgs),
    /// Switch a driven worktree's provider, carrying context (needs a human confirm)
    Swap(drive::SwapArgs),
    /// Start a driven worktree's agent when it isn't running (resuming its conversation)
    Wake(drive::WakeArgs),
    /// Show what the running Keitora app knows: herdr link, request pipeline,
    /// each worktree's session, and health findings
    #[command(long_about = STATUS_ABOUT)]
    Status {
        /// Show one worktree in detail (its findings and last turns)
        worktree: Option<String>,
    },
}

const STATUS_ABOUT: &str = "\
Show what the running Keitora app knows about this project, read from its status \
file and the project's task database: whether the app runs and sees herdr, whether \
the request pipeline is alive, each worktree's session as the app sees it (and its \
hook row), and the app's health findings. With a worktree, also that worktree's \
findings in full and its last turns. Read-only: it never talks to herdr and never \
writes. Without a running app it shows the hook rows only.

Exit codes: 0 with output; 1 when the project can't be resolved; 4 for an unknown \
worktree.";

impl Cmd {
    /// The driver verb this command is, if it is one.
    fn into_verb(self) -> Option<drive::Verb> {
        Some(match self {
            Cmd::Drive(a) => drive::Verb::Drive(a),
            Cmd::Release(a) => drive::Verb::Release(a),
            Cmd::Drives => drive::Verb::Drives,
            Cmd::Send(a) => drive::Verb::Send(a),
            Cmd::Wait(a) => drive::Verb::Wait(a),
            Cmd::Read(a) => drive::Verb::Read(a),
            Cmd::Prompts(a) => drive::Verb::Prompts(a),
            Cmd::Answer(a) => drive::Verb::Answer(a),
            Cmd::Reset(a) => drive::Verb::Reset(a),
            Cmd::Swap(a) => drive::Verb::Swap(a),
            Cmd::Wake(a) => drive::Verb::Wake(a),
            Cmd::Task(_) | Cmd::Session { .. } | Cmd::Config(_) | Cmd::Status { .. } => {
                return None
            }
        })
    }
}

#[derive(Subcommand)]
enum TaskCmd {
    /// List tasks (open + active by default)
    List {
        /// Include archived (old done/cancelled) tasks
        #[arg(long)]
        all: bool,
        /// Only tasks assigned to this worktree
        #[arg(long)]
        mine: bool,
        /// Include backlog-status tasks
        #[arg(long)]
        backlog: bool,
    },
    /// Create a task
    New {
        title: String,
        #[arg(short = 'd', long = "desc")]
        desc: Option<String>,
        #[arg(short = 'p', long = "priority", default_value = "normal")]
        priority: String,
        /// Comma-separated tags
        #[arg(short = 't', long = "tags")]
        tags: Option<String>,
    },
    /// Show task details + activity log
    Show { id: i64 },
    /// Claim a task for this worktree
    Claim { id: i64 },
    /// Release a claim
    Unclaim { id: i64 },
    /// Mark a task done
    Done { id: i64 },
    /// Mark a task cancelled
    Cancel { id: i64 },
    /// Punt a task to the backlog
    Backlog { id: i64 },
    /// Update task fields
    Update {
        id: i64,
        #[arg(short = 't', long = "title")]
        title: Option<String>,
        #[arg(short = 'd', long = "desc")]
        desc: Option<String>,
        #[arg(short = 'p', long = "priority")]
        priority: Option<String>,
        #[arg(short = 's', long = "status")]
        status: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long = "pr")]
        pr: Option<String>,
    },
    /// Search tasks by title/description
    Find { term: String },
    /// Kanban board grouped by worktree
    Board {
        #[arg(long)]
        backlog: bool,
    },
    /// Add a dependency: <task_id> is blocked by <depends_on>
    Block { task_id: i64, depends_on: i64 },
    /// Remove a dependency
    Unblock { task_id: i64, depends_on: i64 },
    /// Show the dependency tree
    Deps { id: i64 },
    /// Permanently delete a task.
    #[command(visible_alias = "rm")]
    Delete { id: i64 },
    /// Ask the running Keitora app to send a task to a worktree's idle session now, as
    /// a board drag would. A busy, waiting or offline session is refused (queue work on
    /// the board instead). Needs the app running, with this project registered in it.
    Dispatch {
        id: i64,
        /// The worktree to dispatch onto
        #[arg(long)]
        worktree: String,
        /// Wait up to this many seconds for the app's outcome (0: don't wait)
        #[arg(long, default_value_t = 0)]
        wait: u64,
        /// After the prompt is sent, keep waiting (within --wait) until the worktree's
        /// agent claims the task; exit non-zero if it doesn't
        #[arg(long)]
        until_claimed: bool,
    },
    /// Stream session-state changes, dispatch-log entries and dispatch requests
    /// (one line per change; JSON lines with --json) until interrupted
    Watch {
        /// Only this worktree's changes
        #[arg(long)]
        worktree: Option<String>,
        /// Poll interval in milliseconds
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Scaffold a new keitora.toml in the current project root
    Init,
    /// Migrate a legacy task-config.json to keitora.toml
    Migrate,
    /// List registered projects and show which is active
    Projects,
    /// Set the active project by name
    Use {
        /// The name of a registered project (as shown by `config projects`)
        name: String,
    },
}

// ---- ANSI helpers ----
fn pri_marker(p: &str) -> &'static str {
    match p {
        "urgent" => "\x1b[31m■\x1b[0m",
        "high" => "\x1b[33m■\x1b[0m",
        "normal" => "\x1b[36m■\x1b[0m",
        "low" => "\x1b[90m■\x1b[0m",
        _ => "■",
    }
}
fn status_label(s: &str) -> String {
    let c = match s {
        "open" => "\x1b[37mopen\x1b[0m",
        "active" => "\x1b[32mactive\x1b[0m",
        "backlog" => "\x1b[35mbacklog\x1b[0m",
        "done" => "\x1b[90mdone\x1b[0m",
        "cancelled" => "\x1b[90mcancelled\x1b[0m",
        other => other,
    };
    c.to_string()
}

async fn print_task_row(backend: &dyn TaskBackend, t: &Task) -> Result<(), Box<dyn Error>> {
    let blocked = backend.blocked_by(t.id).await?;
    let blocked_str = if blocked.is_empty() {
        String::new()
    } else {
        let ids = blocked
            .iter()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(",");
        format!(" \x1b[31m[blocked by {ids}]\x1b[0m")
    };
    let assignee = t
        .assigned_to
        .as_deref()
        .map(|a| format!("\x1b[35m@{a}\x1b[0m"))
        .unwrap_or_default();
    let tags = if t.tags.is_empty() {
        String::new()
    } else {
        format!(" \x1b[90m[{}]\x1b[0m", t.tags.join(","))
    };
    println!(
        "  {} #{}  {}  {}  {}{}{}",
        pri_marker(&t.priority),
        t.id,
        status_label(&t.status),
        t.title,
        assignee,
        tags,
        blocked_str
    );
    Ok(())
}

fn validate(value: &str, allowed: &[&str], label: &str) -> Result<(), Box<dyn Error>> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "invalid {label} \"{value}\" — must be one of: {}",
            allowed.join(", ")
        )
        .into())
    }
}

/// The actor identity used for CLI-originated writes: the current git worktree name.
/// Matches the behaviour of `Store::open` which baked in `current_worktree()` at
/// construction time.
fn cli_actor() -> String {
    current_worktree()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The CLI serves the user's live Keitora, also when a test run built it.
    keitora_tasks::allow_live_paths();
    set_spawn_path();
    if let Err(e) = run().await {
        // An empty message means the verb already printed its result on stdout.
        let msg = e.to_string();
        if !msg.is_empty() {
            eprintln!("error: {msg}");
        }
        std::process::exit(drive::exit_code(e.as_ref()));
    }
}

/// On unix, the `PATH` `git` and `gh` run with: Homebrew's folders, `/usr/local/bin` and
/// `~/.local/bin` ahead of the inherited one, so an LFS checkout finds `git-lfs` however
/// the CLI was started. Asks no login shell.
fn set_spawn_path() {
    #[cfg(unix)]
    {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
        let inherited = std::env::var_os("PATH");
        let inherited = inherited.as_ref().map(|p| p.to_string_lossy());
        let path = keitora_tasks::prepend_path_dirs(
            &keitora_tasks::extra_path_dirs(home.as_deref().map(std::path::Path::new)),
            inherited.as_deref(),
        );
        keitora_tasks::set_unix_spawn_path(path.into());
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    let roots = roots::from_env();

    // The gate is a blocking hook that must exit 0 with no stray output on every path,
    // so it runs before anything here can fail (it resolves the project itself).
    if let Cmd::Session {
        ref state,
        ref provider,
        ..
    } = cli.cmd
    {
        if state == "gate" {
            gate::gate_main(&roots, provider.as_deref());
        }
    }

    // Config subcommands do not need the store; short-circuit before resolve().
    if let Cmd::Config(ref sub) = cli.cmd {
        return run_config(&roots, sub, cli.json);
    }

    let Cmd::Session {
        stdin_payload,
        if_fully_idle,
        ..
    } = cli.cmd
    else {
        return run_resolved(&roots, cli, None).await;
    };
    let invoked_by_hook = session_invoked_by_hook(&cli.cmd);

    // A session hook: its output is discarded, so failures go to the hook log.
    let result = if stdin_payload {
        // Move into the payload's directory before resolve(); a payload naming no
        // usable directory is a deliberate skip.
        match enter_payload_dir(if_fully_idle) {
            Ok(raw) => {
                // A fully idle Stop ends the turn: it also records the turn's reply,
                // so a driver's `wait` sees it finish.
                let turn_end = if_fully_idle.then_some(raw);
                run_resolved(&roots, cli, turn_end).await
            }
            Err(skip) => {
                if skip.logged() {
                    hook_log::log(&roots, keitora_tasks::HookLogLevel::Warn, &skip.message());
                }
                Ok(())
            }
        }
    } else {
        run_resolved(&roots, cli, None).await
    };
    // `--stdin-payload` never fails the hook (an agent must not break on Keitora's
    // account).
    finish_session(result, stdin_payload, invoked_by_hook, |m| {
        hook_log::log(&roots, keitora_tasks::HookLogLevel::Error, m)
    })
}

/// Whether a `keitora session` command carries a flag only an agent hook passes.
/// A bare `keitora session <state>` is taken as run by hand.
fn session_invoked_by_hook(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Session {
            stdin_payload,
            stdin,
            failed,
            payload_session,
            ..
        } if *stdin_payload || *stdin || *failed || *payload_session
    )
}

/// A session command's result: an error is logged to the hook log when a hook ran
/// the command (`invoked_by_hook`), then swallowed in hook mode (the process exits
/// 0) or propagated otherwise.
fn finish_session(
    result: Result<(), Box<dyn Error>>,
    hook_mode: bool,
    invoked_by_hook: bool,
    log: impl FnOnce(&str),
) -> Result<(), Box<dyn Error>> {
    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            if invoked_by_hook {
                log(&e.to_string());
            }
            if hook_mode {
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

/// Read the hook payload from stdin and change into its directory, returning the
/// payload, or why the hook does nothing (unreadable, oversize, filtered out, no
/// such dir).
fn enter_payload_dir(if_fully_idle: bool) -> Result<Vec<u8>, hook_payload::PayloadSkip> {
    use hook_payload::{
        interpret_payload, read_capped, read_outcome, PayloadAction, PayloadSkip, MAX_PAYLOAD_BYTES,
    };
    let raw = read_outcome(read_capped(&mut std::io::stdin(), MAX_PAYLOAD_BYTES))?;
    let cwd = match interpret_payload(&raw, if_fully_idle) {
        PayloadAction::Run { cwd } => cwd,
        PayloadAction::Skip(why) => return Err(why),
    };
    if cwd.is_dir() && std::env::set_current_dir(&cwd).is_ok() {
        Ok(raw)
    } else {
        Err(PayloadSkip::NotADirectory(cwd))
    }
}

/// `$KEITORA_PROJECT`: a `keitora.toml`, or a folder with one, that resolution takes over
/// the registry and the working directory.
pub(crate) fn project_env() -> Option<String> {
    std::env::var("KEITORA_PROJECT").ok()
}

/// Everything after the config short-circuit: resolve the project, open the
/// stores and run the task or session command. `turn_end` is the payload of a hook
/// that already read stdin and ends a turn (see [`run_session`]).
async fn run_resolved(
    roots: &PathRoots,
    cli: Cli,
    turn_end: Option<Vec<u8>>,
) -> Result<(), Box<dyn Error>> {
    let config = resolve(roots, project_env().as_deref())
        .map(Config::from_project)
        .map_err(|e| -> Box<dyn Error> {
            match e {
                ResolveError::NotFound | ResolveError::NeedsOnboarding => {
                    "no keitora.toml found — run `keitora config init` to create one, \
                     or `keitora config migrate` if you have a legacy task-config.json"
                        .into()
                }
                ResolveError::Io(msg) => msg.into(),
            }
        })?;

    // Session hooks and the driver verbs need only the local store: they never open
    // the task backend (a GitHub backend must not be contacted to answer a prompt).
    let task = match cli.cmd {
        Cmd::Config(_) => unreachable!("handled above"),
        Cmd::Session {
            state,
            provider,
            stdin,
            failed,
            payload_session,
            ..
        } => {
            return run_session(
                &config,
                &state,
                provider.as_deref(),
                SessionCapture {
                    stdin,
                    failed,
                    turn_end: turn_end.as_deref(),
                    payload_session,
                },
                cli.json,
            )
        }
        Cmd::Task(task) => task,
        Cmd::Status { worktree } => {
            return run_status(roots, &config, worktree.as_deref(), cli.json)
        }
        other => {
            let verb = other.into_verb().ok_or("not a driver verb")?;
            return run_drive(roots, &config, verb, cli.json);
        }
    };

    let backend = keitora_tasks::open_backend(config.project_config())?;
    let local = LocalStore::open(&config.db_path)?;
    run_task(roots, task, backend.as_ref(), &local, &config, cli.json).await
}

/// How `keitora session` records the turn's reply, if at all.
struct SessionCapture<'a> {
    /// `--stdin`: read the Stop payload from stdin.
    stdin: bool,
    /// `--failed`: the turn ended with an error.
    failed: bool,
    /// A payload already read by `--stdin-payload --if-fully-idle` (Antigravity's
    /// Stop). Its reply text is usually empty: the payload carries no message and
    /// its transcript format isn't read, but the turn still counts as finished.
    turn_end: Option<&'a [u8]>,
    /// `--payload-session`: read stdin only for the payload's `session_id`.
    payload_session: bool,
}

/// The payload to record the turn's reply from, or `None` when this call records no
/// reply: empty for `--failed`, the already-read payload of a turn-ending
/// `--stdin-payload` hook (`idle` only), else stdin for `--stdin`.
fn reply_payload(
    state: &str,
    cap: &SessionCapture<'_>,
    read_stdin: impl FnOnce() -> Vec<u8>,
) -> Option<Vec<u8>> {
    if cap.failed {
        return Some(Vec::new());
    }
    if let Some(raw) = cap.turn_end.filter(|_| state == "idle") {
        return Some(raw.to_vec());
    }
    cap.stdin.then(read_stdin)
}

/// `keitora session <state>`: the hook entry point. Runs on every turn, so keep it
/// cheap: one targeted query for the active task id, no full list scan.
fn run_session(
    config: &Config,
    state: &str,
    provider: Option<&str>,
    cap: SessionCapture<'_>,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    check_session_flags(state, provider, cap.stdin, cap.failed)?;
    let local = LocalStore::open(&config.db_path)?;
    let me = cli_actor();
    let quiet = record_session(&local, &me, state, &cap, || {
        let input = std::io::stdin();
        let terminal = input.is_terminal();
        gate::read_bounded(
            input,
            stop_capture::STOP_STDIN_CAP,
            stop_capture::STOP_STDIN_TIMEOUT,
            terminal,
        )
    })?;
    if !quiet {
        emit_ok(json, &format!("  {me} session → {state}"))?;
    }
    Ok(())
}

/// Record `me`'s session `state`, and the turn's reply when this call ends one,
/// reading stdin through `read_stdin` at most once. Returns whether the command must
/// print nothing: the reply-capture and `--payload-session` forms run with stdout
/// attached to the agent (a `UserPromptSubmit` hook's stdout enters its context).
fn record_session(
    local: &LocalStore,
    me: &str,
    state: &str,
    cap: &SessionCapture<'_>,
    read_stdin: impl FnOnce() -> Vec<u8>,
) -> Result<bool, Box<dyn Error>> {
    let mut read_stdin = Some(read_stdin);
    let mut stdin = || read_stdin.take().map(|f| f()).unwrap_or_default();
    let payload = reply_payload(state, cap, &mut stdin);
    let capture = payload.is_some();
    // The writing agent's session: from the Stop payload already read, else from a
    // `--payload-session` read. Antigravity's `--stdin-payload` records none: its
    // payload's ids are not known to match the session herdr reports.
    let session_id = match &payload {
        Some(p) if cap.stdin => hook_payload::payload_session_id(p),
        _ if cap.payload_session => hook_payload::payload_session_id(&stdin()),
        _ => None,
    };
    // Exactly one turn per call, whatever the payload holds; a Stop repeated for the
    // same turn id is not a second turn. The recorder writes the reply before the
    // state, so whoever sees `idle` already sees the turn.
    let reply = payload.map(|payload| {
        let message = stop_capture::capture_message(cap.failed, &payload);
        let turn_id = cap
            .stdin
            .then(|| stop_capture::payload_turn_id(&payload))
            .flatten();
        (message, turn_id)
    });
    let event = HookEvent {
        state,
        session_id: session_id.as_deref(),
        reply: reply.as_ref().map(|(message, turn_id)| HookReply {
            message,
            turn_id: turn_id.as_deref(),
        }),
    };
    local.record_hook_event(me, &event)?;
    Ok(capture || cap.payload_session)
}

/// Run a driver verb against the project's local store and print its result. A
/// non-zero outcome (timeout, refusal) exits with its code after printing.
fn run_drive(
    roots: &PathRoots,
    config: &Config,
    verb: drive::Verb,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let local = LocalStore::open(&config.db_path).map_err(drive::store_err)?;
    let worktree_path = |w: &str| {
        config
            .worktree_path(w)
            .unwrap_or_else(|_| config.main_worktree_path().join(w))
    };
    let registered = || require_registered(roots, config);
    let read_stdin = |cap: usize| -> std::io::Result<Vec<u8>> {
        use std::io::Read as _;
        let mut buf = Vec::new();
        std::io::stdin().take(cap as u64).read_to_end(&mut buf)?;
        Ok(buf)
    };
    let worktree_cli = |w: &str| worktree_cli(roots, config, w);
    let ctx = drive::Ctx {
        local: &local,
        me: cli_actor(),
        worktrees: config.worktrees.clone(),
        worktree_path: &worktree_path,
        worktree_cli: &worktree_cli,
        registered: &registered,
        clock: &gate::RealClock,
        stdin: &read_stdin,
        project: config.project_config().project.name.clone(),
        status_db: Some(roots.status_db()),
    };
    let out = drive::run(&ctx, verb)?;
    println!("{}", out.render(json));
    if out.code != 0 {
        return Err(Box::new(drive::ExitError::new(out.code, "")));
    }
    Ok(())
}

/// `keitora status`: read-only over the project's task DB and the app's `status.db`.
fn run_status(
    roots: &PathRoots,
    config: &Config,
    worktree: Option<&str>,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let local = LocalStore::open_read_only(&config.db_path).map_err(drive::store_err)?;
    let worktree_cli = |w: &str| worktree_cli(roots, config, w);
    let status_db = roots.status_db();
    let input = status::StatusInput {
        local: &local,
        project: config.project_config().project.name.clone(),
        worktrees: config.worktrees.clone(),
        worktree_cli: &worktree_cli,
        status_db: Some(&status_db),
        now_ms: keitora_tasks::now_ms(),
    };
    let out = status::status(&input, worktree)?;
    println!("{}", out.render(json));
    Ok(())
}

/// The agent CLI worktree `w` of `config`'s project runs, by the registry under `roots`;
/// `None` when the registry can't be read.
fn worktree_cli(roots: &PathRoots, config: &Config, w: &str) -> Option<keitora_tasks::CliKind> {
    let user = UserConfig::load_from(&roots.registry_path()).ok()?;
    let entry = config.project_config().worktree_entry(w);
    Some(keitora_tasks::resolve_cli(entry.as_ref(), &user))
}

/// The app only reads requests from the DBs of projects in its registry; anywhere
/// else a request would sit unread until it expired.
fn require_registered(roots: &PathRoots, config: &Config) -> Result<(), String> {
    let root = &config.project_config().root;
    let registry = UserConfig::load_from(&roots.registry_path()).map_err(|e| e.to_string())?;
    if registry.project_ref_by_root(root).is_none() {
        return Err(unregistered_message(root));
    }
    Ok(())
}

/// Reject flag combinations `keitora session` doesn't support.
fn check_session_flags(
    state: &str,
    provider: Option<&str>,
    stdin: bool,
    failed: bool,
) -> Result<(), Box<dyn Error>> {
    if provider.is_some() {
        return Err("--provider applies to `session gate` only".into());
    }
    if (stdin || failed) && state != "idle" {
        return Err("--stdin and --failed apply to `session idle` only".into());
    }
    Ok(())
}

/// Dispatch the `keitora task …` subcommands. Split from `run` so the top-level
/// `Cmd` stays a flat task/session/config tree.
async fn run_task(
    roots: &PathRoots,
    task: TaskCmd,
    backend: &dyn TaskBackend,
    local: &LocalStore,
    config: &Config,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let me = cli_actor();

    match task {
        TaskCmd::List { all, mine, backlog } => {
            let filter = ListFilter {
                include_archived: all,
                include_backlog: backlog,
                assigned_to: if mine { Some(me.to_string()) } else { None },
                archive_days: config.archive_days,
            };
            let tasks = backend.list(&filter).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&tasks)?);
            } else if tasks.is_empty() {
                println!("  No tasks found.");
            } else {
                for t in &tasks {
                    print_task_row(backend, &t.task).await?;
                }
            }
        }

        TaskCmd::New {
            title,
            desc,
            priority,
            tags,
        } => {
            validate(&priority, &PRIORITIES, "priority")?;
            let tag_vec: Vec<String> = tags
                .map(|s| {
                    s.split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let task = backend
                .create(
                    &me,
                    &title,
                    desc.as_deref().unwrap_or(""),
                    &priority,
                    &tag_vec,
                    None,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&task)?);
            } else {
                println!("  Created task #{}: {}", task.id, task.title);
            }
        }

        TaskCmd::Show { id } => {
            let twd = backend
                .get(id)
                .await?
                .ok_or_else(|| format!("task #{id} not found"))?;
            if json {
                let logs = backend.logs(id, 20).await?;
                let mut v = serde_json::to_value(&twd)?;
                v.as_object_mut()
                    .unwrap()
                    .insert("logs".into(), serde_json::to_value(logs)?);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                let t = &twd.task;
                println!("\n  #{}  {}", t.id, t.title);
                println!(
                    "  Status: {}  Priority: {}",
                    status_label(&t.status),
                    t.priority
                );
                if let Some(a) = &t.assigned_to {
                    println!("  Assigned: @{a}");
                }
                if !t.description.is_empty() {
                    println!("  Description: {}", t.description);
                }
                if !t.tags.is_empty() {
                    println!("  Tags: {}", t.tags.join(", "));
                }
                if let Some(b) = &t.branch {
                    println!("  Branch: {b}");
                }
                if let Some(p) = &t.pr_url {
                    println!("  PR: {p}");
                }
                if !twd.blocked_by.is_empty() {
                    let ids = twd
                        .blocked_by
                        .iter()
                        .map(|b| format!("#{b}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!("  \x1b[31mBlocked by: {ids}\x1b[0m");
                }
                if !twd.blocks.is_empty() {
                    let ids = twd
                        .blocks
                        .iter()
                        .map(|b| format!("#{b}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!("  Blocks: {ids}");
                }
                println!("  Created: {}  Updated: {}", t.created_at, t.updated_at);
                let logs = backend.logs(id, 20).await?;
                if !logs.is_empty() {
                    println!("\n  Activity:");
                    for l in logs {
                        println!(
                            "    {}  @{}  {}  {}",
                            l.created_at, l.worktree, l.action, l.detail
                        );
                    }
                }
                println!();
            }
        }

        TaskCmd::Claim { id } => {
            let (task, msg) = match backend.claim(id, &me).await? {
                ClaimOutcome::Claimed(t) => (t, format!("  Claimed task #{id} for @{me}")),
                ClaimOutcome::AlreadyYours(t) => {
                    (t, format!("  Task #{id} is already yours (@{me})"))
                }
                ClaimOutcome::ClaimedUnverified(t) => (
                    t,
                    format!(
                        "  Claim submitted for #{id} — verify it stuck (eventually-consistent backend)"
                    ),
                ),
            };
            emit_task_msg(json, &task, &msg)?;
        }
        TaskCmd::Unclaim { id } => {
            backend.unclaim(id, &me).await?;
            emit_ok(json, &format!("  Released task #{id}"))?;
        }
        TaskCmd::Done { id } => {
            let outcome = backend.set_done(id, &me).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({ "task": outcome.task, "unblocked": outcome.unblocked })
                    )?
                );
            } else {
                println!("  Completed task #{id}");
                if !outcome.unblocked.is_empty() {
                    let ids = outcome
                        .unblocked
                        .iter()
                        .map(|u| format!("#{u}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!("  Unblocked: {ids}");
                }
            }
        }
        TaskCmd::Cancel { id } => {
            backend.cancel(id, &me).await?;
            emit_ok(json, &format!("  Cancelled task #{id}"))?;
        }
        TaskCmd::Backlog { id } => {
            backend.backlog(id, &me).await?;
            emit_ok(json, &format!("  Moved task #{id} to backlog"))?;
        }

        TaskCmd::Update {
            id,
            title,
            desc,
            priority,
            status,
            branch,
            pr,
        } => {
            if let Some(p) = &priority {
                validate(p, &PRIORITIES, "priority")?;
            }
            if let Some(s) = &status {
                validate(s, &STATUSES, "status")?;
            }
            let upd = TaskUpdate {
                title,
                description: desc,
                priority,
                status,
                branch,
                pr_url: pr,
            };
            backend.update(id, &me, &upd).await?;
            emit_ok(json, &format!("  Updated task #{id}"))?;
        }

        TaskCmd::Find { term } => {
            let tasks = backend.find(&term, config.archive_days).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&tasks)?);
            } else if tasks.is_empty() {
                println!("  No tasks matching \"{term}\"");
            } else {
                for t in &tasks {
                    print_task_row(backend, t).await?;
                }
            }
        }

        TaskCmd::Board { backlog } => {
            let filter = ListFilter {
                include_archived: false,
                include_backlog: backlog,
                assigned_to: None,
                archive_days: config.archive_days,
            };
            let tasks = backend.list(&filter).await?;

            // Columns: open, each worktree, [backlog], done.
            let mut order: Vec<String> = vec!["open".into()];
            order.extend(config.worktrees.iter().cloned());
            if backlog {
                order.push("backlog".into());
            }
            order.push("done".into());

            let mut columns: std::collections::BTreeMap<String, Vec<Task>> =
                std::collections::BTreeMap::new();
            for col in &order {
                columns.insert(col.clone(), Vec::new());
            }
            for twd in tasks {
                let t = twd.task;
                let col = if t.status == "done" || t.status == "cancelled" {
                    "done".to_string()
                } else if t.status == "backlog" {
                    if backlog {
                        "backlog".to_string()
                    } else {
                        continue;
                    }
                } else if let Some(a) = &t.assigned_to {
                    if columns.contains_key(a) {
                        a.clone()
                    } else {
                        "open".to_string()
                    }
                } else {
                    "open".to_string()
                };
                columns.get_mut(&col).unwrap().push(t);
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&columns)?);
            } else {
                for col in &order {
                    let list = &columns[col];
                    if col == "done" && list.is_empty() {
                        continue;
                    }
                    println!("\n  \x1b[1m{}\x1b[0m ({})", col.to_uppercase(), list.len());
                    for t in list {
                        print_task_row(backend, t).await?;
                    }
                }
                println!();
            }
        }

        TaskCmd::Block {
            task_id,
            depends_on,
        } => {
            // The backend returns `Conflict("dependency already exists")` for a
            // duplicate edge (the universal contract — see backend_tests). Absorb that
            // one as idempotent success ("already blocked"); other conflicts (self-dep,
            // cycle) stay errors.
            match backend.add_dep(task_id, depends_on, &me).await {
                Ok(()) => emit_ok(
                    json,
                    &format!("  Task #{task_id} now blocked by #{depends_on}"),
                )?,
                Err(BackendError::Conflict(msg)) if msg.contains("already exists") => emit_ok(
                    json,
                    &format!("  Task #{task_id} already blocked by #{depends_on}"),
                )?,
                Err(e) => return Err(e.into()),
            }
        }
        TaskCmd::Unblock {
            task_id,
            depends_on,
        } => {
            backend.remove_dep(task_id, depends_on, &me).await?;
            emit_ok(
                json,
                &format!("  Removed dependency: #{task_id} no longer blocked by #{depends_on}"),
            )?;
        }
        TaskCmd::Deps { id } => {
            let nodes = backend.deps_tree(id).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&nodes)?);
            } else {
                let t = backend
                    .get(id)
                    .await?
                    .ok_or_else(|| format!("task #{id} not found"))?;
                println!("\n  Dependencies for #{id}: {}", t.task.title);
                if nodes.is_empty() {
                    println!("  (none)");
                } else {
                    for n in nodes {
                        let indent = "  ".repeat(n.depth as usize);
                        let mark = if n.status == "done" {
                            "\x1b[32m✓\x1b[0m"
                        } else {
                            "\x1b[31m○\x1b[0m"
                        };
                        println!("  {indent}{mark} #{} {} ({})", n.id, n.title, n.status);
                    }
                }
                println!();
            }
        }
        TaskCmd::Delete { id } => {
            backend.delete(id).await?;
            emit_ok(json, &format!("  Deleted task #{id}"))?;
        }
        TaskCmd::Dispatch {
            id,
            worktree,
            wait,
            until_claimed,
        } => {
            cmd_task_dispatch(
                roots,
                backend,
                local,
                config,
                &me,
                id,
                &worktree,
                wait,
                until_claimed,
                json,
            )
            .await?
        }
        TaskCmd::Watch {
            worktree,
            interval_ms,
        } => {
            cmd_task_watch(
                roots,
                backend,
                local,
                config,
                worktree.as_deref(),
                interval_ms,
                json,
            )
            .await?
        }
    }

    Ok(())
}

// ---- task dispatch / watch ----

/// `keitora task dispatch`: write a dispatch request into the project's `tasks.db`
/// for the running app to execute through its own dispatch path (the CLI never types
/// into a pane itself, so it can't race the app's writer). The request is a
/// short-lived "send it now" message, not a queue entry: the app sends the task to an
/// idle session or refuses it. Checks what it can up front (the project is registered
/// with the app, the worktree name, the task), then optionally waits for the outcome.
#[allow(clippy::too_many_arguments)]
async fn cmd_task_dispatch(
    roots: &PathRoots,
    backend: &dyn TaskBackend,
    local: &LocalStore,
    config: &Config,
    me: &str,
    id: i64,
    worktree: &str,
    wait: u64,
    until_claimed: bool,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    if until_claimed && wait == 0 {
        return Err("--until-claimed needs --wait <secs> to bound how long it waits".into());
    }
    require_registered(roots, config)?;
    if !config.worktrees.is_empty() && !config.worktrees.iter().any(|w| w == worktree) {
        return Err(format!(
            "unknown worktree \"{worktree}\" — must be one of: {}",
            config.worktrees.join(", ")
        )
        .into());
    }
    let twd = backend
        .get(id)
        .await?
        .ok_or_else(|| format!("task #{id} not found"))?;
    if let Some(reason) = keitora_tasks::dispatch::task_refusal(&twd, worktree) {
        return Err(reason.into());
    }

    let mut req = local.dispatch_request_add(id, worktree, me)?;
    let mut diagnosis: Option<drive::TimeoutDiag> = None;
    // One budget for the whole wait: the app's outcome, then (with --until-claimed)
    // the agent's claim.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait);
    if wait > 0 {
        while !req.is_resolved() && std::time::Instant::now() < deadline {
            std::thread::sleep(drive::REQUEST_POLL);
            req = local
                .dispatch_request_get(req.id)?
                .ok_or_else(|| format!("dispatch request {} vanished", req.id))?;
        }
        // Withdraw a request nobody picked up, so it can't fire later unexpectedly,
        // saying why nobody did.
        if req.status == "pending" {
            let project = config.project_config().project.name.clone();
            let what = format!("dispatch of #{id} to @{worktree} (request {})", req.id);
            let d = drive::diagnose_dispatch_timeout(
                &drive::presence_at(Some(&roots.status_db()), &project, keitora_tasks::now_ms()),
                &project,
                &what,
            );
            if local.dispatch_request_cancel(req.id, &d.cancel_reason(wait))? {
                req = local.dispatch_request_get(req.id)?.unwrap_or(req);
                diagnosis = Some(d);
            }
        }
    }

    // `applied` means the prompt was typed; --until-claimed waits on until the agent
    // in that worktree has actually taken the task.
    let mut claim = None;
    if until_claimed && req.status == "applied" {
        let mut progress = ClaimProgress::Waiting;
        loop {
            if let Some(twd) = backend.get(id).await? {
                progress = claim_progress(&twd.task, worktree);
            }
            if progress != ClaimProgress::Waiting || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(drive::REQUEST_POLL);
        }
        claim = Some(progress);
    }

    if json {
        let mut v = serde_json::to_value(&req)?;
        if let (Some(p), Some(obj)) = (&claim, v.as_object_mut()) {
            obj.insert("claimed".into(), json!(*p == ClaimProgress::Claimed));
        }
        if let (Some(d), Some(obj)) = (&diagnosis, v.as_object_mut()) {
            obj.insert("diagnosis".into(), d.json());
        }
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        println!("{}", dispatch_request_message(&req, wait > 0));
        if claim == Some(ClaimProgress::Claimed) {
            println!("  Claimed by @{worktree}");
        }
    }
    match req.status.as_str() {
        "refused" => {
            Err(format!("dispatch of #{id} to @{worktree} refused: {}", req.reason).into())
        }
        "running" => {
            Err(format!("dispatch of #{id} to @{worktree} still running after {wait}s").into())
        }
        _ => match claim {
            Some(ClaimProgress::Waiting) => Err(format!(
                "dispatch of #{id} to @{worktree} applied, but not claimed within {wait}s"
            )
            .into()),
            Some(ClaimProgress::Lost(why)) => {
                Err(format!("dispatch of #{id} to @{worktree} applied, but {why}").into())
            }
            _ => Ok(()),
        },
    }
}

/// Where a dispatched task stands, for `--until-claimed`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ClaimProgress {
    /// Still reserved to the worktree, not yet claimed.
    Waiting,
    /// The worktree's agent claimed it (it is active there, or already done there).
    Claimed,
    /// It went somewhere else; waiting longer won't make it claimed here.
    Lost(String),
}

/// Pure: classify `task` after a dispatch onto `worktree`.
fn claim_progress(task: &Task, worktree: &str) -> ClaimProgress {
    let here = task.assigned_to.as_deref() == Some(worktree);
    match (task.status.as_str(), here) {
        ("active" | "done", true) => ClaimProgress::Claimed,
        ("open", true) => ClaimProgress::Waiting,
        ("active", false) => ClaimProgress::Lost(format!(
            "it was claimed by @{}",
            task.assigned_to.as_deref().unwrap_or("someone else")
        )),
        ("open", false) => ClaimProgress::Lost("it was released".to_string()),
        (status, _) => ClaimProgress::Lost(format!("it is now {status}")),
    }
}

/// The error for a `task dispatch` from a project the app hasn't registered.
fn unregistered_message(root: &std::path::Path) -> String {
    format!(
        "the project at {} isn't registered with Keitora, so the app would never pick up \
         the request — add it in the app first (or run from a registered project)",
        root.display()
    )
}

/// The human-readable line for a dispatch request's current state. `waited` is
/// whether the caller waited for the outcome (a bare `pending` is expected otherwise).
fn dispatch_request_message(req: &DispatchRequest, waited: bool) -> String {
    let (id, wt) = (req.task_id, &req.worktree);
    let suffix = if req.reason.is_empty() {
        String::new()
    } else {
        format!(" ({})", req.reason)
    };
    match req.status.as_str() {
        "applied" => format!("  Dispatched #{id} to @{wt}{suffix}"),
        "refused" => format!("  Refused #{id} → @{wt}{suffix}"),
        "pending" if !waited => format!(
            "  Requested dispatch of #{id} to @{wt} (request {}); the running Keitora app applies it",
            req.id
        ),
        other => format!("  Request {} for #{id} → @{wt} is {other}{suffix}", req.id),
    }
}

/// What `task watch` has already reported, so each poll emits only what changed.
#[derive(Debug, Default)]
struct WatchState {
    /// Per worktree: the last reported `(state, current_task_id)`. Heartbeat-only
    /// re-upserts don't change it, so they aren't reported.
    sessions: std::collections::HashMap<String, (String, Option<i64>)>,
    /// Highest dispatch-log id already reported (or present when the watch started).
    last_log_id: i64,
    /// Per request id: the last reported status.
    requests: std::collections::HashMap<i64, String>,
}

impl WatchState {
    /// Start from the current dispatch log and requests without reporting them, so a
    /// watch streams what happens from now on. Sessions are left empty: the first
    /// poll reports every session's current state as a baseline.
    fn seeded(log: &[DispatchLogEntry], requests: &[DispatchRequest]) -> Self {
        WatchState {
            sessions: Default::default(),
            last_log_id: log.iter().map(|e| e.id).max().unwrap_or(0),
            requests: requests.iter().map(|r| (r.id, r.status.clone())).collect(),
        }
    }

    /// One poll: the events (JSON objects tagged with `"event"`) for every change
    /// since the last poll, oldest first within each kind, limited to `worktree` when
    /// given. Sessions come first, then dispatch-log entries, then requests.
    fn step(
        &mut self,
        sessions: &[WorktreeSession],
        log: &[DispatchLogEntry],
        requests: &[DispatchRequest],
        worktree: Option<&str>,
    ) -> Vec<serde_json::Value> {
        let wanted = |w: &str| worktree.is_none_or(|f| f == w);
        let mut out = Vec::new();
        for s in sessions.iter().filter(|s| wanted(&s.worktree)) {
            let now = (s.state.clone(), s.current_task_id);
            if self.sessions.get(&s.worktree) != Some(&now) {
                self.sessions.insert(s.worktree.clone(), now);
                out.push(tagged("session", serde_json::to_value(s)));
            }
        }
        let mut fresh: Vec<&DispatchLogEntry> =
            log.iter().filter(|e| e.id > self.last_log_id).collect();
        fresh.sort_by_key(|e| e.id);
        for e in fresh {
            self.last_log_id = self.last_log_id.max(e.id);
            if wanted(&e.worktree) {
                out.push(tagged("dispatch", serde_json::to_value(e)));
            }
        }
        let mut reqs: Vec<&DispatchRequest> = requests.iter().collect();
        reqs.sort_by_key(|r| r.id);
        for r in reqs {
            if self.requests.get(&r.id) != Some(&r.status) {
                self.requests.insert(r.id, r.status.clone());
                if wanted(&r.worktree) {
                    out.push(tagged("request", serde_json::to_value(r)));
                }
            }
        }
        out
    }
}

/// `value` (a serialized row) with an `"event": kind` field added.
fn tagged(kind: &str, value: serde_json::Result<serde_json::Value>) -> serde_json::Value {
    let mut v = value.unwrap_or_else(|_| json!({}));
    if let Some(obj) = v.as_object_mut() {
        obj.insert("event".into(), json!(kind));
    }
    v
}

/// The human-readable line for one `task watch` event.
fn watch_line(ev: &serde_json::Value) -> String {
    let s = |k: &str| ev.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let n = |k: &str| ev.get(k).and_then(|v| v.as_i64());
    let line = match s("event").as_str() {
        "session" => {
            let task = n("current_task_id")
                .map(|t| format!("  (task #{t})"))
                .unwrap_or_default();
            format!("  @{}  {}{task}", s("worktree"), s("state"))
        }
        "dispatch" => format!(
            "  #{} → @{}  {}  {}",
            n("task_id").unwrap_or(0),
            s("worktree"),
            s("decision"),
            s("rationale")
        ),
        "request" => format!(
            "  request {}: #{} → @{}  {}  {}",
            n("id").unwrap_or(0),
            n("task_id").unwrap_or(0),
            s("worktree"),
            s("status"),
            s("reason")
        ),
        _ => ev.to_string(),
    };
    line.trim_end().to_string()
}

/// The sessions `task watch` reports, scoped to `worktrees` (all when empty) as the
/// app does: the engine's views of `project` overlaid on the hook rows while
/// `status` is fresh, else the hook rows. The status file is reopened every poll.
fn watch_sessions(
    local: &LocalStore,
    worktrees: &[String],
    project: &str,
    status: &std::path::Path,
    now_ms: i64,
) -> keitora_tasks::Result<Vec<WorktreeSession>> {
    let views = keitora_tasks::StatusReader::open(status)
        .ok()
        .flatten()
        .and_then(|r| r.fresh_sessions(project, now_ms));
    let rows = local.sessions_list()?;
    let Some(views) = views else {
        // Hook rows as written, without the stale mark the overlay would add.
        return Ok(rows
            .into_iter()
            .filter(|s| worktrees.is_empty() || worktrees.contains(&s.worktree))
            .collect());
    };
    let drivers = local
        .drives_list()?
        .into_iter()
        .map(|d| (d.driven, d.driver))
        .collect();
    Ok(keitora_tasks::overlay_sessions(
        rows,
        Some(&views),
        worktrees,
        &drivers,
    ))
}

/// How many recent dispatch-log entries / requests each `task watch` poll reads.
const WATCH_WINDOW: i64 = 100;

/// `keitora task watch`: poll the project's `tasks.db` and print each change in
/// `worktree_sessions`, the dispatch log and the dispatch requests, one line each
/// (JSON lines with `--json`), until interrupted or stdout closes. Session states are
/// the app's engine view while it is fresh, else what the hooks last wrote.
async fn cmd_task_watch(
    roots: &PathRoots,
    backend: &dyn TaskBackend,
    local: &LocalStore,
    config: &Config,
    worktree: Option<&str>,
    interval_ms: u64,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    use std::io::Write;

    let interval = std::time::Duration::from_millis(interval_ms.max(50));
    let mut state = WatchState::seeded(
        &backend.dispatch_log_list(WATCH_WINDOW).await?,
        &local.dispatch_requests_list(WATCH_WINDOW)?,
    );
    loop {
        let sessions = watch_sessions(
            local,
            &config.worktrees,
            &config.project_config().project.name,
            &roots.status_db(),
            keitora_tasks::now_ms(),
        )?;
        let events = state.step(
            &sessions,
            &backend.dispatch_log_list(WATCH_WINDOW).await?,
            &local.dispatch_requests_list(WATCH_WINDOW)?,
            worktree,
        );
        let mut out = std::io::stdout().lock();
        for ev in &events {
            let line = if json { ev.to_string() } else { watch_line(ev) };
            // A closed pipe (e.g. `| head`) ends the watch cleanly.
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                return Ok(());
            }
        }
        drop(out);
        std::thread::sleep(interval);
    }
}

// ---- config subcommand dispatch ----

fn run_config(roots: &PathRoots, sub: &ConfigCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match sub {
        ConfigCmd::Init => cmd_config_init(roots, json),
        ConfigCmd::Migrate => cmd_config_migrate(roots, json),
        ConfigCmd::Projects => cmd_config_projects(roots, json),
        ConfigCmd::Use { name } => cmd_config_use(roots, name, json),
    }
}

fn cmd_config_init(roots: &PathRoots, json: bool) -> Result<(), Box<dyn Error>> {
    // 1. Locate project root via git toplevel.
    let project_root = keitora_tasks::git_toplevel().ok_or("not inside a git repository")?;

    // 2. Candidate keitora.toml path.
    let toml_path = project_root.join("keitora.toml");

    // 3. Error if it already exists.
    if toml_path.exists() {
        return Err(format!(
            "keitora.toml already exists at {} \
             — run `keitora config migrate` if you have a legacy task-config.json",
            toml_path.display()
        )
        .into());
    }

    // 4–5. Scaffold via the shared helper so the CLI and the app's onboarding
    //      produce identical configs (correct retention defaults + shared DB
    //      path under <name>-worktrees/shared/, not a divergent flat tasks.db).
    let pc = ProjectConfig::scaffold(&project_root);
    let name = pc.project.name.clone();
    // 6–9. Register first (refusing a name another registered folder already has: two
    //      projects with one name would share sessions, a task DB and a worktrees
    //      folder), set active if none is, and only then write the file, so a refusal
    //      leaves nothing behind. A worktree of a registered project is refused: its
    //      project is where `config init` belongs.
    let registry = roots.registry_path();
    let here = std::fs::canonicalize(&project_root).unwrap_or_else(|_| project_root.clone());
    let (name, set_active) = keitora_tasks::register_checked(
        &registry,
        &name,
        &project_root,
        false,
        roots,
        |user_cfg, key| {
            let root = &user_cfg.projects[key].path;
            if std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()) != here {
                return Err(format!(
                    "This folder is a worktree of '{key}' ({}); run `keitora config init`                      there instead.",
                    root.display()
                ));
            }
            let set_active = user_cfg.active.is_none();
            if set_active {
                user_cfg.set_active(key);
            }
            Ok((key.to_string(), set_active))
        },
    )?;
    pc.write_initial().map_err(|e| e.to_string())?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "path": toml_path.to_string_lossy(),
                "name": name,
                "set_active": set_active,
            }))?
        );
    } else {
        println!("  Initialized keitora.toml at {}", toml_path.display());
        println!("  Registered project \"{name}\" in user config");
        if set_active {
            println!("  Active project set to \"{name}\"");
        }
    }

    Ok(())
}

fn cmd_config_migrate(roots: &PathRoots, json: bool) -> Result<(), Box<dyn Error>> {
    // 1. Locate legacy task-config.json.
    let shared_dir = std::env::var_os("KEITORA_SHARED_DIR").map(std::path::PathBuf::from);
    let legacy_path =
        find_legacy_config(shared_dir.as_deref()).ok_or("no task-config.json found")?;
    if !legacy_path.exists() {
        return Err("no task-config.json found".into());
    }

    // 2. Migrate (idempotent). `wrote` is the accurate signal — true when a new
    //    keitora.toml was written, false on the idempotent no-op — so we don't have
    //    to infer it from registry state (which misfires on name collisions or a
    //    stale registry after a manual delete).
    let (pc, wrote) = migrate_legacy(&roots.registry_path(), &legacy_path, roots)
        .map_err(|e| format!("migration failed: {e}"))?;
    let toml_path = pc.root.join("keitora.toml");
    let already_existed = !wrote;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "path": toml_path.to_string_lossy(),
                "already_existed": already_existed,
            }))?
        );
    } else if already_existed {
        println!(
            "  keitora.toml already exists at {} — nothing to do",
            toml_path.display()
        );
    } else {
        println!("  Migrated task-config.json → {}", toml_path.display());
    }

    Ok(())
}

fn cmd_config_projects(roots: &PathRoots, json: bool) -> Result<(), Box<dyn Error>> {
    let user_cfg = UserConfig::load_from(&roots.registry_path()).map_err(|e| e.to_string())?;

    if json {
        let projects: serde_json::Map<String, serde_json::Value> = user_cfg
            .projects
            .iter()
            .map(|(k, v)| (k.clone(), json!({ "path": v.path.to_string_lossy() })))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "active": user_cfg.active,
                "projects": projects,
            }))?
        );
    } else if user_cfg.projects.is_empty() {
        println!("  No projects registered. Run `keitora config init` to register this project.");
    } else {
        for (name, pref) in &user_cfg.projects {
            let is_active = user_cfg.active.as_deref() == Some(name.as_str());
            let marker = if is_active { "*" } else { " " };
            // Path column tab-aligned 16 chars from start of name.
            println!("  {marker} {name:<16}{}", pref.path.display());
        }
    }

    Ok(())
}

fn cmd_config_use(roots: &PathRoots, name: &str, json: bool) -> Result<(), Box<dyn Error>> {
    let registry = roots.registry_path();
    UserConfig::try_update_at(&registry, |user_cfg| {
        if !user_cfg.projects.contains_key(name) {
            return Err(format!(
                "unknown project \"{name}\" — run `keitora config projects` to see registered names"
            ));
        }
        user_cfg.set_active(name);
        Ok(())
    })
    .map_err(|e| e.to_string())??;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "ok": true, "active": name }))?
        );
    } else {
        println!("  Active project set to \"{name}\"");
    }

    Ok(())
}

fn emit_ok(json: bool, msg: &str) -> Result<(), Box<dyn Error>> {
    if json {
        println!("{}", serde_json::to_string(&json!({ "ok": true }))?);
    } else {
        println!("{msg}");
    }
    Ok(())
}

fn emit_task_msg(json: bool, task: &Task, msg: &str) -> Result<(), Box<dyn Error>> {
    if json {
        println!("{}", serde_json::to_string_pretty(task)?);
    } else {
        println!("{msg}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The `config` subcommand wiring is the new surface in this binary; the
    // heavy logic (scaffold defaults, migration) lives in (and is tested by)
    // `keitora-tasks`. Guard the clap parsing so the subcommands can't silently
    // change shape.
    #[test]
    fn session_parses_stdin_flags() {
        match Cli::try_parse_from([
            "keitora",
            "session",
            "idle",
            "--stdin-payload",
            "--if-fully-idle",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Session {
                state,
                stdin_payload,
                if_fully_idle,
                ..
            } => {
                assert_eq!(state, "idle");
                assert!(stdin_payload && if_fully_idle);
            }
            _ => panic!("expected `session`"),
        }
        match Cli::try_parse_from(["keitora", "session", "busy", "--stdin-payload"])
            .unwrap()
            .cmd
        {
            Cmd::Session {
                stdin_payload,
                if_fully_idle,
                ..
            } => assert!(stdin_payload && !if_fully_idle),
            _ => panic!("expected `session`"),
        }
        assert!(
            Cli::try_parse_from(["keitora", "session", "idle", "--if-fully-idle"]).is_err(),
            "--if-fully-idle requires --stdin-payload"
        );
    }

    #[test]
    fn parses_config_subcommands() {
        match Cli::try_parse_from(["keitora", "config", "use", "myproj"])
            .unwrap()
            .cmd
        {
            Cmd::Config(ConfigCmd::Use { name }) => assert_eq!(name, "myproj"),
            _ => panic!("expected `config use`"),
        }
        assert!(matches!(
            Cli::try_parse_from(["keitora", "config", "init"])
                .unwrap()
                .cmd,
            Cmd::Config(ConfigCmd::Init)
        ));
        assert!(matches!(
            Cli::try_parse_from(["keitora", "config", "migrate"])
                .unwrap()
                .cmd,
            Cmd::Config(ConfigCmd::Migrate)
        ));
        assert!(matches!(
            Cli::try_parse_from(["keitora", "config", "projects"])
                .unwrap()
                .cmd,
            Cmd::Config(ConfigCmd::Projects)
        ));
        // `config use` requires a project name.
        assert!(Cli::try_parse_from(["keitora", "config", "use"]).is_err());
    }

    // Task verbs now live under the `task` subcommand; `session` and `config`
    // are siblings, not task verbs.
    #[test]
    fn parses_task_and_sibling_subcommands() {
        assert!(matches!(
            Cli::try_parse_from(["keitora", "task", "list"])
                .unwrap()
                .cmd,
            Cmd::Task(TaskCmd::List { .. })
        ));
        match Cli::try_parse_from(["keitora", "task", "claim", "7"])
            .unwrap()
            .cmd
        {
            Cmd::Task(TaskCmd::Claim { id }) => assert_eq!(id, 7),
            _ => panic!("expected `task claim`"),
        }
        match Cli::try_parse_from(["keitora", "session", "idle"])
            .unwrap()
            .cmd
        {
            Cmd::Session {
                state,
                stdin_payload,
                if_fully_idle,
                ..
            } => {
                assert_eq!(state, "idle");
                assert!(!stdin_payload && !if_fully_idle);
            }
            _ => panic!("expected `session`"),
        }
        // `--json` is global: valid before or after the subcommand path.
        assert!(Cli::try_parse_from(["keitora", "--json", "task", "list"]).is_ok());
        assert!(Cli::try_parse_from(["keitora", "task", "list", "--json"]).is_ok());
        // Old flat form must NOT parse anymore (clean break — no `task` alias).
        assert!(Cli::try_parse_from(["keitora", "list"]).is_err());
    }

    #[test]
    fn reply_payload_picks_the_capture_source() {
        let cap = |stdin, failed, turn_end| SessionCapture {
            stdin,
            failed,
            turn_end,
            payload_session: false,
        };
        let stdin = || b"from-stdin".to_vec();
        let agy_stop = br#"{"fullyIdle":true}"#.as_slice();
        // No capture flag: no reply.
        assert_eq!(reply_payload("idle", &cap(false, false, None), stdin), None);
        // --stdin reads stdin; --failed records an empty payload.
        assert_eq!(
            reply_payload("idle", &cap(true, false, None), stdin),
            Some(b"from-stdin".to_vec())
        );
        assert_eq!(
            reply_payload("idle", &cap(false, true, None), stdin),
            Some(Vec::new())
        );
        // A turn-ending payload hook records from the payload it already read...
        assert_eq!(
            reply_payload("idle", &cap(false, false, Some(agy_stop)), stdin),
            Some(agy_stop.to_vec())
        );
        // ...but only for `idle`.
        assert_eq!(
            reply_payload("busy", &cap(false, false, Some(agy_stop)), stdin),
            None
        );
        // Antigravity's Stop payload has no reply text: the turn counts, with no message.
        assert_eq!(stop_capture::capture_message(false, agy_stop), "");
    }

    fn temp_local() -> (tempfile::TempDir, LocalStore) {
        let dir = tempfile::tempdir().unwrap();
        let local = LocalStore::open(dir.path().join("tasks.db").to_str().unwrap()).unwrap();
        (dir, local)
    }

    fn capture(stdin: bool, payload_session: bool) -> SessionCapture<'static> {
        SessionCapture {
            stdin,
            failed: false,
            turn_end: None,
            payload_session,
        }
    }

    #[test]
    fn payload_session_flag_prints_nothing() {
        let (_dir, local) = temp_local();
        let payload = || br#"{"session_id":"s-1","cwd":"/Users/me/proj"}"#.to_vec();
        let quiet =
            record_session(&local, "alpha", "busy", &capture(false, true), payload).unwrap();
        assert!(quiet, "a --payload-session hook prints nothing");
        assert_eq!(local.session_ids().unwrap()["alpha"], "s-1");
        assert_eq!(
            local.session_state_get("alpha").unwrap().as_deref(),
            Some("busy")
        );
        // A payload without an id still records the state, quietly, with no id.
        let quiet = record_session(&local, "alpha", "idle", &capture(false, true), || {
            b"{}".to_vec()
        })
        .unwrap();
        assert!(quiet);
        assert!(local.session_ids().unwrap().is_empty());
        // The plain form reads nothing and prints its confirmation.
        let quiet = record_session(&local, "alpha", "busy", &capture(false, false), || {
            panic!("stdin must not be read")
        })
        .unwrap();
        assert!(!quiet);
    }

    #[test]
    fn stop_capture_records_the_payload_session_from_one_read() {
        let (_dir, local) = temp_local();
        let reads = std::cell::Cell::new(0);
        let payload = || {
            reads.set(reads.get() + 1);
            br#"{"session_id":"s-7","last_assistant_message":"done"}"#.to_vec()
        };
        // `--stdin --payload-session` (both given) still reads stdin once.
        let quiet = record_session(&local, "alpha", "idle", &capture(true, true), payload).unwrap();
        assert!(quiet);
        assert_eq!(reads.get(), 1);
        assert_eq!(local.session_ids().unwrap()["alpha"], "s-7");
        assert_eq!(
            local
                .session_reply_get("alpha")
                .unwrap()
                .unwrap()
                .last_message,
            "done"
        );
    }

    /// A reader that yields `first` and then blocks until dropped.
    struct Stalls {
        first: Option<Vec<u8>>,
        hold: std::sync::mpsc::Receiver<()>,
    }

    impl std::io::Read for Stalls {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if let Some(first) = self.first.take() {
                buf[..first.len()].copy_from_slice(&first);
                return Ok(first.len());
            }
            let _ = self.hold.recv();
            Ok(0)
        }
    }

    /// What `--stdin` reads for `raw` through the real bounded reader: an oversize
    /// payload is cut at the cap; a stalled one is cut at the timeout.
    fn bounded(raw: Vec<u8>) -> Vec<u8> {
        gate::read_bounded(
            std::io::Cursor::new(raw),
            stop_capture::STOP_STDIN_CAP,
            stop_capture::STOP_STDIN_TIMEOUT,
            false,
        )
    }

    fn stalled(first: &[u8]) -> Vec<u8> {
        let (_tx, hold) = std::sync::mpsc::channel();
        let r = Stalls {
            first: Some(first.to_vec()),
            hold,
        };
        let out = gate::read_bounded(
            r,
            stop_capture::STOP_STDIN_CAP,
            Duration::from_millis(50),
            false,
        );
        drop(_tx);
        out
    }

    fn stop_payload(message: serde_json::Value, turn_id: Option<&str>) -> Vec<u8> {
        let mut v = json!({
            "session_id": "s-1",
            "transcript_path": "/Users/me/.codex/sessions/missing.jsonl",
            "cwd": "/Users/me/proj",
            "hook_event_name": "Stop",
            "last_assistant_message": message,
        });
        if let Some(t) = turn_id {
            v["turn_id"] = json!(t);
        }
        v.to_string().into_bytes()
    }

    fn reply(local: &LocalStore) -> (i64, String) {
        let r = local.session_reply_get("alpha").unwrap().unwrap();
        (r.turn, r.last_message)
    }

    /// One `keitora session idle --stdin` run over `raw`.
    fn stop(local: &LocalStore, raw: Vec<u8>) -> bool {
        record_session(local, "alpha", "idle", &capture(true, false), move || raw).unwrap()
    }

    use std::time::Duration;

    #[test]
    fn one_turn_per_invocation_for_every_payload_shape() {
        let big = json!({ "last_assistant_message": "x".repeat(stop_capture::STOP_STDIN_CAP as usize * 2) });
        let shapes: Vec<(&str, Vec<u8>, &str)> = vec![
            ("full payload", stop_payload(json!("done"), None), "done"),
            (
                "null message",
                stop_payload(serde_json::Value::Null, None),
                "",
            ),
            ("empty-string message", stop_payload(json!(""), None), ""),
            ("JSON null", b"null".to_vec(), ""),
            ("JSON array", b"[1,2]".to_vec(), ""),
            ("garbage bytes", b"\x00\x01not json".to_vec(), ""),
            (
                "invalid UTF-8",
                b"{\"last_assistant_message\":\"\xff\xfe\"}".to_vec(),
                "",
            ),
            ("empty stdin", Vec::new(), ""),
            (
                "oversize payload",
                bounded(big.to_string().into_bytes()),
                "",
            ),
            (
                "read timeout",
                stalled(br#"{"last_assistant_message":"cut"#),
                "",
            ),
        ];
        for (name, raw, want) in shapes {
            let (_dir, local) = temp_local();
            assert!(
                local.session_reply_get("alpha").unwrap().is_none(),
                "{name}"
            );
            assert!(stop(&local, raw.clone()), "{name}: prints nothing");
            assert_eq!(reply(&local), (1, want.to_string()), "{name}: first");
            assert!(stop(&local, raw), "{name}");
            assert_eq!(reply(&local).0, 2, "{name}: exactly one more turn");
            assert_eq!(
                local.session_state_get("alpha").unwrap().as_deref(),
                Some("idle"),
                "{name}"
            );
        }
    }

    #[test]
    fn failed_stop_records_one_turn_with_the_fixed_message() {
        let (_dir, local) = temp_local();
        let cap = SessionCapture {
            failed: true,
            ..capture(false, false)
        };
        let quiet =
            record_session(&local, "alpha", "idle", &cap, || panic!("no stdin read")).unwrap();
        assert!(quiet);
        assert_eq!(reply(&local), (1, stop_capture::FAILED_MESSAGE.to_string()));
        record_session(&local, "alpha", "idle", &cap, Vec::new).unwrap();
        assert_eq!(reply(&local).0, 2);
    }

    /// What a hook call leaves in the store, heartbeat aside.
    fn hook_rows(local: &LocalStore) -> (Option<String>, Option<String>, Option<(i64, String)>) {
        (
            local.session_state_get("alpha").unwrap(),
            local.session_ids().unwrap().get("alpha").cloned(),
            local
                .session_reply_get("alpha")
                .unwrap()
                .map(|r| (r.turn, r.last_message)),
        )
    }

    #[test]
    fn record_session_equals_recording_the_same_event() {
        let stop = br#"{"last_assistant_message":"done","session_id":"s-1","turn_id":"t-1"}"#;
        let failed = SessionCapture {
            failed: true,
            ..capture(false, false)
        };
        let cases: Vec<(
            &str,
            &str,
            SessionCapture<'static>,
            &[u8],
            HookEvent<'static>,
        )> = vec![
            (
                "--stdin",
                "idle",
                capture(true, false),
                stop,
                HookEvent {
                    state: "idle",
                    session_id: Some("s-1"),
                    reply: Some(HookReply {
                        message: "done",
                        turn_id: Some("t-1"),
                    }),
                },
            ),
            (
                "--failed",
                "idle",
                failed,
                b"",
                HookEvent {
                    state: "idle",
                    session_id: None,
                    reply: Some(HookReply {
                        message: stop_capture::FAILED_MESSAGE,
                        turn_id: None,
                    }),
                },
            ),
            (
                "--payload-session",
                "busy",
                capture(false, true),
                br#"{"session_id":"s-2"}"#,
                HookEvent {
                    state: "busy",
                    session_id: Some("s-2"),
                    reply: None,
                },
            ),
            (
                "bare",
                "busy",
                capture(false, false),
                b"",
                HookEvent {
                    state: "busy",
                    session_id: None,
                    reply: None,
                },
            ),
        ];
        for (name, state, cap, stdin, event) in cases {
            let (_a, cli) = temp_local();
            let (_b, direct) = temp_local();
            record_session(&cli, "alpha", state, &cap, || stdin.to_vec()).unwrap();
            direct.record_hook_event("alpha", &event).unwrap();
            assert_eq!(hook_rows(&cli), hook_rows(&direct), "{name}");
            assert_eq!(hook_rows(&cli).0.as_deref(), Some(state), "{name}");
        }
    }

    #[test]
    fn repeated_stop_with_the_same_turn_id_does_not_bump_twice() {
        let (_dir, local) = temp_local();
        stop(&local, stop_payload(json!("a"), Some("t-1")));
        stop(&local, stop_payload(json!("a"), Some("t-1")));
        assert_eq!(reply(&local).0, 1, "same turn id: one turn");
        stop(&local, stop_payload(json!("b"), Some("t-2")));
        assert_eq!(reply(&local), (2, "b".to_string()), "a new turn id bumps");
        // Claude's Stop has no turn id: every call is a turn (the old behaviour).
        stop(&local, stop_payload(json!("c"), None));
        stop(&local, stop_payload(json!("c"), None));
        assert_eq!(reply(&local).0, 4);
    }

    #[test]
    fn repeated_stop_fills_an_empty_message_but_never_replaces_text() {
        let (_dir, local) = temp_local();
        stop(&local, stop_payload(serde_json::Value::Null, Some("t-1")));
        assert_eq!(reply(&local), (1, String::new()));
        stop(&local, stop_payload(json!("the text"), Some("t-1")));
        assert_eq!(reply(&local), (1, "the text".to_string()), "filled");
        stop(&local, stop_payload(json!("other text"), Some("t-1")));
        assert_eq!(reply(&local), (1, "the text".to_string()), "kept");
    }

    #[test]
    fn dedupe_keeps_state_idle_and_prints_nothing() {
        let (_dir, local) = temp_local();
        assert!(stop(&local, stop_payload(json!("a"), Some("t-1"))));
        local.session_upsert("alpha", "busy", None, None).unwrap();
        assert!(
            stop(&local, stop_payload(json!("a"), Some("t-1"))),
            "prints nothing"
        );
        assert_eq!(reply(&local).0, 1);
        assert_eq!(
            local.session_state_get("alpha").unwrap().as_deref(),
            Some("idle"),
            "the deduped Stop still records idle"
        );
        assert_eq!(local.session_ids().unwrap()["alpha"], "s-1");
    }

    #[test]
    fn session_failure_is_logged_and_still_exits_zero_in_hook_mode() {
        let logged = std::cell::RefCell::new(Vec::<String>::new());
        let fail = || -> Result<(), Box<dyn Error>> { Err("database is locked".into()) };
        let log = |m: &str| logged.borrow_mut().push(m.into());
        // `--stdin-payload`: logged, then swallowed (exit 0).
        assert!(finish_session(fail(), true, true, log).is_ok());
        // Another hook form: logged, then propagated (the shell fallback runs on the
        // exit code).
        let err = finish_session(fail(), false, true, log);
        assert_eq!(err.unwrap_err().to_string(), "database is locked");
        assert_eq!(
            *logged.borrow(),
            ["database is locked", "database is locked"]
        );
        // Success logs nothing.
        assert!(finish_session(Ok(()), true, true, |_| panic!("logged a success")).is_ok());
    }

    #[test]
    fn a_hand_run_session_failure_is_not_logged_as_a_hook_error() {
        let fail = || -> Result<(), Box<dyn Error>> { Err("database is locked".into()) };
        let err = finish_session(fail(), false, false, |m| panic!("logged: {m}"));
        assert_eq!(err.unwrap_err().to_string(), "database is locked");
    }

    #[test]
    fn only_hook_flags_mark_a_session_command_as_a_hook() {
        let hook = |args: &[&str]| {
            let mut argv = vec!["keitora", "session"];
            argv.extend_from_slice(args);
            session_invoked_by_hook(&Cli::try_parse_from(argv).unwrap().cmd)
        };
        assert!(!hook(&["busy"]));
        assert!(!hook(&["idle"]));
        assert!(hook(&["busy", "--payload-session"]));
        assert!(hook(&["idle", "--stdin"]));
        assert!(hook(&["idle", "--failed"]));
        assert!(hook(&["idle", "--stdin-payload"]));
        assert!(hook(&["idle", "--stdin-payload", "--if-fully-idle"]));
    }

    #[test]
    fn payload_session_parses_and_excludes_stdin_payload() {
        match Cli::try_parse_from(["keitora", "session", "busy", "--payload-session"])
            .unwrap()
            .cmd
        {
            Cmd::Session {
                payload_session, ..
            } => assert!(payload_session),
            _ => panic!("expected `session`"),
        }
        assert!(Cli::try_parse_from([
            "keitora",
            "session",
            "idle",
            "--payload-session",
            "--stdin-payload"
        ])
        .is_err());
    }

    #[test]
    fn parses_session_gate_and_capture_flags() {
        let parse = |args: &[&str]| match Cli::try_parse_from(args).unwrap().cmd {
            Cmd::Session {
                state,
                provider,
                stdin,
                failed,
                ..
            } => (state, provider, stdin, failed),
            _ => panic!("expected `session`"),
        };
        assert_eq!(
            parse(&["keitora", "session", "gate", "--provider", "codex"]),
            ("gate".into(), Some("codex".into()), false, false)
        );
        assert_eq!(
            parse(&["keitora", "session", "idle", "--stdin"]),
            ("idle".into(), None, true, false)
        );
        assert_eq!(
            parse(&["keitora", "session", "idle", "--failed"]),
            ("idle".into(), None, false, true)
        );
        // Both read the hook payload from stdin, so they can't be combined.
        assert!(
            Cli::try_parse_from(["keitora", "session", "idle", "--stdin", "--stdin-payload"])
                .is_err()
        );
        // `gate` is handled before the store, never as a session state.
        assert!(!keitora_tasks::SESSION_STATES.contains(&"gate"));

        assert!(check_session_flags("idle", None, true, false).is_ok());
        assert!(check_session_flags("idle", None, false, true).is_ok());
        assert!(check_session_flags("busy", None, false, false).is_ok());
        assert!(check_session_flags("busy", None, true, false).is_err());
        assert!(check_session_flags("waiting", None, false, true).is_err());
        assert!(check_session_flags("idle", Some("claude"), false, false).is_err());
    }

    #[test]
    fn parses_task_dispatch_and_watch() {
        match Cli::try_parse_from(["keitora", "task", "dispatch", "7", "--worktree", "alpha"])
            .unwrap()
            .cmd
        {
            Cmd::Task(TaskCmd::Dispatch {
                id,
                worktree,
                wait,
                until_claimed,
            }) => {
                assert_eq!(
                    (id, worktree.as_str(), wait, until_claimed),
                    (7, "alpha", 0, false)
                );
            }
            _ => panic!("expected `task dispatch`"),
        }
        match Cli::try_parse_from([
            "keitora",
            "task",
            "dispatch",
            "7",
            "--worktree",
            "alpha",
            "--wait",
            "30",
            "--json",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Task(TaskCmd::Dispatch { wait, .. }) => assert_eq!(wait, 30),
            _ => panic!("expected `task dispatch`"),
        }
        // There is no `--queue`: the board is the queue.
        assert!(Cli::try_parse_from([
            "keitora",
            "task",
            "dispatch",
            "7",
            "--worktree",
            "alpha",
            "--queue"
        ])
        .is_err());
        // The worktree is required.
        assert!(Cli::try_parse_from(["keitora", "task", "dispatch", "7"]).is_err());

        match Cli::try_parse_from(["keitora", "task", "watch"])
            .unwrap()
            .cmd
        {
            Cmd::Task(TaskCmd::Watch {
                worktree,
                interval_ms,
            }) => assert_eq!((worktree, interval_ms), (None, 1000)),
            _ => panic!("expected `task watch`"),
        }
        match Cli::try_parse_from(["keitora", "task", "watch", "--worktree", "bravo", "--json"])
            .unwrap()
            .cmd
        {
            Cmd::Task(TaskCmd::Watch { worktree, .. }) => {
                assert_eq!(worktree.as_deref(), Some("bravo"))
            }
            _ => panic!("expected `task watch`"),
        }
    }

    #[test]
    fn task_watch_overlays_engine_state_when_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let local = LocalStore::open(dir.path().join("tasks.db").to_str().unwrap()).unwrap();
        local.drive_bind("alpha", "bravo", None, false).unwrap();
        local
            .session_upsert("bravo", "offline", None, None)
            .unwrap();
        local.session_upsert("charlie", "busy", None, None).unwrap();
        local.session_upsert("other", "busy", None, None).unwrap();
        let status = dir.path().join("status.db");
        let worktrees: Vec<String> = ["alpha", "bravo", "charlie"].map(String::from).to_vec();
        let now = 1_800_000_000_000;
        let view = |wt: &str, state: &str| keitora_tasks::StatusSession {
            project: "proj".into(),
            worktree: wt.into(),
            state: state.into(),
            agent: "present".into(),
            agent_kind: Some("agy".into()),
            herdr_status: Some("idle".into()),
            settled: true,
            stale: false,
            interactive_ready: Some(true),
            pane_id: Some("w1:p1".into()),
            terminal_id: Some("t-1".into()),
            agent_session: None,
            state_change_seq: Some(2),
            completion_seq: None,
            brokered: false,
            escalated_reason: None,
            last_change_at: now,
        };
        let writer = keitora_tasks::WriterRow {
            instance_id: "app-1".into(),
            pid: 1,
            version: "test".into(),
            started_at: now,
            heartbeat_at: now,
            last_snapshot_at: Some(now),
            herdr_link: "up".into(),
            herdr_link_since: now,
        };
        keitora_tasks::status_store::write_status_for_test(
            &status,
            writer,
            &[view("bravo", "idle"), view("alpha", "busy")],
        )
        .unwrap();
        let states = |now_ms: i64| -> Vec<(String, String)> {
            watch_sessions(&local, &worktrees, "proj", &status, now_ms)
                .unwrap()
                .into_iter()
                .map(|s| (s.worktree, s.state))
                .collect()
        };
        let pair = |w: &str, s: &str| (w.to_string(), s.to_string());
        // Fresh: the engine's answers; a row without a view reads offline.
        assert_eq!(
            states(now),
            vec![
                pair("alpha", "busy"),
                pair("bravo", "idle"),
                pair("charlie", "offline")
            ]
        );
        // Stale: the hook rows as written, scoped to the project's worktrees.
        assert_eq!(
            states(now + 16_000),
            vec![pair("bravo", "offline"), pair("charlie", "busy")]
        );
        // No status.db: the same.
        let none =
            watch_sessions(&local, &worktrees, "proj", &dir.path().join("nope.db"), now).unwrap();
        assert_eq!(none.len(), 2);
        assert!(none.iter().all(|s| !s.stale));
    }

    fn session(worktree: &str, state: &str, task: Option<i64>, beat: &str) -> WorktreeSession {
        WorktreeSession {
            project: String::new(),
            worktree: worktree.into(),
            state: state.into(),
            current_task_id: task,
            pid: None,
            last_heartbeat: beat.into(),
            driven_by: None,
            brokered: false,
            escalated_reason: None,
            agent: None,
            herdr_status: None,
            stale: false,
        }
    }

    fn log_entry(id: i64, task_id: i64, worktree: &str, decision: &str) -> DispatchLogEntry {
        DispatchLogEntry {
            id,
            task_id,
            worktree: worktree.into(),
            decision: decision.into(),
            rationale: String::new(),
            created_at: "2026-01-01 00:00:00".into(),
        }
    }

    fn request(id: i64, worktree: &str, status: &str) -> DispatchRequest {
        DispatchRequest {
            id,
            task_id: 5,
            worktree: worktree.into(),
            requested_by: "me".into(),
            status: status.into(),
            reason: String::new(),
            created_at: "2026-01-01 00:00:00".into(),
            resolved_at: None,
        }
    }

    fn kinds(events: &[serde_json::Value]) -> Vec<String> {
        events
            .iter()
            .map(|e| e["event"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn watch_reports_a_session_baseline_then_only_real_changes() {
        let mut w = WatchState::seeded(&[], &[]);
        let first = w.step(
            &[
                session("alpha", "idle", None, "t1"),
                session("bravo", "busy", Some(3), "t1"),
            ],
            &[],
            &[],
            None,
        );
        assert_eq!(kinds(&first), vec!["session", "session"]);
        assert_eq!(first[1]["worktree"], "bravo");
        assert_eq!(first[1]["current_task_id"], 3);
        // A heartbeat-only re-upsert is not a change.
        let beat = w.step(
            &[
                session("alpha", "idle", None, "t2"),
                session("bravo", "busy", Some(3), "t2"),
            ],
            &[],
            &[],
            None,
        );
        assert!(beat.is_empty());
        // A state change or a task-pointer change is.
        let changed = w.step(
            &[
                session("alpha", "busy", None, "t3"),
                session("bravo", "busy", None, "t3"),
            ],
            &[],
            &[],
            None,
        );
        assert_eq!(kinds(&changed), vec!["session", "session"]);
        assert_eq!(changed[0]["state"], "busy");
    }

    #[test]
    fn watch_streams_only_new_log_entries_and_request_transitions() {
        // Present at start: not reported.
        let mut w = WatchState::seeded(
            &[log_entry(4, 1, "alpha", "queued")],
            &[request(1, "alpha", "applied")],
        );
        // The log arrives newest first; events come out oldest first.
        let ev = w.step(
            &[],
            &[
                log_entry(6, 2, "alpha", "dispatched"),
                log_entry(5, 1, "alpha", "dispatched"),
                log_entry(4, 1, "alpha", "queued"),
            ],
            &[
                request(2, "alpha", "pending"),
                request(1, "alpha", "applied"),
            ],
            None,
        );
        assert_eq!(kinds(&ev), vec!["dispatch", "dispatch", "request"]);
        assert_eq!(ev[0]["id"], 5);
        assert_eq!(ev[1]["id"], 6);
        assert_eq!(ev[2]["status"], "pending");
        // Same data again: nothing new. A status change is.
        let again = w.step(
            &[],
            &[log_entry(6, 2, "alpha", "dispatched")],
            &[request(2, "alpha", "pending")],
            None,
        );
        assert!(again.is_empty());
        let moved = w.step(&[], &[], &[request(2, "alpha", "refused")], None);
        assert_eq!(kinds(&moved), vec!["request"]);
        assert_eq!(moved[0]["status"], "refused");
    }

    #[test]
    fn watch_filters_to_one_worktree() {
        let mut w = WatchState::seeded(&[], &[]);
        let ev = w.step(
            &[
                session("alpha", "idle", None, "t"),
                session("bravo", "idle", None, "t"),
            ],
            &[
                log_entry(2, 1, "bravo", "dispatched"),
                log_entry(1, 1, "alpha", "dispatched"),
            ],
            &[
                request(1, "bravo", "pending"),
                request(2, "alpha", "pending"),
            ],
            Some("alpha"),
        );
        assert_eq!(kinds(&ev), vec!["session", "dispatch", "request"]);
        assert!(ev.iter().all(|e| e["worktree"] == "alpha"));
        // A filtered-out log entry still advances the cursor (not re-reported later).
        assert_eq!(w.last_log_id, 2);
    }

    #[test]
    fn watch_lines_are_readable() {
        let ev = tagged(
            "session",
            serde_json::to_value(session("alpha", "busy", Some(3), "t")),
        );
        assert_eq!(watch_line(&ev), "  @alpha  busy  (task #3)");
        let ev = tagged(
            "dispatch",
            serde_json::to_value(log_entry(1, 5, "alpha", "queued")),
        );
        assert_eq!(watch_line(&ev), "  #5 → @alpha  queued");
        let mut r = request(9, "alpha", "refused");
        r.reason = "task #5 is done".into();
        let ev = tagged("request", serde_json::to_value(&r));
        assert_eq!(
            watch_line(&ev),
            "  request 9: #5 → @alpha  refused  task #5 is done"
        );
        assert_eq!(ev["event"], "request");
    }

    #[test]
    fn dispatch_request_messages() {
        let mut r = request(3, "alpha", "pending");
        assert!(dispatch_request_message(&r, false).contains("Requested dispatch of #5 to @alpha"));
        assert_eq!(
            dispatch_request_message(&r, true),
            "  Request 3 for #5 → @alpha is pending"
        );
        r.status = "applied".into();
        assert_eq!(
            dispatch_request_message(&r, true),
            "  Dispatched #5 to @alpha"
        );
        r.status = "refused".into();
        r.reason = "@alpha is busy".into();
        assert_eq!(
            dispatch_request_message(&r, true),
            "  Refused #5 → @alpha (@alpha is busy)"
        );
    }

    #[test]
    fn unregistered_message_names_the_project_root() {
        let msg = unregistered_message(std::path::Path::new("D:/repos/proj"));
        assert!(msg.contains("D:/repos/proj"), "{msg}");
        assert!(msg.contains("isn't registered with Keitora"), "{msg}");
    }

    #[test]
    fn parses_until_claimed() {
        match Cli::try_parse_from([
            "keitora",
            "task",
            "dispatch",
            "7",
            "--worktree",
            "alpha",
            "--wait",
            "60",
            "--until-claimed",
        ])
        .unwrap()
        .cmd
        {
            Cmd::Task(TaskCmd::Dispatch {
                wait,
                until_claimed,
                ..
            }) => assert!(until_claimed && wait == 60),
            _ => panic!("expected `task dispatch`"),
        }
    }

    fn task_in(status: &str, assigned_to: Option<&str>) -> Task {
        Task {
            id: 5,
            title: "t".into(),
            description: String::new(),
            status: status.into(),
            priority: "normal".into(),
            assigned_to: assigned_to.map(str::to_string),
            created_by: None,
            tags: vec![],
            branch: None,
            pr_url: None,
            created_at: "2026-01-01 00:00:00".into(),
            updated_at: "2026-01-01 00:00:00".into(),
        }
    }

    #[test]
    fn claim_progress_waits_for_the_worktree_to_claim() {
        // Reserved here, not yet claimed: keep waiting.
        assert_eq!(
            claim_progress(&task_in("open", Some("alpha")), "alpha"),
            ClaimProgress::Waiting
        );
        // Claimed here (or already finished here): done.
        assert_eq!(
            claim_progress(&task_in("active", Some("alpha")), "alpha"),
            ClaimProgress::Claimed
        );
        assert_eq!(
            claim_progress(&task_in("done", Some("alpha")), "alpha"),
            ClaimProgress::Claimed
        );
        // Anything else won't turn into a claim here: stop with the reason.
        assert_eq!(
            claim_progress(&task_in("active", Some("bravo")), "alpha"),
            ClaimProgress::Lost("it was claimed by @bravo".into())
        );
        assert_eq!(
            claim_progress(&task_in("open", None), "alpha"),
            ClaimProgress::Lost("it was released".into())
        );
        assert_eq!(
            claim_progress(&task_in("cancelled", Some("alpha")), "alpha"),
            ClaimProgress::Lost("it is now cancelled".into())
        );
    }
}
