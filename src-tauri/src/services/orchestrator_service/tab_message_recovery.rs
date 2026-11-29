//! message_tab 未送达补救：排队的 tab 消息不能静默丢失。
//!
//! 排队中的 TabMessage 会因三类原因离开队列而没投出去：
//! 1. 目标会话终止 / 不存在 / 出错（transition consumer、电平扫描、补投时的状态检查）；
//! 2. 补投写入失败；
//! 3. 过期（TTL）或同类消息溢出。
//!
//! 前两类先按 `tab_id` 重新解析（只用后端会话档案——这里没有前端可问），转投该
//! tab 的新会话（恢复后的会话带同一个 originTabId）；转投次数有上限。转投不了、
//! 或第三类，就给发送方 tab 回投一条「未送达」说明；发送方未知时只能打 warn。
//! 回执本身失败不再回执，避免来回弹。
use super::*;
use cc_panes_core::services::TerminalAdoptionSnapshot;

/// 同一条消息最多转投次数。
const MAX_TAB_MESSAGE_REROUTES: u8 = 2;
/// 未送达说明里引用原消息的字符数。
const NOTICE_PREVIEW_CHARS: usize = 200;

/// 过期 / 溢出是「排太久 / 排太多」，换个会话也不该再投。
pub(super) fn reason_allows_reroute(reason: &str) -> bool {
    !matches!(reason, "expired" | "queue-overflow")
}

/// 在当前 tokio 运行时上异步跑补救（调用方可能正持有目标会话的投递锁）。
pub(super) fn spawn_tab_message_recovery(
    runtime: &DirectiveRuntime,
    directive: PendingDirective,
    reason: String,
    reroutable: bool,
) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(recover_undelivered_tab_message(
                runtime.clone(),
                directive,
                reason,
                reroutable,
            ));
        }
        Err(_) => warn!(
            directive_id = %directive.id,
            reason,
            "tab message undeliverable and no async runtime to recover it; dropped"
        ),
    }
}

async fn adoption_snapshot(runtime: &DirectiveRuntime) -> Option<TerminalAdoptionSnapshot> {
    match backend_call_for_state(runtime.terminal_backend.clone(), |backend| {
        backend.adoption_snapshot()
    })
    .await
    {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            warn!(error = %error, "tab message recovery: 读取后端会话档案失败");
            None
        }
    }
}

/// 按 tabId 找该 tab 现在的会话（排除刚失败的那个）。
async fn reroute_session(
    runtime: &DirectiveRuntime,
    tab_id: &str,
    failed_session_id: &str,
) -> std::result::Result<String, String> {
    let mut snapshot = adoption_snapshot(runtime)
        .await
        .ok_or_else(|| "读取后端会话档案失败".to_string())?;
    snapshot
        .sessions
        .retain(|session| session.session_id != failed_session_id);
    tab_messaging::resolve_tab_target(None, Some(&snapshot), tab_id).map(|target| target.session_id)
}

pub(super) async fn recover_undelivered_tab_message(
    runtime: DirectiveRuntime,
    directive: PendingDirective,
    reason: String,
    reroutable: bool,
) {
    let Some(mut route) = directive.tab_route.clone() else {
        warn!(directive_id = %directive.id, reason, "tab message without route dropped");
        return;
    };
    let mut directive = directive;
    let mut reason = reason;
    while reroutable && route.reroutes < MAX_TAB_MESSAGE_REROUTES {
        let next =
            match reroute_session(&runtime, &route.tab_id, &directive.worker_session_id).await {
                Ok(next) => next,
                Err(error) => {
                    reason = format!("{reason}；按 tab 重新解析失败: {error}");
                    break;
                }
            };
        info!(
            directive_id = %directive.id,
            tab_id = %route.tab_id,
            from_session = %directive.worker_session_id,
            to_session = %next,
            "tab message rerouted to the tab's current session"
        );
        route.reroutes += 1;
        directive.worker_session_id = next;
        directive.tab_route = Some(route.clone());
        match dispatch_directive(
            runtime.clone(),
            directive.clone(),
            DirectiveDeliverySource::Redelivery,
        )
        .await
        {
            DirectiveAttempt::Delivered | DirectiveAttempt::Queued => return,
            DirectiveAttempt::Failed(next_reason) => reason = next_reason,
        }
    }
    notify_sender_undelivered(&runtime, &directive, &route, &reason).await;
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub(super) fn undelivered_notice_text(
    directive: &PendingDirective,
    route: &TabMessageRoute,
    reason: &str,
) -> String {
    let preview: String = single_line(&directive.message)
        .chars()
        .take(NOTICE_PREVIEW_CHARS)
        .collect();
    format!(
        "[CC-Panes 通知] 你用 message_tab 发往 tab '{}' 的消息未送达（directiveId={}，原因：{}）。原消息开头：{}",
        route.tab_id,
        directive.id,
        single_line(reason),
        preview
    )
}

/// 发送方当前会话：发送时的会话仍活着就用它，否则按发送方 tabId 解析。
async fn resolve_sender_session(
    runtime: &DirectiveRuntime,
    route: &TabMessageRoute,
) -> Option<String> {
    if let Some(session_id) = route.sender_session_id.as_deref() {
        if matches!(
            query_directive_session_status(runtime, session_id).await,
            Ok(Some(status)) if !status.is_terminal()
        ) {
            return Some(session_id.to_string());
        }
    }
    let sender_tab_id = route.sender_tab_id.as_deref()?;
    let snapshot = adoption_snapshot(runtime).await?;
    tab_messaging::resolve_tab_target(None, Some(&snapshot), sender_tab_id)
        .map(|target| target.session_id)
        .map_err(|error| {
            warn!(
                sender_tab_id,
                error, "tab message recovery: 发送方 tab 无可投递会话"
            );
        })
        .ok()
}

async fn notify_sender_undelivered(
    runtime: &DirectiveRuntime,
    directive: &PendingDirective,
    route: &TabMessageRoute,
    reason: &str,
) {
    if route.notice {
        warn!(
            directive_id = %directive.id,
            tab_id = %route.tab_id,
            reason,
            "undelivered notice itself could not be delivered; dropped"
        );
        return;
    }
    let Some(session_id) = resolve_sender_session(runtime, route).await else {
        warn!(
            directive_id = %directive.id,
            tab_id = %route.tab_id,
            sender_tab_id = route.sender_tab_id.as_deref().unwrap_or(""),
            reason,
            "tab message undeliverable and sender unreachable; dropped"
        );
        return;
    };
    let notice = PendingDirective {
        id: uuid::Uuid::new_v4().to_string(),
        kind: DirectiveKind::TabMessage,
        leader_binding_id: String::new(),
        worker_binding_id: String::new(),
        worker_session_id: session_id,
        workspace_id: directive.workspace_id.clone(),
        message: undelivered_notice_text(directive, route, reason),
        submit: true,
        attempt: 0,
        queued_at: std::time::Instant::now(),
        tab_route: Some(TabMessageRoute {
            tab_id: route.sender_tab_id.clone().unwrap_or_default(),
            sender_tab_id: None,
            sender_session_id: None,
            reroutes: 0,
            notice: true,
        }),
    };
    warn!(
        directive_id = %directive.id,
        notice_id = %notice.id,
        tab_id = %route.tab_id,
        reason,
        "tab message undeliverable; notifying sender"
    );
    if let DirectiveAttempt::Failed(error) =
        dispatch_directive(runtime.clone(), notice, DirectiveDeliverySource::Initial).await
    {
        warn!(directive_id = %directive.id, error, "undelivered notice failed");
    }
}
