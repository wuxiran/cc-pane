//! 读线程的业务观察者：宿主（读 / 解码 / 回放 / 合批）之外的逐 chunk 逻辑都挂在这里。
//!
//! 宿主按注册顺序依次调用每个 observer；顺序就是语义（例如 paste_ready 必须在
//! 字节进 ReplayBuffer / 发往前端之前更新），注册方负责排好。
//! observer 跑在读线程上：不能阻塞，也**不能拿任何会话表锁**（宿主 `sessions` / 业务
//! `session_meta`，会与 kill / 退出路径互锁）。trait 由宿主定义，业务实现在宿主之外。
//!
//! panic 隔离（P11）：每次回调都包 `catch_unwind`。某个 observer panic 时记一次 error
//! （会话 id + [`OutputObserver::name`]），把它禁用到会话结束（立即丢弃，不复用它可能
//! 已半更新的状态），读线程与其余 observer 照常——输出、回放、其他业务信号都不受影响。

use super::panic_guard;
use cc_pty::ReaderIoWatch;
use tracing::error;

/// 每次回调时宿主交给 observer 的上下文。
pub struct ObserverCtx<'a> {
    pub session_id: &'a str,
    watch: &'a ReaderIoWatch,
}

impl<'a> ObserverCtx<'a> {
    pub fn new(session_id: &'a str, watch: &'a ReaderIoWatch) -> Self {
        Self { session_id, watch }
    }

    /// 标记读线程当前所处阶段（卡死诊断用），沿用内联时代的阶段名。
    pub fn stage(&self, phase: &'static str) {
        self.watch.processing(phase);
    }
}

pub trait OutputObserver: Send {
    /// 日志里标识这个 observer（panic 被隔离时打出来）。
    fn name(&self) -> &'static str;

    /// 每个解码后的 chunk 调用一次（文本已按 UTF-8 字符边界对齐），
    /// 发生在 ReplayBuffer push 与合批发送**之前**。
    fn on_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str);

    /// 第二个挂点：chunk 已写入 ReplayBuffer / 文本缓冲并交给合批线程之后
    /// （队列满被丢弃并发了 desync 也算）。合批线程已断开时读线程直接退出，不调用。
    /// 需要"输出先于副作用"的逻辑放这里（SSH 自动应答、节流状态事件）。
    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {}
}

/// 读线程持有的 observer 列表；panic 过的位置置空（见模块注释）。
pub(super) struct ObserverSet {
    slots: Vec<Option<Box<dyn OutputObserver>>>,
}

impl ObserverSet {
    pub(super) fn new(observers: Vec<Box<dyn OutputObserver>>) -> Self {
        Self {
            slots: observers.into_iter().map(Some).collect(),
        }
    }

    /// 按注册顺序把 chunk 交给每个仍启用的 observer。
    pub(super) fn dispatch_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str) {
        self.dispatch(ctx, "on_chunk", |observer| observer.on_chunk(ctx, text));
    }

    /// 按注册顺序通知每个仍启用的 observer：本 chunk 已交给合批线程。
    pub(super) fn dispatch_after_send(&mut self, ctx: &ObserverCtx<'_>) {
        self.dispatch(ctx, "after_send", |observer| observer.after_send(ctx));
    }

    fn dispatch(
        &mut self,
        ctx: &ObserverCtx<'_>,
        callback: &'static str,
        mut call: impl FnMut(&mut dyn OutputObserver),
    ) {
        for slot in self.slots.iter_mut() {
            let Some(observer) = slot.as_mut() else {
                continue;
            };
            // 先取名字：panic 之后不再调用这个实现的任何方法。
            // `name()` 也是业务实现，同样在隔离边界内调用；它 panic 就按回调 panic
            // 处理（兜底名字、禁用并丢弃），不再调本次回调。
            let (name, failed_in, outcome) = match panic_guard::guarded(|| observer.name()) {
                Ok(name) => (
                    name,
                    callback,
                    panic_guard::guarded(|| call(observer.as_mut())),
                ),
                Err(message) => (panic_guard::UNKNOWN_NAME, "name", Err(message)),
            };
            let Err(message) = outcome else {
                continue;
            };
            error!(
                session_id = %ctx.session_id,
                observer = name,
                callback,
                failed_in,
                panic = %message,
                "output observer panicked; disabled for the rest of this session"
            );
            if let Some(disabled) = slot.take() {
                panic_guard::discard(disabled);
            }
        }
    }
}

#[cfg(test)]
#[path = "output_observer_tests.rs"]
mod tests;
