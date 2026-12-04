//! A run on a home: the real backend's sessions run on the home's own server
//! ([`keitora_live::LiveHost`]), and the panes attach to them.
//!
//! The focus shell gets the backend's [`PaneSource`] (over the server's owned-pane port and
//! the backend's sessions), plus a [`HomeRun`] that hears an unexpected exit. When the app
//! goes, a server that outlives it (the default) keeps running with its panes, for the next
//! start to take back; one that ends with the app is stopped (its Job is kill-on-close
//! anyway).
//!
//! A demo run, a screenshot and a home with no lane yet get no server.

use std::sync::Arc;
use std::time::Duration;

use keitora_core::run::ServerLife;
use keitora_live::host::StopOutcome;
use keitora_live::LiveHost;
use keitora_surfaces::PaneSource;
use serde_json::json;

use super::isolated::{Exited, ServerHandle, ServerReport, ServerRun};
use super::Terminals;

/// How long the app's end waits on the server's stop before it lets it finish on its own
/// thread (the kill-on-close Job ends the server with the app at the latest).
pub const TEARDOWN_WAIT: Duration = Duration::from_millis(200);

/// The panes `source` attaches over `host`'s server, and the run that stops the server
/// with the app.
pub fn terminals(host: &LiveHost, source: Arc<PaneSource>) -> Terminals {
    Terminals::Served {
        source,
        run: ServerHandle::new(Box::new(HomeRun(host.clone()))),
    }
}

/// The home's server as the focus shell holds it: an exit it didn't ask for fails the
/// stage, and the app's end stops the server.
pub struct HomeRun(pub LiveHost);

impl ServerRun for HomeRun {
    fn label(&self) -> &'static str {
        "home terminal server"
    }

    #[cfg(any(test, feature = "perf"))]
    fn start_json(&self) -> serde_json::Value {
        json!({ "server": "home keitora-herdr", "home": self.0.server().home().home() })
    }

    fn check(&self) -> Result<(), String> {
        match self.0.gone() {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    fn exited(&self) -> Exited {
        self.0.exits()
    }

    /// A server that outlives the app is left running. Otherwise the stop runs on its own
    /// thread: the app's end (on the UI thread) waits for it at most [`TEARDOWN_WAIT`],
    /// never the seconds a `server stop` may take.
    fn teardown(self: Box<Self>) -> ServerReport {
        match self.0.server().home().life() {
            ServerLife::Detached => kept(),
            ServerLife::KillOnClose => report(self.0.stop_within(TEARDOWN_WAIT)),
        }
    }
}

/// The report of a server left running for the next start.
fn kept() -> ServerReport {
    ServerReport {
        clean: true,
        summary: "the home's terminal server keeps running for the next start".into(),
        json: json!({ "server": "home keitora-herdr", "stopped": false, "kept": true }),
    }
}

/// A bounded stop's outcome, as the run's report.
fn report(outcome: StopOutcome) -> ServerReport {
    match outcome {
        StopOutcome::Stopped => ServerReport {
            clean: true,
            summary: "the home's terminal server stopped".into(),
            json: json!({ "server": "home keitora-herdr", "stopped": true }),
        },
        StopOutcome::Failed(e) => ServerReport {
            clean: false,
            summary: format!("the home's terminal server: {e}"),
            json: json!({ "server": "home keitora-herdr", "stopped": false, "error": e }),
        },
        StopOutcome::Stopping => ServerReport {
            clean: true,
            summary: "the home's terminal server is stopping on its own thread".into(),
            json: json!({ "server": "home keitora-herdr", "stopped": "in progress" }),
        },
        StopOutcome::NoThread(e) => ServerReport {
            clean: false,
            summary: format!("the home's terminal server: no thread to stop it: {e}"),
            json: json!({ "server": "home keitora-herdr", "stopped": false, "error": e }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_left_running_for_the_next_start_is_a_clean_end() {
        let r = kept();
        assert!(r.clean, "{}", r.summary);
        assert_eq!(r.json["kept"], json!(true));
        assert_eq!(r.json["stopped"], json!(false));
    }

    #[test]
    fn a_stop_still_running_is_clean_and_a_failed_one_is_not() {
        let stopped = report(StopOutcome::Stopped);
        assert!(stopped.clean, "{}", stopped.summary);
        assert_eq!(stopped.json["stopped"], json!(true));
        let stopping = report(StopOutcome::Stopping);
        assert!(stopping.clean, "{}", stopping.summary);
        assert_eq!(stopping.json["stopped"], json!("in progress"));
        for bad in [
            StopOutcome::Failed("no".into()),
            StopOutcome::NoThread("no".into()),
        ] {
            let r = report(bad);
            assert!(!r.clean, "{}", r.summary);
            assert_eq!(r.json["stopped"], json!(false));
            assert_eq!(r.json["error"], json!("no"));
        }
    }
}
