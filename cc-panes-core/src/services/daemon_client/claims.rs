//! 会话写权限租约的客户端：申请、续租、强制抢占与释放。

use super::*;

/// 强制抢占被运行中的 daemon 拒绝（旧 daemon 不认识 `force`）。前端据此降级为「暂不支持」。
pub const FORCE_CLAIM_UNSUPPORTED: &str = "FORCE_CLAIM_UNSUPPORTED";

/// 一次 claim / 续租请求的裁决（见 `TerminalDaemonClient::claim_session_outcome`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// 本实例持有（含老 daemon 无租约路由的兼容放行）。
    Granted,
    /// 409：另一个实例持有有效租约。
    HeldByOther,
    /// 新 daemon 明确回 `SESSION_NOT_FOUND`：会话已退出/被回收，没有租约可言。
    SessionGone,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimSessionRequest<'a> {
    app_instance_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl_ms: Option<u64>,
    /// 强制抢占（只在 true 时序列化，普通 claim/续租的请求体保持原样）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    force: bool,
}

impl TerminalDaemonClient {
    /// 探测 daemon 是否支持写权限租约（评审 #11 的 capability 协商）。
    ///
    /// 失败或字段缺失一律返回 `false`（fail-closed）：调用方据此禁用自动接管。
    pub fn claims_supported(&self) -> bool {
        self.status()
            .ok()
            .and_then(|status| status.claims_supported)
            .unwrap_or(false)
    }

    /// 申请或续租会话写权限（docs/61 阶段 2）。
    ///
    /// 返回 `Ok(true)` = 本实例持有；`Ok(false)` = 被别的实例持有（409）或新 daemon
    /// 明确返回 `SESSION_NOT_FOUND`，调用方应退化成只读，**不要重试抢占**。
    ///
    /// 老 daemon 的未知路由通常返回 404（部分实现返回 405），两者都兼容放行；但
    /// **不能**据此认为拿到了互斥——是否真有裁决要看 `claims_supported()`（评审 #11）。
    pub fn claim_session(&self, session_id: &str, ttl_ms: Option<u64>) -> AppResult<bool> {
        Ok(self.claim_session_outcome(session_id, ttl_ms)? == ClaimOutcome::Granted)
    }

    /// 与 `claim_session` 同一请求，但区分「被别的实例持有」和「会话已不存在」。
    ///
    /// 续租线程必须分开处理两者：会话自然退出/被回收后续租拿到的 `SESSION_NOT_FOUND`
    /// 不是丢租——若照丢租上报，前端会给一个已经死掉的会话挂上「写权限由另一个
    /// CC-Panes 实例持有」横幅（单实例下表现为「自己抢自己」）。
    pub fn claim_session_outcome(
        &self,
        session_id: &str,
        ttl_ms: Option<u64>,
    ) -> AppResult<ClaimOutcome> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms,
            force: false,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            // 409 被他人持有，不该继续写。
            409 => Ok(ClaimOutcome::HeldByOther),
            // Axum 对未知路由也返回 404。只有新 daemon 的结构化错误码能证明会话
            // 确实不存在；其余 404 按旧 daemon 兼容处理，能力仍由 status 字段裁决。
            404 if response_code(body).as_deref() == Some("SESSION_NOT_FOUND") => {
                Ok(ClaimOutcome::SessionGone)
            }
            404 => Ok(ClaimOutcome::Granted),
            // 405 路由不存在（老 daemon）：放行写入，但没有互斥保证。
            405 => Ok(ClaimOutcome::Granted),
            code if (200..300).contains(&code) => Ok(ClaimOutcome::Granted),
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// **强制**抢占会话写权限：无视现持有者（用户显式「抢回写权限」）。
    ///
    /// 返回 `Ok(true)` = 已持有；`Ok(false)` = 会话已不存在（新 daemon 的
    /// `SESSION_NOT_FOUND`）。前任持有者由其续租线程在下一轮拿到 409 后自行降只读。
    ///
    /// 兼容旧 daemon（不认识 `force` 字段、静默按普通 claim 裁决）：
    /// - 409：新 daemon 对 force **永不回 409**，所以这必然是旧 daemon → 明确报错
    ///   `FORCE_CLAIM_UNSUPPORTED`，绝不当成功（否则终端仍只读却显示「已抢回」）；
    /// - 2xx 但响应缺 `forced`：旧 daemon 按普通 claim 批准（对侧租约已过期），
    ///   写权限是真的拿到了，照常返回 true；
    /// - 未结构化 404 / 405：daemon 根本没有租约裁决，写入本就放行，与普通 claim 同口径。
    pub fn force_claim_session(&self, session_id: &str) -> AppResult<bool> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms: None,
            force: true,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "POST",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            409 => Err(AppError::coded(
                FORCE_CLAIM_UNSUPPORTED,
                "running terminal daemon does not support force-claiming a session; restart the daemon after upgrading",
            )),
            404 => Ok(response_code(body).as_deref() != Some("SESSION_NOT_FOUND")),
            405 => Ok(true),
            code if (200..300).contains(&code) => {
                let forced = serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|value| value.get("forced")?.as_bool())
                    .unwrap_or(false);
                if !forced {
                    tracing::warn!(
                        session_id,
                        "daemon granted force claim without `forced` marker (legacy daemon, lease was free)"
                    );
                }
                Ok(true)
            }
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// 释放写权限租约。老 daemon 无此路由时静默成功。
    pub fn release_session_claim(&self, session_id: &str) -> AppResult<()> {
        let body = serde_json::to_string(&ClaimSessionRequest {
            app_instance_id: &self.instance_id,
            ttl_ms: None,
            force: false,
        })
        .map_err(|error| AppError::from(error.to_string()))?;
        let response = self.request(
            "DELETE",
            &session_path(session_id, "/claim"),
            true,
            Some(&body),
        )?;
        let (status, body) = split_http_response(&response)?;
        match status {
            404 | 405 | 409 => Ok(()),
            code if (200..300).contains(&code) => Ok(()),
            code => Err(daemon_http_error(code, body)),
        }
    }

    /// 当前所有有效租约：sessionId → ownerInstanceId。老 daemon 返回空表。
    pub fn list_session_claims(&self) -> AppResult<std::collections::HashMap<String, String>> {
        let response = self.request("GET", "/api/sessions/claims", true, None)?;
        let (status, body) = split_http_response(&response)?;
        if status == 404 || status == 405 {
            return Ok(std::collections::HashMap::new());
        }
        if !(200..300).contains(&status) {
            return Err(daemon_http_error(status, body));
        }
        serde_json::from_str(body).map_err(|error| AppError::from(error.to_string()))
    }
}
