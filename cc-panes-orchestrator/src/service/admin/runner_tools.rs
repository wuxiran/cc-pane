//! Runner：启动配置 / 运行实例 MCP 工具（`runner_tool_router`）与 runner 协调器
//! （`RunnerTerminal` 接缝、`start_runner_coordinator`）。
use super::*;

// ============ Runner Registry Params ============

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpListRunnerProfilesParams {
    /// 项目绝对路径
    project_path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpUpsertRunnerProfileParams {
    /// 启动配置 ID（提供则更新，缺省则新建）
    #[serde(default)]
    id: Option<String>,
    /// 项目绝对路径
    project_path: String,
    /// 可选：所属工作空间名
    #[serde(default)]
    workspace_name: Option<String>,
    /// 配置名（如 "frontend dev"）
    name: String,
    /// 启动命令（如 "npm run dev"）
    command: String,
    /// 工作目录
    cwd: String,
    /// local / wsl / ssh
    runtime_kind: String,
    /// WSL distro 名（runtime_kind=wsl 时必填）
    #[serde(default)]
    wsl_distro: Option<String>,
    /// SSH machine ID（runtime_kind=ssh 时必填）
    #[serde(default)]
    ssh_machine_id: Option<String>,
    /// 额外环境变量
    #[serde(default)]
    env: std::collections::HashMap<String, String>,
    /// 期望监听的端口（用于启动前预演冲突）
    #[serde(default)]
    expected_ports: Vec<u16>,
    /// 工具提示：npm / cargo / mvn / sh / docker（元信息）
    #[serde(default)]
    tool_hint: Option<String>,
}

impl From<McpUpsertRunnerProfileParams> for cc_panes_core::models::RunnerProfileDraft {
    fn from(p: McpUpsertRunnerProfileParams) -> Self {
        Self {
            id: p.id,
            project_path: p.project_path,
            workspace_name: p.workspace_name,
            name: p.name,
            command: p.command,
            cwd: p.cwd,
            runtime_kind: p.runtime_kind,
            wsl_distro: p.wsl_distro,
            ssh_machine_id: p.ssh_machine_id,
            env: p.env,
            expected_ports: p.expected_ports,
            tool_hint: p.tool_hint,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpDeleteRunnerProfileParams {
    /// 启动配置 ID
    id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpPlanRunnerLaunchParams {
    /// 启动配置 ID
    profile_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpStartRunnerParams {
    /// 启动配置 ID
    profile_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpWorkspacePortReservationsParams {
    /// 工作空间名称
    workspace_name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpListActiveRunnersParams {
    /// 可选：按项目路径过滤
    #[serde(default)]
    project_path: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpListPortConflictsParams {
    /// 要查询的端口列表
    ports: Vec<u16>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpKillRunnerPidParams {
    /// 目标 PID
    pid: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpStopRunnerParams {
    /// 运行实例 ID
    instance_id: String,
}

#[tool_router(router = runner_tool_router, vis = "pub")]
impl McpToolHandler {
    // ============ Runner Registry Tools ============
    //
    // 设计原则：工具只暴露状态 + 提供原子操作；冲突处理决策由 skill 编排（clean-launch.md）。
    // 端口/PID 跟踪本身在后端服务做（hook 周期扫描 + 显式登记），MCP 工具只读+写少量动作。

    /// 列出某项目下的所有启动配置（按 last_started_at 倒序）
    #[tool]
    async fn list_runner_profiles(
        &self,
        Parameters(params): Parameters<McpListRunnerProfilesParams>,
    ) -> String {
        debug!(project = %params.project_path, "mcp::list_runner_profiles");
        match self
            .state
            .runner_service
            .list_profiles(&params.project_path)
        {
            Ok(profiles) => serde_json::json!({ "profiles": profiles }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 创建或更新启动配置（id 为空 = 创建；否则按 id 更新）
    #[tool]
    async fn upsert_runner_profile(
        &self,
        Parameters(params): Parameters<McpUpsertRunnerProfileParams>,
    ) -> String {
        debug!(name = %params.name, "mcp::upsert_runner_profile");
        match self.state.runner_service.upsert_profile(params.into()) {
            Ok(profile) => serde_json::to_string(&profile)
                .unwrap_or_else(|e| format!("错误: 序列化失败 {}", e)),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 删除启动配置
    #[tool]
    async fn delete_runner_profile(
        &self,
        Parameters(params): Parameters<McpDeleteRunnerProfileParams>,
    ) -> String {
        debug!(id = %params.id, "mcp::delete_runner_profile");
        match self.state.runner_service.delete_profile(&params.id) {
            Ok(()) => serde_json::json!({ "deleted": true }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 启动前预演：返回该 profile 的 expected_ports 当前占用情况和处理建议
    #[tool]
    async fn plan_runner_launch(
        &self,
        Parameters(params): Parameters<McpPlanRunnerLaunchParams>,
    ) -> String {
        debug!(profile_id = %params.profile_id, "mcp::plan_runner_launch");
        match self.state.runner_service.plan_launch(&params.profile_id) {
            Ok(plan) => {
                serde_json::to_string(&plan).unwrap_or_else(|e| format!("错误: 序列化失败 {}", e))
            }
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 启动 runner profile：可复用 running instance、端口冲突阻断、或创建新 PTY 并提交命令。
    #[tool]
    async fn start_runner(&self, Parameters(params): Parameters<McpStartRunnerParams>) -> String {
        debug!(profile_id = %params.profile_id, "mcp::start_runner");
        match start_runner_coordinator(&params.profile_id, &self.state, &self.state.start_locks)
            .await
        {
            Ok(result) => {
                serde_json::to_string(&result).unwrap_or_else(|e| format!("错误: 序列化失败 {}", e))
            }
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 列出 workspace 内所有 runner profile 的 expected_ports 预留情况。
    #[tool]
    async fn list_workspace_port_reservations(
        &self,
        Parameters(params): Parameters<McpWorkspacePortReservationsParams>,
    ) -> String {
        debug!(workspace = %params.workspace_name, "mcp::list_workspace_port_reservations");
        match self
            .state
            .runner_service
            .list_profiles_by_workspace(&params.workspace_name)
        {
            Ok(profiles) => {
                let reservations = profiles
                    .into_iter()
                    .map(|profile| PortReservation {
                        profile_id: profile.id,
                        profile_name: profile.name,
                        project_path: profile.project_path,
                        workspace_name: profile.workspace_name,
                        expected_ports: profile.expected_ports,
                    })
                    .collect::<Vec<_>>();
                serde_json::to_string(&reservations)
                    .unwrap_or_else(|e| format!("错误: 序列化失败 {}", e))
            }
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 查询当前所有活跃运行实例（可按项目过滤）
    #[tool]
    async fn list_active_runners(
        &self,
        Parameters(params): Parameters<McpListActiveRunnersParams>,
    ) -> String {
        debug!("mcp::list_active_runners");
        match self
            .state
            .runner_service
            .list_active_instances(params.project_path.as_deref())
        {
            Ok(instances) => serde_json::json!({ "instances": instances }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 查询指定端口的当前占用情况
    #[tool]
    async fn list_port_conflicts(
        &self,
        Parameters(params): Parameters<McpListPortConflictsParams>,
    ) -> String {
        debug!(ports = ?params.ports, "mcp::list_port_conflicts");
        match self
            .state
            .runner_service
            .find_conflicts(&params.ports, None)
        {
            Ok(conflicts) => serde_json::json!({ "conflicts": conflicts }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 按 PID 杀进程（用于 skill 决定杀某个具体端口占用方）
    #[tool]
    async fn kill_runner_pid(
        &self,
        Parameters(params): Parameters<McpKillRunnerPidParams>,
    ) -> String {
        debug!(pid = params.pid, "mcp::kill_runner_pid");
        match cc_panes_core::services::ProcessMonitorService::new().kill_process(params.pid) {
            Ok(killed) => serde_json::json!({ "killed": killed }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 停止一个运行实例（杀其根进程树）
    #[tool]
    async fn stop_runner(&self, Parameters(params): Parameters<McpStopRunnerParams>) -> String {
        debug!(instance_id = %params.instance_id, "mcp::stop_runner");
        match self.state.runner_service.kill_instance(&params.instance_id) {
            Ok(killed) => serde_json::json!({ "killed": killed }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }
}

pub trait RunnerTerminal {
    fn create_shell_session(
        &self,
        profile: &RunnerProfile,
        runtime: &ResolvedLaunchRuntime,
    ) -> std::result::Result<String, String>;
    fn submit_text_to_session<'a>(
        &'a self,
        session_id: &'a str,
        text: &'a str,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send + 'a>>;
    fn get_all_status(&self) -> std::result::Result<Vec<SessionStatusInfo>, String>;
    fn kill_session(&self, session_id: &str) -> std::result::Result<(), String>;
}

/// 字段对 orchestrator_service 可见，只为让 `session_ports` 的测试直接拿假创建者构造它。
pub struct AppRunnerTerminal {
    /// AppState 的终端后端端口：读后端与建会话都经它（桌面实现内含 `SessionCreator`）。
    pub backend: Arc<dyn LaunchSessionBackend>,
    pub session_restore_service: Arc<SessionRestoreService>,
}

fn runner_request(
    profile: &RunnerProfile,
    runtime: &ResolvedLaunchRuntime,
) -> CoreCreateSessionRequest {
    CoreCreateSessionRequest {
        launch_id: None,
        project_path: profile.cwd.clone(),
        launch_cwd: None,
        cols: 120,
        rows: 30,
        workspace_name: profile.workspace_name.clone(),
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: LaunchProviderSelection::None,
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: false,
        cli_tool: CliTool::None,
        resume_id: None,
        skip_mcp: true,
        append_system_prompt: None,
        initial_prompt: None,
        yolo_mode: None,
        adapter_options: None,
        extra_env: Some(profile.env.clone()),
        ssh: runtime.ssh.clone(),
        wsl: runtime.wsl.clone(),
        extra_mcp_servers: Vec::new(),
    }
}

impl RunnerTerminal for AppRunnerTerminal {
    fn create_shell_session(
        &self,
        profile: &RunnerProfile,
        runtime: &ResolvedLaunchRuntime,
    ) -> std::result::Result<String, String> {
        let request = runner_request(profile, runtime);
        let created = self
            .backend
            .create_session(request.clone())
            .map_err(|e| e.to_string())?;
        // runner 就是一条普通 PTY 会话，同样需要出生凭证，否则重启后接管不了。
        cc_panes_core::services::persist_created_session_or_cleanup(
            created.backend.as_ref(),
            self.session_restore_service.as_ref(),
            &request,
            &created.session_id,
            created.reused_existing,
        )
        .map_err(|e| e.to_string())?;
        Ok(created.session_id)
    }

    fn submit_text_to_session<'a>(
        &'a self,
        session_id: &'a str,
        text: &'a str,
    ) -> Pin<Box<dyn Future<Output = std::result::Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            submit_text_to_session(self.backend.backend(), session_id, text)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn get_all_status(&self) -> std::result::Result<Vec<SessionStatusInfo>, String> {
        self.backend
            .backend()
            .get_all_status()
            .map_err(|e| e.to_string())
    }

    fn kill_session(&self, session_id: &str) -> std::result::Result<(), String> {
        self.backend
            .backend()
            .kill_with_reason(session_id, KillReason::Mcp)
            .map_err(|e| e.to_string())
    }
}

pub async fn start_runner_coordinator(
    profile_id: &str,
    app_state: &AppState,
    start_locks: &StartLocks,
) -> std::result::Result<RunnerStartResult, String> {
    let profile = app_state
        .runner_service
        .get_profile(profile_id)?
        .ok_or_else(|| format!("RunnerProfile not found: {}", profile_id))?;
    let runtime = resolve_launch_runtime(
        &profile.cwd,
        profile.workspace_name.as_deref(),
        None,
        Some(profile.runtime_kind.as_str()),
        None,
        &LaunchCtx::from(app_state),
    )?;

    let terminal = AppRunnerTerminal {
        backend: app_state.terminal_backend.clone(),
        session_restore_service: app_state.session_restore_service.clone(),
    };
    start_runner(
        profile,
        app_state.runner_service.as_ref(),
        &terminal,
        &runtime,
        start_locks,
        (!app_state.host_surface.is_passthrough()).then_some(app_state),
    )
    .await
}

pub async fn start_runner_coordinator_with_terminal<T: RunnerTerminal + ?Sized>(
    profile: RunnerProfile,
    runner_service: &cc_panes_core::services::RunnerService,
    terminal: &T,
    runtime: &ResolvedLaunchRuntime,
    start_locks: &StartLocks,
) -> std::result::Result<RunnerStartResult, String> {
    start_runner(
        profile,
        runner_service,
        terminal,
        runtime,
        start_locks,
        None,
    )
    .await
}

async fn start_runner<T: RunnerTerminal + ?Sized>(
    profile: RunnerProfile,
    runner_service: &cc_panes_core::services::RunnerService,
    terminal: &T,
    runtime: &ResolvedLaunchRuntime,
    start_locks: &StartLocks,
    host: Option<&AppState>,
) -> std::result::Result<RunnerStartResult, String> {
    let _guard = start_locks.acquire(&profile.id).await;

    let active_instances = runner_service.list_active_by_profile(&profile.id)?;
    for instance in active_instances {
        if is_runner_instance_alive(terminal, &instance)? {
            return Ok(RunnerStartResult {
                status: RunnerStartStatus::Reused,
                instance_id: Some(instance.id),
                session_id: instance.session_id,
                launch_plan: None,
            });
        }

        runner_service.mark_instance_exited(&instance.id, None, RunnerInstanceStatus::Exited)?;
    }

    let plan = runner_service.plan_launch(&profile.id)?;
    if !plan.conflicts.is_empty() {
        return Ok(RunnerStartResult {
            status: RunnerStartStatus::Blocked,
            instance_id: None,
            session_id: None,
            launch_plan: Some(plan),
        });
    }

    // Daemon publication takes a blocking visibility lock. Run that work through the
    // shared deadline/cleanup path and retain the same anchors for desktop adoption.
    let (session_id, announcement) = if let Some(state) = host {
        let mut request = runner_request(&profile, runtime);
        let anchors = mint_birth_anchors();
        let launch_id = format!("runner-{}", uuid::Uuid::new_v4());
        request.launch_id = Some(launch_id.clone());
        request.origin_tab_id = Some(anchors.tab_id.clone());
        request.origin_terminal_pane_id = Some(anchors.terminal_pane_id.clone());
        let (session_id, ..) =
            cc_panes_core::services::session_launch::create_session_with_deadline(
                state.terminal_backend.clone(),
                Some(state.session_restore_service.clone()),
                request,
            )
            .await?;
        (session_id, Some((state, anchors, launch_id)))
    } else {
        (terminal.create_shell_session(&profile, runtime)?, None)
    };
    let root_pid = match wait_for_session_root_pid(terminal, &session_id).await {
        Ok(Some(pid)) => pid,
        Err(error) => {
            let _ = terminal.kill_session(&session_id);
            return Err(error);
        }
        Ok(None) => {
            let _ = terminal.kill_session(&session_id);
            return Err(format!(
                "Failed to resolve root pid for runner session {}",
                session_id
            ));
        }
    };

    let instance = runner_service
        .register_instance(
            Some(&profile.id),
            &profile.project_path,
            profile.workspace_name.as_deref(),
            Some(&session_id),
            root_pid,
            runtime.kind.as_str(),
            &profile.command,
            &profile.cwd,
        )
        .inspect_err(|_| {
            let _ = terminal.kill_session(&session_id);
        })?;

    if let Err(error) = terminal
        .submit_text_to_session(&session_id, &profile.command)
        .await
    {
        let _ = terminal.kill_session(&session_id);
        let _ =
            runner_service.mark_instance_exited(&instance.id, None, RunnerInstanceStatus::Exited);
        return Err(format!("Failed to submit runner command: {}", error));
    }

    if let Some((state, anchors, launch_id)) = announcement {
        let event = open_terminal_tab::build_open_terminal_event(
            open_terminal_tab::OpenTerminalEventInput {
                task_id: &instance.id,
                session_id: &session_id,
                project_id: &launch_id,
                project_path: &profile.cwd,
                launch_cwd: &profile.cwd,
                context: &ProjectLaunchContext {
                    workspace_name: profile.workspace_name.clone(),
                    workspace_path: None,
                    launch_profile_id: None,
                },
                params: &open_terminal_tab::McpOpenTerminalTabParams::default(),
                title: &profile.name,
                placement: "background",
                anchors: &anchors,
                runtime,
                parent_session_id: None,
            },
        );
        let _ = state.ui.announce_launch(&event);
    }
    Ok(RunnerStartResult {
        status: RunnerStartStatus::Launched,
        instance_id: Some(instance.id),
        session_id: Some(session_id),
        launch_plan: None,
    })
}

pub fn is_runner_instance_alive<T: RunnerTerminal + ?Sized>(
    terminal: &T,
    instance: &RunnerInstance,
) -> std::result::Result<bool, String> {
    let Some(session_id) = instance.session_id.as_deref() else {
        return Ok(false);
    };
    let statuses = terminal.get_all_status()?;
    Ok(statuses.iter().any(|status| {
        status.session_id == session_id
            && status.pid == Some(instance.root_pid)
            && !status.status.is_terminal()
    }))
}

pub async fn wait_for_session_root_pid<T: RunnerTerminal + ?Sized>(
    terminal: &T,
    session_id: &str,
) -> std::result::Result<Option<u32>, String> {
    for _ in 0..10 {
        let statuses = terminal.get_all_status()?;
        if let Some(pid) = statuses
            .iter()
            .find(|status| status.session_id == session_id)
            .and_then(|status| status.pid)
        {
            return Ok(Some(pid));
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Ok(None)
}
