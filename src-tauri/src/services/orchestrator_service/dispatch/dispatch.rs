//! 持久化派发（docs/121 1.14）：dispatch_task / run_durable_dispatch 工具、派发计划与
//! TaskBinding 状态写入、派发信封辅助与 pipe 事件。
use super::*;

/// 解析 `launch_task` 的 `cliTool` 参数。
///
/// 准入白名单不再硬编码在这里——改查 adapter 自己声明的
/// `supports_orchestrated_launch`（`cc-cli-adapters`）。语义与此前一致：
/// 已验证编排链路的 CLI 放行，已注册但未验证的报「暂不支持」，未注册的报「未知」。
/// `none` 不是可编排的 CLI，与未注册同样拒绝。
pub(super) fn parse_launch_cli_tool(
    registry: &CliToolRegistry,
    cli_tool: Option<&str>,
) -> std::result::Result<CliTool, String> {
    let raw = cli_tool.unwrap_or("claude").trim();
    let normalized = raw.to_ascii_lowercase();
    let parsed = CliTool::from_id(&normalized).filter(|tool| *tool != CliTool::None);
    let Some(tool) = parsed else {
        return Err(format!("Unknown cliTool '{}'", raw));
    };
    let orchestrated = registry
        .get(tool.as_id())
        .map(|adapter| adapter.capabilities().supports_orchestrated_launch)
        .unwrap_or(false);
    if orchestrated {
        Ok(tool)
    } else {
        Err(format!(
            "CLI tool '{}' is not supported by launch_task yet; use direct terminal launch instead",
            raw
        ))
    }
}

/// 信封里的 parentTabId：现场解析到的派发方 tab 优先，其次重派时沿用的旧值，
/// 最后是父 TaskBinding 记录的 tab。
pub(super) fn choose_parent_tab_id(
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

fn reconcile_parent_session_id(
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
fn apply_dispatch_parent(request: &mut CreateTaskBindingRequest, parent: Option<&TaskBinding>) {
    let Some(parent) = parent.filter(|parent| parent.role == TaskBindingRole::Leader) else {
        return;
    };
    request.role = Some(TaskBindingRole::Worker);
    request.plan_path = parent.plan_path.clone();
    request.normalized_plan_path = parent.normalized_plan_path.clone();
}

/// 把这次启动实际用的供应商和账号写进信封。启动响应没带（原生启动）时保留请求原值。
/// 两者成对替换：解析出的供应商和请求里的不是同一家时，请求里的账号也不能留着。
fn record_resolved_provider(envelope: &mut TaskDispatchEnvelope, launched: &LaunchTaskResponse) {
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

pub(super) fn dispatch_binding_metadata(envelope: &TaskDispatchEnvelope) -> serde_json::Value {
    serde_json::json!({ "dispatchEnvelope": envelope })
}

/// Dispatch metadata plus caller extras (resultSchema, workflow receipt). Without
/// extras this is exactly [`dispatch_binding_metadata`].
pub(super) fn dispatch_binding_metadata_with(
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

pub(super) use cc_panes_core::orchestration::pipe::pipe_workspace_id;

#[derive(Debug, Clone)]
pub(super) struct PipeEventSpec {
    pub(super) correlation_id: String,
    pub(super) attempt: u32,
    workspace_id: String,
    kind: PipeEventKind,
    pub(super) phase: PipeEventPhase,
    from_binding: Option<String>,
    to_binding: Option<String>,
    from_session: Option<String>,
    to_session: Option<String>,
    summary: String,
    reason: Option<String>,
}

impl PipeEventSpec {
    pub(super) fn new(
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

    pub(super) fn attempt(mut self, attempt: u32) -> Self {
        self.attempt = attempt;
        self
    }

    pub(super) fn bindings(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_binding = from.map(str::to_string);
        self.to_binding = to.map(str::to_string);
        self
    }

    pub(super) fn sessions(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_session = from.map(str::to_string);
        self.to_session = to.map(str::to_string);
        self
    }

    pub(super) fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    pub(super) fn reason(mut self, reason: Option<&str>) -> Self {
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

pub(super) fn emit_pipe_event(service: &PipeEventService, spec: PipeEventSpec) {
    service.emit(spec.into_request());
}

pub(super) fn dispatch_task_environment(
    binding_id: Option<&str>,
    dispatch_task_id: Option<&str>,
) -> Option<HashMap<String, String>> {
    let mut env = HashMap::new();
    if let Some(binding_id) = binding_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_TASK_BINDING_ID".to_string(),
            binding_id.to_string(),
        );
    }
    if let Some(dispatch_task_id) = dispatch_task_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_DISPATCH_TASK_ID".to_string(),
            dispatch_task_id.to_string(),
        );
    }
    (!env.is_empty()).then_some(env)
}

pub(super) fn dispatch_envelope_from_binding(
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

pub(super) fn bounded_dispatch_error(error: &str) -> String {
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
        let mut plan = TaskDispatchService::default().plan(TaskDispatchRequest {
            cli_tool: launch.cli_tool.clone(),
            project_path: launch.project_path.clone(),
            workspace_name: launch.workspace_name.clone(),
            profile_id: launch.profile_id.clone(),
            cwd: launch.cwd.clone(),
            permission_mode: launch.permission_mode.clone(),
            model_id: launch.model_id.clone(),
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

/// Attach the PTY as soon as the launcher has created it.
///
/// `dispatch_task` performs a second, metadata-complete update after
/// `launch_task` returns. This earlier update closes the window in which a
/// very short-lived worker could emit `terminal-exit` while its durable
/// binding still had no session id.
pub(super) fn mark_dispatch_binding_started(
    task_binding_service: &crate::services::TaskBindingService,
    binding_id: &str,
    session_id: &str,
) -> std::result::Result<TaskBinding, String> {
    let existing = task_binding_service
        .get(binding_id)
        .map_err(|error| format!("查询任务派发绑定失败: {}", error))?
        .ok_or_else(|| format!("TaskBinding '{}' 不存在", binding_id))?;
    task_binding_service
        .update(
            binding_id,
            UpdateTaskBindingRequest {
                session_id: Some(session_id.to_string()),
                status: dispatch_running_status(existing.status),
                ..Default::default()
            },
        )
        .map_err(|error| format!("提前回填任务派发会话失败: {}", error))
}

fn dispatch_running_status(status: TaskBindingStatus) -> Option<TaskBindingStatus> {
    match status {
        // A terminal lifecycle event may have won the race with the response
        // path. Never resurrect a durable terminal outcome.
        TaskBindingStatus::Completed | TaskBindingStatus::Failed => None,
        TaskBindingStatus::Pending | TaskBindingStatus::Running | TaskBindingStatus::Waiting => {
            Some(TaskBindingStatus::Running)
        }
    }
}

#[tool_router(router = dispatch_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 派任务给任意已注册 CLI：新建会话（prompt）、恢复（resumeId）或分叉（forkSessionId），总是建 TaskBinding 便于跟踪；
    /// 传 parentBindingId / parentSessionId 则成为子任务，worker 可 report_to_leader。
    #[tool]
    pub(super) async fn dispatch_task(
        &self,
        Parameters(params): Parameters<McpLaunchTaskParams>,
        extensions: Extensions,
    ) -> String {
        self.run_durable_dispatch(params, extensions).await
    }

    /// 持久化派发的实现：建 TaskBinding + 派发信封，再复用 launch_task 启动。
    /// launch_task 带父信息时也走这里；进入前必须把父字段取走，否则会递归。
    pub(super) async fn run_durable_dispatch(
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
        let binding_id = binding.id;
        if let Err(error) = workflow_tools::bind_workflow_receipt(&self.state, &launch, &binding_id)
        {
            self.mark_dispatch_binding_failed(&binding_id, &error);
            return format!("错误: {error}");
        }
        workflow_tools::append_result_instruction(&mut launch, &binding_id);
        if plan.envelope.parent_binding_id.is_some() && plan.envelope.mcp.can_control_orchestration
        {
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
                self.mark_dispatch_binding_failed(&binding_id, &launch_output);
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
        response.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn test_parse_launch_cli_tool_supported_values() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert_eq!(
            parse_launch_cli_tool(&registry, None).unwrap(),
            CliTool::Claude
        );
        for (id, expected) in [
            ("codex", CliTool::Codex),
            ("opencode", CliTool::Opencode),
            ("grok", CliTool::Grok),
            ("pi", CliTool::Pi),
            ("cursor", CliTool::Cursor),
        ] {
            assert_eq!(
                parse_launch_cli_tool(&registry, Some(id)).unwrap(),
                expected
            );
        }
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CoDeX ")).unwrap(),
            CliTool::Codex
        );
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CuRsOr ")).unwrap(),
            CliTool::Cursor
        );
    }

    #[test]
    fn test_parse_launch_cli_tool_rejects_non_orchestrated_tools() {
        let registry = CliToolRegistry::with_builtin_adapters();
        let kimi = parse_launch_cli_tool(&registry, Some("kimi")).unwrap_err();
        assert!(kimi.contains("not supported by launch_task yet"));
        // opencode / cursor 现已放行，不应再被拒绝
        assert!(parse_launch_cli_tool(&registry, Some("opencode")).is_ok());
        assert!(parse_launch_cli_tool(&registry, Some("cursor")).is_ok());
    }

    /// `none` 与未注册 id 都必须报「未知」，不能因为 `from_id("none")` 能解析
    /// 就被当成一个可编排的 CLI 放进来。
    #[test]
    fn test_parse_launch_cli_tool_rejects_none_and_unknown() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert!(parse_launch_cli_tool(&registry, Some("none"))
            .unwrap_err()
            .contains("Unknown cliTool"));
        assert!(
            parse_launch_cli_tool(&registry, Some("definitely-not-a-cli"))
                .unwrap_err()
                .contains("Unknown cliTool")
        );
    }

    /// 准入白名单从硬编码换成 registry 能力位后，仍未验证编排链路的 CLI 必须
    /// **逐个**保持被拒。cursor 已在 0.12.x 放行，不再列入。
    #[test]
    fn test_parse_launch_cli_tool_keeps_remaining_legacy_rejections() {
        let registry = CliToolRegistry::with_builtin_adapters();
        for tool in ["kimi", "gemini", "omp", "jcode", "antigravity"] {
            let error = parse_launch_cli_tool(&registry, Some(tool))
                .expect_err(&format!("{tool} must stay rejected"));
            assert!(
                error.contains("not supported by launch_task yet"),
                "{tool}: unexpected error {error}"
            );
        }
    }

    /// registry 是生产契约（`with_builtin_adapters` 全量注册）。但准入判定现在
    /// 依赖它，所以要钉死残缺 registry 的方向：**fail-closed，一律拒绝**，
    /// 绝不能因为查不到 adapter 就放行。
    #[test]
    fn test_parse_launch_cli_tool_is_fail_closed_on_empty_registry() {
        let registry = CliToolRegistry::new();
        for tool in [None, Some("claude"), Some("codex")] {
            assert!(
                parse_launch_cli_tool(&registry, tool).is_err(),
                "empty registry must reject {tool:?}"
            );
        }
    }

    #[test]
    fn parent_tab_id_prefers_live_caller_tab_then_inherited_then_parent_binding() {
        let some = |value: &str| Some(value.to_string());
        assert_eq!(
            choose_parent_tab_id(some("tab-live"), some("tab-old"), some("tab-binding")),
            some("tab-live")
        );
        assert_eq!(
            choose_parent_tab_id(None, some("tab-old"), some("tab-binding")),
            some("tab-old")
        );
        assert_eq!(
            choose_parent_tab_id(some("  "), None, some("tab-binding")),
            some("tab-binding")
        );
        assert_eq!(choose_parent_tab_id(None, None, None), None);
    }

    #[test]
    fn parent_session_id_must_match_the_parent_binding_when_both_are_known() {
        assert_eq!(
            reconcile_parent_session_id("parent-a", None, Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );
        assert_eq!(
            reconcile_parent_session_id("parent-a", Some("session-a"), Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );

        let error = reconcile_parent_session_id(
            "parent-a",
            Some("session-requested"),
            Some("session-bound"),
        )
        .unwrap_err();
        assert!(error.contains("不一致"));
    }

    #[test]
    fn dispatched_leader_child_can_receive_directives_and_ordinary_tasks_stay_tasks() {
        let service = directive_test_service();
        let (leader, _) = register_directive_plan(&service, &[]);
        let mut request = CreateTaskBindingRequest {
            title: "dispatched worker".into(),
            role: Some(TaskBindingRole::Task),
            parent_id: Some(leader.id.clone()),
            plan_path: None,
            normalized_plan_path: None,
            prompt: Some("task".into()),
            session_id: Some("new-worker-session".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: None,
        };
        apply_dispatch_parent(&mut request, Some(&leader));
        let worker = service.create(request.clone()).unwrap();
        assert_eq!(worker.role, TaskBindingRole::Worker);
        assert_eq!(worker.plan_path, leader.plan_path);
        let (_, targets) =
            resolve_directive_targets(&service, "leader-session", Some("new-worker-session"), None)
                .expect("dispatch worker must be addressable by its leader");
        assert_eq!(targets[0].worker_binding_id, worker.id);
        let (_, broadcast) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id)).unwrap();
        assert!(broadcast
            .iter()
            .any(|target| target.worker_binding_id == worker.id));
        request.role = Some(TaskBindingRole::Task);
        request.plan_path = None;
        request.normalized_plan_path = None;
        apply_dispatch_parent(&mut request, Some(&worker));
        assert_eq!(request.role, Some(TaskBindingRole::Task));
        assert!(request.plan_path.is_none());
        apply_dispatch_parent(&mut request, None);
        assert_eq!(request.role, Some(TaskBindingRole::Task));
    }

    #[test]
    fn dispatch_envelope_records_the_resolved_provider_and_account() {
        let plan_for = |provider_id: Option<&str>, selection: &str| {
            TaskDispatchService::default()
                .plan(TaskDispatchRequest {
                    cli_tool: Some("claude".to_string()),
                    project_path: "/repo".to_string(),
                    workspace_name: None,
                    profile_id: None,
                    cwd: None,
                    permission_mode: None,
                    model_id: None,
                    provider_id: provider_id.map(str::to_string),
                    provider_account_id: None,
                    provider_selection: Some(selection.to_string()),
                    runtime_kind: Some("local".to_string()),
                    prompt: Some("do it".to_string()),
                    resume_id: None,
                    fork_session_id: None,
                    parent_binding_id: None,
                    parent_session_id: None,
                    parent_tab_id: None,
                })
                .expect("plan dispatch")
        };
        let launched = |provider_id: Option<&str>, account_id: Option<&str>| {
            let mut json = serde_json::json!({
                "taskId": "task", "sessionId": "session", "status": "launching",
                "runtimeKind": "local", "runtimeSource": "default",
            });
            if let Some(provider_id) = provider_id {
                json["providerId"] = provider_id.into();
            }
            if let Some(account_id) = account_id {
                json["providerAccountId"] = account_id.into();
            }
            serde_json::from_value::<LaunchTaskResponse>(json).expect("launch response")
        };

        // 供应商是继承来的：请求里是空的，信封里要存解析出的那一家和它的账号
        let mut inherited = plan_for(None, "inherit");
        assert!(inherited.envelope.provider_id.is_none());
        record_resolved_provider(
            &mut inherited.envelope,
            &launched(Some("provider-a"), Some("default")),
        );
        assert_eq!(
            inherited.envelope.provider_id.as_deref(),
            Some("provider-a")
        );
        assert_eq!(
            inherited.envelope.provider_account_id.as_deref(),
            Some("default")
        );
        assert_eq!(
            inherited.envelope.provider_selection.as_deref(),
            Some("inherit")
        );

        // 原生启动没有解析结果：保留请求原值
        let mut native = plan_for(Some("__system__"), "inherit");
        record_resolved_provider(&mut native.envelope, &launched(None, None));
        assert_eq!(native.envelope.provider_id.as_deref(), Some("__system__"));
        assert!(native.envelope.provider_account_id.is_none());

        // 解析出的是另一家、又没报账号（旧后台）：请求里的账号不能留着套到这家头上
        let mut switched = plan_for(Some("provider-a"), "inherit");
        switched.envelope.provider_account_id = Some("work".to_string());
        record_resolved_provider(&mut switched.envelope, &launched(Some("provider-b"), None));
        assert_eq!(switched.envelope.provider_id.as_deref(), Some("provider-b"));
        assert!(switched.envelope.provider_account_id.is_none());
    }

    #[test]
    fn dispatch_envelope_persists_before_and_after_session_creation() {
        let service = directive_test_service();
        let mut plan = TaskDispatchService::default()
            .plan(TaskDispatchRequest {
                cli_tool: Some("gemini".to_string()),
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                profile_id: Some("profile-a".to_string()),
                cwd: Some("D:/repo".into()),
                permission_mode: Some("default".into()),
                model_id: Some("test-model".into()),
                provider_id: Some("test-provider".into()),
                provider_account_id: None,
                provider_selection: Some("explicit".into()),
                runtime_kind: Some("local".to_string()),
                prompt: Some("implement the task".to_string()),
                resume_id: None,
                fork_session_id: None,
                parent_binding_id: Some("leader-a".to_string()),
                parent_session_id: Some("leader-session".to_string()),
                parent_tab_id: None,
            })
            .expect("plan dispatch");
        let dispatch_task_id = plan.envelope.task_id.clone();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "repo (gemini)".to_string(),
                role: Some(TaskBindingRole::Task),
                parent_id: Some("leader-a".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: Some("implement the task".to_string()),
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                cli_tool: Some("gemini".to_string()),
                worker_kind: None,
                metadata: None,
            })
            .expect("create pending binding");

        plan.attach_binding_id(binding.id.clone());
        let running = service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    session_id: Some("pty-gemini".to_string()),
                    status: Some(TaskBindingStatus::Running),
                    metadata: Some(dispatch_binding_metadata(&plan.envelope)),
                    ..Default::default()
                },
            )
            .expect("backfill session");

        let envelope = &running.metadata.as_ref().expect("metadata")["dispatchEnvelope"];
        assert_eq!(running.session_id.as_deref(), Some("pty-gemini"));
        assert_eq!(running.status, TaskBindingStatus::Running);
        assert_eq!(envelope["taskId"], dispatch_task_id);
        assert_eq!(envelope["bindingId"], binding.id);
        assert_eq!(envelope["resolvedCliTool"], "gemini");
        // Gemini 在批 2（MCP 补齐）之后接了 MCP；信封如实记录适配器能力。
        assert_eq!(envelope["mcp"]["supported"], true);

        let parsed = dispatch_envelope_from_binding(&running).expect("parse dispatch envelope");
        assert_eq!(parsed.task_id, dispatch_task_id);
        assert_eq!(parsed.binding_id.as_deref(), Some(binding.id.as_str()));
        assert_eq!(parsed.resolved_cli_tool, "gemini");
    }

    #[test]
    fn dispatch_task_environment_exposes_only_valid_dispatch_context() {
        let env = dispatch_task_environment(Some("binding-a"), Some("dispatch-a"))
            .expect("dispatch environment");
        assert_eq!(
            env.get("CC_PANES_TASK_BINDING_ID"),
            Some(&"binding-a".to_string())
        );
        assert_eq!(
            env.get("CC_PANES_DISPATCH_TASK_ID"),
            Some(&"dispatch-a".to_string())
        );
        assert!(dispatch_task_environment(Some("  "), None).is_none());
    }

    #[test]
    fn dispatch_response_backfill_never_resurrects_terminal_binding() {
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Pending),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Running),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Waiting),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(dispatch_running_status(TaskBindingStatus::Completed), None);
        assert_eq!(dispatch_running_status(TaskBindingStatus::Failed), None);
    }
}
