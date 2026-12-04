//! The pane half of an update run, over any host's reserved update pane: open a plain
//! shell, find which shell it runs, type the update written for that shell, watch its
//! history for the exit line, and stop the sessions an update needs stopped.
//!
//! The host supplies the pane ([`UpdatePane`]), the shell families it lets the update be
//! written for, and a `vet` hook that may refuse a command before anything opens.

use std::fmt;

use keitora_tasks::CliKind;

use super::model::{self, ShellFamily, UpdateCommand};
use super::{AgentUpdates, RunTicket, UpdateSession, WatchEnd, WATCH_LINES, WATCH_MAX};
use crate::session::SessionKey;

/// A host's reserved update pane. Error strings are the host error's `Display`; the
/// run prefixes them (`couldn't open the update pane: {e}`).
pub trait UpdatePane: Send + Sync {
    /// Close the reserved pane, if there is one.
    fn close_existing(&self) -> Result<(), String>;
    /// Open a plain shell on the reserved pane in `cwd`; returns its generation.
    fn open(&self, cwd: &str) -> Result<u64, String>;
    /// The name of the pane's shell process; `None` when it cannot be told.
    fn shell(&self) -> Result<Option<String>, String>;
    /// Type `line` into the pane at generation `gen`, then Enter.
    fn type_line(&self, gen: u64, line: &str) -> Result<(), String>;
    /// Close the pane at generation `gen`.
    fn kill(&self, gen: u64) -> Result<(), String>;
    /// The pane's last `lines` lines of history; `None` while it cannot be read.
    fn history(&self, lines: u32) -> Option<String>;
}

/// Why an update run did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunRefusal {
    /// Keitora has no command that updates this install.
    NoCommand(CliKind),
    /// There is no home directory to run the update in.
    NoHome,
    /// The host's run guard refused the command; the text is its reason.
    Refused(String),
    /// The pane could not be opened, its shell is one the update can't be written for,
    /// or the update could not be typed.
    Pane(String),
}

impl fmt::Display for RunRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunRefusal::NoCommand(cli) => write!(
                f,
                "Keitora can't update {} here; run the suggested command in your own terminal",
                model::cli_title(*cli)
            ),
            RunRefusal::NoHome => f.write_str("could not resolve the home directory"),
            RunRefusal::Refused(text) | RunRefusal::Pane(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for RunRefusal {}

/// The shells a host app writes the update for: its panes run the user's own shell.
pub const HOST_SHELLS: [ShellFamily; 3] = [
    ShellFamily::PowerShell,
    ShellFamily::Posix,
    ShellFamily::Fish,
];
/// The shells the home's own server writes the update for: its panes run `cmd.exe`.
pub const UPDATE_PANE_SHELLS: [ShellFamily; 1] = [ShellFamily::Cmd];
/// The shells the home's own server writes the update for on Unix.
pub const UPDATE_PANE_SHELLS_UNIX: [ShellFamily; 2] = [ShellFamily::Posix, ShellFamily::Fish];

impl AgentUpdates {
    /// Start updating `cli` in `pane`: begin the run, let the host `vet` the command,
    /// close any earlier update pane, open a plain shell pane, find which shell it runs
    /// (one of `allowed`), and type the update written for that shell. `windows`: the
    /// pane runs on Windows. A refusal before the pane opens leaves it untouched; a pane
    /// that cannot be opened or typed into ends the run and is reported. Only one start
    /// runs at a time.
    pub fn start_run(
        &self,
        pane: &dyn UpdatePane,
        cli: CliKind,
        windows: bool,
        allowed: &[ShellFamily],
        vet: &dyn Fn(&UpdateCommand) -> Result<(), String>,
    ) -> Result<RunTicket, RunRefusal> {
        let _serial = self.run_serial();
        let ticket = self.begin_run(cli)?;
        if let Err(e) = vet(ticket.command()) {
            return Err(RunRefusal::Refused(self.abandon(cli, e)));
        }
        // A leftover pane from an earlier run would answer the attach (and its history
        // could hold an old exit line), so it goes first.
        if let Err(e) = pane.close_existing() {
            log::info!("[agent-updates] closing an earlier update pane: {e}");
        }
        let gen = match pane.open(&ticket.plan.cwd) {
            Ok(gen) => gen,
            Err(e) => {
                return Err(RunRefusal::Pane(
                    self.abandon(cli, format!("couldn't open the update pane: {e}")),
                ))
            }
        };
        // From here on a failure also closes the pane just opened, so no idle shell (or
        // half-started update) outlives the run.
        let typed = pane_shell_family(pane, windows, allowed)
            .map(|family| model::render_run_line(ticket.command(), family, windows))
            .and_then(|line| {
                // Closed while the pane was opening: never start an update nobody watches.
                if !self.is_current(&ticket) {
                    return Err("the update was closed before it started".to_string());
                }
                pane.type_line(gen, &line)
                    .map_err(|e| format!("couldn't start the update: {e}"))
            });
        if let Err(e) = typed {
            if let Err(kill) = pane.kill(gen) {
                log::info!("[agent-updates] closing the unused update pane: {kill}");
            }
            return Err(RunRefusal::Pane(self.abandon(cli, e)));
        }
        Ok(ticket)
    }

    /// Watch `ticket`'s run in `pane` until it reports back, is superseded, or
    /// [`WATCH_MAX`] passes. A read that fails (the pane briefly unreadable) is retried.
    pub fn watch_pane(&self, ticket: &RunTicket, pane: &dyn UpdatePane) -> WatchEnd {
        self.watch(
            ticket,
            || pane.history(WATCH_LINES),
            |delay| self.wait_unless_superseded(ticket, delay),
            WATCH_MAX,
        )
    }

    /// Stop every session in `keys` (running `cli`) so its executable can be replaced:
    /// record them and emit `agent-updates://stop` first (so mounted panes know why they
    /// ended), then `kill` each, logging a failure and going on. Returns the keys.
    pub fn stop_with(
        &self,
        cli: CliKind,
        keys: &[SessionKey],
        kill: impl Fn(&SessionKey) -> Result<(), String>,
    ) -> Vec<UpdateSession> {
        self.stop(cli, keys);
        for key in keys {
            if let Err(e) = kill(key) {
                log::warn!("[agent-updates] couldn't stop {key}: {e}");
            }
        }
        keys.iter().map(UpdateSession::from).collect()
    }
}

/// The shell family of `pane`'s shell, when it is one of `allowed`; the platform's
/// fallback (or the first allowed family) when the shell cannot be told, logged.
pub fn pane_shell_family(
    pane: &dyn UpdatePane,
    windows: bool,
    allowed: &[ShellFamily],
) -> Result<ShellFamily, String> {
    let why = match pane.shell() {
        Ok(Some(name)) => {
            let family = ShellFamily::classify(&name)
                .or_else(|| {
                    allowed
                        .contains(&ShellFamily::Cmd)
                        .then(|| ShellFamily::classify_cmd(&name))
                        .flatten()
                })
                .filter(|family| allowed.contains(family));
            return match family {
                Some(family) => {
                    log::info!("[agent-updates] update pane shell: {name} ({family:?})");
                    Ok(family)
                }
                // A shell Keitora does not write for would get a line it cannot run and
                // never report back: refuse now rather than time out.
                None => Err(format!(
                    "the update pane runs {name}, which Keitora can't run the update in;                      run the suggested command in your own terminal"
                )),
            };
        }
        Ok(None) => "its shell could not be told".to_string(),
        Err(e) => format!("its shell could not be read ({e})"),
    };
    let native = ShellFamily::fallback(windows);
    let fallback = if allowed.contains(&native) {
        native
    } else {
        match allowed.first() {
            Some(&first) => first,
            None => return Err("the host allows no shell to write the update for".to_string()),
        }
    };
    log::info!("[agent-updates] update pane: {why}; writing the update for {fallback:?}");
    Ok(fallback)
}

#[cfg(test)]
mod tests {
    use super::super::fakes::{self, *};
    use super::super::{STATUS_EVENT, STOP_EVENT};
    use super::*;
    use crate::locks::lock;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    /// Start `cli` in `pane` as the host app does: its shells, no run guard.
    fn start(
        updates: &AgentUpdates,
        pane: &FakePane,
        cli: CliKind,
        windows: bool,
    ) -> Result<RunTicket, RunRefusal> {
        updates.start_run(pane, cli, windows, &HOST_SHELLS, &|_| Ok(()))
    }

    #[test]
    fn start_run_closes_an_earlier_update_pane_first() {
        let (updates, _rec) = checked();
        let pane = FakePane::default();
        start(&updates, &pane, CliKind::Codex, false).unwrap();
        let calls = pane.calls();
        assert_eq!(calls[0], fakes::Call::CloseExisting);
        assert_eq!(calls[1], fakes::Call::Open("/Users/me".into()));
    }

    #[test]
    fn start_run_writes_the_line_for_the_detected_shell() {
        let posix = "npm install -g @openai/codex@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$?\"";
        let fish =
            "npm install -g @openai/codex@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$status\"";
        let ps = |npm: &str| {
            format!(
                "$LASTEXITCODE = 1; & {npm} install -g @openai/codex@latest; \
                 echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {{0}} else {{$LASTEXITCODE}})\""
            )
        };
        let cases: Vec<(Option<&str>, bool, String)> = vec![
            (Some("pwsh.exe"), true, ps("npm.cmd")),
            (Some("powershell.exe"), true, ps("npm.cmd")),
            (Some("pwsh"), false, ps("npm")),
            (Some("bash.exe"), true, posix.to_string()),
            (Some("bash"), false, posix.to_string()),
            (Some("-zsh"), false, posix.to_string()),
            (Some("fish"), false, fish.to_string()),
            // Unreadable: the platform's fallback.
            (None, true, ps("npm.cmd")),
            (None, false, posix.to_string()),
        ];
        for (shell, windows, want) in cases {
            let (updates, _rec) = checked();
            let pane = FakePane::with_shell(shell);
            start(&updates, &pane, CliKind::Codex, windows).unwrap();
            assert_eq!(pane.typed(), vec![(1, want)], "{shell:?} windows={windows}");
        }
    }

    #[test]
    fn start_run_falls_back_when_the_shell_cannot_be_read() {
        for (windows, prefix) in [(true, "$LASTEXITCODE = 1; & npm.cmd "), (false, "npm ")] {
            let (updates, _rec) = checked();
            let pane = FakePane::default();
            *lock(&pane.shell) = Err("herdr is not connected".into());
            start(&updates, &pane, CliKind::Codex, windows).unwrap();
            let lines = pane.typed();
            assert_eq!(lines.len(), 1);
            assert!(lines[0].1.starts_with(prefix), "{:?}", lines[0].1);
        }
    }

    /// A found npm is typed by its quoted path in the pane's shell.
    #[test]
    fn start_run_quotes_a_found_npm_for_the_panes_shell() {
        let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let bin = "/Users/me/it's node/bin";
        for (shell, want) in [
            (
                "pwsh.exe",
                format!(
                    "$LASTEXITCODE = 1; & '/Users/me/it''s node/bin/{npm}' install -g \
                     @openai/codex@latest; echo \"__KEITORA_AGENT_UPDATE_DONE:$(if ($?) {{0}} else {{$LASTEXITCODE}})\""
                ),
            ),
            (
                "bash",
                format!(
                    "'/Users/me/it'\\''s node/bin/{npm}' install -g @openai/codex@latest; \
                     echo \"__KEITORA_AGENT_UPDATE_DONE:$?\""
                ),
            ),
            (
                "fish",
                format!(
                    "'/Users/me/it\\'s node/bin/{npm}' install -g @openai/codex@latest; \
                     echo \"__KEITORA_AGENT_UPDATE_DONE:$status\""
                ),
            ),
        ] {
            let mut p = prober();
            p.exes.insert(CliKind::Codex, format!("{bin}/codex"));
            p.links.insert(
                format!("{bin}/codex"),
                "/Users/me/it's node/lib/node_modules/@openai/codex/bin/codex.js".into(),
            );
            p.files.push(format!("{bin}/{npm}"));
            let (updates, _rec) = updates_with(p, Arc::default());
            updates.check(true);
            let pane = FakePane::with_shell(Some(shell));
            let ticket = start(&updates, &pane, CliKind::Codex, true).unwrap();
            assert_eq!(pane.typed(), vec![(1, want)], "{shell}");
            assert_eq!(
                ticket.plan.command,
                format!("\"{bin}/{npm}\" install -g @openai/codex@latest")
            );
        }
    }

    #[test]
    fn a_pane_that_cannot_be_opened_ends_the_run() {
        let (updates, rec) = checked();
        let pane = FakePane::default();
        lock(&pane.open).push(Err("herdr is recovering".into()));
        let err = start(&updates, &pane, CliKind::Codex, true).unwrap_err();
        assert_eq!(
            err,
            RunRefusal::Pane("couldn't open the update pane: herdr is recovering".into())
        );
        assert_eq!(
            err.to_string(),
            "couldn't open the update pane: herdr is recovering"
        );
        assert!(pane
            .calls()
            .iter()
            .all(|c| !matches!(c, fakes::Call::Shell | fakes::Call::TypeLine(..))));
        assert_eq!(updates.snapshot().running, None);
        assert_eq!(updates.run_gen(), 2, "begun, then closed");
        assert_eq!(
            rec.named(STATUS_EVENT).last().unwrap()["running"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn a_line_that_cannot_be_typed_ends_the_run() {
        let (updates, _rec) = checked();
        let pane = FakePane::with_shell(Some("bash"));
        lock(&pane.type_line).push(Err("no live session".into()));
        let err = start(&updates, &pane, CliKind::Codex, false).unwrap_err();
        assert_eq!(
            err.to_string(),
            "couldn't start the update: no live session"
        );
        assert_eq!(pane.typed().len(), 1);
        assert!(killed_at(&pane, 1), "the pane it opened is closed");
        assert_eq!(updates.snapshot().running, None);
        assert_eq!(updates.run_gen(), 2, "begun, then closed");
        // A later start runs normally.
        start(&updates, &pane, CliKind::Codex, false).unwrap();
        assert_eq!(updates.snapshot().running, Some(CliKind::Codex));
    }

    /// Whether the fake recorded a kill of the update pane at `gen`.
    fn killed_at(pane: &FakePane, gen: u64) -> bool {
        pane.calls().contains(&fakes::Call::Kill(gen))
    }

    /// A shell Keitora does not write for is refused at once (no line it can't run, no
    /// 15-minute wait), and the pane opened for it is closed.
    #[test]
    fn an_unknown_shell_is_refused_and_its_pane_closed() {
        for (shell, windows) in [("cmd.exe", true), ("nu", false)] {
            let (updates, _rec) = checked();
            let pane = FakePane::with_shell(Some(shell));
            let err = start(&updates, &pane, CliKind::Codex, windows)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(shell) && err.contains("your own terminal"),
                "{err}"
            );
            assert!(pane.typed().is_empty(), "{shell}: nothing typed");
            assert!(killed_at(&pane, 1), "{shell}: pane closed");
            assert_eq!(updates.snapshot().running, None);
        }
    }

    /// A close waits out a start in progress, so it supersedes the run before its caller
    /// kills the update pane (which by then exists).
    #[test]
    fn close_waits_for_a_start_in_progress() {
        let (updates, _rec) = checked();
        let updates = Arc::new(updates);
        let starting = updates.run_serial();
        let closer = {
            let updates = Arc::clone(&updates);
            thread::spawn(move || updates.close())
        };
        thread::sleep(Duration::from_millis(50));
        assert_eq!(updates.run_gen(), 0, "close is held behind the start");
        drop(starting);
        closer.join().unwrap();
        assert_eq!(updates.run_gen(), 1);
    }

    #[test]
    fn a_refused_run_opens_no_pane() {
        let mut p = prober();
        p.exes
            .insert(CliKind::Codex, "/Users/me/.codex/bin/codex".into());
        let (updates, _rec) = updates_with(p, Arc::default());
        updates.check(true);
        let pane = FakePane::default();
        let err = start(&updates, &pane, CliKind::Codex, true)
            .unwrap_err()
            .to_string();
        assert!(err.contains("your own terminal"), "{err}");
        assert!(pane.calls().is_empty());
        assert_eq!(updates.snapshot().running, None);
    }

    /// The refusal text for a shell the update can't be written for, byte for byte as the
    /// host app has always shown it (the run of spaces included).
    #[test]
    fn the_unknown_shell_message_is_byte_exact() {
        let (updates, _rec) = checked();
        let pane = FakePane::with_shell(Some("nu"));
        let err = start(&updates, &pane, CliKind::Codex, false).unwrap_err();
        let want = format!(
            "the update pane runs nu, which Keitora can't run the update in;{}run the \
             suggested command in your own terminal",
            " ".repeat(22)
        );
        assert_eq!(err, RunRefusal::Pane(want.clone()));
        assert_eq!(err.to_string(), want);
    }

    #[test]
    fn start_run_vets_before_anything_opens() {
        let (updates, rec) = checked();
        let pane = FakePane::with_shell(Some("cmd.exe"));
        let seen = Mutex::new(Vec::new());
        let err = updates
            .start_run(&pane, CliKind::Codex, true, &UPDATE_PANE_SHELLS, &|c| {
                lock(&seen).push(c.display());
                Err("npm runs a program found on PATH".into())
            })
            .unwrap_err();
        assert_eq!(
            err,
            RunRefusal::Refused("npm runs a program found on PATH".into())
        );
        assert_eq!(
            *lock(&seen),
            vec!["npm install -g @openai/codex@latest".to_string()]
        );
        assert!(pane.calls().is_empty(), "nothing opened or typed");
        assert_eq!(updates.snapshot().running, None);
        assert_eq!(updates.run_gen(), 2, "begun, then closed");
        assert_eq!(
            rec.named(STATUS_EVENT).last().unwrap()["running"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn a_run_refusal_displays_todays_text() {
        assert_eq!(
            RunRefusal::NoCommand(CliKind::Claude).to_string(),
            "Keitora can't update Claude here; run the suggested command in your own terminal"
        );
        assert_eq!(
            RunRefusal::NoCommand(CliKind::Codex).to_string(),
            "Keitora can't update Codex here; run the suggested command in your own terminal"
        );
        assert_eq!(
            RunRefusal::NoCommand(CliKind::Antigravity).to_string(),
            "Keitora can't update Antigravity here; run the suggested command in your own \
             terminal"
        );
        assert_eq!(
            RunRefusal::NoHome.to_string(),
            "could not resolve the home directory"
        );
        assert_eq!(RunRefusal::Refused("no".into()).to_string(), "no");
        assert_eq!(RunRefusal::Pane("gone".into()).to_string(), "gone");
        // begin_run refuses with that text when there is no home to run in.
        let updates = AgentUpdates::new(Box::new(prober()), Arc::new(Recorder::default()), None);
        updates.check(true);
        assert_eq!(
            updates.begin_run(CliKind::Codex).unwrap_err(),
            RunRefusal::NoHome
        );
    }

    #[test]
    fn watch_pane_reads_history_at_watch_lines() {
        let (updates, _rec) = checked();
        let pane = FakePane::default();
        *lock(&pane.history) = Box::new(|| Some("__KEITORA_AGENT_UPDATE_DONE:0\n".to_string()));
        let ticket = start(&updates, &pane, CliKind::Codex, false).unwrap();
        let end = updates.watch_pane(&ticket, &pane);
        assert!(matches!(end, WatchEnd::Done(_)), "{end:?}");
        assert_eq!(
            pane.calls().last(),
            Some(&fakes::Call::History(WATCH_LINES))
        );
        assert_eq!(updates.snapshot().running, None);
    }

    #[test]
    fn stop_with_emits_first_then_kills_each_and_survives_a_failed_kill() {
        let (updates, rec) = checked();
        let keys = vec![
            key("proj", "alpha"),
            key("proj", "bravo"),
            key("other-proj", "main"),
        ];
        let killed = Mutex::new(Vec::new());
        let stopped = updates.stop_with(CliKind::Codex, &keys, |k| {
            assert_eq!(rec.named(STOP_EVENT).len(), 1, "emitted before any kill");
            lock(&killed).push(k.clone());
            if k.worktree == "alpha" {
                Err("no live session".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(*lock(&killed), keys, "every key, after a failed one too");
        assert_eq!(
            stopped,
            keys.iter().map(UpdateSession::from).collect::<Vec<_>>()
        );
        assert_eq!(
            rec.named(STOP_EVENT)[0]["keys"].as_array().unwrap().len(),
            3
        );
        assert_eq!(updates.snapshot().stopped.len(), 3);
    }

    #[test]
    fn a_cmd_pane_is_refused_when_cmd_is_not_allowed() {
        let (updates, _rec) = checked();
        let pane = FakePane::with_shell(Some("C:\\Windows\\System32\\cmd.exe"));
        let err = start(&updates, &pane, CliKind::Codex, true).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "the update pane runs C:\\Windows\\System32\\cmd.exe, which Keitora can't run \
                 the update in;{}run the suggested command in your own terminal",
                " ".repeat(22)
            )
        );
        assert!(pane.typed().is_empty());
        assert!(killed_at(&pane, 1));
    }

    #[test]
    fn a_cmd_pane_is_accepted_when_allowed() {
        let (updates, _rec) = checked();
        let pane = FakePane::with_shell(Some("cmd.exe"));
        updates
            .start_run(
                &pane,
                CliKind::Codex,
                true,
                &UPDATE_PANE_SHELLS,
                &|_| Ok(()),
            )
            .unwrap();
        assert_eq!(
            pane.typed(),
            vec![(
                1,
                "npm install -g @openai/codex@latest & call echo \
                 __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%"
                    .to_string()
            )]
        );
        // A shell the host app writes for is refused where only cmd is allowed.
        let (updates, _rec) = checked();
        let pane = FakePane::with_shell(Some("pwsh.exe"));
        let err = updates
            .start_run(
                &pane,
                CliKind::Codex,
                true,
                &UPDATE_PANE_SHELLS,
                &|_| Ok(()),
            )
            .unwrap_err();
        assert!(err.to_string().contains("pwsh.exe"), "{err}");
        assert!(pane.typed().is_empty());
    }

    #[test]
    fn a_unix_pane_takes_posix_shells_and_fish_only() {
        let family = |shell: &str| {
            let pane = FakePane::with_shell(Some(shell));
            pane_shell_family(&pane, false, &UPDATE_PANE_SHELLS_UNIX)
        };
        assert_eq!(family("/bin/zsh"), Ok(ShellFamily::Posix));
        assert_eq!(family("bash"), Ok(ShellFamily::Posix));
        assert_eq!(family("/opt/homebrew/bin/fish"), Ok(ShellFamily::Fish));
        for shell in ["pwsh", "cmd", "cmd.exe", "nu"] {
            let err = family(shell).unwrap_err();
            assert!(err.contains(&format!("runs {shell}, which")), "{err}");
        }
    }

    #[test]
    fn an_unreadable_shell_falls_back_to_the_first_allowed() {
        for shell in [Ok(None), Err("unreadable".to_string())] {
            let (updates, _rec) = checked();
            let pane = FakePane::default();
            *lock(&pane.shell) = shell.clone();
            updates
                .start_run(
                    &pane,
                    CliKind::Codex,
                    true,
                    &UPDATE_PANE_SHELLS,
                    &|_| Ok(()),
                )
                .unwrap();
            let lines = pane.typed();
            assert_eq!(lines.len(), 1, "{shell:?}");
            assert!(
                lines[0]
                    .1
                    .ends_with("& call echo __KEITORA_AGENT_UPDATE_DONE:%^ERRORLEVEL%"),
                "{shell:?}: {:?}",
                lines[0].1
            );
        }
        // No family allowed at all: nothing is typed.
        let (updates, _rec) = checked();
        let pane = FakePane::default();
        let err = updates
            .start_run(&pane, CliKind::Codex, true, &[], &|_| Ok(()))
            .unwrap_err();
        assert!(matches!(err, RunRefusal::Pane(_)), "{err:?}");
        assert!(pane.typed().is_empty());
    }
}
