//! worker report 投递（共享状态见 `context::CollabCtx`）：`LeaderReportResult`、投递锁、待投 worker report 队列
//! （入队 / 取出 / TTL / 丢弃事件 / 补投 / 周期扫描）、DSH leader，以及
//! `send_worker_report_to_leader_*` 的 leader 投递。
use super::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderReportResult {
    pub(super) sent: bool,
    pub(super) skip_reason: Option<String>,
    /// report 已入补投队列，leader 回到 Idle 时由引擎自动补投。
    /// false 时不序列化，保持旧 JSON 格式逐字节兼容（skill 文档匹配 skipReason 字符串）。
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub(super) queued: bool,
}

impl LeaderReportResult {
    pub(super) fn sent() -> Self {
        Self {
            sent: true,
            skip_reason: None,
            queued: false,
        }
    }

    pub(super) fn skipped(reason: impl Into<String>) -> Self {
        Self {
            sent: false,
            skip_reason: Some(reason.into()),
            queued: false,
        }
    }

    pub(super) fn queued(reason: impl Into<String>) -> Self {
        Self {
            sent: false,
            skip_reason: Some(reason.into()),
            queued: true,
        }
    }
}

/// Dependencies shared by initial worker reports and every redelivery path.
/// Keep this independent of the UI so message safety can be verified with a real queue.
// Successful report versions are idempotent while failed attempts remain retryable.
pub(super) type ReportDeliveryLocks =
    Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>;

fn report_delivery_lock(state: &CollabCtx, key: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = state
        .report_delivery_locks
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(key).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(key.to_owned(), Arc::downgrade(&lock));
    lock
}

fn report_delivery_key(worker: &TaskBinding, leader_session_id: &str) -> ReportDeliveryKey {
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

pub(super) const PENDING_REPORT_TTL_SECS: u64 = 30 * 60;
const PENDING_REPORT_MAX_PER_LEADER: usize = 32;
const PENDING_REPORT_SCAN_INTERVAL_SECS: u64 = 60;

#[derive(Debug, Clone)]
pub struct PendingWorkerReport {
    pub(super) worker: TaskBinding,
    pub(super) correlation_id: String,
    pub(super) workspace_id: String,
    pub(super) attempt: u32,
    pub(super) queued_at: std::time::Instant,
}

/// key = leader 的 PTY session_id（与 StateTransition.pty_session_id 同域）
pub type PendingReportMap = HashMap<String, Vec<PendingWorkerReport>>;

#[derive(Debug, Clone)]
pub(super) struct DroppedPendingReport {
    pub(super) report: PendingWorkerReport,
    pub(super) leader_session_id: String,
    pub(super) reason: &'static str,
    pub(super) age_secs: u64,
}

pub(super) struct PendingEnqueueResult {
    pub(super) queue_len: usize,
    pub(super) accepted: bool,
    pub(super) dropped: Vec<DroppedPendingReport>,
}

pub(super) struct PendingReportBatch {
    pub(super) reports: Vec<PendingWorkerReport>,
    pub(super) dropped: Vec<DroppedPendingReport>,
}

fn pending_report_expired(report: &PendingWorkerReport, now: std::time::Instant) -> bool {
    now.saturating_duration_since(report.queued_at).as_secs() > PENDING_REPORT_TTL_SECS
}

fn dropped_pending_report(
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
pub(super) fn enqueue_pending_report_at_attempt(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    worker: TaskBinding,
    attempt: u32,
    now: std::time::Instant,
) -> PendingEnqueueResult {
    enqueue_pending_report_with_queued_at(map, leader_session_id, worker, attempt, now, now)
}

pub(super) fn enqueue_pending_report_with_queued_at(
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

#[cfg(test)]
fn enqueue_pending_report(
    map: &mut PendingReportMap,
    leader_session_id: &str,
    worker: TaskBinding,
    now: std::time::Instant,
) -> PendingEnqueueResult {
    enqueue_pending_report_at_attempt(map, leader_session_id, worker, 0, now)
}

pub(super) fn take_pending_reports(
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

/// 在 worker metadata 上记 `reportDropped`：回执确定送不出去时的可见标记，
/// 与队列丢弃（`record_dropped_pending_reports`）同一口径。
fn mark_report_dropped(
    task_binding_service: &crate::services::TaskBindingService,
    worker: &TaskBinding,
) {
    if let Err(error) = task_binding_service.update_patch(
        &worker.id,
        serde_json::json!({ "metadata": { "reportDropped": true } }),
    ) {
        warn!(
            worker_id = %worker.id,
            %error,
            "failed to persist dropped worker report metadata"
        );
    }
}

pub(super) fn report_correlation_id(
    worker: &TaskBinding,
    leader_session_id: Option<&str>,
) -> String {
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

#[derive(Debug, Clone, Copy)]
struct ReportPipeEvent<'a> {
    leader: Option<&'a TaskBinding>,
    leader_session_id: Option<&'a str>,
    attempt: u32,
    phase: PipeEventPhase,
    summary: &'a str,
    reason: Option<&'a str>,
}

fn emit_pipe_event_once(state: &CollabCtx, spec: PipeEventSpec) {
    if spec.phase == PipeEventPhase::Failed
        && !claim_report_failure(
            &state.failed_report_events,
            &spec.correlation_id,
            spec.attempt,
        )
    {
        return;
    }
    emit_pipe_event(&state.pipe_event_service, spec);
}

fn next_report_attempt(
    state: &CollabCtx,
    worker: &TaskBinding,
    leader_session_id: &str,
    first: u32,
) -> u32 {
    let correlation = report_correlation_id(worker, Some(leader_session_id));
    let mut failed = state
        .failed_report_events
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let mut attempt = first;
    while failed.contains(&(correlation.clone(), attempt), std::time::Instant::now()) {
        let Some(next) = attempt.checked_add(1) else {
            break;
        };
        attempt = next;
    }
    attempt
}

fn claim_report_failure(
    failed_report_events: &Mutex<FailedReportCache>,
    correlation_id: &str,
    attempt: u32,
) -> bool {
    failed_report_events
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(
            (correlation_id.to_string(), attempt),
            std::time::Instant::now(),
        )
}

fn is_delivery_failure_reason(reason: &str) -> bool {
    reason != "superseded"
}

fn emit_report_pipe_event(state: &CollabCtx, worker: &TaskBinding, event: ReportPipeEvent<'_>) {
    let spec = PipeEventSpec::new(
        report_correlation_id(worker, event.leader_session_id),
        pipe_workspace_id(worker.workspace_name.as_deref(), Some(&worker.project_path)),
        PipeEventKind::Report,
        event.phase,
    )
    .attempt(event.attempt)
    .bindings(
        Some(&worker.id),
        event.leader.map(|binding| binding.id.as_str()),
    )
    .sessions(worker.session_id.as_deref(), event.leader_session_id)
    .summary(event.summary)
    .reason(event.reason);
    emit_pipe_event_once(state, spec);
}

fn record_dropped_pending_reports(
    task_binding_service: &crate::services::TaskBindingService,
    dropped: &[DroppedPendingReport],
) -> usize {
    let mut updated = 0;
    for dropped_report in dropped {
        warn!(
            worker_id = %dropped_report.report.worker.id,
            reason = dropped_report.reason,
            age_secs = dropped_report.age_secs,
            "pending worker report dropped before delivery"
        );
        if !is_delivery_failure_reason(dropped_report.reason) {
            continue;
        }
        match task_binding_service.update_patch(
            &dropped_report.report.worker.id,
            serde_json::json!({ "metadata": { "reportDropped": true } }),
        ) {
            Ok(_) => updated += 1,
            Err(error) => warn!(
                worker_id = %dropped_report.report.worker.id,
                reason = dropped_report.reason,
                age_secs = dropped_report.age_secs,
                error = %error,
                "failed to persist dropped worker report metadata"
            ),
        }
    }
    updated
}

fn emit_dropped_pending_report_events(state: &CollabCtx, dropped: &[DroppedPendingReport]) {
    for dropped_report in dropped {
        if !is_delivery_failure_reason(dropped_report.reason) {
            continue;
        }
        let report = &dropped_report.report;
        emit_pipe_event_once(
            state,
            PipeEventSpec::new(
                report.correlation_id.clone(),
                report.workspace_id.clone(),
                PipeEventKind::Report,
                PipeEventPhase::Failed,
            )
            .attempt(report.attempt)
            .bindings(Some(&report.worker.id), report.worker.parent_id.as_deref())
            .sessions(
                report.worker.session_id.as_deref(),
                Some(&dropped_report.leader_session_id),
            )
            .summary("worker report delivery failed")
            .reason(Some(dropped_report.reason)),
        );
    }
}

/// 丢弃该 leader 的全部排队 report，返回丢弃条数
fn clear_pending_reports(
    map: &mut PendingReportMap,
    leader_session_id: &str,
) -> Vec<PendingWorkerReport> {
    map.remove(leader_session_id).unwrap_or_default()
}

pub(super) fn clear_pending_reports_and_emit(
    state: &CollabCtx,
    leader_session_id: &str,
    reason: &'static str,
) -> usize {
    let reports = {
        let mut map = state
            .pending_worker_reports
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        clear_pending_reports(&mut map, leader_session_id)
    };
    let now = std::time::Instant::now();
    let dropped = reports
        .iter()
        .map(|report| dropped_pending_report(report, leader_session_id, reason, now))
        .collect::<Vec<_>>();
    record_dropped_pending_reports(&state.task_binding_service, &dropped);
    emit_dropped_pending_report_events(state, &dropped);
    dropped.len()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PendingFlushAction {
    Flush,
    Clear,
    None,
}

/// 状态机跃迁 → 补投动作。不检查 from：Initializing→Idle 也必须 flush
/// （initializing 期间入队的 report 靠这次边沿投出）。
pub(super) fn pending_flush_action(to: SessionStatus) -> PendingFlushAction {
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

fn pending_level_action(status: Option<SessionStatus>) -> PendingFlushAction {
    status.map_or(PendingFlushAction::Clear, pending_flush_action)
}

/// 补投：锁内取走队列立即放锁，逐条顺序重跑 send_worker_report_to_leader
/// （保序；期间 leader 再次变 busy 时其内部会重新入队等下次边沿）。
pub(super) async fn flush_pending_reports(state: CollabCtx, leader_session_id: String) {
    let batch = {
        let mut map = state
            .pending_worker_reports
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        take_pending_reports(&mut map, &leader_session_id, std::time::Instant::now())
    };
    record_dropped_pending_reports(&state.task_binding_service, &batch.dropped);
    emit_dropped_pending_report_events(&state, &batch.dropped);
    if batch.reports.is_empty() {
        return;
    }
    info!(
        leader_session_id,
        count = batch.reports.len(),
        "flushing pending worker reports to leader"
    );
    for report in batch.reports {
        let worker_id = report.worker.id.clone();
        let result = send_worker_report_to_leader_with_attempt_and_queued_at(
            state.clone(),
            report.worker,
            report.attempt.saturating_add(1),
            Some(report.queued_at),
        )
        .await;
        debug!(
            leader_session_id,
            worker_id,
            sent = result.sent,
            requeued = result.queued,
            skip_reason = result.skip_reason.as_deref().unwrap_or(""),
            "pending worker report flush attempt"
        );
    }
}

/// busy/initializing 入队 + 竞态双重检查：入队后 leader 可能已恰好跃迁回空闲
/// （边沿已过、无人再触发 flush），重读一次状态，空闲则立即补投。
fn read_session_status_for_automatic_submit(
    state: &CollabCtx,
    session_id: &str,
) -> std::result::Result<Option<SessionStatus>, String> {
    state
        .terminal_backend
        .backend()
        .get_session_status(session_id)
        .map(|status| {
            status.map(|status| {
                state.session_state_machine.status_for_automatic_submit(
                    session_id,
                    status.status,
                    status.last_output_at,
                )
            })
        })
        .map_err(|error| error.to_string())
}

fn enqueue_and_recheck_with_queued_at(
    state: &CollabCtx,
    leader: &TaskBinding,
    leader_session_id: &str,
    worker: &TaskBinding,
    attempt: u32,
    reason: &'static str,
    queued_at: Option<std::time::Instant>,
) -> LeaderReportResult {
    let enqueue_result = {
        let mut map = state
            .pending_worker_reports
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match queued_at {
            Some(queued_at) => enqueue_pending_report_with_queued_at(
                &mut map,
                leader_session_id,
                worker.clone(),
                attempt,
                std::time::Instant::now(),
                queued_at,
            ),
            None => enqueue_pending_report_at_attempt(
                &mut map,
                leader_session_id,
                worker.clone(),
                attempt,
                std::time::Instant::now(),
            ),
        }
    };
    if !enqueue_result.accepted {
        debug!(
            worker_id = %worker.id,
            leader_session_id,
            attempt,
            "stale pending worker report was superseded by a newer snapshot"
        );
        return LeaderReportResult::queued("superseded by newer report");
    }
    record_dropped_pending_reports(&state.task_binding_service, &enqueue_result.dropped);
    emit_dropped_pending_report_events(state, &enqueue_result.dropped);
    emit_report_pipe_event(
        state,
        worker,
        ReportPipeEvent {
            leader: Some(leader),
            leader_session_id: Some(leader_session_id),
            attempt,
            phase: PipeEventPhase::Queued,
            summary: "worker report queued",
            reason: Some(reason),
        },
    );
    info!(
        worker_id = %worker.id,
        leader_session_id,
        queue_len = enqueue_result.queue_len,
        reason,
        "worker report queued for redelivery"
    );

    let now_idle = read_session_status_for_automatic_submit(state, leader_session_id)
        .ok()
        .flatten()
        .is_some_and(|status| matches!(status, SessionStatus::Idle));
    if now_idle {
        let flush_state = state.clone();
        let sid = leader_session_id.to_string();
        tokio::spawn(flush_pending_reports(flush_state, sid));
    }

    LeaderReportResult::queued(reason)
}

pub(super) async fn scan_pending_reports_once(state: &CollabCtx) {
    let leader_session_ids = {
        let map = state
            .pending_worker_reports
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        map.iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(session_id, _)| session_id.clone())
            .collect::<Vec<_>>()
    };

    for leader_session_id in leader_session_ids {
        let sid = leader_session_id.clone();
        let status = match query_session_status_for_automatic_submit(state, &sid).await {
            Ok(status) => status,
            Err(error) => {
                warn!(
                    session_id = %leader_session_id,
                    error,
                    "pending worker report level scan could not read leader status"
                );
                continue;
            }
        };

        match pending_level_action(status) {
            PendingFlushAction::Flush => {
                flush_pending_reports(state.clone(), leader_session_id).await;
            }
            PendingFlushAction::Clear => {
                let dropped = clear_pending_reports_and_emit(
                    state,
                    &leader_session_id,
                    match status {
                        None => "leader-unavailable",
                        Some(SessionStatus::Error) => "leader-error",
                        Some(SessionStatus::Exited) => "leader-exited",
                        _ => "leader-unavailable",
                    },
                );
                if dropped > 0 {
                    warn!(
                        session_id = %leader_session_id,
                        dropped,
                        "leader session unavailable; dropped pending worker reports"
                    );
                }
            }
            PendingFlushAction::None => {}
        }
    }
}

pub(super) async fn run_pending_report_level_scan(state: CollabCtx) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(
        PENDING_REPORT_SCAN_INTERVAL_SECS,
    ));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        interval.tick().await;
        scan_pending_reports_once(&state).await;
    }
}

pub(super) fn sanitize_pty_line(input: &str, max_len: usize) -> String {
    let normalized = input.replace(['\r', '\n'], " | ");
    normalized
        .chars()
        .filter(|ch| *ch == '\t' || *ch >= ' ')
        .take(max_len)
        .collect()
}

/// dsh leader 的 session_id 前缀：`dsh:<workspaceKey>:<dshSessionId>`。
/// 与 PTY session id（UUID）从不冲突，投递侧按它分流。
pub(super) const DSH_LEADER_PREFIX: &str = "dsh:";

/// 识别「当前正在跑轮次的 dsh 会话」并编成 leader session_id。
///
/// 见 `pick_running_session` 的说明：agent 调工具的那一刻它的会话必然
/// `running: true`。多实例时逐个查，取第一个有 running 会话的实例。
pub(super) async fn resolve_dsh_leader_session(
    dsh_service: &Arc<cc_panes_core::services::DshService>,
) -> std::result::Result<String, String> {
    let instances = dsh_service.list();
    if instances.is_empty() {
        return Err("没有正在运行的 dsh 实例".to_string());
    }
    let mut errors = Vec::new();
    for instance in &instances {
        match crate::commands::dsh_workspace_sync::list_sessions(&instance.url).await {
            Ok(sessions) => {
                if let Some(session) =
                    crate::commands::dsh_workspace_sync::pick_running_session(&sessions)
                {
                    return Ok(format!(
                        "{DSH_LEADER_PREFIX}{}:{}",
                        instance.workspace_key, session.session_id
                    ));
                }
            }
            Err(e) => errors.push(format!("{}: {e}", instance.workspace_key)),
        }
    }
    if errors.is_empty() {
        Err(
            "没有任何 dsh 会话处于 running 状态（该调用必须由 dsh 会话内的 agent 发起）"
                .to_string(),
        )
    } else {
        Err(format!("查询 dsh 会话失败: {}", errors.join("; ")))
    }
}

/// 把 worker 回执投递给 dsh leader：解析实例端口 → `session.prompt`。
///
/// 实例没在跑就诚实丢弃并在 worker metadata 记 `reportDropped`（与队列 TTL
/// 过期同口径）——补投需要 dsh 生命周期事件源，超出当前批次。
async fn send_worker_report_to_dsh_leader(
    state: &CollabCtx,
    worker: &TaskBinding,
    leader: &TaskBinding,
    leader_session_id: &str,
    attempt: u32,
) -> LeaderReportResult {
    let emit = |phase: PipeEventPhase, summary: &str, reason: Option<&str>| {
        emit_report_pipe_event(
            state,
            worker,
            ReportPipeEvent {
                leader: Some(leader),
                leader_session_id: Some(leader_session_id),
                attempt,
                phase,
                summary,
                reason,
            },
        );
    };

    // 前缀已校验；剩余形如 `<workspaceKey>:<dshSessionId>`，workspaceKey
    // 本身不含冒号（目录名清洗过），从左切第一个冒号即可。
    let rest = &leader_session_id[DSH_LEADER_PREFIX.len()..];
    let Some((workspace_key, dsh_session_id)) = rest.split_once(':') else {
        warn!(
            worker_id = %worker.id,
            leader_id = %leader.id,
            session_id = %leader_session_id,
            "worker report skipped: malformed dsh leader session id"
        );
        emit(
            PipeEventPhase::Failed,
            "worker report delivery failed",
            Some("malformed dsh leader session id"),
        );
        return LeaderReportResult::skipped("malformed dsh leader session id");
    };

    // 端口每次实例启动都变，投递时实时解析，绝不缓存。
    let Some(instance) = state
        .dsh_service
        .list()
        .into_iter()
        .find(|i| i.workspace_key == workspace_key)
    else {
        warn!(
            worker_id = %worker.id,
            leader_id = %leader.id,
            workspace_key = %workspace_key,
            "worker report skipped: dsh instance not running"
        );
        emit(
            PipeEventPhase::Failed,
            "worker report delivery failed",
            Some("dsh instance not running"),
        );
        mark_report_dropped(&state.task_binding_service, worker);
        return LeaderReportResult::skipped("dsh instance not running");
    };

    let summary = worker
        .completion_summary
        .as_deref()
        .filter(|summary| !summary.trim().is_empty())
        .map(|summary| sanitize_pty_line(summary, 500))
        .unwrap_or_else(|| "(no summary)".to_string());
    let line = workflow_tools::worker_report_line(worker, &summary);

    emit(PipeEventPhase::Flowing, "worker report flowing", None);
    match crate::commands::dsh_workspace_sync::prompt_session(&instance.url, dsh_session_id, &line)
        .await
    {
        Ok(()) => {
            info!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                "worker report delivered to dsh leader session"
            );
            emit(PipeEventPhase::Delivered, "worker report delivered", None);
            state
                .sent_report_keys
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(
                    report_delivery_key(worker, leader_session_id),
                    std::time::Instant::now(),
                );
            LeaderReportResult::sent()
        }
        Err(e) => {
            warn!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                err = %e,
                "worker report skipped: dsh session.prompt failed"
            );
            emit(
                PipeEventPhase::Failed,
                "worker report delivery failed",
                Some(&format!("dsh session.prompt failed: {e}")),
            );
            mark_report_dropped(&state.task_binding_service, worker);
            LeaderReportResult::skipped(format!("dsh session.prompt failed: {e}"))
        }
    }
}

pub(super) async fn send_worker_report_to_leader_with_attempt(
    state: CollabCtx,
    worker: TaskBinding,
    attempt: u32,
) -> LeaderReportResult {
    send_worker_report_to_leader_with_attempt_and_queued_at(state, worker, attempt, None).await
}

pub(super) async fn send_worker_report_to_leader_with_attempt_and_queued_at(
    state: CollabCtx,
    worker: TaskBinding,
    attempt: u32,
    queued_at: Option<std::time::Instant>,
) -> LeaderReportResult {
    let Some(parent_id) = worker.parent_id.clone() else {
        debug!(
            worker_id = %worker.id,
            "worker report skipped: worker has no parent binding"
        );
        emit_report_pipe_event(
            &state,
            &worker,
            ReportPipeEvent {
                leader: None,
                leader_session_id: None,
                attempt,
                phase: PipeEventPhase::Failed,
                summary: "worker report delivery failed",
                reason: Some("worker has no parent"),
            },
        );
        return LeaderReportResult::skipped("worker has no parent");
    };

    let leader = match state.task_binding_service.get(&parent_id) {
        Ok(Some(leader)) => leader,
        Ok(None) => {
            warn!(
                worker_id = %worker.id,
                leader_id = %parent_id,
                "worker report skipped: leader binding not found"
            );
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: None,
                    leader_session_id: None,
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some("leader not found"),
                },
            );
            return LeaderReportResult::skipped("leader not found");
        }
        Err(e) => {
            warn!(
                worker_id = %worker.id,
                leader_id = %parent_id,
                err = %e,
                "worker report skipped: failed to load leader binding"
            );
            let reason = format!("failed to load leader: {e}");
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: None,
                    leader_session_id: None,
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some(&reason),
                },
            );
            return LeaderReportResult::skipped(reason);
        }
    };

    // Serialize initial, explicit and redelivery paths for this worker.
    let report_lock = report_delivery_lock(&state, &worker.id);
    let _report_guard = report_lock.lock().await;
    // A delayed flush must not resurrect a completion from before a newer result/attempt.
    match state.task_binding_service.get(&worker.id) {
        Ok(Some(current)) if current.report_revision > worker.report_revision => {
            // Supersession is not a transport failure. In particular, never replace an
            // already delivered old version's pipe event with a spurious Failed event.
            return LeaderReportResult::skipped("superseded by newer report revision");
        }
        Ok(Some(_)) => {}
        Ok(None) => return LeaderReportResult::skipped("worker no longer exists"),
        Err(error) => {
            return LeaderReportResult::skipped(format!("failed to read report revision: {error}"))
        }
    }
    let Some(leader_session_id) = leader.session_id.clone() else {
        warn!(
            worker_id = %worker.id,
            leader_id = %leader.id,
            "worker report skipped: leader has no session id"
        );
        emit_report_pipe_event(
            &state,
            &worker,
            ReportPipeEvent {
                leader: Some(&leader),
                leader_session_id: None,
                attempt,
                phase: PipeEventPhase::Failed,
                summary: "worker report delivery failed",
                reason: Some("leader session missing"),
            },
        );
        return LeaderReportResult::skipped("leader session missing");
    };

    let report_key = report_delivery_key(&worker, &leader_session_id);
    if state
        .sent_report_keys
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains(&report_key, std::time::Instant::now())
    {
        return LeaderReportResult::skipped("duplicate report version already delivered");
    }

    // A genuine retry after failure is a fresh pipe attempt, not the failed attempt's duplicate.
    let attempt = next_report_attempt(&state, &worker, &leader_session_id, attempt);

    // dsh leader（`dsh:<workspaceKey>:<sessionId>`）不走 PTY 链路：它没有
    // PTY 状态可查，也没有 SessionStateMachine 事件源可驱动排队补投。
    // 投递改为调它的 `session.prompt`（mode=queue，它忙时在自己侧排队）。
    if leader_session_id.starts_with(DSH_LEADER_PREFIX) {
        return send_worker_report_to_dsh_leader(
            &state,
            &worker,
            &leader,
            &leader_session_id,
            attempt,
        )
        .await;
    }

    let leader_status = match read_session_status_for_automatic_submit(&state, &leader_session_id) {
        Ok(status) => status,
        Err(e) => {
            warn!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                err = %e,
                "worker report skipped: failed to read leader session status"
            );
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: Some(&leader),
                    leader_session_id: Some(&leader_session_id),
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some(&format!("failed to read leader status: {e}")),
                },
            );
            return LeaderReportResult::skipped(format!("failed to read leader status: {}", e));
        }
    };

    let Some(leader_status) = leader_status else {
        warn!(
            worker_id = %worker.id,
            leader_id = %leader.id,
            session_id = %leader_session_id,
            "worker report skipped: leader session not found"
        );
        emit_report_pipe_event(
            &state,
            &worker,
            ReportPipeEvent {
                leader: Some(&leader),
                leader_session_id: Some(&leader_session_id),
                attempt,
                phase: PipeEventPhase::Failed,
                summary: "worker report delivery failed",
                reason: Some("leader session not found"),
            },
        );
        return LeaderReportResult::skipped("leader session not found");
    };

    match leader_status {
        SessionStatus::Idle => {}
        SessionStatus::WaitingInput => {
            // WaitingInput denotes a permission or question dialog, not a free composer.
            // Preserve the report until Idle instead of injecting text/Enter into that dialog.
            return enqueue_and_recheck_with_queued_at(
                &state,
                &leader,
                &leader_session_id,
                &worker,
                attempt,
                "leader waiting for user input",
                queued_at,
            );
        }
        status @ (SessionStatus::Thinking
        | SessionStatus::ToolRunning
        | SessionStatus::Compacting
        | SessionStatus::Active) => {
            debug_assert!(status.is_busy());
            debug!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                status = ?status,
                "worker report queued: leader is busy"
            );
            return enqueue_and_recheck_with_queued_at(
                &state,
                &leader,
                &leader_session_id,
                &worker,
                attempt,
                "leader busy",
                queued_at,
            );
        }
        SessionStatus::Initializing => {
            debug!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                "worker report queued: leader session is initializing"
            );
            return enqueue_and_recheck_with_queued_at(
                &state,
                &leader,
                &leader_session_id,
                &worker,
                attempt,
                "leader session initializing",
                queued_at,
            );
        }
        SessionStatus::Error => {
            let dropped =
                clear_pending_reports_and_emit(&state, &leader_session_id, "leader-error");
            warn!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                dropped_pending = dropped,
                "worker report skipped: leader session is in error state"
            );
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: Some(&leader),
                    leader_session_id: Some(&leader_session_id),
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some("leader session error"),
                },
            );
            return LeaderReportResult::skipped("leader session error");
        }
        SessionStatus::Exited => {
            let dropped =
                clear_pending_reports_and_emit(&state, &leader_session_id, "leader-exited");
            warn!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                dropped_pending = dropped,
                "worker report skipped: leader session exited"
            );
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: Some(&leader),
                    leader_session_id: Some(&leader_session_id),
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some("leader session exited"),
                },
            );
            return LeaderReportResult::skipped("leader session exited");
        }
    }

    let summary = worker
        .completion_summary
        .as_deref()
        .filter(|summary| !summary.trim().is_empty())
        .map(|summary| sanitize_pty_line(summary, 500))
        .unwrap_or_else(|| "(no summary)".to_string());
    let line = workflow_tools::worker_report_line(&worker, &summary);

    emit_report_pipe_event(
        &state,
        &worker,
        ReportPipeEvent {
            leader: Some(&leader),
            leader_session_id: Some(&leader_session_id),
            attempt,
            phase: PipeEventPhase::Flowing,
            summary: "worker report flowing",
            reason: None,
        },
    );
    match submit_text_to_session(state.terminal_backend.backend(), &leader_session_id, &line).await
    {
        Ok(()) => {
            info!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                "worker report sent to leader"
            );
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: Some(&leader),
                    leader_session_id: Some(&leader_session_id),
                    attempt,
                    phase: PipeEventPhase::Delivered,
                    summary: "worker report delivered",
                    reason: None,
                },
            );
            state
                .sent_report_keys
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(report_key, std::time::Instant::now());
            LeaderReportResult::sent()
        }
        Err(e) => {
            warn!(
                worker_id = %worker.id,
                leader_id = %leader.id,
                session_id = %leader_session_id,
                err = %e,
                "worker report failed to submit to leader"
            );
            let reason = format!("submit failed: {e}");
            emit_report_pipe_event(
                &state,
                &worker,
                ReportPipeEvent {
                    leader: Some(&leader),
                    leader_session_id: Some(&leader_session_id),
                    attempt,
                    phase: PipeEventPhase::Failed,
                    summary: "worker report delivery failed",
                    reason: Some(&reason),
                },
            );
            LeaderReportResult::skipped(reason)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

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
    fn superseded_pending_report_is_not_delivery_failure() {
        assert!(!is_delivery_failure_reason("superseded"));
        assert!(is_delivery_failure_reason("expired"));
        assert!(is_delivery_failure_reason("leader-exited"));

        let db = Arc::new(
            cc_panes_core::repository::Database::new_fallback().expect("fallback database"),
        );
        let service = crate::services::TaskBindingService::new(Arc::new(
            cc_panes_core::repository::TaskBindingRepository::new(db),
        ));
        let worker = service
            .create(crate::models::task_binding::CreateTaskBindingRequest {
                title: "worker".to_string(),
                role: Some(crate::models::task_binding::TaskBindingRole::Worker),
                parent_id: Some("leader-1".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some("worker-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: None,
                cli_tool: Some("codex".to_string()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "kept": true })),
            })
            .expect("create worker binding");
        let now = std::time::Instant::now();
        let mut map = PendingReportMap::new();
        enqueue_pending_report(&mut map, "leader-s", worker.clone(), now);
        let mut updated = worker.clone();
        updated.completion_summary = Some("newer".to_string());
        updated.report_revision += 1;
        let result = enqueue_pending_report(&mut map, "leader-s", updated, now);
        assert_eq!(record_dropped_pending_reports(&service, &result.dropped), 0);
        let persisted = service
            .get(&worker.id)
            .expect("load binding")
            .expect("binding exists");
        assert_eq!(persisted.metadata.expect("metadata")["kept"], true);
        assert!(!is_delivery_failure_reason("superseded"));
    }

    #[test]
    fn report_failure_event_claim_is_idempotent_by_correlation_and_attempt() {
        let failures = Mutex::new(FailedReportCache::default());
        assert!(claim_report_failure(&failures, "correlation-1", 3));
        assert!(!claim_report_failure(&failures, "correlation-1", 3));
        assert!(claim_report_failure(&failures, "correlation-1", 4));
        assert!(claim_report_failure(&failures, "correlation-2", 3));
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
    fn ttl_drop_during_enqueue_is_persisted_in_worker_metadata() {
        use crate::models::task_binding::{CreateTaskBindingRequest, TaskBindingRole};

        let db = Arc::new(
            cc_panes_core::repository::Database::new_fallback().expect("fallback database"),
        );
        let service = crate::services::TaskBindingService::new(Arc::new(
            cc_panes_core::repository::TaskBindingRepository::new(db),
        ));
        let worker = service
            .create(CreateTaskBindingRequest {
                title: "worker".to_string(),
                role: Some(TaskBindingRole::Worker),
                parent_id: Some("leader-1".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: None,
                session_id: Some("worker-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: None,
                cli_tool: Some("codex".to_string()),
                worker_kind: None,
                metadata: Some(serde_json::json!({ "kept": true })),
            })
            .expect("create worker binding");
        let now = std::time::Instant::now();
        let mut map = PendingReportMap::new();
        enqueue_pending_report(&mut map, "leader-s", worker.clone(), now);
        let later = now + std::time::Duration::from_secs(PENDING_REPORT_TTL_SECS + 1);

        let result = enqueue_pending_report(&mut map, "leader-s", worker.clone(), later);
        assert_eq!(record_dropped_pending_reports(&service, &result.dropped), 1);
        assert_eq!(result.queue_len, 1);

        let persisted = service
            .get(&worker.id)
            .expect("load binding")
            .expect("binding exists");
        let metadata = persisted.metadata.expect("metadata");
        assert_eq!(metadata["kept"], true);
        assert_eq!(metadata["reportDropped"], true);
    }

    #[test]
    fn level_scan_uses_automatic_submit_status_and_flushes_once() {
        let state_machine = cc_panes_core::services::SessionStateMachine::new();
        let sid = "leader-stale";
        state_machine.on_event(
            sid,
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let snapshot = state_machine.snapshot(sid).expect("state entry");
        let query_time = snapshot.last_hook_event_at
            + std::time::Duration::from_secs(
                cc_panes_core::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
            );
        let effective = state_machine.status_for_automatic_submit_at(
            sid,
            SessionStatus::Idle,
            true,
            query_time,
        );
        assert_eq!(
            pending_level_action(Some(effective)),
            PendingFlushAction::Flush
        );

        let now = std::time::Instant::now();
        let map = Arc::new(Mutex::new(PendingReportMap::new()));
        enqueue_pending_report(
            &mut map.lock().expect("queue lock"),
            sid,
            test_pending_report_worker("worker-once"),
            now,
        );

        let take = |map: Arc<Mutex<PendingReportMap>>| {
            std::thread::spawn(move || {
                take_pending_reports(&mut map.lock().expect("queue lock"), sid, now)
                    .reports
                    .len()
            })
        };
        let edge = take(map.clone());
        let level = take(map);
        assert_eq!(
            edge.join().expect("edge trigger") + level.join().expect("level trigger"),
            1
        );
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
    fn leader_report_result_serialization_keeps_legacy_format() {
        let sent = serde_json::to_string(&LeaderReportResult::sent()).unwrap();
        assert!(!sent.contains("queued"));

        let skipped = serde_json::to_string(&LeaderReportResult::skipped("leader busy")).unwrap();
        assert!(!skipped.contains("queued"));
        assert!(skipped.contains("\"skipReason\":\"leader busy\""));

        let queued = serde_json::to_string(&LeaderReportResult::queued("leader busy")).unwrap();
        assert!(queued.contains("\"queued\":true"));
        assert!(queued.contains("\"skipReason\":\"leader busy\""));
    }

    #[test]
    fn test_sanitize_pty_line_replaces_line_breaks_and_controls() {
        let sanitized = sanitize_pty_line("done\nline\rmore\x1b[31m", 500);

        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\n'));
        assert!(sanitized.chars().all(|ch| ch == '\t' || ch >= ' '));
        assert_eq!(sanitized, "done | line | more[31m");
    }

    #[test]
    fn test_sanitize_pty_line_truncates_to_max_chars() {
        let input = "a".repeat(600);
        let sanitized = sanitize_pty_line(&input, 500);

        assert_eq!(sanitized.chars().count(), 500);
    }

    // ---- docs/121 3.2 特征测试：队列纯逻辑搬进 core 之前锁住现状 ----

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
}
