//! 监控 workspace.json 变化并通知前端。

use super::WorkspaceService;
use crate::constants::events as EV;
use crate::events::EventEmitter;
use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tracing::{error, info, warn};

impl WorkspaceService {
    /// 启动文件系统监控，检测 workspace.json 变化后通知前端刷新
    ///
    /// 使用 dirty flag + debounce 线程模式：notify 回调仅设标记，
    /// 独立线程每 500ms 检查标记并 emit，避免在 notify 内部线程直接调用 IPC。
    pub fn start_watcher(&self, emitter: Arc<dyn EventEmitter>) {
        let dirty = Arc::new(AtomicBool::new(false));
        let dirty_clone = dirty.clone();

        // Watcher 回调：仅设标记，不直接 emit
        let watcher = RecommendedWatcher::new(
            move |res: Result<notify::Event, notify::Error>| {
                if let Ok(event) = res {
                    if event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == Some(std::ffi::OsStr::new("workspace.json")))
                    {
                        dirty_clone.store(true, Ordering::Relaxed);
                    }
                }
            },
            Config::default(),
        );

        match watcher {
            Ok(mut w) => {
                if let Err(e) = w.watch(&self.base_dir, RecursiveMode::Recursive) {
                    error!(
                        "[workspace-watcher] Failed to watch {}: {}",
                        self.base_dir.display(),
                        e
                    );
                    return;
                }
                info!("[workspace-watcher] Watching {}", self.base_dir.display());
                let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(w);
            }
            Err(e) => {
                error!("[workspace-watcher] Failed to create watcher: {}", e);
                return;
            }
        }

        // Debounce 线程：每 500ms 检查标记，在此线程中 emit
        let dirty_poll = dirty.clone();
        let stop_flag = self.watcher_stop.clone();
        stop_flag.store(false, Ordering::Relaxed); // 重置，支持 restart
        if let Err(error) = std::thread::Builder::new()
            .name("ccpanes-workspace-watcher".to_string())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(500));
                    if dirty_poll.swap(false, Ordering::Relaxed) {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _ = emitter.emit(EV::WORKSPACES_CHANGED, serde_json::Value::Null);
                        }));
                    }
                }
                info!("[workspace-watcher] Debounce thread stopped");
            })
        {
            self.watcher_stop.store(true, Ordering::Relaxed);
            let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
            guard.take();
            warn!("[workspace-watcher] Failed to start debounce thread; watcher disabled: {error}");
        }
    }

    /// 停止文件系统监控
    pub fn stop_watcher(&self) {
        self.watcher_stop.store(true, Ordering::Relaxed);
        let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
        if guard.take().is_some() {
            info!("[workspace-watcher] Stopped");
        }
    }
}
