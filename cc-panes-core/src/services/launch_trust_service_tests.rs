use super::*;
use crate::models::CliTool;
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
    for (id, trusts) in [("claude", true), ("codex", true), ("pi", false)] {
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
    let mut run = |cli_tool: CliTool, launch_claude: bool| {
        request.cli_tool = cli_tool;
        request.launch_claude = launch_claude;
        prepare_registered_trust_at(
            dir.path(),
            &registry,
            &settings,
            &workspaces,
            &providers,
            &request,
        );
        std::mem::take(&mut *seen.lock().unwrap())
    };

    assert!(
        run(CliTool::Claude, false).is_empty(),
        "开关默认关闭时不写信任"
    );

    let mut enabled = settings.get_settings();
    enabled.terminal.auto_trust_registered_projects = true;
    let account = dir.path().join("accounts/a/config");
    std::fs::create_dir_all(&account).unwrap();
    let pattern = format!("{}/accounts/*/config", dir.path().display());
    enabled.account_dirs = account_dirs::claude_settings(&[&pattern], None);
    settings.update_settings(enabled).unwrap();

    assert!(run(CliTool::Pi, false).is_empty(), "YOLO 不隐含项目信任");
    assert!(run(CliTool::None, false).is_empty());
    let asked = run(CliTool::Claude, false);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "claude");
    assert_eq!(asked[0].1, vec![PathBuf::from(&project)]);
    assert_eq!(asked[0].2.len(), 1);
    assert_eq!(asked[0].3, vec![account], "额外账号目录由设置解析后传入");

    // 旧字段 `launch_claude` 只在没有 `cli_tool` 时代表 Claude；否则只看实际启动的 CLI。
    let ids = |asked: Vec<SeenRequest>| asked.into_iter().map(|(id, ..)| id).collect::<Vec<_>>();
    assert_eq!(ids(run(CliTool::None, true)), ["claude"]);
    assert_eq!(ids(run(CliTool::Codex, true)), ["codex"]);
    assert!(run(CliTool::Pi, true).is_empty());

    request.cli_tool = CliTool::Claude;
    request.wsl = Some(serde_json::from_value(serde_json::json!({"remotePath": "/p"})).unwrap());
    prepare_registered_trust_at(
        dir.path(),
        &registry,
        &settings,
        &workspaces,
        &providers,
        &request,
    );
    assert!(seen.lock().unwrap().is_empty(), "WSL 启动不写宿主信任");
}
