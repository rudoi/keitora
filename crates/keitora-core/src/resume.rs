//! `resume` — which agent conversation a worktree's session comes back in, and the
//! command line that brings it back.
//!
//! [`resolve`] decides a [`ResumeDecision`] from what a host knows about the session
//! (its stored resume row, the worktree registry's id, the transcript dirs): resume a
//! specific conversation, continue the newest one, or start fresh. It is pure and
//! clears nothing; a host that keeps a resume store clears it on a fresh start itself.
//!
//! [`resume_words`] turns a decision into the agent CLI's resume arguments,
//! [`agent_args`] builds the whole agent command line around them, and
//! [`next_fallback`] gives the weaker launch to try after a failed one.

use std::path::Path;

pub use keitora_tasks::is_safe_session_id;
use keitora_tasks::{CliKind, ResumeRow};

use crate::agent_updates::version::CODEX_NO_UPDATE_CHECK;
use crate::hooks::claude::TRUST_BYPASS_FLAG;
use crate::transfer::transcript::{
    claude_project_has_sessions, claude_session_file_exists, encoded_cwd_dir_name,
};

/// How to launch the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeDecision {
    /// Resume this conversation.
    Resume { cli: CliKind, id: String },
    /// Continue the newest conversation in the worktree.
    Continue,
    /// Start a new conversation.
    Fresh,
}

/// What [`resolve`] needs about the session being launched.
pub struct ResolveInput<'a> {
    /// The user asked for a fresh conversation.
    pub fresh: bool,
    pub cli: CliKind,
    /// The worktree the agent runs in.
    pub cwd: &'a Path,
    /// The stored resume row for the session, if any.
    pub row: Option<&'a ResumeRow>,
    /// The worktree registry's persisted id (`claude_session_id` / `codex_thread_id` /
    /// `antigravity_conversation_id`).
    pub registry_id: Option<&'a str>,
    /// Claude's projects dir; `None` when it cannot be located.
    pub projects_dir: Option<&'a Path>,
    /// Antigravity's `brain/` dir; `None` when it cannot be located.
    pub antigravity_dir: Option<&'a Path>,
}

/// Decide how to launch the agent. In order:
/// 1. `fresh` → start fresh;
/// 2. the stored row's id for the same cli, if its transcript exists (claude) or its
///    `brain/<id>/` dir exists (antigravity);
/// 3. the registry's id, with the same checks, unless the row cleared it;
/// 4. claude: continue when the worktree has any transcript, else fresh;
///    codex: continue (`resume --last` starts fresh when there is nothing);
///    antigravity: fresh (`brain/` is shared by every workspace, so it cannot
///    tell whether this cwd has history for `-c`).
///
/// An id is only ever used when it passes [`is_safe_session_id`].
pub fn resolve(input: &ResolveInput) -> ResumeDecision {
    if input.fresh {
        return ResumeDecision::Fresh;
    }
    // The worktree's Claude transcript dir, if it can be located.
    let claude_dir = || -> Option<(&Path, String)> {
        let projects = input.projects_dir?;
        let encoded = encoded_cwd_dir_name(input.cwd).ok()?;
        Some((projects, encoded))
    };
    let usable = |id: &str| -> bool {
        if !is_safe_session_id(id) {
            return false;
        }
        match input.cli {
            CliKind::Claude => claude_dir().is_some_and(|(projects, encoded)| {
                claude_session_file_exists(projects, &encoded, id)
            }),
            // Codex rollouts live in a date tree; a pruned thread is caught by the
            // launch's early-exit fallback instead.
            CliKind::Codex => true,
            // Each conversation has a `brain/<id>/` dir.
            CliKind::Antigravity => input.antigravity_dir.is_some_and(|d| d.join(id).is_dir()),
        }
    };

    // An id cleared for this cli (a fresh start, or a resume that failed) is
    // not accepted from the registry either.
    let mut cleared: Option<&str> = None;
    if let Some(row) = input.row {
        if row.cli == input.cli {
            if let Some(id) = row.session_id.as_deref().filter(|id| usable(id)) {
                return ResumeDecision::Resume {
                    cli: input.cli,
                    id: id.to_string(),
                };
            }
            cleared = row.cleared_id.as_deref();
        }
    }
    if let Some(id) = input
        .registry_id
        .filter(|id| usable(id) && cleared != Some(*id))
    {
        return ResumeDecision::Resume {
            cli: input.cli,
            id: id.to_string(),
        };
    }
    match input.cli {
        CliKind::Claude => {
            let has_any = claude_dir()
                .is_some_and(|(projects, encoded)| claude_project_has_sessions(projects, &encoded));
            if has_any {
                ResumeDecision::Continue
            } else {
                ResumeDecision::Fresh
            }
        }
        CliKind::Codex => ResumeDecision::Continue,
        // No stored id: start fresh rather than guess at `-c` for a directory
        // that may have no history.
        CliKind::Antigravity => ResumeDecision::Fresh,
    }
}

/// The next, weaker launch after `d` failed: resume → continue → fresh → none.
pub fn next_fallback(d: &ResumeDecision) -> Option<ResumeDecision> {
    match d {
        // A failed Antigravity resume skips `-c` and starts fresh.
        ResumeDecision::Resume {
            cli: CliKind::Antigravity,
            ..
        } => Some(ResumeDecision::Fresh),
        ResumeDecision::Resume { .. } => Some(ResumeDecision::Continue),
        ResumeDecision::Continue => Some(ResumeDecision::Fresh),
        ResumeDecision::Fresh => None,
    }
}

/// The agent CLI's resume arguments for `d`:
/// - claude: `--resume <id>` / `--continue` / nothing;
/// - codex: `resume <id>` / `resume --last` / nothing;
/// - agy: `--conversation <id>` / `-c` / nothing.
///
/// An id that is not a plain session id (it is passed as a bare argument) degrades
/// the resume to a continue (antigravity: to fresh, `-c` is not trusted for it).
pub fn resume_words(cli: CliKind, d: &ResumeDecision) -> Vec<String> {
    let resume = match d {
        ResumeDecision::Resume { cli: for_cli, id } => {
            debug_assert_eq!(*for_cli, cli, "resume decision for another cli");
            if is_safe_session_id(id) {
                Some(Some(id.as_str()))
            } else if cli == CliKind::Antigravity {
                // An unusable id starts fresh; `-c` is not trusted for this cli.
                None
            } else {
                Some(None)
            }
        }
        ResumeDecision::Continue => Some(None),
        ResumeDecision::Fresh => None,
    };
    let words: Vec<&str> = match (cli, resume) {
        (CliKind::Claude, Some(Some(id))) => vec!["--resume", id],
        (CliKind::Claude, Some(None)) => vec!["--continue"],
        (CliKind::Codex, Some(Some(id))) => vec!["resume", id],
        (CliKind::Codex, Some(None)) => vec!["resume", "--last"],
        (CliKind::Antigravity, Some(Some(id))) => vec!["--conversation", id],
        (CliKind::Antigravity, Some(None)) => vec!["-c"],
        (_, None) => vec![],
    };
    words.into_iter().map(String::from).collect()
}

/// Claude's and Antigravity's autonomy flag: skip the permission prompts.
pub const SKIP_PERMISSIONS_FLAG: &str = "--dangerously-skip-permissions";

/// The optional parts of [`agent_args`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentArgsOpts {
    /// Skip the agent's permission prompts (user policy).
    pub autonomy: bool,
    /// Codex only: `--dangerously-bypass-hook-trust` (trusts Keitora's `.codex/hooks.json`).
    pub hook_trust: bool,
}

/// The extra args appended to the agent's canonical executable.
///
/// The normal launch flags plus the resume choice ([`resume_words`]):
/// - claude: `--dangerously-skip-permissions` when `autonomy`, then the resume words.
/// - agy: `--dangerously-skip-permissions` when `autonomy`, then the resume words.
/// - codex: [`CODEX_NO_UPDATE_CHECK`] first (global flags precede any subcommand),
///   then the resume words, then `--dangerously-bypass-approvals-and-sandbox` when
///   `autonomy`, and `--dangerously-bypass-hook-trust` last when `hook_trust`.
///
/// `hook_trust` is the only optional flag a caller may drop: the autonomy flag is user
/// policy, and claude and agy args ignore `hook_trust`.
pub fn agent_args(cli: CliKind, d: &ResumeDecision, opts: &AgentArgsOpts) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    match cli {
        CliKind::Claude | CliKind::Antigravity => {
            if opts.autonomy {
                args.push(SKIP_PERMISSIONS_FLAG.into());
            }
            args.extend(resume_words(cli, d));
        }
        CliKind::Codex => {
            args.extend(CODEX_NO_UPDATE_CHECK.map(String::from));
            args.extend(resume_words(cli, d));
            if opts.autonomy {
                args.push("--dangerously-bypass-approvals-and-sandbox".into());
            }
            if opts.hook_trust {
                args.push(TRUST_BYPASS_FLAG.into());
            }
        }
    }
    args
}

/// [`agent_args`] with `hook_trust` on.
pub fn build_agent_args(cli: CliKind, autonomy: bool, d: &ResumeDecision) -> Vec<String> {
    agent_args(
        cli,
        d,
        &AgentArgsOpts {
            autonomy,
            hook_trust: true,
        },
    )
}

/// What a launch came back as, from the decision that launched it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeOutcome {
    Resumed,
    Continued,
    Fresh,
}

impl ResumeOutcome {
    pub fn of(d: &ResumeDecision) -> ResumeOutcome {
        match d {
            ResumeDecision::Resume { .. } => ResumeOutcome::Resumed,
            ResumeDecision::Continue => ResumeOutcome::Continued,
            ResumeDecision::Fresh => ResumeOutcome::Fresh,
        }
    }

    /// The outcome's word in the `resume` session event.
    pub fn word(self) -> &'static str {
        match self {
            ResumeOutcome::Resumed => "resumed",
            ResumeOutcome::Continued => "continued",
            ResumeOutcome::Fresh => "fresh",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    // ---- resolve ----

    /// A real worktree dir (the cwd), the Claude projects dir and the Antigravity
    /// `brain/` dir, under one temp dir.
    struct Fixture {
        tmp: tempfile::TempDir,
        cwd: PathBuf,
        projects: PathBuf,
        antigravity: PathBuf,
    }

    impl Fixture {
        fn new() -> Fixture {
            let tmp = tempfile::tempdir().unwrap();
            let cwd = tmp.path().join("wt");
            std::fs::create_dir_all(&cwd).unwrap();
            let projects = tmp.path().join("projects");
            let antigravity = tmp.path().join("brain");
            Fixture {
                tmp,
                cwd,
                projects,
                antigravity,
            }
        }

        fn transcript_dir(&self) -> PathBuf {
            self.projects.join(encoded_cwd_dir_name(&self.cwd).unwrap())
        }

        fn add_transcript(&self, id: &str) {
            std::fs::create_dir_all(self.transcript_dir()).unwrap();
            std::fs::write(self.transcript_dir().join(format!("{id}.jsonl")), "{}").unwrap();
        }

        fn add_brain(&self, id: &str) {
            std::fs::create_dir_all(self.antigravity.join(id)).unwrap();
        }

        fn input<'a>(
            &'a self,
            cli: CliKind,
            row: Option<&'a ResumeRow>,
            registry_id: Option<&'a str>,
        ) -> ResolveInput<'a> {
            ResolveInput {
                fresh: false,
                cli,
                cwd: &self.cwd,
                row,
                registry_id,
                projects_dir: Some(&self.projects),
                antigravity_dir: Some(&self.antigravity),
            }
        }
    }

    /// A stored row for `cli` holding `id`.
    fn row(cli: CliKind, id: &str) -> ResumeRow {
        ResumeRow {
            cli,
            session_id: Some(id.into()),
            source: format!("herdr:{}", cli.spec().herdr_kind),
            agent_present: true,
            cleared_id: None,
            observed_at: 10,
        }
    }

    /// A row whose id a fresh start cleared.
    fn cleared_row(cli: CliKind, id: &str) -> ResumeRow {
        ResumeRow {
            session_id: None,
            cleared_id: Some(id.into()),
            ..row(cli, id)
        }
    }

    #[test]
    fn resolve_stored_id_resumes() {
        let f = Fixture::new();
        f.add_transcript("sess-a");
        let r = row(CliKind::Claude, "sess-a");
        assert_eq!(
            resolve(&f.input(CliKind::Claude, Some(&r), Some("reg-1"))),
            resume(CliKind::Claude, "sess-a")
        );
    }

    #[test]
    fn resolve_stored_id_without_transcript_falls_back_to_registry_id() {
        let f = Fixture::new();
        f.add_transcript("reg-1");
        let r = row(CliKind::Claude, "sess-gone");
        assert_eq!(
            resolve(&f.input(CliKind::Claude, Some(&r), Some("reg-1"))),
            resume(CliKind::Claude, "reg-1")
        );
    }

    #[test]
    fn resolve_skips_a_registry_id_the_row_cleared() {
        let f = Fixture::new();
        let r = cleared_row(CliKind::Codex, "thr-failed");
        assert_eq!(
            resolve(&f.input(CliKind::Codex, Some(&r), Some("thr-failed"))),
            ResumeDecision::Continue
        );
        // Another registry id is still honoured.
        assert_eq!(
            resolve(&f.input(CliKind::Codex, Some(&r), Some("thr-other"))),
            resume(CliKind::Codex, "thr-other")
        );
    }

    #[test]
    fn resolve_registry_without_transcript_continues_when_any_transcript_exists() {
        let f = Fixture::new();
        f.add_transcript("something-else");
        assert_eq!(
            resolve(&f.input(CliKind::Claude, None, Some("reg-gone"))),
            ResumeDecision::Continue
        );
        // An unsafe registry id is never resumed, even with a matching file name.
        assert_eq!(
            resolve(&f.input(CliKind::Claude, None, Some("../x"))),
            ResumeDecision::Continue
        );
    }

    #[test]
    fn resolve_empty_or_missing_transcript_dir_is_fresh() {
        let f = Fixture::new();
        assert_eq!(
            resolve(&f.input(CliKind::Claude, None, None)),
            ResumeDecision::Fresh,
            "missing dir"
        );
        std::fs::create_dir_all(f.transcript_dir()).unwrap();
        assert_eq!(
            resolve(&f.input(CliKind::Claude, None, None)),
            ResumeDecision::Fresh,
            "empty dir"
        );
        // A cwd that no longer exists cannot be encoded: no transcripts.
        let gone = f.tmp.path().join("gone");
        let input = ResolveInput {
            cwd: &gone,
            ..f.input(CliKind::Claude, None, None)
        };
        assert_eq!(resolve(&input), ResumeDecision::Fresh);
    }

    #[test]
    fn resolve_without_a_projects_dir_makes_claude_fresh() {
        let f = Fixture::new();
        f.add_transcript("sess-a");
        let r = row(CliKind::Claude, "sess-a");
        let input = ResolveInput {
            projects_dir: None,
            ..f.input(CliKind::Claude, Some(&r), Some("sess-a"))
        };
        assert_eq!(resolve(&input), ResumeDecision::Fresh);
    }

    #[test]
    fn resolve_fresh_is_fresh() {
        let f = Fixture::new();
        f.add_transcript("sess-a");
        let r = row(CliKind::Claude, "sess-a");
        let input = ResolveInput {
            fresh: true,
            ..f.input(CliKind::Claude, Some(&r), Some("sess-a"))
        };
        assert_eq!(resolve(&input), ResumeDecision::Fresh);
    }

    #[test]
    fn resolve_stored_row_outranks_the_registry_id() {
        let f = Fixture::new();
        let r = row(CliKind::Codex, "thr-1");
        assert_eq!(
            resolve(&f.input(CliKind::Codex, Some(&r), Some("other"))),
            resume(CliKind::Codex, "thr-1")
        );
    }

    #[test]
    fn resolve_never_returns_a_cleared_claude_id() {
        let f = Fixture::new();
        f.add_transcript("sess-a");
        let r = cleared_row(CliKind::Claude, "sess-a");
        assert_eq!(
            resolve(&f.input(CliKind::Codex, Some(&r), None)),
            ResumeDecision::Continue
        );
        assert_ne!(
            resolve(&f.input(CliKind::Claude, Some(&r), None)),
            resume(CliKind::Claude, "sess-a")
        );
    }

    #[test]
    fn resolve_ignores_a_row_for_another_cli() {
        let f = Fixture::new();
        f.add_transcript("thread-1");
        let r = row(CliKind::Codex, "thread-1");
        assert_eq!(
            resolve(&f.input(CliKind::Claude, Some(&r), None)),
            ResumeDecision::Continue,
            "the codex id is not resumed by claude"
        );
    }

    #[test]
    fn resolve_codex_stored_id_resumes_without_a_file_check() {
        let f = Fixture::new();
        let r = row(CliKind::Codex, "thread-1");
        assert_eq!(
            resolve(&f.input(CliKind::Codex, Some(&r), None)),
            resume(CliKind::Codex, "thread-1")
        );
    }

    #[test]
    fn resolve_codex_without_id_continues() {
        let f = Fixture::new();
        assert_eq!(
            resolve(&f.input(CliKind::Codex, None, None)),
            ResumeDecision::Continue
        );
    }

    const AG_ID: &str = "0b9e6c3e-1f2a-4c5d-8e7f-a1b2c3d4e5f6";

    #[test]
    fn resolve_antigravity_stored_id_resumes_when_brain_dir_exists() {
        let f = Fixture::new();
        let r = row(CliKind::Antigravity, AG_ID);
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, Some(&r), None)),
            ResumeDecision::Fresh,
            "no brain dir yet"
        );
        f.add_brain(AG_ID);
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, Some(&r), None)),
            resume(CliKind::Antigravity, AG_ID)
        );
        // Without a brain dir to look in, nothing is usable.
        let input = ResolveInput {
            antigravity_dir: None,
            ..f.input(CliKind::Antigravity, Some(&r), None)
        };
        assert_eq!(resolve(&input), ResumeDecision::Fresh);
    }

    #[test]
    fn resolve_antigravity_registry_id_resumes_when_usable() {
        let f = Fixture::new();
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, None, Some(AG_ID))),
            ResumeDecision::Fresh,
            "no brain dir yet"
        );
        f.add_brain(AG_ID);
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, None, Some(AG_ID))),
            resume(CliKind::Antigravity, AG_ID)
        );
        // A cleared id is not resumed from the registry either.
        let r = cleared_row(CliKind::Antigravity, AG_ID);
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, Some(&r), Some(AG_ID))),
            ResumeDecision::Fresh
        );
    }

    #[test]
    fn resolve_antigravity_without_any_id_is_fresh() {
        let f = Fixture::new();
        // Even with other conversations on disk, no id never means `-c`.
        f.add_brain(AG_ID);
        assert_eq!(
            resolve(&f.input(CliKind::Antigravity, None, None)),
            ResumeDecision::Fresh
        );
    }

    // ---- ResumeOutcome ----

    #[test]
    fn outcome_of_resume_is_resumed() {
        let d = resume(CliKind::Claude, "sess-a");
        assert_eq!(ResumeOutcome::of(&d), ResumeOutcome::Resumed);
        assert_eq!(ResumeOutcome::of(&d).word(), "resumed");
    }

    #[test]
    fn outcome_of_continue_is_continued() {
        assert_eq!(
            ResumeOutcome::of(&ResumeDecision::Continue),
            ResumeOutcome::Continued
        );
        assert_eq!(ResumeOutcome::Continued.word(), "continued");
    }

    #[test]
    fn outcome_of_fresh_is_fresh() {
        assert_eq!(
            ResumeOutcome::of(&ResumeDecision::Fresh),
            ResumeOutcome::Fresh
        );
        assert_eq!(ResumeOutcome::Fresh.word(), "fresh");
    }

    // ---- resume_words ----

    #[test]
    fn resume_words_per_cli() {
        let id = "sess-1";
        let cases: Vec<(CliKind, ResumeDecision, Vec<&str>)> = vec![
            (
                CliKind::Claude,
                resume(CliKind::Claude, id),
                vec!["--resume", id],
            ),
            (
                CliKind::Claude,
                ResumeDecision::Continue,
                vec!["--continue"],
            ),
            (CliKind::Claude, FRESH, vec![]),
            (
                CliKind::Codex,
                resume(CliKind::Codex, id),
                vec!["resume", id],
            ),
            (
                CliKind::Codex,
                ResumeDecision::Continue,
                vec!["resume", "--last"],
            ),
            (CliKind::Codex, FRESH, vec![]),
            (
                CliKind::Antigravity,
                resume(CliKind::Antigravity, id),
                vec!["--conversation", id],
            ),
            (CliKind::Antigravity, ResumeDecision::Continue, vec!["-c"]),
            (CliKind::Antigravity, FRESH, vec![]),
            // An unsafe id degrades: to a continue, and for antigravity to fresh.
            (
                CliKind::Claude,
                resume(CliKind::Claude, "-x"),
                vec!["--continue"],
            ),
            (
                CliKind::Codex,
                resume(CliKind::Codex, "a b"),
                vec!["resume", "--last"],
            ),
            (
                CliKind::Antigravity,
                resume(CliKind::Antigravity, "a b"),
                vec![],
            ),
        ];
        for (cli, d, want) in cases {
            assert_eq!(resume_words(cli, &d), want, "{cli:?} {d:?}");
        }
    }

    // ---- agent_args and next_fallback ----

    /// `agent_args` with the given autonomy and hook trust.
    fn build_agent_args_opts(
        cli: CliKind,
        autonomy: bool,
        d: &ResumeDecision,
        hook_trust: bool,
    ) -> Vec<String> {
        agent_args(
            cli,
            d,
            &AgentArgsOpts {
                autonomy,
                hook_trust,
            },
        )
    }

    #[test]
    fn antigravity_args_and_fallback_chain() {
        let args = |autonomy, d: &ResumeDecision| {
            build_agent_args_opts(CliKind::Antigravity, autonomy, d, true)
        };
        assert_eq!(
            args(true, &resume(CliKind::Antigravity, "abc-1")),
            ["--dangerously-skip-permissions", "--conversation", "abc-1"]
        );
        assert_eq!(args(false, &ResumeDecision::Continue), ["-c"]);
        assert!(args(false, &FRESH).is_empty());
        // An unusable id starts fresh instead of `-c`.
        assert!(args(false, &resume(CliKind::Antigravity, "a b")).is_empty());
        // A failed resume skips `-c`; Claude and Codex still pass through `Continue`.
        assert_eq!(
            next_fallback(&resume(CliKind::Antigravity, "abc-1")),
            Some(FRESH)
        );
        assert_eq!(
            next_fallback(&resume(CliKind::Claude, "abc-1")),
            Some(ResumeDecision::Continue)
        );
        assert_eq!(
            next_fallback(&resume(CliKind::Codex, "abc-1")),
            Some(ResumeDecision::Continue)
        );
        assert_eq!(next_fallback(&ResumeDecision::Continue), Some(FRESH));
    }

    const FRESH: ResumeDecision = ResumeDecision::Fresh;

    fn resume(cli: CliKind, id: &str) -> ResumeDecision {
        ResumeDecision::Resume { cli, id: id.into() }
    }

    #[test]
    fn claude_args_autonomy_toggles_skip_permissions() {
        assert!(build_agent_args(CliKind::Claude, false, &FRESH).is_empty());
        assert_eq!(
            build_agent_args(CliKind::Claude, true, &FRESH),
            vec!["--dangerously-skip-permissions"]
        );
    }

    #[test]
    fn codex_args_always_bypass_hook_trust_plus_autonomy() {
        // Hook-trust bypass is unconditional; approvals/sandbox bypass is autonomy-gated.
        assert_eq!(
            build_agent_args(CliKind::Codex, false, &FRESH),
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "--dangerously-bypass-hook-trust",
            ]
        );
        assert_eq!(
            build_agent_args(CliKind::Codex, true, &FRESH),
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust",
            ]
        );
    }

    #[test]
    fn build_agent_args_matrix() {
        let id = "0b9e6c3e-1f2a-4c5d-8e7f-a1b2c3d4e5f6";
        let claude = CliKind::Claude;
        let codex = CliKind::Codex;
        let ag = CliKind::Antigravity;
        let cases: Vec<(CliKind, bool, ResumeDecision, Vec<&str>)> = vec![
            (
                claude,
                true,
                resume(claude, id),
                vec!["--dangerously-skip-permissions", "--resume", id],
            ),
            (claude, false, resume(claude, id), vec!["--resume", id]),
            (
                claude,
                true,
                ResumeDecision::Continue,
                vec!["--dangerously-skip-permissions", "--continue"],
            ),
            (claude, false, ResumeDecision::Continue, vec!["--continue"]),
            (claude, true, FRESH, vec!["--dangerously-skip-permissions"]),
            (claude, false, FRESH, vec![]),
            (
                codex,
                true,
                resume(codex, id),
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "resume",
                    id,
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                codex,
                false,
                resume(codex, id),
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "resume",
                    id,
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                codex,
                true,
                ResumeDecision::Continue,
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "resume",
                    "--last",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                codex,
                false,
                ResumeDecision::Continue,
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "resume",
                    "--last",
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                codex,
                true,
                FRESH,
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                codex,
                false,
                FRESH,
                vec![
                    "-c",
                    "check_for_update_on_startup=false",
                    "--dangerously-bypass-hook-trust",
                ],
            ),
            (
                ag,
                true,
                resume(ag, id),
                vec!["--dangerously-skip-permissions", "--conversation", id],
            ),
            (ag, false, resume(ag, id), vec!["--conversation", id]),
            (
                ag,
                true,
                ResumeDecision::Continue,
                vec!["--dangerously-skip-permissions", "-c"],
            ),
            (ag, false, ResumeDecision::Continue, vec!["-c"]),
            (ag, true, FRESH, vec!["--dangerously-skip-permissions"]),
            (ag, false, FRESH, vec![]),
        ];
        for (cli, autonomy, decision, want) in cases {
            assert_eq!(
                build_agent_args(cli, autonomy, &decision),
                want,
                "{cli:?} autonomy={autonomy} {decision:?}"
            );
        }
    }

    /// Every decision a launch can carry, for the matrix tests.
    fn all_decisions() -> Vec<ResumeDecision> {
        vec![
            ResumeDecision::Fresh,
            ResumeDecision::Continue,
            resume(CliKind::Claude, "sess-1"),
            resume(CliKind::Codex, "thr-1"),
            resume(CliKind::Codex, "a b; --last"),
        ]
    }

    fn decision_cli(d: &ResumeDecision, fallback: CliKind) -> CliKind {
        match d {
            ResumeDecision::Resume { cli, .. } => *cli,
            _ => fallback,
        }
    }

    #[test]
    fn build_agent_args_opts_true_equals_legacy() {
        for cli in [CliKind::Claude, CliKind::Codex] {
            for autonomy in [false, true] {
                for d in all_decisions() {
                    if decision_cli(&d, cli) != cli {
                        continue;
                    }
                    assert_eq!(
                        build_agent_args(cli, autonomy, &d),
                        build_agent_args_opts(cli, autonomy, &d, true),
                        "{cli:?} autonomy={autonomy} {d:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn build_agent_args_opts_false_drops_only_hook_trust() {
        const HOOK: &str = "--dangerously-bypass-hook-trust";
        for cli in [CliKind::Claude, CliKind::Codex] {
            for autonomy in [false, true] {
                for d in all_decisions() {
                    if decision_cli(&d, cli) != cli {
                        continue;
                    }
                    let with = build_agent_args_opts(cli, autonomy, &d, true);
                    let without = build_agent_args_opts(cli, autonomy, &d, false);
                    let expect: Vec<String> = with
                        .iter()
                        .filter(|a| a.as_str() != HOOK)
                        .cloned()
                        .collect();
                    assert_eq!(without, expect, "{cli:?} autonomy={autonomy} {d:?}");
                    if cli == CliKind::Claude {
                        assert_eq!(with, without, "claude never carries the flag");
                    } else {
                        assert_eq!(with.len(), without.len() + 1);
                        assert_eq!(
                            autonomy,
                            without
                                .iter()
                                .any(|a| a == "--dangerously-bypass-approvals-and-sandbox"),
                            "the autonomy flag is never dropped"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unsafe_resume_id_degrades_to_continue() {
        let bad = "abc; rm -rf /";
        assert_eq!(
            build_agent_args(CliKind::Claude, false, &resume(CliKind::Claude, bad)),
            vec!["--continue"]
        );
        assert_eq!(
            build_agent_args(CliKind::Codex, false, &resume(CliKind::Codex, "--last")),
            vec![
                "-c",
                "check_for_update_on_startup=false",
                "resume",
                "--last",
                "--dangerously-bypass-hook-trust",
            ]
        );
    }

    /// For every codex launch the update-check override leads (global flags must
    /// precede `resume`) and hook trust stays last; claude never carries it.
    #[test]
    fn codex_update_check_prefix_leads_and_hook_trust_stays_last() {
        for autonomy in [false, true] {
            for d in all_decisions() {
                if decision_cli(&d, CliKind::Codex) == CliKind::Codex {
                    let args = build_agent_args(CliKind::Codex, autonomy, &d);
                    assert_eq!(&args[..2], CODEX_NO_UPDATE_CHECK, "{autonomy} {d:?}");
                    assert_eq!(
                        args.last().map(String::as_str),
                        Some("--dangerously-bypass-hook-trust"),
                        "{autonomy} {d:?}"
                    );
                    let without = build_agent_args_opts(CliKind::Codex, autonomy, &d, false);
                    assert_eq!(&without[..2], CODEX_NO_UPDATE_CHECK, "{autonomy} {d:?}");
                }
                if decision_cli(&d, CliKind::Claude) == CliKind::Claude {
                    let args = build_agent_args(CliKind::Claude, autonomy, &d);
                    assert!(!args.iter().any(|a| a.contains("check_for_update")));
                }
            }
        }
    }

    #[test]
    fn next_fallback_chain() {
        let r = resume(CliKind::Claude, "x");
        assert_eq!(next_fallback(&r), Some(ResumeDecision::Continue));
        assert_eq!(next_fallback(&ResumeDecision::Continue), Some(FRESH));
        assert_eq!(next_fallback(&FRESH), None);
    }

    #[test]
    fn next_fallback_claude_and_codex_chains_pass_through_continue() {
        for cli in [CliKind::Claude, CliKind::Codex] {
            let mut chain = vec![resume(cli, "x")];
            while let Some(next) = next_fallback(chain.last().unwrap()) {
                chain.push(next);
            }
            assert_eq!(
                chain,
                vec![resume(cli, "x"), ResumeDecision::Continue, FRESH],
                "{cli:?}"
            );
        }
    }

    #[test]
    fn next_fallback_antigravity_skips_continue() {
        let id = "0b9e6c3e-1f2a-4c5d-8e7f-a1b2c3d4e5f6";
        let r = resume(CliKind::Antigravity, id);
        assert_eq!(next_fallback(&r), Some(FRESH));
        assert_eq!(next_fallback(&FRESH), None);
    }

    #[test]
    fn antigravity_ignores_hook_trust() {
        let on = build_agent_args_opts(CliKind::Antigravity, false, &FRESH, true);
        let off = build_agent_args_opts(CliKind::Antigravity, false, &FRESH, false);
        assert_eq!(on, off);
        assert!(on.is_empty());
    }

    #[test]
    fn unsafe_antigravity_id_degrades_to_fresh() {
        let r = resume(CliKind::Antigravity, "a b");
        assert!(build_agent_args(CliKind::Antigravity, false, &r).is_empty());
        assert_eq!(
            build_agent_args(CliKind::Antigravity, true, &r),
            vec!["--dangerously-skip-permissions"]
        );
    }
}
