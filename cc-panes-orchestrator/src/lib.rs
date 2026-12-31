//! CC-Panes 编排（orchestrator）的宿主无关部分（docs/123 S6，决策 Q8）。
//!
//! 目标形态：`McpToolHandler`、MCP 参数、工具路由、REST、鉴权，以及只依赖
//! cc-panes-core 服务和端口 trait 的工具都在这里；桌面（src-tauri）只留端口的 Tauri
//! 实现、必须有桌面的 (b) 类工具和组合根，daemon 宿主（S8）链接同一份代码。
//!
//! 本 crate 依赖 cc-panes-core、rmcp、axum，**不依赖 tauri**（护栏见
//! `crate_guard_tests`）。搬移进度与尚未搬走的部分见 docs/123 §8.2「S6 记录」。

pub mod auth;
pub mod bot_operations;
pub mod browser;
#[cfg(test)]
mod catalog_golden_tests;
#[cfg(test)]
mod crate_guard_tests;
pub mod dispatch_attribution;
pub mod dsh_workspace_sync;
/// 拆分护栏的源码扫描器（仅测试 / `guard-scan` feature）：src-tauri 的
/// `refactor_guard_tests` 与本 crate 的护栏共用。
#[cfg(any(test, feature = "guard-scan"))]
#[doc(hidden)]
pub mod guard_scan;
#[cfg(test)]
mod guard_scan_tests;
pub mod guest_tokens;
pub mod heavy_jobs;
pub mod host_ports;
pub mod launch_spec;
pub mod mcp;
pub mod mcp_hub_handler;
pub mod mesh_routes;
pub mod notification;
pub use cc_panes_core::services::pending_approval;
pub mod remote_access;
pub mod rest_rate_limit;
pub mod service;
pub mod session_prompt;
pub mod token;
pub mod transport;
