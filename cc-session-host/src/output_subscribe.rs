//! 按 seq 续订输出（[`super::SessionHost::subscribe`]，P12）：先给 `from_seq` 之后的回放
//! 增量（或「要快照」信号），再给实时 chunk，每个 chunk 带 end_seq。
//!
//! 与 [`super::OutputSink`] 路径并行、互不影响：sink 是合批后的前端投递（带流控记账），
//! 订阅是读线程逐 chunk 的扇出，不计入 in-flight、不参与 park。
//!
//! # 契约（同 daemon `ws_emitter` 的 desync 契约）
//!
//! - 每个订阅者一个有界队列；读线程只 `try_send`，绝不阻塞。
//! - 队列满时**整段丢弃**当前 chunk 并闩住 desync——绝不掐断 VT 序列中段。闩是两端共享的
//!   标志而不是队列里的一条消息：读线程不必等下一个 chunk、也不必等队列有空位，消费方
//!   ([`SubscriptionEvents`]) 排空闩住之前已入队的 chunk 后，下一次 `recv` / `try_recv`
//!   就拿到 [`SubscriptionEvent::Desync`]——哪怕丢的是最后一段输出、之后再无输出，或读线程
//!   随即退出（先报 Desync，再报断开）。闩住期间读线程跳过该订阅者，消费方取走 Desync
//!   之后才恢复投递，所以 Desync 之前的 chunk 全部早于丢失点。消费方收到 desync 应丢弃
//!   画面，用快照（或带最后见到的 end_seq 重新 `subscribe`）重建。
//! - 增量与实时流无缝无重：增量在 replay 锁内算出、订阅者在同一把锁内登记，而读线程
//!   push 与扇出也在这把锁内完成。所以第一个实时 chunk 的起点恰好是增量的 `end_seq`。
//! - 读线程退出（进程退出 / kill）时关闭全部订阅：`events` 随即断开。会话「不在活跃表里」
//!   不等于「不会再有输出」：kill 先摘表、`bury` 进 dead_buffers，之后才置取消位，读线程
//!   还可能再 push 一段（或退出时补 UTF-8 carry 尾巴）。所以宿主按订阅表是否已关闭来判断，
//!   而不是按会话在哪张表里：读线程活着时，摘表后到 bury 之间、以及 dead 条目上的订阅
//!   都照常在 replay 锁内登记，收得到这些尾段；读线程关表之后才立即断开。
//!
//! - 消费方丢掉 [`SubscriptionEvents`] 即注销（按订阅 id 从表里摘掉），空闲会话上反复
//!   订阅 / 退订不会攒下失效订阅者；新订阅登记时也顺手清理接收端已不在的条目。
//!
//! 锁顺序：会话内 replay 锁 → 订阅表锁。注销只拿订阅表锁，绝不碰 replay 锁。

use crate::models::TerminalRecoverySnapshot;
use crate::replay::ReplayBuffer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// 每个订阅者的队列容量。与 WS 层（`ws_emitter.rs` SESSION_CHANNEL_CAPACITY）和合批通道对齐。
pub const SUBSCRIPTION_QUEUE_CAPACITY: usize = 256;

/// 订阅的起点。
#[derive(Debug, Clone)]
pub enum SubscriptionStart {
    /// `from_seq..end_seq` 的保留字节（整数个 chunk 拼接；`from_seq == end_seq` 时为空）。
    Delta { data: String, end_seq: u64 },
    /// `from_seq` 没法续：早于回放窗口（被淘汰 / 锚定裁剪）、晚于已推入的量（多半是别的
    /// 世代的 seq）、或不落在 chunk 边界。附上与实时流对齐的恢复快照
    /// （`snapshot.end_seq` 即实时流起点），消费方据此整屏重建。
    NeedsSnapshot { snapshot: TerminalRecoverySnapshot },
}

/// 订阅队列里的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscriptionEvent {
    /// 一个读线程 chunk（UTF-8 对齐），`end_seq` 为 push 后的 pushed_seq。
    Chunk { data: String, end_seq: u64 },
    /// 本订阅丢过 chunk（队列满），流已不连续。
    Desync,
}

/// [`super::SessionHost::subscribe`] 的结果。`events` 断开即会话输出结束。
pub struct Subscription {
    pub start: SubscriptionStart,
    pub events: SubscriptionEvents,
}

/// 订阅的接收端：在 mpsc 接收端外面合上共享的 desync 闩（见模块注释）。
///
/// 接口与 [`mpsc::Receiver`] 对齐；区别只在闩住时——排空已入队的 chunk 后先给一条
/// [`SubscriptionEvent::Desync`]，之后才报「空」或「断开」。
pub struct SubscriptionEvents {
    rx: mpsc::Receiver<SubscriptionEvent>,
    desynced: Arc<AtomicBool>,
    /// 登记在哪张表、哪个 id 下；drop 时据此注销。未登记（会话已关闭）时为 `None`。
    registration: Option<Registration>,
}

struct Registration {
    id: u64,
    /// 弱引用：订阅端不延长会话订阅表的寿命。
    table: Weak<Mutex<OutputSubscribers>>,
}

impl Drop for SubscriptionEvents {
    fn drop(&mut self) {
        let Some(Registration { id, table }) = self.registration.take() else {
            return;
        };
        let Some(table) = table.upgrade() else {
            return;
        };
        // 只锁订阅表（不碰 replay），锁序 replay → subscribers 不变。
        table
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(id);
    }
}

impl SubscriptionEvents {
    /// 非阻塞取一条。
    pub fn try_recv(&self) -> Result<SubscriptionEvent, mpsc::TryRecvError> {
        // 先读闩再读队列：闩住后读线程不再入队，读到闩时队列里只剩丢失点之前的 chunk，
        // 此时再见到「空」就说明它们已经取完，可以交出 Desync。
        let latched = self.desynced.load(Ordering::SeqCst);
        match self.rx.try_recv() {
            Ok(event) => Ok(self.observe(event)),
            Err(mpsc::TryRecvError::Empty) if latched => {
                self.desynced.store(false, Ordering::SeqCst);
                Ok(SubscriptionEvent::Desync)
            }
            Err(mpsc::TryRecvError::Empty) => Err(mpsc::TryRecvError::Empty),
            // 发送端已全部丢掉，闩不会再变：有闩先报 Desync，下一次才报断开。
            Err(mpsc::TryRecvError::Disconnected) => {
                if self.desynced.swap(false, Ordering::SeqCst) {
                    Ok(SubscriptionEvent::Desync)
                } else {
                    Err(mpsc::TryRecvError::Disconnected)
                }
            }
        }
    }

    /// 阻塞取一条；断开（且没有待报的 Desync）时 `Err`。
    pub fn recv(&self) -> Result<SubscriptionEvent, mpsc::RecvError> {
        loop {
            match self.try_recv() {
                Ok(event) => return Ok(event),
                Err(mpsc::TryRecvError::Disconnected) => return Err(mpsc::RecvError),
                Err(mpsc::TryRecvError::Empty) => {}
            }
            // 队列空且未闩时才阻塞：闩只会在队列满（之后先有 chunk 可取）或 replay 锁
            // 失败（读线程同时塞一条带内 Desync 唤醒）时出现，阻塞不会错过它。
            match self.rx.recv() {
                Ok(event) => return Ok(self.observe(event)),
                // 断开：回到 try_recv，由它决定先报 Desync 还是断开。
                Err(mpsc::RecvError) => continue,
            }
        }
    }

    /// 带超时的 [`Self::recv`]。
    pub fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<SubscriptionEvent, mpsc::RecvTimeoutError> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.try_recv() {
                Ok(event) => return Ok(event),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err(mpsc::RecvTimeoutError::Disconnected)
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(event) => return Ok(self.observe(event)),
                Err(mpsc::RecvTimeoutError::Disconnected) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return self.try_recv().map_err(|error| match error {
                        mpsc::TryRecvError::Empty => mpsc::RecvTimeoutError::Timeout,
                        mpsc::TryRecvError::Disconnected => mpsc::RecvTimeoutError::Disconnected,
                    });
                }
            }
        }
    }

    /// 取完当前可取的事件（不阻塞），含待报的 Desync。
    pub fn try_iter(&self) -> impl Iterator<Item = SubscriptionEvent> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }

    /// 阻塞迭代，直到断开（断开前会先给出待报的 Desync）。
    pub fn iter(&self) -> impl Iterator<Item = SubscriptionEvent> + '_ {
        std::iter::from_fn(|| self.recv().ok())
    }

    /// 带内 Desync（replay 锁失败时读线程塞的唤醒）也算交出了闩。
    fn observe(&self, event: SubscriptionEvent) -> SubscriptionEvent {
        if event == SubscriptionEvent::Desync {
            self.desynced.store(false, Ordering::SeqCst);
        }
        event
    }
}

struct Subscriber {
    id: u64,
    tx: mpsc::SyncSender<SubscriptionEvent>,
    /// 与 [`SubscriptionEvents`] 共享：读线程置位，消费方交出 Desync 时复位。
    desynced: Arc<AtomicBool>,
}

impl Subscriber {
    /// 闩住（只置位，从不阻塞）。
    fn latch(&self) {
        self.desynced.store(true, Ordering::SeqCst);
    }

    fn is_latched(&self) -> bool {
        self.desynced.load(Ordering::SeqCst)
    }

    /// 接收端（[`SubscriptionEvents`]）还在：它持有另一份闩。
    fn has_receiver(&self) -> bool {
        Arc::strong_count(&self.desynced) > 1
    }
}

/// 一个会话的订阅表（宿主半边持有，读线程扇出）。
#[derive(Default)]
pub struct OutputSubscribers {
    subscribers: Vec<Subscriber>,
    /// 读线程已退出（及其时刻）：之后的订阅只拿起点，`events` 立即断开。
    closed_at: Option<Instant>,
    next_id: u64,
}

/// 在会话订阅表里登记一个订阅者，返回 drop 即注销的接收端（调用方持有 replay 锁）。
pub(super) fn register(
    subscribers: &Arc<Mutex<OutputSubscribers>>,
    capacity: usize,
) -> SubscriptionEvents {
    let mut events = subscribers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .add(capacity);
    // 订阅表锁已释放后才挂上注销句柄：`events` 绝不会在持锁时 drop。
    if let Some(registration) = events.registration.as_mut() {
        registration.table = Arc::downgrade(subscribers);
    }
    events
}

impl OutputSubscribers {
    /// 登记一个订阅者（调用方持有 replay 锁，见模块注释）。已关闭时返回已断开的接收端。
    ///
    /// 返回的接收端还没挂注销句柄（drop 不注销）；宿主走 [`register`]。
    pub(super) fn add(&mut self, capacity: usize) -> SubscriptionEvents {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        let desynced = Arc::new(AtomicBool::new(false));
        let mut registration = None;
        if self.closed_at.is_none() {
            // 空闲会话没有 publish 来清理：登记时顺手摘掉接收端已不在的条目。
            self.subscribers.retain(Subscriber::has_receiver);
            let id = self.next_id;
            self.next_id += 1;
            self.subscribers.push(Subscriber {
                id,
                tx,
                desynced: Arc::clone(&desynced),
            });
            registration = Some(Registration {
                id,
                table: Weak::new(),
            });
        }
        SubscriptionEvents {
            rx,
            desynced,
            registration,
        }
    }

    /// 注销一个订阅者（接收端 drop）。只动订阅表。
    fn remove(&mut self, id: u64) {
        self.subscribers.retain(|sub| sub.id != id);
    }

    /// 把一个 chunk 扇出给所有订阅者（读线程，持有 replay 锁）。只 try_send。
    pub(super) fn publish(&mut self, data: &str, end_seq: u64) {
        if self.subscribers.is_empty() {
            return;
        }
        self.subscribers.retain_mut(|sub| {
            if sub.is_latched() {
                // 消费方还没取走 Desync：本 chunk 照样整段跳过（流已不连续）。
                return true;
            }
            match sub.tx.try_send(SubscriptionEvent::Chunk {
                data: data.to_string(),
                end_seq,
            }) {
                Ok(()) => true,
                Err(mpsc::TrySendError::Full(_)) => {
                    sub.latch();
                    true
                }
                // 消费方已丢掉接收端：顺手清理。
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// 有一段没能扇出（replay 锁中毒，拿不到 seq）：全部订阅者闩上 desync。
    ///
    /// 这里没有「队列满」在先，阻塞在空队列上的消费方不会被 chunk 唤醒，所以顺手塞一条
    /// 带内 Desync 叫醒它（塞不进说明队列非空，消费方取完自然会看到闩）。
    pub(super) fn mark_desynced(&mut self) {
        for sub in &mut self.subscribers {
            if !sub.is_latched() {
                sub.latch();
                let _ = sub.tx.try_send(SubscriptionEvent::Desync);
            }
        }
    }

    /// 读线程退出：断开全部订阅，之后的订阅不再登记。闩在共享标志里，不随发送端丢失。
    pub(super) fn close(&mut self) {
        self.closed_at.get_or_insert_with(Instant::now);
        self.subscribers.clear();
    }

    /// 读线程退出至今多久；还没退出时 `None`。
    pub(super) fn closed_for(&self) -> Option<Duration> {
        self.closed_at.map(|at| at.elapsed())
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.subscribers.len()
    }
}

/// 在 replay 锁内算订阅起点（见 [`SubscriptionStart`]）。
pub(super) fn subscription_start(replay: &ReplayBuffer, from_seq: u64) -> SubscriptionStart {
    match delta_since(replay, from_seq) {
        Some(data) => SubscriptionStart::Delta {
            data,
            end_seq: replay.pushed_seq,
        },
        None => SubscriptionStart::NeedsSnapshot {
            snapshot: replay.recovery_snapshot(),
        },
    }
}

/// `from_seq` 之后的保留字节；续不上时为 `None`（不在窗口内或不落 chunk 边界）。
fn delta_since(replay: &ReplayBuffer, from_seq: u64) -> Option<String> {
    if from_seq < replay.window_start_seq || from_seq > replay.pushed_seq {
        return None;
    }
    let mut seq = replay.window_start_seq;
    let mut delta = String::new();
    for chunk in &replay.chunks {
        let end = seq + chunk.len() as u64;
        if seq >= from_seq {
            delta.push_str(chunk);
        } else if end > from_seq {
            // 落在 chunk 中间：切开可能掐断 VT 序列，宁可要快照。
            return None;
        }
        seq = end;
    }
    Some(delta)
}

#[cfg(test)]
#[path = "output_subscribe_tests.rs"]
mod tests;
