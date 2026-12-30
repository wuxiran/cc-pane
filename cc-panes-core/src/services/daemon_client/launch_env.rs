//! 会话的启动程序与配置目录。

use super::*;

impl TerminalDaemonClient {
    /// `None` = 该会话没有这份信息，或旧 daemon 没有这条路由（404/405）。
    pub fn get_session_launch_env(
        &self,
        session_id: &str,
    ) -> AppResult<Option<crate::services::terminal_service::SessionLaunchEnv>> {
        let response = self.request("GET", &session_path(session_id, "/launch-env"), true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }
}
