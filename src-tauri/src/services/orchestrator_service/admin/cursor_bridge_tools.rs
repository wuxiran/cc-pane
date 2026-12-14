//! Cursor Bridge（docs/98）：`cursor_bridge` MCP 工具（`cursor_bridge_tool_router`）、
//! init / context / do / status / model / session 各动作实现与参数解析辅助。
use super::*;

/// Single-tool Cursor Bridge surface (docs/96). Action enum, not six MCP tools.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpCursorBridgeParams {
    /// init | context | do | status | model | session
    action: String,
    /// Workspace whose registry to use. Optional: derived from projectPath, then from the
    /// caller's own launch, then from the last `init`.
    #[serde(rename = "workspaceName")]
    workspace_name: Option<String>,
    /// Project inside the workspace. Optional: falls back to the caller's project, then the
    /// registry default set by `init`, then the workspace's first project.
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
    query: Option<String>,
    task: Option<String>,
    #[serde(rename = "sessionMode")]
    session_mode: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    #[serde(rename = "readOnly")]
    read_only: Option<bool>,
    #[serde(rename = "allowedPaths")]
    allowed_paths: Option<Vec<String>>,
    #[serde(rename = "modelId")]
    model_id: Option<String>,
    effort: Option<String>,
    /// model action: context | do | both
    target: Option<String>,
    /// session action: close | forget | reconcile | abandon
    #[serde(rename = "sessionAction")]
    session_action: Option<String>,
    confirm: Option<bool>,
    #[serde(rename = "runtimeKind")]
    runtime_kind: Option<String>,
    title: Option<String>,
    #[serde(rename = "paneId")]
    pane_id: Option<String>,
    #[serde(rename = "layoutId")]
    layout_id: Option<String>,
    #[serde(rename = "layoutName")]
    layout_name: Option<String>,
    placement: Option<String>,
    /// context only. Default true: block until the print worker exits and return the
    /// evidence text inline. false = return the launch receipt immediately.
    wait: Option<bool>,
    /// context only. Wait budget in ms (clamped like wait_for_session; default 180000).
    #[serde(rename = "timeoutMs")]
    timeout_ms: Option<u64>,
}

#[tool_router(router = cursor_bridge_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// Cursor Bridge: bind a workspace, run a read-only context query, or dispatch a bounded Cursor Agent CLI task.
    ///
    /// This is the CC-Panes-native counterpart of Vanyangyang/cursor-bridge. It uses `cursor-agent`
    /// (official CLI), not CDP. Actions: init, context, do, status, model, session.
    /// The registry (sessions / model prefs / default project) is per CC-Panes workspace. Callers
    /// running inside a CC-Panes launch need no `init`: workspace and project come from the caller.
    /// Otherwise `init` with workspaceName or projectPath once; every action also accepts them.
    /// Persistent `do` sessions require readOnly=true or allowedPaths. Continue cannot expand scope.
    /// Cursor is not an OS sandbox — verify the real diff.
    #[tool]
    async fn cursor_bridge(
        &self,
        Parameters(params): Parameters<McpCursorBridgeParams>,
        extensions: Extensions,
    ) -> String {
        let action = match parse_cursor_bridge_action(&params.action) {
            Ok(action) => action,
            Err(error) => return format!("错误: {error}"),
        };
        info!(action = ?action, "mcp::cursor_bridge");
        match action {
            CursorBridgeAction::Init => self.cursor_bridge_init(&params, &extensions),
            CursorBridgeAction::Status => self.cursor_bridge_status(&params, &extensions),
            CursorBridgeAction::Model => self.cursor_bridge_model(&params, &extensions),
            CursorBridgeAction::Session => self.cursor_bridge_session(&params, &extensions),
            CursorBridgeAction::Context => self.cursor_bridge_context(&params, extensions).await,
            CursorBridgeAction::Do => self.cursor_bridge_do(&params, extensions).await,
        }
    }
}

impl McpToolHandler {
    /// Resolve the workspace (and optionally the project) a cursor_bridge call operates on
    /// (docs/98 workspace-first). Order: explicit `workspaceName` → owner of explicit
    /// `projectPath` → the caller's own workspace → the workspace bound by the last `init`.
    /// The project falls back from explicit → caller's project (if inside that workspace) →
    /// the registry's default → the workspace's first project.
    fn cursor_bridge_scope(
        &self,
        params: &McpCursorBridgeParams,
        extensions: &Extensions,
    ) -> Result<CursorBridgeScope, String> {
        let explicit_project = params
            .project_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty());
        if let Some(path) = explicit_project {
            if !is_project_registered(&self.state, path) {
                return Err(format!("项目路径 '{path}' 未注册"));
            }
        }
        let caller = self.caller_launch_record(extensions);
        let caller_workspace = caller.as_ref().and_then(|record| {
            record
                .workspace_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| self.workspace_of_project(&record.project_path))
        });
        let workspace_name = params
            .workspace_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| explicit_project.and_then(|path| self.workspace_of_project(path)))
            .or(caller_workspace)
            .or_else(|| self.state.cursor_bridge_hub.current_workspace())
            .ok_or_else(|| {
                "无法确定工作空间：先调用 cursor_bridge action=init（带 workspaceName 或 projectPath）"
                    .to_string()
            })?;
        let service = self
            .state
            .cursor_bridge_hub
            .for_workspace(&workspace_name)
            .map_err(|error| error.to_string())?;

        let caller_project = caller
            .as_ref()
            .map(|record| record.project_path.clone())
            .filter(|path| {
                self.workspace_of_project(path).as_deref() == Some(workspace_name.as_str())
            });
        let project_path = explicit_project
            .map(str::to_string)
            .or(caller_project)
            .or_else(|| {
                service
                    .workspace_binding()
                    .ok()
                    .flatten()
                    .map(|binding| binding.project_path)
            })
            .or_else(|| {
                self.state
                    .workspace_service
                    .get_workspace(&workspace_name)
                    .ok()
                    .and_then(|ws| ws.projects.first().map(|p| p.path.clone()))
            });
        Ok(CursorBridgeScope {
            workspace_name,
            project_path,
            service,
        })
    }

    fn cursor_bridge_adapter_options(
        print: bool,
        read_only: bool,
        model_id: Option<&str>,
        effort: Option<&str>,
    ) -> HashMap<String, serde_json::Value> {
        let mut options = HashMap::new();
        if print {
            options.insert("print".into(), serde_json::json!(true));
        }
        if read_only {
            options.insert("readOnly".into(), serde_json::json!(true));
        }
        if let Some(model_id) = model_id.map(str::trim).filter(|value| !value.is_empty()) {
            options.insert(
                "__ccpanesModelId".into(),
                serde_json::Value::String(model_id.to_string()),
            );
        }
        if let Some(effort) = effort.map(str::trim).filter(|value| !value.is_empty()) {
            options.insert(
                "effort".into(),
                serde_json::Value::String(effort.to_string()),
            );
        }
        options
    }

    /// `init` binds the calling side to a workspace (and optionally a default project in it).
    /// Accepts `workspaceName`, `projectPath` (owner workspace is derived), or neither when the
    /// caller itself runs inside a CC-Panes workspace.
    fn cursor_bridge_init(
        &self,
        params: &McpCursorBridgeParams,
        extensions: &Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, extensions) {
            Ok(scope) => scope,
            Err(_) => {
                return "错误: init 需要 workspaceName 或 projectPath（调用方不在 CC-Panes 工作空间内时无法推断）"
                    .to_string()
            }
        };
        if let Err(error) = self
            .state
            .cursor_bridge_hub
            .set_current_workspace(&scope.workspace_name)
        {
            return format!("错误: {error}");
        }
        let explicit_project = params
            .project_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty());
        let bound_project = match explicit_project {
            Some(path) => match scope
                .service
                .init_workspace_named(path, Some(&scope.workspace_name))
            {
                Ok(binding) => Some(binding.project_path),
                Err(error) => return format!("错误: {error}"),
            },
            None => scope
                .service
                .workspace_binding()
                .ok()
                .flatten()
                .map(|binding| binding.project_path)
                .or(scope.project_path.clone()),
        };
        serde_json::json!({
            "action": "init",
            "workspaceName": scope.workspace_name,
            "projectPath": bound_project,
            "registryDir": self.state.cursor_bridge_hub.registry_dir(&scope.workspace_name),
        })
        .to_string()
    }

    fn cursor_bridge_status(
        &self,
        params: &McpCursorBridgeParams,
        extensions: &Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, extensions) {
            Ok(scope) => scope,
            Err(error) => return format!("错误: {error}"),
        };
        if let Some(session_id) = params
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return match scope.service.get_session(session_id) {
                Ok(session) => serde_json::to_string(&session)
                    .unwrap_or_else(|error| format!("错误: 序列化失败: {error}")),
                Err(error) => format!("错误: {error}"),
            };
        }
        let binding = scope.service.workspace_binding().ok().flatten();
        let sessions = scope.service.list_sessions().unwrap_or_default();
        let models = scope.service.model_preferences().unwrap_or_default();
        serde_json::json!({
            "action": "status",
            "workspaceName": scope.workspace_name,
            "projectPath": binding
                .map(|item| item.project_path)
                .or(scope.project_path),
            "sessions": sessions,
            "models": models,
        })
        .to_string()
    }

    fn cursor_bridge_model(
        &self,
        params: &McpCursorBridgeParams,
        extensions: &Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, extensions) {
            Ok(scope) => scope,
            Err(error) => return format!("错误: {error}"),
        };
        let target = parse_cursor_bridge_model_target(params.target.as_deref());
        let has_set = params.model_id.is_some() || params.effort.is_some();
        let result = if has_set {
            scope.service.set_model_preferences(
                target,
                CursorBridgeModelPref {
                    model_id: nonempty_string(params.model_id.as_deref()),
                    effort: nonempty_string(params.effort.as_deref()),
                },
            )
        } else {
            scope.service.model_preferences()
        };
        match result {
            Ok(prefs) => serde_json::json!({
                "action": "model",
                "workspaceName": scope.workspace_name,
                "target": params.target,
                "models": prefs,
            })
            .to_string(),
            Err(error) => format!("错误: {error}"),
        }
    }

    fn cursor_bridge_session(
        &self,
        params: &McpCursorBridgeParams,
        extensions: &Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, extensions) {
            Ok(scope) => scope,
            Err(error) => return format!("错误: {error}"),
        };
        let session_id = match params
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(session_id) => session_id,
            None => return "错误: session 必须提供 sessionId".to_string(),
        };
        let control = match parse_cursor_bridge_session_action(params.session_action.as_deref()) {
            Ok(control) => control,
            Err(error) => return format!("错误: {error}"),
        };
        match scope
            .service
            .control_session(session_id, control, params.confirm.unwrap_or(false))
        {
            Ok(session) => serde_json::json!({
                "action": "session",
                "sessionAction": params.session_action,
                "session": session,
            })
            .to_string(),
            Err(error) => format!("错误: {error}"),
        }
    }

    async fn cursor_bridge_context(
        &self,
        params: &McpCursorBridgeParams,
        extensions: Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, &extensions) {
            Ok(scope) => scope,
            Err(error) => return format!("错误: {error}"),
        };
        let workspace = match scope.require_project() {
            Ok(path) => path,
            Err(error) => return format!("错误: {error}"),
        };
        let query = match params
            .query
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(query) => query,
            None => return "错误: context 必须提供 query".to_string(),
        };
        let plan = match scope.service.plan_context(query, &workspace) {
            Ok(plan) => plan,
            Err(error) => return format!("错误: {error}"),
        };
        let raw = self
            .launch_cursor_bridge_plan(&scope, params, plan, false, extensions)
            .await;
        if !params.wait.unwrap_or(true) {
            return raw;
        }
        self.cursor_bridge_collect_context(raw, params.timeout_ms)
            .await
    }

    /// `context` is a print worker: the answer only exists in the PTY buffer once the
    /// process exits. Wait for that, read the buffer, and put the evidence block in the
    /// response so the caller does not have to chain wait_for_session + get_session_output.
    async fn cursor_bridge_collect_context(&self, raw: String, timeout_ms: Option<u64>) -> String {
        if raw.starts_with("错误") {
            return raw;
        }
        let mut parsed: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(_) => return raw,
        };
        let pty_session_id = parsed
            .get("ptySessionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        if pty_session_id.is_empty() {
            return raw;
        }
        let timeout = std::time::Duration::from_millis(normalized_wait_timeout_ms(timeout_ms));
        let query_state = self.state.clone();
        let query_session_id = pty_session_id.clone();
        let wait = wait_for_session_with_query(
            self.state.session_state_machine.clone(),
            pty_session_id.clone(),
            vec![SessionStatus::Exited],
            timeout,
            move || {
                let state = query_state.clone();
                let session_id = query_session_id.clone();
                async move { query_session_status(&state, &session_id).await }
            },
        )
        .await;
        let sid = pty_session_id.clone();
        let output = backend_call(&self.state, move |backend| {
            backend.get_session_output(&sid, 0)
        })
        .await
        .map(|output| output.lines.join("\n"))
        .map_err(|error| error.to_string());
        merge_cursor_bridge_context_result(&mut parsed, wait, output);
        parsed.to_string()
    }

    async fn cursor_bridge_do(
        &self,
        params: &McpCursorBridgeParams,
        extensions: Extensions,
    ) -> String {
        let scope = match self.cursor_bridge_scope(params, &extensions) {
            Ok(scope) => scope,
            Err(error) => return format!("错误: {error}"),
        };
        let workspace = match scope.require_project() {
            Ok(path) => path,
            Err(error) => return format!("错误: {error}"),
        };
        let mode = parse_cursor_bridge_session_mode(params.session_mode.as_deref());
        let prefs = scope.service.model_preferences().unwrap_or_default();
        let spec = CursorBridgeCreateSpec {
            workspace,
            runtime_kind: params.runtime_kind.clone(),
            read_only: params.read_only.unwrap_or(false),
            allowed_paths: params.allowed_paths.clone().unwrap_or_default(),
            request_id: params.request_id.clone(),
            model_id: nonempty_string(params.model_id.as_deref()).or(prefs.do_pref.model_id),
            effort: nonempty_string(params.effort.as_deref()).or(prefs.do_pref.effort),
            task: params.task.clone().unwrap_or_default(),
            print: false,
        };
        let plan = match scope
            .service
            .plan_do(mode, spec, params.session_id.as_deref())
        {
            Ok(plan) => plan,
            Err(error) => return format!("错误: {error}"),
        };
        let pty_session_id = plan.session_id.as_deref().and_then(|session_id| {
            scope
                .service
                .get_session(session_id)
                .ok()
                .and_then(|session| session.pty_session_id)
        });
        let pty_live = pty_session_id
            .as_deref()
            .is_some_and(|pty| self.cursor_bridge_session_is_live(pty));
        match route_cursor_bridge_do(mode, &plan, pty_session_id.as_deref(), pty_live) {
            CursorBridgeDoRoute::Replay => serde_json::json!({
                "action": "do",
                "replay": true,
                "sessionId": plan.session_id,
                "taskId": plan.task_id,
                "resumeChatId": plan.resume_chat_id,
            })
            .to_string(),
            CursorBridgeDoRoute::NeedsAttention => {
                if let Some(session_id) = plan.session_id.as_deref() {
                    let _ = scope.service.mark_needs_attention(session_id);
                }
                "错误: continue 时还没有 resumeChatId，且没有活着的 PTY。等 cursor_bridge action=status 显示 ready 后再 continue".to_string()
            }
            CursorBridgeDoRoute::SubmitToLivePty(pty) => {
                self.cursor_bridge_submit_continue(&pty, plan).await
            }
            CursorBridgeDoRoute::Launch { allow_resume } => {
                self.launch_cursor_bridge_plan(&scope, params, plan, allow_resume, extensions)
                    .await
            }
        }
    }

    fn cursor_bridge_session_is_live(&self, pty_session_id: &str) -> bool {
        self.state
            .terminal_backend
            .backend()
            .get_session_status(pty_session_id)
            .ok()
            .flatten()
            .is_some_and(|info| !info.status.is_terminal())
    }

    async fn cursor_bridge_submit_continue(
        &self,
        pty_session_id: &str,
        plan: cc_panes_core::models::CursorBridgeTurnPlan,
    ) -> String {
        match submit_text_to_session(
            self.state.terminal_backend.backend(),
            pty_session_id,
            &plan.prompt,
        )
        .await
        {
            Ok(()) => serde_json::json!({
                "action": "do",
                "sessionId": plan.session_id,
                "taskId": plan.task_id,
                "ptySessionId": pty_session_id,
                "resumeChatId": plan.resume_chat_id,
                "submitted": true,
            })
            .to_string(),
            Err(error) => format!("错误: {error}"),
        }
    }

    async fn launch_cursor_bridge_plan(
        &self,
        scope: &CursorBridgeScope,
        params: &McpCursorBridgeParams,
        plan: cc_panes_core::models::CursorBridgeTurnPlan,
        allow_resume_with_prompt: bool,
        extensions: Extensions,
    ) -> String {
        let adapter_options = Self::cursor_bridge_adapter_options(
            plan.print,
            plan.read_only,
            plan.model_id.as_deref(),
            plan.effort.as_deref(),
        );
        let launch = McpLaunchTaskParams {
            fork_session_id: None,
            project_path: plan.workspace.clone(),
            prompt: Some(plan.prompt.clone()),
            provider_id: None,
            provider_account_id: None,
            model_id: plan.model_id.clone(),
            cwd: None,
            permission_mode: None,
            provider_selection: None,
            profile_id: None,
            title: params
                .title
                .clone()
                .or_else(|| Some("Cursor Bridge".to_string())),
            workspace_name: Some(scope.workspace_name.clone()),
            runtime_kind: plan.runtime_kind.clone().or(params.runtime_kind.clone()),
            resume_id: plan.resume_chat_id.clone(),
            pane_id: params.pane_id.clone(),
            layout_id: params.layout_id.clone(),
            layout_name: params.layout_name.clone(),
            cli_tool: Some("cursor".to_string()),
            placement: params.placement.clone(),
            parent_binding_id: None,
            parent_session_id: None,
            dispatch_binding_id: None,
            dispatch_task_id: None,
            adapter_options: Some(adapter_options),
            allow_resume_with_prompt,
            result_schema: None,
            binding_metadata: None,
            inherited_parent_tab_id: None,
            dispatch_origin: None,
            inherited_attribution: None,
            launch_fence: None,
        };
        let raw = self.launch_task(Parameters(launch), extensions).await;
        self.attach_cursor_bridge_launch(&scope.service, &plan, &raw)
    }

    fn attach_cursor_bridge_launch(
        &self,
        service: &CursorBridgeService,
        plan: &cc_panes_core::models::CursorBridgeTurnPlan,
        raw: &str,
    ) -> String {
        if raw.starts_with("错误") {
            if let Some(session_id) = plan.session_id.as_deref() {
                let _ = service.mark_needs_attention(session_id);
            }
            return raw.to_string();
        }
        let parsed: serde_json::Value = serde_json::from_str(raw).unwrap_or(serde_json::json!({}));
        let pty_session_id = parsed
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let launch_id = parsed
            .get("launchId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if let Some(session_id) = plan.session_id.as_deref() {
            if !pty_session_id.is_empty() && !launch_id.is_empty() {
                let _ = service.attach_launch(session_id, launch_id, pty_session_id);
            }
        }
        serde_json::json!({
            "action": if plan.print { "context" } else { "do" },
            "sessionId": plan.session_id,
            "taskId": plan.task_id,
            "ptySessionId": pty_session_id,
            "launchId": launch_id,
            "resumeChatId": plan.resume_chat_id,
            "print": plan.print,
            "readOnly": plan.read_only,
            "launch": parsed,
        })
        .to_string()
    }
}

/// The workspace registry a cursor_bridge call resolved to, plus the project it will act on
/// (`None` when the workspace has no projects and neither the caller nor `init` named one).
pub(super) struct CursorBridgeScope {
    workspace_name: String,
    project_path: Option<String>,
    service: Arc<CursorBridgeService>,
}

impl CursorBridgeScope {
    fn require_project(&self) -> Result<String, String> {
        self.project_path.clone().ok_or_else(|| {
            format!(
                "工作空间 '{}' 没有可用项目：传 projectPath，或先 cursor_bridge action=init 绑定默认项目",
                self.workspace_name
            )
        })
    }
}

/// Where a `do` turn goes once the registry has produced a plan. Pure so the branch
/// matrix (replay / dead PTY without resume id / live PTY / relaunch) is testable
/// without an AppState.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CursorBridgeDoRoute {
    Replay,
    /// continue asked for, but there is neither a resumeChatId nor a live PTY to talk to.
    NeedsAttention,
    SubmitToLivePty(String),
    Launch {
        allow_resume: bool,
    },
}

pub(super) fn route_cursor_bridge_do(
    mode: CursorBridgeSessionMode,
    plan: &cc_panes_core::models::CursorBridgeTurnPlan,
    pty_session_id: Option<&str>,
    pty_live: bool,
) -> CursorBridgeDoRoute {
    if plan.replay {
        return CursorBridgeDoRoute::Replay;
    }
    let live_pty = pty_session_id.filter(|_| pty_live);
    if mode == CursorBridgeSessionMode::Continue
        && plan.resume_chat_id.is_none()
        && live_pty.is_none()
    {
        return CursorBridgeDoRoute::NeedsAttention;
    }
    if let Some(pty) = live_pty {
        return CursorBridgeDoRoute::SubmitToLivePty(pty.to_string());
    }
    CursorBridgeDoRoute::Launch {
        allow_resume: plan.resume_chat_id.is_some(),
    }
}

/// Fold the wait outcome and the PTY buffer into the `context` launch receipt.
/// `evidence.structured` tells the caller whether the CCE marker was honoured; when it
/// was not, `evidence.text` is the raw buffer so nothing is silently dropped.
pub(super) fn merge_cursor_bridge_context_result(
    receipt: &mut serde_json::Value,
    wait: Result<WaitForSessionResult, String>,
    output: Result<String, String>,
) {
    let (complete, wait_value) = match wait {
        Ok(result) => (
            result.satisfied,
            serde_json::to_value(&result).unwrap_or(serde_json::Value::Null),
        ),
        Err(error) => (false, serde_json::json!({ "error": error })),
    };
    let evidence = match output {
        Ok(text) => {
            let normalized = cc_panes_core::services::normalize_cce_search_result(&text);
            let structured = normalized.starts_with(cc_panes_core::services::CCE_RESULT_MARKER);
            serde_json::json!({ "text": normalized, "structured": structured })
        }
        Err(error) => serde_json::json!({ "error": error }),
    };
    if let Some(object) = receipt.as_object_mut() {
        object.insert("complete".into(), serde_json::Value::Bool(complete));
        object.insert("wait".into(), wait_value);
        object.insert("evidence".into(), evidence);
    }
}

pub(super) fn parse_cursor_bridge_action(raw: &str) -> Result<CursorBridgeAction, String> {
    match raw.trim() {
        "init" => Ok(CursorBridgeAction::Init),
        "context" => Ok(CursorBridgeAction::Context),
        "do" => Ok(CursorBridgeAction::Do),
        "status" => Ok(CursorBridgeAction::Status),
        "model" => Ok(CursorBridgeAction::Model),
        "session" => Ok(CursorBridgeAction::Session),
        other => Err(format!(
            "unknown action '{other}' (init|context|do|status|model|session)"
        )),
    }
}

pub(super) fn parse_cursor_bridge_session_mode(raw: Option<&str>) -> CursorBridgeSessionMode {
    match raw.map(str::trim) {
        Some("create") => CursorBridgeSessionMode::Create,
        Some("continue") => CursorBridgeSessionMode::Continue,
        _ => CursorBridgeSessionMode::Isolated,
    }
}

pub(super) fn parse_cursor_bridge_session_action(
    raw: Option<&str>,
) -> Result<CursorBridgeSessionControl, String> {
    match raw.map(str::trim) {
        Some("close") => Ok(CursorBridgeSessionControl::Close),
        Some("forget") => Ok(CursorBridgeSessionControl::Forget),
        Some("reconcile") => Ok(CursorBridgeSessionControl::Reconcile),
        Some("abandon") => Ok(CursorBridgeSessionControl::Abandon),
        other => Err(format!(
            "session 必须提供 sessionAction=close|forget|reconcile|abandon，收到 {other:?}"
        )),
    }
}

pub(super) fn parse_cursor_bridge_model_target(raw: Option<&str>) -> CursorBridgeModelTarget {
    match raw.map(str::trim) {
        Some("context") => CursorBridgeModelTarget::Context,
        Some("do") => CursorBridgeModelTarget::Do,
        _ => CursorBridgeModelTarget::Both,
    }
}

pub(super) fn nonempty_string(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_cursor_bridge_params_parse_and_reject_unknown_action() {
        let params: McpCursorBridgeParams = serde_json::from_value(serde_json::json!({
            "action": "do",
            "projectPath": "D:/repo",
            "task": "fix it",
            "sessionMode": "continue",
            "readOnly": true
        }))
        .expect("cursor_bridge params should parse");
        assert_eq!(params.action, "do");
        assert_eq!(params.session_mode.as_deref(), Some("continue"));
        assert_eq!(
            parse_cursor_bridge_action("context").unwrap(),
            CursorBridgeAction::Context
        );
        assert!(parse_cursor_bridge_action("explode").is_err());
        assert!(parse_cursor_bridge_session_action(None).is_err());
        assert!(parse_cursor_bridge_session_action(Some("abandon")).is_ok());
        // context 默认阻塞取证据；wait/timeoutMs 可选
        let context: McpCursorBridgeParams = serde_json::from_value(serde_json::json!({
            "action": "context",
            "query": "who owns pane state",
            "wait": false,
            "timeoutMs": 5000
        }))
        .unwrap();
        assert_eq!(context.wait, Some(false));
        assert_eq!(context.timeout_ms, Some(5000));
    }

    fn cursor_bridge_plan(
        resume_chat_id: Option<&str>,
        replay: bool,
    ) -> cc_panes_core::models::CursorBridgeTurnPlan {
        cc_panes_core::models::CursorBridgeTurnPlan {
            session_id: Some("cbrs-1".to_string()),
            task_id: "cbrt-1".to_string(),
            prompt: "do it".to_string(),
            print: false,
            read_only: true,
            resume_chat_id: resume_chat_id.map(str::to_string),
            model_id: None,
            effort: None,
            replay,
            workspace: "D:/repo".to_string(),
            runtime_kind: None,
        }
    }

    #[test]
    fn cursor_bridge_do_routes_replay_before_anything_else() {
        let plan = cursor_bridge_plan(Some("chat-1"), true);
        assert_eq!(
            route_cursor_bridge_do(
                CursorBridgeSessionMode::Continue,
                &plan,
                Some("pty-1"),
                true
            ),
            CursorBridgeDoRoute::Replay
        );
    }

    #[test]
    fn cursor_bridge_do_continue_without_resume_id_needs_live_pty() {
        let plan = cursor_bridge_plan(None, false);
        // 既没 resumeChatId 也没活 PTY → 标 needsAttention，不盲目重启
        assert_eq!(
            route_cursor_bridge_do(CursorBridgeSessionMode::Continue, &plan, None, false),
            CursorBridgeDoRoute::NeedsAttention
        );
        assert_eq!(
            route_cursor_bridge_do(
                CursorBridgeSessionMode::Continue,
                &plan,
                Some("pty-1"),
                false
            ),
            CursorBridgeDoRoute::NeedsAttention
        );
        // 活 PTY 在，直接往里 submit
        assert_eq!(
            route_cursor_bridge_do(
                CursorBridgeSessionMode::Continue,
                &plan,
                Some("pty-1"),
                true
            ),
            CursorBridgeDoRoute::SubmitToLivePty("pty-1".to_string())
        );
    }

    #[test]
    fn cursor_bridge_do_continue_with_resume_id_relaunches_when_pty_dead() {
        let plan = cursor_bridge_plan(Some("chat-1"), false);
        assert_eq!(
            route_cursor_bridge_do(
                CursorBridgeSessionMode::Continue,
                &plan,
                Some("pty-1"),
                false
            ),
            CursorBridgeDoRoute::Launch { allow_resume: true }
        );
        // PTY 还活着优先 submit，不开第二个进程
        assert_eq!(
            route_cursor_bridge_do(
                CursorBridgeSessionMode::Continue,
                &plan,
                Some("pty-1"),
                true
            ),
            CursorBridgeDoRoute::SubmitToLivePty("pty-1".to_string())
        );
    }

    #[test]
    fn cursor_bridge_do_create_and_isolated_launch_fresh() {
        let plan = cursor_bridge_plan(None, false);
        assert_eq!(
            route_cursor_bridge_do(CursorBridgeSessionMode::Create, &plan, None, false),
            CursorBridgeDoRoute::Launch {
                allow_resume: false
            }
        );
        assert_eq!(
            route_cursor_bridge_do(CursorBridgeSessionMode::Isolated, &plan, None, false),
            CursorBridgeDoRoute::Launch {
                allow_resume: false
            }
        );
    }

    #[test]
    fn cursor_bridge_context_merge_extracts_cce_block_and_flags_structure() {
        let mut receipt = serde_json::json!({ "action": "context", "ptySessionId": "pty-1" });
        let wait = Ok(WaitForSessionResult {
            satisfied: true,
            final_status: SessionStatus::Exited,
            blocked_reason: None,
            waited_ms: 1200,
            turn_seq: 3,
        });
        let buffer = "$ cursor-agent -p ...\nSure, here is what I found.\n\nCCE_SEARCH_RESULT\nintent: pane state owner\nevidence:\n- web/stores/usePanesStore.ts:1-20 | usePanesStore | owner | source-read\ngaps: none\nconfidence: high\n".to_string();
        merge_cursor_bridge_context_result(&mut receipt, wait, Ok(buffer));
        assert_eq!(receipt["complete"], serde_json::json!(true));
        assert_eq!(receipt["wait"]["satisfied"], serde_json::json!(true));
        assert_eq!(receipt["evidence"]["structured"], serde_json::json!(true));
        let text = receipt["evidence"]["text"].as_str().unwrap();
        assert!(text.starts_with("CCE_SEARCH_RESULT"));
        assert!(!text.contains("Sure, here is what I found"));
        assert!(text.contains("usePanesStore.ts:1-20"));
    }

    #[test]
    fn cursor_bridge_context_merge_keeps_raw_buffer_when_marker_missing_or_timed_out() {
        let mut receipt = serde_json::json!({ "action": "context", "ptySessionId": "pty-1" });
        let wait = Ok(WaitForSessionResult {
            satisfied: false,
            final_status: SessionStatus::Thinking,
            blocked_reason: None,
            waited_ms: 180_000,
            turn_seq: 9,
        });
        merge_cursor_bridge_context_result(
            &mut receipt,
            wait,
            Ok("still thinking about it".to_string()),
        );
        assert_eq!(receipt["complete"], serde_json::json!(false));
        assert_eq!(receipt["evidence"]["structured"], serde_json::json!(false));
        assert_eq!(
            receipt["evidence"]["text"],
            serde_json::json!("still thinking about it")
        );

        let mut failed = serde_json::json!({ "action": "context" });
        merge_cursor_bridge_context_result(
            &mut failed,
            Err("broadcast closed".to_string()),
            Err("session gone".to_string()),
        );
        assert_eq!(failed["complete"], serde_json::json!(false));
        assert_eq!(
            failed["wait"]["error"],
            serde_json::json!("broadcast closed")
        );
        assert_eq!(
            failed["evidence"]["error"],
            serde_json::json!("session gone")
        );
    }
}
