//! Orchestrator Bearer 令牌的共享句柄。
//!
//! 令牌可在运行中更换（设置 → 设备与访问 → 编排器 →「更换令牌」）：HTTP / MCP 路由、
//! 重负载门禁与 `OrchestratorService` 持有同一个句柄，每次鉴权都读当前值，
//! 换掉之后旧令牌在下一个请求就失效，不需要重启监听。

use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
pub struct OrchestratorToken(Arc<RwLock<String>>);

impl OrchestratorToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(Arc::new(RwLock::new(token.into())))
    }

    /// 当前令牌（拷贝）。
    pub fn current(&self) -> String {
        self.0
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// 常量时间比较候选令牌与当前令牌。
    pub fn matches(&self, candidate: &str) -> bool {
        let current = self.0.read().unwrap_or_else(|error| error.into_inner());
        cc_panes_core::services::device_token_service::constant_time_eq(
            current.as_bytes(),
            candidate.as_bytes(),
        )
    }

    pub fn replace(&self, token: String) {
        *self.0.write().unwrap_or_else(|error| error.into_inner()) = token;
    }
}

impl From<String> for OrchestratorToken {
    fn from(token: String) -> Self {
        Self::new(token)
    }
}

impl From<&str> for OrchestratorToken {
    fn from(token: &str) -> Self {
        Self::new(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_the_rotated_value() {
        let token = OrchestratorToken::new("old");
        let shared = token.clone();
        assert!(shared.matches("old"));
        token.replace("new".into());
        assert!(!shared.matches("old"));
        assert!(shared.matches("new"));
        assert_eq!(shared.current(), "new");
    }
}
