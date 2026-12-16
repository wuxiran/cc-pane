//! 工作空间自身的属性：别名、路径、Provider、置顶 / 隐藏 / 归档与排序。

use super::persistence::RegistryWriteGuard;
use super::WorkspaceService;

impl WorkspaceService {
    /// 更新工作空间别名
    pub fn update_workspace_alias(
        &self,
        workspace_name: &str,
        alias: Option<&str>,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;
        workspace.alias = alias.map(|s| s.to_string());
        self.write_workspace_json_locked(workspace_name, &workspace)?;
        Ok(())
    }

    /// 更新工作空间根目录路径
    pub fn update_workspace_path(
        &self,
        workspace_name: &str,
        path: Option<&str>,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;
        workspace.path = path.map(|s| s.to_string());
        self.write_workspace_json_locked(workspace_name, &workspace)?;
        Ok(())
    }

    /// 更新工作空间关联的 Provider
    pub fn update_workspace_provider(
        &self,
        workspace_name: &str,
        provider_id: Option<&str>,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;
        let provider_id = provider_id.map(|s| s.to_string());
        // 账号挂在供应商下面：换了供应商，原来绑定的账号就不再适用。
        if workspace.provider_id != provider_id {
            workspace.provider_account_id = None;
        }
        workspace.provider_id = provider_id;
        self.write_workspace_json_locked(workspace_name, &workspace)?;
        Ok(())
    }

    /// 更新工作空间绑定的供应商账号（属于当前绑定的供应商；`None` = 用默认账号）。
    pub fn update_workspace_provider_account(
        &self,
        workspace_name: &str,
        account_id: Option<&str>,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;
        let account_id = account_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        if account_id.is_some() && workspace.provider_id.is_none() {
            return Err("Workspace has no provider to bind an account to".to_string());
        }
        workspace.provider_account_id = account_id;
        self.write_workspace_json_locked(workspace_name, &workspace)?;
        Ok(())
    }

    /// 更新工作空间 pinned 状态
    pub fn update_workspace_pinned(&self, name: &str, pinned: bool) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut ws = self.get_workspace(name)?;
        ws.pinned = pinned;
        self.write_workspace_json_locked(name, &ws)?;
        Ok(())
    }

    /// 更新工作空间 hidden 状态
    pub fn update_workspace_hidden(&self, name: &str, hidden: bool) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut ws = self.get_workspace(name)?;
        ws.hidden = hidden;
        self.write_workspace_json_locked(name, &ws)?;
        Ok(())
    }

    /// 归档 / 恢复工作空间（逻辑删除）。
    ///
    /// 归档只写一个时间戳，不删 workspace.json、不动磁盘上的项目目录，随时可恢复。
    /// 这正是它敢暴露给 MCP 而硬删除不敢的原因（硬删除见 `delete_workspace`）。
    ///
    /// 注意：归档**不影响** [`Self::list_workspaces`] 的返回内容——过滤是消费方的事，
    /// 详见该函数的文档注释。
    pub fn set_workspace_archived(&self, name: &str, archived: bool) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut ws = self.get_workspace(name)?;

        // 默认工作空间不可归档：启动时会自动重建，归档只会造成"删了又回来"的困惑。
        // 复用与 delete_workspace 相同的错误码前缀，调用方可统一识别。
        if ws.is_default && archived {
            return Err(format!(
                "DEFAULT_WORKSPACE_PROTECTED: Workspace '{}' is the default workspace and cannot be archived",
                name
            ));
        }
        // Agent Chat 专用工作空间同理：它是新会话的默认 cwd，归档等于让聊天失去锚点。
        if ws.is_agent_chat && archived {
            return Err(format!(
                "AGENT_CHAT_WORKSPACE_PROTECTED: Workspace '{}' is the Agent Chat workspace and cannot be archived",
                name
            ));
        }

        ws.archived_at = archived.then(|| chrono::Utc::now().to_rfc3339());
        self.write_workspace_json_locked(name, &ws)?;
        Ok(())
    }

    /// 重排工作空间顺序
    pub fn reorder_workspaces(&self, ordered_names: Vec<String>) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        if ordered_names.is_empty() {
            return Err("Ordered names cannot be empty".to_string());
        }
        // 检查重复
        let mut seen = std::collections::HashSet::new();
        for name in &ordered_names {
            if !seen.insert(name) {
                return Err(format!("Duplicate workspace name: {}", name));
            }
        }
        // 验证所有名称都存在
        for name in &ordered_names {
            self.get_workspace(name)?;
        }
        // 更新每个 workspace 的 sort_order
        for (i, name) in ordered_names.iter().enumerate() {
            let mut ws = self.get_workspace(name)?;
            ws.sort_order = Some(i as i32);
            self.write_workspace_json_locked(name, &ws)?;
        }
        Ok(())
    }
}
