//! 会话级资源策略的上报 / 观测类型。
//!
//! [`SessionResourcePolicy`] / [`PolicyOutcome`] 与 CPU 权重刻度随 PTY 层迁到 `cc-pty`
//! （PTY 在 spawn 时直接消费它们），这里 re-export，保持 `crate::models::resource_policy::*`
//! 的既有调用点不变。设计要点见 `cc_pty::resource_policy` 的模块注释。

use serde::{Deserialize, Serialize};

#[cfg(test)]
use cc_pty::resource_policy::CGROUP_WEIGHT_SCALE;
pub use cc_pty::resource_policy::{
    PolicyOutcome, SessionResourcePolicy, CPU_WEIGHT_MAX, CPU_WEIGHT_MIN, CPU_WEIGHT_NEUTRAL,
};

/// [`PolicyOutcome`] 的扁平种类（前端三态显示用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PolicyOutcomeKind {
    Applied,
    Degraded,
    Unsupported,
}

/// 策略下发结果 + 当前生效的策略，随 `SessionStatusInfo.resource_policy` 上报前端。
///
/// 与 [`PolicyOutcome`] 的区别：`Unsupported` 也能带原因（"daemon too old" /
/// "session not found"），popover 要把"不支持"和"失败"区分着显示。
/// 所有字段 `#[serde(default)]`：0.12.21 的 daemon 状态 payload 里没有这一节。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourcePolicyStatus {
    pub outcome: PolicyOutcomeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub lower_priority: bool,
    #[serde(default)]
    pub eco_qos: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_weight: Option<u8>,
    /// W6：Linux 侧 `ccpanes-<session8>.scope` 确实建起来了（WSL 配额 Applied）。
    /// 资源管理器 / 采样器据此决定要不要起 `wsl.exe` 读 cgroup——没有 scope 就没有读数，
    /// 不该为此唤醒 VM。非 WSL / 配额关 / 降级为 `nice` 都是 false。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wsl_scope: bool,
}

impl ResourcePolicyStatus {
    pub fn from_outcome(outcome: &PolicyOutcome, policy: &SessionResourcePolicy) -> Self {
        let (kind, reason) = match outcome {
            PolicyOutcome::Applied => (PolicyOutcomeKind::Applied, None),
            PolicyOutcome::Degraded { reason } => {
                (PolicyOutcomeKind::Degraded, Some(reason.clone()))
            }
            PolicyOutcome::Unsupported => (PolicyOutcomeKind::Unsupported, None),
        };
        Self {
            outcome: kind,
            reason,
            lower_priority: policy.lower_priority,
            eco_qos: policy.eco_qos,
            cpu_weight: policy.effective_cpu_weight(),
            wsl_scope: false,
        }
    }

    /// 平台 / 后端 / 版本不支持，带可展示原因。
    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self {
            outcome: PolicyOutcomeKind::Unsupported,
            reason: Some(reason.into()),
            lower_priority: false,
            eco_qos: false,
            cpu_weight: None,
            wsl_scope: false,
        }
    }

    pub fn degraded(reason: impl Into<String>, policy: &SessionResourcePolicy) -> Self {
        Self::from_outcome(&PolicyOutcome::degraded(reason), policy)
    }
}

/// Job 内存通知限越线事件（0.12.22 W5），随 `SessionStatusInfo.job_memory_warning` 上报。
///
/// 只是**观测**：build 不会失败，窗格照常跑；UI 打 `job-memory` 琥珀徽标并在资源管理器
/// 行下写"已用 X（阈值 Y）"。树内存回落到阈值 80% 以下时由上层清除并重新武装水位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobMemoryWarning {
    /// 越线时内核报告的 Job 已提交内存（字节）。
    pub bytes: u64,
    /// 当时设定的通知水位（字节）。
    pub limit_bytes: u64,
    /// 毫秒 epoch。
    pub at: u64,
}

impl JobMemoryWarning {
    /// 树内存低于水位的 80% 即视为回落（滞回，避免在阈值附近抖动）。
    pub fn recovered_by(&self, tree_memory_bytes: u64) -> bool {
        tree_memory_bytes < self.limit_bytes / 5 * 4
    }
}

#[cfg(test)]
#[path = "resource_policy_tests.rs"]
mod tests;
