use super::*;
use tempfile::TempDir;

fn service() -> (TempDir, TempDir, McpConfigService) {
    let data = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let paths = AppPaths::new(Some(data.path().to_string_lossy().to_string()));
    (data, project, McpConfigService::with_paths(Arc::new(paths)))
}

fn stdio(command: &str) -> McpServerConfig {
    McpServerConfig {
        command: command.to_string(),
        args: vec!["-y".into(), "pkg".into()],
        env: HashMap::from([("API_KEY".to_string(), "k".to_string())]),
        descriptions: BTreeMap::new(),
        extra: BTreeMap::new(),
    }
}

#[test]
fn descriptions_persist_in_layer_but_never_reach_the_cli() {
    let (_data, project, svc) = service();
    let path = project.path().to_string_lossy().to_string();
    let mut config = stdio("npx");
    config.descriptions.insert("zh-CN".into(), "查文档".into());
    config
        .descriptions
        .insert("en".into(), "Look up docs".into());
    svc.upsert_mcp_server(&path, "docs", config).unwrap();

    let stored = svc.get_mcp_server(&path, "docs").unwrap().unwrap();
    assert_eq!(stored.descriptions["en"], "Look up docs");

    let json = effective_servers_to_json(&svc.effective_servers(None, &path));
    assert!(json["docs"].get("descriptions").is_none());
    assert_eq!(json["docs"]["command"], "npx");

    let bare = stdio("npx");
    let raw = serde_json::to_value(&bare).unwrap();
    assert!(
        raw.get("descriptions").is_none(),
        "empty map must not be written"
    );
}

#[test]
fn project_layer_lives_in_ccpanes_and_writes_gitignore_guard() {
    let (_data, project, svc) = service();
    let path = project.path().to_string_lossy().to_string();
    assert!(svc.list_mcp_servers(&path).unwrap().is_empty());

    svc.upsert_mcp_server(&path, "fetch", stdio("npx")).unwrap();
    assert!(project.path().join(".ccpanes/mcp.json").is_file());
    assert!(project.path().join(".ccpanes/.gitignore").is_file());
    assert!(
        !project.path().join(".claude").exists(),
        "legacy file must not be written"
    );

    let servers = svc.list_mcp_servers(&path).unwrap();
    assert_eq!(servers["fetch"].command, "npx");
    assert_eq!(servers["fetch"].env["API_KEY"], "k");
    assert!(svc.remove_mcp_server(&path, "fetch").unwrap());
    assert!(!svc.remove_mcp_server(&path, "fetch").unwrap());
}

#[test]
fn workspace_layer_lives_under_workspace_dir() {
    let (data, _project, svc) = service();
    let layer = McpLayer::Workspace {
        workspace_name: "team".into(),
    };
    svc.upsert(&layer, "context7", stdio("npx")).unwrap();
    assert!(data.path().join("workspaces/team/mcp.json").is_file());
    assert_eq!(svc.get(&layer, "context7").unwrap().unwrap().command, "npx");
    assert!(svc
        .upsert(
            &McpLayer::Workspace {
                workspace_name: "../x".into()
            },
            "a",
            stdio("a")
        )
        .is_err());
}

#[test]
fn effective_merge_project_overrides_workspace() {
    let (_data, project, svc) = service();
    let path = project.path().to_string_lossy().to_string();
    let ws = McpLayer::Workspace {
        workspace_name: "team".into(),
    };
    svc.upsert(&ws, "shared", stdio("ws-cmd")).unwrap();
    svc.upsert(&ws, "only-ws", stdio("ws-only")).unwrap();
    svc.upsert_mcp_server(&path, "shared", stdio("proj-cmd"))
        .unwrap();
    svc.upsert_mcp_server(&path, "only-proj", stdio("proj-only"))
        .unwrap();

    let effective = svc.effective_servers(Some("team"), &path);
    let by_name: BTreeMap<_, _> = effective.iter().map(|s| (s.name.as_str(), s)).collect();
    assert_eq!(by_name.len(), 3);
    assert_eq!(by_name["shared"].config.command, "proj-cmd");
    assert_eq!(by_name["shared"].layer, McpLayerKind::Project);
    assert_eq!(by_name["only-ws"].layer, McpLayerKind::Workspace);
    assert_eq!(by_name["only-proj"].layer, McpLayerKind::Project);

    // 没有工作空间时只剩项目层
    assert_eq!(svc.effective_servers(None, &path).len(), 2);

    let json = effective_servers_to_json(&effective);
    assert_eq!(json["only-ws"]["command"], "ws-only");
    assert!(
        json["only-ws"].get("extra").is_none(),
        "extra must be flattened, not nested"
    );
}

#[test]
fn http_entries_and_unknown_fields_round_trip() {
    let (_data, project, svc) = service();
    let path = project.path().to_string_lossy().to_string();
    std::fs::create_dir_all(project.path().join(".ccpanes")).unwrap();
    std::fs::write(
        project.path().join(".ccpanes/mcp.json"),
        r#"{"mcpServers":{"remote":{"type":"http","url":"https://x/mcp","headers":{"A":"b"}}},"note":"keep"}"#,
    )
    .unwrap();
    let remote = svc.get_mcp_server(&path, "remote").unwrap().unwrap();
    assert!(remote.is_http());
    assert_eq!(remote.extra["url"], "https://x/mcp");

    svc.upsert_mcp_server(&path, "local", stdio("node"))
        .unwrap();
    let raw: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(project.path().join(".ccpanes/mcp.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(raw["note"], "keep");
    assert_eq!(raw["mcpServers"]["remote"]["type"], "http");
    assert_eq!(raw["mcpServers"]["remote"]["headers"]["A"], "b");
    assert!(raw["mcpServers"]["local"].get("extra").is_none());
}

#[test]
fn legacy_settings_are_read_only_and_importable() {
    let (data, project, svc) = service();
    let path = project.path().to_string_lossy().to_string();
    let claude_dir = project.path().join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let legacy_raw = r#"{"mcpServers":{"fetch":{"command":"npx","args":["-y","fetch"]},"db":{"command":"db"}},"permissions":{"allow":["Bash"]}}"#;
    std::fs::write(claude_dir.join("settings.local.json"), legacy_raw).unwrap();

    let legacy = svc.list_legacy_project_servers(&path).unwrap();
    assert_eq!(legacy.len(), 2);

    let ws = McpLayer::Workspace {
        workspace_name: "team".into(),
    };
    svc.upsert(&ws, "db", stdio("mine")).unwrap();
    let imported = svc
        .import_legacy_project_servers(&path, &ws, false)
        .unwrap();
    assert_eq!(
        imported,
        vec!["fetch".to_string()],
        "existing 'db' kept without overwrite"
    );
    assert_eq!(svc.get(&ws, "db").unwrap().unwrap().command, "mine");
    assert!(data.path().join("workspaces/team/mcp.json").is_file());

    let imported = svc.import_legacy_project_servers(&path, &ws, true).unwrap();
    assert_eq!(imported.len(), 2);
    assert_eq!(svc.get(&ws, "db").unwrap().unwrap().command, "db");

    // 旧文件一个字节都没动
    assert_eq!(
        std::fs::read_to_string(claude_dir.join("settings.local.json")).unwrap(),
        legacy_raw
    );
}
