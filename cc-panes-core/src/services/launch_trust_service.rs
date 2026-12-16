//! 本机启动前替用户信任「已登记」的目录（设置 `terminal.autoTrustRegisteredProjects`）。
//!
//! 这里只判断运行时与开关、收集登记信息；信任写到哪、怎么写由适配器的 `prepare_trust` 决定。

use crate::models::{CliTool, CreateSessionRequest};
use crate::services::{account_dirs, ProviderService, SettingsService, WorkspaceService};
use cc_cli_adapters::{CliToolRegistry, TrustRequest};
use std::path::{Path, PathBuf};

/// 对 `cli_tools` 中支持按登记信任的每个 CLI 准备信任；任何失败都不影响启动。
pub fn prepare_registered_trust(
    registry: &CliToolRegistry,
    settings: &SettingsService,
    workspaces: &WorkspaceService,
    providers: &ProviderService,
    request: &CreateSessionRequest,
    cli_tools: &[CliTool],
) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    prepare_registered_trust_at(
        &home, registry, settings, workspaces, providers, request, cli_tools,
    );
}

fn prepare_registered_trust_at(
    home: &Path,
    registry: &CliToolRegistry,
    settings: &SettingsService,
    workspaces: &WorkspaceService,
    providers: &ProviderService,
    request: &CreateSessionRequest,
    cli_tools: &[CliTool],
) {
    if request.ssh.is_some() || request.wsl.is_some() {
        return;
    }
    let mut adapters = Vec::new();
    for cli_tool in cli_tools {
        let id = cli_tool.as_id();
        if adapters.iter().any(|(known, _)| *known == id) {
            continue;
        }
        if let Some(adapter) = registry.get(id) {
            if adapter.trusts_registered_directories() {
                adapters.push((id, adapter));
            }
        }
    }
    if adapters.is_empty()
        || !settings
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

    let extra_account_dirs = settings.get_settings().account_dirs;
    for (id, adapter) in adapters {
        let mut config_dirs = login_dirs(providers, request, id);
        config_dirs.extend(account_dirs::existing_dirs(&extra_account_dirs, id, home));
        adapter.prepare_trust(&TrustRequest::RegisteredLocal {
            home,
            launch_dirs: &launch_dirs,
            registered_dirs: &registered_dirs,
            config_dirs: &config_dirs,
        });
    }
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
mod tests {
    use super::*;
    use cc_cli_adapters::{
        CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
    };
    use std::sync::{Arc, Mutex};

    /// （CLI id，启动目录，已登记目录，配置目录）
    type SeenRequest = (String, Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>);

    /// 只记录请求、不碰磁盘的适配器：真实适配器会写用户配置。
    struct RecordingAdapter {
        info: CliToolInfo,
        caps: CliToolCapabilities,
        trusts: bool,
        seen: Arc<Mutex<Vec<SeenRequest>>>,
    }

    impl CliToolAdapter for RecordingAdapter {
        fn info(&self) -> &CliToolInfo {
            &self.info
        }
        fn capabilities(&self) -> &CliToolCapabilities {
            &self.caps
        }
        fn descriptor(&self) -> &'static cc_cli_adapters::descriptor::CliDescriptor {
            unreachable!("trust preparation never reads the descriptor")
        }
        fn build_command(&self, _ctx: &CliAdapterContext) -> anyhow::Result<CliCommandResult> {
            unreachable!("trust preparation never builds a command")
        }
        fn trusts_registered_directories(&self) -> bool {
            self.trusts
        }
        fn prepare_trust(&self, request: &TrustRequest<'_>) {
            if let TrustRequest::RegisteredLocal {
                launch_dirs,
                registered_dirs,
                config_dirs,
                ..
            } = request
            {
                self.seen.lock().unwrap().push((
                    self.info.id.clone(),
                    launch_dirs.to_vec(),
                    registered_dirs.to_vec(),
                    config_dirs.to_vec(),
                ));
            }
        }
    }

    #[test]
    fn asks_only_declaring_adapters_for_enabled_local_launches() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.to_string_lossy().into_owned();
        let settings = SettingsService::new_with_config_path(dir.path().join("config.toml"));
        let workspaces = WorkspaceService::new(dir.path().join("workspaces"));
        workspaces.create_workspace("ws", None).unwrap();
        workspaces.add_project("ws", &project).unwrap();
        let providers = ProviderService::new(dir.path().join("providers.json"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut registry = CliToolRegistry::new();
        for (id, trusts) in [("claude", true), ("pi", false)] {
            registry.register(Arc::new(RecordingAdapter {
                info: CliToolInfo {
                    id: id.into(),
                    ..Default::default()
                },
                caps: Default::default(),
                trusts,
                seen: seen.clone(),
            }));
        }
        let mut request: CreateSessionRequest = serde_json::from_value(serde_json::json!({
            "projectPath": project, "cols": 80, "rows": 24, "yoloMode": true,
        }))
        .unwrap();
        let run = |request: &CreateSessionRequest, tools: &[CliTool]| {
            prepare_registered_trust_at(
                dir.path(),
                &registry,
                &settings,
                &workspaces,
                &providers,
                request,
                tools,
            );
            std::mem::take(&mut *seen.lock().unwrap())
        };

        assert!(
            run(&request, &[CliTool::Claude]).is_empty(),
            "开关默认关闭时不写信任"
        );

        let mut enabled = settings.get_settings();
        enabled.terminal.auto_trust_registered_projects = true;
        let account = dir.path().join("accounts/a/config");
        std::fs::create_dir_all(&account).unwrap();
        let pattern = format!("{}/accounts/*/config", dir.path().display());
        enabled.account_dirs = account_dirs::claude_settings(&[&pattern], None);
        settings.update_settings(enabled).unwrap();

        assert!(
            run(&request, &[CliTool::Pi, CliTool::None]).is_empty(),
            "YOLO 不隐含项目信任"
        );
        let asked = run(&request, &[CliTool::Claude, CliTool::Claude]);
        assert_eq!(asked.len(), 1, "同一个 CLI 只准备一次");
        assert_eq!(asked[0].0, "claude");
        assert_eq!(asked[0].1, vec![PathBuf::from(&project)]);
        assert_eq!(asked[0].2.len(), 1);
        assert_eq!(asked[0].3, vec![account], "额外账号目录由设置解析后传入");

        request.wsl =
            Some(serde_json::from_value(serde_json::json!({"remotePath": "/p"})).unwrap());
        assert!(
            run(&request, &[CliTool::Claude]).is_empty(),
            "WSL 启动不写宿主信任"
        );
    }
}
