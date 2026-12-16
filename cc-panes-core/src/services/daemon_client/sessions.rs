//! 会话操作：状态、输入、尺寸、终止与资源策略。

use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WriteSessionRequest<'a> {
    data: &'a str,
    /// 缺省 = 用户输入。旧 daemon 不认这个字段，serde 会忽略，降级为原行为。
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubmitSessionRequest<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResizeSessionRequest {
    cols: u16,
    rows: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HookStatusRequest {
    status: SessionStatus,
}

impl TerminalDaemonClient {
    pub fn list_sessions(&self) -> AppResult<Vec<SessionStatusInfo>> {
        self.get_json("/api/sessions", true)
    }

    pub fn get_terminal_flow_diagnostics(
        &self,
        session_id: &str,
    ) -> AppResult<Option<crate::services::terminal_output_flow::OutputFlowDiagnostics>> {
        let response =
            self.request("GET", &session_path(session_id, "/output-flow"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None); // Legacy daemon does not expose this route.
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }

    pub fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        let response = self.request("GET", &session_path(session_id, "/status"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let status =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(status))
    }

    pub fn write_session(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.write_session_with_source(session_id, data, None)
    }

    /// `source = Some("system")` 表示这是前端代答的查询回复：会话活在 daemon 进程，
    /// ECHO 判定必须由持有 PTY 的那一侧做，所以来源要随请求过去。
    pub fn write_session_with_source(
        &self,
        session_id: &str,
        data: &str,
        source: Option<&str>,
    ) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/write"),
            true,
            &WriteSessionRequest { data, source },
        )
    }

    pub fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/submit"),
            true,
            &SubmitSessionRequest { text },
        )
    }

    pub fn resize_session(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.post_empty(
            &session_path(session_id, "/resize"),
            true,
            &ResizeSessionRequest { cols, rows },
        )
    }

    pub fn kill_session(&self, session_id: &str) -> AppResult<()> {
        self.kill_session_with_reason(session_id, KillReason::Unknown)
    }

    /// 带来源的 kill。reason 走 query 参数：旧 daemon 忽略未知 query，天然向后兼容。
    pub fn kill_session_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        let path = format!(
            "{}?reason={}",
            session_path(session_id, ""),
            reason.as_str()
        );
        let response = self.request_with_timeout("DELETE", &path, true, None, self.kill_timeout)?;
        let (status, body) = split_http_response(&response)?;
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        Ok(())
    }

    pub fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        let body = serde_json::to_string(&HookStatusRequest { status })
            .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/hook-status"),
            true,
            Some(&body),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        // 会话已退出（404）不算错误——状态回写本就是尽力而为。
        if status_code == 404 || (200..300).contains(&status_code) {
            return Ok(());
        }
        Err(daemon_http_error(status_code, body))
    }

    /// POST `/api/sessions/{id}/resource-policy`（0.12.22）。
    ///
    /// 版本偏斜：0.12.21 的 daemon 没这条路由，axum 回裸 404（无结构化 code）→
    /// `Unsupported("daemon too old")`，UI 显示"不支持"而非报错；结构化 `NOT_FOUND` =
    /// 会话已退出。
    pub fn set_resource_policy(
        &self,
        session_id: &str,
        policy: &SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        let body =
            serde_json::to_string(policy).map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/resource-policy"),
            true,
            Some(&body),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        if (200..300).contains(&status_code) {
            return serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()));
        }
        if status_code == 404 || status_code == 405 {
            let structured_code = serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|value| value.get("code")?.as_str().map(str::to_string));
            return Ok(match structured_code.as_deref() {
                Some("NOT_FOUND") => ResourcePolicyStatus::unsupported("session not found"),
                _ => ResourcePolicyStatus::unsupported(
                    "daemon too old: resource-policy route missing",
                ),
            });
        }
        Err(daemon_http_error(status_code, body))
    }

    /// 清 Job 内存越线告警（W5）。旧 daemon 无此路由（裸 404/405）→ `Ok(false)`：
    /// 它也不会产生这种告警，没什么可清。结构化 NOT_FOUND（会话已退出）同样 `Ok(false)`。
    pub fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        let response = self.request(
            "POST",
            &session_path(session_id, "/job-memory-warning/clear"),
            true,
            Some("{}"),
        )?;
        let (status_code, body) = split_http_response(&response)?;
        if (200..300).contains(&status_code) {
            let value: serde_json::Value =
                serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
            return Ok(value
                .get("cleared")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false));
        }
        if status_code == 404 || status_code == 405 {
            return Ok(false);
        }
        Err(daemon_http_error(status_code, body))
    }
}
