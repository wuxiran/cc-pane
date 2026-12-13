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
#[derive(Debug, Clone)]
pub struct PendingWorkerReport {
    pub(crate) worker: TaskBinding,
    pub(crate) correlation_id: String,
    pub(crate) workspace_id: String,
    pub(crate) attempt: u32,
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
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::models::task_binding::TaskBindingStatus;

    #[test]
    fn pending_report_enqueue_dedupes_by_worker_id_keeping_latest() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w1"), now);
        let mut updated = test_pending_report_worker("w1");
        updated.completion_summary = Some("newer".to_string());
        updated.report_revision += 1;
        let result = enqueue_pending_report(&mut map, "leader-s", updated, now);

        assert_eq!(result.queue_len, 1);
        assert_eq!(result.dropped.len(), 1);
        assert_eq!(result.dropped[0].reason, "superseded");
        assert_eq!(result.dropped[0].report.worker.id, "w1");
        let queue = map.get("leader-s").expect("queue exists");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].worker.completion_summary.as_deref(), Some("newer"));
    }

    #[test]
    fn stale_flush_requeue_does_not_replace_newer_worker_snapshot() {
        let mut map = PendingReportMap::new();
        let first_queued_at = std::time::Instant::now();
        enqueue_pending_report_at_attempt(
            &mut map,
            "leader-s",
            test_pending_report_worker("w1"),
            1,
            first_queued_at,
        );
        let batch = take_pending_reports(&mut map, "leader-s", first_queued_at);
        let newer_queued_at = first_queued_at + std::time::Duration::from_secs(1);
        let mut newer = test_pending_report_worker("w1");
        newer.completion_summary = Some("newer".to_string());
        newer.report_revision += 1;
        let newer_result =
            enqueue_pending_report_at_attempt(&mut map, "leader-s", newer, 2, newer_queued_at);
        assert!(newer_result.accepted);

        let stale_result = enqueue_pending_report_with_queued_at(
            &mut map,
            "leader-s",
            batch.reports[0].worker.clone(),
            2,
            newer_queued_at,
            batch.reports[0].queued_at,
        );
        assert!(!stale_result.accepted);
        assert!(stale_result.dropped.is_empty());
        let queue = map.get("leader-s").expect("newer queue remains");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].worker.completion_summary.as_deref(), Some("newer"));
        assert_eq!(queue[0].queued_at, newer_queued_at);
    }

    #[test]
    fn pending_report_drop_reasons_preserve_report_identity() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        let mut first = test_pending_report_worker("w1");
        first.workspace_name = Some("workspace-a".to_string());
        first.metadata = Some(serde_json::json!({
            "dispatchEnvelope": { "taskId": "correlation-1" }
        }));
        let first_result =
            enqueue_pending_report_at_attempt(&mut map, "leader-s", first.clone(), 7, now);
        assert!(first_result.dropped.is_empty());

        let first_correlation = report_correlation_id(&first, Some("leader-s"));
        let mut next = first;
        next.report_revision += 1;
        let second_result = enqueue_pending_report_at_attempt(&mut map, "leader-s", next, 8, now);
        assert_eq!(second_result.dropped.len(), 1);
        let superseded = &second_result.dropped[0];
        assert_eq!(superseded.reason, "superseded");
        assert_eq!(superseded.report.correlation_id, first_correlation);
        assert_eq!(superseded.report.workspace_id, "workspace-a");
        assert_eq!(superseded.report.attempt, 7);
        assert_eq!(
            superseded.report.worker.parent_id.as_deref(),
            Some("leader-1")
        );
        assert_eq!(
            superseded.report.worker.session_id.as_deref(),
            Some("session-w1")
        );

        let mut overflow_map = PendingReportMap::new();
        for index in 0..=PENDING_REPORT_MAX_PER_LEADER {
            enqueue_pending_report_at_attempt(
                &mut overflow_map,
                "leader-s",
                test_pending_report_worker(&format!("w{index}")),
                index as u32,
                now,
            );
        }
        let overflow = overflow_map
            .get("leader-s")
            .expect("overflow queue")
            .first()
            .expect("queue remains");
        assert_eq!(overflow.worker.id, "w1");
        let dropped = enqueue_pending_report_at_attempt(
            &mut overflow_map,
            "leader-s",
            test_pending_report_worker("w-final"),
            99,
            now,
        );
        assert_eq!(dropped.dropped.len(), 1);
        assert_eq!(dropped.dropped[0].reason, "queue-overflow");
        assert_eq!(dropped.dropped[0].report.worker.id, "w1");
        assert_eq!(dropped.dropped[0].report.attempt, 1);
    }

    #[test]
    fn pending_report_enqueue_drops_oldest_over_limit() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        for index in 0..=PENDING_REPORT_MAX_PER_LEADER {
            enqueue_pending_report(
                &mut map,
                "leader-s",
                test_pending_report_worker(&format!("w{index}")),
                now,
            );
        }
        let queue = map.get("leader-s").expect("queue exists");
        assert_eq!(queue.len(), PENDING_REPORT_MAX_PER_LEADER);
        // 最老的 w0 被丢弃
        assert!(queue.iter().all(|report| report.worker.id != "w0"));
    }

    #[test]
    fn pending_report_take_filters_expired_and_removes_key() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w1"), now);
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w2"), now);
        // 用"未来的 now"制造过期（往 Instant 加时长总是安全；往回减在 CI
        // 新虚拟机上会因 uptime 不足而下溢 panic）。w2 的入队时间也前移，
        // 使其在 later 时刻仍未过期。
        let later = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS + 1);
        map.get_mut("leader-s").unwrap()[1].queued_at = now + std::time::Duration::from_secs(2);

        let batch = take_pending_reports(&mut map, "leader-s", later);
        assert_eq!(batch.reports.len(), 1);
        assert_eq!(batch.reports[0].worker.id, "w2");
        assert_eq!(batch.dropped.len(), 1);
        assert_eq!(batch.dropped[0].report.worker.id, "w1");
        assert!(batch.dropped[0].age_secs > PENDING_REPORT_TTL_SECS);
        assert!(!map.contains_key("leader-s"));

        // 空 map 再取
        assert!(take_pending_reports(&mut map, "leader-s", later)
            .reports
            .is_empty());
    }

    #[test]
    fn pending_report_clear_returns_dropped_count() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w1"), now);
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w2"), now);

        let dropped = clear_pending_reports(&mut map, "leader-s");
        assert_eq!(dropped.len(), 2);
        assert_eq!(clear_pending_reports(&mut map, "leader-s").len(), 0);
    }

    #[test]
    fn test_pending_flush_action_covers_all_statuses() {
        assert_eq!(pending_level_action(None), PendingFlushAction::Clear);
        let cases = [
            (SessionStatus::Idle, PendingFlushAction::Flush),
            (SessionStatus::WaitingInput, PendingFlushAction::None),
            (SessionStatus::Exited, PendingFlushAction::Clear),
            (SessionStatus::Error, PendingFlushAction::Clear),
            (SessionStatus::Initializing, PendingFlushAction::None),
            (SessionStatus::Thinking, PendingFlushAction::None),
            (SessionStatus::ToolRunning, PendingFlushAction::None),
            (SessionStatus::Compacting, PendingFlushAction::None),
            (SessionStatus::Active, PendingFlushAction::None),
        ];
        for (status, expected) in cases {
            assert_eq!(pending_flush_action(status), expected, "status {status:?}");
        }
    }

    #[test]
    fn report_correlation_id_format_prefers_dispatch_task_and_marks_unresolved_leader() {
        let mut worker = test_pending_report_worker("w1");
        assert_eq!(
            report_correlation_id(&worker, Some("leader-s")),
            "report:w1:w1:r0:completed:to:leader-s"
        );
        worker.report_revision = 3;
        worker.status = TaskBindingStatus::Failed;
        worker.metadata = Some(serde_json::json!({
            "dispatchEnvelope": { "taskId": "task-9" }
        }));
        assert_eq!(
            report_correlation_id(&worker, None),
            "report:task-9:w1:r3:failed:to:unresolved"
        );
        // taskId 不是字符串时退回 worker id。
        worker.metadata = Some(serde_json::json!({
            "dispatchEnvelope": { "taskId": 42 }
        }));
        assert_eq!(
            report_correlation_id(&worker, Some("l")),
            "report:w1:w1:r3:failed:to:l"
        );
    }

    #[test]
    fn pipe_workspace_id_prefers_non_blank_workspace_then_project_then_unknown() {
        assert_eq!(pipe_workspace_id(Some("ws"), Some("D:/repo")), "ws");
        assert_eq!(pipe_workspace_id(Some("  "), Some("D:/repo")), "D:/repo");
        assert_eq!(pipe_workspace_id(None, Some("D:/repo")), "D:/repo");
        assert_eq!(pipe_workspace_id(Some(""), None), "unknown");
        assert_eq!(pipe_workspace_id(None, None), "unknown");
    }

    #[test]
    fn pending_report_carries_correlation_and_workspace_identity() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        let mut worker = test_pending_report_worker("w1");
        worker.workspace_name = Some(" ".to_string());
        enqueue_pending_report_at_attempt(&mut map, "leader-s", worker.clone(), 4, now);
        let queued = &map["leader-s"][0];
        assert_eq!(
            queued.correlation_id,
            report_correlation_id(&worker, Some("leader-s"))
        );
        assert_eq!(queued.workspace_id, "D:/repo");
        assert_eq!(queued.attempt, 4);
        assert_eq!(queued.queued_at, now);
    }

    #[test]
    fn pending_report_ttl_is_strictly_greater_than_ttl_secs() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w1"), now);
        let at_ttl = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS);
        let kept = take_pending_reports(&mut map, "leader-s", at_ttl);
        assert_eq!(kept.reports.len(), 1);
        assert!(kept.dropped.is_empty());

        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w1"), now);
        let past_ttl = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS + 1);
        let expired = take_pending_reports(&mut map, "leader-s", past_ttl);
        assert!(expired.reports.is_empty());
        assert_eq!(expired.dropped.len(), 1);
        assert_eq!(expired.dropped[0].reason, "expired");
        assert_eq!(expired.dropped[0].leader_session_id, "leader-s");
        assert_eq!(expired.dropped[0].age_secs, PENDING_REPORT_TTL_SECS + 1);
    }

    #[test]
    fn pending_report_enqueue_prunes_expired_reports_of_other_workers() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("old"), now);
        let later = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS + 1);
        let result = enqueue_pending_report(
            &mut map,
            "leader-s",
            test_pending_report_worker("new"),
            later,
        );
        assert!(result.accepted);
        assert_eq!(result.queue_len, 1);
        assert_eq!(result.dropped.len(), 1);
        assert_eq!(result.dropped[0].reason, "expired");
        assert_eq!(result.dropped[0].report.worker.id, "old");
        assert_eq!(map["leader-s"][0].worker.id, "new");
    }

    #[test]
    fn older_report_revision_is_rejected_without_touching_the_queue() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        let mut newer = test_pending_report_worker("w1");
        newer.report_revision = 2;
        newer.completion_summary = Some("newer".to_string());
        enqueue_pending_report(&mut map, "leader-s", newer, now);
        let mut older = test_pending_report_worker("w1");
        older.report_revision = 1;
        let later = now + std::time::Duration::from_secs(1);
        let result = enqueue_pending_report_at_attempt(&mut map, "leader-s", older, 9, later);
        assert!(!result.accepted);
        assert!(result.dropped.is_empty());
        assert_eq!(result.queue_len, 1);
        let queued = &map["leader-s"][0];
        assert_eq!(queued.worker.report_revision, 2);
        assert_eq!(queued.worker.completion_summary.as_deref(), Some("newer"));
        assert_eq!(queued.attempt, 0);
    }

    #[test]
    fn same_revision_same_status_keeps_first_body_and_ttl_and_raises_attempt_only() {
        let mut map = PendingReportMap::new();
        let first_at = std::time::Instant::now();
        let mut first = test_pending_report_worker("w1");
        first.completion_summary = Some("first".to_string());
        enqueue_pending_report_at_attempt(&mut map, "leader-s", first, 2, first_at);

        let later = first_at + std::time::Duration::from_secs(5);
        let mut second = test_pending_report_worker("w1");
        second.completion_summary = Some("second".to_string());
        let result = enqueue_pending_report_at_attempt(&mut map, "leader-s", second, 5, later);
        assert!(result.accepted);
        assert!(result.dropped.is_empty());
        let queued = &map["leader-s"][0];
        assert_eq!(queued.worker.completion_summary.as_deref(), Some("first"));
        assert_eq!(queued.queued_at, first_at);
        assert_eq!(queued.attempt, 5);

        // 较低的 attempt 不会把计数调回去。
        let third = test_pending_report_worker("w1");
        enqueue_pending_report_at_attempt(&mut map, "leader-s", third, 1, later);
        assert_eq!(map["leader-s"][0].attempt, 5);
        assert_eq!(map["leader-s"].len(), 1);
    }

    #[test]
    fn same_revision_status_change_supersedes_unless_snapshot_is_older() {
        let mut map = PendingReportMap::new();
        let t0 = std::time::Instant::now();
        let t1 = t0 + std::time::Duration::from_secs(10);
        let t2 = t0 + std::time::Duration::from_secs(20);
        enqueue_pending_report_with_queued_at(
            &mut map,
            "leader-s",
            test_pending_report_worker("w1"),
            1,
            t1,
            t1,
        );

        // 同版本、状态不同、入队时间更早：拒收，原条目不动。
        let mut failed_older = test_pending_report_worker("w1");
        failed_older.status = TaskBindingStatus::Failed;
        let rejected =
            enqueue_pending_report_with_queued_at(&mut map, "leader-s", failed_older, 3, t2, t0);
        assert!(!rejected.accepted);
        assert!(rejected.dropped.is_empty());
        assert_eq!(
            map["leader-s"][0].worker.status,
            TaskBindingStatus::Completed
        );
        assert_eq!(map["leader-s"][0].attempt, 1);

        // 同版本、状态不同、入队时间不早于原条目：取代原条目。
        let mut failed_newer = test_pending_report_worker("w1");
        failed_newer.status = TaskBindingStatus::Failed;
        let replaced =
            enqueue_pending_report_with_queued_at(&mut map, "leader-s", failed_newer, 3, t2, t1);
        assert!(replaced.accepted);
        assert_eq!(replaced.dropped.len(), 1);
        assert_eq!(replaced.dropped[0].reason, "superseded");
        assert_eq!(
            replaced.dropped[0].report.worker.status,
            TaskBindingStatus::Completed
        );
        assert_eq!(map["leader-s"].len(), 1);
        assert_eq!(map["leader-s"][0].worker.status, TaskBindingStatus::Failed);
        assert_eq!(map["leader-s"][0].attempt, 3);
        assert_eq!(map["leader-s"][0].queued_at, t1);
    }

    #[test]
    fn pending_report_queues_are_isolated_per_leader_session() {
        let mut map = PendingReportMap::new();
        let now = std::time::Instant::now();
        enqueue_pending_report(&mut map, "leader-a", test_pending_report_worker("w1"), now);
        enqueue_pending_report(&mut map, "leader-b", test_pending_report_worker("w1"), now);
        let batch = take_pending_reports(&mut map, "leader-a", now);
        assert_eq!(batch.reports.len(), 1);
        assert_eq!(map["leader-b"].len(), 1);
        assert_eq!(
            map["leader-b"][0].correlation_id,
            "report:w1:w1:r0:completed:to:leader-b"
        );
        assert_eq!(clear_pending_reports(&mut map, "leader-b").len(), 1);
        assert!(map.is_empty());
    }

    #[test]
    fn report_delivery_key_is_worker_revision_status_and_leader_session() {
        let mut worker = test_pending_report_worker("w1");
        worker.report_revision = 7;
        worker.status = TaskBindingStatus::Failed;
        assert_eq!(
            report_delivery_key(&worker, "leader-s"),
            ReportDeliveryKey {
                worker_id: "w1".to_string(),
                report_revision: 7,
                status: "failed".to_string(),
                leader_session_id: "leader-s".to_string(),
            }
        );
    }

    /// 补投 report 的寿命与上限按字面值锁住（不经常量）：30 分钟（含整 30 分钟那一刻），
    /// 每个 leader 32 条，溢出丢最老的。改动要同步 skill 文档与用户可见的 `reportDropped` 语义。
    #[test]
    fn pending_report_lifetime_and_cap_match_the_contract() {
        let now = std::time::Instant::now();
        let mut map = PendingReportMap::new();
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w"), now);
        let kept = take_pending_reports(
            &mut map,
            "leader-s",
            now + std::time::Duration::from_secs(1_800),
        );
        assert_eq!(kept.reports.len(), 1);
        enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w"), now);
        let gone = take_pending_reports(
            &mut map,
            "leader-s",
            now + std::time::Duration::from_secs(1_801),
        );
        assert!(gone.reports.is_empty());
        assert_eq!(gone.dropped[0].reason, "expired");

        for index in 0..32 {
            let result = enqueue_pending_report(
                &mut map,
                "leader-s",
                test_pending_report_worker(&format!("w{index}")),
                now,
            );
            assert!(result.dropped.is_empty(), "{index}");
        }
        assert_eq!(map["leader-s"].len(), 32);
        let overflow =
            enqueue_pending_report(&mut map, "leader-s", test_pending_report_worker("w32"), now);
        assert_eq!(overflow.queue_len, 32);
        assert_eq!(overflow.dropped.len(), 1);
        assert_eq!(overflow.dropped[0].reason, "queue-overflow");
        assert_eq!(overflow.dropped[0].report.worker().id, "w0");
    }
}
