//! Tap the original PTY events, not the best-effort WS broadcast. The weak
//! registration cannot keep an old term, its runtime or its database alive.
use super::gate::InflightGate;
use cc_panes_core::services::TaskBindingService;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;
use tracing::warn;

pub(crate) struct ExitWriter {
    runtime: Handle,
    gate: Arc<InflightGate>,
    bindings: Arc<TaskBindingService>,
}

impl ExitWriter {
    pub(crate) fn new(
        runtime: Handle,
        gate: Arc<InflightGate>,
        bindings: Arc<TaskBindingService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            gate,
            bindings,
        })
    }

    pub(crate) fn record(&self, session_id: &str, exit_code: i32) {
        let Some(admission) = self.gate.enter() else {
            return;
        };
        let bindings = self.bindings.clone();
        let session = session_id.to_owned();
        self.runtime.spawn(async move {
            // A very short-lived child may exit before launch attaches its
            // session id. Retry lookup only, never repeat a committed change.
            let _admission = admission;
            for delay_ms in [0, 50, 200, 750, 2000] {
                if delay_ms != 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let service = bindings.clone();
                let id = session.clone();
                match tokio::task::spawn_blocking(move || {
                    service.record_terminal_exit(&id, exit_code)
                })
                .await
                {
                    Ok(Ok(Some(_))) => return,
                    Ok(Ok(None)) => continue,
                    Ok(Err(error)) => warn!(%session, %error, "could not record terminal exit"),
                    Err(error) => warn!(%session, %error, "terminal exit task failed"),
                }
                return;
            }
        });
    }
}
