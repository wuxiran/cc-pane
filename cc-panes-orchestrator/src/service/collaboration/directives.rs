//! leader directive 补投队列（共享状态见 `context::CollabCtx`）：待投 directive 的入队 / 取出 / 过期清理、
//! 投递（立即 / 排队 / 状态跃迁补投 / 周期扫描）与 send_to_worker 目标解析。
//!
//! 队列纯逻辑（入队 / 取出 / 清空 / 过期清理）与目标解析在
//! `cc_panes_core::orchestration::directive_queue`（docs/121 3.2）。
use super::*;

#[cfg(any(test, feature = "test-support"))]
pub use cc_panes_core::orchestration::directive_queue::PENDING_DIRECTIVE_MAX_PER_SESSION;
use cc_panes_core::orchestration::directive_queue::{
    clear_pending_directives, prune_expired_pending_directives, take_pending_directives,
};
pub use cc_panes_core::orchestration::directive_queue::{
    enqueue_pending_directive, resolve_directive_targets, DirectiveKind, DiscardedDirective,
    TabMessageRoute,
};
pub use cc_panes_core::orchestration::directive_queue::{PendingDirective, PendingDirectiveMap};

const PENDING_DIRECTIVE_SCAN_INTERVAL_SECS: u64 = 60;
const DIRECTIVE_EVENT_MAX_ITEMS: usize = 100;

// Weak entries cannot keep old worker sessions alive after all in-flight sends finish.
pub type DirectiveDeliveryLocks = Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>;

pub fn directive_delivery_lock(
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
        delivery::finish(runtime, &discarded.directive.id);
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

pub async fn query_directive_session_status(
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
                        state_machine.status_for_query(
                            &session_id,
                            status.status,
                            status.last_output_at,
                        )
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
pub enum DirectiveDeliverySource {
    Initial,
    Redelivery,
}

pub enum DirectiveAttempt {
    Delivered,
    Queued,
    Failed(String),
}

fn schedule_ready_directive_flush(runtime: CollabCtx, session_id: String) {
    tokio::spawn(async move {
        flush_ready_pending_directives(runtime, session_id).await;
    });
}

pub async fn dispatch_directive(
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
                let mut staged = PendingDirectiveMap::new();
                let target = &directive.worker_session_id;
                if let Some(queue) = map.get(target) {
                    staged.insert(target.clone(), queue.clone());
                }
                let result = enqueue_pending_directive(
                    &mut staged,
                    &directive.worker_session_id,
                    directive.clone(),
                    std::time::Instant::now(),
                );
                let removed = result
                    .discarded
                    .iter()
                    .map(|drop| drop.directive.id.as_str())
                    .collect::<Vec<_>>();
                if let Err(error) = runtime.task_binding_service.deliveries().put(
                    &directive.id,
                    target,
                    "directive",
                    &directive,
                    &removed,
                ) {
                    return DirectiveAttempt::Failed(format!("指令排队落库失败: {error}"));
                }
                map.extend(staged);
                result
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
pub async fn flush_ready_pending_directives(runtime: CollabCtx, target_session_id: String) {
    flush_pending_directives(runtime, target_session_id).await;
}

pub async fn flush_pending_directives(runtime: CollabCtx, target_session_id: String) {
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
    let mut directives = batch.directives.into_iter();
    while let Some(directive) = directives.next() {
        let id = directive.id.clone();
        let is_tab_message = directive.kind == DirectiveKind::TabMessage;
        let retained = is_tab_message.then(|| directive.clone());
        let attempt = dispatch_directive_locked(
            runtime.clone(),
            directive,
            DirectiveDeliverySource::Redelivery,
        )
        .await;
        match &attempt {
            DirectiveAttempt::Delivered => delivery::finish(&runtime, &id),
            DirectiveAttempt::Failed(_) => {
                // 终态保留本条和余下批次。活目标的写入失败继续走原来的转投与回执。
                let live = matches!(query_directive_session_status(&runtime,&target_session_id).await,
                    Ok(Some(status)) if !status.is_terminal());
                if live && is_tab_message {
                    delivery::finish(&runtime, &id);
                } else if delivery::pause(&runtime, &target_session_id, "directive") {
                    // 本条和余下批次里的 tab 消息：tab 有新会话就转投，否则留在暂停项里
                    for item in retained.into_iter().chain(directives.by_ref()) {
                        if item.tab_route.is_some() {
                            tab_message_recovery::spawn_paused_tab_message_recovery(&runtime, item);
                        }
                    }
                    break;
                }
            }
            DirectiveAttempt::Queued => {}
        }
        // leader 指令的失败已记进 directiveEvents；tab 消息没有记账处，补投失败
        // 必须交给补救流程（转投新会话 / 回执发送方），不能静默丢弃。
        if let (DirectiveAttempt::Failed(reason), Some(directive)) = (attempt, retained) {
            tab_message_recovery::spawn_tab_message_recovery(&runtime, directive, reason, true);
        }
    }
}

pub fn discard_target_directives(
    runtime: &CollabCtx,
    target_session_id: &str,
    reason: &'static str,
) {
    let directives = {
        let mut map = runtime
            .pending_directives
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if map.contains_key(target_session_id)
            && delivery::pause(runtime, target_session_id, "directive")
        {
            let paused = map.remove(target_session_id).unwrap_or_default();
            drop(map);
            for item in paused.into_iter().filter(|item| item.tab_route.is_some()) {
                tab_message_recovery::spawn_paused_tab_message_recovery(runtime, item);
            }
            return;
        }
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

pub async fn scan_pending_directives_once(runtime: &CollabCtx) {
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

pub async fn run_pending_directive_level_scan(runtime: CollabCtx) {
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

pub async fn run_pending_directive_transition_consumer(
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

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectiveFailure {
    pub worker_session_id: Option<String>,
    pub worker_binding_id: String,
    pub reason: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendToWorkerResult {
    pub delivered: Vec<String>,
    pub queued: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<DirectiveFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
