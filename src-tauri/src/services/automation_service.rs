//! Desktop-only ACP launch preparation and scheduler composition.
use cc_panes_core::events::EventEmitter;
use cc_panes_core::services::automation_service::AutomationService;
use cc_panes_core::services::{
    automation_engine::{AcpAutomationEngine, PrepareDsh},
    AcpChatService, AcpLaunchSpec, SettingsService,
};
use cc_panes_core::utils::{AppPaths, AppResult};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

struct DesktopDsh(AppHandle);

impl PrepareDsh for DesktopDsh {
    fn prepare<'a>(&'a self, spec: &'a mut AcpLaunchSpec) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(crate::commands::prepare_dsh_launch(&self.0, spec))
    }
}

pub(crate) fn install(app: &AppHandle) {
    let paths = app.state::<Arc<AppPaths>>().inner().clone();
    let events: Arc<dyn EventEmitter> = Arc::new(crate::emitter::TauriEmitter::new(app.clone()));
    let engine = AcpAutomationEngine {
        paths: paths.clone(),
        acp: app.state::<Arc<AcpChatService>>().inner().clone(),
        events: events.clone(),
        dsh: Some(Arc::new(DesktopDsh(app.clone()))),
    };
    let mut service = AutomationService::new(
        paths.data_dir().join("automations"),
        tauri::async_runtime::handle().inner().clone(),
        Arc::new(engine),
        events,
        || Ok(Box::new(())),
    );
    if !app
        .state::<Arc<SettingsService>>()
        .get_settings()
        .orchestrator
        .desktop_is_host()
    {
        service = service.follow_host(paths.data_dir().to_owned());
    }
    let service = Arc::new(service);
    app.manage(service.clone());
    service.start_scheduler();
}
