//! UI 文件与面板：open_folder / open_file / close_file / list_open_files / list_panes / close_tab / message_tab
//! 工具（`ui_files_tool_router`），以及前端面板布局往返查询 `query_frontend_panes`、`apply_pane_locations`。
use super::*;

/// `list_open_files` 与 plan reconcile 面板查询等前端回包的超时。
pub const FRONTEND_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct McpOpenFolderParams {
    /// 要在文件浏览器中打开的目录路径
    path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct McpOpenFileParams {
    /// 文件完整路径
    #[serde(rename = "filePath")]
    file_path: String,
    /// 文件所属项目路径（可选，自动推断）
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct McpCloseFileParams {
    /// 要关闭的文件路径
    #[serde(rename = "filePath")]
    file_path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct McpCloseTabParams {
    /// 要关闭的标签 id（list_panes 的 tabs[].id，形如 `tab-…`）
    #[serde(rename = "tabId")]
    tab_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OrchestratorCloseTabEvent {
    request_id: String,
    tab_id: String,
}

#[tool_router(router = ui_files_tool_router, vis = "pub")]
impl McpToolHandler {
    // ============ File Tools ============

    /// 在 CC-Panes 文件浏览器中导航到指定目录，自动切换到 Files 视图模式
    #[tool]
    pub(crate) async fn open_folder(
        &self,
        Parameters(params): Parameters<McpOpenFolderParams>,
    ) -> String {
        info!(path = %params.path, "mcp::open_folder");
        let path = std::path::Path::new(&params.path);
        if !path.exists() {
            return format!("错误: 路径 '{}' 不存在", params.path);
        }
        if !path.is_dir() {
            return format!("错误: '{}' 不是目录", params.path);
        }
        let canonical = match path.canonicalize() {
            Ok(p) => simplify_path_str(&p.to_string_lossy()),
            Err(e) => return format!("错误: 路径规范化失败: {}", e),
        };
        let event = OrchestratorOpenFolderEvent {
            path: canonical.clone(),
        };
        let _ = self.state.ui.emit(events::OPEN_FOLDER, &event);
        serde_json::json!({ "success": true, "path": canonical }).to_string()
    }

    /// 在 CC-Panes 编辑器中打开文件标签页。projectPath 可选，不传则自动推断。
    /// 默认落在**调用方自己所在的布局**；文件已在别的布局打开时聚焦原处，不切走用户视图。
    #[tool]
    pub(crate) async fn open_file(
        &self,
        Parameters(params): Parameters<McpOpenFileParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        // 与 open_browser_tab 同：调用方身份是软依赖，解析不出就退回当前布局。
        let caller_session_id = resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "open_file",
        )
        .ok();
        info!(file = %params.file_path, caller = ?caller_session_id, "mcp::open_file");
        let file_path = std::path::Path::new(&params.file_path);
        if !file_path.exists() {
            return format!("错误: 文件 '{}' 不存在", params.file_path);
        }
        if !file_path.is_file() {
            return format!("错误: '{}' 不是文件", params.file_path);
        }
        let canonical_file = match file_path.canonicalize() {
            Ok(p) => simplify_path_str(&p.to_string_lossy()),
            Err(e) => return format!("错误: 路径规范化失败: {}", e),
        };

        // 推断 projectPath：优先用参数，否则从已注册项目做最长前缀匹配
        let project_path = if let Some(ref pp) = params.project_path {
            pp.clone()
        } else {
            let projects = self
                .state
                .project_service
                .list_projects()
                .unwrap_or_default();
            let normalized_file = canonical_file.replace('\\', "/");
            projects
                .iter()
                .filter_map(|p| {
                    let normalized_proj = p.path.replace('\\', "/");
                    if normalized_file.starts_with(&normalized_proj) {
                        Some((p.path.clone(), normalized_proj.len()))
                    } else {
                        None
                    }
                })
                .max_by_key(|(_, len)| *len)
                .map(|(path, _)| path)
                .unwrap_or_else(|| {
                    // fallback: 文件的父目录
                    file_path
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
        };

        let title = file_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "File".to_string());

        let event = OrchestratorOpenFileEvent {
            file_path: canonical_file.clone(),
            project_path: project_path.clone(),
            title,
            caller_session_id,
        };
        let _ = self.state.ui.emit(events::OPEN_FILE, &event);
        serde_json::json!({
            "success": true,
            "filePath": canonical_file,
            "projectPath": project_path,
        })
        .to_string()
    }

    /// 关闭 CC-Panes 编辑器中匹配的文件标签页
    #[tool]
    pub(crate) async fn close_file(
        &self,
        Parameters(params): Parameters<McpCloseFileParams>,
    ) -> String {
        info!(file = %params.file_path, "mcp::close_file");
        // open_file 发给前端的是 canonicalize 后的路径，前端按字符串精确匹配 tab；
        // 这里必须做同样的规范化，否则分隔符/大小写/相对路径差异会导致关不掉。
        // 文件已被删除时 canonicalize 会失败，此时用原始路径尽力匹配。
        let file_path = std::path::Path::new(&params.file_path)
            .canonicalize()
            .map(|p| simplify_path_str(&p.to_string_lossy()))
            .unwrap_or_else(|_| params.file_path.clone());
        let event = OrchestratorCloseFileEvent {
            file_path: file_path.clone(),
        };
        let _ = self.state.ui.emit(events::CLOSE_FILE, &event);
        serde_json::json!({
            "success": true,
            "filePath": file_path,
        })
        .to_string()
    }

    /// 查询 CC-Panes 编辑器中当前打开的所有文件标签页信息
    #[tool]
    pub(crate) async fn list_open_files(&self) -> String {
        debug!("mcp::list_open_files");
        query_open_files(self.state.ui.as_ref()).await
    }

    /// 列出布局与面板（layoutId / paneId / tabs[].id）。tab 带 sessionId 与 sessionState：
    /// 非当前布局里后台存活的会话报 detached，未恢复的 sessionId 为 null 并给出原因。
    #[tool]
    pub(crate) async fn list_panes(&self) -> String {
        debug!("mcp::list_panes");
        match tab_messaging::query_frontend(
            self.state.ui.as_ref(),
            tab_messaging::PANES_QUERY_EVENT,
            tab_messaging::PANES_QUERY_TIMEOUT,
        )
        .await
        {
            Ok(data) => data,
            Err(error) => error,
        }
    }

    /// 按 tabId 关闭任意布局里的一个标签（含非当前布局 / detached 的标签）。终端标签的会话一并结束。
    /// 固定（pinned）的标签不关并报错。返回关掉的标签与所在布局。
    #[tool]
    pub(crate) async fn close_tab(
        &self,
        Parameters(params): Parameters<McpCloseTabParams>,
    ) -> String {
        let tab_id = params.tab_id.trim().to_string();
        info!(tab_id = %tab_id, "mcp::close_tab");
        if tab_id.is_empty() {
            return "错误: close_tab 需要 tabId（list_panes 的 tabs[].id）".to_string();
        }
        close_tab_in_frontend(self.state.ui.as_ref(), tab_id).await
    }

    /// 按 tabId 给另一个面板的 agent 发消息（tabId 跨重启/恢复不变，自动跟到当前会话；用户可按 F1 复制当前标签的 CCP ID 即 tabId；分屏只投 agent leaf，纯 shell 拒绝）。返回 directiveId；目标忙时 delivery=queued，空闲后补投——queued 不保证送达：目标会话终止会按 tabId 转投新会话，仍失败则向发送方标签回投「未送达」说明。
    #[tool]
    async fn message_tab(
        &self,
        Parameters(params): Parameters<McpMessageTabParams>,
        extensions: Extensions,
    ) -> String {
        info!(
            tab_id = %params.tab_id,
            message_len = params.message.len(),
            "mcp::message_tab"
        );
        tab_messaging::message_tab(&self.state, params, &extensions).await
    }
}

/// `close_tab` 的前端往返：前端在面板树里找到并关掉标签后回包（关了什么 / 为什么没关）。
pub async fn close_tab_in_frontend(ui: &dyn ports::OrchestratorUi, tab_id: String) -> String {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = OrchestratorCloseTabEvent {
        request_id: request_id.clone(),
        tab_id,
    };
    let query = ports::FrontendQuery {
        event: events::CLOSE_TAB,
        target: None,
        request_id,
        timeout: FRONTEND_QUERY_TIMEOUT,
        on_emit_error: ports::OnEmitError::Abort,
    };
    match ui.query_frontend(query, &event).await {
        Ok(data) => data,
        Err(ports::FrontendQueryError::Timeout) => {
            "错误: 关闭标签超时（5秒），CC-Panes 桌面前端未响应".to_string()
        }
        Err(ports::FrontendQueryError::Emit(error)) => {
            format!("错误: 关闭标签的请求发不出去（{error}），CC-Panes 桌面前端不在")
        }
        Err(_) => "错误: 前端响应通道已关闭".to_string(),
    }
}

/// 换运行配置要先结束旧进程，比普通查询慢；须短于手机端单次请求的 15 秒。
const SWITCH_PROFILE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);

/// 手机「切换运行配置」的前端往返：主窗口结束旧会话、在原标签里用新配置续接，回 JSON 文本。
/// `launch_profile_id` 为空 = 「重启会话」：沿用当前配置原位重开（0.14.3）。
/// 只发主窗口：结束会话不能被多个窗口各做一遍。
pub async fn switch_launch_profile_in_frontend(
    ui: &dyn ports::OrchestratorUi,
    session_id: &str,
    launch_profile_id: &str,
) -> std::result::Result<String, ports::FrontendQueryError> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = serde_json::json!({
        "requestId": request_id,
        "sessionId": session_id,
        "launchProfileId": launch_profile_id,
    });
    let query = ports::FrontendQuery {
        event: events::SWITCH_LAUNCH_PROFILE,
        target: Some(events::MAIN_WINDOW),
        request_id,
        timeout: SWITCH_PROFILE_TIMEOUT,
        on_emit_error: ports::OnEmitError::Abort,
    };
    ui.query_frontend(query, &event).await
}

/// `list_open_files` 的前端往返：发送失败照样等满 5 秒（旧行为）。
pub async fn query_open_files(ui: &dyn ports::OrchestratorUi) -> String {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = OrchestratorQueryEvent {
        request_id: request_id.clone(),
    };
    let query = ports::FrontendQuery {
        event: events::QUERY_OPEN_FILES,
        target: None,
        request_id,
        timeout: FRONTEND_QUERY_TIMEOUT,
        on_emit_error: ports::OnEmitError::KeepWaiting,
    };
    match ui.query_frontend(query, &event).await {
        Ok(data) => data,
        Err(ports::FrontendQueryError::Timeout) => "错误: 查询超时（5秒），前端未响应".to_string(),
        Err(_) => "错误: 前端响应通道已关闭".to_string(),
    }
}

/// plan reconcile 的面板查询：发送失败立即放弃（返回 `None`），不等超时。
pub async fn query_frontend_panes(ui: &dyn ports::OrchestratorUi) -> Option<serde_json::Value> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = OrchestratorQueryEvent {
        request_id: request_id.clone(),
    };
    let query = ports::FrontendQuery {
        event: events::QUERY_PANES,
        target: None,
        request_id,
        timeout: FRONTEND_QUERY_TIMEOUT,
        on_emit_error: ports::OnEmitError::Abort,
    };
    match ui.query_frontend(query, &event).await {
        Ok(data) => serde_json::from_str(&data).ok(),
        Err(ports::FrontendQueryError::Emit(error)) => {
            warn!(err = %error, "Failed to emit orchestrator-query-panes for plan reconcile");
            None
        }
        Err(ports::FrontendQueryError::Closed(error)) => {
            warn!(err = %error, "Plan reconcile pane query channel closed");
            None
        }
        Err(ports::FrontendQueryError::Timeout) => None,
    }
}

pub fn apply_pane_locations(
    live_sessions: &mut HashMap<String, cc_panes_core::models::task_binding::PlanLiveSession>,
    panes: &serde_json::Value,
) {
    let Some(panes) = panes.get("panes").and_then(|value| value.as_array()) else {
        return;
    };

    for pane in panes {
        let pane_id = pane
            .get("paneId")
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let Some(tabs) = pane.get("tabs").and_then(|value| value.as_array()) else {
            continue;
        };
        for tab in tabs {
            let Some(session_id) = tab.get("sessionId").and_then(|value| value.as_str()) else {
                continue;
            };
            let entry = live_sessions
                .entry(session_id.to_string())
                .or_insert_with(|| cc_panes_core::models::task_binding::PlanLiveSession {
                    session_id: session_id.to_string(),
                    pane_id: None,
                    tab_id: None,
                });
            entry.pane_id = pane_id.clone();
            entry.tab_id = tab
                .get("id")
                .and_then(|value| value.as_str())
                .map(str::to_string);
        }
    }
}
