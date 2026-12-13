//! plan 协作与 plan 档案的 MCP 工具（docs/121 1.13）：leader/worker 登记、协作关系查询与
//! 校准、recent / search / archive。
use super::*;

#[tool_router(router = plan_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 登记 plan 协作的 leader（发起规划的会话）。
    #[tool]
    pub(super) async fn register_plan_leader(
        &self,
        Parameters(params): Parameters<McpRegisterPlanLeaderParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanLeaderRequest;
        info!(plan_path = %params.plan_path, "mcp::register_plan_leader");

        // dsh leader：MCP 调用不携带 dsh 会话身份（mcp-client 是实例级的），
        // 但 agent 只有在跑轮次时才可能调工具——此刻 `running: true` 的会话
        // 就是调用者。识别出来后以 `dsh:<workspaceKey>:<sessionId>` 存进
        // leader 的 session_id（前缀避免与 PTY id 域冲突），投递侧按前缀分流。
        let session_id = if params.leader_kind.as_deref() == Some("dsh") {
            match resolve_dsh_leader_session(&self.state.dsh_service).await {
                Ok(id) => id,
                Err(e) => return format!("错误: 识别 dsh leader 会话失败: {}", e),
            }
        } else {
            params.session_id
        };

        let req = RegisterPlanLeaderRequest {
            plan_path: params.plan_path,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            session_id: Some(session_id),
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_leader(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan leader 失败: {}", e),
        }
    }

    /// 登记 plan 协作的 worker（被派发执行的会话）。
    #[tool]
    pub(super) async fn register_plan_worker(
        &self,
        Parameters(params): Parameters<McpRegisterPlanWorkerParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanWorkerRequest;
        info!(session_id = %params.session_id, "mcp::register_plan_worker");

        let req = RegisterPlanWorkerRequest {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            session_id: params.session_id,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: params.worker_kind,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_worker(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan worker 失败: {}", e),
        }
    }

    /// 兼容旧称：登记 Plan-to-Codex 的 worker。新流程请使用 register_plan_worker。
    #[tool]
    pub(super) async fn register_plan_child(
        &self,
        Parameters(params): Parameters<McpRegisterPlanWorkerParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanChildRequest;
        info!(session_id = %params.session_id, "mcp::register_plan_child");

        let req = RegisterPlanChildRequest {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            session_id: params.session_id,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: params.worker_kind,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_child(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan worker 失败: {}", e),
        }
    }

    /// 查询一个 Plan 的 leader/worker 协作关系。默认 compact，不返回 prompt/metadata。
    #[tool]
    pub(super) async fn get_plan_collaboration(
        &self,
        Parameters(params): Parameters<McpPlanCollaborationParams>,
    ) -> String {
        use crate::models::task_binding::PlanCollaborationKey;
        debug!("mcp::get_plan_collaboration");

        let key = PlanCollaborationKey {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
        };

        match self
            .state
            .task_binding_service
            .get_plan_collaboration(key, params.verbose.unwrap_or(false))
        {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询 Plan 协作关系失败: {}", e),
        }
    }

    /// 对一个 Plan 的 leader/worker 协作关系做活跃状态校准。
    #[tool]
    pub(super) async fn reconcile_plan_collaboration(
        &self,
        Parameters(params): Parameters<McpPlanCollaborationParams>,
    ) -> String {
        use crate::models::task_binding::PlanCollaborationKey;
        debug!("mcp::reconcile_plan_collaboration");

        let key = PlanCollaborationKey {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
        };
        let live_sessions = collect_plan_live_sessions(&self.state).await;

        match self
            .state
            .task_binding_service
            .reconcile_plan_collaboration(key, live_sessions, params.verbose.unwrap_or(false))
        {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 校准 Plan 协作关系失败: {}", e),
        }
    }

    /// 最近的 plan 标签（不计召回热度）。
    #[tool]
    pub(super) async fn list_recent_plans(
        &self,
        Parameters(params): Parameters<McpListRecentPlansParams>,
    ) -> String {
        let limit = params.limit.unwrap_or(1).clamp(1, 20);
        match self
            .state
            .plan_archive_service
            .list_recent_for_session_start(
                params.workspace_name.as_deref(),
                &params.project_path,
                limit,
            ) {
            Ok(items) => serde_json::to_string(&serde_json::json!({ "plans": items }))
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询最近 plan 失败: {}", e),
        }
    }

    /// 按关键词检索 plan 标签（"上次 / 之前做过"类召回），命中计热度。
    #[tool]
    pub(super) async fn search_plans(
        &self,
        Parameters(params): Parameters<McpSearchPlansParams>,
    ) -> String {
        let limit = params.limit.unwrap_or(3).clamp(1, 20);
        match self.state.plan_archive_service.search_for_recall(
            &params.session_id,
            params.workspace_name.as_deref(),
            &params.project_path,
            &params.keyword,
            limit,
        ) {
            Ok(items) => serde_json::to_string(&serde_json::json!({ "plans": items }))
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 搜索 plan 失败: {}", e),
        }
    }

    /// 归档（淘汰）或恢复一条 plan。归档后召回与列表都不再返回该 plan。
    #[tool]
    pub(super) async fn set_plan_archived(
        &self,
        Parameters(params): Parameters<McpSetPlanArchivedParams>,
    ) -> String {
        match self
            .state
            .plan_archive_service
            .set_archived(params.id, params.archived)
        {
            Ok(()) => serde_json::json!({ "success": true }).to_string(),
            Err(e) => format!("错误: 更新 plan archived 失败: {}", e),
        }
    }
}

async fn collect_plan_live_sessions(
    state: &AppState,
) -> Vec<crate::models::task_binding::PlanLiveSession> {
    let mut live_sessions = match backend_call(state, |backend| backend.get_all_status()).await {
        Ok(statuses) => statuses
            .into_iter()
            .map(|status| {
                (
                    status.session_id.clone(),
                    crate::models::task_binding::PlanLiveSession {
                        session_id: status.session_id,
                        pane_id: None,
                        tab_id: None,
                    },
                )
            })
            .collect::<HashMap<_, _>>(),
        Err(error) => {
            warn!(err = %error, "Failed to collect live terminal sessions for plan reconcile");
            HashMap::new()
        }
    };

    if let Some(panes) = query_frontend_panes(state.ui.as_ref()).await {
        apply_pane_locations(&mut live_sessions, &panes);
    }

    live_sessions.into_values().collect()
}
