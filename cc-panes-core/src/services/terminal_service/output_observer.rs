//! 读线程的业务观察者：宿主（读 / 解码 / 回放 / 合批）之外的逐 chunk 逻辑都挂在这里。
//!
//! 宿主按注册顺序依次调用每个 observer；顺序就是语义（例如 paste_ready 必须在
//! 字节进 ReplayBuffer / 发往前端之前更新），注册方负责排好。
//! observer 跑在读线程上：不能阻塞，也**不能拿 `sessions` 锁**（会与 kill / 退出路径互锁）。

use crate::pty::ReaderIoWatch;

/// 每次回调时宿主交给 observer 的上下文。
pub(super) struct ObserverCtx<'a> {
    pub(super) session_id: &'a str,
    watch: &'a ReaderIoWatch,
}

impl<'a> ObserverCtx<'a> {
    pub(super) fn new(session_id: &'a str, watch: &'a ReaderIoWatch) -> Self {
        Self { session_id, watch }
    }

    /// 标记读线程当前所处阶段（卡死诊断用），沿用内联时代的阶段名。
    pub(super) fn stage(&self, phase: &'static str) {
        self.watch.processing(phase);
    }
}

pub(super) trait OutputObserver: Send {
    /// 每个解码后的 chunk 调用一次（文本已按 UTF-8 字符边界对齐），
    /// 发生在 ReplayBuffer push 与合批发送**之前**。
    fn on_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str);

    /// 第二个挂点：chunk 已写入 ReplayBuffer / 文本缓冲并交给合批线程之后
    /// （队列满被丢弃并发了 desync 也算）。合批线程已断开时读线程直接退出，不调用。
    /// 需要"输出先于副作用"的逻辑放这里（SSH 自动应答、节流状态事件）。
    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {}
}

/// 按注册顺序把 chunk 交给每个 observer。
pub(super) fn dispatch_chunk(
    observers: &mut [Box<dyn OutputObserver>],
    ctx: &ObserverCtx<'_>,
    text: &str,
) {
    for observer in observers.iter_mut() {
        observer.on_chunk(ctx, text);
    }
}

/// 按注册顺序通知每个 observer：本 chunk 已交给合批线程。
pub(super) fn dispatch_after_send(
    observers: &mut [Box<dyn OutputObserver>],
    ctx: &ObserverCtx<'_>,
) {
    for observer in observers.iter_mut() {
        observer.after_send(ctx);
    }
}
