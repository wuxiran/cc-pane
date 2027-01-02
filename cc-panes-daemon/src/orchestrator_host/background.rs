//! All background work belongs to a single host term. PTY callbacks can run
//! outside tokio, so install a weak callback and capture the term's handle.
use std::sync::Arc;
use std::time::Duration;

use cc_panes_core::services::{terminal_service::SessionStatus, StateTransition};
use cc_panes_orchestrator::service::{
    context::CollabCtx, directives, reports, turn_notice, worker_supervision, AppState,
};
use tokio::{runtime::Handle, task::JoinHandle};

use super::surface::TermSurface;

struct Listeners {
    state: AppState,
    runtime: Handle,
    collab: CollabCtx,
}

impl Listeners {
    fn changed(&self, transition: &StateTransition) {
        let state = &self.state;
        let id = &transition.pty_session_id;
        // The worker report path rereads this status. It must be visible first.
        state
            .local_terminal_service
            .apply_hook_status(id, transition.to);
        let notifier = &state.notifier;
        match transition.to {
            SessionStatus::Idle => turn_notice::notify_turn_end(state, transition),
            SessionStatus::WaitingInput => notifier.waiting_input(id, None),
            SessionStatus::Error => notifier.error(id, transition.error_type.as_deref(), None),
            SessionStatus::Exited => {
                let pty_exit = transition.trigger_event == "pty-exit";
                if !pty_exit {
                    notifier.session_exited(id, 0, None);
                }
                let runner = state.runner_service.clone();
                let sid = id.clone();
                self.runtime.spawn_blocking(move || {
                    let _ = runner.mark_exited_by_session(&sid, (!pty_exit).then_some(0));
                });
            }
            SessionStatus::ToolRunning => {
                let t = transition.clone();
                let sm = state.session_state_machine.clone();
                let notifier = notifier.clone();
                self.runtime.spawn(async move {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    if sm.snapshot(&t.pty_session_id).is_some_and(|s| {
                        s.status == SessionStatus::ToolRunning
                            && s.current_tool_use_id == t.tool_use_id
                    }) {
                        notifier.slow_tool(
                            &t.pty_session_id,
                            t.tool_name.as_deref().unwrap_or("tool"),
                            t.tool_use_id.as_deref(),
                            60,
                            None,
                        );
                    }
                });
            }
            _ => {}
        }
        let collab = &self.collab;
        match reports::pending_flush_action(transition.to) {
            reports::PendingFlushAction::Flush => {
                let pending = collab
                    .pending_worker_reports
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(id)
                    .is_some_and(|q| !q.is_empty());
                if pending {
                    self.runtime
                        .spawn(reports::flush_pending_reports(collab.clone(), id.clone()));
                }
            }
            reports::PendingFlushAction::Clear => {
                let reason = if transition.to == SessionStatus::Error {
                    "leader-error"
                } else {
                    "leader-exited"
                };
                reports::clear_pending_reports_and_emit(collab, id, reason);
            }
            reports::PendingFlushAction::None => {}
        }
        cc_panes_orchestrator::service::binding_outcome::record_transition(state, transition);
        if let Some(workbench) = state.late_services.workbench.get() {
            let t = transition.clone();
            self.runtime.spawn_blocking(move || {
                if matches!(
                    workbench.note_transition(&t.pty_session_id, t.from, t.to),
                    Ok(true)
                ) {
                    let _ = workbench.refresh_digest_settled(&t.pty_session_id);
                }
            });
        }
    }
}

pub(super) struct Background {
    listeners: Option<Arc<Listeners>>,
    tasks: Vec<JoinHandle<()>>,
}

impl Background {
    pub(super) fn start(surface: &TermSurface) -> Self {
        let runtime = surface.handle();
        let _enter = runtime.enter();
        let state = surface.state();
        let collab = CollabCtx::from_app_state(state);
        let listeners = Arc::new(Listeners {
            state: state.clone(),
            runtime: runtime.clone(),
            collab: collab.clone(),
        });
        let weak = Arc::downgrade(&listeners);
        let sm = &state.session_state_machine;
        sm.subscribe(Arc::new(move |transition| {
            if let Some(active) = weak.upgrade() {
                active.changed(transition);
            }
        }));
        let transitions = sm.subscribe_transitions();
        let mut tasks =
            worker_supervision::install(collab.clone(), state.launch_history_service.clone());
        tasks.push(runtime.spawn(reports::run_pending_report_level_scan(collab.clone())));
        // 退出事件丢了的顶层任务：会话列表就绪后对账一次。
        let reconcile_state = state.clone();
        tasks.push(runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            cc_panes_orchestrator::service::binding_outcome::reconcile_top_level_tasks(
                &reconcile_state,
            )
            .await;
        }));
        tasks.push(runtime.spawn(directives::run_pending_directive_level_scan(collab.clone())));
        tasks.push(
            runtime.spawn(directives::run_pending_directive_transition_consumer(
                collab,
                transitions,
            )),
        );
        state.local_terminal_service.set_state_machine(sm.clone());
        Self {
            listeners: Some(listeners),
            tasks,
        }
    }

    fn cancel(&mut self) {
        if let Some(active) = self.listeners.take() {
            active
                .state
                .local_terminal_service
                .detach_state_machine(&active.state.session_state_machine);
        }
        for task in &self.tasks {
            task.abort();
        }
    }

    /// Stop autonomous writers before draining. Keep the synchronous listener
    /// installed until the last admitted hook has finished.
    pub(super) async fn stop_tasks(&mut self) -> bool {
        for task in &self.tasks {
            task.abort();
        }
        let wait = async {
            for task in self.tasks.drain(..) {
                if task.await.is_err_and(|e| !e.is_cancelled()) {
                    return false;
                }
            }
            true
        };
        tokio::time::timeout(Duration::from_millis(250), wait)
            .await
            .unwrap_or(false)
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.cancel();
    }
}
