//! 记忆 / 待办 / Skill 的 MCP 工具（`memory_todo_skill_tool_router`），以及 memory scope 解析与
//! Todo 的 Spec 同步后置钩子。
use super::*;

pub(super) fn parse_memory_scope(
    scope: Option<&str>,
) -> std::result::Result<Option<MemoryScope>, String> {
    scope
        .map(|value| {
            MemoryScope::parse(value).ok_or_else(|| {
                format!(
                    "Unknown memory scope '{}'; expected global, workspace, project, or session",
                    value
                )
            })
        })
        .transpose()
}

impl McpToolHandler {
    /// Spec 后置钩子：如果 Todo 是 spec 类型，自动同步 Tasks 段到 Spec 文件
    fn try_sync_spec_for_todo(&self, todo: &crate::models::todo::TodoItem) {
        if todo.todo_type != "spec" {
            return;
        }
        // 从 description 解析 spec_id（格式："Spec: {spec_id}"）
        let spec_id = match todo.description.as_deref() {
            Some(desc) if desc.starts_with("Spec: ") => desc[6..].trim(),
            _ => return,
        };
        if spec_id.is_empty() {
            return;
        }
        let project_path = match &todo.scope_ref {
            Some(p) => p.clone(),
            None => return,
        };
        if let Err(e) = self.state.spec_service.sync_tasks(&project_path, spec_id) {
            warn!("[mcp] spec sync_tasks post-hook failed: {}", e);
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpQueryTodosParams {
    /// 按状态筛选：todo, in_progress, done
    status: Option<String>,
    /// 按优先级筛选：high, medium, low
    priority: Option<String>,
    /// 按范围筛选：global, workspace, project
    scope: Option<String>,
    /// 范围引用（如工作空间名称或项目路径）
    #[serde(rename = "scopeRef")]
    scope_ref: Option<String>,
    /// 搜索关键词
    search: Option<String>,
    /// 按标签精确筛选（tags 数组含该标签即命中）
    tag: Option<String>,
    /// 按任务类型精确筛选。AI 创建的派工工作项约定为 "ai-work-item"
    #[serde(rename = "todoType")]
    todo_type: Option<String>,
    /// 排除指定任务类型。如 excludeTodoType="ai-work-item" 可过滤掉 AI 工作项、只看用户任务（type 为空的任务不受影响）
    #[serde(rename = "excludeTodoType")]
    exclude_todo_type: Option<String>,
    /// 返回数量上限
    limit: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpCreateTodoParams {
    /// 任务标题
    title: String,
    /// 任务描述
    description: Option<String>,
    /// 优先级：high, medium, low
    priority: Option<String>,
    /// 范围：global, workspace, project
    scope: Option<String>,
    /// 范围引用（如工作空间名称或项目路径）
    #[serde(rename = "scopeRef")]
    scope_ref: Option<String>,
    /// 标签列表
    tags: Option<Vec<String>>,
    /// 任务类型。AI 代替用户创建的派工工作项必须传 "ai-work-item"，以便 UI 与查询区分人/AI 任务
    #[serde(rename = "todoType")]
    todo_type: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpUpdateTodoParams {
    /// Todo ID
    id: String,
    /// 新标题
    title: Option<String>,
    /// 新状态：todo, in_progress, done
    status: Option<String>,
    /// 新优先级：high, medium, low
    priority: Option<String>,
    /// 新描述
    description: Option<String>,
    /// 新标签列表（整体替换）
    tags: Option<Vec<String>>,
    /// 新任务类型（如 "ai-work-item"）
    #[serde(rename = "todoType")]
    todo_type: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpMemorySearchParams {
    /// 搜索关键词。兼容 query/search 两个字段。
    #[serde(alias = "search")]
    query: Option<String>,
    /// 作用域：global, workspace, project, session
    scope: Option<String>,
    /// 类别：decision, lesson, preference, pattern, fact, plan 或自定义字符串
    category: Option<String>,
    /// 最低重要度：1-5
    #[serde(rename = "minImportance", alias = "min_importance")]
    min_importance: Option<u8>,
    /// 工作空间名称
    #[serde(rename = "workspaceName", alias = "workspace_name")]
    workspace_name: Option<String>,
    /// 项目路径
    #[serde(rename = "projectPath", alias = "project_path")]
    project_path: Option<String>,
    /// 会话 ID
    #[serde(rename = "sessionId", alias = "session_id")]
    session_id: Option<String>,
    /// 标签过滤
    tags: Option<Vec<String>>,
    /// 排序：relevance, created_at, updated_at, importance
    #[serde(rename = "sortBy", alias = "sort_by")]
    sort_by: Option<String>,
    /// 返回数量上限
    limit: Option<u32>,
    /// 分页偏移
    offset: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpMemoryAddParams {
    /// 短标题（最多 200 字符）
    title: String,
    /// 记忆正文
    content: String,
    /// 作用域：global, workspace, project, session；默认 project
    scope: Option<String>,
    /// 类别：decision, lesson, preference, pattern, fact, plan 或自定义字符串；默认 fact
    category: Option<String>,
    /// 重要度：1-5；importance >= 4 才会作为核心记忆优先召回
    importance: Option<u8>,
    /// 工作空间名称；workspace/project 作用域建议填写
    #[serde(rename = "workspaceName", alias = "workspace_name")]
    workspace_name: Option<String>,
    /// 项目路径；project 作用域必填
    #[serde(rename = "projectPath", alias = "project_path")]
    project_path: Option<String>,
    /// 会话 ID；session 作用域必填
    #[serde(rename = "sessionId", alias = "session_id")]
    session_id: Option<String>,
    /// 标签
    tags: Option<Vec<String>>,
    /// 来源；默认 mcp
    source: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpMemoryUpdateParams {
    /// Memory ID
    id: String,
    /// 新标题
    title: Option<String>,
    /// 新正文
    content: Option<String>,
    /// 新类别
    category: Option<String>,
    /// 新重要度：1-5
    importance: Option<u8>,
    /// 新标签列表
    tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpMemoryIdParams {
    /// Memory ID
    id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpMemoryStatsParams {
    /// 工作空间名称
    #[serde(rename = "workspaceName", alias = "workspace_name")]
    workspace_name: Option<String>,
    /// 项目路径
    #[serde(rename = "projectPath", alias = "project_path")]
    project_path: Option<String>,
}

impl McpMemorySearchParams {
    fn into_query(self) -> std::result::Result<MemoryQuery, String> {
        Ok(MemoryQuery {
            search: self.query.filter(|value| !value.trim().is_empty()),
            scope: parse_memory_scope(self.scope.as_deref())?,
            category: self.category.as_deref().map(MemoryCategory::parse),
            min_importance: self.min_importance,
            workspace_name: self.workspace_name,
            project_path: self.project_path,
            session_id: self.session_id,
            tags: self.tags,
            from_date: None,
            to_date: None,
            sort_by: self.sort_by,
            limit: self.limit,
            offset: self.offset,
        })
    }
}

impl McpMemoryAddParams {
    fn into_request(self) -> std::result::Result<StoreMemoryRequest, String> {
        Ok(StoreMemoryRequest {
            title: self.title,
            content: self.content,
            scope: parse_memory_scope(self.scope.as_deref())?,
            category: self.category.as_deref().map(MemoryCategory::parse),
            importance: self.importance,
            workspace_name: self.workspace_name,
            project_path: self.project_path,
            session_id: self.session_id,
            tags: self.tags,
            source: Some(self.source.unwrap_or_else(|| "mcp".to_string())),
        })
    }
}

impl McpMemoryUpdateParams {
    fn into_request(self) -> UpdateMemoryRequest {
        UpdateMemoryRequest {
            title: self.title,
            content: self.content,
            category: self.category.as_deref().map(MemoryCategory::parse),
            importance: self.importance,
            tags: self.tags,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpListSkillsParams {
    /// 项目路径
    #[serde(rename = "projectPath")]
    project_path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpListExternalSkillsParams {
    /// 外部 Skill 来源：claude / codex / plugin；不传则返回全部
    source: Option<String>,
}

#[tool_router(router = memory_todo_skill_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 搜索记忆，可按 scope / project / workspace / importance 过滤。
    #[tool]
    async fn memory_search(&self, Parameters(params): Parameters<McpMemorySearchParams>) -> String {
        debug!("mcp::memory_search");
        let query = match params.into_query() {
            Ok(query) => query,
            Err(error) => return format!("错误: {}", error),
        };
        match self.state.memory_service.search(query) {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: 搜索 Memory 失败: {}", error),
        }
    }

    /// 写一条记忆（偏好 / 决策 / 经验 / 事实 / 计划）。
    #[tool]
    async fn memory_add(&self, Parameters(params): Parameters<McpMemoryAddParams>) -> String {
        info!(title = %params.title, "mcp::memory_add");
        let request = match params.into_request() {
            Ok(request) => request,
            Err(error) => return format!("错误: {}", error),
        };
        match self.state.memory_service.store(request) {
            Ok(memory) => serde_json::to_string(&memory)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: 写入 Memory 失败: {}", error),
        }
    }

    /// 读取一条 CC-Panes Memory。
    #[tool]
    async fn memory_get(&self, Parameters(params): Parameters<McpMemoryIdParams>) -> String {
        debug!(id = %params.id, "mcp::memory_get");
        match self.state.memory_service.get(&params.id) {
            Ok(memory) => serde_json::to_string(&memory)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: 读取 Memory 失败: {}", error),
        }
    }

    /// 更新一条 CC-Panes Memory。
    #[tool]
    async fn memory_update(&self, Parameters(params): Parameters<McpMemoryUpdateParams>) -> String {
        info!(id = %params.id, "mcp::memory_update");
        let id = params.id.clone();
        let request = params.into_request();
        match self.state.memory_service.update(&id, request) {
            Ok(updated) => serde_json::json!({ "id": id, "updated": updated }).to_string(),
            Err(error) => format!("错误: 更新 Memory 失败: {}", error),
        }
    }

    /// 删除一条 CC-Panes Memory（软删除）。
    #[tool]
    async fn memory_delete(&self, Parameters(params): Parameters<McpMemoryIdParams>) -> String {
        info!(id = %params.id, "mcp::memory_delete");
        match self.state.memory_service.delete(&params.id) {
            Ok(deleted) => serde_json::json!({ "id": params.id, "deleted": deleted }).to_string(),
            Err(error) => format!("错误: 删除 Memory 失败: {}", error),
        }
    }

    /// 获取 CC-Panes Memory 统计。
    #[tool]
    async fn memory_stats(&self, Parameters(params): Parameters<McpMemoryStatsParams>) -> String {
        debug!("mcp::memory_stats");
        match self.state.memory_service.stats(
            params.workspace_name.as_deref(),
            params.project_path.as_deref(),
        ) {
            Ok(stats) => serde_json::to_string(&stats)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: 获取 Memory 统计失败: {}", error),
        }
    }

    // ============ Todo Tools ============

    /// 查询待办，可按状态 / 优先级 / 范围 / 标签 / 类型筛选。
    #[tool]
    async fn query_todos(&self, Parameters(params): Parameters<McpQueryTodosParams>) -> String {
        debug!("mcp::query_todos");
        let query = TodoQuery {
            status: params.status.and_then(|s| s.parse::<TodoStatus>().ok()),
            priority: params.priority.and_then(|s| s.parse::<TodoPriority>().ok()),
            scope: params.scope.and_then(|s| s.parse::<TodoScope>().ok()),
            scope_ref: params.scope_ref,
            search: params.search,
            tag: params.tag,
            todo_type: params.todo_type,
            exclude_todo_type: params.exclude_todo_type,
            limit: params.limit,
            ..Default::default()
        };
        match self.state.todo_service.query_todos(query) {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 创建待办；AI 派工项传 todoType="ai-work-item"。
    #[tool]
    async fn create_todo(&self, Parameters(params): Parameters<McpCreateTodoParams>) -> String {
        info!(title = %params.title, "mcp::create_todo");
        let req = CreateTodoRequest {
            title: params.title,
            description: params.description,
            priority: params.priority.and_then(|s| s.parse::<TodoPriority>().ok()),
            scope: params.scope.and_then(|s| s.parse::<TodoScope>().ok()),
            scope_ref: params.scope_ref,
            tags: params.tags,
            todo_type: params.todo_type,
            ..Default::default()
        };
        match self.state.todo_service.create_todo(req) {
            Ok(todo) => {
                serde_json::to_string(&todo).unwrap_or_else(|e| format!("错误: 序列化失败: {}", e))
            }
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 更新待办任务的标题、状态、优先级、描述、标签或任务类型
    #[tool]
    async fn update_todo(&self, Parameters(params): Parameters<McpUpdateTodoParams>) -> String {
        info!(id = %params.id, "mcp::update_todo");
        let req = UpdateTodoRequest {
            title: params.title,
            status: params.status.and_then(|s| s.parse::<TodoStatus>().ok()),
            priority: params.priority.and_then(|s| s.parse::<TodoPriority>().ok()),
            description: params.description,
            tags: params.tags,
            todo_type: params.todo_type,
            ..Default::default()
        };
        match self.state.todo_service.update_todo(&params.id, req) {
            Ok(todo) => {
                // Spec 后置钩子：如果该 Todo 是 spec 类型，自动同步到 Spec 文件
                self.try_sync_spec_for_todo(&todo);
                serde_json::to_string(&todo).unwrap_or_else(|e| format!("错误: 序列化失败: {}", e))
            }
            Err(e) => format!("错误: {}", e),
        }
    }

    // ============ Skill Tools ============

    /// 列出项目的可用 Skill（命令模板），返回名称和预览
    #[tool]
    async fn list_skills(&self, Parameters(params): Parameters<McpListSkillsParams>) -> String {
        debug!(project = %params.project_path, "mcp::list_skills");
        match self.state.skill_service.list_skills(&params.project_path) {
            Ok(skills) => serde_json::json!({ "skills": skills }).to_string(),
            Err(e) => format!("错误: {}", e),
        }
    }

    /// 列出全局外部 Skill（Claude/Codex/plugin），不读取项目 .claude/commands
    #[tool]
    async fn list_external_skills(
        &self,
        Parameters(params): Parameters<McpListExternalSkillsParams>,
    ) -> String {
        let source = params
            .source
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        let result = match source.as_deref() {
            None => self.state.external_skill_registry.list(),
            Some("claude" | "codex" | "plugin") => self
                .state
                .external_skill_registry
                .list_by_source_filter(source.as_deref().unwrap()),
            Some(other) => {
                return format!(
                    "错误: unsupported source '{}'; expected claude, codex, or plugin",
                    other
                );
            }
        };
        match result {
            Ok(skills) => {
                let total = skills.len();
                serde_json::json!({ "skills": skills, "total": total }).to_string()
            }
            Err(e) => format!("错误: {}", e),
        }
    }
}
