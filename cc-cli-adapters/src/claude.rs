//! Claude Code CLI 适配器

mod descriptor;
mod executable;
mod hooks;
mod mcp_config;
mod provider_settings;
mod statusline;

pub use self::descriptor::CLAUDE_ACP_PACKAGE;
pub(crate) use self::descriptor::DESCRIPTOR;

use self::hooks::{HOOK_BINARY_NAME, HOOK_DEFS, LEGACY_HOOK_BINARY_NAME};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
};
use crate::{
    is_current_hook_command, CcPaneEvent, CliAdapterContext, CliCommandResult, CliDescriptor,
    CliToolAdapter, CliToolCapabilities, CliToolInfo, NativeHookBinding,
    PermissionRequestCapability, PermissionRequestValidationError, ProjectHookDefinition,
    ProjectHookStatus, StructuredPermissionRequest, ToolKind, ToolMatcher,
};
use anyhow::{anyhow, Result};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

pub struct ClaudeAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

fn validated_permission_string(payload: &serde_json::Value, key: &str) -> Option<String> {
    let value = payload.get(key)?.as_str()?;
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed != value {
        return None;
    }
    Some(value.to_string())
}

impl ClaudeAdapter {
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
                supports_issued_session_id: true,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                // effort 经 MAX_THINKING_TOKENS env 注入；verbose/maxTurns 有原生 flag
                supports_effort_option: true,
                supports_verbose_option: true,
                supports_max_turns_option: true,
                compatible_provider_types: vec![
                    "anthropic".into(),
                    "bedrock".into(),
                    "vertex".into(),
                    "proxy".into(),
                    "config_profile".into(),
                ],
            },
        }
    }

    fn push_yolo_mode_arg(args: &mut Vec<String>) {
        args.push("--dangerously-skip-permissions".to_string());
    }
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliToolAdapter for ClaudeAdapter {
    /// `--resume <id>` 只找 `$CLAUDE_CONFIG_DIR/projects/*/<id>.jsonl`，没有就报 `No conversation found`。
    fn resume_needs_local_transcript(&self) -> bool {
        true
    }

    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `$CLAUDE_CONFIG_DIR/skills`（默认 `~/.claude/skills`，code.claude.com/docs/en/env-vars、skills）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        crate::discovery::env_or_home("CLAUDE_CONFIG_DIR", ".claude")
            .map(|home| home.join("skills"))
    }

    /// 不读 `.agents/skills`（docs/110 §3）。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[".claude/skills"]
    }

    /// `.claude.json` 顶层 `mcpServers`（用户级）。设了 `CLAUDE_CONFIG_DIR` 时文件在那个目录里
    /// （2.1.x 实测 `claude mcp list`），否则是 `~/.claude.json`，不在 `~/.claude/` 下。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        let path = Self::global_claude_config_path_for(
            crate::discovery::env_dir("CLAUDE_CONFIG_DIR"),
            dirs::home_dir(),
        );
        crate::discovery::UserMcpConfig::at(path, crate::discovery::parse_claude_shape)
    }

    fn reports_quota_through_statusline(&self) -> bool {
        true
    }

    fn trusts_registered_directories(&self) -> bool {
        true
    }

    /// 只信任用户登记过的目录；YOLO 与 WSL 启动都不写信任。
    fn prepare_trust(&self, request: &crate::TrustRequest<'_>) {
        match request {
            crate::TrustRequest::RegisteredLocal {
                home,
                launch_dirs,
                registered_dirs,
                config_dirs,
            } => {
                let config_dirs: Vec<PathBuf> = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(PathBuf::from)
                    .into_iter()
                    .chain(config_dirs.iter().cloned())
                    .collect();
                crate::claude_trust::trust_registered(
                    home,
                    launch_dirs,
                    registered_dirs,
                    &config_dirs,
                );
            }
            crate::TrustRequest::Wsl { .. } => {}
        }
    }

    /// WSL 启动脚本把命令同步到发行版内的 `~/.claude/commands/ccpanes`。
    fn uninstall_residues(&self) -> Vec<crate::UninstallResidue> {
        use crate::{ResidueBase, ResidueKind, UninstallResidue};
        vec![
            UninstallResidue::host_backup(".claude.json.ccpanes.bak"),
            UninstallResidue::wsl(
                ResidueBase::Home,
                ".claude/commands",
                ResidueKind::CommandsRoot,
            ),
        ]
    }

    /// docs/110 批 0：当前代码的真实注入面（不是目标形态），守卫见 tests/injection_profile_honesty.rs。
    /// - MCP：每会话 `--mcp-config`；隔离时加 `--strict-mcp-config`，且只合并启动档允许的
    ///   `~/.claude.json` server（docs/110 批 3）。
    /// - WSL：只进 HTTP 型工作空间层，远程不带请求头（Partial）；技能经 /mnt `--plugin-dir`。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: McpInjection {
                ccpanes: McpChannel::SessionFile,
                ctl_proxy: true,
                shared: true,
                workspace: true,
                transports: vec![
                    McpTransport::StdioBridge,
                    McpTransport::Http,
                    McpTransport::Sse,
                ],
                remote_headers: true,
                isolation: McpIsolation::Full,
                launch_identity: true,
                hub: true,
            },
            skills: SkillsInjection {
                mount: SkillMount::PluginDir,
                prompt_fallback: false,
                native_sources: vec![NativeSkillSource::Claude, NativeSkillSource::Plugin],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection {
                    launch: true,
                    mcp: RuntimeSupport::Partial,
                    skills: RuntimeSupport::Full,
                    native_mcp_entries: true,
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

    fn permission_request_capability(&self) -> Option<PermissionRequestCapability> {
        Some(PermissionRequestCapability::ClaudeSynchronousHook)
    }

    fn validate_permission_request(
        &self,
        payload: &serde_json::Value,
    ) -> std::result::Result<StructuredPermissionRequest, PermissionRequestValidationError> {
        let event = payload
            .get("hook_event_name")
            .and_then(serde_json::Value::as_str);
        if event != Some("PermissionRequest") {
            return Err(PermissionRequestValidationError::UnsupportedEvent);
        }

        let tool_use_id = validated_permission_string(payload, "tool_use_id")
            .ok_or(PermissionRequestValidationError::MissingToolUseId)?;
        let tool_name = validated_permission_string(payload, "tool_name")
            .ok_or(PermissionRequestValidationError::MissingToolName)?;
        let tool_input = payload
            .get("tool_input")
            .filter(|value| value.is_object())
            .cloned()
            .ok_or(PermissionRequestValidationError::InvalidToolInput)?;

        Ok(StructuredPermissionRequest {
            tool_use_id,
            tool_name,
            tool_input,
        })
    }

    fn detect(&self) -> CliToolInfo {
        let mut info = self.info().clone();
        match Self::resolve_claude_path() {
            Ok(path) => {
                info.installed = true;
                info.path = Some(path.to_string_lossy().into_owned());
                info.version =
                    crate::run_with_timeout(&path, &info.version_args, Duration::from_secs(5));
            }
            Err(_) => {
                info.installed = false;
            }
        }
        info.capabilities = Some(self.capabilities().clone());
        info
    }

    fn global_commands_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".claude").join("commands"))
    }

    fn global_skills_dir(&self) -> Option<std::path::PathBuf> {
        dirs::home_dir().map(|h| h.join(".claude").join("skills"))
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
        let settings_path = Self::get_settings_path(project_path);
        let settings = Self::read_settings(&settings_path)?;
        Ok(HOOK_DEFS
            .iter()
            .map(|def| ProjectHookStatus {
                name: def.name.to_string(),
                label: def.label.to_string(),
                enabled: Self::hook_enabled_in_settings(&settings, def),
                supported: true,
                reason: None,
            })
            .collect())
    }

    fn sync_project_hooks(
        &self,
        project_path: &Path,
        hook_binary_path: Option<&Path>,
        desired: &HashMap<String, bool>,
    ) -> Result<()> {
        // settings.local.json 是 read-modify-write：多 pane 同项目并发启动会
        // 互相覆盖（丢 hook 条目）。进程内锁对齐 codex TRUST_CONFIG_WRITE_LOCK。
        use std::sync::{Mutex, OnceLock};
        static SETTINGS_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = SETTINGS_WRITE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .map_err(|_| anyhow!("Claude settings write lock is poisoned"))?;

        let settings_path = Self::get_settings_path(project_path);
        let mut settings = Self::read_settings(&settings_path)?;

        let hooks = settings
            .as_object_mut()
            .ok_or_else(|| anyhow!("settings.local.json root is not an object"))?
            .entry("hooks")
            .or_insert_with(|| serde_json::json!({}));
        let hooks_obj = hooks
            .as_object_mut()
            .ok_or_else(|| anyhow!("settings.local.json hooks is not an object"))?;

        let any_enabled = HOOK_DEFS
            .iter()
            .any(|def| desired.get(def.name).copied().unwrap_or(true));
        if any_enabled && hook_binary_path.is_none() {
            return Err(anyhow!("cc-panes-cli-hook binary not found"));
        }

        for def in HOOK_DEFS {
            if desired.get(def.name).copied().unwrap_or(true) {
                let entry = Self::build_hook_entry(
                    hook_binary_path.expect("checked above when any hook enabled"),
                    def,
                );
                Self::merge_ccpanes_hook_entry(hooks_obj, def, entry);
            } else {
                // 仅精确剔除该 def 对应的 ccpanes hook entry，保留同 event 其他 ccpanes hook
                Self::unregister_ccpanes_hook_entries_for_def(hooks_obj, def);
            }
        }

        hooks_obj.retain(|_, value| {
            value
                .as_array()
                .map(|items| !items.is_empty())
                .unwrap_or(true)
        });
        Self::write_settings(&settings_path, &settings)?;
        Self::cleanup_legacy_python_scripts(project_path);
        Ok(())
    }

    fn project_hooks_need_command_upgrade(&self, project_path: &Path) -> Result<bool> {
        let settings_path = Self::get_settings_path(project_path);
        if !settings_path.exists() {
            return Ok(false);
        }

        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(settings_path)?)?;
        Ok(settings
            .get("hooks")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flat_map(|hooks| hooks.values())
            .filter_map(serde_json::Value::as_array)
            .flatten()
            .filter_map(|entry| entry.get("hooks").and_then(serde_json::Value::as_array))
            .flatten()
            .filter_map(crate::hook_command::hook_entry_command)
            .any(|command| {
                (command.contains(HOOK_BINARY_NAME) || command.contains(LEGACY_HOOK_BINARY_NAME))
                    && !is_current_hook_command(&command)
            }))
    }

    fn cleanup_project_hooks(&self, project_path: &Path) -> Result<Vec<PathBuf>> {
        let settings_path = Self::get_settings_path(project_path);
        if !settings_path.exists() {
            return Ok(Vec::new());
        }

        let content = fs::read_to_string(&settings_path)?;
        let mut settings: serde_json::Value = serde_json::from_str(&content)?;
        let Some(hooks_obj) = settings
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
            changed |= crate::hook_command::remove_hooks(entries, |_, command| {
                Self::is_ccpanes_command(command)
            });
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
        Self::write_settings(&settings_path, &settings)?;
        Ok(vec![settings_path])
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let options = input.adapter_options;
        let mut args = Vec::new();
        push_model(&mut args, input);
        if let Some(path) = input.settings_path.as_ref() {
            push_flag(&mut args, "--settings", path);
        }
        crate::push_claude_session_args(
            &mut args,
            options,
            input.resume_id,
            input.issued_session_id,
        )?;
        // 多目录模式：workspace_path 存在时 project_path 作为 --add-dir
        if input.workspace_path.is_some() {
            push_flag(&mut args, "--add-dir", input.project_path);
        }
        if let Some(path) = input.mcp_config_path.as_ref() {
            push_flag(&mut args, "--mcp-config", path);
        }
        // 隔离（docs/110 批 3）：`--strict-mcp-config` 让 Claude 只用 `--mcp-config` 里的 server，
        // 忽略 `~/.claude.json`（user / local scope）、项目 `.mcp.json` 与其余来源。没有生成
        // `--mcp-config`（启动档 MCP 全关）时同样要传——此时会话一个 MCP 都不加载，这正是全关。
        if input.isolate_mcp {
            args.push("--strict-mcp-config".to_string());
        }
        if input.remote_workspace {
            args.extend(crate::remote_workspace::claude_tool_args());
        }
        if let Some(prompt) = input.append_system_prompt {
            push_flag(&mut args, "--append-system-prompt", prompt);
        }
        // CC-Panes 内置 skill 按会话挂载：每个根目录本身是一个合法 Claude 插件
        // （`<root>/.claude-plugin/plugin.json` + `<root>/skills/<name>/SKILL.md`），
        // 因此不需要向 ~/.claude/skills 复制任何东西。
        for plugin_dir in input.skill_mounts.iter().filter_map(|dir| nonblank(dir)) {
            push_flag(&mut args, "--plugin-dir", plugin_dir);
        }
        if input.yolo_mode {
            Self::push_yolo_mode_arg(&mut args);
        }
        if crate::verbose_from_options(options) {
            args.push("--verbose".to_string());
        }
        if let Some(max_turns) = crate::max_turns_from_options(options) {
            push_flag(&mut args, "--max-turns", max_turns.to_string());
        }
        // extraArgs 必须插在 `--` 分隔符之前，否则会被当作 prompt 文本
        args.extend(crate::extra_args_from_options(options));
        // 位置参数：初始用户 prompt（必须在所有 --option 之后）
        // 使用 `--` 分隔符防止 prompt 被误解析为 flag 值
        if let Some(prompt) = input.initial_prompt {
            push_flag(&mut args, "--", prompt);
        }

        // effort → 思考预算：Claude 无 --effort flag，经 MAX_THINKING_TOKENS 注入
        let mut env = BTreeMap::new();
        if let Some(tokens) = crate::effort_from_options(options)
            .and_then(|effort| crate::claude_max_thinking_tokens(&effort))
        {
            env.insert("MAX_THINKING_TOKENS".to_string(), tokens.to_string());
        }

        let mut unsupported = Vec::new();
        if input.settings_path.is_none() {
            unsupported.push(LaunchOption::NativeSettings);
        }
        Ok(LaunchArgs {
            args,
            env,
            dropped: input.dropped(&unsupported),
        })
    }

    fn supports_remote_workspace(&self) -> bool {
        true
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        let mut input = LaunchArgsInput::local(ctx);
        input.settings_path = Self::generate_provider_settings(ctx)?;
        input.isolate_mcp = ctx.disable_unlisted_mcp_servers;
        input.skill_mounts = ctx.skill_mount_paths.clone();

        // 远程工作空间：没有远端工具就不能启动，否则会话会拿着本机工具干活
        let remote_server =
            match crate::remote_workspace::read_marker(Path::new(&ctx.project_path))? {
                Some(_) => {
                    let ctl = ctx
                        .adapter_options
                        .get(crate::remote_workspace::CTL_OPTION)
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| {
                            anyhow!(
                                "cc-panes-ctl is unavailable; remote workspace launch cancelled"
                            )
                        })?;
                    input.remote_workspace = true;
                    Some(crate::remote_workspace::mcp_server_entry(
                        ctl,
                        &ctx.data_dir,
                        &ctx.project_path,
                    ))
                }
                None => None,
            };

        // MCP 配置注入
        if let Some(server) = remote_server {
            input.mcp_config_path = Some(self.generate_remote_mcp_config(ctx, server)?);
        } else if ctx.skip_mcp {
            info!(
                session_id = %ctx.session_id,
                "claude: skip_mcp=true, skipping MCP config injection"
            );
        } else if let Some(mcp_config_path) = self.generate_mcp_config(ctx) {
            info!(
                session_id = %ctx.session_id,
                mcp_config = %mcp_config_path,
                "claude: MCP config injected"
            );
            input.mcp_config_path = Some(mcp_config_path);
        } else if ctx.wants_ccpanes_mcp()
            && (crate::mcp_proxy_invocation(ctx).is_some()
                || (ctx.orchestrator_port.is_some() && ctx.orchestrator_token.is_some()))
        {
            return Err(anyhow!(
                "Failed to create per-session Claude MCP configuration; launch cancelled"
            ));
        } else {
            warn!(
                session_id = %ctx.session_id,
                "claude: no MCP config generated (orchestrator not running?)"
            );
        }

        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let args = launch.args;
        let env_inject = launch.env.into_iter().collect();

        let command;
        #[cfg(windows)]
        // 覆盖值若是裸命令名，仍要按 PATHEXT 解析；否则会命中 npm 的无扩展名
        // sh shim（`[cliLaunchers.overrides.claude] command = "claude"` 实测如此），
        // spawn 直接报 os error 193。
        let args = if let Some(override_command) = ctx.resolved_override_public() {
            command = override_command;
            args
        } else {
            let path = Self::resolve_claude_path()?;
            let (resolved_command, resolved_args) = Self::windows_npm_shim_invocation(&path, args);
            command = resolved_command;
            resolved_args
        };

        #[cfg(not(windows))]
        {
            command = ctx.resolve_command(&self.info.executable)?;
        }

        info!(
            session_id = %ctx.session_id,
            command = %command,
            args = ?crate::redact_args_for_log(&args),
            "claude: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![
                "CLAUDECODE".to_string(),
                // app 若被从 Claude 会话内启动，此标记会穿透到每个 PTY，
                // 新会话被误判为子会话并关闭 transcript 保存
                "CLAUDE_CODE_CHILD_SESSION".to_string(),
            ],
            env_inject,
        })
    }

    // ============ cc-pane 抽象事件映射 ============
    //
    // Claude Code 几乎覆盖所有 cc-pane 事件（约 100% 继承），只 InstructionsLoaded /
    // PostToolBatch 等少数无对应。这里只声明 cc-pane 关心的 10 个事件。

    fn hook_stdout_writes_terminal(&self) -> bool {
        true
    }

    fn decode_hook(&self, payload: &serde_json::Value) -> crate::HookInfo {
        use crate::hook_turn::text_field;
        crate::HookInfo {
            prompt: text_field(payload, &["prompt"]),
            prompt_id: text_field(payload, &["prompt_id"]),
            transcript_path: text_field(payload, &["transcript_path"]),
            last_reply: text_field(payload, &["last_assistant_message"]),
            compact: compact_phase(payload),
            ..crate::HookInfo::default()
        }
        .with_claude_style_tool(payload)
    }

    fn map_cc_pane_event(&self, event: &CcPaneEvent) -> Option<NativeHookBinding> {
        match event {
            CcPaneEvent::SessionInit => {
                Some(NativeHookBinding::new("SessionStart", Some("startup"), 10))
            }
            CcPaneEvent::SessionResume => Some(NativeHookBinding::new(
                "SessionStart",
                Some("resume|compact|clear"),
                10,
            )),
            CcPaneEvent::SessionEnd => Some(NativeHookBinding::new("SessionEnd", None, 5)),
            CcPaneEvent::PromptBefore => Some(NativeHookBinding::new("UserPromptSubmit", None, 10)),
            CcPaneEvent::ToolBefore(matcher) => Some(NativeHookBinding::new(
                "PreToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                60,
            )),
            CcPaneEvent::ToolAfter(matcher) => Some(NativeHookBinding::new(
                "PostToolUse",
                self.render_cc_pane_tool_matcher(matcher).as_deref(),
                5,
            )),
            CcPaneEvent::TurnEnd => Some(NativeHookBinding::new("Stop", None, 10)),
            CcPaneEvent::BeforeCompact => Some(NativeHookBinding::new(
                "PreCompact",
                Some("manual|auto"),
                15,
            )),
            // 与 HOOK_DEFS 的 state-waiting-input 保持同一口径（那里有为什么只留两类的说明）。
            CcPaneEvent::WaitingInput => Some(NativeHookBinding::new(
                "Notification",
                Some("permission_prompt|elicitation_dialog"),
                5,
            )),
            CcPaneEvent::Error => Some(NativeHookBinding::new("StopFailure", None, 5)),
        }
    }

    fn render_cc_pane_tool_matcher(&self, matcher: &ToolMatcher) -> Option<String> {
        // Claude Code 的 matcher 语义：
        //   - 仅含字母数字/_/| 的字符串走精确匹配（如 "Bash" 或 "Edit|Write"）
        //   - 其他字符当 JS 正则
        //   - hook handler 的 `if` 字段支持 permission 规则语法（如 "Bash(rm -rf*)"），
        //     但 hook 配置里的 matcher 不支持。这里只渲染 tool_name 维度，
        //     path_glob / bash_cmd_prefix 留给 hook 子命令在 stdin 解析时自己判断。
        let tool_str = match matcher.tool {
            ToolKind::Any => return None, // None = 匹配全部
            ToolKind::Bash => "Bash",
            ToolKind::Write => "Write",
            ToolKind::Edit => "Edit",
            ToolKind::Read => "Read",
            ToolKind::Custom => return None,
        };
        Some(tool_str.to_string())
    }
}

/// PreCompact 带 `trigger`（manual / auto）；压缩完是 `source: "compact"` 的 SessionStart。
fn compact_phase(payload: &serde_json::Value) -> Option<crate::CompactPhase> {
    use crate::CompactPhase;
    let field = |key: &str| payload.get(key).and_then(serde_json::Value::as_str);
    match field("hook_event_name")? {
        "PreCompact" if field("trigger") == Some("manual") => Some(CompactPhase::ManualStart),
        "PreCompact" => Some(CompactPhase::AutoStart),
        "SessionStart" if field("source") == Some("compact") => Some(CompactPhase::Finished),
        _ => None,
    }
}

#[cfg(test)]
#[path = "claude_tests.rs"]
pub(crate) mod tests;
