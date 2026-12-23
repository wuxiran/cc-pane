//! 输出投递出口：会话宿主（读线程 / 合批线程 / 退出线程）只认这个 trait，
//! 不知道 `terminal-output` 这类前端事件名，也不拼 JSON payload。
//!
//! 实现在宿主之外（core 的 `EventEmitterSink` 把调用翻译回 `EventEmitter::emit`）。

use crate::models::TerminalGeometry;

pub trait OutputSink: Send + Sync {
    /// 投递一批输出。返回 `false` 表示字节没送达，调用方**不得**把这批计入
    /// in-flight（B-5：凭空记账会让流控闸门永久暂停生产者）。
    fn deliver(
        &self,
        session_id: &str,
        batch: &str,
        end_seq: Option<u64>,
        geometry: Option<TerminalGeometry>,
    ) -> bool;

    /// 本地流已不连续（队列满丢段 / 回执链路失效），让前端丢弃画面从快照重建。
    fn desync(&self, session_id: &str);

    /// 进程退出。`None` = 拿不到退出码（按 -1 上报）。
    fn exited(&self, session_id: &str, exit_code: Option<i32>);
}
