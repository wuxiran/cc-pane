//! `workflow_tools.rs` 的 e2e / 驱动器测试（docs/123 S6 第三片）：实现搬进了
//! `cc-panes-orchestrator`，这两组测试要 src-tauri 的测试夹具，留在桌面。外层补齐原文件的
//! 作用域（被测模块 + 原文件的导入），两条 `#[path]` 模块声明逐字未改。
use super::*;
use cc_panes_core::models::workflow::StageSelector;
use cc_panes_core::models::workflow::Workflow;
use cc_panes_core::services::DispatchJob;
use cc_panes_core::services::WorkflowService;
use cc_panes_orchestrator::service::workflow_tools::*;
use serde_json::{json, Value};

#[cfg(test)]
#[path = "workflow_tools_e2e_tests.rs"]
mod e2e_tests;

#[cfg(test)]
#[path = "workflow_driver_tests.rs"]
mod driver_tests;
