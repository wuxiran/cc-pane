//! An opted-in host handles IM only while the desktop is absent. The same
//! channel allowlists and approval checks run in both processes.
use super::surface::{HostSeed, TermSurface};
use cc_panes_core::services::{
    bot_service::BotRuntime,
    im_bridge::{self, ImBridgeService},
    TurnNotifyRegistry,
};
use std::sync::Arc;

pub(super) struct OfflineIm(Vec<tokio::task::JoinHandle<()>>);
impl Drop for OfflineIm {
    fn drop(&mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

pub(super) fn start(
    surface: &TermSurface,
    seed: &HostSeed,
    gate: Arc<super::gate::InflightGate>,
) -> Option<OfflineIm> {
    if !seed.im_enabled {
        return None;
    }
    let control = seed.control.clone();
    let outbound = seed.settings.clone();
    let active: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        gate.is_open()
            && control.host_link().desktop_absent()
            && outbound
                .get_settings()
                .orchestrator
                .background
                .effective()
                .im
    });
    let state = surface.state();
    let bridge = Arc::new(ImBridgeService::new(
        seed.events.clone(),
        Arc::new(|| false),
        active.clone(),
        surface.handle(),
        seed.settings.clone(),
        state.task_binding_service.clone(),
    ));
    let mut tasks = vec![im_bridge::spawn_im_transition_consumer(
        bridge.clone(),
        Arc::new(TurnNotifyRegistry::default()),
        state.session_state_machine.subscribe_transitions(),
    )];
    let mut notices = seed.control.pty_notices.subscribe();
    let raw = bridge.clone();
    tasks.push(surface.handle().spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match notices.recv().await {
                Ok((sid, status)) => im_bridge::dispatch_pty_notice(&raw, &sid, status),
                Err(RecvError::Closed) => break,
                Err(RecvError::Lagged(count)) => tracing::warn!(count, "IM PTY notices lagged"),
            }
        }
    }));
    if let Some(mesh) = seed.bots.get().filter(|_| seed.bots_enabled) {
        let inbound = seed.settings.clone();
        let runtime = Arc::new(BotRuntime {
            runtime: seed.acp_runtime.clone(),
            events: Arc::new(cc_panes_core::events::NoopEmitter),
            prepare_dsh: None,
        });
        tasks.push(im_bridge::spawn_im_inbound(
            runtime,
            Arc::new(move || {
                active()
                    && inbound
                        .get_settings()
                        .orchestrator
                        .background
                        .effective()
                        .bots
            }),
            seed.settings.clone(),
            mesh.bots().clone(),
            seed.shared_acp(),
            seed.app_paths.data_dir().join("im-inbound"),
            bridge.inbound_status(),
        ));
    }
    Some(OfflineIm(tasks))
}
