//! 按 seq 续订输出（[`super::SessionHost::subscribe`]，P12）：先给 `from_seq` 之后的回放
//! 增量（或「要快照」信号），再给实时 chunk，每个 chunk 带 end_seq。
//!
//! 与 [`super::OutputSink`] 路径并行、互不影响：sink 是合批后的前端投递（带流控记账），
//! 订阅是读线程逐 chunk 的扇出，不计入 in-flight、不参与 park。
//!
//! # 契约（同 daemon `ws_emitter` 的 desync 契约）
//!
//! - 每个订阅者一个有界队列；读线程只 `try_send`，绝不阻塞。
//! - 队列满时**整段丢弃**当前 chunk 并闩住 desync——绝不掐断 VT 序列中段。队列有空位后
//!   先插一条 [`SubscriptionEvent::Desync`]，再恢复投递；消费方收到 desync 应丢弃画面，
//!   用快照（或带最后见到的 end_seq 重新 `subscribe`）重建。
//! - 增量与实时流无缝无重：增量在 replay 锁内算出、订阅者在同一把锁内登记，而读线程
//!   push 与扇出也在这把锁内完成。所以第一个实时 chunk 的起点恰好是增量的 `end_seq`。
//! - 读线程退出（进程退出 / kill）时关闭全部订阅：`events` 随即断开。
//!
//! 锁顺序：会话内 replay 锁 → 订阅表锁。

use crate::models::TerminalRecoverySnapshot;
use crate::replay::ReplayBuffer;
use std::sync::mpsc;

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
    pub events: mpsc::Receiver<SubscriptionEvent>,
}

struct Subscriber {
    tx: mpsc::SyncSender<SubscriptionEvent>,
    desynced: bool,
}

/// 一个会话的订阅表（宿主半边持有，读线程扇出）。
#[derive(Default)]
pub struct OutputSubscribers {
    subscribers: Vec<Subscriber>,
    /// 读线程已退出：之后的订阅只拿起点，`events` 立即断开。
    closed: bool,
}

impl OutputSubscribers {
    /// 登记一个订阅者（调用方持有 replay 锁，见模块注释）。已关闭时返回已断开的接收端。
    pub(super) fn add(&mut self, capacity: usize) -> mpsc::Receiver<SubscriptionEvent> {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        if !self.closed {
            self.subscribers.push(Subscriber {
                tx,
                desynced: false,
            });
        }
        rx
    }

    /// 把一个 chunk 扇出给所有订阅者（读线程，持有 replay 锁）。只 try_send。
    pub(super) fn publish(&mut self, data: &str, end_seq: u64) {
        if self.subscribers.is_empty() {
            return;
        }
        self.subscribers.retain_mut(|sub| {
            if sub.desynced {
                // 先补 desync 标记；补不进说明队列还满，本 chunk 照样整段跳过。
                match sub.tx.try_send(SubscriptionEvent::Desync) {
                    Ok(()) => sub.desynced = false,
                    Err(mpsc::TrySendError::Full(_)) => return true,
                    Err(mpsc::TrySendError::Disconnected(_)) => return false,
                }
            }
            match sub.tx.try_send(SubscriptionEvent::Chunk {
                data: data.to_string(),
                end_seq,
            }) {
                Ok(()) => true,
                Err(mpsc::TrySendError::Full(_)) => {
                    sub.desynced = true;
                    true
                }
                // 消费方已丢掉接收端：顺手清理。
                Err(mpsc::TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// 有一段没能扇出（replay 锁中毒，拿不到 seq）：全部订阅者闩上 desync。
    pub(super) fn mark_desynced(&mut self) {
        for sub in &mut self.subscribers {
            sub.desynced = true;
        }
    }

    /// 读线程退出：断开全部订阅，之后的订阅不再登记。
    pub(super) fn close(&mut self) {
        self.closed = true;
        self.subscribers.clear();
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
