//! 启动管线的输入输出在 core：`cc_panes_core::services::session_launch::spec`（docs/121 3.3）。
//! 这里只留桌面传输层的 DTO 转换。
pub use cc_panes_core::services::session_launch::spec::*;

// 传输层 DTO → `LaunchSpec` / `LaunchOutcome` → REST 响应的转换在
// `crate::launch_spec`（docs/123 S6）。
pub use crate::launch_spec::{DesktopLaunchSpec, RestLaunchOutcome};
