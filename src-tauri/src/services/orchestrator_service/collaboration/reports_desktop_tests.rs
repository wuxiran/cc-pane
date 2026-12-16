//! `collaboration/reports.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_core::orchestration::report_queue::is_delivery_failure_reason;
use cc_panes_core::orchestration::report_queue::pending_level_action;
use cc_panes_orchestrator::service::reports::*;

#[cfg(test)]
#[path = "reports_desktop_tests_tests.rs"]
mod tests;
