use crate::models::{Workspace, WslDistro, WslDistroState};
use crate::services::cli_sessions::{
    session_roots, store, stores, CliSessionStore, RootContext, RootPurpose,
};
use crate::services::WorkspaceService;
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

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

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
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
mod tests {
    use super::{
        collect_scan_roots, match_registered_project, normalize_path, RegisteredProject, ScanRoot,
    };
    use crate::models::{WslDistro, WslDistroState};
    use crate::services::cli_sessions::RootContext;

    fn test_ctx() -> RootContext {
        RootContext::for_home(std::path::Path::new("/nowhere/home"))
    }

    fn running_distro() -> WslDistro {
        WslDistro {
            name: "Ubuntu".to_string(),
            state: WslDistroState::Running,
            wsl_version: 2,
            is_default: true,
            default_user: Some("tester".to_string()),
            already_imported: false,
        }
    }

    #[test]
    fn startup_gate_excludes_wsl_roots_even_when_cache_says_running() {
        let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[running_distro()], false);
        assert!(roots.iter().all(|root| root.source == "local"));
    }

    #[test]
    fn periodic_scan_includes_running_wsl_cli_roots_only_when_allowed() {
        let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[running_distro()], true);
        let codex = roots
            .iter()
            .find(|root| root.source == "wsl" && root.cli_tool == "codex")
            .expect("WSL Codex root");
        let claude = roots
            .iter()
            .find(|root| root.source == "wsl" && root.cli_tool == "claude")
            .expect("WSL Claude root");
        assert!(claude
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("wsl$/Ubuntu/home/tester/.claude/projects"));
        let pi = roots
            .iter()
            .find(|root| root.source == "wsl" && root.cli_tool == "pi")
            .expect("WSL Pi root");
        let omp = roots
            .iter()
            .find(|root| root.source == "wsl" && root.cli_tool == "omp")
            .expect("WSL Oh My Pi root");
        assert_eq!(codex.wsl_distro.as_deref(), Some("Ubuntu"));
        assert_eq!(pi.wsl_distro.as_deref(), Some("Ubuntu"));
        assert_eq!(omp.wsl_distro.as_deref(), Some("Ubuntu"));
        assert!(omp
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with(".omp/agent/sessions"));
    }

    #[test]
    fn local_scan_includes_pi_agent_sessions() {
        let roots = collect_scan_roots(&test_ctx(), Vec::new(), &[], false);
        let pi = roots
            .iter()
            .find(|root| root.source == "local" && root.cli_tool == "pi")
            .expect("local Pi root");
        assert!(pi.path.ends_with(".pi/agent/sessions"));
        let omp = roots
            .iter()
            .find(|root| root.source == "local" && root.cli_tool == "omp")
            .expect("local Oh My Pi root");
        assert!(omp.path.ends_with(".omp/agent/sessions"));
    }

    /// 同一目录经符号链接学到第二次也只扫一遍；真正的新目录照加；没有索引解析器的 CLI 不加。
    #[test]
    fn learned_roots_are_merged_once_per_real_directory() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let reclaude = home.join(".rec/claude/accounts/a/config/projects");
        let custom = home.join("custom/projects");
        for dir in [&reclaude, &custom] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let learned = |cli: &str, path: &std::path::Path| {
            (cli.to_string(), path.to_string_lossy().into_owned())
        };
        let mut reported = vec![
            learned("claude", &reclaude),
            learned("claude", &custom),
            learned("gemini", home),
            learned("claude", &home.join("gone/projects")),
        ];
        #[cfg(unix)]
        {
            let alias = home.join("alias");
            std::os::unix::fs::symlink(home.join("custom"), &alias).unwrap();
            reported.push(learned("claude", &alias.join("projects")));
        }
        reported.push(learned("claude", &custom));

        let roots = collect_scan_roots(&RootContext::for_home(home), reported, &[], false);
        let claude: Vec<_> = roots
            .iter()
            .filter(|root| root.cli_tool == "claude")
            .map(|root| root.path.clone())
            .collect();
        assert_eq!(
            claude,
            vec![home.join(".claude/projects"), reclaude, custom]
        );
        assert!(roots.iter().all(|root| root.cli_tool != "gemini"));
    }

    fn wsl_root(distro: &str, is_default: bool) -> ScanRoot {
        ScanRoot {
            cli_tool: "codex",
            path: std::path::PathBuf::from("rollouts"),
            source: "wsl",
            wsl_distro: Some(distro.to_string()),
            wsl_default_distro: is_default,
        }
    }

    fn project(path: &str, name: &str, distro: Option<&str>) -> RegisteredProject {
        RegisteredProject {
            match_path_norm: normalize_path(path),
            project_path_norm: normalize_path(path),
            project_name: name.to_string(),
            workspace_name: "ws".to_string(),
            wsl_distro: distro.map(str::to_string),
        }
    }

    #[test]
    fn workspace_root_sessions_belong_to_the_workspace_but_projects_win() {
        let workspace: crate::models::Workspace = serde_json::from_value(serde_json::json!({
            "id": "w1",
            "name": "sub2api-product",
            "createdAt": "2026-01-01T00:00:00Z",
            "path": "/Users/u/Drive/workspace/sub2api-product",
            "projects": [{ "id": "p1", "path": "/Users/u/Drive/workspace/sub2api-product/api" }],
        }))
        .expect("workspace json");
        let registered = super::registered_projects_for_workspace(&workspace);
        let root = local_root();
        let at_root = match_registered_project(
            &normalize_path("/Users/u/Drive/workspace/sub2api-product"),
            &registered,
            &root,
        )
        .expect("workspace root attributed");
        assert_eq!(at_root.workspace_name, "sub2api-product");
        let in_project = match_registered_project(
            &normalize_path("/Users/u/Drive/workspace/sub2api-product/api/src"),
            &registered,
            &root,
        )
        .expect("project attributed");
        assert_eq!(in_project.project_name, "api");

        let mut broad = workspace.clone();
        broad.path = Some("/".to_string());
        assert_eq!(super::registered_projects_for_workspace(&broad).len(), 1);
    }

    fn local_root() -> ScanRoot {
        ScanRoot {
            cli_tool: "claude",
            path: std::path::PathBuf::from("projects"),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        }
    }

    #[test]
    fn drive_mnt_and_unc_forms_share_one_key() {
        let key = normalize_path(r"D:\Foo");
        assert_eq!(normalize_path("/mnt/d/Foo"), key);
        assert_eq!(normalize_path(r"\\wsl.localhost\Ubuntu\mnt\d\foo"), key);
        assert_eq!(
            normalize_path(r"\\wsl.localhost\Ubuntu\home\u\x"),
            normalize_path("/home/u/x")
        );
        assert_ne!(normalize_path("/home/u/Foo"), normalize_path("/home/u/foo"));
    }

    #[test]
    fn wsl_attribution_does_not_cross_distros() {
        let registered = vec![
            project(
                r"\\wsl.localhost\Ubuntu\home\u\x",
                "ubuntu-x",
                Some("Ubuntu"),
            ),
            project(
                r"\\wsl.localhost\Debian\home\u\x",
                "debian-x",
                Some("Debian"),
            ),
        ];
        let cwd = normalize_path("/home/u/x/src");

        let ubuntu = match_registered_project(&cwd, &registered, &wsl_root("Ubuntu", true));
        let debian = match_registered_project(&cwd, &registered, &wsl_root("Debian", false));
        let other = match_registered_project(&cwd, &registered, &wsl_root("Arch", false));

        assert_eq!(ubuntu.map(|p| p.project_name.as_str()), Some("ubuntu-x"));
        assert_eq!(debian.map(|p| p.project_name.as_str()), Some("debian-x"));
        assert!(other.is_none());
    }

    #[test]
    fn project_without_distro_belongs_to_default_distro_only() {
        let registered = vec![project(r"D:\Repo", "repo", None)];
        let cwd = normalize_path("/mnt/d/repo");

        assert!(match_registered_project(&cwd, &registered, &wsl_root("Ubuntu", true)).is_some());
        assert!(match_registered_project(&cwd, &registered, &wsl_root("Debian", false)).is_none());
    }

    #[test]
    fn local_roots_are_not_filtered_by_distro() {
        let registered = vec![project(r"D:\Repo", "repo", Some("Ubuntu"))];
        let local = ScanRoot {
            cli_tool: "claude",
            path: std::path::PathBuf::from("projects"),
            source: "local",
            wsl_distro: None,
            wsl_default_distro: false,
        };
        let cwd = normalize_path(r"d:\repo\sub");
        assert!(match_registered_project(&cwd, &registered, &local).is_some());
    }
}
