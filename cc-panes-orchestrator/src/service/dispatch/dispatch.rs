//! 持久化派发（docs/121 1.14）：dispatch_task / run_durable_dispatch 工具、派发计划与
//! TaskBinding 状态写入、派发信封辅助与 pipe 事件。
use super::*;
use cc_panes_core::services::session_launch::dispatch_running_status;
#[cfg(any(test, feature = "test-support"))]
pub use cc_panes_core::services::session_launch::{
    dispatch_task_environment, parse_launch_cli_tool,
};

/// 信封里的 parentTabId：现场解析到的派发方 tab 优先，其次重派时沿用的旧值，
/// 最后是父 TaskBinding 记录的 tab。
pub fn choose_parent_tab_id(
    live: Option<String>,
    inherited: Option<String>,
    parent_binding_tab: Option<String>,
) -> Option<String> {
    [live, inherited, parent_binding_tab]
        .into_iter()
        .flatten()
        .map(|id| id.trim().to_string())
        .find(|id| !id.is_empty())
}

pub fn reconcile_parent_session_id(
    parent_binding_id: &str,
    requested_session_id: Option<&str>,
    binding_session_id: Option<&str>,
) -> std::result::Result<Option<String>, String> {
    if let (Some(requested), Some(binding)) = (requested_session_id, binding_session_id) {
        if requested != binding {
            return Err(format!(
                "parentSessionId '{}' 与父任务绑定 '{}' 的 sessionId '{}' 不一致",
                requested, parent_binding_id, binding
            ));
        }
    }

    Ok(requested_session_id
        .map(str::to_string)
        .or_else(|| binding_session_id.map(str::to_string)))
}

/// Leader children must participate in plan messaging; ordinary nested tasks
/// remain tasks. Copy plan identity only from a verified parent leader.
pub fn apply_dispatch_parent(request: &mut CreateTaskBindingRequest, parent: Option<&TaskBinding>) {
    let Some(parent) = parent.filter(|parent| parent.role == TaskBindingRole::Leader) else {
        return;
    };
    request.role = Some(TaskBindingRole::Worker);
    request.plan_path = parent.plan_path.clone();
    request.normalized_plan_path = parent.normalized_plan_path.clone();
}

/// 把这次启动实际用的供应商和账号写进信封。启动响应没带（原生启动）时保留请求原值。
/// 两者成对替换：解析出的供应商和请求里的不是同一家时，请求里的账号也不能留着。
pub fn record_resolved_provider(
    envelope: &mut TaskDispatchEnvelope,
    launched: &LaunchTaskResponse,
) {
    let Some(provider_id) = launched.provider_id.as_ref() else {
        return;
    };
    if envelope.provider_id.as_ref() != Some(provider_id) {
        envelope.provider_account_id = None;
    }
    envelope.provider_id = Some(provider_id.clone());
    if launched.provider_account_id.is_some() {
        envelope.provider_account_id = launched.provider_account_id.clone();
    }
}

pub fn dispatch_binding_metadata(envelope: &TaskDispatchEnvelope) -> serde_json::Value {
    serde_json::json!({ "dispatchEnvelope": envelope })
}

/// Dispatch metadata plus caller extras (resultSchema, workflow receipt). Without
/// extras this is exactly [`dispatch_binding_metadata`].
pub fn dispatch_binding_metadata_with(
    envelope: &TaskDispatchEnvelope,
    result_schema: Option<&serde_json::Value>,
    extra: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut metadata = dispatch_binding_metadata(envelope);
    if let Some(schema) = result_schema {
        metadata["resultSchema"] = schema.clone();
    }
    if let Some(serde_json::Value::Object(extra)) = extra {
        for (key, value) in extra {
            metadata[key.as_str()] = value.clone();
        }
    }
    metadata
}

pub use cc_panes_core::orchestration::pipe::pipe_workspace_id;

#[derive(Debug, Clone)]
pub struct PipeEventSpec {
    pub correlation_id: String,
    pub attempt: u32,
    workspace_id: String,
    kind: PipeEventKind,
    pub phase: PipeEventPhase,
    from_binding: Option<String>,
    to_binding: Option<String>,
    from_session: Option<String>,
    to_session: Option<String>,
    summary: String,
    reason: Option<String>,
}

impl PipeEventSpec {
    pub fn new(
        correlation_id: impl Into<String>,
        workspace_id: impl Into<String>,
        kind: PipeEventKind,
        phase: PipeEventPhase,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            attempt: 0,
            workspace_id: workspace_id.into(),
            kind,
            phase,
            from_binding: None,
            to_binding: None,
            from_session: None,
            to_session: None,
            summary: String::new(),
            reason: None,
        }
    }

    pub fn attempt(mut self, attempt: u32) -> Self {
        self.attempt = attempt;
        self
    }

    pub fn bindings(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_binding = from.map(str::to_string);
        self.to_binding = to.map(str::to_string);
        self
    }

    pub fn sessions(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_session = from.map(str::to_string);
        self.to_session = to.map(str::to_string);
        self
    }

    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    pub fn reason(mut self, reason: Option<&str>) -> Self {
        self.reason = reason.map(str::to_string);
        self
    }

    fn into_request(self) -> PipeEventRequest {
        PipeEventRequest {
            correlation_id: self.correlation_id,
            attempt: self.attempt,
            workspace_id: self.workspace_id,
            kind: self.kind,
            phase: self.phase,
            from_binding: self.from_binding,
            to_binding: self.to_binding,
            from_session: self.from_session,
            to_session: self.to_session,
            summary: self.summary,
            reason: self.reason,
        }
    }
}

pub fn emit_pipe_event(service: &PipeEventService, spec: PipeEventSpec) {
    service.emit(spec.into_request());
}

pub fn dispatch_envelope_from_binding(
    binding: &TaskBinding,
) -> std::result::Result<TaskDispatchEnvelope, String> {
    let value = binding
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("dispatchEnvelope"))
        .cloned()
        .ok_or_else(|| {
            format!(
                "TaskBinding '{}' is not a dispatch_task binding",
                binding.id
            )
        })?;
    serde_json::from_value(value).map_err(|error| {
        format!(
            "TaskBinding '{}' has an invalid dispatch envelope: {}",
            binding.id, error
        )
    })
}

fn default_dispatch_binding_title(project_path: &str, cli_tool: &str) -> String {
    let project_name = std::path::Path::new(project_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(project_path);
    format!("{} ({})", project_name, cli_tool)
}

pub fn bounded_dispatch_error(error: &str) -> String {
    const MAX_CHARS: usize = 500;

    let normalized = error.trim();
    let clipped = normalized.chars().take(MAX_CHARS).collect::<String>();
    if normalized.chars().count() > MAX_CHARS {
        format!("{}...", clipped)
    } else {
        clipped
    }
}

impl McpToolHandler {
    fn resolve_dispatch_plan(
        &self,
        launch: &McpLaunchTaskParams,
        parent_binding_id: Option<String>,
        parent_session_id: Option<String>,
    ) -> std::result::Result<TaskDispatchPlan, String> {
        self.validate_durable_launch_inputs(launch)?;
        let mut plan = TaskDispatchService::default().plan(TaskDispatchRequest {
            cli_tool: launch.cli_tool.clone(),
            project_path: launch.project_path.clone(),
            workspace_name: launch.workspace_name.clone(),
            profile_id: launch.profile_id.clone(),
            cwd: launch.cwd.clone(),
            permission_mode: launch.permission_mode.clone(),
            model_id: launch.model_id.clone(),
            effort: launch.effort.clone(),
            provider_id: launch.provider_id.clone(),
            provider_account_id: launch.provider_account_id.clone(),
            provider_selection: launch.provider_selection.clone(),
            runtime_kind: launch.runtime_kind.clone(),
            prompt: launch.prompt.clone(),
            resume_id: launch.resume_id.clone(),
            fork_session_id: launch.fork_session_id.clone(),
            parent_binding_id,
            parent_session_id,
            parent_tab_id: None,
        })?;

        if !is_project_registered(&self.state, &launch.project_path) {
            return Err(format!("项目路径 '{}' 未注册", launch.project_path));
        }

        let project_context = resolve_project_launch_context(
            &launch.project_path,
            launch.workspace_name.as_deref(),
            launch.profile_id.as_deref(),
            &self.state.workspace_service,
        );
        parse_provider_selection(launch.provider_selection.as_deref())?;
        let runtime = resolve_launch_runtime(
            &launch.project_path,
            project_context.workspace_name.as_deref(),
            Some(&plan.envelope.resolved_cli_tool),
            launch.runtime_kind.as_deref(),
            // A fork runs where its source lives, so the source ID picks the runtime too.
            // Use the planner's canonical (trimmed) IDs: the history lookup is an exact
            // match, and the launch below resolves the runtime from the same values.
            plan.envelope
                .resume_id
                .as_deref()
                .or(plan.envelope.fork_session_id.as_deref()),
            &LaunchCtx::from(&self.state),
        )?;
        if let Some(fork_session_id) = plan.envelope.fork_session_id.as_deref() {
            validate_fork_runtime(
                &self.state.launch_history_service,
                fork_session_id,
                &runtime,
            )?;
        }
        let launch_profile_id = resolve_orchestrator_launch_profile(
            &self.state.launch_profile_service,
            project_context.launch_profile_id.as_deref(),
            &plan.envelope.resolved_cli_tool,
            runtime.kind.as_str(),
            dispatch_permission_yolo_mode(launch.permission_mode.as_deref())?,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        )?;
        plan.envelope.workspace_name = project_context.workspace_name;
        plan.envelope.profile_id = launch_profile_id;
        plan.envelope.runtime_kind = Some(runtime.kind.as_str().to_string());
        plan.envelope.cwd = Some(resolve_runtime_launch_cwd(
            &launch.project_path,
            launch.cwd.as_deref(),
            &runtime,
        )?);

        // 只带显式 parentSessionId：解析成父会话的绑定（没有且会话活着就登记 leader），之后与
        // parentBindingId 同一条路（docs/121 2.8b）。放在全部校验之后，校验失败不留 leader。
        // 调用方归属（attribute_dispatch）填的 parentSessionId 在这之后才写，不会走到这里。
        if plan.envelope.parent_binding_id.is_none() {
            if let Some(session_id) = plan.envelope.parent_session_id.clone() {
                plan.envelope.parent_binding_id = self.adopt_parent_session_binding(
                    &session_id,
                    launch,
                    plan.envelope.workspace_name.clone(),
                )?;
            }
        }
        if let Some(parent_id) = plan.envelope.parent_binding_id.clone() {
            let parent = self
                .state
                .task_binding_service
                .get(&parent_id)
                .map_err(|error| format!("查询父任务绑定失败: {}", error))?
                .ok_or_else(|| format!("父任务绑定 '{}' 不存在", parent_id))?;
            plan.envelope.parent_session_id = reconcile_parent_session_id(
                &parent_id,
                plan.envelope.parent_session_id.as_deref(),
                parent.session_id.as_deref(),
            )?;
            // Baseline only; run_durable_dispatch prefers the live caller tab.
            plan.envelope.parent_tab_id = parent.tab_id.filter(|id| !id.trim().is_empty());
        }

        Ok(plan)
    }

    fn create_dispatch_binding(
        &self,
        plan: &mut TaskDispatchPlan,
        launch: &McpLaunchTaskParams,
    ) -> std::result::Result<TaskBinding, String> {
        let title = launch
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                default_dispatch_binding_title(
                    &launch.project_path,
                    &plan.envelope.resolved_cli_tool,
                )
            });
        let parent = plan
            .envelope
            .parent_binding_id
            .as_deref()
            .map(|id| {
                self.state
                    .task_binding_service
                    .get(id)
                    .map_err(|error| format!("查询父任务绑定失败: {}", error))?
                    .ok_or_else(|| format!("父任务绑定 '{}' 不存在", id))
            })
            .transpose()?;
        let mut request = CreateTaskBindingRequest {
            title,
            role: Some(TaskBindingRole::Task),
            parent_id: plan.envelope.parent_binding_id.clone(),
            plan_path: None,
            normalized_plan_path: None,
            prompt: launch.prompt.clone(),
            session_id: None,
            resume_id: launch.resume_id.clone(),
            pane_id: launch.pane_id.clone(),
            tab_id: None,
            todo_id: None,
            project_path: launch.project_path.clone(),
            workspace_name: plan.envelope.workspace_name.clone(),
            cli_tool: Some(plan.envelope.resolved_cli_tool.clone()),
            worker_kind: None,
            metadata: None,
        };
        apply_dispatch_parent(&mut request, parent.as_ref());
        let binding = self
            .state
            .task_binding_service
            .create(request)
            .map_err(|error| format!("创建任务绑定失败: {}", error))?;

        plan.attach_binding_id(binding.id.clone());
        self.state
            .task_binding_service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    metadata: Some(dispatch_binding_metadata_with(
                        &plan.envelope,
                        launch.result_schema.as_ref(),
                        launch.binding_metadata.as_ref(),
                    )),
                    ..Default::default()
                },
            )
            .map_err(|error| format!("持久化任务派发信封失败: {}", error))
    }

    fn mark_dispatch_binding_running(
        &self,
        binding_id: &str,
        session_id: &str,
        metadata: serde_json::Value,
    ) -> std::result::Result<TaskBinding, String> {
        let existing = self
            .state
            .task_binding_service
            .get(binding_id)
            .map_err(|error| format!("查询任务派发绑定失败: {}", error))?
            .ok_or_else(|| format!("TaskBinding '{}' 不存在", binding_id))?;
        let status = dispatch_running_status(existing.status);
        self.state
            .task_binding_service
            .update(
                binding_id,
                UpdateTaskBindingRequest {
                    session_id: Some(session_id.to_string()),
                    status,
                    metadata: Some(metadata),
                    ..Default::default()
                },
            )
            .map_err(|error| format!("回填任务派发会话失败: {}", error))
    }

    /// [`Self::mark_dispatch_binding_failed`], and — for a child dispatched under an
    /// enforced lease (stamped `leaseEpoch`) whose receipt was lost or whose launch
    /// was fenced — hand it to workflow recovery in the same write (docs/123 S4
    /// review round 2): a manual retry would race the automatic redispatch. Such a
    /// child is never published Failed without the marker; if the atomic write keeps
    /// failing it is left unmarked (round 3, see `record_failed_workflow_child`).
    /// Unstamped children (enforcement off, non-workflow) are marked exactly as before.
    pub fn mark_workflow_child_failed(
        &self,
        binding_id: &str,
        launch_error: &str,
        metadata: Option<&serde_json::Value>,
        receipt_lost: bool,
    ) {
        let bindings = &self.state.task_binding_service;
        let mark = cc_panes_core::services::record_failed_workflow_child(
            metadata,
            launch_error,
            &bounded_dispatch_error(launch_error),
            receipt_lost,
            |patch| bindings.update_patch(binding_id, patch.clone()).map(|_| ()),
            || self.mark_dispatch_binding_failed(binding_id, launch_error),
        );
        if let cc_panes_core::services::FailedChildMark::LeftUnmarked(reason) = mark {
            warn!(
                binding_id,
                ?reason,
                "mcp::dispatch_task left the workflow child unmarked (fail closed)"
            );
        }
    }

    fn mark_dispatch_binding_failed(&self, binding_id: &str, launch_error: &str) {
        if let Err(error) = self.state.task_binding_service.update(
            binding_id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Failed),
                completion_summary: Some(bounded_dispatch_error(launch_error)),
                ..Default::default()
            },
        ) {
            warn!(binding_id, err = %error, "mcp::dispatch_task failed to mark TaskBinding failed");
        }
    }
}

#[tool_router(router = dispatch_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 派任务给任意已注册 CLI：新建会话（prompt）、恢复（resumeId）或分叉（forkSessionId），总是建 TaskBinding 便于跟踪；
    /// 传 parentBindingId / parentSessionId 则成为子任务，worker 可 report_to_leader。
    #[tool]
    pub async fn dispatch_task(
        &self,
        Parameters(params): Parameters<McpLaunchTaskParams>,
        extensions: Extensions,
    ) -> String {
        self.run_durable_dispatch(params, extensions).await
    }

    /// 持久化派发的实现：建 TaskBinding + 派发信封，再复用 launch_task 启动。
    /// launch_task 带父信息时也走这里；进入前必须把父字段取走，否则会递归。
    pub async fn run_durable_dispatch(
        &self,
        mut launch: McpLaunchTaskParams,
        extensions: Extensions,
    ) -> String {
        let parent_binding_id = launch.parent_binding_id.take();
        let parent_session_id = launch.parent_session_id.take();
        if let Err(error) = workflow_tools::check_result_schema(&launch) {
            return format!("错误: {error}");
        }
        let prompt_len = launch
            .prompt
            .as_ref()
            .map(|prompt| prompt.len())
            .unwrap_or(0);
        info!(
            project = %launch.project_path,
            cli_tool = ?launch.cli_tool,
            prompt_len,
            is_resume = launch.resume_id.is_some(),
            is_fork = launch.fork_session_id.is_some(),
            "mcp::dispatch_task"
        );

        let mut plan =
            match self.resolve_dispatch_plan(&launch, parent_binding_id, parent_session_id) {
                Ok(plan) => plan,
                Err(error) => return format!("错误: {}", error),
            };
        // 归属：谁派的（终端 / Agent 对话 / Bot / workflow / 恢复 / 重试），写进信封。
        self.attribute_dispatch(
            &mut plan.envelope,
            &extensions,
            launch.dispatch_origin.take(),
            launch.inherited_parent_tab_id.take(),
            launch.inherited_attribution.take(),
        )
        .await;
        // TaskDispatchService normalizes resume IDs for the durable envelope. Keep the
        // launcher input in lockstep so the PTY receives the same canonical session ID.
        launch.resume_id = plan.envelope.resume_id.clone();
        launch.fork_session_id = plan.envelope.fork_session_id.clone();
        let binding = match self.create_dispatch_binding(&mut plan, &launch) {
            Ok(binding) => binding,
            Err(error) => return format!("错误: {}", error),
        };
        // worker 守则（ask_leader / 等 [leader-directive]）只给真正的 worker：父绑定是 leader 时
        // apply_dispatch_parent 才把子任务设成 Worker；挂在普通任务下的子任务仍是 Task，
        // send_to_worker 不认它，守则会让它空等。
        let is_worker = binding.role == TaskBindingRole::Worker;
        let binding_id = binding.id;
        if let Err(error) = workflow_tools::bind_workflow_receipt(&self.state, &launch, &binding_id)
        {
            // Only a real CAS loss hands the child to recovery; a storage error
            // leaves an ordinary failure (the claim may still be ours to settle).
            self.mark_workflow_child_failed(
                &binding_id,
                &error.to_string(),
                launch.binding_metadata.as_ref(),
                error == workflow_tools::ReceiptBindError::Lost,
            );
            return format!("错误: {error}");
        }
        workflow_tools::append_result_instruction(&mut launch, &binding_id);
        if is_worker && plan.envelope.mcp.can_control_orchestration {
            if let Some(prompt) = launch.prompt.as_mut() {
                prompt.push_str(&worker_supervision::worker_etiquette(&binding_id));
            }
        }
        let has_parent = plan.envelope.parent_binding_id.is_some();
        let dispatch_correlation_id = plan.envelope.task_id.clone();
        let parent_binding_id = plan.envelope.parent_binding_id.clone();
        let parent_session_id = plan.envelope.parent_session_id.clone();
        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id.clone(),
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Queued,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(parent_session_id.as_deref(), None)
                .summary("task dispatch queued"),
            );
        }
        launch.cli_tool = Some(plan.envelope.resolved_cli_tool.clone());
        launch.dispatch_binding_id = Some(binding_id.clone());
        launch.dispatch_task_id = Some(plan.envelope.task_id.clone());

        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id.clone(),
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Flowing,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(parent_session_id.as_deref(), None)
                .summary("task dispatch flowing"),
            );
        }

        // Reuse the established launcher so session restoration, history backfill,
        // frontend placement, and launch status remain identical to launch_task.
        let extra_schema = launch.result_schema.take();
        let extra_metadata = launch.binding_metadata.take();
        let launch_output = self.launch_task(Parameters(launch), extensions).await;
        let launch_response = match serde_json::from_str::<LaunchTaskResponse>(&launch_output) {
            Ok(response) => response,
            Err(_) => {
                self.mark_workflow_child_failed(
                    &binding_id,
                    &launch_output,
                    extra_metadata.as_ref(),
                    false,
                );
                if has_parent {
                    emit_pipe_event(
                        &self.state.pipe_event_service,
                        PipeEventSpec::new(
                            dispatch_correlation_id,
                            pipe_workspace_id(
                                plan.envelope.workspace_name.as_deref(),
                                Some(&plan.envelope.project_path),
                            ),
                            PipeEventKind::Dispatch,
                            PipeEventPhase::Failed,
                        )
                        .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                        .sessions(parent_session_id.as_deref(), None)
                        .summary("task dispatch failed")
                        .reason(Some(&bounded_dispatch_error(&launch_output))),
                    );
                }
                return launch_output;
            }
        };
        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id,
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Delivered,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(
                    parent_session_id.as_deref(),
                    Some(&launch_response.session_id),
                )
                .summary("task dispatch delivered"),
            );
        }

        // 信封里存解析后实际用的供应商和账号：供应商是继承来的时请求里是空的，
        // 之后默认供应商换了，重派 / 恢复仍要回到原来那家的原账号。
        record_resolved_provider(&mut plan.envelope, &launch_response);
        let persistence_warning = self
            .mark_dispatch_binding_running(
                &binding_id,
                &launch_response.session_id,
                dispatch_binding_metadata_with(
                    &plan.envelope,
                    extra_schema.as_ref(),
                    extra_metadata.as_ref(),
                ),
            )
            .err();
        if let Some(error) = persistence_warning.as_deref() {
            warn!(binding_id, err = %error, "mcp::dispatch_task session launched but TaskBinding finalization failed");
        }

        // 精简响应：完整派发信封走 get_task_status(bindingId)，这里只留调用方马上要用的字段。
        let mut response = serde_json::json!({
            "taskId": launch_response.task_id,
            "dispatchTaskId": plan.envelope.task_id,
            "bindingId": binding_id,
            "sessionId": launch_response.session_id,
            "status": launch_response.status,
            "cliTool": plan.envelope.resolved_cli_tool,
            "runtimeKind": launch_response.runtime_kind,
            "profileId": launch_response.launch_profile_id,
            "mcp": plan.envelope.mcp,
            "notice": launch_response.notice,
        });
        if let Some(error) = persistence_warning {
            response["persistenceWarning"] = serde_json::Value::String(error);
        }
        // 请求的模型 / 推理强度没有原样生效等：交回派发方，不静默回落
        if !launch_response.launch_warnings.is_empty() {
            response["launchWarnings"] = serde_json::json!(launch_response.launch_warnings);
        }
        response.to_string()
    }
}
