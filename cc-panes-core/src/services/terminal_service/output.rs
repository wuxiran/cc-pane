//! 读取会话输出、重放与检查点。

use super::*;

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
        let mut ids: std::collections::HashSet<String> = self
            .sessions
            .lock()
            .map(|sessions| sessions.keys().cloned().collect())
            .unwrap_or_default();
        if let Ok(dead) = self.dead_buffers.lock() {
            ids.extend(dead.keys().cloned());
        }
        ids.retain(|id| !self.is_cold_replay_suppressed(id));
        ids.into_iter().collect()
    }

    /// 获取所有活跃会话的输出缓冲区内容（用于退出时持久化）
    ///
    /// 返回 `HashMap<session_id, Vec<行>>`，包含活跃会话和 dead_buffers 中的内容。
    pub fn get_all_session_outputs(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut result = std::collections::HashMap::new();

        // 活跃会话
        if let Ok(sessions) = self.sessions.lock() {
            for (id, session) in sessions.iter() {
                if let Ok(buf) = session.output_buffer.lock() {
                    let lines = buf.get_recent(0);
                    if !lines.is_empty() {
                        result.insert(id.clone(), lines);
                    }
                }
            }
        }

        // 已退出但尚未过期的会话
        if let Ok(dead) = self.dead_buffers.lock() {
            for (id, entry) in dead.iter() {
                if !result.contains_key(id) {
                    if let Ok(buf) = entry.output_buffer.lock() {
                        let lines = buf.get_recent(0);
                        if !lines.is_empty() {
                            result.insert(id.clone(), lines);
                        }
                    }
                }
            }
        }

        result.retain(|id, _| !self.is_cold_replay_suppressed(id));
        result
    }

    /// 读取终端会话的最近输出（纯文本，ANSI 已剥离）
    ///
    /// 先查活跃会话与五分钟内存缓存，再读有界落盘输出（30 天/128 会话/128MiB）。
    /// `lines` 为 0 时返回缓冲区全部内容。
    pub fn get_session_output(&self, session_id: &str, lines: usize) -> Result<SessionOutput> {
        let live = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
            .map(|session| {
                (
                    session.output_buffer.clone(),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some(),
                )
            });
        let memory = match live {
            Some(buffer) => Some(buffer),
            None => {
                let mut dead = self
                    .dead_buffers
                    .lock()
                    .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
                dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
                dead.get(session_id).map(|entry| {
                    (
                        entry.output_buffer.clone(),
                        entry
                            .exit_code
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .is_some(),
                    )
                })
            }
        };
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
        let replay_arc = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.replay_buffer))
        };

        let replay_arc = match replay_arc {
            Some(arc) => arc,
            None => {
                let mut dead = self
                    .dead_buffers
                    .lock()
                    .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
                dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
                match dead.get(session_id) {
                    Some(entry) => Arc::clone(&entry.replay_buffer),
                    None => return Ok(None),
                }
            }
        };

        let replay = replay_arc
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        Ok(Some(replay.snapshot()))
    }

    /// 记录前端的输出投递回执（B-5）。
    ///
    /// `processed_end_seq` 是累计值：max-merge + 夹到已发送量，所以重复投递不重复
    /// 计费、乱序不倒退、丢一条下次自愈。未知会话静默忽略——会话销毁与在途 ACK
    /// 天生会赛跑，为此报错只会在日志里刷噪音。
    pub fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) -> AppResult<()> {
        let flow = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.output_flow))
        };
        if let Some(flow) = flow {
            flow.note_acked(processed_end_seq);
        }
        Ok(())
    }

    /// 只读投递水位快照。未知会话返回 `None`——诊断不能因为已经拆掉的 pane 报错。
    pub fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> AppResult<Option<OutputFlowDiagnostics>> {
        let snapshot = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions.get(session_id).map(|session| {
                (
                    Arc::clone(&session.output_flow),
                    Arc::clone(&session.reader_watch),
                )
            })
        };
        Ok(snapshot.map(|(flow, watch)| {
            let mut diagnostics = flow.diagnostics(session_id);
            diagnostics.last_read_ok_ms_ago = watch.last_ok_ms_ago();
            diagnostics.reader_blocked_ms = watch.blocked_ms();
            diagnostics.conpty_kick_count = watch.recovery_count();
            if let Some((alive, panicked, phase, age)) = watch.lifecycle() {
                diagnostics.reader_alive = Some(alive);
                diagnostics.reader_panicked = panicked;
                diagnostics.reader_phase = Some(phase.to_string());
                diagnostics.reader_phase_age_ms = age;
            }
            diagnostics
        }))
    }

    /// scrollback 设置变更后重算所有活跃会话的 replay 上限。
    ///
    /// 调小会立刻 front-drop 到新上限（`ReplayBuffer::shrink`）；调大只抬上限，
    /// 已经淘汰掉的历史不会回来——这与用户预期一致（设置对"往后"生效）。
    pub fn apply_scrollback_setting(&self, scrollback_rows: u32) -> AppResult<()> {
        let max_bytes = live_replay_max_bytes(scrollback_rows);
        let buffers: Vec<Arc<Mutex<ReplayBuffer>>> = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .values()
                .map(|session| Arc::clone(&session.replay_buffer))
                .collect()
        };
        // 逐个上锁而不是攥着 sessions 锁做——replay 锁被 reader 线程高频争用，
        // 在这里嵌套持有会把整张会话表卡在洪流的节奏上。
        for buffer in buffers {
            if let Ok(mut replay) = buffer.lock() {
                replay.shrink(max_bytes);
            }
        }
        Ok(())
    }

    /// 每会话的投递水位快照（诊断用；Stage 3 的闸门与 Stage 4 的看门狗同源读它）。
    pub fn output_flow_stats(&self) -> AppResult<Vec<TerminalOutputFlowStat>> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        Ok(sessions
            .iter()
            .map(|(session_id, session)| TerminalOutputFlowStat {
                session_id: session_id.clone(),
                sent_seq: session.output_flow.sent_seq(),
                acked_seq: session.output_flow.acked_seq(),
                in_flight_bytes: session.output_flow.in_flight(),
                ever_acked: session.output_flow.ever_acked(),
                ack_silence_ms: session
                    .output_flow
                    .ack_silence()
                    .map(|elapsed| elapsed.as_millis() as u64),
            })
            .collect())
    }

    /// 活跃会话与 dead_buffers 双查 replay_buffer（懒清理过期条目）。
    pub(super) fn find_replay_buffer(
        &self,
        session_id: &str,
    ) -> AppResult<Option<Arc<Mutex<ReplayBuffer>>>> {
        let replay_arc = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.replay_buffer))
        };
        if replay_arc.is_some() {
            return Ok(replay_arc);
        }
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| AppError::from("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        Ok(dead
            .get(session_id)
            .map(|entry| Arc::clone(&entry.replay_buffer)))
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
        let replay_arc = self
            .find_replay_buffer(session_id)?
            .ok_or_else(|| AppError::NotFound(format!("Session not found: {session_id}")))?;
        let mut replay = replay_arc
            .lock()
            .map_err(|_| AppError::from("replay_buffer lock poisoned"))?;
        Ok(replay.store_checkpoint(cp))
    }

    /// 需要补拍照片的活跃会话（daemon 周期扫描用，M3b-2）：
    /// 有效照片的 anchor 与 pushed_seq 差超过 `threshold_bytes`。
    /// **无照片不催**（首拍由前端边沿触发）；dead 会话不催（前端已不在看）。
    pub fn sessions_needing_checkpoint(&self, threshold_bytes: u64) -> Vec<String> {
        let replay_arcs: Vec<(String, Arc<Mutex<ReplayBuffer>>)> = match self.sessions.lock() {
            Ok(sessions) => sessions
                .iter()
                .map(|(session_id, session)| {
                    (session_id.clone(), Arc::clone(&session.replay_buffer))
                })
                .collect(),
            Err(_) => return Vec::new(),
        };
        replay_arcs
            .into_iter()
            .filter(|(_, replay_arc)| {
                replay_arc
                    .lock()
                    .map(|replay| replay.needs_checkpoint(threshold_bytes))
                    .unwrap_or(false)
            })
            .map(|(session_id, _)| session_id)
            .collect()
    }

    /// 读取 checkpoint+delta 结构化恢复快照。会话不存在时返回 None。
    pub fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        let Some(replay_arc) = self.find_replay_buffer(session_id)? else {
            return Ok(None);
        };
        let replay = replay_arc
            .lock()
            .map_err(|_| AppError::from("replay_buffer lock poisoned"))?;
        Ok(Some(replay.recovery_snapshot()))
    }
}
