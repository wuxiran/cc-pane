//! `CliToolAdapter` trait：每个 CLI 工具实现它

use crate::{discovery, launch_args};
use crate::{
    resolve_executable, run_with_timeout, CcPaneEvent, CliAdapterContext, CliCommandResult,
    CliDescriptor, CliToolCapabilities, CliToolInfo, HookInfo, InjectionProfile, NativeHookBinding,
    PermissionRequestCapability, PermissionRequestValidationError, ProjectHookDefinition,
    ProjectHookStatus, ResumeIdStrategy, StructuredPermissionRequest, TerminalStateProtocol,
    ToolMatcher, TrustRequest, UninstallResidue,
};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

// ============ Trait ============

/// Ways a CLI can receive a CC-Panes Skill without coupling it to another CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillDeliveryMode {
    /// A CLI-native command file, such as Claude's `.claude/commands` entries.
    NativeCommand,
    /// A CLI-native SKILL.md directory entry.
    NativeSkill,
    /// Pi's Agent Skills directory (`~/.pi/agent/skills`).
    PiSkill,
    /// Instructions appended to the launch session's system prompt.
    SessionPrompt,
}

/// CLI 工具适配器 trait
///
/// 每个 CLI 工具（Claude Code、Codex、Kilo 等）实现此 trait，
/// 提供元信息、能力声明、命令构建逻辑。
pub trait CliToolAdapter: Send + Sync {
    /// 静态知识（docs/124 descriptor 组）。没有默认值：新适配器必须声明自己的一份，
    /// 并登记进 [`descriptor::ALL`](crate::descriptor::ALL)。
    fn descriptor(&self) -> &'static CliDescriptor;

    /// 工具元信息（缓存引用，避免每次堆分配）
    fn info(&self) -> &CliToolInfo;

    /// 能力声明（前端据此决定 UI 展示）
    fn capabilities(&self) -> &CliToolCapabilities;

    /// 能否在远程工作空间的占位目录里启动（docs/126）：要能关掉全部本机文件 / 命令工具，
    /// 换成 [`crate::remote_workspace`] 的远端工具。
    fn supports_remote_workspace(&self) -> bool {
        false
    }

    /// Structured permission-decision transport supported by this CLI.
    ///
    /// `None` is intentionally fail-closed: callers must never infer support
    /// from a generic notification or pre-tool hook.
    fn permission_request_capability(&self) -> Option<PermissionRequestCapability> {
        None
    }

    /// Validate and normalize a native permission request before it reaches
    /// privileged queue logic. Unsupported adapters reject every payload.
    fn validate_permission_request(
        &self,
        _payload: &serde_json::Value,
    ) -> std::result::Result<StructuredPermissionRequest, PermissionRequestValidationError> {
        Err(PermissionRequestValidationError::UnsupportedCli)
    }

    /// 构建启动命令（核心方法，含 MCP 注入逻辑）
    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult>;

    /// 启动参数（docs/124 launch 组）：三种运行时共用的纯函数，见 [`launch_args`]。
    /// 默认报错而不是返回空参数：没实现就不能静默裸启动。
    fn launch_args(
        &self,
        _input: &launch_args::LaunchArgsInput<'_>,
    ) -> Result<launch_args::LaunchArgs> {
        Err(anyhow!(
            "CLI adapter '{}' does not implement launch_args",
            self.info().id
        ))
    }

    /// 用户全局命令目录。None = 不支持全局命令注入
    fn global_commands_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// 用户全局技能目录。None = 不支持技能注入
    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// 用户级技能目录，只用来**读**用户已有的技能（docs/124 discovery）。None = 没有 / 未核实。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        None
    }

    /// 这个 CLI 原生读取的项目级技能目录（相对项目，正斜杠）。只列项目级，用户级的不算。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[]
    }

    /// 用户级 MCP 配置在哪、怎么读（docs/124 discovery）。None = 不支持读取。
    /// `data_dir` 是 CC-Panes 数据目录，供会写用户级文件的 adapter 认出自己的条目。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<discovery::UserMcpConfig> {
        None
    }

    /// Supported ways to deliver a portable CC-Panes Skill to this CLI.
    ///
    /// Adapters inherit this conservative mapping from their existing directory
    /// and prompt capabilities, while retaining the option to override it for
    /// a CLI with a more specialized Skill format.
    fn skill_delivery_modes(&self) -> Vec<SkillDeliveryMode> {
        let mut modes = Vec::new();
        if self.global_commands_dir().is_some() {
            modes.push(SkillDeliveryMode::NativeCommand);
        }
        if self.global_skills_dir().is_some() {
            modes.push(SkillDeliveryMode::NativeSkill);
        }
        if self.capabilities().supports_system_prompt {
            modes.push(SkillDeliveryMode::SessionPrompt);
        }
        modes
    }

    /// 结构化注入能力描述（docs/110 批 0）：后端与前端所有 MCP / Skills 门控的单一来源。
    ///
    /// 默认值保守（只推导提示词回退，其余视为不支持）；内置 adapter 必须显式给出
    /// 当前代码的真实值，`tests/injection_profile_honesty.rs` 逐项找证据。
    fn injection_profile(&self) -> InjectionProfile {
        // docs/110 批 1：提示词回退只看「有没有会话提示词通道」；挂载路径有没有被消费由
        // `skills.mount` 表达，调用方据此判定要不要回退，不再从投递模式里猜。
        InjectionProfile::derived(self.capabilities().supports_system_prompt)
    }

    /// Whether a session can persist a durable TaskBinding result.
    ///
    /// Hook-only lifecycle notifications (for example OpenCode's
    /// `session.idle`) update live state but do not carry a completion summary;
    /// durable result reporting still requires the ccpanes MCP surface. An
    /// adapter with a different native result channel can override this method
    /// without changing the dispatch protocol.
    fn can_report_task_result(&self) -> bool {
        self.capabilities().supports_mcp
    }

    /// 会话 id 的获取策略。默认由 `supports_issued_session_id` 推导；靠别的通道拿 id 的 CLI 覆盖它。
    fn resume_id_strategy(&self) -> ResumeIdStrategy {
        if self.capabilities().supports_issued_session_id {
            ResumeIdStrategy::Issued
        } else {
            ResumeIdStrategy::Unsupported
        }
    }

    /// 恢复会话时只在自己的配置目录里按 id 找记录：换了配置目录就找不到原对话，
    /// 启动前要先把记录复制过去。没核实过的 CLI 返回 `false`。
    fn resume_needs_local_transcript(&self) -> bool {
        false
    }

    /// 多行首条任务也只能走启动参数，不能等终端就绪后粘贴。启动时会弹确认框（如目录信任）的
    /// CLI 应返回 `true`：粘贴带的回车会替用户点掉确认框，任务文字也随之丢失。
    fn requires_launch_arg_prompt(&self) -> bool {
        false
    }

    /// 是否会替用户信任「已登记的目录」。为 false 时调用方不必收集登记信息。
    fn trusts_registered_directories(&self) -> bool {
        false
    }

    /// 启动前准备目录信任。尽力而为：失败只记日志，CLI 至多多弹一次确认。默认不写。
    fn prepare_trust(&self, _request: &TrustRequest<'_>) {}

    /// 项目级 hooks 定义。默认不支持
    fn project_hooks(&self) -> Vec<ProjectHookDefinition> {
        Vec::new()
    }

    /// 读取某个项目下的 hooks 当前状态。
    /// 默认返回空数组，表示该工具不支持项目级 hooks。
    fn get_project_hook_statuses(&self, _project_path: &Path) -> Result<Vec<ProjectHookStatus>> {
        Ok(Vec::new())
    }

    /// 将目标 hook 状态同步到项目配置中。
    /// `hook_binary_path` 在所有 hook 都关闭时可以为 None。
    fn sync_project_hooks(
        &self,
        _project_path: &Path,
        _hook_binary_path: Option<&Path>,
        _desired: &HashMap<String, bool>,
    ) -> Result<()> {
        Ok(())
    }

    /// 是否存在仍以裸二进制路径运行的 CC-Panes hook，需要升级为存在性守卫命令。
    fn project_hooks_need_command_upgrade(&self, _project_path: &Path) -> Result<bool> {
        Ok(false)
    }

    /// 删除此 adapter 写入的用户级配置，返回实际变更的路径。
    fn cleanup_user_injections(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    /// 卸载时 `cleanup_user_injections` 之外还要回收的位置（备份文件、WSL 内的写入）。
    fn uninstall_residues(&self) -> Vec<UninstallResidue> {
        Vec::new()
    }

    /// 从指定的用户配置里摘除 CC-Panes 的条目，返回是否改动。
    /// 声明了 [`ResidueKind::ManagedConfig`](crate::ResidueKind::ManagedConfig) 的 adapter 必须实现。
    fn cleanup_user_config_at(&self, path: &Path) -> Result<bool> {
        Err(anyhow!(
            "{} cannot clean {}",
            self.info().id,
            path.display()
        ))
    }

    /// 删除此 adapter 写入的项目 hook，必须保留用户自定义条目。
    fn cleanup_project_hooks(&self, _project_path: &Path) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    /// 把 cc-pane 抽象事件映射为该 CLI 的原生 hook 绑定。
    ///
    /// 默认返回 `None`，表示该 CLI 不支持此事件（adapter 可按需 override）。
    /// 同步层在写配置时会跳过返回 `None` 的事件，并把 `unsupported_reason` 暴露给前端展示。
    fn map_cc_pane_event(&self, _event: &CcPaneEvent) -> Option<NativeHookBinding> {
        None
    }

    /// hook 在 stdout 返回 `{"terminalSequence": …}` 时，该 CLI 是否会把它写进终端。
    fn hook_stdout_writes_terminal(&self) -> bool {
        false
    }

    /// 订阅额度只能从 statusLine 的输入里拿到（issue #62）：本机启动时把 hook 路径经
    /// [`crate::CLAUDE_STATUSLINE_HOOK_OPTION`] 交给适配器。
    fn reports_quota_through_statusline(&self) -> bool {
        false
    }

    /// 把该 CLI 的 hook 载荷归一成标准字段：prompt、回复、转录路径、工具、错误类型（字段名各家不同）。
    ///
    /// 默认全空：没有核实过字段名的 CLI 不猜，调用方按「拿不到」处理。
    fn decode_hook(&self, _payload: &serde_json::Value) -> HookInfo {
        HookInfo::default()
    }

    /// 该 CLI 自己往终端写的状态协议（OSC 7501）；不会写的返回 `None`。
    fn terminal_state(&self) -> Option<TerminalStateProtocol> {
        None
    }

    /// 用户没设置过时，这个项目级 hook 是否默认开启。
    fn project_hook_default_enabled(&self, _hook_name: &str) -> bool {
        true
    }

    /// 当某个 cc-pane 事件不被支持时，给出原因（前端展示）。
    /// 默认 `None`，表示该 CLI 完全不支持 cc-pane 事件层。
    fn unsupported_cc_pane_event_reason(&self, _event: &CcPaneEvent) -> Option<&'static str> {
        None
    }

    /// 把 cc-pane ToolMatcher 翻译成该 CLI 原生 matcher 字符串。
    /// 默认 `None`（不支持工具 matcher 的细粒度翻译）。
    fn render_cc_pane_tool_matcher(&self, _matcher: &ToolMatcher) -> Option<String> {
        None
    }

    /// 环境检测（默认实现: which + --version，带 5s 超时）
    fn detect(&self) -> CliToolInfo {
        let mut info = self.info().clone();
        match resolve_executable(&info.executable) {
            Ok(path) => {
                info.installed = true;
                info.path = Some(path.to_string_lossy().into_owned());
                info.version = run_with_timeout(&path, &info.version_args, Duration::from_secs(5));
            }
            Err(_) => {
                info.installed = false;
            }
        }
        info.capabilities = Some(self.capabilities().clone());
        info
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
