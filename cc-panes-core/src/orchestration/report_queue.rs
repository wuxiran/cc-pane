//! worker report 补投队列的纯逻辑：队列数据结构、入队（版本 / 去重 / TTL / 上限）、
//! 取出、清空、关联 id、投递回执键，以及会话状态 → 补投动作。
//! 投递本身（读 leader 状态、写 PTY、发管道事件、记 metadata）留在桌面端。
use std::collections::HashMap;

use super::pipe::pipe_workspace_id;
use super::report_delivery_cache::ReportDeliveryKey;
use crate::models::task_binding::TaskBinding;
use crate::services::terminal_service::SessionStatus;

pub fn report_delivery_key(worker: &TaskBinding, leader_session_id: &str) -> ReportDeliveryKey {
    ReportDeliveryKey {
        worker_id: worker.id.clone(),
        report_revision: worker.report_revision,
        status: worker.status.to_string(),
        leader_session_id: leader_session_id.to_owned(),
    }
}

// ============ worker report 补投队列 ============
//
// leader busy/initializing 时 report 不丢弃而是入队（key = leader PTY session_id），
// 状态机 listener 在 leader 跃迁回 Idle 时补投。队列元素存 worker
// TaskBinding **快照**（保住 MCP report_to_leader 覆写的 status/summary，不重查 DB）。

pub const PENDING_REPORT_TTL_SECS: u64 = 30 * 60;
pub const PENDING_REPORT_MAX_PER_LEADER: usize = 32;
/// 补投队列里的一条 report。只能经 `enqueue_pending_report_*` 创建：
/// `correlation_id` / `workspace_id` 由 worker 快照与 leader 推出，`queued_at` 决定 TTL，
/// 所以字段只在 core 内可写，桌面端经只读访问器取值：
///
/// ```compile_fail
/// fn rewind(report: &mut cc_panes_core::orchestration::report_queue::PendingWorkerReport) {
///     report.queued_at = std::time::Instant::now();
/// }
/// ```
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingWorkerReport {
    pub(crate) worker: TaskBinding,
    pub(crate) correlation_id: String,
    pub(crate) workspace_id: String,
    pub(crate) attempt: u32,
    #[serde(with = "super::queue_time")]
    pub(crate) queued_at: std::time::Instant,
}

impl PendingWorkerReport {
    /// 入队时的 worker 快照（保住 MCP report_to_leader 覆写的 status / summary）。
    pub fn worker(&self) -> &TaskBinding {
        &self.worker
    }

    /// 取走 worker 快照（补投时重跑投递用）。
    pub fn into_worker(self) -> TaskBinding {
        self.worker
    }

    pub fn correlation_id(&self) -> &str {
        &self.correlation_id
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn queued_at(&self) -> std::time::Instant {
        self.queued_at
    }
}

/// key = leader 的 PTY session_id（与 StateTransition.pty_session_id 同域）
pub type PendingReportMap = HashMap<String, Vec<PendingWorkerReport>>;

#[derive(Debug, Clone)]
pub struct DroppedPendingReport {
    pub report: PendingWorkerReport,
    pub leader_session_id: String,
    pub reason: &'static str,
    pub age_secs: u64,
}

pub struct PendingEnqueueResult {
    pub queue_len: usize,
    pub accepted: bool,
    pub dropped: Vec<DroppedPendingReport>,
}

pub struct PendingReportBatch {
    pub reports: Vec<PendingWorkerReport>,
    pub dropped: Vec<DroppedPendingReport>,
}

fn pending_report_expired(report: &PendingWorkerReport, now: std::time::Instant) -> bool {
    now.saturating_duration_since(report.queued_at).as_secs() > PENDING_REPORT_TTL_SECS
}

pub fn dropped_pending_report(
    report: &PendingWorkerReport,
    leader_session_id: &str,
    reason: &'static str,
    now: std::time::Instant,
) -> DroppedPendingReport {
    DroppedPendingReport {
        report: report.clone(),
        leader_session_id: leader_session_id.to_string(),
        reason,
        age_secs: now.saturating_duration_since(report.queued_at).as_secs(),
    }
}

/// Queue the newest report revision per worker. Equal versions retain their first body and TTL.
pub fn enqueue_pending_report_at_attempt(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    worker: TaskBinding,
    attempt: u32,
    now: std::time::Instant,
) -> PendingEnqueueResult {
    enqueue_pending_report_with_queued_at(map, leader_session_id, worker, attempt, now, now)
}

pub fn enqueue_pending_report_with_queued_at(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    worker: TaskBinding,
    attempt: u32,
    now: std::time::Instant,
    queued_at: std::time::Instant,
) -> PendingEnqueueResult {
    let queue = map.entry(leader_session_id.to_string()).or_default();
    let mut dropped = Vec::new();
    queue.retain(|report| {
        if pending_report_expired(report, now) {
            dropped.push(dropped_pending_report(
                report,
                leader_session_id,
                "expired",
                now,
            ));
            false
        } else {
            true
        }
    });
    if let Some(existing) = queue
        .iter_mut()
        .find(|report| report.worker.id == worker.id)
    {
        if existing.worker.report_revision > worker.report_revision {
            return PendingEnqueueResult {
                queue_len: queue.len(),
                accepted: false,
                dropped,
            };
        }
        if existing.worker.report_revision == worker.report_revision {
            if existing.worker.status == worker.status {
                // An old batch can be drained while an explicit retry queues the same
                // version. Restore the earliest body/deadline, never extend its TTL.
                if queued_at < existing.queued_at {
                    existing.correlation_id =
                        report_correlation_id(&worker, Some(leader_session_id));
                    existing.workspace_id = pipe_workspace_id(
                        worker.workspace_name.as_deref(),
                        Some(&worker.project_path),
                    );
                    existing.worker = worker;
                    existing.queued_at = queued_at;
                }
                existing.attempt = existing.attempt.max(attempt);
                return PendingEnqueueResult {
                    queue_len: queue.len(),
                    accepted: true,
                    dropped,
                };
            }
            if existing.queued_at > queued_at {
                return PendingEnqueueResult {
                    queue_len: queue.len(),
                    accepted: false,
                    dropped,
                };
            }
        }
    }
    queue.retain(|report| {
        if report.worker.id == worker.id {
            dropped.push(dropped_pending_report(
                report,
                leader_session_id,
                "superseded",
                now,
            ));
            false
        } else {
            true
        }
    });

    queue.push(PendingWorkerReport {
        correlation_id: report_correlation_id(&worker, Some(leader_session_id)),
        workspace_id: pipe_workspace_id(
            worker.workspace_name.as_deref(),
            Some(&worker.project_path),
        ),
        worker,
        attempt,
        queued_at,
    });
    if queue.len() > PENDING_REPORT_MAX_PER_LEADER {
        let dropped_report = queue.remove(0);
        dropped.push(dropped_pending_report(
            &dropped_report,
            leader_session_id,
            "queue-overflow",
            now,
        ));
    }
    PendingEnqueueResult {
        queue_len: queue.len(),
        accepted: true,
        dropped,
    }
}

pub fn take_pending_reports(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    now: std::time::Instant,
) -> PendingReportBatch {
    let mut reports = Vec::new();
    let mut dropped = Vec::new();
    for report in map.remove(leader_session_id).unwrap_or_default() {
        if pending_report_expired(&report, now) {
            dropped.push(dropped_pending_report(
                &report,
                leader_session_id,
                "expired",
                now,
            ));
        } else {
            reports.push(report);
        }
    }
    PendingReportBatch { reports, dropped }
}

pub fn report_correlation_id(worker: &TaskBinding, leader_session_id: Option<&str>) -> String {
    let dispatch = worker
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("dispatchEnvelope"))
        .and_then(|envelope| envelope.get("taskId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&worker.id);
    format!(
        "report:{dispatch}:{}:r{}:{}:to:{}",
        worker.id,
        worker.report_revision,
        worker.status,
        leader_session_id.unwrap_or("unresolved")
    )
}

pub fn is_delivery_failure_reason(reason: &str) -> bool {
    reason != "superseded"
}

/// 丢弃该 leader 的全部排队 report，返回丢弃条数
pub fn clear_pending_reports(
    map: &mut PendingReportMap,
    leader_session_id: &str,
) -> Vec<PendingWorkerReport> {
    map.remove(leader_session_id).unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
pub enum PendingFlushAction {
    Flush,
    Clear,
    None,
}

/// 状态机跃迁 → 补投动作。不检查 from：Initializing→Idle 也必须 flush
/// （initializing 期间入队的 report 靠这次边沿投出）。
pub fn pending_flush_action(to: SessionStatus) -> PendingFlushAction {
    // WaitingInput means the agent is blocked on a user decision, not ready for a prompt.
    // Keep queued messages intact until a real Idle transition or level observation.
    match to {
        SessionStatus::Idle => PendingFlushAction::Flush,
        SessionStatus::Exited | SessionStatus::Error => PendingFlushAction::Clear,
        SessionStatus::Initializing
        | SessionStatus::Thinking
        | SessionStatus::ToolRunning
        | SessionStatus::Compacting
        | SessionStatus::WaitingInput
        | SessionStatus::Active => PendingFlushAction::None,
    }
}

pub fn pending_level_action(status: Option<SessionStatus>) -> PendingFlushAction {
    status.map_or(PendingFlushAction::Clear, pending_flush_action)
}

#[cfg(test)]
#[path = "report_queue_tests.rs"]
mod tests;
