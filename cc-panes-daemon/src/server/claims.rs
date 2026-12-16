//! 会话写权限租约（docs/61 阶段 2）：裁决、写入闸门与对应路由。

use super::*;

/// 一条会话写权限租约。
#[derive(Debug, Clone)]
pub(crate) struct SessionClaim {
    pub(super) owner: String,
    pub(super) expires_at: Instant,
}

impl SessionClaim {
    fn is_live(&self, now: Instant) -> bool {
        self.expires_at > now
    }
}

/// 租约 TTL 边界：太短会让一次 GC 停顿就丢掉写权限，太长会让崩溃的实例长期占着会话。
const CLAIM_TTL_DEFAULT_MS: u64 = 30_000;
pub(super) const CLAIM_TTL_MIN_MS: u64 = 5_000;
pub(super) const CLAIM_TTL_MAX_MS: u64 = 300_000;
/// 调用方声明自身实例身份的请求头。缺失 = 匿名客户端（旧版本）。
pub(super) const INSTANCE_HEADER: &str = "x-cc-panes-instance";

impl DaemonConfig {
    /// 申请或续租一条会话的写权限。
    ///
    /// 同一 owner 重复调用即续租（幂等）；租约过期后任何实例都可以接手。
    /// 返回 `Err(existing_owner)` 表示会话正被别的实例持有。
    pub(crate) fn try_claim_session(
        &self,
        session_id: &str,
        owner: &str,
        ttl_ms: Option<u64>,
    ) -> Result<SessionClaim, String> {
        let ttl = ttl_ms
            .unwrap_or(CLAIM_TTL_DEFAULT_MS)
            .clamp(CLAIM_TTL_MIN_MS, CLAIM_TTL_MAX_MS);
        let now = Instant::now();
        let mut claims = self.inner.session_claims.write();

        if let Some(existing) = claims.get(session_id) {
            if existing.is_live(now) && existing.owner != owner {
                return Err(existing.owner.clone());
            }
        }

        let claim = SessionClaim {
            owner: owner.to_string(),
            expires_at: now + Duration::from_millis(ttl),
        };
        claims.insert(session_id.to_string(), claim.clone());
        Ok(claim)
    }

    /// **强制**把写租约转给 `owner`，无视当前持有者（用户在只读横幅上显式点「抢回」）。
    ///
    /// 返回被顶掉的前任持有者（仅当它是**另一个**实例且租约仍在有效期内）。
    /// 前任不另行通知：它的续租线程下一轮（≤10s）拿到 409 会经 `report_claim_lost`
    /// 自行降为只读，写入也会立即被 `ensure_may_write` / WS 入站闸门拒绝——
    /// 复用既有丢租语义，不新开通道。
    pub(crate) fn force_claim_session(
        &self,
        session_id: &str,
        owner: &str,
        ttl_ms: Option<u64>,
    ) -> Option<String> {
        let ttl = ttl_ms
            .unwrap_or(CLAIM_TTL_DEFAULT_MS)
            .clamp(CLAIM_TTL_MIN_MS, CLAIM_TTL_MAX_MS);
        let now = Instant::now();
        let claim = SessionClaim {
            owner: owner.to_string(),
            expires_at: now + Duration::from_millis(ttl),
        };
        self.inner
            .session_claims
            .write()
            .insert(session_id.to_string(), claim)
            .filter(|previous| previous.is_live(now) && previous.owner != owner)
            .map(|previous| previous.owner)
    }

    /// 释放租约。只有持有者能释放；过期租约任何人都可以清掉。
    pub(crate) fn release_session_claim(&self, session_id: &str, owner: &str) -> bool {
        let now = Instant::now();
        let mut claims = self.inner.session_claims.write();
        match claims.get(session_id) {
            Some(existing) if existing.owner == owner || !existing.is_live(now) => {
                claims.remove(session_id);
                true
            }
            Some(_) => false,
            None => true,
        }
    }

    /// 当前**仍在有效期内**的持有者。过期租约视为无人持有。
    pub(crate) fn session_claim_owner(&self, session_id: &str) -> Option<String> {
        let now = Instant::now();
        self.inner
            .session_claims
            .read()
            .get(session_id)
            .filter(|claim| claim.is_live(now))
            .map(|claim| claim.owner.clone())
    }

    /// 判断某调用方是否可以写这条会话。
    ///
    /// 无有效租约 → 放行（向后兼容，见 `session_claims` 注释）。
    /// 有租约 → 只有持有者能写；匿名调用方一律拒绝。
    pub(crate) fn may_write_session(&self, session_id: &str, caller: Option<&str>) -> bool {
        match self.session_claim_owner(session_id) {
            None => true,
            Some(owner) => caller == Some(owner.as_str()),
        }
    }

    /// 会话结束时丢弃租约，避免 map 随会话数无限增长。
    pub(crate) fn forget_session_claim(&self, session_id: &str) {
        self.inner.session_claims.write().remove(session_id);
    }

    /// 清理已过期的租约项。读路径不写锁，所以由 claim/list 这类低频写路径顺带调用，
    /// 避免租约表随着"曾被 claim 过但早已过期"的会话无界增长（docs/61 评审 #4）。
    pub(crate) fn prune_expired_claims(&self) {
        let now = Instant::now();
        self.inner
            .session_claims
            .write()
            .retain(|_, claim| claim.is_live(now));
    }

    /// 全部仍在有效期内的租约。过期项不返回（也不在这里清理——读路径不写锁）。
    pub(crate) fn live_session_claims(&self) -> HashMap<String, String> {
        let now = Instant::now();
        self.inner
            .session_claims
            .read()
            .iter()
            .filter(|(_, claim)| claim.is_live(now))
            .map(|(session_id, claim)| (session_id.clone(), claim.owner.clone()))
            .collect()
    }
}

/// 读取调用方声明的实例身份。缺失即匿名（旧版客户端）。
pub(crate) fn caller_instance(headers: &HeaderMap) -> Option<String> {
    headers
        .get(INSTANCE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 写入类操作的租约闸门。无租约放行，有租约只放持有者。
pub(super) fn ensure_may_write(
    config: &DaemonConfig,
    session_id: &str,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let caller = caller_instance(headers);
    if config.may_write_session(session_id, caller.as_deref()) {
        return Ok(());
    }
    let owner = config.session_claim_owner(session_id).unwrap_or_default();
    Err((
        StatusCode::CONFLICT,
        Json(serde_json::json!({
            "code": "SESSION_CLAIMED",
            "message": format!("session is claimed by another instance: {owner}"),
            "owner": owner,
        })),
    ))
}

/// 当前所有**仍在有效期内**的写权限租约：sessionId → ownerInstanceId。
/// 前端据此判断某条无主会话是否已被别的实例持有，从而不去提供接管。
pub(super) async fn list_session_claims(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<HashMap<String, String>>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config.prune_expired_claims();
    Ok(Json(config.live_session_claims()))
}

pub(super) async fn claim_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ClaimRequest>,
) -> Result<Json<ClaimResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let owner = req
        .app_instance_id
        .or_else(|| caller_instance(&headers))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            json_error(
                StatusCode::BAD_REQUEST,
                "MISSING_INSTANCE_ID",
                "appInstanceId is required to claim a session",
            )
        })?;

    // 只允许对真实存在的活会话 claim（docs/61 评审 #4）：否则调用方可以往
    // 任意字符串上占坑，租约表被垃圾项撑大，且掩盖会话已消失的事实。
    match config.terminal_backend().get_session_status(&id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(json_error(
                StatusCode::NOT_FOUND,
                "SESSION_NOT_FOUND",
                "cannot claim a session that does not exist",
            ));
        }
        Err(error) => return Err(internal_error(error)),
    }
    config.prune_expired_claims();

    if req.force {
        let previous_owner = config.force_claim_session(&id, &owner, req.ttl_ms);
        if let Some(previous) = previous_owner.as_deref() {
            tracing::warn!(
                session_id = %id,
                previous_owner = %previous,
                new_owner = %owner,
                "session write claim force-transferred; previous owner drops to read-only on next renewal"
            );
        }
        config.touch_session(&id);
        return Ok(Json(ClaimResponse {
            session_id: id,
            owner,
            granted: true,
            previous_owner,
            forced: true,
        }));
    }

    match config.try_claim_session(&id, &owner, req.ttl_ms) {
        Ok(_) => {
            config.touch_session(&id);
            Ok(Json(ClaimResponse {
                session_id: id,
                owner,
                granted: true,
                previous_owner: None,
                forced: false,
            }))
        }
        Err(existing_owner) => Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "code": "SESSION_CLAIMED",
                "message": format!("session is claimed by another instance: {existing_owner}"),
                "owner": existing_owner,
            })),
        )),
    }
}

pub(super) async fn release_session_claim(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ClaimRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let owner = req
        .app_instance_id
        .or_else(|| caller_instance(&headers))
        .unwrap_or_default();
    if config.release_session_claim(&id, &owner) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(json_error(
            StatusCode::CONFLICT,
            "SESSION_CLAIMED",
            "session is claimed by another instance",
        ))
    }
}
