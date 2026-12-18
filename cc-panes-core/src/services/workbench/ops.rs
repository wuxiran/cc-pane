//! 手动操作：建 / 改 / 删 / 父子 / 合并 / 挂会话 / 看过。
use super::state::parse_time;
use super::{new_task_id, now_string, validate_title, WorkbenchService};
use crate::models::workbench::{
    CreateWorkbenchTaskRequest, TaskThread, UpdateWorkbenchTaskRequest, WorkbenchLifecycle,
    WorkbenchTask,
};
use crate::utils::{AppError, AppResult};
use chrono::Utc;

impl WorkbenchService {
    // ============ 手动操作 ============

    pub fn create_task(&self, request: CreateWorkbenchTaskRequest) -> AppResult<TaskThread> {
        let title = validate_title(&request.title)?;
        if request.project_path.trim().is_empty() {
            return Err(AppError::coded(
                "WORKBENCH_PROJECT_REQUIRED",
                "projectPath is required",
            ));
        }
        let now = Utc::now();
        let id = {
            let _guard = self.lock();
            if let Some(parent) = request.parent.as_deref() {
                self.check_parent(None, parent)?;
            }
            if let Some(follows) = request.follows.as_deref() {
                self.require_task(follows)?;
            }
            let origin = match request.origin.as_deref() {
                Some("agent") => "agent",
                _ => "user",
            };
            let task = WorkbenchTask {
                id: new_task_id(),
                title,
                title_locked: true,
                title_placeholder: false,
                goal: request.goal.filter(|goal| !goal.trim().is_empty()),
                project_path: request.project_path,
                workspace_name: request.workspace_name,
                lifecycle: WorkbenchLifecycle::Active,
                snooze_until: None,
                todo_id: None,
                parent_id: request.parent,
                follows_id: request.follows,
                split: None,
                origin: origin.to_string(),
                pending_cli: request.pending_cli,
                created_at: now_string(now),
                updated_at: now_string(now),
                last_touched_at: now_string(now),
                done_at: None,
            };
            self.repo.upsert_task(&task)?;
            let goal_text = task.goal.clone().unwrap_or_else(|| task.title.clone());
            self.add_event(&task.id, now, "goal", origin, &goal_text, None, None)?;
            task.id
        };
        self.emit_changed(Some(&id));
        self.get_thread(&id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {id}")))
    }

    /// 父子关系校验：最多两层，不能成环，不能挂到自己。
    pub(super) fn check_parent(
        &self,
        child: Option<&WorkbenchTask>,
        parent_id: &str,
    ) -> AppResult<()> {
        let parent = self.require_task(parent_id)?;
        if let Some(child) = child {
            if child.id == parent.id {
                return Err(AppError::coded(
                    "WORKBENCH_PARENT_SELF",
                    "a task cannot be its own parent",
                ));
            }
            let has_children = self
                .repo
                .list_tasks(true)?
                .iter()
                .any(|task| task.parent_id.as_deref() == Some(child.id.as_str()));
            if has_children {
                return Err(AppError::coded(
                    "WORKBENCH_PARENT_DEPTH",
                    "a task with children cannot become a child (max two levels)",
                ));
            }
        }
        if parent.parent_id.is_some() {
            return Err(AppError::coded(
                "WORKBENCH_PARENT_DEPTH",
                "the parent is already a child task (max two levels)",
            ));
        }
        Ok(())
    }

    pub fn update_task(
        &self,
        id: &str,
        request: UpdateWorkbenchTaskRequest,
    ) -> AppResult<TaskThread> {
        let now = Utc::now();
        {
            let _guard = self.lock();
            let mut task = self.require_task(id)?;
            if let Some(title) = request.title.as_deref() {
                task.title = validate_title(title)?;
                task.title_locked = true;
                task.title_placeholder = false;
            }
            if let Some(goal) = request.goal {
                task.goal = goal.filter(|goal| !goal.trim().is_empty());
            }
            if let Some(parent) = request.parent {
                if let Some(parent_id) = parent.as_deref() {
                    self.check_parent(Some(&task), parent_id)?;
                }
                if task.parent_id != parent {
                    let code = if parent.is_some() {
                        "parent_set"
                    } else {
                        "parent_cleared"
                    };
                    self.add_event(id, now, "decision", "user", "", Some(code), None)?;
                }
                task.parent_id = parent;
            }
            if let Some(snooze) = request.snooze_until {
                task.snooze_until = snooze;
            }
            if let Some(cli) = request
                .pending_cli
                .as_deref()
                .map(str::trim)
                .filter(|cli| !cli.is_empty())
            {
                // 已经有会话的任务不再等认领：续接走 resume，不会和别的新会话抢卡。
                if self.repo.sessions_of_task(id)?.is_empty() {
                    task.pending_cli = Some(cli.to_string());
                }
            }
            if let Some(lifecycle) = request.lifecycle {
                if lifecycle != task.lifecycle {
                    let code = match lifecycle {
                        WorkbenchLifecycle::Done => "marked_done",
                        WorkbenchLifecycle::Archived => "archived",
                        WorkbenchLifecycle::Active => "reopened",
                    };
                    let kind = if lifecycle == WorkbenchLifecycle::Done {
                        "done"
                    } else {
                        "decision"
                    };
                    self.add_event(id, now, kind, "user", "", Some(code), None)?;
                    task.done_at = (lifecycle == WorkbenchLifecycle::Done).then(|| now_string(now));
                }
                task.lifecycle = lifecycle;
            }
            task.updated_at = now_string(now);
            self.repo.upsert_task(&task)?;
        }
        self.emit_changed(Some(id));
        self.get_thread(id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {id}")))
    }

    pub fn delete_task(&self, id: &str) -> AppResult<bool> {
        let removed = {
            let _guard = self.lock();
            self.repo.delete_task(id)?
        };
        if removed {
            self.emit_changed(Some(id));
        }
        Ok(removed)
    }

    /// 合并回去：把 `source` 的会话段、脉络并进 `target`，`source` 删除（docs/118 §7.8）。
    /// 同一会话被 /clear 切开的相邻两段会拼回一段。
    pub fn merge_tasks(&self, source: &str, target: &str) -> AppResult<TaskThread> {
        if source == target {
            return Err(AppError::coded(
                "WORKBENCH_MERGE_SELF",
                "cannot merge a task into itself",
            ));
        }
        let now = Utc::now();
        {
            let _guard = self.lock();
            let source_task = self.require_task(source)?;
            let mut target_task = self.require_task(target)?;
            let source_sessions = self.repo.sessions_of_task(source)?;
            let target_sessions = self.repo.sessions_of_task(target)?;
            for segment in &source_sessions {
                let adjacent = target_sessions.iter().find(|row| {
                    row.session_id == segment.session_id && row.range_to == Some(segment.range_from)
                });
                if let Some(prev) = adjacent {
                    let mut joined = prev.clone();
                    joined.range_to = segment.range_to;
                    joined.turns += segment.turns;
                    joined.last_prompt = segment.last_prompt.clone().or(joined.last_prompt);
                    joined.last_turn_end_at =
                        segment.last_turn_end_at.clone().or(joined.last_turn_end_at);
                    joined.needs_since = segment.needs_since.clone();
                    joined.ended_at = segment.ended_at.clone();
                    joined.exit_code = segment.exit_code;
                    joined.transcript_path =
                        segment.transcript_path.clone().or(joined.transcript_path);
                    self.repo
                        .delete_segment(source, &segment.session_id, segment.range_from)?;
                    self.repo.upsert_session(&joined)?;
                }
            }
            self.repo.move_sessions(source, target)?;
            self.repo.move_events(source, target)?;
            self.repo.move_schedules(source, target)?;
            self.repo.delete_digests_of_task(source)?;
            // 子任务与接续关系改指向 target。
            for mut task in self.repo.list_tasks(true)? {
                let mut touched = false;
                if task.parent_id.as_deref() == Some(source) {
                    task.parent_id = Some(target.to_string());
                    touched = true;
                }
                if task.follows_id.as_deref() == Some(source) {
                    task.follows_id = (task.id != target).then(|| target.to_string());
                    touched = true;
                }
                if touched && task.id != source {
                    self.repo.upsert_task(&task)?;
                }
            }
            if target_task.follows_id.as_deref() == Some(source) {
                target_task.follows_id = source_task.follows_id.clone();
            }
            if target_task.lifecycle != WorkbenchLifecycle::Active
                && source_task.lifecycle == WorkbenchLifecycle::Active
            {
                target_task.lifecycle = WorkbenchLifecycle::Active;
                target_task.done_at = None;
            }
            target_task.updated_at = now_string(now);
            target_task.last_touched_at = now_string(now);
            self.repo.upsert_task(&target_task)?;
            self.add_event(
                target,
                now,
                "decision",
                "user",
                &source_task.title,
                Some("merged"),
                None,
            )?;
            self.rewrite_links_for_merge(source, target)?;
            self.repo.delete_task(source)?;
        }
        self.emit_changed(Some(target));
        self.get_thread(target)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {target}")))
    }

    /// 把会话（当前段）手动挂到某个任务（「移到任务…」）。
    pub fn attach_session(&self, task_id: &str, session_id: &str) -> AppResult<TaskThread> {
        let now = Utc::now();
        {
            let _guard = self.lock();
            self.require_task(task_id)?;
            let context = self.env.session_context(session_id).unwrap_or_default();
            let (range_from, carry) = match self.repo.current_segment(session_id)? {
                Some(current) if current.task_id == task_id => {
                    return self
                        .get_thread(task_id)?
                        .ok_or_else(|| AppError::NotFound(task_id.to_string()));
                }
                Some(mut current) => {
                    let at = current.absolute_turn();
                    current.range_to = Some(at);
                    self.repo.upsert_session(&current)?;
                    (at, Some(current))
                }
                None => (0, None),
            };
            let segment = self.new_segment(
                task_id,
                session_id,
                &context,
                range_from,
                now,
                carry.as_ref(),
            );
            self.repo.upsert_session(&segment)?;
        }
        self.emit_changed(Some(task_id));
        self.get_thread(task_id)?
            .ok_or_else(|| AppError::NotFound(format!("workbench task not found: {task_id}")))
    }

    /// 用户看到了这个会话（聚焦 / 带我去）：清「待验收」。返回是否有变化。
    pub fn mark_seen(&self, session_id: &str) -> AppResult<bool> {
        let now = Utc::now();
        let changed = {
            let _guard = self.lock();
            let Some(segment) = self.repo.current_segment(session_id)? else {
                return Ok(false);
            };
            let already = parse_time(segment.last_seen_at.as_deref().unwrap_or_default());
            let turn_end = parse_time(segment.last_turn_end_at.as_deref().unwrap_or_default());
            // 只有在「这轮结束后还没看过」时才落库，聚焦抖动不写盘。
            let stale = match (already, turn_end) {
                (Some(seen), Some(end)) => seen < end,
                (None, Some(_)) => true,
                _ => false,
            };
            if stale {
                self.repo.set_last_seen(session_id, &now_string(now))?;
                if let Some(mut task) = self.repo.get_task(&segment.task_id)? {
                    task.last_touched_at = now_string(now);
                    self.repo.upsert_task(&task)?;
                }
                Some(segment.task_id)
            } else {
                None
            }
        };
        if let Some(task_id) = changed.as_deref() {
            self.emit_changed(Some(task_id));
        }
        Ok(changed.is_some())
    }
}
