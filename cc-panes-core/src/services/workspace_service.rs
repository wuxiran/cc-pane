use super::workspace_projects_manifest as projects_manifest;
use crate::constants::events as EV;
use crate::events::EventEmitter;
use crate::models::{
    ProjectMigrationPlan, ProjectMigrationRequest, ProjectMigrationResult,
    ProjectMigrationRollbackResult, ScannedRepo, ScannedWorktree, SshConnectionInfo, Workspace,
    WorkspaceMigrationItem, WorkspaceMigrationPlan, WorkspaceMigrationRequest,
    WorkspaceMigrationResult, WorkspaceMigrationRollbackResult, WorkspaceMigrationStatus,
    WorkspaceMigrationTargetKind, WorkspaceProject, WorkspaceWslConfig,
};
use crate::utils::{
    output_with_timeout, project_identity_key, repair_persisted_project_path, GIT_LOCAL_TIMEOUT,
};
use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{error, info, warn};

mod migration_paths;
mod persistence;
use persistence::RegistryWriteGuard;

const MIGRATION_EXCLUDED_NAMES: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    ".next",
    "dist",
    "build",
    ".turbo",
    ".cache",
    "__pycache__",
];

const MIGRATION_PROJECT_LIST_RELATIVE_PATHS: &[&str] =
    &[".ccpanes/projects.yaml", ".ccpanes/projects.csv"];
const LEGACY_PROJECTS_CSV_MARKER: &str = "`.ccpanes/projects.csv`";
const PROJECTS_MANIFEST_MARKER: &str = "`.ccpanes/projects.yaml`";

#[derive(Debug, Default, Clone, Copy)]
struct CopyStats {
    files: u64,
    bytes: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceProjectIdentityMigrationReport {
    pub workspaces_updated: usize,
    pub projects_updated: usize,
    pub duplicates_removed: usize,
    pub backups_created: usize,
    pub projects_manifest_regenerated: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceMigrationSnapshot {
    workspace: Workspace,
    plan: WorkspaceMigrationPlan,
    created_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectMigrationSnapshot {
    workspace: Workspace,
    plan: ProjectMigrationPlan,
    created_at: String,
}

pub struct WorkspaceService {
    base_dir: PathBuf,
    /// 保存 watcher 引用，防止被 drop
    _watcher: Mutex<Option<RecommendedWatcher>>,
    /// debounce 线程停止标志
    watcher_stop: Arc<AtomicBool>,
}

impl WorkspaceService {
    pub fn new(base_dir: PathBuf) -> Self {
        // 确保目录存在
        if !base_dir.exists() {
            if let Err(e) = fs::create_dir_all(&base_dir) {
                warn!(
                    "Failed to create workspaces directory {}: {}",
                    base_dir.display(),
                    e
                );
            }
        }

        Self {
            base_dir,
            _watcher: Mutex::new(None),
            watcher_stop: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Deduplicate every persisted workspace project list and repair unusable cross-host paths.
    ///
    /// Each changed `workspace.json` is backed up once as `workspace.json.bak` before writing.
    /// The project manifest is regenerated when the configured workspace root is accessible on this host.
    pub fn migrate_project_identities(
        &self,
    ) -> Result<WorkspaceProjectIdentityMigrationReport, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut report = WorkspaceProjectIdentityMigrationReport::default();
        if !self.base_dir.exists() {
            return Ok(report);
        }

        let mut workspace_files = fs::read_dir(&self.base_dir)
            .map_err(|e| format!("Failed to read workspaces directory: {e}"))?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("workspace.json"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>();
        workspace_files.sort();

        for json_path in workspace_files {
            let original = fs::read(&json_path).map_err(|e| {
                format!(
                    "Failed to read workspace identity migration source '{}': {e}",
                    json_path.display()
                )
            })?;
            let mut workspace: Workspace = serde_json::from_slice(&original).map_err(|e| {
                format!(
                    "Failed to parse workspace identity migration source '{}': {e}",
                    json_path.display()
                )
            })?;
            let (projects_updated, duplicates_removed) =
                deduplicate_workspace_projects(&mut workspace.projects);
            if projects_updated == 0 && duplicates_removed == 0 {
                continue;
            }

            let backup_path = json_path.with_extension("json.bak");
            if !backup_path.exists() {
                fs::write(&backup_path, &original).map_err(|e| {
                    format!(
                        "Failed to back up workspace identity migration source '{}': {e}",
                        json_path.display()
                    )
                })?;
                report.backups_created += 1;
            }

            if let Some(root) = workspace
                .path
                .as_deref()
                .map(Path::new)
                .filter(|p| p.is_dir())
            {
                self.write_projects_manifest_for_root(root, &workspace)?;
                report.projects_manifest_regenerated += 1;
            }

            let content = serde_json::to_string_pretty(&workspace)
                .map_err(|e| format!("Failed to serialize migrated workspace: {e}"))?;
            crate::utils::atomic_file::write_atomic(&json_path, content).map_err(|e| {
                format!(
                    "Failed to write migrated workspace '{}': {e}",
                    json_path.display()
                )
            })?;
            report.workspaces_updated += 1;
            report.projects_updated += projects_updated;
            report.duplicates_removed += duplicates_removed;
        }

        Ok(report)
    }

    /// 启动文件系统监控，检测 workspace.json 变化后通知前端刷新
    ///
    /// 使用 dirty flag + debounce 线程模式：notify 回调仅设标记，
    /// 独立线程每 500ms 检查标记并 emit，避免在 notify 内部线程直接调用 IPC。
    pub fn start_watcher(&self, emitter: Arc<dyn EventEmitter>) {
        let dirty = Arc::new(AtomicBool::new(false));
        let dirty_clone = dirty.clone();

        // Watcher 回调：仅设标记，不直接 emit
        let watcher = RecommendedWatcher::new(
            move |res: Result<notify::Event, notify::Error>| {
                if let Ok(event) = res {
                    if event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == Some(std::ffi::OsStr::new("workspace.json")))
                    {
                        dirty_clone.store(true, Ordering::Relaxed);
                    }
                }
            },
            Config::default(),
        );

        match watcher {
            Ok(mut w) => {
                if let Err(e) = w.watch(&self.base_dir, RecursiveMode::Recursive) {
                    error!(
                        "[workspace-watcher] Failed to watch {}: {}",
                        self.base_dir.display(),
                        e
                    );
                    return;
                }
                info!("[workspace-watcher] Watching {}", self.base_dir.display());
                let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(w);
            }
            Err(e) => {
                error!("[workspace-watcher] Failed to create watcher: {}", e);
                return;
            }
        }

        // Debounce 线程：每 500ms 检查标记，在此线程中 emit
        let dirty_poll = dirty.clone();
        let stop_flag = self.watcher_stop.clone();
        stop_flag.store(false, Ordering::Relaxed); // 重置，支持 restart
        if let Err(error) = std::thread::Builder::new()
            .name("ccpanes-workspace-watcher".to_string())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(500));
                    if dirty_poll.swap(false, Ordering::Relaxed) {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _ = emitter.emit(EV::WORKSPACES_CHANGED, serde_json::Value::Null);
                        }));
                    }
                }
                info!("[workspace-watcher] Debounce thread stopped");
            })
        {
            self.watcher_stop.store(true, Ordering::Relaxed);
            let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
            guard.take();
            warn!("[workspace-watcher] Failed to start debounce thread; watcher disabled: {error}");
        }
    }

    /// 停止文件系统监控
    pub fn stop_watcher(&self) {
        self.watcher_stop.store(true, Ordering::Relaxed);
        let mut guard = self._watcher.lock().unwrap_or_else(|e| e.into_inner());
        if guard.take().is_some() {
            info!("[workspace-watcher] Stopped");
        }
    }

    /// 获取 workspace 目录路径
    pub fn workspace_dir(&self, name: &str) -> PathBuf {
        self.base_dir.join(name)
    }

    /// 获取 workspace.json 路径
    fn workspace_json_path(&self, name: &str) -> PathBuf {
        self.workspace_dir(name).join("workspace.json")
    }

    /// 列出所有工作空间。
    ///
    /// **不变式：必须返回全量，包含已归档（`archived_at.is_some()`）的条目。**
    /// 归档的可见性过滤属于展示层，只能落在消费点（MCP 工具、前端 store）。
    ///
    /// 原因是本函数有四处调用方在做**引用检查**，看不到已归档项就会误判：
    /// - `orchestrator_service::delete_launch_profile_impl` 与
    ///   `launch_profile_commands` 的绑定检查——漏了会把仍被归档工作空间绑着的
    ///   launch profile 删掉；
    /// - [`Self::ensure_default_workspace`]——漏了会重复创建默认工作空间；
    /// - `workspace_commands` 的 `force_stop_project` 路径引用检查。
    ///
    /// 见 `list_workspaces_still_returns_archived_workspaces` 回归测试。
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, String> {
        let mut workspaces = Vec::new();

        if !self.base_dir.exists() {
            return Ok(workspaces);
        }

        let entries = fs::read_dir(&self.base_dir)
            .map_err(|e| format!("Failed to read workspaces directory: {}", e))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
            let path = entry.path();

            if path.is_dir() {
                let json_path = path.join("workspace.json");
                if json_path.exists() {
                    match self.read_workspace_json(&json_path) {
                        Ok(ws) => workspaces.push(ws),
                        Err(e) => warn!("Failed to read workspace.json: {}", e),
                    }
                }
            }
        }

        let mut group_min_orders = HashMap::<String, i32>::new();
        for workspace in &workspaces {
            let Some(group) = workspace
                .group
                .as_deref()
                .map(str::trim)
                .filter(|group| !group.is_empty())
            else {
                continue;
            };
            let order = workspace.sort_order.unwrap_or(i32::MAX);
            group_min_orders
                .entry(group.to_string())
                .and_modify(|minimum| *minimum = (*minimum).min(order))
                .or_insert(order);
        }

        // 排序：默认工作空间恒第一 → 分组（未分组殿后）→ pinned → sort_order → 创建时间
        workspaces.sort_by(|a, b| {
            let a_group = a
                .group
                .as_deref()
                .map(str::trim)
                .filter(|group| !group.is_empty());
            let b_group = b
                .group
                .as_deref()
                .map(str::trim)
                .filter(|group| !group.is_empty());

            // 默认工作空间置顶
            b.is_default
                .cmp(&a.is_default)
                // Agent Chat 专用工作空间紧随其后：同为系统供给，恒可见、位置稳定
                .then_with(|| b.is_agent_chat.cmp(&a.is_agent_chat))
                // 有分组在前；组间按组内成员最小 sort_order 排序
                .then_with(|| match (a_group, b_group) {
                    (Some(a_group), Some(b_group)) => group_min_orders[a_group]
                        .cmp(&group_min_orders[b_group])
                        .then_with(|| a_group.cmp(b_group)),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                // pinned 在前
                .then_with(|| b.pinned.cmp(&a.pinned))
                // sort_order 升序（None 排在最后）
                .then_with(|| match (a.sort_order, b.sort_order) {
                    (Some(sa), Some(sb)) => sa.cmp(&sb),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                // 最后按创建时间
                .then_with(|| a.created_at.cmp(&b.created_at))
        });
        Ok(workspaces)
    }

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

    /// 创建新工作空间
    pub fn create_workspace(&self, name: &str, path: Option<&str>) -> Result<Workspace, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let ws_dir = self.workspace_dir(name);

        if ws_dir.exists() {
            return Err(format!("Workspace '{}' already exists", name));
        }

        // 创建目录（数据目录里的工作空间文件夹不再嵌 `.ccpanes/`：那是仓库层的概念，docs/98）
        fs::create_dir_all(&ws_dir)
            .map_err(|e| format!("Failed to create workspace directory: {}", e))?;

        // 创建 workspace.json
        let workspace = Workspace::new(name.to_string(), path.map(|s| s.to_string()));
        self.write_workspace_json_locked(name, &workspace)?;

        // 若指定了 path，在工作空间路径下生成引导文件
        if path.is_some() {
            self.init_workspace_files(&workspace)?;
        }

        self.get_workspace(name)
    }

    /// 获取工作空间
    pub fn get_workspace(&self, name: &str) -> Result<Workspace, String> {
        let json_path = self.workspace_json_path(name);

        if !json_path.exists() {
            return Err(format!("Workspace '{}' does not exist", name));
        }

        self.read_workspace_json(&json_path)
    }

    /// 重命名工作空间
    pub fn rename_workspace(&self, old_name: &str, new_name: &str) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let old_dir = self.workspace_dir(old_name);
        let new_dir = self.workspace_dir(new_name);

        if !old_dir.exists() {
            return Err(format!("Workspace '{}' does not exist", old_name));
        }

        if new_dir.exists() {
            return Err(format!(
                "WORKSPACE_NAME_DUPLICATE: Workspace '{}' already exists",
                new_name
            ));
        }

        // 重命名目录
        fs::rename(&old_dir, &new_dir).map_err(|e| format!("Failed to rename directory: {}", e))?;

        // 更新 workspace.json 中的 name
        let mut workspace = self.get_workspace(new_name)?;
        workspace.name = new_name.to_string();
        self.write_workspace_json_locked(new_name, &workspace)?;

        Ok(())
    }

    /// 删除工作空间
    pub fn delete_workspace(&self, name: &str) -> Result<(), String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let ws_dir = self.workspace_dir(name);

        if !ws_dir.exists() {
            return Err(format!("Workspace '{}' does not exist", name));
        }

        // 系统供给的工作空间不可删除（启动时会自动重建，删除只会造成困惑）
        let (is_default, is_agent_chat) = self
            .get_workspace(name)
            .map(|ws| (ws.is_default, ws.is_agent_chat))
            .unwrap_or((false, false));
        if is_default {
            return Err(format!(
                "DEFAULT_WORKSPACE_PROTECTED: Workspace '{}' is the default workspace and cannot be deleted",
                name
            ));
        }
        if is_agent_chat {
            return Err(format!(
                "AGENT_CHAT_WORKSPACE_PROTECTED: Workspace '{}' is the Agent Chat workspace and cannot be deleted",
                name
            ));
        }

        fs::remove_dir_all(&ws_dir).map_err(|e| format!("Failed to delete workspace: {}", e))?;

        Ok(())
    }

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

    /// 预览工作空间迁移计划
    pub fn preview_workspace_migration(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<WorkspaceMigrationPlan, String> {
        self.build_migration_plan(request).map(|(_, plan)| plan)
    }

    /// 执行工作空间迁移
    pub fn execute_workspace_migration(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<WorkspaceMigrationResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let (workspace, plan) = self.build_migration_plan(request)?;
        let source_root = PathBuf::from(&plan.source_root);
        let target_root = self.resolve_physical_target_root(&plan)?;
        let snapshot_id = uuid::Uuid::new_v4().to_string();
        self.write_migration_snapshot(&workspace, &plan, &snapshot_id)?;

        self.ensure_directory_exists(&target_root)?;
        let mut stats = self.copy_workspace_shell(&workspace, &source_root, &target_root)?;

        for item in &plan.items {
            let destination = self.resolve_item_target_path(&plan, item)?;
            self.ensure_directory_exists(&destination)?;
            let item_stats =
                self.copy_directory_recursive(Path::new(&item.source_path), &destination)?;
            stats.files += item_stats.files;
            stats.bytes += item_stats.bytes;
        }

        let target_workspace = self.build_target_workspace_view(&workspace, &plan);
        self.ensure_workspace_files_at_path(&target_workspace, &target_root)?;
        self.verify_workspace_metadata(&source_root, &target_root)?;
        for item in &plan.items {
            self.verify_directory_copy(
                Path::new(&item.source_path),
                &self.resolve_item_target_path(&plan, item)?,
            )?;
        }

        let updated_workspace = self.build_workspace_after_migration(&workspace, &plan);
        let result_warnings = plan.warnings.clone();

        self.write_workspace_json_locked(&workspace.name, &updated_workspace)?;
        self.sync_projects_manifest(&updated_workspace);
        let updated_workspace = self.get_workspace(&workspace.name)?;

        Ok(WorkspaceMigrationResult {
            status: WorkspaceMigrationStatus::Succeeded,
            snapshot_id,
            workspace: updated_workspace,
            plan,
            copied_files: stats.files,
            copied_bytes: stats.bytes,
            warnings: result_warnings,
        })
    }

    /// 回滚工作空间迁移，仅恢复 workspace.json 与工作空间元数据文件
    pub fn rollback_workspace_migration(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<WorkspaceMigrationRollbackResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let snapshot = self.read_migration_snapshot(workspace_name, snapshot_id)?;
        self.write_workspace_json_locked(workspace_name, &snapshot.workspace)?;
        self.sync_projects_manifest(&snapshot.workspace);
        Ok(WorkspaceMigrationRollbackResult {
            snapshot_id: snapshot_id.to_string(),
            workspace: self.get_workspace(workspace_name)?,
        })
    }

    // ============ 私有方法 ============

    pub fn preview_project_migration(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<ProjectMigrationPlan, String> {
        self.build_project_migration_plan(request)
            .map(|(_, plan)| plan)
    }

    pub fn execute_project_migration(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<ProjectMigrationResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let (workspace, plan) = self.build_project_migration_plan(request)?;
        let source_root = PathBuf::from(&plan.source_path);
        let target_root = self.resolve_target_root_path(
            plan.target_kind,
            &plan.target_root,
            plan.target_distro.as_deref(),
        )?;
        let snapshot_id = uuid::Uuid::new_v4().to_string();
        self.write_project_migration_snapshot(&workspace, &plan, &snapshot_id)?;

        self.ensure_directory_exists(&target_root)?;
        let stats = self.copy_directory_recursive(&source_root, &target_root)?;
        self.verify_directory_copy(&source_root, &target_root)?;

        let updated_workspace =
            self.build_workspace_after_project_migration(&workspace, &plan, &target_root);
        self.write_workspace_json_locked(&workspace.name, &updated_workspace)?;
        self.sync_projects_manifest(&updated_workspace);
        let updated_workspace = self.get_workspace(&workspace.name)?;

        Ok(ProjectMigrationResult {
            status: WorkspaceMigrationStatus::Succeeded,
            snapshot_id,
            workspace: updated_workspace,
            plan: plan.clone(),
            copied_files: stats.files,
            copied_bytes: stats.bytes,
            warnings: plan.warnings.clone(),
        })
    }

    pub fn rollback_project_migration(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<ProjectMigrationRollbackResult, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let snapshot = self.read_project_migration_snapshot(workspace_name, snapshot_id)?;
        self.write_workspace_json_locked(workspace_name, &snapshot.workspace)?;
        self.sync_projects_manifest(&snapshot.workspace);
        Ok(ProjectMigrationRollbackResult {
            snapshot_id: snapshot_id.to_string(),
            workspace: self.get_workspace(workspace_name)?,
        })
    }

    fn build_migration_plan(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<(Workspace, WorkspaceMigrationPlan), String> {
        let workspace = self.get_workspace(&request.workspace_name)?;
        let source_root = workspace.path.clone().ok_or_else(|| {
            format!(
                "Workspace '{}' requires a local path before migration",
                workspace.name
            )
        })?;
        let source_root_path = PathBuf::from(&source_root);
        if !source_root_path.is_dir() {
            return Err(format!(
                "Workspace root does not exist or is not a directory: {}",
                source_root
            ));
        }

        let target_root = request.target_root.trim();
        if target_root.is_empty() {
            return Err("Migration target root cannot be empty".to_string());
        }

        if matches!(request.target_kind, WorkspaceMigrationTargetKind::Ssh) {
            return Err("SSH migration is not supported yet".to_string());
        }

        let resolved_target_root = match request.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                PathBuf::from(target_root).to_string_lossy().to_string()
            }
            WorkspaceMigrationTargetKind::Wsl => Self::normalize_wsl_root(target_root)?,
            WorkspaceMigrationTargetKind::Ssh => unreachable!(),
        };

        let resolved_target_distro = self.resolve_target_distro(request)?;
        let physical_target_root = self.resolve_target_root_path(
            request.target_kind,
            &resolved_target_root,
            resolved_target_distro.as_deref(),
        )?;
        self.ensure_migration_target_available(
            &source_root_path,
            request.target_kind,
            &physical_target_root,
        )?;

        let external_names = Self::build_external_name_map(&workspace.projects, &source_root);
        let mut warnings = Vec::new();
        let mut items = Vec::new();

        for project in &workspace.projects {
            if project.ssh.is_some() {
                warnings.push(format!(
                    "Skipped SSH project '{}' during migration preview",
                    project.alias.as_deref().unwrap_or(&project.path)
                ));
                continue;
            }

            let source_path = PathBuf::from(&project.path);
            if !source_path.is_dir() {
                return Err(format!(
                    "Project path does not exist or is not a directory: {}",
                    project.path
                ));
            }

            let relative_path = Self::relative_path_from_workspace(&project.path, &source_root);
            let (logical_relative_path, external) = match relative_path {
                Some(relative) => (relative, false),
                None => {
                    let folder_name =
                        external_names.get(&project.id).cloned().ok_or_else(|| {
                            format!("Failed to resolve external path for '{}'", project.path)
                        })?;
                    (format!("externals/{}", folder_name), true)
                }
            };

            let destination_path = Self::join_logical_path(
                request.target_kind,
                &resolved_target_root,
                &logical_relative_path,
            );
            items.push(WorkspaceMigrationItem {
                project_id: project.id.clone(),
                project_name: Self::display_project_name(project),
                source_path: project.path.clone(),
                destination_path,
                relative_path: Some(logical_relative_path),
                external,
            });
        }

        let plan = WorkspaceMigrationPlan {
            workspace_name: workspace.name.clone(),
            source_root,
            root_destination: resolved_target_root.clone(),
            target_kind: request.target_kind,
            target_root: resolved_target_root,
            target_distro: resolved_target_distro,
            items,
            warnings,
        };

        Ok((workspace, plan))
    }

    fn build_project_migration_plan(
        &self,
        request: &ProjectMigrationRequest,
    ) -> Result<(Workspace, ProjectMigrationPlan), String> {
        let workspace = self.get_workspace(&request.workspace_name)?;
        let project = workspace
            .projects
            .iter()
            .find(|item| item.id == request.project_id)
            .ok_or_else(|| {
                format!(
                    "Project '{}' does not exist in workspace '{}'",
                    request.project_id, request.workspace_name
                )
            })?;

        if project.ssh.is_some() {
            return Err("SSH projects are not supported for migration".to_string());
        }

        let source_root_path = PathBuf::from(&project.path);
        if !source_root_path.is_dir() {
            return Err(format!(
                "Project path does not exist or is not a directory: {}",
                project.path
            ));
        }

        let target_root = request.target_root.trim();
        if target_root.is_empty() {
            return Err("Migration target root cannot be empty".to_string());
        }

        if matches!(request.target_kind, WorkspaceMigrationTargetKind::Ssh) {
            return Err("SSH migration is not supported yet".to_string());
        }

        let resolved_target_root = match request.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                PathBuf::from(target_root).to_string_lossy().to_string()
            }
            WorkspaceMigrationTargetKind::Wsl => Self::normalize_wsl_root(target_root)?,
            WorkspaceMigrationTargetKind::Ssh => unreachable!(),
        };

        let resolved_target_distro = self.resolve_target_distro_for_kind(
            request.target_kind,
            request.target_distro.as_deref(),
        )?;
        let physical_target_root = self.resolve_target_root_path(
            request.target_kind,
            &resolved_target_root,
            resolved_target_distro.as_deref(),
        )?;
        self.ensure_migration_target_available(
            &source_root_path,
            request.target_kind,
            &physical_target_root,
        )?;

        let plan = ProjectMigrationPlan {
            workspace_name: workspace.name.clone(),
            project_id: project.id.clone(),
            project_name: Self::display_project_name(project),
            source_path: project.path.clone(),
            destination_path: resolved_target_root.clone(),
            target_kind: request.target_kind,
            target_root: resolved_target_root,
            target_distro: resolved_target_distro,
            warnings: Vec::new(),
        };

        Ok((workspace, plan))
    }

    fn resolve_target_distro(
        &self,
        request: &WorkspaceMigrationRequest,
    ) -> Result<Option<String>, String> {
        self.resolve_target_distro_for_kind(request.target_kind, request.target_distro.as_deref())
    }

    fn resolve_target_distro_for_kind(
        &self,
        target_kind: WorkspaceMigrationTargetKind,
        requested_distro: Option<&str>,
    ) -> Result<Option<String>, String> {
        #[cfg(not(target_os = "windows"))]
        let _ = requested_distro;

        match target_kind {
            WorkspaceMigrationTargetKind::Local => Ok(None),
            WorkspaceMigrationTargetKind::Wsl => {
                #[cfg(target_os = "windows")]
                {
                    let requested = requested_distro
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    if requested.is_some() {
                        return Ok(requested);
                    }
                    crate::services::wsl_discovery_service::resolve_default_distro()
                        .map_err(|error| {
                            format!("Failed to resolve WSL default distro: {}", error)
                        })?
                        .ok_or_else(|| "No default WSL distro found".to_string())
                        .map(Some)
                }

                #[cfg(not(target_os = "windows"))]
                {
                    Err("WSL migration is only supported on Windows".to_string())
                }
            }
            WorkspaceMigrationTargetKind::Ssh => Ok(None),
        }
    }

    fn resolve_physical_target_root(
        &self,
        plan: &WorkspaceMigrationPlan,
    ) -> Result<PathBuf, String> {
        self.resolve_target_root_path(
            plan.target_kind,
            &plan.target_root,
            plan.target_distro.as_deref(),
        )
    }

    fn resolve_target_root_path(
        &self,
        target_kind: WorkspaceMigrationTargetKind,
        target_root: &str,
        target_distro: Option<&str>,
    ) -> Result<PathBuf, String> {
        match target_kind {
            WorkspaceMigrationTargetKind::Local => Ok(PathBuf::from(target_root)),
            WorkspaceMigrationTargetKind::Wsl => {
                #[cfg(target_os = "windows")]
                {
                    let distro = target_distro
                        .filter(|value| !value.trim().is_empty())
                        .ok_or_else(|| "WSL migration requires a distro".to_string())?;
                    Ok(Self::wsl_remote_to_windows_path(distro, target_root))
                }

                #[cfg(not(target_os = "windows"))]
                {
                    let _ = target_distro;
                    Err("WSL migration is only supported on Windows".to_string())
                }
            }
            WorkspaceMigrationTargetKind::Ssh => {
                Err("SSH migration is not supported yet".to_string())
            }
        }
    }

    fn ensure_migration_target_available(
        &self,
        source_root: &Path,
        _target_kind: WorkspaceMigrationTargetKind,
        physical_target_root: &Path,
    ) -> Result<(), String> {
        migration_paths::ensure_separate_target(source_root, physical_target_root)?;

        if physical_target_root.exists() {
            let mut entries = fs::read_dir(physical_target_root)
                .map_err(|e| format!("Failed to inspect migration target: {}", e))?;
            if entries
                .next()
                .transpose()
                .map_err(|e| e.to_string())?
                .is_some()
            {
                return Err(format!(
                    "Migration target directory must be empty: {}",
                    physical_target_root.display()
                ));
            }
        }

        Ok(())
    }

    fn build_workspace_after_migration(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
    ) -> Workspace {
        let item_map: HashMap<&str, &WorkspaceMigrationItem> = plan
            .items
            .iter()
            .map(|item| (item.project_id.as_str(), item))
            .collect();
        let mut next_workspace = workspace.clone();

        match plan.target_kind {
            WorkspaceMigrationTargetKind::Local => {
                next_workspace.path = Some(plan.target_root.clone());
                next_workspace.default_environment =
                    crate::models::WorkspaceLaunchEnvironment::Local;
                next_workspace.wsl = next_workspace.wsl.take().map(|mut config| {
                    config.remote_path = None;
                    config
                });
                for project in &mut next_workspace.projects {
                    if let Some(item) = item_map.get(project.id.as_str()) {
                        project.path = item.destination_path.clone();
                    }
                    project.wsl_remote_path = None;
                }
            }
            WorkspaceMigrationTargetKind::Wsl => {
                next_workspace.default_environment = crate::models::WorkspaceLaunchEnvironment::Wsl;
                next_workspace.wsl = Some(WorkspaceWslConfig {
                    distro: plan.target_distro.clone(),
                    remote_path: Some(plan.target_root.clone()),
                });
                for project in &mut next_workspace.projects {
                    if let Some(item) = item_map.get(project.id.as_str()) {
                        project.wsl_remote_path = Some(item.destination_path.clone());
                    }
                }
            }
            WorkspaceMigrationTargetKind::Ssh => {}
        }

        next_workspace
    }

    fn build_workspace_after_project_migration(
        &self,
        workspace: &Workspace,
        plan: &ProjectMigrationPlan,
        physical_target_root: &Path,
    ) -> Workspace {
        let mut next_workspace = workspace.clone();

        if let Some(project) = next_workspace
            .projects
            .iter_mut()
            .find(|item| item.id == plan.project_id)
        {
            match plan.target_kind {
                WorkspaceMigrationTargetKind::Local => {
                    project.path = plan.destination_path.clone();
                    project.wsl_remote_path = None;
                }
                WorkspaceMigrationTargetKind::Wsl => {
                    project.path = physical_target_root.to_string_lossy().to_string();
                    project.wsl_remote_path = Some(plan.destination_path.clone());
                }
                WorkspaceMigrationTargetKind::Ssh => {}
            }
        }

        next_workspace
    }

    fn build_target_workspace_view(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
    ) -> Workspace {
        let item_map: HashMap<&str, &WorkspaceMigrationItem> = plan
            .items
            .iter()
            .map(|item| (item.project_id.as_str(), item))
            .collect();
        let mut target_workspace = workspace.clone();
        target_workspace.path = Some(plan.target_root.clone());

        for project in &mut target_workspace.projects {
            if let Some(item) = item_map.get(project.id.as_str()) {
                project.path = item.destination_path.clone();
            }
        }

        target_workspace
    }

    fn write_migration_snapshot(
        &self,
        workspace: &Workspace,
        plan: &WorkspaceMigrationPlan,
        snapshot_id: &str,
    ) -> Result<(), String> {
        let snapshot_dir = self.migration_snapshot_dir(&workspace.name);
        fs::create_dir_all(&snapshot_dir)
            .map_err(|e| format!("Failed to create migration snapshot directory: {}", e))?;

        let snapshot = WorkspaceMigrationSnapshot {
            workspace: workspace.clone(),
            plan: plan.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        let content = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("Failed to serialize migration snapshot: {}", e))?;
        fs::write(snapshot_dir.join(format!("{}.json", snapshot_id)), content)
            .map_err(|e| format!("Failed to write migration snapshot: {}", e))?;
        Ok(())
    }

    fn read_migration_snapshot(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<WorkspaceMigrationSnapshot, String> {
        let path = self
            .migration_snapshot_dir(workspace_name)
            .join(format!("{}.json", snapshot_id));
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read migration snapshot: {}", e))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse migration snapshot: {}", e))
    }

    fn write_project_migration_snapshot(
        &self,
        workspace: &Workspace,
        plan: &ProjectMigrationPlan,
        snapshot_id: &str,
    ) -> Result<(), String> {
        let snapshot_dir = self.project_migration_snapshot_dir(&workspace.name);
        fs::create_dir_all(&snapshot_dir).map_err(|e| {
            format!(
                "Failed to create project migration snapshot directory: {}",
                e
            )
        })?;

        let snapshot = ProjectMigrationSnapshot {
            workspace: workspace.clone(),
            plan: plan.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        let content = serde_json::to_string_pretty(&snapshot)
            .map_err(|e| format!("Failed to serialize project migration snapshot: {}", e))?;
        fs::write(snapshot_dir.join(format!("{}.json", snapshot_id)), content)
            .map_err(|e| format!("Failed to write project migration snapshot: {}", e))?;
        Ok(())
    }

    fn read_project_migration_snapshot(
        &self,
        workspace_name: &str,
        snapshot_id: &str,
    ) -> Result<ProjectMigrationSnapshot, String> {
        let path = self
            .project_migration_snapshot_dir(workspace_name)
            .join(format!("{}.json", snapshot_id));
        let content = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read project migration snapshot: {}", e))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse project migration snapshot: {}", e))
    }

    fn migration_snapshot_dir(&self, workspace_name: &str) -> PathBuf {
        self.base_dir
            .parent()
            .unwrap_or(&self.base_dir)
            .join("workspace-migrations")
            .join(workspace_name)
    }

    fn project_migration_snapshot_dir(&self, workspace_name: &str) -> PathBuf {
        self.base_dir
            .parent()
            .unwrap_or(&self.base_dir)
            .join("project-migrations")
            .join(workspace_name)
    }

    fn ensure_workspace_files_at_path(
        &self,
        workspace: &Workspace,
        target_root: &Path,
    ) -> Result<(), String> {
        let ccpanes_dir = target_root.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir)
            .map_err(|e| format!("Failed to create target .ccpanes directory: {}", e))?;
        self.write_projects_manifest_for_root(target_root, workspace)?;

        let claude_md_path = target_root.join("CLAUDE.md");
        if !claude_md_path.exists() {
            let content = format!(
                "# {}\n\n> CC-Panes 管理的工作空间\n\n## 子项目\n项目列表见 `.ccpanes/projects.yaml`（按机器分段，只看本机主机名那一段）。\n",
                workspace.name
            );
            fs::write(&claude_md_path, content)
                .map_err(|e| format!("Failed to write target CLAUDE.md: {}", e))?;
        }

        Ok(())
    }

    fn verify_workspace_metadata(
        &self,
        source_root: &Path,
        target_root: &Path,
    ) -> Result<(), String> {
        if !target_root.exists() {
            return Err(format!(
                "Migration verification failed because target root is missing: {}",
                target_root.display()
            ));
        }

        let source_claude = source_root.join("CLAUDE.md");
        if source_claude.exists() && !target_root.join("CLAUDE.md").exists() {
            return Err(
                "Migration verification failed because CLAUDE.md was not copied".to_string(),
            );
        }

        Ok(())
    }

    fn verify_directory_copy(&self, source: &Path, target: &Path) -> Result<(), String> {
        let source_manifest = self.build_manifest(source)?;
        let target_manifest = self.build_manifest(target)?;
        for (relative_path, source_size) in source_manifest {
            match target_manifest.get(&relative_path) {
                Some(target_size) if *target_size == source_size => {}
                _ => {
                    return Err(format!(
                        "Migration verification failed for '{}' at '{}'",
                        source.display(),
                        relative_path
                    ));
                }
            }
        }
        Ok(())
    }

    fn build_manifest(&self, root: &Path) -> Result<HashMap<String, u64>, String> {
        let mut manifest = HashMap::new();
        self.collect_manifest(root, root, &mut manifest)?;
        Ok(manifest)
    }

    fn collect_manifest(
        &self,
        base: &Path,
        current: &Path,
        manifest: &mut HashMap<String, u64>,
    ) -> Result<(), String> {
        let entries = fs::read_dir(current)
            .map_err(|e| format!("Failed to read directory '{}': {}", current.display(), e))?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            let relative_string = Self::normalize_relative_path(&relative.to_string_lossy());
            if self.should_skip_migration_entry(relative) {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)
                .map_err(|e| format!("Failed to read metadata '{}': {}", path.display(), e))?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                self.collect_manifest(base, &path, manifest)?;
            } else if metadata.is_file() {
                manifest.insert(relative_string, metadata.len());
            }
        }

        Ok(())
    }

    fn copy_directory_recursive(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<CopyStats, String> {
        migration_paths::ensure_separate_target(source, destination)?;
        self.ensure_directory_exists(destination)?;
        migration_paths::ensure_separate_target(source, destination)?;
        let mut stats = CopyStats::default();
        self.copy_directory_recursive_inner(source, source, destination, &mut stats)?;
        Ok(stats)
    }

    fn copy_workspace_shell(
        &self,
        workspace: &Workspace,
        source_root: &Path,
        destination_root: &Path,
    ) -> Result<CopyStats, String> {
        let source_root_text = source_root.to_string_lossy().to_string();
        let skipped_project_roots: Vec<String> = workspace
            .projects
            .iter()
            .filter(|project| {
                project.ssh.is_none()
                    && Self::relative_path_from_workspace(&project.path, &source_root_text)
                        .is_some()
            })
            .map(|project| Self::normalize_compare_path(&project.path))
            .collect();

        migration_paths::ensure_separate_target(source_root, destination_root)?;
        self.ensure_directory_exists(destination_root)?;
        migration_paths::ensure_separate_target(source_root, destination_root)?;
        let mut stats = CopyStats::default();
        self.copy_directory_recursive_filtered(
            source_root,
            source_root,
            destination_root,
            &skipped_project_roots,
            &mut stats,
        )?;
        Ok(stats)
    }

    fn copy_directory_recursive_inner(
        &self,
        source_root: &Path,
        source: &Path,
        destination: &Path,
        stats: &mut CopyStats,
    ) -> Result<(), String> {
        let entries = fs::read_dir(source).map_err(|e| {
            format!(
                "Failed to read source directory '{}': {}",
                source.display(),
                e
            )
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read source entry: {}", e))?;
            let source_path = entry.path();
            let relative = source_path
                .strip_prefix(source_root)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            if self.should_skip_migration_entry(relative) {
                continue;
            }

            let metadata = fs::symlink_metadata(&source_path).map_err(|e| {
                format!("Failed to read metadata '{}': {}", source_path.display(), e)
            })?;
            let destination_path = destination.join(entry.file_name());

            if metadata.file_type().is_symlink() {
                if fs::metadata(&source_path)
                    .map(|resolved| resolved.is_file())
                    .unwrap_or(false)
                {
                    let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                        format!(
                            "Failed to copy symlinked file '{}' to '{}': {}",
                            source_path.display(),
                            destination_path.display(),
                            e
                        )
                    })?;
                    stats.files += 1;
                    stats.bytes += copied;
                }
                continue;
            }

            if metadata.is_dir() {
                self.ensure_directory_exists(&destination_path)?;
                self.copy_directory_recursive_inner(
                    source_root,
                    &source_path,
                    &destination_path,
                    stats,
                )?;
            } else if metadata.is_file() {
                let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                    format!(
                        "Failed to copy file '{}' to '{}': {}",
                        source_path.display(),
                        destination_path.display(),
                        e
                    )
                })?;
                stats.files += 1;
                stats.bytes += copied;
            }
        }

        Ok(())
    }

    fn copy_directory_recursive_filtered(
        &self,
        source_root: &Path,
        source: &Path,
        destination: &Path,
        skipped_project_roots: &[String],
        stats: &mut CopyStats,
    ) -> Result<(), String> {
        let entries = fs::read_dir(source).map_err(|e| {
            format!(
                "Failed to read source directory '{}': {}",
                source.display(),
                e
            )
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read source entry: {}", e))?;
            let source_path = entry.path();
            let relative = source_path
                .strip_prefix(source_root)
                .map_err(|e| format!("Failed to calculate relative path: {}", e))?;
            if self.should_skip_workspace_shell_entry(relative, &source_path, skipped_project_roots)
            {
                continue;
            }

            let metadata = fs::symlink_metadata(&source_path).map_err(|e| {
                format!("Failed to read metadata '{}': {}", source_path.display(), e)
            })?;
            let destination_path = destination.join(entry.file_name());

            if metadata.file_type().is_symlink() {
                if fs::metadata(&source_path)
                    .map(|resolved| resolved.is_file())
                    .unwrap_or(false)
                {
                    let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                        format!(
                            "Failed to copy symlinked file '{}' to '{}': {}",
                            source_path.display(),
                            destination_path.display(),
                            e
                        )
                    })?;
                    stats.files += 1;
                    stats.bytes += copied;
                }
                continue;
            }

            if metadata.is_dir() {
                self.ensure_directory_exists(&destination_path)?;
                self.copy_directory_recursive_filtered(
                    source_root,
                    &source_path,
                    &destination_path,
                    skipped_project_roots,
                    stats,
                )?;
            } else if metadata.is_file() {
                let copied = fs::copy(&source_path, &destination_path).map_err(|e| {
                    format!(
                        "Failed to copy file '{}' to '{}': {}",
                        source_path.display(),
                        destination_path.display(),
                        e
                    )
                })?;
                stats.files += 1;
                stats.bytes += copied;
            }
        }

        Ok(())
    }

    fn should_skip_migration_entry(&self, relative: &Path) -> bool {
        let normalized = Self::normalize_relative_path(&relative.to_string_lossy());
        if MIGRATION_PROJECT_LIST_RELATIVE_PATHS.contains(&normalized.as_str()) {
            return true;
        }
        relative.components().any(|component| {
            let component = component.as_os_str().to_string_lossy();
            MIGRATION_EXCLUDED_NAMES
                .iter()
                .any(|excluded| *excluded == component)
        })
    }

    fn should_skip_workspace_shell_entry(
        &self,
        relative: &Path,
        source_path: &Path,
        skipped_project_roots: &[String],
    ) -> bool {
        if self.should_skip_migration_entry(relative) {
            return true;
        }

        // 跳过根由 normalize_compare_path（跨形式身份键）生成，源路径也必须用同一口径，
        // 否则 `/mnt/d/...` 源与 `D:\...` 注册的项目会对不上。身份键只折叠盘符部分的
        // ASCII 大小写，WSL Linux 路径保持大小写（与 #77 的要求一致）。
        let normalized_source = Self::normalize_compare_path(&source_path.to_string_lossy());
        skipped_project_roots.iter().any(|project_root| {
            normalized_source == *project_root
                || normalized_source
                    .starts_with(&(project_root.trim_end_matches('/').to_string() + "/"))
        })
    }

    fn ensure_directory_exists(&self, path: &Path) -> Result<(), String> {
        fs::create_dir_all(path)
            .map_err(|e| format!("Failed to create directory '{}': {}", path.display(), e))
    }

    fn resolve_item_target_path(
        &self,
        plan: &WorkspaceMigrationPlan,
        item: &WorkspaceMigrationItem,
    ) -> Result<PathBuf, String> {
        let relative_path = item
            .relative_path
            .as_deref()
            .ok_or_else(|| format!("Missing relative path for '{}'", item.project_name))?;
        Ok(Self::join_relative_path(
            &self.resolve_physical_target_root(plan)?,
            relative_path,
        ))
    }

    fn write_projects_manifest_for_root(
        &self,
        root_path: &Path,
        workspace: &Workspace,
    ) -> Result<(), String> {
        let ccpanes_dir = root_path.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir)
            .map_err(|e| format!("Failed to create .ccpanes directory: {}", e))?;
        let local_projects = workspace
            .projects
            .iter()
            .map(|project| projects_manifest::ManifestProject {
                path: project.path.clone(),
                alias: project.alias.clone().unwrap_or_default(),
                branch: Self::get_git_branch_for_manifest(&project.path),
                status: Self::get_git_status_for_manifest(&project.path).to_string(),
            })
            .collect();
        // 工作空间目录可能被多台机器同步共用：只替换本机那一段，保留其他机器的段。
        let mut manifest = projects_manifest::load(&ccpanes_dir);
        projects_manifest::replace_machine(
            &mut manifest,
            &projects_manifest::current_machine_label(),
            local_projects,
        );
        projects_manifest::save(&ccpanes_dir, &manifest)?;
        Self::point_claude_md_at_manifest(root_path);
        Ok(())
    }

    /// 旧版生成的 CLAUDE.md 写的是「项目列表见 `.ccpanes/projects.csv`」，csv 删除后改指向 yaml。
    /// 只替换这一个生成出来的路径记号，不动用户写的其他内容。
    fn point_claude_md_at_manifest(root_path: &Path) {
        let claude_md = root_path.join("CLAUDE.md");
        let Ok(content) = fs::read_to_string(&claude_md) else {
            return;
        };
        if content.contains(LEGACY_PROJECTS_CSV_MARKER) {
            let _ = fs::write(
                &claude_md,
                content.replace(LEGACY_PROJECTS_CSV_MARKER, PROJECTS_MANIFEST_MARKER),
            );
        }
    }

    fn build_external_name_map(
        projects: &[WorkspaceProject],
        workspace_root: &str,
    ) -> HashMap<String, String> {
        let mut name_counts: HashMap<String, usize> = HashMap::new();
        for project in projects.iter().filter(|project| {
            project.ssh.is_none()
                && Self::relative_path_from_workspace(&project.path, workspace_root).is_none()
        }) {
            let basename = Self::path_basename(&project.path);
            *name_counts.entry(basename).or_default() += 1;
        }

        let mut mapping = HashMap::new();
        for project in projects.iter().filter(|project| {
            project.ssh.is_none()
                && Self::relative_path_from_workspace(&project.path, workspace_root).is_none()
        }) {
            let basename = Self::path_basename(&project.path);
            let name = if name_counts.get(&basename).copied().unwrap_or(0) > 1 {
                let short_id = project.id.chars().take(8).collect::<String>();
                format!("{}--{}", basename, short_id)
            } else {
                basename
            };
            mapping.insert(project.id.clone(), name);
        }

        mapping
    }

    fn relative_path_from_workspace(project_path: &str, workspace_root: &str) -> Option<String> {
        migration_paths::relative_project_path(project_path, workspace_root)
    }

    fn normalize_wsl_root(path: &str) -> Result<String, String> {
        if !path.starts_with('/') {
            return Err("WSL migration target must be an absolute Linux path".to_string());
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed.is_empty() {
            Ok("/".to_string())
        } else {
            Ok(trimmed.to_string())
        }
    }

    fn join_logical_path(
        target_kind: WorkspaceMigrationTargetKind,
        root: &str,
        relative: &str,
    ) -> String {
        if relative.is_empty() {
            return root.to_string();
        }

        match target_kind {
            WorkspaceMigrationTargetKind::Local => {
                Self::join_relative_path(Path::new(root), relative)
                    .to_string_lossy()
                    .to_string()
            }
            WorkspaceMigrationTargetKind::Wsl | WorkspaceMigrationTargetKind::Ssh => {
                format!(
                    "{}/{}",
                    root.trim_end_matches('/'),
                    relative.trim_start_matches('/')
                )
            }
        }
    }

    fn join_relative_path(root: &Path, relative: &str) -> PathBuf {
        relative
            .split('/')
            .filter(|segment| !segment.is_empty())
            .fold(root.to_path_buf(), |current, segment| current.join(segment))
    }

    fn normalize_relative_path(path: &str) -> String {
        path.replace('\\', "/").trim_start_matches("./").to_string()
    }

    fn normalize_compare_path(path: &str) -> String {
        migration_paths::comparison_key(path)
    }

    fn path_basename(path: &str) -> String {
        Path::new(path)
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "project".to_string())
    }

    fn display_project_name(project: &WorkspaceProject) -> String {
        project
            .alias
            .clone()
            .unwrap_or_else(|| Self::path_basename(&project.path))
    }

    #[cfg(target_os = "windows")]
    fn wsl_remote_to_windows_path(distro: &str, remote_path: &str) -> PathBuf {
        PathBuf::from(cc_panes_paths::to_windows_unc(remote_path, distro))
    }

    fn read_workspace_json(&self, path: &PathBuf) -> Result<Workspace, String> {
        let content =
            fs::read_to_string(path).map_err(|e| format!("Failed to read file: {}", e))?;

        let mut workspace: Workspace =
            serde_json::from_str(&content).map_err(|e| format!("Failed to parse JSON: {}", e))?;
        workspace.revision = Some(persistence::revision(content.as_bytes()));
        Ok(workspace)
    }

    /// Explicitly replace a workspace snapshot. Read/modify/write callers should use
    /// `update_workspace_with` so their read is part of the same transaction.
    pub fn write_workspace_json(&self, name: &str, workspace: &Workspace) -> Result<(), String> {
        self.save_workspace_snapshot(name, workspace).map(|_| ())
    }

    /// Reject a stale form snapshot instead of overwriting concurrent project edits.
    pub fn save_workspace_snapshot(
        &self,
        name: &str,
        workspace: &Workspace,
    ) -> Result<Workspace, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        if let Some(expected) = workspace.revision.as_ref() {
            let current = self.get_workspace(name)?;
            if current.revision.as_ref() != Some(expected) {
                return Err(
                    "WORKSPACE_CHANGED: Workspace changed; reload before saving".to_string()
                );
            }
        }
        self.write_workspace_json_locked(name, workspace)?;
        self.get_workspace(name)
    }

    pub fn update_workspace_with<T>(
        &self,
        name: &str,
        update: impl FnOnce(&mut Workspace) -> Result<T, String>,
    ) -> Result<T, String> {
        let _transaction = RegistryWriteGuard::acquire(&self.base_dir)?;
        let mut workspace = self.get_workspace(name)?;
        let result = update(&mut workspace)?;
        self.write_workspace_json_locked(name, &workspace)?;
        Ok(result)
    }

    fn write_workspace_json_locked(&self, name: &str, workspace: &Workspace) -> Result<(), String> {
        let json_path = self.workspace_json_path(name);
        if !self.workspace_dir(name).is_dir() {
            return Err(format!("Workspace '{name}' does not exist"));
        }
        let mut persisted = workspace.clone();
        persisted.revision = None;
        let content = serde_json::to_string_pretty(&persisted)
            .map_err(|e| format!("Failed to serialize JSON: {}", e))?;

        crate::utils::atomic_file::write_atomic(&json_path, content)
            .map_err(|e| format!("Failed to write file: {}", e))?;

        Ok(())
    }

    /// 在工作空间 path 下生成引导文件（CLAUDE.md + .ccpanes/projects.yaml）
    fn init_workspace_files(&self, ws: &Workspace) -> Result<(), String> {
        let ws_path = match &ws.path {
            Some(p) => PathBuf::from(p),
            None => return Ok(()),
        };

        // 创建 .ccpanes/ 目录
        let ccpanes_dir = ws_path.join(".ccpanes");
        fs::create_dir_all(&ccpanes_dir).map_err(|e| {
            format!(
                "Failed to create .ccpanes directory in workspace path: {}",
                e
            )
        })?;

        // 生成 CLAUDE.md（仅当不存在时）
        let claude_md_path = ws_path.join("CLAUDE.md");
        if !claude_md_path.exists() {
            let content = format!(
                "# {}\n\n> CC-Panes 管理的工作空间\n\n## 子项目\n\n项目列表见 `.ccpanes/projects.yaml`（按机器分段，只看本机主机名那一段）。\n",
                ws.name
            );
            fs::write(&claude_md_path, content)
                .map_err(|e| format!("Failed to write CLAUDE.md: {}", e))?;
        }

        // 生成初始 projects.yaml
        self.write_projects_manifest_for_root(&ws_path, ws)?;

        Ok(())
    }

    /// 同步 projects.yaml 到工作空间 path 下的 .ccpanes/ 目录
    fn sync_projects_manifest(&self, ws: &Workspace) {
        let ws_path = match &ws.path {
            Some(p) => PathBuf::from(p),
            None => return,
        };
        let _ = self.write_projects_manifest_for_root(&ws_path, ws);
    }

    /// 获取 git 当前分支名（用于项目清单）
    fn get_git_branch_for_manifest(path: &str) -> String {
        let output = output_with_timeout(
            Command::new("git")
                .args(["branch", "--show-current"])
                .current_dir(path),
            GIT_LOCAL_TIMEOUT,
        );
        match output {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            _ => String::new(),
        }
    }

    /// 获取 git 工作区状态（用于项目清单）
    fn get_git_status_for_manifest(path: &str) -> &'static str {
        let output = output_with_timeout(
            Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(path),
            GIT_LOCAL_TIMEOUT,
        );
        match output {
            Ok(o) if o.status.success() => {
                if String::from_utf8_lossy(&o.stdout).trim().is_empty() {
                    "clean"
                } else {
                    "dirty"
                }
            }
            _ => "unknown",
        }
    }

    // ============ 目录扫描 ============

    /// 扫描指定目录，发现 Git 仓库及其 worktree，按主仓库分组返回
    pub fn scan_directory(root: &Path) -> Result<Vec<ScannedRepo>, String> {
        if !root.is_dir() {
            return Err(format!(
                "Path does not exist or is not a directory: {}",
                root.display()
            ));
        }

        let entries = fs::read_dir(root).map_err(|e| format!("Failed to read directory: {}", e))?;

        // 收集所有子目录的 git 信息
        // key = 主仓库路径, value = ScannedRepo
        let mut repo_map: HashMap<String, ScannedRepo> = HashMap::new();

        for entry in entries.filter_map(|e| e.ok()) {
            let sub_dir = entry.path();
            if !sub_dir.is_dir() {
                continue;
            }

            let git_path = sub_dir.join(".git");
            if !git_path.exists() {
                continue;
            }

            if git_path.is_dir() {
                // 普通 Git 仓库
                let main_path = sub_dir.to_string_lossy().to_string();
                let main_branch = Self::read_branch_from_dir(&sub_dir);

                // 获取该仓库的 worktree 列表
                let worktrees = Self::get_worktrees_for_repo(&sub_dir);

                let entry = repo_map
                    .entry(main_path.clone())
                    .or_insert_with(|| ScannedRepo {
                        main_path,
                        main_branch,
                        worktrees: Vec::new(),
                    });
                // 合并 worktree（避免重复）
                for wt in worktrees {
                    if !entry.worktrees.iter().any(|w| w.path == wt.path) {
                        entry.worktrees.push(wt);
                    }
                }
            } else if git_path.is_file() {
                // Worktree：.git 是文件，找到主仓库
                if let Some((main_repo_path, wt_branch)) = Self::resolve_worktree_main(&sub_dir) {
                    let wt_path = sub_dir.to_string_lossy().to_string();
                    let main_branch = Self::read_branch_from_dir(&PathBuf::from(&main_repo_path));

                    let entry =
                        repo_map
                            .entry(main_repo_path.clone())
                            .or_insert_with(|| ScannedRepo {
                                main_path: main_repo_path,
                                main_branch,
                                worktrees: Vec::new(),
                            });
                    if !entry.worktrees.iter().any(|w| w.path == wt_path) {
                        entry.worktrees.push(ScannedWorktree {
                            path: wt_path,
                            branch: wt_branch,
                        });
                    }
                }
            }
        }

        let mut result: Vec<ScannedRepo> = repo_map.into_values().collect();
        result.sort_by_key(|repo| repo.main_path.clone());
        Ok(result)
    }

    /// 读取目录的当前分支名
    fn read_branch_from_dir(dir: &Path) -> String {
        let git_path = dir.join(".git");
        let head_path = if git_path.is_file() {
            // Worktree
            if let Ok(content) = fs::read_to_string(&git_path) {
                let gitdir = content.trim_start_matches("gitdir:").trim();
                let gitdir_path = if Path::new(gitdir).is_absolute() {
                    PathBuf::from(gitdir)
                } else {
                    dir.join(gitdir)
                };
                gitdir_path.join("HEAD")
            } else {
                return String::new();
            }
        } else if git_path.is_dir() {
            git_path.join("HEAD")
        } else {
            return String::new();
        };

        if let Ok(content) = fs::read_to_string(&head_path) {
            if content.starts_with("ref: refs/heads/") {
                content
                    .trim_start_matches("ref: refs/heads/")
                    .trim()
                    .to_string()
            } else {
                "HEAD".to_string()
            }
        } else {
            String::new()
        }
    }

    /// 使用 git worktree list --porcelain 获取仓库的所有 worktree
    fn get_worktrees_for_repo(repo_path: &Path) -> Vec<ScannedWorktree> {
        let output = output_with_timeout(
            Command::new("git")
                .args(["worktree", "list", "--porcelain"])
                .current_dir(repo_path),
            GIT_LOCAL_TIMEOUT,
        );

        let output = match output {
            Ok(o) if o.status.success() => o,
            _ => return Vec::new(),
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let repo_path_str = repo_path.to_string_lossy().to_string();
        let mut worktrees = Vec::new();
        let mut current_path = String::new();
        let mut current_branch = String::new();

        for line in stdout.lines() {
            if line.starts_with("worktree ") {
                current_path = line.strip_prefix("worktree ").unwrap_or("").to_string();
            } else if line.starts_with("branch ") {
                current_branch = line
                    .strip_prefix("branch refs/heads/")
                    .unwrap_or(line.strip_prefix("branch ").unwrap_or(""))
                    .to_string();
            } else if line.is_empty() && !current_path.is_empty() {
                // 跳过主仓库自身
                if current_path != repo_path_str {
                    worktrees.push(ScannedWorktree {
                        path: current_path.clone(),
                        branch: current_branch.clone(),
                    });
                }
                current_path.clear();
                current_branch.clear();
            }
        }

        // 处理最后一条（porcelain 输出末尾可能没有空行）
        if !current_path.is_empty() && current_path != repo_path_str {
            worktrees.push(ScannedWorktree {
                path: current_path,
                branch: current_branch,
            });
        }

        worktrees
    }

    /// 从 worktree 的 .git 文件解析出主仓库路径和当前分支
    fn resolve_worktree_main(wt_dir: &Path) -> Option<(String, String)> {
        let git_file = wt_dir.join(".git");
        let content = fs::read_to_string(&git_file).ok()?;
        let gitdir = content.trim_start_matches("gitdir:").trim();
        let gitdir_path = if Path::new(gitdir).is_absolute() {
            PathBuf::from(gitdir)
        } else {
            wt_dir.join(gitdir)
        };

        // gitdir_path = .git/worktrees/<name>
        // 向上两层得到 .git/，再取 parent 得到主仓库根目录
        let worktrees_dir = gitdir_path.parent()?; // .git/worktrees/
        let git_dir = worktrees_dir.parent()?; // .git/
        let main_repo = git_dir.parent()?; // 主仓库根目录

        let branch = Self::read_branch_from_dir(wt_dir);
        Some((main_repo.to_string_lossy().to_string(), branch))
    }
}

fn deduplicate_workspace_projects(projects: &mut Vec<WorkspaceProject>) -> (usize, usize) {
    let original = std::mem::take(projects);
    let mut canonical = Vec::<WorkspaceProject>::with_capacity(original.len());
    let mut winner_by_identity = HashMap::<String, usize>::new();
    let mut projects_updated = 0;
    let mut duplicates_removed = 0;

    for mut project in original {
        let persisted_path = repair_persisted_project_path(&project.path);
        let path_changed = project.path != persisted_path;
        project.path = persisted_path;
        let identity = project_identity_key(&project.path);

        if let Some(index) = winner_by_identity.get(&identity).copied() {
            if merge_workspace_project(&mut canonical[index], project) {
                projects_updated += 1;
            }
            duplicates_removed += 1;
            continue;
        }

        if path_changed {
            projects_updated += 1;
        }
        winner_by_identity.insert(identity, canonical.len());
        canonical.push(project);
    }

    *projects = canonical;
    (projects_updated, duplicates_removed)
}

fn merge_workspace_project(winner: &mut WorkspaceProject, candidate: WorkspaceProject) -> bool {
    let mut changed = false;
    changed |= fill_non_empty_string(&mut winner.alias, candidate.alias);
    changed |= fill_non_empty_string(&mut winner.launch_profile_id, candidate.launch_profile_id);
    changed |= fill_non_empty_string(&mut winner.wsl_remote_path, candidate.wsl_remote_path);
    if winner.ssh.is_none() && candidate.ssh.is_some() {
        winner.ssh = candidate.ssh;
        changed = true;
    }
    changed
}

fn fill_non_empty_string(target: &mut Option<String>, candidate: Option<String>) -> bool {
    let target_has_value = target
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let candidate_has_value = candidate
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    if !target_has_value && candidate_has_value {
        *target = candidate;
        true
    } else {
        false
    }
}

#[cfg(test)]
#[path = "workspace_service_tests.rs"]
mod tests;
