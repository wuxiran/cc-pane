//! Cursor Agent CLI 适配器
//!
//! 实机核对（cursor-agent 2026.08.25-3e8eec8）：
//! - 可执行：`cursor-agent` / `agent`；Windows 安装在
//!   `%LOCALAPPDATA%\cursor-agent\cursor-agent.cmd`（经 PS1 找到
//!   `versions/<ver>/node.exe` + `index.js`）。`resolve_launch` 对非 npm 的
//!   `.cmd` 会回退 `cmd.exe /c`，PTY 可启动。
//! - 初始 prompt：位置参数 `agent [options] [prompt...]`（必须排在所有 flag 之后）。
//! - resume：`--resume [chatId]`；无 id 时进入选择 UI；`agent resume` 恢复最近一次。
//! - YOLO：`-f/--force` 与 `--yolo` 等价（Run Everything，跳过 shell 审批）。
//! - trust：`--trust` 跳过 Workspace Trust 提示——编排启动**始终**加上，否则
//!   会卡在「按 a Trust」无人值守派工永久阻塞。
//! - model：`--model <id>`（如 `claude-fable-5-high`）。
//! - workspace：`--workspace <path>`（默认 cwd）；另有 `--add-dir`。
//! - print 模式：`adapterOptions.print=true` → `-p --output-format text`（无交互 worker）。
//! - MCP（docs/110 批 2）：写**项目级** `.cursor/mcp.json`（收据驱动，见
//!   [`crate::project_mcp`]）；`--approve-mcps` 跳过确认。Cursor 在 `url`/`headers` 里展开
//!   `${env:NAME}`（cursor.com/docs/mcp），所以 ccpanes 的端口 / token / launchId 都是占位符、
//!   真实值走本会话环境变量——同项目并发会话共用一份文件也各带各的身份。此前写用户级
//!   `~/.cursor/mcp.json` 的旧条目在首次启动时清掉（[`CursorAdapter::migrate_legacy_user_mcp`]）。

use crate::descriptor::{
    AcpDescriptor, AcpProgram, CliDescriptor, EndpointPreference, InstallDescriptor, InstallMethod,
    ProviderEnvDescriptor, WslInstall, GEMINI_API_BASE, SCRIPT, UNIX, WINDOWS,
};
use crate::launch_args::{
    build_launch_args, nonblank, push_flag, push_model, LaunchArgs, LaunchArgsInput, LaunchOption,
    LaunchRuntime,
};
use crate::{
    CliAdapterContext, CliCommandResult, CliToolAdapter, CliToolCapabilities, CliToolInfo,
};
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// 静态知识（docs/124 descriptor 组）。
pub(crate) const DESCRIPTOR: CliDescriptor = CliDescriptor {
    id: "cursor",
    display_name: "Cursor CLI",
    product_name: "Cursor Agent",
    short_name: "Cursor",
    executable: "cursor-agent",
    always_auto_approves: false,
    home: None,
    install: InstallDescriptor {
        homepage: Some("https://cursor.com/cli"),
        methods: &[
            InstallMethod::new(
                SCRIPT,
                "curl https://cursor.com/install -fsS | bash",
                UNIX,
                Some("curl"),
            ),
            InstallMethod::new(
                SCRIPT,
                "irm 'https://cursor.com/install?win32=true' | iex",
                WINDOWS,
                None,
            ),
        ],
        npm_package: None,
        pypi_package: None,
        self_update: None,
        wsl: Some(WslInstall::Command(
            "curl https://cursor.com/install -fsS | bash",
        )),
        missing_hint: None,
    },
    provider_env: ProviderEnvDescriptor {
        conflict_vars: &["CURSOR_API_KEY"],
        telemetry_opt_out: &[],
        endpoint: EndpointPreference::None,
        gemini_base_url_var: GEMINI_API_BASE,
    },
    acp: Some(AcpDescriptor {
        label: "Cursor Agent",
        program: AcpProgram::Native,
        args: &["acp"],
        requirement: "Cursor CLI (native ACP)",
        env: &[],
        registry_id: Some("cursor"),
    }),
};

pub struct CursorAdapter {
    info: CliToolInfo,
    caps: CliToolCapabilities,
}

impl CursorAdapter {
    pub fn new() -> Self {
        Self {
            info: DESCRIPTOR.tool_info(),
            caps: CliToolCapabilities {
                supports_provider: true,
                supports_resume: true,
                // 项目级 .cursor/mcp.json 收据驱动注入（docs/110 批 2，无 per-launch 隔离）
                supports_mcp: true,
                supports_system_prompt: false,
                supports_workspace: true,
                supports_project_hooks: false,
                supports_issued_session_id: false,
                supports_rpc: false,
                supports_structured_result: false,
                supports_yolo: true,
                supports_orchestrated_launch: true,
                supports_effort_option: false,
                supports_verbose_option: false,
                supports_max_turns_option: false,
                compatible_provider_types: vec!["cursor".into()],
            },
        }
    }

    fn user_mcp_path() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".cursor").join("mcp.json"))
    }

    /// URL 是否具备 CC-Panes 签名：loopback + `/mcp` + `token=`。
    fn is_ccpanes_mcp_url(url: &str) -> bool {
        let Some(after_scheme) = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"))
        else {
            return false;
        };
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = after_scheme[..authority_end]
            .rsplit('@')
            .next()
            .unwrap_or_default();
        let host = if let Some(rest) = authority.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        let host = host.to_ascii_lowercase();
        if host != "localhost" && host != "127.0.0.1" && host != "::1" {
            return false;
        }
        let path_and_after = &after_scheme[authority_end..];
        let path = path_and_after.split(['?', '#']).next().unwrap_or_default();
        if !path.starts_with("/mcp") {
            return false;
        }
        let query = path_and_after
            .split_once('?')
            .map(|(_, query)| query.split('#').next().unwrap_or_default())
            .unwrap_or_default();
        query
            .split('&')
            .filter(|part| !part.is_empty())
            .any(|part| part.split('=').next() == Some("token"))
    }

    fn is_ccpanes_managed_server(value: &serde_json::Value) -> bool {
        value
            .get("url")
            .and_then(|u| u.as_str())
            .map(Self::is_ccpanes_mcp_url)
            .unwrap_or(false)
    }

    fn remove_ccpanes_entry_at(path: &Path) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let original = fs::read_to_string(path)?;
        let mut root: serde_json::Value = serde_json::from_str(&original)?;
        let Some(servers) = root.get_mut("mcpServers").and_then(|v| v.as_object_mut()) else {
            return Ok(false);
        };
        let managed = servers
            .get("ccpanes")
            .map(Self::is_ccpanes_managed_server)
            .unwrap_or(false);
        if !managed {
            return Ok(false);
        }
        servers.remove("ccpanes");
        crate::fs_atomic::write_atomic(path, serde_json::to_string_pretty(&root)?)?;
        Ok(true)
    }

    /// 一次性迁移（docs/110 批 2）：清掉以前写进用户级 `~/.cursor/mcp.json` 的条目——
    /// 签名匹配的 `ccpanes`，以及与本次共享 MCP 同名且值仍是我们当年写的 `{"url": …}` 的条目。
    /// 用户自己的条目一律不动。完成后在数据目录落标记，之后不再碰用户级文件。
    fn migrate_legacy_user_mcp(ctx: &CliAdapterContext) {
        if ctx.skip_mcp {
            return;
        }
        let marker = ctx
            .data_dir
            .join("cli-adapters")
            .join("cursor")
            .join("user-mcp-migrated-v1");
        if marker.exists() {
            return;
        }
        let Some(path) = Self::user_mcp_path() else {
            return;
        };
        match Self::remove_legacy_entries_at(&path, &ctx.shared_mcp_urls) {
            Ok(changed) => {
                if changed {
                    info!(config = %path.display(), "cursor: removed legacy user-level MCP entries");
                }
                let _ = fs::create_dir_all(marker.parent().unwrap_or(&ctx.data_dir));
                let _ = fs::write(&marker, b"1\n");
            }
            Err(error) => warn!(%error, "cursor: failed to migrate legacy user-level MCP entries"),
        }
    }

    fn remove_legacy_entries_at(path: &Path, shared: &HashMap<String, String>) -> Result<bool> {
        if !path.exists() {
            return Ok(false);
        }
        let original = fs::read_to_string(path)?;
        let mut root: serde_json::Value = serde_json::from_str(&original)?;
        let Some(servers) = root.get_mut("mcpServers").and_then(|v| v.as_object_mut()) else {
            return Ok(false);
        };
        let mut changed = false;
        if servers
            .get("ccpanes")
            .is_some_and(Self::is_ccpanes_managed_server)
        {
            servers.remove("ccpanes");
            changed = true;
        }
        for (name, url) in shared {
            if servers.get(name) == Some(&serde_json::json!({ "url": url })) {
                servers.remove(name);
                changed = true;
            }
        }
        if changed {
            // 卸载不清这份备份，不登记归属；只保证不覆盖用户已有的。
            let backup = path.with_extension("json.bak");
            if let Err(error) = crate::config_backup::back_up_once(path, &backup, None) {
                warn!(%error, "cursor: failed to back up user config before migration");
            }
            crate::fs_atomic::write_atomic(path, serde_json::to_string_pretty(&root)?)?;
        }
        Ok(changed)
    }
}

fn read_only_from_options(options: &HashMap<String, serde_json::Value>) -> bool {
    options
        .get("readOnly")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// `readOnly` 强制 `--mode ask`，并丢掉 extraArgs 里已有的 `--mode`，避免双 mode。
/// 这不是沙箱：CLI 若不认该 flag，仍靠 prompt 契约。
fn extra_args_with_read_only(options: &HashMap<String, serde_json::Value>) -> Vec<String> {
    let extra = crate::extra_args_from_options(options);
    if !read_only_from_options(options) {
        return extra;
    }
    let mut stripped = Vec::new();
    let mut skip_next = false;
    for arg in extra {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--mode" {
            skip_next = true;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--mode=") {
            if !rest.is_empty() {
                continue;
            }
        }
        stripped.push(arg);
    }
    let mut args = vec!["--mode".to_string(), "ask".to_string()];
    args.extend(stripped);
    args
}

impl Default for CursorAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CliToolAdapter for CursorAdapter {
    fn descriptor(&self) -> &'static CliDescriptor {
        &DESCRIPTOR
    }

    fn info(&self) -> &CliToolInfo {
        &self.info
    }

    fn capabilities(&self) -> &CliToolCapabilities {
        &self.caps
    }

    /// `~/.cursor/skills`（cursor.com/docs/skills；本机未装，未实机）。
    fn user_skills_dir(&self) -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join(".cursor").join("skills"))
    }

    /// 官方文档的兼容目录包含 `.claude/skills` 与 `.codex/skills`。
    fn project_skill_roots(&self) -> &'static [&'static str] {
        &[
            ".agents/skills",
            ".claude/skills",
            ".cursor/skills",
            ".codex/skills",
        ]
    }

    /// 用户级 `~/.cursor/mcp.json`（cursor.com/docs/mcp），Claude 同形，远程只写 `url`。
    fn user_mcp_config(&self, _data_dir: &Path) -> Option<crate::discovery::UserMcpConfig> {
        crate::discovery::UserMcpConfig::at(
            Self::user_mcp_path(),
            crate::discovery::parse_claude_shape,
        )
    }

    /// 没有发号参数，也不在标题里报 id；chat uuid 只在 `meta.json` 落盘后可见。
    fn resume_id_strategy(&self) -> crate::ResumeIdStrategy {
        crate::ResumeIdStrategy::DirectoryScan(crate::SessionScan {
            store: crate::SessionStore::CursorChats,
            runtimes: crate::ResumeIdRuntimes::LOCAL_AND_WSL,
        })
    }

    /// docs/110 当前注入面，守卫见 tests/injection_profile_honesty.rs。
    /// - MCP（批 2）：项目级 `.cursor/mcp.json`（同项目会话共享），ccpanes 用 `${env:…}` 占位符、
    ///   各会话展开成自己的端口 / token / launchId；远程 HTTP / SSE 的请求头同样走占位符；隔离只能声明。
    /// - 技能（批 1）：挂载根拼成每会话 staging（Cursor 插件清单）后经 `--plugin-dir`；没有提示词通道。
    fn injection_profile(&self) -> crate::InjectionProfile {
        use crate::injection_profile::*;
        InjectionProfile {
            mcp: project_file_mcp(false, true, vec![McpTransport::Sse]),
            skills: SkillsInjection {
                mount: SkillMount::PluginDir,
                prompt_fallback: false,
                native_sources: vec![],
            },
            runtimes: InjectionRuntimes {
                wsl: RuntimeInjection::launch_only(),
                ssh: RuntimeInjection::launch_only(),
            },
        }
    }

    fn cleanup_user_injections(&self) -> Result<Vec<PathBuf>> {
        let Some(path) = Self::user_mcp_path() else {
            return Ok(Vec::new());
        };
        if Self::remove_ccpanes_entry_at(&path)? {
            Ok(vec![path])
        } else {
            Ok(Vec::new())
        }
    }

    fn launch_args(&self, input: &LaunchArgsInput<'_>) -> Result<LaunchArgs> {
        let mut args = Vec::new();
        push_model(&mut args, input);

        // SSH 沿用裸启动：远端的工作区信任与 MCP 审批由用户在远端自己确认。
        let managed_workspace = input.runtime != LaunchRuntime::Ssh;
        if managed_workspace {
            // 编排启动始终跳过 Workspace Trust
            args.push("--trust".to_string());
            let project_path = input.project_path.trim();
            // WSL 以启动目录（工作空间根）为工作区；本机以项目为工作区、工作空间另行加入
            let workspace_root = match input.runtime {
                LaunchRuntime::Wsl => input.launch_dir.trim(),
                _ => project_path,
            };
            if !workspace_root.is_empty() {
                push_flag(&mut args, "--workspace", workspace_root);
            }
            if input.runtime == LaunchRuntime::Local && !project_path.is_empty() {
                if let Some(workspace) = input
                    .workspace_path
                    .and_then(nonblank)
                    .filter(|workspace| !paths_equal_loose(workspace, project_path))
                {
                    push_flag(&mut args, "--add-dir", workspace);
                }
            }
        }

        if let Some(resume_id) = input.resume_id.and_then(nonblank) {
            push_flag(&mut args, "--resume", resume_id);
        }
        if input.yolo_mode {
            args.push("--force".to_string());
        }
        if managed_workspace {
            // 自动批准项目 / 用户 mcp.json（含我们注入的 ccpanes）
            args.push("--approve-mcps".to_string());
        }
        for plugin_dir in &input.skill_mounts {
            push_flag(&mut args, "--plugin-dir", plugin_dir);
        }
        // 无交互 worker：print 模式（输出纯文本，适合 dispatch 轮询）
        if input.requests(LaunchOption::Headless) {
            args.push("--print".to_string());
            push_flag(&mut args, "--output-format", "text");
        }
        args.extend(extra_args_with_read_only(input.adapter_options));
        args.extend(input.initial_prompt.and_then(nonblank).map(str::to_string));

        let mut env = BTreeMap::new();
        if let Some(api_key) = input
            .provider
            .filter(|provider| provider.provider_type == "cursor")
            .and_then(|provider| provider.api_key.as_deref())
            .and_then(nonblank)
        {
            env.insert("CURSOR_API_KEY".to_string(), api_key.to_string());
        }

        Ok(LaunchArgs {
            args,
            env,
            dropped: input.dropped(&[
                LaunchOption::SystemPrompt,
                LaunchOption::Effort,
                LaunchOption::Verbose,
                LaunchOption::MaxTurns,
            ]),
        })
    }

    fn build_command(&self, ctx: &CliAdapterContext) -> Result<CliCommandResult> {
        Self::migrate_legacy_user_mcp(ctx);
        let mcp = crate::project_mcp::sync_for_launch(
            ctx,
            &crate::project_mcp_dialects::CURSOR,
            &crate::project_mcp::ccpanes_http(ctx),
        );

        // 技能挂载（docs/110 批 1）：`--plugin-dir <path>` 可重复（cursor.com/docs/cli/reference/
        // parameters）。Cursor 插件按清单位置识别（`.cursor-plugin/plugin.json`，skills/ 默认发现，
        // cursor.com/docs/reference/plugins），我们的挂载根是 Claude 插件布局，故先拼 staging。
        let layout = crate::skill_mounts::StagingLayout {
            cursor_plugin: true,
            agents_skills: false,
        };
        let staging = crate::skill_mounts::stage_session_skills(
            &ctx.data_dir,
            &ctx.session_id,
            &ctx.skill_mount_paths,
            layout,
        );
        let mut input = LaunchArgsInput::local(ctx);
        input.skill_mounts = staging
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect();
        let launch = build_launch_args(self, &ctx.session_id, &input)?;
        let mut env_inject = mcp.env;
        env_inject.extend(launch.env);

        let (command, args) =
            ctx.resolve_launch_first_of(&["cursor-agent", "agent"], launch.args)?;

        info!(
            session_id = %ctx.session_id,
            command = %command,
            resume_id = ?ctx.resume_id,
            yolo = ctx.yolo_mode,
            print = input.requests(LaunchOption::Headless),
            args = ?crate::redact_args_for_log(&args),
            "cursor: build_command result"
        );

        Ok(CliCommandResult {
            command,
            args,
            env_remove: vec![],
            env_inject,
        })
    }
}

fn paths_equal_loose(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.trim()
            .trim_end_matches(['/', '\\'])
            .replace('\\', "/")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
        CliAdapterContext {
            session_id: "test-session".to_string(),
            project_path: r"D:\work\demo".to_string(),
            workspace_path: None,
            provider: None,
            executable_override: executable_override.map(str::to_string),
            adapter_options: Default::default(),
            resume_id: None,
            issued_session_id: None,
            skip_mcp: true,
            skip_ccpanes_mcp: false,
            yolo_mode: false,
            append_system_prompt: None,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: None,
            data_dir: std::env::temp_dir(),
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: false,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        }
    }

    #[test]
    fn capabilities_enable_orchestrated_launch_mcp_and_yolo() {
        let caps = CursorAdapter::new().capabilities().clone();
        assert!(caps.supports_orchestrated_launch);
        assert!(caps.supports_yolo);
        assert!(caps.supports_resume);
        assert!(caps.supports_workspace);
        assert!(caps.supports_mcp);
    }

    #[test]
    fn build_command_always_trusts_and_binds_workspace() {
        let adapter = CursorAdapter::new();
        let ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
        let result = adapter.build_command(&ctx).unwrap();
        assert!(result.args.iter().any(|arg| arg == "--trust"));
        assert!(result.args.iter().any(|arg| arg == "--approve-mcps"));
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--workspace" && pair[1] == r"D:\work\demo"));
        assert!(!result.args.iter().any(|arg| arg == "--force"));
        assert!(!result.args.iter().any(|arg| arg == "--print"));
    }

    #[test]
    fn build_command_yolo_and_print_mode() {
        let adapter = CursorAdapter::new();
        let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
        ctx.yolo_mode = true;
        ctx.adapter_options
            .insert("print".into(), serde_json::json!(true));
        let result = adapter.build_command(&ctx).unwrap();
        assert!(result.args.iter().any(|arg| arg == "--force"));
        assert!(result.args.iter().any(|arg| arg == "--print"));
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--output-format" && pair[1] == "text"));
    }

    #[test]
    fn build_command_readonly_forces_mode_ask_once() {
        let adapter = CursorAdapter::new();
        let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
        ctx.adapter_options
            .insert("readOnly".into(), serde_json::json!(true));
        ctx.adapter_options
            .insert("extraArgs".into(), serde_json::json!(["--mode", "agent"]));
        let result = adapter.build_command(&ctx).unwrap();
        let mode_flags = result
            .args
            .windows(2)
            .filter(|pair| pair[0] == "--mode")
            .collect::<Vec<_>>();
        assert_eq!(mode_flags.len(), 1);
        assert_eq!(mode_flags[0][1], "ask");
        assert!(!result.args.iter().any(|arg| arg == "agent"));
    }

    #[test]
    fn build_command_model_resume_prompt_order() {
        let adapter = CursorAdapter::new();
        let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
        ctx.adapter_options.insert(
            "__ccpanesModelId".into(),
            serde_json::Value::String("claude-fable-5-high".into()),
        );
        ctx.resume_id = Some("chat-abc".into());
        ctx.initial_prompt = Some("只回复 cursor-cli-ok，不改文件".into());
        ctx.adapter_options
            .insert("extraArgs".into(), serde_json::json!(["--mode", "ask"]));

        let result = adapter.build_command(&ctx).unwrap();
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--model" && pair[1] == "claude-fable-5-high"));
        assert!(result
            .args
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == "chat-abc"));
        assert_eq!(
            result.args.last().map(String::as_str),
            Some("只回复 cursor-cli-ok，不改文件")
        );
    }

    #[test]
    fn legacy_user_entries_are_removed_but_user_servers_survive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        fs::write(
            &path,
            r#"{"mcpServers":{
                "ccpanes":{"url":"http://127.0.0.1:9/mcp?token=x&launchId=l1"},
                "shared-a":{"url":"http://127.0.0.1:41000/mcp"},
                "shared-b":{"url":"http://127.0.0.1:41001/mcp","headers":{"A":"b"}},
                "context7":{"url":"https://mcp.context7.com/mcp"}
            }}"#,
        )
        .unwrap();
        let shared = HashMap::from([
            (
                "shared-a".to_string(),
                "http://127.0.0.1:41000/mcp".to_string(),
            ),
            (
                "shared-b".to_string(),
                "http://127.0.0.1:41001/mcp".to_string(),
            ),
        ]);
        // 用户已有的备份不被迁移覆盖；没有时照常写。
        let backup = path.with_extension("json.bak");
        let original = fs::read_to_string(&path).unwrap();
        fs::write(&backup, "mine").unwrap();
        assert!(CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "mine");
        fs::remove_file(&backup).unwrap();
        fs::write(&path, &original).unwrap();
        assert!(CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let servers = value["mcpServers"].as_object().unwrap();
        assert!(!servers.contains_key("ccpanes"));
        assert!(!servers.contains_key("shared-a"));
        // 被用户改过（加了 headers）的同名条目不是我们写的原样，保留
        assert!(servers.contains_key("shared-b"));
        assert!(servers.contains_key("context7"));
        assert!(!CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
    }

    #[test]
    fn remove_ccpanes_only_managed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        fs::write(
            &path,
            r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1:9/mcp?token=x"},"other":{"url":"https://x"}}}"#,
        )
        .unwrap();
        assert!(CursorAdapter::remove_ccpanes_entry_at(&path).unwrap());
        let content = fs::read_to_string(&path).unwrap();
        assert!(!content.contains("ccpanes"));
        assert!(content.contains("other"));
    }

    #[test]
    fn is_ccpanes_url_signature() {
        assert!(CursorAdapter::is_ccpanes_mcp_url(
            "http://127.0.0.1:1/mcp?token=a"
        ));
        assert!(!CursorAdapter::is_ccpanes_mcp_url(
            "https://example.com/mcp"
        ));
    }

    #[test]
    #[cfg(windows)]
    fn build_command_windows_cmd_override_is_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("cursor-agent.cmd");
        fs::write(&shim, "@echo off\r\necho stub\r\n").unwrap();
        let adapter = CursorAdapter::new();
        let ctx = test_context(Some(shim.to_str().unwrap()));
        let result = adapter.build_command(&ctx).unwrap();
        assert_eq!(result.command, "cmd.exe");
        assert_eq!(result.args.first().map(String::as_str), Some("/c"));
        assert!(result.args.iter().any(|arg| arg == "--trust"));
    }
}
