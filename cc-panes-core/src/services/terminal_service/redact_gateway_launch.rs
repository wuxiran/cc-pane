//! 启动路径接脱敏网关（docs/117 §6）：开关开着、这次启动该走网关时，把上游地址换成
//! 本机网关；网关不可用就**拒绝启动**（失败关闭），绝不悄悄直连。

use super::TerminalService;
use crate::models::CliTool;
use crate::services::redact_gateway::{
    apply_gateway_base_url, no_proxy_with_loopback, plan_gateway_route, upstream_proxy,
    RedactGateway,
};
use crate::services::ProviderLaunchEnv;
use crate::services::{ProviderMode, ResolvedProviderPlan};
use anyhow::Result;
use std::collections::HashMap;
use tracing::info;

/// 登记了路由但启动没走完时，撤掉路由（启动成功后 `disarm`，之后由会话退出 / 关闭撤）。
pub(super) struct RedactRouteGuard {
    token: Option<String>,
}

impl RedactRouteGuard {
    pub(super) fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub(super) fn is_routed(&self) -> bool {
        self.token.is_some()
    }

    pub(super) fn disarm(&mut self) {
        self.token = None;
    }
}

impl Drop for RedactRouteGuard {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            RedactGateway::global().release_route(&token);
        }
    }
}

/// 子进程 `NO_PROXY` 补本机地址：CLI 连网关不能绕去代理。
///
/// 用户在供应商 / 账号上填的变量会在适配器注入之后再盖一遍进程 env，Claude 的
/// `--settings` env 又会盖过进程 env——所以合并值（用户值优先，再补回环地址）要同时
/// 写进这三张表，之后哪一层 extend 都冲不掉回环地址。
pub(super) fn ensure_loopback_no_proxy(
    env_vars: &mut HashMap<String, String>,
    provider_vars: &mut HashMap<String, String>,
    provider_custom_vars: &mut HashMap<String, String>,
) {
    let existing = [&*provider_custom_vars, &*provider_vars, &*env_vars]
        .into_iter()
        .find_map(|vars| vars.get("NO_PROXY").or_else(|| vars.get("no_proxy")))
        .cloned()
        .or_else(|| std::env::var("NO_PROXY").ok())
        .or_else(|| std::env::var("no_proxy").ok());
    let value = no_proxy_with_loopback(existing.as_deref());
    for vars in [env_vars, provider_vars, provider_custom_vars] {
        vars.insert("NO_PROXY".to_string(), value.clone());
        vars.insert("no_proxy".to_string(), value.clone());
    }
}

/// 现有 `NO_PROXY`（启动环境优先，其次宿主进程）补上回环地址后的值。
pub(super) fn loopback_no_proxy_value(env_vars: &HashMap<String, String>) -> String {
    let existing = env_vars
        .get("NO_PROXY")
        .or_else(|| env_vars.get("no_proxy"))
        .cloned()
        .or_else(|| std::env::var("NO_PROXY").ok())
        .or_else(|| std::env::var("no_proxy").ok());
    no_proxy_with_loopback(existing.as_deref())
}

/// 网关出站代理要看的环境：与子进程最终拿到的同口径——设置里的代理打底，runner 的
/// extra_env 其次，供应商 / 账号上填的变量最后（用户在供应商上填的 HTTPS_PROXY 必须生效）。
pub(super) fn gateway_proxy_env(
    base: &HashMap<String, String>,
    extra_env: Option<&HashMap<String, String>>,
    launch_env: &ProviderLaunchEnv,
) -> HashMap<String, String> {
    let mut merged = base.clone();
    if let Some(extra) = extra_env {
        merged.extend(extra.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    merged.extend(launch_env.env_map());
    merged
}

/// 指纹密钥文件（数据目录下，0600）。daemon 与 app 共用一把，进程重启后占位符不变。
pub(super) const REDACT_KEY_FILE: &str = "redact-gateway.key";

impl TerminalService {
    /// 开关开着时，这次启动会不会走网关（纯判定，不登记）。
    pub(super) fn redact_gateway_route_plan(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
        local_runtime: bool,
        launch_env: &ProviderLaunchEnv,
    ) -> Option<crate::services::redact_gateway::GatewayRoutePlan> {
        if !self.settings_service.get_settings().privacy.redact_gateway
            || plan.mode != ProviderMode::Managed
        {
            return None;
        }
        let provider = plan.provider.as_ref()?;
        plan_gateway_route(
            provider.provider_type,
            cli_tool.as_id(),
            local_runtime,
            launch_env,
        )
    }

    /// 开关开着且这次是「本机 + Claude/Codex + API key 账号（带 key）」时，登记网关路由并改写
    /// `launch_env` 的上游地址。网关起不来 / 上游或代理无效 → 返回带
    /// `REDACT_GATEWAY_UNAVAILABLE` 码的错误，调用方据此拒绝启动。
    pub(super) fn route_through_redact_gateway(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
        local_runtime: bool,
        proxy_env: &HashMap<String, String>,
        launch_env: &mut ProviderLaunchEnv,
    ) -> Result<RedactRouteGuard> {
        let token = self
            .register_redact_route(plan, cli_tool, local_runtime, proxy_env, launch_env, false)
            .map_err(anyhow::Error::new)?;
        Ok(RedactRouteGuard { token })
    }

    /// 登记路由并改写 `launch_env`；不该走网关时返回 `None`。`shared` = 按上游 + 代理
    /// 复用、不随会话撤销的路由（Agent Chat）。
    pub(super) fn register_redact_route(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
        local_runtime: bool,
        proxy_env: &HashMap<String, String>,
        launch_env: &mut ProviderLaunchEnv,
        shared: bool,
    ) -> crate::utils::error::AppResult<Option<String>> {
        let Some(route) = self.redact_gateway_route_plan(plan, cli_tool, local_runtime, launch_env)
        else {
            return Ok(None);
        };
        let (proxy, no_proxy) = upstream_proxy(&route.upstream, proxy_env);
        let gateway = RedactGateway::global();
        gateway.use_key_file(&self.app_paths.data_dir().join(REDACT_KEY_FILE));
        let handle = if shared {
            gateway.register_shared_route(&route.upstream, proxy.as_deref(), no_proxy.as_deref())
        } else {
            gateway.register_route(&route.upstream, proxy.as_deref(), no_proxy.as_deref())
        }?;
        apply_gateway_base_url(launch_env, &route, &handle.base_url);
        info!(
            cli_tool = cli_tool.as_id(),
            provider_id = plan
                .provider
                .as_ref()
                .map(|p| p.id.as_str())
                .unwrap_or_default(),
            via_proxy = proxy.is_some(),
            shared,
            "routed through redact gateway"
        );
        Ok(Some(handle.token))
    }

    /// 是否「本次启动需要脱敏网关」（不读钥匙串、不登记路由）。app 侧在把创建请求发给
    /// daemon 之前用它决定要不要先确认 daemon 支持并已看到开关（旧 daemon 会悄悄直连）。
    pub fn launch_requires_redact_gateway(
        &self,
        request: &crate::models::CreateSessionRequest,
    ) -> bool {
        if request.ssh.is_some()
            || request.wsl.is_some()
            || !self.settings_service.get_settings().privacy.redact_gateway
        {
            return false;
        }
        let cli_tool = request.effective_cli_tool();
        let Some(plan) = self.resolve_request_provider_plan(request) else {
            return false;
        };
        if plan.mode != ProviderMode::Managed {
            return false;
        }
        let Some(provider) = plan.provider.as_ref() else {
            return false;
        };
        // 读不出启动 env 时无从判断路由形态：按「需要网关」处理（失败关闭），
        // 让 daemon 预检把关，而不是放行到可能直连上游的旧 daemon。
        let Ok(env) = self.provider_service.masked_launch_env(
            provider,
            plan.account_id.as_deref(),
            cli_tool.as_id(),
        ) else {
            return true;
        };
        plan_gateway_route(provider.provider_type, cli_tool.as_id(), true, &env).is_some()
    }
}

#[cfg(test)]
mod tests {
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
}
