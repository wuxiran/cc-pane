//! DeepSeek Harness（`dsh --profile acp`）作为 Agent Chat 引擎的启动装配。
//!
//! 注册表里 `dsh` 只是一行（`dsh --profile acp`）；真正的启动描述在这里补齐，
//! 与 web 窗格（`dsh_commands::build_spec`）同一套注入来源：
//!
//! - Node：按 dsh 的 `engines.node` 挑（宿主 PATH 上的 Node 常常太旧）；
//! - `$DSH_HOME`：`<data>/dsh-acp/<workspaceKey>/`，不碰用户的 `~/.dsh`；
//! - Provider：CC-Panes 的 Provider → env（DeepSeek 官方 key → `DEEPSEEK_API_KEY`）；
//! - skills：托管 skill 目录经 `--patch` 注入；
//! - MCP：ccpanes MCP（Agent Chat 服务已下发）+ 正在运行的共享 MCP（http），
//!   都走 ACP `session/new` 的 `mcpServers`——dsh 只广告 `mcpCapabilities.http`。
//!
//! 每一项都可缺失（同 web 窗格的取舍）：缺 Provider 只是没有 key，缺 skills
//! 只是少几个 skill；**只有 Node / dsh 本身不可用才拒绝启动**，并给出明确原因。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use crate::services::AcpLaunchSpec;
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::dsh::DshLaunchSpec;
use cc_panes_core::models::Workspace;
use cc_panes_core::services::{
    DshService, ProviderService, SettingsService, SharedMcpService, WorkspaceService,
};
use cc_panes_core::utils::AppPaths;

pub const DSH_ENGINE: &str = "dsh";

/// 用户在 `[cliLaunchers.overrides.dsh]` 里指定的 dsh 路径。
pub fn executable_override(settings: &SettingsService) -> Option<String> {
    settings
        .get_settings()
        .cli_launchers
        .command_for(DSH_ENGINE)
        .map(str::to_string)
}

/// 引擎列表的可用性：dsh 找得到**且**有满足其 `engines.node` 的 Node。
/// 不可用时返回原因（进引擎列表的 requirement，用户一眼看到缺的是什么）。
pub fn availability(executable_override: Option<&str>) -> Result<(), String> {
    cc_panes_core::services::dsh_service::resolve_dsh_command(executable_override).map(|_| ())
}

/// 把注册表给的通用启动描述改写成 dsh 专用形态。非 dsh / 远端会话原样返回。
pub async fn prepare(app: &AppHandle, spec: &mut AcpLaunchSpec) -> AppResult<()> {
    if spec.engine_id != DSH_ENGINE || spec.remote.is_some() {
        return Ok(());
    }
    let app_paths = app.state::<Arc<AppPaths>>().inner().clone();
    let dsh = app.state::<Arc<DshService>>().inner().clone();
    let providers = app.state::<Arc<ProviderService>>().inner().clone();
    let workspaces = app.state::<Arc<WorkspaceService>>().inner().clone();
    let settings = app.state::<Arc<SettingsService>>().inner().clone();
    let shared_mcp = app.state::<Arc<SharedMcpService>>().inner().clone();
    let cwd = spec.cwd.clone();

    let (launch, shared) = tauri::async_runtime::spawn_blocking(move || {
        let workspace_path = workspaces
            .list_workspaces()
            .ok()
            .and_then(|list| workspace_path_for(&list, Path::new(&cwd)));
        let mut materials = DshLaunchSpec {
            project_dir: Some(cwd),
            workspace_path,
            executable_override: executable_override(&settings),
            ..Default::default()
        };
        let skills_dir = app_paths.skills_dir().join("builtin");
        if skills_dir.is_dir() {
            materials
                .skill_dirs
                .push(skills_dir.to_string_lossy().into_owned());
        }
        DshService::apply_providers(
            &mut materials,
            &providers.list_providers_with_default_secret(),
        );
        let shared = shared_mcp_servers(shared_mcp.get_running_servers_urls());
        dsh.prepare_acp(&materials).map(|launch| (launch, shared))
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
    .map_err(|message| AppError::coded("ACP_ENGINE_UNAVAILABLE", message))?;

    info!(
        dsh_home = %launch.dsh_home.display(),
        node = launch.node_version.as_deref().unwrap_or("?"),
        dsh = launch.dsh_version.as_deref().unwrap_or("?"),
        shared_mcp = shared.len(),
        "prepared DeepSeek Harness ACP launch"
    );
    spec.command = launch.program;
    spec.args = launch.args;
    spec.env.extend(launch.env);
    for server in shared {
        let name = server.get("name").and_then(Value::as_str);
        if spec
            .mcp_servers
            .iter()
            .any(|existing| existing.get("name").and_then(Value::as_str) == name)
        {
            continue;
        }
        spec.mcp_servers.push(server);
    }
    Ok(())
}

/// 正在运行的共享 MCP（`name → http url`）→ ACP http 形态的 `mcpServers` 条目。
///
/// 共享 MCP 以 http 形态暴露（stdio 服务器由 CC-Panes 的 mcp-proxy 桥成 http），
/// 正好对上 dsh 只广告 http 的能力；没在运行的不下发（死端点只会让会话报错）。
fn shared_mcp_servers(urls: std::collections::HashMap<String, String>) -> Vec<Value> {
    let mut names: Vec<_> = urls.into_iter().collect();
    names.sort();
    names
        .into_iter()
        .filter(|(name, _)| name != "ccpanes")
        .map(|(name, url)| json!({"type": "http", "name": name, "url": url, "headers": []}))
        .collect()
}

/// cwd 属于哪个工作空间：决定复用哪个 `$DSH_HOME`（会话目录随之共享，
/// `session/resume` 才找得到同工作空间的旧会话）。
///
/// 匹配工作空间自己的目录或其下任一（未归档）项目，取最具体的那个；
/// 都不匹配时 None（落到共享的 "default" home）。
fn workspace_path_for(workspaces: &[Workspace], cwd: &Path) -> Option<String> {
    let normalize = |raw: &str| -> PathBuf {
        let path = PathBuf::from(raw);
        std::fs::canonicalize(&path).unwrap_or(path)
    };
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut best: Option<(usize, String)> = None;
    for workspace in workspaces.iter().filter(|ws| ws.archived_at.is_none()) {
        // 没有目录的工作空间用 id 作稳定身份（名字会改，id 不会）。
        let identity = workspace
            .path
            .clone()
            .unwrap_or_else(|| format!("ccpanes-workspace/{}", workspace.id));
        let roots = workspace.path.iter().cloned().chain(
            workspace
                .projects
                .iter()
                .filter(|project| project.archived_at.is_none())
                .map(|project| project.path.clone()),
        );
        for root in roots {
            let root = normalize(&root);
            if !cwd.starts_with(&root) {
                continue;
            }
            let depth = root.components().count();
            if best
                .as_ref()
                .is_none_or(|(best_depth, _)| depth > *best_depth)
            {
                best = Some((depth, identity.clone()));
            }
        }
    }
    if best.is_none() {
        warn!(cwd = %cwd.display(), "dsh chat cwd belongs to no workspace; using the default DSH_HOME");
    }
    best.map(|(_, identity)| identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(id: &str, path: Option<&str>, projects: &[&str]) -> Workspace {
        let mut value = json!({
            "id": id,
            "name": id,
            "createdAt": "2026-12-04T00:00:00Z",
            "projects": projects
                .iter()
                .enumerate()
                .map(|(i, p)| json!({"id": format!("{id}-{i}"), "path": p}))
                .collect::<Vec<_>>(),
        });
        if let Some(path) = path {
            value["path"] = json!(path);
        }
        serde_json::from_value(value).expect("workspace fixture")
    }

    #[test]
    fn cwd_maps_to_the_most_specific_workspace() {
        let root = tempfile::tempdir().unwrap();
        let outer = root.path().join("outer");
        let inner = outer.join("repo");
        let deep = inner.join("src");
        std::fs::create_dir_all(&deep).unwrap();
        let list = vec![
            workspace("broad", Some(outer.to_str().unwrap()), &[]),
            workspace("narrow", None, &[inner.to_str().unwrap()]),
        ];
        assert_eq!(
            workspace_path_for(&list, &deep).as_deref(),
            Some("ccpanes-workspace/narrow")
        );
        assert_eq!(
            workspace_path_for(&list, &outer).as_deref(),
            Some(outer.to_str().unwrap())
        );
        assert_eq!(workspace_path_for(&list, root.path()), None);
    }

    #[test]
    fn shared_mcp_entries_are_http_and_never_shadow_ccpanes() {
        let urls = std::collections::HashMap::from([
            (
                "wechat".to_string(),
                "http://127.0.0.1:3102/mcp".to_string(),
            ),
            ("ccpanes".to_string(), "http://127.0.0.1:1/mcp".to_string()),
            (
                "cc-memory".to_string(),
                "http://127.0.0.1:3101/mcp".to_string(),
            ),
        ]);
        let servers = shared_mcp_servers(urls);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["name"], "cc-memory");
        assert!(servers.iter().all(|s| s["type"] == "http"));
    }
}
