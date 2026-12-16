use super::super::DshCommand;
use super::*;
use crate::utils::AppPaths;
use std::sync::Mutex;

fn service_with(command: DshCommand) -> (tempfile::TempDir, DshService) {
    let temp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
    let mut service = DshService::new(&paths);
    service.command = Mutex::new(Some((None, command)));
    (temp, service)
}

fn fake_command() -> DshCommand {
    DshCommand {
        program: PathBuf::from("/opt/node26/bin/node"),
        prefix_args: vec!["/opt/node26/lib/node_modules/@deepseek-ai/dsh/lib/bin.js".into()],
        node_bin_dir: Some(PathBuf::from("/opt/node26/bin")),
        node_version: Some("v26.13.1".into()),
        dsh_version: Some("0.2.2-rc.5".into()),
    }
}

#[test]
fn acp_launch_runs_bin_js_on_the_chosen_node_in_the_shared_home() {
    let (temp, service) = service_with(fake_command());
    let spec = DshLaunchSpec {
        workspace_path: Some("/ws/demo".into()),
        skill_dirs: vec!["/managed/skills".into()],
        mcp_url: Some("http://127.0.0.1:1/mcp".into()),
        env: vec![("DEEPSEEK_API_KEY".into(), "sk-x".into())],
        ..Default::default()
    };
    let launch = service.prepare_acp(&spec).unwrap();

    assert_eq!(launch.program, "/opt/node26/bin/node");
    assert!(launch.args[0].ends_with("lib/bin.js"));
    assert_eq!(&launch.args[1..3], ["--profile", "acp"]);
    assert_eq!(launch.args[3], "--patch");

    // 与 web 窗格同一个托管 home；patch 在 overlay 目录、按工作空间分文件。
    assert_eq!(launch.dsh_home, temp.path().join("dsh-home"));
    assert_eq!(launch.profile, "acp", "没有第三方插件时直接用 acp profile");
    assert!(launch.args[4].contains("dsh-overlay"));
    assert!(launch.args[4].contains("acp-demo-"));
    let env: std::collections::HashMap<_, _> = launch.env.iter().cloned().collect();
    assert_eq!(
        env["DSH_HOME"],
        launch.dsh_home.to_string_lossy().into_owned()
    );
    assert_eq!(env["DEEPSEEK_API_KEY"], "sk-x");
    assert!(env["PATH"].starts_with("/opt/node26/bin"));

    // MCP 走 ACP 的 mcpServers，不进 patch；skills 进 patch。
    let patch = std::fs::read_to_string(&launch.args[4]).unwrap();
    assert!(!patch.contains("dsh-mcp-client"), "{patch}");
    assert!(patch.contains("/managed/skills"), "{patch}");
}

#[test]
fn acp_launch_without_materials_has_no_patch_flag() {
    let (_temp, service) = service_with(fake_command());
    let launch = service.prepare_acp(&DshLaunchSpec::default()).unwrap();
    assert_eq!(launch.args.len(), 3);
    assert!(launch.dsh_home.ends_with("dsh-home"));
}

#[test]
fn derived_profile_carries_third_party_bundles_from_web_and_acp() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let write = |profile: &str, manifest: Value| {
        let dir = home.join("profiles").join(profile);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
    };
    write(
        "web",
        json!({
            "dependencies": {"web-plugin": "link:/p/web", "@deepseek-ai/dsh-hooks-claude-code": "0.2.2-rc.5", "a-lib": "^1"},
            "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app",
                "@deepseek-ai/dsh-experimental-session-search", "web-plugin"]}}
        }),
    );
    assert!(derived_acp_manifest(&home.join("nowhere")).is_none());
    write(
        "acp",
        json!({
            "dependencies": {"acp-plugin": "^2"},
            "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-acp-app", "acp-plugin"]}}
        }),
    );
    let manifest = derived_acp_manifest(home).unwrap();
    assert_eq!(
        bundles_of(&manifest),
        [
            "@deepseek-ai/dsh-base",
            "@deepseek-ai/dsh-acp-app",
            "web-plugin",
            "acp-plugin"
        ],
        "只带依赖背书的第三方 bundle；web 专属的官方 bundle 不进 ACP"
    );
    let deps = manifest["dependencies"].as_object().unwrap();
    assert!(deps.contains_key("a-lib"));
    assert!(!deps.contains_key("@deepseek-ai/dsh-hooks-claude-code"));
}

/// 本机联调：把真实解析出的启动描述写成 JSON，交给外部 ACP 探针去跑。
/// `DSH_LIVE_DATA=<dir> DSH_LIVE_OUT=<file> cargo test -p cc-panes-core live_acp_launch -- --ignored`
#[test]
#[ignore = "needs a real dsh install"]
fn live_acp_launch() {
    use crate::models::provider::{Provider, ProviderModel, ProviderType};
    let data = std::env::var("DSH_LIVE_DATA").expect("DSH_LIVE_DATA");
    let out = std::env::var("DSH_LIVE_OUT").expect("DSH_LIVE_OUT");
    let paths = AppPaths::new(Some(data.clone()));
    let service = DshService::new(&paths);
    let skills = PathBuf::from(&data).join("skills");
    std::fs::create_dir_all(skills.join("ccpanes-probe")).unwrap();
    std::fs::write(
        skills.join("ccpanes-probe").join("SKILL.md"),
        "---\nname: ccpanes-probe\ndescription: probe skill injected by CC-Panes\n---\nSay probe.\n",
    )
    .unwrap();
    let mut spec = DshLaunchSpec {
        workspace_path: Some("/ws/live-probe".into()),
        skill_dirs: vec![skills.to_string_lossy().into_owned()],
        ..Default::default()
    };
    let fake = Provider {
        id: "probe-gw".into(),
        name: "Probe Gateway".into(),
        provider_type: ProviderType::OpenAI,
        api_key: Some("sk-not-a-real-key".into()),
        base_url: Some("http://127.0.0.1:9/v1".into()),
        models: vec![ProviderModel {
            id: "probe-model".into(),
            ..Default::default()
        }],
        ..Provider::default()
    };
    DshService::apply_providers(&mut spec, &[fake]);
    let launch = service.prepare_acp(&spec).unwrap();
    let json = serde_json::json!({
        "profile": launch.profile,
        "program": launch.program,
        "args": launch.args,
        "env": launch.env.iter().cloned().collect::<std::collections::HashMap<_, _>>(),
        "dshHome": launch.dsh_home,
        "node": launch.node_version,
        "dsh": launch.dsh_version,
    });
    std::fs::write(out, serde_json::to_string_pretty(&json).unwrap()).unwrap();
}
