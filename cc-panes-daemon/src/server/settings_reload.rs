//! 建会话前重读 config.toml：限频闸与强制重读。

use super::*;

/// create_session 前重读 config.toml 的最小间隔：app 保存设置后新会话应立即拿到
/// 新值，但批量恢复 30 个会话时不能把同一份文件读 30 遍。
pub(super) const SETTINGS_RELOAD_MIN_INTERVAL: Duration = Duration::from_secs(2);

/// 限频判定（纯函数便于测试）：从未重读过或距上次 ≥ 间隔才允许。
pub(super) fn settings_reload_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= SETTINGS_RELOAD_MIN_INTERVAL)
}

impl DaemonConfig {
    /// 注册设置服务，使 create_session 前能限频重读 config.toml（见 `reload_settings_if_due`）。
    pub fn set_settings_service(&self, settings: Arc<SettingsService>) {
        self.inner.settings_reload.lock().service = Some(settings);
    }

    /// 建会话前重读设置：文件没变时 ≤ 每 2 s 一次（批量恢复不狂读文件）；文件变了立刻重读
    /// ——隐私开关（如脱敏网关）刚打开就建会话，不能拿旧值决定直连（docs/117）。
    /// 读/解析失败只记日志并沿用内存旧值：半写瞬态不该让建会话失败，也绝不回落默认值
    /// （`reload_from_disk` 已保证）。返回是否真的发起了一次重读（测试用）。
    pub(crate) fn reload_settings_if_due(&self) -> bool {
        let now = Instant::now();
        let service = {
            let mut gate = self.inner.settings_reload.lock();
            let Some(service) = gate.service.clone() else {
                return false;
            };
            let stamp = config_stamp(service.config_path());
            let changed = stamp.is_some() && stamp != gate.last_stamp;
            if !changed && !settings_reload_due(gate.last_reload_at, now) {
                return false;
            }
            gate.last_reload_at = Some(now);
            gate.last_stamp = stamp;
            service
        };
        if service.config_path().exists() {
            if let Err(error) = service.reload_from_disk() {
                tracing::warn!(
                    error = %error,
                    "create_session: settings reload failed; keeping in-memory settings"
                );
            }
        }
        true
    }

    /// 立刻重读设置（不受 2 s 限频），返回重读后的设置服务。脱敏网关启动预检用：
    /// app 刚打开开关就建会话时，daemon 不能拿 2 s 前的旧值决定「直连还是走网关」。
    pub(crate) fn force_reload_settings(&self) -> Option<Arc<SettingsService>> {
        let service = {
            let mut gate = self.inner.settings_reload.lock();
            let service = gate.service.clone()?;
            gate.last_reload_at = Some(Instant::now());
            gate.last_stamp = config_stamp(service.config_path());
            service
        };
        if service.config_path().exists() {
            if let Err(error) = service.reload_from_disk() {
                tracing::warn!(error = %error, "redact gateway prepare: settings reload failed");
            }
        }
        Some(service)
    }
}

#[derive(Default)]
pub(super) struct SettingsReloadGate {
    service: Option<Arc<SettingsService>>,
    last_reload_at: Option<Instant>,
    /// 上次重读时 config.toml 的 (mtime, 长度)。文件变了就不受 2 s 限频约束。
    last_stamp: Option<(SystemTime, u64)>,
}

/// config.toml 的变更戳；读不到元数据时 `None`（按「没变」处理，交给时间窗）。
fn config_stamp(path: &FsPath) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}
