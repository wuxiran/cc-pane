//! 同一 chunk 内共享的状态机快照（OscStateObserver 与 StatusObserver 之间）。
//!
//! 拆分前读线程每个 chunk 只读一次 state-machine 槽位，OSC 信号处理、hook 权威判断、
//! 状态事件构造都用这同一份 `Arc`。拆成两个 observer 后各读各的：daemon 在两次读取
//! 之间 detach / 替换状态机（host term 交接）时，OSC 刚刷新的是旧机 A 的 hook 时间，
//! 状态推断却拿到 `None` 或新机 B，可能对同一段输出启用 PTY 推断、发出本应被抑制的
//! 等待输入通知。
//!
//! 这里由业务侧（core）持有一个小的共享格子：每个 chunk 由排在前面的 observer 取一次
//! 快照，后面的 observer 复用；chunk 处理完即清空——不跨 chunk 持有旧 host term 的状态机
//! （A PTY can outlive many daemon host terms）。宿主 crate 不感知这一切。

use super::*;

type StateMachine = crate::services::SessionStateMachine;
pub(super) type StateMachineSlot = Arc<Mutex<Option<Arc<StateMachine>>>>;

pub(super) struct ChunkStateMachine {
    /// TerminalService 的槽位（daemon 运行期可 attach / detach）。
    slot: StateMachineSlot,
    /// 当前 chunk 的快照；外层 `None` 表示本 chunk 还没人取过。
    current: Mutex<Option<Option<Arc<StateMachine>>>>,
}

impl ChunkStateMachine {
    pub(super) fn new(slot: StateMachineSlot) -> Arc<Self> {
        Arc::new(Self {
            slot,
            current: Mutex::new(None),
        })
    }

    fn read_slot(&self) -> Option<Arc<StateMachine>> {
        self.slot.lock().ok().and_then(|slot| slot.clone())
    }

    fn current(&self) -> std::sync::MutexGuard<'_, Option<Option<Arc<StateMachine>>>> {
        // 锁内不跑任何业务回调，中毒只可能来自极端情况；直接沿用内部值。
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 本 chunk 第一个用到状态机的 observer 调用：重新读槽位并存为本 chunk 的快照。
    /// 总是重读，不复用上一 chunk 可能残留的值。
    pub(super) fn begin_chunk(&self) -> Option<Arc<StateMachine>> {
        let snapshot = self.read_slot();
        *self.current() = Some(snapshot.clone());
        snapshot
    }

    /// 本 chunk 最后一个用到状态机的 observer 调用：取走快照（同时清空格子）。
    /// 本 chunk 没人取过快照（例如前面的 observer 已因 panic 被禁用）时直接读槽位。
    pub(super) fn take_for_chunk(&self) -> Option<Arc<StateMachine>> {
        let taken = self.current().take();
        taken.unwrap_or_else(|| self.read_slot())
    }

    /// 兜底清空：保证后面的 observer 被禁用时也不会跨 chunk 持有状态机。
    pub(super) fn end_chunk(&self) {
        self.current().take();
    }
}

#[cfg(test)]
#[path = "chunk_state_machine_tests.rs"]
mod tests;
