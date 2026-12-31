//! 标签定时任务的调度循环（docs/127）。只在桌面进程跑：投递要前端找到标签。
//! 裁决与记账都在 core 的 `TabScheduleService::tick`。
use cc_panes_core::services::TabScheduleService;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

const TICK_INTERVAL: Duration = Duration::from_secs(10);
/// 启动后先等界面挂好监听、标签恢复会话，免得补跑的触发没人接。
const STARTUP_DELAY: Duration = Duration::from_secs(30);

pub(crate) fn start(service: Arc<TabScheduleService>) {
    let service = Arc::downgrade(&service);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        let mut timer = tokio::time::interval(TICK_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            let Some(service) = service.upgrade() else {
                return;
            };
            match tokio::task::spawn_blocking(move || service.tick()).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => warn!(%error, "[tab-schedule] tick failed"),
                Err(error) => warn!(%error, "[tab-schedule] tick panicked"),
            }
        }
    });
}
