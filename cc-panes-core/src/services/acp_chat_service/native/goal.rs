//! Codex 目标：`thread/goal/*`，以及 Codex 自己开的回合。
//!
//! 目标激活时，上一轮结束约 30ms 后 Codex 就开下一轮，不经过我们的 `turn/start`。
//! 这些回合在 `turn/started` 时接管成正式回合（检查点、运行记录、审批、停止都照常）。
use super::*;
use std::sync::atomic::AtomicU8;

const PAUSE_TIMEOUT: Duration = Duration::from_secs(2);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// 用量变化很频繁，状态事件带整份快照，隔一阵才推一次。
const PROGRESS_INTERVAL: Duration = Duration::from_secs(5);

const RUNNING: u8 = 0;
/// 用户停止了，但 Codex 没确认暂停：之后它自己开的回合一律打断。
const HALTED: u8 = 1;
/// 暂停已确认。可能还有一个更早开出来的回合在路上，下一条用户消息之后就不会再有。
const PAUSED: u8 = 2;

#[derive(Default)]
pub(super) struct GoalControl {
    halt: AtomicU8,
    turns_started: AtomicU64,
    last_push: std::sync::Mutex<Option<std::time::Instant>>,
}

impl GoalControl {
    fn halted(&self) -> bool {
        self.halt.load(Ordering::Acquire) != RUNNING
    }
    pub(super) fn turn_began(&self) {
        self.turns_started.fetch_add(1, Ordering::AcqRel);
    }
    /// 用户又发了一条消息：已确认的暂停不必再拦后面的回合。
    pub(super) fn user_turn(&self) {
        let _ = self
            .halt
            .compare_exchange(PAUSED, RUNNING, Ordering::AcqRel, Ordering::Acquire);
    }
}

impl Session {
    /// 续接前先暂停：Codex 一加载带激活目标的线程就会自己开工，不能不问用户就花额度。
    pub(super) async fn hold_goal_before_resume(&self, thread: &str) {
        self.goal_control.halt.store(HALTED, Ordering::Release);
        let params = json!({"threadId":thread});
        let active = match self.client.request("thread/goal/get", params).await {
            Ok(reply) => reply["goal"]["status"] == "active",
            Err(_) => false,
        };
        if !active || self.pause_goal(thread, "automatic").await.is_ok() {
            self.goal_control.halt.store(PAUSED, Ordering::Release);
        }
    }

    /// 读回目标状态；老版本 Codex 没有这个方法，就不声明支持。
    pub(super) async fn load_goal(&self, thread: &str) {
        let Ok(reply) = self
            .client
            .request("thread/goal/get", json!({"threadId":thread}))
            .await
        else {
            return;
        };
        let mut goal = ChatGoal::parse(&reply["goal"]);
        // 分叉出来的线程可能带着激活的目标。
        if goal.as_ref().is_some_and(ChatGoal::is_active) {
            self.goal_control.halt.store(HALTED, Ordering::Release);
            if let Ok(paused) = self.pause_goal(thread, "automatic").await {
                self.goal_control.halt.store(PAUSED, Ordering::Release);
                goal = paused;
            }
        }
        let mut snapshot = self.snapshot.write().await;
        snapshot.goal = self.shown_goal(goal);
        snapshot.goal_actions = ["set", "clear", "pause", "resume"]
            .map(String::from)
            .to_vec();
    }

    async fn pause_goal(&self, thread: &str, origin: &str) -> AppResult<Option<ChatGoal>> {
        let params = json!({"threadId":thread,"status":"paused","origin":origin});
        let reply = tokio::time::timeout(
            PAUSE_TIMEOUT,
            self.client.request("thread/goal/set", params),
        )
        .await
        .map_err(|_| AppError::from("Codex did not confirm the goal pause"))??;
        Ok(ChatGoal::parse(&reply["goal"]))
    }

    /// 已经拦下的目标不显示成进行中，哪怕 Codex 还没来得及确认。
    fn shown_goal(&self, goal: Option<ChatGoal>) -> Option<ChatGoal> {
        goal.map(|mut goal| {
            if goal.is_active() && self.goal_control.halted() {
                goal.status = "paused".into();
            }
            goal
        })
    }

    pub(super) async fn goal_active(&self) -> bool {
        self.snapshot
            .read()
            .await
            .goal
            .as_ref()
            .is_some_and(ChatGoal::is_active)
    }

    /// 回合之间的空档也算在干活；拿不到锁按忙处理。
    pub(in crate::services::acp_chat_service) fn goal_running_now(&self) -> bool {
        self.snapshot.try_read().map_or(true, |snapshot| {
            !matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed)
                && snapshot.goal.as_ref().is_some_and(ChatGoal::is_active)
        })
    }

    /// 这一轮正常结束后 Codex 会接着开下一轮：中间不逐轮发「已完成」通知。
    pub(super) async fn goal_continues(&self, status: &str) -> bool {
        status == "completed" && self.goal_active().await
    }

    pub(in crate::services::acp_chat_service) async fn goal(
        &self,
        action: GoalAction,
    ) -> AppResult<GoalOutcome> {
        let starts = matches!(action, GoalAction::Set { .. } | GoalAction::Resume);
        let before = self.goal_control.turns_started.load(Ordering::Acquire);
        {
            let _control = self.control.lock().await;
            let phase = self.snapshot.read().await.phase;
            if !matches!(phase, AcpChatPhase::Ready | AcpChatPhase::Generating) {
                return Err(AppError::coded(
                    "ACP_SESSION_NOT_READY",
                    "Codex is not ready",
                ));
            }
            let thread = self.thread_id().await?;
            self.change_goal(&thread, action, phase).await?;
            self.emit_state().await;
            if !starts || phase == AcpChatPhase::Generating {
                return Ok(GoalOutcome::Applied);
            }
        }
        // 等 Codex 开出这一轮，界面拿到结果时已经在生成中。
        let started = tokio::time::timeout(START_TIMEOUT, async {
            while self.goal_control.turns_started.load(Ordering::Acquire) == before {
                if !self.goal_active().await {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            true
        })
        .await
        .unwrap_or(false);
        Ok(if started {
            GoalOutcome::Started
        } else {
            GoalOutcome::Applied
        })
    }

    /// Caller holds `control`.
    async fn change_goal(
        &self,
        thread: &str,
        action: GoalAction,
        phase: AcpChatPhase,
    ) -> AppResult<()> {
        let mut params = json!({"threadId":thread,"origin":"user"});
        match action {
            GoalAction::Clear => {
                self.client.request("thread/goal/clear", params).await?;
                self.snapshot.write().await.goal = None;
                return Ok(());
            }
            GoalAction::Pause => {
                let goal = self.pause_goal(thread, "user").await?;
                self.snapshot.write().await.goal = goal;
                return Ok(());
            }
            GoalAction::Set { objective } => params["objective"] = json!(objective),
            GoalAction::Resume => {}
        }
        params["status"] = json!("active");
        if phase == AcpChatPhase::Ready {
            // Codex 自己开的回合沿用线程设置，先把当前选的模型和权限写进去。
            let mut settings = self.turn_params(thread, Vec::new()).await?;
            if let Some(fields) = settings.as_object_mut() {
                fields.remove("input");
            }
            self.client
                .request("thread/settings/update", settings)
                .await?;
        }
        let halt = self.goal_control.halt.swap(RUNNING, Ordering::AcqRel);
        match self.client.request("thread/goal/set", params).await {
            Ok(reply) => {
                self.snapshot.write().await.goal = ChatGoal::parse(&reply["goal"]);
                Ok(())
            }
            Err(error) => {
                // 明确拒绝 = 没有改动；超时说不准，按停止处理，不让它偷偷开工。
                let refused = error.code() == Some("CODEX_APP_SERVER_RPC_ERROR");
                self.goal_control
                    .halt
                    .store(if refused { halt } else { HALTED }, Ordering::Release);
                Err(error)
            }
        }
    }

    /// 用户停止：目标先暂停再打断回合。Codex 不确认也拦得住后面的回合。
    /// Caller holds `control`.
    pub(super) async fn halt_goal(&self, thread: &str) {
        if !self.goal_active().await {
            return;
        }
        self.goal_control.halt.store(HALTED, Ordering::Release);
        match self.pause_goal(thread, "user").await {
            Ok(_) => self.goal_control.halt.store(PAUSED, Ordering::Release),
            Err(error) => tracing::warn!(%error, "Codex goal pause was not confirmed"),
        }
        if let Some(goal) = self.snapshot.write().await.goal.as_mut() {
            goal.status = "paused".into();
        }
        self.emit_state().await;
    }

    /// Caller holds `control`.
    pub(super) async fn goal_notification(&self, value: &Value) {
        let next = self.shown_goal(ChatGoal::parse(value));
        let shape = |goal: &Option<ChatGoal>| {
            goal.as_ref()
                .map(|goal| (goal.objective.clone(), goal.status.clone()))
        };
        let changed = {
            let mut snapshot = self.snapshot.write().await;
            let changed = shape(&snapshot.goal) != shape(&next);
            snapshot.goal = next;
            changed
        };
        let due = {
            let mut last = self
                .goal_control
                .last_push
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let due = changed || last.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL);
            if due {
                *last = Some(std::time::Instant::now());
            }
            due
        };
        if due {
            self.emit_state().await;
        }
    }

    /// 不是我们发起的 `turn/started`：接管成正式回合。Caller holds `control`.
    pub(super) async fn adopt_turn(&self, params: &Value) {
        let Some(turn) = params.pointer("/turn/id").and_then(Value::as_str) else {
            return;
        };
        // 自己发起的回合，或消息恰好并进了 Codex 刚开的回合（`turn/start` 返回同一个 id）。
        if self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
        {
            return;
        }
        let Ok(thread) = self.thread_id().await else {
            return;
        };
        if self.snapshot.read().await.phase != AcpChatPhase::Ready {
            self.interrupt(&thread, turn).await;
            return;
        }
        let label = match &self.snapshot.read().await.goal {
            Some(goal) => format!("/goal {}", goal.objective),
            None => "(started by Codex)".into(),
        };
        let blocks = [json!({"type":"text","text":label})];
        if let Err(error) = self.begin_run(&thread, &blocks, None).await {
            // 记不下来的回合不放行：打断它并暂停目标。
            self.halt_goal(&thread).await;
            self.interrupt(&thread, turn).await;
            self.emit(
                "turn_ended",
                json!({"stopReason":"error","error":error.to_string()}),
            );
            return;
        }
        let halted = self.goal_control.halted();
        if let Some(active) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
        {
            active.turn_id = Some(turn.into());
            active.by_codex = true;
            active.cancelled = halted;
        }
        self.goal_control.turn_began();
        if halted {
            self.interrupt(&thread, turn).await;
        }
    }

    async fn interrupt(&self, thread: &str, turn: &str) {
        let request = self
            .client
            .request("turn/interrupt", json!({"threadId":thread,"turnId":turn}));
        match tokio::time::timeout(INTERRUPT_TIMEOUT, request).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => tracing::warn!(%error, "Codex did not interrupt its own turn"),
            Err(_) => tracing::warn!("Codex did not confirm the interrupt of its own turn"),
        }
    }

    /// 目标激活时回合之间只空 30ms，用户的下一条消息多半赶不上，直接并进 Codex 刚开的
    /// 那一轮。返回 None = 这一轮不能并，按「回合进行中」拒绝。Caller holds `control`.
    pub(super) async fn join_goal_turn(
        &self,
        blocks: &mut Vec<Value>,
        admission: &mut Admission,
    ) -> AppResult<Option<oneshot::Receiver<AppResult<String>>>> {
        // 技能只在 turn/start 加载；带专用权限的外部消息不能混进别的回合。
        if steer::mentions_skill(blocks) || admission.has_auto_approve_override() {
            return Ok(None);
        }
        let target = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|active| active.by_codex && !active.cancelled)
            .and_then(|active| Some((active.run_id.clone(), active.turn_id.clone()?)));
        let Some((run_id, turn)) = target else {
            return Ok(None);
        };
        admission.apply(blocks);
        let thread = self.thread_id().await?;
        let params =
            json!({"threadId":thread,"expectedTurnId":turn,"input":protocol::input(blocks)?});
        match self.client.request("turn/steer", params).await {
            Ok(_) => {}
            // 明确拒绝 = 没收下。
            Err(error) if error.code() == Some("CODEX_APP_SERVER_RPC_ERROR") => return Ok(None),
            Err(error) => return Err(error),
        }
        self.journal
            .event(&run_id, "user_prompt", &json!({"prompt":blocks}));
        let (done, receiver) = oneshot::channel();
        if let Some(active) = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_mut()
        {
            active.done.push(done);
        }
        for announce in admission.take_events() {
            self.emit_live(&announce.kind, announce.payload);
        }
        Ok(Some(receiver))
    }
}
