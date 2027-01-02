use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::models::{
    CreateSessionRequest, StoreCheckpointOutcome, TerminalCheckpoint, TerminalRecoverySnapshot,
    TerminalReplaySnapshot, TerminalSessionProvenance,
};
use crate::models::{ResourcePolicyStatus, SessionResourcePolicy};
use crate::services::daemon_client::{ClaimOutcome, TerminalDaemonClient};
use crate::services::terminal_output_flow::OutputFlowDiagnostics;
use crate::services::terminal_service::KillReason;
use crate::services::terminal_service::SessionOutput;
use crate::services::terminal_service::SessionStatus;
use crate::services::terminal_service::TerminalService;
use crate::services::{SessionStatusInfo, TerminalLinkContext};
use crate::utils::error::AppError;
use crate::utils::AppResult;

mod claim_renewal;
mod core_service;
mod daemon;
mod in_process;

pub use claim_renewal::set_claim_lost_hook;
#[cfg(test)]
use claim_renewal::{remove_lost_lease, settle_renewal};
use claim_renewal::{spawn_claim_renewal, OwnedLeases, OwnedSessionLease};
pub use daemon::DaemonTerminalBackend;
pub use in_process::InProcessTerminalBackend;

/// Outcome of [`TerminalBackend::kill_and_confirm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillConfirmation {
    /// The process was reaped with this exit code.
    Exited(i32),
    /// Killed as far as the backend knows, but the exit was not observed (kill
    /// failed, no exit within the bound, or the backend cannot tell).
    Unconfirmed(String),
}

/// One generation-consistent daemon snapshot used by startup reconciliation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAdoptionSnapshot {
    pub claims_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_instance_id: Option<String>,
    pub captured_at_ms: u64,
    pub complete: bool,
    pub sessions: Vec<SessionStatusInfo>,
    pub claims: std::collections::HashMap<String, String>,
    pub provenance: std::collections::HashMap<String, TerminalSessionProvenance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutomaticWriteAuthority {
    ExclusiveInProcess,
    EnforcedLease { owner_instance_id: String },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateSessionOutcome {
    pub session_id: String,
    pub reused_existing: bool,
    pub resolved_model_id: Option<String>,
    /// 这次启动实际用的供应商账号；原生启动（没走供应商）为 None。
    pub resolved_account_id: Option<String>,
    /// 这次启动实际用的供应商（请求里没点名时 = 继承来的那一家）；原生启动为 None。
    /// 和 `resolved_account_id` 是一对：账号 id 只在它所属的供应商里有意义。
    pub resolved_provider_id: Option<String>,
    /// 启动时发给 CLI 的对话 id（`claude --session-id`）；续接、不支持发号或后端不知道时为 None。
    pub issued_resume_id: Option<String>,
    /// 适配器的非致命启动提示（请求的模型 / 推理强度没有原样生效、这次没注入 MCP 等），
    /// 原样回给启动方；旧 daemon 不回时为空。
    pub launch_warnings: Vec<String>,
}

fn current_epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Runs only the in-memory registration under the daemon publication fence.
/// Slow environment/PTY preparation happens before invoking this callback.
pub type SessionPublisher =
    dyn Fn(&str, &mut dyn FnMut() -> anyhow::Result<()>) -> anyhow::Result<()> + Send + Sync;

/// Backend boundary for terminal session operations.
///
/// The default implementation delegates to the in-process `TerminalService`.
/// Future daemon support should implement this trait without changing the
/// Tauri IPC command contract.
pub trait TerminalBackend: Send + Sync {
    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String>;
    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        let expected_session_id = request.expected_saved_session_id.clone();
        let resolved_model_id = request.model_id.clone();
        let session_id = self.create_session(request)?;
        Ok(CreateSessionOutcome {
            reused_existing: expected_session_id.as_deref() == Some(session_id.as_str()),
            session_id,
            resolved_model_id,
            resolved_account_id: None,
            resolved_provider_id: None,
            issued_resume_id: None,
            launch_warnings: Vec::new(),
        })
    }
    fn create_session_published(
        &self,
        _request: CreateSessionRequest,
        _publisher: &SessionPublisher,
    ) -> AppResult<CreateSessionOutcome> {
        Err(AppError::from(
            "This backend does not support staged session publication",
        ))
    }
    fn write(&self, session_id: &str, data: &str) -> AppResult<()>;

    /// 写入前端代答的终端查询回复。默认等同 `write`；持有 PTY 的实现覆盖它，
    /// 以便在 tty 回显开着时抑制——那种情况下回复会变成可见垃圾并污染输入队列。
    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.write(session_id, data)
    }
    /// 把文字放进输入框，不回车。持有 PTY 的实现按程序是否开启 bracketed paste 决定要不要
    /// 包，读不到输入时报错。调用方一般走 `pending_approval::paste_into_session`。
    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.write(session_id, text)
    }
    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()>;
    /// Returns whether the terminal has enabled DEC private mode 2004.
    /// Backends without a readiness bridge return false.
    fn is_paste_ready(&self, _session_id: &str) -> AppResult<bool> {
        Ok(false)
    }
    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()>;
    fn kill(&self, session_id: &str) -> AppResult<()>;
    /// Release only this adapter's leases without terminating shared sessions.
    fn release_owned_sessions(&self) -> AppResult<()> {
        Ok(())
    }
    /// 带来源的 kill。默认委托 `kill`（reason 丢失），真实后端覆盖之以便
    /// `session-killed` 事件携带来源、前端分流关标签/保留标签。
    fn kill_with_reason(&self, session_id: &str, _reason: KillReason) -> AppResult<()> {
        self.kill(session_id)
    }
    /// Kill and report whether the process is proven gone (docs/123 S4). The default
    /// kills and reports [`KillConfirmation::Unconfirmed`]: a backend that cannot
    /// observe the exit must not let a fenced launch be re-dispatched. Blocking.
    fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        _within: std::time::Duration,
    ) -> AppResult<KillConfirmation> {
        self.kill_with_reason(session_id, reason)?;
        Ok(KillConfirmation::Unconfirmed(
            "this terminal backend cannot confirm process exit".into(),
        ))
    }
    /// Cancel an in-flight launch. Backends that cannot cancel before a session id exists may
    /// still kill a session already indexed by launch id; the default is best-effort.
    fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        if let Some(session_id) = self.find_session_id_by_launch_id(launch_id)? {
            match self.kill_with_reason(&session_id, KillReason::LaunchTimeout) {
                Ok(()) | Err(AppError::NotFound(_)) => Ok(()),
                Err(error) => Err(error),
            }
        } else {
            Ok(())
        }
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>>;
    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>>;
    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput>;
    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>>;
    /// 存储前端上传的画面照片（M3b-1）。默认不支持：daemon 客户端等远端后端
    /// 在 M3b-2/3 才接线，mock 后端不受影响。
    fn store_session_checkpoint(
        &self,
        _session_id: &str,
        _checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        Err(AppError::from("checkpoint not supported by this backend"))
    }
    /// 读取 checkpoint+delta 结构化恢复快照（M3b-1）。默认不支持，同上。
    fn get_session_recovery_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        Err(AppError::from("checkpoint not supported by this backend"))
    }
    /// 记录前端的输出投递回执（B-5）。
    ///
    /// 默认 no-op：daemon 客户端后端的会话活在 daemon 进程，回执经 control WS
    /// 直达那边，本地这层没有账可记；mock 后端同理。in-process 后端覆盖之。
    ///
    /// 不返回 Result——回执是骑在数据路径上的优化，会话销毁与在途回执天生会赛跑，
    /// 为此报错只会在日志里刷噪音。
    fn ack_terminal_output(&self, _session_id: &str, _processed_end_seq: u64) {}
    /// 只读投递水位快照。默认 None：daemon 客户端会话活在 daemon 进程，本地没账。
    fn get_terminal_flow_diagnostics(&self, _session_id: &str) -> Option<OutputFlowDiagnostics> {
        None
    }
    /// 会话实际用的启动程序与配置目录。默认 None：本地没有会话的后端不知道。
    fn get_session_launch_env(
        &self,
        _session_id: &str,
    ) -> Option<crate::services::terminal_service::SessionLaunchEnv> {
        None
    }
    /// 脱敏网关的会话统计（docs/117）。`None` = 该会话不经网关。默认 None：
    /// 网关跟会话在同一进程，本地没有会话的后端也就没有账。
    fn get_redaction_stats(
        &self,
        _session_id: &str,
    ) -> Option<crate::services::redact_gateway::RedactionStats> {
        None
    }
    /// 三态路由状态（前端「未脱敏」标记用）。默认 `Unknown`：不掌握网关的后端不下结论。
    fn get_redaction_status(
        &self,
        _session_id: &str,
    ) -> crate::services::redact_gateway::RedactionRouteStatus {
        crate::services::redact_gateway::RedactionRouteStatus::Unknown
    }
    /// 设置共享 MCP running URL 覆盖表（control 通道推送而来）。
    ///
    /// 默认 no-op：daemon 客户端后端的会话活在 daemon 进程，推送经 control WS 直达
    /// 那边，本地这层没有表可存；mock 后端同理。in-process 后端覆盖之。
    ///
    /// 不返回 Result——推送是 best-effort，为此报错只会刷噪音。
    fn set_shared_mcp_url_override(&self, _urls: Option<HashMap<String, String>>) {}
    /// scrollback 设置变更后重算活跃会话的 replay 上限。
    ///
    /// 默认 no-op：daemon 客户端后端的会话在 daemon 进程，那边有自己的
    /// SettingsService 与会话表；mock 后端同理。in-process 后端覆盖之。
    fn apply_scrollback_setting(&self, _scrollback_rows: u32) {}
    /// 按 launch_id 反查会话 id（launch_task 推导 parent_session_id 用）。
    /// daemon 模式下会话建在 daemon 进程，必须走 backend 而非 app 本地 service。
    /// 默认返回 `None`（不支持反查的后端，如测试 mock）；真实后端覆盖之。
    fn find_session_id_by_launch_id(&self, _launch_id: &str) -> AppResult<Option<String>> {
        Ok(None)
    }
    /// 把 hook 状态机决定的新 status 写回会话（更新 status Mutex + emit）。
    /// daemon 模式下会话在 daemon，写回必须打到 daemon，否则前端桥接轮询看不到细分状态。
    /// 默认 no-op；真实后端覆盖之。
    fn apply_hook_status(&self, _session_id: &str, _status: SessionStatus) -> AppResult<()> {
        Ok(())
    }
    /// 对运行中的会话重新下发资源策略（0.12.22 资源管理器三态：正常 / 让路 / 效率模式）。
    ///
    /// 默认 `Unsupported`（mock / 不管本机进程的后端）。真实后端覆盖之；daemon 客户端
    /// 遇到旧 daemon 缺路由同样回 `Unsupported("daemon too old")`，UI 显示而非报错。
    fn set_resource_policy(
        &self,
        _session_id: &str,
        _policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        Ok(ResourcePolicyStatus::unsupported(
            "resource policy not supported by this backend",
        ))
    }
    /// 树内存回落后清掉 Job 内存越线告警并重新武装水位（W5）。返回是否确有告警被清。
    /// 默认 `Ok(false)`：不管本机进程的后端没有告警可清。
    fn clear_job_memory_warning(&self, _session_id: &str) -> AppResult<bool> {
        Ok(false)
    }
    fn event_stream_url(&self, _session_id: &str) -> Option<String> {
        None
    }

    /// 接管一条已存在的会话：**必须先拿到写权限才算接管成功**（docs/61 评审 #1）。
    ///
    /// 返回 `Ok(false)` = 被别的实例持有或会话已消失，调用方应保持只读、不要挂 leaf。
    /// 默认实现返回 `true`：进程内后端不存在跨实例竞争。
    fn adopt_session(&self, _session_id: &str) -> AppResult<bool> {
        Ok(true)
    }

    /// **强制**接管写权限：无视另一个实例仍持有的租约（用户显式「抢回写权限」）。
    ///
    /// 只能由用户显式操作触发，绝不能用于自动认领（docs/61「用户显式点击 ≠ 自动认领」）。
    /// `Ok(false)` = 会话已不存在；所连 daemon 不支持强制抢占时返回
    /// `FORCE_CLAIM_UNSUPPORTED` 错误。默认委托 `adopt_session`：进程内后端不存在跨实例竞争。
    fn force_adopt_session(&self, session_id: &str) -> AppResult<bool> {
        self.adopt_session(session_id)
    }

    /// 放弃写权限但**不杀 PTY**（detach）。默认 no-op。
    fn release_session(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }

    /// 当前所有有效租约：sessionId → ownerInstanceId。默认空表。
    fn session_claims(&self) -> AppResult<std::collections::HashMap<String, String>> {
        Ok(std::collections::HashMap::new())
    }

    /// 后端所连 daemon 是否真的做写权限裁决。
    /// **默认 false（fail-closed）**：不确定就不要开自动接管（评审 #11）。
    fn claims_supported(&self) -> bool {
        false
    }

    /// Proves whether this backend may perform unattended terminal writes.
    /// Unknown implementations fail closed by default.
    fn automatic_write_authority(&self, _session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        Ok(AutomaticWriteAuthority::Unavailable)
    }

    /// Complete adoption snapshot. Non-daemon backends expose statuses but no ownership facts.
    fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
        Ok(TerminalAdoptionSnapshot {
            claims_supported: false,
            daemon_generation: None,
            owner_instance_id: None,
            captured_at_ms: current_epoch_millis(),
            complete: true,
            sessions: self.get_all_status()?,
            claims: std::collections::HashMap::new(),
            provenance: std::collections::HashMap::new(),
        })
    }

    fn session_provenance(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalSessionProvenance>> {
        Ok(None)
    }

    fn terminal_link_context(&self, _session_id: &str) -> AppResult<Option<TerminalLinkContext>> {
        Ok(None)
    }
}

#[cfg(test)]
#[path = "terminal_backend_tests.rs"]
mod tests;
