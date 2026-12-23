//! 会话宿主（session host）：PTY 字节流层面的一切——起线程、读 / 解码 / 回放 / 合批、
//! 写线程、流控闸门、退出等待——收拢在 [`SessionHost`] 之后。
//!
//! # 依赖规则
//!
//! 本 crate **只**依赖：
//! - `cc_pty`、`std`，以及通用第三方 crate（`anyhow` / `tracing` / `serde` / `serde_json` / `encoding_rs` /
//!   `vte` / `unicode_width`）；
//! - 自带的 [`models`]：checkpoint / replay / recovery / geometry / flow-stat 几个纯数据模型
//!   （原在 `cc_panes_core::models`，core 原路径 re-export）。
//!
//! 不得依赖 cc-panes-core（及其 service、设置、provider、CLI registry、`EventEmitter`、
//! `AppError`）。业务挂点由本 crate 定义 trait、实现留在外面：[`OutputObserver`]（读线程逐
//! chunk）、[`ExitHook`]（退出收尾）、[`OutputSink`]（投递出口）。
//!
//! 可见性约定：对外的东西一律 `pub`（从 crate 根 re-export），内部共享只用 `pub(super)`。
//! 只给下游测试用的内部件挂在 `test-util` feature 后面。

pub mod models;

mod exit_hook;
mod exit_waiter;
mod output_batch_clock;
mod output_batcher;
mod output_decode;
mod output_observer;
mod output_reader;
mod output_sink;
mod output_subscribe;
mod panic_guard;
mod plain_output;
mod replay;
mod session;
mod session_host;
mod spawn_source;
mod writer;

/// 消费端按 seq 去重 / 判缝的游标（对外仍经 `services::terminal_output_cursor` 访问）。
pub mod output_cursor;
/// 前端回执记账与生产者暂停（对外仍经 `services::terminal_output_flow` 访问）。
pub mod output_flow;

pub use exit_hook::{ExitCtx, ExitHook};
pub use output_flow::{OutputFlowDiagnostics, OutputFlowGate};
pub use output_observer::{ObserverCtx, OutputObserver};
pub use output_sink::OutputSink;
pub use output_subscribe::{
    OutputSubscribers, Subscription, SubscriptionEvent, SubscriptionEvents, SubscriptionStart,
    SUBSCRIPTION_QUEUE_CAPACITY,
};
pub use plain_output::OutputBuffer;
pub use replay::live_replay_max_bytes;
pub use session::{ExitCodeSlot, FlowMode, HostIo, HostSession};
pub use session_host::{HostSessionsGuard, SessionHost, SpawnSpec, StartThreadsError};
pub use spawn_source::SpawnSource;
pub use writer::{
    spawn_terminal_writer, summarize_input_bytes, write_via_writer_tx, WriterCommand,
};

// 只有下游（core）测试直接摆弄这些宿主内部件（与业务 hook / 会话表混在一起的用例，
// 搬不进本 crate）：下游打开 `test-util` 时才导出，生产构建里不存在。
#[cfg(feature = "test-util")]
pub use exit_waiter::ExitWaiter;
#[cfg(feature = "test-util")]
pub use replay::ReplayBuffer;
#[cfg(feature = "test-util")]
pub use session::DeadBufferEntry;
