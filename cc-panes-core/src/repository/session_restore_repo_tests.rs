use super::*;

fn bare_session(session_id: &str) -> SavedSession {
    SavedSession {
        launch_cwd: None,
        workspace_snapshot_id: None,
        session_id: session_id.into(),
        tab_id: format!("t-{session_id}"),
        pane_id: format!("p-{session_id}"),
        terminal_pane_id: None,
        layout_id: None,
        wsl_config: None,
        machine_name: None,
        observer_instance_id: None,
        daemon_generation: None,
        birth_nonce: None,
        origin_instance_id: None,
        project_path: "/repo".into(),
        workspace_name: None,
        workspace_path: None,
        provider_id: None,
        provider_account_id: None,
        provider_selection: None,
        launch_profile_id: None,
        cli_tool: "claude".into(),
        runtime_kind: Some("local".into()),
        resume_id: None,
        ssh_config: None,
        custom_title: None,
        created_at: "2025-01-01T00:00:00Z".into(),
        saved_at: "2025-01-01T00:01:00Z".into(),
        has_output: false,
    }
}

#[test]
fn loaded_observation_recovers_cwd_from_its_own_launch_history() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let repo = SessionRestoreRepository::new(db.clone());
    repo.save_sessions(&[bare_session("pty-own"), bare_session("pty-other")])
        .unwrap();
    let history = crate::repository::HistoryRepository::new(db);
    history
        .add_with_pty_session(
            "launch-own",
            "repo",
            "/repo",
            "pty-own",
            "claude",
            "local",
            None,
            None,
            Some("/workspace"),
            Some("/worktree"),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let rows = repo.load_sessions().unwrap();
    assert_eq!(
        rows.iter()
            .find(|row| row.session_id == "pty-own")
            .unwrap()
            .launch_cwd
            .as_deref(),
        Some("/worktree")
    );
    assert!(rows
        .iter()
        .find(|row| row.session_id == "pty-other")
        .unwrap()
        .launch_cwd
        .is_none());
}

#[test]
fn saved_cwd_round_trips_without_history_and_old_clients_cannot_erase_it() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let repo = SessionRestoreRepository::new(db);
    let mut session = bare_session("pty");
    session.launch_cwd = Some("/worktree".into());
    repo.save_sessions(&[session.clone()]).unwrap();
    session.launch_cwd = None;
    repo.save_sessions(&[session]).unwrap();
    assert_eq!(
        repo.load_sessions().unwrap()[0].launch_cwd.as_deref(),
        Some("/worktree")
    );
}

/// 缺凭证的会话在恢复期会被 identity-mismatch 永久拦下——这个查询是启动期
/// 回填的输入，必须只返回「有观测行但无凭证行」的那部分。
#[test]
fn list_sessions_missing_provenance_returns_only_rows_without_evidence() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    repo.save_sessions(&[bare_session("missing"), bare_session("complete")])
        .expect("save observations");
    repo.save_provenance(&TerminalSessionProvenance {
        session_id: "complete".into(),
        daemon_generation: 3,
        birth_nonce: "nonce-complete".into(),
        origin_instance_id: Some("inst-1".into()),
        origin_layout_id: Some("layout-1".into()),
        origin_tab_id: Some("tab-1".into()),
        origin_terminal_pane_id: Some("leaf-1".into()),
        project_path: "/repo".into(),
        runtime_kind: "local".into(),
        cli_tool: "claude".into(),
        resume_id: None,
        created_at_ms: 1_000,
    })
    .expect("save provenance");

    assert_eq!(
        repo.list_sessions_missing_provenance()
            .expect("query missing"),
        vec!["missing".to_string()]
    );
}

#[test]
fn test_save_and_load_sessions() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    let sessions = vec![
        SavedSession {
            launch_cwd: None,
            workspace_snapshot_id: None,
            session_id: "s1".into(),
            tab_id: "t1".into(),
            pane_id: "p1".into(),
            terminal_pane_id: None,
            layout_id: None,
            wsl_config: None,
            machine_name: None,
            observer_instance_id: None,
            daemon_generation: None,
            birth_nonce: None,
            origin_instance_id: None,
            project_path: "/home/user/project".into(),
            workspace_name: Some("ws1".into()),
            workspace_path: None,
            provider_id: Some("provider-a".into()),
            provider_account_id: Some("work".into()),
            provider_selection: Some("none".into()),
            launch_profile_id: Some("profile-1".into()),
            cli_tool: "claude".into(),
            runtime_kind: Some("local".into()),
            resume_id: Some("r1".into()),
            ssh_config: None,
            custom_title: None,
            created_at: "2025-01-01T00:00:00Z".into(),
            saved_at: "2025-01-01T00:01:00Z".into(),
            has_output: false,
        },
        SavedSession {
            launch_cwd: None,
            workspace_snapshot_id: None,
            session_id: "s2".into(),
            tab_id: "t2".into(),
            pane_id: "p1".into(),
            terminal_pane_id: None,
            layout_id: None,
            wsl_config: None,
            machine_name: None,
            observer_instance_id: None,
            daemon_generation: None,
            birth_nonce: None,
            origin_instance_id: None,
            project_path: "/home/user/project2".into(),
            workspace_name: None,
            workspace_path: None,
            provider_id: None,
            provider_account_id: None,
            provider_selection: None,
            launch_profile_id: None,
            cli_tool: "none".into(),
            runtime_kind: Some("local".into()),
            resume_id: None,
            ssh_config: None,
            custom_title: Some("My Shell".into()),
            created_at: "2025-01-01T00:00:00Z".into(),
            saved_at: "2025-01-01T00:01:00Z".into(),
            has_output: false,
        },
    ];

    repo.save_sessions(&sessions).expect("should save");
    let loaded = repo.load_sessions().expect("should load");
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].session_id, "s1");
    assert_eq!(loaded[0].cli_tool, "claude");
    assert_eq!(loaded[0].launch_profile_id, Some("profile-1".into()));
    assert_eq!(loaded[0].provider_selection, Some("none".into()));
    assert_eq!(loaded[0].provider_account_id.as_deref(), Some("work"));
    assert_eq!(loaded[1].provider_account_id, None);
    assert_eq!(loaded[1].custom_title, Some("My Shell".into()));
}

#[test]
fn test_save_replaces_previous() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    let session = SavedSession {
        launch_cwd: None,
        workspace_snapshot_id: None,
        session_id: "s1".into(),
        tab_id: "t1".into(),
        pane_id: "p1".into(),
        terminal_pane_id: None,
        layout_id: None,
        wsl_config: None,
        machine_name: None,
        observer_instance_id: None,
        daemon_generation: None,
        birth_nonce: None,
        origin_instance_id: None,
        project_path: "/p".into(),
        workspace_name: None,
        workspace_path: None,
        provider_id: None,
        provider_account_id: None,
        provider_selection: None,
        launch_profile_id: None,
        cli_tool: "none".into(),
        runtime_kind: Some("local".into()),
        resume_id: None,
        ssh_config: None,
        custom_title: None,
        created_at: "2025-01-01T00:00:00Z".into(),
        saved_at: "2025-01-01T00:01:00Z".into(),
        has_output: false,
    };

    repo.save_sessions(std::slice::from_ref(&session))
        .expect("first save");
    repo.save_sessions(&[session]).expect("second save");
    let loaded = repo.load_sessions().expect("should load");
    assert_eq!(loaded.len(), 1);
}

/// docs/61 阶段 1：save_sessions 不得清掉别的实例写的行。
/// 旧实现是 `DELETE FROM terminal_sessions` 后全量重插，两个实例各自 60 秒
/// 周期保存会轮流把对方的归属记录抹掉。
#[test]
fn save_sessions_keeps_rows_owned_by_other_instances() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    let mut other_instance = sample_session("other-pty");
    other_instance.tab_id = "tab-other".into();
    repo.save_sessions(&[other_instance])
        .expect("instance A save");

    // 实例 B 只知道自己的会话，保存时不得波及 A 的行
    repo.save_sessions(&[sample_session("mine-pty")])
        .expect("instance B save");

    let loaded = repo.load_sessions().expect("should load");
    let ids: Vec<_> = loaded.iter().map(|s| s.session_id.as_str()).collect();
    assert_eq!(loaded.len(), 2, "另一个实例的行被清掉了: {:?}", ids);
    assert!(ids.contains(&"other-pty"));
    assert!(ids.contains(&"mine-pty"));
}

/// created_at 是会话出生时间，不是本次保存时间；UPSERT 不得覆盖它。
#[test]
fn save_sessions_preserves_created_at_on_update() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    repo.save_sessions(&[sample_session("s1")])
        .expect("first save");

    let mut later = sample_session("s1");
    later.created_at = "2099-01-01T00:00:00Z".into();
    later.saved_at = "2099-01-01T00:05:00Z".into();
    repo.save_sessions(&[later]).expect("second save");

    let loaded = repo.load_sessions().expect("should load");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].created_at, "2025-01-01T00:00:00Z");
    assert_eq!(loaded[0].saved_at, "2099-01-01T00:05:00Z");
}

fn sample_session(session_id: &str) -> SavedSession {
    SavedSession {
        launch_cwd: None,
        workspace_snapshot_id: None,
        session_id: session_id.into(),
        tab_id: "t1".into(),
        pane_id: "p1".into(),
        terminal_pane_id: Some("leaf-1".into()),
        layout_id: Some("layout-1".into()),
        wsl_config: None,
        machine_name: None,
        observer_instance_id: None,
        daemon_generation: None,
        birth_nonce: None,
        origin_instance_id: None,
        project_path: "/p".into(),
        workspace_name: None,
        workspace_path: None,
        provider_id: None,
        provider_account_id: None,
        provider_selection: None,
        launch_profile_id: None,
        cli_tool: "none".into(),
        runtime_kind: Some("local".into()),
        resume_id: None,
        ssh_config: None,
        custom_title: None,
        created_at: "2025-01-01T00:00:00Z".into(),
        saved_at: "2025-01-01T00:01:00Z".into(),
        has_output: false,
    }
}

#[test]
fn test_clear_sessions() {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    let repo = SessionRestoreRepository::new(db);

    let session = SavedSession {
        launch_cwd: None,
        workspace_snapshot_id: None,
        session_id: "s1".into(),
        tab_id: "t1".into(),
        pane_id: "p1".into(),
        terminal_pane_id: None,
        layout_id: None,
        wsl_config: None,
        machine_name: None,
        observer_instance_id: None,
        daemon_generation: None,
        birth_nonce: None,
        origin_instance_id: None,
        project_path: "/p".into(),
        workspace_name: None,
        workspace_path: None,
        provider_id: None,
        provider_account_id: None,
        provider_selection: None,
        launch_profile_id: None,
        cli_tool: "none".into(),
        runtime_kind: Some("local".into()),
        resume_id: None,
        ssh_config: None,
        custom_title: None,
        created_at: "2025-01-01T00:00:00Z".into(),
        saved_at: "2025-01-01T00:01:00Z".into(),
        has_output: false,
    };

    repo.save_sessions(&[session]).expect("save");
    repo.clear_sessions().expect("clear");
    let loaded = repo.load_sessions().expect("load");
    assert_eq!(loaded.len(), 0);
}
