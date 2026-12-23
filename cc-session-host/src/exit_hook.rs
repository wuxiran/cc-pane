//! 退出钩子接口：进程退出、输出排空之后要做的业务收尾挂在这里。
//!
//! [`super::ExitWaiter`] 只负责宿主步骤（wait → 放行闸门 → close_output → join reader/batcher →
//! 放行闸门 → terminal-exit 事件）；业务块（归档、告警、状态、清理）由宿主之外实现本 trait，
//! 按三个阶段挂进宿主步骤之间。同一阶段内按 `Vec` 顺序执行，顺序就是语义，注册方负责排好。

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
    /// reader + batcher 已 join、退出码已写入之后，闸门再次放行之前。
    /// 「标记已退出」（例如关掉 paste_ready）由业务钩子在这一阶段的末尾完成。
    fn on_drained(&mut self, _ctx: &ExitCtx<'_>) {}
    /// 闸门放行之后、terminal-exit 事件之前。
    /// 冷回放抑制这类「daemon 收到 exit 就落盘」之前必须完成的事放这里或更早。
    fn before_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
    /// terminal-exit 事件之后。
    fn after_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
}
