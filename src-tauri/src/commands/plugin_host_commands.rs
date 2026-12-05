//! 界面插件 apiVersion 2 里要碰宿主资源的命令：原生选文件（`files`）、往授权目录铺文件（`fs`）、
//! 新建工作空间 / 登记项目（`workspaces`）。每个命令先按磁盘上的清单核对权限。
use super::blocking;
use crate::services::WorkspaceService;
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::{Workspace, WorkspaceProject};
use cc_panes_core::services::plugin_service::{
    resolve_user_path, PluginTreeFile, PluginTreeReport,
};
use cc_panes_core::services::PluginService;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

type Svc<'a> = State<'a, Arc<PluginService>>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPickFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPickOptions {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub filters: Vec<PluginPickFilter>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub directory: bool,
}

/// 原生文件 / 文件夹选择框。选文件夹时把选中的目录记为该插件的 `fs` 授权根目录。
#[tauri::command]
pub async fn plugin_files_pick(
    app: AppHandle,
    service: Svc<'_>,
    plugin_id: String,
    options: Option<PluginPickOptions>,
) -> AppResult<Vec<String>> {
    let service = service.inner().clone();
    let options = options.unwrap_or_default();
    blocking::run(move || {
        service.require_permission(&plugin_id, "files")?;
        let mut builder = app.dialog().file();
        if let Some(title) = options.title.as_deref().filter(|t| !t.is_empty()) {
            builder = builder.set_title(title);
        }
        for filter in &options.filters {
            let exts: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            builder = builder.add_filter(&filter.name, &exts);
        }
        let picked = match (options.directory, options.multiple) {
            (true, true) => builder.blocking_pick_folders(),
            (true, false) => builder.blocking_pick_folder().map(|p| vec![p]),
            (false, true) => builder.blocking_pick_files(),
            (false, false) => builder.blocking_pick_file().map(|p| vec![p]),
        }
        .unwrap_or_default();
        let mut paths = Vec::new();
        for file in picked {
            let path = file
                .into_path()
                .map_err(|e| AppError::from(format!("选中的路径无法使用：{e}")))?;
            if options.directory {
                service.grant_root(&plugin_id, &path)?;
            }
            paths.push(path.to_string_lossy().to_string());
        }
        Ok(paths)
    })
    .await
}

/// 往授权目录里铺文件（从不覆盖已有文件）。
#[tauri::command]
pub async fn plugin_fs_write_tree(
    service: Svc<'_>,
    plugin_id: String,
    target_dir: String,
    files: Vec<PluginTreeFile>,
    dirs: Option<Vec<String>>,
) -> AppResult<PluginTreeReport> {
    let service = service.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "fs")?;
        service.write_tree(&plugin_id, &target_dir, &files, &dirs.unwrap_or_default())
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWorkspaceCreated {
    pub workspace: Workspace,
    /// 带了 `files` / `dirs` 时铺文件的结果。
    pub scaffold: Option<PluginTreeReport>,
}

/// 新建工作空间。带 `path` 时它成为该插件的 `fs` 授权根目录；带 `files` / `dirs`（要 `fs`）时
/// 先在目录里铺好文件再登记工作空间——工作空间初始化只在缺 CLAUDE.md 时写通用模板，
/// 这样留下的是插件自己的模板（同内置资料空间的顺序）。
#[tauri::command]
pub async fn plugin_workspace_create(
    service: Svc<'_>,
    workspaces: State<'_, Arc<WorkspaceService>>,
    plugin_id: String,
    name: String,
    path: Option<String>,
    files: Option<Vec<PluginTreeFile>>,
    dirs: Option<Vec<String>>,
) -> AppResult<PluginWorkspaceCreated> {
    let service = service.inner().clone();
    let workspaces = workspaces.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "workspaces")?;
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::from("工作空间名不能为空"));
        }
        if workspaces.get_workspace(&name).is_ok() {
            return Err(AppError::from(format!("工作空间「{name}」已存在")));
        }
        let files = files.unwrap_or_default();
        let dirs = dirs.unwrap_or_default();
        let root = path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(resolve_user_path)
            .transpose()?;
        let scaffold = match &root {
            Some(root) if !files.is_empty() || !dirs.is_empty() => {
                service.require_permission(&plugin_id, "fs")?;
                Some(service.prepare_workspace_root(&plugin_id, root, &files, &dirs)?)
            }
            Some(root) => {
                service.grant_root(&plugin_id, root)?;
                None
            }
            None if !files.is_empty() || !dirs.is_empty() => {
                return Err(AppError::from("铺文件需要指定工作空间目录 path"));
            }
            None => None,
        };
        let root_str = root.map(|r| r.to_string_lossy().to_string());
        let workspace = workspaces
            .create_workspace(&name, root_str.as_deref())
            .map_err(AppError::from)?;
        Ok(PluginWorkspaceCreated {
            workspace,
            scaffold,
        })
    })
    .await
}

/// 把目录登记为工作空间的项目；已登记过时返回已有的那个。
#[tauri::command]
pub async fn plugin_workspace_add_project(
    service: Svc<'_>,
    workspaces: State<'_, Arc<WorkspaceService>>,
    plugin_id: String,
    workspace_name: String,
    path: String,
) -> AppResult<WorkspaceProject> {
    let service = service.inner().clone();
    let workspaces = workspaces.inner().clone();
    blocking::run(move || {
        service.require_permission(&plugin_id, "workspaces")?;
        let resolved = resolve_user_path(&path)?;
        let path_str = resolved.to_string_lossy().to_string();
        match workspaces.add_project(&workspace_name, &path_str) {
            Ok(project) => Ok(project),
            Err(error) if error.starts_with("PROJECT_ALREADY_EXISTS:") => workspaces
                .get_workspace(&workspace_name)
                .map_err(AppError::from)?
                .projects
                .into_iter()
                .find(|p| p.path == path_str)
                .ok_or_else(|| AppError::from(error)),
            Err(error) => Err(AppError::from(error)),
        }
    })
    .await
}
