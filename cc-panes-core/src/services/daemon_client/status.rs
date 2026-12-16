//! daemon 的 manifest 与状态响应类型。

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDaemonManifest {
    pub addr: String,
    pub token: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDaemonStatus {
    pub status: String,
    pub version: String,
    /// Hash captured by the daemon at startup. Missing on legacy daemons.
    #[serde(default)]
    pub binary_sha256: Option<String>,
    pub pid: u32,
    pub addr: String,
    pub started_at: u64,
    pub session_count: usize,
    /// 桌面控制 WS 客户端数。`None` = 旧 daemon 无此字段（消费方应 fail-closed）。
    #[serde(default)]
    pub desktop_client_count: Option<usize>,
    /// daemon 是否支持写权限租约。`None` = 旧 daemon 无此字段。
    /// 消费方必须把缺失当作**不支持**并禁用自动接管——评审 #11：claim 路由 404
    /// 只保证"调用不报错"，完全没有互斥，把它当已授权会让两个实例同时写同一 PTY。
    #[serde(default)]
    pub claims_supported: Option<bool>,
    /// daemon 侧保持唤醒状态。`None` = 旧 daemon 无此字段。
    #[serde(default)]
    pub keep_awake: Option<crate::services::keep_awake::KeepAwakeStatus>,
    /// daemon 能力（docs/123 §4.1），例如 `orchestrator_host_v1`。旧 daemon 无此字段 → 空。
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 编排宿主状态（docs/123 §3.7）。`None` = 不认识 route B 的旧 daemon。
    #[serde(default)]
    pub orchestrator: Option<DaemonOrchestratorStatus>,
}

/// daemon 能当编排宿主（route B S8）。
pub const DAEMON_CAPABILITY_ORCHESTRATOR_HOST: &str = "orchestrator_host_v1";

/// `/api/daemon/status` 的 `orchestrator` 字段（docs/123 §3.7）。所有字段都可缺省：
/// 新旧 daemon 之间只按「缺失即降级」读（CLAUDE.md:355）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonOrchestratorStatus {
    /// 以 `--orchestrator-host` 启动、没有被硬关：宿主 supervisor 在运行。
    #[serde(default)]
    pub enabled: bool,
    /// 最近一次判定时有资格申请（开关不是 `desktop`、follower 在窗口内可写）。
    #[serde(default)]
    pub eligible: bool,
    /// 此刻是编排宿主。
    #[serde(default)]
    pub host: bool,
    /// `disabled` / `standby` / `acquiring` / `binding` / `bindFailed` / `hosting` /
    /// `draining` / `stopped`。
    #[serde(default)]
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// 在途工作数；桌面换代守卫在它 > 0 时推迟（§3.7）。
    #[serde(default)]
    pub inflight_launches: u32,
}

impl DaemonOrchestratorStatus {
    pub fn disabled(reason: &str) -> Self {
        Self {
            phase: "disabled".to_string(),
            reason: Some(reason.to_string()),
            ..Self::default()
        }
    }
}
