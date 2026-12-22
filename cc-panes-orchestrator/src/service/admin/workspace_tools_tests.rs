use super::*;

/// `Database::new_in_memory` 是 core 内部的 `#[cfg(test)]`，下游 crate 用不了，
/// 与本模块其他测试一致走 `new_fallback`（内存库）。
fn make_task_binding_service() -> Arc<cc_panes_core::services::TaskBindingService> {
    let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("fallback db"));
    Arc::new(cc_panes_core::services::TaskBindingService::new(Arc::new(
        cc_panes_core::repository::TaskBindingRepository::new(db),
    )))
}

#[test]
fn mcp_archive_workspace_round_trips_and_protects_default() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
    let bindings = make_task_binding_service();
    workspace_service
        .create_workspace("ws-a", None)
        .expect("create workspace");

    let value =
        set_workspace_archived_impl(&workspace_service, &bindings, "ws-a", true).expect("archive");
    assert_eq!(value["success"], true);
    assert!(value["archivedAt"].is_string());
    // 无在途派工时不该冒出 warning 字段
    assert!(value.get("warning").is_none());

    let value =
        set_workspace_archived_impl(&workspace_service, &bindings, "ws-a", false).expect("restore");
    assert!(value["archivedAt"].is_null());

    // 空名字要在进 service 之前就被拦下
    let error = set_workspace_archived_impl(&workspace_service, &bindings, "   ", true)
        .expect_err("blank name must be rejected");
    assert!(error.contains("workspaceName"));

    // 默认工作空间不可归档，错误文案要带可识别的错误码
    workspace_service
        .ensure_default_workspace()
        .expect("ensure default");
    let error = set_workspace_archived_impl(&workspace_service, &bindings, "default", true)
        .expect_err("default workspace must be protected");
    assert!(error.contains("DEFAULT_WORKSPACE_PROTECTED"));
}

#[test]
fn mcp_archive_project_round_trips_and_hides_from_get_workspace() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
    let project_dir = dir.path().join("repo");
    std::fs::create_dir_all(&project_dir).expect("create project dir");
    workspace_service
        .create_workspace("ws-a", None)
        .expect("create workspace");
    let project = workspace_service
        .add_project("ws-a", &project_dir.to_string_lossy())
        .expect("add project");

    let value = set_workspace_project_archived_impl(&workspace_service, "ws-a", &project.id, true)
        .expect("archive project");
    assert_eq!(value["success"], true);
    assert!(value["archivedAt"].is_string());

    // 归档只打标记，条目本身必须还在 workspace.json 里（否则就不是逻辑删除了）
    let ws = workspace_service
        .get_workspace("ws-a")
        .expect("get workspace");
    assert_eq!(ws.projects.len(), 1);
    assert!(ws.projects[0].archived_at.is_some());

    set_workspace_project_archived_impl(&workspace_service, "ws-a", &project.id, false)
        .expect("restore project");
    let ws = workspace_service
        .get_workspace("ws-a")
        .expect("get workspace");
    assert!(ws.projects[0].archived_at.is_none());

    let error = set_workspace_project_archived_impl(&workspace_service, "ws-a", "missing-id", true)
        .expect_err("unknown project id must be rejected");
    assert!(error.contains("missing-id"));
}

#[test]
fn mcp_update_workspace_path_sets_and_clears() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
    workspace_service
        .create_workspace("ws-a", None)
        .expect("create workspace");

    let value = update_workspace_path_impl(&workspace_service, "ws-a", Some(r"D:\repos\app"))
        .expect("set path");
    assert_eq!(value["path"], r"D:\repos\app");

    // 空白串按清空处理，不能把根目录设成一个空路径
    let value =
        update_workspace_path_impl(&workspace_service, "ws-a", Some("   ")).expect("blank path");
    assert!(value["path"].is_null());

    update_workspace_path_impl(&workspace_service, "ws-a", Some("/data/root")).expect("set");
    let value = update_workspace_path_impl(&workspace_service, "ws-a", None).expect("clear");
    assert!(value["path"].is_null());
}

/// 归档的工作空间仍然持有 launch profile 绑定，删除守卫不得因此漏判。
/// 这是"过滤只能落在消费点、不能落进 list_workspaces"那条不变式的端到端体现。
#[test]
fn archived_workspace_still_blocks_launch_profile_deletion() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let profile_service = LaunchProfileService::new(dir.path().join("launch-profiles.json"));
    let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
    let bindings = make_task_binding_service();
    workspace_service
        .create_workspace("ws-a", None)
        .expect("create workspace");

    let profile = profile_service
        .create_profile(LaunchProfileDraft {
            launch_commands: Default::default(),
            name: Some("Claude".into()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: HashMap::new(),
            target_tools: vec!["claude".into()],
            target_runtime: Some("local".into()),
            yolo_mode: false,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            is_default: false,
        })
        .expect("create profile");

    bind_workspace_launch_profile_impl(
        &profile_service,
        &workspace_service,
        true,
        McpBindWorkspaceLaunchProfileParams {
            workspace_name: "ws-a".into(),
            profile_id: Some(profile.id.clone()),
        },
    )
    .expect("bind profile");

    set_workspace_archived_impl(&workspace_service, &bindings, "ws-a", true).expect("archive");

    let error = delete_launch_profile_impl(&profile_service, &workspace_service, &profile.id)
        .expect_err("binding held by an archived workspace must still block deletion");
    assert!(error.contains("ws-a"));
}
