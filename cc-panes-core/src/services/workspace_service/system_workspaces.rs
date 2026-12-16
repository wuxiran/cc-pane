//! 系统供给的工作空间：默认工作空间与 Agent Chat 专用工作空间。

use super::persistence::RegistryWriteGuard;
use super::WorkspaceService;
use crate::models::Workspace;
use std::fs;

impl WorkspaceService {
    /// 确保默认工作空间存在：启动时调用，缺失则自动创建。
    ///
    /// 锚点路径固定为应用数据目录下的工作空间目录（`base_dir/default`），
    /// 即 CC-Panes 自身管理的路径，无需用户选择。
    /// 返回 `Some(ws)` 表示本次创建/补标记了默认工作空间，`None` 表示已存在。
    pub fn ensure_default_workspace(&self) -> Result<Option<Workspace>, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        const DEFAULT_NAME: &str = "default";

        let workspaces = self.list_workspaces()?;
        if workspaces.iter().any(|w| w.is_default) {
            return Ok(None);
        }

        let ws_dir = self.workspace_dir(DEFAULT_NAME);
        let json_path = self.workspace_json_path(DEFAULT_NAME);

        // 目录/配置可能已被用户手建同名占用：补标记而不是报错
        let mut workspace = if json_path.exists() {
            self.read_workspace_json(&json_path)?
        } else {
            fs::create_dir_all(&ws_dir)
                .map_err(|e| format!("Failed to create default workspace directory: {}", e))?;
            Workspace::new(DEFAULT_NAME.to_string(), None)
        };

        workspace.is_default = true;
        if workspace.path.is_none() {
            workspace.path = Some(ws_dir.to_string_lossy().to_string());
        }
        self.write_workspace_json_locked(DEFAULT_NAME, &workspace)?;
        self.init_workspace_files(&workspace)?;
        Ok(Some(self.get_workspace(DEFAULT_NAME)?))
    }

    /// 确保 Agent Chat 专用工作空间存在：启动时调用，缺失则自动创建。
    ///
    /// 与 [`Self::ensure_default_workspace`] 同构，锚点为 `base_dir/agent-chat`。
    /// 它是新 Agent Chat 会话的默认 cwd：聊天会话的 cwd 悬空，比侧栏多一个系统
    /// 工作空间的代价大得多，所以它必须真实存在且永不消失。
    /// 返回 `Some(ws)` 表示本次创建/补标记了它，`None` 表示已存在。
    pub fn ensure_agent_chat_workspace(&self) -> Result<Option<Workspace>, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        const AGENT_CHAT_NAME: &str = "agent-chat";

        let workspaces = self.list_workspaces()?;
        if workspaces.iter().any(|w| w.is_agent_chat) {
            return Ok(None);
        }

        let ws_dir = self.workspace_dir(AGENT_CHAT_NAME);
        let json_path = self.workspace_json_path(AGENT_CHAT_NAME);

        // 目录/配置可能已被用户手建同名占用：补标记而不是报错
        let mut workspace = if json_path.exists() {
            self.read_workspace_json(&json_path)?
        } else {
            fs::create_dir_all(&ws_dir)
                .map_err(|e| format!("Failed to create agent-chat workspace directory: {}", e))?;
            Workspace::new(AGENT_CHAT_NAME.to_string(), None)
        };

        workspace.is_agent_chat = true;
        if workspace.path.is_none() {
            workspace.path = Some(ws_dir.to_string_lossy().to_string());
        }
        self.write_workspace_json_locked(AGENT_CHAT_NAME, &workspace)?;
        self.init_workspace_files(&workspace)?;
        Ok(Some(self.get_workspace(AGENT_CHAT_NAME)?))
    }
}
