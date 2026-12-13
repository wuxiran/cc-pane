//! leader directive 补投队列（共享状态见 `context::CollabCtx`）：待投 directive 的入队 / 取出 / 过期清理、
//! 投递（立即 / 排队 / 状态跃迁补投 / 周期扫描）与 send_to_worker 目标解析。
use super::*;

// ============ leader directive 补投队列 ============

const PENDING_DIRECTIVE_TTL_SECS: u64 = 30 * 60;
pub(super) const PENDING_DIRECTIVE_MAX_PER_SESSION: usize = 32;
const PENDING_DIRECTIVE_SCAN_INTERVAL_SECS: u64 = 60;
const DIRECTIVE_EVENT_MAX_ITEMS: usize = 100;

// Weak entries cannot keep old worker sessions alive after all in-flight sends finish.
pub(super) type DirectiveDeliveryLocks =
    Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>;

pub(super) fn directive_delivery_lock(
    runtime: &CollabCtx,
    session_id: &str,
) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = runtime
        .directive_delivery_locks
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(session_id).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
    lock
}

#[derive(Debug, Clone)]
pub(super) struct DirectiveTarget {
    pub(super) worker_binding_id: String,
    pub(super) session_id: Option<String>,
    pub(super) project_path: String,
}

/// 补投队列里一条消息的来源类别。两类共用同一条「忙时排队、空闲补投」引擎，
/// 只在投递文本前缀与 leader 元数据记账上有区别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectiveKind {
    /// send_to_worker：leader → 已登记 worker，文本带 `[leader-directive]` 前缀，
    /// 事件记进 leader TaskBinding 的 `directiveEvents`。
    LeaderDirective,
    /// message_tab：按 tabId 寻址的跨面板消息。来源头已由调用方拼进 `message`，
    /// 无 TaskBinding 可记账（两个 binding id 均为空串），寻址信息在 `tab_route`。
    TabMessage,
}

/// TabMessage 的寻址与回执信息：目标会话终止/不存在时按 `tab_id` 重新解析转投，
/// 仍投不了就给发送方 tab 回投一条「未送达」说明（见 `tab_message_recovery`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TabMessageRoute {
    /// 目标标签（跨重启稳定）
    pub(super) tab_id: String,
    /// 发送方标签；未知时未送达只能打 warn 日志
    pub(super) sender_tab_id: Option<String>,
    /// 发送时发送方所在会话：provenance 解析不到发送方 tab 时的兜底回执地址
    pub(super) sender_session_id: Option<String>,
    /// 已转投次数（有上限，防来回弹）
    pub(super) reroutes: u8,
    /// 本条就是「未送达」回执：自身再失败只记日志，不再回执
    pub(super) notice: bool,
}

#[derive(Debug, Clone)]
pub struct PendingDirective {
    pub(super) id: String,
    pub(super) kind: DirectiveKind,
    pub(super) leader_binding_id: String,
    pub(super) worker_binding_id: String,
    pub(super) worker_session_id: String,
    pub(super) workspace_id: String,
    pub(super) message: String,
    pub(super) submit: bool,
    pub(super) attempt: u32,
    pub(super) queued_at: std::time::Instant,
    /// 仅 TabMessage 有值
    pub(super) tab_route: Option<TabMessageRoute>,
}

/// 通用目标 session 队列；角色和授权规则不进入存储层。
pub type PendingDirectiveMap = HashMap<String, Vec<PendingDirective>>;

/// 管道事件里的 (from, to) binding；tab 消息没有 TaskBinding，空串一律不上报。
fn directive_binding_ids(directive: &PendingDirective) -> (Option<&str>, Option<&str>) {
    fn non_empty(value: &str) -> Option<&str> {
        (!value.is_empty()).then_some(value)
    }
    (
        non_empty(&directive.leader_binding_id),
        non_empty(&directive.worker_binding_id),
    )
}

#[derive(Debug)]
pub(super) struct DiscardedDirective {
    pub(super) directive: PendingDirective,
    pub(super) reason: &'static str,
}

pub(super) struct DirectiveEnqueueResult {
    pub(super) queue_len: usize,
    pub(super) discarded: Vec<DiscardedDirective>,
}

struct PendingDirectiveBatch {
    directives: Vec<PendingDirective>,
    discarded: Vec<DiscardedDirective>,
}

fn pending_directive_expired(directive: &PendingDirective, now: std::time::Instant) -> bool {
    now.saturating_duration_since(directive.queued_at).as_secs() > PENDING_DIRECTIVE_TTL_SECS
}

/// Independent message IDs are FIFO. A repeated internal delivery ID retains its
/// original position, content and TTL; another call, even with equal text, is a new message.
/// TTL pruning and the bounded oldest-first overflow policy remain unchanged.
pub(super) fn enqueue_pending_directive(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    directive: PendingDirective,
    now: std::time::Instant,
) -> DirectiveEnqueueResult {
    let queue = map.entry(target_session_id.to_string()).or_default();
    let mut discarded = Vec::new();
    queue.retain(|queued| {
        let reason = if pending_directive_expired(queued, now) {
            Some("expired")
        } else {
            None
        };
        if let Some(reason) = reason {
            discarded.push(DiscardedDirective {
                directive: queued.clone(),
                reason,
            });
            false
        } else {
            true
        }
    });
    if let Some(existing) = queue.iter_mut().find(|queued| queued.id == directive.id) {
        existing.attempt = existing.attempt.max(directive.attempt);
        return DirectiveEnqueueResult {
            queue_len: queue.len(),
            discarded,
        };
    }
    // 上限按类别分开计数：tab 消息再多也挤不掉 leader 指令，反之亦然。
    let kind = directive.kind;
    queue.push(directive);
    if queue.iter().filter(|queued| queued.kind == kind).count() > PENDING_DIRECTIVE_MAX_PER_SESSION
    {
        if let Some(oldest) = queue.iter().position(|queued| queued.kind == kind) {
            discarded.push(DiscardedDirective {
                directive: queue.remove(oldest),
                reason: "queue-overflow",
            });
        }
    }
    DirectiveEnqueueResult {
        queue_len: queue.len(),
        discarded,
    }
}

fn take_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    now: std::time::Instant,
) -> PendingDirectiveBatch {
    let mut directives = Vec::new();
    let mut discarded = Vec::new();
    for directive in map.remove(target_session_id).unwrap_or_default() {
        if pending_directive_expired(&directive, now) {
            discarded.push(DiscardedDirective {
                directive,
                reason: "expired",
            });
        } else {
            directives.push(directive);
        }
    }
    PendingDirectiveBatch {
        directives,
        discarded,
    }
}

fn clear_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
) -> Vec<PendingDirective> {
    map.remove(target_session_id).unwrap_or_default()
}

fn prune_expired_pending_directives(
    map: &mut PendingDirectiveMap,
    target_session_id: &str,
    now: std::time::Instant,
) -> Vec<DiscardedDirective> {
    let mut discarded = Vec::new();
    let remove_key = {
        let Some(queue) = map.get_mut(target_session_id) else {
            return discarded;
        };
        queue.retain(|directive| {
            if pending_directive_expired(directive, now) {
                discarded.push(DiscardedDirective {
                    directive: directive.clone(),
                    reason: "expired",
                });
                false
            } else {
                true
            }
        });
        queue.is_empty()
    };
    if remove_key {
        map.remove(target_session_id);
    }
    discarded
}

fn directive_message_preview(message: &str) -> String {
    message.chars().take(2_000).collect()
}

fn record_directive_event(
    runtime: &CollabCtx,
    directive: &PendingDirective,
    event_type: &str,
    reason: Option<&str>,
) {
    // tab 消息没有 leader TaskBinding 可记账：落日志，未送达的补救由
    // tab_message_recovery 负责（转投 / 回执发送方）。
    if directive.kind == DirectiveKind::TabMessage {
        log_tab_message_event(directive, event_type, reason);
        return;
    }
    let mut event = serde_json::json!({
        "type": event_type,
        "directiveId": directive.id,
        "workerBindingId": directive.worker_binding_id,
        "workerSessionId": directive.worker_session_id,
        "submit": directive.submit,
        "message": directive_message_preview(&directive.message),
        "at": chrono::Utc::now().to_rfc3339(),
    });
    if let Some(reason) = reason {
        event["reason"] = serde_json::Value::String(reason.to_string());
    }
    if let Err(error) = runtime.task_binding_service.append_metadata_array_item(
        &directive.leader_binding_id,
        "directiveEvents",
        event,
        DIRECTIVE_EVENT_MAX_ITEMS,
    ) {
        warn!(
            leader_id = %directive.leader_binding_id,
            directive_id = %directive.id,
            error = %error,
            "failed to persist leader directive event"
        );
    }
}

fn log_tab_message_event(directive: &PendingDirective, event_type: &str, reason: Option<&str>) {
    let tab_id = directive
        .tab_route
        .as_ref()
        .map(|route| route.tab_id.as_str())
        .unwrap_or("");
    if event_type == "failed" {
        warn!(
            directive_id = %directive.id,
            tab_id,
            session_id = %directive.worker_session_id,
            reason = reason.unwrap_or(""),
            "tab message failed"
        );
    } else {
        info!(
            directive_id = %directive.id,
            tab_id,
            session_id = %directive.worker_session_id,
            event = event_type,
            "tab message event"
        );
    }
}

fn record_discarded_directives(runtime: &CollabCtx, discarded: Vec<DiscardedDirective>) {
    for discarded in discarded {
        emit_pipe_event(
            &runtime.pipe_event_service,
            PipeEventSpec::new(
                discarded.directive.id.clone(),
                discarded.directive.workspace_id.clone(),
                PipeEventKind::Message,
                PipeEventPhase::Failed,
            )
            .attempt(discarded.directive.attempt)
            .bindings(
                directive_binding_ids(&discarded.directive).0,
                directive_binding_ids(&discarded.directive).1,
            )
            .sessions(None, Some(&discarded.directive.worker_session_id))
            .summary("directive redelivery failed")
            .reason(Some(discarded.reason)),
        );
        record_directive_event(
            runtime,
            &discarded.directive,
            "failed",
            Some(discarded.reason),
        );
        if discarded.directive.kind == DirectiveKind::TabMessage {
            tab_message_recovery::spawn_tab_message_recovery(
                runtime,
                discarded.directive,
                discarded.reason.to_string(),
                tab_message_recovery::reason_allows_reroute(discarded.reason),
            );
        }
    }
}

pub(super) async fn query_directive_session_status(
    runtime: &CollabCtx,
    session_id: &str,
) -> std::result::Result<Option<SessionStatus>, String> {
    let backend = runtime.terminal_backend.backend();
    let state_machine = runtime.session_state_machine.clone();
    let session_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        backend
            .get_session_status(&session_id)
            .map(|status| {
                status.map(|status| {
                    // Hook state can lead the backend cache (or its write-back can fail).
                    // Never let a stale Idle cache bypass an active permission/question dialog.
                    if !status.status.is_terminal()
                        && state_machine
                            .snapshot(&session_id)
                            .is_some_and(|snapshot| snapshot.status == SessionStatus::WaitingInput)
                    {
                        SessionStatus::WaitingInput
                    } else {
                        state_machine.status_for_query(&session_id, status.status)
                    }
                })
            })
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn deliver_directive_text(
    runtime: &CollabCtx,
    directive: &PendingDirective,
) -> std::result::Result<(), String> {
    let text = match directive.kind {
        DirectiveKind::LeaderDirective => format!("[leader-directive] {}", directive.message),
        DirectiveKind::TabMessage => directive.message.clone(),
    };
    if directive.submit {
        return submit_text_to_session(
            runtime.terminal_backend.backend(),
            &directive.worker_session_id,
            &text,
        )
        .await
        .map_err(|error| error.to_string());
    }

    let backend = runtime.terminal_backend.backend();
    let session_id = directive.worker_session_id.clone();
    let wrapped = wrap_bracketed_paste(&text);
    tokio::task::spawn_blocking(move || backend.write(&session_id, &wrapped))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[derive(Clone, Copy)]
pub(super) enum DirectiveDeliverySource {
    Initial,
    Redelivery,
}

pub(super) enum DirectiveAttempt {
    Delivered,
    Queued,
    Failed(String),
}

fn schedule_ready_directive_flush(runtime: CollabCtx, session_id: String) {
    tokio::spawn(async move {
        flush_ready_pending_directives(runtime, session_id).await;
    });
}

pub(super) async fn dispatch_directive(
    runtime: CollabCtx,
    directive: PendingDirective,
    source: DirectiveDeliverySource,
) -> DirectiveAttempt {
    let lock = directive_delivery_lock(&runtime, &directive.worker_session_id);
    let _guard = lock.lock().await;
    let ready = matches!(
        query_directive_session_status(&runtime, &directive.worker_session_id).await,
        Ok(Some(SessionStatus::Idle))
    );
    let already_pending = runtime
        .pending_directives
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&directive.worker_session_id)
        .is_some_and(|queue| queue.iter().any(|queued| queued.id == directive.id));
    if already_pending {
        // Do not flush the original and then submit the same internal ID again.
        if ready {
            schedule_ready_directive_flush(runtime.clone(), directive.worker_session_id.clone());
        }
        return DirectiveAttempt::Queued;
    }
    // A fresh call must not overtake messages waiting for the same worker's idle edge.
    if ready {
        flush_pending_directives_locked(runtime.clone(), directive.worker_session_id.clone()).await;
    }
    dispatch_directive_locked(runtime, directive, source).await
}

async fn dispatch_directive_locked(
    runtime: CollabCtx,
    directive: PendingDirective,
    source: DirectiveDeliverySource,
) -> DirectiveAttempt {
    let mut directive = directive;
    if matches!(source, DirectiveDeliverySource::Redelivery) {
        directive.attempt = directive.attempt.saturating_add(1);
    }
    let emit = |phase: PipeEventPhase, summary: &str, reason: Option<&str>| {
        emit_pipe_event(
            &runtime.pipe_event_service,
            PipeEventSpec::new(
                directive.id.clone(),
                directive.workspace_id.clone(),
                PipeEventKind::Message,
                phase,
            )
            .attempt(directive.attempt)
            .bindings(
                directive_binding_ids(&directive).0,
                directive_binding_ids(&directive).1,
            )
            .sessions(None, Some(&directive.worker_session_id))
            .summary(summary)
            .reason(reason),
        );
    };
    let status = match query_directive_session_status(&runtime, &directive.worker_session_id).await
    {
        Ok(status) => status,
        Err(error) => {
            emit(
                PipeEventPhase::Failed,
                "directive status lookup failed",
                Some(&error),
            );
            record_directive_event(&runtime, &directive, "failed", Some(&error));
            return DirectiveAttempt::Failed(format!("读取 worker 状态失败: {}", error));
        }
    };

    let has_older_pending = runtime
        .pending_directives
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&directive.worker_session_id)
        .is_some_and(|queue| !queue.is_empty());
    match status {
        Some(SessionStatus::Idle) if !has_older_pending => {
            emit(PipeEventPhase::Flowing, "directive flowing", None);
            match deliver_directive_text(&runtime, &directive).await {
                Ok(()) => {
                    record_directive_event(
                        &runtime,
                        &directive,
                        match source {
                            DirectiveDeliverySource::Initial => "delivered",
                            DirectiveDeliverySource::Redelivery => "redelivered",
                        },
                        None,
                    );
                    emit(PipeEventPhase::Delivered, "directive delivered", None);
                    DirectiveAttempt::Delivered
                }
                Err(error) => {
                    emit(
                        PipeEventPhase::Failed,
                        "directive delivery failed",
                        Some(&error),
                    );
                    record_directive_event(&runtime, &directive, "failed", Some(&error));
                    DirectiveAttempt::Failed(format!("投递失败: {}", error))
                }
            }
        }
        Some(
            SessionStatus::Idle
            | SessionStatus::Initializing
            | SessionStatus::Thinking
            | SessionStatus::ToolRunning
            | SessionStatus::Compacting
            | SessionStatus::WaitingInput
            | SessionStatus::Active,
        ) => {
            let enqueue_result = {
                let mut map = runtime
                    .pending_directives
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                enqueue_pending_directive(
                    &mut map,
                    &directive.worker_session_id,
                    directive.clone(),
                    std::time::Instant::now(),
                )
            };
            record_discarded_directives(&runtime, enqueue_result.discarded);
            emit(PipeEventPhase::Queued, "directive queued", None);
            record_directive_event(&runtime, &directive, "queued", None);
            info!(
                session_id = %directive.worker_session_id,
                directive_id = %directive.id,
                queue_len = enqueue_result.queue_len,
                "leader directive queued for redelivery"
            );

            // 入队后双检，堵住 busy→idle 边沿恰好发生在入队前的窗口。
            if query_directive_session_status(&runtime, &directive.worker_session_id)
                .await
                .ok()
                .flatten()
                .is_some_and(|status| matches!(status, SessionStatus::Idle))
            {
                schedule_ready_directive_flush(
                    runtime.clone(),
                    directive.worker_session_id.clone(),
                );
            }
            DirectiveAttempt::Queued
        }
        Some(SessionStatus::Error) => {
            discard_target_directives(
                &runtime,
                &directive.worker_session_id,
                "worker session error",
            );
            emit(
                PipeEventPhase::Failed,
                "worker session error",
                Some("worker session error"),
            );
            record_directive_event(&runtime, &directive, "failed", Some("worker session error"));
            DirectiveAttempt::Failed("worker session error".to_string())
        }
        Some(SessionStatus::Exited) => {
            discard_target_directives(
                &runtime,
                &directive.worker_session_id,
                "worker session exited",
            );
            emit(
                PipeEventPhase::Failed,
                "worker session exited",
                Some("worker session exited"),
            );
            record_directive_event(
                &runtime,
                &directive,
                "failed",
                Some("worker session exited"),
            );
            DirectiveAttempt::Failed("worker session exited".to_string())
        }
        None => {
            discard_target_directives(
                &runtime,
                &directive.worker_session_id,
                "worker session not found",
            );
            emit(
                PipeEventPhase::Failed,
                "worker session not found",
                Some("worker session not found"),
            );
            record_directive_event(
                &runtime,
                &directive,
                "failed",
                Some("worker session not found"),
            );
            DirectiveAttempt::Failed("worker session not found".to_string())
        }
    }
}

/// The idle recheck and transition/level scans share the same serialized drain.
pub(super) async fn flush_ready_pending_directives(runtime: CollabCtx, target_session_id: String) {
    flush_pending_directives(runtime, target_session_id).await;
}

pub(super) async fn flush_pending_directives(runtime: CollabCtx, target_session_id: String) {
    let lock = directive_delivery_lock(&runtime, &target_session_id);
    let _guard = lock.lock().await;
    flush_pending_directives_locked(runtime, target_session_id).await;
}

async fn flush_pending_directives_locked(runtime: CollabCtx, target_session_id: String) {
    let batch = {
        let mut map = runtime
            .pending_directives
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        take_pending_directives(&mut map, &target_session_id, std::time::Instant::now())
    };
    record_discarded_directives(&runtime, batch.discarded);
    for directive in batch.directives {
        let is_tab_message = directive.kind == DirectiveKind::TabMessage;
        let retained = is_tab_message.then(|| directive.clone());
        let attempt = dispatch_directive_locked(
            runtime.clone(),
            directive,
            DirectiveDeliverySource::Redelivery,
        )
        .await;
        // leader 指令的失败已记进 directiveEvents；tab 消息没有记账处，补投失败
        // 必须交给补救流程（转投新会话 / 回执发送方），不能静默丢弃。
        if let (DirectiveAttempt::Failed(reason), Some(directive)) = (attempt, retained) {
            tab_message_recovery::spawn_tab_message_recovery(&runtime, directive, reason, true);
        }
    }
}

pub(super) fn discard_target_directives(
    runtime: &CollabCtx,
    target_session_id: &str,
    reason: &'static str,
) {
    let directives = {
        let mut map = runtime
            .pending_directives
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        clear_pending_directives(&mut map, target_session_id)
    };
    record_discarded_directives(
        runtime,
        directives
            .into_iter()
            .map(|directive| DiscardedDirective { directive, reason })
            .collect(),
    );
}

pub(super) async fn scan_pending_directives_once(runtime: &CollabCtx) {
    let session_ids = {
        let map = runtime
            .pending_directives
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        map.iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(session_id, _)| session_id.clone())
            .collect::<Vec<_>>()
    };
    for session_id in session_ids {
        let discarded = {
            let mut map = runtime
                .pending_directives
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            prune_expired_pending_directives(&mut map, &session_id, std::time::Instant::now())
        };
        record_discarded_directives(runtime, discarded);
        let still_pending = runtime
            .pending_directives
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains_key(&session_id);
        if !still_pending {
            continue;
        }
        match query_directive_session_status(runtime, &session_id).await {
            Ok(Some(SessionStatus::Idle)) => {
                flush_pending_directives(runtime.clone(), session_id).await;
            }
            Ok(Some(SessionStatus::Error)) => {
                discard_target_directives(runtime, &session_id, "worker session error");
            }
            Ok(Some(SessionStatus::Exited)) | Ok(None) => {
                discard_target_directives(runtime, &session_id, "worker session unavailable");
            }
            Ok(Some(_)) => {}
            Err(error) => warn!(
                session_id,
                error, "pending directive level scan could not read worker status"
            ),
        }
    }
}

pub(super) async fn run_pending_directive_level_scan(runtime: CollabCtx) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(
        PENDING_DIRECTIVE_SCAN_INTERVAL_SECS,
    ));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    loop {
        interval.tick().await;
        scan_pending_directives_once(&runtime).await;
    }
}

pub(super) async fn run_pending_directive_transition_consumer(
    runtime: CollabCtx,
    mut transitions: tokio::sync::broadcast::Receiver<cc_panes_core::services::StateTransition>,
) {
    loop {
        match transitions.recv().await {
            Ok(transition) => match pending_flush_action(transition.to) {
                PendingFlushAction::Flush => {
                    flush_pending_directives(runtime.clone(), transition.pty_session_id).await;
                }
                PendingFlushAction::Clear => {
                    discard_target_directives(
                        &runtime,
                        &transition.pty_session_id,
                        "worker session terminated",
                    );
                }
                PendingFlushAction::None => {}
            },
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                scan_pending_directives_once(&runtime).await;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
    }
}

pub(super) fn resolve_directive_targets(
    service: &crate::services::TaskBindingService,
    caller_session_id: &str,
    worker_session_id: Option<&str>,
    plan_id: Option<&str>,
) -> std::result::Result<(TaskBinding, Vec<DirectiveTarget>), String> {
    let leader = service
        .find_by_session_id(caller_session_id)
        .map_err(|error| format!("查询调用方 TaskBinding 失败: {}", error))?
        .ok_or_else(|| "拒绝 send_to_worker：调用方未登记 TaskBinding".to_string())?;
    if leader.role != TaskBindingRole::Leader {
        return Err("拒绝 send_to_worker：调用方不是已登记的 plan leader".to_string());
    }

    match (worker_session_id, plan_id) {
        (Some(worker_session_id), None) => {
            let worker_session_id = worker_session_id.trim();
            if worker_session_id.is_empty() {
                return Err("workerSessionId 不能为空".to_string());
            }
            let worker = service
                .find_by_session_id(worker_session_id)
                .map_err(|error| format!("查询 worker TaskBinding 失败: {}", error))?
                .ok_or_else(|| format!("workerSessionId '{}' 未登记", worker_session_id))?;
            if worker.role != TaskBindingRole::Worker
                || worker.parent_id.as_deref() != Some(leader.id.as_str())
            {
                return Err("拒绝 send_to_worker：目标不是该 leader 的已登记 worker".to_string());
            }
            Ok((
                leader,
                vec![DirectiveTarget {
                    worker_binding_id: worker.id,
                    session_id: worker.session_id,
                    project_path: worker.project_path,
                }],
            ))
        }
        (None, Some(plan_id)) => {
            let plan_id = plan_id.trim();
            if plan_id.is_empty() {
                return Err("planId 不能为空".to_string());
            }
            if plan_id != leader.id {
                return Err("拒绝 send_to_worker：planId 不属于调用方 leader".to_string());
            }
            let collaboration = service
                .get_plan_collaboration(
                    crate::models::task_binding::PlanCollaborationKey {
                        leader_id: Some(plan_id.to_string()),
                        plan_path: None,
                        normalized_plan_path: None,
                    },
                    true,
                )
                .map_err(|error| format!("查询 plan workers 失败: {}", error))?;
            if collaboration.workers.is_empty() {
                return Err("planId 尚未登记 worker".to_string());
            }
            let targets = collaboration
                .workers
                .into_iter()
                .map(|worker| DirectiveTarget {
                    worker_binding_id: worker.id,
                    session_id: worker.session_id,
                    project_path: worker.project_path,
                })
                .collect();
            Ok((leader, targets))
        }
        (Some(_), Some(_)) => Err("workerSessionId 与 planId 只能提供一个".to_string()),
        (None, None) => Err("必须提供 workerSessionId 或 planId".to_string()),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DirectiveFailure {
    pub(super) worker_session_id: Option<String>,
    pub(super) worker_binding_id: String,
    pub(super) reason: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SendToWorkerResult {
    pub(super) delivered: Vec<String>,
    pub(super) queued: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) failed: Vec<DirectiveFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn pending_directive_queue_enforces_message_identity_fifo_ttl_and_limit() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let first = test_pending_directive("leader", "worker", "session", "first", now);
        let second = test_pending_directive("leader", "worker", "session", "second", now);
        enqueue_pending_directive(&mut map, "session", first.clone(), now);
        enqueue_pending_directive(&mut map, "session", second.clone(), now);
        let mut duplicate = first.clone();
        duplicate.queued_at = now + std::time::Duration::from_secs(1);
        duplicate.attempt = 2;
        duplicate.message = "must not replace the original".to_owned();
        let deduped = enqueue_pending_directive(&mut map, "session", duplicate, now);
        assert_eq!(deduped.queue_len, 2);
        assert!(deduped.discarded.is_empty());
        assert_eq!(map["session"][0].id, first.id);
        assert_eq!(map["session"][0].queued_at, now);
        assert_eq!(map["session"][0].message, first.message);
        assert_eq!(map["session"][0].attempt, 2);
        assert_eq!(map["session"][1].id, second.id);

        let later = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let batch = take_pending_directives(&mut map, "session", later);
        assert!(batch.directives.is_empty());
        assert_eq!(batch.discarded.len(), 2);
        assert!(batch
            .discarded
            .iter()
            .all(|discarded| discarded.reason == "expired"));

        for index in 0..=PENDING_DIRECTIVE_MAX_PER_SESSION {
            let directive = test_pending_directive(
                "leader",
                "worker",
                "session",
                &format!("item-{index}"),
                now,
            );
            enqueue_pending_directive(&mut map, "session", directive, now);
        }
        assert_eq!(map["session"].len(), PENDING_DIRECTIVE_MAX_PER_SESSION);
        assert!(map["session"]
            .iter()
            .all(|directive| directive.message != "message-item-0"));
    }

    #[test]
    fn directive_target_resolution_authorizes_leader_and_plan_broadcast() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle", "worker-busy"]);

        let (_, plan_targets) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id))
                .expect("leader plan broadcast");
        assert_eq!(plan_targets.len(), 2);

        let (_, single_target) =
            resolve_directive_targets(&service, "leader-session", Some("worker-idle"), None)
                .expect("leader single worker");
        assert_eq!(single_target.len(), 1);
        assert_eq!(single_target[0].worker_binding_id, workers[0].id);

        let denied = resolve_directive_targets(&service, "worker-idle", Some("worker-busy"), None)
            .expect_err("worker cannot impersonate leader");
        assert!(denied.contains("不是已登记的 plan leader"));
    }

    #[tokio::test]
    async fn idle_directive_delivers_immediately_and_records_trace() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-idle", SessionStatus::Idle);
        let runtime = directive_test_runtime(backend.clone(), service.clone());
        let directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-idle",
            &leader.id,
            std::time::Instant::now(),
        );

        assert!(matches!(
            dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Delivered
        ));
        assert_eq!(
            backend.submits(),
            vec![(
                "worker-idle".to_string(),
                "[leader-directive] message-".to_string() + &leader.id
            )]
        );
        let persisted = service.get(&leader.id).unwrap().unwrap();
        let metadata = persisted.metadata.expect("leader metadata");
        assert_eq!(metadata["kept"], true);
        assert_eq!(metadata["directiveEvents"][0]["type"], "delivered");
    }

    #[tokio::test]
    async fn failed_directive_status_emits_a_failed_pipe_event() {
        for (session_id, status) in [
            ("worker-exited", Some(SessionStatus::Exited)),
            ("worker-missing", None),
        ] {
            let service = directive_test_service();
            let (leader, workers) = register_directive_plan(&service, &[session_id]);
            let backend = Arc::new(DirectiveTestBackend::default());
            if let Some(status) = status {
                backend.set_status(session_id, status);
            }
            let (runtime, events) = directive_test_runtime_with_events(backend, service);
            let directive = test_pending_directive(
                &leader.id,
                &workers[0].id,
                session_id,
                &leader.id,
                std::time::Instant::now(),
            );

            assert!(matches!(
                dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
                DirectiveAttempt::Failed(_)
            ));
            let events = events.lock().unwrap_or_else(|error| error.into_inner());
            assert_eq!(events.len(), 1);
            assert_eq!(events[0]["kind"], "message");
            assert_eq!(events[0]["phase"], "failed");
            assert_eq!(events[0]["fromBinding"], leader.id);
            assert_eq!(events[0]["toBinding"], workers[0].id);
        }
    }

    #[tokio::test]
    async fn draft_directive_uses_bracketed_paste_without_cr() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-draft"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-draft", SessionStatus::Idle);
        let runtime = directive_test_runtime(backend.clone(), service);
        let mut directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-draft",
            &leader.id,
            std::time::Instant::now(),
        );
        directive.message = "line one\nline two".to_string();
        directive.submit = false;

        assert!(matches!(
            dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Delivered
        ));
        let writes = backend.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, "worker-draft");
        assert_eq!(
            writes[0].1,
            "\x1b[200~[leader-directive] line one\nline two\x1b[201~"
        );
        assert!(!writes[0].1.contains('\r'));
        assert!(backend.submits().is_empty());
    }

    #[tokio::test]
    async fn busy_directive_redelivers_on_idle_transition_broadcast() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-busy"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-busy", SessionStatus::Thinking);
        let runtime = directive_test_runtime(backend.clone(), service.clone());
        runtime.session_state_machine.on_event(
            "worker-busy",
            &cc_cli_adapters::CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        let transitions = runtime.session_state_machine.subscribe_transitions();
        let consumer = tokio::spawn(run_pending_directive_transition_consumer(
            runtime.clone(),
            transitions,
        ));
        let directive = test_pending_directive(
            &leader.id,
            &workers[0].id,
            "worker-busy",
            &leader.id,
            std::time::Instant::now(),
        );

        assert!(matches!(
            dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial).await,
            DirectiveAttempt::Queued
        ));
        assert_eq!(
            runtime.pending_directives.lock().unwrap()["worker-busy"].len(),
            1
        );

        backend.set_status("worker-busy", SessionStatus::Idle);
        runtime.session_state_machine.on_event(
            "worker-busy",
            &cc_cli_adapters::CcPaneEvent::TurnEnd,
            None,
            &serde_json::json!({}),
        );
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let event_count = service
                    .get(&leader.id)
                    .ok()
                    .flatten()
                    .and_then(|binding| binding.metadata)
                    .and_then(|metadata| {
                        metadata["directiveEvents"]
                            .as_array()
                            .map(|events| events.len())
                    })
                    .unwrap_or(0);
                if !backend.submits().is_empty() && event_count >= 2 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("idle transition should redeliver");
        consumer.abort();

        assert!(!runtime
            .pending_directives
            .lock()
            .unwrap()
            .contains_key("worker-busy"));
        let metadata = service
            .get(&leader.id)
            .unwrap()
            .unwrap()
            .metadata
            .expect("leader metadata");
        let event_types = metadata["directiveEvents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["type"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(event_types, vec!["queued", "redelivered"]);
    }

    #[tokio::test]
    async fn plan_targets_gate_each_worker_independently() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-idle", "worker-busy"]);
        let backend = Arc::new(DirectiveTestBackend::default());
        backend.set_status("worker-idle", SessionStatus::Idle);
        backend.set_status("worker-busy", SessionStatus::ToolRunning);
        let runtime = directive_test_runtime(backend, service.clone());
        let (_, targets) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id))
                .expect("plan targets");

        let mut delivered = Vec::new();
        let mut queued = Vec::new();
        for target in targets {
            let session_id = target.session_id.unwrap();
            let directive = test_pending_directive(
                &leader.id,
                &target.worker_binding_id,
                &session_id,
                &leader.id,
                std::time::Instant::now(),
            );
            match dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial)
                .await
            {
                DirectiveAttempt::Delivered => delivered.push(session_id),
                DirectiveAttempt::Queued => queued.push(session_id),
                DirectiveAttempt::Failed(reason) => panic!("unexpected failure: {reason}"),
            }
        }

        assert_eq!(delivered, vec!["worker-idle"]);
        assert_eq!(queued, vec!["worker-busy"]);
        assert_eq!(workers.len(), 2);
    }

    // ---- docs/121 3.2 特征测试：队列纯逻辑与目标解析搬进 core 之前锁住现状 ----

    #[test]
    fn pending_directive_ttl_is_strictly_greater_than_ttl_secs() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        enqueue_pending_directive(
            &mut map,
            "session",
            test_pending_directive("leader", "worker", "session", "a", now),
            now,
        );
        let at_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS);
        assert!(prune_expired_pending_directives(&mut map, "session", at_ttl).is_empty());
        let batch = take_pending_directives(&mut map, "session", at_ttl);
        assert_eq!(batch.directives.len(), 1);
        assert!(batch.discarded.is_empty());
    }

    #[test]
    fn prune_expired_directives_keeps_live_entries_and_removes_emptied_key() {
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_secs(10);
        let past_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let mut map = PendingDirectiveMap::new();
        let old = test_pending_directive("leader", "worker", "session", "old", now);
        let fresh = test_pending_directive("leader", "worker", "session", "fresh", later);
        enqueue_pending_directive(&mut map, "session", old.clone(), now);
        enqueue_pending_directive(&mut map, "session", fresh.clone(), now);

        let discarded = prune_expired_pending_directives(&mut map, "session", past_ttl);
        assert_eq!(discarded.len(), 1);
        assert_eq!(discarded[0].directive.id, old.id);
        assert_eq!(discarded[0].reason, "expired");
        assert_eq!(map["session"].len(), 1);
        assert_eq!(map["session"][0].id, fresh.id);

        let much_later = later + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let discarded = prune_expired_pending_directives(&mut map, "session", much_later);
        assert_eq!(discarded.len(), 1);
        assert!(!map.contains_key("session"));

        // 没有这个 key：不插入空队列。
        assert!(prune_expired_pending_directives(&mut map, "missing", much_later).is_empty());
        assert!(!map.contains_key("missing"));
    }

    #[test]
    fn enqueue_discards_expired_entries_before_matching_a_repeated_id() {
        let now = std::time::Instant::now();
        let past_ttl = now + std::time::Duration::from_secs(PENDING_DIRECTIVE_TTL_SECS + 1);
        let mut map = PendingDirectiveMap::new();
        let original = test_pending_directive("leader", "worker", "session", "a", now);
        enqueue_pending_directive(&mut map, "session", original.clone(), now);

        let mut repeat = original.clone();
        repeat.queued_at = past_ttl;
        repeat.message = "re-sent body".to_string();
        let result = enqueue_pending_directive(&mut map, "session", repeat, past_ttl);
        assert_eq!(result.queue_len, 1);
        assert_eq!(result.discarded.len(), 1);
        assert_eq!(result.discarded[0].reason, "expired");
        assert_eq!(result.discarded[0].directive.message, original.message);
        assert_eq!(map["session"][0].message, "re-sent body");
        assert_eq!(map["session"][0].queued_at, past_ttl);
    }

    #[test]
    fn directive_overflow_discards_the_oldest_of_the_same_kind() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let mut ids = Vec::new();
        for index in 0..PENDING_DIRECTIVE_MAX_PER_SESSION {
            let directive =
                test_pending_directive("leader", "worker", "session", &format!("{index}"), now);
            ids.push(directive.id.clone());
            let result = enqueue_pending_directive(&mut map, "session", directive, now);
            assert!(result.discarded.is_empty());
            assert_eq!(result.queue_len, index + 1);
        }
        let overflow = test_pending_directive("leader", "worker", "session", "overflow", now);
        let result = enqueue_pending_directive(&mut map, "session", overflow.clone(), now);
        assert_eq!(result.queue_len, PENDING_DIRECTIVE_MAX_PER_SESSION);
        assert_eq!(result.discarded.len(), 1);
        assert_eq!(result.discarded[0].reason, "queue-overflow");
        assert_eq!(result.discarded[0].directive.id, ids[0]);
        assert_eq!(map["session"][0].id, ids[1]);
        assert_eq!(map["session"].last().unwrap().id, overflow.id);
    }

    #[test]
    fn take_and_clear_directives_return_fifo_order_and_remove_the_key() {
        let now = std::time::Instant::now();
        let mut map = PendingDirectiveMap::new();
        let first = test_pending_directive("leader", "worker", "session", "1", now);
        let second = test_pending_directive("leader", "worker", "session", "2", now);
        enqueue_pending_directive(&mut map, "session", first.clone(), now);
        enqueue_pending_directive(&mut map, "session", second.clone(), now);
        enqueue_pending_directive(
            &mut map,
            "other",
            test_pending_directive("leader", "worker", "other", "3", now),
            now,
        );

        let batch = take_pending_directives(&mut map, "session", now);
        let order: Vec<_> = batch.directives.iter().map(|d| d.id.clone()).collect();
        assert_eq!(order, vec![first.id, second.id]);
        assert!(!map.contains_key("session"));
        assert!(take_pending_directives(&mut map, "session", now)
            .directives
            .is_empty());

        assert_eq!(clear_pending_directives(&mut map, "other").len(), 1);
        assert!(map.is_empty());
        assert!(clear_pending_directives(&mut map, "other").is_empty());
    }

    #[test]
    fn directive_target_resolution_error_branches_keep_their_messages() {
        let service = directive_test_service();
        let (leader, workers) = register_directive_plan(&service, &["worker-a"]);
        let (other_leader, other_workers) = {
            use crate::models::task_binding::{
                RegisterPlanLeaderRequest, RegisterPlanWorkerRequest,
            };
            let other = service
                .register_plan_leader(RegisterPlanLeaderRequest {
                    plan_path: "D:/repo/.claude/plans/other.md".to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    session_id: Some("other-leader-session".to_string()),
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    metadata: None,
                })
                .expect("register other leader");
            let worker = service
                .register_plan_worker(RegisterPlanWorkerRequest {
                    leader_id: Some(other.id.clone()),
                    plan_path: None,
                    session_id: "other-worker".to_string(),
                    project_path: "D:/repo".to_string(),
                    title: None,
                    prompt: None,
                    resume_id: None,
                    pane_id: None,
                    tab_id: None,
                    workspace_name: None,
                    cli_tool: None,
                    worker_kind: None,
                    metadata: None,
                })
                .expect("register other worker");
            (other, vec![worker])
        };
        let err = |caller: &str, worker: Option<&str>, plan: Option<&str>| {
            resolve_directive_targets(&service, caller, worker, plan)
                .expect_err("expected an error")
        };

        assert_eq!(
            err("nobody", Some("worker-a"), None),
            "拒绝 send_to_worker：调用方未登记 TaskBinding"
        );
        assert_eq!(
            err("leader-session", Some("   "), None),
            "workerSessionId 不能为空"
        );
        assert_eq!(
            err("leader-session", Some("ghost"), None),
            "workerSessionId 'ghost' 未登记"
        );
        assert_eq!(
            err("leader-session", Some("other-worker"), None),
            "拒绝 send_to_worker：目标不是该 leader 的已登记 worker"
        );
        // 目标是另一个 leader（角色不是 worker）。
        assert_eq!(
            err("leader-session", Some("other-leader-session"), None),
            "拒绝 send_to_worker：目标不是该 leader 的已登记 worker"
        );
        assert_eq!(err("leader-session", None, Some("  ")), "planId 不能为空");
        assert_eq!(
            err("leader-session", None, Some(&other_leader.id)),
            "拒绝 send_to_worker：planId 不属于调用方 leader"
        );
        assert_eq!(
            err("leader-session", Some("worker-a"), Some(&leader.id)),
            "workerSessionId 与 planId 只能提供一个"
        );
        assert_eq!(
            err("leader-session", None, None),
            "必须提供 workerSessionId 或 planId"
        );

        let (_, lonely) = register_directive_plan_without_workers(&service);
        assert_eq!(
            err("lonely-leader-session", None, Some(&lonely)),
            "planId 尚未登记 worker"
        );

        // 成功路径：两侧空白被去掉，目标字段来自 worker 绑定。
        let (resolved_leader, targets) =
            resolve_directive_targets(&service, "leader-session", Some("  worker-a  "), None)
                .expect("trimmed worker session resolves");
        assert_eq!(resolved_leader.id, leader.id);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].worker_binding_id, workers[0].id);
        assert_eq!(targets[0].session_id.as_deref(), Some("worker-a"));
        assert_eq!(targets[0].project_path, "D:/repo");
        let (_, plan_targets) = resolve_directive_targets(
            &service,
            "leader-session",
            None,
            Some(&format!(" {} ", leader.id)),
        )
        .expect("trimmed plan id resolves");
        assert_eq!(plan_targets.len(), 1);
        assert_eq!(other_workers.len(), 1);
    }

    fn register_directive_plan_without_workers(
        service: &crate::services::TaskBindingService,
    ) -> (TaskBinding, String) {
        let leader = service
            .register_plan_leader(crate::models::task_binding::RegisterPlanLeaderRequest {
                plan_path: "D:/repo/.claude/plans/lonely.md".to_string(),
                project_path: "D:/repo".to_string(),
                title: None,
                prompt: None,
                session_id: Some("lonely-leader-session".to_string()),
                resume_id: None,
                pane_id: None,
                tab_id: None,
                workspace_name: None,
                cli_tool: None,
                metadata: None,
            })
            .expect("register lonely leader");
        let id = leader.id.clone();
        (leader, id)
    }
}
