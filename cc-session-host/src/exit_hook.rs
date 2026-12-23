//! 退出钩子接口：进程退出、输出排空之后要做的业务收尾挂在这里。
//!
//! [`super::ExitWaiter`] 只负责宿主步骤（wait → 放行闸门 → close_output → join reader/batcher →
//! 放行闸门 → terminal-exit 事件）；业务块（归档、告警、状态、清理）由宿主之外实现本 trait，
//! 按三个阶段挂进宿主步骤之间。同一阶段内按 `Vec` 顺序执行，顺序就是语义，注册方负责排好。
//!
//! panic 隔离（P11）：每个钩子的每个阶段调用都包 `catch_unwind`。某个钩子 panic 时记
//! error（会话 id + [`ExitHook::name`] + 阶段），跳过它之后的阶段（立即丢弃，不复用它的
//! 状态），其余钩子与 terminal-exit 事件照常——退出事件一定发得出去。

use super::panic_guard;
use tracing::error;

/// 钩子拿到的退出信息（宿主侧已知、所有钩子共用的部分）。
pub struct ExitCtx<'a> {
    pub session_id: &'a str,
    pub pid: u32,
    /// `wait()` 拿到的退出码；`None` 表示 wait 失败、没有退出证据。
    pub waited_exit_code: Option<i32>,
    /// 对外上报用的退出码（wait 失败时为 -1）。
    pub exit_code: i32,
}

/// 三个阶段分别对应宿主步骤之间的三个缝隙；默认空实现，钩子只覆盖用得到的阶段。
/// 一个钩子可以跨阶段（`&mut self` 在阶段之间保留状态）。
pub trait ExitHook: Send {
    /// 日志里标识这个钩子（panic 被隔离时打出来）。
    fn name(&self) -> &'static str;
    /// reader + batcher 已 join、退出码已写入之后，闸门再次放行之前。
    /// 「标记已退出」（例如关掉 paste_ready）由业务钩子在这一阶段的末尾完成。
    fn on_drained(&mut self, _ctx: &ExitCtx<'_>) {}
    /// 闸门放行之后、terminal-exit 事件之前。
    /// 冷回放抑制这类「daemon 收到 exit 就落盘」之前必须完成的事放这里或更早。
    fn before_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
    /// terminal-exit 事件之后。
    fn after_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
}

/// 等待线程持有的钩子列表；panic 过的位置置空（见模块注释）。
pub(super) struct ExitHookSet {
    slots: Vec<Option<Box<dyn ExitHook>>>,
}

impl ExitHookSet {
    pub(super) fn new(hooks: Vec<Box<dyn ExitHook>>) -> Self {
        Self {
            slots: hooks.into_iter().map(Some).collect(),
        }
    }

    pub(super) fn on_drained(&mut self, ctx: &ExitCtx<'_>) {
        self.run_phase(ctx, "on_drained", |hook| hook.on_drained(ctx));
    }

    pub(super) fn before_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        self.run_phase(ctx, "before_exit_event", |hook| hook.before_exit_event(ctx));
    }

    pub(super) fn after_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        self.run_phase(ctx, "after_exit_event", |hook| hook.after_exit_event(ctx));
    }

    fn run_phase(
        &mut self,
        ctx: &ExitCtx<'_>,
        phase: &'static str,
        mut call: impl FnMut(&mut dyn ExitHook),
    ) {
        for slot in self.slots.iter_mut() {
            let Some(hook) = slot.as_mut() else {
                continue;
            };
            // 先取名字：panic 之后不再调用这个实现的任何方法。
            // `name()` 也是业务实现，同样在隔离边界内调用；它 panic 就按阶段回调 panic
            // 处理（兜底名字、跳过并丢弃），本阶段与之后的阶段都不再调它。
            let (name, failed_in, outcome) = match panic_guard::guarded(|| hook.name()) {
                Ok(name) => (name, phase, panic_guard::guarded(|| call(hook.as_mut()))),
                Err(message) => (panic_guard::UNKNOWN_NAME, "name", Err(message)),
            };
            let Err(message) = outcome else {
                continue;
            };
            error!(
                session_id = %ctx.session_id,
                hook = name,
                phase,
                failed_in,
                panic = %message,
                "exit hook panicked; skipping its later phases"
            );
            if let Some(disabled) = slot.take() {
                panic_guard::discard(disabled);
            }
        }
    }
}
