use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use cc_panes_core::constants::events as EV;
use cc_panes_core::events::EventEmitter;
use cc_panes_core::services::should_retain_incoming;
use parking_lot::RwLock;
use serde_json::Value;
use tokio::sync::mpsc;
use tracing::debug;

use crate::session_output_store::SessionOutputStore;

/// 身份事件留存上限。一条会话最多一条，超出按插入顺序淘汰最旧的。
const MAX_RETAINED_IDENTITY_EVENTS: usize = 1024;

/// 会话镜像通道容量：256 条 × ≤16KB 合批 ≈ 单个慢客户端最多积压 ~4MB。
/// 此前是无界通道——WS 发送端卡住时 daemon 内存无界增长（docs/71 §3 风险点 2）。
const SESSION_CHANNEL_CAPACITY: usize = 256;
/// control 通道容量。身份事件另有 `identity_events` 留存 + 桌面补拉兜底，
/// 溢出丢弃只损失一次实时性，不损失数据。
const CONTROL_CHANNEL_CAPACITY: usize = 1024;

/// desync 契约：输出队列溢出后**绝不掐 VT 流中段**（前端会花屏），而是整段跳过
/// 并在队列排空后插入本标记；客户端收到后应丢弃现有画面、用
/// `GET /api/sessions/{id}/snapshot` 重放。旧客户端不认识该类型会静默忽略，
/// 行为退化为溢出前的现状（可能花屏），但 daemon 侧内存已有界。
const DESYNC_MESSAGE: &str = r#"{"type":"desync"}"#;

/// 单个会话镜像订阅者：有界发送端 + desync 状态 + 隐藏闸门。
/// 这些标志只在持有 subscribers 写锁时读写，无需原子类型。
struct SessionSubscriber {
    tx: mpsc::Sender<String>,
    desynced: bool,
    /// 订阅方的连接标识。**hidden 必须按连接记账而不是按会话**：daemon 是
    /// 多客户端共享的（桌面 + web + 手机），桌面把标签切后台不得掐断手机端
    /// 正在看的同一个会话。
    connection_id: Option<String>,
    /// 该连接已声明本会话不可见——跳过投递（delta 照常在 ReplayBuffer 累积），
    /// unhide 时发 desync 让它走快照重建。
    hidden: bool,
    /// hidden 期间是否真的丢过数据。只由 unhide 消费（重复标记 hidden 不清除），
    /// 否则「隐藏→再隐藏」会把待补的 desync 抹掉。
    dropped_while_hidden: bool,
}

/// 按 session 去重 + 保序的身份事件留存。
#[derive(Default)]
struct IdentityEventStore {
    by_session: HashMap<String, Value>,
    order: VecDeque<String>,
}

#[derive(Clone, Default)]
pub struct WsEmitter {
    subscribers: Arc<RwLock<HashMap<String, Vec<SessionSubscriber>>>>,
    control_subscribers: Arc<RwLock<Vec<mpsc::Sender<String>>>>,
    output_store: Arc<RwLock<Option<Arc<SessionOutputStore>>>>,
    /// 已捕获的 resume id 身份事件，按 session 保留供桌面侧补拉。
    ///
    /// control 是**无重放的广播**：没有订阅者时消息直接丢。而 claude 发号紧跟
    /// PTY spawn，桌面侧 control link 却是异步建连、后端监听器更晚注册——app
    /// 刚启动那一两秒内建的会话（恢复流程恰好在这时批量建会话）身份事件必丢，
    /// 且丢了没有第二次机会。留存 + 桌面侧连上后补拉一次，把这个窗口堵死。
    identity_events: Arc<RwLock<IdentityEventStore>>,
    exit_control: Arc<RwLock<std::sync::Weak<crate::orchestrator_control::OrchestratorControl>>>,
}

impl WsEmitter {
    pub fn set_exit_control(
        &self,
        control: &Arc<crate::orchestrator_control::OrchestratorControl>,
    ) {
        *self.exit_control.write() = Arc::downgrade(control);
    }

    fn record_exit(&self, session_id: &str, code: i32, natural: bool) {
        if let Some(control) = self.exit_control.read().upgrade() {
            if natural && control.host_link().detail().host {
                control
                    .notices
                    .offline_exit(control.providers(), session_id);
                if control.host_link().desktop_absent() {
                    let _ = control.pty_notices.send((
                        session_id.to_owned(),
                        cc_panes_core::services::terminal_service::SessionStatus::Exited,
                    ));
                }
            }
            control.terminal_exit(session_id, code);
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// 会话退出时把回滚缓冲落盘的去处。构造顺序决定它只能后置注入：
    /// store 需要 `TerminalService`，而 `TerminalService` 需要本 emitter。
    pub fn set_output_store(&self, store: Arc<SessionOutputStore>) {
        *self.output_store.write() = Some(store);
    }

    /// 无身份订阅（hidden 闸门对其不生效）。生产路径已全部改走
    /// `subscribe_with_connection`；保留本入口供测试与匿名旧客户端语义。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn subscribe(&self, session_id: &str) -> mpsc::Receiver<String> {
        self.subscribe_with_connection(session_id, None)
    }

    /// 带连接标识的订阅。hidden 闸门按连接生效，所以需要可寻址身份——
    /// `handle_ws` 传入 per-session WS 握手里的 instanceId，它与 control 连接
    /// 的 instanceId 同源，`set_hidden_sessions` 靠这个同源性定位到本连接的
    /// 全部会话订阅。
    pub fn subscribe_with_connection(
        &self,
        session_id: &str,
        connection_id: Option<String>,
    ) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(SESSION_CHANNEL_CAPACITY);
        self.subscribers
            .write()
            .entry(session_id.to_string())
            .or_default()
            .push(SessionSubscriber {
                tx,
                desynced: false,
                connection_id,
                hidden: false,
                dropped_while_hidden: false,
            });
        debug!(session_id, "daemon ws subscriber registered");
        rx
    }

    /// 某个连接声明「这些会话我看不见了」。
    ///
    /// 只影响该连接自己的投递：别的客户端（手机 / web）照常收流。
    pub fn set_hidden_sessions(&self, connection_id: &str, hidden_sessions: &[String]) {
        let hidden: std::collections::HashSet<&str> =
            hidden_sessions.iter().map(|s| s.as_str()).collect();
        let mut subscribers = self.subscribers.write();
        for (session_id, list) in subscribers.iter_mut() {
            let should_hide = hidden.contains(session_id.as_str());
            for sub in list.iter_mut() {
                if sub.connection_id.as_deref() != Some(connection_id) {
                    continue;
                }
                if should_hide {
                    sub.hidden = true;
                } else if sub.hidden {
                    // unhide：期间真丢过数据才需要让它重建画面。
                    //
                    // Codex 审查 P1：不能直接 try_send——队列满时 desync 丢失
                    // 而标记已清，客户端永远不知道自己缺了数据。改置 desynced
                    // 标志复用 deliver 的排空机制：下一条消息投递前会先补插
                    // desync，插不进就继续整段跳过，直到排空。
                    sub.hidden = false;
                    if sub.dropped_while_hidden {
                        sub.dropped_while_hidden = false;
                        match sub.tx.try_send(DESYNC_MESSAGE.to_string()) {
                            Ok(()) => {}
                            Err(_) => sub.desynced = true,
                        }
                    }
                }
            }
        }
    }

    /// 让某会话的所有订阅连接走一次快照重建（emit 源的 desync：Stage 4 ack
    /// 静默看门狗、合批通道溢出）。
    ///
    /// 复用 desynced 闩锁语义：立即插得进就插（并顺手清掉旧闩），插不进就闩住，
    /// `deliver` 排空后补插——desync 契约上是 MustDeliver，绝不能因队列满而丢。
    /// 隐藏连接不插实时消息（它本来就不收流），置 `dropped_while_hidden` 走
    /// unhide 的既有补发路径。
    fn signal_desync(&self, session_id: &str) {
        let mut subscribers = self.subscribers.write();
        let Some(list) = subscribers.get_mut(session_id) else {
            return;
        };
        for sub in list.iter_mut() {
            if sub.hidden {
                sub.dropped_while_hidden = true;
                continue;
            }
            match sub.tx.try_send(DESYNC_MESSAGE.to_string()) {
                Ok(()) => sub.desynced = false,
                Err(_) => sub.desynced = true,
            }
        }
    }

    /// 连接断开：清掉它的全部 hidden 标记。
    ///
    /// 不清的话，重连后的新订阅会被上一条连接留下的标记压住——表现为
    /// 「重连后永久收不到输出」，且没有任何报错。
    pub fn clear_connection_hidden(&self, connection_id: &str) {
        let mut subscribers = self.subscribers.write();
        for list in subscribers.values_mut() {
            for sub in list.iter_mut() {
                if sub.connection_id.as_deref() == Some(connection_id) {
                    sub.hidden = false;
                    sub.dropped_while_hidden = false;
                }
            }
        }
    }

    /// outbox ack（docs/86 3.1）：桌面端确认已消费的身份事件，从留存中移除。
    ///
    /// 只删「留存的 resumeSessionId 与 ack 一致」的条目——ack 在途时该会话若
    /// 产生了更新的绑定（换 id），新事件必须存活等待下一轮 ack。app 重启后的
    /// 全量重放风暴（缺口 G）由此消解；ack 丢失不致留存膨胀：重连补拉的
    /// 「已应用」路径会补 ack。
    pub fn ack_identity_events(&self, keys: &[(String, String)]) {
        let mut store = self.identity_events.write();
        for (session_id, resume_id) in keys {
            let matches = store
                .by_session
                .get(session_id)
                .and_then(|payload| payload.get("resumeSessionId"))
                .and_then(Value::as_str)
                == Some(resume_id.as_str());
            if matches {
                store.by_session.remove(session_id);
                store.order.retain(|entry| entry != session_id);
            }
        }
    }

    /// 已留存的身份事件全集，供 `GET /api/sessions/identity` 返回。
    pub fn identity_snapshot(&self) -> Vec<Value> {
        let store = self.identity_events.read();
        store
            .order
            .iter()
            .filter_map(|session_id| store.by_session.get(session_id).cloned())
            .collect()
    }

    /// 这个会话启动时发给 CLI 的对话 id（来源 `issued`）；没有发号则 None。
    pub fn issued_resume_id(&self, session_id: &str) -> Option<String> {
        let store = self.identity_events.read();
        let payload = store.by_session.get(session_id)?;
        if payload.get("source").and_then(Value::as_str) != Some("issued") {
            return None;
        }
        payload
            .get("resumeSessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// 留存一条身份事件。
    ///
    /// **不能无条件 last-write**：绑定层按来源优先级取舍
    /// （manual 高于 issued/osc-title，后者又高于 rollout-scan/backfill），
    /// 而 codex 的 rollout 兜底扫描与 OSC 标题捕获本就会竞态。若 fallback 最后
    /// 写入留存，断连重连的桌面重放到的就是那个被降级的值。
    fn retain_identity_event(&self, session_id: &str, payload: &Value) {
        let incoming_source = payload.get("source").and_then(Value::as_str).unwrap_or("");
        let incoming_resume_id = payload
            .get("resumeSessionId")
            .and_then(Value::as_str)
            .unwrap_or("");

        let mut store = self.identity_events.write();
        if let Some(existing) = store.by_session.get(session_id) {
            let existing_source = existing.get("source").and_then(Value::as_str);
            let existing_resume_id = existing.get("resumeSessionId").and_then(Value::as_str);
            if !should_retain_incoming(
                existing_source,
                existing_resume_id,
                incoming_source,
                incoming_resume_id,
            ) {
                return;
            }
        }

        if store
            .by_session
            .insert(session_id.to_string(), payload.clone())
            .is_none()
        {
            store.order.push_back(session_id.to_string());
        }
        while store.order.len() > MAX_RETAINED_IDENTITY_EVENTS {
            if let Some(evicted) = store.order.pop_front() {
                store.by_session.remove(&evicted);
            }
        }
    }

    pub fn subscribe_control(&self) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(CONTROL_CHANNEL_CAPACITY);
        self.control_subscribers.write().push(tx);
        debug!("daemon control subscriber registered");
        rx
    }

    /// 是否仍有活跃（未断开）的 WS 订阅者——会话孤儿判定的信号之一。
    pub fn has_active_subscriber(&self, session_id: &str) -> bool {
        let subscribers = self.subscribers.read();
        subscribers
            .get(session_id)
            .is_some_and(|senders| senders.iter().any(|sub| !sub.tx.is_closed()))
    }

    pub fn cleanup_session(&self, session_id: &str) {
        let mut subscribers = self.subscribers.write();
        if let Some(senders) = subscribers.get_mut(session_id) {
            senders.retain(|sub| !sub.tx.is_closed());
            if senders.is_empty() {
                subscribers.remove(session_id);
            }
        }
    }

    /// 向单个订阅者投递一条会话消息，执行 desync 契约。
    ///
    /// 返回是否成功入队。`drop_on_full` 为真（普通输出）时队列满 → 丢弃本条并
    /// 置 desynced；为假（exit/killed 这类终止性消息）时队列满不置 desynced，
    /// 由调用方走 control 兜底。
    fn deliver(sub: &mut SessionSubscriber, msg: &str, drop_on_full: bool) -> bool {
        // 隐藏零投递闸门（docs/78 §4）：该连接看不见这个会话时，源头就不推。
        //
        // **只掐可丢的输出**（drop_on_full=true 即 terminal-output）。exit /
        // killed 这类必达事件即使在隐藏期也要送达——它们决定标签的生死，
        // 丢了会让前端永远显示一个已经死掉的「运行中」会话。
        if sub.hidden && drop_on_full {
            sub.dropped_while_hidden = true;
            return false;
        }
        if sub.desynced {
            // 排空到有空位时先插入 desync 标记，客户端据此走 snapshot 重放；
            // 标记进不去说明队列还满着，继续整段跳过。
            match sub.tx.try_send(DESYNC_MESSAGE.to_string()) {
                Ok(()) => sub.desynced = false,
                Err(_) => return false,
            }
        }
        match sub.tx.try_send(msg.to_string()) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                if drop_on_full {
                    sub.desynced = true;
                }
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    /// 返回是否至少成功投递给一个订阅者。
    /// `drop_on_full`：普通输出为真（满 → 丢本条 + 置 desynced）；
    /// exit/killed 为假（满不置 desynced，调用方走 control 兜底保可见）。
    fn publish_with(&self, session_id: &str, msg: String, drop_on_full: bool) -> bool {
        let mut subscribers = self.subscribers.write();
        let Some(senders) = subscribers.get_mut(session_id) else {
            return false;
        };
        senders.retain(|sub| !sub.tx.is_closed());
        let mut any = false;
        for sub in senders.iter_mut() {
            if Self::deliver(sub, &msg, drop_on_full) {
                any = true;
            }
        }
        if senders.is_empty() {
            subscribers.remove(session_id);
        }
        any
    }

    fn publish(&self, session_id: &str, msg: String) -> bool {
        self.publish_with(session_id, msg, true)
    }

    /// 终止性事件（exit/killed）后摘除该会话的全部订阅发送端。
    ///
    /// tokio mpsc 的接收端会先排空已入队的积压再得到通道关闭 → 转发循环退出 →
    /// WS 关闭 → 桥的 close 兜底合成退出。这保证**即使终止消息因队列满被丢**，
    /// 客户端也必然感知会话终止（真实退出码另经 control 送达）。
    fn drop_session_subscribers(&self, session_id: &str) {
        self.subscribers.write().remove(session_id);
    }

    /// 会话副作用通知（waiting-input 推断 / 自然退出 / 清理）转发到桌面。
    ///
    /// daemon 原先挂 `NoopNotifier`，于是 PTY 推断的 waiting-input、退出系统通知、
    /// last_prompt 回填与 CCChan 提醒在 daemon 模式下**全部不执行**——hook 能覆盖
    /// 一部分 CLI，无 hook 的纯 PTY 推断路径则完全没有。这类事件低频，走 control。
    pub(crate) fn publish_notifier_event(
        &self,
        event: &str,
        session_id: &str,
        exit_code: Option<i32>,
    ) {
        if event == "waitingInput" {
            if let Some(control) = self.exit_control.read().upgrade() {
                if control.host_link().detail().host {
                    control
                        .notices
                        .offline_waiting(control.providers(), session_id);
                    if control.host_link().desktop_absent() {
                        let _ = control.pty_notices.send((
                            session_id.to_owned(),
                            cc_panes_core::services::terminal_service::SessionStatus::WaitingInput,
                        ));
                    }
                }
            }
        }
        self.publish_control(
            serde_json::json!({
                "type": "notifier",
                "event": event,
                "sessionId": session_id,
                "exitCode": exit_code,
            })
            .to_string(),
        );
    }

    /// 补拍请求（M3b-2，契约表 `terminal-checkpoint-request`）：独立入口
    /// （DedicatedApi，不经 emit，形态同 publish_notifier_event）。低频小载荷、
    /// 可丢可重发（周期扫描会再发），正是 control 的设计用途。
    pub(crate) fn publish_checkpoint_request(&self, session_id: &str) {
        self.publish_control(
            serde_json::json!({
                "type": "checkpointRequest",
                "sessionId": session_id,
            })
            .to_string(),
        );
    }

    /// 宿主侧编排事件（docs/123 §4.4，`orchestratorEvent`）。独立入口：`emit` 会吞掉
    /// 不带 sessionId 的事件，`workflow-changed` 之类全都过不去。
    ///
    /// 走广播、可丢——每类事件都有「重连后拉 `/api/orchestrator/snapshot`」兜底。
    /// 旧桌面不认识这个 type，按 `DaemonControlMessage::Unknown` 静默忽略。
    pub(crate) fn publish_orchestrator_event(&self, event: &str, payload: Value) {
        self.publish_control(
            cc_panes_api::control::ControlDownlink::OrchestratorEvent(
                cc_panes_api::control::OrchestratorEvent {
                    event: event.to_string(),
                    payload,
                },
            )
            .to_json(),
        );
    }

    fn persist_session_output(&self, session_id: &str) {
        let store = self.output_store.read().clone();
        if let Some(store) = store {
            store.schedule_session_persist(session_id);
        }
    }

    fn publish_control(&self, msg: String) {
        self.control_subscribers.write().retain(|sender| {
            match sender.try_send(msg.clone()) {
                Ok(()) => true,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    // control 事件各有留存/补拉/去重兜底，溢出丢弃只损失实时性。
                    debug!("daemon control channel full, dropping message");
                    true
                }
                Err(mpsc::error::TrySendError::Closed(_)) => false,
            }
        });
    }
}

impl EventEmitter for WsEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        // 启动告警必须在 sessionId 守卫之前处理：profileMismatch 是"会话还没建成
        // 就已回落"的诊断，载荷里没有 sessionId，走守卫会被整条吞掉——用户选的
        // launch profile（含 YOLO）静默不生效，且没有任何提示。
        if event == EV::TERMINAL_LAUNCH_WARNING {
            self.publish_control(
                serde_json::json!({
                    "type": "launchWarning",
                    "payload": &payload,
                })
                .to_string(),
            );
            return Ok(());
        }

        let Some(session_id) = payload.get("sessionId").and_then(|value| value.as_str()) else {
            return Ok(());
        };

        match event {
            "terminal-output" => {
                let data = payload
                    .get("data")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                let mut message = serde_json::json!({
                    "type": "output",
                    "data": data,
                });
                // endSeq 透传（M3b-2）：seq 由 TerminalService 的 ReplayBuffer 记账，
                // 缺失（轮询降级等不产 seq 的路径）时不发字段，旧客户端自然忽略。
                if let Some(end_seq) = payload.get("endSeq").and_then(Value::as_u64) {
                    message["endSeq"] = end_seq.into();
                }
                // PTY 网格随 resize 后第一批输出下发（镜像客户端换网格用），旧客户端忽略。
                if let Some(geometry) = payload.get("geometry").filter(|v| v.is_object()) {
                    message["geometry"] = geometry.clone();
                }
                let delivered = self.publish(session_id, message.to_string());
                if !delivered {
                    // B-5 记账契约（terminal_service.rs 合批线程注释）：emit 返回
                    // Err = 字节没到前端，不计 in-flight。此前这里无条件 Ok——
                    // 隐藏闸门丢弃、无订阅者、队列满整段跳过的字节照样被记成
                    // 在途债，而这些字节的 ACK 永远不会来，生产者暂停闸门据此
                    // 把 reader 限速成每个 failsafe 周期放一轮（后台标签里的
                    // agent 被 PTY 内核缓冲写阻塞）。丢弃本身各有既定补救
                    // （unhide 补发 desync / desynced 闩锁 → 快照重建），唯独
                    // 记账必须诚实：没发出去就不能算 sent。
                    anyhow::bail!(
                        "terminal-output dropped before any subscriber (hidden/none/full)"
                    );
                }
            }
            "terminal-exit" => {
                let exit_code = payload
                    .get("exitCode")
                    .and_then(|value| value.as_i64())
                    .unwrap_or(-1);
                self.record_exit(session_id, exit_code as i32, true);
                let delivered = self.publish_with(
                    session_id,
                    serde_json::json!({
                        "type": "exit",
                        "exitCode": exit_code,
                    })
                    .to_string(),
                    // 终止性消息：队列满也不置 desynced，走 control 兜底。
                    false,
                );
                if !delivered {
                    // 镜像流投不进（慢客户端满载/无订阅者）时经 control 的 notifier
                    // 通道送达真实退出码；镜像 WS 关闭本身还会触发桥的合成退出兜底。
                    self.publish_notifier_event(
                        "sessionExited",
                        session_id,
                        Some(exit_code as i32),
                    );
                }
                // terminal-exit follows reader/batcher completion: persist the final output.
                self.persist_session_output(session_id);
                self.drop_session_subscribers(session_id);
            }
            "session-killed" => {
                self.record_exit(session_id, -1, false);
                // kill 事件必须到达前端：user/mcp 关标签，orphan-reclaim/daemon-reaper
                // 保留标签显示退出。丢弃会导致 daemon 模式下 kill 对前端不可见。
                let reason = payload
                    .get("reason")
                    .and_then(|value| value.as_str())
                    .unwrap_or("unknown");
                let delivered = self.publish_with(
                    session_id,
                    serde_json::json!({
                        "type": "killed",
                        "reason": reason,
                    })
                    .to_string(),
                    // 终止性消息：队列满也不置 desynced，走下方 control 兜底。
                    false,
                );
                if !delivered {
                    self.publish_control(
                        serde_json::json!({
                            "type": "sessionKilled",
                            "sessionId": session_id,
                            "reason": reason,
                        })
                        .to_string(),
                    );
                }
                self.drop_session_subscribers(session_id);
            }
            EV::TERMINAL_DESYNC => {
                // reader 线程有两处经 emit 发 desync：Stage 4 ack 静默看门狗
                // （terminal_service.rs park_if_paused == Stalled 分支）与合批
                // 通道满整段丢弃（同文件 try_send Full 分支）。0.12.7 落地时
                // 没有本分支，两处都掉进 `_ => {}` 静默丢失——docs/45 形态的
                // 边界断裂；契约表当时把本事件标成 EmitterGenerated，穷举守卫
                // 因此跳过了它（现已改 Emit，守卫从此接管）。
                self.signal_desync(session_id);
            }
            EV::TERMINAL_RESUME_ID_DETECTED => {
                self.retain_identity_event(session_id, &payload);
                // daemon 模式下 PTY 活在本进程，claude 发号与 codex OSC 捕获都在这里
                // emit。桌面侧的 bind_resume_id 监听的是同名 Tauri 事件，收不到就
                // 意味着 launch_history.resume_session_id 永远为 null、恢复时无从
                // resume。会话订阅通道只服务单会话镜像，这类低频身份事件走 control。
                self.publish_control(
                    serde_json::json!({
                        "type": "resumeIdDetected",
                        "payload": &payload,
                    })
                    .to_string(),
                );
            }
            _ => {}
        }

        Ok(())
    }
}

#[cfg(test)]
#[path = "ws_emitter_tests.rs"]
mod tests;
