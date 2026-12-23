//! 会话宿主（session host）：PTY 字节流层面的一切——起线程、读 / 解码 / 回放 / 合批、
//! 写线程、流控闸门、退出等待——收拢在 [`SessionHost`] 之后。
//!
//! # 依赖规则
//!
//! 本模块（含子模块）**只**依赖：
//! - `cc_pty`、`std`，以及通用第三方 crate（`anyhow` / `tracing` / `serde` / `serde_json` /
//!   `vte` / `unicode_width`）；
//! - `crate::models` 里的几个纯数据模型：checkpoint / replay / recovery / geometry /
//!   flow-stat（`StoreCheckpointOutcome`、`TerminalBufferMode`、`TerminalCheckpoint`、
//!   `TerminalDeltaResize`、`TerminalGeometry`、`TerminalOutputFlowStat`、
//!   `TerminalRecoverySnapshot`、`TerminalReplaySnapshot`）。
//!
//! 不得引用 core 的其他 service、设置、provider、CLI registry、`EventEmitter`、`AppError`。
//! 业务挂点由本模块定义 trait、实现留在外面：[`OutputObserver`]（读线程逐 chunk）、
//! [`ExitHook`]（退出收尾）、[`OutputSink`]（投递出口）。
//!
//! 可见性约定：对外的东西一律 `pub`，内部共享只用 `pub(super)`（只在 `host` 内部可见），
//! 不用 `pub(crate)` / `pub(in ..)` 伸到 `host` 外——下一步（P9）整个目录要原样挪进独立
//! crate `cc-session-host`。

mod exit_hook;
mod exit_waiter;
mod output_batch_clock;
mod output_batcher;
mod output_decode;
mod output_observer;
mod output_reader;
mod output_sink;
mod plain_output;
mod replay;
mod session;
mod session_host;
mod writer;

/// 消费端按 seq 去重 / 判缝的游标（对外仍经 `services::terminal_output_cursor` 访问）。
pub mod output_cursor;
/// 前端回执记账与生产者暂停（对外仍经 `services::terminal_output_flow` 访问）。
pub mod output_flow;

pub use exit_hook::{ExitCtx, ExitHook};
pub use output_flow::{OutputFlowDiagnostics, OutputFlowGate};
pub use output_observer::{ObserverCtx, OutputObserver};
pub use output_sink::OutputSink;
pub use plain_output::OutputBuffer;
pub use replay::live_replay_max_bytes;
pub use session::{ExitCodeSlot, FlowMode, HostIo, HostSession};
pub use session_host::{HostSessionsGuard, SessionHost, SpawnSpec, StartThreadsError};
pub use writer::{
    spawn_terminal_writer, summarize_input_bytes, write_via_writer_tx, WriterCommand,
};

// 只有 core 里的测试直接摆弄这些宿主内部件（P9 挪 crate 时改为 test-support feature）。
#[cfg(test)]
pub use exit_waiter::ExitWaiter;
#[cfg(test)]
pub use output_decode::*;
#[cfg(test)]
pub use replay::*;
#[cfg(test)]
pub use session::DeadBufferEntry;
