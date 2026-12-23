//! 拼装 WSL 内除 Codex 外各 CLI 的启动命令。

use super::super::TerminalService;
#[cfg(windows)]
use super::env::{
    forward_wsl_env_vars, push_wsl_ccpanes_env_exports, push_wsl_cli_color_env_exports,
    push_wsl_env_exports, push_wsl_perf_env_exports, push_wsl_provider_env_unsets,
    push_wsl_provider_env_unsets_except, remove_wsl_env_forwarding,
};
use super::launch_target::ResolvedWslLaunch;
#[cfg(windows)]
use super::launch_target::{is_wsl_home_path, wsl_launch_args_input};
#[cfg(windows)]
use super::mcp_config::wsl_grok_mcp_register_command;
#[cfg(windows)]
use super::native_cli::push_wsl_native_cli_resolution_prelude;
#[cfg(windows)]
use super::paths::{
    translate_wsl_managed_env_value, translate_wsl_managed_path, windows_path_to_wsl,
};
#[cfg(windows)]
use super::pi_state::{build_wsl_managed_pi_cleanup_prelude, configure_managed_pi_wsl_state};
use super::workspace_injection::WslWorkspaceInjection;
use crate::models::CliTool;
#[cfg(windows)]
use anyhow::anyhow;
use anyhow::Result;
#[cfg(windows)]
use std::collections::BTreeMap;
use std::collections::HashMap;
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use tracing::warn;

/// The Pi family shares one launch contract; only the state roots differ.
#[cfg(windows)]
fn pi_family_dirs(cli_tool: CliTool) -> (&'static str, &'static str) {
    match cli_tool {
        CliTool::Pi => (
            cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME,
            cc_cli_adapters::PI_AGENT_HOME_DIR,
        ),
        CliTool::Omp => (
            cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME,
            cc_cli_adapters::OMP_AGENT_HOME_DIR,
        ),
        _ => ("", ""),
    }
}

/// Pi 系的凭据经 WSLENV 进 guest，返回已透传的键。`dirs` 即 [`pi_family_dirs`] 的结果。
#[cfg(windows)]
fn forward_pi_launch_env(
    env_vars: &mut HashMap<String, String>,
    launch_env: BTreeMap<String, String>,
    managed: bool,
    session_id: &str,
    (pi_managed_base, pi_agent_home_dir): (&'static str, &'static str),
) -> Vec<String> {
    let mut env: HashMap<String, String> = launch_env.into_iter().collect();
    if managed {
        configure_managed_pi_wsl_state(&mut env, session_id, pi_managed_base, pi_agent_home_dir);
    }
    // Pi-family adapter credentials must reach bash as process
    // environment values, never as `export KEY='secret'` lines in
    // the persisted launch script. WSLENV /u keeps the value out
    // of argv too.
    let pi_forwarded_env_keys: Vec<String> = env.keys().cloned().collect();
    env_vars.extend(env);
    forward_wsl_env_vars(env_vars, &pi_forwarded_env_keys);
    pi_forwarded_env_keys
}

/// 写每会话 `OPENCODE_CONFIG` 并换成 guest 可用的形态，返回它在 WSL 内的路径。
#[cfg(windows)]
fn write_opencode_session_config(
    wsl: &ResolvedWslLaunch,
    context: &cc_cli_adapters::CliAdapterContext,
) -> Result<Option<String>> {
    if let Some(config_path) =
        cc_cli_adapters::OpenCodeAdapter::new().write_wsl_session_config(context)?
    {
        let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&config_path)?)?;
        super::super::wsl_opencode::rewrite_opencode_config_for_wsl(
            &mut config,
            &|host: &str| windows_path_to_wsl(Path::new(host)),
            wsl.windows_host.as_deref(),
        )?;
        std::fs::write(&config_path, serde_json::to_vec_pretty(&config)?)?;
        return translate_wsl_managed_path(&config_path).map(Some);
    }
    Ok(None)
}

/// MCP：Grok 在 WSL 里由它自带的 `grok mcp add`（实机 0.2.101 确认）写 guest 的
/// ~/.grok/config.toml——比宿主侧 wslpath + UNC 写文件干净得多，且避开了跨系统路径
/// 转换与文件锁。命令引用 `$CCPANES_CLI_BIN`，必须等解析前置块下发后再 push，此处只登记。
#[cfg(windows)]
fn grok_mcp_registration(
    cli_tool: CliTool,
    skip_mcp: bool,
    wsl: &ResolvedWslLaunch,
    session_id: &str,
    env_vars: &HashMap<String, String>,
) -> Option<String> {
    let mut mcp_register_command: Option<String> = None;
    if cli_tool == CliTool::Grok && !skip_mcp {
        mcp_register_command = wsl_grok_mcp_register_command(wsl.windows_host.as_deref(), env_vars);
        if mcp_register_command.is_none() {
            warn!(
                session_id = %session_id,
                distro = %wsl.distro,
                "wsl grok: incomplete MCP context, session starts without ccpanes MCP"
            );
        }
    }
    mcp_register_command
}

/// 最后一行：托管的 Pi 系不能 `exec`，否则退出清理的 EXIT trap 不会执行。
#[cfg(windows)]
fn exec_line(escaped_cli_args: &str, managed_pi: bool) -> String {
    if escaped_cli_args.is_empty() {
        if managed_pi {
            "\"$CCPANES_CLI_BIN\"".to_string()
        } else {
            "exec \"$CCPANES_CLI_BIN\"".to_string()
        }
    } else if managed_pi {
        format!("\"$CCPANES_CLI_BIN\" {}", escaped_cli_args)
    } else {
        format!("exec \"$CCPANES_CLI_BIN\" {}", escaped_cli_args)
    }
}

impl TerminalService {
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    /// WSL 内注册 ccpanes MCP 的前置命令（`grok mcp add`）。
    ///
    /// 用 CLI 自己的子命令而不是宿主侧写 `~/.grok/config.toml`：后者要 wslpath + UNC
    /// 跨系统写文件，而 `grok mcp add -t http -s user` 让 grok 自己写自己的配置。
    ///
    /// **`--` 分隔符是必须的**：`grok mcp add` 的 `[ARGS]...` 会吞掉后续 flag
    /// （--help 明写「Place them after `--`」），不加会让 `-t`/`-s` 落到 server 参数里。
    ///
    /// 所有取值都过 `shell_escape`，**不含任何 `$(...)` 命令替换**——经 wsl.exe argv
    /// 传递的脚本一旦含 `"$(cmd arg)"` 会被静默搅坏（见 CLAUDE.md 的 argv 引号坑）。
    ///
    pub(in super::super) fn build_wsl_supported_cli_command(
        &self,
        wsl: &ResolvedWslLaunch,
        cli_tool: CliTool,
        session_id: &str,
        env_vars: &mut HashMap<String, String>,
        provider_env: &HashMap<String, String>,
        provider: Option<&cc_cli_adapters::CliProvider>,
        resume_id: Option<&str>,
        issued_session_id: Option<&str>,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        skip_mcp: bool,
        yolo_mode: bool,
        adapter_options: &HashMap<String, serde_json::Value>,
        shared_mcp_urls: &HashMap<String, String>,
        workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        let adapter = self
            .cli_registry
            .get(cli_tool.as_id())
            .ok_or_else(|| anyhow!("WSL launch: unknown CLI tool {}", cli_tool.as_id()))?;
        let command = adapter.info().executable.as_str();
        let (pi_managed_base, pi_agent_home_dir) = pi_family_dirs(cli_tool);
        let pi_family = !pi_managed_base.is_empty();

        let workspace_remote_path = wsl
            .workspace_remote_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let launch_cwd = wsl.cli_cwd();
        // The Pi family has a provider-specific environment contract. Do not
        // carry the generic CC-Panes Provider map into its launch: it can
        // contain values such as CODEX_API_KEY or OPENAI_BASE_URL that these
        // CLIs do not use.
        let mut managed_env = if pi_family {
            HashMap::new()
        } else {
            provider_env
                .iter()
                .map(|(key, value)| {
                    translate_wsl_managed_env_value(key, value)
                        .map(|translated| (key.clone(), translated))
                })
                .collect::<Result<HashMap<_, _>>>()?
        };
        let mut pi_forwarded_env_keys = Vec::new();

        // 中转地址靠宿主侧写的托管 models.json 生效，WSL 里读的是 guest 的 agent 目录，
        // 用不上：直接拒绝，别悄悄打到官方地址。
        if pi_family {
            if let Some(base_url) = provider.and_then(cc_cli_adapters::pi_managed_custom_base_url) {
                return Err(anyhow!(
                    "Pi in WSL cannot use the custom base URL {base_url} yet; launch it locally, or configure Pi natively inside WSL"
                ));
            }
        }
        if pi_family && provider.is_some() {
            TerminalService::clear_managed_pi_environment(env_vars, cli_tool);
            remove_wsl_env_forwarding(
                env_vars,
                crate::services::managed_provider_conflict_env_keys(cli_tool),
            );
        }

        // 参数与环境变量由适配器的 launch_args 统一给出（docs/124 launch 组），路径已是 guest 形式。
        // 这里只补 WSL 自己的事：MCP 配置文件、凭据转发、登录 shell 前置脚本。
        let mut input = wsl_launch_args_input(
            &wsl.remote_path,
            workspace_remote_path,
            launch_cwd,
            adapter_options,
        );
        input.provider = provider;
        input.resume_id = resume_id;
        input.issued_session_id = issued_session_id;
        input.yolo_mode = yolo_mode;
        input.append_system_prompt = append_system_prompt;
        input.initial_prompt = initial_prompt;
        if cli_tool == CliTool::Claude {
            if !skip_mcp {
                input.mcp_config_path = self.write_wsl_claude_mcp_config(
                    session_id,
                    wsl,
                    env_vars,
                    adapter_options,
                    shared_mcp_urls,
                    &workspace_injection.mcp_http_servers,
                )?;
            }
            // 隔离：与本机同口径（docs/110 批 3）。guest 自己 `~/.claude.json` 里被启动档选中的
            // server 在宿主侧合并不进来，会随 strict 一起被挡掉（docs/110 批 4 记录的降级）。
            input.isolate_mcp = workspace_injection.isolate_mcp;
            // 内置 + 工作空间 skill：宿主目录对 WSL 直接可读（/mnt/…），与本机一样按会话挂载。
            input.skill_mounts = workspace_injection.claude_plugin_dirs.clone();
        }
        let launch =
            cc_cli_adapters::launch_args::build_launch_args(adapter.as_ref(), session_id, &input)?;
        if pi_family {
            pi_forwarded_env_keys = forward_pi_launch_env(
                env_vars,
                launch.env,
                provider.is_some(),
                session_id,
                (pi_managed_base, pi_agent_home_dir),
            );
        } else {
            managed_env.extend(launch.env);
        }

        if cli_tool == CliTool::Opencode {
            // docs/110 批 4：与本机同一个 adapter 生成每会话 `OPENCODE_CONFIG`（ccpanes + 共享 +
            // 工作空间层 HTTP MCP、提示词回退、Provider），宿主路径与回环地址再换成 guest 可用的形态。
            let context = super::super::wsl_opencode::wsl_opencode_context(
                super::super::wsl_opencode::WslOpencodeInputs {
                    session_id,
                    project_path: &wsl.remote_path,
                    workspace_path: workspace_remote_path,
                    provider,
                    adapter_options,
                    resume_id,
                    append_system_prompt,
                    initial_prompt,
                    yolo_mode,
                    skip_ccpanes_mcp: skip_mcp,
                    env_vars: &*env_vars,
                    windows_host: wsl.windows_host.as_deref(),
                    shared_mcp_urls,
                    workspace_http_servers: &workspace_injection.mcp_http_servers,
                    data_dir: self.app_paths.data_dir().to_path_buf(),
                },
            );
            if let Some(config_path) = write_opencode_session_config(wsl, &context)? {
                managed_env.insert("OPENCODE_CONFIG".to_string(), config_path);
            }
        }

        let mut remote_parts = Vec::new();
        if pi_family {
            push_wsl_provider_env_unsets_except(
                &mut remote_parts,
                cli_tool,
                provider.is_some(),
                &pi_forwarded_env_keys,
            );
        } else {
            push_wsl_provider_env_unsets(&mut remote_parts, cli_tool, provider.is_some());
        }
        push_wsl_env_exports(&mut remote_parts, &managed_env);
        push_wsl_ccpanes_env_exports(&mut remote_parts, env_vars);
        push_wsl_cli_color_env_exports(&mut remote_parts, env_vars);
        push_wsl_perf_env_exports(&mut remote_parts, env_vars);
        let managed_pi = pi_family && provider.is_some();
        if managed_pi {
            remote_parts.extend(build_wsl_managed_pi_cleanup_prelude(
                session_id,
                pi_managed_base,
            ));
        }
        if matches!(cli_tool, CliTool::Pi | CliTool::Omp) {
            match self.build_wsl_pi_skill_sync_commands(cli_tool) {
                Ok(mut commands) => remote_parts.append(&mut commands),
                Err(error) => warn!(
                    distro = wsl.distro,
                    error = %error,
                    "build_wsl_supported_cli_command: failed to prepare bundled Pi skill sync; continuing without sync"
                ),
            }
        }
        if !is_wsl_home_path(launch_cwd) {
            remote_parts.push(format!("cd {}", Self::shell_escape(launch_cwd)));
        }

        let mcp_register_command =
            grok_mcp_registration(cli_tool, skip_mcp, wsl, session_id, env_vars);

        let escaped_cli_args = launch
            .args
            .iter()
            .map(|arg| Self::shell_escape(arg))
            .collect::<Vec<_>>()
            .join(" ");
        push_wsl_native_cli_resolution_prelude(&mut remote_parts, command);
        // `$CCPANES_CLI_BIN` 到这里才有值，登记的前置命令现在才能下发。
        if let Some(register) = mcp_register_command {
            remote_parts.push(register);
        }
        remote_parts.push(exec_line(&escaped_cli_args, managed_pi));

        self.build_wsl_script_command(wsl, session_id, command, launch_cwd, remote_parts)
    }

    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn build_wsl_supported_cli_command(
        &self,
        _wsl: &ResolvedWslLaunch,
        _cli_tool: CliTool,
        _session_id: &str,
        _env_vars: &mut HashMap<String, String>,
        _provider_env: &HashMap<String, String>,
        _provider: Option<&cc_cli_adapters::CliProvider>,
        _resume_id: Option<&str>,
        _issued_session_id: Option<&str>,
        _append_system_prompt: Option<&str>,
        _initial_prompt: Option<&str>,
        _skip_mcp: bool,
        _yolo_mode: bool,
        _adapter_options: &HashMap<String, serde_json::Value>,
        _shared_mcp_urls: &HashMap<String, String>,
        _workspace_injection: &WslWorkspaceInjection,
    ) -> Result<(String, Vec<String>)> {
        unreachable!("WSL launch is only supported on Windows")
    }
}
