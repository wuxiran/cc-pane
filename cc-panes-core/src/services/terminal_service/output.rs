//! 读取会话输出、重放与检查点。

use super::*;

/// 读取终端输出的返回类型
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOutput {
    pub session_id: String,
    pub lines: Vec<String>,
    /// True only with an OS wait result, never a hook's synthetic Exited status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<bool>,
    /// True only after a persisted output file was successfully read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained: Option<bool>,
}

/// resume 会话退出时，这次的输出是否不该落盘成冷重放用的 `.output`。
///
/// - 明确的「目标不存在」（Claude `No conversation found` 等）：整段输出就是报错，
///   一律不重放。
/// - 其他错误特征只在很快退出时才算失败启动：用户正常对话过一阵、输出里恰好有
///   "error" 再退出，那份画面仍值得重放。
pub(crate) fn should_suppress_cold_replay(
    matched_pattern: Option<&str>,
    elapsed: std::time::Duration,
) -> bool {
    match matched_pattern {
        Some("no conversation found" | "session not found") => true,
        Some(_) => elapsed < std::time::Duration::from_secs(15),
        None => false,
    }
}

impl TerminalService {
    /// 该会话是否因 resume 失败而不得落盘成冷重放 `.output`。
    pub fn is_cold_replay_suppressed(&self, session_id: &str) -> bool {
        self.cold_replay_suppressed
            .lock()
            .map(|suppressed| suppressed.contains_key(session_id))
            .unwrap_or(false)
    }

    /// Enumerate caches without cloning every terminal's history into one allocation.
    /// 不含 resume 失败的会话（不落盘冷重放）。
    pub fn session_output_ids(&self) -> Vec<String> {
        let mut ids = self.host.output_session_ids();
        ids.retain(|id| !self.is_cold_replay_suppressed(id));
        ids.into_iter().collect()
    }

    /// 获取所有活跃会话的输出缓冲区内容（用于退出时持久化）
    ///
    /// 返回 `HashMap<session_id, Vec<行>>`，包含活跃会话和 dead_buffers 中的内容。
    pub fn get_all_session_outputs(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut result = self.host.all_output_lines();
        result.retain(|id, _| !self.is_cold_replay_suppressed(id));
        result
    }

    /// 读取终端会话的最近输出（纯文本，ANSI 已剥离）
    ///
    /// 先查活跃会话与五分钟内存缓存，再读有界落盘输出（30 天/128 会话/128MiB）。
    /// `lines` 为 0 时返回缓冲区全部内容。
    pub fn get_session_output(&self, session_id: &str, lines: usize) -> Result<SessionOutput> {
        let memory = self.host.text_buffer(session_id)?;
        let Some((buffer, exited)) = memory else {
            return self
                .read_archived_output(session_id, lines)?
                .ok_or_else(|| anyhow!("Session not found: {}", session_id));
        };
        let archived = match self.read_archived_output(session_id, 1) {
            Ok(output) => output,
            Err(error) => {
                warn!(session_id, %error, "archive unreadable; returning cached terminal output without retention proof");
                None
            }
        };
        // For an exited process the archive must itself be the waiter's final snapshot,
        // not the earlier snapshot of an in-progress explicit kill.
        let retained = archived
            .as_ref()
            .is_some_and(|output| !exited || output.exited == Some(true));
        let lines = buffer
            .lock()
            .map_err(|_| anyhow!("output_buffer lock poisoned"))?
            .get_recent(lines);
        Ok(SessionOutput {
            session_id: session_id.to_string(),
            lines,
            exited: Some(exited),
            retained: Some(retained),
        })
    }

    pub(super) fn read_archived_output(
        &self,
        session_id: &str,
        lines: usize,
    ) -> Result<Option<SessionOutput>> {
        Ok(
            output_archive::read(&self.app_paths, session_id, lines)?.map(|output| SessionOutput {
                session_id: session_id.to_string(),
                lines: output.lines,
                exited: output.exit_code.map(|_| true),
                retained: Some(true),
            }),
        )
    }

    /// 读取终端会话的原始 VT replay 快照，用于 attach-existing 首屏恢复。
    ///
    /// 会话存在但尚无输出时返回空快照；会话不存在时返回 None。
    pub fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> Result<Option<TerminalReplaySnapshot>> {
        self.host.replay_snapshot(session_id)
    }

    /// 记录前端的输出投递回执（B-5）。
    ///
    /// `processed_end_seq` 是累计值：max-merge + 夹到已发送量，所以重复投递不重复
    /// 计费、乱序不倒退、丢一条下次自愈。未知会话静默忽略——会话销毁与在途 ACK
    /// 天生会赛跑，为此报错只会在日志里刷噪音。
    pub fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) -> AppResult<()> {
        self.host
            .ack(session_id, processed_end_seq)
            .map_err(AppError::from)
    }

    /// 只读投递水位快照。未知会话返回 `None`——诊断不能因为已经拆掉的 pane 报错。
    pub fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> AppResult<Option<OutputFlowDiagnostics>> {
        self.host
            .flow_diagnostics(session_id)
            .map_err(AppError::from)
    }

    /// scrollback 设置变更后重算所有活跃会话的 replay 上限。
    ///
    /// 调小会立刻 front-drop 到新上限（`ReplayBuffer::shrink`）；调大只抬上限，
    /// 已经淘汰掉的历史不会回来——这与用户预期一致（设置对"往后"生效）。
    pub fn apply_scrollback_setting(&self, scrollback_rows: u32) -> AppResult<()> {
        self.host
            .set_replay_max_bytes(live_replay_max_bytes(scrollback_rows))
            .map_err(AppError::from)
    }

    /// 每会话的投递水位快照（诊断用；Stage 3 的闸门与 Stage 4 的看门狗同源读它）。
    pub fn output_flow_stats(&self) -> AppResult<Vec<TerminalOutputFlowStat>> {
        self.host.flow_stats().map_err(AppError::from)
    }

    /// 存储前端上传的画面照片（M3b-1：daemon 内部存储，不裁剪 chunks）。
    ///
    /// 会话不存在（活跃 + dead 双查均未命中）返回 Err；拒收原因以
    /// `StoreCheckpointOutcome` 结构化返回而非错误。
    pub fn store_session_checkpoint(
        &self,
        session_id: &str,
        cp: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        self.host
            .store_checkpoint(session_id, cp)?
            .ok_or_else(|| AppError::NotFound(format!("Session not found: {session_id}")))
    }

    /// 需要补拍照片的活跃会话（daemon 周期扫描用，M3b-2）：
    /// 有效照片的 anchor 与 pushed_seq 差超过 `threshold_bytes`。
    /// **无照片不催**（首拍由前端边沿触发）；dead 会话不催（前端已不在看）。
    pub fn sessions_needing_checkpoint(&self, threshold_bytes: u64) -> Vec<String> {
        self.host.needs_checkpoint(threshold_bytes)
    }

    /// 读取 checkpoint+delta 结构化恢复快照。会话不存在时返回 None。
    pub fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        self.host
            .recovery_snapshot(session_id)
            .map_err(AppError::from)
    }
}
