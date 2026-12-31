//! 拦住 Codex 自己开的回合。
//!
//! 事件处理会等检查点，等的时候 Codex 可能已经开了下一轮。所以「现在跑的是哪一轮、动没动文件」
//! 由收事件的一侧记下（[`Session::observe_turn`]），停止不必等处理跟上。
use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU8};

const PAUSE_TIMEOUT: Duration = Duration::from_secs(2);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
const PAUSE_ATTEMPTS: usize = 3;
const PAUSE_RETRY_DELAY: Duration = Duration::from_millis(500);

/// 目标的下一轮在上一轮收尾时就开始了，快照里可能混进它的改动。
pub(super) const OVERLAP_REASON: &str = "Codex had already started changing files for the next goal turn while this checkpoint was taken; restore is unavailable";

pub(super) const RUNNING: u8 = 0;
/// 用户停止了，但 Codex 没确认暂停：之后它自己开的回合一律打断。
pub(super) const HALTED: u8 = 1;
/// 暂停已确认。可能还有一个更早开出来的回合在路上，下一条用户消息之后就不会再有。
pub(super) const PAUSED: u8 = 2;

#[derive(Default)]
pub(super) struct GoalControl {
    pub(super) halt: AtomicU8,
    pub(super) turns_started: AtomicU64,
    pub(super) last_push: std::sync::Mutex<Option<std::time::Instant>>,
    seen: std::sync::Mutex<Seen>,
    discards: AtomicU64,
    retrying: AtomicBool,
}

/// 收事件的一侧看到的情况，可能比正在处理的事件新。
#[derive(Default)]
struct Seen {
    running: Option<SeenTurn>,
    /// 最近一个已确认打断的回合；它可能已经结束，但事件还没处理到。
    last_interrupted: Option<String>,
    /// 动用过工具（可能写了文件）的回合。
    tool_turns: HashSet<String>,
}

struct SeenTurn {
    id: String,
    interrupted: bool,
    discarded: bool,
}

impl GoalControl {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub(super) fn halted(&self) -> bool {
        self.halt.load(Ordering::Acquire) != RUNNING
    }
    pub(super) fn turn_began(&self) {
        self.turns_started.fetch_add(1, Ordering::AcqRel);
    }
    /// 用户又发了一条消息：已确认的暂停不必再拦后面的回合。
    pub(super) fn user_turn(&self) {
        self.replace_halt(PAUSED, RUNNING);
    }
    fn replace_halt(&self, from: u8, to: u8) {
        let _ = self
            .halt
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire);
    }
    /// 被拦下的那一轮还没结束。
    pub(super) fn discarding(&self) -> bool {
        self.seen().running.as_ref().is_some_and(|t| t.discarded)
    }
    pub(super) fn interrupted(&self, turn: &str) -> bool {
        self.seen().last_interrupted.as_deref() == Some(turn)
    }
    pub(super) fn forget_tools(&self) {
        self.seen().tool_turns.clear();
    }
    pub(super) fn forget_tools_of(&self, turn: &str) {
        self.seen().tool_turns.remove(turn);
    }
}

/// 只输出文字的条目；其余一律当作可能写文件。
fn may_write(item: &Value) -> bool {
    !matches!(
        item["type"].as_str(),
        Some("userMessage" | "agentMessage" | "reasoning" | "plan" | "webSearch")
    )
}

impl Session {
    /// 在排队之前调用，所以不能等 `control`。
    pub(super) async fn observe_turn(self: &Arc<Self>, method: &str, params: &Value) {
        if !matches!(method, "turn/started" | "turn/completed" | "item/started") {
            return;
        }
        let Ok(thread) = self.thread_id().await else {
            return;
        };
        if params["threadId"].as_str() != Some(thread.as_str()) {
            return;
        }
        let turn = params["turnId"]
            .as_str()
            .or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
        let Some(turn) = turn else {
            return;
        };
        match method {
            "turn/started" => {
                self.goal_control.seen().running = Some(SeenTurn {
                    id: turn.into(),
                    interrupted: false,
                    discarded: false,
                });
                if self.goal_control.halted() && !self.is_user_turn(turn) {
                    self.discard_turn(&thread, turn);
                }
            }
            "turn/completed" => {
                let mut seen = self.goal_control.seen();
                if seen.running.as_ref().is_some_and(|t| t.id == turn) {
                    seen.running = None;
                }
            }
            _ if may_write(&params["item"]) => {
                self.goal_control.seen().tool_turns.insert(turn.into());
            }
            _ => {}
        }
    }

    /// 我们用 `turn/start` 发起的回合；id 还没拿到时也算。
    fn is_user_turn(&self, turn: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|active| {
                !active.by_codex && active.turn_id.as_deref().is_none_or(|id| id == turn)
            })
    }

    /// 停止之后 Codex 又开的回合：打断它，再催一次暂停。
    pub(super) fn discard_turn(self: &Arc<Self>, thread: &str, turn: &str) {
        {
            let mut seen = self.goal_control.seen();
            // 不在跑了，或者已经在处理。
            let Some(running) = seen.running.as_mut().filter(|t| t.id == turn) else {
                return;
            };
            if std::mem::replace(&mut running.discarded, true) {
                return;
            }
        }
        self.goal_control.discards.fetch_add(1, Ordering::AcqRel);
        let (session, thread, turn) = (self.clone(), thread.to_string(), turn.to_string());
        tokio::spawn(async move {
            for attempt in 0..PAUSE_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(PAUSE_RETRY_DELAY).await;
                }
                if session.interrupt_once(&thread, &turn).await {
                    break;
                }
            }
            session.retry_pause(&thread).await;
        });
    }

    /// 有上限：催了几次仍不确认、还在不停开回合，就结束会话，不让它继续花额度。
    async fn retry_pause(&self, thread: &str) {
        let control = &self.goal_control;
        if control.retrying.swap(true, Ordering::AcqRel) {
            return;
        }
        let before = control.discards.load(Ordering::Acquire);
        let mut confirmed = false;
        for attempt in 0..PAUSE_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(PAUSE_RETRY_DELAY).await;
            }
            let _control = self.control.lock().await;
            // 用户可能已经继续了目标，或者会话已经结束。
            let ended = matches!(
                self.snapshot.read().await.phase,
                AcpChatPhase::Exited | AcpChatPhase::Failed
            );
            if ended || control.halt.load(Ordering::Acquire) != HALTED {
                confirmed = true;
                break;
            }
            if self.pause_goal(thread, "user").await.is_ok() {
                control.replace_halt(HALTED, PAUSED);
                confirmed = true;
                break;
            }
        }
        control.retrying.store(false, Ordering::Release);
        if !confirmed && control.discards.load(Ordering::Acquire) > before {
            tracing::warn!("Codex kept starting goal turns after stop; closing the session");
            let reason = "Codex kept starting goal turns after you stopped it, so this session was closed. Reopen the chat to continue; the goal will stay paused.";
            if let Err(error) = self.stop(Some(reason.into())).await {
                tracing::warn!(%error, "Codex did not shut down cleanly");
            }
        }
    }

    pub(super) async fn pause_goal(
        &self,
        thread: &str,
        origin: &str,
    ) -> AppResult<Option<ChatGoal>> {
        let params = json!({"threadId":thread,"status":"paused","origin":origin});
        let reply = tokio::time::timeout(
            PAUSE_TIMEOUT,
            self.client.request("thread/goal/set", params),
        )
        .await
        .map_err(|_| AppError::from("Codex did not confirm the goal pause"))??;
        Ok(ChatGoal::parse(&reply["goal"]))
    }

    /// 停止的前半段，不等 `control`（它可能正握在检查点手里）：先拦住后面的回合，再打断
    /// 正在跑的这一轮。返回是否拦了目标。
    pub(super) async fn stop_goal_turn_now(&self, thread: &str) -> bool {
        if !self.goal_active().await {
            return false;
        }
        self.goal_control.halt.store(HALTED, Ordering::Release);
        let running = self
            .goal_control
            .seen()
            .running
            .as_ref()
            .map(|turn| turn.id.clone());
        let Some(turn) = running else {
            return true;
        };
        let adopted = {
            let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
            match active.as_mut() {
                Some(active) if active.turn_id.as_deref() == Some(turn.as_str()) => {
                    active.cancelled = true;
                    true
                }
                _ => false,
            }
        };
        if adopted {
            self.cancel_requests().await;
        }
        self.interrupt_once(thread, &turn).await;
        true
    }

    /// 用户停止：目标先暂停再打断回合。Codex 不确认也拦得住后面的回合。`held` = 已经先拦下了，
    /// 这时界面上的目标可能已显示成暂停，仍要告诉 Codex。Caller holds `control`.
    pub(super) async fn halt_goal(&self, thread: &str, held: bool) {
        let pausable = {
            let snapshot = self.snapshot.read().await;
            let goal = snapshot.goal.as_ref();
            goal.is_some_and(|goal| goal.is_active() || (held && goal.status == "paused"))
        };
        if !pausable {
            if held {
                // 先拦下之后目标自己结束了：没有要暂停的。
                self.goal_control.replace_halt(HALTED, PAUSED);
            }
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

    /// 每个回合只打断一次；没送到的可以再来。返回 false = 没送到。
    pub(super) async fn interrupt_once(&self, thread: &str, turn: &str) -> bool {
        {
            let mut seen = self.goal_control.seen();
            let Some(running) = seen.running.as_mut().filter(|t| t.id == turn) else {
                return true;
            };
            if std::mem::replace(&mut running.interrupted, true) {
                return true;
            }
        }
        let request = self
            .client
            .request("turn/interrupt", json!({"threadId":thread,"turnId":turn}));
        match tokio::time::timeout(INTERRUPT_TIMEOUT, request).await {
            Ok(Ok(_)) => {
                self.goal_control.seen().last_interrupted = Some(turn.into());
                return true;
            }
            Ok(Err(error)) => tracing::warn!(%error, "Codex did not interrupt its own turn"),
            Err(_) => tracing::warn!("Codex did not confirm the interrupt of its own turn"),
        }
        if let Some(running) = self.goal_control.seen().running.as_mut() {
            if running.id == turn {
                running.interrupted = false;
            }
        }
        false
    }

    /// 被拦下的回合一般很快就停；等它一会儿，免得用户紧接着发的消息被拒。
    pub(super) async fn discarded_turn_over(&self) {
        let _ = tokio::time::timeout(INTERRUPT_TIMEOUT, async {
            while self.goal_control.discarding() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
    }

    /// 刚拍完「开始前」快照时，这一轮有没有已经动用工具。
    pub(super) async fn turn_wrote(&self, turn: &str) -> bool {
        !self.events_caught_up().await || self.goal_control.seen().tool_turns.contains(turn)
    }

    /// 刚拍完「结束后」快照时，Codex 接着开的回合有没有已经动用工具。
    pub(super) async fn next_turn_wrote(&self, finished: Option<&str>) -> bool {
        if !self.goal_active().await {
            return false;
        }
        !self.events_caught_up().await
            || self
                .goal_control
                .seen()
                .tool_turns
                .iter()
                .any(|turn| Some(turn.as_str()) != finished)
    }

    /// 回复和事件走同一条管道、先后不乱：拿到任何回复（报错也算），之前的事件就都到了。
    async fn events_caught_up(&self) -> bool {
        let request = self.client.request(
            "thread/goal/get",
            json!({"threadId":self.thread_id().await.unwrap_or_default()}),
        );
        let answered = match tokio::time::timeout(Duration::from_secs(3), request).await {
            Ok(Ok(_)) => true,
            Ok(Err(error)) => error.code() == Some("CODEX_APP_SERVER_RPC_ERROR"),
            Err(_) => false,
        };
        // 事件还要从传输层转到收事件的任务。
        tokio::time::sleep(Duration::from_millis(20)).await;
        answered
    }
}
