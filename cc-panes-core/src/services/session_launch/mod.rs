//! 启动管线核心（docs/121 3.3，docs/123 §6.1）：REST `/api/launch-task`、MCP `launch_task`
//! 与持久化派发共用的启动逻辑——参数解析、运行时 / prompt 解析、建会话（deadline、取消、
//! 晚到成功回收、出生凭证落库）、`tasks` 表与 launch_history 记账。
//!
//! 进程相关的能力都经 [`ports`] 里的端口：建会话后端（桌面 = `TerminalBackendState` +
//! `create_session_with_recovery`，里面是钥匙串密钥、Claude 目录信任、YOLO pin、脱敏网关
//! 预检、daemon 换代复检与重连）、Codex launch-history 回填、前端标签通告。桌面的实现在
//! src-tauri `orchestrator_service/session_ports.rs`；daemon 宿主（docs/123 S9）另做一份。
//!
//! 本模块不依赖 tauri，也不开系统线程（clippy.toml 禁止 `std::thread::spawn`）。
use crate::models::task_binding::{TaskBinding, TaskBindingStatus, UpdateTaskBindingRequest};
use crate::models::{
    CliTool, CreateSessionRequest as CoreCreateSessionRequest, LaunchProviderSelection,
    SshConnectionInfo, Workspace, WorkspaceLaunchEnvironment, WslLaunchInfo,
};
use crate::services::terminal_service::KillReason;
use crate::services::KillConfirmation;
use crate::services::{
    dispatch_permission_yolo_mode, resolve_dispatch_cwd, LaunchHistoryService,
    LaunchProfileService, ProjectService, SessionRestoreService, SettingsService,
    SshMachineService, TerminalBackend, WorkspaceService,
};
use crate::utils::{mint_birth_anchors, project_identity_key};
use axum::http::StatusCode;
use cc_cli_adapters::CliToolRegistry;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing::{debug, error, info, warn};

pub mod choices;
pub mod create;
pub mod dispatch_binding;
pub mod event;
pub mod fence;
pub mod lookup;
pub mod ports;
pub mod prompt;
pub mod replay_account;
pub mod rest_launch_history;
pub mod runtime;
pub mod service;
pub mod spec;
pub mod tasks;

pub use choices::*;
pub use create::*;
pub use dispatch_binding::*;
pub use event::*;
pub use fence::*;
pub use lookup::*;
pub use ports::*;
pub use prompt::*;
pub use runtime::*;
pub use service::*;
pub use spec::*;
pub use tasks::*;

#[cfg(test)]
mod service_tests;
