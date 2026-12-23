//! PTY 抽象层 — 实现已迁到独立 crate `cc-pty`，这里 re-export，保持
//! `crate::pty::*` / `cc_panes_core::pty::*` 的既有调用点不变。
//!
//! 唯一留在 core 的是 [`spawn_pty`] 入口的 cwd 闸门：`validate_spawn_cwd` 返回带错误码的
//! `AppError`（上层 downcast 取 `PATH_NOT_FOUND` / `PATH_NOT_DIRECTORY`），它依赖 core 的
//! 错误体系，不能下沉到 `cc-pty`。

pub use cc_pty::*;

use crate::utils::validate_spawn_cwd;
use anyhow::Result;

/// 创建 PTY 进程（全平台统一入口）
///
/// 先校验 cwd（portable-pty 遇到无效 cwd 会静默回落），再交给 [`cc_pty::spawn_pty`]。
pub fn spawn_pty(config: PtyConfig) -> Result<PtySpawnResult> {
    validate_spawn_cwd(&config.cwd).map_err(anyhow::Error::new)?;
    cc_pty::spawn_pty(config)
}

#[cfg(test)]
mod tests;
