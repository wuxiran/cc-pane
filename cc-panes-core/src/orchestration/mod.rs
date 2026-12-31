//! 编排的纯逻辑（docs/121 3.2）：不依赖 tauri、PTY、后端或事件，只操作数据。
//!
//! - [`report_queue`]：worker report 补投队列（入队 / 取出 / 清空、版本与去重规则、
//!   关联 id、状态 → 补投动作）。
//! - [`report_delivery_cache`]：已投递 / 已失败回执的有界缓存（去重）。
//! - [`directive_queue`]：leader directive / 跨面板消息补投队列与 send_to_worker 目标解析。
//! - [`wait`]：wait_for_session 的观测与等待循环（查询由调用方注入）。
//! - [`pipe`]：管道事件的工作空间 id。
//!
//! 投递（写 PTY、读后端状态、发管道事件、记 metadata）留在桌面端
//! `src-tauri/src/services/orchestrator_service/`。
#[cfg(test)]
mod boundary_tests;
pub mod directive_queue;
pub mod pipe;
pub mod report_delivery_cache;
pub mod report_queue;
#[cfg(test)]
mod test_support;
pub mod wait;

mod queue_time;

#[cfg(test)]
mod delivery_tests;
