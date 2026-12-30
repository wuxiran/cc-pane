//! 源会话处于什么状态时可以分叉。
use crate::services::AcpChatPhase;
use crate::utils::{AppError, AppResult};

/// 2026-12-30 实测能在源会话生成途中分叉、且源会话照常跑完的引擎：claude-agent-acp 0.70.0、
/// codex-acp 2.2.2、Codex App Server 0.179.0。其余引擎没验证过，等回合结束再分叉。
const MID_TURN_FORK_ENGINES: &[&str] = &["claude", "codex", "codex-app-server"];

pub(super) fn check(phase: AcpChatPhase, engine_id: &str, allow_generating: bool) -> AppResult<()> {
    let mid_turn = allow_generating && MID_TURN_FORK_ENGINES.contains(&engine_id);
    match phase {
        AcpChatPhase::Ready => Ok(()),
        AcpChatPhase::Generating if mid_turn => Ok(()),
        _ => Err(AppError::coded(
            "ACP_FORK_BUSY",
            "Wait for the source chat to finish its turn before forking",
        )),
    }
}

#[cfg(test)]
#[path = "fork_gate_tests.rs"]
mod tests;
