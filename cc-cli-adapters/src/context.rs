//! 构建命令的上下文，以及基于它的可执行文件解析

use crate::{
    normalize_cli_command, resolve_executable, rewrite_windows_npm_shim, CliProvider,
    RemoteMcpSpec, LAUNCH_CWD_OPTION, MODEL_ID_OPTION, REGISTERED_ROOTS_OPTION,
    SESSION_HOME_OPTION,
};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// 构建命令的上下文（扁平字段，避免依赖主 crate 类型）
#[derive(Clone)]
pub struct CliAdapterContext {
    pub session_id: String,
    pub project_path: String,
    pub workspace_path: Option<String>,
    pub provider: Option<CliProvider>,
    /// Optional executable override from CC-Panes settings. This replaces only
    /// the executable used to launch the adapter; the adapter still owns args.
    pub executable_override: Option<String>,
    /// Per-launch adapter options keyed by CLI tool specific option names.
    pub adapter_options: HashMap<String, serde_json::Value>,
    pub resume_id: Option<String>,
    /// CC-Panes 预先发号的会话 id（仅新会话）。Claude 通过 `--session-id` 使用，
    /// 使 resume id 在启动前即确定，替代事后扫目录反查。
    pub issued_session_id: Option<String>,
    /// 关掉本次启动的全部 MCP 注入（ccpanes + 共享 + 工作空间层）。
    pub skip_mcp: bool,
    /// 只关掉 ccpanes 内置 MCP（启动档 `include_ccpanes_mcp=false`）；共享与工作空间层
    /// 照常注入。`skip_mcp=true` 时本字段无意义。
    pub skip_ccpanes_mcp: bool,
    /// 本次启动是否启用 YOLO 模式（绕过 CLI 权限确认/沙箱提示）。
    pub yolo_mode: bool,
    pub append_system_prompt: Option<String>,
    /// 初始用户 prompt（作为 CLI 位置参数传递，显示为首条用户消息）
    pub initial_prompt: Option<String>,
    /// Orchestrator HTTP 端口
    pub orchestrator_port: Option<u16>,
    /// Orchestrator Bearer Token
    pub orchestrator_token: Option<String>,
    /// 本次启动的 launch_id（用于在 MCP URL 上附带 caller 身份，
    /// 让 Orchestrator 自动识别"是哪个 Claude 在调用 launch_task"）。
    pub launch_id: Option<String>,
    /// 数据目录（用于写入 MCP 配置文件等）
    pub data_dir: PathBuf,
    /// 共享 MCP Server URL 映射（name → http url）
    /// 非空时 generate_mcp_config 会跳过同名 stdio 配置并注入 HTTP 版本
    #[allow(dead_code)]
    pub shared_mcp_urls: HashMap<String, String>,
    /// 共享 MCP Server 的原始 stdio 定义（name → `{command,args,env}`，Claude 条目形状），
    /// 与 `shared_mcp_urls` 同名集合。只认 stdio 的 CLI（jcode）用它绕过 HTTP 桥
    /// 直接注入源命令；HTTP 型共享服务器没有 stdio 源，不在此表中（docs/104）。
    pub shared_mcp_stdio: BTreeMap<String, serde_json::Value>,
    /// `shared_mcp_urls` 里哪些是远程 MCP，以及它们的传输方式和请求头
    pub shared_mcp_remote: BTreeMap<String, RemoteMcpSpec>,
    /// 改由 `ccpanes-hub` 代理的共享服务器名（docs/113，启动档 Hub 投递）。非空时 adapter
    /// 不再加载用户全局配置里同名的那份，否则同一组工具会和 hub 并排出现两次。
    pub hub_covered_mcp_servers: Vec<String>,
    /// 运行配置允许保留的 MCP server id。
    /// Codex 需要这个列表来禁用用户 config.toml 中未被本次运行配置选中的 MCP。
    #[allow(dead_code)]
    pub allowed_mcp_server_ids: Vec<String>,
    /// 为 true 时，Codex 启动会把 config.toml 里不在 allowed_mcp_server_ids 的 MCP
    /// 通过 per-launch override 显式 disabled，避免运行配置筛选后仍继承用户全局 MCP。
    #[allow(dead_code)]
    pub disable_unlisted_mcp_servers: bool,
    /// 本次会话要挂载的 CC-Panes 内置 skill 根目录（通常是
    /// `<data_dir>/skills/builtin`）。**按会话挂载，绝不写用户的 CLI Home**：
    /// - Claude：每个路径转成一个 `--plugin-dir`
    /// - Codex：逐个技能链接进启动目录的 `.agents/skills/<name>`（[`project_skills`](crate::project_skills)）
    ///
    /// 为空表示本次不挂载任何内置 skill（`LaunchProfileSkillMode::Disabled`），
    /// 此时各 adapter 必须**完全不碰**用户的 skill 配置。
    pub skill_mount_paths: Vec<String>,
    /// 工作空间层 + 项目覆盖层合并后的 MCP server（docs/98 workspace-first），
    /// Claude 原生 `mcpServers` 条目形状（stdio `{command,args,env}` 或 `{type:"http",url}`）。
    /// **按会话注入**：Claude 合进 per-session `--mcp-config`，Codex 展开成
    /// `-c mcp_servers.<name>.*`；不支持启动期注入的 CLI 忽略。
    /// `disable_unlisted_mcp_servers` 为 true 时只注入 `allowed_mcp_server_ids` 里的名字。
    pub workspace_mcp_servers: BTreeMap<String, serde_json::Value>,
}

impl CliAdapterContext {
    /// ccpanes 内置 MCP 本次是否要注入（`skip_mcp` 与 `skip_ccpanes_mcp` 任一为真即不注入）。
    pub fn wants_ccpanes_mcp(&self) -> bool {
        !self.skip_mcp && !self.skip_ccpanes_mcp
    }

    /// Workspace-layer servers that pass this launch's MCP policy.
    pub fn allowed_workspace_mcp_servers(
        &self,
    ) -> impl Iterator<Item = (&String, &serde_json::Value)> {
        self.workspace_mcp_servers.iter().filter(move |(name, _)| {
            !self.disable_unlisted_mcp_servers || self.allowed_mcp_server_ids.contains(name)
        })
    }

    /// CLI 进程真正的启动目录，与终端服务的取法一致：显式 launch cwd
    /// （[`LAUNCH_CWD_OPTION`]）→ 工作空间路径 → 项目路径。从 cwd 读项目级配置的 CLI
    /// （gemini `.gemini/settings.json`、grok `.grok/config.toml` 等）要把文件写在这里，
    /// 而不是 `project_path`（工作空间启动时两者不同）。
    /// 允许写项目级 MCP 文件的根目录：终端服务经 [`REGISTERED_ROOTS_OPTION`] 传入（工作空间
    /// 根 + 其中的项目 + 本次的项目路径）；没传时（测试 / 其它调用方）退回项目路径与工作空间路径。
    pub fn registered_roots(&self) -> Vec<std::path::PathBuf> {
        let from_option: Option<Vec<std::path::PathBuf>> = self
            .adapter_options
            .get(REGISTERED_ROOTS_OPTION)
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                    .map(std::path::PathBuf::from)
                    .collect()
            });
        from_option.unwrap_or_else(|| {
            [
                Some(self.project_path.as_str()),
                self.workspace_path.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from)
            .collect()
        })
    }

    pub fn launch_dir(&self) -> &str {
        let non_empty = |value: &str| -> bool { !value.trim().is_empty() };
        self.adapter_options
            .get(LAUNCH_CWD_OPTION)
            .and_then(serde_json::Value::as_str)
            .filter(|value| non_empty(value))
            .or(self
                .workspace_path
                .as_deref()
                .filter(|value| non_empty(value)))
            .unwrap_or(&self.project_path)
            .trim()
    }
}

impl CliAdapterContext {
    /// 这次会话用的登录账号目录（供应商解析层按账号和目标 CLI 给出的 `config_dir`）。
    ///
    /// 有值时，适配器找 CLI 主目录（配置、信任、用户级 MCP）一律以它为准，而不是读
    /// CC-Panes 进程自己的环境变量。指向文件的旧用法（ccswitch 的 JSON 配置）不算目录。
    pub fn login_account_dir(&self) -> Option<PathBuf> {
        let dir = self.provider.as_ref()?.config_dir.as_deref()?.trim();
        if dir.is_empty() {
            return None;
        }
        let path = PathBuf::from(dir);
        (!path.is_file()).then_some(path)
    }

    /// 这次会话的 CLI 主目录：会话环境变量里指定的（见 [`SESSION_HOME_OPTION`]）优先于登录账号目录。
    pub fn session_home_dir(&self) -> Option<PathBuf> {
        self.adapter_options
            .get(SESSION_HOME_OPTION)
            .and_then(serde_json::Value::as_str)
            .map(PathBuf::from)
            .or_else(|| self.login_account_dir())
    }

    pub fn model_id(&self) -> Option<&str> {
        self.adapter_options
            .get(MODEL_ID_OPTION)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    /// Provider 模型配置的 `contextSize` 字符串（`"1m"` / `"200k"` / `"500k"` 等）。
    /// 配合 `__ccpanesModelId` 一起用于 claude.rs managed_settings 拼 `[<size>]` 后缀。
    /// 空 / `"200k"`（默认）/ `"custom"` 都不拼后缀——与 ccpanel `apply_context_size_suffix` 对齐。
    pub fn context_size(&self) -> Option<String> {
        self.adapter_options
            .get("__ccpanesContextSize")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }

    pub fn command_override(&self) -> Option<&str> {
        self.executable_override
            .as_deref()
            .map(normalize_cli_command)
            .filter(|value| !value.is_empty())
    }

    /// 覆盖值是**裸命令名**（不含路径分隔符）时，仍需按 PATHEXT 解析成真实可执行路径。
    ///
    /// `[cliLaunchers.overrides.claude] command = "claude"` 这种写法是合法配置，
    /// 但直接拿去 spawn 会命中 npm 的无扩展名 sh shim，报
    /// `os error 193: 不是有效的 Win32 应用程序`（实测 dev 侧就是这样坏的）。
    /// 覆盖值若已是路径（绝对或含分隔符），说明用户指名道姓，原样透传不改写。
    pub fn resolved_override_public(&self) -> Option<String> {
        self.resolved_override()
    }

    fn resolved_override(&self) -> Option<String> {
        let raw = self.command_override()?;
        let looks_like_path =
            raw.contains('/') || raw.contains('\\') || Path::new(raw).is_absolute();
        if looks_like_path {
            return Some(raw.to_string());
        }
        match resolve_executable(raw) {
            Ok(path) => Some(path.to_string_lossy().into_owned()),
            // 解析不出来就退回原值，让 spawn 去报错——不要在这里吞掉用户配置
            Err(_) => Some(raw.to_string()),
        }
    }

    pub fn resolve_command(&self, executable: &str) -> Result<String> {
        if let Some(command) = self.resolved_override() {
            return Ok(command);
        }
        resolve_executable(executable).map(|path| path.to_string_lossy().into_owned())
    }

    /// 解析可执行文件并在 Windows 上把 npm `.cmd`/`.bat` shim 改写为可被 PTY
    /// (`CreateProcess`) 直接启动的命令。
    ///
    /// PTY 在 Windows 上通过 `CreateProcess` 拉起进程，无法直接执行 `.cmd`/`.bat`
    /// 批处理文件——而 npm 全局安装的 CLI（opencode/gemini/kimi/crush/cursor 等）
    /// 解析出来的正是 `.cmd` shim。此方法负责把 `.cmd` 改写为 `node <entry>` 形式。
    ///
    /// 用户显式 override 也必须经过 Windows npm shim 改写；绝对路径和裸命令都可能指向
    /// `.cmd`/`.bat`，而 ConPTY 的 CreateProcess 不能直接启动批处理文件。
    pub fn resolve_launch(
        &self,
        executable: &str,
        args: Vec<String>,
    ) -> Result<(String, Vec<String>)> {
        let command = if let Some(command) = self.resolved_override() {
            command
        } else {
            resolve_executable(executable)?
                .to_string_lossy()
                .into_owned()
        };
        Ok(rewrite_windows_npm_shim(command, args))
    }

    /// 按优先级解析可执行名：用户 override 永远优先；否则依次尝试
    /// `executables`，第一个能解析的胜出。用于 `cursor-agent` → `agent` 这类
    /// 同 CLI 多入口。
    pub fn resolve_launch_first_of(
        &self,
        executables: &[&str],
        args: Vec<String>,
    ) -> Result<(String, Vec<String>)> {
        if let Some(command) = self.resolved_override() {
            return Ok(rewrite_windows_npm_shim(command, args));
        }
        let mut last_err: Option<anyhow::Error> = None;
        for name in executables {
            match resolve_executable(name) {
                Ok(path) => {
                    return Ok(rewrite_windows_npm_shim(
                        path.to_string_lossy().into_owned(),
                        args,
                    ));
                }
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err
            .unwrap_or_else(|| anyhow::anyhow!("CLI not found; tried: {}", executables.join(", "))))
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
