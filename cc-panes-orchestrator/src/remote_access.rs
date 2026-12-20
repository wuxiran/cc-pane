//! 编排端口的进门判定：主令牌、访客令牌（[`crate::guest_tokens`]）与请求来源地址。
//!
//! 规则（纯函数 [`decide_access`]，由 `mcp_auth_middleware` 对**所有**路由调用）：
//!
//! 1. 访客令牌只在 `/mcp`（core 工具面）有效：命中时放行并把 [`GuestCaller`] 插进请求扩展，
//!    工具侧的调用方 launchId 一律取授权里的值（URL 上的 `launchId` / `acpChatId` 不认）；
//!    其余路由（`/mcp-full`、`/mcp-hub`、REST、桥子路由……）带访客令牌一律 403。
//! 2. 端口**只因** `allowRemoteCallers` 才对外开放时（[`RemotePeerPolicy::guest_only_remote`]），
//!    非回环来源只能走第 1 条；主令牌、无令牌都 403。拿不到来源地址按非回环处理（fail closed）。
//! 3. 其余照旧：`/mcp*` 要主令牌（否则 401），REST 与桥子路由交给 handler 自己鉴权。
use std::net::{IpAddr, SocketAddr};

use axum::http::StatusCode;

use crate::guest_tokens::GuestGrant;

/// 访客调用方身份：`mcp_auth_middleware` 校验访客令牌后插进请求扩展。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestCaller {
    pub device_id: String,
    pub launch_id: String,
    pub label: String,
}

impl From<GuestGrant> for GuestCaller {
    fn from(grant: GuestGrant) -> Self {
        Self {
            device_id: grant.device_id,
            launch_id: grant.launch_id,
            label: grant.label,
        }
    }
}

/// 来源地址策略（每次编排启动按绑定决策定一次）。默认不看来源地址，与旧行为相同。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemotePeerPolicy {
    /// 非回环来源只接受 `/mcp` 上的访客令牌。
    pub guest_only_remote: bool,
}

/// 一次请求里与进门有关的事实。
#[derive(Debug, Clone)]
pub struct AccessInput<'a> {
    pub path: &'a str,
    pub is_options: bool,
    /// 来源地址（axum `ConnectInfo`）；拿不到为 `None`。
    pub peer: Option<SocketAddr>,
    /// 带了有效主令牌（Bearer 或 `?token=`）。
    pub master_ok: bool,
    /// 带了有效访客令牌时的授权。
    pub guest: Option<GuestGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessDecision {
    /// 照旧放行（主令牌请求，或交给 handler 自己鉴权的 REST / 桥子路由）。
    Pass,
    /// 访客令牌放行到 `/mcp`，身份见 [`GuestCaller`]。
    Guest(GuestCaller),
    Reject(StatusCode, &'static str),
}

pub const MISSING_TOKEN_MESSAGE: &str = "Invalid or missing Bearer token";
pub const GUEST_SCOPE_MESSAGE: &str = "guest tokens are only valid on /mcp";
pub const REMOTE_PEER_MESSAGE: &str =
    "remote callers must use a guest token on /mcp (allowRemoteCallers)";

/// core 工具面的挂载点 `/mcp`（不含 `/mcp-full`、`/mcp-hub`）。
pub fn is_core_mcp_path(path: &str) -> bool {
    path == "/mcp" || path.starts_with("/mcp/")
}

/// 回环来源（含 IPv4 映射的 IPv6 回环）。
pub fn is_loopback_peer(peer: SocketAddr) -> bool {
    match peer.ip() {
        IpAddr::V4(ip) => ip.is_loopback(),
        IpAddr::V6(ip) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

pub fn decide_access(input: AccessInput<'_>, policy: RemotePeerPolicy) -> AccessDecision {
    if input.is_options {
        return AccessDecision::Pass;
    }
    let remote = policy.guest_only_remote && !input.peer.is_some_and(is_loopback_peer);
    if let Some(grant) = input.guest {
        if !input.master_ok || remote {
            return if is_core_mcp_path(input.path) {
                AccessDecision::Guest(grant.into())
            } else {
                AccessDecision::Reject(StatusCode::FORBIDDEN, GUEST_SCOPE_MESSAGE)
            };
        }
    }
    if remote {
        return AccessDecision::Reject(StatusCode::FORBIDDEN, REMOTE_PEER_MESSAGE);
    }
    if input.path.starts_with("/mcp") && !input.master_ok {
        return AccessDecision::Reject(StatusCode::UNAUTHORIZED, MISSING_TOKEN_MESSAGE);
    }
    AccessDecision::Pass
}

#[cfg(test)]
#[path = "remote_access_tests.rs"]
mod tests;
