//! 后台任务：定时落库输入增量、定时扫描用量、刷新 WSL 发行版列表。

use super::UsageStatsService;
use crate::utils::{error::AppError, AppResult};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::time::{sleep, Duration};
use tracing::{debug, error, warn};

const USAGE_SCAN_INTERVAL_SECS: u64 = 300;
const WSL_DISCOVERY_REFRESH_TICKS: u32 = 10;

impl UsageStatsService {
    pub fn start_background_tasks(self: &Arc<Self>) {
        if self
            .background_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let handle = match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle,
            Err(error) => {
                self.background_started.store(false, Ordering::SeqCst);
                warn!(err = %error, "Usage stats background tasks require a Tokio runtime");
                return;
            }
        };

        let flush_service = self.clone();
        handle.spawn(async move {
            loop {
                sleep(Duration::from_secs(30)).await;
                flush_service.clone().flush_cycle().await;
            }
        });

        let scan_service = self.clone();
        handle.spawn(async move {
            // 启动首扫只扫本机：不做 WSL discovery，保证"单纯启动 app 不唤醒 WSL"
            // （issue #37：\\wsl$ 访问与 wsl.exe 调用会拉起/保活 Vmmem VM）。
            scan_service
                .clone()
                .refresh_usage_stats_from_cache_logged()
                .await;
            let mut tick = 0u32;
            loop {
                sleep(Duration::from_secs(USAGE_SCAN_INTERVAL_SECS)).await;
                tick = tick.wrapping_add(1);
                // 缓存为空且 WSL 已在跑时提前 discovery，WSL 用户最多等一个
                // 扫描周期统计就能跟上，不必等满 10 tick。
                let cache_empty = scan_service
                    .wsl_distros
                    .lock()
                    .map(|guard| guard.is_empty())
                    .unwrap_or(false);
                if tick.is_multiple_of(WSL_DISCOVERY_REFRESH_TICKS) || cache_empty {
                    scan_service.refresh_wsl_distros().await;
                }
                scan_service
                    .clone()
                    .refresh_usage_stats_from_cache_logged()
                    .await;
            }
        });
    }

    /// 后台 flush 的一个周期：门关着（data.db 只读）时跳过，增量留在内存里。
    pub(super) async fn flush_cycle(self: Arc<Self>) {
        if !self.background_write_gate.allows_writes() {
            debug!("Usage input flush skipped: database writes are paused");
            return;
        }
        match tokio::task::spawn_blocking(move || self.flush_pending()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => error!(err = %error, "Failed to flush usage input stats"),
            Err(error) => error!(err = %error, "Usage input flush task failed"),
        }
    }

    /// 后台写库的许可（docs/123 S2b）：flush 和扫描每次写库前取一个，取不到（返回 `None`）
    /// 就跳过这次写——flush 把增量留在内存里，扫描就此停下。桌面不调用，恒放行。
    pub fn set_background_write_gate(
        &self,
        gate: impl Fn() -> Option<crate::services::BackgroundWritePermit> + Send + Sync + 'static,
    ) {
        self.background_write_gate.set(gate);
    }

    pub async fn refresh_usage_stats(self: Arc<Self>) -> AppResult<()> {
        self.refresh_wsl_distros().await;
        tokio::task::spawn_blocking(move || self.refresh_usage_stats_from_cache())
            .await
            .map_err(|e| AppError::from(e.to_string()))?
    }

    pub(super) fn refresh_usage_stats_from_cache(&self) -> AppResult<()> {
        if self
            .scan_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }

        struct ScanGuard<'a>(&'a AtomicBool);
        impl Drop for ScanGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ScanGuard(&self.scan_running);

        if !self.ensure_scan_algo_version() {
            // 算法版本要重置但写库被暂停：按旧的 scan_state 扫会跳过本该重算的文件，整轮停下。
            debug!("Usage scan stopped: algo-version reset deferred, database writes are paused");
            return Ok(());
        }
        self.scan_all_usage_files().map_err(AppError::from)
    }

    pub(super) async fn refresh_usage_stats_from_cache_logged(self: Arc<Self>) {
        if !self.background_write_gate.allows_writes() {
            debug!("Usage stats background scan skipped: database writes are paused");
            return;
        }
        // A spawned async task still occupies a Tokio worker until it yields.
        // Directory walks, transcript parsing and SQLite belong on the blocking pool.
        match tokio::task::spawn_blocking(move || self.refresh_usage_stats_from_cache()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warn!(err = %error, "Usage stats refresh failed"),
            Err(error) => warn!(err = %error, "Usage stats scan task failed"),
        }
    }

    async fn refresh_wsl_distros(&self) {
        #[cfg(target_os = "windows")]
        {
            // 门控：设置禁用或 WSL VM 没在跑时不执行 wsl.exe（--list --verbose 会拉起
            // wslservice），并清空缓存防止 stale Running 条目触发 \\wsl$ 扫描。
            if !self.wsl_scan_allowed() {
                if let Ok(mut guard) = self.wsl_distros.lock() {
                    guard.clear();
                }
                return;
            }
            match crate::services::wsl_discovery_service::discover(&[]).await {
                Ok(distros) => match self.wsl_distros.lock() {
                    Ok(mut guard) => {
                        *guard = distros;
                    }
                    Err(_) => warn!("Usage stats WSL distro cache lock poisoned"),
                },
                Err(error) => warn!(err = %error, "Failed to discover WSL distros for usage stats"),
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            if let Ok(mut guard) = self.wsl_distros.lock() {
                guard.clear();
            }
        }
    }
}
