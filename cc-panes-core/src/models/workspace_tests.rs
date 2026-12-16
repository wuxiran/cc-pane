use super::{
    Workspace, WorkspaceCliEnvironmentDefaults, WorkspaceLaunchEnvironment, WorkspaceProject,
};

#[test]
fn deserialize_workspace_uses_local_environment_by_default() {
    let json = r#"{
            "id": "ws-1",
            "name": "workspace-1",
            "createdAt": "2026-04-02T00:00:00Z",
            "projects": []
        }"#;

    let workspace: Workspace = serde_json::from_str(json).expect("workspace should deserialize");
    assert_eq!(
        workspace.default_environment,
        WorkspaceLaunchEnvironment::Local
    );
    assert!(workspace.cli_environment_defaults.is_none());
    assert!(workspace.wsl.is_none());
    assert!(workspace.ssh_launch.is_none());
    assert!(workspace.group.is_none());
    assert!(workspace.color.is_none());
}

#[test]
fn deserialize_workspace_partial_cli_environment_defaults() {
    let json = r#"{
            "id": "ws-1",
            "name": "workspace-1",
            "createdAt": "2026-04-02T00:00:00Z",
            "projects": [],
            "cliEnvironmentDefaults": {
                "codex": "wsl"
            }
        }"#;

    let workspace: Workspace = serde_json::from_str(json).expect("workspace should deserialize");
    let defaults = workspace
        .cli_environment_defaults
        .expect("cli defaults should deserialize");
    assert_eq!(defaults.claude, None);
    assert_eq!(defaults.codex, Some(WorkspaceLaunchEnvironment::Wsl));
}

#[test]
fn serialize_workspace_skips_empty_cli_environment_defaults() {
    let workspace = Workspace::new("workspace-1".to_string(), None);

    let value = serde_json::to_value(&workspace).expect("serialize workspace");

    assert!(value.get("cliEnvironmentDefaults").is_none());
}

#[test]
fn serialize_workspace_skips_empty_cli_entries() {
    let mut workspace = Workspace::new("workspace-1".to_string(), None);
    workspace.cli_environment_defaults = Some(WorkspaceCliEnvironmentDefaults {
        claude: Some(WorkspaceLaunchEnvironment::Wsl),
        codex: None,
    });

    let value = serde_json::to_value(&workspace).expect("serialize workspace");

    assert_eq!(value["cliEnvironmentDefaults"]["claude"], "wsl");
    assert!(value["cliEnvironmentDefaults"].get("codex").is_none());
}

#[test]
fn workspace_group_and_color_round_trip_and_skip_when_empty() {
    let mut workspace = Workspace::new("workspace-1".to_string(), None);
    workspace.group = Some("客户端".to_string());
    workspace.color = Some("blue".to_string());

    let value = serde_json::to_value(&workspace).expect("serialize workspace");
    assert_eq!(value["group"], "客户端");
    assert_eq!(value["color"], "blue");

    let restored: Workspace = serde_json::from_value(value).expect("workspace should deserialize");
    assert_eq!(restored.group.as_deref(), Some("客户端"));
    assert_eq!(restored.color.as_deref(), Some("blue"));

    // 未设置时不写这两个键
    let empty = Workspace::new("workspace-1".to_string(), None);
    let value = serde_json::to_value(&empty).expect("serialize workspace");
    assert!(value.get("group").is_none());
    assert!(value.get("color").is_none());
}

#[test]
fn archived_at_round_trips_for_workspace_and_project() {
    const ARCHIVED_AT: &str = "2026-08-12T03:04:05+00:00";

    let mut workspace = Workspace::new("workspace-1".to_string(), None);
    workspace.archived_at = Some(ARCHIVED_AT.to_string());
    let value = serde_json::to_value(&workspace).expect("serialize workspace");
    assert_eq!(value["archivedAt"], ARCHIVED_AT);
    let restored: Workspace = serde_json::from_value(value).expect("workspace should deserialize");
    assert_eq!(restored.archived_at.as_deref(), Some(ARCHIVED_AT));

    let mut project = WorkspaceProject::new("D:/code/demo".to_string());
    project.archived_at = Some(ARCHIVED_AT.to_string());
    let value = serde_json::to_value(&project).expect("serialize project");
    assert_eq!(value["archivedAt"], ARCHIVED_AT);
    let restored: WorkspaceProject =
        serde_json::from_value(value).expect("project should deserialize");
    assert_eq!(restored.archived_at.as_deref(), Some(ARCHIVED_AT));
}

/// 存量 workspace.json 不得被污染：未归档时 `archivedAt` 键根本不出现。
/// 漏掉 `skip_serializing_if` 会给所有历史文件写进 `"archivedAt": null`。
#[test]
fn serialize_skips_absent_archived_at() {
    let workspace = Workspace::new("workspace-1".to_string(), None);
    let value = serde_json::to_value(&workspace).expect("serialize workspace");
    assert!(value.get("archivedAt").is_none());

    let project = WorkspaceProject::new("D:/code/demo".to_string());
    let value = serde_json::to_value(&project).expect("serialize project");
    assert!(value.get("archivedAt").is_none());
}

/// 旧文件没有该键 → 反序列化成 None（活跃），不能报错。
#[test]
fn deserialize_legacy_json_without_archived_at() {
    let json = r#"{
            "id": "ws-1",
            "name": "workspace-1",
            "createdAt": "2026-04-02T00:00:00Z",
            "projects": [
                { "id": "p-1", "path": "D:/code/demo", "alias": null }
            ]
        }"#;

    let workspace: Workspace = serde_json::from_str(json).expect("workspace should deserialize");
    assert!(workspace.archived_at.is_none());
    assert!(workspace.projects[0].archived_at.is_none());
}
