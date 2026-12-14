//! 手动拆分：用户觉得同一个会话后面在干另一件事了，从当前会话拆出一个新任务。
//! 和 `/clear` 的确定性切段同一套表示：旧段在当前轮数收尾，新任务 `follows` 旧任务，
//! `split.how = "user"`，切换图上能看到、也能「合并回去」。
use super::{new_task_id, now_string, validate_title, WorkbenchService};
use crate::models::workbench::{TaskSplit, TaskThread, WorkbenchLifecycle, WorkbenchTask};
use crate::utils::{AppError, AppResult};
use chrono::Utc;

impl WorkbenchService {
    pub fn split_session(
        &self,
        task_id: &str,
        session_id: &str,
        title: &str,
    ) -> AppResult<TaskThread> {
        let title = validate_title(title)?;
        let now = Utc::now();
        let new_id = {
            let _guard = self.lock();
            let source = self.require_task(task_id)?;
            let mut current = match self.repo.current_segment(session_id)? {
                Some(segment) if segment.task_id == task_id => segment,
                _ => {
                    return Err(AppError::coded(
                        "WORKBENCH_SESSION_NOT_IN_TASK",
                        format!("session {session_id} is not currently in task {task_id}"),
                    ))
                }
            };
            let at = current.absolute_turn();
            current.range_to = Some(at);
            self.repo.upsert_session(&current)?;

            let split = TaskSplit {
                at: format!("turn:{at}"),
                how: "user".to_string(),
                confidence: None,
                why: None,
            };
            let task = WorkbenchTask {
                id: new_task_id(),
                title: title.clone(),
                title_locked: true,
                title_placeholder: false,
                goal: None,
                project_path: source.project_path.clone(),
                workspace_name: source.workspace_name.clone(),
                lifecycle: WorkbenchLifecycle::Active,
                snooze_until: None,
                todo_id: None,
                parent_id: None,
                follows_id: Some(source.id.clone()),
                split: Some(split),
                origin: "user".to_string(),
                pending_cli: None,
                created_at: now_string(now),
                updated_at: now_string(now),
                last_touched_at: now_string(now),
                done_at: None,
            };
            self.repo.upsert_task(&task)?;
            let context = self.env.session_context(session_id).unwrap_or_default();
            let segment = self.new_segment(&task.id, session_id, &context, at, now, Some(&current));
            self.repo.upsert_session(&segment)?;
            self.add_event(
                &task.id,
                now,
                "handoff",
                "user",
                "",
                Some("split"),
                Some(session_id),
            )?;
            self.add_event(
                &source.id,
                now,
                "handoff",
                "user",
                &title,
                Some("split_out"),
                Some(session_id),
            )?;
            task.id
        };
        self.emit_changed(Some(&new_id));
        self.get_thread(&new_id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {new_id}")))
    }
}
