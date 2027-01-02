//! 顶层任务（`role=task`、没有 parent）的状态跟随会话推进。
//!
//! 有 parent 的 worker 由 leader 靠 `report_to_leader` / `update_task_binding` 显式收口，
//! 退出由 [`TaskBindingService::record_terminal_exit`] 兜底。没有 parent 的顶层任务
//! （dispatch 时没带 parentBindingId，例如从终端直接派出去的 Codex 评审）没有任何一方
//! 会来收口：绑定从创建起一直停在 `running`，桌面任务视图与手机都显示「进行中」。
//!
//! 这里按会话自己的结构化状态（hook / OSC 驱动的状态机跃迁）推进：
//! - 一轮正常结束 → `completed`（带上这一轮最后的回复作为摘要）
//! - 一轮被用户打断 → `waiting`（没做完，等人接着说）
//! - 一轮以 API 错误结束（StopFailure）→ `failed`
//! - 又开始干活（用户接着聊）→ 回到 `running`
//!
//! 工作流派出的任务（metadata 里带 `workflowId` 回指）由工作流驱动收口，这里不碰。
use super::*;

/// 会话一轮的结果（由调用方从状态机跃迁映射而来，core 不依赖终端状态类型）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    /// 一轮正常结束；`summary` 为这一轮最后的回复（可缺）。
    Ended { summary: Option<String> },
    /// 一轮被打断（Esc / Ctrl+C），没做完。
    Interrupted,
    /// 一轮以错误收尾（API 错误：账号不可用 / 限流…）。
    Failed,
    /// 会话又开始干活。
    Resumed,
}

/// 启动 / 查询时对账的宽限：刚派出去的任务，终端可能还没注册进后端。
pub const TOP_LEVEL_RECONCILE_GRACE_SECS: i64 = 120;

/// 顶层任务摘要的最大字符数（回复全文在会话转录里，这里只放预览）。
const TURN_SUMMARY_MAX_CHARS: usize = 2000;

/// 这一条绑定归不归「跟随会话推进」管：顶层任务、不是工作流派出的。
pub(crate) fn follows_session(binding: &TaskBinding) -> bool {
    binding.role == TaskBindingRole::Task
        && binding.parent_id.is_none()
        && !has_workflow_pointer(binding.metadata.as_ref())
}

fn has_workflow_pointer(metadata: Option<&serde_json::Value>) -> bool {
    metadata
        .and_then(serde_json::Value::as_object)
        .is_some_and(|map| {
            map.values()
                .any(|value| value.get("workflowId").is_some_and(|id| id.is_string()))
        })
}

/// 结果 → 目标状态；`None` = 不改。
fn next_status(current: &TaskBindingStatus, outcome: &TurnOutcome) -> Option<TaskBindingStatus> {
    use TaskBindingStatus::*;
    let next = match outcome {
        TurnOutcome::Ended { .. } => Completed,
        TurnOutcome::Interrupted => Waiting,
        TurnOutcome::Failed => Failed,
        TurnOutcome::Resumed => Running,
    };
    (next != *current).then_some(next)
}

fn truncate_summary(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(TURN_SUMMARY_MAX_CHARS).collect())
}

/// 启动 / 查询对账看到的会话现状。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSessionState {
    /// 空闲（一轮已结束）。
    Idle,
    /// 出错（一轮以 API 错误收尾）。
    Error,
    /// 其他（在跑 / 等输入 / 启动中）：不动。
    Other,
}

impl TaskBindingService {
    /// 会话一轮的结果落到它名下的顶层任务上。不是顶层任务、状态已一致时什么都不写。
    /// 查找、判定与写入在同一个事务里（与 `record_terminal_exit` 同一纪律，docs/123 S3）。
    pub fn record_turn_outcome(
        &self,
        session_id: &str,
        outcome: TurnOutcome,
    ) -> AppResult<Option<TaskBinding>> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Ok(None);
        }
        // 绝大多数会话名下没有绑定：先用只读查询挡掉，不去抢写锁。
        match self.repo.find_by_session_id(session_id)? {
            Some(binding) if follows_session(&binding) => {}
            _ => return Ok(None),
        }
        self.write_and_publish(|tx, publications| {
            let Some(existing) = tx.find_by_session_id(session_id)? else {
                return Ok(None);
            };
            if !follows_session(&existing) {
                return Ok(None);
            }
            let Some(status) = next_status(&existing.status, &outcome) else {
                return Ok(Some(existing));
            };
            let completion_summary = match &outcome {
                TurnOutcome::Ended { summary } => summary.as_deref().and_then(truncate_summary),
                _ => None,
            };
            let request = prepare_update(UpdateTaskBindingRequest {
                status: Some(status),
                completion_summary,
                ..Default::default()
            })?;
            let binding = write_update(tx, &existing.id, &request, false)?;
            publications.updated(&binding, true);
            Ok(Some(binding))
        })
    }

    /// 对账：还标着 running / pending 的顶层任务，按会话现状收口。
    ///
    /// - 会话已不在（退出事件丢了：应用 / daemon 当时没在跑、daemon 重启丢了会话）→ `failed`，
    ///   与 `record_terminal_exit` 同口径（只改状态，不编造退出码）。
    /// - 会话还在但已空闲 → `completed`；已出错 → `failed`。
    ///
    /// 创建不到 [`TOP_LEVEL_RECONCILE_GRACE_SECS`] 秒的跳过（终端可能还没注册）；`live` 为空时
    /// 不判「会话已不在」。返回改动条数。
    pub fn reconcile_top_level_tasks(
        &self,
        live: &HashMap<String, LiveSessionState>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> AppResult<usize> {
        let mut candidates = Vec::new();
        for status in [TaskBindingStatus::Running, TaskBindingStatus::Pending] {
            let mut offset = 0u32;
            loop {
                let page = self.repo.query(&TaskBindingQuery {
                    status: Some(status.clone()),
                    role: Some(TaskBindingRole::Task),
                    limit: Some(200),
                    offset: Some(offset),
                    ..Default::default()
                })?;
                let count = page.items.len() as u32;
                candidates.extend(page.items.into_iter().filter(follows_session));
                if !page.has_more || count == 0 {
                    break;
                }
                offset = offset.saturating_add(count);
            }
        }
        let mut changed = 0;
        for binding in candidates {
            let Some(session_id) = binding.session_id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let fresh = chrono::DateTime::parse_from_rfc3339(&binding.created_at)
                .map(|created| {
                    now.signed_duration_since(created).num_seconds()
                        < TOP_LEVEL_RECONCILE_GRACE_SECS
                })
                .unwrap_or(true);
            if fresh {
                continue;
            }
            let updated = match live.get(session_id) {
                // 后端一个会话都没报（daemon 还没连上 / 刚重启）时不判「已不在」：
                // 宁可晚一次收口，也不能把活任务误标失败。
                None if live.is_empty() => false,
                None => self
                    .record_gone_top_level(&binding.id, session_id)?
                    .is_some(),
                Some(LiveSessionState::Idle) => self
                    .record_turn_outcome(session_id, TurnOutcome::Ended { summary: None })?
                    .is_some_and(|b| b.status == TaskBindingStatus::Completed),
                Some(LiveSessionState::Error) => self
                    .record_turn_outcome(session_id, TurnOutcome::Failed)?
                    .is_some_and(|b| b.status == TaskBindingStatus::Failed),
                Some(LiveSessionState::Other) => false,
            };
            if updated {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// 会话已不在的顶层任务：仍在 running / pending 才改成 failed（事务内复核）。
    fn record_gone_top_level(&self, id: &str, session_id: &str) -> AppResult<Option<TaskBinding>> {
        self.write_and_publish(|tx, publications| {
            let Some(existing) = tx.get(id)? else {
                return Ok(None);
            };
            let still_open = matches!(
                existing.status,
                TaskBindingStatus::Running | TaskBindingStatus::Pending
            );
            if !still_open
                || !follows_session(&existing)
                || existing.session_id.as_deref() != Some(session_id)
            {
                return Ok(None);
            }
            let request = prepare_update(UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Failed),
                ..Default::default()
            })?;
            let binding = write_update(tx, &existing.id, &request, false)?;
            publications.updated(&binding, true);
            Ok(Some(binding))
        })
    }
}

#[cfg(test)]
#[path = "task_binding_turn_outcome_tests.rs"]
mod tests;
