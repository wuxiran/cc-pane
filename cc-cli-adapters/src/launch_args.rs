//! docs/124 launch 组：本机 / WSL / SSH 共用的启动参数构造。
//!
//! 每个适配器实现 [`CliToolAdapter::launch_args`]，只回答「传什么参数、设什么环境变量」。
//! 它是纯函数：不解析可执行文件、不读写文件、不读进程环境，所以所有平台都能编译和测试。
//! 三种运行时各自补上外层：
//! - 本机 `build_command` = `launch_args` + 写配置 + `resolve_launch`；
//! - WSL = `launch_args` + 登录 shell 前置脚本；
//! - SSH = `launch_args` + 远端 `exec`。
//!
//! 可执行名的唯一来源是 [`CliToolInfo::executable`](crate::CliToolInfo)（裸名），这里不重复。

use crate::{CliAdapterContext, CliProvider, CliToolAdapter};
use anyhow::Result;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchRuntime {
    Local,
    Wsl,
    Ssh,
}

/// 启动时可能被请求、但某个 CLI 或运行时做不到的选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOption {
    Resume,
    Fork,
    Prompt,
    SystemPrompt,
    Yolo,
    Model,
    Effort,
    Verbose,
    MaxTurns,
    ExtraArgs,
    ScreenMode,
    ReadOnly,
    Headless,
    /// 分层原生配置里的 Claude `settings` 片段（要落成 `--settings` 文件）。
    NativeSettings,
    /// 选中的供应商需要额外参数才生效（凭证环境变量不受影响，由调用方照常下发）。
    ProviderSelection,
    /// 工作空间启动时把项目目录加进工作区。
    ProjectDir,
}

impl LaunchOption {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resume => "resume",
            Self::Fork => "fork",
            Self::Prompt => "prompt",
            Self::SystemPrompt => "systemPrompt",
            Self::Yolo => "yolo",
            Self::Model => "model",
            Self::Effort => "effort",
            Self::Verbose => "verbose",
            Self::MaxTurns => "maxTurns",
            Self::ExtraArgs => "extraArgs",
            Self::ScreenMode => "screenMode",
            Self::ReadOnly => "readOnly",
            Self::Headless => "headless",
            Self::NativeSettings => "nativeSettings",
            Self::ProviderSelection => "providerSelection",
            Self::ProjectDir => "projectDir",
        }
    }
}

/// 用户在 CLI 自己的设置里选中的模型（由调用方读好传进来，`launch_args` 不读文件）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SelectedModel {
    /// 没读 / 读不到（WSL、SSH 的设置在另一台机器上）。
    #[default]
    Unknown,
    /// 没选过，用 CLI 的默认模型。
    CliDefault,
    Named(String),
}

/// [`CliToolAdapter::launch_args`] 的输入。**所有路径都必须已是目标运行时可见的形式**。
#[derive(Clone)]
pub struct LaunchArgsInput<'a> {
    pub runtime: LaunchRuntime,
    pub project_path: &'a str,
    pub workspace_path: Option<&'a str>,
    /// CLI 进程的启动目录；空 = 目标运行时的登录目录（不传目录参数）。
    pub launch_dir: &'a str,
    pub provider: Option<&'a CliProvider>,
    pub adapter_options: &'a HashMap<String, Value>,
    pub resume_id: Option<&'a str>,
    pub issued_session_id: Option<&'a str>,
    pub yolo_mode: bool,
    pub append_system_prompt: Option<&'a str>,
    pub initial_prompt: Option<&'a str>,
    /// 调用方写好的 Claude `--settings` 文件。
    pub settings_path: Option<String>,
    /// 调用方写好的 Claude `--mcp-config` 文件。
    pub mcp_config_path: Option<String>,
    /// Claude：只用 `--mcp-config` 里的 server。
    pub isolate_mcp: bool,
    /// Claude：项目是远程工作空间的占位目录，换掉碰本机文件 / 命令的内置工具。
    pub remote_workspace: bool,
    /// Gemini：本次允许连接的 server 名（逗号分隔）；None = 不限制。
    pub allowed_mcp_servers: Option<String>,
    /// Codex：MCP 注入的 `-c` 片段（端点随运行时不同，由调用方生成）。
    pub mcp_args: Vec<String>,
    /// Codex：MCP 隔离片段（要禁用的名字来自目标机器的配置，由调用方生成）。
    pub mcp_isolation_args: Vec<String>,
    /// 技能挂载参数的取值，形态由各适配器定义（插件根 / 技能目录 / staging）。
    pub skill_mounts: Vec<String>,
    pub selected_model: SelectedModel,
}

impl<'a> LaunchArgsInput<'a> {
    pub fn new(
        runtime: LaunchRuntime,
        project_path: &'a str,
        adapter_options: &'a HashMap<String, Value>,
    ) -> Self {
        Self {
            runtime,
            project_path,
            workspace_path: None,
            launch_dir: project_path,
            provider: None,
            adapter_options,
            resume_id: None,
            issued_session_id: None,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: None,
            settings_path: None,
            mcp_config_path: None,
            isolate_mcp: false,
            remote_workspace: false,
            allowed_mcp_servers: None,
            mcp_args: Vec::new(),
            mcp_isolation_args: Vec::new(),
            skill_mounts: Vec::new(),
            selected_model: SelectedModel::Unknown,
        }
    }

    /// 本机启动：路径原样可用。需要先落盘 / 读盘的字段由适配器补。
    pub fn local(ctx: &'a CliAdapterContext) -> Self {
        Self {
            workspace_path: ctx.workspace_path.as_deref(),
            launch_dir: ctx.launch_dir(),
            provider: ctx.provider.as_ref(),
            resume_id: ctx.resume_id.as_deref(),
            issued_session_id: ctx.issued_session_id.as_deref(),
            yolo_mode: ctx.yolo_mode,
            append_system_prompt: ctx.append_system_prompt.as_deref(),
            initial_prompt: ctx.initial_prompt.as_deref(),
            ..Self::new(
                LaunchRuntime::Local,
                &ctx.project_path,
                &ctx.adapter_options,
            )
        }
    }

    pub fn model_id(&self) -> Option<&'a str> {
        self.text_option(crate::MODEL_ID_OPTION)
    }

    fn text_option(&self, key: &str) -> Option<&'a str> {
        self.adapter_options
            .get(key)
            .and_then(Value::as_str)
            .and_then(nonblank)
    }

    fn flag_option(&self, key: &str) -> bool {
        self.adapter_options.get(key).and_then(Value::as_bool) == Some(true)
    }

    /// 本次启动是否真的请求了这个选项。
    pub fn requests(&self, option: LaunchOption) -> bool {
        let options = self.adapter_options;
        let present = |value: Option<&str>| value.and_then(nonblank).is_some();
        match option {
            LaunchOption::Resume => present(self.resume_id),
            LaunchOption::Fork => {
                !present(self.resume_id) && self.text_option("forkSessionId").is_some()
            }
            LaunchOption::Prompt => present(self.initial_prompt),
            LaunchOption::SystemPrompt => present(self.append_system_prompt),
            LaunchOption::Yolo => self.yolo_mode,
            LaunchOption::Model => self.model_id().is_some(),
            LaunchOption::Effort => crate::effort_from_options(options).is_some(),
            LaunchOption::Verbose => crate::verbose_from_options(options),
            LaunchOption::MaxTurns => crate::max_turns_from_options(options).is_some(),
            LaunchOption::ExtraArgs => !crate::extra_args_from_options(options).is_empty(),
            LaunchOption::ScreenMode => self.text_option("screenMode").is_some(),
            LaunchOption::ReadOnly => self.flag_option("readOnly"),
            LaunchOption::Headless => self.flag_option("print") || self.flag_option("headless"),
            LaunchOption::NativeSettings => options
                .get(crate::NATIVE_CLAUDE_SETTINGS_OPTION)
                .and_then(Value::as_object)
                .is_some_and(|settings| !settings.is_empty()),
            LaunchOption::ProviderSelection => self.provider.is_some(),
            LaunchOption::ProjectDir => self
                .workspace_path
                .and_then(nonblank)
                .is_some_and(|workspace| workspace != self.project_path.trim()),
        }
    }

    /// `unsupported` 里本次真的被请求的那些，按给出的顺序。
    pub fn dropped(&self, unsupported: &[LaunchOption]) -> Vec<&'static str> {
        unsupported
            .iter()
            .filter(|option| self.requests(**option))
            .map(|option| option.as_str())
            .collect()
    }
}

pub(crate) fn nonblank(value: &str) -> Option<&str> {
    Some(value.trim()).filter(|value| !value.is_empty())
}

/// 启动参数。`env` 可能含供应商凭证：不得写日志，也不得拼进命令行。
#[derive(Default, Clone, PartialEq, Eq)]
pub struct LaunchArgs {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// 请求了、但这个 CLI 或运行时做不到的选项。
    pub dropped: Vec<&'static str>,
}

impl std::fmt::Debug for LaunchArgs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LaunchArgs")
            .field("args", &crate::redact_args_for_log(&self.args))
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// 生成启动参数，并把做不到的选项记进日志。三种运行时都从这里进。
pub fn build_launch_args(
    adapter: &dyn CliToolAdapter,
    session_id: &str,
    input: &LaunchArgsInput<'_>,
) -> Result<LaunchArgs> {
    let launch = adapter.launch_args(input)?;
    if !launch.dropped.is_empty() {
        warn!(
            session_id = %session_id,
            cli = %adapter.info().id,
            runtime = ?input.runtime,
            dropped = ?launch.dropped,
            "launch options not supported here were dropped"
        );
    }
    Ok(launch)
}

pub(crate) fn push_flag(args: &mut Vec<String>, flag: &str, value: impl Into<String>) {
    args.push(flag.to_string());
    args.push(value.into());
}

pub(crate) fn push_model(args: &mut Vec<String>, input: &LaunchArgsInput<'_>) {
    if let Some(model) = input.model_id() {
        push_flag(args, "--model", model);
    }
}

#[cfg(test)]
#[path = "launch_args_tests.rs"]
mod tests;
