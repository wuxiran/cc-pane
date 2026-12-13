//! TaskBinding 与 leader/worker 协作的 MCP 工具（docs/121 1.13）：CRUD / 查询、
//! report_to_leader、ask_leader、answer_worker_permission、retry_task、send_to_worker。
use super::*;

#[tool_router(router = binding_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 创建 TaskBinding（编排任务记录）。
    #[tool]
    pub(super) async fn create_task_binding(
        &self,
        Parameters(params): Parameters<McpCreateTaskBindingParams>,
    ) -> String {
        use crate::models::task_binding::{CreateTaskBindingRequest, TaskBindingRole};
        info!(title = %params.title, "mcp::create_task_binding");

        let req = CreateTaskBindingRequest {
            title: params.title,
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: params.normalized_plan_path,
            prompt: params.prompt,
            session_id: params.session_id,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            todo_id: None,
            project_path: params.project_path,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: None,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.create(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 创建 TaskBinding 失败: {}", e),
        }
    }

    /// 更新编排任务的状态、进度、摘要等信息。completed 仅表示 Agent 执行结束，不代表检查通过或用户验收。
    /// 检查与人工验收状态由任务详情中的完成条件和真实检查证据决定，不能通过 status 或 metadata 设置。
    #[tool]
    pub(super) async fn update_task_binding(
        &self,
        Parameters(params): Parameters<McpUpdateTaskBindingParams>,
    ) -> String {
        use crate::models::task_binding::{
            TaskBindingRole, TaskBindingStatus, UpdateTaskBindingRequest,
        };
        info!(id = %params.id, "mcp::update_task_binding");
        let task_id = params.id.clone();
        let metadata = match workflow_tools::merge_validated_result(
            &self.state.task_binding_service,
            &task_id,
            params.metadata,
            params.result,
        ) {
            Ok(metadata) => metadata,
            Err(error) => return format!("错误: {error}"),
        };

        let req = UpdateTaskBindingRequest {
            title: params.title,
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
            prompt: params.prompt,
            session_id: params.session_id,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            status: params
                .status
                .and_then(|s| s.parse::<TaskBindingStatus>().ok()),
            progress: params.progress,
            completion_summary: params.completion_summary,
            exit_code: params.exit_code,
            sort_order: None,
            worker_kind: None,
            metadata,
        };

        match worker_report_requests::update_binding_and_notify(
            CollabCtx::from_app_state(&self.state),
            &task_id,
            req,
        ) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {error}")),
            Err(error) => format!("错误: 更新 TaskBinding 失败: {error}"),
        }
    }

    /// 删除指定 TaskBinding。
    #[tool]
    pub(super) async fn delete_task_binding(
        &self,
        Parameters(params): Parameters<McpDeleteTaskBindingParams>,
    ) -> String {
        info!(id = %params.id, "mcp::delete_task_binding");
        match self.state.task_binding_service.delete(&params.id) {
            Ok(deleted) => serde_json::json!({
                "success": true,
                "deleted": deleted,
                "id": params.id,
            })
            .to_string(),
            Err(e) => format!("错误: 删除 TaskBinding 失败: {}", e),
        }
    }

    /// 根据终端会话 ID 查找 TaskBinding。
    #[tool]
    pub(super) async fn find_task_binding_by_session(
        &self,
        Parameters(params): Parameters<McpFindTaskBindingBySessionParams>,
    ) -> String {
        debug!(session_id = %params.session_id, "mcp::find_task_binding_by_session");
        match self
            .state
            .task_binding_service
            .find_by_session_id(&params.session_id)
        {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询 TaskBinding 失败: {}", e),
        }
    }

    /// 兼容旧调用方：等同 get_task_status(bindingId)。
    #[tool]
    pub(super) async fn get_task_dispatch(
        &self,
        Parameters(params): Parameters<McpGetTaskDispatchParams>,
    ) -> String {
        self.task_dispatch_status(&params.binding_id)
    }

    /// worker 主动向 leader 上报状态 / 摘要（自动上报没触发时用）。
    #[tool]
    pub(super) async fn report_to_leader(
        &self,
        Parameters(params): Parameters<McpReportToLeaderParams>,
    ) -> String {
        info!(worker_id = %params.worker_id, "mcp::report_to_leader");
        let result =
            worker_report_requests::report(CollabCtx::from_app_state(&self.state), params).await;
        serde_json::to_string(&result).unwrap_or_else(|error| format!("错误: 序列化失败: {error}"))
    }

    /// worker 向自己的 leader 提问（代替 AskUserQuestion）。leader 能推出答案就直接用
    /// send_to_worker 回答，推不出再问用户。调用后结束本轮等回复，不要轮询。
    #[tool]
    pub(super) async fn ask_leader(
        &self,
        Parameters(params): Parameters<McpAskLeaderParams>,
        extensions: Extensions,
    ) -> String {
        let reply = |value: serde_json::Value| value.to_string();
        if params.question.trim().is_empty() {
            return reply(serde_json::json!({"error":"question 不能为空"}));
        }
        let service = &self.state.task_binding_service;
        let worker = match params
            .worker_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => service.get(id).map_err(|e| e.to_string()),
            None => match resolve_caller_session_id(&self.state, &extensions) {
                Ok(session_id) => service
                    .find_by_session_id(&session_id)
                    .map_err(|e| e.to_string()),
                Err(error) => Err(error),
            },
        };
        let worker = match worker {
            Ok(Some(worker)) => worker,
            Ok(None) => {
                return reply(serde_json::json!({
                    "error":"找不到你的任务绑定：你不是被派出的 worker，直接问用户即可"
                }))
            }
            Err(error) => return reply(serde_json::json!({"error":error})),
        };
        info!(worker_id = %worker.id, "mcp::ask_leader");
        let Some(leader_id) = worker.parent_id.clone() else {
            return reply(serde_json::json!({
                "error":"你没有 leader（不是被派出的 worker），直接问用户即可"
            }));
        };
        let text = worker_supervision::worker_question_text(
            &worker,
            &params.question,
            &params.options,
            params.recommended.as_deref(),
        );
        match worker_supervision::notify_leader(
            &CollabCtx::from_app_state(&self.state),
            &leader_id,
            &worker,
            text,
        )
        .await
        {
            Ok(()) => reply(serde_json::json!({
                "sent": true,
                "next": "结束本轮等待：leader 会用 [leader-directive] 回答你。不要用 AskUserQuestion，也不要轮询。",
            })),
            Err(error) => reply(serde_json::json!({
                "error": format!("没能送到 leader（{error}），直接问用户即可"),
            })),
        }
    }

    /// leader 审批 worker 的权限请求（[worker-permission]）。allow 放行一次；deny 拒绝并把 reason 告诉 worker。
    /// 拿不准就不要回，超时后会转给用户。
    #[tool]
    pub(super) async fn answer_worker_permission(
        &self,
        Parameters(params): Parameters<McpAnswerWorkerPermissionParams>,
        extensions: Extensions,
    ) -> String {
        let reply = |value: serde_json::Value| value.to_string();
        let verdict = match params.decision.trim() {
            "allow" => worker_permissions::PermissionVerdict::Allow,
            "deny" => worker_permissions::PermissionVerdict::Deny(
                params
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("超出任务范围")
                    .to_string(),
            ),
            other => {
                return reply(serde_json::json!({
                    "error": format!("decision 只能是 allow 或 deny，收到 {other}")
                }))
            }
        };
        let caller =
            match resolve_caller_session_id(&self.state, &extensions).and_then(|session_id| {
                self.state
                    .task_binding_service
                    .find_by_session_id(&session_id)
                    .map_err(|e| e.to_string())
            }) {
                Ok(Some(binding)) => binding,
                Ok(None) => return reply(serde_json::json!({"error":"你不是 leader，不能审批"})),
                Err(error) => return reply(serde_json::json!({"error":error})),
            };
        info!(request_id = %params.request_id, leader_id = %caller.id, "mcp::answer_worker_permission");
        match worker_permissions::answer(params.request_id.trim(), &caller.id, verdict) {
            Ok(()) => reply(serde_json::json!({"ok": true})),
            Err(error) => reply(serde_json::json!({"error": error})),
        }
    }

    /// 原样重派一个失败的 dispatch_task 任务（同 prompt/CLI/工作区，新会话、仍挂在原 leader 下）。
    /// 同一任务失败满 3 次即熔断、拒绝重派：那时应把情况交给用户决定。
    #[tool]
    pub(super) async fn retry_task(
        &self,
        Parameters(params): Parameters<McpRetryTaskParams>,
    ) -> String {
        let binding_id = params.binding_id.trim();
        info!(binding_id, "mcp::retry_task");
        let reply = |value: serde_json::Value| value.to_string();
        let original = match self.state.task_binding_service.get(binding_id) {
            Ok(Some(binding)) => binding,
            Ok(None) => return reply(serde_json::json!({"error":"task binding not found"})),
            Err(error) => return reply(serde_json::json!({"error":error.to_string()})),
        };
        let attempts =
            worker_supervision::task_attempts(&self.state.task_binding_service, &original);
        if attempts >= worker_supervision::MAX_TASK_ATTEMPTS {
            return reply(serde_json::json!({
                "error": format!(
                    "已熔断：同一任务已失败 {attempts} 次，不再重派。把情况和你的判断告诉用户，由用户决定。"
                ),
                "attempts": attempts,
            }));
        }
        let _claim = match self.state.retry_gate.enter(binding_id) {
            Ok(claim) => claim,
            Err(error) => return reply(serde_json::json!({"error":error})),
        };
        match self.retry_binding(binding_id).await {
            Ok(next) => reply(serde_json::json!({
                "bindingId": next.id,
                "sessionId": next.session_id,
                "attempt": attempts + 1,
                "maxAttempts": worker_supervision::MAX_TASK_ATTEMPTS,
                "next": "结束本轮即可：完成、失败或卡住都会自动通知你，不要轮询。",
            })),
            Err(error) => reply(serde_json::json!({"error":error})),
        }
    }

    /// leader 给一个或全部 worker 下发独立指令；worker 忙时按接收顺序排队补投。
    #[tool]
    pub(super) async fn send_to_worker(
        &self,
        Parameters(params): Parameters<McpSendToWorkerParams>,
        extensions: Extensions,
    ) -> String {
        info!(
            worker_session_id = params.worker_session_id.as_deref().unwrap_or(""),
            plan_id = params.plan_id.as_deref().unwrap_or(""),
            message_len = params.message.len(),
            "mcp::send_to_worker"
        );
        let mut result = SendToWorkerResult::default();
        if params.message.trim().is_empty() {
            result.error = Some("message 不能为空".to_string());
            return serde_json::to_string(&result).unwrap_or_default();
        }

        let caller_session_id = match resolve_caller_session_id(&self.state, &extensions) {
            Ok(session_id) => session_id,
            Err(error) => {
                result.error = Some(error);
                return serde_json::to_string(&result).unwrap_or_default();
            }
        };
        let (leader, targets) = match resolve_directive_targets(
            &self.state.task_binding_service,
            &caller_session_id,
            params.worker_session_id.as_deref(),
            params.plan_id.as_deref(),
        ) {
            Ok(targets) => targets,
            Err(error) => {
                result.error = Some(error);
                return serde_json::to_string(&result).unwrap_or_default();
            }
        };

        let runtime = CollabCtx::from_app_state(&self.state);
        let submit = params.submit.unwrap_or(true);
        for target in targets {
            let Some(session_id) = target.session_id.clone() else {
                result.failed.push(DirectiveFailure {
                    worker_session_id: None,
                    worker_binding_id: target.worker_binding_id,
                    reason: "worker TaskBinding 缺少 sessionId".to_string(),
                });
                continue;
            };
            let directive_id = uuid::Uuid::new_v4().to_string();
            let message = externalize_long_prompt(
                &target.project_path,
                &directive_id,
                params.message.clone(),
            );
            let directive = PendingDirective {
                id: directive_id,
                kind: DirectiveKind::LeaderDirective,
                leader_binding_id: leader.id.clone(),
                worker_binding_id: target.worker_binding_id.clone(),
                worker_session_id: session_id.clone(),
                workspace_id: pipe_workspace_id(
                    leader.workspace_name.as_deref(),
                    Some(&target.project_path),
                ),
                message,
                submit,
                attempt: 0,
                queued_at: std::time::Instant::now(),
                tab_route: None,
            };
            match dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial)
                .await
            {
                DirectiveAttempt::Delivered => result.delivered.push(session_id),
                DirectiveAttempt::Queued => result.queued.push(session_id),
                DirectiveAttempt::Failed(reason) => result.failed.push(DirectiveFailure {
                    worker_session_id: Some(session_id),
                    worker_binding_id: target.worker_binding_id,
                    reason,
                }),
            }
        }

        serde_json::to_string(&result)
            .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error))
    }

    /// 查询编排任务列表（按状态、项目路径过滤）；fields 投影 / compact 截断 prompt 控制返回体积
    #[tool]
    pub(super) async fn query_task_bindings(
        &self,
        Parameters(params): Parameters<McpQueryTaskBindingsParams>,
    ) -> String {
        use crate::models::task_binding::{TaskBindingQuery, TaskBindingRole, TaskBindingStatus};
        debug!("mcp::query_task_bindings");

        let query = TaskBindingQuery {
            status: params
                .status
                .and_then(|s| s.parse::<TaskBindingStatus>().ok()),
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
            pane_id: params.pane_id,
            session_id: params.session_id,
            resume_id: params.resume_id,
            project_path: params.project_path,
            workspace_name: params.workspace_name,
            search: params.search,
            limit: params.limit,
            offset: None,
        };

        match self.state.task_binding_service.query(query) {
            Ok(mut result) => {
                // 紧凑模式（issue #64-#2）：prompt 截断为前 200 字、丢弃 metadata，
                // 避免默认返回体超出 MCP 工具上限被截断落盘。
                if params.compact.unwrap_or(false) {
                    compact_task_bindings(&mut result.items);
                }
                task_binding_query_json(&result, params.fields.as_deref())
                    .unwrap_or_else(|error| format!("错误: 序列化失败: {error}"))
            }
            Err(e) => format!("错误: 查询 TaskBindings 失败: {}", e),
        }
    }
}

/// Serializes a query page, optionally keeping only the requested item fields
/// (issue #64-#2). Unknown names are ignored; `id` is always kept so callers can
/// follow up with get_task_status.
fn task_binding_query_json(
    result: &TaskBindingQueryResult,
    fields: Option<&[String]>,
) -> std::result::Result<String, serde_json::Error> {
    let fields: Option<Vec<&str>> = fields
        .map(|fields| {
            fields
                .iter()
                .map(|field| field.trim())
                .filter(|field| !field.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|fields| !fields.is_empty());
    let Some(fields) = fields else {
        return serde_json::to_string(result);
    };
    let mut value = serde_json::to_value(result)?;
    if let Some(items) = value
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
    {
        for item in items {
            if let Some(object) = item.as_object_mut() {
                object.retain(|key, _| key == "id" || fields.contains(&key.as_str()));
            }
        }
    }
    serde_json::to_string(&value)
}

fn compact_task_bindings(items: &mut [TaskBinding]) {
    for item in items {
        if let Some(prompt) = &mut item.prompt {
            let count = prompt.chars().count();
            if count > 200 {
                let head: String = prompt.chars().take(200).collect();
                *prompt = format!("{head}…（共 {count} 字）");
            }
        }
        item.metadata = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn task_binding_query_fields_projection_keeps_only_requested_fields_and_id() {
        let mut item = test_pending_report_worker("projected");
        item.prompt = Some("x".repeat(5000));
        item.metadata = Some(serde_json::json!({ "large": "payload" }));
        let result = TaskBindingQueryResult {
            items: vec![item],
            total: 1,
            has_more: false,
            revision: Some("rev".to_string()),
        };
        let fields = vec![
            "title".to_string(),
            "status".to_string(),
            " updatedAt ".to_string(),
            "noSuchField".to_string(),
        ];

        let projected: serde_json::Value =
            serde_json::from_str(&task_binding_query_json(&result, Some(&fields)).unwrap())
                .unwrap();
        let object = projected["items"][0].as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "status", "title", "updatedAt"]);
        assert_eq!(projected["total"], 1);
        assert_eq!(projected["hasMore"], false);
        assert_eq!(projected["revision"], "rev");

        // No / empty projection keeps the full legacy shape.
        for fields in [None, Some(&[][..]), Some(&[" ".to_string()][..])] {
            let full: serde_json::Value =
                serde_json::from_str(&task_binding_query_json(&result, fields).unwrap()).unwrap();
            assert!(full["items"][0]["prompt"].as_str().unwrap().len() == 5000);
            assert!(full["items"][0]["metadata"].is_object());
        }
    }

    #[test]
    fn compact_task_bindings_truncates_unicode_prompts_and_drops_metadata() {
        let mut short = test_pending_report_worker("short");
        short.prompt = Some("简短提示".to_string());
        short.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut long = test_pending_report_worker("long");
        long.prompt = Some("界".repeat(205));
        long.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut items = vec![short, long];

        compact_task_bindings(&mut items);

        assert_eq!(items[0].prompt.as_deref(), Some("简短提示"));
        assert_eq!(
            items[1]
                .prompt
                .as_ref()
                .unwrap()
                .chars()
                .take(200)
                .collect::<String>(),
            "界".repeat(200)
        );
        assert!(items[1]
            .prompt
            .as_ref()
            .unwrap()
            .ends_with("…（共 205 字）"));
        assert!(items.iter().all(|item| item.metadata.is_none()));
    }
}
