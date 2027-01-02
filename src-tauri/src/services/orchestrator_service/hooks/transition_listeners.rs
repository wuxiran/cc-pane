//! 状态机 listener（docs/121 1.15）：`start()` 注册的「状态回写 + 通知」与「worker report
//! 补投」两个 listener，及其注册顺序。
use super::*;

/// 按固定顺序注册 `start()` 的两个状态机 listener：先 [`subscribe_status_notification_listener`]
/// （状态回写 + 通知），再 [`subscribe_worker_report_flush_listener`]（补投依赖前者已回写的状态）。
/// `spawn` 同时用于长工具复查定时器与补投任务。
pub(super) fn install_transition_listeners(
    state: &AppState,
    turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
    spawn: TimerSpawner,
) {
    subscribe_status_notification_listener(state, turn_notify_registry, spawn.clone());
    subscribe_worker_report_flush_listener(state, spawn);
    subscribe_workbench_listener(state);
    subscribe_binding_outcome_listener(state);
}

/// 顶层任务（没有 parent 的 `role=task`）跟随会话推进：一轮结束 → completed、
/// API 错误 → failed、接着干活 → running。没有 leader 会来收口这类绑定。
pub(super) fn subscribe_binding_outcome_listener(state: &AppState) {
    let state_for_listener = state.clone();
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| {
            cc_panes_orchestrator::service::binding_outcome::record_transition(
                &state_for_listener,
                transition,
            );
        },
    ));
}

/// 工作台（docs/118 §5/§6.1）：一轮结束 / 等输入 / 报错 / 退出时更新会话段，并按需刷新
/// fallback 摘要。摘要要读会话记录尾部，放到独立线程，不占 hook 线程也不占 `spawn`
/// （`spawn` 的派发次数被补投测试当作观测点）。工作台未托管（测试 / 极早期）时什么都不做。
pub(super) fn subscribe_workbench_listener(state: &AppState) {
    let workbench = state.late_services.workbench.clone();
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| {
            let Some(service) = workbench.get() else {
                return;
            };
            let session_id = transition.pty_session_id.clone();
            match service.note_transition(&session_id, transition.from, transition.to) {
                Ok(true) => {
                    let spawned = std::thread::Builder::new()
                        .name("workbench-digest".to_string())
                        .spawn(move || {
                            if let Err(error) = service.refresh_digest_settled(&session_id) {
                                tracing::debug!(%error, session_id, "[workbench] digest refresh failed");
                            }
                        });
                    if let Err(error) = spawned {
                        tracing::debug!(%error, "[workbench] digest thread spawn failed");
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, session_id, "[workbench] note transition failed");
                }
            }
        },
    ));
}

/// 长工具复查定时器的派发方式：生产是 `tauri::async_runtime::spawn`（listener 在 hook/PTY 线程
/// 同步回调，不一定在 tokio 上下文里），测试换成测试运行时的句柄以便用暂停时钟。
/// worker report 补投 listener 的补投任务也经它派发。
type TimerSpawner = Arc<dyn Fn(Pin<Box<dyn Future<Output = ()> + Send>>) + Send + Sync>;

/// 把 SessionStateMachine 的状态跃迁桥接到通知端口（阶段 2.6 起从 `start()` 抽出，只为可测）。
///
/// 注册一个 listener：每次状态跃迁
///   (a) 写回 TerminalService::apply_hook_status → 让 status Mutex + emit
///       TERMINAL_STATUS 事件给前端看到新状态（这是端到端能通的关键，修 P0）
///   (b) 判断要不要发通知（NotificationService）
/// listener 闭包持有 notify_popup 解析器 / notifier / terminal_service
/// 的 Arc / clone。
///
/// 必须先于 worker report 补投 listener 注册（`SessionStateMachine` 按注册顺序遍历）。
pub(super) fn subscribe_status_notification_listener(
    state: &AppState,
    turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
    spawn_timer: TimerSpawner,
) {
    let notify_popup = state.late_services.notify_popup.clone();
    let notifier = state.notifier.clone();
    // 走 backend：daemon 模式下会话在 daemon 进程，状态回写必须打到 daemon，
    // 否则前端桥接轮询 get_session_status 看不到 hook 细分状态（Thinking/ToolRunning…）。
    let backend_for_status = state.terminal_backend.backend();
    let runner_svc_listener = state.runner_service.clone();
    let state_machine_for_timer = state.session_state_machine.clone();
    let turn_notify_for_listener = turn_notify_registry;
    let state_for_turn_end = state.clone();
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| {
            use cc_panes_core::services::terminal_service::SessionStatus;

            // 第一步：写回 TerminalSession.status + emit TERMINAL_STATUS
            let _ = backend_for_status
                .apply_hook_status(&transition.pty_session_id, transition.to);

            // turn_notify 标记失效：进入忙碌态 = 下一轮开始，上一轮的
            // 「已富通知」标记作废（覆盖计划口径的 Idle→忙碌，也覆盖
            // WaitingInput→忙碌等续跑路径；clear 不存在的标记是 no-op）。
            if transition.to.is_busy() {
                turn_notify_for_listener.clear(&transition.pty_session_id);
            }

            // 通知卡片的「耗时」：进入忙碌态起表；从等待输入 / 忙碌态继续算同一轮。
            if let Some(popup) = notify_popup.get() {
                let continues_turn = transition.from.is_busy()
                    || matches!(transition.from, SessionStatus::WaitingInput);
                popup.note_transition(
                    &transition.pty_session_id,
                    continues_turn,
                    transition.to.is_busy(),
                );
                if matches!(transition.to, SessionStatus::Exited) {
                    popup.forget_session(&transition.pty_session_id);
                }
            }

            // 第二步：按状态决定通知 / 启动 timer
            match &transition.to {
                SessionStatus::Idle => {
                    // AI 本轮已通过 trigger_notification 发过富摘要 → 桌面兜底
                    // "✅ Completed" 跳过（去重契约见 turn_notify_registry.rs）
                    if turn_notify_for_listener
                        .is_marked(&transition.pty_session_id)
                        .is_some()
                    {
                        tracing::debug!(
                            session_id = %transition.pty_session_id,
                            "turn_end desktop fallback skipped: rich AI notification already sent this turn"
                        );
                        return;
                    }
                    // TurnEnd → Idle："✅ 完成"
                    turn_notice::notify_turn_end(&state_for_turn_end, transition);
                }
                SessionStatus::WaitingInput => {
                    // hook 上报 WaitingInput → "🟡 需授权"
                    notifier.waiting_input(
                        &transition.pty_session_id,
                        None,
                    );
                }
                SessionStatus::Error => {
                    notifier.error(
                        &transition.pty_session_id,
                        transition.error_type.as_deref(),
                        None,
                    );
                }
                SessionStatus::Exited => {
                    if transition.trigger_event == "pty-exit" {
                        if let Err(e) = runner_svc_listener
                            .mark_exited_by_session(&transition.pty_session_id, None)
                        {
                            tracing::warn!(
                                session_id = %transition.pty_session_id,
                                err = %e,
                                "runner mark_exited_by_session failed for pty-exit"
                            );
                        }
                        return;
                    }
                    // 通过 SessionEnd hook 进入 → 默认 exit_code = 0
                    // PTY 自然退出由 terminal_service 单独负责（见现有 notify_session_exited）
                    notifier.session_exited(
                        &transition.pty_session_id,
                        0,
                        None,
                    );
                    // Runner Registry：若该 session 关联了 active runner instance，
                    // 把它从 running 标记为 exited（避免下次 plan_runner_launch 把它
                    // 误算成"自身上次残留"）
                    if let Err(e) = runner_svc_listener
                        .mark_exited_by_session(&transition.pty_session_id, Some(0))
                    {
                        tracing::debug!(
                            session_id = %transition.pty_session_id,
                            err = %e,
                            "runner mark_exited_by_session failed"
                        );
                    }
                }
                // ============ 阶段 2.7：长工具 60s timer ============
                //
                // 进入 ToolRunning 时：spawn tokio task 等 60s；到时通过状态机 snapshot
                // 判断 (session, tool_use_id) 是否仍是同一个 ToolRunning。若是，发通知；
                // 否则该工具已结束，自然过期。不需要显式取消机制。
                SessionStatus::ToolRunning => {
                    let session_id = transition.pty_session_id.clone();
                    let tool_use_id = transition.tool_use_id.clone();
                    let tool_name = transition
                        .tool_name
                        .clone()
                        .unwrap_or_else(|| "tool".to_string());
                    let notifier2 = notifier.clone();
                    let sm = state_machine_for_timer.clone();
                    spawn_timer(Box::pin(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        let Some(snap) = sm.snapshot(&session_id) else {
                            return;
                        };
                        // 仍在 ToolRunning 且 tool_use_id 未变
                        let still_running =
                            matches!(snap.status, SessionStatus::ToolRunning)
                                && snap.current_tool_use_id == tool_use_id;
                        if !still_running {
                            return;
                        }
                        notifier2.slow_tool(
                            &session_id,
                            &tool_name,
                            tool_use_id.as_deref(),
                            60,
                            None,
                        );
                    }));
                }
                _ => {}
            }
        },
    ));
}

/// worker report 补投 listener（批次 4 从 `start()` 抽出，只为可测）：leader 回到可投递状态时
/// 把排队的 worker report 补投过去；leader 报错 / 退出时清掉队列并推事件。
///
/// 必须注册在 [`subscribe_status_notification_listener`] **之后**（SessionStateMachine 按注册顺序
/// 遍历）：补投里 send_worker_report_to_leader 会重读 get_all_status，依赖前一个 listener
/// 的 apply_hook_status 先把新状态写回 TerminalService。
/// 回调在 hook/PTY 线程同步执行：这里只做锁内 O(1) 检查 + spawn，重活在异步任务里；
/// `spawn_flush` 生产是 `tauri::async_runtime::spawn`，测试换成测试运行时的句柄。
fn subscribe_worker_report_flush_listener(state: &AppState, spawn_flush: TimerSpawner) {
    let state_for_flush = CollabCtx::from_app_state(state);
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| match pending_flush_action(
            transition.to,
        ) {
            PendingFlushAction::Flush => {
                let has_pending = {
                    let map = state_for_flush
                        .pending_worker_reports
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    map.get(&transition.pty_session_id)
                        .is_some_and(|queue| !queue.is_empty())
                };
                if has_pending {
                    let flush_state = state_for_flush.clone();
                    let sid = transition.pty_session_id.clone();
                    spawn_flush(Box::pin(flush_pending_reports(flush_state, sid)));
                }
            }
            PendingFlushAction::Clear => {
                let dropped = clear_pending_reports_and_emit(
                    &state_for_flush,
                    &transition.pty_session_id,
                    match transition.to {
                        SessionStatus::Error => "leader-error",
                        SessionStatus::Exited => "leader-exited",
                        _ => "leader-unavailable",
                    },
                );
                if dropped > 0 {
                    warn!(
                        session_id = %transition.pty_session_id,
                        to = ?transition.to,
                        dropped,
                        "leader session terminated; dropped pending worker reports"
                    );
                }
            }
            PendingFlushAction::None => {}
        },
    ));
}
