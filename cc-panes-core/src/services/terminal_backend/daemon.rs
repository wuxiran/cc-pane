//! daemon 后端：经 `TerminalDaemonClient` 操作，并持有本实例的写权限租约。

use super::*;

#[derive(Clone)]
pub struct DaemonTerminalBackend {
    pub(super) client: TerminalDaemonClient,
    /// 本实例持有写权限的会话集合（docs/61 阶段 2）。
    /// 由创建者写入，续租线程按此表定期续约；丢租时移除并告警。
    ///
    /// 续租线程只持 `Weak`：本类型是 `Clone` 的，用 `Drop` 停线程会让任意一个克隆
    /// 析构就掐掉所有实例的续租。改成最后一个 backend 释放时 upgrade 失败自然退出。
    pub(super) owned_sessions: Arc<OwnedLeases>,
    /// 判定「这次启动该不该走脱敏网关」（docs/117）。设置后 `create_session*` 先确认
    /// daemon 支持并已看到开关，否则拒绝——旧 daemon 会悄悄直连上游。桌面在
    /// `TerminalBackendState` 自行预检（含重连路径），不设；web 随附服务经此补上。
    redact_gateway_planner: Option<RedactGatewayPlanner>,
}

/// 见 [`DaemonTerminalBackend::with_redact_gateway_planner`]。
pub type RedactGatewayPlanner = Arc<dyn Fn(&CreateSessionRequest) -> bool + Send + Sync>;

impl DaemonTerminalBackend {
    pub fn new(client: TerminalDaemonClient) -> Self {
        let owned_sessions = Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
            String,
            Arc<OwnedSessionLease>,
        >::new()));
        // 续租线程：租约是 TTL 制，不续就会过期，别的实例便可接手。
        // 单独起线程而不是挂在请求路径上——用户长时间不操作的会话同样要保住写权限。
        spawn_claim_renewal(&client, &owned_sessions);

        Self {
            client,
            owned_sessions,
            redact_gateway_planner: None,
        }
    }

    pub fn with_redact_gateway_planner(mut self, planner: RedactGatewayPlanner) -> Self {
        self.redact_gateway_planner = Some(planner);
        self
    }

    pub(super) fn remember_owned(&self, session_id: &str) {
        if let Ok(mut owned) = self.owned_sessions.lock() {
            owned
                .entry(session_id.to_string())
                .or_insert_with(|| Arc::new(OwnedSessionLease::default()));
        }
    }

    /// 强制抢回后**换入新租约**（而不是沿用旧的）：在途续租拿着旧租约的 409 裁决，
    /// 回来时经 `remove_lost_lease` 的 `Arc::ptr_eq` 复核认出自己已过期，不会误删。
    fn replace_owned(&self, session_id: &str) {
        if let Ok(mut owned) = self.owned_sessions.lock() {
            owned.insert(
                session_id.to_string(),
                Arc::new(OwnedSessionLease::default()),
            );
        }
    }

    fn release_owned(&self, session_id: &str) -> AppResult<()> {
        let lease = self
            .owned_sessions
            .lock()
            .ok()
            .and_then(|owned| owned.get(session_id).cloned());
        // 共用桌面租约身份时只停本地续租、不发 daemon DELETE：daemon 只比 owner，
        // 删掉的会是桌面自己的写租约（桌面被打成只读）。未被桌面续租的租约靠 TTL 过期。
        let shared = self.client.shares_lease_identity();
        let Some(lease) = lease else {
            if shared {
                return Ok(());
            }
            return self.client.release_session_claim(session_id);
        };
        let _gate = lease
            .gate
            .lock()
            .map_err(|_| AppError::from("session claim release lock poisoned"))?;
        if let Ok(mut owned) = self.owned_sessions.lock() {
            if owned
                .get(session_id)
                .is_some_and(|current| Arc::ptr_eq(current, &lease))
            {
                owned.remove(session_id);
            }
        }
        if shared {
            return Ok(());
        }
        self.client.release_session_claim(session_id)
    }
}

impl TerminalBackend for DaemonTerminalBackend {
    fn get_terminal_flow_diagnostics(&self, session_id: &str) -> Option<OutputFlowDiagnostics> {
        self.client
            .get_terminal_flow_diagnostics(session_id)
            .inspect_err(
                |error| tracing::warn!(%session_id, %error, "daemon flow diagnostics unavailable"),
            )
            .ok()
            .flatten()
    }

    fn get_session_launch_env(
        &self,
        session_id: &str,
    ) -> Option<crate::services::terminal_service::SessionLaunchEnv> {
        self.client
            .get_session_launch_env(session_id)
            .inspect_err(
                |error| tracing::debug!(%session_id, %error, "daemon session launch env unavailable"),
            )
            .ok()
            .flatten()
    }

    fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> Option<crate::services::redact_gateway::RedactionStats> {
        self.client
            .get_redaction_stats(session_id)
            .inspect_err(
                |error| tracing::debug!(%session_id, %error, "daemon redaction stats unavailable"),
            )
            .ok()
            .flatten()
    }

    /// daemon 明确答「没登记」才算未路由；旧 daemon（404/405）或请求失败一律 `Unknown`。
    fn get_redaction_status(
        &self,
        session_id: &str,
    ) -> crate::services::redact_gateway::RedactionRouteStatus {
        use crate::services::redact_gateway::RedactionRouteStatus;
        match self.client.get_redaction_route(session_id) {
            Ok(Some(Some(stats))) => RedactionRouteStatus::Routed { stats },
            Ok(Some(None)) => RedactionRouteStatus::NotRouted,
            Ok(None) => RedactionRouteStatus::Unknown,
            Err(error) => {
                tracing::debug!(%session_id, %error, "daemon redaction status unavailable");
                RedactionRouteStatus::Unknown
            }
        }
    }

    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        self.create_session_with_outcome(request)
            .map(|outcome| outcome.session_id)
    }

    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        if let Some(planner) = self.redact_gateway_planner.as_ref() {
            self.client.ensure_redact_gateway(planner(&request))?;
        }
        let outcome = self.client.create_session_with_outcome(request)?;
        let session_id = &outcome.session_id;
        // 创建者即所有者：立刻 claim，之后由续租线程保活。
        // claim 失败不影响会话可用性（daemon 无租约时放行），所以只告警不回滚。
        match self.client.claim_session(session_id, None) {
            Ok(true) => {
                self.remember_owned(session_id);
            }
            Ok(false) => tracing::warn!(
                session_id = %session_id,
                "newly created session is already claimed by another instance"
            ),
            Err(error) => tracing::warn!(
                session_id = %session_id,
                err = %error,
                "failed to claim newly created session"
            ),
        }
        Ok(outcome)
    }

    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.client.write_session(session_id, data)
    }

    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        // 会话在 daemon 进程，ECHO 只能由持有 PTY 的那一侧判定，这里只负责把来源带过去。
        self.client
            .write_session_with_source(session_id, data, Some("system"))
    }

    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        // 旧 daemon 不认识 "paste"，按普通输入原样写入：文字照样进输入框，只是不包标记。
        self.client
            .write_session_with_source(session_id, text, Some("paste"))
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.client.submit_text_to_session(session_id, text)
    }

    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.client.resize_session(session_id, cols, rows)
    }

    fn release_owned_sessions(&self) -> AppResult<()> {
        let ids = self
            .owned_sessions
            .lock()
            .map_err(|_| AppError::from("session claims lock poisoned"))?
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let mut failure = None;
        for id in ids {
            if let Err(error) = self.release_owned(&id) {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        let result = self.client.kill_session(session_id);
        if result.is_ok() {
            if let Ok(mut owned) = self.owned_sessions.lock() {
                owned.remove(session_id);
            }
        }
        result
    }

    fn adopt_session(&self, session_id: &str) -> AppResult<bool> {
        let granted = self.client.claim_session(session_id, None)?;
        if granted {
            self.remember_owned(session_id);
        }
        Ok(granted)
    }

    fn force_adopt_session(&self, session_id: &str) -> AppResult<bool> {
        let granted = self.client.force_claim_session(session_id)?;
        if granted {
            self.replace_owned(session_id);
        }
        Ok(granted)
    }

    fn release_session(&self, session_id: &str) -> AppResult<()> {
        self.release_owned(session_id)
    }

    fn session_claims(&self) -> AppResult<std::collections::HashMap<String, String>> {
        self.client.list_session_claims()
    }

    fn claims_supported(&self) -> bool {
        self.client.claims_supported()
    }

    fn automatic_write_authority(&self, session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        if !self.client.claims_supported() {
            return Ok(AutomaticWriteAuthority::Unavailable);
        }

        let locally_owned = self
            .owned_sessions
            .lock()
            .ok()
            .is_some_and(|owned| owned.contains_key(session_id));
        if !locally_owned {
            return Ok(AutomaticWriteAuthority::Unavailable);
        }

        let live_session = self
            .client
            .get_session_status(session_id)
            .ok()
            .flatten()
            .is_some_and(|status| !status.status.is_terminal());
        if !live_session {
            return Ok(AutomaticWriteAuthority::Unavailable);
        }

        Ok(AutomaticWriteAuthority::EnforcedLease {
            owner_instance_id: self.client.instance_id().to_string(),
        })
    }

    fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
        self.client.adoption_snapshot()
    }

    fn session_provenance(&self, session_id: &str) -> AppResult<Option<TerminalSessionProvenance>> {
        self.client.get_session_provenance(session_id)
    }

    fn terminal_link_context(&self, session_id: &str) -> AppResult<Option<TerminalLinkContext>> {
        let Some(status) = self.client.get_session_status(session_id)? else {
            return Ok(None);
        };
        if status.status.is_terminal() {
            return Ok(None);
        }
        Ok(self
            .client
            .get_session_provenance(session_id)?
            .map(|provenance| TerminalLinkContext {
                project_path: provenance.project_path,
                runtime_kind: provenance.runtime_kind,
            }))
    }

    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        let result = self.client.kill_session_with_reason(session_id, reason);
        if result.is_ok() {
            if let Ok(mut owned) = self.owned_sessions.lock() {
                owned.remove(session_id);
            }
        }
        result
    }

    fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        self.client.cancel_launch(launch_id)
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        self.client.list_sessions()
    }

    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        self.client.get_session_status(session_id)
    }

    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        self.client.get_session_output(session_id, lines)
    }

    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        self.client.get_session_replay_snapshot(session_id)
    }

    fn store_session_checkpoint(
        &self,
        session_id: &str,
        checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        // 转发 daemon REST（M3b-2）。旧 daemon 无此路由时 client 返回
        // CHECKPOINT_UNSUPPORTED 结构化错误，供前端 capability 探测关断。
        self.client.upload_checkpoint(session_id, &checkpoint)
    }

    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        // 转发 daemon REST（M3b-3）。旧 daemon 缺路由 → CHECKPOINT_UNSUPPORTED，
        // 命令层回落旧 replay snapshot 包装成纯 delta 形状。
        self.client.get_session_recovery_snapshot(session_id)
    }

    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        self.client.find_session_id_by_launch_id(launch_id)
    }

    fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        self.client.apply_hook_status(session_id, status)
    }

    fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        self.client.set_resource_policy(session_id, &policy)
    }

    fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        self.client.clear_job_memory_warning(session_id)
    }

    fn event_stream_url(&self, session_id: &str) -> Option<String> {
        Some(self.client.websocket_url(session_id))
    }
}
