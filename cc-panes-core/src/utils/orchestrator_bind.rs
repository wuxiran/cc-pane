//! 编排监听的绑定地址决策（docs/123 §3.2 第 3 条）。从 src-tauri
//! `orchestrator_service/lifecycle.rs` 原样搬来：daemon 当宿主时要用同一套规则
//! （route B S8），桌面经 re-export 继续用，行为不变。
//!
//! auto 模式：
//! - 无 WSL 使用信号 → 回环
//! - 有 WSL 信号且 WSL 为 mirrored 网络 → 回环（mirrored 下 WSL 访问 127.0.0.1 直达宿主，
//!   当前 WSL MCP URL 注入本就是 127.0.0.1，见 wsl_codex::resolve_reachable_wsl_windows_host）
//! - 有 WSL 信号且 NAT/未知网络 → 0.0.0.0（保持旧行为；NAT 下注入的 127.0.0.1 URL 本身不可达，
//!   属既有问题，此处宁开勿关）
//! - 信号读取失败 → 0.0.0.0（fail-open）

use crate::models::{Workspace, WorkspaceLaunchEnvironment};
use tracing::warn;

/// 监听绑定决策（供状态查询与 WSL 安全网提示）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorBindDecision {
    /// 实际绑定地址："127.0.0.1" 或 "0.0.0.0"
    pub host: String,
    /// 设置值："auto" | "loopback" | "all"
    pub mode: String,
    /// 决策原因（面向 UI 展示）
    pub reason: String,
    /// WSL 是否为 mirrored 网络（None = 未检测/无 .wslconfig）。
    /// mirrored 下 WSL 内 127.0.0.1 直达 Windows 服务，回环绑定不影响 WSL MCP。
    pub wsl_mirrored: Option<bool>,
}

/// 读取 %USERPROFILE%\.wslconfig 判断 WSL2 是否启用 mirrored 网络。
/// None = 文件不存在/不可读（按 NAT 保守处理）。
pub fn wsl_networking_mirrored() -> Option<bool> {
    let home = std::env::var("USERPROFILE").ok()?;
    let content = std::fs::read_to_string(std::path::Path::new(&home).join(".wslconfig")).ok()?;
    Some(parse_wsl_networking_mirrored(&content))
}

pub fn parse_wsl_networking_mirrored(config: &str) -> bool {
    config.lines().any(|line| {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') {
            return false;
        }
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case("networkingMode")
            && value.trim().eq_ignore_ascii_case("mirrored")
    })
}

/// 纯决策：mode + WSL 使用信号 + WSL 网络模式 → 绑定地址（信号仅 auto 模式提供）
pub fn decide_bind(
    mode: &str,
    wsl_signal: Option<Result<Option<String>, String>>,
    wsl_mirrored: Option<bool>,
) -> OrchestratorBindDecision {
    let mode = mode.to_string();
    match mode.as_str() {
        "loopback" => OrchestratorBindDecision {
            host: "127.0.0.1".to_string(),
            mode,
            reason: "settings: loopback".to_string(),
            wsl_mirrored,
        },
        "all" => OrchestratorBindDecision {
            host: "0.0.0.0".to_string(),
            mode,
            reason: "settings: all interfaces".to_string(),
            wsl_mirrored,
        },
        _ => match wsl_signal.unwrap_or(Ok(None)) {
            Ok(Some(signal)) if wsl_mirrored == Some(true) => OrchestratorBindDecision {
                host: "127.0.0.1".to_string(),
                mode,
                reason: format!(
                    "auto: WSL usage ({signal}) with mirrored networking; loopback reachable from WSL"
                ),
                wsl_mirrored,
            },
            Ok(Some(signal)) => OrchestratorBindDecision {
                host: "0.0.0.0".to_string(),
                mode,
                reason: format!("auto: WSL usage detected ({signal}), NAT/unknown networking"),
                wsl_mirrored,
            },
            Ok(None) => OrchestratorBindDecision {
                host: "127.0.0.1".to_string(),
                mode,
                reason: "auto: no WSL usage detected".to_string(),
                wsl_mirrored,
            },
            Err(error) => {
                warn!(
                    "[orchestrator] WSL usage detection failed ({error}); \
                     falling back to 0.0.0.0 to keep WSL MCP reachable"
                );
                OrchestratorBindDecision {
                    host: "0.0.0.0".to_string(),
                    mode,
                    reason: format!("auto: detection failed ({error}), fail-open"),
                    wsl_mirrored,
                }
            }
        },
    }
}

/// 回环地址（[`OrchestratorBindDecision::host`] 的取值之一）。
pub const LOOPBACK_HOST: &str = "127.0.0.1";
/// 全网卡地址（[`OrchestratorBindDecision::host`] 的取值之一）。
pub const ALL_INTERFACES_HOST: &str = "0.0.0.0";

/// 「允许远程调用方」（`orchestrator.allowRemoteCallers`）叠加到基础决策之后的结果。
#[derive(Debug, Clone)]
pub struct RemoteCallerExposure {
    /// 实际要用的绑定决策。
    pub decision: OrchestratorBindDecision,
    /// 端口**只因**本开关才对外开放：非回环来源只接受 `/mcp` 上的访客令牌。
    /// bindMode=all、auto 命中 WSL 等原本就绑 0.0.0.0 的情况为 false，保持旧行为。
    pub guest_only_remote: bool,
}

/// 纯函数：开关关 → 决策原样（与旧行为逐字相同）；开且原决策是回环 → 改绑 0.0.0.0，
/// 并要求非回环来源只能用访客令牌；开但原决策已是 0.0.0.0 → 决策原样、不加限制。
pub fn expose_for_remote_callers(
    base: OrchestratorBindDecision,
    allow_remote_callers: bool,
) -> RemoteCallerExposure {
    if !allow_remote_callers || base.host != LOOPBACK_HOST {
        return RemoteCallerExposure {
            decision: base,
            guest_only_remote: false,
        };
    }
    let reason = format!(
        "{}; allowRemoteCallers: all interfaces, remote peers limited to guest tokens on /mcp",
        base.reason
    );
    RemoteCallerExposure {
        decision: OrchestratorBindDecision {
            host: ALL_INTERFACES_HOST.to_string(),
            reason,
            ..base
        },
        guest_only_remote: true,
    }
}

/// WSL 使用信号的启动历史一半只看最近这么多次启动（桌面与 daemon 宿主同一条规则）。
pub const WSL_SIGNAL_RECENT_LAUNCHES: usize = 500;

/// 最近 [`WSL_SIGNAL_RECENT_LAUNCHES`] 次启动的 `runtime_kind`，新的在前（与
/// `LaunchHistoryRepository::list` 同序）。daemon 宿主经 follower 只读执行它。
pub const RECENT_LAUNCH_RUNTIME_KINDS_SQL: &str =
    "SELECT runtime_kind FROM launch_history ORDER BY launched_at DESC LIMIT ?1";

/// 启动历史一半的判定：最近的启动里有没有 WSL 运行时。调用方只传最近
/// [`WSL_SIGNAL_RECENT_LAUNCHES`] 条，这里再截一次，规则不随调用方漂移。
pub fn recent_launches_signal_wsl<'a>(runtime_kinds: impl IntoIterator<Item = &'a str>) -> bool {
    runtime_kinds
        .into_iter()
        .take(WSL_SIGNAL_RECENT_LAUNCHES)
        .any(|kind| kind == "wsl")
}

/// WSL 使用信号的工作空间一半：任一工作空间默认 WSL、配了 WSL、CLI 默认 WSL，或有项目带
/// WSL 远端路径，返回 `workspace '<名字>'`。
pub fn workspace_wsl_signal(workspaces: &[Workspace]) -> Option<String> {
    for workspace in workspaces {
        let cli_default_wsl = workspace
            .cli_environment_defaults
            .as_ref()
            .is_some_and(|defaults| {
                defaults.claude == Some(WorkspaceLaunchEnvironment::Wsl)
                    || defaults.codex == Some(WorkspaceLaunchEnvironment::Wsl)
            });
        if workspace.default_environment == WorkspaceLaunchEnvironment::Wsl
            || workspace.wsl.is_some()
            || cli_default_wsl
            || workspace
                .projects
                .iter()
                .any(|project| project.wsl_remote_path.is_some())
        {
            return Some(format!("workspace '{}'", workspace.name));
        }
    }
    None
}

#[cfg(test)]
#[path = "orchestrator_bind_tests.rs"]
mod tests;
