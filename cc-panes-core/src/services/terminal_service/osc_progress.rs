//! OSC 进度徽标。

use super::*;

/// OSC 9;4 子状态（可序列化，跨界传给前端做徽章动画）。
///
/// 与 `osc_state_detect::ProgressState` 一一对应，但去掉了 `None`——「无进度」
/// 在 `SessionStatusInfo` 里用 `osc_progress: None` 表达，不占一个枚举值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OscProgressState {
    /// 进行中（progress 为百分比）
    Running,
    /// 暂停/等待
    Paused,
    /// 错误
    Error,
    /// 不确定进度（忙但无百分比）
    Indeterminate,
}

/// 前端活动徽章载荷（OSC 9;4 兜底通道）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OscProgressBadge {
    pub state: OscProgressState,
    /// 0-100 百分比；`Indeterminate`/`Paused`/`Error` 下可能无意义（CLI 可省略）。
    pub progress: u8,
}

/// Running/Indeterminate 停更后的 TTL：CLI 崩溃/被 kill 时不会发 `9;4;0` 清除，
/// 靠这个窗口让徽章自然消失，避免「卡死的进度条」。Paused/Error 是黏滞语义
/// （ConEmu 协议要求显式 `9;4;0` 清除），不做 TTL 衰减。
pub(super) const OSC_PROGRESS_TTL_SECS: u64 = 10;

/// 旁路存储条目：最近一次 OSC 9;4 信号 + 收到时刻（TTL 判定用）。
#[derive(Debug, Clone, Copy)]
pub(super) struct OscProgressEntry {
    pub(super) badge: OscProgressBadge,
    pub(super) seen_at: Instant,
}

impl OscProgressEntry {
    /// TTL 衰减：Running/Indeterminate 超窗返回 None（并应由调用方清条目）；
    /// Paused/Error 黏滞，恒返回 Some。
    pub(super) fn resolve(&self, now: Instant) -> Option<OscProgressBadge> {
        let sticky = matches!(
            self.badge.state,
            OscProgressState::Paused | OscProgressState::Error
        );
        if sticky {
            return Some(self.badge);
        }
        if now.saturating_duration_since(self.seen_at).as_secs() > OSC_PROGRESS_TTL_SECS {
            None
        } else {
            Some(self.badge)
        }
    }
}

/// 把检测器的 `ProgressState` 映射为可序列化徽章；`None` 子状态返回 `None`
/// （表示清除徽章，调用方据此移除旁路条目）。
pub(super) fn osc_badge_from_signal(
    state: osc_state_detect::ProgressState,
    progress: u8,
) -> Option<OscProgressBadge> {
    use osc_state_detect::ProgressState as P;
    let mapped = match state {
        P::None => return None,
        P::Running => OscProgressState::Running,
        P::Paused => OscProgressState::Paused,
        P::Error => OscProgressState::Error,
        P::Indeterminate => OscProgressState::Indeterminate,
    };
    Some(OscProgressBadge {
        state: mapped,
        progress,
    })
}

/// 从旁路存储解析当前徽章（含 TTL 衰减 + 过期条目清理）。
/// 自由函数：读线程/等待线程持 `Arc` clone，无法走 `&self` 方法。
pub(super) fn resolve_osc_progress(
    store: &parking_lot::RwLock<HashMap<String, OscProgressEntry>>,
    session_id: &str,
    now: Instant,
) -> Option<OscProgressBadge> {
    let mut map = store.write();
    let entry = map.get(session_id)?;
    match entry.resolve(now) {
        Some(badge) => Some(badge),
        None => {
            map.remove(session_id);
            None
        }
    }
}

/// OSC 9;4 进度信号落盘到旁路存储（F5 独立徽章通道）。
///
/// 只处理 `Progress` 变体，其余信号静默忽略。`9;4;0`（`ProgressState::None`）
/// 映射为 `None` → 移除条目（ConEmu 协议的显式清除）；其余状态写入/覆盖条目
/// 并刷新 `seen_at`（TTL 基准）。**绝不触碰状态机**（F5.1）。
pub(super) fn apply_osc_progress_signal(
    store: &parking_lot::RwLock<HashMap<String, OscProgressEntry>>,
    session_id: &str,
    signal: &osc_state_detect::OscSignal,
) {
    use osc_state_detect::OscSignal;
    let OscSignal::Progress { state, progress } = signal else {
        return;
    };
    match osc_badge_from_signal(*state, *progress) {
        Some(badge) => {
            store.write().insert(
                session_id.to_string(),
                OscProgressEntry {
                    badge,
                    seen_at: Instant::now(),
                },
            );
        }
        None => {
            store.write().remove(session_id);
        }
    }
}
