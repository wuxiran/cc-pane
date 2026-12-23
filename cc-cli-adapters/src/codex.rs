//! Codex CLI 适配器

mod config_overrides;
mod descriptor;
mod hooks;
mod mcp_overrides;
mod migration;
mod skills;
mod trust;
mod wsl_trust;

pub(crate) use self::descriptor::DESCRIPTOR;

use self::hooks::{HOOK_BINARY_NAME, HOOK_DEFS, LEGACY_HOOK_BINARY_NAME};
use crate::launch_args::{
    build_launch_args, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    is_guarded_hook_command, CcPaneEvent, CliAdapterContext, CliCommandResult, CliDescriptor,
    CliToolAdapter, CliToolCapabilities, CliToolInfo, NativeHookBinding, ProjectHookDefinition,
    ProjectHookStatus, ToolKind, ToolMatcher,
};
use anyhow::Result;
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};
use tracing::info;

const CC_PANE_EVENT_UNSUPPORTED: &str =
    "Codex CLI does not expose this hook event yet. Only SessionStart and PostToolUse are usable.";

pub struct CodexAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl CodexAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: true,
                supports_mcp: true,
                supports_system_prompt: true,
                supports_workspace: true,
                supports_project_hooks: true,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // effort → `-c model_reasoning_effort`；codex 无 verbose/maxTurns 对应项
                supports_effort_option: true,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec!["open_ai".into()],
            },
        }
    }

    /// 这次会话的 `CODEX_HOME`——全适配器只有这一个出处。
    ///
    /// 会话用了登录账号时是账号目录（子进程的 `CODEX_HOME` 环境变量也由供应商解析层设成
    /// 同一个目录）；否则是 CC-Panes 进程环境里的 `CODEX_HOME` 或 `~/.codex`。适配器自己
    /// 从不往子进程环境里写 `CODEX_HOME`，所以不会出现两个互相覆盖的值。
    fn codex_home(ctx: &CliAdapterContext) -> Option<PathBuf> {
        ctx.login_account_dir().or_else(Self::real_codex_home)
    }

    /// 没有登录账号时的 `CODEX_HOME`（进程环境或 `~/.codex`）。只用于与会话无关的一次性迁移。
    fn real_codex_home() -> Option<PathBuf> {
        env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
    }
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_codex_user_mcp(content: &str) -> Result<Vec<crate::discovery::UserMcpServer>, String> {
    use crate::discovery::{parse_user_mcp, UserMcpDialect, UserMcpFormat};
    parse_user_mcp(
        content,
        &UserMcpDialect {
            format: UserMcpFormat::Toml,
            servers_keys: &["mcp_servers"],
            url_keys: &[("url", "http")],
            header_keys: &["http_headers"],
        },
    )
}

impl CliToolAdapter for CodexAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn cleanup_user_injections(&self) -> Result<Vec<PathBuf>> {
        let Some(home) = Self::real_codex_home() else {
            return Ok(Vec::new());
        };
        let path = home.join("config.toml");
        if Self::remove_ccpanes_injections_at(&path)? {
            Ok(vec![path])
        } else {
            Ok(Vec::new())
        }
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$CODEX_HOME/skills`（默认 `~/.codex/skills`；0.177.4 `codex debug prompt-input` 实测）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        Self::real_codex_home().map(|home| home.join("skills"))
    }

    /// 只读 `.agents/skills`，不读 `.codex/skills`（0.169.0 实测，docs/110 批 5）。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".agents/skills"]
    }

    /// `$CODEX_HOME/config.toml` 的 `[mcp_servers.<name>]`，请求头键是 `http_headers`。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            Self::real_codex_home().map(|home| home.join("config.toml")),
            parse_codex_user_mcp,
        )
    }

    /// thread-id 写进终端标题（`tui.terminal_title`）；升版曾让标题链路失灵（docs/45），
    /// 所以扫 rollout 兜底。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::TerminalTitle {
            fallback: crate::SessionScan {
                store: crate::SessionStore::CodexRollouts,
                runtimes: crate::ResumeIdRuntimes::LOCAL_AND_WSL,
            },
        }
    }

    /// 只有 YOLO 启动才信任启动目录；不理会「已登记目录」。
    fn prepare_trust(&self, request: &crate::TrustRequest<'_>) {
        match request {
            crate::TrustRequest::Wsl {
                wsl_path,
                distro,
                project_cwd,
                yolo_mode,
            } => Self::ensure_yolo_wsl_project_trust(wsl_path, distro, project_cwd, *yolo_mode),
            crate::TrustRequest::RegisteredLocal { .. } => {}
        }
    }

    /// WSL 侧的 trust 与技能写在发行版内的 `$CODEX_HOME`，注入面与清理面必须对称。
    fn uninstall_residues(&self) -> Vec<crate::UninstallResidue> {
        use crate::{ResidueBase, ResidueKind, UninstallResidue};
        const WSL_HOME: ResidueBase = ResidueBase::WslCliHome {
            env: "CODEX_HOME",
            default_dir: ".codex",
        };
        vec![
            UninstallResidue::host_recorded_backup(".codex/config.toml.bak"),
            UninstallResidue::wsl(WSL_HOME, "config.toml", ResidueKind::ManagedConfig),
            UninstallResidue::wsl(WSL_HOME, "skills", ResidueKind::SkillsRoot),
        ]
    }

    /// 与宿主 `cleanup_user_injections` 同口径，`path` 可以是 `\\wsl.localhost\...` UNC。
    fn cleanup_user_config_at(&self, path: &Path) -> Result<bool> {
        Self::remove_ccpanes_injections_at(path)
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：每次启动 `-c mcp_servers.*`；隔离用 `enabled=false` 显式禁用；不支持 SSE。
    /// - 技能：逐个链接进启动目录的 `.agents/skills/<name>`（收据 + exclude + 租约，§7 #1）。
    ///   WSL 下技能链接进 guest 的 `~/.codex/skills`（Full），MCP 只进 HTTP 型（Partial）。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::SessionFlag,
                ctl_proxy: true,
                shared: true,
                workspace: true,
                transports: vec![McpTransport::StdioBridge, McpTransport::Http],
                remote_headers: true,
                isolation: McpIsolation::Full,
                launch_identity: true,
                hub: true,
            },
            skills: SkillsInjection {
                mount: SkillMount::ProjectFile,
                prompt_fallback: false,
                native_sources: vec![NativeSkillSource::Codex],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::Partial,
                    skills: RuntimeSupport::Full,
                    native_mcp_entries: false,
                },
                ssh: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::None,
                    skills: RuntimeSupport::None,
                    native_mcp_entries: false,
                },
            },
        }
    }

    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".codex").join("skills"))
    }

    fn project_hooks(&self) -> Vec<ProjectHookDefinition> {
        HOOK_DEFS
            .iter()
            .map(|def| ProjectHookDefinition {
                name: def.name.to_string(),
                label: def.label.to_string(),
            })
            .collect()
    }

    fn get_project_hook_statuses(&self, project_path: &Path) -> Result<Vec<ProjectHookStatus>> {
        if let Some(reason) = Self::project_unsupported_reason(project_path) {
            return Ok(Self::unsupported_statuses(&reason));
        }

        let hooks_json = Self::read_hooks_json(project_path)?;
        Ok(HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: if def.supported {
                    Self::hook_enabled_in_json(&hooks_json, def)
                } else {
                    false
                },
                supported: def.supported,
                reason: def.reason.map(ToOwned::to_owned),
            })
            .collect())
    }

    fn sync_project_hooks(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        self.sync_project_hooks_inner(project_path, hook_binary_path, desired, false)
    }

    fn project_hooks_need_command_upgrade(&self, project_path: &Path) -> Result<bool> {
        let hooks_path = Self::hooks_path(project_path);
        if !hooks_path.exists() {
            return Ok(false);
        }

        let hooks_json = Self::read_hooks_json(project_path)?;
        Ok(hooks_json
            .get("hooks")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flat_map(|hooks| hooks.values())
            .filter_map(serde_json::Value::as_array)
            .flatten()
            .filter_map(|entry| entry.get("hooks").and_then(serde_json::Value::as_array))
            .flatten()
            .filter_map(|hook| hook.get("command").and_then(serde_json::Value::as_str))
            .any(|command| {
                (command.contains(HOOK_BINARY_NAME) || command.contains(LEGACY_HOOK_BINARY_NAME))
                    && !is_guarded_hook_command(command)
            }))
    }

    fn cleanup_project_hooks(&self, project_path: &Path) -> Result<Vec<PathBuf>> {
        let hooks_path = Self::hooks_path(project_path);
        if !hooks_path.exists() {
            return Ok(Vec::new());
        }

        let mut hooks_json = Self::read_hooks_json(project_path)?;
        let Some(hooks_obj) = hooks_json
            .as_object_mut()
            .and_then(|root| root.get_mut("hooks"))
            .and_then(serde_json::Value::as_object_mut)
        else {
            return Ok(Vec::new());
        };

        let mut changed = false;
        for entries in hooks_obj
            .values_mut()
            .filter_map(serde_json::Value::as_array_mut)
        {
            let old_len = entries.len();
            entries.retain(|entry| !Self::is_ccpanes_hook_entry(entry));
            changed |= entries.len() != old_len;
        }
        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });

        if !changed {
            return Ok(Vec::new());
        }
        Self::write_hooks_json(project_path, &hooks_json)?;
        Ok(vec![hooks_path])
    }

    /// 三种运行时的差异只有四处：
    /// - MCP 与隔离片段由调用方生成（端点、要禁用的名字随机器不同）；
    /// - SSH 非 YOLO 用 `--full-auto`（自动批准但仍受沙箱约束），YOLO 换成绕过审批与沙箱的
    ///   参数——后者已蕴含 full-auto，有意不叠加；
    /// - SSH 不注入标题 / 屏幕模式 / 轻量覆盖，沿用远端自己的 TUI 设置；
    /// - `-C`：WSL 总是传启动目录，本机只有 fork 时传。
    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let options = input.adapter_options;
        let ssh = input.runtime == LaunchRuntime::Ssh;
        let mut args = Vec::new();
        let mut env = HashMap::new();

        if ssh && input.yolo_mode {
            Self::push_yolo_mode_arg(&mut args);
        } else if ssh {
            args.push("--full-auto".to_string());
        }
        push_model(&mut args, input);
        Self::push_provider_overrides(&mut args, &mut env, input.provider);
        // 分层原生配置（中转站片段 ← 运行配置片段，已在 core 深合并并拍平成叶子）。
        // 托管键（路由 / MCP / model / effort / yolo）不会出现在这里，由下面各自注入。
        args.extend(crate::native_codex_config_args(options));
        args.extend(input.mcp_args.iter().cloned());
        if let Some(prompt) = input.append_system_prompt {
            Self::push_developer_instructions_override(&mut args, prompt);
        }
        args.extend(input.mcp_isolation_args.iter().cloned());

        if !ssh {
            // 标题带 thread-id：resume 与新会话都注入（resume 后活跃线程 id 同样经标题回报）
            Self::push_terminal_title_override(&mut args);
            // 屏幕模式：托管会话默认 fullscreen，`adapterOptions.screenMode` 可覆盖
            Self::push_screen_mode_override(&mut args, options);
            // 轻量 / 低配（[performance] 经 options 下发；缺键不注入）
            Self::push_tui_perf_overrides(&mut args, options);
        }
        // effort → `-c model_reasoning_effort=<v>`（max 映射 xhigh）。
        // `-c` 是全局 flag，必须在 resume 子命令之前。
        if let Some(effort) = crate::effort_from_options(options)
            .and_then(|effort| crate::codex_reasoning_effort(&effort))
        {
            push_flag(&mut args, "-c", format!("model_reasoning_effort={effort}"));
        }
        // 恢复会话时不弹启动更新菜单：它会挡在会话前面等人选，一次恢复多个会话就全卡住。
        // 新会话照常提示，用户仍能看到更新。
        if input.resume_id.is_some() {
            push_flag(&mut args, "-c", "check_for_update_on_startup=false");
        }
        if input.yolo_mode && !ssh {
            Self::push_yolo_mode_arg(&mut args);
        }
        // extraArgs 追加在 resume 子命令 / positional prompt 之前
        args.extend(crate::extra_args_from_options(options));

        let forks = crate::fork_source(options, input.resume_id)?.is_some();
        match input.runtime {
            LaunchRuntime::Local if forks => {
                let cwd = options
                    .get("forkCwd")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(input.workspace_path.unwrap_or(input.project_path));
                push_flag(&mut args, "-C", cwd);
            }
            LaunchRuntime::Wsl if !input.launch_dir.is_empty() => {
                push_flag(&mut args, "-C", input.launch_dir);
            }
            LaunchRuntime::Local | LaunchRuntime::Wsl | LaunchRuntime::Ssh => {}
        }
        crate::push_codex_session_args(&mut args, options, input.resume_id)?;
        // [PROMPT] 位置参数（必须在所有 --option 之后）
        args.extend(input.initial_prompt.map(str::to_string));

        let mut unsupported = vec![LaunchOption::Verbose, LaunchOption::MaxTurns];
        if ssh {
            unsupported.push(LaunchOption::ScreenMode);
        }
        Ok(LaunchArgs {
            args,
            env: env.into_iter().collect(),
            dropped: input.dropped(&unsupported),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        // 不隔离 CODEX_HOME：Codex 直接使用真实 ~/.codex（与 Claude 一致），
        // 这样 `codex resume <id>` 能命中真实 sessions、ccswitch 换 provider 后历史不丢。
        // MCP 隔离改由 per-launch `-c` override 完成（见下），无需复制/sanitize home。
        // 一次性把历史遗留的隔离会话救回真实 home（带 marker，幂等、best-effort）。
        Self::migrate_legacy_isolated_sessions();
        Self::migrate_stale_global_ccpanes_mcp_config(&ctx.data_dir);
        Self::ensure_yolo_local_project_trust(ctx);

        let mut input = LaunchArgsInput::local(ctx);
        // MCP 注入使用 Codex 的 per-launch -c override，避免写入用户全局 config.toml。
        if ctx.skip_mcp {
            info!(
                session_id = %ctx.session_id,
                "codex: skip_mcp=true, skipping Codex MCP overrides"
            );
            Self::push_mcp_enabled_override(&mut input.mcp_args, "ccpanes", false);
        } else {
            self.push_mcp_overrides(&mut input.mcp_args, ctx);
        }
        Self::push_mcp_isolation_overrides(&mut input.mcp_isolation_args, ctx);

        // CC-Panes 技能（内置 + 工作空间）：链接进启动目录的 `.agents/skills/`，不写 ~/.codex
        Self::link_project_skills(ctx);

        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let (command, args) = ctx.resolve_launch(&self.info.executable, launch.args)?;
        let env_inject = launch.env.into_iter().collect();

        info!(
            session_id = %ctx.session_id,
            command = %command,
            resume_id = ?ctx.resume_id,
            args = ?crate::redact_args_for_log(&args),
            "codex: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject,
        })
    }

    // ============ cc-pane 抽象事件映射 ============
    //
    // 只映射实测过载荷的事件（0.177.4），其余返回 None，由前端展示 unsupported_reason。

    fn terminal_state(&self) -> Option<crate::TerminalStateProtocol> {
        Some(crate::TerminalStateProtocol {
            app: "codex",
            accepts_untagged: false,
        })
    }

    fn project_hook_default_enabled(&self, hook_name: &str) -> bool {
        HOOK_DEFS
            .iter()
            .find(|def| def.name == hook_name)
            .is_none_or(|def| def.default_enabled)
    }

    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        use crate::hook_turn::text_field;
        crate::HookInfo {
            prompt: text_field(payload, &["prompt"]),
            prompt_id: None,
            transcript_path: text_field(payload, &["transcript_path"]),
            last_reply: text_field(payload, &["last_assistant_message"]),
            ..crate::HookInfo::default()
        }
        .with_claude_style_tool(payload)
    }

    fn map_cc_pane_event(&self, event: &CcPaneEvent) -> Option<NativeHookBinding> {
        match event {
            CcPaneEvent::SessionInit => {
                Some(NativeHookBinding::new("SessionStart", Some("startup"), 10))
            }
            CcPaneEvent::SessionResume => {
                Some(NativeHookBinding::new("SessionStart", Some("resume"), 10))
            }
            CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
                "PostToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                5,
            )),
            CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("UserPromptSubmit", None, 5)),
            CcPaneEvent::TurnEnd => Some(NativeHookBinding::new("Stop", None, 5)),
            _ => None,
        }
    }

    fn unsupported_cc_pane_event_reason(&self, event: &CcPaneEvent) -> Option<&'static str> {
        match event {
            CcPaneEvent::SessionInit
            | CcPaneEvent::SessionResume
            | CcPaneEvent::ToolAfter(_)
            | CcPaneEvent::PromptBefore
            | CcPaneEvent::TurnEnd => None,
            _ => Some(CC_PANE_EVENT_UNSUPPORTED),
        }
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &ToolMatcher) -> Option<String> {
        // Codex matcher 与 Claude 类似（精确匹配 / `|` 分隔），细粒度 path_glob /
        // bash_cmd_prefix 留给 hook 子命令在 stdin 解析阶段判断。
        let tool_str = match matcher.tool {
            ToolKind::Any => return None,
            ToolKind::Bash => "Bash",
            ToolKind::Write => "Write",
            ToolKind::Edit => "Edit",
            ToolKind::Read => "Read",
            ToolKind::Custom => return None,
        };
        Some(tool_str.to_string())
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
