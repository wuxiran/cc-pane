//! 本机启动前替用户信任「已登记」的目录（设置 `terminal.autoTrustRegisteredProjects`）。
//!
//! 这里只判断运行时与开关、收集登记信息；信任写到哪、怎么写由适配器的 `prepare_trust` 决定。

use crate::models::CreateSessionRequest;
use crate::services::{account_dirs, ProviderService, SettingsService, WorkspaceService};
use cc_cli_adapters::{CliToolRegistry, TrustRequest};
use std::path::{Path, PathBuf};

/// 只为这次实际启动的 CLI 准备信任（它支持按登记信任时）；任何失败都不影响启动。
pub fn prepare_registered_trust(
    registry: &CliToolRegistry,
    settings: &SettingsService,
    workspaces: &WorkspaceService,
    providers: &ProviderService,
    request: &CreateSessionRequest,
) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    prepare_registered_trust_at(&home, registry, settings, workspaces, providers, request);
}

fn prepare_registered_trust_at(
    home: &Path,
    registry: &CliToolRegistry,
    settings: &SettingsService,
    workspaces: &WorkspaceService,
    providers: &ProviderService,
    request: &CreateSessionRequest,
) {
    if request.ssh.is_some() || request.wsl.is_some() {
        return;
    }
    let cli_tool = request.effective_cli_tool();
    let id = cli_tool.as_id();
    let Some(adapter) = registry
        .get(id)
        .filter(|adapter| adapter.trusts_registered_directories())
    else {
        return;
    };
    if !settings
        .get_settings()
        .terminal
        .auto_trust_registered_projects
    {
        return;
    }
    let workspaces = match workspaces.list_workspaces() {
        Ok(workspaces) => workspaces,
        Err(error) => {
            tracing::warn!(error = %error, "Skipping directory auto-trust: cannot list workspaces");
            return;
        }
    };
    let registered_dirs: Vec<PathBuf> = workspaces
        .iter()
        .flat_map(|workspace| {
            let projects = workspace
                .projects
                .iter()
                .map(|project| PathBuf::from(&project.path));
            projects.chain(workspace.path.iter().map(PathBuf::from))
        })
        .collect();
    let launch_dirs: Vec<PathBuf> = [
        request.launch_cwd.as_deref(),
        request.workspace_path.as_deref(),
        Some(request.project_path.as_str()),
    ]
    .into_iter()
    .flatten()
    .map(PathBuf::from)
    .collect();

    let mut config_dirs = login_dirs(providers, request, id);
    config_dirs.extend(account_dirs::existing_dirs(
        &settings.get_settings().account_dirs,
        id,
        home,
    ));
    adapter.prepare_trust(&TrustRequest::RegisteredLocal {
        home,
        launch_dirs: &launch_dirs,
        registered_dirs: &registered_dirs,
        config_dirs: &config_dirs,
    });
}

/// 本次供应商下该 CLI 所有登录账号的目录（各自有一份用户配置）。
fn login_dirs(
    providers: &ProviderService,
    request: &CreateSessionRequest,
    cli_id: &str,
) -> Vec<PathBuf> {
    let provider = request
        .provider_id
        .as_deref()
        .and_then(|id| providers.get_provider(id))
        .or_else(|| providers.get_default_provider_for_cli(cli_id));
    provider
        .into_iter()
        .flat_map(|provider| provider.accounts)
        .filter(|account| account.cli_tool.as_deref() == Some(cli_id))
        .filter_map(|account| account.login_dir().map(PathBuf::from))
        .collect()
}

#[cfg(test)]
#[path = "launch_trust_service_tests.rs"]
mod tests;
