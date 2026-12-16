//! 工作空间内的项目：添加、移除、别名与归档。

use super::persistence::RegistryWriteGuard;
use super::WorkspaceService;
use crate::models::{SshConnectionInfo, WorkspaceProject};
use crate::utils::project_identity_key;

impl WorkspaceService {
    /// 添加项目到工作空间
    pub fn add_project(
        &self,
        workspace_name: &str,
        path: &str,
    ) -> Result<WorkspaceProject, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;

        let identity = project_identity_key(path);
        if workspace
            .projects
            .iter()
            .any(|project| project_identity_key(&project.path) == identity)
        {
            return Err(format!(
                "PROJECT_ALREADY_EXISTS: Project path '{}' already exists in workspace",
                path
            ));
        }

        let project = WorkspaceProject::new(path.to_string());
        workspace.projects.push(project.clone());
        self.write_workspace_json_locked(workspace_name, &workspace)?;

        // 同步 projects.yaml
        self.sync_projects_manifest(&workspace);

        Ok(project)
    }

    /// 添加 SSH 远程项目到工作空间
    ///
    /// 与 `add_project` 不同，SSH 项目：
    /// - path 为 `ssh://[user@]host[:port]/remote_path` 格式的显示路径
    /// - 携带 `SshConnectionInfo` 结构
    /// - 不初始化 Local History
    /// - 不同步 projects.yaml（远程路径无法本地 git 操作）
    pub fn add_ssh_project(
        &self,
        workspace_name: &str,
        ssh_info: SshConnectionInfo,
    ) -> Result<WorkspaceProject, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;

        // 构建显示路径：ssh://[user@]host[:port]/remote_path
        let user_part = match &ssh_info.user {
            Some(u) => format!("{}@", u),
            None => String::new(),
        };
        let port_part = if ssh_info.port != 22 {
            format!(":{}", ssh_info.port)
        } else {
            String::new()
        };
        let display_path = format!(
            "ssh://{}{}{}{}",
            user_part, ssh_info.host, port_part, ssh_info.remote_path
        );

        // 去重检查（基于 display_path）
        let identity = project_identity_key(&display_path);
        if workspace
            .projects
            .iter()
            .any(|project| project_identity_key(&project.path) == identity)
        {
            return Err(format!(
                "PROJECT_ALREADY_EXISTS: SSH project '{}' already exists in workspace",
                display_path
            ));
        }

        // 创建 WorkspaceProject，path 为 display_path，ssh 字段填充连接信息
        let project = WorkspaceProject {
            id: uuid::Uuid::new_v4().to_string(),
            path: display_path,
            alias: None,
            launch_profile_id: None,
            wsl_remote_path: None,
            ssh: Some(ssh_info),
            archived_at: None,
        };

        workspace.projects.push(project.clone());
        self.write_workspace_json_locked(workspace_name, &workspace)?;

        // 注意：不初始化 Local History，不同步 projects.yaml

        Ok(project)
    }

    /// 从工作空间移除项目
    pub fn remove_project(&self, workspace_name: &str, project_id: &str) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;

        let original_len = workspace.projects.len();
        workspace.projects.retain(|p| p.id != project_id);

        if workspace.projects.len() == original_len {
            return Err(format!("Project '{}' does not exist", project_id));
        }

        self.write_workspace_json_locked(workspace_name, &workspace)?;

        // 同步 projects.yaml
        self.sync_projects_manifest(&workspace);

        Ok(())
    }

    /// 更新项目别名
    pub fn update_project_alias(
        &self,
        workspace_name: &str,
        project_id: &str,
        alias: Option<&str>,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;

        let project = workspace
            .projects
            .iter_mut()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("Project '{}' does not exist", project_id))?;

        project.alias = alias.map(|s| s.to_string());
        self.write_workspace_json_locked(workspace_name, &workspace)?;

        Ok(())
    }

    /// 归档 / 恢复工作空间内的单个项目（逻辑删除）。
    ///
    /// 与 `remove_project` 的区别：后者把条目从数组里抹掉不可撤回，本方法只打时间戳。
    pub fn set_project_archived(
        &self,
        workspace_name: &str,
        project_id: &str,
        archived: bool,
    ) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(workspace_name)?;

        let project = workspace
            .projects
            .iter_mut()
            .find(|p| p.id == project_id)
            .ok_or_else(|| format!("Project '{}' does not exist", project_id))?;

        project.archived_at = archived.then(|| chrono::Utc::now().to_rfc3339());

        self.write_workspace_json_locked(workspace_name, &workspace)?;

        // 与 remove_project 同口径：项目集合变动后同步项目清单
        self.sync_projects_manifest(&workspace);

        Ok(())
    }
}
