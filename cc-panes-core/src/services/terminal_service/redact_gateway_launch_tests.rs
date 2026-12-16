use super::*;
use crate::services::{ProviderEnvLayer, ResolvedEnvVar};

#[test]
fn loopback_no_proxy_survives_user_provider_vars_and_reaches_settings_env() {
    let mut env_vars = HashMap::from([("NO_PROXY".to_string(), "settings.lan".to_string())]);
    let mut provider_vars = HashMap::from([("no_proxy".to_string(), "corp.lan".to_string())]);
    let mut custom = provider_vars.clone();

    ensure_loopback_no_proxy(&mut env_vars, &mut provider_vars, &mut custom);
    // 启动路径稍后会再盖一遍用户填的变量：回环地址必须仍在。
    env_vars.extend(custom.clone());

    for vars in [&env_vars, &provider_vars, &custom] {
        for key in ["NO_PROXY", "no_proxy"] {
            assert_eq!(vars[key], "corp.lan,127.0.0.1,localhost", "{key}");
        }
    }
}

#[test]
fn provider_and_account_proxy_vars_win_over_settings_proxy() {
    let base = HashMap::from([("HTTPS_PROXY".to_string(), "http://settings:1".to_string())]);
    let extra = HashMap::from([("HTTPS_PROXY".to_string(), "http://runner:2".to_string())]);
    let launch = ProviderLaunchEnv {
        vars: vec![ResolvedEnvVar {
            name: "HTTPS_PROXY".to_string(),
            value: "http://provider:3".to_string(),
            sensitive: false,
            layer: ProviderEnvLayer::Account,
            overrides: None,
        }],
        ..ProviderLaunchEnv::default()
    };
    let merged = gateway_proxy_env(&base, Some(&extra), &launch);
    let (proxy, _) = upstream_proxy("https://relay.test", &merged);
    assert_eq!(proxy.as_deref(), Some("http://provider:3"));

    let merged = gateway_proxy_env(&base, Some(&extra), &ProviderLaunchEnv::default());
    let (proxy, _) = upstream_proxy("https://relay.test", &merged);
    assert_eq!(proxy.as_deref(), Some("http://runner:2"));
}

mod agent_chat {
    use super::super::super::*;
    use crate::models::provider::{AccountKind, Provider, ProviderAccount, ProviderType};

    fn service(gateway_on: bool) -> (Arc<TerminalService>, tempfile::TempDir) {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let app_paths = Arc::new(AppPaths::new(Some(
            temp_dir.path().to_string_lossy().to_string(),
        )));
        let settings_service = Arc::new(SettingsService::new_with_config_path(
            temp_dir.path().join("config.toml"),
        ));
        let mut settings = settings_service.get_settings();
        settings.privacy.redact_gateway = gateway_on;
        settings_service.update_settings(settings).unwrap();
        let registry = Arc::new(CliToolRegistry::with_builtin_adapters());
        let provider_service = ProviderService::with_secret_store(
            app_paths.providers_path(),
            Arc::new(crate::services::ProviderSecretStore::memory()),
        );
        for (id, provider_type) in [
            ("relay", ProviderType::Proxy),
            ("openai", ProviderType::OpenAI),
        ] {
            provider_service
                .add_provider(Provider {
                    id: id.to_string(),
                    name: id.to_string(),
                    provider_type,
                    accounts: vec![ProviderAccount {
                        id: "key".to_string(),
                        name: "key".to_string(),
                        kind: AccountKind::ApiKey,
                        secret: Some("sk-test-0123456789abcdef".to_string()),
                        ..ProviderAccount::default()
                    }],
                    ..Provider::default()
                })
                .unwrap();
        }
        let service = Arc::new(TerminalService::new(
            settings_service,
            Arc::new(provider_service),
            app_paths,
            registry.clone(),
            Arc::new(ProjectCliHooksService::new(registry)),
            Arc::new(SshCredentialService::new_memory()),
        ));
        (service, temp_dir)
    }

    fn plan(
        service: &TerminalService,
        cli_tool: CliTool,
        provider_id: &str,
    ) -> ResolvedProviderPlan {
        let providers = service.provider_service.list_providers();
        resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: LaunchProviderSelection::Inherit,
                requested_provider_id: Some(provider_id),
                requested_model_id: None,
                profile_provider_id: None,
                profile_model_id: None,
                workspace_provider_id: None,
                requested_account_id: None,
                profile_account_id: None,
                workspace_account_id: None,
                default_provider_id: None,
                adapter_options: None,
            },
            &providers,
            &service.cli_registry,
        )
        .unwrap()
    }

    #[test]
    fn claude_agent_chat_is_refused_while_the_gateway_is_on() {
        let (service, _dir) = service(true);
        let plan = plan(&service, CliTool::Claude, "relay");
        let mut env = service
            .resolve_provider_launch_env(&plan, CliTool::Claude)
            .unwrap();
        let error = service
            .route_agent_chat_through_redact_gateway(&plan, CliTool::Claude, &mut env)
            .unwrap_err();
        assert_eq!(error.code(), Some("REDACT_GATEWAY_AGENT_CHAT_UNSUPPORTED"));
    }

    #[test]
    fn codex_agent_chat_is_routed_through_the_gateway() {
        let (service, _dir) = service(true);
        let plan = plan(&service, CliTool::Codex, "openai");
        let mut env = service
            .resolve_provider_launch_env(&plan, CliTool::Codex)
            .unwrap();
        assert!(service
            .route_agent_chat_through_redact_gateway(&plan, CliTool::Codex, &mut env)
            .unwrap());
        assert!(env
            .base_url
            .as_deref()
            .is_some_and(|url| url.starts_with("http://127.0.0.1:")));
    }

    #[test]
    fn agent_chat_is_untouched_while_the_gateway_is_off() {
        let (service, _dir) = service(false);
        let plan = plan(&service, CliTool::Claude, "relay");
        let mut env = service
            .resolve_provider_launch_env(&plan, CliTool::Claude)
            .unwrap();
        assert!(!service
            .route_agent_chat_through_redact_gateway(&plan, CliTool::Claude, &mut env)
            .unwrap());
    }
}
