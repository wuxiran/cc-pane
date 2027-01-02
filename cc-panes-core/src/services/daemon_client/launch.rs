//! 创建、取消启动，以及按 launch id 反查会话。

use super::*;

#[derive(Debug, Default)]
enum ResponseField<T> {
    #[default]
    Missing,
    Present(Option<T>),
}

impl<'de, T> Deserialize<'de> for ResponseField<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Option::<T>::deserialize(deserializer).map(Self::Present)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateSessionResponse {
    session_id: String,
    #[serde(default)]
    reused_existing: bool,
    #[serde(default)]
    resolved_model_id: ResponseField<String>,
    /// 旧 daemon 不回这个字段 → None（不知道实际用了哪个账号）。
    #[serde(default)]
    resolved_account_id: Option<String>,
    /// 同上：旧 daemon 不回 → None（落库时退回请求里的供应商）。
    #[serde(default)]
    resolved_provider_id: Option<String>,
    /// 旧 daemon 不回 → None（对话 id 只能等 CLI hook 报上来）。
    #[serde(default)]
    issued_resume_id: Option<String>,
    /// 旧 daemon 不回 → 空。
    #[serde(default)]
    launch_warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindByLaunchResponse {
    session_id: String,
}

impl TerminalDaemonClient {
    pub fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        self.create_session_with_outcome(request)
            .map(|outcome| outcome.session_id)
    }

    pub fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<crate::services::CreateSessionOutcome> {
        let expected_session_id = request.expected_saved_session_id.clone();
        let requested_model_id = request.model_id.clone();
        let body = create_session_body(
            &request,
            crate::services::sidecar_resource::process_resource_dir(),
        )?;
        let response = self.request_with_timeout(
            "POST",
            "/api/sessions",
            true,
            Some(&body),
            self.create_timeout,
        )?;
        let parsed: CreateSessionResponse = parse_json_response(&response)?;
        Ok(crate::services::CreateSessionOutcome {
            reused_existing: parsed.reused_existing
                || expected_session_id.as_deref() == Some(parsed.session_id.as_str()),
            session_id: parsed.session_id,
            resolved_model_id: match parsed.resolved_model_id {
                ResponseField::Missing => requested_model_id,
                ResponseField::Present(model_id) => model_id,
            },
            resolved_account_id: parsed.resolved_account_id,
            resolved_provider_id: parsed.resolved_provider_id,
            issued_resume_id: parsed.issued_resume_id,
            launch_warnings: parsed.launch_warnings,
        })
    }

    /// Cancel a launch that may still be inside daemon-side synchronous creation. Older daemons
    /// do not expose the launch endpoint, so fall back to launch-id lookup plus idempotent kill.
    pub fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        if launch_id.trim().is_empty() {
            return Ok(());
        }
        let path = format!("/api/launches/{}", urlencoding::encode(launch_id));
        let response = self.request_with_timeout("DELETE", &path, true, None, self.kill_timeout)?;
        let (status, body) = split_http_response(&response)?;
        if (200..300).contains(&status) {
            return Ok(());
        }
        if status == 404 || status == 405 {
            if let Some(session_id) = self.find_session_id_by_launch_id(launch_id)? {
                return self.kill_session_with_reason(&session_id, KillReason::LaunchTimeout);
            }
            return Ok(());
        }
        Err(daemon_http_error(status, body))
    }

    pub fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        if launch_id.trim().is_empty() {
            return Ok(None);
        }
        let path = format!("/api/sessions-by-launch/{}", urlencoding::encode(launch_id));
        let response = self.request("GET", &path, true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        let parsed: FindByLaunchResponse =
            serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))?;
        Ok(Some(parsed.session_id))
    }
}

/// 创建请求体：核心请求 + app 的资源目录（daemon 进程拿不到 Tauri 资源目录，docs/110 批 1）。
/// 旧 daemon 不认 `sidecarResourceDir`，按未知字段忽略。
pub(super) fn create_session_body(
    request: &CreateSessionRequest,
    resource_dir: Option<std::path::PathBuf>,
) -> AppResult<String> {
    let mut value =
        serde_json::to_value(request).map_err(|error| AppError::from(error.to_string()))?;
    if let (Some(dir), Some(object)) = (resource_dir, value.as_object_mut()) {
        object.insert(
            "sidecarResourceDir".to_string(),
            serde_json::Value::String(dir.to_string_lossy().into_owned()),
        );
    }
    serde_json::to_string(&value).map_err(|error| AppError::from(error.to_string()))
}
