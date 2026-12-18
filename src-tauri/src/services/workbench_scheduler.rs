//! 工作台卡片定时的调度循环（只在桌面进程跑：触发要前端开终端 / 发 prompt）。
//! 30 秒一跳，与 Automations 同频；裁决与记账都在 core 的 `WorkbenchService::tick_schedules`。
use cc_panes_core::services::WorkbenchService;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

const TICK_INTERVAL: Duration = Duration::from_secs(30);

pub(crate) fn start(service: Arc<WorkbenchService>) {
    let service = Arc::downgrade(&service);
    tauri::async_runtime::spawn(async move {
        let mut timer = tokio::time::interval(TICK_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // 第一跳等前端挂好监听再来，免得启动时补跑的触发没人接。
        timer.tick().await;
        loop {
            timer.tick().await;
            let Some(service) = service.upgrade() else {
                return;
            };
            match tokio::task::spawn_blocking(move || service.tick_schedules()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => warn!(%error, "[workbench] schedule tick failed"),
                Err(error) => warn!(%error, "[workbench] schedule tick panicked"),
            }
        }
    });
}
