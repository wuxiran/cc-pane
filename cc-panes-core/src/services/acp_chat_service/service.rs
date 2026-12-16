//! Service construction, shared wiring (hosted work, sidecar, notifier) and chat lookup.
use super::*;

impl AcpChatService {
    pub fn new(chats_dir: PathBuf) -> Self {
        Self::with_journal(chats_dir, "runtime-records")
    }

    /// Separate journal owners, shared history and per-conversation locks.
    pub fn new_daemon(chats_dir: PathBuf) -> Self {
        let mut service = Self::with_journal(chats_dir, "runtime-records-daemon");
        service.allow_auth = false;
        service.set_event_log_enabled(true);
        service
    }

    fn with_journal(chats_dir: PathBuf, journal_dir: &str) -> Self {
        let journal = journal::RunJournal::new(chats_dir.join(journal_dir));
        let checkpoints = Arc::new(crate::services::TurnCheckpointService::new(
            chats_dir.parent().unwrap_or(&chats_dir).to_path_buf(),
        ));
        Self {
            allow_auth: true,
            sessions: RwLock::new(HashMap::new()),
            native_sessions: RwLock::new(HashMap::new()),
            lifecycles: std::sync::Mutex::new(HashMap::new()),
            chats_dir,
            turn_notifier: Arc::new(std::sync::RwLock::new(None)),
            sidecar_resource_dir: std::sync::RwLock::new(None),
            journal,
            checkpoints,
            event_tap: EventTap::default(),
            preambles: Arc::new(Preambles::default()),
            hosted_work: std::sync::OnceLock::new(),
        }
    }

    pub fn set_hosted_work(&self, work: crate::services::hosted_work::HostedWork) {
        let _ = self.hosted_work.set(work);
    }

    pub(super) fn admit_work(&self) -> AppResult<Option<crate::services::hosted_work::WorkTicket>> {
        self.hosted_work.get().map(|work| work.admit()).transpose()
    }

    /// 订阅某个 chat 的事件（与 `acp-chat-event` 同载荷，但不经 webview）。
    /// 无界、按 chat 分发：别的会话再吵、这一轮再长也不丢事件。
    pub fn subscribe_chat(&self, chat_id: &str) -> ChatEventStream {
        self.event_tap.subscribe(chat_id)
    }

    pub(in crate::services) fn event_tap(&self) -> EventTap {
        self.event_tap.clone()
    }

    /// 设置（或清除）该 chat 下一条 prompt 的隐藏前言。
    pub fn set_next_prompt_preamble(&self, chat_id: &str, preamble: Option<String>) {
        self.preambles.set(chat_id, preamble);
    }

    pub(super) fn admission(
        &self,
        chat_id: &str,
        announce: Option<PromptAnnouncement>,
        user: UserPrompt,
    ) -> Admission {
        Admission::new(self.preambles.clone(), chat_id, announce, Some(user))
    }

    pub(super) async fn lock_chat_lifecycle(
        &self,
        chat_id: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self
                .lifecycles
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            locks.retain(|_, lock| lock.strong_count() > 0);
            let key = chat_id.trim().to_string();
            if let Some(lock) = locks.get(&key).and_then(std::sync::Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    /// 登记侧车资源目录（setup 阶段一次）。未登记时 ctl 解析退回 exe 同目录候选。
    pub fn set_sidecar_resource_dir(&self, dir: PathBuf) {
        if let Ok(mut guard) = self.sidecar_resource_dir.write() {
            *guard = Some(dir);
        }
    }

    /// 本会话可用的 cc-panes-ctl 路径（含逃生阀判定）：CC_PANES_CTL 注入与
    /// http MCP 降级 stdio 共用；解析失败 None，两者同时静默退场。
    pub(super) fn ctl_env_path(&self) -> Option<String> {
        let dir = self
            .sidecar_resource_dir
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        crate::services::session_ctl_env_value(dir.as_deref(), false)
    }

    /// 注入桌面通知钩子（setup 阶段一次）。Automations 的 headless 会话
    /// （chatId 以 `auto-` 开头）不打扰——结果进运行历史。
    pub fn set_turn_notifier(&self, notifier: AcpTurnNotifier) {
        *self
            .turn_notifier
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(notifier);
    }

    pub async fn snapshot(&self, chat_id: &str) -> Option<AcpChatSnapshot> {
        if let Some(session) = self.native_session(chat_id).await {
            return Some(session.snapshot().await);
        }
        let session = self.sessions.read().await.get(chat_id.trim()).cloned()?;
        Some(session.snapshot().await)
    }

    /// 正在生成回复的对话数（保持唤醒的 ACP 活动源）。
    pub async fn generating_count(&self) -> usize {
        let acp: Vec<_> = self.sessions.read().await.values().cloned().collect();
        let native: Vec<_> = self
            .native_sessions
            .read()
            .await
            .values()
            .cloned()
            .collect();
        let mut count = 0;
        for session in &acp {
            if session.snapshot.read().await.phase == AcpChatPhase::Generating {
                count += 1;
            }
        }
        for session in &native {
            if session.snapshot().await.phase == AcpChatPhase::Generating {
                count += 1;
            }
        }
        count
    }

    pub(super) async fn session(&self, chat_id: &str) -> AppResult<Arc<AcpChatSession>> {
        self.sessions
            .read()
            .await
            .get(chat_id.trim())
            .cloned()
            .ok_or_else(|| {
                AppError::coded_with_params(
                    "ACP_SESSION_NOT_FOUND",
                    "ACP chat session was not found",
                    HashMap::from([("chatId".to_string(), chat_id.to_string())]),
                )
            })
    }
}
