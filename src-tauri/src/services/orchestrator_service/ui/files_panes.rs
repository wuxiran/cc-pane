//! UI 文件与面板：open_folder / open_file / close_file / list_open_files / list_panes / message_tab
//! 工具（`ui_files_tool_router`），以及前端面板布局往返查询 `query_frontend_panes`、`apply_pane_locations`。
use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpOpenFolderParams {
    /// 要在文件浏览器中打开的目录路径
    path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpOpenFileParams {
    /// 文件完整路径
    #[serde(rename = "filePath")]
    file_path: String,
    /// 文件所属项目路径（可选，自动推断）
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpCloseFileParams {
    /// 要关闭的文件路径
    #[serde(rename = "filePath")]
    file_path: String,
}

#[tool_router(router = ui_files_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    // ============ File Tools ============

    /// 在 CC-Panes 文件浏览器中导航到指定目录，自动切换到 Files 视图模式
    #[tool]
    async fn open_folder(&self, Parameters(params): Parameters<McpOpenFolderParams>) -> String {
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
        let _ = self
            .state
            .app_handle
            .emit("orchestrator-open-folder", &event);
        serde_json::json!({ "success": true, "path": canonical }).to_string()
    }

    /// 在 CC-Panes 编辑器中打开文件标签页。projectPath 可选，不传则自动推断。
    /// 默认落在**调用方自己所在的布局**；文件已在别的布局打开时聚焦原处，不切走用户视图。
    #[tool]
    async fn open_file(
        &self,
        Parameters(params): Parameters<McpOpenFileParams>,
        extensions: Extensions,
    ) -> String {
        // 与 open_browser_tab 同：调用方身份是软依赖，解析不出就退回当前布局。
        let caller_session_id =
            resolve_caller_session_id_for(&self.state, &extensions, "open_file").ok();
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
        let _ = self.state.app_handle.emit("orchestrator-open-file", &event);
        serde_json::json!({
            "success": true,
            "filePath": canonical_file,
            "projectPath": project_path,
        })
        .to_string()
    }

    /// 关闭 CC-Panes 编辑器中匹配的文件标签页
    #[tool]
    async fn close_file(&self, Parameters(params): Parameters<McpCloseFileParams>) -> String {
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
        let _ = self
            .state
            .app_handle
            .emit("orchestrator-close-file", &event);
        serde_json::json!({
            "success": true,
            "filePath": file_path,
        })
        .to_string()
    }

    /// 查询 CC-Panes 编辑器中当前打开的所有文件标签页信息
    #[tool]
    async fn list_open_files(&self) -> String {
        debug!("mcp::list_open_files");
        let request_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();

        // 注册 pending query
        {
            let mut queries = self
                .state
                .pending_queries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            queries.insert(request_id.clone(), tx);
        }

        // 发射查询事件给前端
        let event = OrchestratorQueryEvent {
            request_id: request_id.clone(),
        };
        let _ = self
            .state
            .app_handle
            .emit("orchestrator-query-open-files", &event);

        // 等待前端响应（超时 5 秒）
        match tokio::time::timeout(std::time::Duration::from_secs(5), rx).await {
            Ok(Ok(data)) => data,
            Ok(Err(_)) => "错误: 前端响应通道已关闭".to_string(),
            Err(_) => {
                // 超时，清理 pending query
                let mut queries = self
                    .state
                    .pending_queries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                queries.remove(&request_id);
                "错误: 查询超时（5秒），前端未响应".to_string()
            }
        }
    }

    /// 列出布局与面板（layoutId / paneId / tabs[].id）。tab 带 sessionId 与 sessionState：
    /// 非当前布局里后台存活的会话报 detached，未恢复的 sessionId 为 null 并给出原因。
    #[tool]
    async fn list_panes(&self) -> String {
        debug!("mcp::list_panes");
        match tab_messaging::query_frontend(
            &self.state,
            tab_messaging::PANES_QUERY_EVENT,
            tab_messaging::PANES_QUERY_TIMEOUT,
        )
        .await
        {
            Ok(data) => data,
            Err(error) => error,
        }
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

pub(super) async fn query_frontend_panes(state: &AppState) -> Option<serde_json::Value> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    {
        let mut queries = state
            .pending_queries
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        queries.insert(request_id.clone(), tx);
    }

    let event = OrchestratorQueryEvent {
        request_id: request_id.clone(),
    };
    if let Err(error) = state.app_handle.emit("orchestrator-query-panes", &event) {
        warn!(err = %error, "Failed to emit orchestrator-query-panes for plan reconcile");
        let mut queries = state
            .pending_queries
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        queries.remove(&request_id);
        return None;
    }

    match tokio::time::timeout(std::time::Duration::from_secs(5), rx).await {
        Ok(Ok(data)) => serde_json::from_str(&data).ok(),
        Ok(Err(error)) => {
            warn!(err = %error, "Plan reconcile pane query channel closed");
            None
        }
        Err(_) => {
            let mut queries = state
                .pending_queries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            queries.remove(&request_id);
            None
        }
    }
}

pub(super) fn apply_pane_locations(
    live_sessions: &mut HashMap<String, crate::models::task_binding::PlanLiveSession>,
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
                .or_insert_with(|| crate::models::task_binding::PlanLiveSession {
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
