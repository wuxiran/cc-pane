//! 脱敏网关（docs/117）：会话统计与启动预检。

use super::*;

impl TerminalDaemonClient {
    /// 脱敏网关的会话统计（docs/117）。`None` = 不经网关，或旧 daemon 没有这条路由。
    pub fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> AppResult<Option<crate::services::redact_gateway::RedactionStats>> {
        Ok(self.get_redaction_route(session_id)?.flatten())
    }

    /// 外层 `None` = 旧 daemon 没有这条路由（404/405，答不了）；
    /// `Some(None)` = daemon 明确答「该会话没登记网关路由」。
    pub fn get_redaction_route(
        &self,
        session_id: &str,
    ) -> AppResult<Option<Option<crate::services::redact_gateway::RedactionStats>>> {
        let response = self.request("GET", &session_path(session_id, "/redactions"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body)
            .map(Some)
            .map_err(|error| AppError::from(error.to_string()))
    }

    /// 启动前确认 daemon 能做脱敏网关（docs/117）：让它立刻重读设置，回答它是否看到开关已开。
    ///
    /// `Ok(None)` = 旧 daemon 没有这条路由——它会无视开关直连上游，调用方必须拒绝启动。
    pub fn prepare_redact_gateway(&self) -> AppResult<Option<bool>> {
        let response = self.request("POST", "/api/redact-gateway/prepare", true, Some("{}"))?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let parsed: serde_json::Value =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(
            parsed.get("enabled").and_then(serde_json::Value::as_bool) == Some(true),
        ))
    }

    /// 该走脱敏网关的启动：daemon 必须认得预检路由，且重读设置后确实看到开关已开。
    /// 桌面与 web 两条创建路径共用（失败关闭：旧 daemon 会悄悄直连上游）。
    pub fn ensure_redact_gateway(&self, required: bool) -> AppResult<()> {
        if !required {
            return Ok(());
        }
        match self.prepare_redact_gateway()? {
            Some(true) => Ok(()),
            Some(false) => Err(AppError::coded(
                crate::services::redact_gateway::REDACT_GATEWAY_UNAVAILABLE,
                "The terminal daemon does not see the redact gateway setting yet; the launch was refused so it cannot reach the provider directly",
            )),
            None => Err(AppError::coded(
                "REDACT_GATEWAY_DAEMON_UNSUPPORTED",
                "The running terminal daemon predates the redact gateway and would send requests to the provider directly; close the existing sessions (or restart CC-Panes) so the daemon can be replaced",
            )),
        }
    }
}
