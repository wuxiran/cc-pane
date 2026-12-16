//! 启动打点。

use tracing::info;

/// 早期启动打点收集（log 插件尚未初始化，先存到 Vec，setup 后 replay 到 info!）
pub(crate) struct BootLog {
    t0: std::time::Instant,
    marks: Vec<(u128, String)>,
}

impl BootLog {
    pub(crate) fn start() -> Self {
        Self {
            t0: std::time::Instant::now(),
            marks: Vec::new(),
        }
    }

    /// log 插件就绪前的打点：打到 stderr，并留待 [`Self::replay`] 写进日志文件。
    pub(crate) fn mark(&mut self, msg: impl std::fmt::Display) {
        let ms = self.elapsed_ms();
        let msg = msg.to_string();
        eprintln!("[boot] +{}ms: {}", ms, msg);
        self.marks.push((ms, msg));
    }

    pub(super) fn elapsed_ms(&self) -> u128 {
        self.t0.elapsed().as_millis()
    }

    /// Replay 早期启动打点到日志文件（此时 tauri-plugin-log 已初始化）
    pub(super) fn replay(&self) {
        info!("[boot] === CC-Panes starting ===");
        for (ms, msg) in &self.marks {
            info!("[boot] +{}ms: {}", ms, msg);
        }
    }
}
