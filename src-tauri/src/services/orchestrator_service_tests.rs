use super::test_support::*;
use super::*;

include!("orchestrator_message_safety_tests.rs");
include!("orchestrator_directive_fifo_tests.rs");
include!("orchestrator_tab_message_tests.rs");
include!("orchestrator_report_idempotency_tests.rs");
include!("orchestrator_report_request_tests.rs");
include!("orchestrator_open_terminal_tests.rs");
use std::sync::atomic::{AtomicBool, Ordering};

/// open_browser_tab 返回 tabId 前必须保证原生 webview 已存在。前端只在标签可见时
/// 建 webview，标签落在用户没在看的布局里时，不补建就会让后续 browser_* 全报
/// unknown browser tab。依赖 Wry AppHandle，只能扫源码守住接线。
#[test]
fn open_browser_tab_ensures_a_webview_before_reporting_success() {
    // 函数可能被拆分搬到 orchestrator_service/ 下任意文件，扫全部生产代码段。
    let production = super::refactor_guard_tests::orchestrator_production_source();
    let production = production.as_str();
    // docs/123 S8b-0：声明（crate，经 `UiToolHost`）与函数体（`LocalDesktopTools` 调的
    // `browser_tools::open_browser_tab`）分开了，函数体是其中一处同名定义。
    let bodies: Vec<&str> = production
        .split("async fn open_browser_tab(")
        .skip(1)
        .map(|rest| &rest[..rest.find("\n}\n").unwrap_or(rest.len())])
        .collect();
    assert!(!bodies.is_empty(), "open_browser_tab exists");
    assert!(
        bodies.iter().any(|body| body
            .contains("finish_open_browser_tab(&state.browser_control, &event, &response)")),
        "open_browser_tab must hand the frontend reply to finish_open_browser_tab"
    );
    // 收尾步骤（取实际 tabId → 补建 webview → 报成功）的行为测试在 browser_control.rs。
    let finish = production
        .split("async fn finish_open_browser_tab(")
        .nth(1)
        .expect("finish_open_browser_tab exists");
    let finish = &finish[..finish.find("\n}\n").unwrap()];
    let ensure = finish
        .find("ensure_browser_webview(")
        .expect("open_browser_tab must ensure the native webview");
    let success = finish.find("\"success\": true").unwrap();
    assert!(
        ensure < success,
        "webview must exist before success is reported"
    );

    let helper = production
        .split("async fn ensure_browser_webview(")
        .nth(1)
        .expect("ensure_browser_webview exists");
    let helper = &helper[..helper.find("\n}\n").unwrap()];
    assert!(
        helper.contains("manager.contains(tab_id)"),
        "frontend gets a grace period first"
    );
    assert!(
        helper.contains(".ensure_background("),
        "falls back to a hidden backend webview"
    );
}

/// core 清单里的每个名字都必须真有对应 `#[tool]`，否则是拼错了、会静默从 core 消失。
#[test]
fn core_tool_names_all_exist() {
    let router = McpToolHandler::tool_router();
    let missing: Vec<&str> = CORE_MCP_TOOLS
        .iter()
        .copied()
        .filter(|name| !router.has_route(name))
        .collect();
    assert!(
        missing.is_empty(),
        "CORE_MCP_TOOLS 里不存在的工具: {missing:?}"
    );
    let mut sorted = CORE_MCP_TOOLS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        CORE_MCP_TOOLS.len(),
        "CORE_MCP_TOOLS 有重复项"
    );
}

/// core 面 = 全量减非 core；管理台工具不能漏进会话。
#[test]
fn core_surface_excludes_admin_tools() {
    let all = McpToolHandler::router_for_surface(McpSurface::Full).list_all();
    let names: Vec<String> = McpToolHandler::router_for_surface(McpSurface::Core)
        .list_all()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert_eq!(names.len(), CORE_MCP_TOOLS.len());
    for admin in [
        "create_workspace",
        "create_runtime_config",
        "upsert_shared_mcp_server",
        "start_runner",
        "browser_evaluate",
        "open_file",
        "cursor_bridge",
        "launch_task",
        "get_task_dispatch",
        "list_claude_sessions",
        "register_plan_child",
    ] {
        assert!(!names.iter().any(|n| n == admin), "{admin} 不该在 core 面");
    }
    assert!(all.len() > names.len());
}

/// launch_task 派发的会话必须写出生凭证：缺凭证的会话重启后被 identity-mismatch
/// 永久拦下（实测缺凭证会话里 41/47 是 launch_task 派的 wsl/codex worker）。
#[tokio::test]
async fn launch_task_persists_session_provenance() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    backend.claims.store(true, Ordering::SeqCst);
    let state = Arc::new(TerminalBackendState::new(backend.clone()));
    let (restore, _tmp) = make_session_restore_service();

    let (session_id, _, _) = create_launch_session(
        state,
        Some(restore.clone()),
        backend_session_creator(),
        launch_prompt_test_request(),
        None,
        std::time::Duration::ZERO,
    )
    .await
    .expect("create launch session");

    assert_eq!(session_id, "launch-session-1");
    assert!(
        restore
            .list_sessions_missing_provenance()
            .expect("query missing")
            .is_empty(),
        "凭证行必须在 session id 返回前落库"
    );
    let saved = restore.load_sessions().expect("load sessions");
    let row = saved
        .iter()
        .find(|s| s.session_id == session_id)
        .expect("observation row");
    assert_eq!(row.daemon_generation, Some(11));
    assert_eq!(row.birth_nonce.as_deref(), Some("nonce-launch-session-1"));
}

/// 老 daemon 没有凭证能力：跳过，且绝不能因此把会话清理掉。
#[tokio::test]
async fn launch_task_skips_provenance_without_claims_support() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let state = Arc::new(TerminalBackendState::new(backend.clone()));
    let (restore, _tmp) = make_session_restore_service();

    let (session_id, _, _) = create_launch_session(
        state,
        Some(restore.clone()),
        backend_session_creator(),
        launch_prompt_test_request(),
        None,
        std::time::Duration::ZERO,
    )
    .await
    .expect("create launch session");

    assert_eq!(session_id, "launch-session-1");
    assert!(restore.load_sessions().expect("load").is_empty());
    assert!(backend
        .kills
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_empty());
}

/// fail-closed：凭证落不了库就杀掉刚建的会话并把错误抛给调用方，不静默吞掉。
#[tokio::test]
async fn launch_task_kills_session_when_provenance_persist_fails() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    backend.claims.store(true, Ordering::SeqCst);
    backend.omit_provenance.store(true, Ordering::SeqCst);
    let state = Arc::new(TerminalBackendState::new(backend.clone()));
    let (restore, _tmp) = make_session_restore_service();

    let error = create_launch_session(
        state,
        Some(restore.clone()),
        backend_session_creator(),
        launch_prompt_test_request(),
        None,
        std::time::Duration::ZERO,
    )
    .await
    .expect_err("must fail closed");

    assert!(error.contains("provenance"), "unexpected error: {error}");
    assert_eq!(
        backend
            .kills
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice(),
        ["launch-session-1"]
    );
    assert!(restore.load_sessions().expect("load").is_empty());
}

/// 新建会话超时：cancel_launch 先发，后台创建落地后按 LaunchTimeout 杀掉——
/// 漏掉任一步就是一条无人引用、却真实在跑的孤儿 PTY。
#[tokio::test(start_paused = true)]
async fn launch_timeout_cancels_launch_and_kills_fresh_session() {
    let (error, events) = run_launch_timeout(false).await;

    assert!(
        error.starts_with("[LAUNCH_TIMEOUT]"),
        "错误必须带可识别前缀，前端据此分流：{error}"
    );
    assert!(
        error.contains(&CREATE_LAUNCH_DEADLINE.as_millis().to_string()),
        "错误应报出实际超时预算：{error}"
    );
    assert_eq!(
        events[0],
        ReclaimEvent::CancelLaunch("launch-id".to_string()),
        "cancel_launch 必须用请求里的 launch_id"
    );
    assert_eq!(
        events[1],
        ReclaimEvent::KillWithReason("slow-session-1".to_string(), KillReason::LaunchTimeout),
        "新建会话必须真杀，且 reason 是 LaunchTimeout（前端据此保留标签）"
    );
}

/// 复用既有会话超时：只放写权限，**绝不能杀**——那是用户还在用的活会话，
/// 杀掉等于「启动慢了一下，正在跑的 agent 没了」。
#[tokio::test(start_paused = true)]
async fn launch_timeout_releases_reused_session_without_killing_it() {
    let (error, events) = run_launch_timeout(true).await;

    assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
    assert_eq!(
        events[0],
        ReclaimEvent::CancelLaunch("launch-id".to_string())
    );
    assert_eq!(
        events[1],
        ReclaimEvent::Release("slow-session-1".to_string())
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ReclaimEvent::KillWithReason(..))),
        "复用路径出现 kill = 杀掉用户的活会话：{events:?}"
    );
}

#[tokio::test]
async fn launch_multiline_prompt_submits_after_ready() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    backend.ready.store(true, Ordering::SeqCst);
    let state = Arc::new(TerminalBackendState::new(backend.clone()));

    let (session_id, _, _) = create_launch_session(
        state,
        None,
        backend_session_creator(),
        launch_prompt_test_request(),
        Some("first\nsecond".to_string()),
        std::time::Duration::ZERO,
    )
    .await
    .expect("create ready launch");

    assert_eq!(session_id, "launch-session-1");
    let creates = backend
        .creates
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0].initial_prompt, None);
    assert_eq!(
        backend
            .submits
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice(),
        [("launch-session-1".to_string(), "first\nsecond".to_string())]
    );
}

#[tokio::test]
async fn launch_multiline_prompt_timeout_restarts_with_positional_prompt() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let state = Arc::new(TerminalBackendState::new(backend.clone()));

    let (session_id, _, _) = create_launch_session(
        state,
        None,
        backend_session_creator(),
        launch_prompt_test_request(),
        Some("first\nsecond".to_string()),
        std::time::Duration::ZERO,
    )
    .await
    .expect("create fallback launch");

    assert_eq!(session_id, "launch-session-2");
    let creates = backend
        .creates
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    assert_eq!(creates.len(), 2);
    assert_eq!(creates[0].initial_prompt, None);
    assert_eq!(creates[1].initial_prompt.as_deref(), Some("first\nsecond"));
    assert_eq!(
        backend
            .kills
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_slice(),
        ["launch-session-1"]
    );
    assert!(backend
        .submits
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_empty());
}

#[test]
fn mcp_register_plan_worker_params_parses_optional_worker_kind() {
    let params: McpRegisterPlanWorkerParams = serde_json::from_value(serde_json::json!({
        "sessionId": "pty-1",
        "projectPath": "D:/repo",
        "workerKind": "reviewer"
    }))
    .expect("params with workerKind should parse");
    assert_eq!(params.worker_kind.as_deref(), Some("reviewer"));

    let params: McpRegisterPlanWorkerParams = serde_json::from_value(serde_json::json!({
        "sessionId": "pty-1",
        "projectPath": "D:/repo"
    }))
    .expect("params without workerKind should parse");
    assert_eq!(params.worker_kind, None);
}

#[test]
fn registered_project_path_matches_all_windows_runtime_forms() {
    let registered = r"D:\Repos\App";
    assert!(registered_path_matches(registered, r"d:\repos\app\"));
    assert!(registered_path_matches(registered, "/mnt/d/REPOS/APP"));
    assert!(registered_path_matches(
        registered,
        r"\\wsl.localhost\Ubuntu\mnt\d\Repos\App"
    ));
}

#[test]
fn registration_and_list_dedup_keep_wsl_linux_identity_sensitive() {
    let mut seen = HashSet::new();
    assert!(mark_project_path_seen(&mut seen, r"D:\Repos\App"));
    assert!(!mark_project_path_seen(&mut seen, "/mnt/d/repos/app"));
    assert!(!mark_project_path_seen(
        &mut seen,
        r"\\wsl$\Ubuntu\mnt\d\REPOS\APP"
    ));

    assert!(mark_project_path_seen(
        &mut seen,
        r"\\wsl.localhost\Ubuntu\home\User\App"
    ));
    assert!(mark_project_path_seen(
        &mut seen,
        r"\\wsl.localhost\ubuntu\home\User\App"
    ));
    assert!(mark_project_path_seen(
        &mut seen,
        r"\\wsl.localhost\Ubuntu\home\user\App"
    ));
}

#[test]
fn orchestrator_project_profile_omitted_workspace_matches_project_identity() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    let mut workspace = service
        .get_workspace("alpha")
        .expect("load alpha workspace");
    workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
    service
        .write_workspace_json("alpha", &workspace)
        .expect("persist project profile");

    let context = resolve_project_launch_context("/mnt/d/repos/app/", None, None, &service);

    assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(
        context.launch_profile_id.as_deref(),
        Some("profile-project")
    );
}

#[test]
fn orchestrator_project_profile_explicit_profile_overrides_project_binding() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    let mut workspace = service
        .get_workspace("alpha")
        .expect("load alpha workspace");
    workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
    service
        .write_workspace_json("alpha", &workspace)
        .expect("persist project profile");

    let context = resolve_project_launch_context(
        r"D:\Repos\App\",
        Some("alpha"),
        Some("profile-explicit"),
        &service,
    );

    assert_eq!(
        context.launch_profile_id.as_deref(),
        Some("profile-explicit")
    );
}

#[test]
fn orchestrator_project_profile_inherits_workspace_then_project_then_explicit() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    let mut workspace = service.get_workspace("alpha").unwrap();
    workspace.launch_profile_id = Some("profile-workspace".into());
    workspace = service
        .save_workspace_snapshot("alpha", &workspace)
        .unwrap();
    let resolve = |explicit| {
        resolve_project_launch_context(r"D:\Repos\App", Some("alpha"), explicit, &service)
            .launch_profile_id
    };
    assert_eq!(resolve(None).as_deref(), Some("profile-workspace"));
    workspace.projects[0].launch_profile_id = Some("profile-project".into());
    service.write_workspace_json("alpha", &workspace).unwrap();
    assert_eq!(resolve(None).as_deref(), Some("profile-project"));
    assert_eq!(
        resolve(Some("profile-explicit")).as_deref(),
        Some("profile-explicit")
    );
}

#[test]
fn orchestrator_project_profile_unbound_project_preserves_fallback() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();

    let context = resolve_project_launch_context(r"D:\Repos\App", Some("alpha"), None, &service);

    assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(context.launch_profile_id, None);
}

#[test]
fn orchestrator_project_profile_named_workspace_does_not_use_other_project_binding() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    service
        .create_workspace("other", None)
        .expect("create other workspace");
    service
        .add_project("other", r"D:\Repos\Other")
        .expect("register other project");
    let mut other = service
        .get_workspace("other")
        .expect("load other workspace");
    other.projects[0].launch_profile_id = Some("profile-other".to_string());
    service
        .write_workspace_json("other", &other)
        .expect("persist other project profile");

    let context = resolve_project_launch_context(r"D:\Repos\App", Some("other"), None, &service);

    assert_eq!(context.workspace_name.as_deref(), Some("other"));
    assert_eq!(context.launch_profile_id, None);
}

#[test]
fn orchestrator_project_profile_mcp_and_rest_contexts_have_same_effective_profile() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    let mut workspace = service
        .get_workspace("alpha")
        .expect("load alpha workspace");
    workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
    service
        .write_workspace_json("alpha", &workspace)
        .expect("persist project profile");

    let mcp_context = resolve_project_launch_context(r"D:\Repos\App", None, None, &service);
    let rest_context = resolve_project_launch_context(r"D:\Repos\App", None, None, &service);

    assert_eq!(mcp_context.workspace_name, rest_context.workspace_name);
    assert_eq!(mcp_context.workspace_path, rest_context.workspace_path);
    assert_eq!(
        mcp_context.launch_profile_id,
        rest_context.launch_profile_id
    );
    assert_eq!(
        mcp_context.launch_profile_id.as_deref(),
        Some("profile-project")
    );
}

#[test]
fn orchestrator_project_profile_yolo_gate_rejects_derived_profile() {
    let dir = tempfile::tempdir().expect("create launch profile test directory");
    let service = LaunchProfileService::new(dir.path().join("launch-profiles.json"));
    let profile = service
        .create_profile(LaunchProfileDraft {
            name: Some("Derived YOLO".to_string()),
            alias: None,
            description: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            adapter_options: HashMap::new(),
            target_tools: vec!["claude".to_string()],
            target_runtime: Some("local".to_string()),
            yolo_mode: true,
            mcp_policy: Default::default(),
            skill_policy: Default::default(),
            native_overrides: Default::default(),
            launch_commands: None,
            is_default: false,
        })
        .expect("create derived YOLO profile");

    let error = resolve_orchestrator_launch_profile(
        &service,
        Some(profile.id.as_str()),
        "claude",
        "local",
        None,
        false,
    )
    .expect_err("derived YOLO profile must honor the orchestrator permission gate");

    assert!(error.contains("allowMcpYoloProfiles"));
    // Explicit default can safely override a YOLO profile; implicit defaults
    // still pass through the same gate (the first fixture profile is default).
    assert!(resolve_orchestrator_launch_profile(
        &service,
        Some(&profile.id),
        "claude",
        "local",
        Some(false),
        false
    )
    .is_ok());
    assert!(
        resolve_orchestrator_launch_profile(&service, None, "claude", "local", None, false)
            .is_err()
    );
    assert!(resolve_orchestrator_launch_profile(
        &service,
        Some(&profile.id),
        "codex",
        "local",
        None,
        true
    )
    .is_err());
    // 运行配置不再区分运行位置：同一份 YOLO 配置在 WSL 下同样可解析，
    // 是否放行只取决于 allowMcpYoloProfiles 闸门。
    assert_eq!(
        resolve_orchestrator_launch_profile(
            &service,
            Some(&profile.id),
            "claude",
            "wsl",
            None,
            true
        ),
        Ok(Some(profile.id.clone()))
    );
    assert!(resolve_orchestrator_launch_profile(
        &service,
        Some(&profile.id),
        "claude",
        "wsl",
        None,
        false
    )
    .expect_err("derived YOLO profile is gated regardless of runtime")
    .contains("allowMcpYoloProfiles"));
    assert!(resolve_orchestrator_launch_profile(
        &service,
        Some("missing"),
        "claude",
        "local",
        None,
        true
    )
    .is_err());
}

#[test]
fn orchestrator_project_profile_rest_response_serializes_effective_profile() {
    let response = LaunchTaskResponse {
        task_id: "task-1".to_string(),
        session_id: "session-1".to_string(),
        status: "launching".to_string(),
        runtime_kind: "local".to_string(),
        runtime_source: "default".to_string(),
        launch_profile_id: Some("profile-project".to_string()),
        notice: None,
        provider_id: None,
        provider_account_id: None,
        launch_warnings: Vec::new(),
    };

    let json = serde_json::to_value(response).expect("serialize launch response");
    assert_eq!(json["launchProfileId"], "profile-project");
}

#[test]
fn orchestrator_project_profile_shared_request_projection_covers_mcp_and_rest() {
    let context = ProjectLaunchContext {
        workspace_name: Some("alpha".to_string()),
        workspace_path: Some(r"D:\Repos".to_string()),
        launch_profile_id: Some("profile-project".to_string()),
    };

    let mut mcp_request = launch_prompt_test_request();
    apply_project_launch_context_to_request(&mut mcp_request, &context);
    assert_eq!(mcp_request.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(mcp_request.workspace_path.as_deref(), Some(r"D:\Repos"));
    assert_eq!(
        mcp_request.launch_profile_id.as_deref(),
        Some("profile-project")
    );

    let mut rest_request = launch_prompt_test_request();
    rest_request.workspace_path = Some(r"D:\Explicit".to_string());
    apply_project_launch_context_to_request(&mut rest_request, &context);
    assert_eq!(rest_request.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(rest_request.workspace_path.as_deref(), Some(r"D:\Explicit"));
    assert_eq!(
        rest_request.launch_profile_id.as_deref(),
        Some("profile-project")
    );
}

#[test]
fn orchestrator_project_profile_wsl_unc_matches_windows_project_identity() {
    let (_dir, service) = orchestrator_project_profile_workspace_service();
    let mut workspace = service
        .get_workspace("alpha")
        .expect("load alpha workspace");
    workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
    service
        .write_workspace_json("alpha", &workspace)
        .expect("persist project profile");

    let context = resolve_project_launch_context(
        r"\\wsl.localhost\Ubuntu\mnt\d\repos\app",
        None,
        None,
        &service,
    );

    assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(
        context.launch_profile_id.as_deref(),
        Some("profile-project")
    );
}

#[test]
fn decide_bind_cases() {
    let wsl_used = |source: &str| Some(Ok(Some(source.to_string())));
    // (mode, wsl 使用探测, mirrored, 期望 host, reason 须包含)
    let cases: Vec<(
        &str,
        Option<Result<Option<String>, String>>,
        Option<bool>,
        &str,
        &str,
    )> = vec![
        // 显式模式忽略 WSL 信号
        ("loopback", None, Some(false), "127.0.0.1", ""),
        ("all", None, Some(true), "0.0.0.0", ""),
        // auto 且没有 WSL 使用：保持 loopback
        ("auto", Some(Ok(None)), None, "127.0.0.1", ""),
        // auto + WSL 使用 + mirrored 网络：保持 loopback
        (
            "auto",
            wsl_used("workspace 'x'"),
            Some(true),
            "127.0.0.1",
            "mirrored",
        ),
        // auto + WSL 使用 + NAT（或未知）：开放全部网卡
        (
            "auto",
            wsl_used("launch history"),
            Some(false),
            "0.0.0.0",
            "",
        ),
        ("auto", wsl_used("launch history"), None, "0.0.0.0", ""),
        // 探测失败 fail-open
        (
            "auto",
            Some(Err("boom".to_string())),
            Some(true),
            "0.0.0.0",
            "fail-open",
        ),
    ];
    for (mode, wsl_usage, mirrored, host, reason) in cases {
        let decision = decide_bind(mode, wsl_usage, mirrored);
        assert_eq!(decision.host, host, "mode={mode} mirrored={mirrored:?}");
        assert!(
            decision.reason.contains(reason),
            "reason: {}",
            decision.reason
        );
    }
}

#[test]
fn orchestrator_status_exposes_bounded_retry_then_terminal_failure() {
    let mut status = OrchestratorStatus::default();

    status.begin_attempt(1);
    status.record_bind_failure(1, "port occupied".to_string(), 1_000);

    assert_eq!(status.lifecycle, OrchestratorLifecycle::Binding);
    assert_eq!(status.attempt, Some(1));
    assert_eq!(status.last_error.as_deref(), Some("port occupied"));
    assert_eq!(
        status.next_retry_at,
        Some(1_000 + ORCHESTRATOR_BIND_RETRY_DELAYS_MS[0])
    );

    status.begin_attempt(ORCHESTRATOR_BIND_MAX_ATTEMPTS);
    status.record_bind_failure(
        ORCHESTRATOR_BIND_MAX_ATTEMPTS,
        "still occupied".to_string(),
        2_000,
    );

    assert_eq!(status.lifecycle, OrchestratorLifecycle::Failed);
    assert_eq!(status.attempt, Some(ORCHESTRATOR_BIND_MAX_ATTEMPTS));
    assert_eq!(status.last_error.as_deref(), Some("still occupied"));
    assert_eq!(status.next_retry_at, None);
}

#[test]
fn orchestrator_ready_status_clears_transient_failure_details() {
    let mut status = OrchestratorStatus::default();
    status.begin_attempt(2);
    status.record_bind_failure(2, "temporary".to_string(), 5_000);

    status.mark_ready(47822);

    assert_eq!(status.lifecycle, OrchestratorLifecycle::Ready);
    assert_eq!(status.port, Some(47822));
    assert_eq!(status.attempt, None);
    assert_eq!(status.last_error, None);
    assert_eq!(status.next_retry_at, None);
}

#[test]
fn orchestrator_status_serializes_frontend_field_names() {
    let mut status = OrchestratorStatus::default();
    status.begin_attempt(1);
    status.record_bind_failure(1, "occupied".to_string(), 10_000);

    let value = serde_json::to_value(status).expect("serialize orchestrator status");

    assert_eq!(value["lifecycle"], "binding");
    assert_eq!(value["attempt"], 1);
    assert_eq!(value["lastError"], "occupied");
    assert!(value["nextRetryAt"].is_number());
}

#[tokio::test]
async fn orchestrator_retry_wait_is_cancelled_without_waiting_for_backoff() {
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let waiter = tokio::spawn(wait_for_bind_retry(
        cancel_rx,
        std::time::Duration::from_secs(60),
    ));

    cancel_tx.send(true).expect("send cancellation");

    assert!(!waiter.await.expect("join retry waiter"));
}

#[test]
fn binding_loop_guard_allows_only_one_active_loop() {
    let active = Arc::new(AtomicBool::new(false));
    let first = BindingLoopGuard::acquire(active.clone()).expect("acquire first loop");

    assert!(BindingLoopGuard::acquire(active.clone()).is_none());

    drop(first);
    assert!(BindingLoopGuard::acquire(active).is_some());
}

#[test]
fn parse_wsl_networking_mirrored_variants() {
    assert!(parse_wsl_networking_mirrored(
        "[wsl2]\nnetworkingMode=mirrored\n"
    ));
    assert!(parse_wsl_networking_mirrored(
        "[wsl2]\n networkingMode = Mirrored \n"
    ));
    assert!(!parse_wsl_networking_mirrored(
        "[wsl2]\n# networkingMode=mirrored\n"
    ));
    assert!(!parse_wsl_networking_mirrored("[wsl2]\nmemory=8GB\n"));
    assert!(!parse_wsl_networking_mirrored(
        "[wsl2]\nnetworkingMode=nat\n"
    ));
}

#[tokio::test]
async fn orchestrator_listener_releases_fixed_port_after_drop() {
    let first =
        bind_non_inheritable_listener("127.0.0.1:0".parse().unwrap()).expect("bind first listener");
    let addr = first.local_addr().expect("first listener addr");

    drop(first);

    for attempt in 0..=20 {
        match bind_non_inheritable_listener(addr) {
            Ok(second) => {
                assert_eq!(second.local_addr().expect("second listener addr"), addr);
                return;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && attempt < 20 => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Err(error) => panic!("rebind fixed port: {error}"),
        }
    }

    unreachable!("bounded listener rebind loop must return or panic");
}

#[cfg(windows)]
#[tokio::test]
async fn orchestrator_listener_handle_is_not_inheritable() {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};

    let listener =
        bind_non_inheritable_listener("127.0.0.1:0".parse().unwrap()).expect("bind listener");
    let handle = HANDLE(listener.as_raw_socket() as *mut std::ffi::c_void);
    let mut flags = 0;
    unsafe { GetHandleInformation(handle, &mut flags) }.expect("read listener handle flags");

    assert_eq!(flags & HANDLE_FLAG_INHERIT.0, 0);
}

#[test]
fn default_dispatch_cwd_uses_remote_runtime_path_and_explicit_override_wins() {
    let ssh = ResolvedLaunchRuntime {
        kind: LaunchRuntimeKind::Ssh,
        ssh: Some(SshConnectionInfo {
            host: "host".into(),
            port: 22,
            user: Some("user".into()),
            remote_path: "/srv/project".into(),
            identity_file: None,
            machine_id: None,
            auth_method: None,
        }),
        ..local_runtime()
    };
    for project in ["ssh://user@host/srv/project", "D:/proxy"] {
        assert_eq!(
            resolve_runtime_launch_cwd(project, None, &ssh).unwrap(),
            "/srv/project"
        );
        assert_eq!(
            resolve_runtime_launch_cwd(project, Some("/srv/worktree"), &ssh).unwrap(),
            "/srv/worktree"
        );
    }
    assert!(resolve_runtime_launch_cwd("D:/proxy", Some("D:/wrong"), &ssh).is_err());
    let wsl = ResolvedLaunchRuntime {
        kind: LaunchRuntimeKind::Wsl,
        wsl: Some(WslLaunchInfo {
            distro: Some("Ubuntu".into()),
            remote_path: "/home/user/repo".into(),
            workspace_remote_path: None,
        }),
        ..local_runtime()
    };
    assert_eq!(
        resolve_runtime_launch_cwd("D:/proxy", None, &wsl).unwrap(),
        "/home/user/repo"
    );
    assert_eq!(
        resolve_runtime_launch_cwd("D:/proxy", Some("D:/worktree"), &wsl).unwrap(),
        "D:/worktree"
    );
    assert_eq!(
        resolve_runtime_launch_cwd("D:/project", None, &local_runtime()).unwrap(),
        "D:/project"
    );
}

#[test]
fn launch_profile_mcp_tools_are_registered_with_safety_schema() {
    let router = McpToolHandler::tool_router();

    for name in [
        "dispatch_task",
        "get_task_dispatch",
        "list_launch_profiles",
        "create_runtime_config",
        "delete_launch_profile",
        "bind_workspace_launch_profile",
    ] {
        assert!(router.map.contains_key(name), "missing {name}");
    }

    let create = &router.map["create_runtime_config"].attr;
    assert!(create.input_schema["properties"]["yoloMode"].is_object());
    assert!(create
        .description
        .as_deref()
        .unwrap_or_default()
        .contains("allowMcpYoloProfiles"));

    let launch = &router.map["launch_task"].attr;
    assert!(launch.input_schema["properties"]["profileId"].is_object());
    assert!(launch.input_schema["properties"]["cwd"].is_object());
    assert!(launch.input_schema["properties"]["permissionMode"].is_object());

    let dispatch = &router.map["dispatch_task"].attr;
    assert!(dispatch.input_schema["properties"]["cliTool"].is_object());
    assert!(dispatch.input_schema["properties"]["parentBindingId"].is_object());
    assert!(dispatch.input_schema["properties"]["cwd"].is_object());
    assert!(dispatch.input_schema["properties"]["permissionMode"].is_object());
}

#[test]
fn test_trigger_notification_metadata_schema_is_object() {
    let schema = serde_json::to_value(schemars::schema_for!(McpTriggerNotificationParams))
        .expect("serialize schema");
    let metadata_schema = &schema["properties"]["metadata"];

    assert!(metadata_schema.is_object());
    assert_ne!(metadata_schema, &serde_json::json!(true));
    assert_eq!(
        metadata_schema["type"],
        serde_json::json!(["object", "null"])
    );
    if let Some(required) = schema["required"].as_array() {
        assert!(!required
            .iter()
            .any(|field| field.as_str() == Some("metadata")));
    }
}

#[test]
fn test_trigger_notification_schema_exposes_input_fields_as_optional() {
    let schema = serde_json::to_value(schemars::schema_for!(McpTriggerNotificationParams))
        .expect("serialize schema");
    let props = schema["properties"].as_object().expect("schema properties");
    for field in ["sessionId", "requiresInput", "inputPlaceholder"] {
        assert!(props.contains_key(field), "missing property {field}");
        if let Some(required) = schema["required"].as_array() {
            assert!(
                !required.iter().any(|f| f.as_str() == Some(field)),
                "{field} must stay optional"
            );
        }
    }
}

#[test]
fn browser_agent_tools_are_registered_with_camel_case_tab_ids_and_risk_text() {
    let router = McpToolHandler::tool_router();
    for name in [
        "browser_navigate",
        "browser_evaluate",
        "browser_screenshot",
        "browser_click",
        "browser_snapshot",
        "browser_fill",
        "browser_press_key",
        "browser_scroll",
        "browser_click_element",
        "browser_close",
    ] {
        let route = router
            .map
            .get(name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert!(route.attr.input_schema["properties"]["tabId"].is_object());
    }

    let description = router.map["browser_evaluate"]
        .attr
        .description
        .as_deref()
        .unwrap_or_default();
    assert!(description.contains("任意 JavaScript"));
    assert!(description.contains("64 KiB"));
    for name in [
        "open_browser_tab",
        "browser_list_tabs",
        "browser_navigate",
        "browser_snapshot",
        "browser_fill",
        "browser_press_key",
        "browser_scroll",
        "browser_click_element",
        "browser_screenshot",
        "browser_close",
    ] {
        assert!(
            CORE_MCP_TOOLS.contains(&name),
            "browser tool missing from shared CLI/Agent surface: {name}"
        );
    }
}
