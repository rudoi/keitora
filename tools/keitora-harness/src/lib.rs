//! Keitora's harness: what tests and perf runs need beside the shipping app. The
//! `keitora-harness` binary (`main.rs`) runs the app's demo, screenshot, perf and smoke runs
//! over the `keitora-app` library; this library is what it and the tests share.
//!
//! - [`isolated`]: the perf fork, a private keitora-herdr server under a temp home of its
//!   own, behind every guard of the isolated-server protocol, and the patched session a
//!   harness run's `--terminals isolated-patched` runs on.
//! - [`perf`]: the measurement core ([`keitora_probe`]: the key injector, the typing
//!   state machine and the scrubbed results writer), re-exported.

pub mod isolated;
/// The measurement core, re-exported from [`keitora_probe`].
pub mod perf {
    pub use keitora_probe::{duration_ms, inject, round_ms, scrub, typing};
}

// Only the isolated-server tests use it, and they run on Windows only.
#[cfg(all(test, windows))]
mod fake_runner {
    //! A scripted herdr runner for the guard tests.

    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::Duration;

    use keitora_live::server::herdr::{HerdrError, RawOutput, Runner};

    /// Pops one response per call and records the argv.
    #[derive(Default)]
    pub struct FakeRunner {
        pub calls: Mutex<Vec<Vec<String>>>,
        pub responses: Mutex<VecDeque<Result<RawOutput, HerdrError>>>,
    }

    impl FakeRunner {
        pub fn push_json(&self, body: &str) {
            self.responses.lock().unwrap().push_back(Ok(RawOutput {
                success: true,
                code: Some(0),
                stdout: body.into(),
                stderr: String::new(),
            }));
        }
        pub fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl Runner for FakeRunner {
        fn run(&self, args: &[String], _deadline: Duration) -> Result<RawOutput, HerdrError> {
            self.calls.lock().unwrap().push(args.to_vec());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(HerdrError::Spawn("no scripted response".into())))
        }
    }
}
