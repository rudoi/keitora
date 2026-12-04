//! The Demo's Updates Surface: the app updater, simulated.

use futures::future::FutureExt;
use keitora_surfaces::updates::{UpdatePhase, UpdateSnapshot, UpdateStatus};
use keitora_surfaces::{BackendError, BackendFuture};

use crate::mock::{Action, Demo, State, DOWNLOAD_STEP, DOWNLOAD_STEPS};
use keitora_surfaces::{UpdateEventReceiver, Updates};

impl Updates for Demo {
    fn subscribe_updates(&self) -> UpdateEventReceiver {
        self.inner.update_subscribers.subscribe()
    }

    fn update_status(&self) -> BackendFuture<UpdateSnapshot> {
        self.read(State::update_snapshot)
    }

    fn update_check(&self) -> BackendFuture<UpdateStatus> {
        self.act(Action::UpdateCheck, |st| {
            st.emit_status(true);
            Ok(st.update_status.clone())
        })
    }

    fn update_download(&self) -> BackendFuture<()> {
        let gate = self.gate(Action::UpdateDownload);
        let inner = self.inner.clone();
        async move {
            gate.await?;
            if !inner.mutate(State::download_start)? {
                return Ok(());
            }
            // The steps advance on the mock's timer exactly while someone awaits this.
            for k in 1..=DOWNLOAD_STEPS {
                inner.timer.after(DOWNLOAD_STEP).await;
                if inner.lock().update_phase != UpdatePhase::Downloading {
                    return Err(BackendError::Invalid("The download was cancelled.".into()));
                }
                inner.mutate(|st| st.download_step(k));
            }
            inner.mutate(State::download_done);
            Ok(())
        }
        .boxed()
    }

    fn update_apply(&self) -> BackendFuture<()> {
        self.act(Action::UpdateApply, State::apply_update)
    }

    fn update_cancel(&self) {
        self.inner.mutate(|st| {
            if st.update_phase == UpdatePhase::Downloading {
                st.update_phase = UpdatePhase::Idle;
                st.update_progress = None;
                st.emit_progress();
            }
        });
    }

    fn update_abort(&self) {
        self.inner.mutate(|st| {
            if st.update_phase == UpdatePhase::Applying {
                st.update_phase = UpdatePhase::Ready;
                st.emit_progress();
            }
        });
    }
}
