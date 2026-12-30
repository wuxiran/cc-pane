use std::sync::Arc;

use axum::{
    body::to_bytes,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Json,
};
use cc_panes_core::{
    models::{
        provider::Provider, provider::ProviderType, TerminalBufferMode, WorkspaceMigrationRequest,
        WorkspaceMigrationTargetKind,
    },
    repository::{
        Database, HistoryRepository, ProjectRepository, RunnerRepository, SpecRepository,
        TaskBindingRepository, TodoRepository,
    },
    services::{
        terminal_service::{SessionOutput, SessionStatus},
        FileSystemService, HistoryService, LaunchHistoryService, LayoutSnapshotService,
        McpConfigService, PlanService, ProcessMonitorService, ProjectService, ProviderService,
        RunnerService, SessionRestoreService, SettingsService, SharedMcpService, SpecService,
        SshCredentialService, SshMachineService, TaskBindingService, TerminalBackend, TodoService,
        WorkspaceService, WorktreeService,
    },
    utils::{AppPaths, AppResult},
};

use super::*;
use crate::{state::TerminalOutputMode, ws_emitter::WsEmitter};

struct NoopTerminalBackend;

impl TerminalBackend for NoopTerminalBackend {
    fn create_session(
        &self,
        _request: cc_panes_core::models::CreateSessionRequest,
    ) -> AppResult<String> {
        Ok("session".to_string())
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        Ok(())
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<cc_panes_core::services::SessionStatusInfo>> {
        Ok(vec![cc_panes_core::services::SessionStatusInfo {
            session_id: "session".to_string(),
            status: SessionStatus::Idle,
            status_source: None,
            last_output_at: 0,
            pid: None,
            exit_code: None,
            current_tool_name: None,
            current_tool_use_id: None,
            current_tool_summary: None,
            updated_at: 0,
            osc_progress: None,
            resource_policy: None,
            job_memory_warning: None,
            runtime_kind: None,
            wsl_distro: None,
            heavy_queue: None,
        }])
    }

    fn get_session_status(
        &self,
        session_id: &str,
    ) -> AppResult<Option<cc_panes_core::services::SessionStatusInfo>> {
        Ok(self
            .get_all_status()?
            .into_iter()
            .find(|status| status.session_id == session_id))
    }

    fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: Vec::new(),
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<cc_panes_core::models::TerminalReplaySnapshot>> {
        Ok(Some(cc_panes_core::models::TerminalReplaySnapshot {
            data: String::new(),
            buffer_mode: TerminalBufferMode::Normal,
        }))
    }
}

fn test_dir(name: &str) -> std::path::PathBuf {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_millis();
    let path = std::env::temp_dir().join(format!("cc-panes-web-resources-{name}-{millis}"));
    std::fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn test_state(name: &str) -> (AppState, std::path::PathBuf) {
    let root = test_dir(name);
    let app_paths = Arc::new(AppPaths::new(Some(
        root.join("data").to_string_lossy().to_string(),
    )));
    let db = Arc::new(Database::new_fallback().expect("db"));
    let project_repo = Arc::new(ProjectRepository::new(db.clone()));
    let todo_repo = Arc::new(TodoRepository::new(db.clone()));
    let spec_repo = Arc::new(SpecRepository::new(db.clone()));
    let task_binding_repo = Arc::new(TaskBindingRepository::new(db.clone()));
    let history_repo = Arc::new(HistoryRepository::new(db.clone()));
    let runner_repo = Arc::new(RunnerRepository::new(db.clone()));
    let usage_stats_repo = Arc::new(cc_panes_core::repository::UsageStatsRepository::new(
        db.clone(),
    ));
    let todo_service = Arc::new(TodoService::new(todo_repo));
    let process_monitor_service = Arc::new(ProcessMonitorService::new());
    let launch_history_service = Arc::new(LaunchHistoryService::new(history_repo));
    let launch_profile_service = Arc::new(
        cc_panes_core::services::LaunchProfileService::new_with_external_skill_registry(
            app_paths.launch_profiles_path(),
            Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
                Arc::new(cc_cli_adapters::CliToolRegistry::new()),
            )),
        ),
    );
    let usage_stats_service = Arc::new(cc_panes_core::services::UsageStatsService::new(
        usage_stats_repo,
        launch_history_service.clone(),
    ));
    let memory_service =
        Arc::new(cc_panes_core::services::MemoryService::new_memory().expect("memory"));
    let ssh_machine_service = Arc::new(SshMachineService::new(
        app_paths.data_dir().join("ssh-machines.json"),
        Arc::new(SshCredentialService::new_memory()),
    ));
    let state = AppState {
        terminal_backend: Arc::new(NoopTerminalBackend),
        workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        project_service: Arc::new(ProjectService::new(project_repo)),
        provider_service: Arc::new(ProviderService::new(app_paths.providers_path())),
        settings_service: Arc::new(SettingsService::new_with_config_path(
            app_paths.data_dir().join("config.toml"),
        )),
        filesystem_service: Arc::new(FileSystemService::new()),
        todo_service: todo_service.clone(),
        spec_service: Arc::new(SpecService::new(spec_repo, todo_service)),
        task_verification_service: Arc::new(cc_panes_core::services::TaskVerificationService::new(
            app_paths.data_dir().to_path_buf(),
            Arc::new(TaskBindingService::new(task_binding_repo.clone())),
        )),
        fork_review_service: Arc::new(cc_panes_core::services::ForkReviewService::new(
            app_paths.data_dir().to_path_buf(),
        )),
        task_binding_service: Arc::new(TaskBindingService::new(task_binding_repo)),
        launch_history_service,
        layout_snapshot_service: Arc::new(LayoutSnapshotService::new(db.clone())),
        launch_profile_service,
        tab_schedule_service: crate::state::test_tab_schedule_service(),
        quick_command_service: Arc::new(cc_panes_core::services::QuickCommandService::new(
            app_paths.quick_commands_path(),
        )),
        memory_service,
        ssh_machine_service,
        session_restore_service: Arc::new(SessionRestoreService::new(db, app_paths.clone())),
        history_service: Arc::new(HistoryService::new()),
        worktree_service: Arc::new(WorktreeService::new()),
        runner_service: Arc::new(RunnerService::new(
            runner_repo,
            process_monitor_service.clone(),
        )),
        process_monitor_service,
        project_cli_hooks_service: Arc::new(cc_panes_core::services::ProjectCliHooksService::new(
            Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        )),
        journal_service: Arc::new(cc_panes_core::services::JournalService::new(
            app_paths.workspaces_dir(),
        )),
        cli_registry: Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        mcp_config_service: Arc::new(McpConfigService::new()),
        shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
        skill_service: Arc::new(cc_panes_core::services::SkillService::new()),
        plan_service: Arc::new(PlanService::new(
            app_paths.clone(),
            Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        )),
        external_skill_registry: Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
            Arc::new(cc_cli_adapters::CliToolRegistry::new()),
        )),
        user_skill_service: Arc::new(cc_panes_core::services::UserSkillService::new(
            app_paths.user_skills_dir(),
        )),
        skill_library_service: Arc::new(cc_panes_core::services::SkillLibraryService::new(
            &app_paths, None,
        )),
        usage_stats_service,
        session_index_service: crate::state::test_session_index_service(app_paths.workspaces_dir()),
        ws_emitter: Arc::new(WsEmitter::new()),
        web_auth: Arc::new(crate::web_auth::WebAuthStore::default()),
        default_cwd: root.to_string_lossy().to_string(),
        output_mode: TerminalOutputMode::Emitter,
        acp_host: std::sync::Arc::new(crate::routes::acp::AcpHost::unavailable()),
        db_access: Default::default(),
        data_db_guard: Default::default(),
    };
    (state, root)
}

#[tokio::test]
async fn workspace_routes_match_core_service_operations() {
    let (state, root) = test_state("workspace");
    let project_path = root.join("project-a");
    std::fs::create_dir_all(&project_path).expect("project dir");

    let (status, Json(workspace)) = create_workspace(
        State(state.clone()),
        Json(CreateWorkspaceRequest {
            name: "team-a".to_string(),
            path: Some(root.to_string_lossy().to_string()),
        }),
    )
    .await
    .expect("create workspace");
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(workspace.name, "team-a");

    let (project_status, Json(project)) = add_workspace_project(
        State(state.clone()),
        Path("team-a".to_string()),
        Json(AddWorkspaceProjectRequest {
            path: project_path.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("add workspace project");
    assert_eq!(project_status, StatusCode::CREATED);

    update_workspace_alias(
        State(state.clone()),
        Path("team-a".to_string()),
        Json(WorkspaceAliasRequest {
            alias: Some("Team A".to_string()),
        }),
    )
    .await
    .expect("update workspace alias");
    update_workspace_project_alias(
        State(state.clone()),
        Path(("team-a".to_string(), project.id.clone())),
        Json(ProjectAliasRequest {
            alias: Some("Project A".to_string()),
        }),
    )
    .await
    .expect("update project alias");

    let Json(workspace) = get_workspace(State(state.clone()), Path("team-a".to_string()))
        .await
        .expect("get workspace");
    assert_eq!(workspace.alias.as_deref(), Some("Team A"));
    assert_eq!(workspace.projects[0].alias.as_deref(), Some("Project A"));

    let mut saved_workspace = workspace.clone();
    saved_workspace.pinned = true;
    saved_workspace.hidden = true;
    saved_workspace.launch_profile_id = Some("profile-a".to_string());
    let Json(saved_workspace) = update_workspace(
        State(state.clone()),
        Path("team-a".to_string()),
        Json(UpdateWorkspaceRequest {
            workspace: saved_workspace,
        }),
    )
    .await
    .expect("update full workspace");
    assert!(saved_workspace.revision.is_some());
    let Json(updated_workspace) = get_workspace(State(state.clone()), Path("team-a".to_string()))
        .await
        .expect("get updated workspace");
    assert!(updated_workspace.pinned);
    assert!(updated_workspace.hidden);
    assert_eq!(
        updated_workspace.launch_profile_id.as_deref(),
        Some("profile-a")
    );

    // 归档是逻辑删除：条目留在 workspace.json 里，只多一个时间戳，可恢复
    set_workspace_project_archived(
        State(state.clone()),
        Path(("team-a".to_string(), project.id.clone())),
        Json(WorkspaceArchivedRequest { archived: true }),
    )
    .await
    .expect("archive workspace project");
    let Json(archived_workspace) = get_workspace(State(state.clone()), Path("team-a".to_string()))
        .await
        .expect("get workspace after archiving project");
    assert_eq!(archived_workspace.projects.len(), 1);
    assert!(archived_workspace.projects[0].archived_at.is_some());

    set_workspace_archived(
        State(state.clone()),
        Path("team-a".to_string()),
        Json(WorkspaceArchivedRequest { archived: true }),
    )
    .await
    .expect("archive workspace");
    let Json(archived_workspace) = get_workspace(State(state.clone()), Path("team-a".to_string()))
        .await
        .expect("get archived workspace");
    assert!(archived_workspace.archived_at.is_some());

    set_workspace_archived(
        State(state.clone()),
        Path("team-a".to_string()),
        Json(WorkspaceArchivedRequest { archived: false }),
    )
    .await
    .expect("restore workspace");
    let Json(restored_workspace) = get_workspace(State(state.clone()), Path("team-a".to_string()))
        .await
        .expect("get restored workspace");
    assert!(restored_workspace.archived_at.is_none());

    remove_workspace_project(
        State(state.clone()),
        Path(("team-a".to_string(), project.id)),
    )
    .await
    .expect("remove workspace project");
    delete_workspace(State(state), Path("team-a".to_string()))
        .await
        .expect("delete workspace");
}

#[tokio::test]
async fn workspace_migration_routes_match_core_service_operations() {
    let (state, root) = test_state("workspace-migration");
    let source_root = root.join("source-workspace");
    let project_path = source_root.join("project-a");
    let target_root = root.join("target-workspaces");
    std::fs::create_dir_all(&project_path).expect("project dir");
    std::fs::write(project_path.join("note.txt"), "workspace migration").expect("project file");

    let _workspace = create_workspace(
        State(state.clone()),
        Json(CreateWorkspaceRequest {
            name: "migrate-ws".to_string(),
            path: Some(source_root.to_string_lossy().to_string()),
        }),
    )
    .await
    .expect("create workspace");
    let (_status, Json(project)) = add_workspace_project(
        State(state.clone()),
        Path("migrate-ws".to_string()),
        Json(AddWorkspaceProjectRequest {
            path: project_path.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("add project");

    let request = WorkspaceMigrationRequest {
        workspace_name: "migrate-ws".to_string(),
        target_kind: WorkspaceMigrationTargetKind::Local,
        target_root: target_root.to_string_lossy().to_string(),
        target_distro: None,
    };
    let Json(plan) = preview_workspace_migration(State(state.clone()), Json(request.clone()))
        .await
        .expect("preview workspace migration");
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].project_id, project.id);

    let Json(result) = execute_workspace_migration(State(state.clone()), Json(request))
        .await
        .expect("execute workspace migration");
    assert_eq!(
        result.status,
        cc_panes_core::models::WorkspaceMigrationStatus::Succeeded
    );
    assert_eq!(
        result.workspace.path.as_deref(),
        Some(target_root.to_string_lossy().as_ref())
    );
    assert!(target_root.join("project-a").join("note.txt").exists());

    let Json(rolled_back) = rollback_workspace_migration(
        State(state),
        Path(("migrate-ws".to_string(), result.snapshot_id)),
    )
    .await
    .expect("rollback workspace migration");
    assert_eq!(
        rolled_back.workspace.path.as_deref(),
        Some(source_root.to_string_lossy().as_ref())
    );
}

#[tokio::test]
async fn project_migration_routes_match_core_service_operations() {
    let (state, root) = test_state("project-migration");
    let workspace_root = root.join("workspace");
    let project_path = workspace_root.join("project-b");
    let target_root = root.join("project-target");
    std::fs::create_dir_all(&project_path).expect("project dir");
    std::fs::write(project_path.join("note.txt"), "project migration").expect("project file");

    let _workspace = create_workspace(
        State(state.clone()),
        Json(CreateWorkspaceRequest {
            name: "project-ws".to_string(),
            path: Some(workspace_root.to_string_lossy().to_string()),
        }),
    )
    .await
    .expect("create workspace");
    let (_status, Json(project)) = add_workspace_project(
        State(state.clone()),
        Path("project-ws".to_string()),
        Json(AddWorkspaceProjectRequest {
            path: project_path.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("add project");

    let request = cc_panes_core::models::ProjectMigrationRequest {
        workspace_name: "project-ws".to_string(),
        project_id: project.id.clone(),
        target_kind: WorkspaceMigrationTargetKind::Local,
        target_root: target_root.to_string_lossy().to_string(),
        target_distro: None,
    };
    let Json(plan) = preview_project_migration(State(state.clone()), Json(request.clone()))
        .await
        .expect("preview project migration");
    assert_eq!(plan.project_id, project.id);

    let Json(result) = execute_project_migration(State(state.clone()), Json(request))
        .await
        .expect("execute project migration");
    assert_eq!(
        result.status,
        cc_panes_core::models::WorkspaceMigrationStatus::Succeeded
    );
    assert!(target_root.join("note.txt").exists());
    assert_eq!(
        result.workspace.projects[0].path,
        target_root.to_string_lossy()
    );

    let Json(rolled_back) = rollback_project_migration(
        State(state),
        Path(("project-ws".to_string(), result.snapshot_id)),
    )
    .await
    .expect("rollback project migration");
    assert_eq!(
        rolled_back.workspace.projects[0].path,
        project_path.to_string_lossy()
    );
}

#[tokio::test]
async fn scan_workspace_directory_route_discovers_git_repositories() {
    let (_state, root) = test_state("workspace-scan");
    let repo = root.join("repo-a");
    std::fs::create_dir_all(&repo).expect("repo dir");
    std::process::Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(&repo)
        .output()
        .expect("git init");

    let Json(scanned) = scan_workspace_directory(Query(ScanWorkspaceQuery {
        root_path: root.to_string_lossy().to_string(),
    }))
    .await
    .expect("scan workspace directory");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].main_path, repo.to_string_lossy());
    assert_eq!(scanned[0].main_branch, "main");
}

#[tokio::test]
async fn project_routes_match_core_service_operations() {
    let (state, root) = test_state("project");
    let project_path = root.join("project-b");
    std::fs::create_dir_all(&project_path).expect("project dir");

    let (status, Json(project)) = add_project(
        State(state.clone()),
        Json(AddProjectRequest {
            path: project_path.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("add project");
    assert_eq!(status, StatusCode::CREATED);

    update_project_name(
        State(state.clone()),
        Path(project.id.clone()),
        Json(ProjectNameRequest {
            name: "Renamed".to_string(),
        }),
    )
    .await
    .expect("rename project");
    update_project_alias(
        State(state.clone()),
        Path(project.id.clone()),
        Json(ProjectAliasRequest {
            alias: Some("Alias".to_string()),
        }),
    )
    .await
    .expect("alias project");

    let Json(found) = get_project(State(state.clone()), Path(project.id.clone()))
        .await
        .expect("get project");
    let found = found.expect("project exists");
    assert_eq!(found.name, "Renamed");
    assert_eq!(found.alias.as_deref(), Some("Alias"));

    remove_project(State(state), Path(project.id))
        .await
        .expect("remove project");
}

#[tokio::test]
async fn provider_routes_match_core_service_operations() {
    let (state, _root) = test_state("provider");
    let provider = Provider {
        id: "anthropic".to_string(),
        name: "Anthropic".to_string(),
        provider_type: ProviderType::Anthropic,
        api_key: Some("key".to_string()),
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        models: Vec::new(),
        default_model_id: None,
        codex_wire_api: None,
        is_default: true,
        ..Provider::default()
    };

    add_provider(State(state.clone()), Json(provider.clone()))
        .await
        .expect("add provider");
    let Json(default_provider): Json<Option<Provider>> =
        get_default_provider(State(state.clone())).await;
    assert_eq!(default_provider.expect("default").id, "anthropic");

    let mut updated = provider;
    updated.name = "Updated".to_string();
    update_provider(
        State(state.clone()),
        Path("anthropic".to_string()),
        Json(updated),
    )
    .await
    .expect("update provider");
    let Json(found): Json<Option<Provider>> =
        get_provider(State(state.clone()), Path("anthropic".to_string())).await;
    assert_eq!(found.expect("provider").name, "Updated");

    remove_provider(State(state), Path("anthropic".to_string()))
        .await
        .expect("remove provider");
}

/// 登录账号的路由：新建 → 列出（含合成的默认登录）→ 登录命令 → 登录状态 → 删除（连目录）。
/// 用 Grok：它的默认目录在这台机器上通常不存在，测试不会去链接任何真实文件；
/// 登录状态只看账号目录里有没有 `auth.json`，不查钥匙串。
#[tokio::test]
async fn login_account_routes_create_list_and_delete_an_account() {
    let (state, root) = test_state("login-accounts");
    add_provider(
        State(state.clone()),
        Json(Provider {
            id: "xai".to_string(),
            name: "xAI".to_string(),
            provider_type: ProviderType::Grok,
            api_key: Some("key".to_string()),
            ..Provider::default()
        }),
    )
    .await
    .expect("add provider");

    let Json(created) = create_login_account(
        State(state.clone()),
        Path("xai".to_string()),
        Json(cc_panes_core::services::CreateLoginAccountRequest {
            cli_tool: "grok".to_string(),
            name: "第二个号".to_string(),
            color: Some("#22c55e".to_string()),
        }),
    )
    .await
    .expect("create login account");
    let account_id = created["accountId"]
        .as_str()
        .expect("account id")
        .to_string();
    let config_dir = std::path::PathBuf::from(created["configDir"].as_str().expect("config dir"));
    assert!(account_id.starts_with("grok-"));
    assert!(config_dir.starts_with(root.join("data").join("login-accounts")));
    assert!(config_dir.is_dir());
    assert_eq!(created["dirManaged"], true);
    assert_eq!(created["status"]["state"], "not_logged_in");

    let Json(listed) = list_login_accounts(State(state.clone()), Path("xai".to_string()))
        .await
        .expect("list login accounts");
    let listed = listed.as_array().expect("array");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["isDefaultLogin"], true);
    assert_eq!(listed[0]["name"], "默认登录");
    assert_eq!(listed[1]["accountId"], account_id.as_str());

    let Json(command) = get_login_account_command(
        State(state.clone()),
        Path(("xai".to_string(), account_id.clone())),
        Query(ProviderAccountQuery {
            account_id: None,
            cli_tool: None,
        }),
    )
    .await
    .expect("login command");
    assert_eq!(command["args"], serde_json::json!(["login"]));
    assert_eq!(
        command["env"]["GROK_HOME"].as_str(),
        Some(config_dir.to_string_lossy().as_ref())
    );

    let Json(status) = get_login_account_status(
        State(state.clone()),
        Path(("xai".to_string(), account_id.clone())),
        Query(ProviderAccountQuery {
            account_id: None,
            cli_tool: None,
        }),
    )
    .await
    .expect("login status");
    assert_eq!(status["state"], "not_logged_in");

    // 重名被拒绝。
    let duplicate = create_login_account(
        State(state.clone()),
        Path("xai".to_string()),
        Json(cc_panes_core::services::CreateLoginAccountRequest {
            cli_tool: "grok".to_string(),
            name: "第二个号".to_string(),
            color: None,
        }),
    )
    .await;
    assert!(duplicate.is_err());

    let Json(outcome) = delete_provider_account(
        State(state.clone()),
        Path(("xai".to_string(), account_id)),
        Query(DeleteAccountQuery { delete_dir: true }),
    )
    .await
    .expect("delete account");
    assert_eq!(outcome["dirDeleted"], true);
    assert!(!config_dir.exists());
    let Json(found): Json<Option<Provider>> =
        get_provider(State(state), Path("xai".to_string())).await;
    assert_eq!(found.expect("provider").accounts.len(), 1);
}

#[tokio::test]
async fn filesystem_routes_match_core_service_operations() {
    let (state, root) = test_state("filesystem");
    let base = root.join("files");
    std::fs::create_dir_all(&base).expect("base dir");
    let dir = base.join("nested");
    let file = dir.join("note.txt");

    fs_create_directory(
        State(state.clone()),
        Json(FsCreateRequest {
            path: dir.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("create dir");
    fs_create_file(
        State(state.clone()),
        Json(FsCreateRequest {
            path: file.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("create file");
    fs_write_file(
        State(state.clone()),
        Json(FsWriteRequest {
            path: file.to_string_lossy().to_string(),
            content: "hello".to_string(),
        }),
    )
    .await
    .expect("write file");

    let Json(content) = fs_read_file(
        State(state.clone()),
        Query(FsPathQuery {
            path: file.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("read file");
    assert_eq!(content.content, "hello");

    let Json(listing) = fs_list_directory(
        State(state.clone()),
        Query(FsListQuery {
            path: dir.to_string_lossy().to_string(),
            show_hidden: false,
        }),
    )
    .await
    .expect("list dir");
    assert_eq!(listing.entries.len(), 1);

    let Json(name_search) = search_project_files(
        State(state.clone()),
        Query(FsSearchQuery {
            root: base.to_string_lossy().to_string(),
            query: "note".to_string(),
            limit: Some(200),
        }),
    )
    .await
    .expect("search file names");
    assert_eq!(name_search.paths, vec!["nested/note.txt"]);

    let Json(content_search) = search_project_contents(
        State(state.clone()),
        Query(FsSearchQuery {
            root: base.to_string_lossy().to_string(),
            query: "hello".to_string(),
            limit: Some(300),
        }),
    )
    .await
    .expect("search file contents");
    assert_eq!(content_search.matches.len(), 1);
    assert_eq!(content_search.matches[0].path, "nested/note.txt");
    assert_eq!(content_search.matches[0].line, 1);

    let Json(info) = fs_get_entry_info(
        State(state.clone()),
        Query(FsPathQuery {
            path: file.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("entry info");
    assert!(info.is_file);

    // permanent 删除：避免测试往真实回收站丢文件
    fs_delete_entry(
        State(state),
        Json(FsDeleteRequest {
            path: file.to_string_lossy().to_string(),
            permanent: true,
        }),
    )
    .await
    .expect("delete file");
    assert!(!file.exists());
}

#[tokio::test]
async fn fs_raw_route_returns_binary_bytes_with_content_type() {
    let (state, root) = test_state("filesystem-raw");
    let image = root.join("tiny.png");
    let bytes = [
        0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0x00, 0x00, 0x00, 0x00,
    ];
    std::fs::write(&image, bytes).expect("write image");

    let response = fs_read_raw_file(
        State(state),
        Query(FsPathQuery {
            path: image.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("read raw")
    .into_response();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/png")
    );
    let body = to_bytes(response.into_body(), 1024)
        .await
        .expect("body bytes");
    assert_eq!(&body[..], &bytes);
}

/// 文件路由拒绝数据目录下的 data.db 系列文件（docs/123「第二轮之后仍留给 S10」）：
/// 读、原始读、写、建、删、重命名、复制、移动都回 403，文件不变；内容搜索跳过它们。
#[tokio::test]
async fn fs_routes_refuse_the_data_db_files() {
    let (mut state, root) = test_state("data-db-guard");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    let db = data_dir.join("data.db");
    std::fs::write(&db, "needle in the database").expect("db");
    std::fs::write(data_dir.join("data.db-wal"), "needle in the wal").expect("wal");
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::write(project.join("notes.txt"), "needle in notes").expect("notes");
    state.data_db_guard = crate::data_db_guard::DataDbGuard::new(&data_dir);

    let db_str = db.to_string_lossy().to_string();
    let forbidden = |result: Result<(), (StatusCode, String)>| {
        let (status, message) = result.expect_err("refused");
        assert_eq!(status, StatusCode::FORBIDDEN, "{message}");
        assert!(message.starts_with("PROTECTED_DATA_DB"), "{message}");
    };

    forbidden(
        fs_read_file(
            State(state.clone()),
            Query(FsPathQuery {
                path: db_str.clone(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_read_raw_file(
            State(state.clone()),
            Query(FsPathQuery {
                path: data_dir.join("DATA.DB-WAL").to_string_lossy().to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_write_file(
            State(state.clone()),
            Json(FsWriteRequest {
                path: db_str.clone(),
                content: "overwritten".to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_create_file(
            State(state.clone()),
            Json(FsCreateRequest {
                path: data_dir
                    .join("data.db-journal")
                    .to_string_lossy()
                    .to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_delete_entry(
            State(state.clone()),
            Json(FsDeleteRequest {
                path: data_dir.to_string_lossy().to_string(),
                permanent: true,
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_rename_entry(
            State(state.clone()),
            Json(FsRenameRequest {
                old_path: db_str.clone(),
                new_name: "gone.db".to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    // 把数据目录里别的文件改名成 data.db-shm 也不行（会顶替 SQLite 的共享内存文件）。
    let stray = data_dir.join("stray.txt");
    std::fs::write(&stray, "stray").expect("stray");
    forbidden(
        fs_rename_entry(
            State(state.clone()),
            Json(FsRenameRequest {
                old_path: stray.to_string_lossy().to_string(),
                new_name: "data.db-shm".to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_copy_entry(
            State(state.clone()),
            Json(FsCopyMoveRequest {
                src: db_str.clone(),
                dest_dir: project.to_string_lossy().to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );
    forbidden(
        fs_move_entry(
            State(state.clone()),
            Json(FsCopyMoveRequest {
                src: root.to_string_lossy().to_string(),
                dest_dir: project.to_string_lossy().to_string(),
            }),
        )
        .await
        .map(|_| ()),
    );

    assert_eq!(
        std::fs::read_to_string(&db).expect("db intact"),
        "needle in the database"
    );
    assert!(!data_dir.join("data.db-journal").exists());
    assert!(stray.exists());
    assert!(!data_dir.join("data.db-shm").exists());
    assert!(project.join("notes.txt").exists());
    assert!(!project.join("data.db").exists());

    // 内容搜索覆盖数据目录时只搜到普通文件。
    let Json(found) = search_project_contents(
        State(state.clone()),
        Query(FsSearchQuery {
            root: root.to_string_lossy().to_string(),
            query: "needle".to_string(),
            limit: None,
        }),
    )
    .await
    .expect("search");
    let paths: Vec<_> = found.matches.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(paths, vec!["project/notes.txt"]);

    // 数据目录里别的文件、别处同名的 data.db 照常可用。
    let other_db = project.join("data.db");
    std::fs::write(&other_db, "user's own sqlite file").expect("user db");
    let Json(content) = fs_read_file(
        State(state.clone()),
        Query(FsPathQuery {
            path: other_db.to_string_lossy().to_string(),
        }),
    )
    .await
    .expect("other data.db is readable");
    assert_eq!(content.content, "user's own sqlite file");

    let _ = std::fs::remove_dir_all(root);
}
