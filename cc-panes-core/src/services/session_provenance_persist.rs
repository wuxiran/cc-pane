//! 会话出生凭证落库：三条创建路径（Tauri 命令 / REST / orchestrator launch_task）共用。
//!
//! 恢复期的身份校验（`identityMatches`）比对的是 SQLite `terminal_session_provenance`
//! 里的 daemonGeneration + birthNonce。凭证行缺失 = 该会话在 app 重启后被
//! identity-mismatch 永久拦下，无法自动接管。此前只有 Tauri 命令与 REST 两条路径写，
//! orchestrator 的 MCP `launch_task` 从不写 —— 派发出去的 worker 会话全体缺凭证。
//!
//! 三处共用同一份实现，保证行为一致（含 fail-closed 清理语义）。

use crate::models::{CreateSessionRequest, SavedSession};
use crate::services::session_restore_service::SessionRestoreService;
use crate::services::terminal_service::KillReason;
use crate::services::TerminalBackend;
use crate::utils::error::AppError;
use crate::utils::AppResult;
use tracing::{info, warn};

/// 取 daemon 下发的不可变出生凭证并落库；新建（非复用）时一并写初始观测行。
pub fn persist_created_session_observation(
    backend: &dyn TerminalBackend,
    session_restore_service: &SessionRestoreService,
    request: &CreateSessionRequest,
    session_id: &str,
    reused_existing: bool,
) -> AppResult<()> {
    let provenance = backend
        .session_provenance(session_id)?
        .ok_or_else(|| AppError::from("claim-capable daemon omitted session provenance"))?;
    session_restore_service
        .save_provenance(&provenance)
        .map_err(AppError::from)?;
    if !reused_existing {
        if let Some(observation) = SavedSession::from_creation(request, &provenance) {
            session_restore_service
                .save_initial_observation(&observation)
                .map_err(AppError::from)?;
        }
    }
    Ok(())
}

/// 落库失败后的清理：复用既有会话时只释放写权限，新建会话则杀掉。
pub fn cleanup_failed_session_persistence(
    backend: &dyn TerminalBackend,
    session_id: &str,
    reused_expected_session: bool,
) -> AppResult<()> {
    if reused_expected_session {
        backend.release_session(session_id)
    } else {
        backend.kill_with_reason(session_id, KillReason::Unknown)
    }
}

/// fail-closed 组合：claims-capable 后端必须在返回 session id 前把凭证写进 SQLite，
/// 写不进去就把刚建的会话清理掉并把错误抛给调用方——绝不静默吞掉。
///
/// 非 claims-capable 后端（老 daemon / 进程内后端）没有凭证能力，直接 no-op。
pub fn persist_created_session_or_cleanup(
    backend: &dyn TerminalBackend,
    session_restore_service: &SessionRestoreService,
    request: &CreateSessionRequest,
    session_id: &str,
    reused_existing: bool,
) -> AppResult<()> {
    if !backend.claims_supported() {
        return Ok(());
    }
    if let Err(error) = persist_created_session_observation(
        backend,
        session_restore_service,
        request,
        session_id,
        reused_existing,
    ) {
        if let Err(cleanup_error) =
            cleanup_failed_session_persistence(backend, session_id, reused_existing)
        {
            warn!(
                session_id,
                error = %cleanup_error,
                "failed to clean up session after provenance persistence failure"
            );
        }
        return Err(error);
    }
    Ok(())
}

/// 启动期一次性回填结果。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ProvenanceBackfillReport {
    /// SQLite 中「有观测行但无凭证行」的会话数
    pub missing: usize,
    /// 成功补写凭证的会话数
    pub backfilled: usize,
    /// daemon 里已不存在（查不到凭证）而跳过的会话数
    pub skipped_dead: usize,
    /// 查询/写入失败的会话数
    pub failed: usize,
}

/// 治存量：对 SQLite 里「有观测行但无凭证行」的会话逐个向 daemon 反查凭证并补写。
///
/// 幂等——补写成功后下次启动就查不到缺行，整体是 no-op。死会话在 daemon 里查不到
/// 凭证（返回 `None`），跳过即可：它们本来也没有可接管的 PTY。
pub fn backfill_missing_provenance(
    backend: &dyn TerminalBackend,
    session_restore_service: &SessionRestoreService,
) -> Result<ProvenanceBackfillReport, String> {
    if !backend.claims_supported() {
        return Ok(ProvenanceBackfillReport::default());
    }
    let missing = session_restore_service.list_sessions_missing_provenance()?;
    let mut report = ProvenanceBackfillReport {
        missing: missing.len(),
        ..Default::default()
    };
    for session_id in &missing {
        match backend.session_provenance(session_id) {
            Ok(Some(provenance)) => match session_restore_service.save_provenance(&provenance) {
                Ok(()) => report.backfilled += 1,
                Err(error) => {
                    report.failed += 1;
                    warn!(session_id, error = %error, "failed to backfill session provenance");
                }
            },
            Ok(None) => report.skipped_dead += 1,
            Err(error) => {
                report.failed += 1;
                warn!(session_id, error = %error, "failed to read session provenance for backfill");
            }
        }
    }
    if report.missing > 0 {
        info!(
            missing = report.missing,
            backfilled = report.backfilled,
            skipped_dead = report.skipped_dead,
            failed = report.failed,
            "terminal session provenance backfill finished"
        );
    }
    Ok(report)
}

#[cfg(test)]
#[path = "session_provenance_persist_tests.rs"]
mod tests;
