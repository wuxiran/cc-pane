//! 窄上下文（docs/121 2.7）：从 `AppState` 组合根取出某一领域实际要用的那几个共享句柄。
//!
//! `CollabCtx` 合并了原来的 `ReportRuntime`（worker report 补投）与 `DirectiveRuntime`
//! （leader directive / 跨面板消息补投）：两者本来就取同一个 `AppState` 里的同一组 `Arc`，
//! 合并后队列、锁、缓存仍与 `AppState` 共享（见 `app_state_tests`）。
use super::*;

/// 协作（report / directive 投递与补投）所需的共享状态。`Clone` 只克隆 `Arc`。
#[derive(Clone)]
pub(super) struct CollabCtx {
    pub(super) terminal_backend: Arc<TerminalBackendState>,
    pub(super) session_state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    pub(super) task_binding_service: Arc<crate::services::TaskBindingService>,
    pub(super) pipe_event_service: Arc<PipeEventService>,
    // ---- worker report 补投 ----
    pub(super) pending_worker_reports: Arc<Mutex<PendingReportMap>>,
    pub(super) report_delivery_locks: Arc<ReportDeliveryLocks>,
    pub(super) sent_report_keys: Arc<Mutex<SentReportCache>>,
    pub(super) failed_report_events: Arc<Mutex<FailedReportCache>>,
    pub(super) dsh_service: Arc<cc_panes_core::services::DshService>,
    // ---- leader directive / 跨面板消息补投 ----
    pub(super) pending_directives: Arc<Mutex<PendingDirectiveMap>>,
    pub(super) directive_delivery_locks: Arc<DirectiveDeliveryLocks>,
}

impl CollabCtx {
    pub(super) fn from_app_state(state: &AppState) -> Self {
        Self {
            terminal_backend: state.terminal_backend.clone(),
            session_state_machine: state.session_state_machine.clone(),
            task_binding_service: state.task_binding_service.clone(),
            pipe_event_service: state.pipe_event_service.clone(),
            pending_worker_reports: state.pending_worker_reports.clone(),
            report_delivery_locks: state.report_delivery_locks.clone(),
            sent_report_keys: state.sent_report_keys.clone(),
            failed_report_events: state.failed_report_events.clone(),
            dsh_service: state.dsh_service.clone(),
            pending_directives: state.pending_directives.clone(),
            directive_delivery_locks: state.directive_delivery_locks.clone(),
        }
    }
}
