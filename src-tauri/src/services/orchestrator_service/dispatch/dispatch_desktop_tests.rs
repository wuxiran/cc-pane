//! `dispatch/dispatch.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_core::services::session_launch::dispatch_running_status;
use cc_panes_orchestrator::service::dispatch::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn test_parse_launch_cli_tool_supported_values() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert_eq!(
            parse_launch_cli_tool(&registry, None).unwrap(),
            CliTool::Claude
        );
        for (id, expected) in [
            ("codex", CliTool::Codex),
            ("opencode", CliTool::Opencode),
            ("grok", CliTool::Grok),
            ("pi", CliTool::Pi),
            ("cursor", CliTool::Cursor),
        ] {
            assert_eq!(
                parse_launch_cli_tool(&registry, Some(id)).unwrap(),
                expected
            );
        }
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CoDeX ")).unwrap(),
            CliTool::Codex
        );
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CuRsOr ")).unwrap(),
            CliTool::Cursor
        );
    }

    #[test]
    fn test_parse_launch_cli_tool_rejects_non_orchestrated_tools() {
        let registry = CliToolRegistry::with_builtin_adapters();
        let kimi = parse_launch_cli_tool(&registry, Some("kimi")).unwrap_err();
        assert!(kimi.contains("not supported by launch_task yet"));
        // opencode / cursor 现已放行，不应再被拒绝
        assert!(parse_launch_cli_tool(&registry, Some("opencode")).is_ok());
        assert!(parse_launch_cli_tool(&registry, Some("cursor")).is_ok());
    }

    /// `none` 与未注册 id 都必须报「未知」，不能因为 `from_id("none")` 能解析
    /// 就被当成一个可编排的 CLI 放进来。
    #[test]
    fn test_parse_launch_cli_tool_rejects_none_and_unknown() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert!(parse_launch_cli_tool(&registry, Some("none"))
            .unwrap_err()
            .contains("Unknown cliTool"));
        assert!(
            parse_launch_cli_tool(&registry, Some("definitely-not-a-cli"))
                .unwrap_err()
                .contains("Unknown cliTool")
        );
    }

    /// 准入白名单从硬编码换成 registry 能力位后，仍未验证编排链路的 CLI 必须
    /// **逐个**保持被拒。cursor 已在 0.12.x 放行，不再列入。
    #[test]
    fn test_parse_launch_cli_tool_keeps_remaining_legacy_rejections() {
        let registry = CliToolRegistry::with_builtin_adapters();
        for tool in ["kimi", "gemini", "omp", "jcode", "antigravity"] {
            let error = parse_launch_cli_tool(&registry, Some(tool))
                .expect_err(&format!("{tool} must stay rejected"));
            assert!(
                error.contains("not supported by launch_task yet"),
                "{tool}: unexpected error {error}"
            );
        }
    }

    /// registry 是生产契约（`with_builtin_adapters` 全量注册）。但准入判定现在
    /// 依赖它，所以要钉死残缺 registry 的方向：**fail-closed，一律拒绝**，
    /// 绝不能因为查不到 adapter 就放行。
    #[test]
    fn test_parse_launch_cli_tool_is_fail_closed_on_empty_registry() {
        let registry = CliToolRegistry::new();
        for tool in [None, Some("claude"), Some("codex")] {
            assert!(
                parse_launch_cli_tool(&registry, tool).is_err(),
                "empty registry must reject {tool:?}"
            );
        }
    }

    #[test]
    fn parent_tab_id_prefers_live_caller_tab_then_inherited_then_parent_binding() {
        let some = |value: &str| Some(value.to_string());
        assert_eq!(
            choose_parent_tab_id(some("tab-live"), some("tab-old"), some("tab-binding")),
            some("tab-live")
        );
        assert_eq!(
            choose_parent_tab_id(None, some("tab-old"), some("tab-binding")),
            some("tab-old")
        );
        assert_eq!(
            choose_parent_tab_id(some("  "), None, some("tab-binding")),
            some("tab-binding")
        );
        assert_eq!(choose_parent_tab_id(None, None, None), None);
    }

    #[test]
    fn parent_session_id_must_match_the_parent_binding_when_both_are_known() {
        assert_eq!(
            reconcile_parent_session_id("parent-a", None, Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );
        assert_eq!(
            reconcile_parent_session_id("parent-a", Some("session-a"), Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );

        let error = reconcile_parent_session_id(
            "parent-a",
            Some("session-requested"),
            Some("session-bound"),
        )
        .unwrap_err();
        assert!(error.contains("不一致"));
    }

    #[test]
    fn dispatched_leader_child_can_receive_directives_and_ordinary_tasks_stay_tasks() {
        let service = directive_test_service();
        let (leader, _) = register_directive_plan(&service, &[]);
        let mut request = CreateTaskBindingRequest {
            title: "dispatched worker".into(),
            role: Some(TaskBindingRole::Task),
            parent_id: Some(leader.id.clone()),
            plan_path: None,
            normalized_plan_path: None,
            prompt: Some("task".into()),
            session_id: Some("new-worker-session".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: None,
        };
        apply_dispatch_parent(&mut request, Some(&leader));
        let worker = service.create(request.clone()).unwrap();
        assert_eq!(worker.role, TaskBindingRole::Worker);
        assert_eq!(worker.plan_path, leader.plan_path);
        let (_, targets) =
            resolve_directive_targets(&service, "leader-session", Some("new-worker-session"), None)
                .expect("dispatch worker must be addressable by its leader");
        assert_eq!(targets[0].worker_binding_id, worker.id);
        let (_, broadcast) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id)).unwrap();
        assert!(broadcast
            .iter()
            .any(|target| target.worker_binding_id == worker.id));
        request.role = Some(TaskBindingRole::Task);
        request.plan_path = None;
        request.normalized_plan_path = None;
        apply_dispatch_parent(&mut request, Some(&worker));
        assert_eq!(request.role, Some(TaskBindingRole::Task));
        assert!(request.plan_path.is_none());
        apply_dispatch_parent(&mut request, None);
        assert_eq!(request.role, Some(TaskBindingRole::Task));
    }

    #[test]
    fn dispatch_envelope_records_the_resolved_provider_and_account() {
        let plan_for = |provider_id: Option<&str>, selection: &str| {
            TaskDispatchService::default()
                .plan(TaskDispatchRequest {
                    cli_tool: Some("claude".to_string()),
                    project_path: "/repo".to_string(),
                    workspace_name: None,
                    profile_id: None,
                    cwd: None,
                    permission_mode: None,
                    model_id: None,
                    provider_id: provider_id.map(str::to_string),
                    provider_account_id: None,
                    provider_selection: Some(selection.to_string()),
                    runtime_kind: Some("local".to_string()),
                    prompt: Some("do it".to_string()),
                    resume_id: None,
                    fork_session_id: None,
                    parent_binding_id: None,
                    parent_session_id: None,
                    parent_tab_id: None,
                })
                .expect("plan dispatch")
        };
        let launched = |provider_id: Option<&str>, account_id: Option<&str>| {
            let mut json = serde_json::json!({
                "taskId": "task", "sessionId": "session", "status": "launching",
                "runtimeKind": "local", "runtimeSource": "default",
            });
            if let Some(provider_id) = provider_id {
                json["providerId"] = provider_id.into();
            }
            if let Some(account_id) = account_id {
                json["providerAccountId"] = account_id.into();
            }
            serde_json::from_value::<LaunchTaskResponse>(json).expect("launch response")
        };

        // 供应商是继承来的：请求里是空的，信封里要存解析出的那一家和它的账号
        let mut inherited = plan_for(None, "inherit");
        assert!(inherited.envelope.provider_id.is_none());
        record_resolved_provider(
            &mut inherited.envelope,
            &launched(Some("provider-a"), Some("default")),
        );
        assert_eq!(
            inherited.envelope.provider_id.as_deref(),
            Some("provider-a")
        );
        assert_eq!(
            inherited.envelope.provider_account_id.as_deref(),
            Some("default")
        );
        assert_eq!(
            inherited.envelope.provider_selection.as_deref(),
            Some("inherit")
        );

        // 原生启动没有解析结果：保留请求原值
        let mut native = plan_for(Some("__system__"), "inherit");
        record_resolved_provider(&mut native.envelope, &launched(None, None));
        assert_eq!(native.envelope.provider_id.as_deref(), Some("__system__"));
        assert!(native.envelope.provider_account_id.is_none());

        // 解析出的是另一家、又没报账号（旧后台）：请求里的账号不能留着套到这家头上
        let mut switched = plan_for(Some("provider-a"), "inherit");
        switched.envelope.provider_account_id = Some("work".to_string());
        record_resolved_provider(&mut switched.envelope, &launched(Some("provider-b"), None));
        assert_eq!(switched.envelope.provider_id.as_deref(), Some("provider-b"));
        assert!(switched.envelope.provider_account_id.is_none());
    }

    #[test]
    fn dispatch_envelope_persists_before_and_after_session_creation() {
        let service = directive_test_service();
        let mut plan = TaskDispatchService::default()
            .plan(TaskDispatchRequest {
                cli_tool: Some("gemini".to_string()),
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                profile_id: Some("profile-a".to_string()),
                cwd: Some("D:/repo".into()),
                permission_mode: Some("default".into()),
                model_id: Some("test-model".into()),
                provider_id: Some("test-provider".into()),
                provider_account_id: None,
                provider_selection: Some("explicit".into()),
                runtime_kind: Some("local".to_string()),
                prompt: Some("implement the task".to_string()),
                resume_id: None,
                fork_session_id: None,
                parent_binding_id: Some("leader-a".to_string()),
                parent_session_id: Some("leader-session".to_string()),
                parent_tab_id: None,
            })
            .expect("plan dispatch");
        let dispatch_task_id = plan.envelope.task_id.clone();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "repo (gemini)".to_string(),
                role: Some(TaskBindingRole::Task),
                parent_id: Some("leader-a".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: Some("implement the task".to_string()),
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                cli_tool: Some("gemini".to_string()),
                worker_kind: None,
                metadata: None,
            })
            .expect("create pending binding");

        plan.attach_binding_id(binding.id.clone());
        let running = service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    session_id: Some("pty-gemini".to_string()),
                    status: Some(TaskBindingStatus::Running),
                    metadata: Some(dispatch_binding_metadata(&plan.envelope)),
                    ..Default::default()
                },
            )
            .expect("backfill session");

        let envelope = &running.metadata.as_ref().expect("metadata")["dispatchEnvelope"];
        assert_eq!(running.session_id.as_deref(), Some("pty-gemini"));
        assert_eq!(running.status, TaskBindingStatus::Running);
        assert_eq!(envelope["taskId"], dispatch_task_id);
        assert_eq!(envelope["bindingId"], binding.id);
        assert_eq!(envelope["resolvedCliTool"], "gemini");
        // Gemini 在批 2（MCP 补齐）之后接了 MCP；信封如实记录适配器能力。
        assert_eq!(envelope["mcp"]["supported"], true);

        let parsed = dispatch_envelope_from_binding(&running).expect("parse dispatch envelope");
        assert_eq!(parsed.task_id, dispatch_task_id);
        assert_eq!(parsed.binding_id.as_deref(), Some(binding.id.as_str()));
        assert_eq!(parsed.resolved_cli_tool, "gemini");
    }

    #[test]
    fn dispatch_task_environment_exposes_only_valid_dispatch_context() {
        let env = dispatch_task_environment(Some("binding-a"), Some("dispatch-a"))
            .expect("dispatch environment");
        assert_eq!(
            env.get("CC_PANES_TASK_BINDING_ID"),
            Some(&"binding-a".to_string())
        );
        assert_eq!(
            env.get("CC_PANES_DISPATCH_TASK_ID"),
            Some(&"dispatch-a".to_string())
        );
        assert!(dispatch_task_environment(Some("  "), None).is_none());
    }

    #[test]
    fn dispatch_response_backfill_never_resurrects_terminal_binding() {
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Pending),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Running),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Waiting),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(dispatch_running_status(TaskBindingStatus::Completed), None);
        assert_eq!(dispatch_running_status(TaskBindingStatus::Failed), None);
    }
}
