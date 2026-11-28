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
pub(super) fn ensure_loopback_no_proxy(env_vars: &mut HashMap<String, String>) {
    let existing = env_vars
        .get("NO_PROXY")
        .or_else(|| env_vars.get("no_proxy"))
        .cloned()
        .or_else(|| std::env::var("NO_PROXY").ok())
        .or_else(|| std::env::var("no_proxy").ok());
    let value = no_proxy_with_loopback(existing.as_deref());
    env_vars.insert("NO_PROXY".to_string(), value.clone());
    env_vars.insert("no_proxy".to_string(), value);
}

impl TerminalService {
    /// 开关开着且这次是「本机 + Claude/Codex + API key 账号（带 key）」时，登记网关路由并改写
    /// `launch_env` 的上游地址。网关起不来 / 上游或代理无效 → 返回带
    /// `REDACT_GATEWAY_UNAVAILABLE` 码的错误，调用方据此拒绝启动。
    pub(super) fn route_through_redact_gateway(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
        local_runtime: bool,
        env_vars: &HashMap<String, String>,
        launch_env: &mut ProviderLaunchEnv,
    ) -> Result<RedactRouteGuard> {
        let none = RedactRouteGuard { token: None };
        if !self.settings_service.get_settings().privacy.redact_gateway
            || plan.mode != ProviderMode::Managed
        {
            return Ok(none);
        }
        let Some(provider) = plan.provider.as_ref() else {
            return Ok(none);
        };
        let Some(route) = plan_gateway_route(
            provider.provider_type,
            cli_tool.as_id(),
            local_runtime,
            launch_env,
        ) else {
            return Ok(none);
        };
        let (proxy, no_proxy) = upstream_proxy(&route.upstream, env_vars);
        let handle = RedactGateway::global()
            .register_route(&route.upstream, proxy.as_deref(), no_proxy.as_deref())
            .map_err(anyhow::Error::new)?;
        apply_gateway_base_url(launch_env, &route, &handle.base_url);
        info!(
            cli_tool = cli_tool.as_id(),
            provider_id = %provider.id,
            via_proxy = proxy.is_some(),
            "create_session: routed through redact gateway"
        );
        Ok(RedactRouteGuard {
            token: Some(handle.token),
        })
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
        let Ok(env) = self.provider_service.masked_launch_env(
            provider,
            plan.account_id.as_deref(),
            cli_tool.as_id(),
        ) else {
            return false;
        };
        plan_gateway_route(provider.provider_type, cli_tool.as_id(), true, &env).is_some()
    }
}
