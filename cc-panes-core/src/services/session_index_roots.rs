use crate::models::{Workspace, WslDistro, WslDistroState};
use crate::repository::SessionIndexRepository;
use crate::services::cli_sessions::{
    same_dir, session_roots, store, stores, CliSessionStore, RootContext, RootPurpose,
};
use crate::services::WorkspaceService;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tracing::warn;

fn learned_source() -> &'static Mutex<Option<Weak<SessionIndexRepository>>> {
    static SOURCE: OnceLock<Mutex<Option<Weak<SessionIndexRepository>>>> = OnceLock::new();
    SOURCE.get_or_init(|| Mutex::new(None))
}

/// 给拿不到数据库的会话读取函数用，应用启动时调用一次。没注册就等于什么都没学到。
pub fn register_learned_roots_source(repo: &Arc<SessionIndexRepository>) {
    *learned_source().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(repo));
}

/// hook 学到的会话根：CLI id 与目录。
pub(crate) fn learned_roots() -> Vec<(String, String)> {
    let repo = learned_source()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(Weak::upgrade);
    repo.and_then(|repo| repo.learned_roots().ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub(super) struct ScanRoot {
    pub cli_tool: &'static str,
    pub path: PathBuf,
    pub source: &'static str,
    pub wsl_distro: Option<String>,
    /// `wsl_distro` 是否为默认发行版；本地根恒为 false。
    pub wsl_default_distro: bool,
}

#[derive(Debug, Clone)]
pub(super) struct RegisteredProject {
    pub match_path_norm: String,
    pub project_path_norm: String,
    pub project_name: String,
    pub workspace_name: String,
    pub wsl_distro: Option<String>,
}

impl ScanRoot {
    fn local(cli_tool: &'static str, path: PathBuf) -> Self {
        Self {
            cli_tool,
            path,
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        }
    }
}

fn indexed_stores() -> impl Iterator<Item = &'static dyn CliSessionStore> {
    stores().filter(|store| store.index_reader().is_some())
}

/// 要扫描的全部根：各 CLI 的目录规则 + hook 学到的目录（`learned`：CLI id 与路径）+ 在跑的 WSL。
/// 同一目录只扫一次，不管写法（符号链接等）。
pub(super) fn collect_scan_roots(
    ctx: &RootContext,
    learned: Vec<(String, String)>,
    wsl_distros: &[WslDistro],
    wsl_allowed: bool,
) -> Vec<ScanRoot> {
    let mut roots: Vec<ScanRoot> = indexed_stores()
        .flat_map(|store| {
            session_roots(store, ctx, RootPurpose::Index)
                .into_iter()
                .map(|root| ScanRoot::local(store.id(), root.dir))
        })
        .collect();
    for (cli_tool, path) in learned {
        let path = PathBuf::from(path);
        let Some(store) = store(&cli_tool).filter(|store| {
            store
                .index_reader()
                .is_some_and(|reader| reader.accepts_learned_roots())
        }) else {
            continue;
        };
        if path.is_dir() && !roots.iter().any(|root| same_dir(&root.path, &path)) {
            roots.push(ScanRoot::local(store.id(), path));
        }
    }
    if wsl_allowed {
        roots.extend(wsl_distros.iter().flat_map(wsl_scan_roots));
    }
    roots
}

/// 一个在跑的发行版里各 CLI 的默认目录。
fn wsl_scan_roots(distro: &WslDistro) -> Vec<ScanRoot> {
    let name = distro.name.trim();
    let user = distro.default_user.as_deref().map(str::trim).unwrap_or("");
    if distro.state != WslDistroState::Running || name.is_empty() || user.is_empty() {
        return Vec::new();
    }
    let home = PathBuf::from(format!(r"\\wsl$\{name}\home\{user}"));
    indexed_stores()
        .flat_map(|store| {
            store.home_roots(&home).into_iter().map(|path| {
                // UNC 路径统一用反斜杠，在哪个平台上拼都一样。
                let path = PathBuf::from(path.to_string_lossy().replace('/', r"\"));
                ScanRoot {
                    source: "wsl",
                    wsl_distro: Some(name.to_string()),
                    wsl_default_distro: distro.is_default,
                    ..ScanRoot::local(store.id(), path)
                }
            })
        })
        .collect()
}

pub(super) fn registered_projects(workspace_service: &WorkspaceService) -> Vec<RegisteredProject> {
    let workspaces = match workspace_service.list_workspaces() {
        Ok(workspaces) => workspaces,
        Err(error) => {
            warn!(err = %error, "Failed to list workspaces for session index attribution");
            return Vec::new();
        }
    };
    workspaces
        .iter()
        .flat_map(registered_projects_for_workspace)
        .collect()
}

fn registered_projects_for_workspace(workspace: &Workspace) -> Vec<RegisteredProject> {
    let mut registered: Vec<RegisteredProject> = workspace
        .projects
        .iter()
        .flat_map(|project| {
            let canonical = normalize_path(&project.path);
            let project_name = project
                .alias
                .clone()
                .unwrap_or_else(|| path_name(&project.path));
            let wsl_distro = workspace.wsl.as_ref().and_then(|wsl| wsl.distro.clone());
            let base = RegisteredProject {
                match_path_norm: canonical.clone(),
                project_path_norm: canonical.clone(),
                project_name: project_name.clone(),
                workspace_name: workspace.name.clone(),
                wsl_distro: wsl_distro.clone(),
            };
            let mut variants = vec![base];
            if let Some(remote) = project.wsl_remote_path.as_deref() {
                variants.push(RegisteredProject {
                    match_path_norm: normalize_path(remote),
                    project_path_norm: canonical,
                    project_name,
                    workspace_name: workspace.name.clone(),
                    wsl_distro,
                });
            }
            variants
        })
        .collect();
    if let Some(root) = workspace_root_entry(workspace, &registered) {
        registered.push(root);
    }
    registered
}

/// 工作空间根目录本身也是一个归属点：在根上开的对话（不在任何项目目录里）记到这个工作空间名下。
/// 项目目录更长、最长前缀匹配优先，所以项目里的会话不受影响。根是家目录 / 文件系统根这类
/// 过宽路径时不登记，免得把无关会话全揽进来。
fn workspace_root_entry(
    workspace: &Workspace,
    projects: &[RegisteredProject],
) -> Option<RegisteredProject> {
    let root = workspace
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())?;
    let canonical = normalize_path(root);
    let too_broad = canonical.trim_end_matches('/').matches('/').count() < 2
        || dirs::home_dir()
            .is_some_and(|home| normalize_path(&home.to_string_lossy()) == canonical);
    if too_broad
        || projects
            .iter()
            .any(|project| project.match_path_norm == canonical)
    {
        return None;
    }
    Some(RegisteredProject {
        match_path_norm: canonical.clone(),
        project_path_norm: canonical,
        project_name: workspace
            .alias
            .clone()
            .unwrap_or_else(|| workspace.name.clone()),
        workspace_name: workspace.name.clone(),
        wsl_distro: workspace.wsl.as_ref().and_then(|wsl| wsl.distro.clone()),
    })
}

pub(super) fn normalize_path(path: &str) -> String {
    cc_panes_paths::wsl_compare_key(path)
}

/// 按 cwd 找归属项目：取最长前缀匹配，且 WSL 扫描根只认同一发行版的项目。
///
/// 项目没配 distro（`None`）视为默认发行版；本地扫描根不按发行版过滤。
/// 这样两个发行版下的同名 Linux 路径（比较键相同）不会串到对方的项目上。
pub(super) fn match_registered_project<'a>(
    cwd_norm: &str,
    registered: &'a [RegisteredProject],
    root: &ScanRoot,
) -> Option<&'a RegisteredProject> {
    registered
        .iter()
        .filter(|project| project_on_root_distro(project, root))
        .filter(|project| path_has_prefix(cwd_norm, &project.match_path_norm))
        .max_by_key(|project| project.match_path_norm.len())
}

fn project_on_root_distro(project: &RegisteredProject, root: &ScanRoot) -> bool {
    if root.source != "wsl" {
        return true;
    }
    match (project.wsl_distro.as_deref(), root.wsl_distro.as_deref()) {
        (Some(project), Some(root)) => project.trim().eq_ignore_ascii_case(root.trim()),
        (None, Some(_)) => root.wsl_default_distro,
        (_, None) => true,
    }
}

pub(super) fn path_has_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || (!prefix.is_empty()
            && path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/')))
}

pub(super) fn path_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

#[cfg(test)]
#[path = "session_index_roots_tests.rs"]
mod tests;
