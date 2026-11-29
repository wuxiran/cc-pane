//! 桥接路由（`/acp/*`、`/mesh/*`、`/provider-export/*`）的鉴权：两枚令牌、两种信任。
//!
//! - **会话令牌**（orchestrator Bearer）注入了每个本机 CLI 会话（`CC_PANES_API_TOKEN`、
//!   会话 MCP 配置）。任何 agent 都拿得到它，所以它**不能**替请求声明来源：持会话
//!   令牌的请求一律剥掉 `x-ccpanes-origin`，按最低信任的 `mobile` 处理（远程策略
//!   `full` 降级、供应商导出 403）。
//! - **桥令牌**只写进 `mcp-orchestrator.json` 的 `bridge.token`，不注入任何会话，
//!   给 cc-panes-web 代理专用。只有它才能用 `x-ccpanes-origin` 告知来源
//!   （`device:<名>` = 已核实的设备令牌）。

use axum::{extract::Request, http::HeaderMap};

use crate::services::acp_bridge_routes::ORIGIN_HEADER;
use crate::services::OrchestratorToken;

/// 谁在调桥接路由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeCaller {
    /// cc-panes-web 代理（桥令牌）：来源头可信。
    Proxy,
    /// 持会话令牌的本机进程：来源头不可信。
    Session,
}

#[derive(Clone)]
pub struct BridgeCredentials {
    session: OrchestratorToken,
    bridge: OrchestratorToken,
}

impl BridgeCredentials {
    pub fn new(session: OrchestratorToken, bridge: OrchestratorToken) -> Self {
        Self { session, bridge }
    }

    pub fn classify(&self, headers: &HeaderMap) -> Option<BridgeCaller> {
        let token = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))?;
        if !self.bridge.current().is_empty() && self.bridge.matches(token) {
            Some(BridgeCaller::Proxy)
        } else if self.session.matches(token) {
            Some(BridgeCaller::Session)
        } else {
            None
        }
    }

    /// 鉴权并按信任级别清洗请求：未授权 → false；会话令牌 → 剥掉来源头。
    pub fn authorize(&self, request: &mut Request) -> bool {
        match self.classify(request.headers()) {
            Some(BridgeCaller::Proxy) => true,
            Some(BridgeCaller::Session) => {
                request.headers_mut().remove(ORIGIN_HEADER);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    fn request(token: &str) -> Request {
        Request::builder()
            .header("authorization", format!("Bearer {token}"))
            .header(ORIGIN_HEADER, "device%3AMac")
            .body(Body::empty())
            .unwrap()
    }

    #[test]
    fn only_the_bridge_token_may_declare_an_origin() {
        let creds = BridgeCredentials::new("session".into(), "bridge".into());
        let mut proxied = request("bridge");
        assert!(creds.authorize(&mut proxied));
        assert!(proxied.headers().get(ORIGIN_HEADER).is_some());

        let mut session = request("session");
        assert!(creds.authorize(&mut session));
        assert!(
            session.headers().get(ORIGIN_HEADER).is_none(),
            "a CLI session cannot claim to be a paired device"
        );
        assert_eq!(
            crate::services::acp_bridge_routes::request_origin(session.headers()),
            "mobile"
        );

        assert!(!creds.authorize(&mut request("nope")));
    }

    #[test]
    fn empty_bridge_token_never_matches() {
        let creds = BridgeCredentials::new("session".into(), "".into());
        let mut empty = Request::builder()
            .header("authorization", "Bearer ")
            .body(Body::empty())
            .unwrap();
        assert!(!creds.authorize(&mut empty));
    }
}
